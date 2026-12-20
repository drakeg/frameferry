#!/usr/bin/env bash
# Notarize and staple a signed FrameFerry.app, then zip it for release.
#   APPLE_ID=... APPLE_TEAM_ID=... APPLE_APP_PASSWORD=... packaging/macos/notarize.sh dist/FrameFerry.app out.zip
# The app must already be signed with a Developer ID identity (SIGN_ID=... build-app.sh).
set -euo pipefail
APP="$1"; OUT="$2"
: "${APPLE_ID:?}" "${APPLE_TEAM_ID:?}" "${APPLE_APP_PASSWORD:?}"
ditto -c -k --keepParent "$APP" "$OUT.submit.zip"
xcrun notarytool submit "$OUT.submit.zip" --apple-id "$APPLE_ID" --team-id "$APPLE_TEAM_ID" \
  --password "$APPLE_APP_PASSWORD" --wait --timeout 30m
rm -f "$OUT.submit.zip"
xcrun stapler staple "$APP"
spctl --assess --type execute -v "$APP"
ditto -c -k --keepParent "$APP" "$OUT"
echo "notarized $OUT"
