"""Find the source files these reports hash, wherever their crate now lives."""
from functools import cache
from pathlib import Path
import json
import subprocess

REPO = Path(__file__).resolve().parents[2]


@cache
def package_directories():
    metadata = subprocess.check_output(
        ['cargo', 'metadata', '--format-version', '1', '--locked'], cwd=REPO)
    return {p['name']: Path(p['manifest_path']).parent for p in json.loads(metadata)['packages']}


def source_file(path):
    """The file at `path` here, or in the crates.io copy this workspace builds
    with when `path` is in a crate that has its own repository now."""
    here = REPO / path
    if here.is_file():
        return here
    top, crate, rest = path.split('/', 2)
    assert top == 'crates', path
    return package_directories()[crate] / rest
