//! Writes 640 KiB and exits without flushing, so the parent can check what a
//! writer that dies mid-stream leaves behind.
#![no_std]
#![no_main]

use tiger_rt::{self as rt, Pages};

rt::entry!(main);

const PATH: &str = "/home/tiger/iostress-child.bin";
const CHUNK: usize = 64 * 1024;
const TOTAL: usize = 640 * 1024;

fn pattern(offset: usize) -> u8 {
    (offset.wrapping_mul(2654435761).wrapping_add(offset >> 5)) as u8
}

fn main() -> ! {
    let mut pages = Pages::allocate(CHUNK / 4096).unwrap_or_else(|_| rt::exit(1));
    let buffer = pages.as_mut_slice();
    let _ = rt::remove(PATH);
    for offset in (0..TOTAL).step_by(CHUNK) {
        for (index, byte) in buffer.iter_mut().enumerate() {
            *byte = pattern(offset + index);
        }
        if rt::write_at(PATH, offset as u64, buffer).is_err() {
            rt::exit(2);
        }
    }
    // No sync: the tail may still be in flight when the process disappears.
    rt::exit(0)
}
