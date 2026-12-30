use crate::color::{Rgb, PRESETS, SWATCHES};
use crate::config::{Config, CustomLedConfig, DaemonSnapshot, LedEffect, LightMode};
use crate::daemon::ensure_daemon_running;
use crate::ipc::{send_request, IpcRequest, IpcResponse};
use anyhow::Result;
use crossterm::{
    cursor,
    event::{
        self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEventKind, KeyModifiers,
        MouseButton, MouseEvent, MouseEventKind,
    },
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{
    backend::CrosstermBackend,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Paragraph},
    Frame, Terminal,
};
use std::io;
use std::time::{Duration, Instant};

// OLED Pitch-Black Palette
const BG_OLED: Color = Color::Rgb(0, 0, 0);
const C_BORDER: Color = Color::Rgb(62, 66, 78);
const C_BORDER_ACTIVE: Color = Color::Rgb(135, 175, 255);
const C_DIM: Color = Color::Rgb(105, 110, 125);
const C_MUTED: Color = Color::Rgb(150, 156, 172);
const C_TEXT: Color = Color::Rgb(218, 222, 232);
const C_WHITE: Color = Color::Rgb(255, 255, 255);
const C_PRIMARY: Color = Color::Rgb(135, 175, 255);
const C_CYAN: Color = Color::Rgb(135, 215, 255);
const C_LILAC: Color = Color::Rgb(215, 175, 255);
const C_PINK: Color = Color::Rgb(255, 175, 215);
const C_MINT: Color = Color::Rgb(135, 215, 175);
const C_AMBER: Color = Color::Rgb(255, 215, 95);
const C_CORAL: Color = Color::Rgb(255, 135, 135);
const C_RED: Color = Color::Rgb(255, 95, 109);
const C_GREEN: Color = Color::Rgb(95, 235, 145);
const C_BLUE: Color = Color::Rgb(95, 175, 255);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ViewMode {
    Main,
    CustomEditor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PanelFocus {
    Modes,
    Controls,
    Presets,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CustomFocus {
    LedGrid,
    Options,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ControlItem {
    OpenCustomEditor,
    Brightness,
    Saturation,
    Smoothing,
    Gamma,
    Speed,
    Fps,
    Region,
    PrimaryColor,
    SecondaryColor,
    AccentColor,
    AudioPalette,
    AudioGain,
    WaveStyle,
    MatugenBreathe,
}

const CUSTOM_OPTION_COUNT: usize = 7;

fn is_palette_mode(mode: LightMode) -> bool {
    matches!(
        mode,
        LightMode::Static | LightMode::Gradient | LightMode::Wave | LightMode::Breathing
    )
}

fn controls_for_mode(cfg: &Config) -> Vec<ControlItem> {
    use ControlItem::*;
    match cfg.mode {
        LightMode::Ambient => vec![Brightness, Saturation, Smoothing, Gamma, Fps, Region],
        LightMode::Static => vec![Brightness, Gamma, PrimaryColor],
        LightMode::Gradient => vec![
            Brightness,
            Smoothing,
            Gamma,
            PrimaryColor,
            SecondaryColor,
            AccentColor,
        ],
        LightMode::Wave => {
            if cfg.wave_rainbow {
                vec![Brightness, Gamma, Speed, Fps, WaveStyle]
            } else {
                vec![
                    Brightness,
                    Gamma,
                    Speed,
                    Fps,
                    WaveStyle,
                    PrimaryColor,
                    SecondaryColor,
                    AccentColor,
                ]
            }
        }
        LightMode::Breathing => vec![
            Brightness,
            Gamma,
            Speed,
            Fps,
            PrimaryColor,
            SecondaryColor,
        ],
        LightMode::Matugen => {
            if cfg.matugen_breathe {
                vec![Brightness, Smoothing, Gamma, MatugenBreathe, Speed]
            } else {
                vec![Brightness, Smoothing, Gamma, MatugenBreathe]
            }
        }
        LightMode::Audio => vec![Brightness, Smoothing, Gamma, AudioPalette, AudioGain, Fps],
        LightMode::Custom => vec![OpenCustomEditor, Brightness, Gamma, Speed, Fps],
        LightMode::Off | LightMode::Hardware => Vec::new(),
    }
}

fn grid_dimensions(zone_count: usize) -> (usize, usize) {
    if zone_count == 4 {
        (4, 1)
    } else if zone_count == 24 {
        (6, 4)
    } else {
        let cols = if zone_count <= 4 {
            zone_count.max(1)
        } else if zone_count <= 12 {
            6
        } else {
            (zone_count as f32).sqrt().ceil() as usize
        };
        let rows = zone_count.div_ceil(cols).clamp(1, 6);
        (cols, rows)
    }
}

#[derive(Default)]
struct LayoutHits {
    modes_area: Rect,
    controls_area: Rect,
    presets_area: Rect,
    mode_rects: Vec<(LightMode, Rect)>,
    preset_rects: Vec<(usize, Rect)>,
    control_rects: Vec<(usize, Rect, Option<Rect>)>,
    main_led_rects: Vec<(usize, Rect)>,
    open_custom_btn: Option<Rect>,
    header_update_btn: Option<Rect>,

    custom_top_area: Rect,
    custom_bot_area: Rect,
    custom_reset_led_btn: Option<Rect>,
    custom_reset_all_btn: Option<Rect>,
    custom_back_btn: Option<Rect>,
    custom_led_rects: Vec<(usize, Rect)>,
    custom_opt_rects: Vec<(usize, Rect, Option<Rect>)>,
    custom_swatch_rects: Vec<(Rgb, Rect)>,
}

impl LayoutHits {
    fn clear(&mut self) {
        self.modes_area = Rect::default();
        self.controls_area = Rect::default();
        self.presets_area = Rect::default();
        self.mode_rects.clear();
        self.preset_rects.clear();
        self.control_rects.clear();
        self.main_led_rects.clear();
        self.open_custom_btn = None;
        self.header_update_btn = None;

        self.custom_top_area = Rect::default();
        self.custom_bot_area = Rect::default();
        self.custom_reset_led_btn = None;
        self.custom_reset_all_btn = None;
        self.custom_back_btn = None;
        self.custom_led_rects.clear();
        self.custom_opt_rects.clear();
        self.custom_swatch_rects.clear();
    }
}

fn rect_contains(r: Rect, x: u16, y: u16) -> bool {
    r.width > 0 && r.height > 0 && x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height
}

struct AppState {
    view: ViewMode,
    focus: PanelFocus,
    mode_cursor: usize,
    preset_cursor: usize,
    control_cursor: usize,

    custom_focus: CustomFocus,
    selected_led: usize,
    custom_opt_cursor: usize,
    hex_input: Option<String>,

    show_logs: bool,
    snapshot: Option<DaemonSnapshot>,
    config: Config,
    last_non_off_mode: LightMode,
    last_local_edit: Option<Instant>,
    status_toast: Option<(String, Color, Instant)>,
    started: Instant,
    should_quit: bool,
    stop_daemon_on_quit: bool,
    launch_update_on_exit: bool,
}

impl AppState {
    fn new() -> Self {
        let cfg = Config::load();
        let mode_idx = LightMode::ALL
            .iter()
            .position(|&m| m == cfg.mode)
            .unwrap_or(0);
        let last_non_off = if matches!(cfg.mode, LightMode::Off | LightMode::Hardware) {
            LightMode::Ambient
        } else {
            cfg.mode
        };
        Self {
            view: ViewMode::Main,
            focus: PanelFocus::Modes,
            mode_cursor: mode_idx,
            preset_cursor: 0,
            control_cursor: 0,
            custom_focus: CustomFocus::LedGrid,
            selected_led: 0,
            custom_opt_cursor: 0,
            hex_input: None,
            show_logs: false,
            snapshot: None,
            config: cfg,
            last_non_off_mode: last_non_off,
            last_local_edit: None,
            status_toast: None,
            started: Instant::now(),
            should_quit: false,
            stop_daemon_on_quit: false,
            launch_update_on_exit: false,
        }
    }

    fn zone_count(&self) -> usize {
        let fallback = if !self.config.custom_leds.is_empty() {
            self.config.custom_leds.len()
        } else {
            24
        };
        self.snapshot
            .as_ref()
            .map(|s| s.lamp_count)
            .filter(|&n| n > 0)
            .unwrap_or(fallback)
    }

    fn toast(&mut self, msg: impl Into<String>, color: Color) {
        self.status_toast = Some((msg.into(), color, Instant::now()));
    }

    fn clamp_cursors(&mut self) {
        let count = self.zone_count();
        if count > 0 && self.selected_led >= count {
            self.selected_led = count - 1;
        }
        let controls = controls_for_mode(&self.config);
        if controls.is_empty() {
            self.control_cursor = 0;
            if self.focus == PanelFocus::Controls {
                self.focus = PanelFocus::Modes;
            }
        } else if self.control_cursor >= controls.len() {
            self.control_cursor = controls.len() - 1;
        }
        if !is_palette_mode(self.config.mode) && self.focus == PanelFocus::Presets {
            self.focus = PanelFocus::Modes;
        }
    }

    fn focus_panels(&self) -> Vec<PanelFocus> {
        let mut panels = vec![PanelFocus::Modes];
        if !controls_for_mode(&self.config).is_empty() {
            panels.push(PanelFocus::Controls);
        }
        if is_palette_mode(self.config.mode) {
            panels.push(PanelFocus::Presets);
        }
        panels
    }

    fn cycle_focus(&mut self, forward: bool) {
        let panels = self.focus_panels();
        let idx = panels.iter().position(|&p| p == self.focus).unwrap_or(0);
        let next = if forward {
            (idx + 1) % panels.len()
        } else {
            (idx + panels.len() - 1) % panels.len()
        };
        self.focus = panels[next];
    }

    fn poll_daemon(&mut self) {
        if let Ok(IpcResponse::State { snapshot }) = send_request(&IpcRequest::GetState) {
            let sync_config = self.snapshot.is_none()
                || self
                    .last_local_edit
                    .is_none_or(|t| t.elapsed() >= Duration::from_millis(450));

            if sync_config && self.hex_input.is_none() {
                let initial = self.snapshot.is_none();
                self.config = snapshot.config.clone();
                if initial || self.focus != PanelFocus::Modes {
                    if let Some(idx) = LightMode::ALL.iter().position(|&m| m == self.config.mode) {
                        self.mode_cursor = idx;
                    }
                }
                if !matches!(self.config.mode, LightMode::Off | LightMode::Hardware) {
                    self.last_non_off_mode = self.config.mode;
                }
            }
            self.snapshot = Some(*snapshot);
            self.clamp_cursors();
        }
    }

    fn push_config(&mut self, save: bool) {
        self.config.clamp();
        self.last_local_edit = Some(Instant::now());
        if !matches!(self.config.mode, LightMode::Off | LightMode::Hardware) {
            self.last_non_off_mode = self.config.mode;
        }
        match send_request(&IpcRequest::SetConfig {
            config: self.config.clone(),
            save,
        }) {
            Ok(IpcResponse::Ok { .. }) => {
                if save {
                    self.toast(
                        format!("Saved config to {}", Config::path().display()),
                        C_MINT,
                    );
                }
            }
            Ok(IpcResponse::Error { message }) => {
                self.toast(format!("Daemon error: {message}"), C_CORAL);
            }
            Err(e) => {
                self.toast(format!("IPC disconnected: {e}"), C_CORAL);
            }
            _ => {}
        }
    }

    fn open_custom_editor(&mut self, initial_led: Option<usize>) {
        let count = self.zone_count();
        self.config.ensure_custom_leds(count);
        if self.config.mode != LightMode::Custom {
            self.config.mode = LightMode::Custom;
            if let Some(idx) = LightMode::ALL.iter().position(|&m| m == LightMode::Custom) {
                self.mode_cursor = idx;
            }
            self.push_config(false);
        }
        if let Some(led) = initial_led {
            self.selected_led = led.min(count.saturating_sub(1));
        }
        self.hex_input = None;
        self.custom_focus = CustomFocus::LedGrid;
        self.view = ViewMode::CustomEditor;
        self.show_logs = false;
        self.clamp_cursors();
    }

    fn select_mode(&mut self, mode: LightMode) {
        if mode == LightMode::Custom {
            self.open_custom_editor(None);
            self.toast("Custom LED Studio — select any LED to customize", C_CYAN);
            return;
        }
        self.config.mode = mode;
        if let Some(idx) = LightMode::ALL.iter().position(|&m| m == mode) {
            self.mode_cursor = idx;
        }
        self.clamp_cursors();
        self.push_config(false);
        self.toast(format!("Mode -> {}", mode.label()), C_CYAN);
    }

    fn apply_preset(&mut self, idx: usize) {
        if let Some(p) = PRESETS.get(idx) {
            self.config.primary_color = p.primary;
            self.config.secondary_color = p.secondary;
            self.config.accent_color = p.accent;
            if !is_palette_mode(self.config.mode) {
                self.config.mode = LightMode::Gradient;
                if let Some(mi) = LightMode::ALL.iter().position(|&m| m == LightMode::Gradient) {
                    self.mode_cursor = mi;
                }
            }
            self.clamp_cursors();
            self.push_config(false);
            self.toast(format!("Applied preset: {}", p.name), C_LILAC);
        }
    }

    fn adjust_control(&mut self, delta: i32) {
        let controls = controls_for_mode(&self.config);
        let Some(&item) = controls.get(self.control_cursor) else {
            return;
        };
        if item == ControlItem::OpenCustomEditor {
            self.open_custom_editor(None);
            return;
        }
        let dir = delta.signum() as f32;
        match item {
            ControlItem::Brightness => {
                self.config.brightness = (self.config.brightness + dir * 0.05).clamp(0.0, 1.0);
            }
            ControlItem::Saturation => {
                self.config.saturation = (self.config.saturation + dir * 0.10).clamp(0.2, 2.5);
            }
            ControlItem::Smoothing => {
                self.config.smoothing = (self.config.smoothing + dir * 0.05).clamp(0.0, 0.95);
            }
            ControlItem::Gamma => {
                self.config.gamma = (self.config.gamma + dir * 0.10).clamp(1.0, 2.8);
            }
            ControlItem::Speed => {
                self.config.speed = (self.config.speed + dir * 0.15).clamp(0.1, 4.0);
            }
            ControlItem::Fps => {
                self.config.fps = (self.config.fps as i32 + delta * 5).clamp(10, 60) as u32;
            }
            ControlItem::Region => {
                self.config.region = if delta > 0 {
                    self.config.region.next()
                } else {
                    self.config.region.prev()
                };
            }
            ControlItem::PrimaryColor => {
                self.config.primary_color = cycle_swatch(self.config.primary_color, delta);
            }
            ControlItem::SecondaryColor => {
                self.config.secondary_color = cycle_swatch(self.config.secondary_color, delta);
            }
            ControlItem::AccentColor => {
                self.config.accent_color = cycle_swatch(self.config.accent_color, delta);
            }
            ControlItem::AudioPalette => {
                self.config.audio_palette = if delta > 0 {
                    self.config.audio_palette.next()
                } else {
                    self.config.audio_palette.prev()
                };
            }
            ControlItem::AudioGain => {
                self.config.audio_gain = (self.config.audio_gain + dir * 0.15).clamp(0.4, 3.0);
            }
            ControlItem::WaveStyle => {
                self.config.wave_rainbow = !self.config.wave_rainbow;
            }
            ControlItem::MatugenBreathe => {
                self.config.matugen_breathe = !self.config.matugen_breathe;
            }
            ControlItem::OpenCustomEditor => {}
        }
        self.clamp_cursors();
        self.push_config(false);
    }

    fn set_control_fraction(&mut self, idx: usize, frac: f32) {
        let frac = frac.clamp(0.0, 1.0);
        let controls = controls_for_mode(&self.config);
        let Some(&item) = controls.get(idx) else {
            return;
        };
        match item {
            ControlItem::Brightness => {
                self.config.brightness = (frac * 20.0).round() / 20.0;
            }
            ControlItem::Saturation => {
                self.config.saturation = 0.2 + frac * 2.3;
            }
            ControlItem::Smoothing => {
                self.config.smoothing = frac * 0.95;
            }
            ControlItem::Gamma => {
                self.config.gamma = 1.0 + frac * 1.8;
            }
            ControlItem::Speed => {
                self.config.speed = 0.1 + frac * 3.9;
            }
            ControlItem::Fps => {
                let raw = (10.0 + frac * 50.0).round() as u32;
                self.config.fps = ((raw + 2) / 5 * 5).clamp(10, 60);
            }
            ControlItem::AudioGain => {
                self.config.audio_gain = 0.4 + frac * 2.6;
            }
            _ => return,
        }
        self.push_config(false);
    }

    fn selected_led_cfg(&self) -> CustomLedConfig {
        self.config.custom_led(self.selected_led)
    }

    fn mutate_selected_led(&mut self, f: impl FnOnce(&mut CustomLedConfig)) {
        let count = self.zone_count();
        self.config.ensure_custom_leds(count);
        if let Some(led) = self.config.custom_leds.get_mut(self.selected_led) {
            f(led);
            led.clamp();
        }
        self.push_config(false);
    }

    fn reset_selected_led_white(&mut self) {
        self.hex_input = None;
        self.mutate_selected_led(|led| {
            *led = CustomLedConfig {
                color: Rgb::new(0xff, 0xff, 0xff),
                brightness: 1.0,
                effect: LedEffect::Static,
            };
        });
        self.toast(
            format!("LED {:02} reset to Static White (#FFFFFF)", self.selected_led + 1),
            C_WHITE,
        );
    }

    fn reset_all_leds_white(&mut self) {
        self.hex_input = None;
        let count = self.zone_count();
        self.config.ensure_custom_leds(count);
        let white = CustomLedConfig {
            color: Rgb::new(0xff, 0xff, 0xff),
            brightness: 1.0,
            effect: LedEffect::Static,
        };
        self.config.custom_leds.fill(white);
        self.push_config(false);
        self.toast("All custom LEDs reset to Static White (#FFFFFF)", C_WHITE);
    }

    fn adjust_custom_option(&mut self, delta: i32, fine: bool) {
        let rgb_step = if fine { 1 } else { 8 } * delta.signum();
        let br_step = if fine { 0.01 } else { 0.05 } * delta.signum() as f32;
        match self.custom_opt_cursor {
            0 => self.mutate_selected_led(|led| {
                led.effect = if delta > 0 {
                    led.effect.next()
                } else {
                    led.effect.prev()
                };
            }),
            1 => self.mutate_selected_led(|led| {
                led.color = cycle_swatch(led.color, delta);
                if led.effect == LedEffect::Off {
                    led.effect = LedEffect::Static;
                }
            }),
            2 => self.mutate_selected_led(|led| {
                led.color.r = (led.color.r as i32 + rgb_step).clamp(0, 255) as u8;
                if led.effect == LedEffect::Off {
                    led.effect = LedEffect::Static;
                }
            }),
            3 => self.mutate_selected_led(|led| {
                led.color.g = (led.color.g as i32 + rgb_step).clamp(0, 255) as u8;
                if led.effect == LedEffect::Off {
                    led.effect = LedEffect::Static;
                }
            }),
            4 => self.mutate_selected_led(|led| {
                led.color.b = (led.color.b as i32 + rgb_step).clamp(0, 255) as u8;
                if led.effect == LedEffect::Off {
                    led.effect = LedEffect::Static;
                }
            }),
            5 => {
                // Enter hex edit mode
                self.start_hex_edit();
            }
            6 => self.mutate_selected_led(|led| {
                led.brightness = (led.brightness + br_step).clamp(0.0, 1.0);
            }),
            _ => {}
        }
    }

    fn set_custom_option_fraction(&mut self, opt_idx: usize, frac: f32) {
        let frac = frac.clamp(0.0, 1.0);
        match opt_idx {
            2 => self.mutate_selected_led(|led| {
                led.color.r = (frac * 255.0).round() as u8;
                if led.effect == LedEffect::Off {
                    led.effect = LedEffect::Static;
                }
            }),
            3 => self.mutate_selected_led(|led| {
                led.color.g = (frac * 255.0).round() as u8;
                if led.effect == LedEffect::Off {
                    led.effect = LedEffect::Static;
                }
            }),
            4 => self.mutate_selected_led(|led| {
                led.color.b = (frac * 255.0).round() as u8;
                if led.effect == LedEffect::Off {
                    led.effect = LedEffect::Static;
                }
            }),
            6 => self.mutate_selected_led(|led| {
                led.brightness = (frac * 20.0).round() / 20.0;
            }),
            _ => {}
        }
    }

    fn start_hex_edit(&mut self) {
        let cur = self.selected_led_cfg().color;
        self.hex_input = Some(
            cur.to_hex()
                .trim_start_matches('#')
                .to_ascii_uppercase(),
        );
        self.custom_focus = CustomFocus::Options;
        self.custom_opt_cursor = 5;
    }

    fn handle_hex_key(&mut self, code: KeyCode) {
        match code {
            KeyCode::Esc => {
                self.hex_input = None;
                self.toast("Hex edit cancelled", C_DIM);
            }
            KeyCode::Backspace => {
                if let Some(buf) = &mut self.hex_input {
                    buf.pop();
                }
            }
            KeyCode::Enter => {
                let raw = self.hex_input.clone().unwrap_or_default();
                if let Some(rgb) = Rgb::from_hex(&raw) {
                    self.hex_input = None;
                    self.mutate_selected_led(|led| {
                        led.color = rgb;
                        if led.effect == LedEffect::Off {
                            led.effect = LedEffect::Static;
                        }
                    });
                    self.toast(
                        format!(
                            "LED {:02} color -> {}",
                            self.selected_led + 1,
                            rgb.to_hex().to_uppercase()
                        ),
                        C_MINT,
                    );
                } else {
                    self.toast("Enter 6 hex digits (e.g. 5FAFFF)", C_AMBER);
                }
            }
            KeyCode::Char(ch) if ch.is_ascii_hexdigit() => {
                if let Some(buf) = &mut self.hex_input {
                    if buf.len() >= 6 {
                        buf.clear();
                    }
                    buf.push(ch.to_ascii_uppercase());
                }
            }
            _ => {}
        }
    }

    fn move_led_grid(&mut self, dx: i32, dy: i32) {
        let count = self.zone_count();
        if count == 0 {
            return;
        }
        let (cols, rows) = grid_dimensions(count);
        let cur_r = (self.selected_led / cols) as i32;
        let cur_c = (self.selected_led % cols) as i32;
        let nr = (cur_r + dy).rem_euclid(rows as i32) as usize;
        let nc = (cur_c + dx).rem_euclid(cols as i32) as usize;
        let idx = nr * cols + nc;
        self.selected_led = if idx < count { idx } else { count - 1 };
    }

    fn step_selected_led(&mut self, delta: i32) {
        let count = self.zone_count();
        if count == 0 {
            return;
        }
        self.selected_led = (self.selected_led as i32 + delta).rem_euclid(count as i32) as usize;
    }

    fn handle_key(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        if modifiers.contains(KeyModifiers::CONTROL) && code == KeyCode::Char('c') {
            self.should_quit = true;
            return;
        }

        if self.view == ViewMode::CustomEditor {
            self.handle_custom_key(code, modifiers);
            return;
        }

        if self.show_logs && matches!(code, KeyCode::Esc | KeyCode::Char('L') | KeyCode::Char('l'))
        {
            self.show_logs = false;
            return;
        }

        match code {
            KeyCode::Char('q') | KeyCode::Esc => self.should_quit = true,
            KeyCode::Char('Q') => {
                self.stop_daemon_on_quit = true;
                self.should_quit = true;
            }
            KeyCode::Char('L') => {
                self.show_logs = !self.show_logs;
            }
            KeyCode::Char('e') => {
                self.open_custom_editor(None);
            }
            KeyCode::Char('u') => {
                self.launch_update_on_exit = true;
                self.should_quit = true;
            }
            KeyCode::Tab => self.cycle_focus(true),
            KeyCode::BackTab => self.cycle_focus(false),
            KeyCode::Char('1') => self.select_mode(LightMode::Ambient),
            KeyCode::Char('2') => self.select_mode(LightMode::Static),
            KeyCode::Char('3') => self.select_mode(LightMode::Gradient),
            KeyCode::Char('4') => self.select_mode(LightMode::Wave),
            KeyCode::Char('5') => self.select_mode(LightMode::Breathing),
            KeyCode::Char('6') => self.select_mode(LightMode::Matugen),
            KeyCode::Char('7') => self.select_mode(LightMode::Audio),
            KeyCode::Char('8') => self.select_mode(LightMode::Custom),
            KeyCode::Char('9') => self.select_mode(LightMode::Off),
            KeyCode::Char('0') => self.select_mode(LightMode::Hardware),
            KeyCode::Char(' ') => {
                if self.config.mode == LightMode::Off {
                    let restore = self.last_non_off_mode;
                    if restore == LightMode::Custom {
                        self.config.mode = LightMode::Custom;
                        self.push_config(false);
                        self.toast("Mode -> Custom LEDs", C_CYAN);
                    } else {
                        self.select_mode(restore);
                    }
                } else {
                    self.select_mode(LightMode::Off);
                }
            }
            KeyCode::Char('s') => self.push_config(true),
            KeyCode::Char('r') => {
                let _ = send_request(&IpcRequest::ReconnectHid);
                self.toast("Reconnecting HID keyboard...", C_AMBER);
            }
            KeyCode::Char('m') => {
                let _ = send_request(&IpcRequest::ReloadMatugen);
                self.toast("Reloaded wallpaper / accent palette", C_LILAC);
            }
            KeyCode::Up | KeyCode::Char('k') => match self.focus {
                PanelFocus::Modes => {
                    let n = LightMode::ALL.len();
                    self.mode_cursor = (self.mode_cursor + n - 1) % n;
                }
                PanelFocus::Presets => {
                    self.preset_cursor = (self.preset_cursor + PRESETS.len() - 1) % PRESETS.len();
                }
                PanelFocus::Controls => {
                    let n = controls_for_mode(&self.config).len();
                    if n > 0 {
                        self.control_cursor = (self.control_cursor + n - 1) % n;
                    }
                }
            },
            KeyCode::Down | KeyCode::Char('j') => match self.focus {
                PanelFocus::Modes => {
                    self.mode_cursor = (self.mode_cursor + 1) % LightMode::ALL.len();
                }
                PanelFocus::Presets => {
                    self.preset_cursor = (self.preset_cursor + 1) % PRESETS.len();
                }
                PanelFocus::Controls => {
                    let n = controls_for_mode(&self.config).len();
                    if n > 0 {
                        self.control_cursor = (self.control_cursor + 1) % n;
                    }
                }
            },
            KeyCode::Left | KeyCode::Char('h') => match self.focus {
                PanelFocus::Controls => self.adjust_control(-1),
                PanelFocus::Modes => {
                    let half = LightMode::ALL.len().div_ceil(2);
                    if self.mode_cursor >= half {
                        self.mode_cursor -= half;
                    } else {
                        self.cycle_focus(false);
                    }
                }
                PanelFocus::Presets => self.cycle_focus(false),
            },
            KeyCode::Right | KeyCode::Char('l') => match self.focus {
                PanelFocus::Controls => self.adjust_control(1),
                PanelFocus::Modes => {
                    let half = LightMode::ALL.len().div_ceil(2);
                    if self.mode_cursor + half < LightMode::ALL.len() {
                        self.mode_cursor += half;
                    } else {
                        self.cycle_focus(true);
                    }
                }
                PanelFocus::Presets => self.cycle_focus(true),
            },
            KeyCode::Enter => match self.focus {
                PanelFocus::Modes => {
                    let m = LightMode::ALL[self.mode_cursor];
                    self.select_mode(m);
                }
                PanelFocus::Presets => {
                    self.apply_preset(self.preset_cursor);
                }
                PanelFocus::Controls => {
                    self.adjust_control(1);
                }
            },
            _ => {}
        }
    }

    fn handle_custom_key(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        if self.hex_input.is_some() {
            self.handle_hex_key(code);
            return;
        }

        let fine = modifiers.contains(KeyModifiers::SHIFT);

        match code {
            KeyCode::Esc | KeyCode::Backspace => {
                self.view = ViewMode::Main;
                self.toast("Returned to main view (Custom LEDs active)", C_CYAN);
            }
            KeyCode::Char('q') => self.should_quit = true,
            KeyCode::Char('Q') => {
                self.stop_daemon_on_quit = true;
                self.should_quit = true;
            }
            KeyCode::Char('s') => self.push_config(true),
            KeyCode::Char('r') => self.reset_selected_led_white(),
            KeyCode::Char('R') => self.reset_all_leds_white(),
            KeyCode::Char('#') => self.start_hex_edit(),
            KeyCode::Char('[') => self.step_selected_led(-1),
            KeyCode::Char(']') => self.step_selected_led(1),
            KeyCode::Tab | KeyCode::BackTab => {
                self.custom_focus = match self.custom_focus {
                    CustomFocus::LedGrid => CustomFocus::Options,
                    CustomFocus::Options => CustomFocus::LedGrid,
                };
            }
            KeyCode::Up | KeyCode::Char('k') => match self.custom_focus {
                CustomFocus::LedGrid => self.move_led_grid(0, -1),
                CustomFocus::Options => {
                    self.custom_opt_cursor =
                        (self.custom_opt_cursor + CUSTOM_OPTION_COUNT - 1) % CUSTOM_OPTION_COUNT;
                }
            },
            KeyCode::Down | KeyCode::Char('j') => match self.custom_focus {
                CustomFocus::LedGrid => self.move_led_grid(0, 1),
                CustomFocus::Options => {
                    self.custom_opt_cursor = (self.custom_opt_cursor + 1) % CUSTOM_OPTION_COUNT;
                }
            },
            KeyCode::Left | KeyCode::Char('h') => match self.custom_focus {
                CustomFocus::LedGrid => self.move_led_grid(-1, 0),
                CustomFocus::Options => self.adjust_custom_option(-1, fine),
            },
            KeyCode::Right | KeyCode::Char('l') => match self.custom_focus {
                CustomFocus::LedGrid => self.move_led_grid(1, 0),
                CustomFocus::Options => self.adjust_custom_option(1, fine),
            },
            KeyCode::Enter => match self.custom_focus {
                CustomFocus::LedGrid => {
                    self.custom_focus = CustomFocus::Options;
                }
                CustomFocus::Options => {
                    if self.custom_opt_cursor == 5 {
                        self.start_hex_edit();
                    } else {
                        self.adjust_custom_option(1, false);
                    }
                }
            },
            _ => {}
        }
    }

    fn handle_mouse(&mut self, mouse: MouseEvent, hits: &LayoutHits) {
        let (x, y) = (mouse.column, mouse.row);
        match mouse.kind {
            MouseEventKind::ScrollUp => match self.view {
                ViewMode::Main => match self.focus {
                    PanelFocus::Controls => self.adjust_control(1),
                    _ => self.handle_key(KeyCode::Up, KeyModifiers::NONE),
                },
                ViewMode::CustomEditor => match self.custom_focus {
                    CustomFocus::Options => self.adjust_custom_option(1, false),
                    CustomFocus::LedGrid => self.step_selected_led(-1),
                },
            },
            MouseEventKind::ScrollDown => match self.view {
                ViewMode::Main => match self.focus {
                    PanelFocus::Controls => self.adjust_control(-1),
                    _ => self.handle_key(KeyCode::Down, KeyModifiers::NONE),
                },
                ViewMode::CustomEditor => match self.custom_focus {
                    CustomFocus::Options => self.adjust_custom_option(-1, false),
                    CustomFocus::LedGrid => self.step_selected_led(1),
                },
            },
            MouseEventKind::Down(MouseButton::Left) | MouseEventKind::Drag(MouseButton::Left) => {
                let is_drag = matches!(mouse.kind, MouseEventKind::Drag(_));
                if self.view == ViewMode::CustomEditor {
                    self.handle_custom_click(x, y, is_drag, hits);
                } else {
                    self.handle_main_click(x, y, is_drag, hits);
                }
            }
            _ => {}
        }
    }

    fn handle_main_click(&mut self, x: u16, y: u16, is_drag: bool, hits: &LayoutHits) {
        if self.show_logs {
            if !is_drag {
                self.show_logs = false;
            }
            return;
        }

        // Control rows (support drag on slider tracks!)
        for &(idx, row_rect, slider_rect) in &hits.control_rects {
            if rect_contains(row_rect, x, y) {
                self.focus = PanelFocus::Controls;
                self.control_cursor = idx;
                if let Some(track) = slider_rect {
                    if x >= track.x && x < track.x + track.width && track.width > 1 {
                        let frac = (x - track.x) as f32 / (track.width - 1) as f32;
                        self.set_control_fraction(idx, frac);
                        return;
                    }
                }
                if !is_drag {
                    let mid = row_rect.x + row_rect.width / 2;
                    let delta = if x < mid { -1 } else { 1 };
                    let controls = controls_for_mode(&self.config);
                    if controls.get(idx) == Some(&ControlItem::OpenCustomEditor) {
                        self.open_custom_editor(None);
                    } else if slider_rect.is_none() {
                        self.adjust_control(delta);
                    }
                }
                return;
            }
        }

        if is_drag {
            return;
        }

        // Header Update button
        if let Some(btn) = hits.header_update_btn {
            if rect_contains(btn, x, y) {
                self.launch_update_on_exit = true;
                self.should_quit = true;
                return;
            }
        }

        // Open Custom LED Studio button
        if let Some(btn) = hits.open_custom_btn {
            if rect_contains(btn, x, y) {
                self.open_custom_editor(None);
                return;
            }
        }

        // Clicking an LED in the main keyboard preview jumps directly into Custom Studio for that LED
        for &(led_idx, rect) in &hits.main_led_rects {
            if rect_contains(rect, x, y) {
                self.open_custom_editor(Some(led_idx));
                return;
            }
        }

        // Mode items
        for &(mode, rect) in &hits.mode_rects {
            if rect_contains(rect, x, y) {
                self.focus = PanelFocus::Modes;
                self.select_mode(mode);
                return;
            }
        }

        // Preset items
        for &(idx, rect) in &hits.preset_rects {
            if rect_contains(rect, x, y) {
                self.focus = PanelFocus::Presets;
                self.preset_cursor = idx;
                self.apply_preset(idx);
                return;
            }
        }

        // Panel focus fallback
        if rect_contains(hits.modes_area, x, y) {
            self.focus = PanelFocus::Modes;
        } else if rect_contains(hits.controls_area, x, y)
            && !controls_for_mode(&self.config).is_empty()
        {
            self.focus = PanelFocus::Controls;
        } else if rect_contains(hits.presets_area, x, y) && is_palette_mode(self.config.mode) {
            self.focus = PanelFocus::Presets;
        }
    }

    fn handle_custom_click(&mut self, x: u16, y: u16, is_drag: bool, hits: &LayoutHits) {
        // Option rows (support dragging sliders!)
        for &(opt_idx, row_rect, slider_rect) in &hits.custom_opt_rects {
            if rect_contains(row_rect, x, y) {
                if opt_idx != 5 {
                    self.hex_input = None;
                }
                self.custom_focus = CustomFocus::Options;
                self.custom_opt_cursor = opt_idx;
                if let Some(track) = slider_rect {
                    if x >= track.x && x < track.x + track.width && track.width > 1 {
                        let frac = (x - track.x) as f32 / (track.width - 1) as f32;
                        self.set_custom_option_fraction(opt_idx, frac);
                        return;
                    }
                }
                if !is_drag {
                    if opt_idx == 5 {
                        self.start_hex_edit();
                    } else if slider_rect.is_none() {
                        let mid = row_rect.x + row_rect.width / 2;
                        let delta = if x < mid { -1 } else { 1 };
                        self.adjust_custom_option(delta, false);
                    }
                }
                return;
            }
        }

        if is_drag {
            return;
        }

        // Reset All White button in top studio bar
        if let Some(btn) = hits.custom_reset_all_btn {
            if rect_contains(btn, x, y) {
                self.reset_all_leds_white();
                return;
            }
        }

        // Reset Selected LED button in top studio bar
        if let Some(btn) = hits.custom_reset_led_btn {
            if rect_contains(btn, x, y) {
                self.reset_selected_led_white();
                return;
            }
        }

        // Back button in top studio bar
        if let Some(btn) = hits.custom_back_btn {
            if rect_contains(btn, x, y) {
                self.hex_input = None;
                self.view = ViewMode::Main;
                return;
            }
        }

        // Quick-pick swatches on right side of bottom options pane
        for &(rgb, rect) in &hits.custom_swatch_rects {
            if rect_contains(rect, x, y) {
                self.hex_input = None;
                self.custom_focus = CustomFocus::Options;
                self.mutate_selected_led(|led| {
                    led.color = rgb;
                    if led.effect == LedEffect::Off {
                        led.effect = LedEffect::Static;
                    }
                });
                return;
            }
        }

        // LED tiles in top pane
        for &(led_idx, rect) in &hits.custom_led_rects {
            if rect_contains(rect, x, y) {
                self.hex_input = None;
                self.selected_led = led_idx;
                self.custom_focus = CustomFocus::LedGrid;
                return;
            }
        }

        if rect_contains(hits.custom_top_area, x, y) {
            self.hex_input = None;
            self.custom_focus = CustomFocus::LedGrid;
        } else if rect_contains(hits.custom_bot_area, x, y) {
            self.custom_focus = CustomFocus::Options;
        }
    }
}

fn cycle_swatch(current: Rgb, delta: i32) -> Rgb {
    let idx = SWATCHES
        .iter()
        .position(|(_, c)| *c == current)
        .unwrap_or(0);
    let n = SWATCHES.len() as i32;
    let next = (idx as i32 + delta).rem_euclid(n) as usize;
    SWATCHES[next].1
}

fn swatch_label(rgb: Rgb) -> &'static str {
    SWATCHES
        .iter()
        .find(|(_, c)| *c == rgb)
        .map(|(name, _)| *name)
        .unwrap_or("Custom")
}

fn restore_terminal() {
    let _ = disable_raw_mode();
    let mut stdout = io::stdout();
    let _ = execute!(
        stdout,
        LeaveAlternateScreen,
        DisableMouseCapture,
        cursor::Show
    );
}

struct TerminalGuard;

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        restore_terminal();
    }
}

