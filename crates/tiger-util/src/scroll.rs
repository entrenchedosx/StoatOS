//! Scrollbar geometry shared by list and text views.

/// Smallest thumb length in pixels so it stays grabbable.
pub const MIN_THUMB: i32 = 28;

/// Largest valid scroll offset for `content` items in a `view`-sized window.
pub fn max_offset(content: i32, view: i32) -> i32 {
    (content - view).max(0)
}

/// Clamps `offset` into `0..=max_offset`.
pub fn clamp_offset(offset: i32, content: i32, view: i32) -> i32 {
    offset.clamp(0, max_offset(content, view))
}

/// Thumb `(start, length)` within a track of `track` pixels, or `None` when
/// everything fits and no scrollbar is needed.
pub fn thumb(track: i32, content: i32, view: i32, offset: i32) -> Option<(i32, i32)> {
    if content <= view || track <= 0 || view <= 0 {
        return None;
    }
    let len = ((track as i64 * view as i64 / content as i64) as i32).clamp(MIN_THUMB.min(track), track);
    let travel = track - len;
    let max = max_offset(content, view);
    let start = (clamp_offset(offset, content, view) as i64 * travel as i64 / max as i64) as i32;
    Some((start, len))
}

/// Inverse of [`thumb`]: the content offset for a thumb whose top edge is at
/// `thumb_start` (used while dragging).
pub fn offset_for_thumb(track: i32, content: i32, view: i32, thumb_start: i32) -> i32 {
    let Some((_, len)) = thumb(track, content, view, 0) else { return 0 };
    let travel = (track - len).max(1);
    let max = max_offset(content, view);
    (thumb_start.clamp(0, travel) as i64 * max as i64 / travel as i64) as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_thumb_when_everything_fits() {
        assert_eq!(thumb(200, 10, 10, 0), None);
        assert_eq!(thumb(200, 5, 10, 0), None);
        assert_eq!(thumb(0, 100, 10, 0), None);
    }

    #[test]
    fn thumb_size_and_position() {
        let (start, len) = thumb(200, 100, 25, 0).unwrap();
        assert_eq!((start, len), (0, 50));
        let (start, _) = thumb(200, 100, 25, 75).unwrap();
        assert_eq!(start, 150, "scrolled to the end puts the thumb at the end of the track");
        let (start, _) = thumb(200, 100, 25, 37).unwrap();
        assert!((70..=80).contains(&start));
    }

    #[test]
    fn thumb_never_shrinks_below_minimum() {
        let (_, len) = thumb(300, 100_000, 10, 0).unwrap();
        assert_eq!(len, MIN_THUMB);
    }

    #[test]
    fn offsets_are_clamped() {
        assert_eq!(clamp_offset(-5, 100, 20), 0);
        assert_eq!(clamp_offset(500, 100, 20), 80);
        assert_eq!(clamp_offset(7, 10, 20), 0);
        assert_eq!(thumb(100, 100, 20, 9999).unwrap().0 + thumb(100, 100, 20, 9999).unwrap().1, 100);
    }

    #[test]
    fn dragging_round_trips() {
        for offset in (0..=80).step_by(8) {
            let (start, _) = thumb(200, 100, 20, offset).unwrap();
            let back = offset_for_thumb(200, 100, 20, start);
            assert!((back - offset).abs() <= 1, "{offset} -> {start} -> {back}");
        }
        assert_eq!(offset_for_thumb(200, 100, 20, -50), 0);
        assert_eq!(offset_for_thumb(200, 100, 20, 9999), 80);
    }
}
