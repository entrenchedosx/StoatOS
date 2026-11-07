# Run in a normal PowerShell session with write access to this repository's .git.
# Source/build verification is documented in docs/VALIDATION.md.
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")

git add -- Cargo.toml Cargo.lock crates kernel userspace xtask assets scripts
if ($LASTEXITCODE -ne 0) { throw "Git staging failed; source has not been committed" }
git commit -m "Implement isolated preemptive ELF processes and persistent desktop storage"
if ($LASTEXITCODE -ne 0) { throw "Source commit failed" }
git add -- README.md docs tests/README.md
if ($LASTEXITCODE -ne 0) { throw "Documentation staging failed" }
git commit -m "Document userspace ABI, persistence and verified QEMU results"
if ($LASTEXITCODE -ne 0) { throw "Documentation commit failed" }
