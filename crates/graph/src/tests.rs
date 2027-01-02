use vectorcraft_doc::graph::parse_csv;

use super::{CharStyle, ColumnDesign, ColumnType, GraphKind, GraphSpec, NodeKind, Paint};

#[test]
fn fmt_value_does_not_saturate_beyond_i64() {
    assert_eq!(super::fmt_value(1e19), "10000000000000000000");
    assert_eq!(super::fmt_value(2e19), "20000000000000000000");
    assert_eq!(super::fmt_value(-2e19), "-20000000000000000000");
    assert_eq!(super::fmt_value(42.0), "42");
    assert_eq!(super::fmt_value(-0.0), "0");
    assert_eq!(super::fmt_value(2.5), "2.5");
}

#[test]
fn fmt_value_tiny_negative_is_zero() {
    assert_eq!(super::fmt_value(-0.004), "0");
    assert_eq!(super::fmt_value(-0.0049), "0");
    assert_eq!(super::fmt_value(-0.006), "-0.01");
}

/// The searches for graph designs look once at each of the opacity masks that objects share at 40 levels.
#[test]
fn graph_designs_are_found_below_deeply_shared_masks() {
    use std::collections::BTreeSet;
    use std::sync::Arc;

    use vectorcraft_doc::{Document, GraphDesign, Node, OpacityMask};

    let mut d = Document::new(100.0, 100.0);
    let swatch = Arc::new(Node::group(d.alloc_id(), vec![]));
    d.graph_designs = ["Used", "Unused"].map(|name| GraphDesign { name: name.into(), art: swatch.clone() }).into();
    let mut graph = Node::group(d.alloc_id(), vec![]);
    // A column graph draws no markers, so it does not use the design of one.
    let spec = GraphSpec { kind: GraphKind::Line, series_markers: vec![Some("Used".into())], ..GraphSpec::default() };
    graph.extras_mut().graph = Some(Box::new(spec));
    let art = (0..40).fold(graph, |art, _| {
        let mask = OpacityMask::new(art, true);
        let masked = [(); 2].map(|()| Arc::new(Node::group(d.alloc_id(), vec![]).with_mask(Some(Box::new(mask.clone())))));
        Node::group(d.alloc_id(), masked.into())
    });

    assert_eq!(["Used", "Unused"].map(|name| super::names_in(&art, name)), [true, false]);
    assert_eq!(["Used", "Unused"].map(|name| super::holds(&art, &BTreeSet::from([name.to_owned()]))), [true, false]);
    d.layers.push(Arc::new(art));
    assert_eq!(super::unused_designs(&d), ["Unused"]);
}

/// A series' kept opacity goes on its generated marks only: a column design made of one path keeps its own opacity.
#[test]
fn a_column_design_keeps_its_own_opacity_under_a_series_opacity() {
    let mut d = vectorcraft_doc::Document::new(800.0, 800.0);
    let mut look = vectorcraft_doc::Appearance::basic(Paint::solid(vectorcraft_color::Color::BLACK), Paint::None, 0.0);
    look.fill_mut().unwrap().opacity = 0.5;
    let rect = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
    let art = vectorcraft_doc::Node::path(d.alloc_id(), rect, look);
    d.graph_designs.push(vectorcraft_doc::GraphDesign { name: "Square".into(), art: std::sync::Arc::new(art) });
    let options = ColumnDesign { design: "Square".into(), column_type: ColumnType::Vertical, ..ColumnDesign::default() };
    let paints = vec![vectorcraft_doc::SeriesPaint { fill_opacity: Some(0.2), ..Default::default() }];
    let g = GraphSpec {
        rows: vec![vec![35.0]],
        axis_min: Some(0.0),
        axis_max: Some(50.0),
        series_columns: vec![Some(options)],
        series_paints: paints,
        ..GraphSpec::default()
    };
    let out = super::generate(&mut d, &g);
    let group = out.iter().find(|n| n.extras().series_index == Some(0)).unwrap();
    let mut fills = vec![];
    group.walk(&mut |n| {
        if matches!(n.kind, NodeKind::Path { .. }) {
            fills.push(n.appearance.fill().unwrap().opacity);
        }
    });
    assert!(!fills.is_empty() && fills.iter().all(|o| *o == 0.5), "{fills:?}");
}

