"""Generates wiring questions for an AI agent, with an answer key that does
not come from CONSTRUKT.

The questions are about the Caravel example project. The key is worked out
from the netlist read as plain text, the pin directions in the cell
library's own Verilog models, the place-and-route tool's DEF file (where each
instance is), and KLayout (which metal belongs to which net).

Usage:
    python agent_netlist_questions.py CELL_LIBRARY STACK_FILE LAYOUT.gds \
        NETLIST.v PLACEMENT.def OUT_DIR

Writes netlist_questions.json (given to the agent) and netlist_answers.json
(kept from it) to OUT_DIR, and cells.cdl, the library cells the design uses,
next to the netlist, to serve along with it.
"""

import collections
import json
import random
import re
import sys
from pathlib import Path

import klayout.db as kdb

BENCHMARKS = Path(__file__).parent
sys.path.insert(0, str(BENCHMARKS / "answer"))
from citations import POWER, Checker, Layout, Netlist  # noqa: E402

PREFIX = "sky130_fd_sc_hd__"
MAX_FANOUT = 50


def family(cell):
    """nand2 for sky130_fd_sc_hd__nand2_1."""
    return cell.removeprefix(PREFIX).rsplit("_", 1)[0]


def output_pins(library, cells):
    """Each cell type's output pins, from the library's Verilog models."""
    out = {}
    for cell in cells:
        base = family(cell)
        model = Path(library, "cells", base, f"{PREFIX}{base}.functional.v")
        text = model.read_text() if model.exists() else ""
        out[cell] = set(re.findall(r"^\s*output\s+(\w+)", text, re.M))
    return out


class Design:
    """The wiring as a graph of instances and signal nets."""

    def __init__(self, checker, outputs):
        self.pins = checker.netlist.pins
        self.on_net = checker.netlist.on_net
        self.cell = {name: placed[0] for name, placed in checker.layout.placed.items()}
        self.outputs = outputs
        self.signals = sorted(checker.start)
        self.driver = {}
        for net in self.signals:
            drivers = [(i, p) for i, p in self.on_net[net] if self.is_output(i, p)]
            if len(drivers) == 1:
                self.driver[net] = drivers[0][0]

    def is_output(self, instance, pin):
        return pin in self.outputs[self.cell[instance]]

    def readers(self, net):
        """Instances with an input on the net, without antenna diodes."""
        return sorted(
            {i for i, p in self.on_net[net] if not self.is_output(i, p) and family(self.cell[i]) != "diode"}
        )

    def nets_between(self, start, end):
        """How many nets a shortest chain between two instances crosses."""
        distance = {start: 0}
        queue = collections.deque([start])
        while queue:
            at = queue.popleft()
            if at == end:
                return distance[at]
            for net in set(self.pins[at].values()):
                if len(self.on_net[net]) > MAX_FANOUT:
                    continue
                for other, _ in self.on_net[net]:
                    if other not in distance:
                        distance[other] = distance[at] + 1
                        queue.append(other)
        return None


