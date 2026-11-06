//! Integer trigonometry for icons and dials (no floating point).

/// `round(1024 * sin(d degrees))` for `d` in `0..=90`.
const SIN_Q10: [i16; 91] = [
    0, 18, 36, 54, 71, 89, 107, 125, 143, 160, 178, 195, 213, 230, 248, 265, 282, 299, 316, 333, 350, 367, 384, 400,
    416, 433, 449, 465, 481, 496, 512, 527, 543, 558, 573, 587, 602, 616, 630, 644, 658, 672, 685, 698, 711, 724, 737,
    749, 761, 773, 784, 796, 807, 818, 828, 839, 849, 859, 868, 878, 887, 896, 904, 912, 920, 928, 935, 943, 949, 956,
    962, 968, 974, 979, 984, 989, 994, 998, 1002, 1005, 1008, 1011, 1014, 1016, 1018, 1020, 1022, 1023, 1023, 1024,
    1024,
];

/// Sine of `degrees` scaled by 1024.
pub fn sin_q10(degrees: i32) -> i32 {
    let d = degrees.rem_euclid(360);
    let value = match d {
        0..=90 => SIN_Q10[d as usize],
        91..=180 => SIN_Q10[(180 - d) as usize],
        181..=270 => -SIN_Q10[(d - 180) as usize],
        _ => -SIN_Q10[(360 - d) as usize],
    };
    i32::from(value)
}

/// Cosine of `degrees` scaled by 1024.
pub fn cos_q10(degrees: i32) -> i32 {
    sin_q10(degrees + 90)
}

/// Point on a circle: `(cx + r*cos, cy + r*sin)` with all values in the same
/// fixed-point unit as `r`. Angles are clockwise from 3 o'clock on a y-down screen.
pub fn polar(cx: i32, cy: i32, r: i32, degrees: i32) -> (i32, i32) {
    (cx + r * cos_q10(degrees) / 1024, cy + r * sin_q10(degrees) / 1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_floating_point_everywhere() {
        for d in -720..=720 {
            let exact = (d as f64).to_radians().sin() * 1024.0;
            assert!((sin_q10(d) as f64 - exact).abs() <= 1.0, "sin({d})");
            let exact = (d as f64).to_radians().cos() * 1024.0;
            assert!((cos_q10(d) as f64 - exact).abs() <= 1.0, "cos({d})");
        }
    }

    #[test]
    fn cardinal_points() {
        assert_eq!(polar(100, 100, 50, 0), (150, 100));
        assert_eq!(polar(100, 100, 50, 90), (100, 150));
        assert_eq!(polar(100, 100, 50, 180), (50, 100));
        assert_eq!(polar(100, 100, 50, 270), (100, 50));
    }
}
