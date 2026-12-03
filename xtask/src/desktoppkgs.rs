//! The optional desktop applications, shipped as signed packages on the data
//! volume instead of inside the boot image.
//!
//! The composition in [`crate::PRODUCT_APPS`] leaves these applications out of
//! `/bin`; every newly created writable disk carries their `.sapp` files under
//! `/.stoatos/packages` (the guest sees `/home/.stoatos/packages`), and the kernel's
//! first-boot provisioning pass installs them through the ordinary StoatPKG
//! path. That is what keeps them off the 2,856 KiB boot-module budget without
//! removing them from the product.
//!
//! Browser is first in that set by size: its Ring 3 executable was the largest
//! member of the product initramfs (about 1.1 MiB packed), and it needs no
//! kernel-hosted implementation or launch capability. The other optional
//! applications follow the same signed-package path.
//!
//! The packages are signed by the dedicated **StoatOS Desktop Publisher**, which
//! is deliberately separate from the validation publisher the test fixtures use:
//! an image that trusts only that validation key (the Security edition, the
//! package-flow fixtures) refuses them. A release build replaces the in-tree key
//! through `STOATOS_PACKAGE_KEY`, and the image's trust list is built from the
//! same key.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use stoat_pkg::signing::SigningKey;

use crate::util::{self, Result};

/// One application the boot image leaves out.
pub struct App {
    /// The userspace binary name, which is also the `/bin` file the image omits.
    pub binary: &'static str,
    /// The signed package id, which is the installed directory name too.
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    /// File extensions the signed package declares it opens.
    pub associations: &'static [&'static str],
}

pub const APPS: &[App] = &[
    App {
        binary: "stoat-browser",
        id: "stoat-browser",
        name: "Browser",
        description: "Browse the web",
        associations: &[],
    },
    App {
        binary: "stoat-help",
        id: "stoat-help",
        name: "Help",
        description: "Guides, keyboard shortcuts and package documentation",
        associations: &[],
    },
    App {
        binary: "stoat-calculator",
        id: "stoat-calculator",
        name: "Calculator",
        description: "Arithmetic with keyboard and pointer input",
        associations: &[],
    },
    App {
        binary: "stoat-about",
        id: "stoat-about",
        name: "About",
        description: "System information and StoatOS version details",
        associations: &[],
    },
];

/// Applications published in the persistent repository but deliberately not
/// provisioned on first boot. Code is the real install-on-demand application:
/// the boot image omits its executable, and a fresh data volume carries the
/// signed repository so a running desktop can install it offline.
pub const STORE_APPS: &[App] = &[App {
    binary: "stoat-code",
    id: "stoatcode",
    name: "Code",
    description: "Code editor with in-OS build and run",
    associations: &["c", "h"],
}];

/// The two versions published for the install/update acceptance story.
pub const STORE_VERSIONS: &[&str] = &["1.0.0", "1.0.1"];

/// The version a fresh installation receives.
pub const VERSION: &str = "1.0.0";

static RELEASE: AtomicBool = AtomicBool::new(false);

/// Remembers which userspace profile the last build produced, so a data disk
/// created afterwards carries matching packages.
pub fn note_profile(release: bool) {
    RELEASE.store(release, Ordering::Relaxed);
}

pub fn profile_release() -> bool {
    RELEASE.load(Ordering::Relaxed)
}

fn abi() -> (u32, u32) {
    (stoat_protocol::abi::ABI_MAJOR, stoat_protocol::abi::ABI_MINOR)
}

/// The publisher for the in-tree desktop set. It is deliberately distinct from
/// the validation publisher the test fixtures use, so an image that trusts only
/// that validation key (the Security edition, the package-flow fixtures) does
/// not silently accept these packages.
///
/// Like the validation key, its private half is published on purpose: it signs
/// only the packages this repository builds, and a release image replaces it
/// with `STOATOS_PACKAGE_KEY`.
pub const DESKTOP_SEED: [u8; 32] = [0x5a; 32];
pub const DESKTOP_NAME: &str = "StoatOS Desktop Publisher";

