# Benchmarks

Does CONSTRUKT give the **right** answers on real chip layouts and netlists, is it **fast**, and can an **AI agent** use it to answer real questions? These benchmarks check all three on open-source silicon: the [SkyWater SKY130](https://github.com/google/skywater-pdk-libs-sky130_fd_sc_hd) high-density standard cell library, which is used in real tape-outs, and a SKY130 chip netlist from Efabless' [Caravel user project](https://github.com/efabless/caravel_user_project).

Results below are from December 2026 on a 4-core cloud VM (Linux, 15 GB RAM), CONSTRUKT at the commit that added this folder. To reproduce everything, run `./run.sh`.

## The test designs

`build_design.py` takes all **437** `sky130_fd_sc_hd` cell layouts and places them in standard-cell rows the way a place-and-route tool does, mirroring every other row about the x-axis. It then reuses that block the ways real designs do:

| Design | What's in it | Size |
| --- | --- | --- |
| `sky130_rows.gds` (accuracy) | The rows block placed once as-is, once rotated 180°, and as a 2×1 array rotated 90° | 439 cells, **224,368** flattened shapes and labels |
| `sky130_scale.gds` (speed) | A 12×12 array of the rows block | **8.1 million** flattened shapes, 0.83 × 1.68 mm |
| `sky130_chip.gds` (scale) | A 10×10 array of the speed design, made by [`tile.py`](tile.py) | **808 million** flattened shapes, 8.4 × 16.9 mm (bigger than most real chips) |

## 1. Accuracy against an independent oracle

`accuracy.py` flattens the design with **gdstk**, a separate, widely used layout library, and checks intersections with **shapely** (the GEOS geometry engine). For each random region (30% point probes, 40% windows up to 1 µm, 30% windows up to 10 µm), the set of shapes CONSTRUKT returns must equal the oracle's exactly: same layers, same bounding boxes down to the nanometer, same labels.

| Run | Queries | Shapes returned | Exact-match queries | Precision | Recall |
| --- | --- | --- | --- | --- | --- |
| Seed 130 | 2,000 | 79,138 | **2,000 / 2,000** | **100%** | **100%** |
| Seed 7 | 10,000 | 404,507 | **10,000 / 10,000** | **100%** | **100%** |

The total shape count also matches (224,368 vs 224,368). This covers mirrored rows, 90° and 180° rotations, arrays, wires (GDSII paths) and labels.

## 2. Speed

`speed.py` runs 5,000 random "what's here?" probes (windows up to 2 µm). These are single-threaded release builds. Peak memory is for the whole query program, including the 100,000 results it keeps for checking.

| Metric | 8.1 M shapes | 808 M shapes |
| --- | --- | --- |
| Read GDSII file (4.2 MB) | 17 ms | 24 ms |
| Build index | **23 ms** | **23 ms** |
| Query latency, median | **11 µs** | **12 µs** |
| Query latency, 99th percentile | 56 µs | 60 µs |
| Peak memory | **86 MB** | **85 MB** |

Both designs cost the same because the index keeps the design's hierarchy: each cell gets its own small map, stored once however many times it is placed, and a query only walks into the copies that overlap it. On the 224 k-shape accuracy design, the index builds in about 35 ms and the median query takes 8 to 11 µs.

Before this index (December 2026, flattening every shape first), the 8.1 M-shape design took 3.2 s to build and 2.4 GB of memory, with a 35 µs median query. The 808 M-shape design would have needed about 240 GB.

**Honest limit:** a design stored *flat*, with millions of shapes in one cell, still costs memory per shape, about 375 bytes for the file and the map together (see benchmark 7). Most tools write hierarchical files.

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

### Wiring questions on a real chip

The same test, now with layout, netlist and layer stack loaded together, on the Caravel example project (487,167 cell instances).

- **Questions:** 19 questions in [`agent/netlist_questions.json`](agent/netlist_questions.json): counting cells and pins, finding what drives or reads a net, going two steps back, the shortest path between two cells, and five that need both files, such as "which net is the metal at this point part of?" and "where is the cell that `hold84` drives?". One asks about an instance that does not exist.
- **Answer key:** [`agent/netlist_answers.json`](agent/netlist_answers.json) was computed by [`agent_netlist_questions.py`](agent_netlist_questions.py) without CONSTRUKT: from the netlist read as plain text, the pin directions in SKY130's own Verilog models, the DEF file from section 10, and KLayout.
- **Agent:** a Claude Sonnet sub-agent with the same rules as above. A log of its tool calls was kept.

| Run | Score | Notes |
| --- | --- | --- |
| 1 | **19 / 19** | 36 MCP tool calls. Answers: [`agent/netlist_agent_answers.json`](agent/netlist_agent_answers.json). |

The agent also told us what slowed it down, and we fixed two of those things after the run. `netlist_summary` listed up to 1,000 chip pins and buried the counts, so it now lists 50. Finding the net with the most pins took eight searches, so `find_nets` can now sort by pin count.

**Honest limits:** this is one run of one model on 19 questions. The agent was told not to open the design files. The call log fits its answers, but nothing technically stopped it.

## 4. Netlist connectivity against an independent library

The design is the gate-level netlist of Caravel's example user project: a wrapper module plus the placed-and-routed `user_proj_example` block, with **487,167** cell instances (most are fill, tap and decap cells) and **1,812,541** pins. Loading it exercises hierarchy, buses, escaped names and power nets.

[`netlist/accuracy.py`](netlist/accuracy.py) flattens the design twice, once with CONSTRUKT and once with **SpyDrNet** (an open-source netlist library from BYU), then compares the answer to "which pins share a wire?" for every pin. The two must split the pins into exactly the same groups.

| Check | Result |
| --- | --- |
| Pins found | 1,812,541 vs 1,812,541 |
| Connected nets with identical pin sets | **760 / 760** |
| Load and flatten time | **1.7 s** (CONSTRUKT: 1.2 s parse + 0.5 s graph) vs 70 s (SpyDrNet) |
| Peak memory | **650 MB** (was 1.07 GB) |

Two spelling differences had to be bridged in the comparison script, not in CONSTRUKT: SpyDrNet keeps the leading backslash of escaped names (`\clkbuf_0_counter.clk`), and it models `assign` statements as pseudo-cells instead of plain wires.

The SPICE and CDL readers were checked on all of `sky130_fd_sc_hd`: all 437 `.spice` files (8,349 devices) and all 437 `.cdl` files (5,410 devices, with pin directions from `*.PININFO`) parse with no errors or warnings. The device counts match a plain line count of each file. All 2,218 Verilog files in the library also parse. The behavioral models produce expected warnings for skipped simulation-only code.

Memory went from 1.07 GB to 650 MB with two changes. While reading, each of the file's roughly 20 million words now points into the file's text instead of holding a copy. Line numbers are worked out only when a warning needs one. In the finished wiring diagram, cell names, pin names and the name lookups share one copy of each name, so the diagram itself went from 209 MB to 180 MB, about 100 bytes per pin (measured by counting allocations). The peak is now while reading, when the file's text, its words and the parsed netlist are all in memory at once.

## 5. Look-alike search with design fingerprints

CONSTRUKT can answer "what else looks like this?" without an AI model: it builds a small numeric fingerprint for each layout cell (which layers it uses and how much, how many shapes, its pin labels), each netlist module (what parts it is built from and how they are wired) and each instance (its cell type and its neighbors). Two fingerprints are compared part by part, and the result is a score from 0 to 1.

To test this without hand-made answer keys, we use a fact baked into every standard-cell library: the same logic function comes in several drive strengths (`nand2_1`, `nand2_2`, `nand2_4` are all two-input NAND gates, just bigger). For every cell that has such a sibling, [`families.rs`](../crates/construkt-embed/examples/families.rs) asks for its closest match and checks whether it is the same function. The fingerprints never see cell names, so the names are an independent answer key.

| Source (all of `sky130_fd_sc_hd`) | Cells with a sibling | Closest match is a sibling | Sibling in top 5 | Random guess |
| --- | --- | --- | --- | --- |
| Layout (GDSII) | 403 | **49.6%** | **84.6%** | 0.5% |
| SPICE netlists | 397 | **48.9%** | **88.9%** | 0.6% |
| CDL netlists (with pin directions) | 397 | **86.1%** | **94.0%** | 0.6% |

Instance search scans every instance: asking which flip-flops in the 487,167-instance Caravel netlist are wired like `_277_` takes **2.1 s** including reading the file, and the top five answers are other flip-flops of the same type with the same kinds of neighbors (scores 0.995 to 0.999).

**Honest limits:**

- Most misses are AND-OR versus OR-AND gates (`a21oi` versus `o21ai`). These are mirror images of each other, built from the same number and kind of parts, so their fingerprints come out nearly identical. Telling them apart needs to know which transistors are chained in series, which the fingerprints do not capture yet.
- The block weights were picked by hand while looking at this same library, so these numbers are a best case. A second library would be a fairer test.
- Sizes of the same gate often score exactly alike, so ties are common. The benchmark sorts cells by name first so that ties break the same way on every run.
- Matching is a straight comparison against every candidate. That is exact and fast for libraries and modules (thousands of items) but would need an index for millions.

## 6. Search by meaning with a local text model

This one is optional, like the feature it tests. It needs CONSTRUKT built with `--features text-model`, an ONNX Runtime library and a model folder (see [Search by meaning](../docs/text-model.md)). We used `all-MiniLM-L6-v2` and ONNX Runtime 1.32.

Every cell family in SKY130 comes with a one-line description written by the library's authors, such as "2-input NAND." or "Delay flop, inverted reset, inverted clock, complementary outputs." [`describe_eval.rs`](../crates/construkt-text/examples/describe_eval.rs) uses each description as a question. The candidates are all 437 cells, each described by CONSTRUKT from its CDL netlist (its name split into words, its pins and its transistors). A hit means a cell of the right family comes back. CONSTRUKT never sees the library's descriptions except as questions.

| Method | Questions | Right family first | Right family in top 5 |
| --- | --- | --- | --- |
| Text model (`all-MiniLM-L6-v2`) | 163 | **11.7%** | **25.2%** |
| Fuzzy names (built in, no model) | 163 | 7.4% | 16.0% |
| Random guess | 163 | 0.6% | about 3% |

**Honest reading:** the text model is clearly better than name matching, but modest on this test. SKY130 names are abbreviations (`a21boi`, `dlxbn`) that a general text model has never seen. A typical miss is "2-input AND into first input of 4-input OR," which finds `or4b` (a 4-input OR with one inverted input) instead of `a2111o`. The model does best on ordinary prose. When you already have an example cell, the structural fingerprints in benchmark 5 are the better tool. The whole run, including loading the model and embedding all 437 descriptions, takes about 3 seconds on 4 CPU cores.

## 7. OASIS files from different writers

OASIS lets each writer pick its own shortcuts, so a reader that only handles one tool's files isn't much use. [`to_oasis.py`](to_oasis.py) saves the accuracy design three ways, with two separate tools, and benchmark 1's oracle (gdstk reading the same OASIS file, plus shapely) checks 2,000 random regions on each:

| File | Written by | Size (GDSII: 4.2 MB) | Exact-match queries | Shapes |
| --- | --- | --- | --- | --- |
| `sky130_rows_gdstk.oas` | gdstk, compressed | 0.45 MB | **2,000 / 2,000** | 224,368 vs 224,368 |
| `sky130_rows_klayout.oas` | KLayout, compressed blocks, name tables at the end | 0.35 MB | **2,000 / 2,000** | 224,368 vs 224,368 |
| `sky130_rows_klayout_plain.oas` | KLayout, uncompressed | 0.53 MB | **2,000 / 2,000** | 224,368 vs 224,368 |

Precision and recall are 100% on all three. The crate's own tests add small files from both writers that use every shape type (circles, trapezoids, paths with each end style, labels, every repeat pattern), checked against gdstk, plus hand-made files for the rarer parts of the format that neither writer produces, and 20,000 corrupted files that must give an error instead of a crash.

Speed on the 8.1 M-shape design, saved as OASIS by KLayout:

| File | Size | Read | Build index | Peak memory | Median query |
| --- | --- | --- | --- | --- | --- |
| Hierarchical (`sky130_scale_klayout.oas`) | 0.35 MB | 19 ms | 23 ms | 80 MB | 13 µs |
| Already flat (`sky130_scale_klayout_flat.oas`) | 1.3 MB | 0.7 s | 3.2 s | 3.0 GB | 58 µs |

The hierarchical file performs like the GDSII version in benchmark 2. The flat one has 8.1 million shapes in a single cell, so there is no hierarchy to save memory with.

## 8. Layout against netlist

The real layout of Caravel's `user_proj_example` (53 MB of GDSII, from the same pinned commit as the netlist in benchmark 4) checked against its gate-level netlist with `construkt compare`. [`xref/check.py`](xref/check.py) computes the same numbers independently: **gdstk** counts the layout's copies of each cell, and **SpyDrNet** counts the netlist's instances and lists its nets.

| Check | CONSTRUKT | gdstk + SpyDrNet |
| --- | --- | --- |
| Cell types in the netlist | 57 | 57 |
| Cell types with the same count in the layout | **57** | 57 |
| Labels in the layout's top cell | 578 | 578 |
| Labels that name a netlist net | **578** | 578 |

The whole comparison, including reading both files, takes 2.7 s (SpyDrNet alone takes over a minute to read the netlist). To check that disagreements are caught, we deleted one `nand2_1` instance from the netlist. CONSTRUKT reported 56 of 57 types and listed `sky130_fd_sc_hd__nand2_1` (netlist 7, layout 8) first. SpyDrNet represents each Verilog `assign` as a made-up cell type; the script leaves those out, since they are wires.

## 9. Following nets through metal

`construkt trace` follows a net from shape to touching shape and through the vias between layers. We ran it on the same Caravel layout as benchmark 8, with the built-in SKY130 layer stack, and checked it two ways.

**Against KLayout.** KLayout, a separate layout tool, extracts the connectivity of the whole layout from the same layer stack. For every net that a top-cell label names, [`xref/trace.py`](xref/trace.py) compares the area both tools found, layer by layer. A single missing or extra shape counts as a failure.

**Against the netlist.** [`trace_all.rs`](../crates/construkt-xref/examples/trace_all.rs) also starts from every signal pin of every placed cell, with no net names involved, and collects the cell pins it can reach. Those groups of pins must be the netlist's nets.

| Check | Result |
| --- | --- |
| Labeled signal nets with exactly KLayout's metal | **541 / 541** (3,600 shapes) |
| Labeled signal nets whose cell pins match the netlist | **541 / 541** |
| Signal nets rebuilt from 2,329 cell pins that match the netlist | **758 / 758** |
| Time per labeled net, median | **0.7 ms** |

**Honest limits:**

- The two power nets are left out. They reach all 487,167 cells through more than 4 million shapes, and a trace stops at 100,000 by default (after about 0.3 s) and says so.
- Pins are compared by cell type and pin name, since a layout doesn't record the netlist's instance names. Two nets that reach the same kinds of pins could be swapped without this check noticing. The KLayout check would notice.
- This is a small design with few signal wires: most of its cells are filler. The nets are real, routed over up to four metal layers, but none has more than 81 shapes.

## 10. Matching instances and combined search

The place-and-route tool that drew the Caravel example also wrote a DEF file, which lists where it put each of the 487,167 instances, by name. CONSTRUKT never reads that file, so it is an independent answer key for two things.

**Which placed cell is which netlist instance.** A GDSII file doesn't name its instances. CONSTRUKT works the names out from the wiring, starting at the labeled nets. [`xref/links.py`](xref/links.py) checks that each matched cell has the type and position that the DEF file gives for that instance.

**Combined searches.** [`search/check.py`](search/check.py) asks 1,000 random questions, each with a cell to resemble and a region. Three in four also name a net. The expected cells come from the DEF file's positions and a plain text search of the netlist. The set of cells must be exactly right and ordered by score.

| Check | Result |
| --- | --- |
| Matched instances confirmed by the DEF file | **771 / 771** |
| Searches that return exactly the expected cells | **1,000 / 1,000** (2,073 cells; 464 answers are empty) |
| Time to match all instances | 0.7 s |
| Time per search, median | about 2 ms |

**Honest limits:**

- Of the 1,464 instances on signal nets, 693 stay unmatched. All are antenna diodes with an identical twin on the same net, which wiring cannot tell apart. The other 485,703 instances are cells such as filler, which touch only power.
- This checks which cells are returned, not whether the most similar one comes first. How good the likeness scores are is benchmark 5.

## 11. Every cited source, looked up

An answer from `construkt ask` (or the `gather_facts` agent tool) is a list of facts, and each fact names one source. [`answer/citations.py`](answer/citations.py) asks 1,515 questions about the Caravel example, goes to every source with other tools, and checks that the fact is true there. The questions cover all 758 signal nets and all 57 cell types, plus random instances, points and connections.

- **Netlist lines** are read as plain text: is that instance on that line, with that net on that pin?
- **Shapes and labels** are looked up in KLayout: is there a shape on that layer with exactly that box, in that cell? KLayout also works out by itself which net each shape belongs to.
- **Placed cells** are compared with the DEF file from section 10, which CONSTRUKT never reads.

| Check | Result |
| --- | --- |
| Facts confirmed at the source they cite | **16,701 / 16,701** (5,916 in the netlist, 10,785 in the layout) |
| Time per question, median | about 1 ms |

To test the check itself, we made the line, box or net of 9,778 facts slightly wrong. It caught every one.

**Honest limits:** this checks that what CONSTRUKT says is true, not that it says everything. For example, power nets are too large to follow by default. Their metal is reported as unknown, with a note.

## Reproducing

```sh
# optional: also run benchmark 6
export CONSTRUKT_TEXT_MODEL=/path/to/all-MiniLM-L6-v2 ORT_DYLIB_PATH=/path/to/libonnxruntime.so
./benchmarks/run.sh            # layout accuracy + speed (GDSII and OASIS), netlist accuracy, net tracing, combined search, cited sources, look-alike search (needs Rust, Python 3, git)
```

The agent benchmark needs an MCP-capable agent. Give it `agent/questions.json` and the `mcp_call.py` helper (or connect `construkt mcp target/bench/sky130_rows.gds` to your agent directly), then grade with `python agent/grade.py agent/answers.json <its answers> agent/questions.json`. For the wiring questions, use `agent/netlist_questions.json` and `agent/netlist_answers.json`, and serve `user_proj_example.gds`, `user_proj_example.v` and `cells.cdl` with `--stack sky130`. `run.sh` downloads the first two and writes `cells.cdl`, and also computes the answer key again to compare it with the one here.

SKY130 cell layouts are © SkyWater Technology Foundry and Google, used under the Apache-2.0 license. The Caravel user project netlist and layout are © Efabless Corporation, Apache-2.0. Both are downloaded at pinned revisions and not stored in this repository.
