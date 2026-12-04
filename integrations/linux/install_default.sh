#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
mkdir -p "$HOME/.local/bin" "$HOME/.local/share/applications" "$HOME/.local/share/icons/hicolor/128x128/apps"

if [ -f "$SCRIPT_DIR/vektor" ] && [ -f "$SCRIPT_DIR/vektor.desktop" ]; then
    # Running from extracted release archive
    cp "$SCRIPT_DIR/vektor" "$HOME/.local/bin/vektor"
    cp "$SCRIPT_DIR/vektor.desktop" "$HOME/.local/share/applications/vektor.desktop"
    if [ -f "$SCRIPT_DIR/VektorLogo.png" ]; then
        cp "$SCRIPT_DIR/VektorLogo.png" "$HOME/.local/share/icons/hicolor/128x128/apps/vektor.png"
    fi
else
    # Running directly from source repository
    ROOT_DIR="$(cd "$SCRIPT_DIR/../.." && pwd)"
    cd "$ROOT_DIR"
    cargo build --release
    cp "$ROOT_DIR/target/release/vektor" "$HOME/.local/bin/vektor"
    cp "$ROOT_DIR/integrations/linux/vektor.desktop" "$HOME/.local/share/applications/vektor.desktop"
    if [ -f "$ROOT_DIR/VektorLogo.png" ]; then
        cp "$ROOT_DIR/VektorLogo.png" "$HOME/.local/share/icons/hicolor/128x128/apps/vektor.png"
    fi
fi

chmod +x "$HOME/.local/bin/vektor"

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$HOME/.local/share/applications" >/dev/null 2>&1 || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t "$HOME/.local/share/icons/hicolor" >/dev/null 2>&1 || true
fi

if command -v xdg-mime >/dev/null 2>&1; then
    xdg-mime default vektor.desktop inode/directory
    echo "Registered Vektor as default Linux file manager (inode/directory)."
else
    echo "Installed binary and .desktop file; install xdg-utils to set default handler."
fi