fn desktop_key() -> SigningKey {
    SigningKey::from_seed(&DESKTOP_SEED).expect("the published desktop key is a valid P-256 scalar")
}

/// The publisher that signs the in-tree desktop packages, and the name it is
/// recorded under in the trust list.
fn signer() -> Result<(SigningKey, String)> {
    match std::env::var_os("STOATOS_PACKAGE_KEY") {
        Some(path) => Ok((crate::trust::load_key(std::path::Path::new(&path))?, String::from(DESKTOP_NAME))),
        None => Ok((desktop_key(), String::from(DESKTOP_NAME))),
    }
}

/// The validation publisher plus the desktop publisher: for a fixture that
/// stages its own test-signed package and also opens the optional desktop
/// applications.
pub fn validation_trust_resource() -> (String, Vec<u8>) {
    let text = crate::trust::trust_file_text(&[
        (String::from(crate::trust::TEST_NAME), crate::trust::test_key().public_key()),
        (String::from(DESKTOP_NAME), desktop_key().public_key()),
    ]);
    (stoat_pkg::TRUST_FILE.to_string(), text.into_bytes())
}

/// The `/etc/trusted-publishers` list an image carrying these packages needs:
/// the publishers StoatOS ships trusting, plus the key the desktop set was
/// signed with. Repository packages keep verifying, and the in-tree packages
/// verify too.
pub fn trust_resource() -> Result<(String, Vec<u8>)> {
    let (key, name) = signer()?;
    if std::env::var_os("STOATOS_PACKAGE_KEY").is_none() {
        println!(
            "desktop packages: signed by the in-tree development publisher; set STOATOS_PACKAGE_KEY=<publisher.key> for a release image"
        );
    }
    let mut text = String::from("# StoatOS trusted publishers. Only these keys can sign installable packages.\n");
    let shipped = util::repo_root().join(crate::pkgrepo::TRUST_FILE);
    if let Ok(bytes) = std::fs::read(&shipped) {
        for line in String::from_utf8_lossy(&bytes).lines() {
            let line = line.trim();
            if line.starts_with("ecdsa-p256 ") {
                text.push_str(line);
                text.push('\n');
            }
        }
    }
    text.push_str(&format!("ecdsa-p256 {} {name}\n", key.public_hex()));
    Ok((stoat_pkg::TRUST_FILE.to_string(), text.into_bytes()))
}

/// A built, signed package ready to be written to a data volume.
pub struct Built {
    pub version: String,
    /// The file name on the data volume, `<id>-<version>.sapp`.
    pub file: String,
    pub bytes: Vec<u8>,
}

/// Builds and signs every optional application at `version`.
pub fn packages(release: bool, version: &str) -> Result<Vec<Built>> {
    let apps = crate::build_userspace(release)?;
    let (key, _) = signer()?;
    let mut built = Vec::new();
    for app in APPS {
        built.push(build_one(app, &apps, &key, version)?);
    }
    Ok(built)
}

/// Builds and signs one optional application at `version`.
pub fn package(app: &'static App, release: bool, version: &str) -> Result<Built> {
    let apps = crate::build_userspace(release)?;
    let (key, _) = signer()?;
    build_one(app, &apps, &key, version)
}

/// Builds a signed package for a gate fixture from an executable the userspace
/// build already produced. It follows the same manifest, signing and validation
/// path as a shipped package; it is not added to the product composition.
pub fn fixture_package(
    binary: &'static str,
    id: &'static str,
    name: &'static str,
    description: &'static str,
    associations: &'static [&'static str],
    release: bool,
    version: &str,
) -> Result<Built> {
    let app = App { binary, id, name, description, associations };
    let apps = crate::build_userspace(release)?;
    let (key, _) = signer()?;
    build_one(&app, &apps, &key, version)
}

