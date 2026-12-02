#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT_DIR"

cargo build --release
mkdir -p "$HOME/.local/bin" "$HOME/.local/share/applications"
cp "$ROOT_DIR/target/release/vektor" "$HOME/.local/bin/vektor"
cp "$ROOT_DIR/integrations/linux/vektor.desktop" "$HOME/.local/share/applications/vektor.desktop"

if command -v xdg-mime >/dev/null 2>&1; then
    xdg-mime default vektor.desktop inode/directory
    echo "Registered Vektor as default Linux file manager (inode/directory)."
else
    echo "Installed binary and .desktop file; install xdg-utils to set default handler."
fi
