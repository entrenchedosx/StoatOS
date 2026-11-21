//! Package publishers for the validation fixtures, and the trusted-publisher file.
//!
//! The private key of a real publisher never exists in this repository or in the
//! guest. The validation harnesses sign their throwaway packages with a fixed
//! test seed and install that seed's public key as the only trusted publisher in
//! the image, so a run exercises the real signature check with a disposable
//! identity. `cargo xtask app-package --key <file>` uses a publisher key the
//! developer generates and keeps outside TigerOS.

use std::path::Path;

use tiger_pkg::signing::SigningKey;

/// The validation publisher. Its private key is published on purpose: it signs
/// only throwaway test packages, and only test images trust it.
pub const TEST_SEED: [u8; 32] = [0x35; 32];
pub const TEST_NAME: &str = "TigerOS Test Publisher";
/// A second, deliberately untrusted publisher for the negative tests.
pub const FOREIGN_SEED: [u8; 32] = [0x9a; 32];

pub fn test_key() -> SigningKey {
    SigningKey::from_seed(&TEST_SEED).expect("the published test key is a valid P-256 scalar")
}

pub fn foreign_key() -> SigningKey {
    SigningKey::from_seed(&FOREIGN_SEED).expect("the foreign test key is a valid P-256 scalar")
}

/// The `/etc/trusted-publishers` entry for a validation image.
pub fn resource() -> (String, Vec<u8>) {
    let key = test_key();
    let text = format!(
        "# TigerOS trusted publishers.\n\
         # Generated for a validation image: the TEST publisher only.\n\
         ecdsa-p256 {} {TEST_NAME}\n",
        key.public_hex()
    );
    (tiger_pkg::TRUST_FILE.to_string(), text.into_bytes())
}

/// Signs a package with the validation publisher.
pub fn sign(bytes: &[u8]) -> crate::util::Result<Vec<u8>> {
    sign_with(bytes, &test_key())
}

pub fn sign_with(bytes: &[u8], key: &SigningKey) -> crate::util::Result<Vec<u8>> {
    Ok(tiger_pkg::signing::sign_package(bytes, key).map_err(|error| format!("cannot sign the package: {error}"))?)
}

/// Reads a publisher's private key: the first non-empty, non-comment line must
/// be 64 hexadecimal characters (a 32-byte P-256 private key).
pub fn load_key(path: &Path) -> crate::util::Result<SigningKey> {
    let text = std::fs::read_to_string(path).map_err(|error| format!("cannot read the signing key {}: {error}", path.display()))?;
    let Some(line) = text.lines().map(str::trim).find(|line| !line.is_empty() && !line.starts_with('#')) else {
        return Err(format!("{} holds no key", path.display()).into());
    };
    Ok(SigningKey::from_hex(line).map_err(|error| format!("{}: {error}", path.display()))?)
}

/// Writes a trusted-publisher file listing the publishers an image trusts.
pub fn trust_file_text(keys: &[(String, Vec<u8>)]) -> String {
    let mut text = String::from("# TigerOS trusted publishers. Only these keys can sign installable packages.\n");
    for (name, key) in keys {
        text.push_str(&format!("ecdsa-p256 {} {name}\n", tiger_pkg::hex(key)));
    }
    text
}

/// `cargo xtask app-trust --key <publisher.key> [--name <name>] [--path <out>]`
/// writes the trust list that image builds install as `/etc/trusted-publishers`.
pub fn app_trust(opts: &crate::Options) -> crate::util::Result<()> {
    let key_path = opts.package_key.as_deref().ok_or("app-trust needs --key <publisher.key>")?;
    let key = load_key(key_path)?;
    let name = opts.native_name.clone().unwrap_or_else(|| String::from("TigerOS Publisher"));
    let text = trust_file_text(&[(name.clone(), key.public_key())]);
    let out = opts.native_path.clone().unwrap_or_else(|| crate::util::build_dir().join("trusted-publishers"));
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&out, text)?;
    println!("trusted publisher: {name} ({}...)", &key.public_hex()[..16]);
    println!("trust file: {}", out.display());
    println!("`cargo xtask image`, `installer-images` and `app-run` install it as /etc/trusted-publishers when it exists.");
    Ok(())
}
