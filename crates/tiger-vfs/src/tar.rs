//! Minimal ustar (POSIX tar) reader and writer.
//!
//! The build tooling packs `assets/initramfs/` into an archive that Limine
//! loads as a boot module; the kernel unpacks it into the root RAM filesystem.
//! Only regular files and directories are supported — enough for an initial
//! RAM filesystem — and checksums are verified.

use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;

use crate::error::VfsError;
use crate::fs::{FileSystem, NodeKind, create_dir_all};
use crate::path;

const BLOCK: usize = 512;

/// Errors while reading or writing an archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TarError {
    /// The archive ends in the middle of a header or file body.
    Truncated,
    /// A header checksum does not match its contents.
    BadChecksum,
    /// A numeric header field is not valid octal.
    BadNumber,
    /// The archive uses a feature this reader does not implement (GNU long names).
    Unsupported,
    /// A member path is invalid or too long for the ustar format.
    InvalidPath,
    /// Unpacking into the filesystem failed.
    Fs(VfsError),
    /// A member marked as compressed could not be decompressed.
    Decompress,
}

impl fmt::Display for TarError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => f.write_str("archive is truncated"),
            Self::BadChecksum => f.write_str("header checksum mismatch"),
            Self::BadNumber => f.write_str("malformed numeric field"),
            Self::Unsupported => f.write_str("unsupported tar feature"),
            Self::InvalidPath => f.write_str("invalid member path"),
            Self::Fs(e) => write!(f, "filesystem error: {e}"),
            Self::Decompress => f.write_str("a compressed member is damaged"),
        }
    }
}

impl From<VfsError> for TarError {
    fn from(e: VfsError) -> Self {
        Self::Fs(e)
    }
}

/// One archive member.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TarEntry<'a> {
    /// Normalised absolute path.
    pub path: String,
    pub kind: NodeKind,
    pub mode: u32,
    pub data: &'a [u8],
}

/// Counts reported by [`unpack`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UnpackStats {
    pub directories: usize,
    pub files: usize,
    pub bytes: usize,
}

fn parse_octal(field: &[u8]) -> Result<u64, TarError> {
    let mut value = 0u64;
    let mut seen_digit = false;
    for &b in field {
        match b {
            b'0'..=b'7' => {
                value = value.checked_mul(8).and_then(|v| v.checked_add(u64::from(b - b'0'))).ok_or(TarError::BadNumber)?;
                seen_digit = true;
            }
            b' ' | 0 if !seen_digit => {}
            b' ' | 0 => break,
            _ => return Err(TarError::BadNumber),
        }
    }
    Ok(value)
}

fn field_str(field: &[u8]) -> &[u8] {
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    &field[..end]
}

fn checksum(header: &[u8]) -> u64 {
    header.iter().enumerate().map(|(i, &b)| if (148..156).contains(&i) { u64::from(b' ') } else { u64::from(b) }).sum()
}

/// Parses every regular file and directory in `archive`.
pub fn entries(archive: &[u8]) -> Result<Vec<TarEntry<'_>>, TarError> {
    let mut out = Vec::new();
    let mut offset = 0;
    loop {
        if offset + BLOCK > archive.len() {
            // A well-formed archive ends with zero blocks; tolerate a bare end.
            if offset == archive.len() {
                break;
            }
            return Err(TarError::Truncated);
        }
        let header = &archive[offset..offset + BLOCK];
        if header.iter().all(|&b| b == 0) {
            break; // end-of-archive marker
        }
        if parse_octal(&header[148..156])? != checksum(header) {
            return Err(TarError::BadChecksum);
        }
        let size = parse_octal(&header[124..136])? as usize;
        let mode = parse_octal(&header[100..108])? as u32;
        let typeflag = header[156];
        let body_start = offset + BLOCK;
        let body_end = body_start.checked_add(size).ok_or(TarError::Truncated)?;
        if body_end > archive.len() {
            return Err(TarError::Truncated);
        }

        let name = core::str::from_utf8(field_str(&header[0..100])).map_err(|_| TarError::InvalidPath)?;
        let prefix = core::str::from_utf8(field_str(&header[345..500])).map_err(|_| TarError::InvalidPath)?;
        let full = if prefix.is_empty() { name.to_string() } else { alloc::format!("{prefix}/{name}") };

        let kind = match typeflag {
            b'0' | 0 => Some(NodeKind::File),
            b'5' => Some(NodeKind::Directory),
            b'L' | b'K' => return Err(TarError::Unsupported), // GNU long name/link
            _ => None,                                        // symlinks, devices, pax headers: not representable, skipped
        };
        if let Some(kind) = kind {
            let normalised = path::normalize("/", &full).map_err(|_| TarError::InvalidPath)?;
            out.push(TarEntry { path: normalised, kind, mode, data: &archive[body_start..body_end] });
        }
        offset = body_start + size.div_ceil(BLOCK) * BLOCK;
    }
    Ok(out)
}

/// Unpacks an archive into `fs`, creating parent directories as needed.
pub fn unpack(archive: &[u8], fs: &mut dyn FileSystem) -> Result<UnpackStats, TarError> {
    unpack_with(archive, fs, None)
}

