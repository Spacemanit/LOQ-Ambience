use crate::color::Rgb;
use anyhow::{Context, Result};
use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum LightMode {
    /// Real-time screen-reflect Aura / Ambilight
    Ambient,
    /// Single solid color across all zones
    Static,
    /// Multi-zone smooth gradient (custom or preset)
    Gradient,
    /// Flowing animated rainbow / dual-tone wave
    Wave,
    /// Organic sinusoidal breathing effect
    Breathing,
    /// Auto-synced to wallpaper Material You palette (Linux) or Windows DWM accent color
    Matugen,
    /// Real-time audio-reactive FFT spectrum
    Audio,
    /// Per-LED custom colors, brightness, and effects
    Custom,
    /// All LEDs turned off (host-controlled black)
    Off,
    /// Release control back to Lenovo hardware firmware (Fn+Space autonomous mode)
    Hardware,
}

impl LightMode {
    pub const ALL: &'static [LightMode] = &[
        LightMode::Ambient,
        LightMode::Static,
        LightMode::Gradient,
        LightMode::Wave,
        LightMode::Breathing,
        LightMode::Matugen,
        LightMode::Audio,
        LightMode::Custom,
        LightMode::Off,
        LightMode::Hardware,
    ];

    pub fn label(self) -> &'static str {
        match self {
            LightMode::Ambient => "Screen Aura",
            LightMode::Static => "Static Color",
            LightMode::Gradient => "Zone Gradient",
            LightMode::Wave => "Spectrum Wave",
            LightMode::Breathing => "Breathing",
            LightMode::Matugen => "Matugen Sync",
            LightMode::Audio => "Audio Reactive",
            LightMode::Custom => "Custom LEDs",
            LightMode::Off => "LEDs Off",
            LightMode::Hardware => "Firmware Auto",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            LightMode::Ambient => "◈",
            LightMode::Static => "●",
            LightMode::Gradient => "◐",
            LightMode::Wave => "≈",
            LightMode::Breathing => "◎",
            LightMode::Matugen => "✦",
            LightMode::Audio => "♫",
            LightMode::Custom => "▦",
            LightMode::Off => "○",
            LightMode::Hardware => "⚙",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum LedEffect {
    /// Solid custom color on this LED
    Static,
    /// Sinusoidal pulsing glow on this LED
    Breathing,
    /// Continuous rainbow hue cycle on this LED
    Rainbow,
    /// Turn this individual LED off
    Off,
}

impl LedEffect {
    pub const ALL: &'static [LedEffect] = &[
        LedEffect::Static,
        LedEffect::Breathing,
        LedEffect::Rainbow,
        LedEffect::Off,
    ];

    pub fn label(self) -> &'static str {
        match self {
            LedEffect::Static => "Static",
            LedEffect::Breathing => "Breathing",
            LedEffect::Rainbow => "Rainbow",
            LedEffect::Off => "Off",
        }
    }

    pub fn symbol(self) -> &'static str {
        match self {
            LedEffect::Static => "●",
            LedEffect::Breathing => "◎",
            LedEffect::Rainbow => "≈",
            LedEffect::Off => "○",
        }
    }

    pub fn next(self) -> Self {
        let idx = Self::ALL.iter().position(|&e| e == self).unwrap_or(0);
        Self::ALL[(idx + 1) % Self::ALL.len()]
    }

    pub fn prev(self) -> Self {
        let idx = Self::ALL.iter().position(|&e| e == self).unwrap_or(0);
        Self::ALL[(idx + Self::ALL.len() - 1) % Self::ALL.len()]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomLedConfig {
    pub color: Rgb,
    /// Per-LED brightness multiplier 0.0..=1.0
    pub brightness: f32,
    pub effect: LedEffect,
}

impl Default for CustomLedConfig {
    fn default() -> Self {
        Self {
            color: Rgb::new(0x5f, 0xaf, 0xff),
            brightness: 1.0,
            effect: LedEffect::Static,
        }
    }
}

impl CustomLedConfig {
    pub fn clamp(&mut self) {
        self.brightness = self.brightness.clamp(0.0, 1.0);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum CaptureRegion {
    /// Sample full screen mapped directly onto keyboard coordinates
    Full,
    /// Sample bottom 40% of screen closest to the keyboard (classic Ambilight feel)
    Bottom,
    /// Sample central 60% of screen
    Center,
    /// Sample outer border/edges of screen
    Edges,
}

impl CaptureRegion {
    pub const ALL: &'static [CaptureRegion] = &[
        CaptureRegion::Full,
        CaptureRegion::Bottom,
        CaptureRegion::Center,
        CaptureRegion::Edges,
    ];

    pub fn label(self) -> &'static str {
        match self {
            CaptureRegion::Full => "Full Screen",
            CaptureRegion::Bottom => "Bottom Strip",
            CaptureRegion::Center => "Center Focus",
            CaptureRegion::Edges => "Outer Edges",
        }
    }

    pub fn next(self) -> Self {
        let idx = Self::ALL.iter().position(|&r| r == self).unwrap_or(0);
        Self::ALL[(idx + 1) % Self::ALL.len()]
    }

    pub fn prev(self) -> Self {
        let idx = Self::ALL.iter().position(|&r| r == self).unwrap_or(0);
        Self::ALL[(idx + Self::ALL.len() - 1) % Self::ALL.len()]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum AudioPalette {
    Glacial,
    Rainbow,
    Matugen,
    Cyber,
    Fire,
}

impl AudioPalette {
    pub const ALL: &'static [AudioPalette] = &[
        AudioPalette::Glacial,
        AudioPalette::Rainbow,
        AudioPalette::Matugen,
        AudioPalette::Cyber,
        AudioPalette::Fire,
    ];

    pub fn label(self) -> &'static str {
        match self {
            AudioPalette::Glacial => "Arch Glacial",
            AudioPalette::Rainbow => "Full Rainbow",
            AudioPalette::Matugen => "Matugen Theme",
            AudioPalette::Cyber => "Cyber Neon",
            AudioPalette::Fire => "Solar Fire",
        }
    }

    pub fn next(self) -> Self {
        let idx = Self::ALL.iter().position(|&p| p == self).unwrap_or(0);
        Self::ALL[(idx + 1) % Self::ALL.len()]
    }

    pub fn prev(self) -> Self {
        let idx = Self::ALL.iter().position(|&p| p == self).unwrap_or(0);
        Self::ALL[(idx + Self::ALL.len() - 1) % Self::ALL.len()]
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub mode: LightMode,
    /// Master brightness 0.0..=1.0
    pub brightness: f32,
    /// Saturation/vibrance multiplier for Ambient mode (0.5..=2.5)
    pub saturation: f32,
    /// Temporal smoothing factor 0.0 (instant) ..= 0.95 (very smooth)
    pub smoothing: f32,
    /// LED gamma correction (1.0..=2.8, default 1.8)
    pub gamma: f32,
    /// Animation speed multiplier (0.1..=4.0)
    pub speed: f32,
    /// Target frame rate (10..=60)
    pub fps: u32,
    /// Screen capture region for Ambient mode
    pub region: CaptureRegion,
    /// Primary RGB color (Static, Breathing, Gradient start)
    pub primary_color: Rgb,
    /// Secondary RGB color (Gradient end, dual-tone Wave/Breathing)
    pub secondary_color: Rgb,
    /// Accent / 3rd gradient stop
    pub accent_color: Rgb,
    /// Whether Wave mode uses full rainbow vs primary/secondary/accent
    pub wave_rainbow: bool,
    /// Audio spectrum palette
    pub audio_palette: AudioPalette,
    /// Audio sensitivity multiplier (0.5..=3.0)
    pub audio_gain: f32,
    /// Whether Matugen mode gently breathes
    pub matugen_breathe: bool,
    /// Per-LED custom configurations (used in LightMode::Custom)
    #[serde(default)]
    pub custom_leds: Vec<CustomLedConfig>,
    /// Automatically check GitHub Releases in the background for new versions
    #[serde(default = "default_true")]
    pub auto_check_updates: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            mode: LightMode::Ambient,
            brightness: 0.90,
            saturation: 1.45,
            smoothing: 0.55,
            gamma: 1.45,
            speed: 1.0,
            fps: 30,
            region: CaptureRegion::Full,
            primary_color: Rgb::new(0x5f, 0xaf, 0xff),
            secondary_color: Rgb::new(0x87, 0xd7, 0xff),
            accent_color: Rgb::new(0xd7, 0xaf, 0xff),
            wave_rainbow: true,
            audio_palette: AudioPalette::Glacial,
            audio_gain: 1.25,
            matugen_breathe: true,
            custom_leds: Vec::new(),
            auto_check_updates: true,
        }
    }
}

