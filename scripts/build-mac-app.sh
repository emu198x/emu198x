#!/usr/bin/env bash

# Builds the Emu198x Spectrum Mac app and packages it as a disk image, the
# same way on a developer's Mac and in .github/workflows/mac-app.yml.
#
# Usage: scripts/build-mac-app.sh <output directory>
#   Writes Emu198x-Spectrum.dmg and Emu198x-Spectrum.dmg.sha256 there.
#
#   VERSION            Version the app reports (default: the workspace's)
#   EMU198X_SPECTRUM_48K_ROM
#                      The unmodified Sinclair 48K ROM, to build into the app.
#                      Any other image is refused. Without it, the app asks
#                      for a ROM. See decisions/test-rom-policy.md.
#   CODESIGN_IDENTITY  Developer ID Application certificate to sign with.
#                      Default: an ad-hoc signature, which runs on this Mac
#                      but which Gatekeeper refuses in a download.
#   NOTARYTOOL_KEY_FILE, NOTARYTOOL_KEY_ID, NOTARYTOOL_ISSUER
#                      App Store Connect API key. With all three, Apple
#                      notarises the app and the image, and both carry the
#                      ticket, so the first launch needs no network. Needs
#                      CODESIGN_IDENTITY.
#
# The app is Apple silicon only: the family's Intel Mac support ends with
# macOS 27.

set -euo pipefail

out=${1:?usage: scripts/build-mac-app.sh <output directory>}
root=$(cd "$(dirname "$0")/.." && pwd)
mkdir -p "$out"
out=$(cd "$out" && pwd)
cd "$root"

version=${VERSION:-$(awk -F'"' '/^\[workspace.package\]/{found=1} found && /^version/{print $2; exit}' Cargo.toml)}
identity=${CODESIGN_IDENTITY:--}
name="Emu198x Spectrum"
image="$out/Emu198x-Spectrum.dmg"

notarise=false
if [[ -n ${NOTARYTOOL_KEY_FILE:-} && -n ${NOTARYTOOL_KEY_ID:-} && -n ${NOTARYTOOL_ISSUER:-} ]]; then
    if [[ $identity == - ]]; then
        echo "notarising needs CODESIGN_IDENTITY" >&2
        exit 1
    fi
    notarise=true
elif [[ -n ${NOTARYTOOL_KEY_FILE:-}${NOTARYTOOL_KEY_ID:-}${NOTARYTOOL_ISSUER:-} ]]; then
    echo "notarising needs NOTARYTOOL_KEY_FILE, NOTARYTOOL_KEY_ID and NOTARYTOOL_ISSUER" >&2
    exit 1
fi

features=sinclair-zx-spectrum
rom=${EMU198X_SPECTRUM_48K_ROM:-}
if [[ -n $rom ]]; then
    if [[ $(shasum -a 1 "$rom" | cut -d' ' -f1) != 5ea7c2b824672e914525d1d5c419d71b84a426a2 ]]; then
        echo "EMU198X_SPECTRUM_48K_ROM is not the unmodified Sinclair 48K ROM" >&2
        exit 1
    fi
    features+=,bundled-rom
fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# Apple's answer for one file; its log explains a refusal.
notarise() {
    local result id status
    result=$(xcrun notarytool submit "$1" --key "$NOTARYTOOL_KEY_FILE" \
        --key-id "$NOTARYTOOL_KEY_ID" --issuer "$NOTARYTOOL_ISSUER" \
        --wait --timeout 1h --output-format json) || true
    id=$(jq -r '.id // empty' <<<"$result" 2>/dev/null || true)
    status=$(jq -r '.status // empty' <<<"$result" 2>/dev/null || true)
    if [[ $status != Accepted ]]; then
        echo "notarisation of $(basename "$1") ${status:-failed}: $result" >&2
        [[ -z $id ]] || xcrun notarytool log "$id" --key "$NOTARYTOOL_KEY_FILE" \
            --key-id "$NOTARYTOOL_KEY_ID" --issuer "$NOTARYTOOL_ISSUER" >&2 || true
        exit 1
    fi
    echo "Notarised $(basename "$1"): submission $id"
}

