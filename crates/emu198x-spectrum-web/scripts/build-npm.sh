#!/usr/bin/env bash
# Build the npm package for @emu198x/zx-spectrum.
#
# Two things this does that `wasm-pack build` alone does not:
#
# 1. Embeds the 48K ROM. The crate builds without it by default so this
#    repository carries no firmware; only the published package does. See
#    decisions/test-rom-policy.md
#    § Firmware in a published browser build.
#
# 2. Renames the package. wasm-pack derives the name from the crate, so
#    `--scope emu198x` emits `@emu198x/emu198x-spectrum-web` — the stutter
#    the 198x family's decision *Published crates carry their org as a prefix* (private), § "Scoped registries", calls the tool's
#    default rather than a decision. The scope already carries the
#    provenance; the name does not repeat it.
set -euo pipefail

crate_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
publish=0
if [ "${1:-}" = "--publish" ]; then
  publish=1
  shift
fi

if [ "$#" -ne 0 ]; then
  echo "usage: build-npm.sh [--publish]" >&2
  exit 1
fi

# The release workflow supplies the version from the qualified tag. Local
# builds can use the workspace version already written by wasm-pack.
release_version="${EMU198X_NPM_RELEASE_VERSION:-}"
if [ "$publish" -eq 1 ] || [ -n "$release_version" ]; then
  if ! [[ "$release_version" =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]]; then
    echo "error: EMU198X_NPM_RELEASE_VERSION must be the release version (X.Y.Z)" >&2
    exit 1
  fi
fi

package_name="$(python3 - "$crate_dir/Cargo.toml" <<'META'
import re, sys
text = open(sys.argv[1]).read()
parts = text.split("[package.metadata.npm]", 1)
if len(parts) < 2:
    sys.exit("Cargo.toml has no [package.metadata.npm] section")
body = re.split(r"\n\[", parts[1], maxsplit=1)[0]
found = re.search(r'^name\s*=\s*"([^"]+)"', body, re.M)
if not found:
    sys.exit("[package.metadata.npm] has no name")
print(found.group(1))
META
)"

rom="${EMU198X_SPECTRUM_48K_ROM:-$HOME/.emu198x/roms/sinclair-zx-spectrum-48k/48.rom}"

if [ ! -f "$rom" ]; then
  echo "error: no 48K ROM at $rom" >&2
  echo "Set EMU198X_SPECTRUM_48K_ROM to the unmodified Sinclair 48K image." >&2
  exit 1
fi

# Only the genuine image, byte for byte. The permission this package relies on
# requires the copyright messages to be unaltered, and a patched 48K ROM is the
# right size, compiles and boots, so size alone let one through: every version
# up to 0.4.0 shipped an image with 272 changed bytes in the spare area. The
# check is the web player's, so the two published artifacts accept exactly the
# same image. It runs before wasm-pack so a refusal costs nothing.
repo_root="$(cd "$crate_dir/../.." && pwd)"
EMU198X_SPECTRUM_48K_ROM="$rom" \
  GUARD="$repo_root/web-player/bundled-firmware.mjs" \
  node --input-type=module -e '
const {pathToFileURL} = await import("node:url");
const {spectrum48kRom} = await import(pathToFileURL(process.env.GUARD).href);
try { spectrum48kRom(); } catch (error) { console.error("error: " + error.message); process.exit(1); }
'

cd "$crate_dir"
EMU198X_SPECTRUM_48K_ROM="$rom" \
  wasm-pack build --target web --release --out-dir pkg --scope emu198x \
  -- --features bundled-rom

python3 - "$package_name" "$release_version" <<'PY'
import json, sys
name, version = sys.argv[1], sys.argv[2]
path = "pkg/package.json"
with open(path) as f:
    pkg = json.load(f)
pkg["name"] = name
if version:
    pkg["version"] = version

# The crate is MIT OR Apache-2.0 and wasm-pack copies that through, but this
# artifact is not: it also contains the Sinclair 48K ROM, which is copyright
# Amstrad and redistributed by permission, not relicensed. Leaving a bare
# SPDX id here tells every licence scanner the firmware is too, which is a
# false statement that tooling then acts on. npm's own escape hatch for a
# package that is not one licence is to point at the file that explains it.
pkg["license"] = "SEE LICENSE IN README.md"

# npm always publishes the README, but naming it makes the intent visible to
# anyone reading this manifest and stops a future `files` edit dropping the
# acknowledgement Amstrad asked for.
files = pkg.get("files", [])
if "README.md" not in files:
    files.append("README.md")
pkg["files"] = files
with open(path, "w") as f:
    json.dump(pkg, f, indent=2)
    f.write("\n")
print(f'{name}@{pkg["version"]}')
PY

echo "built $(du -h pkg/*_bg.wasm | cut -f1) of wasm in $crate_dir/pkg"

# Publishing from here rather than leaving a `cd pkg && npm publish` for a
# person to get right. The crate directory has no package.json, so running npm
# in the obvious place does nothing useful and explains little about why.
if [ "$publish" -eq 1 ]; then
  if [ ! -f pkg/package.json ] || [ ! -f pkg/README.md ]; then
    echo "error: pkg/ is missing package.json or README.md; not publishing" >&2
    exit 1
  fi

  cd pkg
  # Already there? Say so and stop. npm would refuse anyway, but with an error
  # that fails a workflow running on every push — and "this version is already
  # published" is a normal outcome for a reconciling job, not a fault.
  if npm view "$package_name@$release_version" version >/dev/null 2>&1; then
    echo "already published: $package_name@$release_version"
    exit 0
  fi

  # --access public because a scoped package defaults to restricted, and a
  # restricted publish looks identical in the output until an install fails.
  npm publish --access public

  # Then wait for the registry to serve it. A new package's first version can
  # take minutes to appear, and "is it there yet" is a question this should
  # answer rather than a person refreshing a page.
  echo "waiting for $package_name@$release_version to be served..."
  for _ in $(seq 1 60); do
    if npm view "$package_name@$release_version" version >/dev/null 2>&1; then
      echo "live: $package_name@$release_version"
      exit 0
    fi
    sleep 10
  done
  echo "warning: publish reported success but the registry is not serving it yet." >&2
  echo "Usually propagation. Confirm with: npm view $package_name versions" >&2
fi
