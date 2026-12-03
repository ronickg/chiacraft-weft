#!/usr/bin/env bash
# Turns a packed macOS game folder (tools/release/package.sh's chiacraft/) into Chiacraft.app and
# a disk image to hand out: open the .dmg, drag Chiacraft to Applications, double-click it.
#
#   tools/release/macos-app.sh <chiacraft folder> <out.dmg>
#
# The game finds its files beside its executable (assets/core, run/mods, libMoltenVK.dylib), so
# the bundle keeps that: the executable and its libraries in Contents/MacOS, everything else in
# Contents/Resources with a link of the same name in Contents/MacOS. No engine change: a game
# started from Finder (working folder /) finds run/ through those links, and writes worlds,
# settings and logs to ~/Library/Application Support/Weft as before.
#
# With SIGN_IDENTITY set (a Developer ID Application identity in a keychain; its libraries
# already signed by macos-sign.sh), the bundle and the image are signed with it, and with the
# NOTARY_* variables of macos-sign.sh the image is notarized and the ticket stapled. Without it
# the bundle is signed ad hoc, which Apple silicon needs to start it at all; macOS then asks
# once (right-click > Open, or System Settings > Privacy & Security > Open Anyway).
set -euo pipefail

src="${1:?usage: macos-app.sh <chiacraft folder> <out.dmg>}"
out="${2:?usage: macos-app.sh <chiacraft folder> <out.dmg>}"
[ -f "$src/weft" ] || { echo "no weft in $src" >&2; exit 1; }
here="$(cd "$(dirname "$0")" && pwd)"
entitlements="$here/macos/entitlements.plist"
mkdir -p "$(dirname "$out")"
out="$(cd "$(dirname "$out")" && pwd)/$(basename "$out")"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
stage="$work/Chiacraft"
app="$stage/Chiacraft.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"

# Code to MacOS, the rest to Resources with a link back, so paths beside the executable work.
for item in "$src"/* ; do
	name="$(basename "$item")"
	if [ -f "$item" ] && file -b "$item" | grep -q '^Mach-O'; then
		cp -p "$item" "$app/Contents/MacOS/$name"
	else
		cp -R -p "$item" "$app/Contents/Resources/$name"
		ln -s "../Resources/$name" "$app/Contents/MacOS/$name"
	fi
done
chmod +x "$app/Contents/MacOS/weft"

# The icon: the pixel-sharp one made beside this script (tools/release/icon), else from the
# engine's own (assets/core/icon.png; sips blurs its enlargements).
icon="$src/assets/core/icon.png"
icns="$(dirname "$0")/macos/Chiacraft.icns"
if [ -f "$icns" ]; then
	cp "$icns" "$app/Contents/Resources/Chiacraft.icns"
elif [ -f "$icon" ]; then
	set_dir="$work/Chiacraft.iconset"
	mkdir "$set_dir"
	for s in 16 32 128 256 512; do
		sips -z $s $s "$icon" --out "$set_dir/icon_${s}x${s}.png" > /dev/null
		sips -z $((s * 2)) $((s * 2)) "$icon" --out "$set_dir/icon_${s}x${s}@2x.png" > /dev/null
	done
	iconutil -c icns "$set_dir" -o "$app/Contents/Resources/Chiacraft.icns"
fi

version="${APP_VERSION:-0.1.0}"
build="${GITHUB_RUN_NUMBER:-1}"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleName</key><string>Chiacraft</string>
	<key>CFBundleDisplayName</key><string>Chiacraft</string>
	<key>CFBundleIdentifier</key><string>com.chiacraft.weft</string>
	<key>CFBundleExecutable</key><string>weft</string>
	<key>CFBundleIconFile</key><string>Chiacraft</string>
	<key>CFBundlePackageType</key><string>APPL</string>
	<key>CFBundleShortVersionString</key><string>$version</string>
	<key>CFBundleVersion</key><string>$build</string>
	<key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
	<key>LSMinimumSystemVersion</key><string>12.0</string>
	<key>LSApplicationCategoryType</key><string>public.app-category.games</string>
	<key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST

if [ -n "${SIGN_IDENTITY:-}" ]; then
	sign() { codesign --force --timestamp --options runtime --sign "$SIGN_IDENTITY" "$@"; }
	for lib in "$app"/Contents/MacOS/*.dylib; do [ ! -f "$lib" ] || sign "$lib"; done
	sign --entitlements "$entitlements" "$app"
else
	codesign --force --deep --sign - "$app"
fi
codesign --verify --deep --strict --verbose=2 "$app"

# The image: the app and a link to Applications to drag it onto.
ln -s /Applications "$stage/Applications"
rm -f "$out"
hdiutil create -volname Chiacraft -srcfolder "$stage" -fs HFS+ -format UDZO -ov "$out" > /dev/null

state="ad-hoc signed (macOS asks once before the first start)"
if [ -n "${SIGN_IDENTITY:-}" ]; then
	codesign --force --timestamp --sign "$SIGN_IDENTITY" "$out"
	state="signed (Developer ID), not notarized"
	notarize=()
	if [ -n "${NOTARY_KEY:-}" ]; then
		notarize=(--key "$NOTARY_KEY" --key-id "${NOTARY_KEY_ID:?}" --issuer "${NOTARY_ISSUER:?}")
	elif [ -n "${NOTARY_APPLE_ID:-}" ]; then
		notarize=(--apple-id "$NOTARY_APPLE_ID" --password "${NOTARY_PASSWORD:?}" --team-id "${NOTARY_TEAM_ID:?}")
	elif [ -n "${NOTARY_PROFILE:-}" ]; then
		notarize=(--keychain-profile "$NOTARY_PROFILE")
	fi
	if [ ${#notarize[@]} -gt 0 ]; then
		xcrun notarytool submit "$out" "${notarize[@]}" --wait --timeout 1h
		xcrun stapler staple "$out"
		state="signed (Developer ID) and notarized"
	fi
fi
echo "Chiacraft.app, $state: $out"
