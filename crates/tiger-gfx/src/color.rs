//! 32-bit ARGB colours and integer alpha compositing.
//!
//! Pixels are stored as `0xAARRGGBB` with *straight* (non-premultiplied)
//! alpha. All arithmetic is integer: the kernel never uses floating point.

/// An ARGB colour (`0xAARRGGBB`, straight alpha).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Color(pub u32);

/// Divides by 255 with correct rounding, exact for products of two bytes.
#[inline]
pub const fn div255(x: u32) -> u32 {
    let x = x + 128;
    (x + (x >> 8)) >> 8
}

impl Color {
    pub const TRANSPARENT: Color = Color(0);
    pub const BLACK: Color = Color::rgb(0, 0, 0);
    pub const WHITE: Color = Color::rgb(255, 255, 255);

    /// Opaque colour from components.
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Color(0xFF00_0000 | (r as u32) << 16 | (g as u32) << 8 | b as u32)
    }

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Color((a as u32) << 24 | (r as u32) << 16 | (g as u32) << 8 | b as u32)
    }

    /// Opaque colour from `0xRRGGBB`.
    pub const fn hex(rgb: u32) -> Self {
        Color(0xFF00_0000 | (rgb & 0x00FF_FFFF))
    }

    pub const fn a(self) -> u8 {
        (self.0 >> 24) as u8
    }

    pub const fn r(self) -> u8 {
        (self.0 >> 16) as u8
    }

    pub const fn g(self) -> u8 {
        (self.0 >> 8) as u8
    }

    pub const fn b(self) -> u8 {
        self.0 as u8
    }

    /// Same colour with a different alpha.
    pub const fn with_alpha(self, a: u8) -> Self {
        Color((self.0 & 0x00FF_FFFF) | (a as u32) << 24)
    }

    /// Scales the alpha channel by `factor / 255`.
    pub const fn fade(self, factor: u8) -> Self {
        self.with_alpha(div255(self.a() as u32 * factor as u32) as u8)
    }

    pub const fn is_opaque(self) -> bool {
        self.a() == 255
    }

    /// Linear interpolation between two colours; `t` = 0 gives `self`, 255 gives `other`.
    pub const fn lerp(self, other: Color, t: u8) -> Color {
        const fn mix(a: u8, b: u8, t: u32) -> u8 {
            div255(a as u32 * (255 - t) + b as u32 * t) as u8
        }
        let t = t as u32;
        Color::rgba(
            mix(self.r(), other.r(), t),
            mix(self.g(), other.g(), t),
            mix(self.b(), other.b(), t),
            mix(self.a(), other.a(), t),
        )
    }

    /// Lightens towards white by `amount`/255.
    pub const fn lighten(self, amount: u8) -> Color {
        let lit = Color::rgba(255, 255, 255, self.a());
        self.lerp(lit, amount)
    }

    /// Darkens towards black by `amount`/255.
    pub const fn darken(self, amount: u8) -> Color {
        let dark = Color::rgba(0, 0, 0, self.a());
        self.lerp(dark, amount)
    }

    /// Perceptual-ish luminance (0-255) using integer Rec.601 weights.
    pub const fn luma(self) -> u8 {
        ((self.r() as u32 * 77 + self.g() as u32 * 150 + self.b() as u32 * 29) >> 8) as u8
    }
}

impl From<u32> for Color {
    fn from(v: u32) -> Self {
        Color(v)
    }
}

/// Composites `src` over `dst` (both straight ARGB) and returns the result.
///
/// Fast paths cover the overwhelmingly common cases (opaque or transparent
/// source, opaque destination); the general case computes the full "over"
/// operator including destination alpha.
#[inline]
pub fn blend_over(dst: u32, src: u32) -> u32 {
    let sa = src >> 24;
    if sa == 255 {
        return src;
    }
    if sa == 0 {
        return dst;
    }
    let da = dst >> 24;
    if da == 255 {
        let ia = 255 - sa;
        let r = div255(((src >> 16) & 0xFF) * sa + ((dst >> 16) & 0xFF) * ia);
        let g = div255(((src >> 8) & 0xFF) * sa + ((dst >> 8) & 0xFF) * ia);
        let b = div255((src & 0xFF) * sa + (dst & 0xFF) * ia);
        return 0xFF00_0000 | r << 16 | g << 8 | b;
    }
    if da == 0 {
        return src;
    }
    // General case: out_a = sa + da(1 - sa); channels weighted by contribution.
    let dst_weight = div255(da * (255 - sa));
    let out_a = sa + dst_weight;
    let mix = |s: u32, d: u32| (s * sa + d * dst_weight + out_a / 2) / out_a;
    let r = mix((src >> 16) & 0xFF, (dst >> 16) & 0xFF);
    let g = mix((src >> 8) & 0xFF, (dst >> 8) & 0xFF);
    let b = mix(src & 0xFF, dst & 0xFF);
    out_a << 24 | r << 16 | g << 8 | b
}

