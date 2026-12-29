use crate::color::{Rgb, PRESETS, SWATCHES};
use crate::config::{Config, DaemonSnapshot, LightMode};
use crate::daemon::ensure_daemon_running;
use crate::ipc::{send_request, IpcRequest, IpcResponse};
use anyhow::Result;
use crossterm::{
    cursor,
    event::{
        self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEventKind, KeyModifiers,
        MouseEventKind,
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

// ArchBG OLED Pitch-Black Palette
const BG_OLED: Color = Color::Rgb(0, 0, 0);
const C_BORDER: Color = Color::Rgb(62, 66, 78);
const C_BORDER_ACTIVE: Color = Color::Rgb(135, 175, 255);
const C_DIM: Color = Color::Rgb(105, 110, 125);
const C_MUTED: Color = Color::Rgb(150, 156, 172);
const C_TEXT: Color = Color::Rgb(218, 222, 232);
const C_WHITE: Color = Color::Rgb(255, 255, 255);
const C_PRIMARY: Color = Color::Rgb(135, 175, 255); // periwinkle
const C_CYAN: Color = Color::Rgb(135, 215, 255);    // glacial cyan
const C_LILAC: Color = Color::Rgb(215, 175, 255);   // soft orchid lilac
const C_PINK: Color = Color::Rgb(255, 175, 215);    // pastel pink
const C_MINT: Color = Color::Rgb(135, 215, 175);    // soft mint
const C_AMBER: Color = Color::Rgb(255, 215, 95);    // warm amber
const C_CORAL: Color = Color::Rgb(255, 135, 135);   // soft coral

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PanelFocus {
    Modes,
    Presets,
    Controls,
}

impl PanelFocus {
    fn next(self) -> Self {
        match self {
            PanelFocus::Modes => PanelFocus::Presets,
            PanelFocus::Presets => PanelFocus::Controls,
            PanelFocus::Controls => PanelFocus::Modes,
        }
    }

    fn prev(self) -> Self {
        match self {
            PanelFocus::Modes => PanelFocus::Controls,
            PanelFocus::Presets => PanelFocus::Modes,
            PanelFocus::Controls => PanelFocus::Presets,
        }
    }
}

const CONTROL_COUNT: usize = 13;

struct AppState {
    focus: PanelFocus,
    mode_cursor: usize,
    preset_cursor: usize,
    control_cursor: usize,
    snapshot: Option<DaemonSnapshot>,
    config: Config,
    last_non_off_mode: LightMode,
    last_local_edit: Option<Instant>,
    status_toast: Option<(String, Color, Instant)>,
    started: Instant,
    should_quit: bool,
    stop_daemon_on_quit: bool,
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
            focus: PanelFocus::Modes,
            mode_cursor: mode_idx,
            preset_cursor: 0,
            control_cursor: 0,
            snapshot: None,
            config: cfg,
            last_non_off_mode: last_non_off,
            last_local_edit: None,
            status_toast: None,
            started: Instant::now(),
            should_quit: false,
            stop_daemon_on_quit: false,
        }
    }

    fn toast(&mut self, msg: impl Into<String>, color: Color) {
        self.status_toast = Some((msg.into(), color, Instant::now()));
    }

    fn poll_daemon(&mut self) {
        if let Ok(IpcResponse::State { snapshot }) = send_request(&IpcRequest::GetState) {
            let sync_config = self.snapshot.is_none()
                || self
                    .last_local_edit
                    .is_none_or(|t| t.elapsed() >= Duration::from_millis(450));

            if sync_config {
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

    fn select_mode(&mut self, mode: LightMode) {
        self.config.mode = mode;
        if let Some(idx) = LightMode::ALL.iter().position(|&m| m == mode) {
            self.mode_cursor = idx;
        }
        self.push_config(false);
        self.toast(format!("Mode -> {}", mode.label()), C_CYAN);
    }

    fn apply_preset(&mut self, idx: usize) {
        if let Some(p) = PRESETS.get(idx) {
            self.config.primary_color = p.primary;
            self.config.secondary_color = p.secondary;
            self.config.accent_color = p.accent;
            if matches!(self.config.mode, LightMode::Ambient | LightMode::Off | LightMode::Hardware) {
                self.config.mode = LightMode::Gradient;
                if let Some(mi) = LightMode::ALL.iter().position(|&m| m == LightMode::Gradient) {
                    self.mode_cursor = mi;
                }
            }
            self.push_config(false);
            self.toast(format!("Applied preset: {}", p.name), C_LILAC);
        }
    }

    fn adjust_control(&mut self, delta: i32) {
        let dir = delta.signum() as f32;
        match self.control_cursor {
            0 => self.config.brightness = (self.config.brightness + dir * 0.05).clamp(0.0, 1.0),
            1 => self.config.saturation = (self.config.saturation + dir * 0.10).clamp(0.2, 2.5),
            2 => self.config.smoothing = (self.config.smoothing + dir * 0.05).clamp(0.0, 0.95),
            3 => self.config.gamma = (self.config.gamma + dir * 0.10).clamp(1.0, 2.8),
            4 => self.config.speed = (self.config.speed + dir * 0.15).clamp(0.1, 4.0),
            5 => {
                let next = (self.config.fps as i32 + delta * 5).clamp(10, 60) as u32;
                self.config.fps = next;
            }
            6 => {
                self.config.region = if delta > 0 {
                    self.config.region.next()
                } else {
                    self.config.region.prev()
                };
            }
            7 => {
                self.config.primary_color = cycle_swatch(self.config.primary_color, delta);
            }
            8 => {
                self.config.secondary_color = cycle_swatch(self.config.secondary_color, delta);
            }
            9 => {
                self.config.audio_palette = if delta > 0 {
                    self.config.audio_palette.next()
                } else {
                    self.config.audio_palette.prev()
                };
            }
            10 => {
                self.config.audio_gain = (self.config.audio_gain + dir * 0.15).clamp(0.4, 3.0);
            }
            11 => {
                self.config.wave_rainbow = !self.config.wave_rainbow;
            }
            12 => {
                self.config.matugen_breathe = !self.config.matugen_breathe;
            }
            _ => {}
        }
        self.push_config(false);
    }

    fn handle_key(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        if modifiers.contains(KeyModifiers::CONTROL) && code == KeyCode::Char('c') {
            self.should_quit = true;
            return;
        }

        match code {
            KeyCode::Char('q') | KeyCode::Esc => {
                self.should_quit = true;
            }
            KeyCode::Char('Q') => {
                self.stop_daemon_on_quit = true;
                self.should_quit = true;
            }
            KeyCode::Tab => {
                self.focus = self.focus.next();
            }
            KeyCode::BackTab => {
                self.focus = self.focus.prev();
            }
            KeyCode::Char('1') => self.select_mode(LightMode::Ambient),
            KeyCode::Char('2') => self.select_mode(LightMode::Static),
            KeyCode::Char('3') => self.select_mode(LightMode::Gradient),
            KeyCode::Char('4') => self.select_mode(LightMode::Wave),
            KeyCode::Char('5') => self.select_mode(LightMode::Breathing),
            KeyCode::Char('6') => self.select_mode(LightMode::Matugen),
            KeyCode::Char('7') => self.select_mode(LightMode::Audio),
            KeyCode::Char('8') => self.select_mode(LightMode::Off),
            KeyCode::Char('9') => self.select_mode(LightMode::Hardware),
            KeyCode::Char(' ') => {
                if self.config.mode == LightMode::Off {
                    self.select_mode(self.last_non_off_mode);
                } else {
                    self.select_mode(LightMode::Off);
                }
            }
            KeyCode::Char('s') => {
                self.push_config(true);
            }
            KeyCode::Char('r') => {
                let _ = send_request(&IpcRequest::ReconnectHid);
                self.toast("Reconnecting HID keyboard...", C_AMBER);
            }
            KeyCode::Char('m') => {
                let _ = send_request(&IpcRequest::ReloadMatugen);
                self.toast("Reloaded Matugen wallpaper colors", C_LILAC);
            }
            KeyCode::Up | KeyCode::Char('k') => match self.focus {
                PanelFocus::Modes => {
                    self.mode_cursor = (self.mode_cursor + LightMode::ALL.len() - 1) % LightMode::ALL.len();
                }
                PanelFocus::Presets => {
                    self.preset_cursor = (self.preset_cursor + PRESETS.len() - 1) % PRESETS.len();
                }
                PanelFocus::Controls => {
                    self.control_cursor = (self.control_cursor + CONTROL_COUNT - 1) % CONTROL_COUNT;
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
                    self.control_cursor = (self.control_cursor + 1) % CONTROL_COUNT;
                }
            },
            KeyCode::Left | KeyCode::Char('h') => match self.focus {
                PanelFocus::Controls => self.adjust_control(-1),
                PanelFocus::Presets => self.focus = PanelFocus::Modes,
                PanelFocus::Modes => self.focus = PanelFocus::Controls,
            },
            KeyCode::Right | KeyCode::Char('l') => match self.focus {
                PanelFocus::Controls => self.adjust_control(1),
                PanelFocus::Modes => self.focus = PanelFocus::Presets,
                PanelFocus::Presets => self.focus = PanelFocus::Controls,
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

fn restore_terminal() {
    let _ = disable_raw_mode();
    let mut stdout = io::stdout();
    let _ = execute!(stdout, LeaveAlternateScreen, DisableMouseCapture, cursor::Show);
}

struct TerminalGuard;

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        restore_terminal();
    }
}

pub fn run_tui() -> Result<()> {
    // Auto-launch background daemon if not running yet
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

    let mut last_poll = Instant::now() - Duration::from_secs(1);

    let res = loop {
        if last_poll.elapsed() >= Duration::from_millis(55) {
            app.poll_daemon();
            last_poll = Instant::now();
        }

        if let Err(e) = terminal.draw(|f| draw_ui(f, &app)) {
            break Err(e.into());
        }

        if event::poll(Duration::from_millis(25))? {
            match event::read()? {
                Event::Key(k) if k.kind == KeyEventKind::Press => {
                    app.handle_key(k.code, k.modifiers);
                }
                Event::Mouse(m) => match m.kind {
                    MouseEventKind::ScrollUp => match app.focus {
                        PanelFocus::Controls => app.adjust_control(1),
                        _ => app.handle_key(KeyCode::Up, KeyModifiers::NONE),
                    },
                    MouseEventKind::ScrollDown => match app.focus {
                        PanelFocus::Controls => app.adjust_control(-1),
                        _ => app.handle_key(KeyCode::Down, KeyModifiers::NONE),
                    },
                    _ => {}
                },
                _ => {}
            }
        }

        if app.should_quit {
            break Ok(());
        }
    };

    drop(_guard);

    if app.stop_daemon_on_quit {
        let _ = send_request(&IpcRequest::Stop);
    }

    res
}

fn draw_ui(f: &mut Frame, app: &AppState) {
    let area = f.area();

    // Fill OLED pitch-black background
    f.render_widget(Clear, area);
    f.render_widget(Block::default().style(Style::default().bg(BG_OLED)), area);

    if area.width < 72 || area.height < 20 {
        let msg = Paragraph::new("Terminal too small (min 72x20)...")
            .style(Style::default().fg(C_WHITE).bg(BG_OLED))
            .alignment(Alignment::Center);
        f.render_widget(msg, area);
        return;
    }

    let outer = Layout::default()
        .direction(Direction::Vertical)
        .margin(1)
        .constraints([Constraint::Length(4), Constraint::Min(14)])
        .split(area);

    draw_header(f, outer[0], app);

    let body = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(55), Constraint::Percentage(45)])
        .split(outer[1]);

    // Left Bento Column: Keyboard Matrix (top) + Modes/Presets (bottom)
    let left_col = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(12), Constraint::Min(10)])
        .split(body[0]);

    // Right Bento Column: Live Controls (top) + Telemetry & Journal (bottom)
    let right_col = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(15), Constraint::Min(9)])
        .split(body[1]);

    draw_keyboard_matrix(f, left_col[0], app);
    draw_modes_and_presets(f, left_col[1], app);
    draw_controls(f, right_col[0], app);
    draw_telemetry_and_logs(f, right_col[1], app);
}

