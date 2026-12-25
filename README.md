# CONSTRUKT

[![CI](https://github.com/PratikBalaji/CONSTRUKT/actions/workflows/ci.yml/badge.svg)](https://github.com/PratikBalaji/CONSTRUKT/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
![Rust](https://img.shields.io/badge/rust-1.90%2B-orange.svg)
![Status](https://img.shields.io/badge/status-early%20development-yellow.svg)

**Retrieval-augmented generation for chip design, built on native CAD data.**

Most "AI for engineering" tools flatten designs into 2D images or PDFs before an LLM ever sees them. That throws away exactly what engineers care about: exact geometry, layer stacks, hierarchy, and how things connect.

CONSTRUKT takes the opposite approach. The **native design files are the source of truth**, and retrieval runs over structures that preserve their meaning:

- **Geometry index:** an R-tree over shapes in native database units, so "what's within 2 µm of this via on metal 3?" is an exact query, not a guess from pixels.
- **Connectivity graph:** nets, instances and pins from netlists, cross-linked to layout, so questions can follow real electrical paths.
- **Embeddings:** fingerprints for cells, modules and instances (and, later, docs), used to find look-alike candidates that the geometry and graph then verify.

An LLM gets answers grounded in all three, with references back to the exact cell, layer and coordinates in the source file.

## How it's different

Existing LLM tools for chip design mostly retrieve over **documentation** (tool manuals, specs, scripts) or generate **RTL**. CONSTRUKT retrieves over the **design itself**: the layout geometry and the netlist, kept exact and connected.

| | Docs RAG / copilots | Image-based CAD AI | CONSTRUKT |
| --- | --- | --- | --- |
| Reads native layout (GDSII/OASIS) | No | Flattened to pixels | Yes, exact coordinates |
| Understands connectivity | No | No | Yes, netlist graph |
| Answers cite cell, layer, coordinates | No | No | Yes |

New to this? Read **[How CONSTRUKT works](docs/how-it-works.md)**, a plain-language walkthrough of every step. For what already exists and what we borrow, see [Prior art](docs/prior-art.md).

## Scope

Chips first:

- Layout: **GDSII** and **OASIS**
- Netlists: **Verilog** (structural) and **SPICE**
- Later: LEF/DEF, Liberty, and other CAD domains

## Status

Early but real: the GDSII and OASIS readers, the exact geometry index, the Verilog/SPICE connectivity graph, built-in design fingerprints for look-alike search and the MCP server for AI agents all work, each checked against an independent tool or answer key. An optional local text model can also search designs and documents by meaning. The index keeps the design's hierarchy, so full-chip sizes fit in a laptop's memory. Contributions and ideas are welcome.

## Layout of this repo

| Crate | Purpose |
| --- | --- |
| `construkt-core` | Shared types: points, rects, layers, cells |
| `construkt-gds` | GDSII reader and writer |
| `construkt-oasis` | OASIS reader (compressed or not), with automatic format detection |
| `construkt-index` | Hierarchy-aware, exact R-tree region queries |
| `construkt-netlist` | Structural Verilog and SPICE/CDL netlist readers |
| `construkt-graph` | Connectivity graph: nets, pins, drivers, tracing between cells |
| `construkt-embed` | Design fingerprints: look-alike cells, modules and instances, fuzzy name search |
| `construkt-xref` | Links layout and netlist: per-cell-type count check, net labels, following nets through metal and vias, matching netlist instances with placed cells |
| `construkt-search` | Hybrid search: likeness, location and wiring in one question |
| `construkt-answer` | Answers to one question as facts, each with its source (file and line, or cell, layer and coordinates) |
| `construkt-text` | Optional local text model: search cells, modules and documents by meaning (off by default) |
| `construkt-mcp` | MCP server exposing read-only layout and netlist tools to AI agents |
| `construkt-cli` | `construkt` command line tool (`info`, `query`, `netlist`, `similar`, `compare`, `trace`, `search`, `mcp`) |

## Benchmarks

Tested on real open-source silicon: all 437 SkyWater SKY130 standard cells placed in rows, about 224k shapes. Details and reproduction steps are in [benchmarks/](benchmarks/README.md).

| | Result |
| --- | --- |
| Region queries vs. an independent oracle (gdstk + shapely) | **12,000 / 12,000 exact matches**, 100% precision and recall |
| AI agent answering engineering questions via MCP only | layout: **13 / 13 correct**; wiring of a real chip: **19 / 19 correct** (Claude Sonnet) |
| 808 M-shape test chip (8.4 × 16.9 mm) | indexed in **23 ms** with **85 MB** of memory, **12 µs** median query |
| OASIS reader vs. gdstk, on files from three different writers | **2,000 / 2,000 exact** on each, compressed and uncompressed |
| Real SKY130 chip netlist (487k cells, 1.8 M pins) vs. SpyDrNet | **760 / 760 nets identical**, loaded in 1.7 s (SpyDrNet: 70 s) |
| Real Caravel layout vs. its netlist: cell-type counts and pin labels | **57 / 57** types and **578 / 578** labels agree, matching gdstk + SpyDrNet |
| Following nets through metal on the same layout | **541 / 541** nets cover exactly the metal KLayout finds, and **758 / 758** signal nets reach exactly the netlist's cell pins |
| Which placed cell is which netlist instance, from wiring alone | **771 / 771** matches confirmed by the design's placement file |
| Combined searches (likeness + region + net) vs. the design's own records | **1,000 / 1,000** return exactly the right cells |
| Every source cited in 1,515 answers, looked up with other tools | **16,701 / 16,701** facts are true where they point |
| Look-alike search: does each SKY130 cell find its other drive strengths? | in top 5 for **85–94%** of cells (random: under 1%), no AI model |
| Optional text model: find a SKY130 cell from its one-line description | top 5 for **25%** (fuzzy names: 16%, random: about 3%) |

## Use it from your AI agent

```sh
cargo install --git https://github.com/PratikBalaji/CONSTRUKT construkt-cli
claude mcp add construkt -- construkt mcp /abs/chip.gds /abs/chip.v /abs/cells/*.cdl --stack sky130
```

Then ask your agent things like *"which shapes on 68/20 touch (1.5 µm, 4 µm)?"*, *"where is the VDD label?"* *"what drives net n42, and how does it reach the output register?"* or *"which metal does wb_clk_i run through?"*. It can also combine them: *"which cells like this buffer sit in this corner, on net n42?"*. Every fact can come with its source, such as `chip.v:1812375` or a cell, layer and position in the layout. (`--stack` names the chip's manufacturing process, and is only needed for following metal.) Setup for Claude Desktop, Cursor and other clients, plus the tool reference, is in [docs/mcp.md](docs/mcp.md). It runs locally, is read-only, and only sees the files you list. To let it search your specs and the design by meaning, see [Search by meaning](docs/text-model.md).

## Getting started

```sh
git clone https://github.com/PratikBalaji/CONSTRUKT
cd CONSTRUKT
cargo test

# Summarize any GDSII or OASIS layout
cargo run -p construkt-cli -- info crates/construkt-gds/tests/fixtures/gdstk_inverter.gds

# Which shapes touch the point (1.5 µm, 4 µm)?
cargo run -p construkt-cli -- query crates/construkt-gds/tests/fixtures/gdstk_inverter.gds --region 1.5,4,1.5,4

# What is on wire q[0] of a small counter netlist?
cargo run -p construkt-cli -- netlist crates/construkt-mcp/tests/fixtures/counter.v crates/construkt-mcp/tests/fixtures/cells.cdl --net 'q[0]'

# Everything known about cell _1_, with the source of each fact
cargo run -p construkt-cli -- ask crates/construkt-mcp/tests/fixtures/counter.v crates/construkt-mcp/tests/fixtures/cells.cdl --instance _1_

# Which cells are wired like the register q_reg_0_?
cargo run -p construkt-cli -- similar crates/construkt-mcp/tests/fixtures/counter.v --instance q_reg_0_
```

```text
2 shape(s) in top cell TOP touch the region
     66/20    polygon          (1.38, 2.72)..(1.84, 5.44)  TOP/INV#e1[3,1]
     68/20    wire w=0.17      (1.38, 2.72)..(1.55, 5.44)  TOP/INV#e1[3,1]
```

## Roadmap

1. ~~GDSII reader with hierarchy (cells, references, arrays)~~ ✅
2. ~~R-tree index with layer-aware region queries~~ ✅
3. ~~Structural Verilog / SPICE netlist parser and connectivity graph~~ ✅
4. ~~Layout-to-netlist cross-references: cell-type count check, net labels, and following each net through its metal shapes~~ ✅
5. ~~Embedding pipeline and hybrid retrieval (vector + spatial + graph): built-in fingerprints, an optional local text model ([search by meaning](docs/text-model.md)), and one search that combines all three~~ ✅
6. ~~LLM-facing query API that cites source coordinates: ask one question, get facts that each name their file, line or place, layer, coordinates and net~~ ✅
7. ~~MCP server so AI agents can query CONSTRUKT directly~~ ✅
8. ~~Public benchmark on open designs (SKY130): layout, netlist, and AI agents answering questions about both~~ ✅
9. ~~OASIS reader~~ ✅

## License

MIT. See [LICENSE](LICENSE).
