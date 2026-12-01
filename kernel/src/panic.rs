//! Panic handler: all kernel panics end up in [`crate::fatal::kernel_panic`].

use core::fmt::Write;
use core::panic::PanicInfo;

use stoat_util::fixedstr::FixedString;

#[panic_handler]
fn panic(info: &PanicInfo<'_>) -> ! {
    // Format into a stack buffer: the heap may be exhausted or corrupted.
    let mut message = FixedString::<512>::new();
    let _ = write!(message, "{}", info.message());
    let location = info.location().map(|l| (l.file(), l.line()));
    crate::fatal::kernel_panic(message.as_str(), location)
}
