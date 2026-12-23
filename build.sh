#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
toolchain=+stable-x86_64-pc-windows-gnu
cargo "$toolchain" test --locked
cargo "$toolchain" build --release --locked
wc -c target/release/focus-clock-tracking.exe
