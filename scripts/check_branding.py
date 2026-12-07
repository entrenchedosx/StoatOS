"""Audit repository names, file content and optional release artifacts."""

import argparse
from collections import Counter
import json
from pathlib import Path
import re
import subprocess
import tarfile
import zipfile
import zlib


ROOT = Path(__file__).resolve().parent.parent
ALLOWLIST = ROOT / "scripts/branding_allowlist.json"
# Immutable records under docs/evidence/ preserve raw build-machine output
# verbatim: absolute build-machine paths, original identifiers and
# hash lists. They are historical provenance, not live source, docs, config or
# shipped assets, and rewriting them would falsify the record. Their *names*
# are still audited; only their contents are exempt. Every other file is
# scanned in full. Do not widen this prefix to live documentation.
IMMUTABLE_EVIDENCE_PREFIX = "docs/evidence/"
# Related on-disk markers are included alongside the old product name.
OLD = b"ti" + b"ger"
LEGACY_MARKERS = (b"tigr" + b"cow2", b"tgr" + b"snap1", b".t" + b"app", b"t" + b"app-version", b"t" + b"app.manifest")
MATCH = re.compile(rb"[a-z0-9_.-]*" + OLD + rb"[a-z0-9_.-]*|" + b"|".join(map(re.escape, LEGACY_MARKERS)), re.I)
MAX_MEMBER_BYTES = 64 * 1024 * 1024


def occurrences(data):
    folded = data.lower()
    if OLD not in folded and not any(marker in folded for marker in LEGACY_MARKERS):
        return Counter()
    # Checking the candidate-bearing spans also keeps scans of large binaries cheap.
    words = re.findall(rb"[a-z0-9_.-]+", folded)
    return Counter(m[0].decode("ascii") for word in words for m in MATCH.finditer(word))


def file_occurrences(data, artifact=False):
    if artifact:
        # Rust may place unrelated strings next to each other in .rodata,
        # without the separators present in the source. Match these complete
        # legacy constants before interpreting raw spans as identifiers.
        for marker in (
            b"/stoat/" + OLD + b"-desktop-layout.conf",
            b"/stoat/." + OLD + b"win",
            OLD.upper() + b"-FILES/1\n",
            b"2x" + OLD.capitalize() + b" About",
            b"stoatpkg-index" + OLD + b"pkg-index",
        ):
            data = data.replace(marker, b"\0" * len(marker))
        # The x86-64 prefix checks can encode legacy magic in immediate operands.
        # Match the instruction bytes so stray product text is still reported.
        immediate = rb"(?<=[\x48\x49][\xb8-\xbf])"
        legacy_checks = rb"(?:" + OLD.upper() + rb"APP|" + OLD + rb"pkg|" + OLD.upper() + rb"-FI)"
        data = re.sub(immediate + legacy_checks, b"\0" * 8, data)
    matches = occurrences(data)
    if b"\0" in data and any(marker.decode("ascii").encode("utf-16le") in data.lower() for marker in (OLD, *LEGACY_MARKERS)):
        for span in re.findall(rb"(?:[ -~]\0){4,}", data):
            matches.update(occurrences(span[::2]))
    return matches


def artifact_contents(path):
    yield path.name, path.read_bytes()
    if path.suffix == ".tar":
        with tarfile.open(path, "r:") as archive:
            for member in archive:
                if not member.isfile():
                    yield member.name, b""
                    continue
                if member.size > MAX_MEMBER_BYTES:
                    raise ValueError(f"oversized member {member.name}")
                data = archive.extractfile(member).read()
                name = member.name
                if name.endswith(".z"):
                    inflater = zlib.decompressobj()
                    data = inflater.decompress(data, MAX_MEMBER_BYTES + 1)
                    if len(data) > MAX_MEMBER_BYTES or not inflater.eof or inflater.unused_data:
                        raise ValueError(f"invalid or oversized compressed member {name}")
                    name = name.removesuffix(".z")
                yield name, data
    elif path.suffix == ".zip":
        with zipfile.ZipFile(path) as archive:
            for member in archive.infolist():
                if member.file_size > MAX_MEMBER_BYTES:
                    raise ValueError(f"oversized member {member.filename}")
                yield member.filename, archive.read(member)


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
    immutable_evidence = 0
    for name in paths():
        path = ROOT / name
        if not path.is_file() or path == ALLOWLIST:
            continue
        checked.add(name)
        found = occurrences(name.encode())
        if name.startswith(IMMUTABLE_EVIDENCE_PREFIX):
            # Content is intentionally retained verbatim; see the constant above.
            # A retired name in the file's own path is still a finding.
            immutable_evidence += 1
            for token, count in found.items():
                print(f"{name}: {token} ({count} unexpected in path)")
                unexpected += count
            continue
        found += file_occurrences(path.read_bytes())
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
    for name in sorted(allowlist):
        if name.startswith(IMMUTABLE_EVIDENCE_PREFIX):
            print(f"{name}: allowlist entries are not used for immutable evidence")
            unexpected += 1
    # Git tracks files, while the image builder also includes empty directories
    # from this tree. Catch retired paths left by a local rename.
    for path in (ROOT / "assets/initramfs").rglob("*"):
        if path.is_dir() and occurrences(path.relative_to(ROOT).as_posix().encode()):
            print(f"{path.relative_to(ROOT)}: retired directory name in the initramfs")
            unexpected += 1
    compatibility = {token for entry in allowlist.values() if entry["kind"] == "reader" for token in entry["matches"]}
    for path in options.artifact:
        try:
            for name, data in artifact_contents(path):
                for token, count in occurrences(name.encode()).items():
                    print(f"{path}: {name}: {token} ({count} unexpected in path)")
                    unexpected += count
                for token, count in file_occurrences(data, artifact=True).items():
                    if token not in compatibility:
                        print(f"{path}: {name}: {token} ({count} unexpected in contents)")
                        unexpected += count
        except (OSError, ValueError, tarfile.TarError, zipfile.BadZipFile, zlib.error) as error:
            print(f"{path}: cannot audit artifact: {error}")
            unexpected += 1
    exempted = f", {immutable_evidence} immutable evidence files exempt" if immutable_evidence else ""
    print(f"Branding audit: {len(checked)} repository files{exempted}, {len(options.artifact)} artifacts, {unexpected} findings")
    return bool(unexpected)


if __name__ == "__main__":
    raise SystemExit(main())
