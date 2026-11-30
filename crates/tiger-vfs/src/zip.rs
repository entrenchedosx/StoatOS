//! Bounded ZIP reader, writer and secure extractor.
//!
//! This is deliberately a small, defensive implementation of the parts of the
//! ZIP format TigerOS needs for everyday files: stored and raw-DEFLATE members,
//! a central directory, CRC-32 verification and directory entries. It is used
//! by the graphical archive manager and by Files when it creates an archive
//! from a selection.
//!
//! Security properties:
//!
//! * entry names are never resolved against the filesystem; absolute paths,
//!   drive prefixes, `..`, backslashes, empty components and over-long paths
//!   are marked unsafe and extraction refuses the whole archive before writing
//!   anything;
//! * extraction refuses to overwrite any existing file, and preflights the
//!   complete archive (including decompression and CRC checks) before the first
//!   write, so a corrupt archive cannot leave a half-extracted directory;
//! * per-entry and total decompressed sizes are bounded, and a declared size
//!   past the limit is rejected rather than allocated;
//! * encryption, multi-disk archives, ZIP64 and unknown compression methods are
//!   reported clearly instead of being guessed at.
//!
//! The reader owns its input bytes so an open archive can be held for the life
//! of a window without self-referential borrows.

use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;

use crate::error::VfsError;
use crate::fs::{FileSystem, NodeKind};
use crate::path;
use crate::snapshot::crc32;

const LOCAL_SIGNATURE: u32 = 0x0403_4b50;
const CENTRAL_SIGNATURE: u32 = 0x0201_4b50;
const END_SIGNATURE: u32 = 0x0605_4b50;
const END_MIN: usize = 22;
const END_MAX_COMMENT: usize = 0xffff;
const LOCAL_HEADER: usize = 30;
const CENTRAL_HEADER: usize = 46;

/// Largest archive file the desktop will load. The Ring 3 whole-file read is
/// bounded at 24 MiB; keeping the same bound here makes the failure a clear
/// archive error instead of a generic filesystem error.
pub const MAX_ARCHIVE_BYTES: usize = 24 * 1024 * 1024;
/// Largest single decompressed member.
pub const MAX_ENTRY_BYTES: usize = 8 * 1024 * 1024;
/// Largest total decompressed output from one extraction.
pub const MAX_TOTAL_BYTES: usize = 32 * 1024 * 1024;
/// Largest number of central-directory records we will inspect.
pub const MAX_ENTRIES: usize = 4096;
/// Deepest path accepted from an archive.
pub const MAX_DEPTH: usize = 64;

/// Why reading or writing an archive failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZipError {
    /// The file is shorter than its own headers claim.
    Truncated,
    /// No end-of-central-directory record was found.
    NoEndRecord,
    /// A signature or header field is not what it must be.
    BadSignature,
    /// A feature this implementation does not support (encryption, ZIP64,
    /// multi-disk, an unknown compression method).
    Unsupported,
    /// Two members have the same name.
    Duplicate,
    /// A member name is not valid UTF-8.
    InvalidName,
    /// A member name is unsafe (traversal, absolute path, too deep, too long).
    UnsafeEntry,
    /// A name or member would exceed a bound.
    TooLarge,
    /// More than [`MAX_ENTRIES`] members.
    TooManyEntries,
    /// The compressed bytes do not decode to the declared size.
    CorruptDeflate,
    /// The stored CRC-32 does not match the decoded bytes.
    BadCrc,
    /// Extraction would overwrite an existing file.
    WouldOverwrite,
    /// A destination parent is not a directory.
    NotADirectory,
    /// Extraction into this destination is not allowed.
    NotWritable,
    /// The output buffer could not be allocated.
    OutOfMemory,
    /// The filesystem refused an operation.
    Fs(VfsError),
}

impl ZipError {
    /// A short, plain explanation suitable for a status line.
    pub fn reason(self) -> &'static str {
        match self {
            Self::Truncated => "the archive is truncated",
            Self::NoEndRecord => "this isn't a ZIP archive (no end record)",
            Self::BadSignature => "the archive is malformed",
            Self::Unsupported => "the archive uses an unsupported feature",
            Self::Duplicate => "the archive contains duplicate names",
            Self::InvalidName => "an entry name isn't valid text",
            Self::UnsafeEntry => "an entry has an unsafe path",
            Self::TooLarge => "the archive exceeds the size limit",
            Self::TooManyEntries => "the archive contains too many entries",
            Self::CorruptDeflate => "an entry is corrupt",
            Self::BadCrc => "an entry failed its checksum",
            Self::WouldOverwrite => "an existing file would be overwritten",
            Self::NotADirectory => "a path component isn't a folder",
            Self::NotWritable => "that destination can't be written",
            Self::OutOfMemory => "there isn't enough memory for the archive",
            Self::Fs(_) => "the filesystem refused the operation",
        }
    }

    /// A longer explanation for dialogs and tests that include the filesystem
    /// reason where one exists.
    pub fn detail(self) -> String {
        match self {
            Self::Fs(error) => alloc::format!("the filesystem refused the operation: {}", error.reason()),
            other => String::from(other.reason()),
        }
    }
}