pub fn run_tui() -> Result<()> {
    let daemon_err = ensure_daemon_running().err().map(|e| e.to_string());

    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();
        prev_hook(info);
    }));

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
    let _guard = TerminalGuard;

    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    terminal.clear()?;

    let mut app = AppState::new();
    if let Some(err) = daemon_err {
        app.toast(format!("Daemon failed to start: {err}"), C_CORAL);
    }
    app.poll_daemon();

    let mut hits = LayoutHits::default();
    let mut last_poll = Instant::now() - Duration::from_secs(1);

    let res = loop {
        if last_poll.elapsed() >= Duration::from_millis(55) {
            app.poll_daemon();
            last_poll = Instant::now();
        }

        hits.clear();
        if let Err(e) = terminal.draw(|f| draw_ui(f, &app, &mut hits)) {
            break Err(e.into());
        }

        if event::poll(Duration::from_millis(25))? {
            match event::read()? {
                Event::Key(k) if k.kind == KeyEventKind::Press => {
                    app.handle_key(k.code, k.modifiers);
                }
                Event::Mouse(m) => {
                    app.handle_mouse(m, &hits);
                }
                _ => {}
            }
        }

        if app.should_quit {
            break Ok(());
        }
    };

    drop(_guard);

    if app.launch_update_on_exit {
        return crate::updater::run_update(false, false);
    }

    if app.stop_daemon_on_quit {
        let _ = send_request(&IpcRequest::Stop);
    }

    res
}

