"""Checks CONSTRUKT's combined search against the design's own records.

Asks random questions that mix a net, a region and a cell to resemble. The
expected answer comes from two files CONSTRUKT's search is not given or
does not use for location: where the place-and-route tool put each instance
(the DEF file), and which instances the netlist puts on each net, read here
with a few lines of text matching instead of CONSTRUKT's own reader.

    python check.py REPO LAYOUT.gds NETLIST.v PLACEMENT.def
"""

import collections
import json
import random
import re
import subprocess
import sys
from pathlib import Path

import gdstk

sys.path.insert(0, str(Path(__file__).parent.parent / "xref"))
from links import OUTLINE, PLACED, margins  # noqa: E402

INSTANCE = re.compile(r"^\s*(sky130_\w+)\s+(\\\S+|\w+)\s*\((.*?)\);", re.S | re.M)
PIN = re.compile(r"\.(\w+)\(\s*([^()]*?)\s*\)")
POWER = {"VPWR", "VGND", "VPB", "VNB"}


def boxes(layout_file, def_file):
    """Every instance's cell type and the box around its shapes and labels."""
    layout = margins(layout_file)
    sizes = {}
    for cell in gdstk.read_gds(layout_file, unit=1e-9).cells:
        outline = [p for p in cell.polygons if (p.layer, p.datatype) == OUTLINE]
        if outline:
            (x0, y0), (x1, y1) = outline[0].bounding_box()
            sizes[cell.name] = (round(x1 - x0), round(y1 - y0))
    out = {}
    for line in open(def_file):
        match = PLACED.search(line)
        if not match:
            continue
        name, cell, x, y, orientation = match.groups()
        left, bottom, right, top = layout[cell]
        if orientation in ("S", "FN"):
            left, right = right, left
        if orientation in ("S", "FS"):
            bottom, top = top, bottom
        width, height = sizes[cell]
        x, y = int(x), int(y)
        box = (x - left, y - bottom, x + width + right, y + height + top)
        out[name.replace("\\", "")] = (cell, box)
    return out


def nets(netlist_file):
    """The instances on each signal net, with aliases from `assign` joined."""
    text = open(netlist_file).read()
    parent = {}

    def root(net):
        while parent.get(net, net) != net:
            net = parent[net]
        return net

    for a, b in re.findall(r"^\s*assign\s+(\S+(?: \[\d+\])?)\s*=\s*(\S+(?: \[\d+\])?)\s*;", text, re.M):
        parent[root(clean(a))] = root(clean(b))
    on_net = collections.defaultdict(set)
    for _, name, pins in INSTANCE.findall(text):
        for pin, net in PIN.findall(pins):
            if net and pin not in POWER:
                on_net[root(clean(net))].add(clean(name))
    return on_net


def clean(name):
    return name.replace("\\", "").replace(" ", "")


def touches(a, b):
    return a[0] <= b[2] and b[0] <= a[2] and a[1] <= b[3] and b[1] <= a[3]


def main():
    repo, layout_file, netlist_file, def_file = sys.argv[1:]
    placed = boxes(layout_file, def_file)
    on_net = {n: cells for n, cells in nets(netlist_file).items() if cells}
    names = sorted(on_net)
    rng = random.Random(130)
    signal_cells = sorted({placed[i][0] for cells in on_net.values() for i in cells})

    questions, expected = [], []
    for i in range(1000):
        like = rng.choice(signal_cells)
        net = rng.choice(names)
        # A region around one of the net's cells, so that some answers are
        # not empty: from about one cell to a large part of the chip.
        _, box = placed[rng.choice(sorted(on_net[net]))]
        reach = rng.choice([1_000, 20_000, 200_000, 1_000_000])
        x, y = (rng.randint(box[k] - reach, box[k] + reach) for k in (0, 1))
        region = (x, y, x + reach, y + reach)
        candidates = on_net[net]
        if i % 4 == 0:  # no net: every cell in a small region
            net, region = "-", (x, y, x + 5_000, y + 5_000)
            candidates = placed
        questions.append(f"{like}\t{net}\t{' '.join(map(str, region))}")
        expected.append(sorted((placed[c][0], placed[c][1]) for c in candidates if touches(placed[c][1], region)))

    run = subprocess.run(
        [f"{repo}/target/release/examples/batch_search", "sky130", layout_file, netlist_file],
        input="\n".join(questions) + "\n",
        capture_output=True,
        text=True,
        check=True,
    )
    print(run.stderr.strip())
    same = ordered = named = misnamed = results = empty = 0
    for question, line, want in zip(questions, run.stdout.splitlines(), expected, strict=True):
        found = json.loads(line)
        results += len(found)
        empty += not want
        if sorted((cell, tuple(box)) for cell, box, _, _ in found) == want:
            same += 1
        else:
            print("  differs:", question, len(found), "found,", len(want), "expected")
        scores = [score for *_, score in found]
        ordered += scores == sorted(scores, reverse=True)
        for cell, box, instance, _ in found:
            if instance is not None:
                named += 1
                misnamed += placed[clean(instance)] != (cell, tuple(box))
    n = len(questions)
    print(f"searches with exactly the expected cells: {same} / {n} ({results} cells, {empty} empty answers)")
    print(f"ordered by likeness: {ordered} / {n}")
    print(f"netlist names confirmed by the placement file: {named - misnamed} / {named}")
    sys.exit(same != n or ordered != n or misnamed > 0)


if __name__ == "__main__":
    main()
