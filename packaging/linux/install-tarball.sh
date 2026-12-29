#!/bin/sh
set -eu

here=$(CDPATH='' cd "$(dirname "$0")" && pwd)
binary=${LOQ_INSTALL_BINARY:-"$here/loq-ambience"}
case "$*" in
    ""|--system) ;;
    -h|--help) echo "Usage: $0 [--system]"; exit 0 ;;
    *) echo "Usage: $0 [--system]" >&2; exit 2 ;;
esac

if [ "$(id -u)" = 0 ] || [ "${1:-}" = --system ]; then
    bindir=/usr/local/bin
    if [ "$(id -u)" != 0 ]; then
        set -- sudo
    else
        set --
    fi
    "$@" install -Dm755 "$binary" "$bindir/loq-ambience"
    "$@" install -Dm644 "$here/60-loq-ambience.rules" /etc/udev/rules.d/60-loq-ambience.rules
    if command -v udevadm >/dev/null 2>&1; then
        "$@" udevadm control --reload-rules || true
        "$@" udevadm trigger --action=add --subsystem-match=hidraw || true
    fi
    echo "Installed keyboard access rules. If needed, run loq-ambience install-udev --apply"
else
    bindir=$HOME/.local/bin
    install -Dm755 "$binary" "$bindir/loq-ambience"
    echo "Grant keyboard access once with loq-ambience install-udev --apply"
fi

echo "Installed $bindir/loq-ambience"
case ":$PATH:" in
    *":$bindir:"*) ;;
    *) echo "Add $bindir to your PATH." ;;
esac
echo "For optional systemd autostart, run loq-ambience install-service --enable as your desktop user."
echo "Launch with loq-ambience"