/// A kept opacity read from a file outside 0..1 is held to that range, and one that is not a number is left out.
#[test]
fn a_kept_series_opacity_from_a_file_is_held_to_its_range() {
    let mut d = vectorcraft_doc::Document::new(800.0, 800.0);
    let paints = vec![vectorcraft_doc::SeriesPaint { fill_opacity: Some(-1.0), stroke_opacity: Some(f32::NAN), ..Default::default() }];
    let paints = [paints, vec![vectorcraft_doc::SeriesPaint { fill_opacity: Some(40.0), ..Default::default() }]].concat();
    let g = GraphSpec { rows: vec![vec![35.0, 20.0]], axis_min: Some(0.0), axis_max: Some(50.0), series_paints: paints, ..GraphSpec::default() };
    let out = super::generate(&mut d, &g);
    for (index, want) in [(0, 0.0), (1, 1.0)] {
        let group = out.iter().find(|n| n.extras().series_index == Some(index)).unwrap();
        let marks: Vec<_> = group.children().unwrap().iter().filter(|n| matches!(n.kind, NodeKind::Path { .. })).collect();
        assert!(!marks.is_empty());
        for m in marks {
            assert_eq!(m.appearance.fill().unwrap().opacity, want);
            assert!(m.appearance.stroke().is_none_or(|st| st.opacity == 1.0));
        }
    }
}

/// Generated axes and series marks use the same fold angle rounding and range as packaging lines.
#[test]
fn redraw_writes_the_normalized_fold_angle_on_axes_and_series_marks() {
    let mut d = vectorcraft_doc::Document::new(800.0, 800.0);
    let g = GraphSpec {
        rows: vec![vec![35.0, 20.0]],
        label_styles: vectorcraft_doc::LabelStyles { axis_fold_angle: Some(-0.000_000_1), ..Default::default() },
        series_paints: vec![
            vectorcraft_doc::SeriesPaint { fold_angle: Some(-0.000_000_1), ..Default::default() },
            vectorcraft_doc::SeriesPaint { fold_angle: Some(181.0), ..Default::default() },
        ],
        ..GraphSpec::default()
    };
    let out = super::generate(&mut d, &g);
    let axes = out.iter().find(|n| n.name.as_deref() == Some("Axes")).unwrap();
    let series = |index| out.iter().find(|n| n.extras().series_index == Some(index)).unwrap();
    for (group, expected) in [(axes, Some("0")), (series(0), Some("0")), (series(1), None)] {
        let mut paths = 0;
        for n in group.children().unwrap().iter().filter(|n| matches!(n.kind, NodeKind::Path { .. })) {
            paths += 1;
            let angle = n.extras().attrs.as_deref().and_then(|a| a.data.iter().find(|(key, _)| key == super::fold_angle::KEY));
            assert_eq!(angle.map(|(_, value)| value.as_str()), expected);
        }
        assert!(paths > 0);
    }
}

#[test]
fn csv_parsing() {
    let (s, c, r) = parse_csv("\t2024\t2025\nQ1\t1\t2\nQ2\t3\t4\n");
    assert_eq!(s, vec!["2024", "2025"]);
    assert_eq!(c, vec!["Q1", "Q2"]);
    assert_eq!(r, vec![vec![Some(1.0), Some(2.0)], vec![Some(3.0), Some(4.0)]]);
    let (s, c, r) = parse_csv("1,2\n3,4");
    assert!(s.is_empty() && c.is_empty());
    assert_eq!(r.len(), 2);
    assert_eq!(super::nice_axis(0.0, 7.0, 0), (0.0, 8.0, 2.0));
}

#[test]
fn numeric_csv_cells_round_trip_without_rounding_or_saturation() {
    let mut g = GraphSpec::default();
    g.set_cells(vec![vec![Some(1.2345), Some(-1.2345)], vec![Some(1e-6), Some(-1e-6)], vec![Some(1e20), Some(-1e20)], vec![Some(0.0), None]]);
    let csv = g.to_csv();
    let (_, _, cells) = parse_csv(&csv);
    assert_eq!(cells, g.cells(), "{csv}");
}

#[test]
fn empty_cells_are_blank_and_quoted_numbers_are_labels() {
    // Quoted years label the rows; empty and non-numeric cells are blank values, not zeros.
    let (s, c, r) = parse_csv(",a,b\n\"2023\",1,\n\"2024\",,x\n\"2025\",3,4");
    assert_eq!(s, vec!["a", "b"]);
    assert_eq!(c, vec!["2023", "2024", "2025"]);
    assert_eq!(r, vec![vec![Some(1.0), None], vec![None, None], vec![Some(3.0), Some(4.0)]]);
    // Back to CSV: blanks stay empty and numeric labels keep their quotes, so it reads back the same.
    let mut g = GraphSpec { series: s, categories: c, ..GraphSpec::default() };
    g.set_cells(r);
    assert_eq!(g.blanks, vec![[0, 1], [1, 0], [1, 1]]);
    let csv = g.to_csv();
    assert!(csv.contains("\"2024\",,"), "{csv}");
    let (s2, c2, r2) = parse_csv(&csv);
    assert_eq!((s2, c2, r2), (g.series.clone(), g.categories.clone(), g.cells()));
}

