#!/bin/sh
set -eu
cd "$(dirname "$0")/../web"
rustc --edition 2024 --crate-type cdylib --target wasm32-unknown-unknown -C opt-level=3 -C panic=abort -C strip=symbols -o src/lib/review.wasm review.rs
