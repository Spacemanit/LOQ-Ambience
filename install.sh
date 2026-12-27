#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")"

echo ":: Building loq-ambience (release)..."
cargo build --release

echo ":: Installing to ~/.local/bin/loq-ambience..."
install -Dm755 target/release/loq-ambience "$HOME/.local/bin/loq-ambience"

echo
echo "Installed loq-ambience -> $HOME/.local/bin/loq-ambience"
echo "Next steps:"
echo "  1. Grant non-root hidraw access (one-time): loq-ambience install-udev --apply"
echo "  2. Launch the Bento TUI:                    loq-ambience"
echo "  3. Optional autostart service:              loq-ambience install-service --enable"