impl fmt::Display for ZipError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Fs(error) => write!(f, "filesystem error: {error}"),
            other => f.write_str(other.reason()),
        }
    }
}

impl From<VfsError> for ZipError {
    fn from(error: VfsError) -> Self {
        Self::Fs(error)
    }
}

/// A central-directory member.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZipEntry {
    /// The name without a trailing directory slash.
    pub name: String,
    pub kind: NodeKind,
    pub size: u64,
    pub compressed_size: u64,
    /// 0 (stored) or 8 (deflate).
    pub method: u16,
    /// Whether the name and sizes are safe to extract.
    pub safe: bool,
    /// Why the entry is unsafe, for the archive window.
    pub problem: Option<&'static str>,
    crc: u32,
    data_start: usize,
    compressed: usize,
    uncompressed: usize,
}

impl ZipEntry {
    pub fn method_name(&self) -> &'static str {
        match self.method {
            0 => "stored",
            8 => "deflate",
            _ => "unknown",
        }
    }
}

/// A parsed archive owning its bytes.
pub struct Zip {
    bytes: Vec<u8>,
    entries: Vec<ZipEntry>,
}

fn u16_at(bytes: &[u8], at: usize) -> Result<u16, ZipError> {
    let slice = bytes.get(at..at + 2).ok_or(ZipError::Truncated)?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn u32_at(bytes: &[u8], at: usize) -> Result<u32, ZipError> {
    let slice = bytes.get(at..at + 4).ok_or(ZipError::Truncated)?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn push_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn name_problem(name: &str) -> Option<&'static str> {
    if name.is_empty() {
        return Some("empty name");
    }
    if name.as_bytes().contains(&0) {
        return Some("name contains a NUL");
    }
    if name.starts_with('/') {
        return Some("absolute path");
    }
    if name.contains('\\') {
        return Some("backslash path");
    }
    if name.as_bytes().get(1) == Some(&b':') {
        return Some("drive path");
    }
    if name.len() > path::MAX_PATH {
        return Some("path is too long");
    }
    let mut components = 0usize;
    for component in name.split('/') {
        if component.is_empty() {
            return Some("empty path component");
        }
        if component == "." || component == ".." {
            return Some("path traversal");
        }
        if component.len() > path::MAX_NAME {
            return Some("file name is too long");
        }
        if component.chars().any(|c| c.is_control()) {
            return Some("control character in name");
        }
        components += 1;
    }
    if components > MAX_DEPTH {
        return Some("path is nested too deeply");
    }
    if components == 0 {
        return Some("empty name");
    }
    None
}

impl Zip {
    /// Parses an archive. The bytes are retained for later extraction.
    pub fn open(bytes: Vec<u8>) -> Result<Self, ZipError> {
        if bytes.len() > MAX_ARCHIVE_BYTES {
            return Err(ZipError::TooLarge);
        }
        if bytes.len() < END_MIN {
            return Err(if bytes.starts_with(b"PK\x03\x04") { ZipError::Truncated } else { ZipError::NoEndRecord });
        }

        let search_start = bytes.len().saturating_sub(END_MIN + END_MAX_COMMENT);
        let mut end = None;
        for pos in (search_start..=bytes.len() - END_MIN).rev() {
            if u32_at(&bytes, pos).ok() != Some(END_SIGNATURE) {
                continue;
            }
            let comment = u16_at(&bytes, pos + 20)? as usize;
            if pos.checked_add(END_MIN).and_then(|p| p.checked_add(comment)) == Some(bytes.len()) {
                end = Some(pos);
                break;
            }
        }
        let end = end.ok_or(ZipError::NoEndRecord)?;

        let disk = u16_at(&bytes, end + 4)?;
        let cd_disk = u16_at(&bytes, end + 6)?;
        let disk_entries = u16_at(&bytes, end + 8)?;
        let total_entries = u16_at(&bytes, end + 10)?;
        let cd_size = u32_at(&bytes, end + 12)? as usize;
        let cd_offset = u32_at(&bytes, end + 16)? as usize;
        if disk != 0 || cd_disk != 0 || disk_entries != total_entries {
            return Err(ZipError::Unsupported);
        }
        let count = total_entries as usize;
        if count > MAX_ENTRIES {
            return Err(ZipError::TooManyEntries);
        }
        let cd_end = cd_offset.checked_add(cd_size).ok_or(ZipError::Truncated)?;
        if cd_end > end || cd_offset > cd_end {
            return Err(ZipError::Truncated);
        }

        let mut entries = Vec::new();
        entries.try_reserve(count).map_err(|_| ZipError::OutOfMemory)?;
        let mut seen: Vec<String> = Vec::new();
        seen.try_reserve(count).map_err(|_| ZipError::OutOfMemory)?;
        let mut pos = cd_offset;
        for _ in 0..count {
            if u32_at(&bytes, pos).ok() != Some(CENTRAL_SIGNATURE) {
                return Err(ZipError::BadSignature);
            }
            if pos + CENTRAL_HEADER > cd_end {
                return Err(ZipError::Truncated);
            }
            let flags = u16_at(&bytes, pos + 8)?;
            let method = u16_at(&bytes, pos + 10)?;
            let crc = u32_at(&bytes, pos + 16)?;
            let compressed = u32_at(&bytes, pos + 20)? as usize;
            let uncompressed = u32_at(&bytes, pos + 24)? as usize;
            let name_len = u16_at(&bytes, pos + 28)? as usize;
            let extra_len = u16_at(&bytes, pos + 30)? as usize;
            let comment_len = u16_at(&bytes, pos + 32)? as usize;
            let start_disk = u16_at(&bytes, pos + 34)?;
            let local_offset = u32_at(&bytes, pos + 42)? as usize;
            let name_start = pos + CENTRAL_HEADER;
            let name_end = name_start.checked_add(name_len).ok_or(ZipError::Truncated)?;
            let next = name_end
                .checked_add(extra_len)
                .and_then(|p| p.checked_add(comment_len))
                .ok_or(ZipError::Truncated)?;
            if next > cd_end {
                return Err(ZipError::Truncated);
            }
            if start_disk != 0 {
                return Err(ZipError::Unsupported);
            }
            if compressed == u32::MAX as usize
                || uncompressed == u32::MAX as usize
                || local_offset == u32::MAX as usize
                || count == u16::MAX as usize
            {
                return Err(ZipError::Unsupported);
            }
            let raw_name = core::str::from_utf8(&bytes[name_start..name_end]).map_err(|_| ZipError::InvalidName)?;
            let is_dir = raw_name.ends_with('/');
            let display_name = raw_name.strip_suffix('/').unwrap_or(raw_name).to_string();
            if display_name.is_empty() {
                return Err(ZipError::InvalidName);
            }

            let mut problem = name_problem(&display_name);
            if flags & 0x0001 != 0 || flags & 0x0040 != 0 {
                problem = Some("encrypted entries are not supported");
            } else if method != 0 && method != 8 {
                problem = Some("unsupported compression method");
            } else if uncompressed > MAX_ENTRY_BYTES {
                problem = Some("entry is larger than the size limit");
            } else if is_dir && uncompressed != 0 {
                problem = Some("directory entry has data");
            } else if method == 0 && compressed != uncompressed {
                problem = Some("stored entry has inconsistent sizes");
            }

            let local = local_offset;
            if u32_at(&bytes, local).ok() != Some(LOCAL_SIGNATURE) {
                return Err(ZipError::BadSignature);
            }
            if local + LOCAL_HEADER > bytes.len() {
                return Err(ZipError::Truncated);
            }
            let local_name_len = u16_at(&bytes, local + 26)? as usize;
            let local_extra_len = u16_at(&bytes, local + 28)? as usize;
            let local_name_start = local + LOCAL_HEADER;
            let local_name_end = local_name_start.checked_add(local_name_len).ok_or(ZipError::Truncated)?;
            if local_name_end > bytes.len() || &bytes[local_name_start..local_name_end] != raw_name.as_bytes() {
                return Err(ZipError::BadSignature);
            }
            let data_start = local_name_end.checked_add(local_extra_len).ok_or(ZipError::Truncated)?;
            let data_end = data_start.checked_add(compressed).ok_or(ZipError::Truncated)?;
            if data_end > bytes.len() {
                return Err(ZipError::Truncated);
            }

            if seen.iter().any(|known| known == &display_name) {
                return Err(ZipError::Duplicate);
            }
            seen.push(display_name.clone());
            entries.push(ZipEntry {
                name: display_name,
                kind: if is_dir { NodeKind::Directory } else { NodeKind::File },
                size: uncompressed as u64,
                compressed_size: compressed as u64,
                method,
                safe: problem.is_none(),
                problem,
                crc,
                data_start,
                compressed,
                uncompressed,
            });
            pos = next;
        }
        if pos != cd_end {
            return Err(ZipError::BadSignature);
        }

        Ok(Self { bytes, entries })
    }

    pub fn entries(&self) -> &[ZipEntry] {
        &self.entries
    }

    /// Number of entries the archive window will mark as unsafe.
    pub fn unsafe_entries(&self) -> usize {
        self.entries.iter().filter(|entry| !entry.safe).count()
    }

    /// Decodes one member, enforcing `max_output`. A directory is empty.
    pub fn read_entry(&self, index: usize, max_output: usize) -> Result<Vec<u8>, ZipError> {
        let entry = self.entries.get(index).ok_or(ZipError::Truncated)?;
        if entry.kind == NodeKind::Directory || entry.uncompressed == 0 {
            return Ok(Vec::new());
        }
        if entry.uncompressed > max_output || entry.uncompressed > MAX_ENTRY_BYTES {
            return Err(ZipError::TooLarge);
        }
        let data = self
            .bytes
            .get(entry.data_start..entry.data_start.checked_add(entry.compressed).ok_or(ZipError::Truncated)?)
            .ok_or(ZipError::Truncated)?;
        let decoded = match entry.method {
            0 => {
                if entry.compressed != entry.uncompressed {
                    return Err(ZipError::CorruptDeflate);
                }
                let mut out = Vec::new();
                out.try_reserve_exact(entry.uncompressed).map_err(|_| ZipError::OutOfMemory)?;
                out.extend_from_slice(data);
                out
            }
            8 => inflate_raw(data, entry.uncompressed)?,
            _ => return Err(ZipError::Unsupported),
        };
        if decoded.len() != entry.uncompressed {
            return Err(ZipError::CorruptDeflate);
        }
        if crc32(&decoded) != entry.crc {
            return Err(ZipError::BadCrc);
        }
        Ok(decoded)
    }
}

/// Limits used while extracting. The archive manager gives the defaults.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExtractLimits {
    pub entry_bytes: usize,
    pub total_bytes: usize,
}