fn card_block<'a>(
    title: impl Into<String>,
    badge: impl Into<String>,
    title_color: Color,
    badge_color: Color,
    focused: bool,
) -> Block<'a> {
    let border_col = if focused { C_BORDER_ACTIVE } else { C_BORDER };
    Block::default()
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
        )
        .title(
            Line::from(vec![
                Span::styled(" ", Style::default().bg(BG_OLED)),
                Span::styled(badge.into(), Style::default().fg(badge_color)),
                Span::styled(" ", Style::default().bg(BG_OLED)),
            ])
            .alignment(Alignment::Right),
        )
}

fn draw_header(f: &mut Frame, area: Rect, app: &AppState) {
    let pulse = (app.started.elapsed().as_millis() / 500) % 2 == 0;
    let dot = if pulse { "●" } else { "○" };

    let (badge, badge_col, hw_span, mode_span, daemon_span) = if let Some(snap) = &app.snapshot {
        let badge = format!("{dot} LIVE · {:4.1} FPS", snap.actual_fps);
        let badge_col = if snap.hid_connected { C_MINT } else { C_AMBER };
        let hw = if snap.hid_connected {
            Span::styled(
                format!("◆ {} · {} ZONES", snap.hid_device_name, snap.lamp_count),
                Style::default().fg(C_MINT).add_modifier(Modifier::BOLD),
            )
        } else {
            #[cfg(windows)]
            let preview_hint =
                "▲ VIRTUAL PREVIEW (disable Dynamic Lighting or close Vantage/Toolkit)";
            #[cfg(not(windows))]
            let preview_hint =
                "▲ VIRTUAL PREVIEW (run `loq-ambience install-udev --apply` for hardware)";
            Span::styled(
                preview_hint,
                Style::default().fg(C_AMBER).add_modifier(Modifier::BOLD),
            )
        };
        let mode = Span::styled(
            format!("{} {}", snap.config.mode.icon(), snap.config.mode.label().to_uppercase()),
            Style::default().fg(C_CYAN).add_modifier(Modifier::BOLD),
        );
        let d = Span::styled(
            format!("PID {} · UP {}", snap.pid, format_uptime(snap.uptime_secs)),
            Style::default().fg(C_MUTED),
        );
        (badge, badge_col, hw, mode, d)
    } else {
        (
            "◌ CONNECTING".to_string(),
            C_CORAL,
            Span::styled("● Waiting for daemon...", Style::default().fg(C_CORAL)),
            Span::styled("—", Style::default().fg(C_DIM)),
            Span::styled("OFFLINE", Style::default().fg(C_DIM)),
        )
    };

    let block = card_block("󰌌 LOQ AMBIENCE", badge, C_CYAN, badge_col, false);
    let inner = block.inner(area);
    f.render_widget(block, area);

    let mut lines = Vec::new();
    lines.push(Line::from(vec![
        Span::raw(" "),
        hw_span,
        Span::styled("   │   ", Style::default().fg(C_BORDER)),
        mode_span,
        Span::styled("   │   ", Style::default().fg(C_BORDER)),
        daemon_span,
    ]));

    // Show toast message for 3 seconds if present, otherwise crisp keybind legend
    let toast_active = app
        .status_toast
        .as_ref()
        .filter(|(_, _, t)| t.elapsed() < Duration::from_secs(3));

    if let Some((msg, col, _)) = toast_active {
        lines.push(Line::from(vec![
            Span::styled(" ▸ ", Style::default().fg(*col).add_modifier(Modifier::BOLD)),
            Span::styled(msg.as_str(), Style::default().fg(*col).add_modifier(Modifier::BOLD)),
        ]));
    } else {
        lines.push(Line::from(vec![
            Span::styled(" [Tab]", Style::default().fg(C_PRIMARY)),
            Span::styled(" Panel  ", Style::default().fg(C_DIM)),
            Span::styled("[↑↓]", Style::default().fg(C_PRIMARY)),
            Span::styled(" Move  ", Style::default().fg(C_DIM)),
            Span::styled("[←→]", Style::default().fg(C_PRIMARY)),
            Span::styled(" Adjust  ", Style::default().fg(C_DIM)),
            Span::styled("[1-9]", Style::default().fg(C_PRIMARY)),
            Span::styled(" Mode  ", Style::default().fg(C_DIM)),
            Span::styled("[Space]", Style::default().fg(C_PRIMARY)),
            Span::styled(" Toggle  ", Style::default().fg(C_DIM)),
            Span::styled("[s]", Style::default().fg(C_MINT)),
            Span::styled(" Save  ", Style::default().fg(C_DIM)),
            Span::styled("[r]", Style::default().fg(C_AMBER)),
            Span::styled(" HID  ", Style::default().fg(C_DIM)),
            Span::styled("[q]", Style::default().fg(C_LILAC)),
            Span::styled(" Detach  ", Style::default().fg(C_DIM)),
            Span::styled("[Q]", Style::default().fg(C_CORAL)),
            Span::styled(" Stop", Style::default().fg(C_DIM)),
        ]));
    }

    f.render_widget(Paragraph::new(lines).style(Style::default().bg(BG_OLED)), inner);
}

