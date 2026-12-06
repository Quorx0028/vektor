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
    <key>NSDesktopFolderUsageDescription</key>
    <string>Vektor needs access to Desktop to browse, search, and manage your files.</string>
    <key>NSDocumentsFolderUsageDescription</key>
    <string>Vektor needs access to Documents to browse, search, and manage your files.</string>
    <key>NSDownloadsFolderUsageDescription</key>
    <string>Vektor needs access to Downloads to browse, search, and manage your files.</string>
    <key>NSRemovableVolumesUsageDescription</key>
    <string>Vektor needs access to external drives to browse, search, and manage files on them.</string>
    <key>NSNetworkVolumesUsageDescription</key>
    <string>Vektor needs access to network volumes to browse and manage files on them.</string>
</dict>
</plist>
EOF

if command -v codesign >/dev/null 2>&1; then
    SIGN_ID="${APPLE_CODESIGN_IDENTITY:-}"
    if [ -z "$SIGN_ID" ] && command -v security >/dev/null 2>&1; then
        IDENTITIES="$(security find-identity -v -p codesigning 2>/dev/null || true)"
        SIGN_ID="$(printf '%s\n' "$IDENTITIES" | sed -n 's/.*"\(Developer ID Application:[^"]*\)".*/\1/p' | head -n 1)"
        if [ -z "$SIGN_ID" ]; then
            SIGN_ID="$(printf '%s\n' "$IDENTITIES" | sed -n 's/.*"\(Apple Development:[^"]*\)".*/\1/p' | head -n 1)"
        fi
        if [ -z "$SIGN_ID" ]; then
            SIGN_ID="$(printf '%s\n' "$IDENTITIES" | sed -n 's/.*"\(Vektor Local Signing\)".*/\1/p' | head -n 1)"
        fi
    fi

    if [ -n "$SIGN_ID" ]; then
        echo "Signing $APP_DIR with identity: $SIGN_ID"
        if [[ "$SIGN_ID" == Developer\ ID\ Application:* ]]; then
            codesign --force --deep --options runtime --sign "$SIGN_ID" "$APP_DIR"
        else
            codesign --force --deep --sign "$SIGN_ID" "$APP_DIR"
        fi
    else
        echo "Signing $APP_DIR with ad-hoc signature (set APPLE_CODESIGN_IDENTITY or run integrations/macos/create_local_cert.sh to preserve macOS TCC permissions across updates)"
        codesign --force --deep --sign - "$APP_DIR"
    fi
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
