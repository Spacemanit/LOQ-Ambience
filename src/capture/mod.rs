use crate::color::Rgb;
use crate::config::{CaptureRegion, LampPos};
use anyhow::Result;

#[derive(Debug, Clone)]
pub struct ScreenSample {
    pub zone_colors: Vec<Rgb>,
    pub screen_strip: Vec<Rgb>,
}

#[cfg(target_os = "linux")]
mod linux_wayland;
#[cfg(target_os = "linux")]
mod linux_x11;
#[cfg(windows)]
mod windows;

pub struct ScreenCapturer(Backend);

enum Backend {
    #[cfg(target_os = "linux")]
    Wayland(Box<linux_wayland::WaylandCapturer>),
    #[cfg(target_os = "linux")]
    X11(linux_x11::X11Capturer),
    #[cfg(windows)]
    Windows(windows::WindowsCapturer),
}

impl ScreenCapturer {
    pub fn connect() -> Result<Self> {
        #[cfg(target_os = "linux")]
        {
            if std::env::var_os("WAYLAND_DISPLAY").is_some() {
                // XWayland cannot see the compositor's desktop.
                return Ok(Self(Backend::Wayland(Box::new(
                    linux_wayland::WaylandCapturer::connect()?,
                ))));
            }
            Ok(Self(Backend::X11(linux_x11::X11Capturer::connect()?)))
        }
        #[cfg(windows)]
        {
            Ok(Self(Backend::Windows(windows::WindowsCapturer::connect()?)))
        }
    }

