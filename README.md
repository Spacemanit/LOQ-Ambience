# LOQ Ambience

Real-time **Aura / Ambilight** RGB keyboard controller, background daemon, and OLED Bento TUI written in Rust for **Lenovo LOQ & Legion** laptops — supporting **Linux (all distros)** and **Windows 10/11**, with zero external C build dependencies.

Automatically detects and drives both:
- **24-Zone HID LampArray** (Usage Page `0x59`, e.g., Lenovo LOQ 15AHP10 / ITE 8258 `048d:c693`)
- **4-Zone ITE 8295 RGB** (Vendor Usage Page `0xFF89` / Report ID `0xCC`, e.g., Lenovo LOQ 15IRX9 `048d:c993` & 2020–2024+ LOQ / Legion / IdeaPad Gaming `048d:c955`–`c995`)

---

## Features

- **Cross-Platform Native HID**:
  - **Linux**: Direct `/dev/hidraw*` feature-report ioctls (`HIDIOCGFEATURE` / `HIDIOCSFEATURE`) with proper HID report descriptor item parsing and distro-universal `uaccess` udev rules.
  - **Windows**: Native Win32 SetupAPI + `hid.dll` (`HidD_GetFeature` / `HidD_SetFeature`) with automatic feature-report length padding — no extra drivers required.
- **Real-Time Screen Aura (`ambient`)**:
  - **Linux Wayland**: Native `zwlr_screencopy_manager_v1` via POSIX `memfd` SHM (Hyprland, Sway, Niri, River, etc.), including 10-bit display formats (`Xrgb2101010`/`Abgr2101010`), monitor hotplug handling, and non-blocking timeouts.
  - **Linux X11**: Pure-Rust `x11rb` capture using fast MIT-SHM with automatic `GetImage` fallback.
  - **Windows**: Hardware-accelerated **DXGI Desktop Duplication** (including HDR `R10G10B10A2` & `R16G16B16A16F` tone-mapping) with automatic **GDI `BitBlt`** fallback.
- **Real-Time Audio Spectrum (`audio`)**:
  - **Linux**: PipeWire / PulseAudio monitor capture (`parec` with automatic `pw-record` fallback) + 2048-pt Hann FFT.
  - **Windows**: Native **WASAPI Loopback** capture with automatic default-device switching.
- **Wallpaper / Theme Sync (`matugen`)**:
  - **Linux**: Auto-syncs Material You / wallpaper palettes from Matugen (flat & v2/v3 nested JSON), ML4W, pywal, wallust, Hyprland `colors.conf`, or `LOQ_AMBIENCE_COLORS_FILE`.
  - **Windows**: Automatically tracks your **Windows DWM wallpaper accent color & palette** in real time (or a custom `%APPDATA%\loq-ambience\colors.json`).
- **Background Daemon, Windows System Tray & Cross-Platform Auto-Update**:
  - Detach the OLED Bento TUI anytime (`q`) while lighting keeps running in the background (Unix socket + `flock` on Linux, Named Pipe + Mutex on Windows).
  - On **Windows**, the daemon also provides a lightweight **System Tray icon** to switch modes, adjust brightness, toggle LEDs, check for updates, launch the Bento TUI, toggle Start with Windows, or quit and restore firmware lighting.
  - **Built-in Auto-Updater (`loq-ambience update`)**: Silently checks GitHub Releases in the background (opt out with `auto_check_updates = false` in `config.toml`), displays an update badge in the TUI & Windows System Tray, auto-detects your OS & install format (`.deb`, `.rpm`, `.pkg.tar.zst`, user binary `.tar.gz`, Windows `.msi`, or portable `.zip`), verifies downloads against `SHA256SUMS.txt`, and upgrades cleanly.
- **10 Built-in Modes**:
  1. `ambient` — Real-time screen-reflect Aura
  2. `static` — Solid color
  3. `gradient` — Multi-zone color sweep + curated presets
  4. `wave` — Flowing rainbow or dual-tone wave
  5. `breathing` — Organic sinusoidal glow
  6. `matugen` — Live wallpaper / Windows DWM accent palette sync
  7. `audio` — Real-time FFT audio spectrum visualizer
  8. `custom` — **Custom LED Studio**: customize every individual LED's color (RGB sliders, swatches, `#RRGGBB` hex), per-LED brightness, and per-LED effect (`static`, `breathing`, `rainbow`, `off`)
  9. `off` — Blackout all zones
  10. `hardware` — Cleanly hands control back to Lenovo's built-in `Fn+Space` firmware lighting

---

## Installation

