//! Child of `surface-probe`: a client that misbehaves while holding a shared
//! surface. The mode (a single byte in `/tmp/surface-probe-mode`) selects how.
//!
//! * `x`: execute code from the surface (the mapping must be non-executable).
//! * `d`: use the surface after destroying its window (the mapping must be gone).
//! * `c`: crash with an invalid instruction right after presenting.
//! * `e`: exit normally without destroying the window or unmapping.
#![no_std]
#![no_main]

use tiger_rt::protocol::SurfacePresent;
use tiger_rt::{self as rt};

rt::entry!(main);

fn fail(message: &str) -> ! {
    rt::print("surface-probe-child FAILED: ");
    rt::print(message);
    rt::print("\n");
    rt::exit(1)
}

fn main() -> ! {
    let mut mode = [0u8; 1];
    if rt::read_file("/tmp/surface-probe-mode", &mut mode) != Ok(1) {
        fail("read mode");
    }
    let spec = rt::protocol::CreateSpec::new(128, 96, 5, "Surface probe child").unwrap_or_else(|_| fail("spec"));
    let handle = rt::window_create(&spec).unwrap_or_else(|_| fail("create window"));
    let info = rt::surface_map(handle).unwrap_or_else(|_| fail("map surface"));
    let base = info.addr as *mut u32;
    // SAFETY: the kernel mapped both buffers read/write at `addr`.
    unsafe {
        for index in 0..(info.stride * info.height) as usize {
            base.add(index).write_volatile(0xff00_aa55 ^ index as u32);
        }
    }
    let request = SurfacePresent { buffer: info.back, flags: 0, x: 0, y: 0, w: info.width, h: info.height };
    if rt::surface_present(handle, &request).is_err() {
        fail("present");
    }
    match mode[0] {
        b'x' => {
            // SAFETY: deliberately invalid: jumping into data. The mapping is
            // never executable, so this must raise a page fault that the kernel
            // contains; only this process may end.
            unsafe {
                base.cast::<u8>().write_volatile(0xc3);
                let entry: extern "C" fn() = core::mem::transmute(info.addr as usize);
                entry();
            }
            fail("code in a surface ran")
        }
        b'd' => {
            if rt::window_destroy(handle).is_err() {
                fail("destroy");
            }
            // SAFETY: deliberately invalid: the destroy released the mapping,
            // so this write must fault and be contained.
            unsafe { base.write_volatile(1) };
            fail("a destroyed surface is still mapped")
        }
        b'c' => {
            // SAFETY: deliberate #UD while holding a presented surface.
            unsafe { core::arch::asm!("ud2", options(noreturn)) }
        }
        b'e' => rt::exit(0),
        _ => fail("unknown mode"),
    }
}
