#!/usr/bin/env bash
set -euo pipefail

out_dir="${1:-screenshots}"
cargo run --release --bin aec-studio-screenshots -- "$out_dir"
