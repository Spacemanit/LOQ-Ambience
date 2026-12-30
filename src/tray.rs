use crate::config::{LightMode, UpdateInfo};
use std::sync::{atomic::AtomicBool, Arc};

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone)]
pub struct TraySnapshot {
    pub mode: LightMode,
    pub brightness: f32,
    pub hid_connected: bool,
    pub device_name: String,
    pub update_available: Option<UpdateInfo>,
}

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, Copy)]
pub enum TrayAction {
    SetMode(LightMode),
    SetBrightness(f32),
    ToggleLeds,
    ReconnectHid,
    Quit,
}

#[cfg(not(windows))]
pub struct TrayHandle;

#[cfg(not(windows))]
impl TrayHandle {
    pub fn start<S, A>(_: Arc<AtomicBool>, _: S, _: A) -> Option<Self>
    where
        S: Fn() -> TraySnapshot + Send + 'static,
        A: Fn(TrayAction) + Send + 'static,
    {
        None
    }

    pub fn stop(self) {}
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn build_tray_icon_rgba() -> Vec<u8> {
    let mut pixels = Vec::with_capacity(32 * 32 * 4);
    for y in 0..32 {
        for x in 0..32 {
            let dx = ((x as f32 - 15.5).abs() - 8.0).max(0.0);
            let dy = ((y as f32 - 15.5).abs() - 8.0).max(0.0);
            let alpha = (8.0 - dx.hypot(dy)).clamp(0.0, 1.0);
            // Four backlit key columns, with a two-pixel gap between rows.
            let key_x = ((x as f32 - 6.5) / 6.0).round().clamp(0.0, 3.0);
            let key_y = ((y as f32 - 9.5) / 6.0).round().clamp(0.0, 2.0);
            let u = (x as f32 - 6.5 - key_x * 6.0).abs();
            let v = (y as f32 - 9.5 - key_y * 6.0).abs();
            let distance = (u - 1.0).max(0.0).hypot((v - 1.0).max(0.0));
            let glow = (1.6 - distance)
                .clamp(0.0, 1.0)
                .max(0.38 * (-0.58 * distance).exp());
            let t = x as f32 / 31.0;
            for (base, color) in [
                (10.0, 20.0 + 216.0 * t),
                (12.0, 255.0 - 108.0 * t),
                (22.0, 255.0),
            ] {
                pixels.push((base + glow * (color - base)) as u8);
            }
            pixels.push((alpha * 255.0) as u8);
        }
    }
    pixels
}

#[cfg(windows)]
pub use platform::{set_autostart_enabled, TrayHandle};

#[cfg(windows)]
mod platform {
    use super::{build_tray_icon_rgba, Arc, AtomicBool, LightMode, TrayAction, TraySnapshot};
    use anyhow::Result;
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    use std::sync::{atomic::Ordering, mpsc};
    use std::thread;
    use std::time::{Duration, Instant};
    use tray_icon::{
        menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu},
        Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent,
    };
    use windows::{
        core::{w, PCWSTR},
        Win32::{
            Foundation::{ERROR_FILE_NOT_FOUND, LPARAM, WPARAM},
            System::{Registry::*, Threading::GetCurrentThreadId},
            UI::WindowsAndMessaging::*,
        },
    };

    const RUN: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
    const VALUE: PCWSTR = w!("LOQAmbience");

