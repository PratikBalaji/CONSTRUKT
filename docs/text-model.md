# Search by meaning (optional text model)

CONSTRUKT's built-in fingerprints find things that are *built* alike. Sometimes you know what you want but not what it's called: "the flip-flop with an asynchronous reset," or "the part of the spec about clock gating." For that, CONSTRUKT can use a small AI **text model** on your own computer.

The text model only turns text into numbers, so that sentences with similar meanings end up close together. It never writes text, it never talks to the internet, and CONSTRUKT never calls a hosted AI service.

It is **off by default**. You switch it on by installing CONSTRUKT with one extra option and pointing it at two things you download yourself.

## What you need

1. **CONSTRUKT built with the text model:**

   ```sh
   cargo install --git https://github.com/PratikBalaji/CONSTRUKT construkt-cli --features text-model
   ```

2. **ONNX Runtime** (version 1.24 or newer), the free engine that runs the model. Download it from the [ONNX Runtime releases](https://github.com/microsoft/onnxruntime/releases) page, unpack it, and note where the library file is:
   - Linux: `lib/libonnxruntime.so`
   - macOS: `lib/libonnxruntime.dylib`
   - Windows: `lib\onnxruntime.dll`

   If you already have Python, `pip install onnxruntime` also puts a copy inside the Python package folder (`onnxruntime/capi/`).

3. **A sentence embedding model in ONNX format.** A good small default is [`sentence-transformers/all-MiniLM-L6-v2`](https://huggingface.co/sentence-transformers/all-MiniLM-L6-v2) (about 90 MB):

   ```sh
   git lfs install
   git clone https://huggingface.co/sentence-transformers/all-MiniLM-L6-v2
   ```

   CONSTRUKT reads `model.onnx` (or `onnx/model.onnx`), `tokenizer.json`, `config.json`, `special_tokens_map.json` and `tokenizer_config.json` from that folder. Other sentence-transformers models with an ONNX export work the same way.

You download these once. After that, everything runs offline.

## Use it from the command line

```sh
export ORT_DYLIB_PATH=/path/to/libonnxruntime.so     # or pass --onnxruntime each time

# Which cells match a description?
construkt similar cells/*.cdl --text-model all-MiniLM-L6-v2 \
    --meaning "flip-flop with asynchronous reset"

# Search your own documents (Markdown, text or reStructuredText) along with the design
construkt similar chip.v cells/*.cdl spec.md notes.txt --text-model all-MiniLM-L6-v2 \
    --meaning "what happens when reset goes low"
```

```text
closest in meaning to "flip-flop with asynchronous reset" (437 searched)
  0.198  module       sky130_fd_sc_hd__dfrtp_1  [netlist]
  0.198  module       sky130_fd_sc_hd__dfrtp_2  [netlist]
  0.198  module       sky130_fd_sc_hd__dfrtp_4  [netlist]
```

Document results show the file and line, such as `[spec.md:42]`, so you can jump straight there.

## Use it from your AI agent

Add the same two options when you start the MCP server, and list any documents you want the agent to search:

```sh
claude mcp add construkt -- construkt mcp /abs/chip.gds /abs/chip.v /abs/cells/*.cdl /abs/spec.md \
    --text-model /abs/all-MiniLM-L6-v2 --onnxruntime /abs/libonnxruntime.so
```

The agent then gets one more tool, `search_by_meaning`. It can look for cells, modules or document passages by description, then confirm what it found with the exact tools.

## What gets searched

- **Layout cells and netlist modules:** CONSTRUKT writes a short description of each one from facts in the files: its name split into words (`dfrtp_1` becomes "dfrtp 1"), its pins and labels, and what it is built from. Nothing is guessed.
- **Documents:** each file is split into passages of a few paragraphs. A Markdown heading stays attached to the passages under it, so a passage still says which section it came from.

Nets and placed cells are not searched by meaning, because there are usually far too many and their names rarely carry meaning. Use `--name` (fuzzy names) for those.

## How good is it?

On the SkyWater SKY130 cell library, we asked for each kind of cell using the library's own one-line description, such as "2-input NAND." CONSTRUKT's text search put a matching cell first for 11.7% of the questions and in the top five for 25.2%. Fuzzy name matching managed 7.4% and 16.0%, and a random guess gets under 1%. See [benchmark 6](../benchmarks/README.md#6-search-by-meaning-with-a-local-text-model).

That's useful but modest, and we say so plainly. Cell names like `a21oi` are abbreviations that a general-purpose text model has never seen. The text model is at its best on **your documents**, which are written in ordinary language. When you already have an example cell, the structural fingerprints (`--cell`, `--module`) are usually stronger.

## Safety notes

- CONSTRUKT never downloads anything for the text model. You choose the model folder and the ONNX Runtime library.
- The ONNX Runtime library is native code that CONSTRUKT loads and runs, just like any program you install. Only use a copy from a source you trust, such as the official releases.
- Documents are read as plain text, up to 64 MiB each. Model files are capped at 4 GiB each.