echo "== bridge"
EMU198X_APPLE_TARGETS=aarch64-apple-darwin \
    EMU198X_APPLE_FEATURES=$features \
    scripts/build-apple-xcframework.sh

echo "== $name $version"
sign=(CODE_SIGN_IDENTITY="$identity" CODE_SIGN_STYLE=Manual)
if [[ $identity != - ]]; then
    # The team is the bracketed part of the certificate's name. Without the
    # secure timestamp, or with Xcode's debugging entitlement, Apple refuses
    # to notarise.
    team=${identity##*(}
    sign+=(DEVELOPMENT_TEAM="${team%)}" OTHER_CODE_SIGN_FLAGS=--timestamp)
fi
xcodebuild -quiet -project apple/Emu198x/Emu198x.xcodeproj \
    -scheme Emu198xSpectrum -configuration Release \
    -destination 'generic/platform=macOS' -derivedDataPath "$work/xcode" \
    ARCHS=arm64 \
    MARKETING_VERSION="$version" CURRENT_PROJECT_VERSION="$version" \
    CODE_SIGN_INJECT_BASE_ENTITLEMENTS=NO "${sign[@]}" build
app="$work/xcode/Build/Products/Release/$name.app"

codesign --verify --strict --deep "$app"
details=$(codesign -dvv "$app" 2>&1)
grep -Eq 'flags=0x[0-9a-f]+\([^)]*runtime' <<<"$details" || {
    echo "the app has no hardened runtime" >&2
    exit 1
}
built=$(plutil -extract CFBundleShortVersionString raw "$app/Contents/Info.plist")
if [[ $built != "$version" ]]; then
    echo "the app says $built, not $version" >&2
    exit 1
fi

# The ROM ships inside the program, whole, and never as a file of its own.
python3 -I - "$app" "$rom" <<'PY'
import pathlib, sys
app, rom = pathlib.Path(sys.argv[1]), sys.argv[2]
files = [path for path in app.rglob("*") if path.is_file()]
if any(path.suffix.lower() == ".rom" for path in files):
    sys.exit("the app holds a ROM file")
if rom:
    image = pathlib.Path(rom).read_bytes()
    holders = [path for path in files if image in path.read_bytes()]
    if [path.parent.name for path in holders] != ["MacOS"]:
        sys.exit(f"the ROM should be in the program alone, but is in {holders}")
print("48K ROM built in" if rom else "no ROM built in: the app will ask for one")
PY

if $notarise; then
    ditto -c -k --keepParent "$app" "$work/app.zip"
    notarise "$work/app.zip"
    xcrun stapler staple -q "$app"
fi

echo "== disk image"
mkdir "$work/image"
ditto "$app" "$work/image/$name.app"
ln -s /Applications "$work/image/Applications"
cp LICENSE "$work/image/"
if [[ -n $rom ]]; then
    # The ROM is not under the program's licence.
    cat >"$work/image/ROM copyright.txt" <<'TEXT'
This app includes the Sinclair ZX Spectrum 48K ROM, unmodified. The ROM is not
covered by the licence in the LICENSE file.

Amstrad have kindly given their permission for the redistribution of their
copyrighted material but retain that copyright.

No charge is made for the ROM, and none may be.
TEXT
fi
rm -f "$image"
hdiutil create -quiet -volname "$name" -srcfolder "$work/image" \
    -fs HFS+ -format ULFO "$image"
if [[ $identity != - ]]; then
    codesign --sign "$identity" --timestamp "$image"
fi
if $notarise; then
    notarise "$image"
    xcrun stapler staple -q "$image"
    xcrun stapler validate -q "$app"
    xcrun stapler validate -q "$image"
    spctl --assess --type execute --verbose=2 "$app"
    spctl --assess --type open --context context:primary-signature --verbose=2 "$image"
fi
(cd "$out" && shasum -a 256 "$(basename "$image")" >"$(basename "$image").sha256")
echo "Built $image"