impl Config {
    pub fn clamp(&mut self) {
        self.brightness = self.brightness.clamp(0.0, 1.0);
        self.saturation = self.saturation.clamp(0.2, 2.5);
        self.smoothing = self.smoothing.clamp(0.0, 0.95);
        self.gamma = self.gamma.clamp(1.0, 2.8);
        self.speed = self.speed.clamp(0.1, 4.0);
        self.fps = self.fps.clamp(10, 60);
        self.audio_gain = self.audio_gain.clamp(0.4, 3.0);
        for led in &mut self.custom_leds {
            led.clamp();
        }
    }

    pub fn custom_led(&self, idx: usize) -> CustomLedConfig {
        self.custom_leds
            .get(idx)
            .copied()
            .unwrap_or(CustomLedConfig {
                color: self.primary_color,
                brightness: 1.0,
                effect: LedEffect::Static,
            })
    }

    pub fn ensure_custom_leds(&mut self, count: usize) {
        if self.custom_leds.len() < count {
            let seed = CustomLedConfig {
                color: self.primary_color,
                brightness: 1.0,
                effect: LedEffect::Static,
            };
            self.custom_leds.resize(count, seed);
        }
    }

    pub fn has_animated_custom_leds(&self, count: usize) -> bool {
        (0..count).any(|i| {
            matches!(
                self.custom_led(i).effect,
                LedEffect::Breathing | LedEffect::Rainbow
            )
        })
    }

