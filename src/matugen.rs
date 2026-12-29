use crate::color::Rgb;
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::time::{Instant, SystemTime};

type Palette = (Rgb, Rgb, Rgb, Rgb, Rgb, Vec<(String, Rgb)>);

#[cfg(windows)]
type DwmSignature = (Option<u32>, Option<[u8; 32]>);

#[derive(Debug, Clone)]
pub struct MatugenTheme {
    pub source: Rgb,
    pub primary: Rgb,
    pub secondary: Rgb,
    pub tertiary: Rgb,
    pub accent: Rgb,
    pub swatches: Vec<(String, Rgb)>,
    pub source_file: String,
    last_mtime: Option<SystemTime>,
    last_check: Instant,
    #[cfg(windows)]
    last_dwm: Option<DwmSignature>,
}

impl Default for MatugenTheme {
    fn default() -> Self {
        let mut theme = Self {
            source: Rgb::new(0x3f, 0x67, 0xd1),
            primary: Rgb::new(0xb4, 0xc5, 0xff),
            secondary: Rgb::new(0xc1, 0xc5, 0xdd),
            tertiary: Rgb::new(0xe2, 0xbb, 0xdb),
            accent: Rgb::new(0x87, 0xd7, 0xff),
            swatches: Vec::new(),
            source_file: String::new(),
            last_mtime: None,
            #[cfg(windows)]
            last_dwm: None,
            last_check: Instant::now() - std::time::Duration::from_secs(10),
        };
        theme.reload(true);
        theme
    }
}

impl MatugenTheme {
    pub fn candidate_paths() -> Vec<PathBuf> {
        let mut paths = Vec::new();
        if let Ok(path) = std::env::var("LOQ_AMBIENCE_COLORS_FILE") {
            if !path.trim().is_empty() {
                paths.push(PathBuf::from(path));
            }
        }
        #[cfg(unix)]
        if let Some(home) = dirs::home_dir() {
            paths.extend(
                [
                    ".config/ml4w/colors/colors.json",
                    ".config/matugen/colors.json",
                    ".cache/wal/colors.json",
                    ".cache/wallust/colors.json",
                    ".config/hypr/colors.conf",
                ]
                .map(|path| home.join(path)),
            );
        }
        #[cfg(windows)]
        if let Some(config) = dirs::config_dir() {
            paths.push(config.join("loq-ambience/colors.json"));
        }
        paths
    }

    pub fn poll_reload(&mut self) -> bool {
        if self.last_check.elapsed().as_millis() < 1200 {
            return false;
        }
        self.last_check = Instant::now();
        self.reload(false)
    }

    pub fn reload(&mut self, force: bool) -> bool {
        let paths = Self::candidate_paths();
        for path in &paths {
            let Ok(meta) = fs::metadata(path) else {
                continue;
            };
            let mtime = meta.modified().ok();
            if !force && self.last_mtime == mtime && self.source_file == path.to_string_lossy() {
                return false;
            }
            if let Ok(content) = fs::read_to_string(path) {
                let parsed = if content.trim_start().starts_with('{') {
                    parse_colors_json(&content)
                } else {
                    parse_hypr_colors(&content)
                };
                if let Some(palette) = parsed {
                    self.apply(palette);
                    self.source_file = path.to_string_lossy().to_string();
                    self.last_mtime = mtime;
                    return true;
                }
            }
        }
        #[cfg(windows)]
        if !paths.iter().any(|path| path.is_file()) {
            let signature = read_dwm();
            if !force
                && self.source_file == "Windows DWM Accent"
                && self.last_dwm == Some(signature)
            {
                return false;
            }
            if let Some(palette) = build_windows_dwm_palette(
                signature.0,
                signature.1.as_ref().map(|bytes| bytes.as_slice()),
            ) {
                self.apply(palette);
                self.source_file = "Windows DWM Accent".into();
                self.last_dwm = Some(signature);
                self.last_mtime = None;
                return true;
            }
        }
        false
    }

    fn apply(&mut self, palette: Palette) {
        (
            self.source,
            self.primary,
            self.secondary,
            self.tertiary,
            self.accent,
            self.swatches,
        ) = palette;
    }

    /// Returns a rich 3-stop gradient tuned for RGB LEDs (boosted slightly so pastel Material You colors pop!).
    pub fn gradient_stops(&self) -> [Rgb; 3] {
        [
            self.source.boost_saturation(1.25),
            self.primary.boost_saturation(1.35),
            self.tertiary.boost_saturation(1.35),
        ]
    }
}