fn draw_keyboard_matrix(f: &mut Frame, area: Rect, app: &AppState) {
    let (zones, avg_hex, badge) = if let Some(snap) = &app.snapshot {
        let colors = &snap.zone_colors;
        let avg = average_rgb(colors);
        let badge = format!("{} ZONES · AVG {}", snap.lamp_count, avg.to_hex().to_uppercase());
        (colors.as_slice(), avg, badge)
    } else {
        (&[][..], Rgb::BLACK, "NO SIGNAL".to_string())
    };

    let block = card_block("󰌌 LIVE KEYBOARD MATRIX", badge, C_PRIMARY, C_MUTED, false);
    let inner = block.inner(area);
    f.render_widget(block, area);

    if app.config.mode == LightMode::Hardware {
        let msg = Paragraph::new(vec![
            Line::raw(""),
            Line::from(Span::styled(
                "󰌌  FIRMWARE AUTONOMOUS MODE ACTIVE",
                Style::default().fg(C_CYAN).add_modifier(Modifier::BOLD),
            )),
            Line::raw(""),
            Line::from(Span::styled(
                "Lenovo built-in Fn+Space hardware lighting has control.",
                Style::default().fg(C_MUTED),
            )),
            Line::from(Span::styled(
                "Select any software mode (1-7) to take real-time control.",
                Style::default().fg(C_DIM),
            )),
        ])
        .alignment(Alignment::Center)
        .style(Style::default().bg(BG_OLED));
        f.render_widget(msg, inner);
        return;
    }

    let zone_count = app
        .snapshot
        .as_ref()
        .map(|s| s.lamp_count)
        .unwrap_or_else(|| zones.len().max(24));

    let mut lines: Vec<Line> = Vec::new();
    let avail_w = inner.width as usize;

    let pad_str = if zone_count == 4 {
        // Dedicated 4-Zone Keyboard Matrix (e.g. Lenovo LOQ 15IRX9 / Legion ITE 8295)
        let cols = 4usize;
        let cell_w = ((avail_w.saturating_sub(6)) / cols).clamp(8, 18);
        let gap = 1usize;
        let total_row_w = cols * cell_w + (cols - 1) * gap;
        let pad_left = avail_w.saturating_sub(total_row_w) / 2;
        let pad = " ".repeat(pad_left);

        let zone_rows = [
            ["ZONE 1", "ZONE 2", "ZONE 3", "ZONE 4"],
            ["ESC · F1-F4", "F5-F9 · 5-8", "F10 · BKSP", "NUM · 7 8 9"],
            ["TAB · Q W E R", "T Y U I · G H", "O P · ENTER", "4 5 6 · +"],
            ["CTRL · Z X C", "SPACE · V B N", "SHIFT · ARW", "1 2 3 · 0"],
        ];

        lines.push(Line::raw(""));
        for (r, row_labels) in zone_rows.iter().enumerate() {
            let mut spans = vec![Span::raw(pad.clone())];
            for (c, &lbl) in row_labels.iter().enumerate() {
                let rgb = zones.get(c).copied().unwrap_or(Rgb::BLACK);
                let bg = Color::Rgb(rgb.r, rgb.g, rgb.b);
                let fg = if rgb.luma() > 0.52 {
                    Color::Rgb(12, 14, 18)
                } else {
                    Color::Rgb(245, 248, 255)
                };
                let trimmed: String = lbl.chars().take(cell_w.saturating_sub(2)).collect();
                let text_pad = cell_w.saturating_sub(trimmed.chars().count());
                let lp = text_pad / 2;
                let rp = text_pad - lp;
                let cell = format!("{}{}{}", " ".repeat(lp), trimmed, " ".repeat(rp));
                let style = if r == 0 {
                    Style::default().fg(fg).bg(bg).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(fg).bg(bg)
                };
                spans.push(Span::styled(cell, style));
                if c + 1 < cols {
                    spans.push(Span::raw(" "));
                }
            }
            lines.push(Line::from(spans));
        }

        // Bottom glow bevel + per-zone hex readout
        let mut bar_spans = vec![Span::raw(pad.clone())];
        let mut hex_spans = vec![Span::raw(pad.clone())];
        for c in 0..cols {
            let rgb = zones.get(c).copied().unwrap_or(Rgb::BLACK);
            let bar_col = Color::Rgb(
                (rgb.r as f32 * 0.65) as u8,
                (rgb.g as f32 * 0.65) as u8,
                (rgb.b as f32 * 0.65) as u8,
            );
            bar_spans.push(Span::styled(
                "▀".repeat(cell_w),
                Style::default().fg(bar_col).bg(BG_OLED),
            ));
            let hex = rgb.to_hex().to_uppercase();
            let text_pad = cell_w.saturating_sub(hex.len());
            let lp = text_pad / 2;
            let rp = text_pad - lp;
            hex_spans.push(Span::styled(
                format!("{}{}{}", " ".repeat(lp), hex, " ".repeat(rp)),
                Style::default().fg(C_MUTED).bg(BG_OLED),
            ));
            if c + 1 < cols {
                bar_spans.push(Span::raw(" "));
                hex_spans.push(Span::raw(" "));
            }
        }
        lines.push(Line::from(bar_spans));
        lines.push(Line::from(hex_spans));
        if inner.height as usize > lines.len() + 1 {
            lines.push(Line::raw(""));
        }
        pad
    } else {
        let (cols, rows) = if zone_count == 24 {
            (6usize, 4usize)
        } else {
            let c = if zone_count <= 4 {
                zone_count.max(1)
            } else if zone_count <= 12 {
                6
            } else {
                (zone_count as f32).sqrt().ceil() as usize
            };
            let r = zone_count.div_ceil(c).clamp(1, 4);
            (c, r)
        };

        // Render glowing rows of keyboard zones, centered cleanly inside the card
        let cell_w = ((avail_w.saturating_sub(4)) / cols).clamp(5, 11);
        let gap = 1usize;
        let total_row_w = cols * cell_w + (cols - 1) * gap;
        let pad_left = avail_w.saturating_sub(total_row_w) / 2;
        let pad = " ".repeat(pad_left);

        let key_labels = [
            ["ESC·F", "F4·F7", "F8·F11", "PRTSCR", "NUM", "MEDIA"],
            ["TAB·Q", "W·E·R", "T·Y·U", "I·O·P", "BKSP", "7·8·9"],
            ["CAPS", "A·S·D", "F·G·H", "J·K·L", "ENTER", "4·5·6"],
            ["SHIFT", "Z·X·C", "SPACE", "V·B·N", "ARROWS", "1·2·3"],
        ];

        for r in 0..rows {
            let mut top_spans = vec![Span::raw(pad.clone())];
            let mut bot_spans = vec![Span::raw(pad.clone())];

            for c in 0..cols {
                let idx = r * cols + c;
                if idx >= zone_count {
                    break;
                }
                let rgb = zones.get(idx).copied().unwrap_or(Rgb::BLACK);
                let bg = Color::Rgb(rgb.r, rgb.g, rgb.b);
                let fg = if rgb.luma() > 0.52 {
                    Color::Rgb(12, 14, 18)
                } else {
                    Color::Rgb(245, 248, 255)
                };

                let dyn_lbl;
                let lbl = if zone_count == 24 {
                    if let Some(&fixed) = key_labels.get(r).and_then(|row| row.get(c)) {
                        fixed
                    } else {
                        dyn_lbl = format!("Z{:02}", idx + 1);
                        &dyn_lbl
                    }
                } else {
                    dyn_lbl = format!("Z{:02}", idx + 1);
                    &dyn_lbl
                };
                let trimmed: String = lbl.chars().take(cell_w.saturating_sub(2)).collect();
                let text_pad = cell_w.saturating_sub(trimmed.chars().count());
                let lp = text_pad / 2;
                let rp = text_pad - lp;
                let label_cell = format!("{}{}{}", " ".repeat(lp), trimmed, " ".repeat(rp));

                top_spans.push(Span::styled(
                    label_cell,
                    Style::default().fg(fg).bg(bg).add_modifier(Modifier::BOLD),
                ));

                let bar_col = Color::Rgb(
                    (rgb.r as f32 * 0.65) as u8,
                    (rgb.g as f32 * 0.65) as u8,
                    (rgb.b as f32 * 0.65) as u8,
                );
                bot_spans.push(Span::styled(
                    "▀".repeat(cell_w),
                    Style::default().fg(bar_col).bg(BG_OLED),
                ));

                if c + 1 < cols {
                    top_spans.push(Span::raw(" "));
                    bot_spans.push(Span::raw(" "));
                }
            }
            lines.push(Line::from(top_spans));
            lines.push(Line::from(bot_spans));
        }
        pad
    };

    // Footer glow bar inside matrix card
    if inner.height as usize > lines.len() {
        let avg_col = Color::Rgb(avg_hex.r, avg_hex.g, avg_hex.b);
        lines.push(Line::from(vec![
            Span::raw(pad_str),
            Span::styled("██ ", Style::default().fg(avg_col)),
            Span::styled(
                format!(
                    "{}  ·  Brightness {:3.0}%  ·  {}",
                    app.config.mode.description(),
                    app.config.brightness * 100.0,
                    avg_hex.to_hex().to_uppercase()
                ),
                Style::default().fg(C_MUTED),
            ),
        ]));
    }

    f.render_widget(Paragraph::new(lines).style(Style::default().bg(BG_OLED)), inner);
}

