"""Checks CONSTRUKT's region queries against an independent oracle.

The oracle flattens the design with gdstk (a separate, widely used layout
library) and tests intersection with shapely (GEOS). For every random region,
the multiset of shapes CONSTRUKT returns must equal the oracle's. A shape is
identified by layer, datatype and bounding box in database units; a label by
layer, datatype, position and text.

Usage:
    python accuracy.py <design.gds|design.oas> <construkt repo> [--queries N] [--seed S]
"""

import argparse
import collections
import json
import pathlib
import random
import subprocess
import tempfile

import gdstk
import shapely
from shapely import STRtree, box

DBU = 1000  # database units per micrometer in these designs


def to_dbu(v):
    return int(round(v * DBU))


def oracle_shapes(path):
    if str(path).endswith(".oas"):
        lib = gdstk.read_oas(str(path))
    else:
        lib = gdstk.read_gds(str(path))
    (top,) = lib.top_level()
    polys, keys = [], []
    for p in top.get_polygons(apply_repetitions=True, include_paths=True, depth=None):
        pts = [(to_dbu(x), to_dbu(y)) for x, y in p.points]
        geom = shapely.Polygon(pts)
        if not geom.is_valid:
            geom = shapely.make_valid(geom)
        xs, ys = [q[0] for q in pts], [q[1] for q in pts]
        polys.append(geom)
        keys.append((p.layer, p.datatype, min(xs), min(ys), max(xs), max(ys), None))
    for lab in top.get_labels(apply_repetitions=True, depth=None):
        x, y = to_dbu(lab.origin[0]), to_dbu(lab.origin[1])
        polys.append(shapely.Point(x, y))
        keys.append((lab.layer, lab.texttype, x, y, x, y, lab.text))
    return top.name, polys, keys


def random_regions(keys, n, seed):
    rng = random.Random(seed)
    x0 = min(k[2] for k in keys); y0 = min(k[3] for k in keys)
    x1 = max(k[4] for k in keys); y1 = max(k[5] for k in keys)
    regions = []
    for i in range(n):
        x, y = rng.randint(x0, x1), rng.randint(y0, y1)
        kind = i % 10
        if kind < 3:        # point probes
            w = h = 0
        elif kind < 7:      # small windows, up to 1 um
            w, h = rng.randint(0, DBU), rng.randint(0, DBU)
        else:               # larger windows, up to 10 um
            w, h = rng.randint(0, 10 * DBU), rng.randint(0, 10 * DBU)
        regions.append([x, y, x + w, y + h])
    return regions


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("design")
    ap.add_argument("repo")
    ap.add_argument("--queries", type=int, default=2000)
    ap.add_argument("--seed", type=int, default=130)
    args = ap.parse_args()

    top, polys, keys = oracle_shapes(args.design)
    tree = STRtree(polys)
    regions = random_regions(keys, args.queries, args.seed)

    with tempfile.NamedTemporaryFile("w", suffix=".json", delete=False) as f:
        json.dump(regions, f)
    out = subprocess.run(
        ["cargo", "run", "-q", "--release", "-p", "construkt-index", "--example",
         "batch_query", "--", str(pathlib.Path(args.design).resolve()), top, f.name],
        cwd=args.repo, check=True, capture_output=True, text=True,
    )
    ours = json.loads(out.stdout)

    exact = tp = fp = fn = 0
    mismatches = []
    for region, got in zip(regions, ours["results"]):
        r = box(*region)
        hits = tree.query(r, predicate="intersects")
        want = collections.Counter(keys[i] for i in hits)
        have = collections.Counter(tuple(s) for s in got)
        common = sum((want & have).values())
        tp += common
        fp += sum(have.values()) - common
        fn += sum(want.values()) - common
        if want == have:
            exact += 1
        elif len(mismatches) < 5:
            mismatches.append({"region": region,
                               "extra": list((have - want).elements())[:3],
                               "missing": list((want - have).elements())[:3]})

    n = len(regions)
    report = {
        "design": pathlib.Path(args.design).name,
        "shapes_oracle": len(keys),
        "shapes_construkt": ours["shapes_indexed"],
        "queries": n,
        "exact_match_queries": exact,
        "exact_match_rate": exact / n,
        "shapes_returned": tp + fp,
        "precision": tp / (tp + fp) if tp + fp else 1.0,
        "recall": tp / (tp + fn) if tp + fn else 1.0,
        "build_ms": round(ours["build_ms"], 1),
        "query_us_p50": round(ours["query_us_p50"], 1),
        "query_us_p99": round(ours["query_us_p99"], 1),
        "mismatch_examples": mismatches,
    }
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
