#!/usr/bin/env bash
# Only called on a tag. No credentials are needed for an ad hoc build.
set -euo pipefail
if [[ -z ${MAC_CERTIFICATE:-} ]]; then exec scripts/package.sh; fi
: "${MAC_CERTIFICATE_PASSWORD:?}" "${SIGN_IDENTITY:?}"
tmp=$(mktemp -d)
keychain=$tmp/release.keychain-db
password=$(openssl rand -hex 24)
trap 'security delete-keychain "$keychain" || true; rm -rf "$tmp"' EXIT
printf %s "$MAC_CERTIFICATE" | base64 -D > "$tmp/cert.p12"
security create-keychain -p "$password" "$keychain"
security unlock-keychain -p "$password" "$keychain"
security import "$tmp/cert.p12" -k "$keychain" -P "$MAC_CERTIFICATE_PASSWORD" -T /usr/bin/codesign
security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$password" "$keychain"
security list-keychains -d user -s "$keychain" "$HOME/Library/Keychains/login.keychain-db"
scripts/package.sh
if [[ -n ${APPLE_API_KEY:-} ]]; then
  : "${APPLE_API_KEY_ID:?}" "${APPLE_API_ISSUER:?}"
  printf %s "$APPLE_API_KEY" | base64 -D > "$tmp/key.p8"
  xcrun notarytool submit out/*.dmg --key "$tmp/key.p8" --key-id "$APPLE_API_KEY_ID" \
    --issuer "$APPLE_API_ISSUER" --wait --output-format json > "$tmp/result.json"
  jq -e '.status == "Accepted"' "$tmp/result.json"
  xcrun stapler staple out/*.dmg
fi
