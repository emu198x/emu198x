#!/usr/bin/env python3
"""Write the licence notices of the outside libraries a build contains.

The MIT, BSD and Apache licences ask for their notice to travel with a binary.
This reads them from the libraries' own source packages, so a dependency update
needs no change here. It fails if a library offers no notice.

usage: third-party-notices.py --target TRIPLE --output FILE
           [--package NAME] [--features LIST] [--no-default-features]
           [--manifest CARGO_TOML]... [--extra FILE]...

--manifest adds another crate's own dependencies, such as the Linux window's.
--extra appends a file, for notices that aren't a crate's.
"""

import argparse
import json
import os
import re
import subprocess
import sys

NOTICE = re.compile(r"^(licen[cs]e|copying|copyright|notice|unlicense)", re.I)
FAMILY = re.compile(r"^[a-z]+198x(-|$)")
# Notices for projects whose packages leave them out, by repository.
KEPT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../packaging/notices")
LEFT_OUT = {
    "madsmtm/objc2": "objc2.txt",
    "aclysma/profiling": "profiling.txt",
    "gfx-rs/rspirv": "rspirv.txt",
    "gilrs-project/gilrs": "gilrs.txt",
    "rustaudio/sample": "dasp.txt",
    "sheldon/rust-dispatch": "dispatch.txt",
}


def cargo(*arguments):
    return subprocess.run(
        ["cargo", *arguments], check=True, stdout=subprocess.PIPE, encoding="utf-8"
    ).stdout


def linked(manifest, options):
    """The packages that `manifest` links for the target, as (name, version)."""
    tree = cargo(
        "tree", "--locked", "--manifest-path", manifest, "--target", options.target,
        "--edges", "normal", "--prefix", "none", "--format", "{p}", *options.select,
    )
    return {tuple(line.split()[:2]) for line in tree.splitlines() if line.strip()}


def notices(package):
    """The package's notice files. Given a choice of licences, take MIT."""
    folder = os.path.dirname(package["manifest_path"])
    names = sorted(name for name in os.listdir(folder) if NOTICE.match(name))
    mit = [name for name in names if "mit" in name.lower()]
    if mit and re.search(r"\bMIT\b", package["license"] or ""):
        names = mit + [name for name in names if re.match(r"copyright|notice", name, re.I)]
    paths = [os.path.join(folder, name) for name in names]
    if not paths:
        repository = (package["repository"] or "").lower()
        paths = [os.path.join(KEPT, file) for part, file in LEFT_OUT.items() if part in repository]
    texts = []
    for path in paths:
        if os.path.isfile(path):
            with open(path, encoding="utf-8", errors="replace") as file:
                texts.append(file.read().replace("\r\n", "\n").strip())
    return texts


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--target", required=True)
    parser.add_argument("--output", required=True)
    parser.add_argument("--package")
    parser.add_argument("--features")
    parser.add_argument("--no-default-features", action="store_true")
    parser.add_argument("--manifest", action="append", default=[])
    parser.add_argument("--extra", action="append", default=[])
    options = parser.parse_args()

    select = ["--package", options.package] if options.package else ["--workspace"]
    if options.features:
        select += ["--features", options.features]
    if options.no_default_features:
        select.append("--no-default-features")

    found, missing = {}, []
    for manifest in ["Cargo.toml", *options.manifest]:
        options.select = select if manifest == "Cargo.toml" else ["--all-features"]
        wanted = linked(manifest, options)
        metadata = json.loads(
            # Every feature: an optional library is left out of the list otherwise.
            cargo("metadata", "--locked", "--all-features", "--format-version", "1",
                  "--manifest-path", manifest)
        )
        unknown = set(wanted)
        for package in metadata["packages"]:
            key = (package["name"], "v" + package["version"])
            unknown.discard(key)
            ours = package["source"] is None or FAMILY.match(package["name"])
            if key not in wanted or ours:
                continue
            label = f"{package['name']} {package['version']} ({package['license']})"
            texts = notices(package)
            if not texts:
                missing.append(f"{label} {package['repository']}")
            for text in texts:
                found.setdefault(text, set()).add(label)

        missing += [f"{name} {version} (not in cargo's metadata)" for name, version in unknown]

    if missing:
        sys.exit("no licence notice in:\n  " + "\n  ".join(sorted(set(missing))))

    rule = "=" * 78
    parts = ["This program contains software by other people. Their notices follow."]
    for text, labels in sorted(found.items(), key=lambda item: sorted(item[1])):
        parts.append(f"{rule}\n" + "\n".join(sorted(labels)) + f"\n{rule}\n\n{text}")
    for extra in options.extra:
        with open(extra, encoding="utf-8") as file:
            parts.append(f"{rule}\n{file.read().strip()}")
    os.makedirs(os.path.dirname(os.path.abspath(options.output)), exist_ok=True)
    with open(options.output, "w", encoding="utf-8") as file:
        file.write("\n\n".join(parts) + "\n")


if __name__ == "__main__":
    main()