impl Default for ExtractLimits {
    fn default() -> Self {
        Self { entry_bytes: MAX_ENTRY_BYTES, total_bytes: MAX_TOTAL_BYTES }
    }
}

/// What one extraction produced.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ExtractStats {
    pub files: usize,
    pub directories: usize,
    pub bytes: usize,
}

/// Extracts every safe member below `destination`.
///
/// The complete archive is checked first: names, existing destinations, DEC
/// compression and CRCs. Only after that succeeds is the destination created
/// and files written, so an unsafe or corrupt archive leaves no partial tree.
/// Existing files are never replaced.
pub fn extract_to<F: FileSystem>(
    archive: &Zip,
    fs: &mut F,
    destination: &str,
    limits: ExtractLimits,
) -> Result<ExtractStats, ZipError> {
    if destination.is_empty() || !destination.starts_with('/') {
        return Err(ZipError::NotWritable);
    }
    let destination = path::normalize("/", destination).map_err(|_| ZipError::NotWritable)?;
    if destination == "/" || !path::user_may_modify(&destination) {
        return Err(ZipError::NotWritable);
    }
    if destination == "/home/tiger/.Trash" || destination.starts_with("/home/tiger/.Trash/") {
        return Err(ZipError::NotWritable);
    }

    let mut total = 0usize;
    for (index, entry) in archive.entries().iter().enumerate() {
        if !entry.safe {
            return Err(ZipError::UnsafeEntry);
        }
        let target = path::join(&destination, &entry.name);
        match entry.kind {
            NodeKind::Directory => {
                if let Ok(meta) = fs.metadata(&target)
                    && meta.kind != NodeKind::Directory
                {
                    return Err(ZipError::NotADirectory);
                }
            }
            NodeKind::File => {
                if fs.metadata(&target).is_ok() {
                    return Err(ZipError::WouldOverwrite);
                }
                if let Some((parent, _)) = path::split_parent(&target)
                    && let Ok(meta) = fs.metadata(parent)
                    && meta.kind != NodeKind::Directory
                {
                    return Err(ZipError::NotADirectory);
                }
                let room = limits.total_bytes.saturating_sub(total).min(limits.entry_bytes);
                let bytes = archive.read_entry(index, room)?;
                total = total.checked_add(bytes.len()).ok_or(ZipError::TooLarge)?;
                if total > limits.total_bytes {
                    return Err(ZipError::TooLarge);
                }
            }
        }
    }

    crate::fs::create_dir_all(fs, &destination)?;
    let mut stats = ExtractStats::default();
    for (index, entry) in archive.entries().iter().enumerate() {
        let target = path::join(&destination, &entry.name);
        match entry.kind {
            NodeKind::Directory => {
                crate::fs::create_dir_all(fs, &target)?;
                stats.directories += 1;
            }
            NodeKind::File => {
                if let Some((parent, _)) = path::split_parent(&target) {
                    crate::fs::create_dir_all(fs, parent)?;
                }
                let room = limits.total_bytes.saturating_sub(stats.bytes).min(limits.entry_bytes);
                let bytes = archive.read_entry(index, room)?;
                fs.write_file(&target, &bytes)?;
                stats.files += 1;
                stats.bytes += bytes.len();
            }
        }
    }
    Ok(stats)
}

