//! Stack-allocated string buffer for formatting without a heap.
//!
//! Used by the panic and fatal-error paths where the allocator may be
//! unavailable or corrupted.

use core::fmt;

/// UTF-8 string with `N` bytes of inline capacity. Writes that do not fit are
/// truncated at a character boundary (never mid-codepoint).
#[derive(Clone)]
pub struct FixedString<const N: usize> {
    buf: [u8; N],
    len: usize,
    truncated: bool,
}

impl<const N: usize> FixedString<N> {
    /// Creates an empty string.
    pub const fn new() -> Self {
        Self { buf: [0; N], len: 0, truncated: false }
    }

    /// The text written so far.
    pub fn as_str(&self) -> &str {
        // SAFETY-free: `push_str` only ever stores complete UTF-8 sequences, so
        // this cannot fail; fall back to the empty string defensively.
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }

    /// Length in bytes.
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Whether nothing has been written.
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Whether any write was cut short for lack of space.
    pub const fn was_truncated(&self) -> bool {
        self.truncated
    }

    /// Discards the contents.
    pub fn clear(&mut self) {
        self.len = 0;
        self.truncated = false;
    }

    /// Appends as much of `s` as fits, on a character boundary.
    pub fn push_str(&mut self, s: &str) {
        let room = N - self.len;
        let mut take = s.len().min(room);
        while take > 0 && !s.is_char_boundary(take) {
            take -= 1;
        }
        if take < s.len() {
            self.truncated = true;
        }
        self.buf[self.len..self.len + take].copy_from_slice(&s.as_bytes()[..take]);
        self.len += take;
    }
}

impl<const N: usize> Default for FixedString<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> fmt::Write for FixedString<N> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.push_str(s);
        Ok(())
    }
}

impl<const N: usize> fmt::Display for FixedString<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl<const N: usize> fmt::Debug for FixedString<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::fmt::Write;

    #[test]
    fn formats_within_capacity() {
        let mut s = FixedString::<32>::new();
        write!(s, "x={} y={:#x}", 7, 255).unwrap();
        assert_eq!(s.as_str(), "x=7 y=0xff");
        assert!(!s.was_truncated());
    }

    #[test]
    fn truncates_on_char_boundary() {
        let mut s = FixedString::<4>::new();
        s.push_str("ab\u{00e9}\u{00e9}"); // 'é' is two bytes: a b é = 4 bytes
        assert_eq!(s.as_str(), "ab\u{00e9}");
        assert!(s.was_truncated());
        let mut t = FixedString::<3>::new();
        t.push_str("ab\u{00e9}");
        assert_eq!(t.as_str(), "ab");
    }

    #[test]
    fn clear_resets() {
        let mut s = FixedString::<2>::new();
        s.push_str("hello");
        assert!(s.was_truncated());
        s.clear();
        assert!(s.is_empty());
        assert!(!s.was_truncated());
    }
}
