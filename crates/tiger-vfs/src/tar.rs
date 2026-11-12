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
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UnpackStats {
    pub directories: usize,
    pub files: usize,
    pub bytes: usize,
    /// Compressed members that were skipped, with the reason. The rest of the archive is still
    /// unpacked; the caller decides whether a missing file is fatal.
    pub damaged: Vec<(String, InflateError)>,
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

/// Why a compressed member was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InflateError {
    /// Not a valid zlib stream: bad header, bad deflate data, checksum mismatch or truncated input.
    Corrupt,
    /// The stream is valid but expands past the allowed size (a decompression bomb, or a limit set
    /// too low).
    TooLarge,
    /// Bytes follow the end of the zlib stream, so the member is not exactly what the builder wrote.
    TrailingData,
    /// The output buffer could not be allocated.
    OutOfMemory,
}

impl fmt::Display for InflateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Corrupt => "not a valid zlib stream",
            Self::TooLarge => "expands past the size limit",
            Self::TrailingData => "data follows the end of the zlib stream",
            Self::OutOfMemory => "out of memory for the decompressed data",
        })
    }
}

/// Decompresses a zlib stream into a new buffer of at most `max_output` bytes.
///
/// The whole input must be exactly one stream (header, deflate data and a verified Adler-32). The
/// output buffer is grown with `try_reserve`, so a failed allocation is an error, not a panic; the
/// only infallible allocation is the decompressor's own fixed state of a few KiB.
pub fn inflate_zlib(data: &[u8], max_output: usize) -> Result<Vec<u8>, InflateError> {
    use miniz_oxide::inflate::TINFLStatus;
    use miniz_oxide::inflate::core::{DecompressorOxide, decompress, inflate_flags};

    fn grow(out: &mut Vec<u8>, new_len: usize) -> Result<(), InflateError> {
        out.try_reserve_exact(new_len.saturating_sub(out.len())).map_err(|_| InflateError::OutOfMemory)?;
        out.resize(new_len, 0);
        Ok(())
    }

    let flags = inflate_flags::TINFL_FLAG_PARSE_ZLIB_HEADER | inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF;
    let mut out: Vec<u8> = Vec::new();
    grow(&mut out, data.len().saturating_mul(2).clamp(4096, max_output.max(1)).min(max_output))?;
    let mut state = alloc::boxed::Box::<DecompressorOxide>::default();
    let mut input = data;
    let mut written = 0usize;
    loop {
        let (status, used, produced) = decompress(&mut state, input, &mut out, written, flags);
        written += produced;
        if used > input.len() || written > out.len() {
            return Err(InflateError::Corrupt);
        }
        input = &input[used..];
        match status {
            TINFLStatus::Done => {
                if !input.is_empty() {
                    return Err(InflateError::TrailingData);
                }
                out.truncate(written);
                return Ok(out);
            }
            TINFLStatus::HasMoreOutput => {
                if out.len() >= max_output {
                    return Err(InflateError::TooLarge);
                }
                let new_len = out.len().saturating_mul(2).min(max_output);
                grow(&mut out, new_len)?;
            }
            _ => return Err(InflateError::Corrupt),
        }
    }
}

/// Limits applied to compressed members.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InflateLimits {
    /// Largest decompressed size of one member.
    pub member_bytes: usize,
    /// Largest total decompressed size of all members, so many small bombs cannot exhaust memory.
    pub total_bytes: usize,
}

