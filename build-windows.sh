#!/usr/bin/env bash

set -euo pipefail

script_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
cd "$script_dir"

target="${WINDOWS_TARGET:-x86_64-pc-windows-gnu}"

rustup target add "$target"
cargo build --release --locked --target "$target" "$@"