fn draw_modes_and_presets(f: &mut Frame, area: Rect, app: &AppState) {
    let chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(58), Constraint::Percentage(42)])
        .split(area);

    // Modes Card
    let modes_focused = app.focus == PanelFocus::Modes;
    let modes_block = card_block(
        "󰐊 MODES",
        if modes_focused { "ACTIVE" } else { "1-9" },
        C_PRIMARY,
        if modes_focused { C_CYAN } else { C_DIM },
        modes_focused,
    );
    let modes_inner = modes_block.inner(chunks[0]);
    f.render_widget(modes_block, chunks[0]);

    let mut mode_lines = Vec::new();
    for (idx, &mode) in LightMode::ALL.iter().enumerate() {
        let is_active = app.config.mode == mode;
        let is_selected = modes_focused && app.mode_cursor == idx;

        let cursor = if is_selected { "▸ " } else { "  " };
        let status_dot = if is_active { "● " } else { "  " };
        let num = format!("[{}] ", idx + 1);

        let name_style = if is_selected {
            Style::default().fg(C_WHITE).add_modifier(Modifier::BOLD)
        } else if is_active {
            Style::default().fg(C_CYAN).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(C_TEXT)
        };

        mode_lines.push(Line::from(vec![
            Span::styled(cursor, Style::default().fg(C_MINT).add_modifier(Modifier::BOLD)),
            Span::styled(num, Style::default().fg(C_DIM)),
            Span::styled(
                status_dot,
                Style::default().fg(if is_active { C_MINT } else { C_DIM }),
            ),
            Span::styled(format!("{} ", mode.icon()), Style::default().fg(C_LILAC)),
            Span::styled(mode.label(), name_style),
        ]));
    }
    f.render_widget(
        Paragraph::new(mode_lines).style(Style::default().bg(BG_OLED)),
        modes_inner,
    );

    // Presets Card
    let presets_focused = app.focus == PanelFocus::Presets;
    let presets_block = card_block(
        "󰏘 PRESETS",
        if presets_focused { "ENTER" } else { "PALETTE" },
        C_LILAC,
        if presets_focused { C_PINK } else { C_DIM },
        presets_focused,
    );
    let presets_inner = presets_block.inner(chunks[1]);
    f.render_widget(presets_block, chunks[1]);

    let mut preset_lines = Vec::new();
    for (idx, p) in PRESETS.iter().enumerate() {
        let is_selected = presets_focused && app.preset_cursor == idx;
        let cursor = if is_selected { "▸ " } else { "  " };
        let name_style = if is_selected {
            Style::default().fg(C_WHITE).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(C_TEXT)
        };

        preset_lines.push(Line::from(vec![
            Span::styled(cursor, Style::default().fg(C_PINK).add_modifier(Modifier::BOLD)),
            Span::styled("●", Style::default().fg(Color::Rgb(p.primary.r, p.primary.g, p.primary.b))),
            Span::styled("●", Style::default().fg(Color::Rgb(p.secondary.r, p.secondary.g, p.secondary.b))),
            Span::styled("● ", Style::default().fg(Color::Rgb(p.accent.r, p.accent.g, p.accent.b))),
            Span::styled(p.name, name_style),
        ]));
    }
    f.render_widget(
        Paragraph::new(preset_lines).style(Style::default().bg(BG_OLED)),
        presets_inner,
    );
}

