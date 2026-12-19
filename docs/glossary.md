# Glossary

**Cell:** A reusable building block in a chip layout, such as a single logic gate or memory bit. Cells can contain other cells.

**Embedding:** A list of numbers that captures what something is "like." Similar things have similar embeddings, which lets a computer search by meaning instead of exact words.

**GDSII:** The long-standing standard file format for chip layouts. It stores shapes, layers, and cells in a compact binary form.

**Hierarchy:** The way a chip is built from blocks that contain smaller blocks, like a city made of neighborhoods made of houses.

**Hybrid retrieval:** Finding information by combining several search methods (here: location, connections, and similarity) instead of relying on one.

**Instance:** One placement of a cell in a design. A cell used 1,000 times has 1,000 instances.

**Instance path:** The "street address" of one copy of a block, from the top of the design down, such as `TOP/INV#e1[3,1]`.

**Layer:** One material or level in the chip, such as a particular metal wiring level. Each shape belongs to a layer.

**LLM (large language model):** An AI model that reads and writes text, such as the ones behind chat assistants.

**Net:** A single electrical connection: everything that is wired together and carries the same signal.

**Netlist:** A list of all the components in a circuit and the nets that connect them. It describes the wiring, not the physical shapes.

**OASIS:** A newer, more compact layout format designed as a successor to GDSII for very large designs.

**R-tree:** A data structure that organizes shapes by location so you can quickly find everything inside or near a given area.

**RAG (retrieval-augmented generation):** A technique where an AI first looks up relevant facts, then writes its answer based on those facts instead of from memory alone.
