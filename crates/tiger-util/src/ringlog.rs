//! Fixed-capacity byte ring used for the kernel log (`dmesg`).
//!
//! When full, the oldest bytes are overwritten. Storage lives inline so the
//! log works before the heap is initialised and while panicking.

/// Overwriting byte ring buffer with `N` bytes of inline storage.
pub struct RingLog<const N: usize> {
    buf: [u8; N],
    /// Index of the oldest byte.
    start: usize,
    len: usize,
}

impl<const N: usize> RingLog<N> {
    /// Creates an empty log. `const` so it can live in a `static` (zeroed `.bss`).
    pub const fn new() -> Self {
        Self { buf: [0; N], start: 0, len: 0 }
    }

    /// Number of bytes currently stored.
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Whether the log is empty.
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Appends bytes, discarding the oldest data if capacity is exceeded.
    pub fn push(&mut self, bytes: &[u8]) {
        // Only the last N bytes of an oversized write can survive.
        let bytes = if bytes.len() > N { &bytes[bytes.len() - N..] } else { bytes };
        for &b in bytes {
            let end = (self.start + self.len) % N;
            self.buf[end] = b;
            if self.len == N {
                self.start = (self.start + 1) % N;
            } else {
                self.len += 1;
            }
        }
    }

    /// Returns the contents as two contiguous slices, oldest data first.
    pub fn as_slices(&self) -> (&[u8], &[u8]) {
        if self.start + self.len <= N {
            (&self.buf[self.start..self.start + self.len], &[])
        } else {
            let first = N - self.start;
            (&self.buf[self.start..], &self.buf[..self.len - first])
        }
    }
}

impl<const N: usize> Default for RingLog<N> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    fn contents<const N: usize>(r: &RingLog<N>) -> Vec<u8> {
        let (a, b) = r.as_slices();
        [a, b].concat()
    }

    #[test]
    fn stores_in_order() {
        let mut r = RingLog::<8>::new();
        assert!(r.is_empty());
        r.push(b"abc");
        r.push(b"de");
        assert_eq!(contents(&r), b"abcde");
        assert_eq!(r.len(), 5);
    }

    #[test]
    fn overwrites_oldest_when_full() {
        let mut r = RingLog::<4>::new();
        r.push(b"abcd");
        r.push(b"ef");
        assert_eq!(contents(&r), b"cdef");
        assert_eq!(r.len(), 4);
    }

    #[test]
    fn oversized_write_keeps_tail() {
        let mut r = RingLog::<4>::new();
        r.push(b"xy");
        r.push(b"0123456789");
        assert_eq!(contents(&r), b"6789");
    }

    #[test]
    fn wraps_into_two_slices() {
        let mut r = RingLog::<5>::new();
        r.push(b"abcde");
        r.push(b"fg");
        let (a, b) = r.as_slices();
        assert_eq!(a, b"cde");
        assert_eq!(b, b"fg");
    }
}
