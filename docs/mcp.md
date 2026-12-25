# Using CONSTRUKT from an AI agent (MCP)

CONSTRUKT ships an [MCP](https://modelcontextprotocol.io) server, so any agent that supports MCP (Claude Code, Claude Desktop, Cursor and many others) can ask exact questions about your layouts and netlists. It runs on your machine and talks to the agent over standard input/output. There's nothing to host and no API key.

## 1. Install

```sh
cargo install --git https://github.com/PratikBalaji/CONSTRUKT construkt-cli
```

This installs the `construkt` command. Check it with `construkt --version`.

## 2. Add it to your agent

The server only serves the files you list. Use absolute paths.

**Claude Code**

```sh
claude mcp add construkt -- construkt mcp /absolute/path/to/chip.gds
```

**Claude Desktop, Cursor and other JSON-configured clients**

```json
{
  "mcpServers": {
    "construkt": {
      "command": "construkt",
      "args": ["mcp", "/absolute/path/to/chip.gds"]
    }
  }
}
```

Layouts can be GDSII (`.gds`) or OASIS (`.oas`); CONSTRUKT tells them apart by their first bytes. You can list several files. Each layout is available to the agent under its file name without the extension (`chip.gds` becomes `chip`). If a layout has more than one top cell, add `"--top", "CELL_NAME"`.

To add the wiring, list the netlist files too: gate-level Verilog (`.v`) and, optionally, the cell library as SPICE or CDL (`.sp`, `.spice`, `.cdl`) so the agent knows which pins are outputs. All netlist files together form one design:

```sh
claude mcp add construkt -- construkt mcp /abs/chip.gds /abs/chip.v /abs/cells/*.cdl
```

If more than one module could be the top of the netlist, add `"--netlist-top", "MODULE_NAME"`.

To let the agent follow nets through metal, name the chip's layer stack: add `"--stack", "sky130"`, or the path of a file that describes your process (see [how it works](how-it-works.md#following-a-wire-through-its-metal)).

To let the agent search by meaning, including your own Markdown or text documents, add `"--text-model", "/abs/model-folder", "--onnxruntime", "/abs/libonnxruntime.so"` and list the documents with the other files. This needs a build with the text model; see [Search by meaning](text-model.md).

## 3. Ask questions

For example:

- "What layouts are loaded, and which layers do they use?"
- "Which shapes on metal 1 (68/20) touch the point (1.5 µm, 4 µm)?"
- "Where is the label VDD, and which instances does it sit in?"
- "What does the cell INV contain, and who uses it?"
- "What drives the net `n42`, and what else is on it?"
- "How is `u_alu/_123_` connected to `u_regs/_77_`?"
- "Which metal does `wb_clk_i` run through, and does it reach every pin it should?"
- "Which cells like `buf_12` sit in this corner of the chip and connect to `io_out[3]`?"
- "Which other cells are built like `nand2_1`?" or "Is there anything called roughly `clk gate`?"

The agent picks the right tools itself and cites instance paths such as `TOP/INV#e1[3,1]`, so you can check every answer in KLayout or your own tools.

## Tools

| Tool | Inputs | Returns |
| --- | --- | --- |
| `gather_facts` | exactly one of `net`, `instance`, `cell`, `at`, `region`, or `from` with `to`; optional `layout`, `layers`, `stack`, `max_fanout`, `limit` | Everything known about it from layout and netlist together, as single facts. Each has a `cite` text to quote and the same `source` in parts: file, line, instance, cell, instance path, layer, box, net |
| `list_layouts` | none | Each loaded layout's name, file, top cell, units, bounds, shape and label counts, and items per layer |
| `list_cells` | `layout`, optional `name_contains`, `limit` | Cells with element and reference counts |
| `describe_cell` | `layout`, `cell` | Shapes per layer, labels, child cells (with copy counts), parent cells |
| `query_region` | `layout`, `x0`, `y0`, `x1`, `y1` (user units), optional `layers` (`["68/20"]`), `limit` | Shapes touching the region, with exact geometry, cell and instance path |
| `find_labels` | `layout`, `text`, optional `exact`, `limit` | Labels containing the text, with position and instance path |
| `netlist_summary` | none | Top module, number of cells and nets, the first 50 top-level pins and how many there are, most used cells, skipped constructs |
| `describe_net` | `net` (name or alias), optional `limit` | All names of the net, whether it's a top-level pin, its drivers, and every cell pin on it |
| `describe_instance` | `instance` (path such as `u_core/_123_`) | Cell type and, for each pin, its direction, net and that net's pin count |
| `find_nets` | `pattern`, optional `most_pins_first`, `limit` | Nets whose name or alias contains the text, with their pin counts |
| `find_instances` | `pattern`, optional `limit` | Instances whose path or cell type contains the text |
| `trace_connection` | `from`, `to`, optional `max_fanout` (default 50) | The shortest chain of nets and cells linking two instances, skipping nets busier than `max_fanout` |
| `compare_layout_netlist` | `layout`, optional `limit` | For every cell type, instances in the netlist vs. copies in the layout (disagreements first), and how many top-cell labels name nets |
| `locate_net` | `layout`, `net`, optional `limit` | Where a net's labels sit in the layout, with positions and instance paths |
| `trace_metal` | `layout`, and either `net` or `x`, `y`, `layer`; optional `stack`, `limit` | Every metal and via shape connected to that net or point, the cell pins it reaches, and, with a netlist, whether those are the right pins (reveals opens and shorts) |
| `search_design` | `layout`, and any of `region`, `net` and one of `like_cell`, `like_instance`, `name`; optional `stack`, `limit` | Placed cells that satisfy the region and net exactly, ranked by likeness, each with its position, score and, if known, netlist instance |
| `similar_cells` | `layout`, `cell`, optional `limit` | Layout cells with the most similar layer mix, shape count and pin labels, each with a score from 0 to 1 and a score per aspect |
| `similar_modules` | `module`, optional `limit` | Netlist modules built from the same kinds of parts, wired the same way |
| `similar_instances` | `instance`, optional `limit`, `max_fanout` | Instances of the same kind of cell with the same kinds of neighbors |
| `fuzzy_find` | `text`, optional `limit` | Layout cells, modules, nets and instances whose names resemble the text, tolerating case, separators and small typos |
| `search_by_meaning` | `text`, optional `kind` (`layout cell`, `module`, `document`), `limit` | Only with the optional text model: cells, modules and document passages closest in meaning, with file and line for documents. See [Search by meaning](text-model.md) |

`query_region` and `find_labels` report a `total` and stop counting at 100,000 matches, so a question about a whole chip answers quickly. When that happens, `complete` is `false`: ask about a smaller region or fewer layers. `trace_metal` does the same after 100,000 shapes, which happens on the power nets of large chips.

All tools return structured JSON, are marked read-only, and cap results at 1,000 items (100 by default, 10 for the look-alike tools and `search_design`, 30 for `gather_facts`). Each lookup response includes the total so the agent knows when there are more. The look-alike tools use built-in design fingerprints: no AI model and no network (see [how it works, step 5](how-it-works.md#step-5-build-the-catalog-embeddings)).

The first `search_design` call with a netlist and a layer stack also works out which placed cell is which netlist instance. That takes under a second on the Caravel example and longer on bigger chips. Later calls reuse the result. A search without a net looks at up to 5 million placed cells; if it stops there, `complete` is `false` and a smaller `region` gives a full answer.

## Safety

- The agent can only use files you list when starting the server. It cannot pass file paths, and netlist `include` lines are never followed.
- Every tool is read-only. Nothing is written to disk.
- No network access and no telemetry.
- Hostile files are refused at startup by the same limits as the rest of CONSTRUKT (see [SECURITY.md](../SECURITY.md)).
