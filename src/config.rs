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
            LightMode::Off => "LEDs Off",
            LightMode::Hardware => "Firmware Auto",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            LightMode::Ambient => "󰍹",
            LightMode::Static => "󰏘",
            LightMode::Gradient => "󰚰",
            LightMode::Wave => "󰖌",
            LightMode::Breathing => "󰔟",
            LightMode::Matugen => "󰸉",
            LightMode::Audio => "󰎈",
            LightMode::Off => "󰌐",
            LightMode::Hardware => "󰌌",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            LightMode::Ambient => "Reflects live display colors across keyboard zones",
            LightMode::Static => "Uniform color across the entire keyboard",
            LightMode::Gradient => "Smooth multi-stop color sweep across zones",
            LightMode::Wave => "Flowing spectrum or dual-tone animation",
            LightMode::Breathing => "Gentle pulsing glow using primary/secondary colors",
            LightMode::Matugen => {
                #[cfg(windows)]
                {
                    "Auto-tracks Windows DWM accent / wallpaper palette"
                }
                #[cfg(not(windows))]
                {
                    "Auto-tracks current wallpaper Material You palette"
                }
            }
            LightMode::Audio => "Real-time FFT spectrum synced to system audio",
            LightMode::Off => "Blacks out all keyboard zones",
            LightMode::Hardware => "Hands control back to built-in Fn+Space effects",
        }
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
    }
}
