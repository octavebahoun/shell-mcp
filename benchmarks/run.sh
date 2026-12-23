#!/bin/sh
# Campagne complète sans privilèges : micro Rust, quick, full, perf, stabilité, rapport.
# Paramètres : SHELL_MCP_BIN, BENCH_STABILITY_DUREE (défaut 1800 s).
set -eu
cd "$(dirname "$0")/.."
export SHELL_MCP_BIN="${SHELL_MCP_BIN:-./target/release/shell-mcp}"
cargo build --release --offline
cargo build --release --offline --manifest-path benchmarks/micro/Cargo.toml
./benchmarks/micro/target/release/shell-mcp-microbench > benchmarks/results/micro.json
python3 benchmarks/bencher.py --mode quick
python3 benchmarks/bencher.py --mode full
python3 benchmarks/stability.py --duree "${BENCH_STABILITY_DUREE:-1800}" --intervalle 30 --repos-final 60
python3 benchmarks/report.py
echo "campagne terminée : voir benchmarks/results/rapport.md"
