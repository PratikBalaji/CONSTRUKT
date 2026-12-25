"""Checks CONSTRUKT's net tracing against KLayout.

KLayout, a separate layout tool, extracts the connectivity of the whole
layout with the same layer stack. For every net that a top-cell label
names, the metal that CONSTRUKT traced must then cover exactly the same
area, layer by layer, as the net KLayout finds under that label.

    cargo run --release -p construkt-xref --example trace_all -- \
        STACK LAYOUT.gds NETLIST.v... > traced.jsonl
    python trace.py STACK_FILE LAYOUT.gds traced.jsonl
"""

import json
import sys
import time

import klayout.db as kdb


def read_stack(path):
    """The stack file, read independently of CONSTRUKT's own parser."""
    metals, vias = {}, {}
    for line in open(path):
        words = line.split("#")[0].split()
        if not words:
            continue
        kind, name, layer = words[0], words[1], tuple(map(int, words[2].split("/")))
        if kind == "metal":
            metals[name] = layer
        else:
            vias[name] = (layer, words[words.index("joins") + 1 :])
    return metals, vias


def extract(layout, metals, vias):
    """Lets KLayout join the layout's shapes into nets."""
    l2n = kdb.LayoutToNetlist(kdb.RecursiveShapeIterator(layout, layout.top_cell(), []))
    regions = {}
    for name, (layer, datatype) in [*metals.items(), *((n, v[0]) for n, v in vias.items())]:
        regions[name] = l2n.make_polygon_layer(layout.layer(layer, datatype), name)
        l2n.connect(regions[name])
    for name, (_, joins) in vias.items():
        for metal in joins:
            l2n.connect(regions[name], regions[metal])
    l2n.extract_netlist()
    return l2n, regions


def main():
    stack_file, layout_file, traced_file = sys.argv[1:]
    metals, vias = read_stack(stack_file)
    layout = kdb.Layout()
    layout.read(layout_file)

    started = time.time()
    l2n, regions = extract(layout, metals, vias)
    print(f"KLayout extracted the layout in {time.time() - started:.1f} s")

    names = {layer: n for n, layer in metals.items()}
    names.update({layer: n for n, (layer, _) in vias.items()})
    checked = identical = shapes = skipped = 0
    for line in open(traced_file):
        traced = json.loads(line)
        if not traced["complete"]:
            skipped += 1  # power: too large for the default limits
            continue
        checked += 1
        ours = {name: kdb.Region() for name in regions}
        for layer, datatype, points in traced["shapes"]:
            polygon = kdb.Polygon([kdb.Point(x, y) for x, y in points])
            ours[names[layer, datatype]].insert(polygon)
        shapes += len(traced["shapes"])
        net = l2n.probe_net(regions[traced["metal"]], kdb.Point(*traced["at"]))
        differ = [
            name
            for name, region in regions.items()
            if not (l2n.shapes_of_net(net, region, True) ^ ours[name]).is_empty()
        ]
        if differ:
            print(f"  {traced['net']}: different metal on {', '.join(differ)}")
        else:
            identical += 1
    print(f"nets with identical metal: {identical} / {checked} ({shapes} shapes)")
    print(f"skipped as incomplete: {skipped}")
    sys.exit(identical != checked)


if __name__ == "__main__":
    main()
