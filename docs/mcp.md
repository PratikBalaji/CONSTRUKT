# Using CONSTRUKT from an AI agent (MCP)

CONSTRUKT ships an [MCP](https://modelcontextprotocol.io) server, so any agent that supports MCP (Claude Code, Claude Desktop, Cursor and many others) can ask exact questions about your layouts. It runs on your machine and talks to the agent over standard input/output. There's nothing to host and no API key.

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

You can list several files. Each one is available to the agent under its file name without the extension (`chip.gds` becomes `chip`). If a file has more than one top cell, add `"--top", "CELL_NAME"`.

## 3. Ask questions

For example:

- "What layouts are loaded, and which layers do they use?"
- "Which shapes on metal 1 (68/20) touch the point (1.5 µm, 4 µm)?"
- "Where is the label VDD, and which instances does it sit in?"
- "What does the cell INV contain, and who uses it?"

The agent picks the right tools itself and cites instance paths such as `TOP/INV#e1[3,1]`, so you can check every answer in KLayout or your own tools.

## Tools

| Tool | Inputs | Returns |
| --- | --- | --- |
| `list_layouts` | none | Each loaded layout's name, file, top cell, units, bounds, shape and label counts, and items per layer |
| `list_cells` | `layout`, optional `name_contains`, `limit` | Cells with element and reference counts |
| `describe_cell` | `layout`, `cell` | Shapes per layer, labels, child cells (with copy counts), parent cells |
| `query_region` | `layout`, `x0`, `y0`, `x1`, `y1` (user units), optional `layers` (`["68/20"]`), `limit` | Shapes touching the region, with exact geometry, cell and instance path |
| `find_labels` | `layout`, `text`, optional `exact`, `limit` | Labels containing the text, with position and instance path |

All tools return structured JSON, are marked read-only, and cap results at 1,000 items (100 by default). Each response includes the total so the agent knows when there are more.

## Safety

- The agent can only use layouts you list when starting the server. It cannot pass file paths.
- Every tool is read-only. Nothing is written to disk.
- No network access and no telemetry.
- Hostile files are refused at startup by the same limits as the rest of CONSTRUKT (see [SECURITY.md](../SECURITY.md)).
