#!/usr/bin/env bash
# Build the native app bundle on the same Mac that compiled the executable.
set -euo pipefail
cd "$(dirname "$0")/../.."
version=$(cargo metadata --locked --no-deps --format-version 1 | python3 -c 'import json,sys; print(next(p["version"] for p in json.load(sys.stdin)["packages"] if p["name"]=="arco-desktop"))')
target=${CARGO_TARGET_DIR:-target}
mkdir -p "$target/desktop-bundle"/{macos,dmg}
out=$(cd "$target/desktop-bundle" && pwd)
tmp=$(mktemp -d "$out/stage.XXXXXXXX")
identity=${APPLE_SIGNING_IDENTITY:--}
keychain=""
cleanup() {
  if [[ -n "$keychain" ]]; then security delete-keychain "$keychain"; fi
  rm -rf -- "$tmp"
}
trap cleanup EXIT
app="$tmp/Arco.app"
mkdir -p "$app/Contents/"{MacOS,Resources}
install -m 755 "$target/release/arco-desktop" "$app/Contents/MacOS/arco-desktop"
cp apps/desktop/icons/icon.icns "$app/Contents/Resources/"
node apps/desktop/bundle-deskdive.mjs "$app/Contents/Resources"
python3 - "$app" "$version" <<'PY'
from pathlib import Path
import plistlib, sys
info = plistlib.loads(Path("apps/desktop/Info.plist").read_bytes())
info.update(CFBundleName="Arco", CFBundleDisplayName="Arco", CFBundleExecutable="arco-desktop",
            CFBundleIdentifier="io.github.eveningstudy.arco", CFBundlePackageType="APPL",
            CFBundleShortVersionString=sys.argv[2], CFBundleVersion=sys.argv[2],
            CFBundleIconFile="icon.icns", NSHighResolutionCapable=True,
            NSPrincipalClass="NSApplication", LSMinimumSystemVersion="11.0")
(Path(sys.argv[1]) / "Contents/Info.plist").write_bytes(plistlib.dumps(info))
PY
if [[ -n "${APPLE_CERTIFICATE:-}" && "$identity" != "-" ]]; then
  keychain="$(cd "$tmp" && pwd)/signing.keychain-db"
  pass=$(openssl rand -hex 24)
  security create-keychain -p "$pass" "$keychain"
  security unlock-keychain -p "$pass" "$keychain"
  printf '%s' "$APPLE_CERTIFICATE" | base64 -D > "$tmp/cert.p12"
  security import "$tmp/cert.p12" -k "$keychain" -P "${APPLE_CERTIFICATE_PASSWORD:-}" -T /usr/bin/codesign
  security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$pass" "$keychain"
fi
sign() {
  if [[ "$identity" == "-" ]]; then
    codesign --force --sign - "$@"
  elif [[ -n "$keychain" ]]; then
    codesign --force --timestamp --options runtime --keychain "$keychain" --sign "$identity" "$@"
  else
    codesign --force --timestamp --options runtime --sign "$identity" "$@"
  fi
}
notarize() {
  xcrun notarytool submit "$1" --apple-id "$APPLE_ID" --team-id "$APPLE_TEAM_ID" --password "$APPLE_PASSWORD" --wait
  xcrun stapler staple "$2"
  xcrun stapler validate "$2"
}
sign --entitlements apps/desktop/Entitlements.plist "$app"
if [[ "${ARCO_VERIFY_NOTARIZATION:-}" == true ]]; then
  ditto -c -k --keepParent "$app" "$tmp/Arco.zip"
  notarize "$tmp/Arco.zip" "$app"
fi
codesign --verify --strict "$app"
mkdir "$tmp/volume"
ditto "$app" "$tmp/volume/Arco.app"
ln -s /Applications "$tmp/volume/Applications"
dmg="$out/dmg/Arco.dmg"
hdiutil create -ov -fs HFS+ -format UDZO -volname Arco -srcfolder "$tmp/volume" "$dmg"
if [[ "$identity" != "-" ]]; then sign "$dmg"; fi
if [[ "${ARCO_VERIFY_NOTARIZATION:-}" == true ]]; then notarize "$dmg" "$dmg"; fi
hdiutil verify "$dmg"
if [[ -d "$out/macos/Arco.app" ]]; then mv "$out/macos/Arco.app" "$tmp/previous.app"; fi
mv "$app" "$out/macos/"
tar -C "$out/macos" -czf "$out/macos/Arco.app.tar.gz" Arco.app
