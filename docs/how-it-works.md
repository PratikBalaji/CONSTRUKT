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

**In the code:** `construkt-gds` and `construkt-oasis` (layout files) and `construkt-netlist` (wiring lists in Verilog or SPICE).

**Status: working** for GDSII and OASIS layouts and for Verilog and SPICE netlists (more on netlists in step 4). Try the layout reader on any `.gds` or `.oas` file:

```sh
cargo run -p construkt-cli -- info path/to/chip.gds
```

It prints the library name, the size of one unit, how many blocks (cells) there are, which ones are at the top of the design, and how many shapes sit on each layer. Behind the scenes it:

- reads the file record by record (a GDSII file is a long list of small labeled chunks),
- converts GDSII's unusual 1970s-era number format into normal numbers without losing a single digit,
- skips the bits that don't affect the design's shape (timestamps, fonts, comments), and
- refuses broken files with a clear message saying *where* in the file the problem is, instead of guessing.

**OASIS files** hold the same kind of design as GDSII but squeeze it much smaller, often 10 times or more. They do that with a few tricks, and CONSTRUKT undoes each one:

- *Shorthand for repeats.* Instead of writing the same via a thousand times, the file says "this via, repeated in a 10 by 100 grid". CONSTRUKT keeps a grid of placed cells as one entry, and writes out repeated shapes one by one.
- *"Same as before".* A shape can leave out its layer or width when it matches the previous shape. CONSTRUKT remembers the last value of each field, the way the format intends.
- *Name tables.* Cell names can be written once in a table and then referred to by number, even before the table appears. CONSTRUKT matches the numbers to names at the end.
- *Compressed blocks.* Parts of the file can be zipped. CONSTRUKT unzips them as it reads, with a cap on how big they may grow (see `SECURITY.md`).

You don't have to say which format a file is in: every command looks at the first few bytes and picks the right reader.

