use crate::color::Rgb;
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::time::{Instant, SystemTime};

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
            last_check: Instant::now() - std::time::Duration::from_secs(10),
        };
        theme.reload(true);
        theme
    }
}

impl MatugenTheme {
    pub fn candidate_paths() -> Vec<PathBuf> {
        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
        vec![
            home.join(".config/ml4w/colors/colors.json"),
            home.join(".cache/wal/colors.json"),
            home.join(".config/hypr/colors.conf"),
        ]
    }

    pub fn poll_reload(&mut self) -> bool {
        if self.last_check.elapsed().as_millis() < 1200 {
            return false;
        }
        self.last_check = Instant::now();
        self.reload(false)
    }

    pub fn reload(&mut self, force: bool) -> bool {
        for path in Self::candidate_paths() {
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            let mtime = meta.modified().ok();
            if !force && self.last_mtime == mtime && self.source_file == path.to_string_lossy() {
                return false;
            }
            if let Ok(content) = fs::read_to_string(&path) {
                let parsed = if path.extension().and_then(|e| e.to_str()) == Some("json") {
                    parse_colors_json(&content)
                } else {
                    parse_hypr_colors(&content)
                };
                if let Some((source, primary, secondary, tertiary, accent, swatches)) = parsed {
                    self.source = source;
                    self.primary = primary;
                    self.secondary = secondary;
                    self.tertiary = tertiary;
                    self.accent = accent;
                    self.swatches = swatches;
                    self.source_file = path.to_string_lossy().to_string();
                    self.last_mtime = mtime;
                    return true;
                }
            }
        }
        false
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

fn parse_colors_json(
    raw: &str,
) -> Option<(Rgb, Rgb, Rgb, Rgb, Rgb, Vec<(String, Rgb)>)> {
    let val: serde_json::Value = serde_json::from_str(raw).ok()?;
    let obj = val.as_object()?;

    // Support both Matugen flat JSON (~/.config/ml4w/colors/colors.json) and pywal nested JSON
    let mut map: HashMap<String, Rgb> = HashMap::new();
    for (k, v) in obj {
        if let Some(s) = v.as_str() {
            if let Some(rgb) = Rgb::from_hex(s) {
                map.insert(k.clone(), rgb);
            }
        } else if let Some(inner) = v.as_object() {
            for (ik, iv) in inner {
                if let Some(s) = iv.as_str() {
                    if let Some(rgb) = Rgb::from_hex(s) {
                        map.insert(ik.clone(), rgb);
                    }
                }
            }
        }
    }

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
        .get("error")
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

fn parse_hypr_colors(
    raw: &str,
) -> Option<(Rgb, Rgb, Rgb, Rgb, Rgb, Vec<(String, Rgb)>)> {
    let mut map: HashMap<String, Rgb> = HashMap::new();
    for line in raw.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix('$') {
            if let Some((key, val)) = rest.split_once('=') {
                let key = key.trim();
                let val = val.trim();
                if let Some(inner) = val
                    .strip_prefix("rgba(")
                    .and_then(|s| s.strip_suffix(')'))
                {
                    if inner.len() >= 6 {
                        if let Some(rgb) = Rgb::from_hex(&inner[..6]) {
                            map.insert(key.to_string(), rgb);
                        }
                    }
                }
            }
        }
    }

    let primary = map.get("primary").copied()?;
    let source = map
        .get("source_color")
        .or_else(|| map.get("primary_container"))
        .copied()
        .unwrap_or(primary);
    let secondary = map.get("secondary").copied().unwrap_or(primary);
    let tertiary = map.get("tertiary").copied().unwrap_or(secondary);
    let accent = map.get("error").copied().unwrap_or(tertiary);

    let swatches = vec![
        ("source".to_string(), source),
        ("primary".to_string(), primary),
        ("secondary".to_string(), secondary),
        ("tertiary".to_string(), tertiary),
        ("accent".to_string(), accent),
    ];

    Some((source, primary, secondary, tertiary, accent, swatches))
}