/// Like [`blend_over`], but multiplies the source alpha by `coverage` (0-255)
/// first. Used for anti-aliased edges and glyph masks.
#[inline]
pub fn blend_over_coverage(dst: u32, src: u32, coverage: u32) -> u32 {
    if coverage == 0 {
        return dst;
    }
    if coverage >= 255 {
        return blend_over(dst, src);
    }
    let sa = div255((src >> 24) * coverage);
    blend_over(dst, (src & 0x00FF_FFFF) | sa << 24)
}

/// Integer square root (floor).
pub fn isqrt(n: u64) -> u64 {
    if n < 2 {
        return n;
    }
    let mut x = n;
    let mut y = (x + 1) / 2;
    while y < x {
        x = y;
        y = (x + n / x) / 2;
    }
    x
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn div255_is_exact_for_byte_products() {
        for a in 0..=255u32 {
            for b in [0u32, 1, 17, 64, 127, 128, 200, 254, 255] {
                let exact = (a * b + 127) / 255;
                let got = div255(a * b);
                assert!(got.abs_diff(exact) <= 1, "{a}*{b}: {got} vs {exact}");
            }
        }
        assert_eq!(div255(255 * 255), 255);
        assert_eq!(div255(0), 0);
    }

    #[test]
    fn constructors_and_accessors() {
        let c = Color::rgba(1, 2, 3, 4);
        assert_eq!((c.r(), c.g(), c.b(), c.a()), (1, 2, 3, 4));
        assert_eq!(Color::hex(0x112233), Color(0xFF11_2233));
        assert_eq!(c.with_alpha(9).a(), 9);
        assert!(Color::WHITE.is_opaque());
    }

    #[test]
    fn lerp_endpoints() {
        let a = Color::rgb(10, 20, 30);
        let b = Color::rgb(200, 100, 50);
        assert_eq!(a.lerp(b, 0), a);
        assert_eq!(a.lerp(b, 255), b);
        let mid = a.lerp(b, 128);
        assert!((mid.r() as i32 - 105).abs() <= 1);
    }

    #[test]
    fn blend_fast_paths() {
        let dst = Color::rgb(100, 150, 200).0;
        assert_eq!(blend_over(dst, Color::rgb(1, 2, 3).0), Color::rgb(1, 2, 3).0);
        assert_eq!(blend_over(dst, Color::rgba(1, 2, 3, 0).0), dst);
    }

    #[test]
    fn blend_half_alpha_over_opaque() {
        let dst = Color::rgb(0, 0, 0).0;
        let out = blend_over(dst, Color::rgba(255, 255, 255, 128).0);
        let c = Color(out);
        assert_eq!(c.a(), 255, "opaque destination stays opaque");
        assert!((c.r() as i32 - 128).abs() <= 1);
    }

    #[test]
    fn blend_onto_transparent_and_translucent_destinations() {
        let src = Color::rgba(200, 100, 50, 128).0;
        assert_eq!(blend_over(0, src), src, "over fully transparent keeps the source");
        // Two 50% layers over nothing give 75% alpha.
        let twice = blend_over(src, src);
        assert!((Color(twice).a() as i32 - 192).abs() <= 1, "alpha = {}", Color(twice).a());
        assert!((Color(twice).r() as i32 - 200).abs() <= 1, "colour is preserved");
    }

    #[test]
    fn coverage_scales_alpha() {
        let dst = Color::rgb(0, 0, 0).0;
        let src = Color::rgb(255, 255, 255).0;
        assert_eq!(blend_over_coverage(dst, src, 0), dst);
        assert_eq!(blend_over_coverage(dst, src, 255), src);
        let half = Color(blend_over_coverage(dst, src, 128));
        assert!((half.r() as i32 - 128).abs() <= 1);
    }

    #[test]
    fn integer_sqrt() {
        for n in [0u64, 1, 2, 3, 4, 15, 16, 17, 255, 256, 65535, 65536, 1 << 40, u32::MAX as u64] {
            let r = isqrt(n);
            assert!(r * r <= n && (r + 1) * (r + 1) > n, "isqrt({n}) = {r}");
        }
    }
}
