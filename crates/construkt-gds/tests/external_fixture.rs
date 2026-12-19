//! Reads a file written by an independent tool (gdstk) to guard against a
//! reader and writer that agree with each other but not with the world.

use construkt_core::{Layer, Point};
use construkt_gds::{read_file, Element, PathEnd};

const FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/gdstk_inverter.gds"
);

#[test]
fn reads_gdstk_output() {
    let library = read_file(FIXTURE).unwrap();
    assert_eq!(library.name, "gdstk_fixture");
    assert!((library.units.user_units_per_db_unit - 1e-3).abs() < 1e-15);
    assert!((library.units.meters_per_db_unit - 1e-9).abs() < 1e-24);

    let tops: Vec<&str> = library
        .top_cells()
        .iter()
        .map(|c| c.name.as_str())
        .collect();
    assert_eq!(tops, ["TOP"]);

    let inv = library.cell("INV").unwrap();
    let mut saw = (false, false, false);
    for element in &inv.elements {
        match element {
            Element::Boundary(b) => {
                saw.0 = true;
                assert_eq!(
                    b.layer,
                    Layer {
                        layer: 66,
                        datatype: 20
                    }
                );
                assert!(b.points.contains(&Point::new(460, 2720)));
                assert_eq!(b.points.len(), 4);
            }
            Element::Path(p) => {
                saw.1 = true;
                assert_eq!(p.width, 170);
                assert_eq!(p.end, PathEnd::Flush);
                assert_eq!(p.points, [Point::new(85, 0), Point::new(85, 2720)]);
            }
            Element::Text(t) => {
                saw.2 = true;
                assert_eq!(t.text, "Y");
                assert_eq!(t.position, Point::new(85, 1360));
            }
            other => panic!("unexpected element in INV: {other:?}"),
        }
    }
    assert_eq!(saw, (true, true, true));

    let top = library.cell("TOP").unwrap();
    let [Element::Ref(single), Element::Array(array)] = &top.elements[..] else {
        panic!("unexpected TOP contents: {:?}", top.elements);
    };
    assert_eq!(single.cell, "INV");
    assert_eq!(single.origin, Point::new(1000, 500));
    assert!(single.transform.reflect_x);
    assert!((single.transform.angle_degrees - 90.0).abs() < 1e-9);

    assert_eq!((array.columns, array.rows), (4, 2));
    assert_eq!(array.column_pitch(), Point::new(460, 0));
    assert_eq!(array.row_pitch(), Point::new(0, 2720));
}