    pub fn path() -> PathBuf {
        let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from(".config"));
        base.join("loq-ambience").join("config.toml")
    }

    pub fn load() -> Self {
        let path = Self::path();
        if let Ok(raw) = fs::read_to_string(&path) {
            if let Ok(mut cfg) = toml::from_str::<Config>(&raw) {
                cfg.clamp();
                return cfg;
            }
        }
        Self::default()
    }

    pub fn save(&self) -> Result<()> {
        let path = Self::path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).context("failed to create config directory")?;
        }
        let body = toml::to_string_pretty(self).context("failed to serialize config")?;
        fs::write(&path, body).with_context(|| format!("failed to write {}", path.display()))?;
        Ok(())
    }
}

#[cfg(target_os = "linux")]
pub fn socket_path() -> PathBuf {
    if let Ok(dir) = std::env::var("XDG_RUNTIME_DIR") {
        if !dir.is_empty() {
            return PathBuf::from(dir).join("loq-ambience.sock");
        }
    }
    let uid = unsafe { libc::geteuid() };
    PathBuf::from(format!("/tmp/loq-ambience-{uid}.sock"))
}

#[cfg(target_os = "linux")]
pub fn lock_path() -> PathBuf {
    if let Ok(dir) = std::env::var("XDG_RUNTIME_DIR") {
        if !dir.is_empty() {
            return PathBuf::from(dir).join("loq-ambience.lock");
        }
    }
    let uid = unsafe { libc::geteuid() };
    PathBuf::from(format!("/tmp/loq-ambience-{uid}.lock"))
}

#[cfg(windows)]
pub const WINDOWS_PIPE_NAME: &str = r"\\.\pipe\loq-ambience";

