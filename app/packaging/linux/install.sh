#!/bin/sh
# Install Ferrite RDP for the current user (or pass a prefix as the first argument).
set -eu

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
PREFIX=${1:-"$HOME/.local"}

install -Dm755 "$SCRIPT_DIR/ferrite-rdp" "$PREFIX/bin/ferrite-rdp"
install -Dm644 "$SCRIPT_DIR/io.ferrite.FerriteRDP.desktop" \
    "$PREFIX/share/applications/io.ferrite.FerriteRDP.desktop"

for icon in "$SCRIPT_DIR"/icons/hicolor/*/apps/io.ferrite.FerriteRDP.png; do
    size=$(basename "$(dirname "$(dirname "$icon")")")
    install -Dm644 "$icon" \
        "$PREFIX/share/icons/hicolor/$size/apps/io.ferrite.FerriteRDP.png"
done

echo "Installed Ferrite RDP to $PREFIX"
