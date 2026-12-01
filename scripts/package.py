"""Package the verified local checkpoint, built images/ELFs and real evidence.

Run after cargo xtask image and cargo xtask image --release. This reads Git
metadata but never modifies it. It includes untracked source files, not merely
git diff's tracked changes. Existing writable disks are never overwritten.
"""

from pathlib import Path
import hashlib
import os
import subprocess
import zipfile

ROOT = Path(__file__).resolve().parent.parent
BUILD = ROOT / "build"


def git(*args):
    return subprocess.check_output(["git", *args], cwd=ROOT)


def paths(data):
    return [p.decode("utf-8") for p in data.split(b"\0") if p]


def is_documentation(path):
    return path == "README.md" or path.startswith(("docs/", "tests/"))


def make_patches():
    tracked = paths(git("diff", "--name-only", "-z", "HEAD"))
    untracked = paths(git("ls-files", "--others", "--exclude-standard", "-z"))
    sections = []
    for documentation, name in [(False, "source.patch"), (True, "documentation.patch")]:
        group = [p for p in tracked if is_documentation(p) == documentation]
        patch = git("diff", "--binary", "HEAD", "--", *group) if group else b""
        for path in sorted(untracked):
            if is_documentation(path) != documentation:
                continue
            null = "NUL" if os.name == "nt" else "/dev/null"
            result = subprocess.run(["git", "diff", "--no-index", "--binary", "--", null, path], cwd=ROOT, capture_output=True)
            if result.returncode not in (0, 1):
                raise RuntimeError(result.stderr.decode("utf-8", errors="replace"))
            patch += result.stdout
        destination = BUILD / name
        destination.write_bytes(patch)
        # Read-only proof the patch reverses the exact current source content.
        subprocess.run(["git", "apply", "--reverse", "--check", "--binary", str(destination)], cwd=ROOT, check=True)
        sections.append(patch)
    (BUILD / "complete.patch").write_bytes(b"".join(sections))


def main():
    BUILD.mkdir(exist_ok=True)
    make_patches()
    members = {}
    for path in paths(git("ls-files", "--cached", "--others", "--exclude-standard", "-z")):
        source = ROOT / path
        if source.is_file():
            members["source/" + path] = source
    for profile in ("debug", "release"):
        image = BUILD / f"stoatos-{profile}.img"
        if not image.is_file():
            raise RuntimeError(f"Build normal {profile} image first")
        members[f"images/{image.name}"] = image
        users = ROOT / "target/userspace/x86_64-unknown-none" / profile
        for name in ("worker-a", "worker-b", "syscall-test", "fault-test", "stoat-status", "fault-null", "fault-write", "fault-nx", "fault-syscall", "fault-privileged"):
            members[f"userspace/{profile}/{name}.elf"] = users / name
    evidence = BUILD / "validation"
    for source in evidence.rglob("*"):
        if source.is_file() and source.suffix in (".log", ".txt", ".png"):
            members["validation/" + source.relative_to(evidence).as_posix()] = source
    # Known smoke fixture disk only; never package arbitrary normal-run data.
    disks = list((evidence / "debug-tcg-512m-desktop").glob("data*.img"))
    if disks:
        members["images/tested-data.img"] = max(disks, key=lambda p: p.stat().st_mtime_ns)
    for name in ("source.patch", "documentation.patch", "complete.patch"):
        members["patches/" + name] = BUILD / name
    checksums = "".join(f"{hashlib.sha256(path.read_bytes()).hexdigest()}  {name}\n" for name, path in sorted(members.items()))
    (BUILD / "SHA256SUMS.txt").write_text(checksums, encoding="utf-8")
    archive = BUILD / "StoatOS-development.zip"
    with zipfile.ZipFile(archive, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=6) as output:
        for name, path in sorted(members.items()):
            info = zipfile.ZipInfo(name, date_time=(2026, 11, 6, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            output.writestr(info, path.read_bytes())
        output.writestr("SHA256SUMS.txt", checksums)
    # Confirm all compressed members and their content fingerprints.
    with zipfile.ZipFile(archive) as check:
        if check.testzip() is not None:
            raise RuntimeError("Archive CRC verification failed")
        for name, path in members.items():
            if hashlib.sha256(check.read(name)).digest() != hashlib.sha256(path.read_bytes()).digest():
                raise RuntimeError(f"Archive fingerprint mismatch: {name}")
    print(f"Packaged {len(members)} files in {archive} ({archive.stat().st_size:,} bytes)")
    print("Both patches reverse-check against the exact current working tree.")


if __name__ == "__main__":
    main()
