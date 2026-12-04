#!/usr/bin/env bash
# Build and install the Rust cswap and the "Claude Accounts" plasmoid.
#   ./install.sh            build + install both
#   ./install.sh --revert   point `cswap` back at the Python claude-swap
set -euo pipefail
cd "$(dirname "$0")"
bin_dir="$HOME/.local/share/cswap-rs/bin"
link="$HOME/.local/bin/cswap"
py_cswap="$HOME/.local/share/uv/tools/claude-swap/bin/cswap"

if [[ "${1:-}" == "--revert" ]]; then
    ln -sfn "$py_cswap" "$link"
    echo "cswap -> $py_cswap (Python)"
    exit 0
fi

# Compile under a memory cap sized from what is free right now.
avail=$(awk '/MemAvailable/{print int($2/1024)}' /proc/meminfo)
cap=$((avail * 6 / 10)); jobs=$((cap / 1536)); ((jobs < 1)) && jobs=1
CARGO_BUILD_JOBS=$jobs systemd-run --user --scope -q -p MemoryMax=${cap}M -p MemorySwapMax=0 \
    cargo build --release

mkdir -p "$bin_dir" "$(dirname "$link")"
install -m755 target/release/cswap "$bin_dir/cswap.new"
mv -f "$bin_dir/cswap.new" "$bin_dir/cswap"
ln -sfn "$bin_dir/cswap" "$link"
echo "cswap -> $bin_dir/cswap (Rust); claude-swap stays the Python version"

icon_dir="$HOME/.local/share/icons/hicolor/scalable/apps"
mkdir -p "$icon_dir"
cp plasmoid/claude-swap.svg "$icon_dir/claude-swap.svg"

pkg=plasmoid/com.rudraksh.cswap
if kpackagetool6 -t Plasma/Applet -s com.rudraksh.cswap >/dev/null 2>&1; then
    # Upgrade only while plasmashell is down. A running system tray answers
    # kpackagetool's packageUpdated D-Bus signal by deleting the applet
    # (SystemTray::stopApplet) together with its settings, then adds a new
    # one with a fresh id and defaults. plasmashell runs as a kstart unit,
    # so `systemctl --user restart plasma-plasmashell` doesn't reach it.
    running=0
    if pgrep -x plasmashell >/dev/null; then
        running=1
        kquitapp6 plasmashell >/dev/null 2>&1 || true
        for _ in $(seq 1 50); do pgrep -x plasmashell >/dev/null || break; sleep 0.2; done
    fi
    kpackagetool6 -t Plasma/Applet -u "$pkg"
    if ((running)); then kstart plasmashell >/dev/null 2>&1; fi
    echo "Plasmoid upgraded; its settings are kept."
else
    kpackagetool6 -t Plasma/Applet -i "$pkg"
    echo "Plasmoid installed: right-click the panel → Add Widgets… → \"Claude Accounts\""
fi
