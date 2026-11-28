import argparse
import os
from pathlib import Path
import subprocess
import time

BUILT_LONG_AGO = 946684800
SOURCES = ".sources"


def tracked(root):
    listing = subprocess.run(
        ["git", "ls-files", "--stage", "-z"], cwd=root, capture_output=True, check=True
    ).stdout.decode()
    blobs = {}
    for entry in filter(None, listing.split("\0")):
        metadata, path = entry.split("\t", 1)
        blobs[path] = metadata.split(" ")[1]
    return blobs


def parse(recorded):
    return dict(line.split(" ", 1)[::-1] for line in recorded.splitlines() if line)


def render(blobs):
    return "".join(f"{blob} {path}\n" for path, blob in sorted(blobs.items()))


def changed(recorded, current):
    return {path for path, blob in current.items() if recorded.get(path) != blob}


def directories(paths):
    return {str(parent) for path in paths for parent in Path(path).parents if parent != Path(".")}


def stamps(recorded, current):
    stale = changed(recorded, current)
    listing_changed = directories(stale | (recorded.keys() - current.keys()))
    entries = current.keys() | directories(current)
    return stale, {entry: entry in stale or entry in listing_changed for entry in entries}


def restore(root, target):
    current = tracked(root)
    sources = target / SOURCES
    recorded = parse(sources.read_text()) if sources.exists() else {}
    stale, newer = stamps(recorded, current)
    now = time.time()
    for entry, is_newer in newer.items():
        stamp = now if is_newer else BUILT_LONG_AGO
        path = root / entry
        if path.exists() and not path.is_symlink():
            os.utime(path, (stamp, stamp))
    print(f"{len(stale)} of {len(current)} tracked files differ from the cached build")


def record(root, target):
    target.mkdir(parents=True, exist_ok=True)
    (target / SOURCES).write_text(render(tracked(root)))


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("action", choices=["restore", "record"])
    parser.add_argument("target", type=Path)
    arguments = parser.parse_args()
    root = Path.cwd()
    {"restore": restore, "record": record}[arguments.action](root, arguments.target.resolve())


if __name__ == "__main__":
    main()
