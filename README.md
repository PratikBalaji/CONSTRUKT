# CONSTRUKT

[![CI](https://github.com/PratikBalaji/CONSTRUKT/actions/workflows/ci.yml/badge.svg)](https://github.com/PratikBalaji/CONSTRUKT/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
![Rust](https://img.shields.io/badge/rust-stable-orange.svg)
![Status](https://img.shields.io/badge/status-early%20development-yellow.svg)

**Retrieval-augmented generation for chip design, built on native CAD data.**

Most "AI for engineering" tools flatten designs into 2D images or PDFs before an LLM ever sees them. That throws away exactly what engineers care about: exact geometry, layer stacks, hierarchy, and how things connect.

CONSTRUKT takes the opposite approach. The **native design files are the source of truth**, and retrieval runs over structures that preserve their meaning:

- **Geometry index:** an R-tree over shapes in native database units, so "what's within 2 µm of this via on metal 3?" is an exact query, not a guess from pixels.
- **Connectivity graph:** nets, instances and pins from netlists, cross-linked to layout, so questions can follow real electrical paths.
- **Embeddings:** semantic vectors for cells, nets, docs and annotations, used to find candidates that the geometry and graph then verify.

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

Early but real: the GDSII reader works and is tested against files from an independent tool. The geometry index and MCP server are next. Contributions and ideas are welcome.

## Layout of this repo

| Crate | Purpose |
| --- | --- |
| `construkt-core` | Shared types: points, rects, layers, cells |
| `construkt-gds` | GDSII reader and writer (OASIS planned) |
| `construkt-index` | R-tree spatial index over layout geometry |
| `construkt-graph` | Connectivity graph from netlists and layout |
| `construkt-cli` | `construkt` command line tool |

## Getting started

```sh
git clone https://github.com/PratikBalaji/CONSTRUKT
cd CONSTRUKT
cargo test

# Summarize any GDSII layout
cargo run -p construkt-cli -- info crates/construkt-gds/tests/fixtures/gdstk_inverter.gds
```

## Roadmap

1. ~~GDSII reader with hierarchy (cells, references, arrays)~~ ✅
2. R-tree index with layer-aware region queries
3. Structural Verilog / SPICE netlist parser and connectivity graph
4. Layout-to-netlist cross-references
5. Embedding pipeline and hybrid retrieval (vector + spatial + graph)
6. LLM-facing query API that cites source coordinates
7. MCP server so AI agents can query CONSTRUKT directly
8. Public benchmark of layout and netlist questions on open designs (SKY130)
9. OASIS reader

## License

MIT. See [LICENSE](LICENSE).
