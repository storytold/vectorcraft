#!/bin/sh
# Builds the CSV Rows example panel plug-in.
# Needs the wasm32-unknown-unknown target: `rustup target add wasm32-unknown-unknown`.
set -eu
cd "$(dirname "$0")"
# An empty RUSTFLAGS replaces the `+simd128` flag that the repository's .cargo/config.toml sets for
# the web build: the plug-in host does not accept SIMD instructions.
RUSTFLAGS= cargo build --release --target wasm32-unknown-unknown
# Cargo writes to CARGO_TARGET_DIR (or CARGO_BUILD_TARGET_DIR) when one is set.
out="${CARGO_TARGET_DIR:-${CARGO_BUILD_TARGET_DIR:-target}}/wasm32-unknown-unknown/release/vectorcraft_plugin_csv_rows.wasm"
if [ ! -f "$out" ]; then
    echo "the build wrote no $out" >&2
    exit 1
fi
size=$(wc -c < "$out")
echo "built $out ($size bytes)"
