"""Checks CONSTRUKT's netlist connectivity against SpyDrNet, an independent
Verilog netlist library (BYU, open source).

Both tools flatten the design; for every cell pin we ask "which other cell
pins share its wire?". The two answers must split the pins into exactly the
same groups.

    python accuracy.py REPO TOP FILE.v...
"""

import json
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import spydrnet as sdn


def construkt_groups(repo, top, files):
    exe = Path(repo) / "target/release/examples/dump_pins"
    start = time.time()
    out = subprocess.run(
        [str(exe), "--top", top, *files], check=True, capture_output=True, text=True
    ).stdout
    seconds = time.time() - start
    groups = {}
    for line in out.splitlines():
        inst, pin, net = line.split("\t")
        groups.setdefault(net, set()).add((inst, pin))
    return groups, seconds


class UnionFind:
    def __init__(self):
        self.parent = {}

    def find(self, x):
        self.parent.setdefault(x, x)
        while self.parent[x] != x:
            self.parent[x] = self.parent[self.parent[x]]
            x = self.parent[x]
        return x

    def union(self, a, b):
        a, b = self.find(a), self.find(b)
        if a != b:
            self.parent[b] = a


def is_leaf(definition):
    return len(definition.children) == 0 and not is_assignment(definition)


def is_assignment(definition):
    """SpyDrNet turns `assign a = b;` into a pseudo-cell; it is really a wire."""
    return definition.name.startswith("SDN_VERILOG_ASSIGNMENT")


def clean(name):
    """SpyDrNet keeps the leading backslash of escaped identifiers; CONSTRUKT
    stores the plain name. Only the spelling differs."""
    return name[1:] if name.startswith("\\") else name


def pin_name(inner_pin):
    port = inner_pin.port
    if len(port.pins) == 1:
        return clean(port.name)
    position = port.pins.index(inner_pin)
    if port.is_downto:
        index = port.lower_index + len(port.pins) - 1 - position
    else:
        index = port.lower_index + position
    return f"{clean(port.name)}[{index}]"


def spydrnet_groups(top, files):
    with tempfile.NamedTemporaryFile("w", suffix=".v", delete=False) as joined:
        for f in files:
            joined.write(Path(f).read_text())
            joined.write("\n")
    start = time.time()
    netlist = sdn.parse(joined.name)
    definitions = {d.name: d for lib in netlist.libraries for d in lib.definitions}
    uf = UnionFind()
    leaf_pins = []

    def walk(definition, prefix):
        for cable in definition.cables:
            for wire in cable.wires:
                here = (prefix, id(wire))
                uf.find(here)
                for pin in wire.pins:
                    if not isinstance(pin, sdn.OuterPin):
                        continue
                    child = pin.instance.reference
                    path = prefix + clean(pin.instance.name)
                    if is_assignment(child):
                        # Join input bit k with output bit k of the pseudo-cell.
                        port = pin.inner_pin.port
                        position = port.pins.index(pin.inner_pin)
                        uf.union(here, (path, "assign-bit", position))
                    elif is_leaf(child):
                        key = (path, pin_name(pin.inner_pin))
                        leaf_pins.append(key)
                        uf.union(here, key)
                    elif pin.inner_pin.wire is not None:
                        uf.union(here, (path + "/", id(pin.inner_pin.wire)))
        for instance in definition.children:
            if not is_leaf(instance.reference) and not is_assignment(instance.reference):
                walk(instance.reference, prefix + clean(instance.name) + "/")

    walk(definitions[top], "")
    groups = {}
    for key in leaf_pins:
        groups.setdefault(uf.find(key), set()).add(key)
    return groups, time.time() - start


def main():
    repo, top, files = sys.argv[1], sys.argv[2], sys.argv[3:]
    ours, our_seconds = construkt_groups(repo, top, files)
    theirs, their_seconds = spydrnet_groups(top, files)
    ours_set = {frozenset(g) for g in ours.values()}
    theirs_set = {frozenset(g) for g in theirs.values()}
    our_pins = set().union(*ours_set) if ours_set else set()
    their_pins = set().union(*theirs_set) if theirs_set else set()
    matching = ours_set & theirs_set
    result = {
        "top": top,
        "pins_construkt": len(our_pins),
        "pins_spydrnet": len(their_pins),
        "nets_construkt": len(ours_set),
        "nets_spydrnet": len(theirs_set),
        "nets_identical": len(matching),
        "nets_only_construkt": len(ours_set - theirs_set),
        "nets_only_spydrnet": len(theirs_set - ours_set),
        "construkt_seconds": round(our_seconds, 2),
        "spydrnet_seconds": round(their_seconds, 1),
        "examples_only_construkt": [sorted(g)[:4] for g in list(ours_set - theirs_set)[:3]],
        "examples_only_spydrnet": [sorted(g)[:4] for g in list(theirs_set - ours_set)[:3]],
    }
    print(json.dumps(result, indent=2, default=list))
    return 0 if ours_set == theirs_set else 1


if __name__ == "__main__":
    sys.exit(main())
