#!/usr/bin/env bash
# Reproduces the CONSTRUKT benchmarks. Requires Rust, Python 3 and git.
set -euo pipefail
cd "$(dirname "$0")"
REPO="$(cd .. && pwd)"
WORK="${WORK:-$REPO/target/bench}"
SKY130_REV=ac7fb61f06e6470b94e8afdf7c25268f62fbd7b1
CARAVEL_REV=f534826abc72af4f9d467446b8b82c9471df68da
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

echo "== OASIS: the same designs saved by gdstk and KLayout"
"$PY" to_oasis.py "$WORK/sky130_rows.gds" "$WORK"
"$PY" to_oasis.py "$WORK/sky130_scale.gds" "$WORK" --flat
for v in gdstk klayout klayout_plain; do
  echo "accuracy, $v:"; "$PY" accuracy.py "$WORK/sky130_rows_$v.oas" "$REPO"
done
for v in klayout klayout_flat; do
  echo "speed, $v:"; "$PY" speed.py "$WORK/sky130_scale_$v.oas" "$REPO"
done

echo "== Speed at chip scale (808 M shapes)"
"$PY" tile.py "$WORK/sky130_scale.gds" "$WORK/sky130_chip.gds"
"$PY" speed.py "$WORK/sky130_chip.gds" "$REPO"

echo "== Netlist readers on every SKY130 cell (SPICE, CDL, Verilog)"
cargo build -q --release --manifest-path "$REPO/Cargo.toml" -p construkt-netlist --example parse
cargo build -q --release --manifest-path "$REPO/Cargo.toml" -p construkt-graph --example dump_pins
CELLS="$WORK/sky130_fd_sc_hd/cells"
for ext in spice cdl v; do
  find "$CELLS" -name "*.$ext" -print0 | xargs -0 "$REPO/target/release/examples/parse" > "$WORK/parse_$ext.tsv"
  echo "$ext: $(grep -vc '^  ' "$WORK/parse_$ext.tsv") files, $(grep -c ERROR "$WORK/parse_$ext.tsv" || true) errors"
done

echo "== Netlist connectivity vs SpyDrNet (Caravel user project)"
GL="$WORK/caravel_gl"
mkdir -p "$GL"
for f in user_project_wrapper.v user_proj_example.v; do
  [ -f "$GL/$f" ] || curl -sfL -o "$GL/$f" \
    "https://raw.githubusercontent.com/efabless/caravel_user_project/$CARAVEL_REV/verilog/gl/$f"
done
(cd netlist && "$PY" accuracy.py "$REPO" user_project_wrapper "$GL/user_project_wrapper.v" "$GL/user_proj_example.v")

echo "== Layout vs netlist (Caravel user_proj_example) vs gdstk + SpyDrNet"
GDS="$WORK/caravel_gds"
mkdir -p "$GDS"
[ -f "$GDS/user_proj_example.gds" ] || curl -sfL -o "$GDS/user_proj_example.gds" \
  "https://raw.githubusercontent.com/efabless/caravel_user_project/$CARAVEL_REV/gds/user_proj_example.gds"
cargo build -q --release --manifest-path "$REPO/Cargo.toml" -p construkt-cli
"$PY" xref/check.py "$REPO" "$GDS/user_proj_example.gds" "$GL/user_proj_example.v"

echo "== Nets followed through metal vs KLayout and the netlist"
cargo build -q --release --manifest-path "$REPO/Cargo.toml" -p construkt-xref --example trace_all
STACK="$REPO/crates/construkt-xref/stacks/sky130.txt"
"$REPO/target/release/examples/trace_all" "$STACK" "$GDS/user_proj_example.gds" "$GL/user_proj_example.v" > "$WORK/traced.jsonl"
"$PY" xref/trace.py "$STACK" "$GDS/user_proj_example.gds" "$WORK/traced.jsonl"

echo "== Instance matching and combined search vs the placement file"
DEF="$WORK/caravel_gds/user_proj_example.def"
[ -f "$DEF" ] || curl -sfL -o "$DEF" \
  "https://raw.githubusercontent.com/efabless/caravel_user_project/$CARAVEL_REV/def/user_proj_example.def"
cargo build -q --release --manifest-path "$REPO/Cargo.toml" -p construkt-xref --example link_all
cargo build -q --release --manifest-path "$REPO/Cargo.toml" -p construkt-search --example batch_search
"$REPO/target/release/examples/link_all" "$STACK" "$GDS/user_proj_example.gds" "$GL/user_proj_example.v" > "$WORK/links.tsv"
"$PY" xref/links.py "$GDS/user_proj_example.gds" "$DEF" "$WORK/links.tsv"
"$PY" search/check.py "$REPO" "$GDS/user_proj_example.gds" "$GL/user_proj_example.v" "$DEF"

echo "== Every cited source, looked up with other tools"
cargo build -q --release --manifest-path "$REPO/Cargo.toml" -p construkt-answer --example batch_ask
"$PY" answer/citations.py "$REPO" "$STACK" "$GDS/user_proj_example.gds" "$GL/user_proj_example.v" "$DEF"

echo "== Answer key for the agent's wiring questions, computed again"
mkdir -p "$WORK/agent"
"$PY" agent_netlist_questions.py "$WORK/sky130_fd_sc_hd" "$STACK" "$GDS/user_proj_example.gds" "$GL/user_proj_example.v" "$DEF" "$WORK/agent"
diff "$WORK/agent/netlist_answers.json" agent/netlist_answers.json && echo "same answers"

echo "== Look-alike search: does each cell find its other drive strengths?"
cargo build -q --release --manifest-path "$REPO/Cargo.toml" -p construkt-embed --example families
FAM="$REPO/target/release/examples/families"
echo "layout:"; "$FAM" layout "$WORK/sky130_rows.gds" | head -4
echo "spice:";  find "$CELLS" -name "*.spice" -print0 | xargs -0 "$FAM" netlist | head -4
echo "cdl:";    find "$CELLS" -name "*.cdl" -print0 | xargs -0 "$FAM" netlist | head -4

if [ -n "${CONSTRUKT_TEXT_MODEL:-}" ] && [ -n "${ORT_DYLIB_PATH:-}" ]; then
  echo "== Search by meaning: library descriptions vs CONSTRUKT's cell descriptions"
  cargo run -q --release --manifest-path "$REPO/Cargo.toml" -p construkt-text --example describe_eval -- \
    "$CONSTRUKT_TEXT_MODEL" "$ORT_DYLIB_PATH" "$CELLS"
else
  echo "== Search by meaning: skipped (set CONSTRUKT_TEXT_MODEL and ORT_DYLIB_PATH to run)"
fi
