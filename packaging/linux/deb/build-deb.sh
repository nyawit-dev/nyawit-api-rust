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
# dpkg-deb refuses a control directory outside 0755-0775; a restrictive
# caller umask (e.g. 027) must not break the package build.
umask 022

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

# Fail on a malformed version/arch here, with a readable message, rather
# than producing a .deb dpkg refuses (or worse, one it accepts wrongly).
case "$VERSION" in
    *[!0-9A-Za-z.+~-]*|'')
        echo "error: version '$VERSION' is not a Debian version" >&2; exit 1 ;;
esac
case "$DEB_ARCH" in
    amd64|arm64) ;;
    *) echo "error: deb-arch must be amd64 or arm64, got '$DEB_ARCH'" >&2; exit 1 ;;
esac
# The binary must be an ELF executable; packaging a text file or a script
# by mistake would otherwise ship silently.
if [ "$(head -c 4 "$BINARY" 2>/dev/null | od -An -tx1 | tr -d ' \n')" != "7f454c46" ]; then
    echo "error: $BINARY is not an ELF binary" >&2
    exit 1
fi

for required in "$BINARY" "$DESKTOP" "$ICON" \
    "$ROOT_DIR/LICENSE" "$ROOT_DIR/LICENSE-MIT" \
    "$ROOT_DIR/LICENSE-GPL-3.0-or-later" \
    "$ROOT_DIR/THIRD_PARTY_NOTICES.md" "$ROOT_DIR/assets/fonts/LICENSE"; do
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
    "$PKG/usr/share/icons/hicolor/256x256/apps" \
    "$PKG/usr/share/doc/nyawit"

install -m 0755 "$BINARY" "$PKG/usr/bin/nyawit"
install -m 0644 "$DESKTOP" "$PKG/usr/share/applications/$APP_ID.desktop"
# A single hicolor 256x256 icon is enough: desktops scale it as needed and
# this avoids a hard dependency on ImageMagick in the release runner.
install -m 0644 "$ICON" "$PKG/usr/share/icons/hicolor/256x256/apps/$APP_ID.png"
# Licence texts ship inside the package: the combined binary is
# GPL-3.0-or-later (Nyawit Dev contributions and nyawit-editor-components)
# with the Rustman heritage under MIT; see docs/LICENSE.en.md.
install -m 0644 "$ROOT_DIR/LICENSE" "$PKG/usr/share/doc/nyawit/LICENSE"
install -m 0644 "$ROOT_DIR/LICENSE-MIT" "$PKG/usr/share/doc/nyawit/LICENSE-MIT"
install -m 0644 "$ROOT_DIR/LICENSE-GPL-3.0-or-later" \
    "$PKG/usr/share/doc/nyawit/LICENSE-GPL-3.0-or-later"
# Third-party notices (Lucide ISC/Feather MIT, font licences) ship
# with the binary, as those licences require.
install -m 0644 "$ROOT_DIR/THIRD_PARTY_NOTICES.md" \
    "$PKG/usr/share/doc/nyawit/THIRD_PARTY_NOTICES.md"
install -m 0644 "$ROOT_DIR/assets/fonts/LICENSE" \
    "$PKG/usr/share/doc/nyawit/FONT-LICENSES"
cat > "$PKG/usr/share/doc/nyawit/copyright" <<COPYRIGHT
Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/
Upstream-Name: Nyawit API
Source: https://github.com/nyawit-dev/nyawit-api-rust

Files: *
Copyright: Nyawit Dev; Rustman heritage (c) 2026 Animesh Chaudhri
License: GPL-3.0-or-later AND MIT
 Nyawit Dev contributions are licensed under GPL-3.0-or-later; the
 Rustman heritage remains MIT. The full texts are in LICENSE,
 LICENSE-MIT, and LICENSE-GPL-3.0-or-later in this directory.
COPYRIGHT

INSTALLED_SIZE="$(du -sk "$PKG" | cut -f1)"

cat > "$PKG/DEBIAN/control" <<CONTROL
Package: nyawit
Version: $VERSION
Section: development
Priority: optional
Architecture: $DEB_ARCH
Installed-Size: $INSTALLED_SIZE
Depends: libc6, libgcc-s1, libxkbcommon0, libxkbcommon-x11-0, libx11-6, libxcb1, libxcb-xkb1, libxi6, libdbus-1-3
Recommends: libvulkan1 | libgl1
Maintainer: Nyawit Dev <nyawit-dev@users.noreply.github.com>
Homepage: https://github.com/nyawit-dev/nyawit-api-rust
Description: Native API testing tool built with Rust and iced
 Nyawit API is a pure-Rust native API testing tool built with iced.
 It is a fork of Rustman by Animesh Chaudhri. Nyawit Dev contributions
 are GPL-3.0-or-later; the Rustman heritage stays MIT (see
 /usr/share/doc/nyawit/LICENSE). This package build has no in-app
 updater: the package manager delivers updates and rollback.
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
