use crate::audio::AudioAnalyzer;
use crate::capture::ScreenCapturer;
use crate::color::Rgb;
use crate::config::{Config, DaemonSnapshot, LampPos, LightMode, LogEntry, UpdateInfo};
use crate::effects::EffectsEngine;
use crate::hid::{default_preview_layout, KeyboardDevice};
use crate::ipc::{daemon_is_running, spawn_detached_daemon, IpcRequest, IpcResponse, IpcServer};
use crate::matugen::MatugenTheme;
use crate::tray::{TrayAction, TrayHandle, TraySnapshot};
use crate::updater;
use anyhow::{bail, Result};
use chrono::Local;
use std::collections::VecDeque;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::thread;
use std::time::{Duration, Instant};

struct SharedState {
    config: Config,
    last_non_off_mode: LightMode,
    hid_connected: bool,
    hid_device_name: String,
    hid_protocol: String,
    hid_path: String,
    hid_error: Option<String>,
    lamps: Vec<LampPos>,
    zone_colors: Vec<Rgb>,
    actual_fps: f32,
    capture_ok: bool,
    capture_status: String,
    screen_strip: Vec<Rgb>,
    audio_bars: Vec<f32>,
    audio_peaks: Vec<f32>,
    audio_active: bool,
    matugen_colors: Vec<(String, Rgb)>,
    matugen_source: String,
    update_available: Option<UpdateInfo>,
    logs: VecDeque<LogEntry>,
    reconnect_requested: bool,
    matugen_reload_requested: bool,
    config_dirty: bool,
}

impl SharedState {
    fn new(config: Config) -> Self {
        let (lamps, preview_name) = default_preview_layout();
        let n = lamps.len();
        let last_non_off_mode = if matches!(config.mode, LightMode::Off | LightMode::Hardware) {
            LightMode::Ambient
        } else {
            config.mode
        };
        Self {
            config,
            last_non_off_mode,
            hid_connected: false,
            hid_device_name: preview_name,
            hid_protocol: "Virtual".to_string(),
            hid_path: "none".to_string(),
            hid_error: None,
            lamps,
            zone_colors: vec![Rgb::BLACK; n],
            actual_fps: 0.0,
            capture_ok: false,
            capture_status: "Standby".to_string(),
            screen_strip: vec![Rgb::BLACK; 16],
            audio_bars: vec![0.0; crate::audio::NUM_BANDS],
            audio_peaks: vec![0.0; crate::audio::NUM_BANDS],
            audio_active: false,
            matugen_colors: Vec::new(),
            matugen_source: String::new(),
            update_available: None,
            logs: VecDeque::with_capacity(48),
            reconnect_requested: false,
            matugen_reload_requested: false,
            config_dirty: true,
        }
    }

    fn push_log(&mut self, level: &str, msg: impl Into<String>) {
        let ts = Local::now().format("%H:%M:%S").to_string();
        if self.logs.len() >= 40 {
            self.logs.pop_front();
        }
        self.logs.push_back(LogEntry {
            ts,
            level: level.to_string(),
            message: msg.into(),
        });
    }

    fn snapshot(&self, started: Instant) -> DaemonSnapshot {
        DaemonSnapshot {
            running: true,
            pid: std::process::id(),
            uptime_secs: started.elapsed().as_secs(),
            config: self.config.clone(),
            hid_connected: self.hid_connected,
            hid_device_name: self.hid_device_name.clone(),
            hid_protocol: self.hid_protocol.clone(),
            hid_path: self.hid_path.clone(),
            hid_error: self.hid_error.clone(),
            lamp_count: self.lamps.len(),
            lamps: self.lamps.clone(),
            zone_colors: self.zone_colors.clone(),
            actual_fps: self.actual_fps,
            capture_ok: self.capture_ok,
            capture_status: self.capture_status.clone(),
            screen_strip: self.screen_strip.clone(),
            audio_bars: self.audio_bars.clone(),
            audio_peaks: self.audio_peaks.clone(),
            audio_active: self.audio_active,
            matugen_colors: self.matugen_colors.clone(),
            matugen_source: self.matugen_source.clone(),
            update_available: self.update_available.clone(),
            logs: self.logs.iter().cloned().collect(),
        }
    }
}

/// Spawns `loq-ambience daemon` fully detached in the background and verifies IPC readiness.
pub fn ensure_daemon_running() -> Result<()> {
    if daemon_is_running() {
        return Ok(());
    }

    spawn_detached_daemon(&[])?;

    // Wait up to 3 seconds for IPC endpoint readiness
    for _ in 0..60 {
        if daemon_is_running() {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(50));
    }

    bail!("loq-ambience daemon did not become ready within 3 seconds")
}