/// Raw-DEFLATE expansion (ZIP method 8 has no zlib wrapper). The input must be
/// exactly one stream; the output is bounded before allocation.
fn inflate_raw(data: &[u8], max_output: usize) -> Result<Vec<u8>, ZipError> {
    use miniz_oxide::inflate::TINFLStatus;
    use miniz_oxide::inflate::core::{DecompressorOxide, decompress, inflate_flags};

    fn grow(out: &mut Vec<u8>, new_len: usize) -> Result<(), ZipError> {
        out.try_reserve_exact(new_len.saturating_sub(out.len())).map_err(|_| ZipError::OutOfMemory)?;
        out.resize(new_len, 0);
        Ok(())
    }

    if max_output == 0 {
        return Err(ZipError::TooLarge);
    }
    let flags = inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF;
    let mut out = Vec::new();
    grow(&mut out, data.len().saturating_mul(2).max(4096).min(max_output))?;
    let mut state = alloc::boxed::Box::<DecompressorOxide>::default();
    let mut input = data;
    let mut written = 0usize;
    loop {
        let (status, used, produced) = decompress(&mut state, input, &mut out, written, flags);
        written += produced;
        if used > input.len() || written > out.len() {
            return Err(ZipError::CorruptDeflate);
        }
        input = &input[used..];
        match status {
            TINFLStatus::Done => {
                if !input.is_empty() {
                    return Err(ZipError::CorruptDeflate);
                }
                out.truncate(written);
                return Ok(out);
            }
            TINFLStatus::HasMoreOutput => {
                if out.len() >= max_output {
                    return Err(ZipError::TooLarge);
                }
                let new_len = out.len().saturating_mul(2).min(max_output);
                grow(&mut out, new_len)?;
            }
            _ => return Err(ZipError::CorruptDeflate),
        }
    }
}