fn draw_controls(f: &mut Frame, area: Rect, app: &AppState) {
    let focused = app.focus == PanelFocus::Controls;
    let block = card_block(
        "󰒓 LIVE CONTROLS",
        if focused { "← / → ADJUST" } else { "TUNING" },
        C_CYAN,
        if focused { C_MINT } else { C_DIM },
        focused,
    );
    let inner = block.inner(area);
    f.render_widget(block, area);

    let cfg = &app.config;
    let bar_w = (inner.width as usize).saturating_sub(28).clamp(8, 20);

    let rows: Vec<Line> = vec![
        slider_row(
            0,
            focused && app.control_cursor == 0,
            "Brightness",
            cfg.brightness,
            bar_w,
            format!("{:3.0}%", cfg.brightness * 100.0),
            C_CYAN,
        ),
        slider_row(
            1,
            focused && app.control_cursor == 1,
            "Saturation",
            (cfg.saturation - 0.2) / 2.3,
            bar_w,
            format!("{:.2}x", cfg.saturation),
            C_PINK,
        ),
        slider_row(
            2,
            focused && app.control_cursor == 2,
            "Smoothing",
            cfg.smoothing / 0.95,
            bar_w,
            format!("{:3.0}%", cfg.smoothing * 100.0),
            C_LILAC,
        ),
        slider_row(
            3,
            focused && app.control_cursor == 3,
            "LED Gamma",
            (cfg.gamma - 1.0) / 1.8,
            bar_w,
            format!("{:.2}", cfg.gamma),
            C_PRIMARY,
        ),
        slider_row(
            4,
            focused && app.control_cursor == 4,
            "Anim Speed",
            (cfg.speed - 0.1) / 3.9,
            bar_w,
            format!("{:.2}x", cfg.speed),
            C_MINT,
        ),
        slider_row(
            5,
            focused && app.control_cursor == 5,
            "Target FPS",
            (cfg.fps as f32 - 10.0) / 50.0,
            bar_w,
            format!("{} fps", cfg.fps),
            C_AMBER,
        ),
        choice_row(
            focused && app.control_cursor == 6,
            "Aura Region",
            cfg.region.label(),
            C_CYAN,
        ),
        color_row(
            focused && app.control_cursor == 7,
            "Primary",
            cfg.primary_color,
        ),
        color_row(
            focused && app.control_cursor == 8,
            "Secondary",
            cfg.secondary_color,
        ),
        choice_row(
            focused && app.control_cursor == 9,
            "Audio Theme",
            cfg.audio_palette.label(),
            C_LILAC,
        ),
        slider_row(
            10,
            focused && app.control_cursor == 10,
            "Audio Gain",
            (cfg.audio_gain - 0.4) / 2.6,
            bar_w,
            format!("{:.2}x", cfg.audio_gain),
            C_PINK,
        ),
        choice_row(
            focused && app.control_cursor == 11,
            "Wave Style",
            if cfg.wave_rainbow { "Full Rainbow" } else { "Dual Palette" },
            C_PINK,
        ),
        choice_row(
            focused && app.control_cursor == 12,
            "Matugen Glow",
            if cfg.matugen_breathe { "Breathing ON" } else { "Static Lock" },
            C_MINT,
        ),
    ];

    f.render_widget(Paragraph::new(rows).style(Style::default().bg(BG_OLED)), inner);
}

