"""Writes the OASIS test fixtures and their expected contents.

Two independent writers (gdstk and KLayout, with and without compression)
save the same small design,
which exercises most OASIS features: rectangles, polygons, trapezoids,
circles, paths with each end style, labels, rotated, mirrored and scaled
placements, placement arrays and repeated shapes. The expected shapes come
from gdstk *reading the file back*, flattened from the top cell, so the
answer key does not depend on CONSTRUKT.

    pip install gdstk klayout
    python make_fixtures.py

Each <name>.oas gets a <name>.json: one [layer, datatype, x0, y0, x1, y1,
text] entry per flattened shape or label, in database units (1 nm).
"""

import json
import math
import pathlib

import gdstk
import klayout.db as kdb

HERE = pathlib.Path(__file__).parent
CIRCLE_LAYER = 99  # compared with a 1 nm tolerance: circles are approximated


def design():
    lib = gdstk.Library(unit=1e-6, precision=1e-9)
    leaf = lib.new_cell("LEAF")
    leaf.add(gdstk.rectangle((0, 0), (1, 0.5), layer=1, datatype=0))
    leaf.add(gdstk.Polygon([(0, 1), (1, 1), (0.5, 1.8)], layer=2))  # triangle
    leaf.add(gdstk.Polygon([(2, 0), (3, 0), (2.8, 0.6), (2.2, 0.6)], layer=3))  # trapezoid
    leaf.add(gdstk.Polygon([(0, 2), (2, 2), (2, 2.4), (1, 2.4), (1, 3), (0, 3)], layer=4))  # L shape
    leaf.add(gdstk.Polygon([(4, 0), (5, 1), (4, 2), (3.5, 1.2)], layer=5))  # any angle
    leaf.add(gdstk.Label("A", (0.25, 0.25), layer=10, texttype=1))
    leaf.add(gdstk.Label("VDD", (0.5, 3.0), layer=10, texttype=2))

    wires = lib.new_cell("WIRES")
    for i, ends in enumerate(["flush", "extended", (0.05, 0.2)]):
        wires.add(gdstk.FlexPath([(0, i), (2, i), (2, i + 0.5)], 0.1, ends=ends, layer=20 + i, simple_path=True))
    wires.add(gdstk.ellipse((5, 5), 0.75, tolerance=1e-4, layer=CIRCLE_LAYER))
    for k in range(6):  # repeated shapes for the writers to compress
        wires.add(gdstk.rectangle((10 + 0.5 * k, 0), (10.2 + 0.5 * k, 0.2), layer=30))
        wires.add(gdstk.rectangle((10 + 0.7 * k * k, 2), (10.2 + 0.7 * k * k, 2.2), layer=31))

    top = lib.new_cell("TOP")
    top.add(gdstk.Reference(leaf, (0, 0)))
    top.add(gdstk.Reference(leaf, (20, 0), rotation=math.pi / 2))
    top.add(gdstk.Reference(leaf, (40, 0), rotation=math.pi, x_reflection=True))
    top.add(gdstk.Reference(leaf, (60, 0), magnification=2))
    top.add(gdstk.Reference(leaf, (0, 20), columns=4, rows=3, spacing=(6, 5)))
    top.add(gdstk.Reference(wires, (0, 50)))
    top.add(gdstk.Reference(wires, (30, 50), rotation=-math.pi / 2))
    return lib


def expected(path):
    lib = gdstk.read_oas(str(path))
    (top,) = lib.top_level()
    nm = lambda v: round(v * 1000)
    out = []
    for p in top.get_polygons(apply_repetitions=True, include_paths=True, depth=None):
        (x0, y0), (x1, y1) = p.bounding_box()
        out.append([p.layer, p.datatype, nm(x0), nm(y0), nm(x1), nm(y1), None])
    for lab in top.get_labels(apply_repetitions=True, depth=None):
        x, y = nm(lab.origin[0]), nm(lab.origin[1])
        out.append([lab.layer, lab.texttype, x, y, x, y, lab.text])
    return sorted(out, key=lambda e: [str(v) for v in e])


def main():
    lib = design()
    gds = HERE / "features.gds"
    lib.write_gds(str(gds))
    lib.write_oas(str(HERE / "features_gdstk.oas"), circle_tolerance=1e-3,
                  detect_rectangles=True, detect_trapezoids=True)
    layout = kdb.Layout()
    layout.read(str(gds))
    options = kdb.SaveLayoutOptions()
    options.format = "OASIS"
    options.oasis_compression_level = 10
    options.oasis_write_cblocks = True
    options.oasis_strict_mode = True
    layout.write(str(HERE / "features_klayout.oas"), options)
    # The same without compression, so damaged copies reach the records.
    options.oasis_compression_level = 0
    options.oasis_write_cblocks = False
    options.oasis_strict_mode = False
    layout.write(str(HERE / "features_plain.oas"), options)
    gds.unlink()
    for name in ["features_gdstk", "features_klayout", "features_plain"]:
        shapes = expected(HERE / f"{name}.oas")
        (HERE / f"{name}.json").write_text(json.dumps(shapes, separators=(",", ":")) + "\n")
        print(name, len(shapes), "shapes and labels")


if __name__ == "__main__":
    main()
