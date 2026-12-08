#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Remove the files install.sh installed (same PREFIX). Settings
# (~/.config/inkboard) and recovery snapshots (~/.local/share/inkboard) are
# kept.
set -eu

PREFIX=${PREFIX:-"$HOME/.local"}

remove() {
    if [ -e "$1" ]; then
        rm -f -- "$1"
        echo "removed: $1"
    fi
}

remove "$PREFIX/bin/inkboard"
remove "$PREFIX/share/applications/inkboard.desktop"
remove "$PREFIX/share/metainfo/inkboard.metainfo.xml"
for icon in "$PREFIX"/share/icons/hicolor/*/apps/inkboard.png "$PREFIX"/share/icons/hicolor/*/apps/inkboard.svg; do
    [ -e "$icon" ] && remove "$icon"
done

command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database -q "$PREFIX/share/applications" || true
command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -q -t "$PREFIX/share/icons/hicolor" || true
echo "InkBoard removed. Settings and recovery snapshots are kept."
