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
#   EMU198X_SPECTRUM_ROMS
#                      Folder of Amstrad's 128K, +2, +2A, +2B and +3 ROMs, laid
#                      out as in ~/.emu198x/roms, to build in as well. Needs
#                      EMU198X_SPECTRUM_48K_ROM. Only the originals are taken.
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
roms=${EMU198X_SPECTRUM_ROMS:-}
if [[ -n $roms ]]; then
    if [[ -z $rom ]]; then
        echo "EMU198X_SPECTRUM_ROMS needs EMU198X_SPECTRUM_48K_ROM" >&2
        exit 1
    fi
    # As MAME's spec128, specpl2, specpls3 and specpl2a drivers record them, the
    # +2A, +2B and +3 chips split into their 16K halves.
    (cd "$roms" && shasum -a 1 --check --quiet) <<'SHA1' || {
4f4b11ec22326280bdb96e3baf9db4b4cb1d02c5  sinclair-zx-spectrum-128k/128-0.rom
80080644289ed93d71a1103992a154cc9802b2fa  sinclair-zx-spectrum-128k/128-1.rom
72703f9a3e734f3c23ec34c0727aae4ccbef9a91  amstrad-zx-spectrum-plus2/plus2-0.rom
de8b0d2d0379cfe7c39322a086ca6da68c7f23cb  amstrad-zx-spectrum-plus2/plus2-1.rom
e319ed08b4d53a5e421a75ea00ea02039ba6555b  amstrad-zx-spectrum-plus3/plus3-0.rom
c9969fc36095a59787554026a9adc3b87678c794  amstrad-zx-spectrum-plus3/plus3-1.rom
22e50c6ba4157a3f6a821bd9937cd26e292775c6  amstrad-zx-spectrum-plus3/plus3-2.rom
65f031caa8148a5493afe42c41f4929deab26b4e  amstrad-zx-spectrum-plus3/plus3-3.rom
62ec15a4af56cd1d206d0bd7011eac7c889a595d  amstrad-zx-spectrum-plus2b/plus3-0.rom
1a7812c383a3701e90e88d1da086efb0c033ac72  amstrad-zx-spectrum-plus2b/plus3-1.rom
8df145d10ff78f98138682ea15ebccb2874bf759  amstrad-zx-spectrum-plus2b/plus3-2.rom
be365f331942ec7ec35456b641dac56a0dbfe1f0  amstrad-zx-spectrum-plus2b/plus3-3.rom
SHA1
        echo "EMU198X_SPECTRUM_ROMS does not hold the unmodified Amstrad ROMs" >&2
        exit 1
    }
    features+=,bundled-spectrum-roms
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

echo "== notices"
# The Help menu shows these. Xcode copies the folder's files into the app.
python3 scripts/third-party-notices.py --target aarch64-apple-darwin \
    --package emu198x-apple --no-default-features --features "$features" \
    --extra packaging/notices/program.txt --extra packaging/notices/mac-app.txt \
    --output apple/Emu198x/macOS/Acknowledgements.txt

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
if [[ ! -s "$app/Contents/Resources/Acknowledgements.txt" ]]; then
    echo "the app has no acknowledgements" >&2
    exit 1
fi
built=$(plutil -extract CFBundleShortVersionString raw "$app/Contents/Info.plist")
if [[ $built != "$version" ]]; then
    echo "the app says $built, not $version" >&2
    exit 1
fi

# The ROMs ship inside the program, whole, and never as files of their own.
python3 -I - "$app" "$rom" "$roms" <<'PY'
import pathlib, sys
app, rom, roms = pathlib.Path(sys.argv[1]), sys.argv[2], sys.argv[3]
files = [path for path in app.rglob("*") if path.is_file()]
if any(path.suffix.lower() == ".rom" for path in files):
    sys.exit("the app holds a ROM file")
images = [pathlib.Path(rom)] if rom else []
if roms:
    images += [path for pattern in ("sinclair-zx-spectrum-128k/128-?.rom", "amstrad-zx-spectrum-plus*/plus*-?.rom")
               for path in pathlib.Path(roms).glob(pattern)]
    if len(images) != 13:
        sys.exit(f"expected 13 ROM images, not {len(images)}")
for path in images:
    image = path.read_bytes()
    holders = [path for path in files if image in path.read_bytes()]
    if [path.parent.name for path in holders] != ["MacOS"]:
        sys.exit(f"{path.name} should be in the program alone, but is in {holders}")
print(f"{len(images)} ROM images built in" if images else "no ROM built in: the app will ask for one")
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
# The app and everything it links may be used under either licence. The other
# emulators in this repository are GPL, so its LICENSE file is not the app's.
cp crates/emu198x-apple/LICENSE-MIT crates/emu198x-apple/LICENSE-APACHE "$work/image/"
if [[ -n $rom ]]; then
    # The ROMs are not under the program's licence.
    cat >"$work/image/ROM copyright.txt" <<'TEXT'
This app includes original Sinclair and Amstrad ZX Spectrum ROMs, unmodified.
The ROMs are not covered by the licences in the LICENSE files.

Amstrad have kindly given their permission for the redistribution of their
copyrighted material but retain that copyright.

No charge is made for the ROMs, and none may be.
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
