#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT_DIR"

VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)"
BUNDLE_VER="${VERSION//-/.}"
cargo build --release

APP_DIR="$ROOT_DIR/target/release/Vektor.app"
rm -rf "$APP_DIR"
mkdir -p "$APP_DIR/Contents/MacOS" "$APP_DIR/Contents/Resources"

cp "$ROOT_DIR/target/release/vektor" "$APP_DIR/Contents/MacOS/Vektor"
chmod +x "$APP_DIR/Contents/MacOS/Vektor"
if [ -f "$ROOT_DIR/assets/vektor.icns" ]; then
    cp "$ROOT_DIR/assets/vektor.icns" "$APP_DIR/Contents/Resources/Vektor.icns"
fi

cat > "$APP_DIR/Contents/Info.plist" << EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>Vektor</string>
    <key>CFBundleDisplayName</key>
    <string>Vektor</string>
    <key>CFBundleIdentifier</key>
    <string>dev.vektor.files</string>
    <key>CFBundleVersion</key>
    <string>${BUNDLE_VER}</string>
    <key>CFBundleShortVersionString</key>
    <string>${BUNDLE_VER}</string>
    <key>CFBundleExecutable</key>
    <string>Vektor</string>
    <key>CFBundleIconFile</key>
    <string>Vektor.icns</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>NSHighResolutionCapable</key>
    <true/>
</dict>
</plist>
EOF

if command -v codesign >/dev/null 2>&1; then
    codesign --force --deep --sign - "$APP_DIR"
fi

echo "Built $APP_DIR"

if command -v hdiutil >/dev/null 2>&1; then
    DMG_STAGE="$ROOT_DIR/target/release/dmg_stage"
    DMG_PATH="$ROOT_DIR/target/release/vektor-v${VERSION}-macos-arm64.dmg"
    rm -rf "$DMG_STAGE" "$DMG_PATH"
    mkdir -p "$DMG_STAGE"
    cp -R "$APP_DIR" "$DMG_STAGE/Vektor.app"
    ln -s /Applications "$DMG_STAGE/Applications"
    hdiutil create -volname "Vektor" -srcfolder "$DMG_STAGE" -ov -format UDZO "$DMG_PATH" >/dev/null
    rm -rf "$DMG_STAGE"
    echo "Built $DMG_PATH"
fi
