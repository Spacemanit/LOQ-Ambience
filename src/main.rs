mod audio;
mod capture;
mod color;
mod config;
mod daemon;
mod effects;
mod hid;
mod ipc;
mod matugen;
mod tray;
mod tui;
mod updater;

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use color::Rgb;
use config::{AudioPalette, CaptureRegion, Config, LedEffect, LightMode};
use daemon::{ensure_daemon_running, run_daemon};
use hid::{discover_devices, KeyboardDevice};
use ipc::{send_request, IpcRequest, IpcResponse};

#[derive(Parser, Debug)]
#[command(
    name = "loq-ambience",
    version,
    about = "Real-time Aura / Ambilight RGB keyboard controller & OLED Bento TUI for Lenovo LOQ / Legion (24-zone HID LampArray & 4-zone ITE 8295) on Linux & Windows"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Launch the OLED Bento-grid TUI (default when run with no subcommand)
    Tui,
    /// Run the background lighting daemon
    Daemon {
        /// Spawn detached in the background instead of staying in the foreground
        #[arg(short, long)]
        detach: bool,
        /// Disable the Windows system tray icon when running the daemon
        #[arg(long)]
        no_tray: bool,
    },
    /// Switch active lighting mode (auto-starts daemon if needed)
    Mode {
        #[arg(value_enum)]
        mode: LightMode,
        /// Optional primary hex color (e.g. "#87d7ff")
        #[arg(short, long)]
        color: Option<String>,
        /// Optional secondary hex color for gradients/breathing
        #[arg(long)]
        color2: Option<String>,
        /// Optional brightness percentage (0..100)
        #[arg(short, long)]
        brightness: Option<u8>,
        /// Save setting to config.toml
        #[arg(short, long)]
        save: bool,
    },
    /// Update live lighting parameters on the running daemon
    Set {
        /// Brightness percentage (0..100)
        #[arg(short, long)]
        brightness: Option<u8>,
        /// Saturation/vibrance multiplier (0.2..2.5)
        #[arg(long)]
        saturation: Option<f32>,
        /// Temporal smoothing (0.0..0.95)
        #[arg(long)]
        smoothing: Option<f32>,
        /// LED gamma (1.0..2.8)
        #[arg(long)]
        gamma: Option<f32>,
        /// Animation speed (0.1..4.0)
        #[arg(long)]
        speed: Option<f32>,
        /// Target FPS (10..60)
        #[arg(long)]
        fps: Option<u32>,
        /// Ambilight screen capture region
        #[arg(long, value_enum)]
        region: Option<CaptureRegion>,
        /// Primary hex color (e.g. "#5fafff")
        #[arg(short, long)]
        color: Option<String>,
        /// Secondary hex color (e.g. "#d7afff")
        #[arg(long)]
        color2: Option<String>,
        /// Audio spectrum palette
        #[arg(long, value_enum)]
        audio_palette: Option<AudioPalette>,
        /// Audio sensitivity multiplier (0.4..3.0)
        #[arg(long)]
        audio_gain: Option<f32>,
        /// Persist changes to config.toml
        #[arg(short, long)]
        save: bool,
    },
    /// Customize an individual LED in Custom mode (1-based LED index)
    SetLed {
        /// 1-based LED index (e.g. 1..24 for 24-zone, 1..4 for 4-zone)
        index: usize,
        /// Hex color for this LED (e.g. "#ff2a6d")
        #[arg(short, long)]
        color: Option<String>,
        /// Per-LED brightness percentage (0..100)
        #[arg(short, long)]
        brightness: Option<u8>,
        /// Per-LED effect (static, breathing, rainbow, off)
        #[arg(short, long, value_enum)]
        effect: Option<LedEffect>,
        /// Switch active mode to custom immediately
        #[arg(long)]
        activate: bool,
        /// Persist changes to config.toml
        #[arg(short, long)]
        save: bool,
    },
    /// Show daemon & hardware status (supports --json for Waybar / Quickshell / scripts)
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Stop the running daemon and restore Lenovo firmware autonomous lighting
    Stop,
    /// Inspect compatible RGB keyboard HID devices and print zone coordinates
    Probe,
    /// Reload Matugen / Windows accent wallpaper colors immediately
    ReloadMatugen,
    /// Print or install the Linux udev rule granting non-root hidraw access
    InstallUdev {
        /// Actually write the rule via sudo and reload udev
        #[arg(long)]
        apply: bool,
    },
    /// Configure automatic startup at login (systemd / XDG autostart on Linux, Registry Run key on Windows)
    InstallService {
        /// Enable and start immediately
        #[arg(long)]
        enable: bool,
    },
    /// Remove automatic startup configuration
    UninstallService,
    /// Check for updates on GitHub Releases and install for the detected OS/package format
    Update {
        /// Only check if a newer release is available without downloading or installing
        #[arg(long)]
        check: bool,
        /// Reinstall the latest release even if already up to date
        #[arg(long)]
        force: bool,
        /// Wait for Enter before exiting (used when launched from Windows system tray)
        #[arg(long, hide = true)]
        wait: bool,
    },
}

