//! Questions that mix likeness, location and wiring, on a tiny chip.

use construkt_core::{Layer, Point, Rect};
use construkt_embed::{cell_fingerprints, Fingerprint};
use construkt_gds::{
    ArrayRef, Boundary, Cell, Element, Library, Reference, Text, Transform, Units,
};
use construkt_graph::Connectivity;
use construkt_index::LayoutIndex;
use construkt_search::{search, Design, Like, Query, Results, SearchError, SearchLimits};
use construkt_xref::{Links, Stack};

fn rect(layer: u16, x0: i64, y0: i64, x1: i64, y1: i64) -> Element {
    Element::Boundary(Boundary {
        layer: Layer {
            layer,
            datatype: 20,
        },
        points: vec![
            Point::new(x0, y0),
            Point::new(x1, y0),
            Point::new(x1, y1),
            Point::new(x0, y1),
        ],
    })
}

fn label(text: &str, x: i64, y: i64) -> Element {
    Element::Text(Text {
        layer: Layer {
            layer: 68,
            datatype: 5,
        },
        position: Point::new(x, y),
        text: text.to_owned(),
        transform: Transform::IDENTITY,
    })
}

/// A cell 100 wide: input `A` on the left, output `Y` on the right, and
/// `gates` strips of polysilicon in between.
fn gate(name: &str, gates: i64) -> Cell {
    let mut cell = Cell::new(name);
    cell.elements = vec![
        rect(68, 0, 0, 10, 10),
        label("A", 5, 5),
        rect(68, 90, 0, 100, 10),
        label("Y", 95, 5),
    ];
    cell.elements
        .extend((0..gates).map(|i| rect(66, 20 + 10 * i, 0, 25 + 10 * i, 80)));
    cell
}

struct Chip {
    index: LayoutIndex,
    fingerprints: Vec<(String, Fingerprint)>,
    graph: Connectivity,
    stack: Stack,
    links: Links,
}

/// `in` feeds an inverter at x = 0, whose output `n1` feeds a second
/// inverter at x = 200 and a big one at x = 400. A buffer at x = 600 stands
/// alone.
fn chip() -> Chip {
    let place = |cell: &str, x| {
        Element::Ref(Reference {
            cell: cell.to_owned(),
            origin: Point::new(x, 0),
            transform: Transform::IDENTITY,
        })
    };
    let mut top = Cell::new("chip");
    top.elements = vec![
        place("inv_1", 0),
        place("inv_1", 200),
        place("inv_4", 400),
        place("buf_1", 600),
        label("in", 5, 5),
        // n1, passing below the second inverter's output.
        rect(68, 90, -30, 100, 10),
        rect(68, 90, -30, 410, -20),
        rect(68, 200, -30, 210, 10),
        rect(68, 400, -30, 410, 10),
    ];
    let mut buffer = gate("buf_1", 1);
    buffer.elements.push(rect(95, 0, 0, 100, 80));
    let mut library = Library::new("chip", Units::default());
    library.cells = vec![gate("inv_1", 1), gate("inv_4", 4), buffer, top];
    let index = LayoutIndex::build(&library, "chip").unwrap();
    let netlist = construkt_netlist::parse_verilog(
        "module chip(input in); wire n1, o2, o3, i4, o4;
        inv_1 u_first (.A(in), .Y(n1)); inv_1 u_second (.A(n1), .Y(o2));
        inv_4 u_big (.A(n1), .Y(o3)); buf_1 u_spare (.A(i4), .Y(o4)); endmodule",
    )
    .unwrap();
    let graph = Connectivity::build(&netlist, None).unwrap();
    let stack = Stack::built_in("sky130").unwrap();
    Chip {
        links: Links::build(&index, &graph, &stack),
        fingerprints: cell_fingerprints(&library),
        index,
        graph,
        stack,
    }
}

impl Chip {
    fn design(&self) -> Design<'_> {
        Design {
            index: &self.index,
            fingerprints: &self.fingerprints,
            stack: Some(&self.stack),
            graph: Some(&self.graph),
            links: Some(&self.links),
        }
    }

    fn ask(&self, query: &Query) -> Results<'_> {
        search(&self.design(), query, SearchLimits::results(10)).unwrap()
    }

    fn names(&self, results: &Results<'_>) -> Vec<String> {
        let path = |id| self.graph.instance(id).path.to_string();
        let found = results.found.iter();
        found
            .map(|f| f.instance.map_or_else(|| "?".to_owned(), path))
            .collect()
    }
}

fn region(x0: i64, x1: i64) -> Rect {
    Rect::new(Point::new(x0, 0), Point::new(x1, 50))
}

fn on_net(net: &str) -> Query {
    Query {
        net: Some(net.into()),
        ..Query::default()
    }
}

fn like(like: Like) -> Query {
    Query {
        like: Some(like),
        ..Query::default()
    }
}

fn wired_like(path: &str) -> Like {
    Like::Instance {
        path: path.into(),
        max_fanout: 50,
    }
}

