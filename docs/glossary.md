# Glossary

**Cell:** A reusable building block in a chip layout, such as a single logic gate or memory bit. Cells can contain other cells.

**Citation:** Where a fact comes from, so that you can check it yourself. In CONSTRUKT it is a line of a netlist file, or a cell, layer and position in a layout file.

**CDL:** A flavor of SPICE used by chip-design tools to describe cells transistor by transistor. It can also say which pins are inputs and outputs.

**Driver:** The pin that sends a signal onto a net (an output). The other pins on the net only receive it.

**Embedding:** A list of numbers that captures what something is "like." Similar things have similar embeddings, which lets a computer search by meaning instead of exact words.

**Fingerprint:** CONSTRUKT's built-in kind of embedding. It is made by counting things in the design (layers, parts, wiring patterns), with no AI model involved, and it is split into named parts so you can see which part made two things match.

**Fuzzy search:** Finding names that are close to what you typed, even with different capitals, separators or small typos.

**GDSII:** The long-standing standard file format for chip layouts. It stores shapes, layers, and cells in a compact binary form.

**Fanout:** How many pins a net connects. Power, ground and clock nets have huge fanouts.

**Drive strength:** How much current a logic gate can push. Cell libraries offer each gate in several strengths, marked by a number at the end of the name: `nand2_1`, `nand2_2`, `nand2_4`.

**Gate-level netlist:** A netlist made of real logic cells (inverters, flip-flops and so on), as written by synthesis and place-and-route tools.

**Hierarchy:** The way a chip is built from blocks that contain smaller blocks, like a city made of neighborhoods made of houses.

**Hybrid retrieval:** Finding information by combining several search methods (here: location, connections, and similarity) instead of relying on one.

**Instance:** One placement of a cell in a design. A cell used 1,000 times has 1,000 instances.

**Instance path:** The "street address" of one copy of a block, from the top of the design down, such as `TOP/INV#e1[3,1]`.

**Layer stack:** The list of a manufacturing process's wiring layers and which *vias* connect them. CONSTRUKT needs it to follow a wire from one metal layer to the next.

**Layer:** One material or level in the chip, such as a particular metal wiring level. Each shape belongs to a layer.

**LLM (large language model):** An AI model that reads and writes text, such as the ones behind chat assistants.

**ONNX Runtime:** A free, open-source engine from Microsoft that runs AI models stored in the ONNX file format. CONSTRUKT's optional text model runs on it, on your computer.

**Net:** A single electrical connection: everything that is wired together and carries the same signal.

**Netlist:** A list of all the components in a circuit and the nets that connect them. It describes the wiring, not the physical shapes.

**OASIS:** A newer, more compact layout format designed as a successor to GDSII for very large designs. It saves space by writing repeated shapes once with a repeat pattern, leaving out values that match the previous shape, and optionally compressing parts of the file.

**Open and short:** Two wiring faults. An *open* is a break: two points that should be connected are not. A *short* is the opposite: two different wires touch.

**Pin:** A connection point on a cell, such as the input `A` or output `Y` of an inverter.

**R-tree:** A data structure that organizes shapes by location so you can quickly find everything inside or near a given area.

**RAG (retrieval-augmented generation):** A technique where an AI first looks up relevant facts, then writes its answer based on those facts instead of from memory alone.

**SPICE:** A text format that lists circuit parts (transistors, resistors and so on) and the nets joining them. Originally made for circuit simulation.

**Via:** A small plug of metal that connects a wire on one layer to a wire on the layer above or below, like a staircase between floors.

**Verilog:** A language for describing chips. A *structural* or *gate-level* Verilog file is simply a netlist: which cells are used and how they are wired.

**Text model (sentence embedding model):** A small AI model that turns a sentence into a list of numbers, so that sentences with similar meanings get similar numbers. It reads text but never writes any. CONSTRUKT can optionally use one to search by meaning.