fn draw_ui(f: &mut Frame, app: &AppState, hits: &mut LayoutHits) {
    let area = f.area();

    f.render_widget(Clear, area);
    f.render_widget(Block::default().style(Style::default().bg(BG_OLED)), area);

    if area.width < 68 || area.height < 20 {
        let msg = Paragraph::new("Terminal too small (min 68x20)")
            .style(Style::default().fg(C_WHITE).bg(BG_OLED))
            .alignment(Alignment::Center);
        f.render_widget(msg, area);
        return;
    }

    match app.view {
        ViewMode::Main => {
            draw_main_view(f, area, app, hits);
            if app.show_logs {
                draw_logs_overlay(f, area, app);
            }
        }
        ViewMode::CustomEditor => draw_custom_editor(f, area, app, hits),
    }
}

fn draw_main_view(f: &mut Frame, area: Rect, app: &AppState, hits: &mut LayoutHits) {
    let outer = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(14),
            Constraint::Length(1),
        ])
        .split(area);

    draw_header(f, outer[0], app, hits);

    let body = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(54), Constraint::Percentage(46)])
        .split(outer[1]);

    // Left column: Live Keyboard Preview (top) + Modes (bottom)
    let kb_height = if body[0].height >= 21 { 11 } else { 10 };
    let left_col = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(kb_height), Constraint::Min(7)])
        .split(body[0]);

    draw_keyboard_preview(f, left_col[0], app, hits);
    draw_modes_card(f, left_col[1], app, hits);

    // Right column: Context-aware Controls + optional contextual bottom card
    draw_right_column(f, body[1], app, hits);

    // Single-line bottom footer bar (toast or keybinds)
    draw_footer_bar(f, outer[2], app);
}