fn build_one(app: &App, apps: &[(&'static str, PathBuf)], key: &SigningKey, version: &str) -> Result<Built> {
    let (_, elf) =
        apps.iter().find(|(name, _)| *name == app.binary).ok_or_else(|| format!("{} was not built by the userspace build", app.binary))?;
    let manifest = stoat_pkg::Manifest {
        id: app.id.to_string(),
        name: app.name.to_string(),
        version: stoat_pkg::Version::parse(version).ok_or_else(|| format!("{version} is not a valid version"))?,
        description: app.description.to_string(),
        publisher: String::from("StoatOS"),
        exec: format!("bin/{}.elf", app.binary),
        min_abi: abi(),
        capabilities: Vec::new(),
        depends: Vec::new(),
    };
    let mut files = vec![(format!("bin/{}.elf", app.binary), std::fs::read(elf)?)];
    if !app.associations.is_empty() {
        let mut text = String::from("# File extensions this signed package opens.\n");
        for extension in app.associations {
            text.push_str(extension);
            text.push('\n');
        }
        files.push((stoat_pkg::ASSOCIATIONS_FILE.to_string(), text.into_bytes()));
    }
    let unsigned = stoat_pkg::build(&manifest, &files).map_err(|error| format!("cannot build the package: {error}"))?;
    let signed = crate::trust::sign_with(&unsigned, key)?;
    let parsed = stoat_pkg::parse(&signed, abi()).map_err(|error| format!("the package fails validation: {error}"))?;
    let file = format!("{}-{version}.sapp", app.id);
    let out = util::build_dir().join("packages").join("desktop");
    std::fs::create_dir_all(&out)?;
    let path = out.join(&file);
    std::fs::write(&path, &signed)?;
    println!("desktop package: {} ({} KiB, id {}, exec {})", path.display(), signed.len() / 1024, parsed.manifest.id, parsed.manifest.exec);
    Ok(Built { version: version.to_string(), file, bytes: signed })
}

/// Builds the two Code versions that live in the persistent repository.
pub fn store_packages(release: bool) -> Result<Vec<Built>> {
    let apps = crate::build_userspace(release)?;
    let (key, _) = signer()?;
    let mut built = Vec::new();
    for version in STORE_VERSIONS {
        for app in STORE_APPS {
            built.push(build_one(app, &apps, &key, version)?);
        }
    }
    Ok(built)
}

/// The signed files of the persistent repository, relative to
/// `/.stoatos/repository` on the data volume: `index` plus `packages/*.sapp`.
/// It is generated with the same publisher key the image trusts, so the guest
/// verifies the catalogue and every archive exactly as it would a download.
pub fn repository(release: bool) -> Result<Vec<(String, Vec<u8>)>> {
    use std::time::{SystemTime, UNIX_EPOCH};

    let packages = store_packages(release)?;
    let (key, publisher) = signer()?;
    let mut entries = Vec::new();
    for built in &packages {
        let parsed = stoat_pkg::parse(&built.bytes, abi()).map_err(|error| format!("{}: {error}", built.file))?;
        let manifest = &parsed.manifest;
        entries.push(stoat_pkg::repository::IndexEntry {
            id: manifest.id.clone(),
            name: manifest.name.clone(),
            version: manifest.version,
            description: manifest.description.clone(),
            category: String::from("Development"),
            license: String::from("MIT"),
            abi: manifest.min_abi,
            arch: String::from(stoat_pkg::repository::ARCH),
            download: built.bytes.len() as u64,
            installed: parsed.total_bytes(),
            sha256: stoat_pkg::sha256(&built.bytes),
            file: built.file.clone(),
            depends: manifest.depends.clone(),
            notes: String::new(),
        });
    }
    let generated = SystemTime::now().duration_since(UNIX_EPOCH).map(|elapsed| elapsed.as_secs()).unwrap_or(0);
    let body = stoat_pkg::repository::body_text(generated, &entries);
    let index = stoat_pkg::repository::sign_body(&body, &key);
    let mut files = vec![(String::from("index"), index.into_bytes())];
    for built in packages {
        files.push((format!("packages/{}", built.file), built.bytes));
    }
    println!(
        "persistent repository: {} package(s), signed by {publisher}; {} KiB",
        STORE_APPS.len() * STORE_VERSIONS.len(),
        files.iter().map(|(_, bytes)| bytes.len()).sum::<usize>() / 1024
    );
    Ok(files)
}
