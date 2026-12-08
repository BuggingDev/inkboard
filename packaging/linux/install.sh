#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Install InkBoard for the current user (default) or system-wide.
#
#   ./packaging/linux/install.sh                      # into ~/.local
#   sudo PREFIX=/usr/local ./packaging/linux/install.sh
#
# Works from the source tree (builds the release binary first if it is
# missing) and from the release archive (uses the bundled `inkboard`).
# Installs exactly the files listed in uninstall.sh.
set -eu

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
PREFIX=${PREFIX:-"$HOME/.local"}
BIN="$ROOT/target/release/inkboard"
if [ ! -x "$BIN" ] && [ -x "$ROOT/inkboard" ]; then
    BIN="$ROOT/inkboard"
fi

if [ ! -x "$BIN" ]; then
    echo "Building: cargo build --release"
    (cd "$ROOT" && cargo build --release)
fi

install -Dm755 "$BIN" "$PREFIX/bin/inkboard"
install -Dm644 "$ROOT/packaging/linux/inkboard.desktop" "$PREFIX/share/applications/inkboard.desktop"
install -Dm644 "$ROOT/packaging/linux/inkboard.metainfo.xml" "$PREFIX/share/metainfo/inkboard.metainfo.xml"
for dir in "$ROOT"/assets/icons/hicolor/*/apps; do
    size=$(basename "$(dirname "$dir")")
    for icon in "$dir"/inkboard.png "$dir"/inkboard.svg; do
        [ -f "$icon" ] || continue
        install -Dm644 "$icon" "$PREFIX/share/icons/hicolor/$size/apps/$(basename "$icon")"
    done
done

command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database -q "$PREFIX/share/applications" || true
command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -q -t "$PREFIX/share/icons/hicolor" || true

echo "InkBoard installed: $PREFIX/bin/inkboard"
case ":$PATH:" in
    *":$PREFIX/bin:"*) ;;
    *) echo "Note: $PREFIX/bin is not in PATH; start InkBoard from the application menu or by its full path." ;;
esac
