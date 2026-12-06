#!/usr/bin/env bash
# Phase 77 final-tree gate run. One QEMU instance at a time; the xtask
# validation lock serialises the guest gates.
set -u
cd "$(dirname "$0")/../../.."
E=docs/evidence/phase77-idle-cpu
export CARGO_BUILD_JOBS=4
: > "$E/gates-status.txt"

run() {
    name=$1
    shift
    echo "=== $name: $* ==="
    "$@" > "$E/$name.log" 2>&1
    code=$?
    echo "$name exit=$code" | tee -a "$E/gates-status.txt"
}

run build cargo xtask build
run host cargo xtask test
run ux cargo xtask ux --tcg --mem 512
run apps cargo xtask apps --tcg --mem 512
run visual cargo xtask visual --tcg --resolution 1280x800
run shots cargo xtask shots --tcg
run adversarial cargo xtask adversarial --tcg
run pkgflow cargo xtask pkgflow --tcg --mem 128
run app-store cargo xtask app-store --tcg --mem 128
run bootlimit cargo xtask bootlimit --tcg
run browser cargo xtask browser --tcg

echo "ALL_GATES_DONE" | tee -a "$E/gates-status.txt"
