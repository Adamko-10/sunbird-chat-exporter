#!/bin/bash
# Builds the plugin file and tests it in Sunbird's runtime:   bash build.sh [scenario... | all]
# Needs Sunbird's source, v0.8.7, in ../../../sunbird-ref/src. LOCK can name a command that goes in front of every
# cargo call (this PC shares its memory between several builds).
set -e
cd "$(dirname "$0")"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
JOBS="${JOBS:-2}"
# Rust writes the places of source files into programs, and with them the name of the PC's user. They're cut off here;
# "pack" refuses a file that still has one.
native() { if command -v cygpath > /dev/null; then cygpath -w "$1"; else echo "$1"; fi; }
CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$(native "$HOME")=home"$'\x1f'"--remap-path-prefix=$(native "$(cd ../.. && pwd)")=chat-exporter-rs" \
    $LOCK cargo build -j "$JOBS" --release --target wasm32-unknown-unknown
$LOCK cargo build -j "$JOBS" --release --manifest-path test-host/stand-in/Cargo.toml
$LOCK cargo build -j "$JOBS" --release --manifest-path test-host/Cargo.toml
HOST="$CARGO_TARGET_DIR/release/chat-exporter-test-host.exe"
"$HOST" pack "$CARGO_TARGET_DIR/wasm32-unknown-unknown/release/chat_exporter_sunbird.wasm" "$CARGO_TARGET_DIR/chat-exporter.wasm"
"$HOST" run "$CARGO_TARGET_DIR/chat-exporter.wasm" "$CARGO_TARGET_DIR/release/stand_in.dll" "$@"
