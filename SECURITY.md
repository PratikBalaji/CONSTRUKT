# Security Policy

## Reporting a vulnerability

Please **do not** open a public issue for security problems. Instead, use GitHub's
[private vulnerability reporting](https://github.com/PratikBalaji/CONSTRUKT/security/advisories/new).
You'll get an acknowledgement within a few days.

## Safety by design

CONSTRUKT reads design files that may come from anyone, so it keeps a small set of guarantees:

- **Local only.** CONSTRUKT makes no network connections and collects no telemetry. Your designs never leave your machine.
- **Read-only.** Reading, indexing and querying never modify your files. Only the explicit `construkt_gds::write` / `write_file` APIs write anything, and only where you tell them to.
- **No crashes on bad input.** Malformed files return an error saying where the problem is (byte offset or line) instead of panicking. This is tested against tens of thousands of corrupted and random files on every CI run. The code base forbids `unsafe`.
- **Only the files you name.** Netlist `include` / `.include` / `.lib` directives are never followed; they are reported as warnings.
- **No "GDS bombs."** A tiny file can describe billions of shapes (arrays of arrays of arrays). The index stores each cell once, so building stays cheap, and it still refuses designs whose shapes or placements, counting every copy, exceed generous limits (100 billion and 10 billion), along with limits on nesting depth and coordinate range (see `BuildLimits`). The agent tools stop counting a region or label search at 100,000 matches and say so, and following a net stops after 100,000 shapes or 10 million neighbor checks. A combined search or a question looks at 5 million placed cells or shapes at most. Netlists get the same treatment: limits on flattened instances, module expansions and hierarchy depth, a 2 GiB file size cap, and bus or constant widths over 65,536 bits are not expanded. OASIS files are capped at 8 GiB on disk, and reading stops after 50 million shapes or placements, 10 million corners in one shape, or 16 GiB of unzipped data from compressed blocks (see `construkt_oasis::Limits`). Look-alike fingerprints stop at the same depth, skip cyclic cell references, and keep scores finite however large the counts get.
- **The optional text model downloads nothing.** It is off unless CONSTRUKT is built with `--features text-model` and given a model folder and an ONNX Runtime library you chose. That library is native code that CONSTRUKT loads and runs, so use an official build. Documents are read as plain text (64 MiB cap each), and model files are capped at 4 GiB.
- **Scoped access for AI agents.** The MCP server only serves the files you name when you start it. Agents refer to them by name and cannot pass file paths. All its tools are read-only and cap their results.

These are deliberately minimal. If you think one is missing, please open an issue.
