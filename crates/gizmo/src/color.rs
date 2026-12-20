use gizmo_math::Vec4;

/// RGBA colour, held as four floats in the 0.0 – 1.0 range.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Color(pub Vec4);

impl Color {
    // ─── The named colours ───────────────────────────────────────────────────
    //
    // Components are taken literally, with no sRGB conversion: `RED` is `(1, 0, 0)` in whatever
    // space the consumer reads it as. For a material's albedo that is linear, so these are the
    // *linear* primaries and read brighter than the same hex value in a paint program.
    /// Pure red.
    pub const RED: Color = Color(Vec4::new(1.0, 0.0, 0.0, 1.0));
    /// Pure green.
    pub const GREEN: Color = Color(Vec4::new(0.0, 1.0, 0.0, 1.0));
    /// Pure blue.
    pub const BLUE: Color = Color(Vec4::new(0.0, 0.0, 1.0, 1.0));
    /// Opaque white.
    pub const WHITE: Color = Color(Vec4::new(1.0, 1.0, 1.0, 1.0));
    /// Opaque black.
    pub const BLACK: Color = Color(Vec4::new(0.0, 0.0, 0.0, 1.0));
    /// Red + green.
    pub const YELLOW: Color = Color(Vec4::new(1.0, 1.0, 0.0, 1.0));
    /// Green + blue.
    pub const CYAN: Color = Color(Vec4::new(0.0, 1.0, 1.0, 1.0));
    /// Red + blue.
    pub const MAGENTA: Color = Color(Vec4::new(1.0, 0.0, 1.0, 1.0));
    /// Half-bright red with a little green.
    pub const ORANGE: Color = Color(Vec4::new(1.0, 0.5, 0.0, 1.0));
    /// Mid grey, 0.5 on every channel.
    pub const GRAY: Color = Color(Vec4::new(0.5, 0.5, 0.5, 1.0));
    /// Dark grey, 0.2 on every channel.
    pub const DARK_GRAY: Color = Color(Vec4::new(0.2, 0.2, 0.2, 1.0));
    /// Fully transparent black — alpha 0, so it is invisible rather than dark.
    pub const TRANSPARENT: Color = Color(Vec4::new(0.0, 0.0, 0.0, 0.0));

    // ─── Constructors ────────────────────────────────────────────────────────

    /// Construct from RGB float values (between 0.0 - 1.0).
    #[inline]
    pub const fn rgb(r: f32, g: f32, b: f32) -> Self {
        Color(Vec4::new(r, g, b, 1.0))
    }

    /// Construct from RGBA float values (between 0.0 - 1.0).
    #[inline]
    pub const fn rgba(r: f32, g: f32, b: f32, a: f32) -> Self {
        Color(Vec4::new(r, g, b, a))
    }

    /// Construct from RGB integer values between 0-255, taken **literally** — `255 / 255` per
    /// channel, no sRGB decoding. For a colour picked in a paint program or written as CSS, which
    /// is sRGB, use [`srgb_u8`](Self::srgb_u8): used as-is in a linear slot (a material's albedo,
    /// a UI `BackgroundColor`) it reads brighter and greyer than it looked where it was picked.
    #[inline]
    pub fn rgb8(r: u8, g: u8, b: u8) -> Self {
        Color(Vec4::new(
            r as f32 / 255.0,
            g as f32 / 255.0,
            b as f32 / 255.0,
            1.0,
        ))
    }

    /// Construct from a hex string. Example: `Color::hex("#FF5733")`, `Color::hex("FF5733")` or RGBA
    /// `#FF5733AA`. Taken **literally**, like [`rgb8`](Self::rgb8) — a hex code from a paint program
    /// is sRGB; for that, [`srgb_hex`](Self::srgb_hex).
    pub fn hex(s: &str) -> Self {
        let s = s.trim_start_matches('#');
        let bytes = s.as_bytes();
        let parse = |i: usize| -> f32 {
            let slice = std::str::from_utf8(&bytes[i..i + 2]).unwrap_or("ff");
            u8::from_str_radix(slice, 16).unwrap_or(255) as f32 / 255.0
        };
        if bytes.len() >= 8 {
            Color(Vec4::new(parse(0), parse(2), parse(4), parse(6)))
        } else if bytes.len() >= 6 {
            Color(Vec4::new(parse(0), parse(2), parse(4), 1.0))
        } else {
            Color::WHITE
        }
    }