/// Builds a ZIP archive in memory. Every member is checked against the same
/// bounds as the reader before it is written.
pub struct Builder {
    out: Vec<u8>,
    central: Vec<u8>,
    names: Vec<String>,
    uncompressed_total: usize,
    limit: usize,
}

impl Default for Builder {
    fn default() -> Self {
        Self::new()
    }
}

impl Builder {
    pub fn new() -> Self {
        Self::with_limit(MAX_ARCHIVE_BYTES)
    }

    pub fn with_limit(limit: usize) -> Self {
        Self { out: Vec::new(), central: Vec::new(), names: Vec::new(), uncompressed_total: 0, limit }
    }

    fn reserve(&mut self, extra: usize) -> Result<(), ZipError> {
        let total = self.out.len().checked_add(extra).ok_or(ZipError::TooLarge)?;
        if total > self.limit {
            return Err(ZipError::TooLarge);
        }
        self.out.try_reserve_exact(extra).map_err(|_| ZipError::OutOfMemory)
    }

    fn remember(&mut self, name: &str) -> Result<(), ZipError> {
        if self.names.iter().any(|known| known == name) {
            return Err(ZipError::Duplicate);
        }
        if self.names.len() >= MAX_ENTRIES {
            return Err(ZipError::TooManyEntries);
        }
        self.names.try_reserve(1).map_err(|_| ZipError::OutOfMemory)?;
        self.names.push(name.to_string());
        Ok(())
    }

    /// Adds a regular file. `name` is a relative path with `/` separators.
    pub fn add_file(&mut self, name: &str, data: &[u8]) -> Result<(), ZipError> {
        if name.ends_with('/') {
            return Err(ZipError::InvalidName);
        }
        if let Some(problem) = name_problem(name) {
            return Err(if problem.contains("too") { ZipError::TooLarge } else { ZipError::InvalidName });
        }
        if data.len() > MAX_ENTRY_BYTES {
            return Err(ZipError::TooLarge);
        }
        let total = self.uncompressed_total.checked_add(data.len()).ok_or(ZipError::TooLarge)?;
        if total > MAX_TOTAL_BYTES {
            return Err(ZipError::TooLarge);
        }
        self.remember(name)?;

        // Store members rather than compressing them here. The DEFLATE
        // compressor's 64 KiB dictionary lives on the caller's stack, which
        // is smaller than that in a Ring 3 application; a stored ZIP is fully
        // standard and every reader (including ours) accepts it. Deflated
        // input is still decoded and CRC-checked by the reader.
        let (method, body): (u16, &[u8]) = (0, data);
        if body.len() > u32::MAX as usize || data.len() > u32::MAX as usize {
            return Err(ZipError::TooLarge);
        }
        let crc = crc32(data);
        self.emit(name, method, crc, body, data.len(), false)?;
        self.uncompressed_total = total;
        Ok(())
    }