#[test]
fn each_condition_works_alone() {
    let chip = chip();
    let by_net = chip.ask(&on_net("n1"));
    let mut names = chip.names(&by_net);
    names.sort();
    assert_eq!(names, ["u_big", "u_first", "u_second"]);
    assert!(by_net.complete);
    assert!(by_net.found.iter().all(|f| f.likeness.is_none()));
    let first = by_net.found.iter().find(|f| f.placed.bbox.min().x == 0);
    assert_eq!(first.unwrap().pins_on_net, ["Y"]);

    let by_region = chip.ask(&Query {
        region: Some(region(150, 450)),
        ..Query::default()
    });
    assert_eq!(chip.names(&by_region), ["u_second", "u_big"]);

    let by_likeness = chip.ask(&like(Like::Cell("inv_1".into())));
    assert_eq!(by_likeness.total, 4);
    assert_eq!(chip.names(&by_likeness)[..2], ["u_first", "u_second"]);
}

#[test]
fn exact_conditions_filter_and_likeness_ranks() {
    let chip = chip();
    let results = chip.ask(&Query {
        like: Some(Like::Cell("inv_4".into())),
        region: Some(region(150, 700)),
        net: Some("n1".into()),
    });
    // u_first is on the net but outside the region, and u_spare the reverse.
    assert_eq!(chip.names(&results), ["u_big", "u_second"]);
    let found = results.found.iter();
    let scores: Vec<f32> = found.map(|f| f.likeness.as_ref().unwrap().score).collect();
    assert!(scores[0] > 0.999 && scores[1] < scores[0], "{scores:?}");
}

#[test]
fn finds_cells_wired_like_an_instance_and_by_name() {
    let chip = chip();
    let results = chip.ask(&Query {
        like: Some(wired_like("u_second")),
        ..on_net("n1")
    });
    let mut names = chip.names(&results);
    names.sort();
    assert_eq!(names, ["u_big", "u_first"], "u_second itself is left out");

    let results = chip.ask(&like(Like::Name("spare".into())));
    assert_eq!(chip.names(&results), ["u_spare"]);
}

#[test]
fn limits_the_list_but_counts_everything() {
    let chip = chip();
    let query = Query {
        region: Some(region(0, 1000)),
        ..Query::default()
    };
    let ask = |limits| search(&chip.design(), &query, limits).unwrap();
    let results = ask(SearchLimits::results(1));
    assert_eq!((results.found.len(), results.total), (1, 4));
    assert!(results.complete);
    let stopped = ask(SearchLimits {
        max_found: 10,
        max_scanned: 3,
    });
    assert_eq!((stopped.total, stopped.complete), (3, false));
}

#[test]
fn a_layout_alone_is_enough_for_layout_questions() {
    let chip = chip();
    let alone = Design {
        graph: None,
        links: None,
        ..chip.design()
    };
    let query = Query {
        like: Some(Like::Cell("inv_1".into())),
        ..on_net("in")
    };
    let results = search(&alone, &query, SearchLimits::results(10)).unwrap();
    assert_eq!(results.total, 1);
    assert_eq!(results.found[0].instance, None);
}

#[test]
fn explains_questions_it_cannot_answer() {
    let chip = chip();
    let design = chip.design();
    let fail = |design: &Design<'_>, query: &Query| {
        search(design, query, SearchLimits::results(10)).unwrap_err()
    };
    assert_eq!(fail(&design, &Query::default()), SearchError::Empty);
    assert_eq!(
        fail(&design, &like(Like::Cell("nope".into()))),
        SearchError::UnknownCell("nope".into())
    );
    assert_eq!(
        fail(&design, &like(wired_like("nope"))),
        SearchError::UnknownInstance("nope".into())
    );
    assert_eq!(
        fail(&design, &on_net("nope")),
        SearchError::UnknownNet("nope".into())
    );
    let bare = Design {
        stack: None,
        links: None,
        ..design
    };
    for query in [on_net("n1"), like(wired_like("u_big"))] {
        assert!(matches!(fail(&bare, &query), SearchError::Missing(_)));
    }
}

#[test]
fn keeps_the_best_of_many() {
    // 90,000 plain gates and, far down the list, one that fits better.
    let array = |cell: &str, rows, y| {
        Element::Array(ArrayRef {
            cell: cell.into(),
            origin: Point::new(0, y),
            transform: Transform::IDENTITY,
            columns: 300,
            rows,
            column_end: Point::new(300 * 200, 0),
            row_end: Point::new(0, i64::from(rows) * 200),
        })
    };
    let mut top = Cell::new("chip");
    top.elements = vec![array("inv_1", 150, 0)];
    top.elements.push(Element::Ref(Reference {
        cell: "inv_4".into(),
        origin: Point::new(0, 50_000),
        transform: Transform::IDENTITY,
    }));
    top.elements.push(array("inv_1", 150, 100_000));
    let mut library = Library::new("chip", Units::default());
    library.cells = vec![gate("inv_1", 1), gate("inv_4", 4), top];
    let index = LayoutIndex::build(&library, "chip").unwrap();
    let design = Design {
        index: &index,
        fingerprints: &cell_fingerprints(&library),
        stack: None,
        graph: None,
        links: None,
    };
    let query = like(Like::Cell("inv_4".into()));
    let results = search(&design, &query, SearchLimits::results(3)).unwrap();
    assert_eq!((results.total, results.complete), (90_001, true));
    let at: Vec<(i64, i64)> = results
        .found
        .iter()
        .map(|f| (f.placed.bbox.min().x, f.placed.bbox.min().y))
        .collect();
    assert_eq!(
        at,
        [(0, 50_000), (0, 0), (0, 200)],
        "best, then design order"
    );
}
