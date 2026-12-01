//! Bounded-buffer asset access and save writes over StoatOS path-based I/O.
//! Every transfer is at most the ABI's 64 KiB limit. Errors are preserved;
//! unexpected EOF and zero-length writes return EIO instead of looping.
use alloc::string::String;
use alloc::vec::Vec;
use stoat_rt::{self as rt, Error, Result};

const BUFFER_BYTES: usize = 16 * 1024;

/// Open asset reader with an explicit maximum size and a small read-ahead
/// buffer. A reader observes a live file, not a snapshot of concurrent writes.
pub struct AssetReader {
    path: String,
    length: u64,
    position: u64,
    buffer: Vec<u8>,
    start: usize,
    end: usize,
}

impl AssetReader {
    pub fn open(path: &str, max_bytes: u64) -> Result<Self> {
        let info = rt::stat(path)?;
        if info.kind != stoat_protocol::FILE {
            return Err(Error(-21));
        }
        if info.size > max_bytes {
            return Err(Error(-27));
        }
        let mut buffer = Vec::new();
        buffer.try_reserve_exact(BUFFER_BYTES).map_err(|_| Error(-12))?;
        buffer.resize(BUFFER_BYTES, 0);
        let mut owned_path = String::new();
        owned_path.try_reserve_exact(path.len()).map_err(|_| Error(-12))?;
        owned_path.push_str(path);
        Ok(Self { path: owned_path, length: info.size, position: 0, buffer, start: 0, end: 0 })
    }

    pub fn len(&self) -> u64 {
        self.length
    }

    pub fn is_empty(&self) -> bool {
        self.length == 0
    }

    pub fn position(&self) -> u64 {
        self.position
    }

    pub fn seek(&mut self, position: u64) -> Result<()> {
        if position > self.length {
            return Err(Error(-22));
        }
        self.position = position;
        self.start = 0;
        self.end = 0;
        Ok(())
    }

    pub fn read(&mut self, output: &mut [u8]) -> Result<usize> {
        let mut copied = 0;
        while copied < output.len() && self.position < self.length {
            if self.start == self.end {
                let count = (self.length - self.position).min(self.buffer.len() as u64) as usize;
                self.end = rt::read_at(&self.path, self.position, &mut self.buffer[..count])?;
                self.start = 0;
                if self.end == 0 || self.end > count {
                    return Err(Error(-5));
                }
            }
            let count = (output.len() - copied).min(self.end - self.start);
            output[copied..copied + count].copy_from_slice(&self.buffer[self.start..self.start + count]);
            self.start += count;
            self.position += count as u64;
            copied += count;
        }
        Ok(copied)
    }

    pub fn read_exact(&mut self, output: &mut [u8]) -> Result<()> {
        if output.len() as u64 > self.length.saturating_sub(self.position) {
            return Err(Error(-5));
        }
        if self.read(output)? == output.len() { Ok(()) } else { Err(Error(-5)) }
    }
}

/// Load a file after checking its type and length. Allocation errors are
/// reported rather than invoking the global allocation-failure handler.
pub fn read(path: &str, max_bytes: usize) -> Result<Vec<u8>> {
    let mut reader = AssetReader::open(path, max_bytes as u64)?;
    let length = usize::try_from(reader.len()).map_err(|_| Error(-27))?;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(length).map_err(|_| Error(-12))?;
    bytes.resize(length, 0);
    reader.read_exact(&mut bytes)?;
    Ok(bytes)
}

/// Replace a file through bounded writes. Call `stoat_rt::sync` when the save
/// must reach the device. For staged replacement use `write_replace` instead.
pub fn write(path: &str, bytes: &[u8]) -> Result<()> {
    rt::write_file(path, &[])?;
    write_chunks(bytes, |offset, part| rt::write_at(path, offset, part))
}

/// Write and flush a caller-selected temporary path, rename it over the save,
/// then flush again. Each concurrent writer needs a distinct temporary path.
/// This improves replacement behaviour; Stoat COW FS does not yet guarantee
/// power-loss consistency. On failure the temporary file is kept for recovery.
pub fn write_replace(path: &str, temporary: &str, bytes: &[u8]) -> Result<()> {
    if path == temporary {
        return Err(Error(-22));
    }
    write(temporary, bytes)?;
    rt::sync()?;
    rt::rename(temporary, path)?;
    rt::sync()
}

fn write_chunks(bytes: &[u8], mut write_at: impl FnMut(u64, &[u8]) -> Result<usize>) -> Result<()> {
    let mut offset = 0;
    while offset < bytes.len() {
        let end = bytes.len().min(offset + stoat_protocol::MAX_FILE_IO);
        let count = write_at(offset as u64, &bytes[offset..end])?;
        if count == 0 || count > end - offset {
            return Err(Error(-5));
        }
        offset += count;
    }
    Ok(())
}

/// Read directory entries through the bounded paged `READ_AT` ABI. The caller
/// owns the buffer; `first_record` counts records, not bytes. Zero is EOF.
pub fn directory_page(path: &str, first_record: u64, output: &mut [stoat_protocol::DirRecord]) -> Result<usize> {
    let offset = first_record.checked_mul(core::mem::size_of::<stoat_protocol::DirRecord>() as u64).ok_or(Error(-22))?;
    rt::read_dir_page(path, offset, output)
}

/// Create a save directory, accepting an existing directory of the same name.
pub fn ensure_directory(path: &str) -> Result<()> {
    match rt::stat(path) {
        Ok(info) if info.kind == stoat_protocol::DIRECTORY => Ok(()),
        Ok(_) => Err(Error(-20)),
        Err(Error(-2)) => rt::mkdir(path),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn large_writes_handle_short_transfers_without_losing_bytes() {
        let data: Vec<u8> = (0..200_123).map(|i| (i % 251) as u8).collect();
        let mut result = Vec::new();
        write_chunks(&data, |offset, bytes| {
            assert!(bytes.len() <= stoat_protocol::MAX_FILE_IO);
            assert_eq!(offset, result.len() as u64);
            let count = bytes.len().min(7919);
            result.extend_from_slice(&bytes[..count]);
            Ok(count)
        })
        .unwrap();
        assert_eq!(result, data);
    }

    #[test]
    fn failed_or_zero_progress_writes_stop_and_preserve_error() {
        assert_eq!(write_chunks(&[1, 2], |_, _| Ok(0)), Err(Error(-5)));
        assert_eq!(write_chunks(&[1, 2], |_, _| Ok(3)), Err(Error(-5)));
        assert_eq!(
            write_chunks(&vec![0; 70_000], |offset, bytes| { if offset != 0 { Err(Error(-28)) } else { Ok(bytes.len()) } }),
            Err(Error(-28))
        );
    }
}