fn slider_row<'a>(
    _idx: usize,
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
        Span::styled("●", Style::default().fg(if selected { C_WHITE } else { accent })),
        Span::styled("─".repeat(empty), Style::default().fg(C_BORDER)),
        Span::raw(" "),
        Span::styled(
            format!("{val_text:>7}"),
            Style::default().fg(if selected { C_WHITE } else { C_MUTED }),
        ),
    ])
}

fn choice_row<'a>(selected: bool, label: &'a str, value: &'a str, accent: Color) -> Line<'a> {
    let cursor = if selected { "▸ " } else { "  " };
    let lbl_style = if selected {
        Style::default().fg(C_WHITE).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(C_TEXT)
    };
    Line::from(vec![
        Span::styled(cursor, Style::default().fg(accent).add_modifier(Modifier::BOLD)),
        Span::styled(format!("{label:<13}"), lbl_style),
        Span::styled("◀ ", Style::default().fg(if selected { accent } else { C_DIM })),
        Span::styled(
            value,
            Style::default()
                .fg(if selected { C_WHITE } else { accent })
                .add_modifier(if selected { Modifier::BOLD } else { Modifier::empty() }),
        ),
        Span::styled(" ▶", Style::default().fg(if selected { accent } else { C_DIM })),
    ])
}

