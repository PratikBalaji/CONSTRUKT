# Regenerates crates/construkt-gds/tests/fixtures/gdstk_inverter.gds.
# Usage: pip install gdstk && python scripts/gen_gdstk_fixture.py <output.gds>
import sys, gdstk
lib = gdstk.Library("gdstk_fixture", unit=1e-6, precision=1e-9)
inv = lib.new_cell("INV")
inv.add(gdstk.rectangle((0, 0), (0.46, 2.72), layer=66, datatype=20))
inv.add(gdstk.FlexPath([(0.085, 0), (0.085, 2.72)], 0.17, layer=68, datatype=20, simple_path=True))
inv.add(gdstk.Label("Y", (0.085, 1.36), layer=68, texttype=5))
top = lib.new_cell("TOP")
top.add(gdstk.Reference(inv, (1.0, 0.5), rotation=3.141592653589793/2, x_reflection=True))
top.add(gdstk.Reference(inv, (0, 0), columns=4, rows=2, spacing=(0.46, 2.72)))
lib.write_gds(sys.argv[1])
