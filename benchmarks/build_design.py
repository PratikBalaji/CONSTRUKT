"""Builds the benchmark designs from the SkyWater SKY130 standard cell library.

Places every sky130_fd_sc_hd cell (437 layouts) in standard-cell rows, the way
a real place-and-route tool does: every other row is mirrored about the x-axis
so power rails line up. The rows block is then reused with a rotation and as an
array, so the benchmark also exercises reflection, rotation and arrays.

Usage:
    python build_design.py <path to skywater-pdk-libs-sky130_fd_sc_hd> <out_dir>

Writes:
    sky130_rows.gds   accuracy design (TOP: rows once, plus a 180-degree copy
                      and a 2x1 array of 90-degree copies)
    sky130_scale.gds  speed design (TOP: a 12x12 array of the rows block)
"""

import math
import pathlib
import sys

import gdstk

ROW_HEIGHT = 2.72  # um, sky130_fd_sc_hd site height
ROW_WIDTH = 60.0   # um, target row length before wrapping


def load_cells(lib_dir):
    cells = []
    for path in sorted(pathlib.Path(lib_dir, "cells").glob("*/*.gds")):
        lib = gdstk.read_gds(str(path))
        tops = lib.top_level()
        assert len(tops) == 1, path
        cells.append(tops[0])
    return cells


def build_rows(cells):
    rows = gdstk.Cell("ROWS")
    x, row = 0.0, 0
    for cell in cells:
        (x0, _), (x1, _) = cell.bounding_box()
        width = x1 - x0
        if x + width > ROW_WIDTH and x > 0:
            x, row = 0.0, row + 1
        if row % 2 == 0:
            origin, mirror = (x - x0, row * ROW_HEIGHT), False
        else:
            # Mirrored about x, so place the origin at the top of the row.
            origin, mirror = (x - x0, (row + 1) * ROW_HEIGHT), True
        rows.add(gdstk.Reference(cell, origin, x_reflection=mirror))
        x += width
    return rows, row + 1


def main():
    lib_dir, out_dir = sys.argv[1], pathlib.Path(sys.argv[2])
    out_dir.mkdir(parents=True, exist_ok=True)
    cells = load_cells(lib_dir)
    rows, nrows = build_rows(cells)
    height = nrows * ROW_HEIGHT

    acc = gdstk.Library("sky130_rows", unit=1e-6, precision=1e-9)
    acc.add(*cells, rows)
    top = gdstk.Cell("TOP")
    top.add(gdstk.Reference(rows, (0, 0)))
    top.add(gdstk.Reference(rows, (2 * ROW_WIDTH + 10, height), rotation=math.pi))
    top.add(gdstk.Reference(rows, (2 * ROW_WIDTH + 30 + height, 0), rotation=math.pi / 2,
                            columns=2, rows=1, spacing=(height + 10, 0)))
    acc.add(top)
    acc.write_gds(str(out_dir / "sky130_rows.gds"))

    scale = gdstk.Library("sky130_scale", unit=1e-6, precision=1e-9)
    scale.add(*cells, rows)
    stop = gdstk.Cell("TOP")
    stop.add(gdstk.Reference(rows, (0, 0), columns=12, rows=12,
                             spacing=(ROW_WIDTH + 10, height + 10)))
    scale.add(stop)
    scale.write_gds(str(out_dir / "sky130_scale.gds"))
    print(f"{len(cells)} cells, {nrows} rows, rows block {ROW_WIDTH} x {height:.2f} um")


if __name__ == "__main__":
    main()