fn card_block<'a>(
    title: impl Into<String>,
    badge: impl Into<String>,
    title_color: Color,
    badge_color: Color,
    focused: bool,
) -> Block<'a> {
    let border_col = if focused { C_BORDER_ACTIVE } else { C_BORDER };
    let mut block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(border_col).bg(BG_OLED))
        .style(Style::default().bg(BG_OLED))
        .title(
            Line::from(vec![
                Span::styled(" ", Style::default().bg(BG_OLED)),
                Span::styled(
                    title.into(),
                    Style::default()
                        .fg(title_color)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(" ", Style::default().bg(BG_OLED)),
            ])
            .alignment(Alignment::Left),
        );
    let badge_str = badge.into();
    if !badge_str.is_empty() {
        block = block.title(
            Line::from(vec![
                Span::styled(" ", Style::default().bg(BG_OLED)),
                Span::styled(badge_str, Style::default().fg(badge_color)),
                Span::styled(" ", Style::default().bg(BG_OLED)),
            ])
            .alignment(Alignment::Right),
        );
    }
    block
}

fn draw_header(f: &mut Frame, area: Rect, app: &AppState, hits: &mut LayoutHits) {
    let pulse = (app.started.elapsed().as_millis() / 500) % 2 == 0;
    let dot = if pulse { "●" } else { "○" };

    let (badge, badge_col, hw_line, update_ver) = if let Some(snap) = &app.snapshot {
        let badge = format!("{dot} {:4.1} FPS", snap.actual_fps);
        let badge_col = if snap.hid_connected { C_MINT } else { C_AMBER };
        let hw = if snap.hid_connected {
            Line::from(vec![
                Span::styled(" ◆ ", Style::default().fg(C_MINT)),
                Span::styled(
                    format!("{} · {} Zones", snap.hid_device_name, snap.lamp_count),
                    Style::default().fg(C_TEXT).add_modifier(Modifier::BOLD),
                ),
            ])
        } else {
            #[cfg(windows)]
            let hint = "Virtual Preview — disable Dynamic Lighting or close Vantage/Toolkit";
            #[cfg(not(windows))]
            let hint = "Virtual Preview — run `loq-ambience install-udev --apply` for hardware";
            Line::from(vec![
                Span::styled(" ▲ ", Style::default().fg(C_AMBER)),
                Span::styled(hint, Style::default().fg(C_AMBER)),
            ])
        };
        let upd = snap
            .update_available
            .as_ref()
            .map(|u| u.latest_version.clone());
        (badge, badge_col, hw, upd)
    } else {
        (
            "◌ OFFLINE".to_string(),
            C_CORAL,
            Line::from(Span::styled(
                " ● Connecting to background daemon...",
                Style::default().fg(C_CORAL),
            )),
            None,
        )
    };

    let block = card_block("◆ LOQ AMBIENCE", badge, C_CYAN, badge_col, false);
    let inner = block.inner(area);
    f.render_widget(block, area);
    f.render_widget(Paragraph::new(hw_line).style(Style::default().bg(BG_OLED)), inner);

    if let Some(ver) = update_ver {
        let txt = format!(" ↑ v{ver} [u] Update ");
        let w = txt.chars().count() as u16;
        if inner.width > w + 10 {
            let btn = Rect::new(inner.x + inner.width - w, inner.y, w, 1);
            hits.header_update_btn = Some(btn);
            f.render_widget(
                Paragraph::new(Span::styled(
                    txt,
                    Style::default()
                        .fg(Color::Rgb(12, 16, 22))
                        .bg(C_MINT)
                        .add_modifier(Modifier::BOLD),
                )),
                btn,
            );
        }
    }
}

fn draw_keyboard_preview(f: &mut Frame, area: Rect, app: &AppState, hits: &mut LayoutHits) {
    let zone_count = app.zone_count();
    let zones: &[Rgb] = app
        .snapshot
        .as_ref()
        .map(|s| s.zone_colors.as_slice())
        .unwrap_or(&[]);

    let badge = format!(
        "{} {} · Click LED to customize",
        app.config.mode.icon(),
        app.config.mode.label()
    );
    let block = card_block("KEYBOARD", badge, C_PRIMARY, C_MUTED, false);
    let inner = block.inner(area);
    f.render_widget(block, area);

    if app.config.mode == LightMode::Hardware {
        let msg = Paragraph::new(vec![
            Line::raw(""),
            Line::from(Span::styled(
                "⚙ FIRMWARE AUTONOMOUS MODE",
                Style::default().fg(C_CYAN).add_modifier(Modifier::BOLD),
            )),
            Line::raw(""),
            Line::from(Span::styled(
                "Built-in Lenovo Fn+Space lighting is active.",
                Style::default().fg(C_MUTED),
            )),
        ])
        .alignment(Alignment::Center)
        .style(Style::default().bg(BG_OLED));
        f.render_widget(msg, inner);
        return;
    }

    render_led_grid(f, inner, zones, zone_count, None, None, &mut hits.main_led_rects);
}

