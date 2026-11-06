//! Bitmap allocator core for physical page frames.
//!
//! One bit per frame: `1` means *used*, `0` means *free*. The structure does
//! not own its storage so the kernel can place it in memory it carved out of
//! the boot memory map before any heap exists.

/// Reasons a frame could not be returned to the allocator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FreeError {
    /// The frame number is outside the range managed by this bitmap.
    OutOfRange,
    /// The frame was not allocated (double free or never-allocated frame).
    AlreadyFree,
}

/// Frame bitmap over caller-provided storage.
pub struct FrameBitmap<'a> {
    words: &'a mut [u64],
    frames: usize,
    free: usize,
    /// Word index where the next single-frame search starts.
    hint: usize,
}

impl<'a> FrameBitmap<'a> {
    /// Number of `u64` words needed to track `frames` frames.
    pub const fn words_needed(frames: usize) -> usize {
        frames.div_ceil(64)
    }

    /// Creates a bitmap in which every frame starts out *used*.
    ///
    /// Padding bits past `frames` in the last word stay set, so they can never
    /// be handed out.
    ///
    /// # Panics
    /// Panics if `words` is too small for `frames`.
    pub fn new(words: &'a mut [u64], frames: usize) -> Self {
        assert!(
            words.len() >= Self::words_needed(frames),
            "frame bitmap storage too small"
        );
        words.fill(u64::MAX);
        Self { words, frames, free: 0, hint: 0 }
    }

    /// Total number of frames covered.
    pub fn total_frames(&self) -> usize {
        self.frames
    }

    /// Number of frames currently free.
    pub fn free_count(&self) -> usize {
        self.free
    }

    /// Number of frames currently used (including reserved ones).
    pub fn used_count(&self) -> usize {
        self.frames - self.free
    }

    /// Returns whether `frame` is free. Out-of-range frames are never free.
    pub fn is_free(&self, frame: usize) -> bool {
        frame < self.frames && self.words[frame / 64] & (1 << (frame % 64)) == 0
    }

    /// Marks `count` frames starting at `first` as free. Frames outside the
    /// managed range are ignored. Returns how many frames changed state.
    pub fn mark_free_range(&mut self, first: usize, count: usize) -> usize {
        let end = first.saturating_add(count).min(self.frames);
        let mut changed = 0;
        for frame in first.min(end)..end {
            let (w, b) = (frame / 64, frame % 64);
            if self.words[w] & (1 << b) != 0 {
                self.words[w] &= !(1 << b);
                changed += 1;
            }
        }
        self.free += changed;
        changed
    }

    /// Marks `count` frames starting at `first` as used. Returns how many
    /// frames changed state.
    pub fn mark_used_range(&mut self, first: usize, count: usize) -> usize {
        let end = first.saturating_add(count).min(self.frames);
        let mut changed = 0;
        for frame in first.min(end)..end {
            let (w, b) = (frame / 64, frame % 64);
            if self.words[w] & (1 << b) == 0 {
                self.words[w] |= 1 << b;
                changed += 1;
            }
        }
        self.free -= changed;
        changed
    }

    /// Allocates one frame (next-fit search).
    pub fn alloc(&mut self) -> Option<usize> {
        let nwords = Self::words_needed(self.frames);
        for step in 0..nwords {
            let w = (self.hint + step) % nwords;
            let word = self.words[w];
            if word != u64::MAX {
                let bit = word.trailing_ones() as usize;
                let frame = w * 64 + bit;
                // Padding bits are permanently set, so a clear bit is always valid.
                debug_assert!(frame < self.frames);
                self.words[w] |= 1 << bit;
                self.free -= 1;
                self.hint = w;
                return Some(frame);
            }
        }
        None
    }

    /// Allocates `count` physically contiguous frames whose first frame number
    /// is a multiple of `align` (which must be a power of two).
    pub fn alloc_contiguous(&mut self, count: usize, align: usize) -> Option<usize> {
        if count == 0 || count > self.free || !align.is_power_of_two() {
            return None;
        }
        let mut start = 0;
        while start + count <= self.frames {
            // Skip whole used words quickly when the start is word aligned.
            if start % 64 == 0 && self.words[start / 64] == u64::MAX {
                start += 64;
                continue;
            }
            if start % align != 0 {
                start = start.next_multiple_of(align);
                continue;
            }
            // Find the first used frame inside the candidate window.
            match (start..start + count).find(|&f| !self.is_free(f)) {
                None => {
                    self.mark_used_range(start, count);
                    return Some(start);
                }
                Some(used) => start = used + 1,
            }
        }
        None
    }

    /// Returns one frame to the allocator.
    pub fn free_frame(&mut self, frame: usize) -> Result<(), FreeError> {
        if frame >= self.frames {
            return Err(FreeError::OutOfRange);
        }
        let (w, b) = (frame / 64, frame % 64);
        if self.words[w] & (1 << b) == 0 {
            return Err(FreeError::AlreadyFree);
        }
        self.words[w] &= !(1 << b);
        self.free += 1;
        if w < self.hint {
            self.hint = w;
        }
        Ok(())
    }

