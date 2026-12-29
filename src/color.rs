use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const BLACK: Self = Self { r: 0, g: 0, b: 0 };

    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    pub fn from_hex(s: &str) -> Option<Self> {
        let hex = s.trim().trim_start_matches('#');
        if hex.len() != 6 {
            return None;
        }
        let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
        let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
        let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
        Some(Self { r, g, b })
    }

    pub fn to_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }

    pub fn from_hsv(h: f32, s: f32, v: f32) -> Self {
        let h = ((h % 360.0) + 360.0) % 360.0;
        let s = s.clamp(0.0, 1.0);
        let v = v.clamp(0.0, 1.0);
        let c = v * s;
        let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
        let m = v - c;
        let (rp, gp, bp) = match h {
            h if h < 60.0 => (c, x, 0.0),
            h if h < 120.0 => (x, c, 0.0),
            h if h < 180.0 => (0.0, c, x),
            h if h < 240.0 => (0.0, x, c),
            h if h < 300.0 => (x, 0.0, c),
            _ => (c, 0.0, x),
        };
        Self {
            r: ((rp + m) * 255.0).round().clamp(0.0, 255.0) as u8,
            g: ((gp + m) * 255.0).round().clamp(0.0, 255.0) as u8,
            b: ((bp + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        }
    }

    pub fn to_hsv(self) -> (f32, f32, f32) {
        let r = self.r as f32 / 255.0;
        let g = self.g as f32 / 255.0;
        let b = self.b as f32 / 255.0;
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let delta = max - min;

        let h = if delta < 1e-6 {
            0.0
        } else if (max - r).abs() < 1e-6 {
            60.0 * (((g - b) / delta).rem_euclid(6.0))
        } else if (max - g).abs() < 1e-6 {
            60.0 * (((b - r) / delta) + 2.0)
        } else {
            60.0 * (((r - g) / delta) + 4.0)
        };
        let s = if max < 1e-6 { 0.0 } else { delta / max };
        (h, s, max)
    }

    pub fn lerp(a: Self, b: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        Self {
            r: (a.r as f32 + (b.r as f32 - a.r as f32) * t).round().clamp(0.0, 255.0) as u8,
            g: (a.g as f32 + (b.g as f32 - a.g as f32) * t).round().clamp(0.0, 255.0) as u8,
            b: (a.b as f32 + (b.b as f32 - a.b as f32) * t).round().clamp(0.0, 255.0) as u8,
        }
    }

    pub fn sample_gradient(stops: &[Rgb], t: f32) -> Self {
        if stops.is_empty() {
            return Self::BLACK;
        }
        if stops.len() == 1 {
            return stops[0];
        }
        let t = t.clamp(0.0, 1.0);
        let scaled = t * (stops.len() - 1) as f32;
        let idx = (scaled.floor() as usize).min(stops.len() - 2);
        let frac = scaled - idx as f32;
        Self::lerp(stops[idx], stops[idx + 1], frac)
    }

    /// Boost color saturation/vibrance so keyboard LEDs pop instead of washing out.
    pub fn boost_saturation(self, factor: f32) -> Self {
        if (factor - 1.0).abs() < 0.01 {
            return self;
        }
        let (h, s, v) = self.to_hsv();
        // Gentle vibrance curve: boosts mid-saturation colors more cleanly
        let new_s = (s * factor).clamp(0.0, 1.0);
        Self::from_hsv(h, new_s, v)
    }

    /// Apply perceptual brightness scaling + LED gamma correction.
    pub fn apply_brightness_and_gamma(self, brightness: f32, gamma: f32) -> Self {
        let br = brightness.clamp(0.0, 1.0);
        if br <= 0.001 {
            return Self::BLACK;
        }
        let apply = |c: u8| -> u8 {
            let norm = (c as f32 / 255.0).powf(gamma) * br;
            (norm * 255.0).round().clamp(0.0, 255.0) as u8
        };
        Self {
            r: apply(self.r),
            g: apply(self.g),
            b: apply(self.b),
        }
    }

    pub fn scale(self, factor: f32) -> Self {
        let f = factor.clamp(0.0, 1.0);
        Self {
            r: (self.r as f32 * f).round().clamp(0.0, 255.0) as u8,
            g: (self.g as f32 * f).round().clamp(0.0, 255.0) as u8,
            b: (self.b as f32 * f).round().clamp(0.0, 255.0) as u8,
        }
    }

    pub fn luma(self) -> f32 {
        (0.2126 * self.r as f32 + 0.7152 * self.g as f32 + 0.0722 * self.b as f32) / 255.0
    }
}

impl fmt::Display for Rgb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }
}

/// Curated presets matching the ArchBG OLED aesthetic and popular RGB palettes.
#[derive(Debug, Clone, Copy)]
pub struct ColorPreset {
    pub name: &'static str,
    pub primary: Rgb,
    pub secondary: Rgb,
    pub accent: Rgb,
}

