# Benchmarks

Does CONSTRUKT give the **right** answers on real chip layouts, is it **fast**, and can an **AI agent** use it to answer real questions? These benchmarks check all three on open-source silicon: the [SkyWater SKY130](https://github.com/google/skywater-pdk-libs-sky130_fd_sc_hd) high-density standard cell library, which is used in real tape-outs.

Results below are from December 2026 on a 4-core cloud VM (Linux, 15 GB RAM), CONSTRUKT at the commit that added this folder. To reproduce everything, run `./run.sh`.

## The test designs

`build_design.py` takes all **437** `sky130_fd_sc_hd` cell layouts and places them in standard-cell rows the way a place-and-route tool does, mirroring every other row about the x-axis. It then reuses that block the ways real designs do:

| Design | What's in it | Size |
| --- | --- | --- |
| `sky130_rows.gds` (accuracy) | The rows block placed once as-is, once rotated 180°, and as a 2×1 array rotated 90° | 439 cells, **224,368** flattened shapes and labels |
| `sky130_scale.gds` (speed) | A 12×12 array of the rows block | **8.1 million** flattened shapes, 0.83 × 1.68 mm |

## 1. Accuracy against an independent oracle

`accuracy.py` flattens the design with **gdstk**, a separate, widely used layout library, and checks intersections with **shapely** (the GEOS geometry engine). For each random region (30% point probes, 40% windows up to 1 µm, 30% windows up to 10 µm), the set of shapes CONSTRUKT returns must equal the oracle's exactly: same layers, same bounding boxes down to the nanometer, same labels.

| Run | Queries | Shapes returned | Exact-match queries | Precision | Recall |
| --- | --- | --- | --- | --- | --- |
| Seed 130 | 2,000 | 79,138 | **2,000 / 2,000** | **100%** | **100%** |
| Seed 7 | 10,000 | 404,507 | **10,000 / 10,000** | **100%** | **100%** |

The total shape count also matches (224,368 vs 224,368). This covers mirrored rows, 90° and 180° rotations, arrays, wires (GDSII paths) and labels.

## 2. Speed

`speed.py` runs 5,000 random "what's here?" probes (windows up to 2 µm) on the 8.1 M-shape design. These are single-threaded release builds.

| Metric | Result |
| --- | --- |
| Read GDSII file (4.2 MB) | 17 ms |
| Flatten and build index (8.1 M shapes) | 3.2 s |
| Query latency, median | **35 µs** |
| Query latency, 99th percentile | 80 µs |
| Peak memory | 2.4 GB |

On the 224 k-shape accuracy design, the index builds in 79 ms and the median query takes 9 to 12 µs.

**Honest limit:** memory grows with the *flattened* design, at about 300 bytes per shape. That's fine for blocks and small chips, but a full modern SoC needs the planned hierarchy-aware index (see the roadmap).

## 3. Agent Q&A through the MCP server

This is the end-to-end test. Can an AI agent that knows nothing about the design answer engineers' questions correctly using only CONSTRUKT's MCP tools?

- **Questions:** 13 questions in [`agent/questions.json`](agent/questions.json), ranging from simple lookups ("what is the top cell?") to multi-step hierarchy reasoning ("how many copies of `inv_1` are placed in the whole design?"), exact region counts on metal 1, including inside the 180°-rotated copy, "which standard cell covers this point on diffusion?", and a negative check on an empty area.
- **Answer key:** [`agent/answers.json`](agent/answers.json) was computed independently with gdstk and shapely, not with CONSTRUKT.
- **Agent:** a Claude Sonnet sub-agent. It was allowed only to read the questions and call MCP tools through [`mcp_call.py`](mcp_call.py), which speaks the real MCP protocol to `construkt mcp`. It couldn't read the design file, the source code or the answers.
- **Grading:** [`agent/grade.py`](agent/grade.py) does exact matching (with a ±5 nm tolerance on the size question).

| Run | Score | Notes |
| --- | --- | --- |
| 1 | 12 / 13 | Missed the total-count question because `list_layouts` reported one "shapes" number that already included labels, and the agent added the labels again. |
| 2 (after fix) | **13 / 13** | `list_layouts` now reports `shapes` and `labels` separately. The agent made 21 MCP tool calls. Answers: [`agent/run2_agent_answers.json`](agent/run2_agent_answers.json). |

Both runs taught us something about tool design. Besides the count fix, the agent had to subtract look-alike labels (`VPWRIN`, `LOWLVPWR`) to count labels exactly equal to `VPWR`, so `find_labels` gained an `exact` option.

## Reproducing

```sh
./benchmarks/run.sh            # accuracy + speed (needs Rust, Python 3, git)
```

The agent benchmark needs an MCP-capable agent. Give it `agent/questions.json` and the `mcp_call.py` helper (or connect `construkt mcp target/bench/sky130_rows.gds` to your agent directly), then grade with `python agent/grade.py agent/answers.json <its answers> agent/questions.json`.

SKY130 cell layouts are © SkyWater Technology Foundry and Google, used under the Apache-2.0 license. The library is downloaded at a pinned revision and not stored in this repository.
