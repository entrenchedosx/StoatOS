//! Power-of-two alignment helpers for addresses and sizes.

/// Rounds `value` up to a multiple of `align` (a power of two).
pub const fn align_up(value: u64, align: u64) -> u64 {
    (value + align - 1) & !(align - 1)
}

/// Rounds `value` down to a multiple of `align` (a power of two).
pub const fn align_down(value: u64, align: u64) -> u64 {
    value & !(align - 1)
}

/// Whether `value` is a multiple of `align` (a power of two).
pub const fn is_aligned(value: u64, align: u64) -> bool {
    value & (align - 1) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounds_to_powers_of_two() {
        assert_eq!(align_up(0, 4096), 0);
        assert_eq!(align_up(1, 4096), 4096);
        assert_eq!(align_up(4096, 4096), 4096);
        assert_eq!(align_up(4097, 4096), 8192);
        assert_eq!(align_down(8191, 4096), 4096);
        assert_eq!(align_down(4095, 4096), 0);
        assert_eq!(align_down(8192, 4096), 8192);
    }

    #[test]
    fn alignment_queries() {
        assert!(is_aligned(0, 4096));
        assert!(is_aligned(1 << 21, 1 << 21));
        assert!(!is_aligned((1 << 21) + 4096, 1 << 21));
        assert!(is_aligned(7, 1));
    }

    #[test]
    fn const_evaluable() {
        const PAGE: u64 = align_up(4097, 4096);
        assert_eq!(PAGE, 8192);
    }
}