pub const PRESETS: &[ColorPreset] = &[
    ColorPreset {
        name: "Arch Glacial",
        primary: Rgb::new(0x5f, 0xaf, 0xff),
        secondary: Rgb::new(0x87, 0xd7, 0xff),
        accent: Rgb::new(0xd7, 0xaf, 0xff),
    },
    ColorPreset {
        name: "Cyber Neon",
        primary: Rgb::new(0x00, 0xf0, 0xff),
        secondary: Rgb::new(0xff, 0x1e, 0xa8),
        accent: Rgb::new(0x9b, 0x5d, 0xe5),
    },
    ColorPreset {
        name: "Solar Sunset",
        primary: Rgb::new(0xff, 0x5e, 0x3a),
        secondary: Rgb::new(0xff, 0x2a, 0x6d),
        accent: Rgb::new(0xff, 0xc8, 0x37),
    },
    ColorPreset {
        name: "Emerald Matrix",
        primary: Rgb::new(0x00, 0xff, 0x87),
        secondary: Rgb::new(0x00, 0xc4, 0x9a),
        accent: Rgb::new(0x60, 0xea, 0xff),
    },
    ColorPreset {
        name: "Orchid Vapor",
        primary: Rgb::new(0xb4, 0x8e, 0xad),
        secondary: Rgb::new(0xd7, 0xaf, 0xff),
        accent: Rgb::new(0xff, 0xaf, 0xd7),
    },
    ColorPreset {
        name: "Crimson Forge",
        primary: Rgb::new(0xff, 0x24, 0x42),
        secondary: Rgb::new(0xff, 0x7b, 0x00),
        accent: Rgb::new(0xff, 0xd1, 0x66),
    },
    ColorPreset {
        name: "Pure Arctic",
        primary: Rgb::new(0xd8, 0xec, 0xff),
        secondary: Rgb::new(0xa0, 0xd2, 0xff),
        accent: Rgb::new(0xff, 0xff, 0xff),
    },
];

/// Quick-pick swatch palette for shifting primary/secondary colors in TUI.
pub const SWATCHES: &[(&str, Rgb)] = &[
    ("Arch Blue", Rgb::new(0x5f, 0xaf, 0xff)),
    ("Periwinkle", Rgb::new(0x87, 0xaf, 0xff)),
    ("Glacial Cyan", Rgb::new(0x87, 0xd7, 0xff)),
    ("Orchid Lilac", Rgb::new(0xd7, 0xaf, 0xff)),
    ("Pastel Pink", Rgb::new(0xff, 0xaf, 0xd7)),
    ("Soft Mint", Rgb::new(0x87, 0xd7, 0xaf)),
    ("Neon Cyan", Rgb::new(0x00, 0xf0, 0xff)),
    ("Hot Magenta", Rgb::new(0xff, 0x22, 0x99)),
    ("Crimson", Rgb::new(0xff, 0x2a, 0x44)),
    ("Amber Gold", Rgb::new(0xff, 0xb7, 0x03)),
    ("Emerald", Rgb::new(0x00, 0xe6, 0x76)),
    ("Electric Blue", Rgb::new(0x29, 0x79, 0xff)),
    ("Pure White", Rgb::new(0xff, 0xff, 0xff)),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_round_trip_and_validation() {
        let c = Rgb::from_hex("#5fafff").unwrap();
        assert_eq!(c, Rgb::new(0x5f, 0xaf, 0xff));
        assert_eq!(c.to_hex(), "#5fafff");
        assert_eq!(Rgb::from_hex("  ff00aa "), Some(Rgb::new(0xff, 0x00, 0xaa)));
        assert_eq!(Rgb::from_hex("#fff"), None);
        assert_eq!(Rgb::from_hex("#zzzzzz"), None);
    }

    #[test]
    fn hsv_round_trip_preserves_colors() {
        for &c in &[
            Rgb::new(255, 0, 0),
            Rgb::new(0, 255, 0),
            Rgb::new(0, 0, 255),
            Rgb::new(0x5f, 0xaf, 0xff),
            Rgb::new(0xd7, 0xaf, 0xff),
            Rgb::new(128, 128, 128),
        ] {
            let (h, s, v) = c.to_hsv();
            let back = Rgb::from_hsv(h, s, v);
            assert!((c.r as i16 - back.r as i16).abs() <= 1);
            assert!((c.g as i16 - back.g as i16).abs() <= 1);
            assert!((c.b as i16 - back.b as i16).abs() <= 1);
        }
    }

    #[test]
    fn gradient_and_brightness_gamma_behave_expectedly() {
        let stops = [Rgb::new(0, 0, 0), Rgb::new(100, 200, 250)];
        assert_eq!(Rgb::sample_gradient(&stops, 0.0), stops[0]);
        assert_eq!(Rgb::sample_gradient(&stops, 1.0), stops[1]);
        assert_eq!(Rgb::sample_gradient(&stops, 0.5), Rgb::new(50, 100, 125));

        let mid = Rgb::new(128, 128, 128);
        let g1 = mid.apply_brightness_and_gamma(1.0, 1.0);
        let g2 = mid.apply_brightness_and_gamma(1.0, 2.2);
        assert!(g2.r < g1.r);
        assert_eq!(mid.apply_brightness_and_gamma(0.0, 1.5), Rgb::BLACK);
    }

    #[test]
    fn default_primary_is_in_swatches() {
        assert!(SWATCHES
            .iter()
            .any(|(_, c)| *c == Rgb::new(0x5f, 0xaf, 0xff)));
    }
}
