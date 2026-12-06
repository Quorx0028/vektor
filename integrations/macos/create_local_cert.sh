#!/usr/bin/env bash
set -euo pipefail

# Creates a persistent self-signed Code Signing certificate ("Vektor Local Signing")
# in the user's login keychain so macOS preserves Desktop/Documents/Downloads and
# Full Disk Access permissions across local builds and updates.

CERT_NAME="Vektor Local Signing"
TMP_DIR="$(mktemp -d)"
cleanup() {
    rm -rf "$TMP_DIR"
}
trap cleanup EXIT

if security find-identity -v -p codesigning 2>/dev/null | grep -q "\"$CERT_NAME\""; then
    echo "Code signing identity '$CERT_NAME' already exists in your keychain."
    exit 0
fi

cat > "$TMP_DIR/openssl.cnf" << 'EOF'
[ req ]
default_bits       = 2048
prompt             = no
default_md         = sha256
distinguished_name = dn
x509_extensions    = v3_codesign

[ dn ]
CN = Vektor Local Signing

[ v3_codesign ]
keyUsage = critical, digitalSignature
extendedKeyUsage = critical, codeSigning
basicConstraints = critical, CA:false
EOF

openssl req -x509 -newkey rsa:2048 -nodes \
    -keyout "$TMP_DIR/key.pem" \
    -out "$TMP_DIR/cert.pem" \
    -days 3650 \
    -config "$TMP_DIR/openssl.cnf" >/dev/null 2>&1

P12_PASS="vektor-local-codesign"
openssl pkcs12 -export \
    -inkey "$TMP_DIR/key.pem" \
    -in "$TMP_DIR/cert.pem" \
    -out "$TMP_DIR/vektor.p12" \
    -passout "pass:$P12_PASS" \
    -name "$CERT_NAME" >/dev/null 2>&1

LOGIN_KC="$HOME/Library/Keychains/login.keychain-db"
security import "$TMP_DIR/vektor.p12" -k "$LOGIN_KC" -P "$P12_PASS" -T /usr/bin/codesign
echo "Marking '$CERT_NAME' as trusted for code signing (macOS may prompt for your password/Touch ID)..."
security add-trusted-cert -d -r trustRoot -p codeSign -k "$LOGIN_KC" "$TMP_DIR/cert.pem"

echo "Done! Next time you run 'bash integrations/macos/bundle_app.sh', it will automatically sign with '$CERT_NAME'."
