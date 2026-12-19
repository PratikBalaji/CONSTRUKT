#!/usr/bin/env bash
# Reproduces the CONSTRUKT benchmarks. Requires Rust, Python 3 and git.
set -euo pipefail
cd "$(dirname "$0")"
REPO="$(cd .. && pwd)"
WORK="${WORK:-$REPO/target/bench}"
SKY130_REV=ac7fb61f06e6470b94e8afdf7c25268f62fbd7b1
mkdir -p "$WORK"

if [ ! -d "$WORK/sky130_fd_sc_hd" ]; then
  git clone -q https://github.com/google/skywater-pdk-libs-sky130_fd_sc_hd "$WORK/sky130_fd_sc_hd"
fi
git -C "$WORK/sky130_fd_sc_hd" checkout -q "$SKY130_REV"

python3 -m venv "$WORK/venv"
"$WORK/venv/bin/pip" -q install -r requirements.txt
PY="$WORK/venv/bin/python"

"$PY" build_design.py "$WORK/sky130_fd_sc_hd" "$WORK"
echo "== Accuracy (2,000 queries, seed 130)"
"$PY" accuracy.py "$WORK/sky130_rows.gds" "$REPO"
echo "== Accuracy (10,000 queries, seed 7)"
"$PY" accuracy.py "$WORK/sky130_rows.gds" "$REPO" --queries 10000 --seed 7
echo "== Speed"
"$PY" speed.py "$WORK/sky130_scale.gds" "$REPO"
