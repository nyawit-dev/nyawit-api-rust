#!/usr/bin/env bash
# Build a Debian .deb for Nyawit API from an already-built release binary.
#
# Usage:
#   build-deb.sh <binary> <version> <deb-arch> <output.deb>
#
#   binary   : path to a built `nyawit` binary (ideally built with
#              `--no-default-features`, see Cargo.toml: the package manager
#              owns /usr/bin/nyawit and must be the only updater).
#   version  : bare semver, e.g. 0.4.1 (validated by the release workflow).
#   deb-arch : Debian architecture name, amd64 or arm64.
#   output   : resulting .deb path.
#
# The desktop file and icon are taken from this repo; no network or extra
# tooling beyond dpkg-deb, install, du and a POSIX shell is required.

set -euo pipefail

BINARY="${1:?usage: build-deb.sh <binary> <version> <deb-arch> <output.deb>}"
VERSION="${2:?usage: build-deb.sh <binary> <version> <deb-arch> <output.deb>}"
DEB_ARCH="${3:?usage: build-deb.sh <binary> <version> <deb-arch> <output.deb>}"
OUT="${4:?usage: build-deb.sh <binary> <version> <deb-arch> <output.deb>}"

APP_ID="io.github.nyawit-dev.nyawit"
SCRIPT_DIR="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)"
# packaging/linux/deb/ -> packaging/linux/ -> packaging/ -> repo root
ROOT_DIR="$(CDPATH= cd -- "$SCRIPT_DIR/../../.." && pwd)"
DESKTOP="$SCRIPT_DIR/../$APP_ID.desktop"
ICON="$ROOT_DIR/public/icon.png"

for required in "$BINARY" "$DESKTOP" "$ICON"; do
    if [ ! -f "$required" ]; then
        echo "error: required input not found: $required" >&2
        exit 1
    fi
done

command -v dpkg-deb >/dev/null 2>&1 || {
    echo "error: dpkg-deb is required to build a .deb" >&2
    exit 1
}

STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT

PKG="$STAGE/nyawit"
mkdir -p \
    "$PKG/DEBIAN" \
    "$PKG/usr/bin" \
    "$PKG/usr/share/applications" \
    "$PKG/usr/share/icons/hicolor/256x256/apps"

install -m 0755 "$BINARY" "$PKG/usr/bin/nyawit"
install -m 0644 "$DESKTOP" "$PKG/usr/share/applications/$APP_ID.desktop"
# A single hicolor 256x256 icon is enough: desktops scale it as needed and
# this avoids a hard dependency on ImageMagick in the release runner.
install -m 0644 "$ICON" "$PKG/usr/share/icons/hicolor/256x256/apps/$APP_ID.png"

INSTALLED_SIZE="$(du -sk "$PKG" | cut -f1)"

cat > "$PKG/DEBIAN/control" <<CONTROL
Package: nyawit
Version: $VERSION
Section: development
Priority: optional
Architecture: $DEB_ARCH
Installed-Size: $INSTALLED_SIZE
Maintainer: Nyawit Dev <nyawit-dev@users.noreply.github.com>
Homepage: https://github.com/nyawit-dev/nyawit-api-rust
Description: Native API testing tool built with Rust and iced
 Nyawit API is a pure-Rust native API testing tool built with iced.
 It is a fork of Rustman by Animesh Chaudhri (MIT).
CONTROL

# Refresh desktop/icon caches after install/removal. Guarded: the underlying
# utilities come from optional packages and may not be present.
cat > "$PKG/DEBIAN/postinst" <<'POSTINST'
#!/bin/sh
set -e
command -v update-desktop-database >/dev/null 2>&1 &&
    update-desktop-database /usr/share/applications >/dev/null 2>&1 || true
command -v gtk-update-icon-cache >/dev/null 2>&1 &&
    gtk-update-icon-cache -f -t /usr/share/icons/hicolor >/dev/null 2>&1 || true
exit 0
POSTINST

cat > "$PKG/DEBIAN/postrm" <<'POSTRM'
#!/bin/sh
set -e
command -v update-desktop-database >/dev/null 2>&1 &&
    update-desktop-database /usr/share/applications >/dev/null 2>&1 || true
command -v gtk-update-icon-cache >/dev/null 2>&1 &&
    gtk-update-icon-cache -f -t /usr/share/icons/hicolor >/dev/null 2>&1 || true
exit 0
POSTRM

chmod 0755 "$PKG/DEBIAN/postinst" "$PKG/DEBIAN/postrm"

mkdir -p "$(dirname -- "$OUT")"
dpkg-deb --build --root-owner-group "$PKG" "$OUT"
echo "Built $OUT (nyawit $VERSION, $DEB_ARCH)"
