#!/usr/bin/env bash

set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "${repo_root}"

usage() {
    cat <<'USAGE'
Usage: scripts/verify-amiga-regressions.sh

Runs the bounded, hermetic Amiga regression set used by the accuracy-closure
runner. The set comprises the declared library packages plus named integration
tests for arbitration, disk DMA and persistence, incremental blitting,
inspection, runtime lifecycle, interrupt snapshots, and catalogue structure.
USAGE
}

if (($# == 1)); then
    case "$1" in
        --help|-h)
            usage
            exit 0
            ;;
        *)
            echo "error: unknown option: $1" >&2
            usage >&2
            exit 2
            ;;
    esac
elif (($# > 1)); then
    echo "error: unexpected arguments: $*" >&2
    usage >&2
    exit 2
fi

run_group() {
    local description="$1"
    shift
    printf '\n== %s ==\n' "${description}"
    "$@"
}

# Cargo tests workspace packages by name. Denise now comes from crates.io,
# so run its library tests from the exact sources that this workspace resolves.
denise_manifests="$(
    cargo metadata --locked --format-version 1 | python3 -c '
import json
import sys

packages = json.load(sys.stdin)["packages"]
for variant in ("ocs", "ecs", "aga"):
    name = f"emu198x-commodore-denise-{variant}"
    matches = [package for package in packages if package["name"] == name]
    if len(matches) != 1 or not (matches[0]["source"] or "").startswith("registry+"):
        sys.exit(f"expected one published package for {name}")
    print(matches[0]["manifest_path"])
'
)"
while IFS= read -r manifest; do
    chip="$(basename "$(dirname "${manifest}")")"
    run_group "${chip} library regressions" \
        cargo test --locked --lib --manifest-path "${manifest}" \
            --target-dir "${CARGO_TARGET_DIR:-${repo_root}/target}/amiga-denise"
done <<< "${denise_manifests}"

run_group "Amiga library regressions" \
    cargo test --locked --lib \
        -p common-commodore-amiga \
        -p motorola-68k-common \
        -p motorola-68000 \
        -p motorola-68010 \
        -p motorola-68020 \
        -p motorola-68030 \
        -p motorola-68040 \
        -p emu198x-commodore-agnus-ocs \
        -p emu198x-commodore-agnus-ecs \
        -p emu198x-commodore-agnus-aga \
        -p emu198x-commodore-paula-8364 \
        -p emu198x-commodore-amiga-autoconfig \
        -p emu198x-commodore-gary \
        -p emu198x-commodore-gayle \
        -p emu198x-peripheral-commodore-amiga-floppy \
        -p emu198x-peripheral-commodore-amiga-keyboard \
        -p common-commodore-amiga-ocs \
        -p machine-commodore-amiga-a1000-pal \
        -p machine-commodore-amiga-a1000-ntsc \
        -p machine-commodore-amiga-a500-rev5-pal \
        -p machine-commodore-amiga-a500-rev5-ntsc \
        -p machine-commodore-amiga-a500-rev6a-pal \
        -p machine-commodore-amiga-a500-rev6a-ntsc \
        -p machine-commodore-amiga-a2000cr-rev6-pal \
        -p machine-commodore-amiga-a2000cr-rev6-ntsc \
        -p common-commodore-amiga-ecs \
        -p machine-commodore-amiga-a500-plus-pal \
        -p machine-commodore-amiga-a500-plus-ntsc \
        -p machine-commodore-amiga-a600-pal \
        -p machine-commodore-amiga-a600-ntsc \
        -p common-commodore-amiga-aga \
        -p machine-commodore-amiga-a1200-pal \
        -p machine-commodore-amiga-a1200-ntsc \
        -p runtime-commodore-amiga

run_group "Agnus arbitration and blitter integrations" \
    cargo test --locked -p emu198x-commodore-agnus-ocs \
        --test arbitration \
        --test blitter \
        --test blitter_startup

run_group "Paula disk integration" \
    cargo test --locked -p emu198x-commodore-paula-8364 --test disk

run_group "Floppy mechanism and MFM integrations" \
    cargo test --locked -p emu198x-peripheral-commodore-amiga-floppy \
        --test drive_state \
        --test mfm_adf

run_group "OCS machine arbitration, disk and blitter integrations" \
    cargo test --locked -p common-commodore-amiga-ocs \
        --test chip_bus_arbitration \
        --test disk_dma_arbitration \
        --test dsk_write_back \
        --test blitter_register_writes \
        --test incremental_blitter

run_group "ECS machine incremental-blitter integration" \
    cargo test --locked -p common-commodore-amiga-ecs --test incremental_blitter

run_group "AGA machine incremental-blitter integration" \
    cargo test --locked -p common-commodore-amiga-aga --test incremental_blitter

run_group "Amiga runtime integrations" \
    cargo test --locked -p runtime-commodore-amiga \
        --test dsk_writable_mount \
        --test queries \
        --test a1200_interrupt_snapshot \
        --test lifecycle

run_group "Amiga catalogue manifest contract" \
    cargo test --locked -p emu198x-catalogue --test amiga_manifest
