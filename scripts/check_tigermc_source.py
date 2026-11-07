"""Verify the preserved TigerMC source and its reviewable core portability delta."""

import argparse
import hashlib
import json
from pathlib import Path, PurePosixPath


def digest(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--state", choices=("original", "ported"), default="ported")
    parser.add_argument("--scope", choices=("core", "all"), default="core")
    parser.add_argument("--archive", type=Path, help="also verify the original ZIP checksum")
    args = parser.parse_args()
    root = Path(__file__).resolve().parent.parent
    manifest = json.loads((root / "ports/tigermc-source-manifest.json").read_text("utf-8"))
    failures = []
    patch = root / "ports/tigermc-core.patch"
    if digest(patch) != manifest["port_patch_sha256"]:
        failures.append("port patch checksum mismatch")
    if args.archive and digest(args.archive) != manifest["original_archive_sha256"]:
        failures.append("original archive checksum mismatch")
    checked = 0
    for entry in manifest["files"]:
        relative = PurePosixPath(entry["path"])
        if relative.is_absolute() or ".." in relative.parts:
            failures.append(f"unsafe manifest path: {relative}")
            continue
        if args.scope == "core" and not (
            entry["path"].startswith("crates/horizon-core/") or entry["path"] == "Cargo.lock"
        ):
            continue
        expected = entry[f"{args.state}_sha256"]
        path = root / "TigerMC" / Path(*relative.parts)
        checked += 1
        if expected is None:
            if path.exists():
                failures.append(f"unexpected file in {args.state} state: {relative}")
        elif not path.is_file() or digest(path) != expected:
            failures.append(f"source checksum mismatch: {relative}")
    for failure in failures:
        print(failure)
    print(f"TigerMC source {args.state}: {checked} checked, {len(failures)} failures")
    return bool(failures)


if __name__ == "__main__":
    raise SystemExit(main())