/// Suffix the build tooling appends to a member whose body is zlib-compressed.
/// The member is stored in the file system without the suffix.
pub const COMPRESSED_SUFFIX: &str = ".z";

/// Decompresses one member; `None` means the data is damaged.
pub type Inflate<'a> = dyn Fn(&[u8]) -> Option<Vec<u8>> + 'a;

/// Like [`unpack`], and members named `*.z` are passed to `inflate` and stored without the
/// suffix. Only one member is ever decompressed at a time, so the extra memory needed is the
/// size of the largest file, not of the archive.
pub fn unpack_with(archive: &[u8], fs: &mut dyn FileSystem, inflate: Option<&Inflate<'_>>) -> Result<UnpackStats, TarError> {
    let mut stats = UnpackStats::default();
    for entry in entries(archive)? {
        match entry.kind {
            NodeKind::Directory => {
                create_dir_all(fs, &entry.path)?;
                stats.directories += 1;
            }
            NodeKind::File => {
                let (target, decoded) = match (inflate, entry.path.strip_suffix(COMPRESSED_SUFFIX)) {
                    (Some(inflate), Some(name)) => (name, Some(inflate(entry.data).ok_or(TarError::Decompress)?)),
                    _ => (entry.path.as_str(), None),
                };
                if let Some((parent, _)) = path::split_parent(target) {
                    create_dir_all(fs, parent)?;
                }
                let body = decoded.as_deref().unwrap_or(entry.data);
                fs.write_file(target, body)?;
                stats.files += 1;
                stats.bytes += body.len();
            }
        }
    }
    Ok(stats)
}

/// Builds an archive in memory.
#[derive(Default)]
pub struct Builder {
    out: Vec<u8>,
}

impl Builder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a directory member.
    pub fn add_dir(&mut self, path: &str, mode: u32) -> Result<(), TarError> {
        let mut name = path::normalize("/", path).map_err(|_| TarError::InvalidPath)?;
        name.remove(0); // archive paths are relative
        if name.is_empty() {
            return Ok(()); // the root needs no member
        }
        name.push('/');
        self.push_header(&name, mode, 0, b'5')
    }

    /// Adds a regular file member.
    pub fn add_file(&mut self, path: &str, mode: u32, data: &[u8]) -> Result<(), TarError> {
        let mut name = path::normalize("/", path).map_err(|_| TarError::InvalidPath)?;
        name.remove(0);
        if name.is_empty() {
            return Err(TarError::InvalidPath);
        }
        self.push_header(&name, mode, data.len() as u64, b'0')?;
        self.out.extend_from_slice(data);
        self.out.resize(self.out.len().div_ceil(BLOCK) * BLOCK, 0);
        Ok(())
    }

    /// Terminates the archive and returns its bytes.
    pub fn finish(mut self) -> Vec<u8> {
        self.out.resize(self.out.len() + 2 * BLOCK, 0);
        self.out
    }

    fn push_header(&mut self, name: &str, mode: u32, size: u64, typeflag: u8) -> Result<(), TarError> {
        let (prefix, short) = split_name(name)?;
        let mut h = [0u8; BLOCK];
        h[..short.len()].copy_from_slice(short.as_bytes());
        write_octal(&mut h[100..108], u64::from(mode))?;
        write_octal(&mut h[108..116], 0)?; // uid
        write_octal(&mut h[116..124], 0)?; // gid
        write_octal(&mut h[124..136], size)?;
        write_octal(&mut h[136..148], 0)?; // mtime fixed at 0 for reproducible archives
        h[148..156].fill(b' '); // checksum field counts as spaces while summing
        h[156] = typeflag;
        h[257..263].copy_from_slice(b"ustar\0");
        h[263..265].copy_from_slice(b"00");
        h[345..345 + prefix.len()].copy_from_slice(prefix.as_bytes());
        let sum = alloc::format!("{:06o}", checksum(&h));
        h[148..154].copy_from_slice(sum.as_bytes());
        h[154] = 0;
        h[155] = b' ';
        self.out.extend_from_slice(&h);
        Ok(())
    }
}

/// Writes `value` as zero-padded octal filling all but the last byte of
/// `field`, followed by a NUL terminator.
fn write_octal(field: &mut [u8], value: u64) -> Result<(), TarError> {
    let width = field.len() - 1;
    let text = alloc::format!("{value:0width$o}");
    if text.len() != width {
        return Err(TarError::BadNumber); // value does not fit the field
    }
    field[..width].copy_from_slice(text.as_bytes());
    field[width] = 0;
    Ok(())
}