Download prebuilt packages for your platform from the **[GitHub Releases](https://github.com/Spacemanit/LOQ-Ambience/releases)** page:

### Windows 10 / 11
- **Installer (Recommended)**: Download `loq-ambience-v*-x86_64-windows.msi` and run it. Installs `loq-ambience` to `Program Files`, adds it to `PATH`, and creates a Start Menu shortcut.
- **Portable**: Download `loq-ambience-v*-x86_64-pc-windows-msvc.zip`, extract, and run `loq-ambience.exe`.

> **Windows Note:** If LOQ Ambience opens in Virtual Preview mode, disable **Windows 11 Dynamic Lighting** (*Settings → Personalization → Dynamic Lighting*) and close **Lenovo Vantage** / **Lenovo Legion Toolkit** if they hold exclusive HID control of the keyboard.

### Debian / Ubuntu / Linux Mint / Pop!_OS (`.deb`)
```bash
sudo apt install ./loq-ambience_*_amd64.deb
```
*(Automatically installs `/usr/bin/loq-ambience`, udev rules, and systemd user unit.)*

### Fedora / RHEL / openSUSE (`.rpm`)
```bash
sudo dnf install ./loq-ambience-*.x86_64.rpm
# or on openSUSE:
sudo zypper install ./loq-ambience-*.x86_64.rpm
```

### Arch Linux / CachyOS / EndeavourOS / Manjaro (`.pkg.tar.zst`)
```bash
sudo pacman -U ./loq-ambience-*-x86_64.pkg.tar.zst
```
An AUR-ready `PKGBUILD` is also included in [`packaging/arch/PKGBUILD`](packaging/arch/PKGBUILD).

### Generic Linux (Void, Gentoo, NixOS, Alpine, Manual `.tar.gz`)
```bash
tar -xzf loq-ambience-v*-x86_64-unknown-linux-gnu.tar.gz
cd loq-ambience-v*-x86_64-unknown-linux-gnu
./install.sh
```

### Build from Source (Linux & Windows)
```bash
git clone https://github.com/Spacemanit/LOQ-Ambience.git
cd LOQ-Ambience
cargo build --release
```
On Linux, you can also run `./install.sh` to build and install to `~/.local/bin/loq-ambience`.

### Linux One-Time Hardware Permission Setup (Manual/Source Installs)
Package installs (`.deb`, `.rpm`, `.pkg.tar.zst`) install udev rules automatically. If you built from source or used a user-only tarball install, run:
```bash
loq-ambience install-udev --apply
loq-ambience probe
```

---

## Usage

```bash
# Launch the interactive OLED Bento TUI (auto-starts the background daemon)
loq-ambience

# Quick CLI control (great for keybinds, scripts, & wallpaper hooks)
loq-ambience mode ambient --save
loq-ambience mode matugen
loq-ambience mode audio
loq-ambience mode static --color "#87d7ff" --brightness 80
loq-ambience mode custom
loq-ambience set-led 1 --color "#ff2a6d" --brightness 100 --effect breathing --activate --save
loq-ambience set --saturation 1.5 --smoothing 0.55 --region bottom --fps 30 --save

# Inspect status (or --json for Waybar / Quickshell / scripts)
loq-ambience status
loq-ambience status --json

# Probe detected RGB keyboard (HID LampArray / ITE 4-Zone) & zone coordinates
loq-ambience probe

# Stop daemon & restore built-in Fn+Space firmware lighting
loq-ambience stop

# Check for updates or install the latest GitHub Release (auto-detects OS/package & verifies SHA-256)
loq-ambience update --check
loq-ambience update

# Auto-start at login (systemd / XDG autostart on Linux, Startup registry key on Windows)
loq-ambience install-service --enable
loq-ambience uninstall-service
```

### Headless Daemon Options
```bash
# Run detached in the background (with system tray on Windows)
loq-ambience daemon --detach

# Run detached on Windows without the system tray icon
loq-ambience daemon --detach --no-tray
```

---

## TUI Controls
- **Mouse**: Click modes, presets, panels, LED tiles, quick swatches, or click/drag sliders directly; scroll wheel adjusts values
- `Tab` / `Shift+Tab`: Switch focus between panels (and between LED Map / LED Options in Custom Studio)
- `↑` / `↓` / `←` / `→` (or `h/j/k/l`): Navigate items, move across LEDs, or adjust sliders (`Shift+←/→` for fine RGB steps)
- `1`–`9`, `0`: Instant mode switch (`8` opens **Custom LED Studio**)
- `e`: Open the full-screen **Custom LED Studio** (`[` / `]` switches LEDs, `#` edits `#RRGGBB` hex, `r` resets selected LED to Static White, `R` or clicking **[R] Reset White** resets all LEDs to Static White, `Esc` returns to main view)
- `u`: Check & run the cross-platform updater (or click the header `↑ vX.Y.Z [u] Update` badge when available)
- `Space`: Quick toggle LEDs Off / On
- `s`: Save configuration to `config.toml`
- `L`: Toggle Daemon Logs overlay
- `r`: Retry HID RGB keyboard hardware connection
- `m`: Force-reload wallpaper / Windows accent palette
- `q`: Detach TUI (keeps background daemon running)
- `Q`: Stop daemon and restore Lenovo firmware lighting

---

## Requirements
- **Hardware**: Lenovo LOQ / Legion / IdeaPad Gaming RGB keyboard:
  - 24-zone HID LampArray (`048d:c693` ITE 8258 or any standard USB HID LampArray Usage Page `0x59`)
  - 4-zone ITE 8295 RGB (`048d:c995`, `c994`, `c993`, `c985`, `c984`, `c983`, `c975`, `c973`, `c965`, `c963`, `c955`)
- **Linux `ambient` mode**: wlroots Wayland compositor (`zwlr_screencopy_manager_v1`, e.g., Hyprland, Sway, Niri) or X11 session
- **Linux `audio` mode**: `parec` (PipeWire-Pulse / PulseAudio) or `pw-record` (PipeWire)
- **Windows**: Windows 10 or Windows 11 (x64)

## License
[MIT](LICENSE)