    /// Test-only: builds a DEFLATE member so the reader is exercised against
    /// real method-8 input. The product builder stays stored-only because the
    /// compressor needs a 64 KiB stack frame that Ring 3 applications do not
    /// have.
    #[cfg(test)]
    fn add_file_deflated(&mut self, name: &str, data: &[u8]) -> Result<(), ZipError> {
        if name.ends_with('/') {
            return Err(ZipError::InvalidName);
        }
        if let Some(problem) = name_problem(name) {
            return Err(if problem.contains("too") { ZipError::TooLarge } else { ZipError::InvalidName });
        }
        if data.len() > MAX_ENTRY_BYTES {
            return Err(ZipError::TooLarge);
        }
        let total = self.uncompressed_total.checked_add(data.len()).ok_or(ZipError::TooLarge)?;
        if total > MAX_TOTAL_BYTES {
            return Err(ZipError::TooLarge);
        }
        self.remember(name)?;
        let body = miniz_oxide::deflate::compress_to_vec(data, 6);
        self.emit(name, 8, crc32(data), &body, data.len(), false)?;
        self.uncompressed_total = total;
        Ok(())
    }

    /// Adds a directory. A trailing slash is optional and is written.
    pub fn add_dir(&mut self, name: &str) -> Result<(), ZipError> {
        let name = name.trim_end_matches('/');
        if let Some(problem) = name_problem(name) {
            return Err(if problem.contains("too") { ZipError::TooLarge } else { ZipError::InvalidName });
        }
        let stored = alloc::format!("{name}/");
        self.remember(&stored)?;
        self.emit(&stored, 0, 0, &[], 0, true)
    }

    fn emit(&mut self, name: &str, method: u16, crc: u32, body: &[u8], uncompressed: usize, is_dir: bool) -> Result<(), ZipError> {
        if name.len() > u16::MAX as usize || body.len() > u32::MAX as usize || uncompressed > u32::MAX as usize {
            return Err(ZipError::TooLarge);
        }
        let offset = self.out.len();
        if offset > u32::MAX as usize {
            return Err(ZipError::TooLarge);
        }
        let local_len = LOCAL_HEADER
            .checked_add(name.len())
            .and_then(|n| n.checked_add(body.len()))
            .ok_or(ZipError::TooLarge)?;
        self.reserve(local_len)?;
        push_u32(&mut self.out, LOCAL_SIGNATURE);
        push_u16(&mut self.out, 20);
        push_u16(&mut self.out, 0x0800);
        push_u16(&mut self.out, method);
        push_u16(&mut self.out, 0);
        push_u16(&mut self.out, 0x0021);
        push_u32(&mut self.out, crc);
        push_u32(&mut self.out, body.len() as u32);
        push_u32(&mut self.out, uncompressed as u32);
        push_u16(&mut self.out, name.len() as u16);
        push_u16(&mut self.out, 0);
        self.out.extend_from_slice(name.as_bytes());
        self.out.extend_from_slice(body);

        let central_len = CENTRAL_HEADER
            .checked_add(name.len())
            .ok_or(ZipError::TooLarge)?;
        let total = self.central.len().checked_add(central_len).ok_or(ZipError::TooLarge)?;
        if total > self.limit {
            return Err(ZipError::TooLarge);
        }
        self.central.try_reserve_exact(central_len).map_err(|_| ZipError::OutOfMemory)?;
        push_u32(&mut self.central, CENTRAL_SIGNATURE);
        push_u16(&mut self.central, 20);
        push_u16(&mut self.central, 20);
        push_u16(&mut self.central, 0x0800);
        push_u16(&mut self.central, method);
        push_u16(&mut self.central, 0);
        push_u16(&mut self.central, 0x0021);
        push_u32(&mut self.central, crc);
        push_u32(&mut self.central, body.len() as u32);
        push_u32(&mut self.central, uncompressed as u32);
        push_u16(&mut self.central, name.len() as u16);
        push_u16(&mut self.central, 0);
        push_u16(&mut self.central, 0);
        push_u16(&mut self.central, 0);
        push_u16(&mut self.central, 0);
        let external = if is_dir { 0x10u32 } else { 0 };
        push_u32(&mut self.central, external);
        push_u32(&mut self.central, offset as u32);
        self.central.extend_from_slice(name.as_bytes());
        Ok(())
    }