/// Splits a path into ustar `(prefix, name)` fields.
fn split_name(name: &str) -> Result<(&str, &str), TarError> {
    if name.len() <= 100 {
        return Ok(("", name));
    }
    // Directory names carry a trailing slash which must stay in the name field.
    let search_end = name.len().saturating_sub(1);
    for (idx, _) in name[..search_end].match_indices('/').collect::<Vec<_>>().into_iter().rev() {
        let (prefix, rest) = (&name[..idx], &name[idx + 1..]);
        if prefix.len() <= 155 && rest.len() <= 100 {
            return Ok((prefix, rest));
        }
    }
    Err(TarError::InvalidPath)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ramfs::RamFs;

    #[test]
    fn compressed_members_are_stored_decoded_and_others_untouched() {
        let mut b = Builder::new();
        b.add_file("/bin/prog.elf.z", 0o755, b"PACKED").unwrap();
        b.add_file("/etc/plain", 0o644, b"as is").unwrap();
        let archive = b.finish();
        // A stand-in codec: "PACKED" decodes to a longer body.
        let inflate = |data: &[u8]| (data == b"PACKED").then(|| b"the real program bytes".to_vec());
        let mut fs = RamFs::new();
        let stats = unpack_with(&archive, &mut fs, Some(&inflate)).unwrap();
        assert_eq!(stats.files, 2);
        assert_eq!(fs.read_file("/bin/prog.elf").unwrap(), b"the real program bytes");
        assert_eq!(fs.read_file("/etc/plain").unwrap(), b"as is");
        assert!(fs.read_file("/bin/prog.elf.z").is_err());
        // Damaged data is an error, not a silently empty file.
        let mut b = Builder::new();
        b.add_file("/x.z", 0o644, b"garbage").unwrap();
        let mut fs = RamFs::new();
        assert_eq!(unpack_with(&b.finish(), &mut fs, Some(&inflate)), Err(TarError::Decompress));
        // Without a codec the suffix is just part of the name.
        let mut fs = RamFs::new();
        let mut b = Builder::new();
        b.add_file("/y.z", 0o644, b"raw").unwrap();
        unpack(&b.finish(), &mut fs).unwrap();
        assert_eq!(fs.read_file("/y.z").unwrap(), b"raw");
    }

    #[test]
    fn builder_and_reader_roundtrip() {
        let mut b = Builder::new();
        b.add_dir("/etc", 0o755).unwrap();
        b.add_file("/etc/os-release", 0o644, b"NAME=TigerOS\n").unwrap();
        b.add_file("/big", 0o600, &[7u8; 1300]).unwrap();
        b.add_file("/empty", 0o644, b"").unwrap();
        let archive = b.finish();
        assert_eq!(archive.len() % 512, 0);

        let entries = entries(&archive).unwrap();
        assert_eq!(entries.len(), 4);
        assert_eq!(entries[0].path, "/etc");
        assert_eq!(entries[0].kind, NodeKind::Directory);
        assert_eq!(entries[1].data, b"NAME=TigerOS\n");
        assert_eq!(entries[1].mode, 0o644);
        assert_eq!(entries[2].data.len(), 1300);
        assert!(entries[3].data.is_empty());
    }

    #[test]
    fn unpack_creates_tree() {
        let mut b = Builder::new();
        b.add_file("/home/tiger/readme.txt", 0o644, b"hi").unwrap();
        b.add_dir("/tmp", 0o777).unwrap();
        let archive = b.finish();
        let mut fs = RamFs::new();
        let stats = unpack(&archive, &mut fs).unwrap();
        assert_eq!(stats, UnpackStats { directories: 1, files: 1, bytes: 2 });
        assert_eq!(fs.read_file("/home/tiger/readme.txt").unwrap(), b"hi");
        assert_eq!(fs.metadata("/tmp").unwrap().kind, NodeKind::Directory);
    }

    #[test]
    fn long_paths_use_prefix_field() {
        let dir = "d".repeat(60);
        let path = alloc::format!("/{dir}/{dir}/{}", "f".repeat(50));
        let mut b = Builder::new();
        b.add_file(&path, 0o644, b"x").unwrap();
        let archive = b.finish();
        let got = entries(&archive).unwrap();
        assert_eq!(got[0].path, path);
    }

    #[test]
    fn detects_corruption() {
        let mut b = Builder::new();
        b.add_file("/f", 0o644, b"data").unwrap();
        let mut archive = b.finish();
        archive[3] ^= 0xFF; // damage the name
        assert_eq!(entries(&archive), Err(TarError::BadChecksum));

        let mut b = Builder::new();
        b.add_file("/f", 0o644, &[1u8; 600]).unwrap();
        let archive = b.finish();
        assert_eq!(entries(&archive[..700]), Err(TarError::Truncated));
    }

    #[test]
    fn empty_archive_is_valid() {
        assert!(entries(&Builder::new().finish()).unwrap().is_empty());
        assert!(entries(&[]).unwrap().is_empty());
    }

    #[test]
    fn rejects_unrepresentable_names() {
        let too_long = alloc::format!("/{}", "x".repeat(300));
        assert_eq!(Builder::new().add_file(&too_long, 0o644, b""), Err(TarError::InvalidPath));
    }

    #[test]
    fn octal_parsing() {
        assert_eq!(parse_octal(b"0000644\0").unwrap(), 0o644);
        assert_eq!(parse_octal(b"  17 \0\0").unwrap(), 0o17);
        assert_eq!(parse_octal(b"12x"), Err(TarError::BadNumber));
    }
}
