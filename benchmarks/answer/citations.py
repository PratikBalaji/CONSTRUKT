"""Looks up every source that CONSTRUKT cites in its answers.

Asks about every signal net, and about random instances, cell types, points
and connections. Each fact in the answers names a line of the netlist or a
place in the layout. This script goes there with other tools and checks that
the fact is really true there:

* netlist lines are read as plain text;
* shapes and labels are looked up with KLayout, which also works out by
  itself which shapes are joined into one net;
* placed cells are compared with the DEF file, in which the place-and-route
  tool wrote down where it put each instance. CONSTRUKT never reads it.

    python citations.py REPO STACK_FILE LAYOUT.gds NETLIST.v PLACEMENT.def
"""

import collections
import json
import random
import re
import subprocess
import sys
from pathlib import Path

import gdstk
import klayout.db as kdb

BENCHMARKS = Path(__file__).parent.parent
sys.path[:0] = [str(BENCHMARKS / "search"), str(BENCHMARKS / "xref")]
from check import INSTANCE, PIN, POWER, boxes, clean  # noqa: E402
from links import OUTLINE, PLACED  # noqa: E402
from trace import extract, read_stack  # noqa: E402

LABELS_LI1 = {(67, 5), (67, 16)}


class Netlist:
    """The netlist, read as text."""

    def __init__(self, path):
        self.text = Path(path).read_text()
        self.lines = self.text.split("\n")
        self.parent = {}
        name = r"(\S+(?: \[\d+\])?)"
        for a, b in re.findall(rf"^\s*assign\s+{name}\s*=\s*{name}\s*;", self.text, re.M):
            self.parent[self.root(a)] = self.root(b)
        self.pins = {}  # instance -> {pin: net}
        self.cells = collections.Counter()
        self.on_net = collections.defaultdict(set)
        for cell, instance, pins in INSTANCE.findall(self.text):
            self.cells[cell] += 1
            nets = {pin: self.root(net) for pin, net in PIN.findall(pins) if net}
            self.pins[clean(instance)] = nets
            for pin, net in nets.items():
                self.on_net[net].add((clean(instance), pin))

    def root(self, net):
        net = clean(net)
        while self.parent.get(net, net) != net:
            net = self.parent[net]
        return net

    def statement(self, line):
        """The cell, instance and pins written from this line on."""
        text = "\n".join(self.lines[line - 1 : line + 40])
        match = INSTANCE.match(text)
        if not match:
            return None
        cell, instance, pins = match.groups()
        return cell, clean(instance), {p: self.root(n) for p, n in PIN.findall(pins) if n}


class Layout:
    """The layout in KLayout, plus where the DEF file puts every instance."""

    def __init__(self, path, def_file, stack_file):
        self.layout = kdb.Layout()
        self.layout.read(path)
        metals, vias = read_stack(stack_file)
        self.l2n, self.regions = extract(self.layout, metals, vias)
        self.part = {layer: name for name, layer in metals.items()}
        self.part.update({layer: name for name, (layer, _) in vias.items()})
        self.boxes = boxes(path, def_file)
        self.at = collections.defaultdict(set)
        for instance, (cell, box) in self.boxes.items():
            self.at[cell, box].add(instance)
        self.placed = {}
        for line in open(def_file):
            if match := PLACED.search(line):
                name, cell, x, y, orientation = match.groups()
                self.placed[clean(name)] = (cell, int(x), int(y), orientation)
        self.copies = collections.Counter(cell for cell, *_ in self.placed.values())
        self.labels = {}  # cell -> (outline, {pin: point on li1})
        for cell in gdstk.read_gds(path, unit=1e-9).cells:
            outline = [p for p in cell.polygons if (p.layer, p.datatype) == OUTLINE]
            if outline:
                pins = {}
                for label in cell.labels:
                    if (label.layer, label.texttype) in LABELS_LI1:
                        pins.setdefault(label.text, tuple(map(round, label.origin)))
                self.labels[cell.name] = (outline[0].bounding_box(), pins)

    def pin(self, instance, pin):
        """Where an instance's pin is on the chip, from the DEF position."""
        cell, x, y, orientation = self.placed[instance]
        ((x0, y0), (x1, y1)), pins = self.labels[cell]
        if pin not in pins:
            return None
        px, py = pins[pin]
        dx = x1 - px if orientation in ("S", "FN") else px - x0
        dy = y1 - py if orientation in ("S", "FS") else py - y0
        return round(x + dx), round(y + dy)

    def net_at(self, part, x, y):
        """KLayout's own key for the net at a point. It numbers the nets of
        each circuit separately, and a wire inside a cell stays in its circuit."""
        net = self.l2n.probe_net(self.regions[part], kdb.Point(x, y))
        return net and (net.circuit().name, net.cluster_id)

    def net_box(self, x, y, part=None):
        """The box around the net at a pin, on one layer or on all."""
        net = self.l2n.probe_net(self.regions["li1"], kdb.Point(x, y))
        parts = [part] if part else self.regions
        box = kdb.Box()
        for name in parts:
            box += self.l2n.shapes_of_net(net, self.regions[name], True).bbox()
        return box.left, box.bottom, box.right, box.top

    def shapes(self, layer, box):
        """What is on `layer` with exactly this box: (cell, text or a point)."""
        region = kdb.Box(*box)
        found = []
        found_layer = self.layout.find_layer(*layer)
        it = self.layout.top_cell().begin_shapes_rec_touching(found_layer, region)
        while not it.at_end():
            shape = it.shape()
            if shape.bbox().transformed(it.trans()) == region:
                if shape.is_text():
                    found.append((it.cell().name, shape.text_string))
                else:
                    corner = shape.polygon.transformed(it.trans()).each_point_hull()
                    found.append((it.cell().name, next(iter(corner))))
            it.next()
        return found