    /// A colour given in **sRGB** — what a colour picker, a paint program or CSS shows — converted to
    /// the linear values the engine's colour slots expect (material albedo, light colour, UI
    /// `BackgroundColor`, text). Alpha is linear already and passes through.
    ///
    /// ```
    /// # use gizmo::color::Color;
    /// let mid = Color::srgb(0.5, 0.5, 0.5);
    /// assert!((mid.0.x - 0.214).abs() < 1e-3); // sRGB 50 % grey is 21 % linear
    /// assert_eq!(Color::srgb_hex("#808080"), Color::srgb_u8(128, 128, 128));
    /// ```
    #[must_use]
    pub fn srgb(r: f32, g: f32, b: f32) -> Self {
        let decode = |c: f32| {
            let c = c.clamp(0.0, 1.0);
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        Color(Vec4::new(decode(r), decode(g), decode(b), 1.0))
    }

    /// [`srgb`](Self::srgb) from 0–255 channels — a colour picker's numbers.
    #[must_use]
    pub fn srgb_u8(r: u8, g: u8, b: u8) -> Self {
        Self::srgb(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0)
    }

    /// [`srgb`](Self::srgb) from a hex code — `#RRGGBB` or `#RRGGBBAA` (alpha taken linear), the `#`
    /// optional. Anything shorter is white, as in [`hex`](Self::hex).
    #[must_use]
    pub fn srgb_hex(s: &str) -> Self {
        let raw = Self::hex(s);
        Self::srgb(raw.0.x, raw.0.y, raw.0.z).with_alpha(raw.0.w)
    }

    /// The hex code [`srgb_hex`](Self::srgb_hex) reads this colour from — `#RRGGBB`, or
    /// `#RRGGBBAA` when it is not opaque: what a colour picker shows. [`to_hex`](Self::to_hex)
    /// writes the stored (linear) channels as they are, so it is the inverse of
    /// [`hex`](Self::hex) only; `srgb_hex` had none, and a colour read from a scene could not be
    /// written back as the code it was authored with.
    ///
    /// ```
    /// # use gizmo::color::Color;
    /// assert_eq!(Color::srgb_hex("#6E6A64").to_srgb_hex(), "#6E6A64");
    /// ```
    #[must_use]
    pub fn to_srgb_hex(self) -> String {
        let encode = |c: f32| {
            let c = c.clamp(0.0, 1.0);
            let s = if c <= 0.003_130_8 {
                c * 12.92
            } else {
                1.055 * c.powf(1.0 / 2.4) - 0.055
            };
            (s * 255.0).round() as u8
        };
        let (r, g, b) = (encode(self.0.x), encode(self.0.y), encode(self.0.z));
        if self.0.w < 0.999 {
            let a = (self.0.w.clamp(0.0, 1.0) * 255.0).round() as u8;
            format!("#{r:02X}{g:02X}{b:02X}{a:02X}")
        } else {
            format!("#{r:02X}{g:02X}{b:02X}")
        }
    }

    /// Converts the color to Hex format and returns it. Example: "#FF5733"
    pub fn to_hex(self) -> String {
        let r = (self.0.x.clamp(0.0, 1.0) * 255.0).round() as u8;
        let g = (self.0.y.clamp(0.0, 1.0) * 255.0).round() as u8;
        let b = (self.0.z.clamp(0.0, 1.0) * 255.0).round() as u8;

        if self.0.w < 0.999 {
            let a = (self.0.w.clamp(0.0, 1.0) * 255.0).round() as u8;
            format!("#{:02X}{:02X}{:02X}{:02X}", r, g, b, a)
        } else {
            format!("#{:02X}{:02X}{:02X}", r, g, b)
        }
    }

    /// Performs linear interpolation (blending) between two colors.
    pub fn lerp(self, other: Color, t: f32) -> Color {
        let t = t.clamp(0.0, 1.0);
        Color(Vec4::new(
            self.0.x + (other.0.x - self.0.x) * t,
            self.0.y + (other.0.y - self.0.y) * t,
            self.0.z + (other.0.z - self.0.z) * t,
            self.0.w + (other.0.w - self.0.w) * t,
        ))
    }

    /// Merge with an alpha (transparency).
    #[inline]
    pub fn with_alpha(mut self, a: f32) -> Self {
        self.0.w = a;
        self
    }

    /// Return the inner Vec4 value.
    #[inline]
    pub fn to_vec4(self) -> Vec4 {
        self.0
    }
}

impl Default for Color {
    /// Default color: opaque white (`Color::WHITE`).
    fn default() -> Self {
        Color::WHITE
    }
}

impl From<Color> for Vec4 {
    fn from(c: Color) -> Vec4 {
        c.0
    }
}

impl From<Vec4> for Color {
    fn from(v: Vec4) -> Color {
        Color(v)
    }
}

#[cfg(test)]
mod tests {
    /// sRGB decoding at the ends and across the curve's knee, and alpha passing through untouched:
    /// black and white are fixed points, the linear toe below 0.04045 divides by 12.92, the power
    /// segment above it gives 21.4 % for 50 %.
    #[test]
    fn srgb_constructors_decode_to_linear() {
        let close = |a: f32, b: f32| (a - b).abs() < 1e-4;
        assert_eq!(
            Color::srgb(0.0, 1.0, 0.0),
            Color::rgb(0.0, 1.0, 0.0),
            "0 and 1 are fixed points"
        );
        assert!(
            close(Color::srgb(0.04, 0.0, 0.0).0.x, 0.04 / 12.92),
            "the linear toe"
        );
        assert!(
            close(Color::srgb(0.5, 0.0, 0.0).0.x, 0.21404),
            "the power segment"
        );
        let c = Color::srgb_hex("#80808040");
        assert!(
            close(c.0.x, 0.21586) && close(c.0.w, 64.0 / 255.0),
            "hex decodes the colour, not the alpha: {c:?}"
        );
        assert_eq!(Color::srgb_hex("FFFFFF"), Color::WHITE);
    }

