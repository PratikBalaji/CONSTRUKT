"""Generates the agent Q&A set with answers computed independently by gdstk.

Usage:
    python agent_questions.py <design.gds> <out_dir>

Writes <out_dir>/questions.json (given to the agent) and
<out_dir>/answers.json (kept from the agent, used for grading).
"""

import collections
import json
import pathlib
import random
import sys

import gdstk
import shapely
from shapely import box

DBU = 1000


def main():
    design, out = sys.argv[1], pathlib.Path(sys.argv[2])
    out.mkdir(parents=True, exist_ok=True)
    lib = gdstk.read_gds(design)
    (top,) = lib.top_level()
    cells = {c.name: c for c in lib.cells}
    rows = cells["ROWS"]
    layout = pathlib.Path(design).stem
    rng = random.Random(42)

    polys = top.get_polygons(apply_repetitions=True, include_paths=True, depth=None)
    labels = top.get_labels(apply_repetitions=True, depth=None)
    (bx0, by0), (bx1, by1) = top.bounding_box()

    def shapes_touching(layer, dt, region_um):
        r = box(*(v * DBU for v in region_um))
        return sum(1 for p in polys if p.layer == layer and p.datatype == dt
                   and shapely.Polygon([(x * DBU, y * DBU) for x, y in p.points]).intersects(r))

    def std_cell_at(layer, dt, x_um, y_um, ref):
        """Name of the standard cell whose (layer, dt) shape covers the point, inside one ROWS copy."""
        pt = shapely.Point(x_um * DBU, y_um * DBU)
        found = set()
        for sub in rows.references:
            probe = gdstk.Cell("probe")
            probe.add(gdstk.Reference(sub.cell, sub.origin, sub.rotation, sub.magnification, sub.x_reflection))
            holder = gdstk.Cell("holder")
            holder.add(gdstk.Reference(probe, ref.origin, ref.rotation, ref.magnification, ref.x_reflection))
            for p in holder.get_polygons(layer=layer, datatype=dt, depth=None):
                if shapely.Polygon([(x * DBU, y * DBU) for x, y in p.points]).buffer(0.5).contains(pt):
                    found.add(sub.cell.name)
        return found

    q, a = [], []
    def add(text, answer, kind):
        q.append({"id": len(q) + 1, "question": text})
        a.append({"id": len(a) + 1, "answer": answer, "kind": kind})

    add("How many cells are in the layout library?", len(lib.cells), "int")
    add("What is the name of the top cell?", top.name, "str")
    add("How many shapes and labels does the fully flattened design contain in total?",
        len(polys) + len(labels), "int")
    add("What are the width and height of the whole design's bounding box, in micrometers?",
        [round(bx1 - bx0, 3), round(by1 - by0, 3)], "pair")
    inv_in_rows = sum(1 for r in rows.references if r.cell.name == "sky130_fd_sc_hd__inv_1")
    rows_in_top = sum(r.repetition.size if r.repetition.size else 1 for r in top.references)
    add("How many copies of the cell sky130_fd_sc_hd__inv_1 are placed in the whole design, "
        "counting every placement through the hierarchy?", inv_in_rows * rows_in_top, "int")
    inv = cells["sky130_fd_sc_hd__inv_1"]
    add("How many polygons (not counting wires or labels) are drawn directly in the cell "
        "sky130_fd_sc_hd__inv_1?", len(inv.polygons), "int")
    add("Which cells place the cell sky130_fd_sc_hd__inv_1? List their names.",
        sorted({c.name for c in lib.cells if any(r.cell is inv for r in c.references)}), "set")
    add("How many labels in the whole flattened design have exactly the text VPWR?",
        sum(1 for l in labels if l.text == "VPWR"), "int")

    # Region counts on metal 1 (68/20) in the unrotated copy and in the 180-degree copy.
    for _ in range(2):
        x, y = rng.uniform(5, 50), rng.uniform(5, 120)
        region = [round(x, 2), round(y, 2), round(x + 4, 2), round(y + 4, 2)]
        add(f"How many metal-1 shapes (layer 68/20) touch the rectangle from ({region[0]}, {region[1]}) "
            f"to ({region[2]}, {region[3]}) micrometers?", shapes_touching(68, 20, region), "int")
    rotated = top.references[1]
    ox, oy = rotated.origin
    x, y = rng.uniform(10, 50), rng.uniform(10, 120)
    region = [round(ox - x - 4, 2), round(oy - y - 4, 2), round(ox - x, 2), round(oy - y, 2)]
    add(f"How many metal-1 shapes (layer 68/20) touch the rectangle from ({region[0]}, {region[1]}) "
        f"to ({region[2]}, {region[3]}) micrometers?", shapes_touching(68, 20, region), "int")

    # Which standard cell sits at a point, on n-well-free diffusion (65/20), in the plain copy.
    plain = top.references[0]
    for _ in range(50):
        px, py = round(rng.uniform(1, 59), 3), round(rng.uniform(1, 129), 3)
        names = std_cell_at(65, 20, px, py, plain)
        if len(names) == 1:
            add(f"Which standard cell has a diffusion shape (layer 65/20) covering the point "
                f"({px}, {py}) micrometers? Give the cell name.", names.pop(), "str")
            break

    add(f"Is there any polysilicon shape (layer 66/20) touching the rectangle from "
        f"({round(bx1 + 5, 2)}, 0) to ({round(bx1 + 10, 2)}, 10) micrometers? Answer with the number of shapes.",
        0, "int")

    header = {"layout_name": layout, "note": "Coordinates are in micrometers."}
    (out / "questions.json").write_text(json.dumps({**header, "questions": q}, indent=1))
    (out / "answers.json").write_text(json.dumps(a, indent=1))
    print(f"{len(q)} questions")


if __name__ == "__main__":
    main()
