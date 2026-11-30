#!/usr/bin/env bash
set -eu
cd "$(dirname "$0")/.."
cargo build --locked --release -p live-document --target wasm32-unknown-unknown
wasm-bindgen --target web --out-dir web/public/wasm --out-name live_document "${CARGO_TARGET_DIR:-target}/wasm32-unknown-unknown/release/live_document.wasm"
pnpm --dir web install --frozen-lockfile
pnpm --dir web run build
