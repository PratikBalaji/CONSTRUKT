import sys, gdstk
lib = gdstk.read_gds(sys.argv[1])
(top,) = lib.top_level()
w, h = (b - a for a, b in zip(*top.bounding_box()))
big = gdstk.Cell("CHIP")
big.add(gdstk.Reference(top, columns=10, rows=10, spacing=(w + 10, h + 10)))
lib.add(big)
lib.write_gds(sys.argv[2])
