"""Audit repository names, file content and optional release artifacts."""

import argparse
from collections import Counter
import json
from pathlib import Path
import re
import subprocess


ROOT = Path(__file__).resolve().parent.parent
ALLOWLIST = ROOT / "scripts/branding_allowlist.json"
# Related on-disk markers are included alongside the old product name.
OLD = b"ti" + b"ger"
LEGACY_MARKERS = (b"tigr" + b"cow2", b"tgr" + b"snap1", b".t" + b"app", b"t" + b"app-version", b"t" + b"app.manifest")
MATCH = re.compile(rb"[a-z0-9_.-]*" + OLD + rb"[a-z0-9_.-]*|" + b"|".join(map(re.escape, LEGACY_MARKERS)), re.I)


def occurrences(data):
    folded = data.lower()
    if OLD not in folded and not any(marker in folded for marker in LEGACY_MARKERS):
        return Counter()
    # Checking the candidate-bearing spans also keeps scans of large binaries cheap.
    words = re.findall(rb"[a-z0-9_.-]+", folded)
    return Counter(m[0].decode("ascii") for word in words for m in MATCH.finditer(word))


def file_occurrences(path, artifact=False):
    data = path.read_bytes()
    if artifact:
        # Rust may place unrelated strings next to each other in .rodata,
        # without the separators present in the source. Match these complete
        # legacy constants before interpreting raw spans as identifiers.
        for marker in (
            b"/stoat/" + OLD + b"-desktop-layout.conf",
            b"/stoat/." + OLD + b"win",
            OLD.upper() + b"-FILES/1\n",
            b"2x" + OLD.capitalize() + b" About",
        ):
            data = data.replace(marker, b"\0" * len(marker))
    matches = occurrences(data)
    if b"\0" in data and any(marker.decode("ascii").encode("utf-16le") in data.lower() for marker in (OLD, *LEGACY_MARKERS)):
        for span in re.findall(rb"(?:[ -~]\0){4,}", data):
            matches.update(occurrences(span[::2]))
    return matches


def paths():
    listing = subprocess.check_output(["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"], cwd=ROOT)
    return sorted({name.decode("utf-8") for name in listing.split(b"\0") if name})


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--artifact", action="append", default=[], type=Path, help="scan a freshly built executable, image or archive")
    options = parser.parse_args()
    allowlist = json.loads(ALLOWLIST.read_text(encoding="utf-8"))
    unexpected = 0
    checked = set()
    for name in paths():
        path = ROOT / name
        if not path.is_file() or path == ALLOWLIST:
            continue
        checked.add(name)
        found = occurrences(name.encode()) + file_occurrences(path)
        expected = Counter(allowlist.get(name, {}).get("matches", {}))
        for token, count in (found - expected).items():
            print(f"{name}: {token} ({count} unexpected)")
            unexpected += count
        for token, count in (expected - found).items():
            print(f"{name}: {token} ({count} obsolete allowlist entries)")
            unexpected += count
    for name in sorted(allowlist.keys() - checked):
        print(f"{name}: obsolete allowlist path")
        unexpected += 1
    # Git tracks files, while the image builder also includes empty directories
    # from this tree. Catch retired paths left by a local rename.
    for path in (ROOT / "assets/initramfs").rglob("*"):
        if path.is_dir() and occurrences(path.relative_to(ROOT).as_posix().encode()):
            print(f"{path.relative_to(ROOT)}: retired directory name in the initramfs")
            unexpected += 1
    for path in options.artifact:
        # A compatibility reader's marker may exist in an executable string
        # table. Public text and paths are still reported individually.
        compatibility = {token for entry in allowlist.values() if entry["kind"] == "reader" for token in entry["matches"]}
        for token, count in (occurrences(path.name.encode()) + file_occurrences(path, artifact=True)).items():
            if token not in compatibility:
                print(f"{path}: {token} ({count} unexpected)")
                unexpected += count
    print(f"Branding audit: {len(checked)} repository files, {len(options.artifact)} artifacts, {unexpected} findings")
    return bool(unexpected)


if __name__ == "__main__":
    raise SystemExit(main())
