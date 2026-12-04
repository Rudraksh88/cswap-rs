# cswap-rs

A Rust port of the core of [claude-swap](https://github.com/realiti4/claude-swap)
(the Claude Code multi-account switcher), plus **Claude Accounts**, a KDE Plasma 6
panel widget built on it.

## Why it is faster

The Python `cswap list` spent 0.13 s of CPU inside 13 s of wall time. The time
went to waiting on the network, not to Python:

- glibc's resolver waits 5 s on every nameserver that drops a query before
  trying the next. On this machine the first nameserver in
  `/etc/resolv.conf` intermittently drops queries (A and AAAA alike), so a
  lookup often cost 5 s;
- every request opened a fresh TLS connection, and token refreshes ran
  serially behind usage reads.

This port uses one pooled HTTP/2 client per process. `dns.rs` races
`getaddrinfo` against direct UDP queries sent to every nameserver at once; the
first answer wins. Results are cached in `~/.cache/cswap-rs/dns.json`: entries
are fresh for 10 min, and a stale one is used if nothing answers within
0.8 s. Usage, profile and refresh requests run concurrently.

| | Python 1.4.0 | Rust |
|---|---|---|
| `list` (2 accounts due for a fetch) | 13.0 s | 0.76 s |
| resolve `api.anthropic.com` | 0.5–5 s | 23 ms cold, µs cached |
| `list` (served from cache) | 0.15 s | 0.004 s |
| `switch N` | ~0.3 s + list | 0.3 s incl. list |

## Compatibility

It reads and writes the same files as Python cswap: `~/.local/share/claude-swap`,
`~/.claude/.credentials.json` and `~/.claude.json`. It uses the same lock protocols:
`flock` on cswap's lock files, and Claude Code's `proper-lockfile` directories. Both
implementations can run side by side. JSON is written in Python's exact layout,
so the files come out byte-identical.

Ported: `list`, `status`, `switch` (rotation, direct, `--strategy best|next-available`,
`--force`), `add`, `login`, `remove`, `disable`/`enable`, `alias`, `threshold`,
`priority`, `swap`, `move` and `config`, all with `--json`. The full usage store,
poll-plan, backoff and quarantine logic is ported. So is the consume gate for
stored logins (CAS persist, unclaimed stash) and the locked refresh of the live
login, along with credential attribution on switch (own / rotated / foreign /
wiped, stash and rescue).

Everything else is handed to the Python cswap unchanged (`exec`):
`run`, `map`, `auto`, `tui`/`watch`, `export`/`import`, `import-usage`, `add-token`,
`unclaimed`, `purge`, `upgrade` and bare `cswap`. Setups the port does not
model are handed over too: session-mode profiles, `CLAUDE_CONFIG_DIR`,
`CLAUDE_SECURESTORAGE_CONFIG_DIR`, `usage.headerProbe`, and API-key accounts in
`switch`. `claude-swap` always runs the Python version.

`list --json` adds one field, `runningInstances`. It also accepts `--no-fetch`,
which serves only what is cached (the widget uses it for an instant first paint).

## Install / revert

```sh
./install.sh            # capped release build, ~/.local/bin/cswap -> Rust, installs the widget
./install.sh --revert   # ~/.local/bin/cswap -> Python again
```

Then right-click the top panel, choose Add Widgets…, and pick "Claude Accounts".

## The widget

- **Panel / tray:** the Claude amoeba, animated by a fragment shader
  (`shaders/amoeba.frag`; rebuild the `.qsb` with
  `/usr/lib/qt6/bin/qsb --qt6 -o amoeba.frag.qsb amoeba.frag`). A rotating
  spiral mask subtracts the outer part of each shard along its own axis, so
  the shards shrink and regrow like breathing. A cycle always plays to its
  end. It runs on hover (which also refreshes) and while a refresh or switch
  is in flight. An optional usage ring sits around it.
- **Popup:** a macOS-style menu matched to the Claude desktop app's menu-bar
  extra. It uses Inter Variable through `MacLabel` (the vibrant white label)
  and the Claude wordmark. Sections: plan usage limits with bars, accounts
  (click to switch, "Sign In" for expired logins), refresh, usage settings,
  add account, dashboard.
- **In the system tray**, the icon opens its own `PlasmaCore.Dialog`, so the
  tray's header bar is not drawn. Settings are in the menu and on the
  right-click menu.
- **Harnesses** (`plasmoid/harness/`):
  - `Harness.qml` renders the popup from a saved `cswap list --json`;
    `--plain` at `QT_SCALE_FACTOR=2` compares 1:1 with the reference.
  - `LogoHarness.qml` and `SweepHarness.qml` render animation frames.

## Testing

Parity tests ran the same command sequences through both implementations
against copies of real state, and against a mock OAuth/usage server with
synthetic accounts. They covered switch flows, strategies, aliases, policies,
swap/move, the active-token refresh, the consume gate, a 401 forced refresh,
Claude Code rotating the token underneath, a foreign login under another
account's label, and `add`. Results matched on every file, and on every network
request too (byte-identical where compared).

Debug builds honour `CSWAP_TEST_BASE=http://127.0.0.1:PORT` to point every
endpoint at a mock. In any build, `CSWAP_TEST_NO_REFRESH=1` suppresses token
refresh, which keeps sandboxes holding real token copies from spending them.