    use super::*;

    /// Every 8-bit sRGB channel comes back as it went in.
    #[test]
    fn an_srgb_hex_code_reads_back_as_written() {
        for v in 0..=255u8 {
            let code = format!("#{v:02X}{:02X}{:02X}", 255 - v, v / 2);
            assert_eq!(Color::srgb_hex(&code).to_srgb_hex(), code);
        }
        assert_eq!(Color::srgb_hex("#10203080").to_srgb_hex(), "#10203080");
    }

    fn approx(a: f32, b: f32) {
        assert!((a - b).abs() < 1e-6, "{a} != {b}");
    }

    #[test]
    fn rgb_sets_opaque_alpha() {
        let c = Color::rgb(0.1, 0.2, 0.3);
        assert_eq!(c.0, Vec4::new(0.1, 0.2, 0.3, 1.0));
    }

    #[test]
    fn rgba_passes_alpha_through() {
        let c = Color::rgba(0.1, 0.2, 0.3, 0.4);
        assert_eq!(c.0, Vec4::new(0.1, 0.2, 0.3, 0.4));
    }

    #[test]
    fn rgb8_maps_255_to_one_and_0_to_zero() {
        assert_eq!(
            Color::rgb8(255, 0, 128).0,
            Vec4::new(1.0, 0.0, 128.0 / 255.0, 1.0)
        );
        // sınır: 0 ve 255 tam uçlar
        assert_eq!(Color::rgb8(0, 0, 0), Color::BLACK);
        assert_eq!(Color::rgb8(255, 255, 255), Color::WHITE);
    }

