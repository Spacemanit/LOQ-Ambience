use crate::audio::AudioAnalyzer;
use crate::capture::ScreenCapturer;
use crate::color::Rgb;
use crate::config::{socket_path, Config, DaemonSnapshot, LampPos, LightMode, LogEntry};
use crate::effects::EffectsEngine;
use crate::hid::{default_preview_layout, KeyboardDevice};
use crate::ipc::{daemon_is_running, IpcRequest, IpcResponse};
use crate::matugen::MatugenTheme;
use anyhow::{Context, Result};
use chrono::Local;
use std::collections::VecDeque;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::thread;
use std::time::{Duration, Instant};

struct SharedState {
    config: Config,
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
    logs: VecDeque<LogEntry>,
    reconnect_requested: bool,
    matugen_reload_requested: bool,
    config_dirty: bool,
}

impl SharedState {
    fn new(config: Config) -> Self {
        let (lamps, preview_name) = default_preview_layout();
        let n = lamps.len();
        Self {
            config,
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
            logs: self.logs.iter().cloned().collect(),
        }
    }
}

/// Spawns `loq-ambience daemon` fully detached in its own session (no controlling TTY)
/// so closing the terminal window never sends SIGHUP to kill the background daemon.
pub fn ensure_daemon_running() -> Result<()> {
    if daemon_is_running() {
        return Ok(());
    }
    let exe = std::env::current_exe().context("failed to determine current executable path")?;
    let mut cmd = Command::new(exe);
    cmd.arg("daemon")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    // SAFETY: setsid() and signal(SIGHUP, SIG_IGN) are async-signal-safe POSIX calls.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            libc::signal(libc::SIGHUP, libc::SIG_IGN);
            Ok(())
        });
    }

    cmd.spawn()
        .context("failed to spawn background loq-ambience daemon")?;

    // Wait up to 2 seconds for socket readiness
    for _ in 0..40 {
        if daemon_is_running() {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

pub fn run_daemon() -> Result<()> {
    if daemon_is_running() {
        anyhow::bail!("loq-ambience daemon is already running");
    }

    let sock = socket_path();
    if sock.exists() {
        let _ = fs::remove_file(&sock);
    }
    let listener =
        UnixListener::bind(&sock).with_context(|| format!("Failed to bind {}", sock.display()))?;
    listener
        .set_nonblocking(true)
        .context("Failed to set socket nonblocking")?;

    let running = Arc::new(AtomicBool::new(true));
    {
        let r = running.clone();
        let _ = ctrlc::set_handler(move || {
            r.store(false, Ordering::SeqCst);
        });
        // Ignore SIGHUP so closing the launching terminal window never kills the daemon
        // (ctrlc with `termination` hooks SIGHUP too, so override it after set_handler).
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

    // Spawn IPC listener thread
    let ipc_running = running.clone();
    let ipc_shared = shared.clone();
    let ipc_handle = thread::spawn(move || {
        while ipc_running.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((stream, _)) => {
                    handle_client(stream, &ipc_shared, &ipc_running, started);
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(12));
                }
                Err(_) => {
                    thread::sleep(Duration::from_millis(50));
                }
            }
        }
    });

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
        if !matugen.source_file.is_empty() {
            st.push_log("OK", format!("Loaded Matugen palette ({})", matugen.source_file));
        }
    }

    let mut last_frame = Instant::now();
    let mut fps_accum = 0.0_f32;
    let mut fps_frames = 0u32;
    let mut last_fps_tick = Instant::now();
    let mut last_sent_colors: Vec<Rgb> = Vec::new();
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
                        st.push_log("OK", format!("{proto} online: {count} zones @ {path}"));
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
                    .push_log("INFO", "Audio spectrum capture started (parec)");
            }
        } else if audio.is_running() {
            audio.stop();
            shared
                .lock()
                .unwrap()
                .push_log("INFO", "Audio spectrum capture stopped");
        }

        // 3. Matugen theme polling
        if matugen_req || matugen.poll_reload() {
            let reloaded = if matugen_req {
                matugen.reload(true)
            } else {
                true
            };
            if reloaded {
                let mut st = shared.lock().unwrap();
                st.matugen_colors = matugen.swatches.clone();
                st.push_log("OK", "Synced Matugen wallpaper palette");
            }
        }

        // 4. Current lamp coordinates
        let lamps = { shared.lock().unwrap().lamps.clone() };

        // 5. Lazily manage Wayland wlr-screencopy capturer
        let mut ambient_raw: Option<Vec<Rgb>> = None;
        if cfg.mode == LightMode::Ambient {
            if capturer.is_none() && last_cap_try.elapsed() >= Duration::from_secs(2) {
                last_cap_try = Instant::now();
                match ScreenCapturer::connect() {
                    Ok(c) => {
                        let mut st = shared.lock().unwrap();
                        st.capture_ok = true;
                        st.capture_status = "Wayland wlr-screencopy".to_string();
                        st.push_log("OK", "Connected Wayland wlr-screencopy");
                        capturer = Some(c);
                    }
                    Err(e) => {
                        let msg = e.to_string();
                        let mut st = shared.lock().unwrap();
                        st.capture_ok = false;
                        st.capture_status = msg.clone();
                        st.push_log("WARN", format!("Screen capture: {msg}"));
                    }
                }
            }

            if let Some(cap) = capturer.as_mut() {
                match cap.capture_zones(&lamps, cfg.region) {
                    Ok(sample) => {
                        ambient_raw = Some(sample.zone_colors);
                        let mut st = shared.lock().unwrap();
                        st.capture_ok = true;
                        st.capture_status = format!("Live ({})", cfg.region.label());
                        st.screen_strip = sample.screen_strip;
                    }
                    Err(e) => {
                        let msg = e.to_string();
                        capturer = None;
                        let mut st = shared.lock().unwrap();
                        st.capture_ok = false;
                        st.capture_status = msg.clone();
                        st.push_log("WARN", format!("Screencopy reset: {msg}"));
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
            audio.snapshot()
        } else {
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
            _ => cfg.fps.clamp(10, 60),
        };
        let frame_budget = Duration::from_secs_f64(1.0 / target_fps as f64);
        let spent = loop_start.elapsed();
        if spent < frame_budget {
            thread::sleep(frame_budget - spent);
        }
    }

    // Graceful shutdown: restore firmware lighting & remove socket
    audio.stop();
    if let Some(mut dev) = hid {
        let _ = dev.set_autonomous(true);
    }
    let _ = ipc_handle.join();
    let _ = fs::remove_file(&sock);
    Ok(())
}

fn handle_client(
    mut stream: UnixStream,
    shared: &Arc<Mutex<SharedState>>,
    running: &Arc<AtomicBool>,
    started: Instant,
) {
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));

    let mut line = String::new();
    {
        let mut reader = BufReader::new(&stream);
        if reader.read_line(&mut line).is_err() || line.is_empty() {
            return;
        }
    }

    let response = match serde_json::from_str::<IpcRequest>(&line) {
        Ok(IpcRequest::GetState) => {
            let st = shared.lock().unwrap();
            IpcResponse::State {
                snapshot: st.snapshot(started),
            }
        }
        Ok(IpcRequest::SetConfig { mut config, save }) => {
            config.clamp();
            let mut st = shared.lock().unwrap();
            let mode_changed = st.config.mode != config.mode;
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
        Ok(IpcRequest::SetMode { mode, save }) => {
            let mut st = shared.lock().unwrap();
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
        Ok(IpcRequest::SaveConfig) => {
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
        Ok(IpcRequest::ReloadMatugen) => {
            let mut st = shared.lock().unwrap();
            st.matugen_reload_requested = true;
            IpcResponse::Ok {
                message: "Matugen reload scheduled".to_string(),
            }
        }
        Ok(IpcRequest::ReconnectHid) => {
            let mut st = shared.lock().unwrap();
            st.reconnect_requested = true;
            st.push_log("INFO", "Retrying HID keyboard connection...");
            IpcResponse::Ok {
                message: "HID reconnect scheduled".to_string(),
            }
        }
        Ok(IpcRequest::Stop) => {
            {
                let mut st = shared.lock().unwrap();
                st.push_log("INFO", "Shutdown requested");
            }
            running.store(false, Ordering::SeqCst);
            IpcResponse::Ok {
                message: "Daemon stopping".to_string(),
            }
        }
        Err(e) => IpcResponse::Error {
            message: format!("Invalid IPC request: {e}"),
        },
    };

    if let Ok(mut out) = serde_json::to_string(&response) {
        out.push('\n');
        let _ = stream.write_all(out.as_bytes());
        let _ = stream.flush();
    }
}