fn color_row<'a>(selected: bool, label: &'a str, rgb: Rgb) -> Line<'a> {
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
        Span::styled("◀ ", Style::default().fg(if selected { C_WHITE } else { C_DIM })),
        Span::styled("████", Style::default().fg(swatch)),
        Span::styled(
            format!(" {} ", rgb.to_hex().to_uppercase()),
            Style::default().fg(if selected { C_WHITE } else { C_MUTED }),
        ),
        Span::styled("▶", Style::default().fg(if selected { C_WHITE } else { C_DIM })),
    ])
}

fn draw_telemetry_and_logs(f: &mut Frame, area: Rect, app: &AppState) {
    let (title, badge, badge_col) = match app.config.mode {
        LightMode::Audio => {
            let active = app.snapshot.as_ref().map(|s| s.audio_active).unwrap_or(false);
            (
                "󰎈 AUDIO SPECTRUM & LOG",
                if active { "● ACTIVE" } else { "◌ AMBIENT" },
                if active { C_PINK } else { C_DIM },
            )
        }
        LightMode::Ambient => {
            let ok = app.snapshot.as_ref().map(|s| s.capture_ok).unwrap_or(false);
            let txt = if ok { "● LIVE CAPTURE" } else { "▲ STANDBY" };
            (
                "󰍹 SCREEN AURA & LOG",
                txt,
                if ok { C_MINT } else { C_AMBER },
            )
        }
        LightMode::Matugen => ("󰸉 MATUGEN PALETTE & LOG", "[m] RELOAD", C_LILAC),
        _ => ("󰞌 LIVE TELEMETRY & LOG", "DAEMON", C_PRIMARY),
    };

    let block = card_block(title, badge, C_LILAC, badge_col, false);
    let inner = block.inner(area);
    f.render_widget(block, area);

    let mut lines: Vec<Line> = Vec::new();
    let w = inner.width as usize;

    // Top Visualizer Strip (2-3 rows depending on mode)
    match app.config.mode {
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
                Span::styled("  45 Hz", Style::default().fg(C_DIM)),
                Span::raw(" ".repeat(n_cols.saturating_sub(14))),
                Span::styled("14 kHz", Style::default().fg(C_DIM)),
            ]));
        }
        LightMode::Ambient => {
            let strip = app
                .snapshot
                .as_ref()
                .map(|s| s.screen_strip.as_slice())
                .unwrap_or(&[]);
            let mut spans = vec![Span::raw(" ")];
            let block_w = ((w.saturating_sub(2)) / strip.len().max(1)).max(1);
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
                Span::styled(" Capture: ", Style::default().fg(C_DIM)),
                Span::styled(cap_txt, Style::default().fg(C_CYAN)),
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
                Some(s) => format!(" Synced: {s}"),
                None => {
                    #[cfg(windows)]
                    {
                        " Synced: Windows DWM Accent (or %APPDATA%\\loq-ambience\\colors.json)"
                            .to_string()
                    }
                    #[cfg(not(windows))]
                    {
                        " Auto-syncs Matugen / pywal / wallust / Hyprland colors".to_string()
                    }
                }
            };
            lines.push(Line::from(Span::styled(src_line, Style::default().fg(C_DIM))));
        }
        _ => {
            let stops = [
                app.config.primary_color,
                app.config.secondary_color,
                app.config.accent_color,
            ];
            let n = w.saturating_sub(2).max(1);
            let mut spans = vec![Span::raw(" ")];
            for i in 0..n {
                let c = Rgb::sample_gradient(&stops, i as f32 / n as f32);
                spans.push(Span::styled(
                    "▀",
                    Style::default().fg(Color::Rgb(c.r, c.g, c.b)),
                ));
            }
            lines.push(Line::from(spans));
        }
    }

    // Subtle divider
    lines.push(Line::from(Span::styled(
        "─".repeat(w),
        Style::default().fg(C_BORDER),
    )));

    // Daemon event journal (same semantic glyph style as live-desktop-dashboard)
    let log_slots = (inner.height as usize).saturating_sub(lines.len());
    if let Some(snap) = &app.snapshot {
        let start = snap.logs.len().saturating_sub(log_slots);
        let slice = &snap.logs[start..];
        for (i, entry) in slice.iter().enumerate() {
            let is_newest = i + 1 == slice.len();
            let (glyph, gcol) = match entry.level.as_str() {
                "ERR" => ("●", C_CORAL),
                "WARN" => ("▲", C_AMBER),
                "OK" => ("◆", C_MINT),
                _ => (if is_newest { "▸" } else { "·" }, if is_newest { C_CYAN } else { C_DIM }),
            };
            let max_msg = w.saturating_sub(12);
            let mut msg = entry.message.clone();
            if msg.chars().count() > max_msg {
                msg = msg.chars().take(max_msg.saturating_sub(1)).collect::<String>() + "…";
            }
            lines.push(Line::from(vec![
                Span::styled(format!("{} ", entry.ts), Style::default().fg(C_DIM)),
                Span::styled(format!("{glyph} "), Style::default().fg(gcol)),
                Span::styled(
                    msg,
                    Style::default()
                        .fg(if is_newest { C_WHITE } else { C_TEXT })
                        .add_modifier(if is_newest { Modifier::BOLD } else { Modifier::empty() }),
                ),
            ]));
        }
    }

    f.render_widget(Paragraph::new(lines).style(Style::default().bg(BG_OLED)), inner);
}

fn average_rgb(colors: &[Rgb]) -> Rgb {
    if colors.is_empty() {
        return Rgb::BLACK;
    }
    let (mut r, mut g, mut b) = (0u64, 0u64, 0u64);
    for c in colors {
        r += c.r as u64;
        g += c.g as u64;
        b += c.b as u64;
    }
    let n = colors.len() as u64;
    Rgb::new((r / n) as u8, (g / n) as u8, (b / n) as u8)
}

fn format_uptime(secs: u64) -> String {
    let hrs = secs / 3600;
    let mins = (secs % 3600) / 60;
    let s = secs % 60;
    if hrs > 0 {
        format!("{hrs}h {mins:02}m")
    } else if mins > 0 {
        format!("{mins}m {s:02}s")
    } else {
        format!("{s}s")
    }
}