    pub fn is_autostart_enabled() -> bool {
        let mut size = 0;
        unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                RUN,
                VALUE,
                RRF_RT_REG_SZ,
                None,
                None,
                Some(&mut size),
            )
            .is_ok()
                && size > 2
        }
    }

    pub fn set_autostart_enabled(enable: bool) -> Result<()> {
        let data = if enable {
            let exe = std::env::current_exe()?;
            format!("\"{}\" daemon", exe.display())
                .encode_utf16()
                .chain([0])
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let mut key = HKEY::default();
        unsafe {
            RegOpenKeyExW(HKEY_CURRENT_USER, RUN, None, KEY_SET_VALUE, &mut key).ok()?;
            let status = if enable {
                RegSetValueExW(key, VALUE, None, REG_SZ, Some(&data))
            } else {
                RegDeleteValueW(key, VALUE)
            };
            let _ = RegCloseKey(key);
            if enable || status != ERROR_FILE_NOT_FOUND {
                status.ok()?;
            }
        }
        Ok(())
    }

    fn launch_tui_window() {
        launch_console_subcommand("LOQ Ambience", &["tui"]);
    }

    fn launch_update_window() {
        launch_console_subcommand("LOQ Ambience Update", &["update", "--wait"]);
    }

    fn launch_console_subcommand(title: &str, args: &[&str]) {
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        if Command::new("wt.exe")
            .args(["--title", title])
            .arg(&exe)
            .args(args)
            .spawn()
            .is_err()
        {
            let _ = Command::new(exe)
                .args(args)
                .creation_flags(0x0000_0010)
                .spawn();
        }
    }

    pub struct TrayHandle {
        id: u32,
        thread: thread::JoinHandle<()>,
    }

    impl TrayHandle {
        pub fn start<S, A>(running: Arc<AtomicBool>, get_state: S, on_action: A) -> Option<Self>
        where
            S: Fn() -> TraySnapshot + Send + 'static,
            A: Fn(TrayAction) + Send + 'static,
        {
            let (ready, rx) = mpsc::channel();
            let thread = thread::Builder::new()
                .name("loq-tray".into())
                .spawn(move || {
                    if let Err(error) = run(&running, get_state, on_action, ready) {
                        eprintln!("Cannot initialize system tray: {error}");
                    }
                })
                .ok()?;
            let id = rx.recv().ok()?;
            Some(Self { id, thread })
        }

        pub fn stop(self) {
            if !self.thread.is_finished() {
                unsafe {
                    let _ = PostThreadMessageW(self.id, WM_QUIT, WPARAM(0), LPARAM(0));
                }
            }
            let _ = self.thread.join();
        }
    }

    fn run(
        running: &AtomicBool,
        get_state: impl Fn() -> TraySnapshot,
        on_action: impl Fn(TrayAction),
        ready: mpsc::Sender<u32>,
    ) -> Result<()> {
        let open = MenuItem::new("Open Bento TUI", true, None);
        let modes = Submenu::new("Mode", true);
        let brightness = Submenu::new("Brightness", true);
        let mut choices = Vec::new();
        for &mode in LightMode::ALL {
            let item = CheckMenuItem::new(mode.label(), true, false, None);
            modes.append(&item)?;
            choices.push((item, TrayAction::SetMode(mode)));
        }
        for percent in [25, 50, 75, 100] {
            let item = CheckMenuItem::new(format!("{percent}%"), true, false, None);
            brightness.append(&item)?;
            choices.push((item, TrayAction::SetBrightness(percent as f32 / 100.0)));
        }
        let toggle = MenuItem::new("Toggle LEDs (On/Off)", true, None);
        let reconnect = MenuItem::new("Reconnect Keyboard", true, None);
        let autostart =
            CheckMenuItem::new("Start with Windows", true, is_autostart_enabled(), None);
        let update_item = MenuItem::new("Check for Updates...", true, None);
        let quit = MenuItem::new("Quit (Restore Firmware)", true, None);
        let menu = Menu::with_items(&[
            &open,
            &PredefinedMenuItem::separator(),
            &modes,
            &brightness,
            &toggle,
            &reconnect,
            &autostart,
            &update_item,
            &PredefinedMenuItem::separator(),
            &quit,
        ])?;
        let icon = Icon::from_rgba(build_tray_icon_rgba(), 32, 32)?;
        let tray = TrayIconBuilder::new()
            .with_tooltip("LOQ Ambience")
            .with_icon(icon)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()?;
        let mut msg = MSG::default();
        unsafe {
            // Ensure PostThreadMessageW has a queue before publishing the ID.
            let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
            ready.send(GetCurrentThreadId())?;
        }
        let mut refresh = Instant::now();
        let mut last_open: Option<Instant> = None;
        let mut last_update_ver: Option<String> = None;
        'pump: while running.load(Ordering::Relaxed) {
            unsafe {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    if msg.message == WM_QUIT {
                        break 'pump;
                    }
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            while let Ok(event) = TrayIconEvent::receiver().try_recv() {
                if matches!(
                    event,
                    TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } | TrayIconEvent::DoubleClick {
                        button: MouseButton::Left,
                        ..
                    }
                ) && last_open.is_none_or(|at| at.elapsed() > Duration::from_millis(500))
                {
                    last_open = Some(Instant::now());
                    launch_tui_window();
                }
            }
            while let Ok(event) = MenuEvent::receiver().try_recv() {
                let id = event.id();
                if id == open.id() {
                    launch_tui_window();
                } else if id == toggle.id() {
                    on_action(TrayAction::ToggleLeds);
                } else if id == reconnect.id() {
                    on_action(TrayAction::ReconnectHid);
                } else if id == update_item.id() {
                    launch_update_window();
                } else if id == quit.id() {
                    on_action(TrayAction::Quit);
                    break 'pump;
                } else if id == autostart.id() {
                    if let Err(error) = set_autostart_enabled(autostart.is_checked()) {
                        eprintln!("Cannot change autostart: {error}");
                        autostart.set_checked(is_autostart_enabled());
                    }
                } else if let Some((_, action)) = choices.iter().find(|(item, _)| item.id() == id) {
                    on_action(*action);
                }
                refresh = Instant::now();
            }
            if Instant::now() >= refresh {
                let state = get_state();
                for (item, action) in &choices {
                    let checked = match action {
                        TrayAction::SetMode(mode) => *mode == state.mode,
                        TrayAction::SetBrightness(value) => {
                            (state.brightness - value).abs() < 0.005
                        }
                        _ => false,
                    };
                    if item.is_checked() != checked {
                        item.set_checked(checked);
                    }
                }
                let update_ver = state
                    .update_available
                    .as_ref()
                    .map(|u| u.latest_version.clone());
                if update_ver != last_update_ver {
                    let label = match &update_ver {
                        Some(v) => format!("Update Available (v{v})..."),
                        None => "Check for Updates...".to_string(),
                    };
                    update_item.set_text(label);
                    last_update_ver = update_ver;
                }
                let device = if state.hid_connected {
                    &state.device_name
                } else {
                    "Keyboard disconnected"
                };
                let tooltip = format!(
                    "LOQ Ambience — {} ({:.0}%)\n{:.48}",
                    state.mode.label(),
                    state.brightness * 100.0,
                    device
                );
                let _ = tray.set_tooltip(Some(tooltip));
                refresh = Instant::now() + Duration::from_millis(500);
            }
            unsafe {
                let _ = MsgWaitForMultipleObjects(None, false, 150, QS_ALLINPUT);
            }
        }
        drop(tray);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_has_visible_keys_and_transparent_corners() {
        let pixels = build_tray_icon_rgba();
        assert_eq!(pixels.len(), 32 * 32 * 4);
        assert_eq!(pixels[3], 0);
        assert!(pixels
            .as_chunks::<4>()
            .0
            .iter()
            .any(|p| p[3] == 255 && p[2] > 220 && p[1] > 120));
    }
}