pub fn run_daemon(no_tray: bool) -> Result<()> {
    // Acquire exclusive instance lock and bind IPC endpoint first (prevents startup races)
    let server = IpcServer::bind()?;

    let running = Arc::new(AtomicBool::new(true));
    {
        let r = running.clone();
        let _ = ctrlc::set_handler(move || {
            r.store(false, Ordering::SeqCst);
        });
        // Ignore SIGHUP so closing the launching terminal window never kills the daemon
        // (ctrlc with `termination` hooks SIGHUP too, so override it after set_handler).
        #[cfg(target_os = "linux")]
        unsafe {
            libc::signal(libc::SIGHUP, libc::SIG_IGN);
        }
    }

    let started = Instant::now();
    let cfg = Config::load();
    let shared = Arc::new(Mutex::new(SharedState::new(cfg)));

    {
        let mut st = shared.lock().unwrap();
        st.push_log("INFO", "loq-ambience daemon started");
    }

    // Spawn IPC server thread
    let ipc_running = running.clone();
    let ipc_req_running = running.clone();
    let ipc_shared = shared.clone();
    let ipc_handle = thread::spawn(move || {
        server.serve(ipc_running, move |req| {
            handle_ipc_request(req, &ipc_shared, &ipc_req_running, started)
        });
    });

    // Spawn background update checker thread (respects config.auto_check_updates, never blocks startup)
    let upd_running = running.clone();
    let upd_shared = shared.clone();
    let _update_handle = thread::spawn(move || {
        // Short initial delay so daemon startup is completely instantaneous
        for _ in 0..20 {
            if !upd_running.load(Ordering::Relaxed) {
                return;
            }
            thread::sleep(Duration::from_millis(100));
        }
        const CHECK_INTERVAL_SECS: u64 = 6 * 60 * 60;
        while upd_running.load(Ordering::Relaxed) {
            let enabled = upd_shared.lock().unwrap().config.auto_check_updates;
            if enabled {
                if let Ok(found) = updater::check_latest_release() {
                    let mut st = upd_shared.lock().unwrap();
                    let newly_found = found
                        .as_ref()
                        .filter(|info| st.update_available.as_ref() != Some(info))
                        .map(|info| info.latest_version.clone());
                    st.update_available = found;
                    if let Some(ver) = newly_found {
                        st.push_log(
                            "INFO",
                            format!("Update available: v{ver} (run `loq-ambience update`)"),
                        );
                    }
                }
            } else {
                upd_shared.lock().unwrap().update_available = None;
            }
            for _ in 0..CHECK_INTERVAL_SECS {
                if !upd_running.load(Ordering::Relaxed) {
                    return;
                }
                thread::sleep(Duration::from_secs(1));
            }
        }
    });

    // Optional Windows system tray icon (no-op on Linux)
    let tray_handle = if !no_tray {
        let tray_state_ref = shared.clone();
        let tray_action_ref = shared.clone();
        let tray_running = running.clone();
        TrayHandle::start(
            running.clone(),
            move || {
                let st = tray_state_ref.lock().unwrap();
                TraySnapshot {
                    mode: st.config.mode,
                    brightness: st.config.brightness,
                    hid_connected: st.hid_connected,
                    device_name: st.hid_device_name.clone(),
                    update_available: st.update_available.clone(),
                }
            },
            move |action| {
                let mut st = tray_action_ref.lock().unwrap();
                match action {
                    TrayAction::SetMode(mode) => {
                        if !matches!(mode, LightMode::Off | LightMode::Hardware) {
                            st.last_non_off_mode = mode;
                        }
                        st.config.mode = mode;
                        st.config_dirty = true;
                        st.push_log("INFO", format!("Tray -> Mode {}", mode.label()));
                    }
                    TrayAction::SetBrightness(br) => {
                        st.config.brightness = br.clamp(0.0, 1.0);
                        st.config_dirty = true;
                        let pct = st.config.brightness * 100.0;
                        st.push_log("INFO", format!("Tray -> Brightness {pct:.0}%"));
                    }
                    TrayAction::ToggleLeds => {
                        if st.config.mode == LightMode::Off {
                            let restore = st.last_non_off_mode;
                            st.config.mode = restore;
                        } else {
                            if st.config.mode != LightMode::Hardware {
                                st.last_non_off_mode = st.config.mode;
                            }
                            st.config.mode = LightMode::Off;
                        }
                        st.config_dirty = true;
                        let lbl = st.config.mode.label();
                        st.push_log("INFO", format!("Tray -> Mode {lbl}"));
                    }
                    TrayAction::ReconnectHid => {
                        st.reconnect_requested = true;
                        st.push_log("INFO", "Tray -> Retrying HID keyboard connection...");
                    }
                    TrayAction::Quit => {
                        st.push_log("INFO", "Tray -> Shutdown requested");
                        tray_running.store(false, Ordering::SeqCst);
                    }
                }
            },
        )
    } else {
        None
    };

    // Hardware + capture + audio + matugen + effects state (owned on main loop thread)
    let mut hid: Option<KeyboardDevice> = None;
    let mut last_hid_try = Instant::now() - Duration::from_secs(10);
    let mut capturer: Option<ScreenCapturer> = None;
    let mut last_cap_try = Instant::now() - Duration::from_secs(10);
    let mut audio = AudioAnalyzer::new();
    let mut matugen = MatugenTheme::default();
    let initial_zones = shared.lock().unwrap().lamps.len();
    let mut engine = EffectsEngine::new(initial_zones);

    {
        let mut st = shared.lock().unwrap();
        st.matugen_colors = matugen.swatches.clone();
        st.matugen_source = matugen.source_file.clone();
        if !matugen.source_file.is_empty() {
            st.push_log("OK", format!("Loaded palette ({})", matugen.source_file));
        }
    }

    let mut last_frame = Instant::now();
    let mut fps_accum = 0.0_f32;
    let mut fps_frames = 0u32;
    let mut last_fps_tick = Instant::now();
    let mut last_sent_colors: Vec<Rgb> = Vec::new();
    let mut last_audio_status = String::new();
    let mut in_hardware_mode = false;

    while running.load(Ordering::Relaxed) {
        let loop_start = Instant::now();
        let dt = last_frame.elapsed().as_secs_f32().clamp(0.004, 0.2);
        last_frame = loop_start;
        let elapsed = started.elapsed().as_secs_f32();

        // Snapshot current config & flags
        let (cfg, reconnect_req, matugen_req, cfg_dirty) = {
            let mut st = shared.lock().unwrap();
            let rr = std::mem::take(&mut st.reconnect_requested);
            let mr = std::mem::take(&mut st.matugen_reload_requested);
            let cd = std::mem::take(&mut st.config_dirty);
            (st.config.clone(), rr, mr, cd)
        };

        // 1. HID Connection / Reconnection
        if reconnect_req {
            hid = None;
            last_hid_try = Instant::now() - Duration::from_secs(10);
        }
        if hid.is_none() && last_hid_try.elapsed() >= Duration::from_secs(5) {
            last_hid_try = Instant::now();
            match KeyboardDevice::open_auto() {
                Ok(dev) => {
                    let name = format!(
                        "{} ({:04x}:{:04x})",
                        dev.info.name, dev.info.vid, dev.info.pid
                    );
                    let proto = dev.protocol().label().to_string();
                    let path = dev.info.hidraw_path.to_string_lossy().to_string();
                    let lamps = dev.normalized_lamps.clone();
                    let count = dev.lamp_count();
                    {
                        let mut st = shared.lock().unwrap();
                        st.hid_connected = true;
                        st.hid_device_name = name.clone();
                        st.hid_protocol = proto.clone();
                        st.hid_path = path.clone();
                        st.hid_error = None;
                        st.lamps = lamps;
                        st.zone_colors.resize(count, Rgb::BLACK);
                        st.push_log("OK", format!("{proto} online: {count} zones"));
                    }
                    engine.resize(count);
                    last_sent_colors.clear();
                    in_hardware_mode = false;
                    hid = Some(dev);
                }
                Err(e) => {
                    let msg = e.to_string();
                    let mut st = shared.lock().unwrap();
                    let changed = st.hid_error.as_deref() != Some(msg.as_str());
                    st.hid_connected = false;
                    st.hid_error = Some(msg.clone());
                    if changed {
                        st.push_log("WARN", format!("Virtual preview mode: {msg}"));
                    }
                }
            }
        }

        // 2. Lazily manage Audio Analyzer
        if cfg.mode == LightMode::Audio {
            if !audio.is_running() {
                audio.start();
                shared
                    .lock()
                    .unwrap()
                    .push_log("INFO", "Audio spectrum capture started");
            }
        } else if audio.is_running() {
            audio.stop();
            shared
                .lock()
                .unwrap()
                .push_log("INFO", "Audio spectrum capture stopped");
        }

        // 3. Matugen / Windows Accent theme polling
        if matugen_req || matugen.poll_reload() {
            let reloaded = if matugen_req {
                matugen.reload(true)
            } else {
                true
            };
            if reloaded {
                let mut st = shared.lock().unwrap();
                st.matugen_colors = matugen.swatches.clone();
                st.matugen_source = matugen.source_file.clone();
                let label = if matugen.source_file.is_empty() {
                    "palette"
                } else {
                    matugen.source_file.as_str()
                };
                st.push_log("OK", format!("Synced {label}"));
            }
        }

        // 4. Current lamp coordinates
        let lamps = { shared.lock().unwrap().lamps.clone() };

        // 5. Lazily manage Screen Aura capturer
        let mut ambient_raw: Option<Vec<Rgb>> = None;
        if cfg.mode == LightMode::Ambient {
            if capturer.is_none() && last_cap_try.elapsed() >= Duration::from_secs(2) {
                last_cap_try = Instant::now();
                match ScreenCapturer::connect() {
                    Ok(c) => {
                        let backend = c.backend_name();
                        let mut st = shared.lock().unwrap();
                        st.capture_ok = true;
                        st.capture_status = backend.to_string();
                        st.push_log("OK", format!("Connected {backend}"));
                        capturer = Some(c);
                    }
                    Err(e) => {
                        let msg = e.to_string();
                        let mut st = shared.lock().unwrap();
                        let changed = st.capture_status != msg;
                        st.capture_ok = false;
                        st.capture_status = msg.clone();
                        if changed {
                            st.push_log("WARN", format!("Screen capture: {msg}"));
                        }
                    }
                }
            }

            if let Some(cap) = capturer.as_mut() {
                match cap.capture_zones(&lamps, cfg.region) {
                    Ok(sample) => {
                        ambient_raw = Some(sample.zone_colors);
                        let backend = cap.backend_name();
                        let mut st = shared.lock().unwrap();
                        st.capture_ok = true;
                        st.capture_status = format!("{backend} ({})", cfg.region.label());
                        st.screen_strip = sample.screen_strip;
                    }
                    Err(e) => {
                        let msg = e.to_string();
                        capturer = None;
                        let mut st = shared.lock().unwrap();
                        let changed = st.capture_status != msg;
                        st.capture_ok = false;
                        st.capture_status = msg.clone();
                        if changed {
                            st.push_log("WARN", format!("Capture reset: {msg}"));
                        }
                    }
                }
            }
        } else if capturer.is_some() {
            capturer = None;
            let mut st = shared.lock().unwrap();
            st.capture_ok = false;
            st.capture_status = "Standby".to_string();
        }

        // 6. Audio snapshot
        let audio_state = if cfg.mode == LightMode::Audio {
            let snap = audio.snapshot();
            if snap.status != last_audio_status && !snap.status.is_empty() && snap.status != "Idle"
            {
                let level = if snap.status.starts_with("Live") {
                    "OK"
                } else {
                    "WARN"
                };
                shared
                    .lock()
                    .unwrap()
                    .push_log(level, format!("Audio: {}", snap.status));
                last_audio_status = snap.status.clone();
            }
            snap
        } else {
            last_audio_status.clear();
            Default::default()
        };

        // 7. Render colors & push to hardware
        let colors = if cfg.mode == LightMode::Hardware {
            if !in_hardware_mode {
                if let Some(dev) = hid.as_mut() {
                    if let Err(e) = dev.set_autonomous(true) {
                        shared
                            .lock()
                            .unwrap()
                            .push_log("ERR", format!("HID autonomous failed: {e}"));
                        hid = None;
                    } else {
                        shared
                            .lock()
                            .unwrap()
                            .push_log("INFO", "Released keyboard to Lenovo firmware mode");
                    }
                }
                in_hardware_mode = true;
                last_sent_colors.clear();
            }
            vec![Rgb::BLACK; lamps.len()]
        } else {
            in_hardware_mode = false;
            let rendered = engine.render_frame(
                &cfg,
                &lamps,
                elapsed,
                dt,
                ambient_raw.as_deref(),
                &audio_state,
                &matugen,
            );

            let changed = cfg_dirty || rendered != last_sent_colors;
            if changed {
                if let Some(dev) = hid.as_mut() {
                    let res = if cfg.mode == LightMode::Off {
                        dev.set_all_solid(Rgb::BLACK)
                    } else {
                        dev.set_zone_colors(&rendered)
                    };
                    if let Err(e) = res {
                        let mut st = shared.lock().unwrap();
                        st.hid_connected = false;
                        st.hid_error = Some(e.to_string());
                        st.push_log("ERR", format!("HID write error: {e}"));
                        hid = None;
                    }
                }
                last_sent_colors = rendered.clone();
            }
            rendered
        };

        // 8. FPS accounting & shared state update
        fps_frames += 1;
        fps_accum += dt;
        let actual_fps = if last_fps_tick.elapsed() >= Duration::from_millis(500) {
            let f = if fps_accum > 0.0 {
                fps_frames as f32 / fps_accum
            } else {
                0.0
            };
            fps_frames = 0;
            fps_accum = 0.0;
            last_fps_tick = Instant::now();
            Some(f)
        } else {
            None
        };

        {
            let mut st = shared.lock().unwrap();
            st.zone_colors = colors;
            if let Some(f) = actual_fps {
                st.actual_fps = f;
            }
            if cfg.mode == LightMode::Audio {
                st.audio_bars = audio_state.bars;
                st.audio_peaks = audio_state.peaks;
                st.audio_active = audio_state.active;
            } else {
                st.audio_active = false;
            }
        }

        // 9. Adaptive frame pacing (save CPU when idle/static/off)
        let target_fps = match cfg.mode {
            LightMode::Hardware | LightMode::Off => 10,
            LightMode::Static | LightMode::Gradient if !cfg_dirty => 15,
            LightMode::Custom if !cfg_dirty && !cfg.has_animated_custom_leds(lamps.len()) => 15,
            _ => cfg.fps.clamp(10, 60),
        };
        let frame_budget = Duration::from_secs_f64(1.0 / target_fps as f64);
        let spent = loop_start.elapsed();
        if spent < frame_budget {
            thread::sleep(frame_budget - spent);
        }
    }

    // Graceful shutdown: stop tray, stop audio, restore firmware lighting, join IPC thread
    if let Some(tray) = tray_handle {
        tray.stop();
    }
    audio.stop();
    if let Some(mut dev) = hid {
        let _ = dev.set_autonomous(true);
    }
    let _ = ipc_handle.join();
    Ok(())
}