fn render_led_grid(
    f: &mut Frame,
    inner: Rect,
    zones: &[Rgb],
    zone_count: usize,
    selected_led: Option<usize>,
    custom_leds: Option<&Config>,
    hit_rects: &mut Vec<(usize, Rect)>,
) {
    if inner.width < 12 || inner.height < 2 || zone_count == 0 {
        return;
    }

    let (cols, rows) = grid_dimensions(zone_count);
    let avail_w = inner.width as usize;
    let avail_h = inner.height as usize;

    if zone_count == 4 {
        let gap = 1usize;
        let cell_w = ((avail_w.saturating_sub(gap * 3 + 2)) / 4).clamp(6, 22);
        let total_w = 4 * cell_w + 3 * gap;
        let pad_x = avail_w.saturating_sub(total_w) / 2;

        let tile_h = if avail_h >= 6 { 5 } else { avail_h.min(4) };
        let pad_y = avail_h.saturating_sub(tile_h) / 2;

        let zone_sub = ["ESC·Q·A·Z", "T·G·SPACE", "O·P·ENTER", "NUMPAD"];

        for (c, &sub_label) in zone_sub.iter().enumerate() {
            let x = inner.x + (pad_x + c * (cell_w + gap)) as u16;
            let y = inner.y + pad_y as u16;
            let rect = Rect::new(x, y, cell_w as u16, tile_h as u16);
            hit_rects.push((c, rect));

            let is_sel = selected_led == Some(c);
            let rgb = zones.get(c).copied().unwrap_or(Rgb::BLACK);
            let bg = Color::Rgb(rgb.r, rgb.g, rgb.b);
            let fg = contrast_fg(rgb);
            let eff_sym = custom_leds
                .map(|cfg| format!(" {}", cfg.custom_led(c).effect.symbol()))
                .unwrap_or_default();

            let mut tile_lines = Vec::new();
            let title = if is_sel {
                format!("▸ Z{}{eff_sym} ◂", c + 1)
            } else {
                format!("Z{}{eff_sym}", c + 1)
            };
            tile_lines.push(Line::from(Span::styled(
                center_fit(&title, cell_w),
                Style::default().fg(fg).bg(bg).add_modifier(Modifier::BOLD),
            )));
            if tile_h >= 3 {
                tile_lines.push(Line::from(Span::styled(
                    center_fit(sub_label, cell_w),
                    Style::default().fg(fg).bg(bg),
                )));
            }
            if tile_h >= 4 {
                let hex = rgb.to_hex().to_uppercase();
                tile_lines.push(Line::from(Span::styled(
                    center_fit(&hex, cell_w),
                    Style::default().fg(fg).bg(bg),
                )));
            }
            let bevel_col = if is_sel {
                C_WHITE
            } else {
                Color::Rgb(
                    (rgb.r as f32 * 0.65) as u8,
                    (rgb.g as f32 * 0.65) as u8,
                    (rgb.b as f32 * 0.65) as u8,
                )
            };
            let bevel_char = if is_sel { "━" } else { "▀" };
            tile_lines.push(Line::from(Span::styled(
                bevel_char.repeat(cell_w),
                Style::default().fg(bevel_col).bg(BG_OLED),
            )));
            f.render_widget(Paragraph::new(tile_lines).style(Style::default().bg(BG_OLED)), rect);
        }
        return;
    }

    // Multi-row grid (24-zone 6x4 or generic N-zone)
    let gap = 1usize;
    let cell_w = ((avail_w.saturating_sub(gap * cols.saturating_sub(1) + 2)) / cols).clamp(5, 16);
    let total_w = cols * cell_w + cols.saturating_sub(1) * gap;
    let pad_x = avail_w.saturating_sub(total_w) / 2;

    let row_h = if selected_led.is_some() && avail_h >= rows * 3 {
        3
    } else if avail_h >= rows * 2 {
        2
    } else {
        1
    };
    let total_h = rows * row_h;
    let pad_y = avail_h.saturating_sub(total_h) / 2;

    for r in 0..rows {
        for c in 0..cols {
            let idx = r * cols + c;
            if idx >= zone_count {
                break;
            }
            let x = inner.x + (pad_x + c * (cell_w + gap)) as u16;
            let y = inner.y + (pad_y + r * row_h) as u16;
            let rect = Rect::new(x, y, cell_w as u16, row_h as u16);
            hit_rects.push((idx, rect));

            let is_sel = selected_led == Some(idx);
            let rgb = zones.get(idx).copied().unwrap_or(Rgb::BLACK);
            let bg = Color::Rgb(rgb.r, rgb.g, rgb.b);
            let fg = contrast_fg(rgb);
            let eff_sym = custom_leds
                .map(|cfg| cfg.custom_led(idx).effect.symbol())
                .unwrap_or("");

            let label = if is_sel {
                if cell_w >= 8 && !eff_sym.is_empty() {
                    format!("▸{:02} {eff_sym}◂", idx + 1)
                } else {
                    format!("▸{:02}◂", idx + 1)
                }
            } else if cell_w >= 7 && !eff_sym.is_empty() {
                format!("{:02} {eff_sym}", idx + 1)
            } else {
                format!("{:02}", idx + 1)
            };

            let mut lines = Vec::with_capacity(row_h);
            lines.push(Line::from(Span::styled(
                center_fit(&label, cell_w),
                Style::default().fg(fg).bg(bg).add_modifier(Modifier::BOLD),
            )));
            if row_h == 3 {
                let sub = if let Some(cfg) = custom_leds {
                    let l = cfg.custom_led(idx);
                    if l.effect == LedEffect::Off {
                        "OFF".to_string()
                    } else if cell_w >= 8 {
                        l.color.to_hex().to_uppercase()
                    } else {
                        format!("{:.0}%", l.brightness * 100.0)
                    }
                } else {
                    rgb.to_hex().to_uppercase()
                };
                lines.push(Line::from(Span::styled(
                    center_fit(&sub, cell_w),
                    Style::default().fg(fg).bg(bg),
                )));
            }
            if row_h >= 2 {
                let bar_col = if is_sel {
                    C_WHITE
                } else {
                    Color::Rgb(
                        (rgb.r as f32 * 0.65) as u8,
                        (rgb.g as f32 * 0.65) as u8,
                        (rgb.b as f32 * 0.65) as u8,
                    )
                };
                let glyph = if is_sel { "━" } else { "▀" };
                lines.push(Line::from(Span::styled(
                    glyph.repeat(cell_w),
                    Style::default().fg(bar_col).bg(BG_OLED),
                )));
            }
            f.render_widget(Paragraph::new(lines).style(Style::default().bg(BG_OLED)), rect);
        }
    }
}

fn draw_modes_card(f: &mut Frame, area: Rect, app: &AppState, hits: &mut LayoutHits) {
    hits.modes_area = area;
    let focused = app.focus == PanelFocus::Modes;
    let block = card_block(
        "MODES",
        if focused { "ENTER / 1-9,0" } else { "1-9,0" },
        C_PRIMARY,
        if focused { C_CYAN } else { C_DIM },
        focused,
    );
    let inner = block.inner(area);
    f.render_widget(block, area);

    let two_cols = inner.width >= 38;
    let half = LightMode::ALL.len().div_ceil(2);

    if two_cols {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(inner);
        let compact = cols[0].width < 22;

        for (idx, &mode) in LightMode::ALL.iter().enumerate() {
            let col_idx = if idx < half { 0 } else { 1 };
            let row_idx = if idx < half { idx } else { idx - half };
            if row_idx >= cols[col_idx].height as usize {
                continue;
            }
            let r = Rect::new(
                cols[col_idx].x,
                cols[col_idx].y + row_idx as u16,
                cols[col_idx].width,
                1,
            );
            hits.mode_rects.push((mode, r));
            let line = mode_line(
                idx,
                mode,
                app.config.mode == mode,
                focused && app.mode_cursor == idx,
                compact,
            );
            f.render_widget(Paragraph::new(line).style(Style::default().bg(BG_OLED)), r);
        }
    } else {
        // Single-column scrollable fallback for very narrow terminals
        let vis = inner.height as usize;
        let offset = if app.mode_cursor >= vis {
            app.mode_cursor + 1 - vis
        } else {
            0
        };
        for (row_idx, (idx, &mode)) in LightMode::ALL
            .iter()
            .enumerate()
            .skip(offset)
            .take(vis)
            .enumerate()
        {
            let r = Rect::new(inner.x, inner.y + row_idx as u16, inner.width, 1);
            hits.mode_rects.push((mode, r));
            let line = mode_line(
                idx,
                mode,
                app.config.mode == mode,
                focused && app.mode_cursor == idx,
                inner.width < 22,
            );
            f.render_widget(Paragraph::new(line).style(Style::default().bg(BG_OLED)), r);
        }
    }
}

fn mode_line(
    idx: usize,
    mode: LightMode,
    is_active: bool,
    is_selected: bool,
    compact: bool,
) -> Line<'static> {
    let key_char = if idx < 9 {
        char::from(b'1' + idx as u8)
    } else {
        '0'
    };
    let cursor = if is_selected { "▸" } else { " " };
    let dot = if is_active { "●" } else { " " };
    let key_badge = if compact {
        format!("{key_char}")
    } else {
        format!("[{key_char}]")
    };
    let name_style = if is_selected {
        Style::default().fg(C_WHITE).add_modifier(Modifier::BOLD)
    } else if is_active {
        Style::default().fg(C_CYAN).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(C_TEXT)
    };
    Line::from(vec![
        Span::styled(
            cursor,
            Style::default().fg(C_MINT).add_modifier(Modifier::BOLD),
        ),
        Span::styled(key_badge, Style::default().fg(C_DIM)),
        Span::styled(
            dot,
            Style::default().fg(if is_active { C_MINT } else { C_DIM }),
        ),
        Span::styled(format!("{} ", mode.icon()), Style::default().fg(C_LILAC)),
        Span::styled(mode.label(), name_style),
    ])
}

fn draw_right_column(f: &mut Frame, area: Rect, app: &AppState, hits: &mut LayoutHits) {
    let mode = app.config.mode;
    let has_bottom = matches!(
        mode,
        LightMode::Static
            | LightMode::Gradient
            | LightMode::Wave
            | LightMode::Breathing
            | LightMode::Ambient
            | LightMode::Audio
            | LightMode::Matugen
            | LightMode::Custom
    );

    if !has_bottom {
        draw_controls_card(f, area, app, hits);
        return;
    }

    let controls_len = controls_for_mode(&app.config).len() as u16;
    let desired_ctrl_h = (controls_len + 2).min(area.height.saturating_sub(5));

    let bottom_min = if is_palette_mode(mode) { 9 } else { 5 };
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(desired_ctrl_h.max(5)),
            Constraint::Min(bottom_min),
        ])
        .split(area);

    draw_controls_card(f, chunks[0], app, hits);

    if is_palette_mode(mode) {
        draw_presets_card(f, chunks[1], app, hits);
    } else {
        draw_mode_context_card(f, chunks[1], app, hits);
    }
}

fn draw_controls_card(f: &mut Frame, area: Rect, app: &AppState, hits: &mut LayoutHits) {
    hits.controls_area = area;
    let controls = controls_for_mode(&app.config);
    let focused = app.focus == PanelFocus::Controls;
    let block = card_block(
        "CONTROLS",
        if controls.is_empty() {
            ""
        } else if focused {
            "← / → ADJUST"
        } else {
            "TUNING"
        },
        C_CYAN,
        if focused { C_MINT } else { C_DIM },
        focused,
    );
    let inner = block.inner(area);
    f.render_widget(block, area);

    if controls.is_empty() {
        let msg = match app.config.mode {
            LightMode::Off => vec![
                Line::raw(""),
                Line::from(Span::styled(
                    "All keyboard LEDs are turned off.",
                    Style::default().fg(C_MUTED),
                )),
                Line::from(Span::styled(
                    "Press [Space] or pick any mode to resume.",
                    Style::default().fg(C_DIM),
                )),
            ],
            _ => vec![
                Line::raw(""),
                Line::from(Span::styled(
                    "Hardware firmware controls lighting.",
                    Style::default().fg(C_MUTED),
                )),
                Line::from(Span::styled(
                    "Use Fn+Space on the keyboard, or pick a software mode.",
                    Style::default().fg(C_DIM),
                )),
            ],
        };
        f.render_widget(Paragraph::new(msg).style(Style::default().bg(BG_OLED)), inner);
        return;
    }

    let cfg = &app.config;
    let bar_w = (inner.width as usize).saturating_sub(24).clamp(6, 20);
    let label_col_w = 15usize; // "▸ " (2) + label (13)

    for (idx, &item) in controls.iter().enumerate() {
        if idx >= inner.height as usize {
            break;
        }
        let row_rect = Rect::new(inner.x, inner.y + idx as u16, inner.width, 1);
        let selected = focused && app.control_cursor == idx;

        let (line, is_slider) = match item {
            ControlItem::OpenCustomEditor => (
                Line::from(vec![
                    Span::styled(
                        if selected { "▸ " } else { "  " },
                        Style::default().fg(C_CYAN).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        "▦ Custom LED Studio",
                        Style::default()
                            .fg(if selected { C_WHITE } else { C_CYAN })
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled("  [e]", Style::default().fg(C_DIM)),
                ]),
                false,
            ),
            ControlItem::Brightness => (
                slider_line(
                    selected,
                    "Brightness",
                    cfg.brightness,
                    bar_w,
                    format!("{:3.0}%", cfg.brightness * 100.0),
                    C_CYAN,
                ),
                true,
            ),
            ControlItem::Saturation => (
                slider_line(
                    selected,
                    "Saturation",
                    (cfg.saturation - 0.2) / 2.3,
                    bar_w,
                    format!("{:.2}x", cfg.saturation),
                    C_PINK,
                ),
                true,
            ),
            ControlItem::Smoothing => (
                slider_line(
                    selected,
                    "Smoothing",
                    cfg.smoothing / 0.95,
                    bar_w,
                    format!("{:3.0}%", cfg.smoothing * 100.0),
                    C_LILAC,
                ),
                true,
            ),
            ControlItem::Gamma => (
                slider_line(
                    selected,
                    "LED Gamma",
                    (cfg.gamma - 1.0) / 1.8,
                    bar_w,
                    format!("{:.2}", cfg.gamma),
                    C_PRIMARY,
                ),
                true,
            ),
            ControlItem::Speed => (
                slider_line(
                    selected,
                    "Anim Speed",
                    (cfg.speed - 0.1) / 3.9,
                    bar_w,
                    format!("{:.2}x", cfg.speed),
                    C_MINT,
                ),
                true,
            ),
            ControlItem::Fps => (
                slider_line(
                    selected,
                    "Target FPS",
                    (cfg.fps as f32 - 10.0) / 50.0,
                    bar_w,
                    format!("{} fps", cfg.fps),
                    C_AMBER,
                ),
                true,
            ),
            ControlItem::Region => (
                choice_line(selected, "Aura Region", cfg.region.label(), C_CYAN),
                false,
            ),
            ControlItem::PrimaryColor => (color_line(selected, "Primary", cfg.primary_color), false),
            ControlItem::SecondaryColor => {
                (color_line(selected, "Secondary", cfg.secondary_color), false)
            }
            ControlItem::AccentColor => (color_line(selected, "Accent", cfg.accent_color), false),
            ControlItem::AudioPalette => (
                choice_line(selected, "Audio Theme", cfg.audio_palette.label(), C_LILAC),
                false,
            ),
            ControlItem::AudioGain => (
                slider_line(
                    selected,
                    "Audio Gain",
                    (cfg.audio_gain - 0.4) / 2.6,
                    bar_w,
                    format!("{:.2}x", cfg.audio_gain),
                    C_PINK,
                ),
                true,
            ),
            ControlItem::WaveStyle => (
                choice_line(
                    selected,
                    "Wave Style",
                    if cfg.wave_rainbow {
                        "Full Rainbow"
                    } else {
                        "Dual Palette"
                    },
                    C_PINK,
                ),
                false,
            ),
            ControlItem::MatugenBreathe => (
                choice_line(
                    selected,
                    "Glow Pulse",
                    if cfg.matugen_breathe { "On" } else { "Static" },
                    C_MINT,
                ),
                false,
            ),
        };

        let track_rect = if is_slider {
            Some(Rect::new(
                row_rect.x + label_col_w as u16,
                row_rect.y,
                (bar_w + 1) as u16,
                1,
            ))
        } else {
            None
        };
        hits.control_rects.push((idx, row_rect, track_rect));
        f.render_widget(Paragraph::new(line).style(Style::default().bg(BG_OLED)), row_rect);
    }
}

fn draw_presets_card(f: &mut Frame, area: Rect, app: &AppState, hits: &mut LayoutHits) {
    hits.presets_area = area;
    let focused = app.focus == PanelFocus::Presets;
    let block = card_block(
        "PRESETS",
        if focused { "ENTER / CLICK" } else { "PALETTES" },
        C_LILAC,
        if focused { C_PINK } else { C_DIM },
        focused,
    );
    let inner = block.inner(area);
    f.render_widget(block, area);

    let two_cols = inner.width >= 36 && inner.height < PRESETS.len() as u16;
    if two_cols {
        let half = PRESETS.len().div_ceil(2);
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(inner);
        for (idx, p) in PRESETS.iter().enumerate() {
            let col = if idx < half { 0 } else { 1 };
            let row = if idx < half { idx } else { idx - half };
            if row >= cols[col].height as usize {
                continue;
            }
            let r = Rect::new(cols[col].x, cols[col].y + row as u16, cols[col].width, 1);
            hits.preset_rects.push((idx, r));
            let line = preset_line(p, focused && app.preset_cursor == idx);
            f.render_widget(Paragraph::new(line).style(Style::default().bg(BG_OLED)), r);
        }
    } else {
        for (idx, p) in PRESETS.iter().enumerate() {
            if idx >= inner.height as usize {
                break;
            }
            let r = Rect::new(inner.x, inner.y + idx as u16, inner.width, 1);
            hits.preset_rects.push((idx, r));
            let line = preset_line(p, focused && app.preset_cursor == idx);
            f.render_widget(Paragraph::new(line).style(Style::default().bg(BG_OLED)), r);
        }
    }
}

fn preset_line(p: &crate::color::ColorPreset, selected: bool) -> Line<'static> {
    let cursor = if selected { "▸ " } else { "  " };
    let style = if selected {
        Style::default().fg(C_WHITE).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(C_TEXT)
    };
    Line::from(vec![
        Span::styled(cursor, Style::default().fg(C_PINK).add_modifier(Modifier::BOLD)),
        Span::styled("●", Style::default().fg(Color::Rgb(p.primary.r, p.primary.g, p.primary.b))),
        Span::styled(
            "●",
            Style::default().fg(Color::Rgb(p.secondary.r, p.secondary.g, p.secondary.b)),
        ),
        Span::styled("● ", Style::default().fg(Color::Rgb(p.accent.r, p.accent.g, p.accent.b))),
        Span::styled(p.name, style),
    ])
}

