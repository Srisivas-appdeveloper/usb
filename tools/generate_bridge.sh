#!/usr/bin/env bash
# Regenerates the flutter_rust_bridge bindings after core/crates/api/src/api.rs
# changes. Requires: cargo install flutter_rust_bridge_codegen@2.13.0 --locked
set -euo pipefail
cd "$(dirname "$0")/../app"

flutter_rust_bridge_codegen generate
(cd ../core && cargo fmt --all)