def questions(checker, design, rng):
    """(question, answer, kind of answer), in the order they are asked."""
    netlist, layout = checker.netlist, checker.layout
    logic = sorted(i for i in design.driver.values() if family(design.cell[i]) not in ("conb", "diode"))
    inner = [n for n in design.driver if re.fullmatch(r"\w+", n)]
    busy = [n for n in inner if 3 <= len(design.readers(n)) <= 8]
    flops = sorted(i for i in design.cell if family(design.cell[i]) == "dfxtp")
    um = lambda v: v / 1000  # noqa: E731

    yield "How many cell instances does the netlist contain in total?", sum(netlist.cells.values()), "int"
    kind = PREFIX + "and2_1"
    yield f"How many instances of the cell {kind} are in the netlist?", netlist.cells[kind], "int"
    yield (
        "How many flip-flops are in the design? They are the cells of the dfxtp family, in any drive strength.",
        len(flops),
        "int",
    )
    net = rng.choice(busy)
    yield f"Which instance drives net {net}?", design.driver[net], "str"
    net = rng.choice(busy)
    yield f"How many cell pins are on net {net}, counting the driving pin and any antenna diodes?", len(design.on_net[net]), "int"
    net = rng.choice(busy)
    yield (
        f"Which instances have an input pin on the net that instance {design.driver[net]} drives? "
        "Leave out antenna diodes (cells of the diode family).",
        design.readers(net),
        "set",
    )
    port = rng.choice([n for n in design.driver if n.startswith("wbs_dat_o[")])
    yield f"What type of cell drives the chip's output pin {port}? Give the full cell name.", design.cell[design.driver[port]], "str"
    port = rng.choice([n for n in design.signals if n.startswith("wbs_dat_i[") and design.readers(n)])
    yield (
        f"Which instances does the chip's input pin {port} connect to directly? "
        "Leave out antenna diodes (cells of the diode family).",
        design.readers(port),
        "set",
    )
    flop = rng.choice(flops)
    yield f"Which instance drives the D input of flip-flop {flop}?", design.driver[design.pins[flop]["D"]], "str"
    flop = rng.choice(flops)
    clock = design.pins[flop]["CLK"]
    yield (
        f"How many flip-flops (dfxtp family), {flop} included, get their clock from the same net as flip-flop {flop}?",
        sum(design.pins[f]["CLK"] == clock for f in flops),
        "int",
    )
    # Two steps back: the driver of the driver.
    chains = []
    for name in inner:
        first = design.driver[name]
        nets = {n for p, n in design.pins[first].items() if p not in POWER and not design.is_output(first, p)}
        if len(nets) == 1 and (n := nets.pop()) in design.driver:
            chains.append((name, design.driver[n]))
    net, second = rng.choice(chains)
    yield (
        f"The instance that drives net {net} has a single signal input. Which instance drives that input?",
        second,
        "str",
    )
    while True:
        a, b = rng.sample(logic, 2)
        if (steps := design.nets_between(a, b)) and steps >= 4:
            break
    yield (
        f"What is the smallest number of nets you have to pass through to get from instance {a} to instance {b}? "
        f"Do not go through nets with more than {MAX_FANOUT} cell pins.",
        steps,
        "int",
    )
    most = max(len(design.on_net[n]) for n in design.signals)
    yield "Apart from the power nets vccd1 and vssd1, how many cell pins does the net with the most cell pins have?", most, "int"

    # Questions that need the layout and the netlist together.
    while True:
        net = rng.choice(inner)
        used = metals(checker, net)
        if len(used) >= 3:
            break
    yield (
        f"Which metal layers does net {net} run on? List their names, out of li1, met1, met2, met3, met4 and met5.",
        used,
        "set",
    )
    x, y, net = point_on_net(checker, inner, rng)
    yield f"Which net is the met2 metal (layer 69/20) at the point ({um(x)}, {um(y)}) micrometers part of?", net, "str"
    # Neighbors share a thin edge, so ask about the middle of a cell.
    instance = rng.choice([i for i in logic if design.cell[i].endswith("_1")])
    x0, y0, x1, y1 = layout.boxes[instance][1]
    x, y = (x0 + x1) // 2, (y0 + y1) // 2
    yield (
        f"Which netlist instance is the cell placed at the point ({um(x)}, {um(y)}) micrometers?",
        instance,
        "str",
    )
    while True:
        net = rng.choice(busy)
        boxes = {i: layout.boxes[i][1] for i in {*design.readers(net), design.driver[net]}}
        # A line in the widest gap between the net's cells.
        edges = sorted((b[0], b[2]) for b in boxes.values())
        gap, line = max((b[0] - a[1], (a[1] + b[0]) // 2) for a, b in zip(edges, edges[1:]))
        inside = sorted(i for i, b in boxes.items() if b[2] < line)
        if gap > 5_000 and len(inside) >= 2:
            break
    yield (
        f"Which instances with a pin on net {net} lie completely to the left of x = {round(um(line), 1)} micrometers? "
        "Leave out antenna diodes (cells of the diode family).",
        inside,
        "set",
    )
    single = [(design.driver[n], readers[0]) for n in inner if len(readers := design.readers(n)) == 1]
    instance, target = rng.choice(single)
    x0, y0, _, _ = layout.boxes[target][1]
    yield (
        f"Instance {instance} drives exactly one other cell (not counting antenna diodes). Where is that cell in the "
        "layout? Give the x and y of the lower left corner of the box around all its shapes, in micrometers.",
        [um(x0), um(y0)],
        "pair",
    )
    missing = max(int(m[1]) for i in design.cell if (m := re.fullmatch(r"_(\d+)_", i))) + 7
    yield f"How many pins does instance _{missing}_ have? If there is no such instance, answer 0.", 0, "int"


def metals(checker, net):
    layout = checker.layout
    x, y = checker.start[net]
    names = ("li1", "met1", "met2", "met3", "met4", "met5")
    return [name for name in names if layout.net_box(x, y, name) != (1, 1, -1, -1)]


def point_on_net(checker, nets, rng):
    """A point well inside some met2 shape of a random net."""
    layout = checker.layout
    while True:
        net = rng.choice(nets)
        found = layout.l2n.probe_net(layout.regions["li1"], kdb.Point(*checker.start[net]))
        for polygon in layout.l2n.shapes_of_net(found, layout.regions["met2"], True).each():
            center = polygon.bbox().center()
            if polygon.is_box() and polygon.bbox().height() > 3_000:
                return center.x, center.y, net


def main():
    library, stack_file, layout_file, netlist_file, def_file, out = sys.argv[1:]
    checker = Checker(Netlist(netlist_file), Layout(layout_file, def_file, stack_file), netlist_file, layout_file)
    used = sorted(checker.netlist.cells)
    design = Design(checker, output_pins(library, used))
    asked = list(questions(checker, design, random.Random(8)))

    note = "Coordinates are in micrometers. Net and instance names are those of the netlist."
    listed = [{"id": i, "question": text} for i, (text, _, _) in enumerate(asked, 1)]
    key = [{"id": i, "answer": answer, "kind": kind} for i, (_, answer, kind) in enumerate(asked, 1)]
    out = Path(out)
    header = {"layout_name": Path(layout_file).stem, "note": note}
    (out / "netlist_questions.json").write_text(json.dumps({**header, "questions": listed}, indent=1) + "\n")
    (out / "netlist_answers.json").write_text(json.dumps(key, indent=1) + "\n")
    models = [Path(library, "cells", family(cell), f"{cell}.cdl") for cell in used]
    cdl = "\n".join(model.read_text() for model in models if model.exists())
    Path(netlist_file).with_name("cells.cdl").write_text(cdl)
    print(f"{len(asked)} questions")


if __name__ == "__main__":
    main()