fn draw_mode_context_card(f: &mut Frame, area: Rect, app: &AppState, hits: &mut LayoutHits) {
    let (title, badge, badge_col) = match app.config.mode {
        LightMode::Ambient => {
            let ok = app.snapshot.as_ref().map(|s| s.capture_ok).unwrap_or(false);
            (
                "SCREEN FEED",
                if ok { "● LIVE" } else { "▲ STANDBY" },
                if ok { C_MINT } else { C_AMBER },
            )
        }
        LightMode::Audio => {
            let active = app.snapshot.as_ref().map(|s| s.audio_active).unwrap_or(false);
            (
                "SPECTRUM",
                if active { "● LIVE" } else { "○ IDLE" },
                if active { C_PINK } else { C_DIM },
            )
        }
        LightMode::Matugen => ("THEME PALETTE", "[m] RELOAD", C_LILAC),
        LightMode::Custom => ("CUSTOM LAYOUT", "[e] EDIT", C_CYAN),
        _ => return,
    };

    let block = card_block(title, badge, C_LILAC, badge_col, false);
    let inner = block.inner(area);
    f.render_widget(block, area);

    let w = inner.width as usize;
    let mut lines = Vec::new();

    match app.config.mode {
        LightMode::Ambient => {
            let strip = app
                .snapshot
                .as_ref()
                .map(|s| s.screen_strip.as_slice())
                .unwrap_or(&[]);
            let mut spans = vec![Span::raw(" ")];
            let block_w = (w.saturating_sub(2) / strip.len().max(1)).max(1);
            for rgb in strip {
                spans.push(Span::styled(
                    "█".repeat(block_w),
                    Style::default().fg(Color::Rgb(rgb.r, rgb.g, rgb.b)),
                ));
            }
            lines.push(Line::from(spans));
            let cap_txt = app
                .snapshot
                .as_ref()
                .map(|s| s.capture_status.as_str())
                .unwrap_or("Connecting...");
            lines.push(Line::from(vec![
                Span::styled(" Source: ", Style::default().fg(C_DIM)),
                Span::styled(cap_txt, Style::default().fg(C_CYAN)),
            ]));
        }
        LightMode::Audio => {
            let bars = app
                .snapshot
                .as_ref()
                .map(|s| s.audio_bars.as_slice())
                .unwrap_or(&[]);
            let glyphs = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
            let n_cols = w.saturating_sub(2).min(32);
            let mut spans = vec![Span::raw(" ")];
            for i in 0..n_cols {
                let idx = if !bars.is_empty() {
                    (i * bars.len()) / n_cols.max(1)
                } else {
                    0
                };
                let val = bars.get(idx).copied().unwrap_or(0.0).clamp(0.0, 1.0);
                let g = glyphs[((val * 7.0).round() as usize).min(7)];
                let frac = i as f32 / n_cols.max(1) as f32;
                let c = Rgb::sample_gradient(
                    &[
                        Rgb::new(0x5f, 0xaf, 0xff),
                        Rgb::new(0x87, 0xd7, 0xff),
                        Rgb::new(0xd7, 0xaf, 0xff),
                        Rgb::new(0xff, 0xaf, 0xd7),
                    ],
                    frac,
                );
                spans.push(Span::styled(
                    g.to_string(),
                    Style::default().fg(Color::Rgb(c.r, c.g, c.b)),
                ));
            }
            lines.push(Line::from(spans));
            lines.push(Line::from(vec![
                Span::styled(" 45 Hz", Style::default().fg(C_DIM)),
                Span::raw(" ".repeat(n_cols.saturating_sub(13))),
                Span::styled("14 kHz", Style::default().fg(C_DIM)),
            ]));
        }
        LightMode::Matugen => {
            let swatches = app
                .snapshot
                .as_ref()
                .map(|s| s.matugen_colors.as_slice())
                .unwrap_or(&[]);
            let mut spans = vec![Span::raw(" ")];
            for (name, rgb) in swatches.iter().take(4) {
                spans.push(Span::styled(
                    "██ ",
                    Style::default().fg(Color::Rgb(rgb.r, rgb.g, rgb.b)),
                ));
                spans.push(Span::styled(format!("{name} "), Style::default().fg(C_MUTED)));
            }
            lines.push(Line::from(spans));
            let src = app
                .snapshot
                .as_ref()
                .map(|s| s.matugen_source.as_str())
                .filter(|s| !s.is_empty());
            let src_line = match src {
                Some(s) => format!(" {s}"),
                None => {
                    #[cfg(windows)]
                    {
                        " Windows DWM Accent / colors.json".to_string()
                    }
                    #[cfg(not(windows))]
                    {
                        " Matugen / pywal / wallust / Hyprland".to_string()
                    }
                }
            };
            lines.push(Line::from(Span::styled(src_line, Style::default().fg(C_DIM))));
        }
        LightMode::Custom => {
            let n = app.zone_count();
            let (mut stat, mut breath, mut rain, mut off) = (0usize, 0usize, 0usize, 0usize);
            for i in 0..n {
                match app.config.custom_led(i).effect {
                    LedEffect::Static => stat += 1,
                    LedEffect::Breathing => breath += 1,
                    LedEffect::Rainbow => rain += 1,
                    LedEffect::Off => off += 1,
                }
            }
            lines.push(Line::from(vec![
                Span::styled(format!(" ● {stat} Static  "), Style::default().fg(C_CYAN)),
                Span::styled(format!("◎ {breath} Breath  "), Style::default().fg(C_LILAC)),
                Span::styled(format!("≈ {rain} Rainbow  "), Style::default().fg(C_PINK)),
                Span::styled(format!("○ {off} Off"), Style::default().fg(C_DIM)),
            ]));
            lines.push(Line::from(Span::styled(
                " ▸ Click any LED on the left or press [e] to customize",
                Style::default().fg(C_MINT).add_modifier(Modifier::BOLD),
            )));
            hits.open_custom_btn = Some(inner);
        }
        _ => {}
    }

    f.render_widget(Paragraph::new(lines).style(Style::default().bg(BG_OLED)), inner);
}

fn draw_custom_editor(f: &mut Frame, area: Rect, app: &AppState, hits: &mut LayoutHits) {
    let outer = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Percentage(48),
            Constraint::Min(10),
            Constraint::Length(1),
        ])
        .split(area);

    // 1. Slim Studio Title Bar with clickable Reset White + Reset LED + Back tab buttons
    let led_idx = app.selected_led;
    let zone_count = app.zone_count();
    let led_cfg = app.selected_led_cfg();

    let back_txt = " [Esc] Back ";
    let reset_all_txt = " [R] Reset White ";
    let reset_led_txt = " [r] Reset LED ";

    let back_w = back_txt.len() as u16;
    let reset_all_w = reset_all_txt.len() as u16;
    let reset_led_w = reset_led_txt.len() as u16;

    let mut right_x = outer[0].x + outer[0].width;

    let back_rect = Rect::new(
        right_x.saturating_sub(back_w),
        outer[0].y,
        back_w.min(outer[0].width),
        1,
    );
    hits.custom_back_btn = Some(back_rect);
    right_x = back_rect.x;

    let reset_all_rect = if right_x > outer[0].x + reset_all_w {
        let r = Rect::new(right_x - reset_all_w - 1, outer[0].y, reset_all_w, 1);
        hits.custom_reset_all_btn = Some(r);
        right_x = r.x;
        Some(r)
    } else {
        None
    };

    let reset_led_rect = if outer[0].width >= 88 && right_x > outer[0].x + reset_led_w {
        let r = Rect::new(right_x - reset_led_w - 1, outer[0].y, reset_led_w, 1);
        hits.custom_reset_led_btn = Some(r);
        Some(r)
    } else {
        None
    };

    let title_bar = Line::from(vec![
        Span::styled(
            " ▦ CUSTOM ",
            Style::default().fg(C_CYAN).add_modifier(Modifier::BOLD),
        ),
        Span::styled("│ ", Style::default().fg(C_BORDER)),
        Span::styled(
            format!("LED {:02}/{:02} ", led_idx + 1, zone_count),
            Style::default().fg(C_WHITE).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            "██",
            Style::default().fg(Color::Rgb(led_cfg.color.r, led_cfg.color.g, led_cfg.color.b)),
        ),
        Span::styled(
            format!(
                " {} {}",
                led_cfg.color.to_hex().to_uppercase(),
                led_cfg.effect.label()
            ),
            Style::default().fg(C_MUTED),
        ),
    ]);
    f.render_widget(Paragraph::new(title_bar).style(Style::default().bg(BG_OLED)), outer[0]);

    if let Some(r) = reset_led_rect {
        f.render_widget(
            Paragraph::new(Span::styled(
                reset_led_txt,
                Style::default()
                    .fg(C_AMBER)
                    .bg(Color::Rgb(28, 30, 38))
                    .add_modifier(Modifier::BOLD),
            )),
            r,
        );
    }
    if let Some(r) = reset_all_rect {
        f.render_widget(
            Paragraph::new(Span::styled(
                reset_all_txt,
                Style::default()
                    .fg(Color::Rgb(12, 14, 18))
                    .bg(C_WHITE)
                    .add_modifier(Modifier::BOLD),
            )),
            r,
        );
    }
    f.render_widget(
        Paragraph::new(Span::styled(
            back_txt,
            Style::default()
                .fg(C_LILAC)
                .bg(Color::Rgb(28, 30, 38))
                .add_modifier(Modifier::BOLD),
        )),
        back_rect,
    );

    // 2. Top Pane: Every LED Interactive Selector
    hits.custom_top_area = outer[1];
    let top_focused = app.custom_focus == CustomFocus::LedGrid;
    let top_block = card_block(
        format!("ALL LEDs ({zone_count})"),
        if top_focused {
            "ARROWS / CLICK TO SELECT · ENTER TO EDIT"
        } else {
            "[ / ] SWITCH LED"
        },
        C_PRIMARY,
        if top_focused { C_CYAN } else { C_DIM },
        top_focused,
    );
    let top_inner = top_block.inner(outer[1]);
    f.render_widget(top_block, outer[1]);

    let zones: &[Rgb] = app
        .snapshot
        .as_ref()
        .map(|s| s.zone_colors.as_slice())
        .unwrap_or(&[]);
    render_led_grid(
        f,
        top_inner,
        zones,
        zone_count,
        Some(led_idx),
        Some(&app.config),
        &mut hits.custom_led_rects,
    );

    // 3. Bottom Pane: Selected LED Options
    hits.custom_bot_area = outer[2];
    let bot_focused = app.custom_focus == CustomFocus::Options;
    let bot_block = card_block(
        format!("LED {:02} OPTIONS", led_idx + 1),
        if app.hex_input.is_some() {
            "TYPE HEX · ENTER APPLY · ESC CANCEL"
        } else if bot_focused {
            "← / → ADJUST · SHIFT FINE · # HEX"
        } else {
            "TAB TO FOCUS"
        },
        C_CYAN,
        if bot_focused { C_MINT } else { C_DIM },
        bot_focused,
    );
    let bot_inner = bot_block.inner(outer[2]);
    f.render_widget(bot_block, outer[2]);

    draw_custom_options_content(f, bot_inner, app, bot_focused, hits);

    // 4. Bottom 1-line Keybar / Toast
    draw_footer_bar(f, outer[3], app);
}

