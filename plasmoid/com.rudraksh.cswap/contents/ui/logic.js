.pragma library
// Pure helpers over `cswap list --json` rows, shared by the widget and the
// design harness.

function usageOf(a) {
    if (!a) return null
    return a.usage || a.lastGoodUsage || null
}

function isStale(a) {
    return !!a && !a.usage && !!a.lastGoodUsage
}

function pct(w) {
    return w && w.pct !== null && w.pct !== undefined ? w.pct : -1
}

// The window closest to its limit: {key, label, pct, w}
function binding(u) {
    if (!u) return null
    let best = null
    const consider = (key, label, w) => {
        const p = pct(w)
        if (p >= 0 && (best === null || p > best.pct)) best = { key: key, label: label, pct: p, w: w }
    }
    consider("5h", "5-hour", u.fiveHour)
    consider("7d", "Weekly", u.sevenDay)
    for (const s of (u.scoped || [])) consider(s.name, s.name, s)
    return best
}

function firstToken(local) {
    const t = local.split(/[._+\-0-9]+/).filter(x => x.length > 1)[0] || local
    return t.charAt(0).toUpperCase() + t.slice(1)
}

// Alias, else a friendly first name from the address ("rinku.tripathi4000"
// -> "Rinku"); two accounts that would share one keep their full local part.
function displayName(a, accounts) {
    if (!a) return ""
    if (a.alias) return a.alias
    const local = a.email.split("@")[0]
    const mine = firstToken(local)
    for (const o of (accounts || []))
        if (o.email !== a.email && !o.alias && firstToken(o.email.split("@")[0]) === mine) return local
    return mine
}

function ageText(a, now) {
    if (!a) return ""
    const stamp = a.usageFetchedAt || a.lastGoodFetchedAt
    if (!stamp) return "never updated"
    const s = Math.max(0, (now - Date.parse(stamp)) / 1000)
    if (s < 60) return "updated just now"
    if (s < 3600) return "updated " + Math.floor(s / 60) + "m ago"
    if (s < 86400) return "updated " + Math.floor(s / 3600) + "h ago"
    return "updated " + Math.floor(s / 86400) + "d ago"
}

function statusText(a) {
    if (!a) return ""
    switch (a.usageStatus) {
    case "ok": return ""
    case "token_expired": return "Token expired. Claude Code renews it on its next request."
    case "relogin_required": return "This login has expired. Sign in again to keep using it."
    case "api_key": return "API-key account: no plan limits to show."
    case "no_credentials": return "No stored login for this account."
    case "foreign_credential": return "The live login belongs to another account. Switching repairs it."
    case "keychain_unavailable": return "The credential store is unreadable right now."
    default:
        if (a.usageError === "http-429") return "Usage endpoint is rate-limited. Showing the last reading."
        if (a.usageError === "timeout" || a.usageError === "network") return "Couldn't reach Anthropic. Showing the last reading."
        return a.usageError ? "Usage unavailable (" + a.usageError + ")." : "Usage unavailable."
    }
}

function bestCandidate(accounts, active) {
    const cur = active ? binding(usageOf(active)) : null
    let best = null
    for (const a of accounts) {
        if (a.active || a.disabled || a.usageStatus !== "ok") continue
        const b = binding(a.usage)
        if (!b) continue
        if (best === null || b.pct < best.pct) best = { acct: a, pct: b.pct }
    }
    if (!best || (cur && best.pct >= cur.pct)) return null
    return best
}

function initial(a) {
    return firstToken(a.email.split("@")[0]).charAt(0).toUpperCase()
}

// Every limit window of a reading, in display order:
// [{key, label, icon, w, spend}]
function windowsOf(u) {
    const out = []
    if (!u) return out
    if (u.fiveHour) out.push({ key: "5h", label: "5-hour", icon: "clock", w: u.fiveHour })
    if (u.sevenDay) out.push({ key: "7d", label: "Weekly", icon: "calendar", w: u.sevenDay })
    for (const s of (u.scoped || [])) out.push({ key: s.name, label: "Weekly · " + s.name, icon: "sparkle", w: s })
    if (u.spend) out.push({ key: "spend", label: "Extra usage", icon: "dollar", w: u.spend, spend: true })
    return out
}

// cswap's format_countdown: "6d 8h", "3h 52m", "45m"
function formatCountdown(seconds) {
    const t = Math.max(0, Math.floor(seconds))
    const d = Math.floor(t / 86400), h = Math.floor(t % 86400 / 3600), m = Math.floor(t % 3600 / 60)
    if (d > 0) return d + "d " + h + "h"
    if (h > 0) return h + "h " + m + "m"
    return m + "m"
}

// Seconds until a window resets, from its resetsAt (live, unlike the
// countdown string, which is as old as the payload); NaN when unknown.
function secondsToReset(w, now) {
    if (!w || !w.resetsAt) return NaN
    // JS dates take at most milliseconds; cswap writes microseconds
    const t = Date.parse(String(w.resetsAt).replace(/\.(\d{3})\d+/, ".$1"))
    return isNaN(t) ? NaN : (t - now) / 1000
}

// One limit window as a line: {pct (0-100 for the bar), text (right side)}.
// A window whose reset has passed since the reading shows as reset, empty.
function windowLine(entry, now) {
    const w = entry.w
    if (entry.spend) {
        const p = pct(w)
        return { pct: Math.max(p, 0), text: "$" + Number(w.used).toFixed(2) + " of $" + Number(w.limit).toFixed(0) }
    }
    const s = secondsToReset(w, now)
    if (!isNaN(s) && s <= 0) return { pct: 0, text: "reset" }
    const p = pct(w)
    const cd = !isNaN(s) ? formatCountdown(s) : (w.countdown || "")
    return { pct: Math.max(p, 0), text: (p < 0 ? "—" : Math.round(p) + "%") + (cd ? " · resets " + cd : "") }
}
