//! First-boot provisioning from signed packages on the data volume.
//!
//! Two sets are provisioned here, both through the normal StoatPKG path (parse,
//! check the publisher against the trusted-publisher list, then commit):
//!
//! * the optional desktop applications, whose packages the writable volume
//!   carries under `/home/.stoatos/packages` because the boot image no longer
//!   holds those executables, and
//! * a Security installation's tools, staged in the image under
//!   `/usr/share/packages` and selected by `/etc/edition`.
//!
//! Both passes are offline (nothing is downloaded), they are the same
//! authenticated installation mechanism a user invokes with `install`, and each
//! runs exactly once: its marker records what happened, so a later boot never
//! reinstalls or resurrects a package the user removed.
//!
//! The markers live on the writable data disk, not in the image, so a fresh
//! data disk provisions again while an existing installation keeps its state.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use stoat_vfs::NodeKind;

#[cfg(feature = "security-edition")]
const EDITION: &str = "/etc/edition";
#[cfg(feature = "security-edition")]
const PACKAGES: &str = "/usr/share/packages";
#[cfg(feature = "security-edition")]
const MARKER: &str = "/home/stoat/.security-provisioned";
/// The optional desktop set the writable volume carries. It lives beside the
/// user's home rather than inside it, so no system file appears among their
/// documents.
const DESKTOP_PACKAGES: &str = "/home/.stoatos/packages";
const DESKTOP_MARKER: &str = "/home/.stoatos/desktop-provisioned";
/// The release-stage Browser package and the marker for the one-time upgrade
/// pass. These are separate from `DESKTOP_MARKER`: an installation made before
/// Browser became a disk package already has the desktop marker, so the normal
/// first-boot pass would never install the new package there.
const BROWSER_PACKAGE: &str = "/home/.stoatos/packages/stoat-browser-1.0.0.sapp";
const BROWSER_MARKER: &str = "/home/.stoatos/browser-provisioned";

fn abi() -> (u32, u32) {
    (stoat_protocol::abi::ABI_MAJOR, stoat_protocol::abi::ABI_MINOR)
}

/// Runs every provisioning pass that has not run on this volume yet.
pub fn first_boot() -> u32 {
    #[cfg(feature = "security-edition")]
    let mut installed = security_edition();
    #[cfg(not(feature = "security-edition"))]
    let mut installed = 0u32;
    installed += desktop_apps();
    installed += browser_upgrade();
    // Put the packaged desktop set in the bounded launch cache before the
    // first click, so the first launch does not pay a disk read while the
    // desktop animates. Absent packages are skipped silently.
    for id in ["stoat-help", "stoat-calculator", "stoat-about"] {
        crate::process::prewarm_installed_program(id);
    }
    installed
}

/// Installs the application packages the data volume carries. The boot image
/// leaves these executables out, so without this pass a fresh installation
/// would start without Help, Calculator and About.
fn desktop_apps() -> u32 {
    install_directory(DESKTOP_PACKAGES, DESKTOP_MARKER, "desktop applications")
}