fn main() -> Result<()> {
    updater::cleanup_stale_update_artifacts();
    let cli = Cli::parse();

    match cli.command.unwrap_or(Commands::Tui) {
        Commands::Tui => tui::run_tui(),

        Commands::Daemon { detach, no_tray } => {
            if detach {
                if no_tray {
                    if !ipc::daemon_is_running() {
                        ipc::spawn_detached_daemon(&["--no-tray"])?;
                        for _ in 0..60 {
                            if ipc::daemon_is_running() {
                                println!("loq-ambience daemon is running in the background.");
                                return Ok(());
                            }
                            std::thread::sleep(std::time::Duration::from_millis(50));
                        }
                        bail!("loq-ambience daemon did not become ready within 3 seconds");
                    }
                } else {
                    ensure_daemon_running()?;
                }
                println!("loq-ambience daemon is running in the background.");
                Ok(())
            } else {
                run_daemon(no_tray)
            }
        }

        Commands::Mode {
            mode,
            color,
            color2,
            brightness,
            save,
        } => {
            ensure_daemon_running()?;
            let mut cfg = fetch_current_config()?;
            cfg.mode = mode;
            if let Some(hex) = color {
                cfg.primary_color =
                    Rgb::from_hex(&hex).with_context(|| format!("Invalid hex color: {hex}"))?;
            }
            if let Some(hex) = color2 {
                cfg.secondary_color =
                    Rgb::from_hex(&hex).with_context(|| format!("Invalid hex color: {hex}"))?;
            }
            if let Some(b) = brightness {
                cfg.brightness = (b.min(100) as f32) / 100.0;
            }
            cfg.clamp();
            match send_request(&IpcRequest::SetConfig { config: cfg, save })? {
                IpcResponse::Ok { .. } => {
                    println!("Mode set to {} {}", mode.icon(), mode.label());
                    Ok(())
                }
                IpcResponse::Error { message } => bail!(message),
                _ => Ok(()),
            }
        }

        Commands::Set {
            brightness,
            saturation,
            smoothing,
            gamma,
            speed,
            fps,
            region,
            color,
            color2,
            audio_palette,
            audio_gain,
            save,
        } => {
            ensure_daemon_running()?;
            let mut cfg = fetch_current_config()?;
            if let Some(b) = brightness {
                cfg.brightness = (b.min(100) as f32) / 100.0;
            }
            if let Some(v) = saturation {
                cfg.saturation = v;
            }
            if let Some(v) = smoothing {
                cfg.smoothing = v;
            }
            if let Some(v) = gamma {
                cfg.gamma = v;
            }
            if let Some(v) = speed {
                cfg.speed = v;
            }
            if let Some(v) = fps {
                cfg.fps = v;
            }
            if let Some(r) = region {
                cfg.region = r;
            }
            if let Some(hex) = color {
                cfg.primary_color =
                    Rgb::from_hex(&hex).with_context(|| format!("Invalid hex color: {hex}"))?;
            }
            if let Some(hex) = color2 {
                cfg.secondary_color =
                    Rgb::from_hex(&hex).with_context(|| format!("Invalid hex color: {hex}"))?;
            }
            if let Some(p) = audio_palette {
                cfg.audio_palette = p;
            }
            if let Some(g) = audio_gain {
                cfg.audio_gain = g;
            }
            cfg.clamp();
            match send_request(&IpcRequest::SetConfig { config: cfg, save })? {
                IpcResponse::Ok { message } => {
                    println!("{message}");
                    Ok(())
                }
                IpcResponse::Error { message } => bail!(message),
                _ => Ok(()),
            }
        }

        Commands::SetLed {
            index,
            color,
            brightness,
            effect,
            activate,
            save,
        } => {
            if index == 0 {
                bail!("LED index is 1-based (start at 1)");
            }
            ensure_daemon_running()?;
            let mut cfg = fetch_current_config()?;
            let zone_count = match send_request(&IpcRequest::GetState) {
                Ok(IpcResponse::State { snapshot }) if snapshot.lamp_count > 0 => {
                    snapshot.lamp_count
                }
                _ => 24,
            };
            if index > zone_count {
                bail!("LED index {index} out of range (keyboard has {zone_count} LEDs)");
            }
            cfg.ensure_custom_leds(zone_count);
            let led = &mut cfg.custom_leds[index - 1];
            if let Some(hex) = color {
                led.color =
                    Rgb::from_hex(&hex).with_context(|| format!("Invalid hex color: {hex}"))?;
            }
            if let Some(b) = brightness {
                led.brightness = (b.min(100) as f32) / 100.0;
            }
            if let Some(eff) = effect {
                led.effect = eff;
            }
            if activate {
                cfg.mode = LightMode::Custom;
            }
            cfg.clamp();
            match send_request(&IpcRequest::SetConfig { config: cfg, save })? {
                IpcResponse::Ok { .. } => {
                    println!("Updated LED {index}");
                    Ok(())
                }
                IpcResponse::Error { message } => bail!(message),
                _ => Ok(()),
            }
        }

        Commands::Status { json } => match send_request(&IpcRequest::GetState) {
            Ok(IpcResponse::State { snapshot }) => {
                if json {
                    println!("{}", serde_json::to_string_pretty(&*snapshot)?);
                } else {
                    println!("LOQ Ambience Daemon (PID {})", snapshot.pid);
                    println!(
                        "  Mode      : {} {}",
                        snapshot.config.mode.icon(),
                        snapshot.config.mode.label()
                    );
                    println!(
                        "  Hardware  : {} ({})",
                        if snapshot.hid_connected {
                            &snapshot.hid_device_name
                        } else {
                            "Virtual Preview (not connected)"
                        },
                        snapshot.hid_path
                    );
                    if !snapshot.hid_protocol.is_empty() {
                        println!("  Protocol  : {}", snapshot.hid_protocol);
                    }
                    if let Some(err) = &snapshot.hid_error {
                        println!("  HID Note  : {err}");
                    }
                    println!("  Zones     : {}", snapshot.lamp_count);
                    println!(
                        "  FPS       : {:.1} (target {})",
                        snapshot.actual_fps, snapshot.config.fps
                    );
                    println!("  Brightness: {:.0}%", snapshot.config.brightness * 100.0);
                    println!("  Capture   : {}", snapshot.capture_status);
                    if let Some(upd) = &snapshot.update_available {
                        println!(
                            "  Update    : v{} available (run `loq-ambience update`)",
                            upd.latest_version
                        );
                    }
                }
                Ok(())
            }
            _ => {
                if json {
                    println!("{{\"running\":false}}");
                } else {
                    println!("loq-ambience daemon is not running.");
                }
                Ok(())
            }
        },

        Commands::Stop => match send_request(&IpcRequest::Stop) {
            Ok(IpcResponse::Ok { message }) => {
                println!("{message}");
                Ok(())
            }
            Ok(IpcResponse::Error { message }) => bail!(message),
            Err(_) => {
                println!("loq-ambience daemon is not running.");
                Ok(())
            }
            _ => Ok(()),
        },

        Commands::ReloadMatugen => {
            ensure_daemon_running()?;
            let _ = send_request(&IpcRequest::ReloadMatugen)?;
            println!("Wallpaper / accent palette reload triggered.");
            Ok(())
        }

        Commands::Probe => cmd_probe(),

        Commands::InstallUdev { apply } => cmd_install_udev(apply),

        Commands::InstallService { enable } => cmd_install_service(enable),

        Commands::UninstallService => cmd_uninstall_service(),

        Commands::Update { check, force, wait } => {
            let res = updater::run_update(check, force);
            if wait {
                if let Err(ref e) = res {
                    eprintln!("\nUpdate error: {e:#}");
                }
                println!("\nPress Enter to close...");
                let mut buf = String::new();
                let _ = std::io::stdin().read_line(&mut buf);
                return Ok(());
            }
            res
        }
    }
}