It can also *write* GDSII. We mainly use that for testing: we write a design, read it back, and check that nothing changed. We also test against a file made by a completely separate tool ([gdstk](https://github.com/heitzmann/gdstk)) so that we know CONSTRUKT agrees with the rest of the world, not just with itself.

## Step 2: Organize into a common model

**What it does:** Turns what was read into a small set of clear building blocks: *shapes* (a rectangle or polygon on a given *layer*), *cells* (reusable blocks, like a single memory bit), and *instances* (each place a cell is used).

**Why it matters:** File formats are messy and differ from each other. Having one tidy model means every later step works the same way regardless of which format the design came from. It also keeps the design's *hierarchy*: a chip is built from blocks, which are built from smaller blocks, and we remember that structure instead of flattening it.

**In the code:** `construkt-core` (the shared types such as `Point`, `Rect` and `Layer`).

## Step 3: Build the map (geometry index)

**What it does:** Sorts every shape by its location into a structure called an *R-tree*, which is like a map divided into neighborhoods, then streets, then houses.

**Why it matters:** A modern chip has billions of shapes. Without a map, finding "everything within 2 micrometers of this point" means checking every single shape. With the map, you jump straight to the right neighborhood. This makes location questions fast *and* exact.

**In the code:** `construkt-index`.

**Status: working.** Try it:

```sh
construkt query chip.gds --region 1.5,4,1.5,4 --layer 66/20
```

This asks: "which shapes on layer 66/20 touch the point (1.5 µm, 4 µm)?" Each answer lists the layer, what kind of shape it is, where it is, and its **instance path**, such as `TOP/INV#e1[3,1]`. You read that path like a street address: inside the top block `TOP`, follow its second placement (`#e1`, counting from zero) of the `INV` block, and take the copy in column 3, row 1 of that grid.

How it gets there:

1. **Give each block its own small map.** A chip reuses blocks: one memory bit might be stamped out a million times. The design file stores the block once, plus a list of "put a copy here, rotated like this." CONSTRUKT keeps it that way. Each block gets one map of its own shapes (one R-tree per layer) and one map of where its copies of other blocks sit, both drawn in the block's own coordinates. A block used a million times is still stored once, so memory grows with the size of the *file*, not with the number of shapes on the chip. Building also catches broken designs, like a block that (through other blocks) contains itself.
2. **Walk down only where it matters.** To answer a question, CONSTRUKT starts at the top block and looks up which copies overlap your region. It steps into just those, translates your region into each copy's own coordinates (undoing its rotation and shift), and repeats until it reaches the shapes. Copies far away are never opened.
3. **Place the few candidates, then double-check.** Each candidate shape is moved to its real spot on the chip, the same way a full unfold would, and gets an exact test. An L-shaped piece of metal has a box that covers its empty corner, so the exact test drops false matches. The test uses whole numbers only, so rounding can never flip an answer. The shortcuts in step 2 are only ever generous, never tight, so the answers match unfolding the whole chip shape by shape. Tests check this on thousands of random designs, at every angle, mirrored and scaled.

Wires are handled exactly when they run horizontally or vertically, which is nearly all chip wiring. Diagonal wire pieces use a slightly generous box for now.

In the benchmark, a test chip with 808 million shapes loads in about 20 milliseconds, using 85 MB of memory. A query takes about 12 microseconds.

**Known limits (for now):** a file that is already *flat* (millions of shapes in one block) has no reuse to exploit, so it still costs memory for every shape. The rarely used GDSII "absolute angle/magnification" flags are read but not yet applied.

## Step 4: Build the wiring diagram (connectivity graph)

**What it does:** Records which parts are connected to which, using the netlist. Each component is a dot, and each wire (*net*) links the dots it touches. It also lines the netlist up with the layout (see *Linking the layout and the netlist* below).

**Why it matters:** Many important questions are about relationships, not location: "If this signal is slow, what does it affect?" Following the wiring diagram answers that by tracing real connections, the way you'd trace a route on a subway map.

**In the code:** `construkt-netlist` reads the wiring list and `construkt-graph` builds the diagram.

**Status: working.** Try it on the small example counter that ships with the tests:

```sh
F=crates/construkt-mcp/tests/fixtures
construkt netlist $F/counter.v $F/cells.cdl                      # overview
construkt netlist $F/counter.v $F/cells.cdl --net 'q[0]'         # what is on this wire?
construkt netlist $F/counter.v $F/cells.cdl --instance _2_       # what does this cell touch?
construkt netlist $F/counter.v $F/cells.cdl --trace _1_ q_reg_1_ # how are these two linked?
```

```text
net q[0] (3 pins)
top-level output pin
  q_reg_0_.Q  [sky130_fd_sc_hd__dfrtp_1]  (drives)
  _1_.A  [sky130_fd_sc_hd__inv_1]
  _2_.A  [sky130_fd_sc_hd__xor2_1]
```

How it gets there:

1. **Read the wiring list.** CONSTRUKT reads the two common formats. *Verilog* is what chip-design tools write after turning a design into real logic cells ("gate-level"). *SPICE* (and its cousin *CDL*) lists individual transistors. Both say the same kind of thing: "this cell, its pin A is on wire n1, its pin Y is on wire n2."
2. **Unfold the blocks, joining wires as it goes.** Like a layout, a netlist is built from blocks inside blocks. A wire called `y` inside a block is really the same wire as whatever the parent plugged into that block's `y` pin. CONSTRUKT follows every block down to the actual cells and joins the names, so each real wire ends up with one main name (the one nearest the top) plus all its other names as aliases. You can look a wire up by any of them.
3. **Know which pin is talking.** If you also give the cell library (for example SKY130's `.cdl` files), CONSTRUKT learns each cell's pin directions, so it can say which pin *drives* a wire (the output) and which ones only listen. When you mix Verilog and SPICE files, the Verilog is the design and the SPICE files just describe the cells. They are not unfolded into transistors.
4. **Answer by lookup.** Every wire knows its pins and every cell knows its wires, so "what is on this net?" is instant. To trace how two cells are linked, CONSTRUKT searches outward from one cell, wire by wire, until it reaches the other. It skips very busy wires like power, ground and clocks by default, because they connect almost everything and would make every answer "via ground."

Anything the reader can't use, such as simulation-only code in a Verilog file, is skipped and reported as a note instead of silently ignored.

### Linking the layout and the netlist

The layout and the netlist describe the same chip from two sides: one says where every shape is, the other says what connects to what. A layout file doesn't record the netlist's names for each placed cell, so CONSTRUKT links the two through the names they do share.

- **Cell types.** If the netlist uses `sky130_fd_sc_hd__nand2_1` 7 times, the layout should hold 7 copies of the cell with that name. CONSTRUKT counts both sides for every cell type, through every level of blocks and arrays. This is the first, quick step of the check chip teams call *LVS* (layout versus schematic).
- **Pins.** Text labels on the chip's top block usually name its pins, and pins are wires. CONSTRUKT checks which labels name a netlist wire, and can show where a wire's label sits on the chip.

```sh
construkt compare chip.gds chip.v                 # do the two sides agree?
construkt compare chip.gds chip.v --net wb_clk_i  # where is this wire labeled?
```

```text
Cell types: 57 of 57 used by the netlist have the same count in the layout
Top-cell labels: 578 of 578 name a netlist net
```

That's the real Caravel example project. When a count is off, the report lists that cell type first, with both numbers.

### Following a wire through its metal

A label marks one spot on a wire. The wire itself is a chain of metal shapes that can climb through several layers and cross the whole chip. CONSTRUKT can follow it:

```sh
construkt trace chip.gds chip.v --stack sky130 --net 'io_out[3]'          # from its label
construkt trace chip.gds --stack sky130 --at 2790,771.4 --layer 70/20     # from any point
```

```text
Net io_out[3]:
18 connected shape(s): li1 2, mcon 1, met1 5, via 1, met2 3, via2 1, met3 5
within (2787.205, 771.16)..(2800, 774.945)
labeled: io_out[3]
Cell pins reached: 1
  sky130_fd_sc_hd__buf_12.X  user_proj_example/sky130_fd_sc_hd__buf_12#e215130
...
Netlist check: all 1 cell pin(s) of the net match by cell type and pin name
```

How it gets there:

1. **Learn which layers connect.** A layout file only has layer numbers. Which numbers are metal, and which are the *vias* that join two metals, depends on the manufacturing process. A short text file, the *layer stack*, says so. SKY130's is built in. For another process you write one line per layer (see the [SKY130 one](../crates/construkt-xref/stacks/sky130.txt) for the format).
2. **Spread out from the start.** Take the shape under the label and ask the map (step 3) for shapes nearby on the same metal, and for vias that join it. Keep those that really touch, then repeat from each of them until nothing new turns up. It works across cell borders, so it doesn't matter which block a piece of metal was drawn in.
3. **Read the pins on the way.** Standard cells label their own pins. When the wire arrives at a shape labeled `A` inside a NAND gate, it has reached that gate's pin `A`.
4. **Compare with the netlist.** The netlist says which pins the wire should reach. If the metal misses one, the wire may be broken (an *open*). If it also carries another wire's name, the two may be shorted together.

**Known limits (for now):** a trace needs a starting point, so a wire with no label in the top block has to be started from a point on it. Pins are compared by cell type and pin name ("two `nand2_1` cells on pin `A`"), because the layout doesn't record the netlist's instance names. The built-in SKY130 stack covers metal only: it doesn't follow wires through silicon or polysilicon, and doesn't know about special devices drawn in metal, such as capacitors between met3 and met4 or metal resistors. By default a trace stops after 100,000 shapes and says so, which happens on the power wires of a large chip. Verilog `generate` blocks and parameterized bus widths aren't expanded, and SPICE names must match in letter case.

## Step 5: Build the catalog (embeddings)

**What it does:** Creates a short numeric "fingerprint" (an *embedding*) for each layout cell, each netlist block and each placed cell, so that things that are built alike get similar fingerprints. It also lets you search names loosely, so a rough guess still finds the right thing.

**Why it matters:** Sometimes you don't know the exact name of what you're looking for. You want "blocks that look like this one" or "the cell called something like clk gate." Fingerprints let the system find likely matches by similarity, the way a music app suggests songs that sound like the one you're playing.

**In the code:** `construkt-embed`.

**Status: working (built-in fingerprints).** No AI model is involved: CONSTRUKT simply counts things it already knows about the design.

```sh
F=crates/construkt-mcp/tests/fixtures
construkt similar $F/counter.v $F/cells.cdl --instance q_reg_0_  # cells wired like this one
construkt similar $F/counter.v $F/cells.cdl --name "qreg 1"      # names that resemble this
construkt similar chip.gds --cell sky130_fd_sc_hd__nand2_1       # layout cells shaped like this
construkt similar cells/*.cdl --module sky130_fd_sc_hd__a21oi_1  # blocks built like this
```

```text
instances wired like q_reg_0_ (compared on: function, neighbors, pins)
  0.883  q_reg_1_ (sky130_fd_sc_hd__dfrtp_1)  [function 1.00, neighbors 0.71, pins 1.00]
  0.535  _2_ (sky130_fd_sc_hd__xor2_1)  [function 0.00, neighbors 0.84, pins 0.99]
```

Each match gets an overall score from 0 (nothing alike) to 1 (identical), plus a score for each part of the fingerprint, so you can see *why* two things matched.

What goes into a fingerprint:

1. **A layout cell:** which layers it uses and how much area each one covers, roughly how many shapes it has, and the names of its pin labels. Cells placed inside it count too, scaled up by how many times they're placed.
2. **A netlist block:** which parts it is built from (for example "4 transistors" or "2 NAND gates and a flip-flop") and how they're wired: how many wires join two gates, how many reach the outside, and so on. The counts are reduced to ratios, so a bigger version of the same circuit (with twice as many transistors in parallel) still looks the same.
3. **A placed cell:** what kind of cell it is (`nand2_4` counts as a `nand2`), what kinds of cells it is wired to, and how many inputs and outputs it has.
4. **A name:** for loose name search, each name is cut into overlapping three-letter pieces, ignoring case and punctuation. Names that share more pieces score higher, so `clkgate` finds `CLK_GATE_3`.

**How good is it?** On the SKY130 cell library, a cell's closest match is the same logic gate in another size about half the time from the layout or SPICE, and 86% of the time from CDL netlists. It's in the top five 85 to 94% of the time. Guessing at random would be right less than 1% of the time. See [benchmark 5](../benchmarks/README.md#5-look-alike-search-with-design-fingerprints).

**Optional: search by meaning.** If you install CONSTRUKT with its optional text model, you can also search by description: `--meaning "flip-flop with asynchronous reset"`. This works on your own documents (specs, notes) too. The model is a small AI that turns sentences into fingerprints so that similar meanings land close together. It runs entirely on your computer with files you download once, and it never writes text. It is off unless you switch it on. See [Search by meaning](text-model.md).

**Known limits (for now):** the fingerprints can't tell mirror-image gates apart (AND-OR versus OR-AND), because they are built from the same parts. Searching compares against every item one by one, which is fine for thousands of cells but not millions. The text model knows ordinary language well but not cell abbreviations like `a21oi`, so it helps most with documents.

---

## Step 6: Find candidates for a question

**What it does:** Answers questions that need more than one helper at once, such as *"which cells like this buffer sit in this corner of the chip, on wire `n42`?"* The map knows the corner, the wiring diagram knows the wire, and the catalog knows what is like the buffer.

**Why it matters:** Each helper is good at a different kind of question. Combining them (called *hybrid retrieval*) gives better results than any one alone.

**In the code:** `construkt-search`.

**Status: working.** Try it with any mix of conditions:

```sh
construkt search chip.gds chip.v --stack sky130 \
    --like-cell sky130_fd_sc_hd__buf_12 --region 2700,700,2800,900 --net 'io_out[3]'
```

You can ask for cells like a layout cell (`--like-cell`), like one particular part of the netlist (`--like-instance`), or with a name like some text (`--name`).

**Matching the two sides.** To mix the helpers, CONSTRUKT has to know that *this* cell in the layout is *that* part in the netlist. The layout doesn't say, so CONSTRUKT works it out like a crossword. It follows every signal wire through the metal, and starts from the wires with a label. If wire `a` feeds exactly one inverter in the layout and exactly one in the netlist, those two must be the same inverter. That settles the inverter's other wire, which settles the next cell, and so on. Where two cells are perfect twins (the same type on the same wires), it says it doesn't know instead of guessing.

## Step 7: Double-check the candidates

**What it does:** Makes sure that every result really fits. Location and wiring are facts, so they decide *whether* a cell is in the answer. Likeness is an estimate, so it only decides the *order*. A cell in the wrong place or on another wire is never returned, however similar it is.

**Why it matters:** Fingerprints are good at "probably," but engineers need "definitely." This step removes wrong guesses before anything reaches the AI, which is the main defense against the AI making things up.

**Status: working**, as part of the same search. **Known limits (for now):** the wiring condition means "directly on this wire", not "a few cells away". Filler cells and perfect twins have no netlist name in the results. Matching the two sides follows every signal wire once, which takes under a second on the Caravel example but will take longer on a bigger chip.

## Step 8: Answer, with sources

**What it does:** Takes one question and gathers what all the helpers know about it, as a list of facts. Every fact is one plain sentence with one *citation*: either a line of the netlist file, or a place in the layout (which cell, which layer, which coordinates), plus the wire it is about.

**Why it matters:** An answer you can't check isn't useful in chip design. Citations let an engineer jump straight to the spot in their own tools and confirm it.

**In the code:** `construkt-answer`.

**Status: working.** Ask about a wire, a part, a cell type, a spot on the chip, or how two parts are connected:

```sh
construkt ask chip.gds chip.v --stack sky130 --net 'io_out[3]'     # a wire
construkt ask chip.gds chip.v --stack sky130 --instance output84   # one part of the netlist
construkt ask chip.gds chip.v --stack sky130 --cell sky130_fd_sc_hd__nand2_1
construkt ask chip.gds chip.v --stack sky130 --at 2790,771.4       # what is here?
construkt ask chip.v --path _159_ output84                         # how are these linked?
```

```text
[3] pin output84.X is on net io_out[3]
     chip.v:1812375, instance output84, cell sky130_fd_sc_hd__buf_12, net io_out[3]
[4] the label "io_out[3]" is here
     chip.gds, cell user_proj_example, at user_proj_example, layer 70/5, (2798, 771.46), net io_out[3]
```

You can open line 1,812,375 of `chip.v`, or go to (2798, 771.46) in a layout viewer, and see for yourself.

**Who writes the answer?** CONSTRUKT doesn't use an AI model for this. It only states facts it has looked up. If an AI assistant asked the question (see the next section), it writes the explanation in its own words and quotes the citations.

**It says what it doesn't know.** If a file is missing, a wire is too big to follow, or two parts can't be told apart, the answer ends with a note that says so.

---

## Talking to AI agents (the MCP plug-in)

**What it does:** Lets an AI assistant, such as Claude or Cursor, use CONSTRUKT as a tool. You tell your assistant "here's my chip file," and from then on it can look things up in the design on its own while it chats with you.

**Why it matters:** An AI model can't open a chip file and "see" it accurately. With this plug-in it doesn't need to: it asks CONSTRUKT precise questions and gets precise answers back, complete with addresses it can quote. The AI does the explaining, and CONSTRUKT supplies the facts. Because the AI runs on your side, CONSTRUKT itself never pays for or calls any AI service.

**How it works, simply:** MCP is a standard "plug" shape that most AI assistants accept. Your assistant starts `construkt mcp chip.gds` in the background and sends it small typed questions, for example "list the layouts," "what touches this box on this layer," or "where is the label VDD." CONSTRUKT answers in a structured format the assistant understands. There are twenty questions it can ask today: one that gathers everything about a wire, part or place with a citation for each fact, five about the layout, six about the wiring, three that line the layout up with the wiring (including following a wire through its metal), one that combines likeness, location and wiring, and four for finding look-alikes and loosely matching names (see [the tool list](mcp.md#tools)). With the optional text model there is one more, for searching by meaning.

**Status: working.** Setup takes one command. See [docs/mcp.md](mcp.md).

## How do we know the answers are right?

We check CONSTRUKT against other tools instead of trusting it. The [benchmarks](../benchmarks/README.md) use real chip building blocks from SkyWater's open-source SKY130 process, all 437 of them arranged the way a real chip lays them out. Then:

1. **A second opinion on every answer.** We asked 12,000 random "what's here?" questions and had a separate, well-known layout tool answer each one too. The two agreed on every single answer.
2. **A real AI, tested like a new hire.** An AI assistant that had never seen the design answered 13 engineering questions using only CONSTRUKT's plug-in, and got all 13 right. Its first attempt missed one because our tool's wording was ambiguous, so we fixed the tool rather than the test.
   We then gave an AI assistant 19 questions about the wiring of a real chip, such as "which part drives this wire?" and "where is the part that this one feeds?". It got all 19 right on the first try.
3. **Speed on something big.** A design with 808 million shapes is ready to search in about 20 thousandths of a second, and each question takes about 12 millionths of a second.
4. **A second opinion on the wiring.** We loaded a real SKY130 chip netlist (about 487,000 cells and 1.8 million pins) into CONSTRUKT and into SpyDrNet, a separate netlist library. For every pin we asked "which other pins share its wire?" The two agreed on all 760 connected wires. CONSTRUKT took 2 seconds and SpyDrNet took 70.
5. **Does "similar" mean similar?** In a cell library, every gate comes in several sizes. We asked CONSTRUKT for each cell's closest look-alike, without letting it see the names, and checked whether it picked the same gate in another size. It did up to 86% of the time, and the right answer was in its top five up to 94% of the time.

6. **A second opinion on following wires.** On a real SKY130 layout we followed all 541 labeled signal wires through their metal and had KLayout, a separate layout tool, do the same. The metal was identical every time. We also started from every cell pin, and the groups of pins we found matched the netlist for all 758 signal wires.

7. **Combined questions, checked against the chip's own records.** The tool that laid out the chip also wrote down where it put every part, by name. CONSTRUKT doesn't read that file, which makes it a good answer key. All 771 cells that CONSTRUKT matched to a netlist part were the right ones, and 1,000 random searches mixing likeness, area and wire returned exactly the right cells.

8. **Every citation, looked up.** We asked 1,515 questions and went to each of the 16,701 sources that the answers named, using other tools. Every fact was true at the place it pointed to.

## Keeping it safe

CONSTRUKT opens files that might come from anyone, so a few simple rules are built in:

- **It never phones home.** No internet connections and no usage tracking. Your design stays on your computer.
- **It only looks, never touches.** Reading and searching a design never changes the file.
- **Bad files get a polite "no," not a crash.** If a file is damaged or deliberately broken, CONSTRUKT says what's wrong and where. We test this by feeding it tens of thousands of scrambled files on every change.
- **It never follows "also read this other file."** Netlist formats can say "include file X." CONSTRUKT ignores that and only reads the files you hand it.
- **It won't be tricked into endless work.** A tiny file can say "repeat this a thousand times, inside something repeated a thousand times, inside..." and describe more shapes than any computer can hold. CONSTRUKT counts as it goes and stops with a clear message once a sensible limit is passed.
- **AI agents only see what you allow.** The agent plug-in only opens the files you name when you start it. The agent can't ask for any other file.

See [SECURITY.md](../SECURITY.md) for the details.

## Why Rust?

Chip files are huge and the queries need to be fast. Rust gives us C-like speed with strong safety guarantees: whole classes of crashes and memory bugs are caught before the code ever runs. That matters when parsing large binary files that may come from anywhere.

## Where we are today

All eight steps work today, and so does the plug-in that lets AI agents use them. An optional local text model for searching by meaning also works. See the [roadmap in the main README](../README.md#roadmap).