#[cfg(windows)]
pub const WINDOWS_MUTEX_NAME: &str = r"Local\loq-ambience-daemon-lock";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LampPos {
    pub id: u16,
    /// Normalized X position 0.0 (left) .. 1.0 (right)
    pub nx: f32,
    /// Normalized Y position 0.0 (top) .. 1.0 (bottom)
    pub ny: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogEntry {
    pub ts: String,
    pub level: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub release_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonSnapshot {
    #[serde(default = "default_true")]
    pub running: bool,
    pub pid: u32,
    pub uptime_secs: u64,
    pub config: Config,
    pub hid_connected: bool,
    pub hid_device_name: String,
    #[serde(default)]
    pub hid_protocol: String,
    pub hid_path: String,
    pub hid_error: Option<String>,
    pub lamp_count: usize,
    pub lamps: Vec<LampPos>,
    pub zone_colors: Vec<Rgb>,
    pub actual_fps: f32,
    pub capture_ok: bool,
    pub capture_status: String,
    pub screen_strip: Vec<Rgb>,
    pub audio_bars: Vec<f32>,
    pub audio_peaks: Vec<f32>,
    pub audio_active: bool,
    pub matugen_colors: Vec<(String, Rgb)>,
    #[serde(default)]
    pub matugen_source: String,
    #[serde(default)]
    pub update_available: Option<UpdateInfo>,
    pub logs: Vec<LogEntry>,
}

fn default_true() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_clamp_enforces_bounds() {
        let mut cfg = Config {
            brightness: 5.0,
            saturation: -1.0,
            smoothing: 2.0,
            gamma: 0.2,
            speed: 99.0,
            fps: 240,
            audio_gain: 0.0,
            ..Config::default()
        };
        cfg.clamp();
        assert_eq!(cfg.brightness, 1.0);
        assert_eq!(cfg.saturation, 0.2);
        assert_eq!(cfg.smoothing, 0.95);
        assert_eq!(cfg.gamma, 1.0);
        assert_eq!(cfg.speed, 4.0);
        assert_eq!(cfg.fps, 60);
        assert_eq!(cfg.audio_gain, 0.4);
    }

    #[test]
    fn config_toml_round_trip() {
        let orig = Config::default();
        let raw = toml::to_string_pretty(&orig).unwrap();
        let parsed: Config = toml::from_str(&raw).unwrap();
        assert_eq!(parsed.mode, orig.mode);
        assert_eq!(parsed.primary_color, orig.primary_color);
        assert_eq!(parsed.fps, orig.fps);
    }

    #[test]
    fn enum_cycles_wrap_cleanly() {
        let mut r = CaptureRegion::Full;
        for _ in 0..CaptureRegion::ALL.len() {
            r = r.next();
        }
        assert_eq!(r, CaptureRegion::Full);
        assert_eq!(r.prev().next(), CaptureRegion::Full);

        let mut p = AudioPalette::Glacial;
        for _ in 0..AudioPalette::ALL.len() {
            p = p.next();
        }
        assert_eq!(p, AudioPalette::Glacial);
        assert_eq!(p.prev().next(), AudioPalette::Glacial);

        let mut e = LedEffect::Static;
        for _ in 0..LedEffect::ALL.len() {
            e = e.next();
        }
        assert_eq!(e, LedEffect::Static);
        assert_eq!(e.prev().next(), LedEffect::Static);
    }

    #[test]
    fn custom_leds_round_trip_and_clamp() {
        let mut cfg = Config {
            mode: LightMode::Custom,
            ..Config::default()
        };
        cfg.ensure_custom_leds(4);
        cfg.custom_leds[0] = CustomLedConfig {
            color: Rgb::new(255, 0, 128),
            brightness: 2.5,
            effect: LedEffect::Breathing,
        };
        cfg.custom_leds[1].effect = LedEffect::Off;
        cfg.clamp();

        assert_eq!(cfg.custom_leds[0].brightness, 1.0);
        assert!(cfg.has_animated_custom_leds(4));

        let raw = toml::to_string_pretty(&cfg).unwrap();
        let parsed: Config = toml::from_str(&raw).unwrap();
        assert_eq!(parsed.mode, LightMode::Custom);
        assert_eq!(parsed.custom_leds.len(), 4);
        assert_eq!(parsed.custom_leds[0].color, Rgb::new(255, 0, 128));
        assert_eq!(parsed.custom_leds[0].effect, LedEffect::Breathing);
        assert_eq!(parsed.custom_leds[1].effect, LedEffect::Off);
    }
}
