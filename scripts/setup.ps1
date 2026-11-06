# Prepares a Windows machine to build and run TigerOS, then reports what is
# still missing. Safe to run repeatedly. Run from PowerShell.
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")

if (-not (Get-Command rustup -ErrorAction SilentlyContinue)) {
    Write-Error "rustup is required: https://rustup.rs"
}

# rust-toolchain.toml pins the channel, components and the bare-metal target;
# querying the toolchain makes rustup install them.
rustup show active-toolchain | Out-Null
rustup target add x86_64-unknown-none

if (-not (Get-Command qemu-system-x86_64 -ErrorAction SilentlyContinue) -and
    -not (Test-Path "C:\Program Files\qemu\qemu-system-x86_64.exe")) {
    Write-Warning "QEMU is missing. Install it from https://www.qemu.org/download/#windows (the installer includes the UEFI firmware)."
}

cargo xtask doctor
