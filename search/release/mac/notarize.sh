#!/bin/bash
# Use an ephemeral keychain on a fresh macOS runner. Never print credentials.
set -euo pipefail
umask 077
: "$MAC_P12_BASE64" "$MAC_P12_PASSWORD" "$APPLE_TEAM_ID" "$APPLE_ID" "$APPLE_APP_PASSWORD"
[[ -n "$MAC_P12_BASE64" && -n "$MAC_P12_PASSWORD" && -n "$APPLE_ID" && -n "$APPLE_APP_PASSWORD" && "$APPLE_TEAM_ID" =~ ^[A-Z0-9]{10}$ ]] ||
    { echo "Complete the macos-signing environment settings first." >&2; exit 2; }
app="$1"
test -d "$app/Contents"
tmp=$(mktemp -d "$RUNNER_TEMP/signing.XXXXXXXX")
kc="$tmp/build.keychain-db"
pass=$(openssl rand -hex 32)
cleanup() {
    rm -f "$tmp/identity.p12"
    security delete-keychain "$kc" >/dev/null 2>&1 || true
}
trap cleanup EXIT
printf '%s' "$MAC_P12_BASE64" | base64 -D > "$tmp/identity.p12"
unset MAC_P12_BASE64
security create-keychain -p "$pass" "$kc"
security set-keychain-settings -lut 1800 "$kc"
security unlock-keychain -p "$pass" "$kc"
security import "$tmp/identity.p12" -k "$kc" -P "$MAC_P12_PASSWORD" -T /usr/bin/codesign -T /usr/bin/security
rm -f "$tmp/identity.p12"
unset MAC_P12_PASSWORD
security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$pass" "$kc" >/dev/null
security list-keychains -d user -s "$kc"
identity=$(security find-identity -v -p codesigning "$kc" | awk -v team="($APPLE_TEAM_ID)" '/Developer ID Application:/ && index($0, team) {print $2}')
[[ "$identity" =~ ^[0-9A-Fa-f]{40}$ ]] || { echo "Expected one matching Developer ID Application identity."; exit 1; }
xcrun notarytool store-credentials ShayFind --keychain "$kc" --apple-id "$APPLE_ID" \
    --team-id "$APPLE_TEAM_ID" --password "$APPLE_APP_PASSWORD"
unset APPLE_ID APPLE_APP_PASSWORD
python3 search/release/mac/sign.py "$app" "$identity"
codesign -dv --verbose=4 "$app" 2>&1 | grep -Fx "TeamIdentifier=$APPLE_TEAM_ID"
ditto -c -k --keepParent "$app" "$tmp/submit.zip"
xcrun notarytool submit "$tmp/submit.zip" --keychain-profile ShayFind --keychain "$kc" \
    --wait --timeout 25m --output-format json > "$tmp/notary.json"
status=$(plutil -extract status raw "$tmp/notary.json")
if [[ "$status" != Accepted ]]; then
    submission=$(plutil -extract id raw "$tmp/notary.json")
    echo "Apple returned $status for submission $submission. Check notarytool log."
    exit 1
fi
xcrun stapler staple "$app"
xcrun stapler validate "$app"
codesign --verify --deep --strict "$app"
spctl --assess --type execute --verbose "$app"
mkdir release
ditto -c -k --keepParent "$app" release/ShayFind-macOS-arm64.zip
(cd release && shasum -a 256 ShayFind-macOS-arm64.zip > ShayFind-macOS-arm64.zip.sha256)