/// Upgrades a volume that predates Browser being a signed disk package.
///
/// The release image carries the package as a separate Limine module on its
/// ESP; `fs::init` stages it under `/home/.stoatos/packages` before this pass.
/// This marker is independent of the desktop-set marker, so an old volume that
/// already ran first-boot provisioning is still repaired. The marker is written
/// only after a successful install (or when Browser is already installed), so a
/// failed or interrupted attempt retries on the next boot rather than losing
/// the package. A user who later removes Browser keeps the marker and is not
/// forced to reinstall it.
fn browser_upgrade() -> u32 {
    if crate::fs::with(|fs| fs.exists(BROWSER_MARKER)) {
        crate::log::info!("provision", "browser package already provisioned; nothing to do");
        return 0;
    }
    if crate::fs::with(|fs| stoat_pkg::load(fs, "stoat-browser").is_some()) {
        write_browser_marker("installed=0 already-installed=1 failed=0\n");
        crate::log::info!("provision", "browser package already installed; recorded its provisioning marker");
        return 0;
    }
    let bytes = match crate::fs::with(|fs| fs.read_file(BROWSER_PACKAGE)) {
        Ok(bytes) => bytes,
        Err(error) => {
            // A release without the module (or an interrupted stage) must not
            // make boot fail. Leave the marker absent so a later release can
            // still repair this volume.
            crate::log::info!("provision", "no staged release Browser package to install: {error}");
            return 0;
        }
    };
    let trust = crate::fs::trusted_publishers();
    let outcome = crate::fs::with(|fs| -> Result<String, String> {
        let package = stoat_pkg::parse(&bytes, abi()).map_err(|error| format!("{error}"))?;
        let publisher = package.publisher(&trust).map_err(|error| format!("{error}"))?.name.clone();
        let report = stoat_pkg::install(fs, &package, stoat_pkg::Replace::Newer, crate::time::uptime_ms(), &trust)
            .map_err(|error| format!("{error}"))?;
        crate::process::invalidate_installed_program_cache();
        Ok(format!("{} {} signed by {publisher}", report.id, report.version))
    });
    match outcome {
        Ok(line) => {
            crate::log::info!("provision", "installed {line}");
            write_browser_marker(&format!("installed {line}\ninstalled=1 already-installed=0 failed=0\n"));
            crate::log::info!("provision", "browser upgrade finished: 1 installed, 0 refused");
            1
        }
        Err(error) => {
            crate::log::warn!("provision", "browser package install failed: {error}");
            0
        }
    }
}

fn write_browser_marker(body: &str) {
    if let Some((parent, _)) = BROWSER_MARKER.rsplit_once('/') {
        let _ = crate::fs::with(|fs| fs.create_dir_all(parent));
    }
    if let Err(error) = crate::fs::write_file(BROWSER_MARKER, format!("# StoatOS Browser upgrade provisioning\n{body}").as_bytes()) {
        crate::log::warn!("provision", "could not write {BROWSER_MARKER}: {error}");
    }
}

/// Installs a directory of staged packages once, recording the outcome in
/// `marker` on the writable volume. Returns how many packages were installed.
fn install_directory(dir: &str, marker: &str, label: &str) -> u32 {
    if crate::fs::with(|fs| fs.exists(marker)) {
        crate::log::info!("provision", "{label} already provisioned; nothing to do");
        return 0;
    }
    let trust = crate::fs::trusted_publishers();
    let mut entries: Vec<_> = match crate::fs::with(|fs| fs.read_dir(dir)) {
        Ok(entries) => entries,
        Err(error) => {
            crate::log::info!("provision", "no {label} to provision in {dir}: {error}");
            // Record the empty pass anyway: the marker also tells the boot seed
            // merge that this volume has already been set up, so a volume that
            // carries no packages is not re-merged on every boot.
            if let Some((parent, _)) = marker.rsplit_once('/') {
                let _ = crate::fs::with(|fs| fs.create_dir_all(parent));
            }
            let summary = format!("# StoatOS {label} provisioning\ninstalled=0 failed=0\n");
            let _ = crate::fs::write_file(marker, summary.as_bytes());
            return 0;
        }
    };
    entries.sort_by(|left, right| left.name.cmp(&right.name));
    let mut summary = format!("# StoatOS {label} provisioning\n");
    let mut installed = 0u32;
    let mut failed = 0u32;
    for entry in entries.iter().filter(|entry| entry.kind == NodeKind::File && entry.name.ends_with(".sapp")) {
        let path = format!("{dir}/{}", entry.name);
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
    summary.push_str(&format!("installed={installed} failed={failed}\n"));
    if let Err(error) = crate::fs::write_file(marker, summary.as_bytes()) {
        // Without the marker the pass would repeat next boot; say so instead of
        // silently installing twice.
        crate::log::warn!("provision", "could not write {marker}: {error}");
    } else {
        crate::log::info!("provision", "first-boot marker written to {marker}");
    }
    crate::log::info!("provision", "{label} provisioning finished: {installed} installed, {failed} refused");
    installed
}

/// A Security installation carries its tools in the image and selects them with
/// `/etc/edition`; a Desktop installation has no edition file.
#[cfg(feature = "security-edition")]
fn security_edition() -> u32 {
    let edition = crate::fs::with(|fs| fs.read_to_string(EDITION)).unwrap_or_default();
    if edition.trim() != "security" {
        return 0;
    }
    install_directory(PACKAGES, MARKER, "Security edition")
}
