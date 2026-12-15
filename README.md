<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/media/amoeba-dark.gif">
    <img src="docs/media/amoeba-light.gif" width="180" alt="The Claude spark breathing: its shards shrink one after another, regrow, and spring back with a slight overshoot">
  </picture>
</p>

<h1 align="center">cswap-rs</h1>

<p align="center">
  A Rust port of <a href="https://github.com/realiti4/claude-swap">claude-swap</a> that answers in milliseconds,<br>
  and <b>Claude Accounts</b>, a Plasma 6 widget that keeps every Claude Code account in view.
</p>

<p align="center">
  <img src="docs/media/hero.jpg" alt="The Claude Accounts popup open under its panel icon, refreshing: two accounts with 5-hour and weekly bars, the spark breathing in the header">
</p>

cswap-rs ports the core of [claude-swap](https://github.com/realiti4/claude-swap),
the Claude Code multi-account switcher, to Rust. It works on the same files,
side by side with the Python version, and hands everything it doesn't port to
it. Its sibling for Codex is [cxswap-rs](https://github.com/Rudraksh88/cxswap-rs).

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

You need:

- KDE Plasma 6 for the widget (`kpackagetool6` installs it);
- a Rust toolchain (`cargo`);
- [claude-swap](https://github.com/realiti4/claude-swap) itself
  (`uv tool install claude-swap`, or `pipx install claude-swap`), which runs
  the commands this port hands over. `CSWAP_PYTHON` points at another copy;
- [Claude Code](https://github.com/anthropics/claude-code).

```sh
./install.sh            # capped release build, ~/.local/bin/cswap -> Rust, installs the widget
./install.sh --revert   # ~/.local/bin/cswap -> Python again
```

Then right-click the top panel, choose Add Widgets…, and pick "Claude Accounts".

## The widget

**Claude Accounts** lives in the panel or the system tray as the Claude spark.
The spark is alive: a fragment shader (`shaders/amoeba.frag`) sweeps a
rotating spiral mask across it, so the shards shrink one after another and
regrow like breathing, then spring back with a slight overshoot. It breathes
while usage is being fetched, spins while a switch is in flight, and gives a
single pulse when you hover the icon (which also refreshes) or open the popup.
A cycle that has started always plays to its end. "Animate the Claude logo"
in Settings keeps it still.

<p align="center">
  <img src="docs/media/switch-during.jpg" width="49%" alt="During a switch: the target row reads Switching…, and the spark in the header is mid-breath">
  <img src="docs/media/switch-after.jpg" width="49%" alt="After: the header reads Now using Thanks Stranger, and the check mark has moved to it">
</p>

- **Popup:** each account shows its plan and its 5-hour and weekly bars with
  live reset countdowns. Click an account to switch to it. "Switch to …"
  names the least-used account, but only when it has more room than the one
  you're on. "Open Dashboard…" opens cswap's TUI in a terminal and shows how
  many Claude Code sessions are running.
- **Panel icon:** optionally a usage ring and a percentage, following the
  binding window, the 5-hour one or the weekly one. A red dot cut into the
  spark means an account needs you to sign in again, and the tooltip leads
  with it.
- **Settings:** aliases in place of account names (handy when screen
  sharing), hidden accounts, emails on or off, bar colours, the spark's colour
  and how often to check.
- The first paint is instant: the widget asks `cswap list --json --no-fetch`
  for what is cached, then refreshes.
- Fonts: Inter, and GitLab Sans for the menu text when it is installed.
- Rebuild the shader after editing it:
  `/usr/lib/qt6/bin/qsb --qt6 -o amoeba.frag.qsb amoeba.frag`.

### Harnesses

All in `plasmoid/harness/`, run with `/usr/lib/qt6/bin/qml` under `xvfb-run`
(`QT_QPA_PLATFORM=xcb`, so nothing opens on the live desktop):

- `Harness.qml` renders the popup from a saved `cswap list --json`; `--plain`
  at `QT_SCALE_FACTOR=2` compares 1:1 with a reference.
- `LogoHarness.qml` and `SweepHarness.qml` render animation frames, and
  `BadgeHarness.qml` the sign-in badge at panel sizes.
- `HeroHarness.qml` records the spark GIF at the top of this README, as PNG
  frames named with their timestamps so a GIF keeps the real timing:

  ```sh
  cd plasmoid
  env -u WAYLAND_DISPLAY QT_QPA_PLATFORM=xcb QT_SCALE_FACTOR=2 \
    xvfb-run -a -s "-screen 0 3000x2000x24" /usr/lib/qt6/bin/qml harness/HeroHarness.qml -- \
    --dir=FRAMES --bg=#0d1117
  ```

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

## Credits

- [claude-swap](https://github.com/realiti4/claude-swap) by realiti4: the
  original switcher, its file formats, lock protocols and usage logic. This
  is a port of its core, and it hands everything else back to it.
- [Claude Code](https://github.com/anthropics/claude-code) by Anthropic.
- [cxswap-rs](https://github.com/Rudraksh88/cxswap-rs), the Codex sibling,
  shares the DNS racing, the HTTP/2 fetching and the widget.

## License

[MIT](LICENSE) for the code in this repository.

Claude, Claude Code and the Claude logo are trademarks of Anthropic. The
widget's spark (`plasmoid/claude-swap.svg` and the shapes drawn by
`AnimatedLogo.qml` and `shaders/amoeba.frag`) is drawn from that logo, and it
is not covered by the MIT license. This is an independent project, not
affiliated with or endorsed by Anthropic.
