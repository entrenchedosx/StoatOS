//! Raw ABI regression client; intentionally bypasses safe wrapper validation.
#![no_std]
#![no_main]

use core::mem::size_of;
use tiger_rt::{
    self as rt, number as n,
    protocol::{ARGB8888, CreateSpec, Event, PresentSpec},
};

rt::entry!(main);

const MARKER: &str = "/tmp/gui-probe-owner";
const CHILD: &str = "/bin/gui-probe-child.elf";

fn check(ok: bool, message: &str) {
    if !ok {
        rt::print("gui-probe FAILED: ");
        rt::print(message);
        rt::print("\n");
        rt::exit(1);
    }
}

/// These numeric arguments include deliberate invalid pointers. The kernel
/// must reject them without forming user references or changing any pixels.
fn raw(number: usize, a: usize, b: usize, c: usize, d: usize) -> i64 {
    // SAFETY: this isolated test deliberately violates buffer contracts to
    // exercise syscall validation; Rust never dereferences these addresses.
    unsafe { rt::syscall(number, a, b, c, d) }
}

fn create(spec: &CreateSpec) -> i64 {
    raw(n::WINDOW_CREATE, spec as *const _ as usize, size_of::<CreateSpec>(), 0, 0)
}

fn present(handle: usize, spec: &PresentSpec) -> i64 {
    raw(n::WINDOW_PRESENT, handle, spec as *const _ as usize, size_of::<PresentSpec>(), 0)
}

