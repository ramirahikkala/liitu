#!/bin/sh
# Installs liitu for the current user: binaries into ~/.local/bin, icon and
# application menu entry into ~/.local/share. Builds first if cargo is available.
set -eu
cd "$(dirname "$0")"
BIN="${PREFIX:-$HOME/.local}/bin"
SHARE="${XDG_DATA_HOME:-$HOME/.local/share}"
if command -v cargo >/dev/null 2>&1; then
  cargo build --release
fi
[ -x target/release/liitu ] || { echo "target/release/liitu is missing: install Rust and run cargo build --release" >&2; exit 1; }
mkdir -p "$BIN" "$SHARE/applications" "$SHARE/icons/hicolor/scalable/apps"
install -m 755 target/release/liitu "$BIN/liitu"
[ -x target/release/liitu-html ] && install -m 755 target/release/liitu-html "$BIN/liitu-html"
install -m 644 data/io.github.liitu.svg "$SHARE/icons/hicolor/scalable/apps/io.github.liitu.svg"
sed "s|^Exec=liitu|Exec=$BIN/liitu|" data/io.github.liitu.desktop > "$SHARE/applications/io.github.liitu.desktop"
command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -q -t "$SHARE/icons/hicolor" || true
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database -q "$SHARE/applications" || true
echo "liitu installed: $BIN/liitu"
case ":$PATH:" in
  *":$BIN:"*) echo "Try: liitu ." ;;
  *) echo "Note: $BIN is not in PATH yet. Log out and back in, or add to ~/.bashrc:"
     echo "  export PATH=\"$BIN:\$PATH\"" ;;
esac