#[test]
fn a_row_with_an_empty_label_keeps_its_values_in_place() {
    // The label column is the first column of every row once any row has a label.
    let (_, c, r) = parse_csv(",a,b\nQ1,1,2\n,3,4");
    assert_eq!(c, vec!["Q1", ""]);
    assert_eq!(r, vec![vec![Some(1.0), Some(2.0)], vec![Some(3.0), Some(4.0)]]);
    // And a data window round trip keeps it (the empty label is written as "").
    let mut g = GraphSpec { series: vec!["a".into(), "b".into()], categories: c, ..GraphSpec::default() };
    g.set_cells(r);
    assert_eq!(parse_csv(&g.to_csv()).2, g.cells());
    // Without series or labels, a first row starting with a blank is still data after a round trip.
    let mut g = GraphSpec::default();
    g.set_cells(vec![vec![None, Some(2.0)], vec![Some(3.0), Some(4.0)]]);
    let (s, c, r) = parse_csv(&g.to_csv());
    assert!(s.is_empty() && c.is_empty());
    assert_eq!(r, g.cells());
    // A label with spaces around a number stays a label, spaces and all.
    let mut g = GraphSpec { categories: vec!["2024 ".into()], ..GraphSpec::default() };
    g.set_cells(vec![vec![Some(1.0)]]);
    assert_eq!(parse_csv(&g.to_csv()).1, vec!["2024 "]);
}

#[test]
fn a_long_category_axis_is_ticked_all_the_way_within_the_cap() {
    let rows: Vec<Vec<f64>> = (0..5000).map(|i| vec![i as f64]).collect();
    let g = GraphSpec { rows, category_tick_length: vectorcraft_doc::TickLength::Short, category_tick_marks: 20, ..GraphSpec::default() };
    let mut d = vectorcraft_doc::Document::new(800.0, 800.0);
    let art = super::generate(&mut d, &g);
    let axes = art.iter().find(|n| n.name.as_deref() == Some("Axes")).unwrap();
    let ticks: Vec<f64> = axes
        .children()
        .unwrap()
        .iter()
        .filter_map(|c| c.geometric_bounds())
        .filter(|b| b.width() < 1e-9 && (b.height() - 4.0).abs() < 1e-9)
        .map(|b| b.x0)
        .collect();
    assert!(ticks.len() <= 10_000 && ticks.len() >= 5000, "{}", ticks.len());
    assert!(ticks.iter().copied().fold(f64::MIN, f64::max) > 199.0, "the last category is ticked");
}

/// The art of the opacity masks in a design counts among the objects its copies add: a marker design, a column design's
/// legend swatch and its totals are each past the budget by their mask's art alone, and the graph draws its default marks.
/// The groups the copies are drawn in count as well.
#[test]
fn a_designs_opacity_mask_art_counts_towards_the_objects_its_copies_add() {
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Document, GraphDesign, Node, OpacityMask, TextObject};
    // How many copies graph `g` draws of the design "Masked", a square with the total "%31" on it when `total`. The
    // total, or else the square, has an opacity mask that holds `objects` objects.
    let copies = |g: GraphSpec, objects: usize, total: bool| {
        let mut d = Document::new(800.0, 800.0);
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        let part = Arc::new(Node::path(d.alloc_id(), square.clone(), Appearance::default()));
        let mask = Node::group(d.alloc_id(), vec![part; objects - 1]);
        assert_eq!(mask.count(), objects);
        let mut art = Node::path(d.alloc_id(), square, Appearance::default());
        if total {
            let text = TextObject::point(craft_geom::Point::new(0.0, 5.0), "%31", CharStyle::default());
            let mut text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
            text.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
            art = Node::group(d.alloc_id(), vec![Arc::new(art), Arc::new(text)]);
        } else {
            art.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
        }
        d.graph_designs.push(GraphDesign { name: "Masked".into(), art: Arc::new(art) });
        let mut drawn = 0;
        for n in super::generate(&mut d, &g) {
            n.walk(&mut |n| drawn += usize::from(n.extras().graph_design_art));
        }
        drawn
    };
    // One marker for each value: 150 copies of 1,502 objects, the group of the single path included, are past 200,000.
    let line = |values: usize| GraphSpec {
        kind: GraphKind::Line,
        rows: vec![vec![1.0]; values],
        series_markers: vec![Some("Masked".into())],
        ..GraphSpec::default()
    };
    assert_eq!(copies(line(3), 1_500, false), 3, "markers within the budget");
    assert_eq!(copies(line(150), 1_500, false), 0, "markers past it");
    // 100 copies of 1,991 objects are within the budget; the legend's swatch, when the graph draws one, is a copy more
    // and takes them past it.
    let named = |label: &str, legend: bool| GraphSpec { series: vec![label.into()], legend, ..line(100) };
    assert_eq!(copies(line(100), 1_989, false), 100, "no labels, so no legend");
    assert_eq!(copies(named("A", false), 1_989, false), 100, "the legend is off");
    assert_eq!(copies(named("", true), 1_989, false), 100, "a blank label has no swatch");
    assert_eq!(copies(named("A", true), 1_989, false), 0, "a swatch past the budget");
    assert_eq!(copies(named("A", true), 1_978, false), 101, "a swatch within it");
    // The group each copy of a single path gets counts too: 101 copies of 1,981 objects are 200,081, and would be
    // 199,980 without it.
    assert_eq!(copies(line(101), 1_979, false), 0, "markers past the budget with their groups");
    assert_eq!(copies(line(100), 1_998, false), 100, "markers of exactly 200,000 objects");
    let column = |value: f64, series: Vec<String>| GraphSpec {
        rows: vec![vec![value]],
        axis_min: Some(0.0),
        axis_max: Some(50.0),
        series,
        series_columns: vec![Some(ColumnDesign { design: "Masked".into(), ..ColumnDesign::default() })],
        ..GraphSpec::default()
    };
    // A column of 0 draws no copy of its design, the legend swatch does.
    let swatch = || column(0.0, vec!["A".into()]);
    assert_eq!(copies(swatch(), 100, false), 1, "a legend swatch within the budget");
    assert_eq!(copies(swatch(), 200_000, false), 0, "a legend swatch past it");
    assert_eq!(copies(column(35.0, vec![]), 100, true), 1, "a total within the budget");
    assert_eq!(copies(column(35.0, vec![]), 200_000, true), 0, "a total past it");
    // A swatch of a single path and a column are each a group too: the square and its mask alone are 200,000 objects.
    for (graph, what) in [(swatch(), "a legend swatch"), (column(35.0, vec![]), "a column")] {
        assert_eq!(copies(graph.clone(), 199_998, false), 1, "{what} of exactly 200,000 objects with its group");
        assert_eq!(copies(graph, 199_999, false), 0, "{what} past the budget with its group");
    }
}