fn main() -> ! {
    check(rt::version() == Ok(rt::ABI_VERSION), "ABI version");
    let _ = rt::remove(MARKER);
    let valid = CreateSpec::new(64, 64, 5, "GUI isolation probe").unwrap_or_else(|_| rt::exit(2));
    let valid_ptr = &valid as *const _ as usize;
    check(raw(n::WINDOW_CREATE, valid_ptr, 0, 0, 0) == -22, "create structure size zero");
    check(raw(n::WINDOW_CREATE, valid_ptr, size_of::<CreateSpec>() - 1, 0, 0) == -22, "create structure size short");
    for pointer in [0, 0xffff_ffff_8000_0000, 0x0000_8000_0000_0000, usize::MAX - 63] {
        check(raw(n::WINDOW_CREATE, pointer, size_of::<CreateSpec>(), 0, 0) == -14, "create invalid structure pointer");
    }
    for (width, height) in [(0, 64), (63, 64), (1921, 64), (64, 0), (64, 63), (64, 1081), (u32::MAX, u32::MAX)] {
        let malformed = CreateSpec { width, height, ..valid };
        check(create(&malformed) == -22, "create invalid dimensions");
    }
    check(create(&CreateSpec { flags: 1, ..valid }) == -22, "create reserved flags");
    check(create(&CreateSpec { kind: 99, ..valid }) == -13, "create invalid app identity");
    let mut bad_title = valid;
    bad_title.title.fill(b'x');
    check(create(&bad_title) == -22, "create unterminated title");
    bad_title = valid;
    bad_title.title[95] = b'x';
    check(create(&bad_title) == -22, "create title trailing garbage");
    bad_title = valid;
    bad_title.title[0] = 0xff;
    check(create(&bad_title) == -22, "create invalid title UTF-8");

    let handle = create(&valid);
    check(handle > 0, "create valid owned window");
    let handle = handle as usize;
    check(create(&CreateSpec { kind: 4, ..valid }) == -13, "identity cannot change after create");
    let pixels = [0xffe9_9b32u32; 64];
    let tile = PresentSpec {
        x: 0,
        y: 0,
        w: 8,
        h: 8,
        stride: 8,
        format: ARGB8888,
        pixels: pixels.as_ptr() as u64,
        byte_len: size_of_val(&pixels) as u64,
    };
    check(present(handle, &tile) == 0, "valid pixel transfer");
    check(raw(n::WINDOW_PRESENT, handle, &tile as *const _ as usize, 39, 0) == -22, "present structure size");
    check(raw(n::WINDOW_PRESENT, handle, 0, size_of::<PresentSpec>(), 0) == -14, "present null structure");
    for malformed in [
        PresentSpec { w: 0, ..tile },
        PresentSpec { h: 0, ..tile },
        PresentSpec { x: u32::MAX, ..tile },
        PresentSpec { y: u32::MAX, ..tile },
        // The WM may resize the tiny test window between timer ticks; these
        // bounds remain invalid even at the protocol's maximum dimensions.
        PresentSpec { x: 1920, ..tile },
        PresentSpec { y: 1080, ..tile },
        PresentSpec { stride: 7, ..tile },
        PresentSpec { stride: u32::MAX, ..tile },
        PresentSpec { format: 0, ..tile },
        PresentSpec { format: 2, ..tile },
        PresentSpec { byte_len: 255, ..tile },
        PresentSpec { byte_len: 256 * 1024 + 1, ..tile },
        PresentSpec { pixels: 0, ..tile },
        PresentSpec { pixels: pixels.as_ptr() as u64 + 1, ..tile },
        PresentSpec { pixels: u64::MAX - 3, ..tile },
    ] {
        check(present(handle, &malformed) == -22, "present malformed geometry format stride size alignment overflow");
    }
    for pointer in [0xffff_ffff_8000_0000, 0x0000_8000_0000_0000, 0x5000_0000] {
        check(present(handle, &PresentSpec { pixels: pointer, ..tile }) == -14, "present inaccessible pixels");
    }
    let page = rt::Pages::allocate(1).unwrap_or_else(|_| rt::exit(3));
    let boundary = page.as_slice().as_ptr() as u64 + 4092;
    check(present(handle, &PresentSpec { pixels: boundary, ..tile }) == -14, "present cross-page unmapped source");
    drop(page);
    check(present(handle, &PresentSpec { pixels: boundary, ..tile }) == -14, "present freed source");
    check(raw(n::WINDOW_EVENT, handle, 0, size_of::<Event>(), 0) == -14, "event null output");
    check(raw(n::WINDOW_EVENT, handle, pixels.as_ptr() as usize, 31, 0) == -22, "event structure size");
    static READ_ONLY: [u8; 32] = [0; 32];
    check(raw(n::WINDOW_EVENT, handle, READ_ONLY.as_ptr() as usize, size_of::<Event>(), 0) == -14, "event read-only output");
    check(raw(n::WINDOW_TITLE, handle, 0, 1, 0) == -14, "title null source");
    check(raw(n::WINDOW_TITLE, handle, valid.title.as_ptr() as usize, 97, 0) == -22, "title excessive length");
    check(raw(n::WINDOW_TITLE, handle, b"bad\0title".as_ptr() as usize, 9, 0) == -22, "title embedded NUL");
    check(raw(n::GUI_WAIT, handle, 60_001, 0, 0) == -22, "wait timeout bound");
    check(rt::window_title(handle, "GUI isolation probe: validated").is_ok(), "valid title update");

    // Four windows belong to this process, independently of the existing
    // desktop apps. The fifth must fail without consuming a handle/surface.
    let mut extras = [0usize; 3];
    for extra in &mut extras {
        let value = create(&valid);
        check(value > 0, "create through per-owner quota");
        *extra = value as usize;
    }
    check(create(&valid) == -28, "four-window owner quota");
    for extra in extras {
        check(rt::window_destroy(extra).is_ok(), "destroy quota test window");
        check(raw(n::WINDOW_DESTROY, extra, 0, 0, 0) == -9, "destroy stale handle");
    }

    let mut marker = [0u8; 24];
    marker[..8].copy_from_slice(&(rt::pid() as u64).to_le_bytes());
    marker[8..16].copy_from_slice(&(handle as u64).to_le_bytes());
    check(rt::write_file(MARKER, &marker[..16]) == Ok(16), "write parent window marker");
    let child = rt::spawn(CHILD).unwrap_or_else(|_| {
        rt::print("gui-probe FAILED: spawn child\n");
        rt::exit(4)
    });
    check(rt::wait(child) == Ok(134), "child invalid-opcode fault contained");
    check(rt::read_file(MARKER, &mut marker) == Ok(marker.len()), "read child window marker");
    check(u64::from_le_bytes(marker[..8].try_into().unwrap_or([0; 8])) == rt::pid() as u64, "marker parent PID intact");
    let child_handle = u64::from_le_bytes(marker[16..24].try_into().unwrap_or([0; 8])) as usize;
    check(child_handle > handle, "child created independent window");
    check(raw(n::WINDOW_DESTROY, child_handle, 0, 0, 0) == -9, "child surface reclaimed on fault");
    check(present(child_handle, &tile) == -9, "dead child surface cannot be presented");
    check(present(handle, &tile) == 0, "parent graphics survive child fault");
    check(rt::window_title(handle, "GUI isolation probe: PASS").is_ok(), "parent survives foreign attacks");
    check(rt::remove(MARKER).is_ok(), "remove temporary probe marker");
    check(rt::window_destroy(handle).is_ok(), "destroy parent window");
    check(present(handle, &tile) == -9, "parent stale surface rejected");
    rt::print("gui isolation probes PASS ownership dimensions pointers crash cleanup\n");
    rt::exit(0)
}

fn size_of_val<T>(value: &T) -> usize {
    core::mem::size_of_val(value)
}