fn hex(text: &str) -> Option<Rgb> {
    if !text.is_ascii() {
        return None;
    }
    Rgb::from_hex(text)
}

fn parse_colors_json(raw: &str) -> Option<Palette> {
    use serde_json::Value;
    fn color(value: &Value) -> Option<Rgb> {
        if let Some(text) = value.as_str() {
            return hex(text);
        }
        let variants = value.as_object()?;
        ["dark", "default", "light"]
            .iter()
            .filter_map(|key| variants.get(*key))
            .chain(variants.values())
            .find_map(|v| v.as_str().and_then(hex))
    }

    let val: Value = serde_json::from_str(raw).ok()?;
    let obj = val.as_object()?;
    let mut map = HashMap::new();
    for (key, value) in obj {
        if let Some(rgb) = value.as_str().and_then(hex) {
            map.insert(key.clone(), rgb);
        }
        if let Some(inner) = value.as_object() {
            for (name, variant) in inner {
                if let Some(rgb) = color(variant) {
                    map.insert(name.clone(), rgb);
                }
            }
        }
    }
    palette_from_map(&map)
}

fn palette_from_map(map: &HashMap<String, Rgb>) -> Option<Palette> {
    if map.is_empty() {
        return None;
    }

    let primary = map
        .get("primary")
        .or_else(|| map.get("color4"))
        .copied()
        .unwrap_or(Rgb::new(0x87, 0xaf, 0xff));
    let source = map
        .get("source_color")
        .or_else(|| map.get("primary_container"))
        .or_else(|| map.get("color1"))
        .copied()
        .unwrap_or(primary);
    let secondary = map
        .get("secondary")
        .or_else(|| map.get("color6"))
        .copied()
        .unwrap_or(primary);
    let tertiary = map
        .get("tertiary")
        .or_else(|| map.get("color5"))
        .copied()
        .unwrap_or(secondary);
    let accent = map
        .get("accent")
        .or_else(|| map.get("error"))
        .or_else(|| map.get("tertiary_fixed"))
        .or_else(|| map.get("color2"))
        .copied()
        .unwrap_or(tertiary);

    let swatches = vec![
        ("source".to_string(), source),
        ("primary".to_string(), primary),
        ("secondary".to_string(), secondary),
        ("tertiary".to_string(), tertiary),
        ("accent".to_string(), accent),
    ];

    Some((source, primary, secondary, tertiary, accent, swatches))
}

fn parse_hypr_colors(raw: &str) -> Option<Palette> {
    let mut map = HashMap::new();
    for line in raw.lines() {
        let Some((key, val)) = line
            .trim()
            .strip_prefix('$')
            .and_then(|s| s.split_once('='))
        else {
            continue;
        };
        let val = val.trim();
        let rgb = val
            .strip_prefix("rgba(")
            .or_else(|| val.strip_prefix("rgb("))
            .and_then(|s| s.strip_suffix(')'))
            .and_then(|s| s.get(..6))
            .and_then(hex);
        if let Some(rgb) = rgb {
            map.insert(key.trim().to_string(), rgb);
        }
    }
    map.get("primary")?;
    palette_from_map(&map)
}

#[cfg(windows)]
fn read_dwm() -> DwmSignature {
    use windows::core::{w, PCWSTR};
    use windows::Win32::System::Registry::{
        RegGetValueW, HKEY_CURRENT_USER, REG_ROUTINE_FLAGS, RRF_RT_REG_BINARY, RRF_RT_REG_DWORD,
    };

    fn read<const N: usize>(
        key: PCWSTR,
        name: PCWSTR,
        flags: REG_ROUTINE_FLAGS,
    ) -> Option<[u8; N]> {
        let mut bytes = [0; N];
        let mut size = N as u32;
        // SAFETY: All names are static wide strings and size bounds the writable buffer.
        let result = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key,
                name,
                flags,
                None,
                Some(bytes.as_mut_ptr().cast()),
                Some(&mut size),
            )
        };
        (result.is_ok() && size == N as u32).then_some(bytes)
    }

    let dwm = w!("Software\\Microsoft\\Windows\\DWM");
    let accent = read(dwm, w!("AccentColor"), RRF_RT_REG_DWORD)
        .map(u32::from_le_bytes)
        .or_else(|| {
            let [b, g, r, a] = read(dwm, w!("ColorizationColor"), RRF_RT_REG_DWORD)?;
            Some(u32::from_le_bytes([r, g, b, a]))
        });
    let palette = read(
        w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Accent"),
        w!("AccentPalette"),
        RRF_RT_REG_BINARY,
    );
    (accent, palette)
}