/// Like [`unpack`], and members named `*.z` are inflated (see [`inflate_zlib`]) and stored without
/// the suffix. Only one member is ever decompressed at a time, so the extra memory needed is the
/// size of the largest file, not of the archive.
///
/// A member that cannot be inflated is skipped and listed in [`UnpackStats::damaged`]; nothing else
/// in the archive is affected. Structural archive errors still fail the whole call.
pub fn unpack_with(archive: &[u8], fs: &mut dyn FileSystem, limits: Option<InflateLimits>) -> Result<UnpackStats, TarError> {
    let mut stats = UnpackStats::default();
    let mut inflated_total = 0usize;
    for entry in entries(archive)? {
        match entry.kind {
            NodeKind::Directory => {
                create_dir_all(fs, &entry.path)?;
                stats.directories += 1;
            }
            NodeKind::File => {
                let (target, decoded) = match (limits, entry.path.strip_suffix(COMPRESSED_SUFFIX)) {
                    (Some(limits), Some(name)) => {
                        let room = limits.total_bytes.saturating_sub(inflated_total).min(limits.member_bytes);
                        match inflate_zlib(entry.data, room) {
                            Ok(bytes) => {
                                inflated_total = inflated_total.saturating_add(bytes.len());
                                (name, Some(bytes))
                            }
                            Err(reason) => {
                                stats.damaged.push((entry.path.clone(), reason));
                                continue;
                            }
                        }
                    }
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

    fn zlib(data: &[u8]) -> Vec<u8> {
        miniz_oxide::deflate::compress_to_vec_zlib(data, 6)
    }

    const LIMITS: InflateLimits = InflateLimits { member_bytes: 1 << 20, total_bytes: 4 << 20 };

    #[test]
    fn compressed_members_are_stored_decoded_and_others_untouched() {
        let program: Vec<u8> = (0..30_000u32).map(|i| (i * 7 % 251) as u8).collect();
        let mut b = Builder::new();
        b.add_file("/bin/prog.elf.z", 0o755, &zlib(&program)).unwrap();
        b.add_file("/bin/empty.elf.z", 0o755, &zlib(b"")).unwrap();
        b.add_file("/etc/plain", 0o644, b"as is").unwrap();
        let archive = b.finish();
        let mut fs = RamFs::new();
        let stats = unpack_with(&archive, &mut fs, Some(LIMITS)).unwrap();
        assert_eq!(stats.files, 3);
        assert!(stats.damaged.is_empty());
        assert_eq!(fs.read_file("/bin/prog.elf").unwrap(), program);
        assert_eq!(fs.read_file("/bin/empty.elf").unwrap(), b"");
        assert_eq!(fs.read_file("/etc/plain").unwrap(), b"as is");
        assert!(fs.read_file("/bin/prog.elf.z").is_err());
        // Without limits there is no codec: the suffix is just part of the name.
        let mut fs = RamFs::new();
        let mut b = Builder::new();
        b.add_file("/y.z", 0o644, b"raw").unwrap();
        unpack(&b.finish(), &mut fs).unwrap();
        assert_eq!(fs.read_file("/y.z").unwrap(), b"raw");
    }

    #[test]
    fn round_trips_many_shapes_byte_for_byte() {
        let mut seed = 0x1234_5678u32;
        let mut next = move || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 24) as u8
        };
        for len in [0usize, 1, 2, 255, 256, 4095, 4096, 4097, 20_000, 70_000] {
            let random: Vec<u8> = (0..len).map(|_| next()).collect();
            let runs: Vec<u8> = (0..len).map(|i| (i / 97) as u8).collect();
            for data in [random, runs] {
                assert_eq!(inflate_zlib(&zlib(&data), 1 << 20).unwrap(), data, "length {len}");
            }
        }
    }

    #[test]
    fn damaged_members_are_skipped_and_named_and_the_rest_still_unpacks() {
        let good = zlib(&[5u8; 5000]);
        let mut truncated = zlib(&(0..9000u32).map(|i| (i % 253) as u8).collect::<Vec<_>>());
        truncated.truncate(truncated.len() / 2);
        let mut flipped = zlib(&(0..9000u32).map(|i| (i % 253) as u8).collect::<Vec<_>>());
        let middle = flipped.len() / 2;
        flipped[middle] ^= 0x10;
        let mut trailing = zlib(b"complete stream");
        trailing.push(0);
        let mut b = Builder::new();
        b.add_file("/bin/a-good.elf.z", 0o755, &good).unwrap();
        b.add_file("/bin/b-truncated.elf.z", 0o755, &truncated).unwrap();
        b.add_file("/bin/c-flipped.elf.z", 0o755, &flipped).unwrap();
        b.add_file("/bin/d-garbage.elf.z", 0o755, b"this is not zlib at all").unwrap();
        b.add_file("/bin/e-empty.elf.z", 0o755, b"").unwrap();
        b.add_file("/bin/f-trailing.elf.z", 0o755, &trailing).unwrap();
        b.add_file("/bin/g-good.elf.z", 0o755, &good).unwrap();
        let mut fs = RamFs::new();
        let stats = unpack_with(&b.finish(), &mut fs, Some(LIMITS)).unwrap();
        let names: Vec<(&str, InflateError)> = stats.damaged.iter().map(|(n, e)| (n.as_str(), *e)).collect();
        assert_eq!(
            names,
            [
                ("/bin/b-truncated.elf.z", InflateError::Corrupt),
                ("/bin/c-flipped.elf.z", InflateError::Corrupt),
                ("/bin/d-garbage.elf.z", InflateError::Corrupt),
                ("/bin/e-empty.elf.z", InflateError::Corrupt),
                ("/bin/f-trailing.elf.z", InflateError::TrailingData),
            ]
        );
        // The good members around them are intact, and no damaged member left a partial file.
        assert_eq!(fs.read_file("/bin/a-good.elf").unwrap(), [5u8; 5000]);
        assert_eq!(fs.read_file("/bin/g-good.elf").unwrap(), [5u8; 5000]);
        for name in ["b-truncated", "c-flipped", "d-garbage", "e-empty", "f-trailing"] {
            assert!(fs.read_file(&alloc::format!("/bin/{name}.elf")).is_err(), "{name} must not exist");
        }
        assert_eq!(stats.files, 2);
    }

    #[test]
    fn decompression_bombs_are_bounded_per_member_and_in_total() {
        let bomb = zlib(&vec![0u8; 4 << 20]);
        assert!(bomb.len() < 8 * 1024, "the test needs a high ratio: {}", bomb.len());
        assert_eq!(inflate_zlib(&bomb, 64 * 1024), Err(InflateError::TooLarge));
        assert_eq!(inflate_zlib(&bomb, (4 << 20) - 1), Err(InflateError::TooLarge));
        assert_eq!(inflate_zlib(&bomb, 4 << 20).map(|v| v.len()), Ok(4 << 20));
        // Each member alone is allowed; together they pass the total.
        let part = zlib(&vec![1u8; 40 * 1024]);
        let mut b = Builder::new();
        for n in 0..4 {
            b.add_file(&alloc::format!("/p{n}.elf.z"), 0o755, &part).unwrap();
        }
        let limits = InflateLimits { member_bytes: 64 * 1024, total_bytes: 100 * 1024 };
        let mut fs = RamFs::new();
        let stats = unpack_with(&b.finish(), &mut fs, Some(limits)).unwrap();
        assert_eq!(stats.files, 2);
        let reasons: Vec<InflateError> = stats.damaged.iter().map(|(_, e)| *e).collect();
        assert_eq!(reasons, [InflateError::TooLarge, InflateError::TooLarge]);
        assert!(stats.bytes <= limits.total_bytes);
    }

    #[test]
    fn every_truncation_of_a_stream_is_rejected_never_a_short_success() {
        let data: Vec<u8> = (0..3000u32).map(|i| (i % 13) as u8).collect();
        let stream = zlib(&data);
        for cut in 0..stream.len() {
            assert!(inflate_zlib(&stream[..cut], 1 << 20).is_err(), "cut at {cut} of {}", stream.len());
        }
        assert_eq!(inflate_zlib(&stream, 1 << 20).unwrap(), data);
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
        assert_eq!(stats, UnpackStats { directories: 1, files: 1, bytes: 2, damaged: Vec::new() });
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
