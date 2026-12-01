//! The on-screen report shown after a kernel panic or CPU exception.
//!
//! This runs in a fatal context: no heap, no locks, no assumptions about the
//! rest of the kernel. It draws straight into the boot framebuffer using
//! allocation-free text routines. Only the standard 32-bit XRGB framebuffer
//! layout is supported; on other layouts the report stays on the serial console.

use stoat_gfx::canvas::Canvas;
use stoat_gfx::color::Color;
use stoat_gfx::fonts::{INTER_SEMIBOLD_28, MONO_BOLD_14, MONO_REGULAR_13};
use stoat_gfx::geom::{Point, Rect};
use stoat_gfx::pixel::PixelFormat;

use crate::boot::FramebufferInfo;
use crate::drivers::framebuffer::pixel_format;
use crate::fatal::{self, Report};
use crate::sync::Once;

static FRAMEBUFFER: Once<FramebufferInfo> = Once::new();

/// Remembers the framebuffer and registers the report renderer.
pub fn install(info: FramebufferInfo) {
    if pixel_format(&info) == Ok(PixelFormat::Direct32) && FRAMEBUFFER.set(info).is_ok() {
        fatal::set_screen_hook(draw);
    }
}

fn draw(report: &Report) {
    let Some(info) = FRAMEBUFFER.get() else { return };
    let stride = info.pitch / 4;
    // SAFETY: `install` verified the framebuffer is 32 bpp, and the kernel mapped
    // `pitch * height` bytes of it. In the fatal path nothing else draws.
    let pixels = unsafe { core::slice::from_raw_parts_mut(info.address as *mut u32, stride * info.height) };
    let mut canvas = Canvas::new(pixels, info.width as i32, info.height as i32, stride);

    let background = Color::hex(0x120A0C);
    let amber = Color::hex(0xF5A524);
    let text = Color::hex(0xE8E9EC);
    let dim = Color::hex(0x9AA0AB);

    canvas.clear(background);
    canvas.fill_rect(Rect::new(0, 0, info.width as i32, 6), amber);

    let x = 56;
    canvas.draw_text(&INTER_SEMIBOLD_28, Point::new(x, 44), "StoatOS", amber);
    canvas.draw_text(&INTER_SEMIBOLD_28, Point::new(x + 118, 44), report.title, text);
    canvas.draw_text_baseline(
        &MONO_REGULAR_13,
        x,
        108,
        "The system hit an unrecoverable error and has been halted. Restart the machine to continue.",
        dim,
    );

    let line_height = MONO_REGULAR_13.line_height + 3;
    let mut y = 140;
    for (i, line) in report.lines().iter().enumerate() {
        // The first lines are the headline; keep them bold.
        let face = if i == 0 { &MONO_BOLD_14 } else { &MONO_REGULAR_13 };
        let color = if i == 0 { amber } else { text };
        canvas.draw_text_baseline(face, x, y, line.as_str(), color);
        y += line_height;
        if y > info.height as i32 - 40 {
            break;
        }
    }
    canvas.draw_text_baseline(
        &MONO_REGULAR_13,
        x,
        info.height as i32 - 24,
        "The same report was written to the serial console (COM1).",
        dim,
    );
}
