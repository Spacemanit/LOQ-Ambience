# LOQ Ambience
<img width="1918" height="1069" alt="image" src="https://github.com/user-attachments/assets/bb37ab7a-daab-437b-97a5-229c8ce6b9c1" />


https://github.com/user-attachments/assets/40601ed0-3c9c-46c7-b175-903943512f9a



LOQ Ambience controls the RGB keyboard on supported Lenovo laptops running Linux or Windows. You can have the lights follow the colors on your screen, react to whatever's playing, or set each zone by hand.

It supports 24-zone HID LampArray keyboards, like the one in the LOQ 15AHP10, and ITE 8295 4-zone keyboards found in some LOQ, Legion, and IdeaPad Gaming models. If you're unsure about yours, run `loq-ambience probe` after installing to see what the app detects.

## Install

Download the x86-64 build for your system from [GitHub Releases][releases]. Run the Linux install commands from the folder where you downloaded the package.

| System | What to download and run |
| --- | --- |
| Windows 10 or 11 | Run the `.msi` and open **LOQ Ambience** from the Start menu. |
| Debian, Ubuntu, or Mint | Download the `.deb` and run `sudo apt install ./loq-ambience_*_amd64.deb`. |
| Fedora, RHEL, or openSUSE | Download the `.rpm` and run `sudo dnf install ./loq-ambience-*.x86_64.rpm` or `sudo zypper install ./loq-ambience-*.x86_64.rpm` on openSUSE. |
| Arch Linux and derivatives | Download the `.pkg.tar.zst` and run `sudo pacman -U ./loq-ambience-*-x86_64.pkg.tar.zst`. |
| Portable / manual install | On Windows, extract the ZIP and run `loq-ambience.exe`. On glibc-based Linux, extract the `.tar.gz` into its own folder and run `./install.sh`. |

The Linux tarball installs to `~/.local/bin` by default. Make sure that directory is on your `PATH`, then grant keyboard access once with `loq-ambience install-udev --apply`. The `.deb`, `.rpm`, and Arch packages install the access rules for you. The repo also includes an [Arch PKGBUILD](packaging/arch/PKGBUILD).

## First run

Run `loq-ambience` to open the terminal interface. On Windows, you can also launch it from Start after an MSI install. For the portable build, use `.\loq-ambience.exe` in PowerShell wherever the examples use `loq-ambience`.

Click a mode in the left sidebar or use <kbd>Tab</kbd> to move focus, then select it with the arrow keys and <kbd>Enter</kbd>. **Settings** shows the controls for the active mode. In color modes, open **Presets** to try a palette. Press <kbd>s</kbd> to save your settings or <kbd>?</kbd> to see the shortcuts.

| Mode | What it does |
| --- | --- |
| `ambient` | Matches the colors on your screen. On Linux, it needs an X11 session or a Wayland compositor with `wlr-screencopy` support. |
| `audio` | Moves the lights with your system audio. On Linux, install `parec` for PulseAudio or PipeWire-Pulse, or `pw-record` for PipeWire. |
| `matugen` | Follows your Windows accent color or a Linux theme palette from Matugen, ML4W, pywal, wallust, or Hyprland. Set `LOQ_AMBIENCE_COLORS_FILE` to point to your own palette file. |
| `static`, `gradient`, `wave`, `breathing` | Set a solid color, blend colors across zones, or run a wave or pulse. |
| `custom` | Give each zone its own color, brightness, and effect. |
| `off` | Turns the lights off. |
| `hardware` | Gives control back to the keyboard firmware so you can use <kbd>Fn</kbd> + <kbd>Space</kbd>. |

Press <kbd>q</kbd> to close the interface and keep the lights running. Press <kbd>Q</kbd> or run `loq-ambience stop` to stop the background process and restore Lenovo's lighting controls. On Windows, the tray icon lets you switch modes, change brightness, or reopen the interface.

## Customize individual zones

Choose **Custom** or press <kbd>8</kbd> to open the editor. Pick a zone in the map at the top, then change its color, brightness, or effect in the pane below. Click a swatch, use the RGB sliders, or press <kbd>#</kbd> to enter a hex color. Each zone can be static, breathing, rainbow, or off.

Both reset buttons set the affected zones to solid white (`#FFFFFF`) at 100% zone brightness.

- <kbd>r</kbd> or **Reset LED** resets the selected zone.
- <kbd>Shift</kbd> + <kbd>R</kbd> or **Reset White** resets all zones.
- <kbd>s</kbd> saves your layout. <kbd>Esc</kbd> returns to the main view with Custom mode still active.

## Command-line examples

```sh
# Set a solid color and remember it next time
loq-ambience mode static --color "#87d7ff" --brightness 80 --save

# Make the first zone breathe pink and switch to Custom mode
loq-ambience set-led 1 --color "#ff2a6d" --effect breathing --activate --save

# Read the current status from a script or status bar
loq-ambience status --json
```

Run `loq-ambience --help` for all commands. To start lighting when you sign in, run `loq-ambience install-service --enable`. To remove that startup entry, run `loq-ambience uninstall-service`.

## Updates

LOQ Ambience checks GitHub Releases in the background. Press <kbd>u</kbd> in the main view, use **Check for Updates** in the Windows tray, or run `loq-ambience update` when you're ready to install. The updater picks the package for your existing installation and checks it against the release's `SHA256SUMS.txt` before installing.

Use `loq-ambience update --check` to check without installing. To turn off background checks, set `auto_check_updates = false` in your config file and restart LOQ Ambience with `loq-ambience stop` followed by `loq-ambience`.

The config file lives at `~/.config/loq-ambience/config.toml` on Linux (under `$XDG_CONFIG_HOME` if set) or `%APPDATA%\loq-ambience\config.toml` on Windows.

## If the keyboard stays dark

In **Virtual Preview**, the lighting is shown in the terminal only. Run `loq-ambience probe` to see if the app can find your keyboard.

- On **Linux**, if you installed manually, run `loq-ambience install-udev --apply` to grant keyboard access.
- On **Windows**, try closing Lenovo Vantage or Legion Toolkit. On Windows 11, you can also turn off **Dynamic Lighting** under **Settings → Personalization**.

After making a change, press <kbd>r</kbd> from the main view to reconnect. Press <kbd>Shift</kbd> + <kbd>L</kbd> there to see the background process logs.

## Build from source

With a stable Rust toolchain and your platform's build tools installed, run the following commands.

```sh
git clone https://github.com/Spacemanit/LOQ-Ambience.git
cd LOQ-Ambience
cargo build --release --locked
```

From the repo folder, run `./target/release/loq-ambience` on Linux or `.\target\release\loq-ambience.exe` in PowerShell on Windows. On Linux, `./install.sh` builds and installs it to `~/.local/bin` by default.

## License

[MIT](LICENSE)

[releases]: https://github.com/Spacemanit/LOQ-Ambience/releases