fn fetch_current_config() -> Result<Config> {
    if let Ok(IpcResponse::State { snapshot }) = send_request(&IpcRequest::GetState) {
        return Ok(snapshot.config);
    }
    Ok(Config::load())
}

fn cmd_probe() -> Result<()> {
    let devices = discover_devices();
    if devices.is_empty() {
        #[cfg(windows)]
        println!(
            "No compatible RGB keyboard detected via Windows HID \
             (checked HID LampArray Usage Page 0x59 and Lenovo ITE 4-Zone 0xFF89/0xCC)."
        );
        #[cfg(not(windows))]
        println!(
            "No compatible RGB keyboard detected under /sys/class/hidraw \
             (checked HID LampArray Usage Page 0x59 and Lenovo ITE 4-Zone 0xFF89/0xCC)."
        );
        return Ok(());
    }

    println!(
        "Discovered {} compatible RGB keyboard device(s):",
        devices.len()
    );
    for d in &devices {
        println!(
            "  - {}  VID:PID={:04x}:{:04x}  Protocol=\"{}\"  Name=\"{}\"",
            d.hidraw_path.display(),
            d.vid,
            d.pid,
            d.protocol.label(),
            d.name
        );
    }

    println!();
    match KeyboardDevice::open_auto() {
        Ok(dev) => {
            println!(
                "Opened {} [{}]:",
                dev.info.hidraw_path.display(),
                dev.protocol().label()
            );
            println!("  LampCount : {}", dev.attrs.lamp_count);
            println!(
                "  Bounds(um): {} x {} x {}",
                dev.attrs.width_um, dev.attrs.height_um, dev.attrs.depth_um
            );
            println!("  Kind      : {}", dev.attrs.kind);
            println!("  MinUpdate : {} us", dev.attrs.min_update_interval_us);
            println!("  Zones:");
            for (raw, norm) in dev.raw_lamps.iter().zip(dev.normalized_lamps.iter()) {
                println!(
                    "    [{:02}] raw=({},{},{})um  norm=({:.2},{:.2})  levels=({},{},{},{})  lat={}us  purp=0x{:x}  prog={}",
                    raw.id,
                    raw.pos_x_um,
                    raw.pos_y_um,
                    raw.pos_z_um,
                    norm.nx,
                    norm.ny,
                    raw.red_levels,
                    raw.green_levels,
                    raw.blue_levels,
                    raw.intensity_levels,
                    raw.update_latency_us,
                    raw.purposes,
                    raw.is_programmable
                );
            }
        }
        Err(e) => {
            println!("Could not open device for feature queries: {e}");
            #[cfg(windows)]
            println!(
                "\nTip: Disable Windows 11 Dynamic Lighting (Settings -> Personalization -> Dynamic Lighting) \
                 or close Lenovo Vantage / Legion Toolkit if they hold exclusive control."
            );
            #[cfg(not(windows))]
            println!("\nRun `loq-ambience install-udev --apply` to grant non-root hidraw access.");
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn cmd_install_udev(apply: bool) -> Result<()> {
    use std::process::Command;

    let rule = hid::udev_rule_content();
    let path = hid::udev_rule_path();

    if !apply {
        println!("Target file: {}", path.display());
        println!("\n{rule}");
        println!("To install automatically, run:");
        println!("  loq-ambience install-udev --apply");
        return Ok(());
    }

    println!("Installing udev rule to {} (requires sudo)...", path.display());
    let mut child = Command::new("sudo")
        .args(["tee", path.to_str().unwrap()])
        .stdin(std::process::Stdio::piped())
        .spawn()
        .context("Failed to run sudo tee")?;

    if let Some(mut stdin) = child.stdin.take() {
        use std::io::Write;
        stdin.write_all(rule.as_bytes())?;
    }
    let status = child.wait()?;
    if !status.success() {
        bail!("sudo tee failed");
    }

    let _ = Command::new("sudo")
        .args(["rm", "-f", "/etc/udev/rules.d/99-loq-ambience.rules"])
        .status();
    let _ = Command::new("sudo")
        .args(["udevadm", "control", "--reload-rules"])
        .status();
    let _ = Command::new("sudo")
        .args(["udevadm", "trigger", "--action=add", "--subsystem-match=hidraw"])
        .status();
    let _ = Command::new("sudo").args(["udevadm", "settle"]).status();

    println!("udev rule installed and reloaded! Triggering daemon reconnect...");
    let _ = send_request(&IpcRequest::ReconnectHid);
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn cmd_install_udev(_apply: bool) -> Result<()> {
    println!(
        "udev rules are only needed on Linux. On Windows, HID RGB keyboards are accessible \
         natively without driver changes (disable Windows 11 Dynamic Lighting or close Lenovo Vantage \
         if another app holds exclusive access)."
    );
    Ok(())
}

#[cfg(target_os = "linux")]
fn cmd_install_service(enable: bool) -> Result<()> {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    let exe = std::env::current_exe().unwrap_or_else(|_| home.join(".local/bin/loq-ambience"));

    // Detect systemd vs non-systemd distros (Void, Alpine, Artix, Gentoo OpenRC, etc.)
    let has_systemd = Path::new("/run/systemd/system").exists()
        && Command::new("systemctl")
            .args(["--user", "--version"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);

    if has_systemd {
        let unit_dir = home.join(".config/systemd/user");
        fs::create_dir_all(&unit_dir)?;
        let unit_path = unit_dir.join("loq-ambience.service");

        let content = format!(
            "[Unit]\n\
             Description=LOQ Ambience — Real-time RGB Keyboard Daemon (HID LampArray / ITE 4-Zone)\n\
             After=graphical-session.target\n\
             PartOf=graphical-session.target\n\
             \n\
             [Service]\n\
             Type=simple\n\
             ExecStart={} daemon\n\
             Restart=on-failure\n\
             RestartSec=2\n\
             \n\
             [Install]\n\
             WantedBy=graphical-session.target\n",
            exe.display()
        );

        fs::write(&unit_path, content)?;
        println!("Wrote systemd user unit: {}", unit_path.display());

        if enable {
            let _ = Command::new("systemctl")
                .args(["--user", "daemon-reload"])
                .status();
            let _ = Command::new("systemctl")
                .args(["--user", "enable", "--now", "loq-ambience.service"])
                .status();
            println!("Enabled and started loq-ambience.service.");
        } else {
            println!("Enable with: systemctl --user enable --now loq-ambience.service");
        }
    } else {
        // Fallback: XDG Autostart desktop entry for non-systemd Linux distros
        let autostart_dir = home.join(".config/autostart");
        fs::create_dir_all(&autostart_dir)?;
        let desktop_path = autostart_dir.join("loq-ambience.desktop");

        let content = format!(
            "[Desktop Entry]\n\
             Type=Application\n\
             Name=LOQ Ambience\n\
             Comment=Real-time RGB keyboard controller daemon for Lenovo LOQ / Legion\n\
             Exec={} daemon\n\
             Terminal=false\n\
             X-GNOME-Autostart-enabled=true\n",
            exe.display()
        );

        fs::write(&desktop_path, content)?;
        println!("Wrote XDG autostart entry: {}", desktop_path.display());
        if enable {
            ensure_daemon_running()?;
            println!("Started loq-ambience daemon in the background.");
        }
    }
    Ok(())
}

#[cfg(windows)]
fn cmd_install_service(enable: bool) -> Result<()> {
    tray::set_autostart_enabled(true)?;
    println!("Registered LOQ Ambience in Windows Startup (HKCU\\...\\Run).");
    if enable {
        ensure_daemon_running()?;
        println!("Started loq-ambience daemon and system tray.");
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn cmd_uninstall_service() -> Result<()> {
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;

    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    let unit_path = home.join(".config/systemd/user/loq-ambience.service");
    let desktop_path = home.join(".config/autostart/loq-ambience.desktop");

    if unit_path.exists() {
        let _ = Command::new("systemctl")
            .args(["--user", "disable", "--now", "loq-ambience.service"])
            .status();
        let _ = fs::remove_file(&unit_path);
        let _ = Command::new("systemctl")
            .args(["--user", "daemon-reload"])
            .status();
        println!("Removed systemd user unit: {}", unit_path.display());
    }
    if desktop_path.exists() {
        let _ = fs::remove_file(&desktop_path);
        println!("Removed XDG autostart entry: {}", desktop_path.display());
    }
    Ok(())
}

#[cfg(windows)]
fn cmd_uninstall_service() -> Result<()> {
    tray::set_autostart_enabled(false)?;
    println!("Removed LOQ Ambience from Windows Startup.");
    Ok(())
}
