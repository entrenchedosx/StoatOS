//! Same-frame cached-versus-reference framebuffer check.
//!
//! This module is compiled only for the `glass-cache-check` acceptance image.
//! The production frame is already in the back buffer. The caller paints the
//! same desktop state again into a separate surface with every retained glass
//! body bypassed, then calls [`compare`] before presentation. Both images are
//! produced from the same window order, client pixels, clock and animation
//! values, so a difference is a retained-cache defect rather than screenshot
//! timing or input nondeterminism.

use core::sync::atomic::{AtomicU64, Ordering};

use stoat_gfx::geom::Rect;

static FRAMES: AtomicU64 = AtomicU64::new(0);
static MISMATCHES: AtomicU64 = AtomicU64::new(0);

fn rgba(pixel: u32) -> (u8, u8, u8, u8) {
    (((pixel >> 16) & 0xff) as u8, ((pixel >> 8) & 0xff) as u8, (pixel & 0xff) as u8, ((pixel >> 24) & 0xff) as u8)
}

/// Compares the ARGB pixels this frame actually presents. An incremental
/// compositor legitimately leaves pixels outside the damage list as the
/// previous frame; its back buffer is not a complete new image. The reference
/// is still painted in full, so comparing the presented rectangles is the
/// exact statement about what reached the screen. A full-screen damage list
/// makes this a complete-framebuffer comparison.
pub fn compare(cached: &[u32], reference: &[u32], width: i32, height: i32, presented: &[Rect]) -> u64 {
    let frame = FRAMES.fetch_add(1, Ordering::Relaxed) + 1;
    let mut frame_mismatches = 0u64;
    let mut logged = 0u64;
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (width, height, -1, -1);
    const BLOCK: usize = 16;
    const BLOCKS_X: usize = 80;
    const BLOCKS_Y: usize = 50;
    let mut blocks = [0u32; BLOCKS_X * BLOCKS_Y];
    let mut compared = 0u64;
    if cached.len() != reference.len() || cached.len() != width as usize * height as usize {
        crate::log::error!(
            "glass-check",
            "MISMATCH frame={frame} framebuffer shape differs: cached={} reference={} expected={}x{}",
            cached.len(),
            reference.len(),
            width,
            height
        );
        MISMATCHES.fetch_add(1, Ordering::Relaxed);
        return 1;
    }
    for rect in presented {
        let rect = rect.intersection(&Rect::new(0, 0, width, height));
        if rect.is_empty() {
            continue;
        }
        for y in rect.y..rect.bottom() {
            let row = y as usize * width as usize;
            for x in rect.x..rect.right() {
                let index = row + x as usize;
                compared += 1;
                let (cached_pixel, reference_pixel) = (cached[index], reference[index]);
                if cached_pixel == reference_pixel {
                    continue;
                }
                frame_mismatches += 1;
                (min_x, min_y) = (min_x.min(x), min_y.min(y));
                (max_x, max_y) = (max_x.max(x), max_y.max(y));
                if let Some(block) = blocks.get_mut((y as usize / BLOCK) * BLOCKS_X + (x as usize / BLOCK)) {
                    *block += 1;
                }
                if logged < 8 {
                    logged += 1;
                    let (cr, cg, cb, ca) = rgba(cached_pixel);
                    let (rr, rg, rb, ra) = rgba(reference_pixel);
                    crate::log::error!(
                        "glass-check",
                        "MISMATCH frame={frame} rect={},{},{},{} x={x} y={y} cached=#{cr:02x}{cg:02x}{cb:02x}{ca:02x} reference=#{rr:02x}{rg:02x}{rb:02x}{ra:02x} pixel_mismatches={frame_mismatches}",
                        rect.x,
                        rect.y,
                        rect.w,
                        rect.h
                    );
                }
            }
        }
    }
    if frame_mismatches != 0 {
        let total = MISMATCHES.fetch_add(frame_mismatches, Ordering::Relaxed) + frame_mismatches;
        let mut hottest = [(0u32, 0usize); 6];
        for (index, &count) in blocks.iter().enumerate() {
            if count == 0 {
                continue;
            }
            for slot in &mut hottest {
                if count > slot.0 {
                    *slot = (count, index);
                    break;
                }
            }
        }
        let hot = hottest
            .iter()
            .filter(|(count, _)| *count != 0)
            .map(|(count, index)| {
                let (bx, by) = (index % BLOCKS_X, index / BLOCKS_X);
                alloc::format!("({},{})={count}", bx * BLOCK, by * BLOCK)
            })
            .collect::<alloc::vec::Vec<_>>()
            .join(" ");
        let sample = hottest[0];
        let (sx, sy) = ((sample.1 % BLOCKS_X) * BLOCK + 8, (sample.1 / BLOCKS_X) * BLOCK + 8);
        let si = sy * width as usize + sx;
        let (cr, cg, cb, ca) = rgba(cached[si]);
        let (rr, rg, rb, ra) = rgba(reference[si]);
        crate::log::error!(
            "glass-check",
            "MISMATCH frame={frame} complete: {frame_mismatches} differing pixel(s), bbox=({min_x},{min_y})-({max_x},{max_y}), hot={hot}, sample=({sx},{sy}) cached=#{cr:02x}{cg:02x}{cb:02x}{ca:02x} reference=#{rr:02x}{rg:02x}{rb:02x}{ra:02x}, total={total}",
        );
    }
    if frame == 1 || frame.is_multiple_of(8) {
        crate::log::info!("glass-check", "compared frame={frame} pixels={compared} mismatches={}", MISMATCHES.load(Ordering::Relaxed));
    }
    frame_mismatches
}