    #[test]
    fn hex_parses_with_and_without_hash() {
        let a = Color::hex("#FF5733");
        let b = Color::hex("FF5733");
        assert_eq!(a, b);
        approx(a.0.x, 1.0);
        approx(a.0.y, 0x57 as f32 / 255.0);
        approx(a.0.z, 0x33 as f32 / 255.0);
        approx(a.0.w, 1.0);
    }

    #[test]
    fn hex_parses_rgba_8_digits() {
        let c = Color::hex("#FF573380");
        approx(c.0.x, 1.0);
        approx(c.0.w, 0x80 as f32 / 255.0);
    }

    #[test]
    fn hex_too_short_falls_back_to_white() {
        assert_eq!(Color::hex("#abc"), Color::WHITE);
        assert_eq!(Color::hex(""), Color::WHITE);
        assert_eq!(Color::hex("#"), Color::WHITE);
    }

    #[test]
    fn hex_invalid_digits_default_to_full_channel() {
        // u8::from_str_radix hatası → unwrap_or(255) → 1.0 (panik YOK)
        let c = Color::hex("ZZZZZZ");
        assert_eq!(c, Color::WHITE);
    }

    #[test]
    fn to_hex_opaque_omits_alpha() {
        assert_eq!(Color::RED.to_hex(), "#FF0000");
        assert_eq!(Color::WHITE.to_hex(), "#FFFFFF");
        assert_eq!(Color::BLACK.to_hex(), "#000000");
    }

    #[test]
    fn to_hex_includes_alpha_when_translucent() {
        // 0.5 * 255 = 127.5 → round = 128 = 0x80
        assert_eq!(Color::rgba(1.0, 0.0, 0.0, 0.5).to_hex(), "#FF000080");
    }

    #[test]
    fn to_hex_clamps_out_of_range_channels() {
        // negatif/1'in üstü kanallar [0,1]'e kırpılır
        assert_eq!(Color::rgba(2.0, -1.0, 0.5, 1.0).to_hex(), "#FF0080");
    }

    #[test]
    fn hex_round_trips_within_one_lsb() {
        for c in [
            Color::RED,
            Color::ORANGE,
            Color::rgb8(17, 200, 99),
            Color::rgba(0.3, 0.6, 0.9, 0.4),
        ] {
            let back = Color::hex(&c.to_hex());
            for (a, b) in [
                (c.0.x, back.0.x),
                (c.0.y, back.0.y),
                (c.0.z, back.0.z),
                (c.0.w, back.0.w),
            ] {
                assert!((a - b).abs() <= 1.0 / 255.0 + 1e-6, "{a} vs {b}");
            }
        }
    }

    #[test]
    fn lerp_endpoints_and_midpoint() {
        assert_eq!(Color::BLACK.lerp(Color::WHITE, 0.0), Color::BLACK);
        assert_eq!(Color::BLACK.lerp(Color::WHITE, 1.0), Color::WHITE);
        let mid = Color::BLACK.lerp(Color::WHITE, 0.5);
        assert_eq!(mid.0, Vec4::new(0.5, 0.5, 0.5, 1.0));
    }

    #[test]
    fn lerp_clamps_t_outside_unit_range() {
        assert_eq!(Color::BLACK.lerp(Color::WHITE, -3.0), Color::BLACK);
        assert_eq!(Color::BLACK.lerp(Color::WHITE, 5.0), Color::WHITE);
    }

    #[test]
    fn with_alpha_only_touches_w() {
        let c = Color::RED.with_alpha(0.25);
        assert_eq!(c.0, Vec4::new(1.0, 0.0, 0.0, 0.25));
    }

    #[test]
    fn default_is_opaque_white() {
        assert_eq!(Color::default(), Color::WHITE);
    }

    #[test]
    fn vec4_conversions_round_trip() {
        let v = Vec4::new(0.2, 0.4, 0.6, 0.8);
        let c: Color = v.into();
        let back: Vec4 = c.into();
        assert_eq!(v, back);
        assert_eq!(c.to_vec4(), v);
    }
}
