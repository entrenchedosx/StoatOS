//! Prints the kernel's memory accounting (`/sys/memory`) into the serial log so
//! integration runs record where memory went at a known moment.
#![no_std]
#![no_main]

use tiger_rt as rt;

rt::entry!(main);

fn main() -> ! {
    let mut buffer = [0u8; 8192];
    match rt::read_file("/sys/memory", &mut buffer) {
        Ok(length) => {
            rt::print("memprobe begin\n");
            if let Some(bytes) = buffer.get(..length) {
                rt::write(bytes).ok();
            }
            rt::print("memprobe end\n");
        }
        Err(_) => rt::print("memprobe FAILED: cannot read /sys/memory\n"),
    }
    // The firmware memory map, so a run records how much RAM the kernel could
    // not use and why.
    let mut map = [0u8; 8192];
    if let Ok(length) = rt::read_file("/sys/memmap", &mut map)
        && let Some(bytes) = map.get(..length)
    {
        rt::print("memprobe memmap\n");
        rt::write(bytes).ok();
    }
    rt::exit(0)
}