fn draw_custom_options_content(
    f: &mut Frame,
    inner: Rect,
    app: &AppState,
    focused: bool,
    hits: &mut LayoutHits,
) {
    let show_preview = inner.width >= 72;
    let (opts_area, preview_area) = if show_preview {
        let split = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(62), Constraint::Percentage(38)])
            .split(inner);
        (split[0], Some(split[1]))
    } else {
        (inner, None)
    };

    let led = app.selected_led_cfg();
    let bar_w = (opts_area.width as usize).saturating_sub(24).clamp(8, 26);
    let label_col_w = 15usize;

    let options: [(Line<'_>, bool); CUSTOM_OPTION_COUNT] = [
        (
            choice_line(
                focused && app.custom_opt_cursor == 0,
                "Effect",
                &format!("{} {}", led.effect.symbol(), led.effect.label()),
                C_LILAC,
            ),
            false,
        ),
        (
            swatch_choice_line(focused && app.custom_opt_cursor == 1, led.color),
            false,
        ),
        (
            slider_line(
                focused && app.custom_opt_cursor == 2,
                "Red",
                led.color.r as f32 / 255.0,
                bar_w,
                format!("{:>3}", led.color.r),
                C_RED,
            ),
            true,
        ),
        (
            slider_line(
                focused && app.custom_opt_cursor == 3,
                "Green",
                led.color.g as f32 / 255.0,
                bar_w,
                format!("{:>3}", led.color.g),
                C_GREEN,
            ),
            true,
        ),
        (
            slider_line(
                focused && app.custom_opt_cursor == 4,
                "Blue",
                led.color.b as f32 / 255.0,
                bar_w,
                format!("{:>3}", led.color.b),
                C_BLUE,
            ),
            true,
        ),
        (
            hex_line(
                focused && app.custom_opt_cursor == 5,
                led.color,
                app.hex_input.as_deref(),
            ),
            false,
        ),
        (
            slider_line(
                focused && app.custom_opt_cursor == 6,
                "Brightness",
                led.brightness,
                bar_w,
                format!("{:3.0}%", led.brightness * 100.0),
                C_AMBER,
            ),
            true,
        ),
    ];

    let start_y = opts_area.y + opts_area.height.saturating_sub(CUSTOM_OPTION_COUNT as u16) / 2;

    for (idx, (line, is_slider)) in options.into_iter().enumerate() {
        let y = start_y + idx as u16;
        if y >= opts_area.y + opts_area.height {
            break;
        }
        let row_rect = Rect::new(opts_area.x, y, opts_area.width, 1);
        let track_rect = if is_slider {
            Some(Rect::new(
                row_rect.x + label_col_w as u16,
                row_rect.y,
                (bar_w + 1) as u16,
                1,
            ))
        } else {
            None
        };
        hits.custom_opt_rects.push((idx, row_rect, track_rect));
        f.render_widget(Paragraph::new(line).style(Style::default().bg(BG_OLED)), row_rect);
    }

    if let Some(p_area) = preview_area {
        draw_led_preview_sidebar(f, p_area, app, hits);
    }
}

fn draw_led_preview_sidebar(f: &mut Frame, area: Rect, app: &AppState, hits: &mut LayoutHits) {
    if area.width < 18 || area.height < 6 {
        return;
    }
    let led = app.selected_led_cfg();
    let live = app
        .snapshot
        .as_ref()
        .and_then(|s| s.zone_colors.get(app.selected_led).copied())
        .unwrap_or(led.color.scale(led.brightness));
    let live_col = Color::Rgb(live.r, live.g, live.b);
    let fg = contrast_fg(live);

    let inner = Rect::new(area.x + 2, area.y, area.width.saturating_sub(3), area.height);
    let box_w = inner.width as usize;

    let mut y = inner.y;
    let preview_h = if inner.height >= 8 { 3 } else { 2 };
    for row in 0..preview_h {
        let txt = if row == preview_h / 2 {
            let lbl = if led.effect == LedEffect::Off {
                format!("LED {:02} · OFF", app.selected_led + 1)
            } else {
                format!(
                    "LED {:02} · {}",
                    app.selected_led + 1,
                    led.color.to_hex().to_uppercase()
                )
            };
            center_fit(&lbl, box_w)
        } else {
            " ".repeat(box_w)
        };
        f.render_widget(
            Paragraph::new(Span::styled(
                txt,
                Style::default()
                    .fg(fg)
                    .bg(live_col)
                    .add_modifier(Modifier::BOLD),
            )),
            Rect::new(inner.x, y, inner.width, 1),
        );
        y += 1;
    }

    if y < inner.y + inner.height {
        let info = Line::from(vec![
            Span::styled(
                format!("{} {} ", led.effect.symbol(), led.effect.label()),
                Style::default().fg(C_CYAN),
            ),
            Span::styled(
                format!(
                    "· RGB({},{},{})",
                    led.color.r, led.color.g, led.color.b
                ),
                Style::default().fg(C_DIM),
            ),
        ]);
        f.render_widget(
            Paragraph::new(info).style(Style::default().bg(BG_OLED)),
            Rect::new(inner.x, y, inner.width, 1),
        );
        y += 2;
    }

    // Clickable Quick Swatch Palette
    if y < inner.y + inner.height {
        f.render_widget(
            Paragraph::new(Span::styled("Quick Swatches (click):", Style::default().fg(C_DIM)))
                .style(Style::default().bg(BG_OLED)),
            Rect::new(inner.x, y, inner.width, 1),
        );
        y += 1;
    }

    if y < inner.y + inner.height {
        let mut sx = inner.x;
        let mut sy = y;
        for &(_, rgb) in SWATCHES {
            if sx + 3 > inner.x + inner.width {
                sx = inner.x;
                sy += 1;
                if sy >= inner.y + inner.height {
                    break;
                }
            }
            let r = Rect::new(sx, sy, 2, 1);
            hits.custom_swatch_rects.push((rgb, r));
            let active = led.color == rgb;
            let glyph = if active { "▣▣" } else { "██" };
            f.render_widget(
                Paragraph::new(Span::styled(
                    glyph,
                    Style::default().fg(Color::Rgb(rgb.r, rgb.g, rgb.b)).bg(BG_OLED),
                )),
                r,
            );
            sx += 3;
        }
    }
}

fn draw_footer_bar(f: &mut Frame, area: Rect, app: &AppState) {
    let toast_active = app
        .status_toast
        .as_ref()
        .filter(|(_, _, t)| t.elapsed() < Duration::from_secs(3));

    if let Some((msg, col, _)) = toast_active {
        let line = Line::from(vec![
            Span::styled(" ▸ ", Style::default().fg(*col).add_modifier(Modifier::BOLD)),
            Span::styled(msg.as_str(), Style::default().fg(*col).add_modifier(Modifier::BOLD)),
        ]);
        f.render_widget(Paragraph::new(line).style(Style::default().bg(BG_OLED)), area);
        return;
    }

    let line = match app.view {
        ViewMode::Main => Line::from(vec![
            Span::styled(" [Tab]", Style::default().fg(C_PRIMARY)),
            Span::styled(" Panel  ", Style::default().fg(C_DIM)),
            Span::styled("[1-9,0]", Style::default().fg(C_PRIMARY)),
            Span::styled(" Mode  ", Style::default().fg(C_DIM)),
            Span::styled("[e]", Style::default().fg(C_CYAN)),
            Span::styled(" Custom  ", Style::default().fg(C_DIM)),
            Span::styled("[Space]", Style::default().fg(C_PRIMARY)),
            Span::styled(" Toggle  ", Style::default().fg(C_DIM)),
            Span::styled("[s]", Style::default().fg(C_MINT)),
            Span::styled(" Save  ", Style::default().fg(C_DIM)),
            Span::styled("[L]", Style::default().fg(C_AMBER)),
            Span::styled(" Logs  ", Style::default().fg(C_DIM)),
            Span::styled("[q]", Style::default().fg(C_LILAC)),
            Span::styled(" Detach  ", Style::default().fg(C_DIM)),
            Span::styled("[Q]", Style::default().fg(C_CORAL)),
            Span::styled(" Stop", Style::default().fg(C_DIM)),
        ]),
        ViewMode::CustomEditor => Line::from(vec![
            Span::styled(" [Arrows/Click]", Style::default().fg(C_PRIMARY)),
            Span::styled(" LED  ", Style::default().fg(C_DIM)),
            Span::styled("[Tab]", Style::default().fg(C_PRIMARY)),
            Span::styled(" Pane  ", Style::default().fg(C_DIM)),
            Span::styled("[←→]", Style::default().fg(C_PRIMARY)),
            Span::styled(" Adjust  ", Style::default().fg(C_DIM)),
            Span::styled("[#]", Style::default().fg(C_CYAN)),
            Span::styled(" Hex  ", Style::default().fg(C_DIM)),
            Span::styled("[r]", Style::default().fg(C_AMBER)),
            Span::styled(" Reset LED  ", Style::default().fg(C_DIM)),
            Span::styled("[R]", Style::default().fg(C_WHITE)),
            Span::styled(" Reset White  ", Style::default().fg(C_DIM)),
            Span::styled("[s]", Style::default().fg(C_MINT)),
            Span::styled(" Save  ", Style::default().fg(C_DIM)),
            Span::styled("[Esc]", Style::default().fg(C_LILAC)),
            Span::styled(" Back", Style::default().fg(C_DIM)),
        ]),
    };

    f.render_widget(Paragraph::new(line).style(Style::default().bg(BG_OLED)), area);
}

