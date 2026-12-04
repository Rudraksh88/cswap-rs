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

function shortReset(w) {
    if (!w) return ""
    if (w.countdown) return "in " + w.countdown
    return w.clock || ""
}

// One line under an account tile's name.
function tileSubtitle(a) {
    if (a.usageStatus === "relogin_required") return "Sign in again"
    if (a.disabled) return "Paused"
    const u = usageOf(a)
    if (!u) return a.usageStatus === "api_key" ? "API key" : "No reading yet"
    const w5 = pct(u.fiveHour), w7 = pct(u.sevenDay)
    if (w7 >= 100) return "Weekly full · " + (u.sevenDay.countdown || "")
    if (w5 >= 100) return "5-hour full · " + (u.fiveHour.countdown || "")
    const parts = []
    if (w5 >= 0) parts.push(Math.round(w5) + "% 5h")
    if (w7 >= 0) parts.push(Math.round(w7) + "% wk")
    return parts.join("  ·  ")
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

// "23h 29m" -> "23h"
function shortCountdown(w) {
    return w && w.countdown ? w.countdown.split(" ")[0] : ""
}

// The grey text right of an account's name.
function accountDetail(a) {
    if (!a) return ""
    if (a.usageStatus === "relogin_required") return "Sign in again"
    if (a.disabled) return "Paused"
    const u = usageOf(a)
    if (!u) return a.usageStatus === "api_key" ? "API key" : "No reading yet"
    const b = binding(u)
    if (!b) return ""
    const cd = shortCountdown(b.w)
    if (b.pct >= 100) return b.label + " full" + (cd ? " · " + cd : "")
    return b.label + (cd ? " · resets " + cd : "")
}

// A window's line in an expanded account.
function windowDetail(entry) {
    const w = entry.w
    if (entry.spend) return "$" + Number(w.used).toFixed(2) + " of $" + Number(w.limit).toFixed(0)
    if (w.countdown) return "resets in " + w.countdown
    return w.clock ? "resets " + w.clock : ""
}
