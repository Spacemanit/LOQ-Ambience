# LOQ Ambience

Real-time **Aura / Ambilight** RGB keyboard controller, background daemon, and **OLED Bento-Grid TUI** written in Rust for **Lenovo LOQ & Legion** laptops (auto-detecting both **24-zone HID LampArray** ITE 8258 `048d:c693` and **4-zone ITE 8295** `048d:c9xx` keyboards) on **Linux / Wayland**.

## Features
- **Automatic Hardware Detection (`hidraw`)**: Direct kernel feature-report control (`HIDIOCGFEATURE` / `HIDIOCSFEATURE`) with zero external C library dependencies — automatically detects and configures:
  - **24-Zone HID LampArray** (Usage Page `0x59`, e.g., Lenovo LOQ 15AHP10 / ITE 8258 `048d:c693`)
  - **4-Zone ITE 8295 RGB** (Vendor Usage Page `0xFF89` / Report ID `0xCC`, e.g., Lenovo LOQ 15IRX9 `048d:c993` & 2020–2024+ LOQ / Legion / IdeaPad Gaming `048d:c955`–`c995`)
- **Real-Time Screen Aura (`ambient`)**: Native Wayland `zwlr_screencopy_manager_v1` capture via POSIX `memfd` SHM for smooth 30–60 FPS screen reflection — with vibrance boost, LED gamma correction, frame-rate-independent temporal smoothing, and selectable capture regions (`full`, `bottom`, `center`, `edges`).
- **9 Built-in Modes**:
  1. `ambient` — Real-time screen-reflect Aura
  2. `static` — Solid color
  3. `gradient` — Multi-zone color sweep + curated presets
  4. `wave` — Flowing rainbow or dual-tone wave
  5. `breathing` — Organic sinusoidal glow
  6. `matugen` — Auto-synced to `~/.config/ml4w/colors/colors.json` (or pywal / Hyprland Matugen colors), live-reloading when your wallpaper changes
  7. `audio` — PipeWire / PulseAudio FFT spectrum reactive mode (`parec` + 2048-pt Hann FFT)
  8. `off` — Blackout all zones
  9. `hardware` — Cleanly hands control back to Lenovo's built-in `Fn+Space` firmware lighting
- **Background Daemon + Unix Socket IPC**: Detach the TUI anytime (`q`) and lighting keeps running silently in the background. Stop cleanly (`Q` or `loq-ambience stop`) to restore firmware control.
- **OLED Bento-Grid TUI**: Pitch-black terminal UI with rounded Bento cards, a real-time 24-bit RGB keyboard matrix preview, smooth sliders, mode/preset pickers, live telemetry visualizer, and a timestamped daemon event journal.

## Requirements
- Linux with a supported Lenovo RGB keyboard:
  - **24-zone HID LampArray** (tested on **Lenovo LOQ 15AHP10** / `048d:c693` ITE 8258)
  - **4-zone ITE 8295 RGB** (tested on **Lenovo LOQ 15IRX9** / `048d:c993`, and supports `048d:c995`, `c994`, `c985`, `c984`, `c983`, `c975`, `c973`, `c965`, `c963`, `c955`)
- Rust toolchain (`cargo` / `rustc`)
- Wayland compositor implementing `zwlr_screencopy_manager_v1` (e.g. Hyprland, Niri, Sway) for `ambient` mode
- `parec` & `pactl` (PipeWire-Pulse) for `audio` mode

## Installation

```bash
git clone https://github.com/Spacemanit/LOQ-Ambience.git
cd LOQ-Ambience
chmod +x install.sh
./install.sh
```

### One-Time Hardware Permission Setup (`udev`)
Linux restricts `/dev/hidraw*` to `root` by default. Install the udev rule (`/etc/udev/rules.d/60-loq-ambience.rules`) to grant non-root access to supported 24-zone (`048d:c693`) and 4-zone (`048d:c9xx`) Lenovo ITE RGB controllers:

```bash
loq-ambience install-udev --apply
loq-ambience probe
```

## Usage

```bash
# Launch the interactive OLED Bento TUI (auto-starts the background daemon)
loq-ambience

# Quick CLI control (great for Hyprland keybinds & wallpaper hooks)
loq-ambience mode ambient --save
loq-ambience mode matugen
loq-ambience mode audio
loq-ambience mode static --color "#87d7ff" --brightness 80
loq-ambience set --saturation 1.5 --smoothing 0.55 --region bottom --fps 30 --save

# Inspect status (or --json for Waybar / Quickshell widgets)
loq-ambience status
loq-ambience status --json

# Probe detected RGB keyboard (HID LampArray / ITE 4-Zone) & zone coordinates
loq-ambience probe

# Stop daemon & restore built-in Fn+Space firmware lighting
loq-ambience stop

# Auto-start with your graphical session (systemd user unit)
loq-ambience install-service --enable
```

## TUI Controls
- `Tab` / `Shift+Tab`: Switch focus between **Modes**, **Presets**, and **Live Controls**
- `↑` / `↓` (or `j` / `k`): Navigate items
- `←` / `→` (or `h` / `l`) or mouse scroll: Adjust sliders / cycle options & color swatches
- `1`–`9`: Instant mode switch
- `Space`: Quick toggle LEDs Off / On
- `s`: Save configuration to `~/.config/loq-ambience/config.toml`
- `r`: Retry HID RGB keyboard hardware connection
- `m`: Force-reload Matugen wallpaper palette
- `q`: Detach TUI (keeps background daemon running)
- `Q`: Stop daemon and restore Lenovo firmware lighting

## License
[MIT](LICENSE)