class Checker:
    def __init__(self, netlist, layout, netlist_file, layout_file):
        self.netlist, self.layout = netlist, layout
        self.netlist_file, self.layout_file = Path(netlist_file).name, Path(layout_file).name
        # KLayout's number for each signal net, found from a cell pin.
        self.start = {}
        self.name_of = {}
        for net, pins in netlist.on_net.items():
            for instance, pin in sorted(pins):
                point = pin not in POWER and layout.pin(instance, pin)
                if point:
                    self.start[net] = point
                    self.name_of[layout.net_at("li1", *point)] = net
                    break

    def check(self, fact):
        """`None` if the fact holds at its source, else what is wrong."""
        if fact["file"] == self.netlist_file:
            return self.in_netlist(fact)
        if fact["file"] == self.layout_file:
            return self.in_layout(fact)
        return "no such file"

    def in_netlist(self, fact):
        claim = fact["claim"]
        if match := re.fullmatch(r"net (.+) is the chip's (\w+) pin (.+)", claim):
            _, direction, pin = match.groups()
            if self.netlist.root(fact["net"]) != self.netlist.root(pin):
                return "another net is on this pin"
            header = self.netlist.lines[fact["line"] - 1]
            declared = re.search(rf"^\s*{direction}\s+(?:\[[^]]*\]\s*)?{re.escape(pin.split('[')[0])}\s*;", self.netlist.text, re.M)
            return None if header.startswith(f"module {fact['cell']}") and declared else "not a pin"
        statement = self.netlist.statement(fact["line"])
        if not statement:
            return "no instance on this line"
        cell, instance, pins = statement
        if (cell, instance) != (fact["cell"], clean(fact["instance"])):
            return "another instance is on this line"
        if fact["net"] and self.netlist.root(fact["net"]) not in pins.values():
            return "that net is not on this instance"
        if match := re.fullmatch(r"pin (.+)\.(\w+)(?: \(\w+\))? is on net (.+)", claim):
            right = pins.get(match[2]) == self.netlist.root(match[3]) == self.netlist.root(fact["net"])
            return None if right else "wrong net on pin"
        if match := re.match(r"net (.+) connects (\d+) cell pin", claim):
            net = self.netlist.root(match[1])
            right = net == self.netlist.root(fact["net"]) and len(self.netlist.on_net[net]) == int(match[2])
            return None if right else "wrong net or pin count"
        if match := re.search(r"with (\d+) connected pin", claim):
            return None if len(pins) == int(match[1]) else "wrong pin count"
        if match := re.match(r"the netlist uses cell (\S+) (\d+) time", claim):
            return None if self.netlist.cells[match[1]] == int(match[2]) else "wrong count"
        if match := re.fullmatch(r"net (.+) joins (.+)\.([\w/]+) to (.+)\.([\w/]+) \(a (\w+)\)", claim):
            net = self.netlist.root(match[1])
            ends = [(match[2], match[3]), (match[4], match[5])]
            joined = all(self.netlist.pins[clean(i)].get(p) == net for i, ps in ends for p in ps.split("/"))
            return None if joined and net == self.netlist.root(fact["net"]) else "not joined"
        if re.search(r"reaches .+ through \d+ net", claim):
            return None  # the facts that follow list each step
        return "unknown claim"

    def in_layout(self, fact):
        claim, net = fact["claim"], fact["net"] and self.netlist.root(fact["net"])
        if match := re.match(r"the layout has (\d+) placed copies of cell (\S+)", claim):
            # Every placed cell of this design is in the DEF file.
            return None if self.layout.copies[match[2]] == int(match[1]) else "wrong count"
        box = tuple(round(v * 1000) for v in fact["bbox"])
        if re.search(r"copy of (?:cell )?\S+ is here|is this placed cell", claim):
            here = self.layout.at[fact["cell"], box]
            if not here:
                return "no such cell here"
            return None if not fact["instance"] or clean(fact["instance"]) in here else "another instance is here"
        if match := re.match(r"net .+ has \d+ shape\(s\) on (?:metal|via) (\w+)", claim):
            return None if self.layout.net_box(*self.start[net], match[1]) == box else "the net is elsewhere"
        if match := re.match(r"the metal of net .+ reaches all (\d+) cell pin", claim):
            count = len(self.netlist.on_net[net])
            return None if self.layout.net_box(*self.start[net]) == box and count == int(match[1]) else "wrong box or count"
        layer = tuple(fact["layer"])
        found = [what for cell, what in self.layout.shapes(layer, box) if cell == fact["cell"]]
        if not found:
            return "nothing like it here"
        if match := re.fullmatch(r"pin (.+)\.(\w+) is here", claim):
            instance = clean(match[1])
            if match[2] not in found or self.netlist.pins[instance].get(match[2]) != net:
                return "another pin is here"
            x0, y0, x1, y1 = self.layout.boxes[instance][1]
            return None if x0 <= box[0] <= x1 and y0 <= box[1] <= y1 else "pin outside its cell"
        if match := re.fullmatch(r'the label "(.+)" is here', claim):
            return None if match[1] in found and net in (None, self.netlist.root(match[1])) else "another label is here"
        if re.match(r"a (?:polygon|wire)", claim):
            part = self.layout.part.get(layer)
            actual = part and self.name_of.get(self.layout.net_at(part, found[0].x, found[0].y))
            if net in POWER or (net and net not in self.start):
                return None if actual is None else "a signal net is here"
            return None if actual == net else f"KLayout says net {actual}"
        return "unknown claim"


