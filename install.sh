#!/bin/sh
set -eu

cd "$(dirname "$0")"
case "$*" in
    ""|--system) ;;
    *) exec ./packaging/linux/install-tarball.sh "$@" ;;
esac

echo "Building LOQ Ambience..."
cargo build --release --locked
LOQ_INSTALL_BINARY="${CARGO_TARGET_DIR:-target}/release/loq-ambience" \
    exec ./packaging/linux/install-tarball.sh "$@"
