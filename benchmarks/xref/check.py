"""Checks `construkt compare` against independent tools.

gdstk counts how many copies of each cell the layout places, and SpyDrNet
(BYU's netlist library) counts the netlist's instances of each cell type
and lists its net names. The script then asks CONSTRUKT the same questions
and checks that the answers agree.

    python check.py REPO LAYOUT.gds NETLIST.v...
"""

import collections
import json
import re
import subprocess
import sys
from pathlib import Path

import gdstk
import spydrnet as sdn


def layout_copies(path):
    (top,) = gdstk.read_gds(path).top_level()
    copies = collections.Counter()

    def walk(cell, times):
        for ref in cell.references:
            n = times * (ref.repetition.size if ref.repetition.size else 1)
            copies[ref.cell.name] += n
            walk(ref.cell, n)

    walk(top, 1)
    return top, copies


def netlist_counts(files):
    netlists = [sdn.parse(f) for f in files]
    tops = [n.top_instance.reference for n in netlists if n.top_instance is not None]
    top = tops[0]
    counts = collections.Counter()

    def walk(definition, times):
        for inst in definition.children:
            ref = inst.reference
            if ref.children:
                walk(ref, times)
            elif not ref.name.startswith("SDN_VERILOG_ASSIGNMENT"):
                # SpyDrNet turns each Verilog `assign` into a made-up cell
                # of this name; it is a wire, not a cell type.
                counts[ref.name] += times

    walk(top, 1)
    nets = set()
    for cable in top.cables:
        if len(cable.wires) == 1 and not cable.is_array:
            nets.add(cable.name)
        else:
            low = cable.lower_index
            nets.update(f"{cable.name}[{low + i}]" for i in range(len(cable.wires)))
    return counts, nets


def main():
    repo, layout, *netlist = sys.argv[1:]
    top, copies = layout_copies(layout)
    counts, nets = netlist_counts(netlist)
    agree = sum(1 for name, n in counts.items() if copies.get(name) == n)
    labels = [label.text for label in top.labels]
    naming = sum(1 for t in labels if t in nets)

    exe = Path(repo) / "target/release/construkt"
    out = subprocess.run([str(exe), "compare", layout, *netlist],
                         check=True, capture_output=True, text=True).stdout
    cells = re.search(r"Cell types: (\d+) of (\d+)", out)
    tops = re.search(r"Top-cell labels: (\d+) of (\d+)", out)
    result = {
        "oracle": {"cell_types": len(counts), "same_count": agree,
                   "top_labels": len(labels), "labels_naming_nets": naming},
        "construkt": {"cell_types": int(cells[2]), "same_count": int(cells[1]),
                      "top_labels": int(tops[2]), "labels_naming_nets": int(tops[1])},
    }
    result["agree"] = result["oracle"] == result["construkt"]
    print(json.dumps(result, indent=2))
    sys.exit(0 if result["agree"] else 1)


if __name__ == "__main__":
    main()