    /// Returns `count` contiguous frames. Fails without changing anything if
    /// any frame in the range is out of range or already free.
    pub fn free_frames(&mut self, first: usize, count: usize) -> Result<(), FreeError> {
        let end = first.checked_add(count).ok_or(FreeError::OutOfRange)?;
        if end > self.frames {
            return Err(FreeError::OutOfRange);
        }
        if (first..end).any(|f| self.is_free(f)) {
            return Err(FreeError::AlreadyFree);
        }
        for f in first..end {
            // Cannot fail: range and state were validated above.
            let _ = self.free_frame(f);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn bitmap(frames: usize) -> (alloc::vec::Vec<u64>, usize) {
        (vec![0; FrameBitmap::words_needed(frames)], frames)
    }

    #[test]
    fn starts_fully_used() {
        let (mut mem, frames) = bitmap(130);
        let bm = FrameBitmap::new(&mut mem, frames);
        assert_eq!(bm.free_count(), 0);
        assert_eq!(bm.used_count(), 130);
        assert!(!bm.is_free(0));
        assert!(!bm.is_free(1000));
    }

    #[test]
    fn alloc_returns_each_free_frame_once() {
        let (mut mem, frames) = bitmap(130);
        let mut bm = FrameBitmap::new(&mut mem, frames);
        assert_eq!(bm.mark_free_range(10, 100), 100);
        let mut seen = alloc::collections::BTreeSet::new();
        while let Some(f) = bm.alloc() {
            assert!((10..110).contains(&f), "frame {f} outside freed range");
            assert!(seen.insert(f), "frame {f} handed out twice");
        }
        assert_eq!(seen.len(), 100);
        assert_eq!(bm.free_count(), 0);
        assert_eq!(bm.alloc(), None);
    }

    #[test]
    fn padding_bits_are_never_allocated() {
        let (mut mem, frames) = bitmap(70);
        let mut bm = FrameBitmap::new(&mut mem, frames);
        bm.mark_free_range(0, 1000); // clamped to 70
        assert_eq!(bm.free_count(), 70);
        let mut n = 0;
        while let Some(f) = bm.alloc() {
            assert!(f < 70);
            n += 1;
        }
        assert_eq!(n, 70);
    }

    #[test]
    fn free_detects_double_free_and_range() {
        let (mut mem, frames) = bitmap(64);
        let mut bm = FrameBitmap::new(&mut mem, frames);
        bm.mark_free_range(0, 64);
        let f = bm.alloc().unwrap();
        assert_eq!(bm.free_frame(f), Ok(()));
        assert_eq!(bm.free_frame(f), Err(FreeError::AlreadyFree));
        assert_eq!(bm.free_frame(64), Err(FreeError::OutOfRange));
        assert_eq!(bm.free_count(), 64);
    }

    #[test]
    fn contiguous_respects_alignment_and_holes() {
        let (mut mem, frames) = bitmap(512);
        let mut bm = FrameBitmap::new(&mut mem, frames);
        bm.mark_free_range(3, 509);
        let a = bm.alloc_contiguous(8, 8).unwrap();
        assert_eq!(a % 8, 0);
        assert!(a >= 8);
        for f in a..a + 8 {
            assert!(!bm.is_free(f));
        }
        // Punch a hole so a 256-frame aligned run no longer fits at 256.
        let (mut mem2, frames2) = bitmap(1024);
        let mut bm2 = FrameBitmap::new(&mut mem2, frames2);
        bm2.mark_free_range(0, 1024);
        bm2.mark_used_range(100, 1);
        // The window [0, 256) is blocked by the hole, so the next aligned one wins.
        let b = bm2.alloc_contiguous(256, 256).unwrap();
        assert_eq!(b, 256);
    }

    #[test]
    fn contiguous_fails_when_fragmented() {
        let (mut mem, frames) = bitmap(64);
        let mut bm = FrameBitmap::new(&mut mem, frames);
        bm.mark_free_range(0, 64);
        for f in (0..64).step_by(2) {
            bm.mark_used_range(f, 1);
        }
        assert_eq!(bm.alloc_contiguous(2, 1), None);
        assert!(bm.alloc_contiguous(1, 1).is_some());
    }

    #[test]
    fn free_frames_is_atomic() {
        let (mut mem, frames) = bitmap(32);
        let mut bm = FrameBitmap::new(&mut mem, frames);
        bm.mark_free_range(0, 32);
        let first = bm.alloc_contiguous(4, 1).unwrap();
        // Free one in the middle first -> the batch free must refuse and change nothing.
        bm.free_frame(first + 2).unwrap();
        let before = bm.free_count();
        assert_eq!(bm.free_frames(first, 4), Err(FreeError::AlreadyFree));
        assert_eq!(bm.free_count(), before);
    }
}
