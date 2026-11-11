//! Packed RGBA colour.

/// An 8-bit-per-channel, non-premultiplied sRGB colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const TRANSPARENT: Color = Color::rgba(0, 0, 0, 0);
    pub const BLACK: Color = Color::rgb(0, 0, 0);
    pub const WHITE: Color = Color::rgb(255, 255, 255);

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Color { r, g, b, a: 255 }
    }

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Color { r, g, b, a }
    }

    pub fn is_opaque(&self) -> bool {
        self.a == 255
    }

    pub fn is_transparent(&self) -> bool {
        self.a == 0
    }

    /// Source-over compositing of `self` on top of `dst`, in 8-bit sRGB.
    pub fn blend_over(self, dst: Color) -> Color {
        if self.a == 255 {
            return self;
        }
        if self.a == 0 {
            return dst;
        }
        let sa = self.a as u32;
        let da = dst.a as u32;
        // Straight-alpha source-over in 8-bit space:
        //   out_a = sa + da * (1 - sa)
        //   out_c = (sc * sa + dc * da * (1 - sa)) / out_a
        let da_scale = da * (255 - sa) / 255;
        let out_a = sa + da_scale;
        if out_a == 0 {
            return Color::TRANSPARENT;
        }
        let blend = |s: u8, d: u8| -> u8 {
            let v = (s as u32 * sa + d as u32 * da_scale) / out_a;
            v.min(255) as u8
        };
        Color { r: blend(self.r, dst.r), g: blend(self.g, dst.g), b: blend(self.b, dst.b), a: out_a.min(255) as u8 }
    }

    /// Opaque 0xRRGGBB value, useful for host framebuffers.
    pub fn to_rgb_u32(&self) -> u32 {
        ((self.r as u32) << 16) | ((self.g as u32) << 8) | self.b as u32
    }

    /// CSS `rgb()`-style serialization (`rgba()` when translucent).
    pub fn to_css_string(&self) -> String {
        if self.a == 255 {
            format!("rgb({}, {}, {})", self.r, self.g, self.b)
        } else {
            let alpha = (self.a as f64 / 255.0 * 1000.0).round() / 1000.0;
            format!("rgba({}, {}, {}, {})", self.r, self.g, self.b, alpha)
        }
    }

    /// Look up a small, curated set of CSS named colours.
    ///
    /// The full CSS Color Level 4 list is intentionally not included yet;
    /// unsupported names are reported by the CSS parser as invalid values.
    pub fn from_name(name: &str) -> Option<Color> {
        let lower = name.to_ascii_lowercase();
        let rgb = match lower.as_str() {
            "black" => 0x000000,
            "silver" => 0xc0c0c0,
            "gray" | "grey" => 0x808080,
            "white" => 0xffffff,
            "maroon" => 0x800000,
            "red" => 0xff0000,
            "purple" => 0x800080,
            "fuchsia" | "magenta" => 0xff00ff,
            "green" => 0x008000,
            "lime" => 0x00ff00,
            "olive" => 0x808000,
            "yellow" => 0xffff00,
            "navy" => 0x000080,
            "blue" => 0x0000ff,
            "teal" => 0x008080,
            "aqua" | "cyan" => 0x00ffff,
            "orange" => 0xffa500,
            "brown" => 0xa52a2a,
            "pink" => 0xffc0cb,
            "gold" => 0xffd700,
            "tomato" => 0xff6347,
            "steelblue" => 0x4682b4,
            "rebeccapurple" => 0x663399,
            "darkslategray" | "darkslategrey" => 0x2f4f4f,
            "dimgray" | "dimgrey" => 0x696969,
            "darkgray" | "darkgrey" => 0xa9a9a9,
            "lightgray" | "lightgrey" => 0xd3d3d3,
            "gainsboro" => 0xdcdcdc,
            "whitesmoke" => 0xf5f5f5,
            "lightblue" => 0xadd8e6,
            "lightgreen" => 0x90ee90,
            "darkred" => 0x8b0000,
            "darkgreen" => 0x006400,
            "darkblue" => 0x00008b,
            "transparent" => return Some(Color::TRANSPARENT),
            _ => return None,
        };
        Some(Color::rgb(((rgb >> 16) & 0xff) as u8, ((rgb >> 8) & 0xff) as u8, (rgb & 0xff) as u8))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opaque_named_colours() {
        assert_eq!(Color::from_name("black"), Some(Color::BLACK));
        assert_eq!(Color::from_name("WHITE"), Some(Color::WHITE));
        assert_eq!(Color::from_name("nonsense"), None);
        assert_eq!(Color::from_name("transparent"), Some(Color::TRANSPARENT));
    }

    #[test]
    fn blend_opaque_replaces() {
        assert_eq!(Color::BLACK.blend_over(Color::WHITE), Color::BLACK);
    }

    #[test]
    fn blend_transparent_is_noop() {
        assert_eq!(Color::TRANSPARENT.blend_over(Color::WHITE), Color::WHITE);
    }

    #[test]
    fn blend_half_red_over_white() {
        let c = Color::rgba(255, 0, 0, 128).blend_over(Color::WHITE);
        assert_eq!(c.a, 255);
        assert_eq!(c.r, 255);
        assert!(c.g > 120 && c.g < 140, "unexpected green {}", c.g);
        assert_eq!(c.b, c.g);
    }
}
