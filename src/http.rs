//! One shared HTTP client for the whole process: pooled keep-alive
//! connections (HTTP/2 multiplexes every account's request over one TLS
//! session per host), and a resolver that races every nameserver instead
//! of waiting out glibc's 5 s per-server timeouts (see dns.rs).

use std::sync::OnceLock;
use std::time::Duration;

use reqwest::blocking::{Client, Response};
use reqwest::header::HeaderMap;

/// Resolution goes through `dns::resolve` (parallel nameservers + cache).
struct FastResolver;

impl reqwest::dns::Resolve for FastResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move {
            let addrs = tokio::task::spawn_blocking(move || crate::dns::resolve(&host)).await??;
            Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

pub const USER_AGENT: &str = "claude-swap/1.0";

static CLIENT: OnceLock<Client> = OnceLock::new();

pub fn client() -> &'static Client {
    CLIENT.get_or_init(|| {
        Client::builder()
            .user_agent(USER_AGENT)
            .dns_resolver(std::sync::Arc::new(FastResolver))
            .connect_timeout(Duration::from_secs(5))
            .pool_idle_timeout(Duration::from_secs(30))
            .build()
            .expect("HTTP client")
    })
}

#[derive(Debug)]
pub struct HttpReply {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

impl HttpReply {
    pub fn header(&self, name: &str) -> Option<String> {
        self.headers.get(name).and_then(|v| v.to_str().ok()).map(str::to_string)
    }
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
    pub fn json(&self) -> Option<serde_json::Value> {
        serde_json::from_slice(&self.body).ok()
    }
    pub fn retry_after(&self) -> Option<f64> {
        let raw = self.header("Retry-After")?;
        let v: f64 = raw.trim().parse().ok()?;
        if v.is_finite() {
            Some(v.max(0.0))
        } else {
            None
        }
    }
}

/// Transport failure, classified the way Python cswap names them.
#[derive(Debug, Clone)]
pub struct TransportError {
    pub kind: &'static str, // "timeout" | "tls-cert" | "network"
    /// True when nothing can have reached the server (DNS / connect refused).
    pub never_sent: bool,
    pub detail: String,
}

fn classify(e: reqwest::Error) -> TransportError {
    let mut chain = String::new();
    let mut src: Option<&dyn std::error::Error> = Some(&e);
    while let Some(s) = src {
        chain.push_str(&s.to_string());
        chain.push_str(" | ");
        src = s.source();
    }
    let lower = chain.to_lowercase();
    let tls_cert = lower.contains("certificate") && (lower.contains("invalid") || lower.contains("unknown") || lower.contains("expired") || lower.contains("not valid"));
    let kind = if e.is_timeout() || lower.contains("timed out") {
        "timeout"
    } else if tls_cert {
        "tls-cert"
    } else {
        "network"
    };
    let never_sent = e.is_connect() && !e.is_timeout();
    TransportError { kind, never_sent, detail: chain }
}

fn finish(r: Result<Response, reqwest::Error>) -> Result<HttpReply, TransportError> {
    let resp = r.map_err(classify)?;
    let status = resp.status().as_u16();
    let headers = resp.headers().clone();
    let body = resp.bytes().map_err(classify)?.to_vec();
    Ok(HttpReply { status, headers, body })
}

pub fn get(url: &str, bearer: &str, extra: &[(&str, &str)], timeout_s: f64) -> Result<HttpReply, TransportError> {
    let mut req = client().get(url).bearer_auth(bearer).timeout(Duration::from_secs_f64(timeout_s));
    for (k, v) in extra {
        req = req.header(*k, *v);
    }
    finish(req.send())
}

pub fn post_json(url: &str, body: &serde_json::Value, extra: &[(&str, &str)], timeout_s: f64) -> Result<HttpReply, TransportError> {
    let mut req = client()
        .post(url)
        .header("Content-Type", "application/json")
        .body(serde_json::to_vec(body).unwrap_or_default())
        .timeout(Duration::from_secs_f64(timeout_s));
    for (k, v) in extra {
        req = req.header(*k, *v);
    }
    finish(req.send())
}