    pub fn backend_name(&self) -> &'static str {
        match &self.0 {
            #[cfg(target_os = "linux")]
            Backend::Wayland(_) => "Wayland wlr-screencopy",
            #[cfg(target_os = "linux")]
            Backend::X11(c) => c.backend_name(),
            #[cfg(windows)]
            Backend::Windows(c) => c.backend_name(),
        }
    }

    pub fn capture_zones(
        &mut self,
        lamps: &[LampPos],
        region: CaptureRegion,
    ) -> Result<ScreenSample> {
        match &mut self.0 {
            #[cfg(target_os = "linux")]
            Backend::Wayland(c) => c.capture_zones(lamps, region),
            #[cfg(target_os = "linux")]
            Backend::X11(c) => c.capture_zones(lamps, region),
            #[cfg(windows)]
            Backend::Windows(c) => c.capture_zones(lamps, region),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PixelFormat {
    Bgrx8888,
    Rgbx8888,
    #[cfg_attr(windows, allow(dead_code))]
    Rgb888,
    #[cfg_attr(windows, allow(dead_code))]
    Bgr888,
    #[cfg_attr(windows, allow(dead_code))]
    Xrgb2101010,
    Xbgr2101010,
    #[cfg_attr(not(windows), allow(dead_code))]
    Rgba16F,
}

impl PixelFormat {
    fn bytes_per_pixel(self) -> usize {
        match self {
            Self::Rgb888 | Self::Bgr888 => 3,
            Self::Rgba16F => 8,
            _ => 4,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct FrameBuffer<'a> {
    pub data: &'a [u8],
    pub width: usize,
    pub height: usize,
    pub stride: usize,
    pub format: PixelFormat,
    pub y_invert: bool,
}

impl FrameBuffer<'_> {
    fn sample(&self, lamps: &[LampPos], region: CaptureRegion) -> ScreenSample {
        ScreenSample {
            zone_colors: sample_zones(self, lamps, region),
            screen_strip: sample_strip(self, 16, region),
        }
    }
}

fn f16_to_f32(bits: u16) -> f32 {
    let sign = (bits as u32 & 0x8000) << 16;
    let fraction = bits as u32 & 0x3ff;
    match (bits >> 10) & 31 {
        0 => f32::from_bits(sign | (127 << 23)) * fraction as f32 / 16_777_216.0,
        31 => f32::from_bits(sign | 0x7f80_0000 | (fraction << 13)),
        exp => f32::from_bits(sign | ((exp as u32 + 112) << 23) | (fraction << 13)),
    }
}

#[inline]
fn decode_pixel(data: &[u8], off: usize, format: PixelFormat) -> (u8, u8, u8) {
    use PixelFormat::*;
    let p = &data[off..];
    match format {
        Bgrx8888 | Bgr888 => (p[2], p[1], p[0]),
        Rgbx8888 | Rgb888 => (p[0], p[1], p[2]),
        Xrgb2101010 | Xbgr2101010 => {
            let v = u32::from_le_bytes([p[0], p[1], p[2], p[3]]);
            let (high, mid, low) = ((v >> 22) as u8, (v >> 12) as u8, (v >> 2) as u8);
            if format == Xrgb2101010 {
                (high, mid, low)
            } else {
                (low, mid, high)
            }
        }
        Rgba16F => {
            let channel = |i: usize| {
                let c = f16_to_f32(u16::from_le_bytes([p[i], p[i + 1]])).max(0.0);
                if c.is_infinite() {
                    return 255;
                }
                ((c / (1.0 + c)).powf(1.0 / 2.2) * 255.0)
                    .round()
                    .clamp(0.0, 255.0) as u8
            };
            (channel(0), channel(2), channel(4))
        }
    }
}

fn sample_rect(frame: &FrameBuffer<'_>, x0_f: f32, y0_f: f32, x1_f: f32, y1_f: f32) -> Rgb {
    let FrameBuffer {
        data,
        width,
        height,
        stride,
        format,
        y_invert,
    } = *frame;
    if width == 0 || height == 0 {
        return Rgb::BLACK;
    }
    let bpp = format.bytes_per_pixel();
    let x0 = ((x0_f.clamp(0.0, 1.0) * width as f32) as usize).min(width - 1);
    let x1 = ((x1_f.clamp(0.0, 1.0) * width as f32).ceil() as usize).clamp(x0 + 1, width);
    let y0 = ((y0_f.clamp(0.0, 1.0) * height as f32) as usize).min(height - 1);
    let y1 = ((y1_f.clamp(0.0, 1.0) * height as f32).ceil() as usize).clamp(y0 + 1, height);

    // Keep sampling cost roughly constant across resolutions.
    let step_x = ((x1 - x0) / 14).max(1);
    let step_y = ((y1 - y0) / 10).max(1);

    let mut r_sum = 0.0f64;
    let mut g_sum = 0.0f64;
    let mut b_sum = 0.0f64;
    let mut w_sum = 0.0f64;

    let mut y = y0;
    while y < y1 {
        let src_y = if y_invert { height - 1 - y } else { y };
        let row_off = src_y * stride;
        let mut x = x0;
        while x < x1 {
            let off = row_off + x * bpp;
            if off + bpp <= data.len() {
                let (r, g, b) = decode_pixel(data, off, format);
                // Slight chromatic weight so colorful accents aren't drowned out by dark app backgrounds
                let max_c = r.max(g).max(b) as f64;
                let min_c = r.min(g).min(b) as f64;
                let chroma = (max_c - min_c) / 255.0;
                let weight = 0.45 + 1.35 * chroma;
                r_sum += r as f64 * weight;
                g_sum += g as f64 * weight;
                b_sum += b as f64 * weight;
                w_sum += weight;
            }
            x += step_x;
        }
        y += step_y;
    }

    if w_sum <= 1e-6 {
        return Rgb::BLACK;
    }

    Rgb::new(
        (r_sum / w_sum).round().clamp(0.0, 255.0) as u8,
        (g_sum / w_sum).round().clamp(0.0, 255.0) as u8,
        (b_sum / w_sum).round().clamp(0.0, 255.0) as u8,
    )
}

fn is_single_row_layout(lamps: &[LampPos]) -> bool {
    if lamps.is_empty() {
        return false;
    }
    let min_y = lamps.iter().map(|l| l.ny).fold(f32::INFINITY, f32::min);
    let max_y = lamps.iter().map(|l| l.ny).fold(f32::NEG_INFINITY, f32::max);
    (max_y - min_y) < 0.05
}

fn map_region(
    nx: f32,
    ny: f32,
    region: CaptureRegion,
    single_row: bool,
    zone_count: usize,
) -> (f32, f32, f32, f32) {
    // Adapt horizontal & vertical sampling windows so 4-zone (1-row) keyboards sample
    // full vertical screen slices while 24-zone (6x4) keyboards keep exact grid cells.
    let half_w = if single_row && zone_count > 0 {
        (0.55 / zone_count as f32).clamp(0.095, 0.20)
    } else {
        0.095
    };
    let half_h = if single_row { 0.45 } else { 0.14 };

    match region {
        CaptureRegion::Full => (
            (nx - half_w).max(0.0),
            (ny - half_h).max(0.0),
            (nx + half_w).min(1.0),
            (ny + half_h).min(1.0),
        ),
        CaptureRegion::Bottom => {
            if single_row {
                ((nx - half_w).max(0.0), 0.58, (nx + half_w).min(1.0), 1.0)
            } else {
                // Map keyboard Y (0..1) into bottom 42% of screen (0.58..1.0)
                let sy = 0.58 + ny * 0.42;
                (
                    (nx - half_w).max(0.0),
                    (sy - 0.09).max(0.55),
                    (nx + half_w).min(1.0),
                    (sy + 0.09).min(1.0),
                )
            }
        }
        CaptureRegion::Center => {
            if single_row {
                let sx = 0.20 + nx * 0.60;
                let hw = (half_w * 0.65).clamp(0.08, 0.14);
                ((sx - hw).max(0.15), 0.20, (sx + hw).min(0.85), 0.80)
            } else {
                let sx = 0.20 + nx * 0.60;
                let sy = 0.20 + ny * 0.60;
                (
                    (sx - 0.08).max(0.15),
                    (sy - 0.10).max(0.15),
                    (sx + 0.08).min(0.85),
                    (sy + 0.10).min(0.85),
                )
            }
        }
        CaptureRegion::Edges => {
            if single_row {
                if nx < 0.25 {
                    (0.0, 0.10, 0.16, 0.90)
                } else if nx > 0.75 {
                    (0.84, 0.10, 1.0, 0.90)
                } else if nx < 0.5 {
                    (0.18, 0.0, 0.52, 0.16)
                } else {
                    (0.48, 0.84, 0.82, 1.0)
                }
            } else {
                // Push sampling toward outer screen edges (true Ambilight glow)
                let sx = if nx < 0.25 {
                    nx * 0.6
                } else if nx > 0.75 {
                    0.85 + (nx - 0.75) * 0.6
                } else {
                    nx
                };
                let sy: f32 = if ny < 0.5 { 0.08 } else { 0.90 };
                (
                    (sx - 0.08).max(0.0),
                    (sy - 0.08).max(0.0),
                    (sx + 0.08).min(1.0),
                    (sy + 0.08).min(1.0),
                )
            }
        }
    }
}

fn sample_zones(frame: &FrameBuffer<'_>, lamps: &[LampPos], region: CaptureRegion) -> Vec<Rgb> {
    let single_row = is_single_row_layout(lamps);
    let zone_count = lamps.len();
    lamps
        .iter()
        .map(|lamp| {
            let (x0, y0, x1, y1) = map_region(lamp.nx, lamp.ny, region, single_row, zone_count);
            sample_rect(frame, x0, y0, x1, y1)
        })
        .collect()
}

fn sample_strip(frame: &FrameBuffer<'_>, cols: usize, region: CaptureRegion) -> Vec<Rgb> {
    let (y0, y1) = match region {
        CaptureRegion::Bottom => (0.60, 1.0),
        CaptureRegion::Center => (0.25, 0.75),
        _ => (0.05, 0.95),
    };
    (0..cols)
        .map(|c| {
            let x0 = c as f32 / cols as f32;
            let x1 = (c + 1) as f32 / cols as f32;
            sample_rect(frame, x0, y0, x1, y1)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hid::{default_24_zone_layout, default_4_zone_layout};

    #[test]
    fn single_row_detection_distinguishes_4_zone_and_24_zone() {
        let z4 = default_4_zone_layout();
        let z24 = default_24_zone_layout();
        assert!(is_single_row_layout(&z4));
        assert!(!is_single_row_layout(&z24));
    }

    #[test]
    fn full_region_covers_screen_height_for_4_zone() {
        let z4 = default_4_zone_layout();
        let (x0, y0, x1, y1) = map_region(z4[0].nx, z4[0].ny, CaptureRegion::Full, true, z4.len());
        assert!(x0 < x1);
        assert!(y0 <= 0.06 && y1 >= 0.94);
    }

    #[test]
    fn multi_row_24_zone_preserves_original_cell_windows() {
        let z24 = default_24_zone_layout();
        let (x0, y0, x1, y1) =
            map_region(z24[0].nx, z24[0].ny, CaptureRegion::Full, false, z24.len());
        assert!(x0 < x1);
        assert!(y0 < y1);
        assert!((y1 - y0) < 0.35);
    }

    #[test]
    fn sample_rect_clamps_edges_and_handles_empty_frames() {
        let frame = FrameBuffer {
            data: &[3, 2, 1, 0],
            width: 1,
            height: 1,
            stride: 4,
            format: PixelFormat::Bgrx8888,
            y_invert: false,
        };
        assert_eq!(sample_rect(&frame, 0., 0., 1., 1.), Rgb::new(1, 2, 3));
        assert_eq!(sample_rect(&frame, 1., 1., 1., 1.), Rgb::new(1, 2, 3));
        let empty = FrameBuffer {
            data: &[],
            width: 0,
            height: 0,
            ..frame
        };
        assert_eq!(sample_rect(&empty, 1., 1., 1., 1.), Rgb::BLACK);
        let padded = FrameBuffer {
            data: &[0, 0, 0, 0, 0, 0, 0, 0, 9, 8, 7, 0],
            height: 2,
            stride: 8,
            ..frame
        };
        assert_eq!(sample_rect(&padded, 1., 1., 1., 1.), Rgb::new(7, 8, 9));
        assert_eq!(
            sample_rect(
                &FrameBuffer {
                    y_invert: true,
                    ..padded
                },
                1.,
                1.,
                1.,
                1.
            ),
            Rgb::BLACK
        );
    }

    #[test]
    fn decode_packed_pixels() {
        use PixelFormat::*;
        let p = [1, 2, 3, 255];
        assert_eq!(decode_pixel(&p, 0, Bgrx8888), (3, 2, 1));
        assert_eq!(decode_pixel(&p, 0, Rgbx8888), (1, 2, 3));
        assert_eq!(decode_pixel(&p[..3], 0, Bgr888), (3, 2, 1));
        assert_eq!(decode_pixel(&p[..3], 0, Rgb888), (1, 2, 3));
        let ten = ((3u32 << 30) | (1023 << 20) | (513 << 10) | 7).to_le_bytes();
        assert_eq!(decode_pixel(&ten, 0, Xrgb2101010), (255, 128, 1));
        assert_eq!(decode_pixel(&ten, 0, Xbgr2101010), (1, 128, 255));
    }

    #[test]
    fn decode_hdr_pixels() {
        let p = [0, 0x3c, 0, 0x40, 0, 0xbc, 0, 0];
        assert_eq!(decode_pixel(&p, 0, PixelFormat::Rgba16F), (186, 212, 0));
        assert_eq!(f16_to_f32(1), 2.0_f32.powi(-24));
        assert!(f16_to_f32(0x7e00).is_nan());
    }
}