fn handle_ipc_request(
    req: IpcRequest,
    shared: &Arc<Mutex<SharedState>>,
    running: &Arc<AtomicBool>,
    started: Instant,
) -> IpcResponse {
    match req {
        IpcRequest::GetState => {
            let st = shared.lock().unwrap();
            IpcResponse::State {
                snapshot: Box::new(st.snapshot(started)),
            }
        }
        IpcRequest::SetConfig { mut config, save } => {
            config.clamp();
            let mut st = shared.lock().unwrap();
            let mode_changed = st.config.mode != config.mode;
            if !matches!(config.mode, LightMode::Off | LightMode::Hardware) {
                st.last_non_off_mode = config.mode;
            }
            st.config = config.clone();
            st.config_dirty = true;
            if mode_changed {
                st.push_log("INFO", format!("Mode -> {}", config.mode.label()));
            }
            if save {
                if let Err(e) = config.save() {
                    st.push_log("ERR", format!("Save failed: {e}"));
                } else {
                    st.push_log("OK", "Configuration saved");
                }
            }
            IpcResponse::Ok {
                message: "Config updated".to_string(),
            }
        }
        IpcRequest::SetMode { mode, save } => {
            let mut st = shared.lock().unwrap();
            if !matches!(mode, LightMode::Off | LightMode::Hardware) {
                st.last_non_off_mode = mode;
            }
            st.config.mode = mode;
            st.config_dirty = true;
            st.push_log("INFO", format!("Mode -> {}", mode.label()));
            if save {
                let _ = st.config.save();
            }
            IpcResponse::Ok {
                message: format!("Mode set to {}", mode.label()),
            }
        }
        IpcRequest::SaveConfig => {
            let mut st = shared.lock().unwrap();
            match st.config.save() {
                Ok(()) => {
                    st.push_log("OK", format!("Saved {}", Config::path().display()));
                    IpcResponse::Ok {
                        message: "Saved".to_string(),
                    }
                }
                Err(e) => IpcResponse::Error {
                    message: e.to_string(),
                },
            }
        }
        IpcRequest::ReloadMatugen => {
            let mut st = shared.lock().unwrap();
            st.matugen_reload_requested = true;
            IpcResponse::Ok {
                message: "Palette reload scheduled".to_string(),
            }
        }
        IpcRequest::ReconnectHid => {
            let mut st = shared.lock().unwrap();
            st.reconnect_requested = true;
            st.push_log("INFO", "Retrying HID keyboard connection...");
            IpcResponse::Ok {
                message: "HID reconnect scheduled".to_string(),
            }
        }
        IpcRequest::Stop => {
            {
                let mut st = shared.lock().unwrap();
                st.push_log("INFO", "Shutdown requested");
            }
            running.store(false, Ordering::SeqCst);
            IpcResponse::Ok {
                message: "Daemon stopping".to_string(),
            }
        }
    }
}
