#!/usr/bin/env bash
# Build the Nyawit API .app bundle that goes into the macOS .dmg.
#
# Usage:
#   build-app.sh <binary> <version> <output.app>
#
#   binary     : path to the built (universal) `nyawit` binary.
#   version    : bare semver, e.g. 0.8.0; a suffix such as
#                0.8.0-nyawit.1 is kept in CFBundleShortVersionString
#                and stripped for the numeric CFBundleVersion.
#   output.app : resulting bundle directory (recreated).
#
# The icon is converted from public/icon.png when sips/iconutil are
# available (the macOS release runner); elsewhere the bundle is built
# without an .icns and a warning is printed, so the bundle layout,
# Info.plist and licence files can be verified on any platform.
# Licence texts ship in Contents/Resources: the combined binary is
# GPL-3.0-or-later (Nyawit Dev contributions and
# nyawit-editor-components) with the Rustman heritage under MIT;
# see docs/LICENSE.en.md.

set -euo pipefail
umask 022

BINARY="${1:?usage: build-app.sh <binary> <version> <output.app>}"
VERSION="${2:?usage: build-app.sh <binary> <version> <output.app>}"
OUT="${3:?usage: build-app.sh <binary> <version> <output.app>}"

SCRIPT_DIR="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)"
# packaging/macos/ -> packaging/ -> repo root
ROOT_DIR="$(CDPATH= cd -- "$SCRIPT_DIR/../.." && pwd)"

for required in "$BINARY" "$ROOT_DIR/LICENSE" "$ROOT_DIR/LICENSE-MIT" \
    "$ROOT_DIR/LICENSE-GPL-3.0-or-later" \
    "$ROOT_DIR/THIRD_PARTY_NOTICES.md" "$ROOT_DIR/assets/fonts/LICENSE"; do
    if [ ! -f "$required" ]; then
        echo "error: required input not found: $required" >&2
        exit 1
    fi
done

# CFBundleVersion must be numeric (x.y.z); keep any suffix only in the
# short version string the user sees.
BUNDLE_VERSION="$(printf '%s' "$VERSION" | sed 's/[-+].*$//')"
case "$BUNDLE_VERSION" in
    [0-9]*.[0-9]*.[0-9]*) ;;
    *) echo "error: version '$VERSION' has no numeric x.y.z core" >&2; exit 1 ;;
esac

rm -rf "$OUT"
mkdir -p "$OUT/Contents/MacOS" "$OUT/Contents/Resources"
install -m 0755 "$BINARY" "$OUT/Contents/MacOS/nyawit"
install -m 0644 "$ROOT_DIR/LICENSE" "$OUT/Contents/Resources/LICENSE"
install -m 0644 "$ROOT_DIR/LICENSE-MIT" "$OUT/Contents/Resources/LICENSE-MIT"
install -m 0644 "$ROOT_DIR/LICENSE-GPL-3.0-or-later" \
    "$OUT/Contents/Resources/LICENSE-GPL-3.0-or-later"
install -m 0644 "$ROOT_DIR/THIRD_PARTY_NOTICES.md" \
    "$OUT/Contents/Resources/THIRD_PARTY_NOTICES.md"
install -m 0644 "$ROOT_DIR/assets/fonts/LICENSE" \
    "$OUT/Contents/Resources/FONT-LICENSES"

cat > "$OUT/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key>
  <string>nyawit</string>
  <key>CFBundleIdentifier</key>
  <string>io.github.nyawit-dev.nyawit</string>
  <key>CFBundleName</key>
  <string>Nyawit API</string>
  <key>CFBundleDisplayName</key>
  <string>Nyawit API</string>
  <key>CFBundleVersion</key>
  <string>${BUNDLE_VERSION}</string>
  <key>CFBundleShortVersionString</key>
  <string>${VERSION}</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleIconFile</key>
  <string>AppIcon</string>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>LSMinimumSystemVersion</key>
  <string>11.0</string>
  <key>LSApplicationCategoryType</key>
  <string>public.app-category.developer-tools</string>
  <key>NSHumanReadableCopyright</key>
  <string>GPL-3.0-or-later (Nyawit Dev) and MIT (Rustman by Animesh Chaudhri)</string>
</dict>
</plist>
EOF

if command -v sips >/dev/null 2>&1 && command -v iconutil >/dev/null 2>&1; then
    ICONSET="$(mktemp -d)/AppIcon.iconset"
    mkdir -p "$ICONSET"
    for size in 16 32 128 256 512; do
        sips -z "$size" "$size" "$ROOT_DIR/public/icon.png" \
            --out "$ICONSET/icon_${size}x${size}.png" >/dev/null
        double=$((size * 2))
        sips -z "$double" "$double" "$ROOT_DIR/public/icon.png" \
            --out "$ICONSET/icon_${size}x${size}@2x.png" >/dev/null
    done
    iconutil -c icns "$ICONSET" -o "$OUT/Contents/Resources/AppIcon.icns"
else
    echo "warning: sips/iconutil not found; bundle built without AppIcon.icns" >&2
fi

echo "Built $OUT (Nyawit API $VERSION)"