fn draw_logs_overlay(f: &mut Frame, area: Rect, app: &AppState) {
    let w = area.width.saturating_sub(8).clamp(50, 92);
    let h = area.height.saturating_sub(6).clamp(10, 20);
    let x = area.x + (area.width.saturating_sub(w)) / 2;
    let y = area.y + (area.height.saturating_sub(h)) / 2;
    let popup = Rect::new(x, y, w, h);

    f.render_widget(Clear, popup);
    let block = card_block("DAEMON LOGS", "[L / Esc] CLOSE", C_AMBER, C_DIM, true);
    let inner = block.inner(popup);
    f.render_widget(block, popup);

    let mut lines = Vec::new();
    let max_rows = inner.height as usize;
    let max_msg = (inner.width as usize).saturating_sub(12);
    if let Some(snap) = &app.snapshot {
        let start = snap.logs.len().saturating_sub(max_rows);
        for entry in &snap.logs[start..] {
            let (glyph, gcol) = match entry.level.as_str() {
                "ERR" => ("●", C_CORAL),
                "WARN" => ("▲", C_AMBER),
                "OK" => ("◆", C_MINT),
                _ => ("·", C_CYAN),
            };
            let mut msg = entry.message.clone();
            if msg.chars().count() > max_msg {
                msg = msg.chars().take(max_msg.saturating_sub(1)).collect::<String>() + "…";
            }
            lines.push(Line::from(vec![
                Span::styled(format!("{} ", entry.ts), Style::default().fg(C_DIM)),
                Span::styled(format!("{glyph} "), Style::default().fg(gcol)),
                Span::styled(msg, Style::default().fg(C_TEXT)),
            ]));
        }
    }
    if lines.is_empty() {
        lines.push(Line::from(Span::styled(
            " No daemon log entries yet.",
            Style::default().fg(C_DIM),
        )));
    }
    f.render_widget(Paragraph::new(lines).style(Style::default().bg(BG_OLED)), inner);
}

fn slider_line<'a>(
    selected: bool,
    label: &'a str,
    frac: f32,
    bar_w: usize,
    val_text: String,
    accent: Color,
) -> Line<'a> {
    let frac = frac.clamp(0.0, 1.0);
    let filled = (frac * bar_w as f32).round() as usize;
    let empty = bar_w.saturating_sub(filled);

    let cursor = if selected { "▸ " } else { "  " };
    let lbl_style = if selected {
        Style::default().fg(C_WHITE).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(C_TEXT)
    };

    Line::from(vec![
        Span::styled(cursor, Style::default().fg(accent).add_modifier(Modifier::BOLD)),
        Span::styled(format!("{label:<13}"), lbl_style),
        Span::styled("━".repeat(filled), Style::default().fg(accent)),
        Span::styled(
            "●",
            Style::default().fg(if selected { C_WHITE } else { accent }),
        ),
        Span::styled("─".repeat(empty), Style::default().fg(C_BORDER)),
        Span::raw(" "),
        Span::styled(
            format!("{val_text:>6}"),
            Style::default().fg(if selected { C_WHITE } else { C_MUTED }),
        ),
    ])
}

fn choice_line<'a>(selected: bool, label: &'a str, value: &str, accent: Color) -> Line<'a> {
    let cursor = if selected { "▸ " } else { "  " };
    let lbl_style = if selected {
        Style::default().fg(C_WHITE).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(C_TEXT)
    };
    Line::from(vec![
        Span::styled(cursor, Style::default().fg(accent).add_modifier(Modifier::BOLD)),
        Span::styled(format!("{label:<13}"), lbl_style),
        Span::styled(
            "◀ ",
            Style::default().fg(if selected { accent } else { C_DIM }),
        ),
        Span::styled(
            value.to_string(),
            Style::default()
                .fg(if selected { C_WHITE } else { accent })
                .add_modifier(if selected {
                    Modifier::BOLD
                } else {
                    Modifier::empty()
                }),
        ),
        Span::styled(
            " ▶",
            Style::default().fg(if selected { accent } else { C_DIM }),
        ),
    ])
}

fn color_line<'a>(selected: bool, label: &'a str, rgb: Rgb) -> Line<'a> {
    let cursor = if selected { "▸ " } else { "  " };
    let lbl_style = if selected {
        Style::default().fg(C_WHITE).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(C_TEXT)
    };
    let swatch = Color::Rgb(rgb.r, rgb.g, rgb.b);
    Line::from(vec![
        Span::styled(cursor, Style::default().fg(swatch).add_modifier(Modifier::BOLD)),
        Span::styled(format!("{label:<13}"), lbl_style),
        Span::styled(
            "◀ ",
            Style::default().fg(if selected { C_WHITE } else { C_DIM }),
        ),
        Span::styled("████", Style::default().fg(swatch)),
        Span::styled(
            format!(" {} ", rgb.to_hex().to_uppercase()),
            Style::default().fg(if selected { C_WHITE } else { C_MUTED }),
        ),
        Span::styled(
            "▶",
            Style::default().fg(if selected { C_WHITE } else { C_DIM }),
        ),
    ])
}

fn swatch_choice_line(selected: bool, rgb: Rgb) -> Line<'static> {
    let cursor = if selected { "▸ " } else { "  " };
    let lbl_style = if selected {
        Style::default().fg(C_WHITE).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(C_TEXT)
    };
    let swatch = Color::Rgb(rgb.r, rgb.g, rgb.b);
    Line::from(vec![
        Span::styled(cursor, Style::default().fg(swatch).add_modifier(Modifier::BOLD)),
        Span::styled(format!("{:<13}", "Swatch"), lbl_style),
        Span::styled(
            "◀ ",
            Style::default().fg(if selected { C_WHITE } else { C_DIM }),
        ),
        Span::styled("████ ", Style::default().fg(swatch)),
        Span::styled(
            swatch_label(rgb),
            Style::default()
                .fg(if selected { C_WHITE } else { C_TEXT })
                .add_modifier(if selected {
                    Modifier::BOLD
                } else {
                    Modifier::empty()
                }),
        ),
        Span::styled(
            " ▶",
            Style::default().fg(if selected { C_WHITE } else { C_DIM }),
        ),
    ])
}

fn hex_line(selected: bool, rgb: Rgb, editing: Option<&str>) -> Line<'static> {
    let cursor = if selected { "▸ " } else { "  " };
    let lbl_style = if selected {
        Style::default().fg(C_WHITE).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(C_TEXT)
    };
    let swatch = Color::Rgb(rgb.r, rgb.g, rgb.b);

    if let Some(buf) = editing {
        Line::from(vec![
            Span::styled(cursor, Style::default().fg(C_CYAN).add_modifier(Modifier::BOLD)),
            Span::styled(format!("{:<13}", "Hex Code"), lbl_style),
            Span::styled(
                format!("[#{buf}_]"),
                Style::default()
                    .fg(C_WHITE)
                    .bg(Color::Rgb(28, 34, 48))
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("  Enter to apply", Style::default().fg(C_MINT)),
        ])
    } else {
        Line::from(vec![
            Span::styled(cursor, Style::default().fg(swatch).add_modifier(Modifier::BOLD)),
            Span::styled(format!("{:<13}", "Hex Code"), lbl_style),
            Span::styled("██ ", Style::default().fg(swatch)),
            Span::styled(
                rgb.to_hex().to_uppercase(),
                Style::default()
                    .fg(if selected { C_WHITE } else { C_CYAN })
                    .add_modifier(if selected {
                        Modifier::BOLD
                    } else {
                        Modifier::empty()
                    }),
            ),
            Span::styled("  (Enter / # to edit)", Style::default().fg(C_DIM)),
        ])
    }
}

fn contrast_fg(rgb: Rgb) -> Color {
    if rgb.luma() > 0.52 {
        Color::Rgb(12, 14, 18)
    } else {
        Color::Rgb(245, 248, 255)
    }
}

fn center_fit(text: &str, width: usize) -> String {
    let trimmed: String = text.chars().take(width).collect();
    let len = trimmed.chars().count();
    let pad = width.saturating_sub(len);
    let lp = pad / 2;
    let rp = pad - lp;
    format!("{}{}{}", " ".repeat(lp), trimmed, " ".repeat(rp))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_aware_controls_omit_irrelevant_items() {
        let mut cfg = Config {
            mode: LightMode::Static,
            ..Config::default()
        };
        let static_ctrls = controls_for_mode(&cfg);
        assert!(static_ctrls.contains(&ControlItem::PrimaryColor));
        assert!(!static_ctrls.contains(&ControlItem::Saturation));
        assert!(!static_ctrls.contains(&ControlItem::AudioGain));
        assert!(!static_ctrls.contains(&ControlItem::Region));

        cfg.mode = LightMode::Ambient;
        let ambient_ctrls = controls_for_mode(&cfg);
        assert!(ambient_ctrls.contains(&ControlItem::Region));
        assert!(ambient_ctrls.contains(&ControlItem::Saturation));
        assert!(!ambient_ctrls.contains(&ControlItem::PrimaryColor));

        cfg.mode = LightMode::Off;
        assert!(controls_for_mode(&cfg).is_empty());

        cfg.mode = LightMode::Custom;
        assert!(controls_for_mode(&cfg).contains(&ControlItem::OpenCustomEditor));
    }

    #[test]
    fn custom_editor_grid_navigation_wraps_cleanly() {
        let mut app = AppState::new();
        app.config.mode = LightMode::Custom;
        app.open_custom_editor(Some(0));
        assert_eq!(app.view, ViewMode::CustomEditor);
        assert_eq!(app.selected_led, 0);
        app.move_led_grid(-1, 0);
        assert_eq!(app.selected_led, 5);
        app.move_led_grid(1, 0);
        assert_eq!(app.selected_led, 0);
        app.move_led_grid(0, 1);
        assert_eq!(app.selected_led, 6);
    }

    #[test]
    fn renders_cleanly_at_80x24_and_120x34_in_main_and_custom_views() {
        use ratatui::backend::TestBackend;

        for (w, h) in [(80, 24), (120, 34)] {
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            let mut app = AppState::new();
            let mut hits = LayoutHits::default();

            for &mode in LightMode::ALL {
                app.view = ViewMode::Main;
                app.config.mode = mode;
                app.clamp_cursors();
                hits.clear();
                terminal
                    .draw(|f| draw_ui(f, &app, &mut hits))
                    .unwrap();
                assert_eq!(hits.mode_rects.len(), LightMode::ALL.len());
            }

            // Custom LED Studio: 24-zone
            app.config.mode = LightMode::Custom;
            app.config.custom_leds.clear();
            app.config.ensure_custom_leds(24);
            app.open_custom_editor(Some(7));
            hits.clear();
            terminal
                .draw(|f| draw_ui(f, &app, &mut hits))
                .unwrap();
            assert_eq!(hits.custom_led_rects.len(), 24);
            assert_eq!(hits.custom_opt_rects.len(), CUSTOM_OPTION_COUNT);
            assert!(hits.custom_back_btn.is_some());
            assert!(hits.custom_reset_all_btn.is_some());

            // Custom LED Studio: 4-zone
            app.config.custom_leds.truncate(4);
            app.selected_led = 2;
            hits.clear();
            terminal
                .draw(|f| draw_ui(f, &app, &mut hits))
                .unwrap();
            assert_eq!(hits.custom_led_rects.len(), 4);
            assert_eq!(hits.custom_opt_rects.len(), CUSTOM_OPTION_COUNT);
        }
    }

    #[test]
    fn reset_led_and_reset_all_set_static_white() {
        let mut app = AppState::new();
        app.config.mode = LightMode::Custom;
        app.config.custom_leds = vec![
            CustomLedConfig {
                color: Rgb::new(255, 0, 0),
                brightness: 0.4,
                effect: LedEffect::Breathing,
            },
            CustomLedConfig {
                color: Rgb::new(0, 255, 0),
                brightness: 0.5,
                effect: LedEffect::Rainbow,
            },
            CustomLedConfig {
                color: Rgb::new(0, 0, 255),
                brightness: 0.2,
                effect: LedEffect::Off,
            },
            CustomLedConfig {
                color: Rgb::new(10, 20, 30),
                brightness: 0.8,
                effect: LedEffect::Static,
            },
        ];

        // Reset only selected LED (index 1)
        app.selected_led = 1;
        app.reset_selected_led_white();
        let white = CustomLedConfig {
            color: Rgb::new(255, 255, 255),
            brightness: 1.0,
            effect: LedEffect::Static,
        };
        assert_eq!(app.config.custom_leds[1], white);
        assert_eq!(app.config.custom_leds[0].color, Rgb::new(255, 0, 0));
        assert_eq!(app.config.custom_leds[2].effect, LedEffect::Off);

        // Reset all LEDs to Static White
        app.reset_all_leds_white();
        assert!(app.config.custom_leds.iter().all(|&led| led == white));
    }
}