#[cfg(any(windows, test))]
fn build_windows_dwm_palette(
    accent_abgr: Option<u32>,
    palette_bytes: Option<&[u8]>,
) -> Option<Palette> {
    let shade = |index: usize| {
        let bytes = palette_bytes.filter(|p| p.len() == 32)?;
        let i = index * 4;
        Some(Rgb::new(bytes[i], bytes[i + 1], bytes[i + 2]))
    };
    let source = accent_abgr
        .map(|value| {
            let [r, g, b, _] = value.to_le_bytes();
            Rgb::new(r, g, b)
        })
        .or_else(|| shade(3))?;
    let (h, s, v) = source.to_hsv();
    let light = shade(1).unwrap_or_else(|| Rgb::from_hsv(h, s * 0.55, 1.0));
    let vivid = shade(3).unwrap_or_else(|| Rgb::from_hsv(h, s.max(0.75), 1.0));
    let deep = shade(5).unwrap_or_else(|| Rgb::from_hsv(h - 25.0, s.max(0.8), v.max(0.65) * 0.8));
    let shift = Rgb::from_hsv(h + 45.0, s.max(0.65), 1.0);
    let swatches = vec![
        ("accent".into(), source),
        ("light".into(), light),
        ("vivid".into(), vivid),
        ("deep".into(), deep),
        ("shift".into(), shift),
    ];
    Some((source, light, vivid, deep, shift, swatches))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_json() {
        let (source, primary, secondary, ..) =
            parse_colors_json(r##"{"primary":"#b4c5ff","secondary":"#c1c5dd"}"##).unwrap();
        assert_eq!(source, primary);
        assert_eq!(primary, Rgb::new(180, 197, 255));
        assert_eq!(secondary, Rgb::new(193, 197, 221));
    }

    #[test]
    fn pywal_colors() {
        let (source, primary, secondary, tertiary, accent, _) = parse_colors_json(r##"{"colors":{"color1":"#010101","color4":"#040404","color6":"#060606","color5":"#050505","color2":"#020202"}}"##).unwrap();
        assert_eq!(
            [source, primary, secondary, tertiary, accent],
            [1, 4, 6, 5, 2].map(|n| Rgb::new(n, n, n))
        );
    }

    #[test]
    fn matugen_prefers_dark_then_default_then_light_then_other() {
        let (_, primary, secondary, tertiary, accent, _) = parse_colors_json(
            r##"{"colors":{
            "primary":{"dark":"#010101","default":"#ffffff","light":"#eeeeee"},
            "secondary":{"dark":"bad","default":"#020202","light":"#ffffff"},
            "tertiary":{"light":"#030303","custom":"#ffffff"},
            "error":{"custom":"#040404"}
        }}"##,
        )
        .unwrap();
        assert_eq!(
            [primary, secondary, tertiary, accent],
            [1, 2, 3, 4].map(|n| Rgb::new(n, n, n))
        );
    }

    #[test]
    fn hyprland_colors() {
        let (source, primary, ..) =
            parse_hypr_colors("$primary = rgba(b4c5ffff)\n$source_color = rgb(123456)").unwrap();
        assert_eq!(source, Rgb::new(18, 52, 86));
        assert_eq!(primary, Rgb::new(180, 197, 255));
    }

    #[test]
    fn dwm_uses_rgb_palette_entries() {
        let bytes: [u8; 32] = std::array::from_fn(|i| i as u8);
        let (source, light, vivid, deep, _, swatches) =
            build_windows_dwm_palette(Some(0xff332211), Some(&bytes)).unwrap();
        assert_eq!(source, Rgb::new(17, 34, 51));
        assert_eq!(light, Rgb::new(4, 5, 6));
        assert_eq!(vivid, Rgb::new(12, 13, 14));
        assert_eq!(deep, Rgb::new(20, 21, 22));
        assert_eq!(swatches.len(), 5);
        assert_eq!(
            build_windows_dwm_palette(None, Some(&bytes)).unwrap().0,
            vivid
        );
    }

    #[test]
    fn dwm_accent_alone_generates_shades() {
        let (source, light, _, deep, shift, _) =
            build_windows_dwm_palette(Some(0xffcc6600), None).unwrap();
        assert_eq!(source, Rgb::new(0, 102, 204));
        assert_ne!(light, deep);
        assert_ne!(source, shift);
        assert!(build_windows_dwm_palette(None, Some(&[0; 4])).is_none());
    }
}
