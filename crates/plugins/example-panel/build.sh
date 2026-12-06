#!/bin/sh
# Builds the CSV Rows example panel plug-in.
# Needs the wasm32-unknown-unknown target: `rustup target add wasm32-unknown-unknown`.
set -eu
cd "$(dirname "$0")"
# An empty RUSTFLAGS replaces the `+simd128` flag that the repository's .cargo/config.toml sets for
# the web build: the plug-in host does not accept SIMD instructions.
RUSTFLAGS= cargo build --release --target wasm32-unknown-unknown
out=target/wasm32-unknown-unknown/release/vectorcraft_plugin_csv_rows.wasm
echo "built crates/plugins/example-panel/$out ($(wc -c < "$out") bytes)"
