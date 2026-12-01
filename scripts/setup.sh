#!/usr/bin/env bash
# Prepares a Linux or macOS machine to build and run StoatOS, then reports
# what is still missing. Safe to run repeatedly.
set -euo pipefail

cd "$(dirname "$0")/.."

if ! command -v rustup >/dev/null 2>&1; then
    echo "rustup is required: https://rustup.rs" >&2
    exit 1
fi

# rust-toolchain.toml pins the channel, components and the bare-metal target;
# touching the toolchain makes rustup install them.
rustup show active-toolchain >/dev/null
rustup target add x86_64-unknown-none

if ! command -v qemu-system-x86_64 >/dev/null 2>&1; then
    echo "QEMU is missing. Debian/Ubuntu: sudo apt install qemu-system-x86 ovmf" >&2
    echo "                 Fedora:        sudo dnf install qemu-system-x86 edk2-ovmf" >&2
    echo "                 macOS (brew):  brew install qemu" >&2
fi

cargo xtask doctor