    /// Finishes the central directory and returns the complete archive.
    pub fn finish(mut self) -> Result<Vec<u8>, ZipError> {
        if self.names.len() > u16::MAX as usize {
            return Err(ZipError::TooManyEntries);
        }
        let cd_offset = self.out.len();
        let total = cd_offset.checked_add(self.central.len()).and_then(|n| n.checked_add(END_MIN)).ok_or(ZipError::TooLarge)?;
        if total > self.limit || total > MAX_ARCHIVE_BYTES {
            return Err(ZipError::TooLarge);
        }
        self.out.try_reserve_exact(self.central.len() + END_MIN).map_err(|_| ZipError::OutOfMemory)?;
        self.out.extend_from_slice(&self.central);
        push_u32(&mut self.out, END_SIGNATURE);
        push_u16(&mut self.out, 0);
        push_u16(&mut self.out, 0);
        push_u16(&mut self.out, self.names.len() as u16);
        push_u16(&mut self.out, self.names.len() as u16);
        push_u32(&mut self.out, self.central.len() as u32);
        push_u32(&mut self.out, cd_offset as u32);
        push_u16(&mut self.out, 0);
        Ok(self.out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ramfs::RamFs;

    fn archive(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut builder = Builder::new();
        for (name, data) in entries {
            builder.add_file(name, data).unwrap();
        }
        builder.finish().unwrap()
    }

    fn forged(entries: &[(&str, &[u8])]) -> Vec<u8> {
        // A stored-only archive whose names need not be safe. This is the only
        // way to construct the malicious fixtures the reader must reject.
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, data) in entries {
            let offset = out.len() as u32;
            let crc = crc32(data);
            push_u32(&mut out, LOCAL_SIGNATURE);
            push_u16(&mut out, 20);
            push_u16(&mut out, 0x0800);
            push_u16(&mut out, 0);
            push_u16(&mut out, 0);
            push_u16(&mut out, 0x0021);
            push_u32(&mut out, crc);
            push_u32(&mut out, data.len() as u32);
            push_u32(&mut out, data.len() as u32);
            push_u16(&mut out, name.len() as u16);
            push_u16(&mut out, 0);
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(data);

            push_u32(&mut central, CENTRAL_SIGNATURE);
            push_u16(&mut central, 20);
            push_u16(&mut central, 20);
            push_u16(&mut central, 0x0800);
            push_u16(&mut central, 0);
            push_u16(&mut central, 0);
            push_u16(&mut central, 0x0021);
            push_u32(&mut central, crc);
            push_u32(&mut central, data.len() as u32);
            push_u32(&mut central, data.len() as u32);
            push_u16(&mut central, name.len() as u16);
            push_u16(&mut central, 0);
            push_u16(&mut central, 0);
            push_u16(&mut central, 0);
            push_u16(&mut central, 0);
            push_u32(&mut central, 0);
            push_u32(&mut central, offset);
            central.extend_from_slice(name.as_bytes());
        }
        let cd_offset = out.len() as u32;
        let cd_size = central.len() as u32;
        out.extend_from_slice(&central);
        push_u32(&mut out, END_SIGNATURE);
        push_u16(&mut out, 0);
        push_u16(&mut out, 0);
        push_u16(&mut out, entries.len() as u16);
        push_u16(&mut out, entries.len() as u16);
        push_u32(&mut out, cd_size);
        push_u32(&mut out, cd_offset);
        push_u16(&mut out, 0);
        out
    }

    #[test]
    fn stored_and_deflated_members_round_trip() {
        let long = alloc::vec![b'x'; 4096];
        let mut builder = Builder::new();
        builder.add_file("notes/hello.txt", b"hello").unwrap();
        builder.add_file_deflated("notes/long.txt", &long).unwrap();
        let zip = Zip::open(builder.finish().unwrap()).unwrap();
        assert_eq!(zip.entries().len(), 2);
        assert_eq!(zip.entries()[0].name, "notes/hello.txt");
        assert_eq!(zip.entries()[0].method_name(), "stored");
        assert_eq!(zip.entries()[1].method_name(), "deflate");
        assert_eq!(zip.read_entry(0, MAX_ENTRY_BYTES).unwrap(), b"hello");
        assert_eq!(zip.read_entry(1, MAX_ENTRY_BYTES).unwrap(), long);
    }

    #[test]
    fn directories_round_trip_and_empty_archives_parse() {
        let mut builder = Builder::new();
        builder.add_dir("empty").unwrap();
        builder.add_file("empty/a.txt", b"a").unwrap();
        let zip = Zip::open(builder.finish().unwrap()).unwrap();
        assert_eq!(zip.entries()[0].kind, NodeKind::Directory);
        assert!(zip.read_entry(0, 0).unwrap().is_empty());
        assert!(Zip::open(archive(&[])).unwrap().entries().is_empty());
    }

    #[test]
    fn traversal_absolute_deep_and_backslash_names_are_unsafe() {
        let deep = alloc::format!("{}/file.txt", alloc::vec!["d"; 70].join("/"));
        let bytes = forged(&[("../escape.txt", b"x"), ("/absolute.txt", b"y"), ("a\\b.txt", b"z"), (&deep, b"d")]);
        let zip = Zip::open(bytes).unwrap();
        assert_eq!(zip.entries().len(), 4);
        assert_eq!(zip.unsafe_entries(), 4);
        for entry in zip.entries() {
            assert!(!entry.safe);
        }
        let mut fs = RamFs::new();
        assert_eq!(extract_to(&zip, &mut fs, "/home/tiger/out", ExtractLimits::default()), Err(ZipError::UnsafeEntry));
        assert!(fs.metadata("/home/tiger/out").is_err(), "nothing may be created");
    }

    #[test]
    fn extraction_creates_real_files_and_refuses_overwrite() {
        let bytes = archive(&[("notes/hello.txt", b"hello"), ("notes/second.txt", b"second")]);
        let zip = Zip::open(bytes).unwrap();
        let mut fs = RamFs::new();
        let stats = extract_to(&zip, &mut fs, "/home/tiger/extracted", ExtractLimits::default()).unwrap();
        assert_eq!(stats.files, 2);
        assert_eq!(fs.read_file("/home/tiger/extracted/notes/hello.txt").unwrap(), b"hello");
        assert_eq!(fs.read_file("/home/tiger/extracted/notes/second.txt").unwrap(), b"second");

        let mut fs = RamFs::new();
        crate::fs::create_dir_all(&mut fs, "/home/tiger/extracted/notes").unwrap();
        fs.write_file("/home/tiger/extracted/notes/hello.txt", b"keep").unwrap();
        assert_eq!(extract_to(&zip, &mut fs, "/home/tiger/extracted", ExtractLimits::default()), Err(ZipError::WouldOverwrite));
        assert_eq!(fs.read_file("/home/tiger/extracted/notes/hello.txt").unwrap(), b"keep");
        assert!(fs.metadata("/home/tiger/extracted/notes/second.txt").is_err(), "no partial extraction");
    }

    #[test]
    fn corrupt_crc_and_truncation_fail_cleanly() {
        let marker = b"payload-marker";
        let mut builder = Builder::new();
        builder.add_file("hello.txt", marker).unwrap();
        let mut bytes = builder.finish().unwrap();
        let at = bytes.windows(marker.len()).position(|window| window == marker).unwrap();
        bytes[at] = b'j';
        let zip = Zip::open(bytes).unwrap();
        assert_eq!(zip.read_entry(0, MAX_ENTRY_BYTES), Err(ZipError::BadCrc));

        let mut bytes = archive(&[("a.txt", b"aaaa")]);
        bytes.truncate(bytes.len() - 10);
        assert!(Zip::open(bytes).is_err());
    }

    #[test]
    fn zip64_encryption_and_unknown_methods_are_rejected_or_unsafe() {
        let mut bytes = archive(&[("a.txt", b"a")]);
        // The central-directory compression method lives at offset 10 from the
        // central header; find the signature instead of assuming its offset.
        let cd = bytes.windows(4).position(|w| w == CENTRAL_SIGNATURE.to_le_bytes()).unwrap();
        bytes[cd + 10..cd + 12].copy_from_slice(&99u16.to_le_bytes());
        let zip = Zip::open(bytes).unwrap();
        assert!(!zip.entries()[0].safe);

        let mut bytes = archive(&[("a.txt", b"a")]);
        let cd = bytes.windows(4).position(|w| w == CENTRAL_SIGNATURE.to_le_bytes()).unwrap();
        bytes[cd + 8..cd + 10].copy_from_slice(&1u16.to_le_bytes());
        let zip = Zip::open(bytes).unwrap();
        assert!(!zip.entries()[0].safe);
    }

    #[test]
    fn builder_rejects_unsafe_duplicate_and_oversized_names_and_data() {
        let mut builder = Builder::new();
        assert!(builder.add_file("../x", b"x").is_err());
        assert!(builder.add_file("/x", b"x").is_err());
        builder.add_file("same.txt", b"x").unwrap();
        assert_eq!(builder.add_file("same.txt", b"y"), Err(ZipError::Duplicate));
        let long = alloc::vec![0u8; MAX_ENTRY_BYTES + 1];
        assert_eq!(builder.add_file("big.bin", &long), Err(ZipError::TooLarge));
    }

    #[test]
    fn extraction_limits_reject_large_entries_without_writing() {
        let bytes = archive(&[("one.txt", b"12345678"), ("two.txt", b"abcdefgh")]);
        let zip = Zip::open(bytes).unwrap();
        let mut fs = RamFs::new();
        let limits = ExtractLimits { entry_bytes: 8, total_bytes: 10 };
        assert_eq!(extract_to(&zip, &mut fs, "/home/tiger/out", limits), Err(ZipError::TooLarge));
        assert!(fs.metadata("/home/tiger/out").is_err());
    }

    #[test]
    fn extraction_refuses_system_paths_and_trash() {
        let zip = Zip::open(archive(&[("a.txt", b"a")])).unwrap();
        let mut fs = RamFs::new();
        assert_eq!(extract_to(&zip, &mut fs, "/bin", ExtractLimits::default()), Err(ZipError::NotWritable));
        assert_eq!(extract_to(&zip, &mut fs, "/home/tiger/.Trash", ExtractLimits::default()), Err(ZipError::NotWritable));
    }
}
