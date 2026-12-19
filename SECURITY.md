# Security Policy

## Reporting a vulnerability

Please **do not** open a public issue for security problems. Instead, use GitHub's
[private vulnerability reporting](https://github.com/PratikBalaji/CONSTRUKT/security/advisories/new).
You'll get an acknowledgement within a few days.

## Safety by design

CONSTRUKT reads design files that may come from anyone, so it keeps a small set of guarantees:

- **Local only.** CONSTRUKT makes no network connections and collects no telemetry. Your designs never leave your machine.
- **Read-only.** Reading, indexing and querying never modify your files. Only the explicit `construkt_gds::write` / `write_file` APIs write anything, and only where you tell them to.
- **No crashes on bad input.** Malformed files return an error with the byte offset of the problem instead of panicking. This is tested against tens of thousands of corrupted and random files on every CI run. The code base forbids `unsafe`.
- **No "GDS bombs."** A tiny file can describe billions of shapes (arrays of arrays of arrays). Index building enforces limits on shape count, placements, nesting depth and coordinate range (see `BuildLimits`) and fails fast when they are exceeded.
- **Scoped access for AI agents.** The MCP server only serves the files you name when you start it. Agents refer to them by name and cannot pass file paths. All its tools are read-only and cap their results.

These are deliberately minimal. If you think one is missing, please open an issue.
