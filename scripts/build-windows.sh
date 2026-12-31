#!/bin/bash
# Build ZED for Windows x86_64 from Linux (cargo-xwin + MSVC target).
# Needs: rustup target x86_64-pc-windows-msvc, cargo-xwin, clang/lld.
set -euo pipefail
cd "$(dirname "$0")/.."
export RUSTUP_HOME=${RUSTUP_HOME:-$HOME/workspace/tools/rustup}
export CARGO_HOME=${CARGO_HOME:-$HOME/workspace/tools/cargo}
export PATH=$CARGO_HOME/bin:$PATH
cargo xwin build --release -p zed-windows --target x86_64-pc-windows-msvc
ls -lh target/x86_64-pc-windows-msvc/release/ZED.exe
