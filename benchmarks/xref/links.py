"""Checks CONSTRUKT's instance matching against the design's placement file.

The place-and-route tool that drew the layout also wrote a DEF file, which
says where it put every instance, by name. CONSTRUKT never reads it: it
works out the same thing from the wiring. Each match must be an instance of
the same cell type at the same spot.

    cargo run --release -p construkt-xref --example link_all -- \
        STACK LAYOUT.gds NETLIST.v... > links.tsv
    python links.py LAYOUT.gds PLACEMENT.def links.tsv
"""

import collections
import re
import sys

import gdstk

PLACED = re.compile(r"- (\S+) (\S+) .*?\+ (?:PLACED|FIXED) \( (-?\d+) (-?\d+) \) (\w+)")
OUTLINE = (81, 4)  # SKY130 marks each standard cell's outline here; DEF positions refer to it


def margins(layout_file):
    """How far each cell's shapes and labels reach past its outline."""
    out = {}
    for cell in gdstk.read_gds(layout_file, unit=1e-9).cells:
        outline = [p for p in cell.polygons if (p.layer, p.datatype) == OUTLINE]
        if not outline:
            continue
        (x0, y0), (x1, y1) = outline[0].bounding_box()
        points = [p for s in cell.polygons for p in s.points]
        points += [label.origin for label in cell.labels]
        points += [p for path in cell.paths for s in path.to_polygons() for p in s.points]
        xs, ys = zip(*points)
        out[cell.name] = [round(v) for v in (x0 - min(xs), y0 - min(ys), max(xs) - x1, max(ys) - y1)]
    return out


def main():
    layout_file, def_file, links_file = sys.argv[1:]
    placed = {}
    for line in open(def_file):
        match = PLACED.search(line)
        if match:
            name, cell, x, y, orientation = match.groups()
            placed[name.replace("\\", "")] = (cell, int(x), int(y), orientation)
    reach = margins(layout_file)

    right = 0
    wrong = []
    for line in open(links_file):
        path, cell, box = line.rstrip("\n").split("\t")
        x0, y0, _, _ = map(int, box.split())
        want_cell, x, y, orientation = placed[path.replace("\\", "")]
        left, bottom, far_right, top = reach[cell]
        # Mirrored cells have their margins swapped.
        if orientation in ("S", "FN"):
            left = far_right
        if orientation in ("S", "FS"):
            bottom = top
        if (cell, x0 + left, y0 + bottom) == (want_cell, x, y):
            right += 1
        else:
            wrong.append(path)
    print(f"matches confirmed by the placement file: {right} / {right + len(wrong)}")
    if wrong:
        print("  wrong, for example:", ", ".join(wrong[:5]))
    sys.exit(bool(wrong) or not right)


if __name__ == "__main__":
    main()
