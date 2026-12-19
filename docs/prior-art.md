# Prior art and inspiration

CONSTRUKT did not start in a vacuum. This page lists the closest existing work, how CONSTRUKT differs from it, and the specific ideas we borrow. Last reviewed December 2026.

**Summary:** Lots of people are applying AI to chip design, but almost all of it either (a) searches *documentation*, (b) *generates* designs, or (c) drives existing EDA tools as an agent. We did not find an open-source project that builds a searchable index over the *design data itself* (layout geometry plus netlist connectivity) and uses it to ground LLM answers. That is CONSTRUKT's niche.

## Closest similarities

### klayout-mcp (open source)
An MCP server that lets an LLM open GDS/OASIS files through KLayout and call tools such as `list_cells`, `query_region`, `measure_geometry` and `run_drc_script`. ([docs](https://klayout-mcp.readthedocs.io/en/latest/))

- **Overlap:** An LLM asking exact geometric questions about native layout files. This is the nearest thing to CONSTRUKT.
- **Difference:** It is a live tool interface over one open layout. It has no persistent index, no netlist or connectivity graph, and no semantic search across designs.
- **What we borrow:** Its tool vocabulary is a good model for CONSTRUKT's query API. We plan to ship an MCP server of our own so CONSTRUKT plugs into the same agent ecosystem.

### Commercial agentic EDA (Cadence, Synopsys, Siemens)
In 2026 all three vendors launched agent families: Cadence ChipStack / InnoStack / ViraStack, Synopsys AgentEngineer, and the Siemens Questa One Agentic Toolkit and Fuse EDA AI Agent. ([overview](https://www.tomshardware.com/tech-industry/semiconductors/the-state-of-agentic-ai-in-chip-design-tools-in-2026-cadence-synopsys-and-siemens-all-pitch-autonomous-engineers))

- **Overlap:** AI that works with real design data inside the flow.
- **Difference:** They are closed, tied to each vendor's tools and licenses, and focused on automating tasks (RTL, verification, place-and-route, signoff) rather than on open, inspectable retrieval over design data.
- **What we borrow:** Their framing of agents that *orchestrate* existing tools. CONSTRUKT should be a dependable retrieval layer that any agent, including these, can call.

## Adjacent work (different goal, useful ideas)

| Project | What it does | Idea we take |
| --- | --- | --- |
| [ORAssistant](https://arxiv.org/abs/2410.03845) (OpenROAD) | RAG chatbot over OpenROAD documentation and scripts | Evaluation: a fixed question set with graded answers. We'll build a benchmark of layout and netlist questions the same way. |
| NVIDIA ChipNeMo | Domain-adapted LLM plus retrieval over internal design docs | Domain adaptation of the embedding model pays off; plan for a chip-specific embedder later. |
| [AnalogRetriever](https://arxiv.org/pdf/2604.23195) | Shared embedding space for text, schematic images and SPICE netlists; netlists encoded as port-aware graphs with a graph neural network | Embed netlist blocks from their *graph structure*, not just their names, so "find similar circuits" works even with different naming. |
| [AMSnet-KG](https://arxiv.org/html/2411.13560v1) | Knowledge graph of analog circuits and annotations, queried for RAG | Store human annotations (pin roles, block function) as typed edges in the connectivity graph. |
| [NL2GDS](https://arxiv.org/html/2603.05489) | LLM agents drive the OpenLane flow from English to GDSII; RAG over flow docs | Feedback loops: verify results with real tools (lint, DRC) before trusting them. |
| [LayoutCopilot](https://arxiv.org/html/2406.18873v3) | Multi-agent system for interactive analog layout | Break user requests into small, checkable actions. |
| [STEP-RAG chatbot](https://github.com/faheem-shah-umer/Step-RAG-chatbot) | Q&A over mechanical STEP CAD files | Confirms the "native CAD + RAG" pattern works outside chips; a future non-chip domain. |

## Rust ecosystem we can build on

- [`gds21`](https://docs.rs/crate/gds21/latest) and [`layout21`](https://docs.rs/crate/layout21/latest): existing Rust GDSII parsing and layout data model. We'll evaluate using or contributing to these before writing our own reader.
- [`rstar`](https://docs.rs/rstar): a mature R-tree implementation for the geometry index.
- [`petgraph`](https://docs.rs/petgraph): graph data structures for connectivity.

## Design decisions this research led to

1. **Exact first, fuzzy second.** Embeddings propose, the R-tree and graph verify. No competitor does this check on layout data.
2. **Cite coordinates.** Every answer references cell, layer, net and coordinates so engineers can verify it in KLayout or their own tools.
3. **Be a layer, not a silo.** Expose CONSTRUKT as a Rust library, a CLI, and an MCP server so any agent or tool can use it.
4. **Build a benchmark early.** A public question set over open designs (e.g. SkyWater SKY130) to measure progress honestly.
