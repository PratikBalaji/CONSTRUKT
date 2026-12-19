# How CONSTRUKT works

This page explains what CONSTRUKT does, one step at a time, in everyday language. Each step says **what it does**, **why it matters**, and **which part of the code does it**. Words in *italics* are defined in the [glossary](glossary.md).

## The big picture

A chip design is stored in files that describe millions of tiny shapes (where metal, silicon and other materials go) and a list of how every part is wired together. Engineers ask questions about these designs all day: *"What's near this wire?"*, *"What does this signal connect to?"*, *"Where else did we use a block like this?"*

Today, most AI tools can't answer those questions well, because they either only read the documentation or they look at *pictures* of the design, which loses the exact measurements and the wiring.

CONSTRUKT reads the original design files directly and builds three helpers from them, like a library building a map, a phone directory, and a subject catalog for the same collection of books:

```
 design files ──► 1. Read ──► 2. Organize ──┬─► 3. Map (where things are)
                                            ├─► 4. Wiring diagram (what connects to what)
                                            └─► 5. Catalog (what things are like)
                                                      │
 your question ──► 6. Find candidates ──► 7. Double-check ──► 8. Answer with sources
```

Steps 1 to 5 happen once, when you load a design (and again when it changes). Steps 6 to 8 happen every time someone asks a question.

---

## Step 1: Read the original design files

**What it does:** Opens the chip's layout files (*GDSII* or *OASIS*) and its wiring list (*netlist*) and reads them exactly as written, number for number.

**Why it matters:** Converting a design to an image is like photocopying a blueprint: you can still see it, but you can no longer measure it precisely. Reading the original keeps every coordinate exact, so later answers can be exact too.

**In the code:** `construkt-gds` (layout files) and, later, a netlist reader.

**Status: working.** The GDSII reader is built. Try it on any `.gds` file:

```sh
cargo run -p construkt-cli -- info path/to/chip.gds
```

It prints the library name, the size of one unit, how many blocks (cells) there are, which ones are at the top of the design, and how many shapes sit on each layer. Behind the scenes it:

- reads the file record by record (a GDSII file is a long list of small labeled chunks),
- converts GDSII's unusual 1970s-era number format into normal numbers without losing a single digit,
- skips the bits that don't affect the design's shape (timestamps, fonts, comments), and
- refuses broken files with a clear message saying *where* in the file the problem is, instead of guessing.

It can also *write* GDSII. We mainly use that for testing: we write a design, read it back, and check that nothing changed. We also test against a file made by a completely separate tool ([gdstk](https://github.com/heitzmann/gdstk)) so that we know CONSTRUKT agrees with the rest of the world, not just with itself.

## Step 2: Organize into a common model

**What it does:** Turns what was read into a small set of clear building blocks: *shapes* (a rectangle or polygon on a given *layer*), *cells* (reusable blocks, like a single memory bit), and *instances* (each place a cell is used).

**Why it matters:** File formats are messy and differ from each other. Having one tidy model means every later step works the same way regardless of which format the design came from. It also keeps the design's *hierarchy*: a chip is built from blocks, which are built from smaller blocks, and we remember that structure instead of flattening it.

**In the code:** `construkt-core` (the shared types such as `Point`, `Rect` and `Layer`).

## Step 3: Build the map (geometry index)

**What it does:** Sorts every shape by its location into a structure called an *R-tree*, which is like a map divided into neighborhoods, then streets, then houses.

**Why it matters:** A modern chip has billions of shapes. Without a map, finding "everything within 2 micrometers of this point" means checking every single shape. With the map, you jump straight to the right neighborhood. This makes location questions fast *and* exact.

**In the code:** `construkt-index`.

## Step 4: Build the wiring diagram (connectivity graph)

**What it does:** Records which parts are connected to which, using the netlist. Each component is a dot, and each wire (*net*) links the dots it touches. We also link each wire to the actual shapes that carry it in the layout.

**Why it matters:** Many important questions are about relationships, not location: "If this signal is slow, what does it affect?" Following the wiring diagram answers that by tracing real connections, the way you'd trace a route on a subway map.

**In the code:** `construkt-graph`.

## Step 5: Build the catalog (embeddings)

**What it does:** Creates a short numeric "fingerprint" (an *embedding*) for each block, wire, and piece of documentation, so that things that are similar get similar fingerprints.

**Why it matters:** Sometimes you don't know the exact name of what you're looking for. You want "blocks that look like this one" or "anything related to clock gating." Fingerprints let the system find likely matches by similarity, the way a music app suggests songs that sound like the one you're playing.

**In the code:** planned (see the roadmap).

---

## Step 6: Find candidates for a question

**What it does:** When you ask a question, CONSTRUKT figures out which of the three helpers to use. Location questions go to the map, connection questions go to the wiring diagram, and fuzzy "find something like..." questions go to the catalog. Often it uses all three together.

**Why it matters:** Each helper is good at a different kind of question. Combining them (called *hybrid retrieval*) gives better results than any one alone.

## Step 7: Double-check the candidates

**What it does:** Takes the likely matches from the catalog and confirms them using the exact map and wiring diagram. For example, if the catalog suggests ten similar blocks, we check which ones are actually connected to the signal you asked about.

**Why it matters:** Fingerprints are good at "probably," but engineers need "definitely." This step removes wrong guesses before anything reaches the AI, which is the main defense against the AI making things up.

## Step 8: Answer, with sources

**What it does:** Hands the verified facts to a large language model (*LLM*), which writes a clear answer. Every answer points back to exactly where it came from: which block, which layer, which coordinates, which wire.

**Why it matters:** An answer you can't check isn't useful in chip design. Citations let an engineer jump straight to the spot in their own tools and confirm it.

---

## Why Rust?

Chip files are huge and the queries need to be fast. Rust gives us C-like speed with strong safety guarantees: whole classes of crashes and memory bugs are caught before the code ever runs. That matters when parsing large binary files that may come from anywhere.

## Where we are today

Step 1 (reading GDSII) works today. Next up are the map (step 3) and a plug-in for AI agents (the MCP server), followed by the wiring diagram and the catalog. See the [roadmap in the main README](../README.md#roadmap).
