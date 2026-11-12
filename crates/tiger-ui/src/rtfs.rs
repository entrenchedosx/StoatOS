//! The file picker's view of the file system for applications built on the
//! SDK: directory listings and `stat` through [`tiger_rt`]. The kernel's normal
//! permission checks still apply to everything the picker touches.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use tiger_protocol::DirRecord;

use crate::picker::{PickerEntry, PickerFs};

/// Records fetched per system call.
const PAGE: usize = 8;
/// Entries shown per folder; a longer listing is cut and says so.
const MAX_ENTRIES: usize = 2000;

pub struct RtFs;

/// A readable reason for a failed call.
pub fn describe(error: tiger_rt::Error) -> String {
    match error.0 {
        -2 => String::from("not found"),
        -13 => String::from("permission denied"),
        -20 => String::from("not a folder"),
        -21 => String::from("is a folder"),
        -28 => String::from("no space left on the volume"),
        -30 => String::from("the volume is read-only"),
        n => format!("error {n}"),
    }
}

impl PickerFs for RtFs {
    fn list(&self, dir: &str) -> Result<Vec<PickerEntry>, String> {
        let mut out = Vec::new();
        let mut page = [DirRecord::default(); PAGE];
        let mut offset = 0u64;
        loop {
            let n = tiger_rt::read_dir_page(dir, offset, &mut page).map_err(|e| format!("Cannot read {dir}: {}", describe(e)))?;
            if n == 0 {
                break;
            }
            for record in &page[..n] {
                if let Some(name) = record.name() {
                    out.push(PickerEntry { name: name.to_string(), is_dir: record.kind == 1 });
                }
            }
            offset += (n * core::mem::size_of::<DirRecord>()) as u64;
            if out.len() >= MAX_ENTRIES {
                break;
            }
        }
        Ok(out)
    }

    fn is_dir(&self, path: &str) -> bool {
        tiger_rt::stat(path).is_ok_and(|info| info.kind == 1)
    }

    fn exists(&self, path: &str) -> bool {
        tiger_rt::stat(path).is_ok()
    }
}
