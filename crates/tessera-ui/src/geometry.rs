//! Units and colors.
//!
//! Layout is designed in **DIPs** (device-independent pixels: 1 DIP is one
//! pixel at 100% scaling) and converted to physical pixels with a [`Scale`]
//! derived from the monitor's DPI. A 48 DIP taskbar is 48 px at 100%, 72 px
//! at 150% and 96 px at 200%.

/// DPI that corresponds to 100% scaling.
const BASE_DPI: f32 = 96.0;

/// Conversion factor from DIPs to physical pixels for one monitor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scale(f32);

impl Scale {
    /// The scale for a monitor reporting `dpi` (96 = 100%). A DPI of zero
    /// (never reported by a working system) falls back to 100%.
    #[must_use]
    pub fn from_dpi(dpi: u32) -> Self {
        if dpi == 0 {
            return Self(1.0);
        }
        #[expect(clippy::cast_precision_loss, reason = "DPI values are small integers")]
        Self(dpi as f32 / BASE_DPI)
    }

    /// The factor itself: 1.0 at 100%, 1.5 at 150%.
    #[must_use]
    pub fn factor(self) -> f32 {
        self.0
    }

    /// Converts a length in DIPs to (fractional) pixels.
    #[must_use]
    pub fn px(self, dips: f32) -> f32 {
        dips * self.0
    }

    /// Converts a length in DIPs to whole pixels, rounding to the nearest
    /// pixel so edges stay crisp.
    #[must_use]
    pub fn px_round(self, dips: f32) -> u32 {
        let px = self.px(dips).round();
        if px <= 0.0 {
            return 0;
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "value is positive and rounded; UI lengths are far below u32::MAX"
        )]
        let px = px as u32;
        px
    }
}

/// A color with straight (non-premultiplied) alpha.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Color {
    /// Red, 0–255.
    pub r: u8,
    /// Green, 0–255.
    pub g: u8,
    /// Blue, 0–255.
    pub b: u8,
    /// Opacity, 0 (transparent) – 255 (opaque).
    pub a: u8,
}

impl Color {
    /// An opaque color from red, green and blue components.
    #[must_use]
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    /// Fully transparent.
    pub const TRANSPARENT: Self = Self {
        r: 0,
        g: 0,
        b: 0,
        a: 0,
    };

    /// Converts to the renderer's floating-point color.
    #[must_use]
    pub fn to_rgba(self) -> tessera_win::gfx::Rgba {
        let channel = |value: u8| f32::from(value) / 255.0;
        tessera_win::gfx::Rgba {
            r: channel(self.r),
            g: channel(self.g),
            b: channel(self.b),
            a: channel(self.a),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn common_scaling_levels_convert_dpi_to_factor() {
        assert_eq!(Scale::from_dpi(96).factor(), 1.0);
        assert_eq!(Scale::from_dpi(120).factor(), 1.25);
        assert_eq!(Scale::from_dpi(144).factor(), 1.5);
        assert_eq!(Scale::from_dpi(192).factor(), 2.0);
    }

    #[test]
    fn zero_dpi_falls_back_to_100_percent() {
        assert_eq!(Scale::from_dpi(0).factor(), 1.0);
    }

    #[test]
    fn a_48_dip_bar_scales_with_the_monitor() {
        assert_eq!(Scale::from_dpi(96).px_round(48.0), 48);
        assert_eq!(Scale::from_dpi(120).px_round(48.0), 60);
        assert_eq!(Scale::from_dpi(144).px_round(48.0), 72);
        assert_eq!(Scale::from_dpi(192).px_round(48.0), 96);
    }

    #[test]
    fn pixel_rounding_goes_to_the_nearest_pixel_and_never_below_zero() {
        // 175% of 13 DIP = 22.75 px → 23 px.
        assert_eq!(Scale::from_dpi(168).px_round(13.0), 23);
        assert_eq!(Scale::from_dpi(96).px_round(-5.0), 0);
    }

    #[test]
    fn colors_convert_to_unit_range_channels() {
        let rgba = Color::rgb(255, 0, 51).to_rgba();
        assert_eq!((rgba.r, rgba.g, rgba.b, rgba.a), (1.0, 0.0, 0.2, 1.0));
        assert_eq!(Color::TRANSPARENT.to_rgba().a, 0.0);
    }
}
