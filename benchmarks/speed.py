"""Measures indexing time, memory and query latency on the large design.

Usage:
    python speed.py <design.gds> <construkt repo> [--queries N]
"""

import argparse
import json
import pathlib
import random
import subprocess
import sys
import tempfile

import gdstk


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("design")
    ap.add_argument("repo")
    ap.add_argument("--queries", type=int, default=5000)
    args = ap.parse_args()

    if args.design.endswith(".oas"):
        lib = gdstk.read_oas(args.design)
    else:
        lib = gdstk.read_gds(args.design)
    (top,) = lib.top_level()
    (x0, y0), (x1, y1) = top.bounding_box()
    x0, y0, x1, y1 = (int(round(v * 1000)) for v in (x0, y0, x1, y1))
    rng = random.Random(1)
    regions = []
    for _ in range(args.queries):
        x, y = rng.randint(x0, x1), rng.randint(y0, y1)
        s = rng.randint(0, 2000)  # windows up to 2 um, typical "what's here" probes
        regions.append([x, y, x + s, y + s])

    with tempfile.NamedTemporaryFile("w", suffix=".json", delete=False) as f:
        json.dump(regions, f)
    subprocess.run(["cargo", "build", "-q", "--release", "-p", "construkt-index",
                    "--example", "batch_query"], cwd=args.repo, check=True)
    exe = pathlib.Path(args.repo, "target/release/examples/batch_query")
    # Run the query program from a fresh Python process, so its peak memory
    # is measured alone (this process's children include cargo).
    probe = ("import resource, subprocess, sys; "
             "subprocess.run(sys.argv[1:], check=True); "
             "print(resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss, file=sys.stderr)")
    out = subprocess.run([sys.executable, "-c", probe, str(exe), args.design, top.name, f.name],
                         check=True, capture_output=True, text=True)
    peak_mb = int(out.stderr.strip().splitlines()[-1]) / 1024
    r = json.loads(out.stdout)
    hits = sum(len(x) for x in r["results"])
    print(json.dumps({
        "design": pathlib.Path(args.design).name,
        "file_mb": round(pathlib.Path(args.design).stat().st_size / 1e6, 1),
        "die_um": [round((x1 - x0) / 1000, 1), round((y1 - y0) / 1000, 1)],
        "shapes_indexed": r["shapes_indexed"],
        "read_ms": round(r["read_ms"], 1),
        "build_ms": round(r["build_ms"], 1),
        "peak_memory_mb": round(peak_mb),
        "queries": len(regions),
        "avg_hits_per_query": round(hits / len(regions), 1),
        "query_us_p50": round(r["query_us_p50"], 1),
        "query_us_p99": round(r["query_us_p99"], 1),
    }, indent=2))


if __name__ == "__main__":
    main()