def questions(checker, rng):
    netlist, layout = checker.netlist, checker.layout
    nets = sorted(checker.start)
    signal = sorted({i for net in nets for i, _ in netlist.on_net[net]})
    out = [f"net\t{net}" for net in nets]
    out += [f"instance\t{i}" for i in rng.sample(signal, 300)]
    out += [f"cell\t{cell}" for cell in sorted(netlist.cells)]
    for _ in range(100):
        out.append("path\t" + "\t".join(rng.sample(signal, 2)))
    right, top = layout.layout.top_cell().bbox().p2.x, layout.layout.top_cell().bbox().p2.y
    for i in range(300):
        if i % 3:  # on or next to a cell pin of a signal net
            x, y = checker.start[rng.choice(nets)]
            x, y = x + rng.randint(-500, 500), y + rng.randint(-500, 500)
        else:
            x, y = rng.randint(0, right), rng.randint(0, top)
        out.append(f"place\t{x}\t{y}\t{x}\t{y}")
    return out


def main():
    repo, stack_file, layout_file, netlist_file, def_file = sys.argv[1:]
    checker = Checker(Netlist(netlist_file), Layout(layout_file, def_file, stack_file), netlist_file, layout_file)
    asked = questions(checker, random.Random(131))
    run = subprocess.run(
        [f"{repo}/target/release/examples/batch_ask", stack_file, layout_file, netlist_file],
        input="\n".join(asked) + "\n",
        capture_output=True,
        text=True,
        check=True,
    )
    print(run.stderr.strip())
    right, wrong = collections.Counter(), []
    for question, line in zip(asked, run.stdout.splitlines(), strict=True):
        for fact in json.loads(line):
            problem = checker.check(fact)
            where = "netlist" if fact["line"] else "layout"
            if problem:
                wrong.append((question, problem, fact))
            else:
                right[where] += 1
    for question, problem, fact in wrong[:10]:
        print(f"  {question!r}: {problem}: {fact}")
    total = sum(right.values())
    print(f"facts confirmed at their source: {total} / {total + len(wrong)}", dict(right))
    sys.exit(bool(wrong) or not total)


if __name__ == "__main__":
    main()
