#!/usr/bin/env bash
# The CPUI executable uses system fonts and the desktop's X11 or Wayland session.
set -euo pipefail
cd "$(dirname "$0")/../.."
version=$(cargo metadata --locked --no-deps --format-version 1 | python3 -c 'import json,sys;print(next(p["version"] for p in json.load(sys.stdin)["packages"] if p["name"]=="arco-desktop"))')
target=${CARGO_TARGET_DIR:-target}
out="$target/desktop-bundle"
mkdir -p "$out"/{deb,appimage}
tmp=$(mktemp -d "$out/linux.XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
root="$tmp/Arco.AppDir"
test "$(uname -m)" = x86_64
install -Dm755 "$target/release/arco-desktop" "$root/usr/bin/arco-desktop"
node apps/desktop/bundle-deskdive.mjs "$root/usr/share/arco" linux-x86_64
install -Dm644 apps/desktop/icons/128x128.png "$root/usr/share/icons/hicolor/128x128/apps/arco.png"
mkdir -p "$root/usr/share/applications" "$tmp/deb/DEBIAN"
cat > "$root/usr/share/applications/arco.desktop" <<'DESKTOP'
[Desktop Entry]
Type=Application
Name=Arco
Exec=arco-desktop
Icon=arco
Terminal=false
Categories=Development;
StartupWMClass=io.github.eveningstudy.arco
DESKTOP
cp -a "$root/usr" "$tmp/deb/"
cat > "$tmp/deb/DEBIAN/control" <<CONTROL
Package: arco
Version: $version
Section: devel
Priority: optional
Architecture: amd64
Maintainer: Arco contributors <noreply@users.noreply.github.com>
Depends: libc6, libgcc-s1, libssl3, libfontconfig1, libxkbcommon0, libxkbcommon-x11-0, libxcb1, libx11-6, libxcursor1, libxi6, libxrandr2
Recommends: xdg-utils, fonts-dejavu-core, zenity
Description: Arco native desktop for coding conversations
CONTROL
dpkg-deb --root-owner-group --build "$tmp/deb" "$out/deb/Arco.deb"
cp "$root/usr/share/applications/arco.desktop" "$root/"
cp "$root/usr/share/icons/hicolor/128x128/apps/arco.png" "$root/"
cat > "$root/AppRun" <<'APP'
#!/bin/sh
set -eu
exec "${APPDIR:?}/usr/bin/arco-desktop" "$@"
APP
chmod 755 "$root/AppRun"
runtime=${ARCO_APPIMAGE_RUNTIME:-$tmp/runtime}
if [[ -z "${ARCO_APPIMAGE_RUNTIME:-}" ]]; then
  curl --fail --location --retry 3 --header 'Accept: application/octet-stream' \
    https://api.github.com/repos/AppImage/type2-runtime/releases/assets/657374641 -o "$runtime"
fi
echo "617aa77314d57c8b8e4fae9c3f0b35af7b30d5529cb69e98f64f92510ed98a46  $runtime" | sha256sum -c -
mksquashfs "$root" "$tmp/root.squashfs" -noappend -all-root -comp gzip -no-progress
cat "$runtime" "$tmp/root.squashfs" > "$out/appimage/Arco.AppImage"
chmod 755 "$out/appimage/Arco.AppImage"
