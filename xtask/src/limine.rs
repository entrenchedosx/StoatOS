//! Fetching and verifying the Limine bootloader binaries.
//!
//! StoatOS pins one Limine release. The release tarball and the EFI binary
//! extracted from it are both verified against SHA-256 digests recorded here,
//! so a compromised download can never end up in a bootable image.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use crate::util::{self, Result, err};

/// Pinned Limine release.
pub const VERSION: &str = "v12.9.6";
const URL: &str = "https://github.com/limine-bootloader/limine/releases/download/v12.9.6/limine-binary.tar.gz";
const TARBALL_SHA256: &str = "b38aabb042b0c0f9f562b7741be3c1204838d7bbacfa78bb411c674bd5b984ee";
const BOOTX64_SHA256: &str = "e486ae7abd7d5b88f98f43cfd6e8f9057ff975ecd667dfb33f1581de36e00982";

fn cache_dir() -> PathBuf {
    util::build_dir().join("limine")
}

/// Path of the verified `BOOTX64.EFI`, downloading it first if necessary.
pub fn bootx64_efi() -> Result<PathBuf> {
    let efi = cache_dir().join("BOOTX64.EFI");
    if efi.is_file() && util::sha256_hex(&fs::read(&efi)?) == BOOTX64_SHA256 {
        return Ok(efi);
    }
    fetch()?;
    Ok(efi)
}

/// Downloads the pinned release and extracts `BOOTX64.EFI` and the licence.
pub fn fetch() -> Result<()> {
    let dir = cache_dir();
    fs::create_dir_all(&dir)?;
    let tarball = dir.join("limine-binary.tar.gz");

    let have_good_tarball = tarball.is_file() && util::sha256_hex(&fs::read(&tarball)?) == TARBALL_SHA256;
    if !have_good_tarball {
        println!("downloading Limine {VERSION} ...");
        let curl = util::which("curl").ok_or("`curl` not found in PATH; install curl or download the release manually")?;
        util::run(
            Command::new(curl)
                .args(["--fail", "--location", "--silent", "--show-error", "--retry", "3", "--output"])
                .arg(&tarball)
                .arg(URL),
        )?;
        let actual = util::sha256_hex(&fs::read(&tarball)?);
        if actual != TARBALL_SHA256 {
            let _ = fs::remove_file(&tarball);
            return err(format!("Limine tarball hash mismatch: expected {TARBALL_SHA256}, got {actual}"));
        }
    }

    let decoder = flate2::read::GzDecoder::new(fs::File::open(&tarball)?);
    let mut archive = tar::Archive::new(decoder);
    let mut found = false;
    for entry in archive.entries()? {
        let mut entry = entry?;
        let path = entry.path()?.into_owned();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue };
        if matches!(name, "BOOTX64.EFI" | "LICENSE") {
            entry.unpack(dir.join(name))?;
            found |= name == "BOOTX64.EFI";
        }
    }
    if !found {
        return err("BOOTX64.EFI not found in the Limine tarball");
    }
    let actual = util::sha256_hex(&fs::read(dir.join("BOOTX64.EFI"))?);
    if actual != BOOTX64_SHA256 {
        return err(format!("BOOTX64.EFI hash mismatch: expected {BOOTX64_SHA256}, got {actual}"));
    }
    println!("Limine {VERSION} ready in {}", dir.display());
    Ok(())
}
