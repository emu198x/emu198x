#!/usr/bin/env bash
# Make the files that every release archive includes, before dist runs.
#
# usage: scripts/prepare-archives.sh TARGET
#
# The names are in the workspace's dist `include`:
#   target/gtk-window/libexec              the Linux GTK window
#   target/notices/THIRD-PARTY-NOTICES.txt the licence notices of the libraries
#                                          that the emulators are built from
set -euo pipefail

target=${1:?usage: prepare-archives.sh TARGET}
bash scripts/build-gtk-window.sh "$target"

notices=(--target "$target" --extra packaging/notices/program.txt
  --output target/notices/THIRD-PARTY-NOTICES.txt)
if [[ -x target/gtk-window/libexec/emu198x-gtk-window ]]; then
  # The window is a program of its own, with its own libraries.
  version=$(awk -F= '/^window_version=/ { print $2 }' scripts/build-gtk-window.sh)
  for window in "${CARGO_HOME:-$HOME/.cargo}"/registry/src/*/"emu198x-gtk-window-$version"; do
    notices+=(--manifest "$window/Cargo.toml")
  done
fi
python3 scripts/third-party-notices.py "${notices[@]}"
