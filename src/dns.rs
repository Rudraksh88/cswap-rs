//! Host resolution that cannot be held hostage by one dead nameserver.
//!
//! glibc asks the nameservers in /etc/resolv.conf one after another and
//! waits 5 s on each that does not answer; on this machine the first one
//! intermittently drops queries, so every lookup cost 5 s. Here the system
//! resolver (`getaddrinfo`, which still honours /etc/hosts) races a direct
//! UDP A-query sent to *every* nameserver at once, and the first IPv4 answer
//! wins. Answers are cached on disk: a fresh entry (10 min) skips the race,
//! and a stale one (up to 7 days) is used when nothing answers within 0.8 s.

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6, UdpSocket};
use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

const FRESH_S: f64 = 600.0;
const STALE_MAX_S: f64 = 7.0 * 86400.0;
const STALE_GRACE: Duration = Duration::from_millis(800);
const HARD_DEADLINE: Duration = Duration::from_secs(12);

fn cache_path() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| crate::paths::home().join(".cache"));
    base.join("cswap-rs").join("dns.json")
}

fn cached(host: &str) -> Option<(Vec<SocketAddr>, f64)> {
    let doc = crate::fsutil::read_json_object(&cache_path())?;
    let e = doc.get(host)?;
    let at = e.get("at")?.as_f64()?;
    let addrs: Vec<SocketAddr> = e.get("addrs")?.as_array()?.iter().filter_map(|a| a.as_str()?.parse::<IpAddr>().ok()).map(|ip| SocketAddr::new(ip, 0)).collect();
    (!addrs.is_empty()).then(|| (addrs, crate::oauth::now_s() - at))
}

fn remember(host: &str, addrs: &[SocketAddr]) {
    let path = cache_path();
    if let Some(p) = path.parent() {
        let _ = std::fs::create_dir_all(p);
    }
    let mut doc = crate::fsutil::read_json_object(&path).unwrap_or_default();
    let list: Vec<Value> = addrs.iter().map(|a| json!(a.ip().to_string())).collect();
    doc.insert(host.to_string(), json!({"addrs": list, "at": crate::oauth::now_s()}));
    let _ = crate::fsutil::atomic_write_mode(&path, serde_json::to_string(&Value::Object(doc)).unwrap_or_default().as_bytes(), 0o644);
}

pub fn getaddrinfo(host: &str, family: i32) -> io::Result<Vec<SocketAddr>> {
    let c_host = std::ffi::CString::new(host).map_err(|_| io::Error::other("bad host"))?;
    let mut hints: libc::addrinfo = unsafe { std::mem::zeroed() };
    hints.ai_family = family;
    hints.ai_socktype = libc::SOCK_STREAM;
    let mut res: *mut libc::addrinfo = std::ptr::null_mut();
    let rc = unsafe { libc::getaddrinfo(c_host.as_ptr(), std::ptr::null(), &hints, &mut res) };
    if rc != 0 {
        return Err(io::Error::other(format!("getaddrinfo({host}) failed: {rc}")));
    }
    let mut out = Vec::new();
    let mut cur = res;
    while !cur.is_null() {
        let ai = unsafe { &*cur };
        if !ai.ai_addr.is_null() {
            match ai.ai_family {
                libc::AF_INET => {
                    let sa = unsafe { &*(ai.ai_addr as *const libc::sockaddr_in) };
                    out.push(SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::from(u32::from_be(sa.sin_addr.s_addr)), 0)));
                }
                libc::AF_INET6 => {
                    let sa = unsafe { &*(ai.ai_addr as *const libc::sockaddr_in6) };
                    out.push(SocketAddr::V6(SocketAddrV6::new(Ipv6Addr::from(sa.sin6_addr.s6_addr), 0, 0, sa.sin6_scope_id)));
                }
                _ => {}
            }
        }
        cur = ai.ai_next;
    }
    unsafe { libc::freeaddrinfo(res) };
    out.dedup();
    Ok(out)
}

fn nameservers() -> Vec<IpAddr> {
    std::fs::read_to_string("/etc/resolv.conf")
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.trim().strip_prefix("nameserver"))
        .filter_map(|ip| ip.trim().split('%').next()?.parse().ok())
        .collect()
}

/// One A-record query straight to `server`, re-sent once after a second.
fn udp_query_a(server: IpAddr, host: &str) -> io::Result<Vec<SocketAddr>> {
    let id: u16 = fastrand::u16(..);
    let mut q = Vec::with_capacity(64);
    q.extend_from_slice(&id.to_be_bytes());
    q.extend_from_slice(&[0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0]); // RD, 1 question
    for label in host.trim_end_matches('.').split('.') {
        if label.is_empty() || label.len() > 63 {
            return Err(io::Error::other("bad label"));
        }
        q.push(label.len() as u8);
        q.extend_from_slice(label.as_bytes());
    }
    q.extend_from_slice(&[0, 0, 1, 0, 1]); // root, QTYPE A, QCLASS IN
    let bind: SocketAddr = if server.is_ipv4() { "0.0.0.0:0".parse().unwrap() } else { "[::]:0".parse().unwrap() };
    let sock = UdpSocket::bind(bind)?;
    sock.connect(SocketAddr::new(server, 53))?;
    sock.set_read_timeout(Some(Duration::from_millis(1000)))?;
    let mut buf = [0u8; 1500];
    for _attempt in 0..3 {
        sock.send(&q)?;
        let n = match sock.recv(&mut buf) {
            Ok(n) => n,
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => continue,
            Err(e) => return Err(e),
        };
        if let Some(addrs) = parse_a_answers(&buf[..n], id) {
            return Ok(addrs);
        }
    }
    Err(io::Error::new(io::ErrorKind::TimedOut, format!("no answer from {server}")))
}

