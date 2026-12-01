//! First-boot provisioning for the StoatOS Security edition.
//!
//! The installed image carries `/etc/edition` and a directory of signed
//! `.sapp` packages. On the first boot of a Security installation, before the
//! desktop opens, this pass installs those packages through the normal StoatPKG
//! path: each one is parsed, its publisher must be in the trusted-publisher
//! list, and only then are its files committed. It is offline (nothing is
//! downloaded), it is the same authenticated installation mechanism a user
//! invokes with `install`, and it runs exactly once: the marker file records
//! what happened, so a second boot never reinstalls or resurrects a package the
//! user removed.
//!
//! A Desktop installation has no `/etc/edition` and does nothing here.
//!
//! The marker lives on the writable data disk, not in the image, so a fresh
//! data disk provisions again while an existing installation keeps its state.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use stoat_vfs::NodeKind;

const EDITION: &str = "/etc/edition";
const PACKAGES: &str = "/usr/share/packages";
const MARKER: &str = "/home/stoat/.security-provisioned";

fn abi() -> (u32, u32) {
    (stoat_protocol::abi::ABI_MAJOR, stoat_protocol::abi::ABI_MINOR)
}

/// Runs the edition's provisioning pass if this boot is its first.
pub fn first_boot() -> u32 {
    let edition = crate::fs::with(|fs| fs.read_to_string(EDITION)).unwrap_or_default();
    if edition.trim() != "security" {
        return 0;
    }
    if crate::fs::with(|fs| fs.exists(MARKER)) {
        crate::log::info!("provision", "Security edition already provisioned; nothing to do");
        return 0;
    }
    let trust = crate::fs::trusted_publishers();
    let mut entries: Vec<_> = match crate::fs::with(|fs| fs.read_dir(PACKAGES)) {
        Ok(entries) => entries,
        Err(error) => {
            crate::log::warn!("provision", "Security edition has no package directory {PACKAGES}: {error}");
            return 0;
        }
    };
    entries.sort_by(|left, right| left.name.cmp(&right.name));
    let mut summary = String::from("# StoatOS Security edition provisioning\n");
    let mut installed = 0u32;
    let mut failed = 0u32;
    for entry in entries.iter().filter(|entry| entry.kind == NodeKind::File && entry.name.ends_with(".sapp")) {
        let path = format!("{PACKAGES}/{}", entry.name);
        let outcome = crate::fs::with(|fs| -> Result<String, String> {
            let bytes = fs.read_file(&path).map_err(|error| format!("{error}"))?;
            let package = stoat_pkg::parse(&bytes, abi()).map_err(|error| format!("{error}"))?;
            let publisher = package.publisher(&trust).map_err(|error| format!("{error}"))?.name.clone();
            let report = stoat_pkg::install(fs, &package, stoat_pkg::Replace::Newer, crate::time::uptime_ms(), &trust)
                .map_err(|error| format!("{error}"))?;
            Ok(format!("{} {} signed by {publisher}", report.id, report.version))
        });
        match outcome {
            Ok(line) => {
                installed += 1;
                crate::log::info!("provision", "installed {line}");
                summary.push_str(&format!("installed {line}\n"));
            }
            Err(error) => {
                failed += 1;
                crate::log::warn!("provision", "refused {}: {error}", entry.name);
                summary.push_str(&format!("refused {}: {error}\n", entry.name));
            }
        }
    }
    summary.push_str(&format!("edition=security installed={installed} failed={failed}\n"));
    if let Err(error) = crate::fs::write_file(MARKER, summary.as_bytes()) {
        // Without the marker the pass would repeat next boot; say so instead of
        // silently installing twice.
        crate::log::warn!("provision", "could not write {MARKER}: {error}");
    } else {
        crate::log::info!("provision", "first-boot marker written to {MARKER}");
    }
    crate::log::info!("provision", "Security edition provisioning finished: {installed} installed, {failed} refused");
    installed
}
