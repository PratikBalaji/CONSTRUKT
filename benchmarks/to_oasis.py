"""Converts a GDSII benchmark design to OASIS with two independent writers.

Writes, next to each other in <out dir>:
    <stem>_gdstk.oas          gdstk's writer (compressed)
    <stem>_klayout.oas        KLayout, compressed blocks, strict name tables
    <stem>_klayout_plain.oas  KLayout, no compression, names inline
    <stem>_klayout_flat.oas   KLayout, top cell flattened (only with --flat)

Usage:
    python to_oasis.py <design.gds> <out dir> [--flat]
"""

import argparse
import pathlib

import gdstk
import klayout.db as kdb


def klayout_write(layout, path, compressed):
    opts = kdb.SaveLayoutOptions()
    opts.format = "OASIS"
    opts.oasis_compression_level = 10 if compressed else 0
    opts.oasis_write_cblocks = compressed
    opts.oasis_strict_mode = compressed
    layout.write(str(path), opts)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("design")
    ap.add_argument("out")
    ap.add_argument("--flat", action="store_true")
    args = ap.parse_args()
    out = pathlib.Path(args.out)
    stem = pathlib.Path(args.design).stem

    gdstk.read_gds(args.design).write_oas(str(out / f"{stem}_gdstk.oas"))
    layout = kdb.Layout()
    layout.read(args.design)
    klayout_write(layout, out / f"{stem}_klayout.oas", compressed=True)
    klayout_write(layout, out / f"{stem}_klayout_plain.oas", compressed=False)
    if args.flat:
        layout.top_cell().flatten(True)
        klayout_write(layout, out / f"{stem}_klayout_flat.oas", compressed=True)


if __name__ == "__main__":
    main()