fn skip_name(b: &[u8], mut i: usize) -> Option<usize> {
    loop {
        let len = *b.get(i)? as usize;
        if len == 0 {
            return Some(i + 1);
        }
        if len & 0xC0 == 0xC0 {
            return Some(i + 2);
        }
        i += 1 + len;
    }
}

fn parse_a_answers(b: &[u8], id: u16) -> Option<Vec<SocketAddr>> {
    if b.len() < 12 || u16::from_be_bytes([b[0], b[1]]) != id || b[2] & 0x80 == 0 {
        return None;
    }
    let rcode = b[3] & 0x0F;
    if rcode != 0 {
        return Some(vec![]);
    }
    let qd = u16::from_be_bytes([b[4], b[5]]) as usize;
    let an = u16::from_be_bytes([b[6], b[7]]) as usize;
    let mut i = 12;
    for _ in 0..qd {
        i = skip_name(b, i)? + 4;
    }
    let mut out = Vec::new();
    for _ in 0..an {
        i = skip_name(b, i)?;
        let rtype = u16::from_be_bytes([*b.get(i)?, *b.get(i + 1)?]);
        let rdlen = u16::from_be_bytes([*b.get(i + 8)?, *b.get(i + 9)?]) as usize;
        let data = b.get(i + 10..i + 10 + rdlen)?;
        if rtype == 1 && rdlen == 4 {
            out.push(SocketAddr::new(IpAddr::V4(Ipv4Addr::new(data[0], data[1], data[2], data[3])), 0));
        }
        i += 10 + rdlen;
    }
    Some(out)
}

enum Answer {
    V4(Vec<SocketAddr>),
    V6(Vec<SocketAddr>),
    Failed(String),
}

pub fn resolve(host: &str) -> io::Result<Vec<SocketAddr>> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(vec![SocketAddr::new(ip, 0)]);
    }
    let stale = cached(host);
    if let Some((addrs, age)) = &stale {
        if *age < FRESH_S {
            return Ok(addrs.clone());
        }
    }
    let (tx, rx) = mpsc::channel::<Answer>();
    for family in [libc::AF_INET, libc::AF_INET6] {
        let (tx, h) = (tx.clone(), host.to_string());
        thread::spawn(move || {
            let msg = match getaddrinfo(&h, family) {
                Ok(a) if a.is_empty() => Answer::Failed("empty".into()),
                Ok(a) if family == libc::AF_INET => Answer::V4(a),
                Ok(a) => Answer::V6(a),
                Err(e) => Answer::Failed(e.to_string()),
            };
            let _ = tx.send(msg);
        });
    }
    for server in nameservers() {
        let (tx, h) = (tx.clone(), host.to_string());
        thread::spawn(move || {
            let _ = tx.send(match udp_query_a(server, &h) {
                Ok(a) if !a.is_empty() => Answer::V4(a),
                Ok(_) => Answer::Failed(format!("{server}: no A records")),
                Err(e) => Answer::Failed(e.to_string()),
            });
        });
    }
    drop(tx);
    let start = Instant::now();
    let usable_stale = stale.filter(|(_, age)| *age < STALE_MAX_S).map(|(a, _)| a);
    let mut v6: Option<Vec<SocketAddr>> = None;
    let mut last_err = String::from("no resolver answered");
    loop {
        let limit = if usable_stale.is_some() { STALE_GRACE } else { HARD_DEADLINE };
        let left = limit.saturating_sub(start.elapsed());
        match rx.recv_timeout(left) {
            Ok(Answer::V4(mut addrs)) => {
                remember(host, &addrs);
                if let Some(extra) = v6.take() {
                    addrs.extend(extra);
                }
                return Ok(addrs);
            }
            Ok(Answer::V6(addrs)) => v6 = Some(addrs),
            Ok(Answer::Failed(e)) => last_err = e,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Some(addrs) = usable_stale {
                    crate::log::debug(format!("DNS for {host} slow; using the cached address"));
                    return Ok(addrs);
                }
                break;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    if let Some(addrs) = v6.or(usable_stale) {
        return Ok(addrs);
    }
    Err(io::Error::other(format!("could not resolve {host}: {last_err}")))
}

#[allow(dead_code)]
pub fn debug_cache() -> HashMap<String, f64> {
    crate::fsutil::read_json_object(&cache_path())
        .map(|d| d.iter().filter_map(|(k, v)| Some((k.clone(), v.get("at")?.as_f64()?))).collect())
        .unwrap_or_default()
}