#[test]
fn totals_take_their_places_from_the_two_digits_after_the_percent_sign() {
    for (v, before, after, want) in [
        (122.0, 3, 0, "122"),
        (122.0, 0, 0, "122"),
        (5.0, 3, 1, "005.0"),
        (1234.0, 2, 0, "1234"),
        (2.5, 0, 0, "3"),
        (-2.5, 0, 0, "-3"),
        (0.25, 0, 0, "0"),
        (0.25, 0, 2, "0.25"),
        (1.005, 0, 2, "1.01"),
        (0.1 + 0.2, 0, 2, "0.30"),
        (9.995, 0, 2, "10.00"),
        (99.96, 0, 1, "100.0"),
        (-0.004, 0, 2, "0.00"),
        (-7.25, 2, 1, "-07.3"),
        (7.0, 0, 9, "7.000000000"),
        (1e21, 0, 0, "1000000000000000000000"),
    ] {
        assert_eq!(super::total_text(v, before, after), want, "{v} %{before}{after}");
    }
    // Each `%` and two digits, left to right; any other `%` stays.
    let style = CharStyle::default;
    let mut t = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "%31 and %%12, %1x, 50%", style());
    assert!(super::fill_totals(&mut t, 7.25));
    assert_eq!(t.plain_text(), "007.3 and %7.25, %1x, 50%");
    // A total split between two runs takes the style of its `%`.
    let (small, big) = (CharStyle { size: 10.0, ..style() }, CharStyle { size: 20.0, ..style() });
    t.runs = vec![vectorcraft_doc::TextRun::new("a %3", small), vectorcraft_doc::TextRun::new("1 b", big)];
    assert!(super::fill_totals(&mut t, 7.25));
    assert_eq!(t.runs.iter().map(|r| (r.text.as_str(), r.style.size)).collect::<Vec<_>>(), [("a 007.3", 10.0), (" b", 20.0)]);
    // Type without a total is left as it is.
    let mut t = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "Votes: 50%", style());
    assert!(!super::fill_totals(&mut t, 7.25));
    assert_eq!(t.plain_text(), "Votes: 50%");
}

#[test]
fn csv_leading_byte_order_mark_is_ignored() {
    assert_eq!(parse_csv("\u{feff}1,2\n3,4"), parse_csv("1,2\n3,4"));
}

#[test]
fn csv_round_trip_keeps_blank_row_in_single_column_graph() {
    let mut g = GraphSpec::default();
    g.set_cells(vec![vec![Some(1.0)], vec![None], vec![Some(3.0)]]);
    let (_, c, r) = parse_csv(&g.to_csv());
    assert!(c.is_empty());
    assert_eq!(r, g.cells());
}
