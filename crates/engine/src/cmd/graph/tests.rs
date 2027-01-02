use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{CharStyle, ColorMode, ColumnDesign, ColumnType, Fractions, GraphKind, GraphSpec, NodeKind, SeriesPaint};

use crate::{NodeId, Session};

include!("../../tests/support/cmd/graph/tests.rs");

/// A sheared graph in art outside the layers stays sheared when it is drawn again, square to the page before the shear or
/// rotated: its series' shapes keep their places.
#[test]
fn a_sheared_graph_outside_the_layers_keeps_its_shear_when_drawn_again() {
    for turn in [0, 30] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
        let id = graph(&mut s, "column");
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        if turn != 0 {
            s.execute("object.rotate", &json!({"angle": turn})).unwrap();
        }
        // Along the graph's own x axis, a shear changes neither its width nor its height along its axes.
        s.execute("object.shear", &json!({"angle": 20, "axis": turn})).unwrap();
        let mut d = (*s.doc().unwrap().doc).clone();
        let mut detached = d.node(id).unwrap().clone();
        let sheared = series_shapes(&detached);
        super::regenerate_detached(&mut d, &mut detached);
        assert_same_shapes(&sheared, &series_shapes(&detached), &format!("at {turn}°"));
    }
}

/// Laying out the type of a document again, as bringing it to the front does, fits the marks of its graphs to their design.
#[test]
fn marks_fit_a_design_whose_type_is_laid_out_again() {
    let (mut s, id) = graph_of_narrow_tags("column");
    let copies = |s: &Session| design_copies(s.doc().unwrap().doc.node(id).unwrap());
    let width = |s: &Session| s.doc().unwrap().doc.graph_designs[0].art.geometric_bounds().unwrap().width();
    let (was, narrow) = (copies(&s), width(&s));
    let index = s.active_index().unwrap();
    s.refresh_document_text_bounds(index, |_| true);
    assert!((width(&s) - 2.0 * narrow).abs() < 1e-6, "CONTROL: the design is twice as wide");
    assert_same_copies(&was, &copies(&s), "laid out again");
}

#[test]
fn tick_values_end_on_the_maximum_and_never_run_away() {
    // Counted, not accumulated: an offset range keeps its last tick.
    let t = super::tick_values(1e10, 1e10 + 1.0, 0.01);
    assert_eq!(t.len(), 101);
    assert!((t[100] - (1e10 + 1.0)).abs() < 1e-3);
    // A range too wide for f64, or a step too small to move, gives no ticks or a capped list.
    assert!(super::tick_values(-1.7e308, 1.7e308, f64::INFINITY).is_empty());
    assert!(super::tick_values(1e20, 1e20 + 16384.0, 163.84).len() <= 1001);
    assert!(super::tick_values(0.0, 1.0, 0.0).is_empty());
    // An override whose span overflows falls back to the calculated axis instead of hanging.
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    graph(&mut s, "column");
    s.execute("graph.setType", &json!({"axisMin": -1.7e308, "axisMax": 1.7e308})).unwrap();
}

#[test]
fn painting_a_series_is_one_undoable_edit() {
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    let id = graph(&mut s, "column");
    let series_id = group(s.doc().unwrap().doc.node(id).unwrap(), "2024").id;
    s.execute("paint.setFill", &json!({"ids": [series_id.0], "color": "#e8573f"})).unwrap();
    assert_eq!(
        s.doc().unwrap().doc.node(id).unwrap().extras().graph.as_ref().unwrap().series_paints[0]
            .fill
            .as_ref()
            .and_then(Paint::color)
            .unwrap()
            .to_hex(),
        "#e8573f"
    );
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(id).unwrap().extras().graph.as_ref().unwrap().series_paints.is_empty());
    assert_eq!(
        group(s.doc().unwrap().doc.node(id).unwrap(), "2024").children().unwrap()[0].appearance.fill_paint().color(),
        Some(super::default_series_color(0, ColorMode::Rgb))
    );
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(
        s.doc().unwrap().doc.node(id).unwrap().extras().graph.as_ref().unwrap().series_paints[0]
            .fill
            .as_ref()
            .and_then(Paint::color)
            .unwrap()
            .to_hex(),
        "#e8573f"
    );
}

/// The paint commands leave the art of a graph design in a series out, a copy of the design given by id with an item
/// included.
#[test]
fn paint_targets_leave_a_graph_designs_copy_out() {
    let (s, _, copy, art, mark) = design_art();
    let d = &s.doc().unwrap().doc;
    assert_eq!(super::paint_targets(d, &[copy, art, mark]), [mark]);
}

/// A new rectangle beside the graph with a solid fill and a solid stroke of `weight` points.
fn painted_rect(s: &mut Session, x: f64, fill: &str, stroke: &str, weight: f64) -> NodeId {
    let id = s.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 30, "height": 30})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"ids": [id], "color": fill})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [id], "color": stroke})).unwrap();
    s.execute("stroke.set", &json!({"ids": [id], "weight": weight})).unwrap();
    NodeId(id)
}

/// A column graph whose series 0 draws a design of two rectangles that differ in fill, stroke and stroke weight: the session
/// and the first copy of the design.
fn design_art_of_two_looks() -> (Session, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    let id = graph(&mut s, "column");
    let pair = [painted_rect(&mut s, 600.0, "#ffff00", "#000000", 1.0), painted_rect(&mut s, 640.0, "#0000ff", "#00ff00", 3.0)];
    s.execute("select.set", &json!({"ids": pair})).unwrap();
    s.execute("graph.design", &json!({"new": "Pair"})).unwrap();
    s.execute("graph.column", &json!({"id": id, "seriesIndexes": [0], "design": "Pair"})).unwrap();
    let copy = series(s.doc().unwrap().doc.node(id).unwrap(), 0).children().unwrap()[0].id;
    (s, copy)
}

/// A new empty group on a layer of its own.
fn empty_group(s: &mut Session) -> NodeId {
    s.edit("Add Group", |d, _| {
        let layer = d.add_layer(None);
        let id = d.alloc_id();
        Ok(d.insert(Some(layer), 0, vectorcraft_doc::Node::group(id, vec![]))?)
    })
    .unwrap()
}

/// Whether the fills, the strokes and the stroke weights differ.
type Mixed = (bool, bool, bool);

/// Select each of `steps` in turn, and check whether the fills, the strokes and the stroke weights differ: in the comparison
/// that is kept while the selection changes, in a new one and in one without that record.
fn assert_comparisons(s: &mut Session, steps: &[(Vec<NodeId>, Mixed)]) {
    for (selected, want) in steps {
        s.execute("select.set", &json!({"ids": selected})).unwrap();
        let what = format!("{selected:?}");
        let st = s.active().unwrap();
        let answer = |p: &crate::cmd::SelectionPaints| (p.fill_mixed(), p.stroke_mixed(), p.weight_mixed());
        assert_eq!(st.selection_paints().map(answer), Some(*want), "{what}: kept");
        assert_eq!(answer(&crate::cmd::SelectionPaints::of(&st.doc, selected)), *want, "{what}: read again");
        let (fill, stroke) = st.proxy_mixed(None);
        assert_eq!((fill, stroke, st.proxy_weight_mixed()), *want, "{what}: without the record");
    }
}

/// The contrast with white that `color.contrast` gives for `color`, or for the color that the active proxy shows.
fn contrast_with_white(s: &mut Session, color: Option<&str>) -> f64 {
    let mut params = json!({"against": "#ffffff"});
    if let Some(color) = color {
        params["color"] = json!(color);
    }
    s.execute("color.contrast", &params).unwrap()["ratio"].as_f64().unwrap()
}

fn hex(paint: &Paint) -> Option<String> {
    paint.color().map(|color| color.to_hex())
}

/// The Fill and Stroke proxies pass over the art of a graph design, whatever its place in the selection, while another
/// object is selected with it. The paints for new art then come from that other object. Design art alone still shows its own.
#[test]
fn the_proxies_show_a_graph_designs_art_only_when_nothing_else_is_selected() {
    let (mut s, _, copy, art, mark) = design_art();
    let rect = painted_rect(&mut s, 10.0, "#ff0000", "#0000ff", 5.0);
    let of = |s: &Session, id: NodeId| {
        let ap = &s.doc().unwrap().doc.node(id).unwrap().appearance;
        [hex(&ap.fill_paint()), hex(&ap.stroke_paint())]
    };
    assert_eq!(of(&s, rect), ["#ff0000", "#0000ff"].map(|c| Some(c.to_string())));
    assert_eq!(of(&s, art), ["#ffffff", "#000000"].map(|c| Some(c.to_string())));
    assert_ne!(of(&s, mark), of(&s, art));
    for (selected, shown) in
        [(vec![art, rect], rect), (vec![copy, rect], rect), (vec![rect, art], rect), (vec![art, mark], mark), (vec![art], art), (vec![copy], art)]
    {
        // The paints for new art start from the same colors in each case.
        s.execute("select.none", &json!({})).unwrap();
        s.execute("paint.setFill", &json!({"color": "#123456"})).unwrap();
        s.execute("paint.setStroke", &json!({"color": "#654321"})).unwrap();
        s.execute("select.set", &json!({"ids": selected})).unwrap();
        let what = format!("{selected:?}");
        assert_eq!([false, true].map(|stroke| s.proxy_source_id(stroke)), [Some((shown, None)); 2], "{what}");
        let (fill, stroke) = s.proxy_paints();
        assert_eq!([hex(&fill), hex(&stroke)], of(&s, shown), "{what}");
        assert_eq!(s.proxy_mixed(), (false, false), "{what}");
        assert!(!s.active().unwrap().proxy_weight_mixed(), "{what}");
        assert_eq!([hex(&s.paint.fill), hex(&s.paint.stroke)], of(&s, shown), "{what}: new art");
    }
}

/// An active Appearance row of a graph design's art has no part in the proxies while another object is selected: they show
/// the topmost fill of that object, which is the one that a new color changes.
#[test]
fn an_active_row_of_a_graph_designs_art_leaves_the_proxies_to_the_other_object() {
    let (mut s, _, _, art, _) = design_art();
    let rect = painted_rect(&mut s, 10.0, "#ff0000", "#0000ff", 5.0);
    s.execute("appearance.addFill", &json!({"ids": [rect.0]})).unwrap();
    let top = top_row(&s, rect, true);
    s.execute("paint.setFill", &json!({"ids": [rect.0], "item": top, "color": "#00ff00"})).unwrap();
    s.execute("select.set", &json!({"ids": [art, rect]})).unwrap();
    let row = top_row(&s, art, true);
    s.execute("appearance.setActiveItem", &json!({"index": row})).unwrap();

    assert_eq!(s.proxy_source_id(false), Some((rect, None)));
    assert_eq!(hex(&s.proxy_paints().0).as_deref(), Some("#00ff00"));
    assert_eq!(s.proxy_mixed(), (false, false));

    let fills = |s: &Session, id: NodeId| -> Vec<Option<String>> {
        let items = s.doc().unwrap().doc.node(id).unwrap().appearance.items.clone();
        items.iter().filter(|item| item.is_fill()).map(|item| hex(item.paint())).collect()
    };
    let (art_fills, mut want) = (fills(&s, art), fills(&s, rect));
    assert_eq!(want.len(), 2);
    s.execute("paint.setFill", &json!({"color": "#ffff00"})).unwrap();
    want[1] = Some("#ffff00".to_string());
    assert_eq!(fills(&s, rect), want, "the fill that the proxy showed");
    assert_eq!(fills(&s, art), art_fills);
    assert_eq!(hex(&s.proxy_paints().0).as_deref(), Some("#ffff00"));
}

/// The comparison of paints that is kept while the selection changes object by object answers as a new one does, with art of
/// a graph design joining and leaving the selection in any order.
#[test]
fn the_kept_paint_comparison_follows_a_graph_designs_art_in_and_out_of_the_selection() {
    let (mut s, _, copy, art, _) = design_art();
    let a = painted_rect(&mut s, 10.0, "#ff0000", "#000000", 1.0);
    let b = painted_rect(&mut s, 50.0, "#ff0000", "#0000ff", 5.0);
    let (same, strokes_differ) = ((false, false, false), (false, true, true));
    assert_comparisons(
        &mut s,
        &[
            (vec![a], same),
            (vec![a, art], same),
            (vec![a, art, b], strokes_differ),
            (vec![art, b], same),
            (vec![art], same),
            (vec![art, a], same),
            (vec![a], same),
            (vec![a, copy], same),
            (vec![copy], same),
            (vec![copy, b], same),
            (vec![copy, b, a], strokes_differ),
            (vec![b, a], strokes_differ),
            (vec![b], same),
        ],
    );
}

/// Art of a graph design with different paints counts as mixed on its own. Beside an empty group or another painted object
/// it does not, and it does again when the last of them leaves the selection.
#[test]
fn the_kept_paint_comparison_leaves_mixed_design_art_out_beside_an_empty_group() {
    let (mut s, copy) = design_art_of_two_looks();
    let a = painted_rect(&mut s, 10.0, "#00ff00", "#000000", 5.0);
    let (group, other) = (empty_group(&mut s), empty_group(&mut s));
    let (same, mixed) = ((false, false, false), (true, true, true));
    assert_comparisons(
        &mut s,
        &[
            (vec![copy], mixed),
            (vec![copy, group], same),
            (vec![copy, group, other], same),
            (vec![copy, other], same),
            (vec![copy], mixed),
            (vec![group, copy], same),
            (vec![group, copy, a], same),
            (vec![copy, a], same),
            (vec![copy], mixed),
        ],
    );
}

/// `color.contrast` without a color measures the color that the Fill proxy shows, so it passes over the art of a graph design
/// selected before another object.
#[test]
fn contrast_measures_the_object_selected_with_a_graph_designs_art() {
    let (mut s, _, _, art, _) = design_art();
    let rect = painted_rect(&mut s, 10.0, "#ff0000", "#0000ff", 5.0);
    s.fill_active = true;
    let want = contrast_with_white(&mut s, Some("#ff0000"));
    assert!((3.9..4.1).contains(&want), "red on white: {want}");
    for (selected, ratio) in [(vec![art, rect], want), (vec![art], 1.0)] {
        s.execute("select.set", &json!({"ids": selected})).unwrap();
        let shown = contrast_with_white(&mut s, None);
        assert!((shown - ratio).abs() < 1e-6, "{selected:?}: {shown}");
    }
}

/// An empty group selected with the art of a graph design leaves the proxies at the paints for new art, in any order. They
/// are not mixed, although the paints of that art differ, and `color.contrast` measures the color they show.
#[test]
fn an_empty_group_beside_a_graph_designs_art_leaves_the_proxies_at_the_paints_for_new_art() {
    let (mut s, art) = design_art_of_two_looks();
    let rect = painted_rect(&mut s, 10.0, "#00ff00", "#0000ff", 5.0);
    let group = empty_group(&mut s);
    s.fill_active = true;
    let want = contrast_with_white(&mut s, Some("#ff0000"));
    for (selected, only_art) in [(vec![art, group], true), (vec![group, art], true), (vec![art, group, rect], false), (vec![group, art, rect], false)]
    {
        s.execute("select.none", &json!({})).unwrap();
        s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
        s.execute("select.set", &json!({"ids": selected})).unwrap();
        let what = format!("{selected:?}");
        assert_eq!(s.active().unwrap().selection.objects, selected, "{what}");
        assert_eq!([false, true].map(|stroke| s.proxy_source_id(stroke)), [None, None], "{what}");
        assert_eq!(hex(&s.proxy_paints().0).as_deref(), Some("#ff0000"), "{what}");
        assert_eq!(s.proxy_mixed(), (false, false), "{what}");
        assert!(!s.active().unwrap().proxy_weight_mixed(), "{what}");
        if only_art {
            let shown = contrast_with_white(&mut s, None);
            assert!((shown - want).abs() < 1e-6, "{what}: {shown}");
        }
    }
}

/// The Gradient tool edits no gradient of a graph design's art, so with only such art selected its proxies show the paints for
/// new art without a mark for mixed paints. Other selected objects still count as mixed.
#[test]
fn in_the_gradient_tool_a_graph_designs_art_does_not_make_the_proxies_mixed() {
    let (mut s, art) = design_art_of_two_looks();
    let a = painted_rect(&mut s, 10.0, "#00ff00", "#000000", 1.0);
    let b = painted_rect(&mut s, 50.0, "#0000ff", "#000000", 1.0);
    s.execute("select.none", &json!({})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.fill_active = true;
    let want = contrast_with_white(&mut s, Some("#ff0000"));
    s.execute("select.set", &json!({"ids": [art]})).unwrap();
    assert_eq!(s.proxy_mixed(), (true, true), "with the Selection tool");

    s.select_tool("gradient", crate::ViewInfo::default()).unwrap();
    assert_eq!([false, true].map(|stroke| s.proxy_source_id(stroke)), [None, None]);
    assert_eq!(hex(&s.proxy_paints().0).as_deref(), Some("#ff0000"));
    assert_eq!(s.proxy_mixed(), (false, false));
    let shown = contrast_with_white(&mut s, None);
    assert!((shown - want).abs() < 1e-6, "{shown}");

    s.execute("select.set", &json!({"ids": [art, a, b]})).unwrap();
    assert_eq!(s.proxy_source_id(false), Some((a, None)));
    assert_eq!(s.proxy_mixed(), (true, false), "two fills and one stroke beside the art");
}

/// With the Shape Builder, which paints with the fill for new art, Swap Fill and Stroke gives that fill the stroke that the
/// Stroke proxy shows, also when art of a graph design is selected before the object that the proxy shows.
#[test]
fn a_swap_with_the_shape_builder_takes_the_stroke_shown_beside_a_graph_designs_art() {
    let (mut s, _, _, art, _) = design_art();
    let rect = painted_rect(&mut s, 10.0, "#ff0000", "#0000ff", 5.0);
    s.execute("select.set", &json!({"ids": [art, rect]})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#00ff00", "defaultsOnly": true})).unwrap();
    s.select_tool("shapeBuilder", crate::ViewInfo::default()).unwrap();
    let before = s.doc().unwrap().doc.clone();
    s.execute("paint.swap", &json!({})).unwrap();
    assert_eq!(hex(&s.paint.fill).as_deref(), Some("#0000ff"));
    assert_eq!(s.doc().unwrap().doc, before, "the selected art keeps its paints");
}

/// Writing the stroke weight of a mark of a sheared graph as it is leaves the kept gradient and the document as they are,
/// also after the drawn graph was turned, and a stop's new color leaves the gradient where it is kept, whatever the kind of
/// gradient; a longer vector is kept. The shear turns a radial gradient's vector within its ellipse, on the way to the page
/// and back.
#[test]
fn an_edit_on_a_sheared_graphs_mark_keeps_the_kept_gradients_place() {
    for kind in ["linear", "radial", "conic", "diamond"] {
        let (mut s, id, _, marks) = column_marks();
        s.execute("paint.setStroke", &json!({"ids": [marks[1].0], "gradient": {"kind": kind}})).unwrap();
        s.execute("stroke.set", &json!({"ids": [marks[1].0], "weight": 4})).unwrap();
        s.execute("paint.setGradientGeom", &json!({"ids": [marks[1].0], "stroke": true, "start": [150, 200], "end": [170, 260]})).unwrap();
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.execute("object.shear", &json!({"angle": 20})).unwrap();
        s.execute("graph.setData", &json!({"id": id.0, "rows": [[1.3, 2], [3.7, 4], [6.1, 1]]})).unwrap();
        let kept = spec(&s, id).series_paints[0].clone();
        assert!(kept.stroke_unit_box, "{kind}");
        for turned in [false, true] {
            if turned {
                s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
                s.execute("object.rotate", &json!({"angle": 30})).unwrap();
            }
            let was = s.doc().unwrap().doc.clone();
            let undo = s.doc().unwrap().history.undo.len();
            let drawn: Vec<_> = series_parts(&s, id, 0).into_iter().filter(|m| matches!(m.appearance.stroke_paint(), Paint::Gradient(_))).collect();
            assert!(drawn.len() >= 4, "{kind}: {}", drawn.len());
            for mark in drawn {
                let row = top_row(&s, mark.id, false);
                s.execute("appearance.setItem", &json!({"ids": [mark.id.0], "index": row, "weight": mark.appearance.stroke_width()})).unwrap();
                assert!(s.doc().unwrap().doc == was, "{kind}, turned {turned}: writing mark {:?} changed the document", mark.id);
                assert_eq!(s.doc().unwrap().history.undo.len(), undo, "{kind}, turned {turned}");
            }
        }
        let mark = series_parts(&s, id, 0)[0].id;
        let geom = |p: &Option<Paint>| {
            let Some(Paint::Gradient(g)) = p else { panic!("{kind}: not a gradient: {p:?}") };
            (g.geom.unwrap(), g.gradient.stops[0].color)
        };
        s.execute("paint.editGradient", &json!({"ids": [mark.0], "stroke": true, "stop": {"index": 0, "color": "#ff0000"}})).unwrap();
        let ((old, color), (new, recolored)) = (geom(&kept.stroke), geom(&spec(&s, id).series_paints[0].stroke));
        assert_ne!(color, recolored, "{kind}");
        assert!(old.start.distance(new.start) < 1e-9 && old.end.distance(new.end) < 1e-9, "{kind}: kept at {old:?}, now at {new:?}");
        assert!((old.aspect - new.aspect).abs() < 1e-9, "{kind}: kept at {old:?}, now at {new:?}");
        // A vector twice as long is another placement.
        let Paint::Gradient(shown) = s.doc().unwrap().doc.node(mark).unwrap().appearance.stroke_paint() else { panic!("{kind}") };
        let at = shown.geom.unwrap();
        let end = at.start + (at.end - at.start) * 2.0;
        let longer = json!({"ids": [mark.0], "stroke": true, "start": [at.start.x, at.start.y], "end": [end.x, end.y]});
        s.execute("paint.setGradientGeom", &longer).unwrap();
        let (longer, _) = geom(&spec(&s, id).series_paints[0].stroke);
        assert!(longer.start.distance(old.start) < 1e-6 && longer.end.distance(old.end) > 0.1, "{kind}: kept at {old:?}, now at {longer:?}");
    }
}

/// A stop's new color on a mark leaves a radial gradient where the series keeps it, after the graph was sheared or scaled
/// unevenly and back again, which leaves the drawn gradient the same circle with its vector turned. A vector turned by an
/// edit is kept.
#[test]
fn a_recolored_radial_gradient_keeps_its_place_after_the_graph_is_sheared_or_scaled_and_back() {
    for (command, there, back) in [
        ("object.shear", json!({"angle": 20, "origin": [0, 0]}), json!({"angle": -20, "origin": [0, 0]})),
        ("object.scale", json!({"sx": 200, "sy": 100, "origin": [0, 0]}), json!({"sx": 50, "sy": 100, "origin": [0, 0]})),
    ] {
        let (mut s, id, _, marks) = column_marks();
        s.execute("paint.setStroke", &json!({"ids": [marks[1].0], "gradient": {"kind": "radial"}})).unwrap();
        s.execute("stroke.set", &json!({"ids": [marks[1].0], "weight": 4})).unwrap();
        s.execute("paint.setGradientGeom", &json!({"ids": [marks[1].0], "stroke": true, "start": [150, 200], "end": [162, 272]})).unwrap();
        s.execute("graph.setData", &json!({"id": id.0, "rows": [[1.3, 2], [3.7, 4], [6.1, 1]]})).unwrap();
        let mark = series_parts(&s, id, 0)[0].id;
        let gradient = |p: &Paint| {
            let Paint::Gradient(g) = p else { panic!("{command}: not a gradient: {p:?}") };
            (g.geom.unwrap(), g.gradient.stops[0].color)
        };
        let drawn = |s: &Session| gradient(&s.doc().unwrap().doc.node(mark).unwrap().appearance.stroke_paint()).0;
        let kept = |s: &Session| gradient(spec(s, id).series_paints[0].stroke.as_ref().unwrap());
        let ((was, color), placed) = (kept(&s), drawn(&s));
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.execute(command, &there).unwrap();
        s.execute(command, &back).unwrap();
        let at = drawn(&s);
        assert!(at.start.distance(placed.start) < 1e-6 && at.end.distance(placed.end) > 1.0, "{command}: drawn at {placed:?}, then at {at:?}");
        s.execute("paint.editGradient", &json!({"ids": [mark.0], "stroke": true, "stop": {"index": 0, "color": "#ff0000"}})).unwrap();
        let (now, recolored) = kept(&s);
        assert_ne!(color, recolored, "{command}");
        assert!(was.start.distance(now.start) < 1e-9 && was.end.distance(now.end) < 1e-9, "{command}: kept at {was:?}, now at {now:?}");
        assert!((was.aspect - now.aspect).abs() < 1e-9, "{command}: kept at {was:?}, now at {now:?}");
        let along = at.end - at.start;
        let turned = json!({"ids": [mark.0], "stroke": true, "start": [at.start.x, at.start.y], "end": [at.start.x - along.y, at.start.y + along.x]});
        s.execute("paint.setGradientGeom", &turned).unwrap();
        let (turned, _) = kept(&s);
        assert!(turned.start.distance(was.start) < 1e-6 && turned.end.distance(was.end) > 0.1, "{command}: kept at {was:?}, now at {turned:?}");
    }
}

/// A gradient a series fits to each mark's box stays fitted to it when a mark of the rotated or sheared graph gets
/// another stop color, and writing the mark's stroke weight as it is leaves the document as it is.
#[test]
fn a_gradient_fitted_to_each_mark_stays_fitted_after_an_edit_on_a_turned_graph() {
    for (kind, command, params) in [
        ("radial", "object.shear", json!({"angle": 20})),
        ("linear", "object.shear", json!({"angle": 20})),
        ("radial", "object.rotate", json!({"angle": 30})),
    ] {
        let (mut s, id, _, marks) = column_marks();
        s.execute("paint.setStroke", &json!({"ids": [marks[1].0], "gradient": {"kind": kind}})).unwrap();
        s.execute("stroke.set", &json!({"ids": [marks[1].0], "weight": 4})).unwrap();
        let kept = |s: &Session| {
            let Some(Paint::Gradient(g)) = spec(s, id).series_paints[0].stroke.clone() else { panic!("{kind}, {command}: no gradient is kept") };
            g
        };
        assert!(kept(&s).geom.is_none(), "{kind}, {command}");
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.execute(command, &params).unwrap();
        s.execute("graph.setData", &json!({"id": id.0, "rows": [[1.3, 2], [3.7, 4], [6.1, 1]]})).unwrap();
        let mark = series_parts(&s, id, 0)[0].clone();
        let was = s.doc().unwrap().doc.clone();
        let row = top_row(&s, mark.id, false);
        s.execute("appearance.setItem", &json!({"ids": [mark.id.0], "index": row, "weight": mark.appearance.stroke_width()})).unwrap();
        assert!(s.doc().unwrap().doc == was, "{kind}, {command}: writing the mark as it is changed the document");
        let color = kept(&s).gradient.stops[0].color;
        s.execute("paint.editGradient", &json!({"ids": [mark.id.0], "stroke": true, "stop": {"index": 0, "color": "#ff0000"}})).unwrap();
        let now = kept(&s);
        assert_ne!(now.gradient.stops[0].color, color, "{kind}, {command}");
        assert!(now.geom.is_none(), "{kind}, {command}: placed at {:?}", now.geom);
    }
}

/// Recoloring a gradient on a marker of a sheared graph keeps its placement and the band beside it keeps its fill.
#[test]
fn recoloring_a_sheared_graphs_marker_keeps_its_gradient_placement_and_band_fill() {
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    let id = graph(&mut s, "line");
    s.execute("graph.setType", &json!({"id": id.0, "filledLines": true, "markPoints": true})).unwrap();
    let part = |s: &Session, is_band| series_parts(s, id, 0).into_iter().find(|n| n.extras().filled_line == Some(is_band)).unwrap();
    let mark = part(&s, false).id;
    let band_fill = part(&s, true).appearance.fill_paint();
    s.execute("paint.setStroke", &json!({"ids": [mark.0], "gradient": {"kind": "radial"}})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("object.shear", &json!({"angle": 20})).unwrap();
    let redraw = |s: &mut Session| {
        s.execute("graph.setData", &json!({"id": id.0, "rows": [[1, 2], [3, 4], [6, 1]]})).unwrap();
    };
    redraw(&mut s);
    let kept = |s: &Session| {
        let Some(Paint::Gradient(g)) = spec(s, id).series_paints[0].stroke.clone() else { panic!("the marker keeps no gradient") };
        g
    };
    let was = kept(&s);
    let mark = part(&s, false).id;
    s.execute("paint.editGradient", &json!({"ids": [mark.0], "stroke": true, "stop": {"index": 0, "color": "#ff0000"}})).unwrap();
    let now = kept(&s);
    assert_ne!(now.gradient.stops[0].color, was.gradient.stops[0].color);
    assert_eq!(now.geom, was.geom);
    redraw(&mut s);
    assert_eq!(part(&s, true).appearance.fill_paint(), band_fill);
}

/// A gradient without a placement given to a mark of a rotated or sheared graph is kept without one, also after a stop
/// gets another color: drawn again, each mark has it fitted to its own box along the graph's axes, and a linear one runs the
/// same way on the page. A freeform one keeps no points until one of them is edited.
#[test]
fn an_unplaced_gradient_given_to_a_mark_of_a_turned_graph_is_fitted_to_each_mark() {
    use vectorcraft_color::GradientGeom;
    for (command, params) in [("object.rotate", json!({"angle": 30})), ("object.shear", json!({"angle": 40}))] {
        for stroke in [false, true] {
            let (mut s, id, _, _) = column_marks();
            s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
            s.execute(command, &params).unwrap();
            let mark = series_parts(&s, id, 0)[0].id;
            let kept = |s: &Session| {
                let slot = spec(s, id).series_paints[0].clone();
                let paint = if stroke { slot.stroke } else { slot.fill };
                let Some(Paint::Gradient(g)) = paint else { panic!("{command}: no gradient is kept") };
                g
            };
            let set = if stroke { "paint.setStroke" } else { "paint.setFill" };
            s.execute(set, &json!({"ids": [mark.0], "gradient": {"kind": "linear", "angle": 70}})).unwrap();
            let given = kept(&s);
            assert!(given.geom.is_none(), "{command}, stroke {stroke}: placed at {:?}", given.geom);
            s.execute("paint.editGradient", &json!({"ids": [mark.0], "stroke": stroke, "stop": {"index": 0, "color": "#ff0000"}})).unwrap();
            let recolored = kept(&s);
            assert_ne!(recolored.gradient.stops[0].color, given.gradient.stops[0].color, "{command}, stroke {stroke}");
            assert_eq!((recolored.geom, recolored.angle), (None, given.angle), "{command}, stroke {stroke}");

            s.execute("graph.setData", &json!({"id": id.0, "rows": [[1.3, 2], [3.7, 4], [6.1, 1]]})).unwrap();
            let to_axes = spec(&s, id).axes().inverse();
            let mut heights = Vec::new();
            for mut m in series_parts(&s, id, 0) {
                let gradient = |m: &vectorcraft_doc::Node| {
                    let paint = if stroke { m.appearance.stroke_paint() } else { m.appearance.fill_paint() };
                    let Paint::Gradient(g) = paint else { panic!("{command}, stroke {stroke}: no gradient on {:?}", m.id) };
                    g.geom.unwrap()
                };
                let angle = gradient(&m).angle_deg();
                assert!((angle - 70.0).abs() < 1e-6, "{command}, stroke {stroke}: the gradient runs at {angle} degrees");
                m.transform(to_axes, false);
                let (at, on) = (gradient(&m), paint_box_of(&m, stroke));
                let fitted = GradientGeom::fit(recolored.gradient.kind, on, recolored.angle);
                assert!(
                    at.start.distance(fitted.start) < 1e-6 && at.end.distance(fitted.end) < 1e-6,
                    "{command}, stroke {stroke}: {at:?} is not the fit {fitted:?}"
                );
                heights.push(on.height());
            }
            assert!(heights.iter().any(|h| (h - heights[0]).abs() > 1.0), "the marks have one height: {heights:?}");
        }
        let (mut s, id, _, _) = column_marks();
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.execute(command, &params).unwrap();
        let mark = series_parts(&s, id, 0)[0].id;
        s.execute("paint.setStroke", &json!({"ids": [mark.0], "gradient": {"kind": "freeform"}})).unwrap();
        let keeps_no_points = |s: &Session, when: &str| {
            let Some(Paint::Gradient(g)) = spec(s, id).series_paints[0].stroke.clone() else { panic!("{command}, {when}: no gradient is kept") };
            assert!(g.geom.is_none() && !g.has_freeform_points(), "{command}, {when}: {g:?}");
        };
        keeps_no_points(&s, "given");
        // The marks drawn again have points; another weight leaves the gradient the series keeps as it is.
        s.execute("graph.setData", &json!({"id": id.0, "rows": [[1.3, 2], [3.7, 4], [6.1, 1]]})).unwrap();
        let mark = series_parts(&s, id, 0)[0].clone();
        assert!(matches!(mark.appearance.stroke_paint(), Paint::Gradient(g) if g.has_freeform_points()), "{command}");
        s.execute("stroke.set", &json!({"ids": [mark.id.0], "weight": 6})).unwrap();
        assert_eq!(spec(&s, id).series_paints[0].stroke_width, Some(6.0), "{command}");
        keeps_no_points(&s, "weight changed");
        s.execute("paint.freeform.setPoint", &json!({"ids": [mark.id.0], "stroke": true, "index": 1, "color": "#00ff00"})).unwrap();
        let Some(Paint::Gradient(g)) = spec(&s, id).series_paints[0].stroke.clone() else { panic!("{command}: no gradient is kept") };
        assert!(g.has_freeform_points(), "{command}: an edited point is kept: {g:?}");
    }
}

/// New colors given to a mark of a rotated graph with the vector its fitted gradient shows on the page leave the gradient
/// fitted at the angle it had along the graph's axes, so it runs the same way when the graph is drawn again.
#[test]
fn a_fitted_gradient_written_back_with_its_vector_keeps_its_angle_on_a_rotated_graph() {
    let (mut s, id, _, marks) = column_marks();
    s.execute("paint.setFill", &json!({"ids": [marks[1].0], "gradient": {"kind": "linear", "angle": 40}})).unwrap();
    let kept = |s: &Session| {
        let Some(Paint::Gradient(g)) = spec(s, id).series_paints[0].fill.clone() else { panic!("no gradient is kept") };
        g
    };
    let fitted = kept(&s);
    assert!(fitted.geom.is_none() && fitted.angle != 0.0, "{fitted:?}");
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("object.rotate", &json!({"angle": 30})).unwrap();
    let data = json!({"id": id.0, "rows": [[1.3, 2], [3.7, 4], [6.1, 1]]});
    s.execute("graph.setData", &data).unwrap();
    let placed = |s: &Session| {
        let mark = series_parts(s, id, 0)[0].clone();
        let Paint::Gradient(g) = mark.appearance.fill_paint() else { panic!("the mark shows no gradient") };
        (mark.id, g.geom.unwrap())
    };
    let (mark, was) = placed(&s);
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]);
    let gradient = json!({"kind": "linear", "stops": stops, "start": [was.start.x, was.start.y], "end": [was.end.x, was.end.y]});
    s.execute("paint.setFill", &json!({"ids": [mark.0], "gradient": gradient})).unwrap();
    let recolored = kept(&s);
    assert_ne!(recolored.gradient.stops, fitted.gradient.stops);
    assert_eq!((recolored.geom, recolored.angle), (None, fitted.angle));
    s.execute("graph.setData", &data).unwrap();
    let (_, now) = placed(&s);
    assert!(now.start.distance(was.start) < 1e-6 && now.end.distance(was.end) < 1e-6, "was {was:?}, now {now:?}");
}

/// Writing the fill of a series mark with no height (a column for a value of 0) as it is, after the graph drew the mark's
/// fill from a gradient the series keeps relative to the unit box, leaves the kept gradient and its unit-box flag as they
/// are.
#[test]
fn rewriting_a_drawn_gradient_fill_on_a_series_mark_with_no_height_keeps_the_kept_gradient() {
    let (mut s, id, _, marks) = column_marks();
    s.execute("paint.setFill", &json!({"ids": [marks[0].0], "gradient": {"kind": "linear"}})).unwrap();
    s.execute("paint.setGradientGeom", &json!({"ids": [marks[0].0], "start": [0, 0], "end": [10, 40]})).unwrap();
    let kept = spec(&s, id).series_paints[0].clone();
    assert!(kept.fill_unit_box);
    s.execute("graph.setData", &json!({"id": id.0, "rows": [[0, 2], [3, 4], [6, 1]]})).unwrap();
    let flat = series_parts(&s, id, 0)
        .into_iter()
        .find(|m| matches!(m.appearance.fill_paint(), Paint::Gradient(_)) && m.geometric_bounds().is_some_and(|b| b.height() < 1e-9))
        .unwrap()
        .id;
    let before = s.doc().unwrap().doc.clone();
    let changed = s.edit("Write the fill as it is", |d, _| Ok(super::capture_series_top_paints(&before, d, &[(flat, true)]))).unwrap();
    assert!(!changed);
    assert_eq!(spec(&s, id).series_paints[0], kept);
}

#[test]
fn a_column_stroke_stays_a_stroke_and_a_marker_fill_does_not_recolour_its_line() {
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    let id = graph(&mut s, "column");
    let series_id = group(s.doc().unwrap().doc.node(id).unwrap(), "2024").id;
    s.execute("paint.setStroke", &json!({"ids": [series_id.0], "color": "#0000ff"})).unwrap();
    s.execute("graph.setData", &json!({"rows": [[1, 2], [3, 4]]})).unwrap();
    let spec = s.doc().unwrap().doc.node(id).unwrap().extras().graph.as_deref().unwrap().clone();
    let blue = Paint::solid(vectorcraft_color::Color::rgb(0.0, 0.0, 1.0));
    assert_eq!(spec.series_paints[0].stroke, Some(blue.clone()));
    assert!(spec.series_paints[0].fill.is_none());
    let bar = &group(s.doc().unwrap().doc.node(id).unwrap(), "2024").children().unwrap()[0];
    assert_eq!(bar.appearance.fill_paint().color(), Some(super::default_series_color(0, ColorMode::Rgb)));
    assert_eq!(bar.appearance.stroke_paint(), blue);

    let id = graph(&mut s, "line");
    let marker = group(s.doc().unwrap().doc.node(id).unwrap(), "2024").children().unwrap()[1].id;
    s.execute("paint.setFill", &json!({"ids": [marker.0], "color": "#ff0000"})).unwrap();
    s.execute("graph.setData", &json!({"rows": [[1, 2], [3, 4]]})).unwrap();
    let spec = s.doc().unwrap().doc.node(id).unwrap().extras().graph.as_deref().unwrap().clone();
    assert!(spec.series_paints[0].stroke.is_none());
    let series = group(s.doc().unwrap().doc.node(id).unwrap(), "2024").children().unwrap();
    assert_eq!(series[0].appearance.stroke_paint().color(), Some(super::default_series_color(0, ColorMode::Rgb)));
    assert_eq!(series[1].appearance.fill_paint().color(), Some(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0)));
}

#[test]
fn blanks_read_back_as_null_and_year_header_rows_still_read_as_headers() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    let r = s.execute("graph.create", &json!({"type": "line", "x": 0, "y": 0, "width": 300, "height": 200, "rows": [[1, null], [2, 3]]})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    assert_eq!(s.execute("graph.setData", &json!({"id": id.0})).unwrap()["rows"], json!([[1.0, null], [2.0, 3.0]]));
    // A label followed by empty cells is a header with no series names, as before blanks existed.
    let (s, c, r) = super::parse_csv("Year,,\n2023,1,2");
    assert!(s.is_empty());
    assert_eq!(c, Vec::<String>::new());
    assert_eq!(r, vec![vec![Some(2023.0), Some(1.0), Some(2.0)]]);
}

#[test]
fn tick_and_label_options_survive_save_and_open_and_are_left_out_when_unset() {
    let mut s = Session::new();
    let id = two_scale_graph(&mut s);
    s.execute(
        "graph.setType",
        &json!({"tickLength": "full", "tickMarks": 3, "categoryTickLength": "short", "ticksBetweenLabels": true, "suffix": "%"}),
    )
    .unwrap();
    let dir = vectorcraft_testkit::TempDir::new("graph-ticks");
    let path = dir.join("ticks.vectorcraft");
    s.execute("document.save", &json!({"path": path})).unwrap();
    s.execute("document.open", &json!({"path": path})).unwrap();
    let g = spec(&s, id);
    assert_eq!(
        (g.tick_length, g.tick_marks, g.category_tick_length, g.ticks_between_labels, g.suffix.as_str()),
        (vectorcraft_doc::TickLength::Full, 3, vectorcraft_doc::TickLength::Short, true, "%")
    );
    let v = serde_json::to_value(GraphSpec::default()).unwrap();
    for k in [
        "tickLength",
        "tickMarks",
        "rightTickLength",
        "rightTickMarks",
        "categoryTickLength",
        "categoryTickMarks",
        "ticksBetweenLabels",
        "prefix",
        "suffix",
        "rightPrefix",
        "rightSuffix",
    ] {
        assert!(v.get(k).is_none(), "{k}");
    }
    // A file's huge values draw within the caps.
    let g: GraphSpec = serde_json::from_value(json!({"rows": [[1.0]], "tickMarks": 1_000_000_000u64, "prefix": "y".repeat(10_000)})).unwrap();
    let mut d = vectorcraft_doc::Document::new(800.0, 800.0);
    let art = super::generate(&mut d, &g);
    let axes = art.iter().find(|n| n.name.as_deref() == Some("Axes")).unwrap().children().unwrap().to_vec();
    assert!(axes.len() < 200, "{} axis parts", axes.len());
    for t in axes.iter().filter_map(|n| match &n.kind {
        NodeKind::Text(t) => Some(t.plain_text()),
        _ => None,
    }) {
        assert!(t.chars().count() < 80, "{} characters", t.chars().count());
    }
}

/// Save design "Coin" as a square with a bar above it, so that columns drawn with it reach high
/// over the plot.
fn save_tall_coin_design(s: &mut Session) {
    let mut part = |y: i32, height: i32| {
        s.execute("shape.rectangle", &json!({"x": 600, "y": y, "width": 10, "height": height})).unwrap()["id"].as_u64().unwrap()
    };
    let ids = [part(600, 10), part(550, 45)];
    s.execute("select.set", &json!({"ids": ids})).unwrap();
    s.execute("graph.design", &json!({"new": "Coin"})).unwrap();
}

/// A new document with a column graph drawn with [`save_coin_design`]'s "Coin", selected → the graph.
fn coin_graph(s: &mut Session) -> NodeId {
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    save_coin_design(s);
    let id = graph(s, "column");
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("graph.column", &json!({"design": "Coin"})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    id
}

/// The visual bounds of the object the reply `r` names, with its symbols measured.
fn placed_bounds(s: &Session, r: &serde_json::Value) -> craft_geom::Rect {
    s.doc().unwrap().doc.bounds_of(&[NodeId(r["ids"][0].as_u64().unwrap())], true).unwrap()
}

#[test]
fn a_graph_is_centered_as_the_documents_design_draws_it() {
    let center = json!([300, 400]);
    let centered = |b: craft_geom::Rect, case: &str| {
        assert!((b.center() - craft_geom::Point::new(300.0, 400.0)).hypot() < 1e-3, "{case}: {b:?}");
    };
    // The graph itself, and an instance of a symbol that holds it.
    for in_symbol in [false, true] {
        let mut s = Session::new();
        let mut id = coin_graph(&mut s);
        if in_symbol {
            id = NodeId(s.execute("symbol.new", &json!({"name": "Chart"})).unwrap()["id"].as_u64().unwrap());
            s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        }
        let copied = s.doc().unwrap().doc.bounds_of(&[id], true).unwrap();
        s.execute("edit.copy", &json!({})).unwrap();
        let item = s.execute("library.add", &json!({"kind": "graphic"})).unwrap()["id"].clone();
        for library in [false, true] {
            s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
            save_tall_coin_design(&mut s);
            let r = if library {
                s.execute("library.use", &json!({"kind": "graphic", "item": item, "center": center})).unwrap()
            } else {
                s.execute("edit.paste", &json!({"center": center})).unwrap()
            };
            let b = placed_bounds(&s, &r);
            assert!(b.height() > copied.height() + 1.0, "CONTROL: the document's design draws it taller: {b:?} from {copied:?}");
            centered(b, &format!("in a symbol: {in_symbol}, from a library: {library}"));
        }
    }
}

/// Pasting back an instance brings back the design deleted since the copy, and the symbol the
/// document has is drawn with it again.
#[test]
fn an_instance_is_centered_as_the_design_it_brings_back_draws_it() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    save_tall_coin_design(&mut s);
    let id = graph(&mut s, "column");
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("graph.column", &json!({"design": "Coin"})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let instance = NodeId(s.execute("symbol.new", &json!({"name": "Chart"})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [instance.0]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("graph.design", &json!({"delete": "Coin"})).unwrap();
    let plain = s.doc().unwrap().doc.bounds_of(&[instance], true).unwrap();
    let r = s.execute("edit.paste", &json!({"center": [300, 400]})).unwrap();
    let b = placed_bounds(&s, &r);
    assert!(b.height() > plain.height() + 1.0, "CONTROL: the design draws it taller: {b:?} from {plain:?}");
    assert!((b.center() - craft_geom::Point::new(300.0, 400.0)).hypot() < 1e-3, "{b:?}");
}

/// An instance whose changes took the strokes of its graph's parts away loses those changes when the
/// document's design draws the parts again, and is centered as it is drawn then.
#[test]
fn a_changed_instance_is_centered_as_the_documents_design_draws_it() {
    use vectorcraft_doc::symbol_overrides::SymbolOverride;
    // The paths in `n`, each named by its child indices from `n`.
    fn path_parts(n: &vectorcraft_doc::Node, at: &[u32], out: &mut Vec<Vec<u32>>) {
        if matches!(n.kind, NodeKind::Path { .. }) {
            out.push(at.to_vec());
        }
        for (i, c) in n.children().into_iter().flatten().enumerate() {
            path_parts(c, &[at, &[i as u32]].concat(), out);
        }
    }
    let design = |s: &mut Session, bar_y: i32, bar_height: i32| {
        let mut ids = vec![];
        for (y, height) in [(600, 10), (bar_y, bar_height)] {
            ids.push(s.execute("shape.rectangle", &json!({"x": 600, "y": y, "width": 10, "height": height})).unwrap()["id"].clone());
        }
        s.execute("select.set", &json!({"ids": ids})).unwrap();
        s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
        s.execute("stroke.set", &json!({"weight": 6})).unwrap();
        s.execute("graph.design", &json!({"new": "Coin"})).unwrap();
    };
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    design(&mut s, 590, 5);
    let id = graph(&mut s, "column");
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("graph.column", &json!({"design": "Coin"})).unwrap();
    let instance = s.execute("symbol.new", &json!({"name": "Chart", "ids": [id.0], "type": "dynamic"})).unwrap()["id"].as_u64().unwrap();
    let mut parts = vec![];
    path_parts(&s.doc().unwrap().doc.symbols.iter().find(|x| x.name == "Chart").unwrap().art, &[], &mut parts);
    s.edit("Change", |d, _| {
        if let Some(n) = d.node_mut(NodeId(instance)) {
            let changes = parts.into_iter().map(|path| SymbolOverride { path, stroke: Some(Paint::None), ..Default::default() });
            n.extras_mut().symbol_overrides = changes.collect();
        }
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [instance]})).unwrap();
    let item = s.execute("library.add", &json!({"kind": "graphic"})).unwrap()["id"].clone();
    // The same parts, the bar reaching higher.
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    design(&mut s, 550, 45);
    let r = s.execute("library.use", &json!({"kind": "graphic", "item": item, "center": [300, 400]})).unwrap();
    let placed = NodeId(r["ids"][0].as_u64().unwrap());
    let kept = s.doc().unwrap().doc.node(placed).unwrap().extras().symbol_overrides.clone();
    assert!(kept.is_empty(), "CONTROL: the parts were drawn again: {kept:?}");
    let b = placed_bounds(&s, &r);
    assert!((b.center() - craft_geom::Point::new(300.0, 400.0)).hypot() < 1e-3, "{b:?}");
}

/// The last copy of a repeating design is cut to the size the symbols in the design have when the
/// graph is drawn. The design the paste brings in changes such a symbol after that, and the graph is
/// centered with the cut it was pasted with.
#[test]
fn a_graph_is_centered_with_the_cut_it_has_when_the_paste_changes_a_symbol_in_its_design() {
    // Design "Flag": a square with another below it, so that columns drawn with it reach under the axis.
    let save_flag_design = |s: &mut Session| {
        let mut part = |y: i32| s.execute("shape.rectangle", &json!({"x": 600, "y": y, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
        let ids = [part(600), part(612)];
        s.execute("select.set", &json!({"ids": ids})).unwrap();
        s.execute("graph.design", &json!({"new": "Flag"})).unwrap();
    };
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    save_coin_design(&mut s);
    save_flag_design(&mut s);
    // Series "A" names "Flag" and has no columns; each column of "B" is one cut copy of "Coin".
    let data = json!({"type": "column", "x": 100, "y": 100, "width": 300, "height": 200, "csv": ",A,B\nQ1,0,5\nQ2,0,4"});
    let id = s.execute("graph.create", &data).unwrap()["id"].as_u64().unwrap();
    s.execute("graph.column", &json!({"id": id, "seriesIndexes": [0], "design": "Flag"})).unwrap();
    let cut = json!({"id": id, "seriesIndexes": [1], "design": "Coin", "columnType": "repeating", "each": 8, "fractions": "chop"});
    s.execute("graph.column", &cut).unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    // This document's "Coin" holds an instance of "Chart", a graph that names the "Flag" deleted here.
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    let frame = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 300, "height": 200})).unwrap()["id"].as_u64().unwrap();
    save_flag_design(&mut s);
    let chart = graph(&mut s, "column");
    s.execute("select.set", &json!({"ids": [chart.0]})).unwrap();
    s.execute("graph.column", &json!({"design": "Flag"})).unwrap();
    let instance = s.execute("symbol.new", &json!({"name": "Chart", "ids": [chart.0]})).unwrap()["id"].as_u64().unwrap();
    s.execute("graph.design", &json!({"delete": "Flag"})).unwrap();
    s.execute("select.set", &json!({"ids": [frame, instance]})).unwrap();
    s.execute("graph.design", &json!({"new": "Coin"})).unwrap();
    let chart_height = |s: &Session| s.doc().unwrap().doc.symbol_art_bounds("Chart").unwrap().height();
    let before = chart_height(&s);
    let r = s.execute("edit.paste", &json!({"center": [300, 400]})).unwrap();
    assert!(chart_height(&s) > before + 1.0, "CONTROL: the design the paste brings draws the symbol taller");
    let b = placed_bounds(&s, &r);
    assert!((b.center() - craft_geom::Point::new(300.0, 400.0)).hypot() < 1e-3, "{b:?}");
}

/// Centering a paste looks for graphs in the art of symbols only when a design can draw them again.
#[test]
fn a_centered_paste_without_graph_designs_does_not_search_symbols_for_graphs() {
    let walks = |s: &mut Session| {
        super::DESIGN_WALKS.set(0);
        s.execute("edit.paste", &json!({"center": [300, 400]})).unwrap();
        super::DESIGN_WALKS.get()
    };
    let symbol = |s: &mut Session, name: &str| {
        let id = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        let instance = s.execute("symbol.new", &json!({"name": name, "ids": [id]})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [instance]})).unwrap();
    };
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    symbol(&mut s, "Dot");
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    symbol(&mut s, "Other");
    assert_eq!(walks(&mut s), 0);
    assert!(s.doc().unwrap().doc.symbols.iter().any(|x| x.name == "Dot"), "CONTROL: the paste added a symbol");
    coin_graph(&mut s);
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    save_tall_coin_design(&mut s);
    assert!(walks(&mut s) > 0, "CONTROL: a design the document keeps is looked for");
}

/// Dropped art moves as far as the pointer did, also when the document's design draws its graph
/// taller.
#[test]
fn a_dropped_graph_stays_under_the_pointer_when_the_documents_design_draws_it() {
    let mut s = Session::new();
    let id = coin_graph(&mut s);
    let rect = spec(&s, id).rect;
    let height = s.doc().unwrap().doc.bounds_of(&[id], true).unwrap().height();
    let source = s.doc().unwrap().uid;
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    save_tall_coin_design(&mut s);
    let drop = json!({"sourceDocument": source, "ids": [id.0], "grab": [120, 130], "at": [150, 200]});
    let r = s.execute("edit.dropSelection", &drop).unwrap();
    assert!(placed_bounds(&s, &r).height() > height + 1.0, "CONTROL: the document's design draws it taller");
    let moved = spec(&s, NodeId(r["ids"][0].as_u64().unwrap())).rect;
    assert!((moved.origin() - rect.origin() - craft_geom::Vec2::new(30.0, 70.0)).hypot() < 1e-3, "{moved:?} from {rect:?}");
}

/// A symbol a loaded look or text style brings, through the pattern it paints with, draws its
/// graph with the document's design of that name, as a pasted one does.
#[test]
fn a_symbol_a_loaded_look_or_text_style_brings_draws_its_graph_with_the_documents_design() {
    let mut src = Session::new();
    src.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    save_coin_design(&mut src);
    let id = graph(&mut src, "column");
    src.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    src.execute("graph.column", &json!({"design": "Coin"})).unwrap();
    src.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let instance = src.execute("symbol.new", &json!({"name": "Chart"})).unwrap()["id"].clone();
    src.execute("object.pattern.make", &json!({"name": "Charts", "edit": false, "ids": [instance]})).unwrap();
    let r = src.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
    src.execute("paint.setFill", &json!({"swatch": "Charts", "ids": [r]})).unwrap();
    let t = src.execute("text.create", &json!({"x": 10, "y": 80, "text": "Charts"})).unwrap()["id"].clone();
    src.execute("paint.setFill", &json!({"swatch": "Charts", "ids": [t]})).unwrap();
    src.execute("charStyle.new", &json!({"name": "Charted", "id": t})).unwrap();
    let source = (*src.doc().unwrap().doc).clone();
    let look = source.node(NodeId(r)).unwrap().appearance.clone();
    assert!(source.pattern("Charts").is_some());

    let paths = |n: &vectorcraft_doc::Node| {
        let mut count = 0;
        n.walk(&mut |m| count += usize::from(matches!(m.kind, NodeKind::Path { .. })));
        count
    };
    let columns = |d: &vectorcraft_doc::Document| -> Vec<usize> {
        let art = &d.symbols.iter().find(|x| x.name == "Chart").expect("the symbol came in").art;
        let mut graphs = vec![];
        art.walk(&mut |m| {
            if m.extras().graph.is_some() {
                graphs.push(m.clone());
            }
        });
        series(&graphs[0], 0).children().unwrap().iter().map(|n| paths(n)).collect()
    };
    for styles in [false, true] {
        // A document whose "Coin" is a rectangle and an ellipse.
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
        save_design(&mut s, "Coin");
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        if styles {
            crate::cmd::clipboard::resources::import_text_styles(&source, d, true, false).unwrap();
        } else {
            crate::cmd::clipboard::resources::import_looks(&source, d, &look, &serde_json::Map::new()).unwrap();
        }
        assert_eq!(columns(d), [2, 2, 2, 2], "styles {styles}: drawn with the document's design");
    }
}

/// A graph saved without the bounds of its art alone is placed by the box of all its art, labels
/// included. Drawn again with the document's design as its symbol comes in from a file, it has the
/// plot it has when its labels were laid out already, and the symbol is not added again. Block type
/// beside the graph, sized with the inline graphic it shows, does not make it another symbol.
#[test]
fn a_files_symbol_with_an_older_graph_keeps_its_plot_and_is_added_once() {
    fn forget_art_bounds(n: &mut vectorcraft_doc::Node) {
        if let Some(g) = n.extras_if_any().and_then(|e| e.graph.as_deref_mut()) {
            g.placed_art = None;
        }
        for c in n.children_mut().into_iter().flatten() {
            forget_art_bounds(std::sync::Arc::make_mut(c));
        }
    }
    let mut src = Session::new();
    src.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    save_coin_design(&mut src);
    let id = graph(&mut src, "column");
    src.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    src.execute("graph.column", &json!({"design": "Coin"})).unwrap();
    src.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let instance = src.execute("symbol.new", &json!({"name": "Chart"})).unwrap()["id"].clone();
    src.execute("object.pattern.make", &json!({"name": "Charts", "edit": false, "ids": [instance]})).unwrap();
    let r = src.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
    src.execute("paint.setFill", &json!({"swatch": "Charts", "ids": [r]})).unwrap();
    let mut open = (*src.doc().unwrap().doc).clone();
    for symbol in &mut open.symbols {
        forget_art_bounds(std::sync::Arc::make_mut(&mut symbol.art));
    }
    let rect = |w: f64, h: f64| craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, w, h));
    let style = CharStyle { font_family: "Source Sans 3".into(), size: 20.0, ..CharStyle::default() };
    let mut block = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "block ", style.clone());
    block.runs.push(vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new("Bar"), style));
    block.kind = vectorcraft_doc::TextKind::Area { frame: rect(180.0, 150.0) };
    block.dynamic_text = true;
    let top = open.alloc_id();
    let block = vectorcraft_doc::Node::new(open.alloc_id(), NodeKind::Text(Box::new(block)));
    let chart = open.symbols.iter_mut().find(|x| x.name == "Chart").unwrap();
    chart.art = std::sync::Arc::new(vectorcraft_doc::Node::group(top, vec![chart.art.clone(), std::sync::Arc::new(block)]));
    let bar = vectorcraft_doc::Node::path(open.alloc_id(), rect(60.0, 10.0), vectorcraft_doc::Appearance::default_art());
    open.symbols.push(vectorcraft_doc::Symbol { name: "Bar".into(), art: std::sync::Arc::new(bar), dynamic: false });
    let read = vectorcraft_format::load(&vectorcraft_format::save_file(&open)).unwrap();
    let look = open.node(NodeId(r)).unwrap().appearance.clone();

    let plots = |source: &vectorcraft_doc::Document| {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
        save_design(&mut s, "Coin");
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        for _ in 0..2 {
            crate::cmd::clipboard::resources::import_looks(source, d, &look, &serde_json::Map::new()).unwrap();
            // As the end of an edit does.
            d.resolve_inline_art_with(&mut crate::cmd::typecmd::refresh_bounds);
        }
        let charts: Vec<_> = d.symbols.iter().filter(|x| x.name.starts_with("Chart")).collect();
        assert_eq!(charts.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["Chart"]);
        let mut sized = vec![];
        charts[0].art.walk(&mut |m| {
            if let NodeKind::Text(t) = &m.kind {
                sized.extend(t.runs.iter().filter_map(|r| r.inline.as_ref()).map(|i| i.bounds.is_some()));
            }
        });
        assert_eq!(sized, [true], "the Block type shows the bar");
        let mut plots = vec![];
        charts[0].art.walk(&mut |m| plots.extend(m.extras().graph.as_deref().map(|g| g.rect)));
        plots
    };
    let (laid, from_file) = (plots(&open), plots(&read));
    assert_eq!((laid.len(), from_file.len()), (1, 1));
    let (a, b) = (laid[0], from_file[0]);
    let far = [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].into_iter().map(f64::abs).fold(0.0, f64::max);
    assert!(far < 1e-6, "{a:?} {b:?}");
}

#[test]
fn a_symbol_pasted_twice_with_a_pattern_used_only_by_its_graph_design_is_added_once() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    let tile = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.pattern.make", &json!({"name": "Dots", "edit": false, "ids": [tile]})).unwrap();
    save_coin_design(&mut s);
    let id = graph(&mut s, "column");
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("graph.column", &json!({"design": "Coin"})).unwrap();
    // The design's fill changed since the graph was drawn, so only the design uses Dots.
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    std::sync::Arc::make_mut(&mut d.graph_designs[0].art).appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Dots"));
    let uses_pattern = |n: &vectorcraft_doc::Node, name: &str| {
        let mut found = false;
        n.walk(&mut |m| found |= vectorcraft_doc::pattern::uses_pattern(m, Some(name)));
        found
    };
    assert!(!uses_pattern(d.node(id).unwrap(), "Dots"));
    let design = d.graph_designs[0].art.clone();
    let saved = vectorcraft_format::base64_encode(&vectorcraft_format::save_file(d));
    let instance = s.execute("symbol.new", &json!({"name": "Chart", "ids": [id.0]})).unwrap()["id"].as_u64().unwrap();
    // The rectangle brings Dots along even when the destination keeps its own Coin design.
    let rect = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 30, "height": 30})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"ids": [rect], "swatch": "Dots"})).unwrap();
    s.execute("select.set", &json!({"ids": [instance, rect]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("edit.paste", &json!({})).unwrap();
    let check_paste = |s: &Session, pattern: &str| {
        let st = s.doc().unwrap();
        let selected = st.selection.objects.to_vec();
        assert_eq!(selected.len(), 2);
        assert!(selected.iter().any(|id| matches!(&st.doc.node(*id).unwrap().kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "Chart")));
        assert!(selected.iter().any(|id| {
            let n = st.doc.node(*id).unwrap();
            matches!(n.kind, NodeKind::Path { .. }) && uses_pattern(n, pattern)
        }));
    };
    check_paste(&s, "Dots");
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.symbols.len(), 1);
    assert!(d.pattern("Dots 2").is_none());
    assert!(!uses_pattern(&d.symbols[0].art, "Dots"), "pasting into the source keeps the graph's art");
    s.execute("document.open", &json!({"name": "other.vectorcraft", "dataBase64": saved})).unwrap();
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    assert!(crate::cmd::clipboard::resources::same_but_ids(std::slice::from_ref(&design), std::slice::from_ref(&d.graph_designs[0].art)));
    let pattern = d.patterns.iter_mut().find(|p| p.name == "Dots").unwrap();
    std::sync::Arc::make_mut(&mut pattern.art[0]).appearance.set_fill(Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0)));
    assert!(d.pattern("Dots 2").is_none());
    for _ in 0..2 {
        s.execute("edit.paste", &json!({})).unwrap();
        check_paste(&s, "Dots 2");
        let d = &s.doc().unwrap().doc;
        assert!(d.pattern("Dots 2").is_some());
        assert_eq!(d.patterns.iter().filter(|p| p.name.starts_with("Dots")).count(), 2);
        assert_eq!(d.graph_designs.len(), 1);
        assert!(uses_pattern(&d.graph_designs[0].art, "Dots"));
        let charts: Vec<_> = d.symbols.iter().filter(|x| x.name.starts_with("Chart")).collect();
        assert_eq!(charts.len(), 1);
        assert!(uses_pattern(&charts[0].art, "Dots"), "the graph was drawn with the document's design");
        assert!(!uses_pattern(&charts[0].art, "Dots 2"));
    }
}

#[test]
fn a_design_library_keeps_the_sources_color_for_a_default_swatch_name() {
    let mut src = Session::new();
    src.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    // A default swatch the source made global and gave another color, used by a design.
    let name = src.doc().unwrap().doc.swatches.iter().find(|w| !w.name.starts_with('[')).unwrap().name.clone();
    let mine = Paint::solid(vectorcraft_color::Color::rgb(0.1, 0.7, 0.3));
    let (n, p) = (name.clone(), mine.clone());
    src.edit("Change", move |d, _| {
        if let Some(w) = d.swatches.iter_mut().find(|w| w.name == n) {
            w.paint = p;
            w.global = true;
        }
        Ok(())
    })
    .unwrap();
    let r = src.execute("shape.rectangle", &json!({"x": 600, "y": 600, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    src.execute("paint.setFill", &json!({"swatch": name, "ids": [r]})).unwrap();
    src.execute("select.set", &json!({"ids": [r]})).unwrap();
    src.execute("graph.design", &json!({"new": "Green"})).unwrap();
    let lib = crate::cmd::clipboard::resources::graph_design_library(&src.doc().unwrap().doc).unwrap().unwrap();
    let named: Vec<_> = lib.swatches.iter().filter(|w| w.name == name).collect();
    assert_eq!(named.len(), 1, "one swatch named {name}");
    assert_eq!(named[0].paint, mine);
    // And one named like a swatch in a default group.
    let grouped = src.doc().unwrap().doc.swatch_groups.iter().flat_map(|g| g.swatches.iter()).next().unwrap().name.clone();
    let (n, p) = (grouped.clone(), mine.clone());
    src.edit("Change", move |d, _| {
        if let Some(w) = d.swatch_groups.iter_mut().flat_map(|g| g.swatches.iter_mut()).find(|w| w.name == n) {
            w.paint = p;
            w.global = true;
        }
        Ok(())
    })
    .unwrap();
    let r = src.execute("shape.rectangle", &json!({"x": 650, "y": 600, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    src.execute("paint.setFill", &json!({"swatch": grouped, "ids": [r]})).unwrap();
    src.execute("select.set", &json!({"ids": [r]})).unwrap();
    src.execute("graph.design", &json!({"new": "Grouped"})).unwrap();
    let lib = crate::cmd::clipboard::resources::graph_design_library(&src.doc().unwrap().doc).unwrap().unwrap();
    let all: Vec<_> = lib.swatches.iter().chain(lib.swatch_groups.iter().flat_map(|g| g.swatches.iter())).filter(|w| w.name == grouped).collect();
    assert_eq!(all.len(), 1, "one swatch named {grouped}");
}

#[test]
fn a_swatch_library_is_measured_before_it_is_read() {
    let len = |p: serde_json::Value| crate::cmd::swatchlib::library_len(&p, "swatch.library.load").unwrap();
    assert_eq!(len(json!({"data": "abcd"})), 4);
    let b64 = |n: usize| vectorcraft_format::base64_encode(&vec![7u8; n]);
    assert_eq!([3, 4, 5].map(|n| len(json!({"dataBase64": b64(n)}))), [3, 4, 5]);
    assert_eq!(len(json!({})), 0);
}

/// A swatch library longer than one chunk is refused before it is read when the free memory has no room
/// for it.
#[test]
fn a_swatch_library_file_without_the_memory_for_it_is_refused() {
    use crate::cmd::place::document::MAX_FILE;
    use vectorcraft_doc::source::{SPARE_MEMORY, SourceError, with_free};
    let dir = vectorcraft_testkit::TempDir::new("swatch-library-memory");
    let path = dir.join("big.gpl");
    // Only the length is set, so nothing is written.
    std::fs::File::create(&path).unwrap().set_len(MAX_FILE as u64 + 1).unwrap();
    let mut s = Session::new();
    let load = || s.execute("swatch.library.load", &json!({"path": path}));
    let e = with_free(Some(SPARE_MEMORY + MAX_FILE as u64), None, load).unwrap_err().to_string();
    assert!(e.contains(&SourceError::Memory.to_string()), "{e}");
}

#[test]
fn a_swatch_library_file_is_read_no_further_than_the_size_limit() {
    let dir = vectorcraft_testkit::TempDir::new("graph-design-library-bound");
    let path = dir.join("grown.gpl");
    std::fs::write(&path, [b'a'; 9]).unwrap();
    let mut s = Session::new();
    let p = json!({"path": path});
    let parsed = |_: vectorcraft_doc::source::Source<'_>, _: &str| Err(crate::EngineError::Other("parsed".into()));
    // A file that grew past the limit after the size check is refused when it is read.
    let e = s.swatch_libraries.load_within(&p, "swatch.library.load", Some(8), parsed).unwrap_err().to_string();
    assert!(e.contains("larger than"), "{e}");
    let e = s.swatch_libraries.load_within(&p, "swatch.library.load", Some(9), parsed).unwrap_err().to_string();
    assert!(e.contains("parsed"), "{e}");
}

#[test]
fn reading_the_head_of_a_swatch_library_file_stops_at_the_limit() {
    let dir = vectorcraft_testkit::TempDir::new("graph-design-library-head");
    let path = dir.join("long.gpl");
    std::fs::write(&path, vec![b'a'; 1 << 20]).unwrap();
    // The read the limit check relies on returns the bytes up to one past the limit, not the file.
    let head = crate::cmd::fileio::read_file_head(&path.to_string_lossy(), 9).unwrap();
    assert_eq!(head.len(), 9);
}

#[test]
fn designs_and_markers_survive_save_and_open() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    save_design(&mut s, "Pill");
    let id = graph(&mut s, "line");
    s.execute("graph.marker", &json!({"seriesIndexes": [0], "design": "Pill"})).unwrap();
    let dir = vectorcraft_testkit::TempDir::new("graph-designs");
    let path = dir.join("designs.vectorcraft");
    s.execute("document.save", &json!({"path": path})).unwrap();
    s.execute("document.open", &json!({"path": path})).unwrap();
    assert_eq!(s.execute("graph.design", &json!({})).unwrap()["designs"], json!(["Pill"]));
    assert_eq!(spec(&s, id).series_markers, [Some("Pill".to_string())]);
    assert!(serde_json::to_value(GraphSpec::default()).unwrap().get("seriesMarkers").is_none());
    // A design whose art has no area draws the default square.
    let g = GraphSpec { kind: GraphKind::Line, series_markers: vec![Some("Dot".into())], ..GraphSpec::default() };
    let mut d = vectorcraft_doc::Document::new(800.0, 800.0);
    let dot = vectorcraft_doc::Node::group(d.alloc_id(), vec![]);
    d.graph_designs.push(vectorcraft_doc::GraphDesign { name: "Dot".into(), art: std::sync::Arc::new(dot) });
    let art = super::generate(&mut d, &g);
    let s0 = art.iter().find(|n| n.extras().series_index == Some(0)).unwrap();
    let marks = s0.children().unwrap();
    assert!(marks.iter().all(|n| matches!(n.kind, NodeKind::Path { .. })));
    assert_eq!(marks.iter().filter(|n| sized(n, 5.0)).count(), 1, "a default square at the one data point");
}

/// Whether `n` is a square path `side` points across, drawn as the four corners of its bounds (a default point marker
/// is 5, a default legend swatch 8).
fn sized(n: &vectorcraft_doc::Node, side: f64) -> bool {
    let Some(b) = n.geometric_bounds() else { return false };
    let square = matches!(&n.kind, NodeKind::Path { path, .. } if *path == craft_geom::shapes::rectangle(b));
    square && (b.width() - side).abs() < 1e-6 && (b.height() - side).abs() < 1e-6
}

#[test]
fn designs_too_big_for_a_graph_are_refused_and_drawn_as_squares() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    // 1,500 objects at each of 200 points is past the budget.
    let ids: Vec<u64> = (0..1500)
        .map(|i| s.execute("shape.rectangle", &json!({"x": i % 40, "y": i / 40, "width": 1, "height": 1})).unwrap()["id"].as_u64().unwrap())
        .collect();
    s.execute("select.set", &json!({"ids": ids})).unwrap();
    s.execute("graph.design", &json!({"new": "Big"})).unwrap();
    let rows: Vec<Vec<f64>> = (0..200).map(|i| vec![i as f64]).collect();
    let id = NodeId(
        s.execute("graph.create", &json!({"type": "line", "x": 0, "y": 0, "width": 300, "height": 200, "rows": rows})).unwrap()["id"]
            .as_u64()
            .unwrap(),
    );
    assert!(s.execute("graph.marker", &json!({"id": id.0, "design": "Big"})).is_err());
    assert!(spec(&s, id).series_markers.is_empty());
    // A file asking for it anyway draws the default squares.
    let mut g = spec(&s, id);
    g.series_markers = vec![Some("Big".into())];
    let mut d = (*s.doc().unwrap().doc).clone();
    let art = super::generate(&mut d, &g);
    let s0 = art.iter().find(|n| n.extras().series_index == Some(0)).unwrap();
    let marks = s0.children().unwrap();
    assert!(marks.iter().all(|n| matches!(n.kind, NodeKind::Path { .. })));
    assert_eq!(marks.iter().filter(|n| sized(n, 5.0)).count(), 200, "a default square at each of the 200 points");
    let line = marks.iter().filter(|n| n.geometric_bounds().is_some_and(|b| b.width() > 100.0)).count();
    assert_eq!(line, 1, "the series line is drawn as well");
    // Too many objects for one design.
    let ids: Vec<u64> = (0..2001)
        .map(|i| s.execute("shape.rectangle", &json!({"x": i % 40, "y": i / 40, "width": 1, "height": 1})).unwrap()["id"].as_u64().unwrap())
        .collect();
    s.execute("select.set", &json!({"ids": ids})).unwrap();
    assert!(s.execute("graph.design", &json!({"new": "Huge"})).is_err());
}

fn near(a: craft_geom::Rect, b: [f64; 4]) -> bool {
    [a.x0 - b[0], a.y0 - b[1], a.x1 - b[2], a.y1 - b[3]].iter().all(|d| d.abs() < 1e-6)
}

#[test]
fn a_repeating_column_design_stacks_a_copy_per_ten_and_chops_or_scales_the_last() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    save_column_design(&mut s, "Coin", (10.0, 10.0, 4.0), false);
    let id = one_series(&mut s, "column", &[35.0]);
    let plain = series_parts(&s, id, 0)[0].geometric_bounds().unwrap();
    assert!(near(plain, [plain.x0, 160.0, plain.x1, 300.0]), "{plain:?}");
    s.execute("graph.column", &json!({"id": id.0, "design": "Coin", "columnType": "repeating", "each": 10})).unwrap();
    // 35 at 10 a copy: three copies of 40 points up from the zero line, and a fourth cut off at the value.
    let column = series_parts(&s, id, 0)[0].clone();
    let parts = column.children().unwrap();
    assert_eq!(parts.len(), 4, "3.5 designs");
    let at = |y0: f64, y1: f64| [plain.x0, y0, plain.x1, y1];
    let copies = frames(&column);
    assert!(near(copies[0], at(260.0, 300.0)) && near(copies[1], at(220.0, 260.0)) && near(copies[2], at(180.0, 220.0)), "{copies:?}");
    let NodeKind::Group { clip: true, children } = &parts[3].kind else { panic!("the last copy is clipped: {:?}", parts[3].kind) };
    assert!(near(frames(&parts[3])[0], at(140.0, 180.0)), "a whole copy");
    let (clip, copy) = (children[0].geometric_bounds().unwrap(), vectorcraft_render::painted_bounds(&s.doc().unwrap().doc, &children[1]).unwrap());
    assert_eq!(clip.y0, 160.0, "cut off at the value");
    // Its sides and its foot, strokes included, are not cut.
    assert!(clip.x0 <= copy.x0 && clip.x1 >= copy.x1 && clip.y1 >= copy.y1 && copy.x0 < plain.x0, "{clip:?} {copy:?}");
    // Nor is the brush art of a brushed path inside a group of the design.
    let mut d = vectorcraft_doc::Document::new(800.0, 800.0);
    let square = |x0: f64, x1: f64| craft_geom::shapes::rectangle(craft_geom::Rect::new(x0, 0.0, x1, 10.0));
    let frame = vectorcraft_doc::Node::path(d.alloc_id(), square(0.0, 10.0), vectorcraft_doc::Appearance::basic(Paint::None, Paint::None, 0.0));
    let mut look = vectorcraft_doc::Appearance::basic(Paint::None, Paint::solid(vectorcraft_color::Color::BLACK), 1.0);
    for item in &mut look.items {
        if let vectorcraft_doc::AppearanceItem::Stroke(st) = item {
            st.brush = Some("Wide".into());
        }
    }
    let brushed = vectorcraft_doc::Node::path(d.alloc_id(), square(4.0, 6.0), look);
    let inner = vectorcraft_doc::Node::group(d.alloc_id(), vec![std::sync::Arc::new(brushed)]);
    let art = vectorcraft_doc::Node::group(d.alloc_id(), vec![std::sync::Arc::new(frame), std::sync::Arc::new(inner)]);
    d.graph_designs.push(vectorcraft_doc::GraphDesign { name: "Brushed".into(), art: std::sync::Arc::new(art) });
    let options = ColumnDesign { design: "Brushed".into(), column_type: ColumnType::Repeating, ..ColumnDesign::default() };
    let g =
        GraphSpec { rows: vec![vec![35.0]], axis_min: Some(0.0), axis_max: Some(50.0), series_columns: vec![Some(options)], ..GraphSpec::default() };
    let out = super::generate(&mut d, &g);
    let column = out.iter().find(|n| n.extras().series_index == Some(0)).unwrap().children().unwrap()[0].clone();
    let last = column.children().unwrap().last().unwrap().clone();
    let NodeKind::Group { clip: true, children } = &last.kind else { panic!("the last copy is clipped: {:?}", last.kind) };
    let clip = children[0].geometric_bounds().unwrap();
    let mut reach = None;
    children[1].walk(&mut |n| {
        if vectorcraft_brush::has_brush(n) {
            reach = vectorcraft_render::painted_bounds(&d, n);
        }
    });
    let reach = reach.unwrap();
    assert!(clip.x0 <= reach.x0 && clip.x1 >= reach.x1 && clip.y1 >= reach.y1, "{clip:?} {reach:?}");
    // Scale: the last copy half as tall instead.
    s.execute("graph.column", &json!({"id": id.0, "design": "Coin", "fractions": "scale"})).unwrap();
    let column = series_parts(&s, id, 0)[0].clone();
    let copies = frames(&column);
    assert_eq!(copies.len(), 4);
    assert!(near(copies[3], at(160.0, 180.0)), "{copies:?}");
    let c = &spec(&s, id).series_columns[0];
    assert_eq!((c.as_ref().map(|c| (c.column_type, c.each, c.fractions))), Some((ColumnType::Repeating, 10.0, Fractions::Scale)));
    // A bar graph stacks them along its bars, and a negative value stacks them the other way from the zero line.
    let bars = one_series(&mut s, "bar", &[-15.0]);
    s.execute("graph.setType", &json!({"id": bars.0, "axisMin": -50, "axisMax": 50})).unwrap();
    s.execute("graph.column", &json!({"id": bars.0, "design": "Coin", "columnType": "repeating", "each": 10, "fractions": "scale"})).unwrap();
    let bar = series_parts(&s, bars, 0)[0].clone();
    let copies = frames(&bar);
    // The value axis runs from -50 to 50 over 300 points: 3 points a unit, the zero line at x = 250.
    let (zero, unit) = (250.0, 3.0);
    assert!((copies[0].x1 - zero).abs() < 1e-6 && (copies[0].width() - 10.0 * unit).abs() < 1e-6, "{copies:?}");
    assert!((copies[1].x1 - copies[0].x0).abs() < 1e-6 && (copies[1].width() - 5.0 * unit).abs() < 1e-6, "{copies:?}");
}

#[test]
fn graph_column_params_are_checked_and_designs_too_big_are_drawn_plain() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    save_column_design(&mut s, "Coin", (10.0, 10.0, 4.0), false);
    let id = one_series(&mut s, "column", &[35.0]);
    for p in [
        json!({"design": "Nope"}),
        json!({"design": 3}),
        json!({"design": "Coin", "columnType": "diagonal"}),
        json!({"design": "Coin", "each": 0}),
        json!({"design": "Coin", "each": -1}),
        json!({"design": "Coin", "each": "10"}),
        json!({"design": "Coin", "fractions": "round"}),
    ] {
        let mut p = p;
        p["id"] = json!(id.0);
        assert!(s.execute("graph.column", &p).is_err(), "{p}");
    }
    assert!(spec(&s, id).series_columns.is_empty());
    // 350,000 copies of a three-object design are past the budget: refused, and a file asking for it draws plain columns.
    let p = json!({"id": id.0, "design": "Coin", "columnType": "repeating", "each": 0.0001});
    assert!(s.execute("graph.column", &p).is_err());
    let mut g = spec(&s, id);
    let options = ColumnDesign { design: "Coin".into(), column_type: ColumnType::Repeating, each: 0.0001, fractions: Fractions::Chop };
    g.series_columns = vec![Some(options.clone())];
    let mut d = (*s.doc().unwrap().doc).clone();
    let art = super::generate(&mut d, &g);
    let s0 = art.iter().find(|n| n.extras().series_index == Some(0)).unwrap();
    let marks = s0.children().unwrap();
    assert!(marks.iter().all(|n| matches!(n.kind, NodeKind::Path { .. })));
    assert_eq!(marks.iter().filter(|n| sized(n, 8.0)).count(), 1, "a default square as the legend swatch");
    let columns: Vec<_> = marks.iter().filter(|n| !sized(n, 8.0)).collect();
    assert_eq!(columns.len(), 1, "one plain column for the one value");
    let bounds = columns[0].geometric_bounds();
    let height = bounds.map(|b| b.height());
    assert!(height.is_some_and(|h| (h - 140.0).abs() < 1e-6), "the column has the value's height: {height:?}");
    let rectangle = bounds.map(craft_geom::shapes::rectangle);
    assert!(matches!(&columns[0].kind, NodeKind::Path { path, .. } if Some(path) == rectangle.as_ref()), "the plain column is a rectangle");
    // Columns of 0 on a value axis from 10,000 to 10,001 run 2,000,000 points from the clamped zero line: a copy each
    // 0.1 is past the budget too.
    let far = one_series(&mut s, "column", &[0.0, 0.0]);
    s.execute("graph.setType", &json!({"id": far.0, "axisMin": 10_000, "axisMax": 10_001})).unwrap();
    assert!(s.execute("graph.column", &json!({"id": far.0, "design": "Coin", "columnType": "repeating", "each": 0.1})).is_err());
    assert!(spec(&s, far).series_columns.is_empty());
    // A file's unusable value per copy draws the design vertically scaled, and so does a copy longer than the canvas:
    // 35 at 1,000,000,000 a copy, 4,000,000,000 points a copy.
    for (each, fractions) in [(-1.0, Fractions::Chop), (1e9, Fractions::Scale), (1e9, Fractions::Chop)] {
        g.series_columns = vec![Some(ColumnDesign { each, fractions, ..options.clone() })];
        let art = super::generate(&mut d, &g);
        let s0 = art.iter().find(|n| n.extras().series_index == Some(0)).unwrap();
        let column = s0.children().unwrap()[0].clone();
        assert_eq!(frames(&column).len(), 1, "{each} {fractions:?}");
        assert!((frames(&column)[0].height() - 140.0).abs() < 1e-6, "{each} {fractions:?}");
        assert!(!matches!(column.children().unwrap()[0].kind, NodeKind::Group { clip: true, .. }), "{each} {fractions:?}: not clipped");
    }
}

#[test]
fn a_repeating_design_shows_its_totals_once_at_the_value_end_and_a_sliding_one_beside_its_part() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    let [above, below] = save_totals_design(&mut s, "Ballot", true);
    let id = one_series(&mut s, "column", &[35.0]);
    let plain = series_parts(&s, id, 0)[0].geometric_bounds().unwrap();
    s.execute("graph.column", &json!({"id": id.0, "design": "Ballot", "columnType": "repeating", "each": 10})).unwrap();
    let column = series_parts(&s, id, 0)[0].clone();
    let children = column.children().unwrap();
    // Three whole copies and the one cut off at the value, none with a total; then the two totals, not cut.
    assert_eq!(children.len(), 6, "{children:?}");
    assert!(matches!(children[3].kind, NodeKind::Group { clip: true, .. }), "the last copy is clipped");
    assert!(children[..4].iter().all(|c| texts_in(c) == ["Votes"]));
    // Set as in a whole copy that ends at the value: 40 points tall from y 160, as wide as the column.
    let sx = plain.width() / 10.0;
    let at = |p: craft_geom::Point| craft_geom::Point::new(plain.x0 + (p.x - 600.0) * sx, 160.0 + (p.y - 600.0) * 4.0);
    let totals = totals_of(&children[4..]);
    assert_eq!(totals.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>(), ["035.0", "35.00 and 35"]);
    assert!(close(totals[0].1, at(above)) && close(totals[1].1, at(below)), "{totals:?}");
    // Sliding: the total above the guide moves with the part kept in proportion at the value end, the one below the
    // design with the part stretched down to the zero line.
    s.execute("graph.column", &json!({"id": id.0, "design": "Ballot", "columnType": "sliding"})).unwrap();
    let column = series_parts(&s, id, 0)[0].clone();
    let children = column.children().unwrap();
    assert_eq!(children.len(), 4, "two halves and two totals: {children:?}");
    let k = (140.0 - 5.0 * sx) / 5.0;
    let totals = totals_of(&children[2..]);
    let kept = craft_geom::Point::new(plain.x0 + (above.x - 600.0) * sx, 160.0 + (above.y - 600.0) * sx);
    let stretched = craft_geom::Point::new(plain.x0 + (below.x - 600.0) * sx, 300.0 + (below.y - 610.0) * k);
    assert!(close(totals[0].1, kept) && close(totals[1].1, stretched), "{totals:?} {kept:?} {stretched:?}");
    // A total's pattern fill moves with it.
    let mut d = vectorcraft_doc::Document::new(800.0, 800.0);
    let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
    let frame = vectorcraft_doc::Node::path(d.alloc_id(), square, vectorcraft_doc::Appearance::basic(Paint::None, Paint::None, 0.0));
    let origin = craft_geom::Point::new(0.0, -2.0);
    let t = vectorcraft_doc::TextObject::point(origin, "%00", CharStyle::default());
    let mut total = vectorcraft_doc::Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    let dots = Paint::Pattern { pattern: "Dots".into(), xf: craft_geom::Affine::IDENTITY };
    total.appearance = vectorcraft_doc::Appearance::basic(dots, Paint::None, 0.0).into();
    let art = vectorcraft_doc::Node::group(d.alloc_id(), vec![std::sync::Arc::new(frame), std::sync::Arc::new(total)]);
    d.graph_designs.push(vectorcraft_doc::GraphDesign { name: "Dotted".into(), art: std::sync::Arc::new(art) });
    let options = ColumnDesign { design: "Dotted".into(), ..ColumnDesign::default() };
    let g =
        GraphSpec { rows: vec![vec![35.0]], axis_min: Some(0.0), axis_max: Some(50.0), series_columns: vec![Some(options)], ..GraphSpec::default() };
    let out = super::generate(&mut d, &g);
    let column = out.iter().find(|n| n.extras().series_index == Some(0)).unwrap().children().unwrap()[0].clone();
    let (text, at) = totals_of(&column.children().unwrap()[1..]).remove(0);
    assert_eq!(text, "35");
    let Paint::Pattern { xf, .. } = column.children().unwrap()[1].appearance.fill_paint() else { panic!("a pattern fill") };
    assert!((xf * origin - at).hypot() < 1e-6 && (at - origin).hypot() > 1.0, "{xf:?} {at:?}");
}

/// Fresh design tiles follow the graph's axes on either redraw path, including after a box-only turn.
#[test]
fn graph_design_patterns_follow_redrawn_art() {
    use craft_geom::{Affine, Point};
    use vectorcraft_doc::Appearance;

    let placements = |n: &vectorcraft_doc::Node| {
        let mut out = vec![];
        vectorcraft_doc::swatches::walk_with_masks(n, &mut |n| {
            for (paint, width) in [(n.appearance.fill_paint(), 0.0), (n.appearance.stroke_paint(), n.appearance.stroke_width())] {
                if let Paint::Pattern { xf, .. } = paint {
                    out.push(([xf * Point::ZERO, xf * Point::new(1.0, 0.0), xf * Point::new(0.0, 1.0)], width));
                }
            }
        });
        out
    };
    for kind in ["column", "line"] {
        for angle in [0, 30] {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
            let mark = NodeId(s.execute("shape.rectangle", &json!({"x": 600, "y": 600, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap());
            s.edit("Pattern design", |d, _| {
                let pattern = Paint::Pattern { pattern: "Dots".into(), xf: Affine::translate((3.0, 7.0)) };
                let appearance = Appearance::basic(pattern.clone(), pattern, 2.0);
                let shape = craft_geom::shapes::rectangle(craft_geom::Rect::new(600.0, 600.0, 610.0, 610.0));
                let held = vectorcraft_doc::Node::path(d.alloc_id(), shape.clone(), appearance.clone());
                let mut held = vectorcraft_doc::OpacityMask::new(held, true);
                held.linked = false;
                let mut moving = vectorcraft_doc::Node::path(d.alloc_id(), shape, appearance.clone());
                moving.extras_mut().mask = Some(Box::new(held));
                let n = d.node_mut(mark).unwrap();
                n.appearance = appearance.into();
                n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(moving, true)));
                Ok(())
            })
            .unwrap();
            s.execute("select.set", &json!({"ids": [mark.0]})).unwrap();
            s.execute("graph.design", &json!({"new": "Tiles"})).unwrap();
            let id = graph(&mut s, kind);
            let command = if kind == "column" { "graph.column" } else { "graph.marker" };
            s.execute(command, &json!({"id": id.0, "design": "Tiles"})).unwrap();
            s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
            // Rotate about the page origin to isolate the axes transform from design fitting.
            s.execute("object.rotate", &json!({"angle": angle, "origin": [0, 0], "patterns": true})).unwrap();
            s.execute("object.rotateBoundingBox", &json!({"angle": 20})).unwrap();
            let before = s.doc().unwrap().doc.node(id).unwrap().clone();
            let mut links = vec![];
            vectorcraft_doc::swatches::walk_with_masks(&before, &mut |n| {
                if let Some(mask) = &n.extras().mask {
                    links.push(mask.linked);
                }
            });
            assert!(links.contains(&true) && links.contains(&false), "linked and unlinked design masks survive generation");
            let expected = placements(&before);
            assert!(!expected.is_empty(), "{kind}: the design has pattern fills and strokes");
            // An invalid design is rejected without disturbing the existing placements.
            assert!(s.execute(command, &json!({"id": id.0, "design": "Missing"})).is_err());
            assert_eq!(placements(s.doc().unwrap().doc.node(id).unwrap()), expected);
            for detached in [false, true] {
                let mut d = (*s.doc().unwrap().doc).clone();
                let mut n = before.clone();
                if detached {
                    super::regenerate_detached(&mut d, &mut n);
                } else {
                    vectorcraft_graph::regenerate(&mut d, id, spec(&s, id)).unwrap();
                    n = d.node(id).unwrap().clone();
                }
                let actual = placements(&n);
                assert_eq!(actual.len(), expected.len());
                for ((was, weight), (now, drawn_weight)) in expected.iter().zip(&actual) {
                    assert!((weight - drawn_weight).abs() < 1e-6, "stroke weights stay fixed");
                    for (a, b) in was.iter().zip(now) {
                        assert!(a.distance(*b) < 1e-6, "{kind}, {angle} degrees, detached={detached}: {a:?} became {b:?}");
                    }
                }
            }
        }
    }
}

/// The unlinked opacity masks of a graph's design copies, and the masks inside their art, lie on
/// their objects when the design is fitted, the graph is transformed, and it is drawn again.
#[test]
fn unlinked_masks_of_graph_designs_follow_their_copies() {
    let check = masks_lie_on_their_objects;
    for kind in ["column", "line"] {
        let (mut s, id) = masked_design_graph(kind);
        check(s.doc().unwrap().doc.node(id).unwrap(), &format!("{kind}, fitted"));
        for (step, params) in
            [("object.move", json!({"dx": 25, "dy": -15})), ("object.scale", json!({"sx": 150, "sy": 80})), ("object.rotate", json!({"angle": 30}))]
        {
            s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
            s.execute(step, &params).unwrap();
            check(s.doc().unwrap().doc.node(id).unwrap(), &format!("{kind}, after {step}"));
        }
        let mut d = (*s.doc().unwrap().doc).clone();
        let mut detached = d.node(id).unwrap().clone();
        super::regenerate_detached(&mut d, &mut detached);
        check(&detached, &format!("{kind}, drawn again outside the layers"));
        s.execute("graph.setData", &json!({"id": id.0, "csv": ",2024,2025\nQ1,3,2\nQ2,5,4\nQ3,-1,6"})).unwrap();
        check(s.doc().unwrap().doc.node(id).unwrap(), &format!("{kind}, drawn again"));
    }
}

/// Rotate and Reset Bounding Box on a graph turn and square the boxes of its design copies' unlinked
/// masks, and of the masks inside their art, with the copies, and a redraw keeps them there. A copy
/// selected on its own, and copies outside a graph, leave them.
#[test]
fn the_boxes_of_unlinked_masks_of_graph_designs_turn_with_their_copies() {
    // The box angle of each masked object with that of its mask, and of every object in the graph.
    let angles = |n: &vectorcraft_doc::Node| {
        let (mut masked, mut all) = (vec![], vec![]);
        vectorcraft_doc::swatches::walk_with_masks(n, &mut |n| {
            all.push(n.bbox_angle);
            masked.extend(n.extras().mask.as_ref().map(|m| (n.bbox_angle, m.art.bbox_angle)));
        });
        assert!(!masked.is_empty(), "the copies keep their masks");
        (masked, all)
    };
    let stand_at = |n: &vectorcraft_doc::Node, angle: f64, when: &str| {
        let (masked, all) = angles(n);
        assert!(masked.iter().all(|(o, m)| (o - angle).abs() < 1e-6 && (m - angle).abs() < 1e-6), "{when}: {masked:?}, not {angle}");
        all
    };
    let turned = |all: &[f64]| all.iter().filter(|a| **a != 0.0).count();
    let node = |s: &Session, id: NodeId| s.doc().unwrap().doc.node(id).unwrap().clone();
    for kind in ["column", "line"] {
        let (mut s, id) = masked_design_graph(kind);
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.execute("object.rotate", &json!({"angle": 30})).unwrap();
        stand_at(&node(&s, id), 30.0, &format!("{kind}, rotated"));

        let out = s.execute("object.rotateBoundingBox", &json!({"angle": 20})).unwrap();
        let all = stand_at(&node(&s, id), 50.0, &format!("{kind}, box turned"));
        assert_eq!(out["changed"], json!(all.len()), "{kind}: every object's box turned");
        let mut d = (*s.doc().unwrap().doc).clone();
        let mut detached = node(&s, id);
        super::regenerate_detached(&mut d, &mut detached);
        stand_at(&detached, 50.0, &format!("{kind}, box turned and drawn again"));

        let out = s.execute("object.resetBoundingBox", &json!({})).unwrap();
        stand_at(&node(&s, id), 0.0, &format!("{kind}, reset"));
        assert_eq!(out["changed"], json!(turned(&all)), "{kind}: every turned box is squared");
        let mut detached = node(&s, id);
        super::regenerate_detached(&mut d, &mut detached);
        stand_at(&detached, 0.0, &format!("{kind}, reset and drawn again"));

        // A masked path of a copy, selected on its own.
        let mut copy = None;
        vectorcraft_doc::swatches::walk_with_masks(&node(&s, id), &mut |n| {
            if copy.is_none() && n.extras().mask.is_some() {
                copy = Some(n.id);
            }
        });
        let copy = copy.unwrap();
        s.execute("select.set", &json!({"ids": [copy.0]})).unwrap();
        assert_eq!(s.execute("object.rotateBoundingBox", &json!({"angle": 10})).unwrap()["changed"], 1);
        assert_eq!(angles(&node(&s, copy)).0[0], (10.0, 0.0), "{kind}: a copy on its own");
        assert_eq!(s.execute("object.resetBoundingBox", &json!({})).unwrap()["changed"], 1);

        s.edit("Plain group", |d, _| {
            d.node_mut(id).unwrap().extras_mut().graph = None;
            Ok(())
        })
        .unwrap();
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.execute("object.rotateBoundingBox", &json!({"angle": 15})).unwrap();
        let (masked, _) = angles(&node(&s, id));
        assert!(masked.iter().all(|(_, m)| *m == 0.0), "{kind}: masks outside a graph stay, {masked:?}");

        // Reset Bounding Box also squares the boxes that Free Distort of the graph turned.
        let (mut s, id) = masked_design_graph(kind);
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.execute("object.distort", &json!({"corners": [[100, 100], [380, 140], [400, 300], [90, 310]]})).unwrap();
        assert!(angles(&node(&s, id)).0.iter().any(|(_, m)| *m != 0.0), "{kind}: the warp turns the masks' boxes");
        s.execute("object.resetBoundingBox", &json!({})).unwrap();
        stand_at(&node(&s, id), 0.0, &format!("{kind}, distorted and reset"));
    }
}

/// Ordinary series and label patterns keep their page placement when a rotated graph redraws.
#[test]
fn a_pattern_placed_on_a_rotated_graphs_series_mark_stays_in_place() {
    let (mut s, id, _, _) = column_marks();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("object.rotate", &json!({"angle": 30})).unwrap();
    let mark = series(s.doc().unwrap().doc.node(id).unwrap(), 0).children().unwrap()[0].id;
    let label = text_id(&s, id, "Axes", "Q2");
    let expected = craft_geom::Affine::translate((150.0, 120.0));
    let pattern = Paint::Pattern { pattern: "Dots".into(), xf: expected };
    let before = s.doc().unwrap().doc.clone();
    s.edit("Pattern series", |d, _| {
        d.node_mut(mark).unwrap().appearance = vectorcraft_doc::Appearance::basic(pattern.clone(), pattern.clone(), 2.0).into();
        super::capture_series_top_paints(&before, d, &[(mark, true), (mark, false)]);
        d.node_mut(label).unwrap().appearance = vectorcraft_doc::Appearance::basic(pattern.clone(), pattern.clone(), 2.0).into();
        super::capture_label_rows(d, &[label]);
        Ok(())
    })
    .unwrap();
    // Ordinary series patterns are stored in page coordinates, independently of the graph's axes.
    let slot = &spec(&s, id).series_paints[0];
    assert_eq!(slot.fill.as_ref(), Some(&pattern));
    assert_eq!(slot.stroke.as_ref(), Some(&pattern));
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("object.rotate", &json!({"angle": 20, "patterns": false})).unwrap();
    s.execute("graph.setData", &json!({"id": id.0, "csv": ",2024,2025\nQ1,3,2\nQ2,5,4\nQ3,-1,6"})).unwrap();
    let n = &series(s.doc().unwrap().doc.node(id).unwrap(), 0).children().unwrap()[0];
    let label = text_id(&s, id, "Axes", "Q2");
    let label = s.doc().unwrap().doc.node(label).unwrap();
    for drawn in [n.appearance.fill_paint(), n.appearance.stroke_paint(), label.appearance.fill_paint(), label.appearance.stroke_paint()] {
        let Paint::Pattern { xf, .. } = drawn else { panic!("pattern paint was lost") };
        for p in [craft_geom::Point::ZERO, craft_geom::Point::new(1.0, 1.0)] {
            assert!((xf * p).distance(expected * p) < 1e-6, "the edited pattern stays in place");
        }
    }
}

/// Apply Nearest Swatch and the ink limit of Print Ink Fixes on a label are kept for its kind.
#[test]
fn nearest_swatch_and_ink_limit_on_a_label_are_kept_for_its_kind() {
    let cases = [
        ("addon.color.applyNearestSwatch", json!({"library": "web-safe-216"})),
        ("addon.color.printFixes", json!({"scope": "selection", "inkLimit": 200})),
    ];
    every_case(cases, |(cmd, params)| {
        let mut s = Session::new();
        // Print Ink Fixes works on CMYK documents.
        s.execute("file.new", &json!({"width": 800, "height": 800, "colorMode": "cmyk"})).unwrap();
        let id = graph(&mut s, "column");
        let v = text_id(&s, id, "Axes", "4");
        // A blue: a swatch of plain black is the labels' default color, which a redraw gives in the document's mode.
        s.execute("paint.setFill", &json!({"ids": [v.0], "color": {"c": 100, "m": 80, "y": 0, "k": 30}})).unwrap();
        let was = label_run_style(&s, id, "Axes", "4").fill;
        let mut p = params.clone();
        p["ids"] = json!([v.0]);
        s.execute(cmd, &p).unwrap();
        let now = label_run_style(&s, id, "Axes", "4").fill;
        assert_ne!(now, was, "{cmd} changes the fill");
        label_looks(&mut s, id);
        assert_eq!(label_run_style(&s, id, "Axes", "0").fill, now, "{cmd}");
    });
}

/// The default black legend fill of a graph that keeps its legend beside the marks stays the default through a color
/// mode change, so turning on Legends in Wedges later still draws the labels on dark wedges white.
#[test]
fn a_color_mode_change_keeps_the_default_legend_fill_of_other_graphs() {
    // A pie made here keeps its legend beside the pies.
    for kind in ["column", "pie"] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
        let id = make(&mut s, kind, ",a,b\nP1,1,2");
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.execute("text.setStyle", &json!({"size": 11})).unwrap();
        let black = Paint::solid(vectorcraft_color::Color::BLACK);
        let before = spec(&s, id).label_styles;
        assert_eq!(before.legend.as_ref().map(|st| st.fill.clone()), Some(black.clone()), "{kind}: {before:?}");
        s.execute("file.documentColorMode", &json!({"mode": "cmyk"})).unwrap();
        let after = spec(&s, id).label_styles;
        let ink = Paint::solid(super::default_series_color(0, ColorMode::Cmyk));
        assert_eq!(after.legend.as_ref().map(|st| st.fill.clone()), Some(ink), "{kind}: {after:?}");
        assert!(!after.legend_fill_set && !after.legend_fill_is_own(), "{kind}: still the default: {after:?}");
    }
}

/// The colors graph `id` draws: its art's visible fills and strokes and its labels' characters.
fn drawn_colors(s: &Session, id: NodeId) -> Vec<vectorcraft_color::Color> {
    let mut paints = vec![];
    s.doc().unwrap().doc.node(id).unwrap().walk(&mut |n| {
        paints.extend(n.appearance.items.iter().filter(|it| it.visible()).map(|it| it.paint().clone()));
        if let NodeKind::Text(t) = &n.kind {
            paints.extend(t.runs.iter().flat_map(|r| [r.style.fill.clone(), r.style.stroke.clone()]));
        }
    });
    paints.iter().filter_map(Paint::color).collect()
}

/// `c`'s black ink when it is a CMYK color without cyan, magenta and yellow.
fn black_ink(c: &vectorcraft_color::Color) -> Option<f32> {
    match *c {
        vectorcraft_color::Color::Cmyk { c: 0.0, m: 0.0, y: 0.0, k } => Some(k),
        _ => None,
    }
}

/// Every color a graph starts with (marks, the lines between them, axes, rings, labels, band outlines and drop shadows) is
/// black ink alone in a CMYK document and an RGB color in an RGB one.
#[test]
fn a_graph_starts_in_the_colors_of_the_documents_color_mode() {
    let types = ["column", "stackedColumn", "bar", "stackedBar", "line", "area", "scatter", "pie", "radar"];
    every_case(["cmyk", "rgb"].into_iter().flat_map(|mode| types.map(|ty| (mode, ty))), |(mode, ty)| {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 800, "height": 800, "colorMode": mode})).unwrap();
        let id = graph(&mut s, ty);
        s.execute("graph.setType", &json!({"id": id.0, "dropShadow": true, "filledLines": true, "legend": true})).unwrap();
        if *ty == "pie" {
            s.execute("graph.setType", &json!({"id": id.0, "pieLegend": "wedges"})).unwrap();
        }
        let colors = drawn_colors(&s, id);
        assert!(colors.len() > 6, "{colors:?}");
        if *mode == "rgb" {
            assert!(colors.iter().all(|c| matches!(c, vectorcraft_color::Color::Rgb { .. })), "{colors:?}");
            return;
        }
        assert!(colors.iter().all(|c| black_ink(c).is_some()), "{colors:?}");
        // The series differ: the first is solid black and the second is lighter.
        let marks = |i: u32| marks_of(&s, id, i).into_iter().flat_map(|m| [m.0, m.1]).filter_map(|p| black_ink(&p.color()?)).collect::<Vec<_>>();
        assert!(marks(0).contains(&1.0), "{:?}", marks(0));
        if *ty != "scatter" {
            assert!(marks(1).iter().any(|k| *k > 0.0 && *k < 1.0), "{:?}", marks(1));
        }
    });
}

/// A pie with Legends in Wedges that keeps a legend size, set in a CMYK document or before its document was converted to
/// CMYK, is drawn again in black ink alone: white without ink on the dark wedge and black on the light one. Setting the
/// size the labels have already changes nothing the graph keeps.
#[test]
fn a_kept_legend_size_draws_in_black_ink_in_a_cmyk_document() {
    every_case(["cmyk", "rgb"], |mode| {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 800, "height": 800, "colorMode": mode})).unwrap();
        let id = make(&mut s, "pie", ",a,b\nP1,1,2");
        s.execute("graph.setType", &json!({"id": id.0, "pieLegend": "wedges"})).unwrap();
        s.execute("text.setStyle", &json!({"ids": [text_id(&s, id, "Legend", "a").0], "size": 11})).unwrap();
        if *mode == "rgb" {
            s.execute("file.documentColorMode", &json!({"mode": "cmyk"})).unwrap();
        }
        let kept = spec(&s, id).label_styles;
        assert!(kept.legend.is_some(), "the size is kept");
        s.execute("text.setStyle", &json!({"ids": [text_id(&s, id, "Legend", "a").0], "size": 11})).unwrap();
        assert_eq!(spec(&s, id).label_styles, kept, "the size the labels have already");
        s.execute("graph.setData", &json!({"id": id.0, "rows": [[2, 1]]})).unwrap();
        let ink = |text: &str| label_run_style(&s, id, "Legend", text).fill.color().and_then(|c| black_ink(&c));
        let colors = drawn_colors(&s, id);
        assert_eq!((ink("a"), ink("b")), (Some(0.0), Some(1.0)), "{colors:?}");
        assert!(colors.len() > 4, "{colors:?}");
        assert!(colors.iter().all(|c| black_ink(c).is_some()), "{colors:?}");
    });
}

/// Value labels that keep a size and lines that keep a weight follow the color mode their document is converted to when
/// the graph is drawn again, as the ones that keep nothing do. A color given to them is converted instead, or stays as it
/// is when the colors are not converted (`convert` false).
#[test]
fn kept_sizes_and_weights_follow_a_color_mode_change() {
    every_case([("cmyk", "rgb", true), ("rgb", "cmyk", true), ("cmyk", "rgb", false), ("rgb", "cmyk", false)], |(from, to, convert)| {
        let change = json!({"mode": to, "convert": convert});
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 800, "height": 800, "colorMode": from})).unwrap();
        let id = graph(&mut s, "column");
        s.execute("text.setStyle", &json!({"ids": [text_id(&s, id, "Axes", "4").0], "size": 11})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [text_id(&s, id, "Axes", "Q1").0], "color": "#ff0000"})).unwrap();
        s.execute("stroke.set", &json!({"ids": [line_nodes(&s, id)[0].id.0], "weight": 2})).unwrap();
        let red = label_run_style(&s, id, "Axes", "Q1").fill.color();
        s.execute("file.documentColorMode", &change).unwrap();
        redrawn_line_looks(&mut s, id);
        let mode = if *to == "cmyk" { ColorMode::Cmyk } else { ColorMode::Rgb };
        let black = Some(super::default_series_color(0, mode));
        let value = label_run_style(&s, id, "Axes", "4");
        assert_eq!((value.size, value.fill.color()), (11.0, black));
        let lines: Vec<_> = line_nodes(&s, id).iter().map(|n| (n.appearance.stroke_width(), n.appearance.stroke_paint().color())).collect();
        assert!(lines.iter().all(|l| *l == (2.0, black)), "{lines:?}");
        let kept_red = label_run_style(&s, id, "Axes", "Q1").fill.color();
        assert_ne!(kept_red, black, "the red is kept");
        assert_eq!(kept_red == red, !convert, "{red:?} is {kept_red:?} now");
        // The first line of a line graph, which keeps its color with the weight.
        s.execute("file.new", &json!({"width": 800, "height": 800, "colorMode": from})).unwrap();
        let id = graph(&mut s, "line");
        let line = line_parts(&s, id).0.id;
        s.execute("stroke.set", &json!({"ids": [line.0], "weight": 3})).unwrap();
        s.execute("file.documentColorMode", &change).unwrap();
        s.execute("graph.setData", &json!({"id": id.0, "rows": [[2, 1], [3, 4]]})).unwrap();
        assert!(marks_of(&s, id, 0).iter().any(|(_, stroke, width)| (stroke.color(), *width) == (black, 3.0)), "the first series is black");
    });
}

/// The white lines between a pie's wedges that a series keeps with a weight are drawn without ink after a change to CMYK,
/// and black strokes set on two column series convert to one color.
#[test]
fn kept_series_strokes_follow_a_color_mode_change_by_graph_type() {
    let after = |ty: &str, cmd: &str, params: serde_json::Value| {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
        let id = make(&mut s, ty, ",a,b\nP1,1,2");
        for i in 0..2 {
            let mut p = params.clone();
            p["ids"] = json!([series_parts(&s, id, i)[0].id.0]);
            s.execute(cmd, &p).unwrap();
        }
        s.execute("file.documentColorMode", &json!({"mode": "cmyk"})).unwrap();
        s.execute("graph.setData", &json!({"id": id.0, "rows": [[2, 3]]})).unwrap();
        [0, 1].map(|i| marks_of(&s, id, i)[0].1.color())
    };
    let clear = Some(vectorcraft_color::Color::cmyk(0.0, 0.0, 0.0, 0.0));
    assert_eq!(after("pie", "stroke.set", json!({"weight": 2})), [clear, clear], "the lines between the wedges");
    let [first, second] = after("column", "paint.setStroke", json!({"color": "#000000"}));
    assert!(matches!(first, Some(vectorcraft_color::Color::Cmyk { .. })), "{first:?}");
    assert_eq!(first, second, "the same black on both series");
}

/// Labels that keep a size and lines that keep a weight, copied from a CMYK document into an RGB one, are drawn again in
/// RGB black there, as the ones that keep nothing are.
#[test]
fn kept_defaults_pasted_into_an_rgb_document_are_drawn_in_rgb() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 800, "colorMode": "cmyk"})).unwrap();
    let id = graph(&mut s, "column");
    s.execute("text.setStyle", &json!({"ids": [text_id(&s, id, "Axes", "4").0], "size": 11})).unwrap();
    s.execute("stroke.set", &json!({"ids": [line_nodes(&s, id)[0].id.0], "weight": 2})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    let pasted = NodeId(s.execute("edit.paste", &json!({})).unwrap()["ids"][0].as_u64().unwrap());
    redrawn_line_looks(&mut s, pasted);
    let black = Some(vectorcraft_color::Color::BLACK);
    let value = label_run_style(&s, pasted, "Axes", "4");
    assert_eq!((value.size, value.fill.color()), (11.0, black));
    assert!(line_nodes(&s, pasted).iter().all(|n| n.appearance.stroke_width() == 2.0 && n.appearance.stroke_paint().color() == black));
}

/// The gray a series of a line graph keeps with a weight becomes the RGB document's also when the first edit that draws
/// the pasted graph again gives it another type, whose default stroke is another color or none.
#[test]
fn a_kept_series_gray_is_drawn_in_rgb_when_the_pasted_graph_changes_type() {
    every_case(["column", "pie"], |ty| {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 800, "height": 800, "colorMode": "cmyk"})).unwrap();
        let id = graph(&mut s, "line");
        let line = line_parts(&s, id).0.id;
        s.execute("stroke.set", &json!({"ids": [line.0], "weight": 3})).unwrap();
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.execute("edit.copy", &json!({})).unwrap();
        s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
        let pasted = NodeId(s.execute("edit.paste", &json!({})).unwrap()["ids"][0].as_u64().unwrap());
        s.execute("graph.setType", &json!({"id": pasted.0, "type": ty})).unwrap();
        assert_eq!(spec(&s, pasted).series_paints[0].stroke, Some(Paint::solid(Color::BLACK)));
        assert!(drawn_colors(&s, pasted).iter().all(|c| matches!(c, Color::Rgb { .. })), "{:?}", drawn_colors(&s, pasted));
    });
}

/// Overprint Black on a category label that shows another black, of black ink alone or a rich one, than the solid black ink
/// its kind keeps leaves the kind without overprint: the graph draws that label in the kept black again.
#[test]
fn overprint_black_on_a_label_in_another_black_leaves_the_kept_one() {
    every_case([json!({"c": 0, "m": 0, "y": 0, "k": 90}), json!({"c": 20, "m": 0, "y": 0, "k": 90})], |other| {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 800, "height": 800, "colorMode": "cmyk"})).unwrap();
        let id = graph(&mut s, "column");
        for (label, color) in [("Q1", other.clone()), ("Q2", json!({"c": 0, "m": 0, "y": 0, "k": 100}))] {
            let on = text_id(&s, id, "Axes", label);
            s.execute("paint.setFill", &json!({"ids": [on.0], "color": color})).unwrap();
        }
        let on = text_id(&s, id, "Axes", "Q1");
        s.execute("edit.colors.overprintBlack", &json!({"ids": [on.0], "percentage": 85, "includeCmyBlacks": true})).unwrap();
        assert!(label_run_style(&s, id, "Axes", "Q1").overprint_fill, "the label itself");
        assert!(!spec(&s, id).label_styles.categories.is_some_and(|st| st.overprint_fill), "the kept black");
    });
}

/// A graph in the art of a symbol that comes into an RGB document from a CMYK one, by a paste or in a placed file, draws
/// the value labels that keep a size and the axis lines that keep a weight in RGB black once the symbol's graph is drawn
/// again, which adding the graph design it names does.
#[test]
fn kept_defaults_in_a_symbol_from_a_cmyk_document_are_drawn_in_rgb() {
    every_case(["edit.paste", "file.place"], |cmd| {
        let mut s = Session::new();
        let lib = load_coin_library(&mut s);
        s.execute("file.new", &json!({"width": 800, "height": 800, "colorMode": "cmyk"})).unwrap();
        save_design(&mut s, "Coin");
        let id = graph(&mut s, "column");
        s.execute("text.setStyle", &json!({"ids": [text_id(&s, id, "Axes", "4").0], "size": 11})).unwrap();
        s.execute("stroke.set", &json!({"ids": [line_nodes(&s, id)[0].id.0], "weight": 2})).unwrap();
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.execute("graph.column", &json!({"design": "Coin"})).unwrap();
        s.execute("graph.design", &json!({"delete": "Coin"})).unwrap();
        let instance = s.execute("symbol.new", &json!({"name": "Chart", "ids": [id.0]})).unwrap()["id"].as_u64().unwrap();
        let bytes = vectorcraft_format::save_file(&s.doc().unwrap().doc);
        s.execute("select.set", &json!({"ids": [instance]})).unwrap();
        s.execute("edit.copy", &json!({})).unwrap();
        s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
        let params = match *cmd {
            "file.place" => json!({"name": "chart.vectorcraft", "dataBase64": vectorcraft_format::base64_encode(&bytes)}),
            _ => json!({}),
        };
        s.execute(cmd, &params).unwrap();
        s.execute("graph.design", &json!({"library": lib, "add": "Coin"})).unwrap();

        let art = &s.doc().unwrap().doc.symbols.iter().find(|x| x.name == "Chart").expect("the symbol came in").art;
        let mut graphs = vec![];
        art.walk(&mut |m| {
            if m.extras().graph.is_some() {
                graphs.push(m.clone());
            }
        });
        assert!(paints_with_swatch(series(&graphs[0], 0), "Gold"), "drawn again with the library's design");
        let (mut values, mut lines) = (vec![], vec![]);
        for n in group(&graphs[0], "Axes").children().unwrap() {
            match &n.kind {
                NodeKind::Text(t) => values.extend(t.runs.iter().map(|r| &r.style).filter(|st| st.size == 11.0).map(|st| st.fill.color())),
                _ => lines.push((n.appearance.stroke_width(), n.appearance.stroke_paint().color())),
            }
        }
        assert!(values.len() > 1 && lines.len() > 1, "{values:?} {lines:?}");
        assert!(values.iter().all(|c| *c == Some(Color::BLACK)), "{values:?}");
        assert!(lines.iter().all(|l| *l == (2.0, Some(Color::BLACK))), "{lines:?}");
    });
}

/// A weight given to one axis line of a graph in a CMYK document is kept with the black ink the lines are drawn in, and
/// given back the default weight, the kind keeps nothing.
#[test]
fn a_weight_set_on_an_axis_line_keeps_its_black_ink() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 800, "colorMode": "cmyk"})).unwrap();
    let id = graph(&mut s, "column");
    let line = line_nodes(&s, id)[0].id;
    s.execute("stroke.set", &json!({"ids": [line.0], "weight": 2})).unwrap();
    redrawn_line_looks(&mut s, id);
    let lines: Vec<_> =
        line_nodes(&s, id).iter().map(|n| (n.appearance.stroke_paint().color().and_then(|c| black_ink(&c)), n.appearance.stroke_width())).collect();
    assert!(lines.iter().all(|l| *l == (Some(1.0), 2.0)), "{lines:?}");
    let line = line_nodes(&s, id)[0].id;
    s.execute("stroke.set", &json!({"ids": [line.0], "weight": 0.5})).unwrap();
    assert_eq!(spec(&s, id).label_styles.axis_rows, None, "the default line again");
}

/// Paste without Formatting into a CMYK document sets the labels of a graph from an RGB one in that document's defaults.
#[test]
fn labels_pasted_without_formatting_take_the_documents_black_ink() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    let id = make(&mut s, "pie", ",a,b\nP1,1,2");
    s.execute("graph.setType", &json!({"id": id.0, "pieLegend": "wedges"})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("file.new", &json!({"width": 800, "height": 800, "colorMode": "cmyk"})).unwrap();
    let pasted = NodeId(s.execute("edit.pasteWithoutFormatting", &json!({})).unwrap()["ids"][0].as_u64().unwrap());
    let ink = |text: &str| label_run_style(&s, pasted, "Legend", text).fill.color().and_then(|c| black_ink(&c));
    assert_eq!((ink("a"), ink("b")), (Some(0.0), Some(1.0)), "on the dark wedge and the light one");
}

/// Past the limit on wedge measurements, a legend label of a pie with Legends in Wedges takes the contrast most of the
/// wedges of its series show: dark when 2 of its 3 wedges are dark, light when 1 of its 3 is.
#[test]
fn past_the_wedge_limit_a_legend_label_takes_the_contrast_most_of_its_wedges_show() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    let id = make(&mut s, "pie", ",a,b\nP1,1,2\nP2,1,2\nP3,1,2");
    s.execute("graph.setType", &json!({"id": id.0, "pieLegend": "wedges"})).unwrap();
    // The first two wedges of series a are dark and the third light; only the first wedge of series b is dark.
    let wedge_ids = |s: &Session, index: u32| -> Vec<NodeId> {
        let n = s.doc().unwrap().doc.node(id).unwrap().clone();
        let mut ids = vec![];
        series(&n, index).walk(&mut |m| {
            if matches!(m.kind, NodeKind::Path { .. }) {
                ids.push(m.id);
            }
        });
        ids
    };
    let (a, b) = (wedge_ids(&s, 0), wedge_ids(&s, 1));
    assert_eq!((a.len(), b.len()), (3, 3), "one wedge of each series in each of the 3 pies");
    s.edit("shade", |d, _| {
        for (ids, darks) in [(&a, 2), (&b, 1)] {
            for (i, w) in ids.iter().enumerate() {
                let color = if i < darks { vectorcraft_color::Color::BLACK } else { vectorcraft_color::Color::WHITE };
                d.node_mut(*w).unwrap().appearance.set_fill(Paint::solid(color));
            }
        }
        Ok(())
    })
    .unwrap();
    let n = s.doc().unwrap().doc.node(id).unwrap().clone();
    let g = spec(&s, id);
    let label = |text: &str| -> Vec<NodeId> {
        group(&n, "Legend")
            .children()
            .unwrap()
            .iter()
            .filter(|c| matches!(&c.kind, NodeKind::Text(t) if t.plain_text() == text))
            .map(|c| c.id)
            .collect()
    };
    let (label_a, label_b) = (label("a"), label("b"));
    assert!(!label_a.is_empty() && !label_b.is_empty(), "the legend labels a and b");
    let measured = super::legend_on_dark(&n, &g);
    super::WEDGE_BUDGET.with(|b| b.set(0));
    let past = super::legend_on_dark(&n, &g);
    super::WEDGE_BUDGET.with(|b| b.set(1 << 20));
    let on_dark = |map: &std::collections::HashMap<NodeId, bool>, ids: &[NodeId]| -> Vec<bool> { ids.iter().map(|i| map[i]).collect() };
    assert!(on_dark(&measured, &label_a).contains(&false), "measured: a label of a sits on its light wedge: {measured:?}");
    assert_eq!((on_dark(&past, &label_a).len(), on_dark(&past, &label_b).len()), (3, 3), "a label of each series in each of the 3 pies");
    assert!(on_dark(&past, &label_a).iter().all(|d| *d), "past the limit: 2 of 3 dark gives dark: {past:?}");
    assert!(on_dark(&past, &label_b).iter().all(|d| !*d), "past the limit: 1 of 3 dark gives light: {past:?}");
}

#[test]
fn character_formats_are_kept_and_bigger_labels_space_out() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    let id = graph(&mut s, "column");
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("text.setFormat", &json!({"underline": true, "baselineShift": 1})).unwrap();
    let g = spec(&s, id);
    let st = g.label_styles.legend.unwrap();
    assert!(st.underline && (st.baseline_shift - 1.0).abs() < 1e-9);
    // 20 pt legend labels: the rows move apart so they don't overlap.
    s.execute("text.setStyle", &json!({"size": 20})).unwrap();
    s.execute("graph.setData", &json!({"id": id.0, "csv": ",a,b,c\nQ1,1,2,3"})).unwrap();
    let n = s.doc().unwrap().doc.node(id).unwrap().clone();
    let mut rows: Vec<_> = group(&n, "Legend").children().unwrap().iter().filter_map(|c| c.geometric_bounds()).collect();
    rows.sort_by(|a, b| a.y0.total_cmp(&b.y0));
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert!(rows.windows(2).all(|w| w[1].y0 >= w[0].y1 - 1e-6), "{rows:?}");
    // A file's absurd style is kept within the Character limits.
    let mut g = spec(&s, id);
    g.label_styles.values = Some(CharStyle { size: 1e300, tracking: f64::INFINITY, ..CharStyle::default() });
    let mut d = (*s.doc().unwrap().doc).clone();
    let art = super::generate(&mut d, &g);
    let axes = art.iter().find(|n| n.name.as_deref() == Some("Axes")).unwrap();
    for t in axes.children().unwrap() {
        if let NodeKind::Text(t) = &t.kind {
            assert!(t.runs[0].style.size <= 1296.0 && t.runs[0].style.tracking.is_finite());
        }
    }
}

/// An Eyedropper pick of paragraph attributes alone puts a label in the picked paragraph style with the character
/// attributes that style gives, and the graph keeps both for the labels of that kind.
#[test]
fn a_picked_paragraph_styles_characters_are_kept_when_the_graph_is_drawn_again() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    let id = graph(&mut s, "column");
    let source = s.execute("text.create", &json!({"x": 500, "y": 500, "text": "Source"})).unwrap()["id"].as_u64().unwrap();
    s.execute("paraStyle.new", &json!({"name": "Wide", "attrs": {}, "charAttrs": {"tracking": 40.0}})).unwrap();
    s.execute("paraStyle.apply", &json!({"name": "Wide", "id": source})).unwrap();
    let label = text_id(&s, id, "Axes", "4");
    // A style applied to the label alone, which the graph does not keep.
    s.execute("paraStyle.new", &json!({"name": "Body", "attrs": {}, "charAttrs": {"tracking": 10.0}})).unwrap();
    s.execute("paraStyle.apply", &json!({"name": "Body", "id": label.0})).unwrap();
    let picks = json!({"appearance": false, "character": false, "paragraph": true});
    s.execute("appearance.copyFrom", &json!({"source": source, "ids": [label.0], "apply": picks})).unwrap();
    s.execute("graph.setData", &json!({"id": id.0, "csv": ",2024,2025\nQ1,3,2\nQ2,5,4\nQ3,-1,6"})).unwrap();
    for (text, style, tracking) in [("4", Some("Wide"), 40.0), ("0", Some("Wide"), 40.0), ("Q1", None, 0.0)] {
        let label = text_id(&s, id, "Axes", text);
        let NodeKind::Text(t) = &s.doc().unwrap().doc.node(label).unwrap().kind else { panic!("not text") };
        assert_eq!((t.para.style_name.as_deref(), t.runs[0].style.tracking), (style, tracking), "{text}");
    }
}

/// Pie graphs with each legend, of one size or sized by their totals, or sorted, scatter graphs with
/// points joined by lines or by filled lines or not joined, and a line graph, saved as `.ai` in either
/// form, open again with their settings, without a warning about graphs, and take new data in place.
/// Stacked pies, pies with a Sort that doesn't show in their wedges, and pies moved since they were
/// drawn, are saved as their art, with the warning.
#[test]
fn drawn_pie_scatter_and_line_graphs_saved_as_ai_open_with_their_settings() {
    let dir = vectorcraft_testkit::temp_dir("graph-ai-pie-scatter");
    let cases = [
        ("pie", json!({"pieLegend": "standard"}), true),
        ("pie", json!({"pieLegend": "wedges"}), true),
        ("pie", json!({"pieLegend": "none"}), true),
        ("pie", json!({"piePosition": "ratio"}), true),
        ("pie", json!({"piePosition": "stacked"}), false),
        ("pie", json!({"pieSort": "all"}), true),
        // In the first row's order, the wedges of these pies are in the table's order.
        ("pie", json!({"pieSort": "first"}), false),
        ("scatter", json!({"connectPoints": true}), true),
        ("scatter", json!({"connectPoints": false}), true),
        ("scatter", json!({"filledLines": true, "lineWidth": 8.0}), true),
        ("line", json!({"connectPoints": true}), true),
    ];
    for (i, (ty, options, live)) in cases.into_iter().enumerate() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
        let csv = ",2024,2025\nQ1,3,2\nQ2,5,4\nQ3,1,6";
        let id = s.execute("graph.create", &json!({"type": ty, "x": 100, "y": 100, "width": 300, "height": 200, "csv": csv})).unwrap()["id"]
            .as_u64()
            .unwrap();
        let mut params = options.clone();
        params["id"] = json!(id);
        s.execute("graph.setType", &params).unwrap();
        let written = spec(&s, NodeId(id));
        for (name, version) in [("v7.ai", Some("7")), ("pdf.ai", None)] {
            let path = dir.join(format!("{i}-{name}"));
            let mut p = json!({"path": path, "format": "ai"});
            if let Some(v) = version {
                p["aiVersion"] = json!(v);
            }
            let r = s.execute("file.saveAs", &p).unwrap();
            let notes = r["warnings"].as_array().cloned().unwrap_or_default();
            let warned = notes.iter().any(|w| w.as_str().is_some_and(|w| w.starts_with("graphs are written as their art")));
            assert_eq!(warned, !live, "{ty} {options} {name}: {r}");
            let mut again = Session::new();
            again.execute("document.open", &json!({"path": path})).unwrap();
            let mut found = vec![];
            again.doc().unwrap().doc.walk(|n| found.extend(n.extras().graph.is_some().then_some(n.id)));
            assert_eq!(found.len(), usize::from(live), "{ty} {options} {name}");
            let Some(&gid) = found.first() else { continue };
            let g = spec(&again, gid);
            let settings = |g: &GraphSpec| {
                let lines = (g.connect_points, g.filled_lines, g.line_width);
                (g.kind, g.legend, g.pie_legend_in_wedges, g.pie_position, g.pie_sort, lines, g.series.clone(), g.cells())
            };
            assert_eq!(settings(&g), settings(&written), "{ty} {options} {name}");
            again.execute("select.set", &json!({"ids": [gid.0]})).unwrap();
            again.execute("graph.setData", &json!({"id": gid.0, "csv": ",2024,2025\nQ1,8,1\nQ2,2,7"})).unwrap();
            let after = spec(&again, gid);
            assert_eq!((after.kind, after.rows.as_slice()), (written.kind, &[vec![8.0, 1.0], vec![2.0, 7.0]][..]), "{ty} {options} {name}");
            assert!((after.rect.width() - written.rect.width()).abs() < 0.01, "{ty} {options} {name}: {:?}", after.rect);
            if ty != "pie" && g.connect_points && !g.filled_lines {
                // Drawn again, each series has its 1 pt line in its default color, and markers without a stroke.
                for series in 0..if ty == "line" { 2 } else { 1 } {
                    let (lines, marks): (Vec<_>, Vec<_>) =
                        series_parts(&again, gid, series).into_iter().partition(|p| p.appearance.fill_paint().is_none());
                    assert_eq!(lines.len(), 1, "{ty} {name}: series {series}");
                    let color = super::default_series_color(series as usize, again.doc().unwrap().doc.color_mode);
                    assert_eq!(lines[0].appearance.stroke_paint().color(), Some(color), "{ty} {name}");
                    assert_eq!(lines[0].appearance.stroke_width(), 1.0, "{ty} {name}: series {series}");
                    // Two data points and the legend swatch.
                    assert_eq!(marks.len(), 3, "{ty} {name}: series {series}");
                    for mark in &marks {
                        assert!(mark.appearance.stroke_paint().is_none(), "{ty} {name}: series {series}: {:?}", mark.appearance);
                    }
                }
            }
        }
    }
    // A pie graph moved since it was drawn: its records would give the plot where it was.
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    let pie = json!({"type": "pie", "x": 100, "y": 100, "width": 300, "height": 200, "csv": ",2024,2025\nQ1,3,2"});
    let id = s.execute("graph.create", &pie).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("object.move", &json!({"dx": 20, "dy": 0})).unwrap();
    let r = s.execute("file.saveAs", &json!({"path": dir.join("moved.ai"), "format": "ai", "aiVersion": "7"})).unwrap();
    let notes = r["warnings"].as_array().cloned().unwrap_or_default();
    assert!(notes.iter().any(|w| w.as_str().is_some_and(|w| w.starts_with("graphs are written as their art"))), "{r}");
}

/// A graph the graph tools draw, of each type, saved as `.ai` in either form, opens again as the same
/// graph exactly when the save gives no warning about graphs; column, stacked column, line, area,
/// scatter and pie graphs do.
#[test]
fn a_drawn_graph_saved_as_ai_opens_as_a_graph_unless_the_save_warns() {
    let dir = vectorcraft_testkit::temp_dir("graph-ai-save");
    let mut live = vec![];
    for ty in ["column", "stackedColumn", "bar", "stackedBar", "line", "area", "scatter", "pie", "radar"] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
        let csv = ",2024,2025\nQ1,3,2\nQ2,5,4\nQ3,1,6";
        let id = s.execute("graph.create", &json!({"type": ty, "x": 100, "y": 100, "width": 300, "height": 200, "csv": csv})).unwrap()["id"]
            .as_u64()
            .unwrap();
        let written = spec(&s, NodeId(id));
        for (name, version) in [("v7.ai", Some("7")), ("pdf.ai", None)] {
            let path = dir.join(format!("{ty}-{name}"));
            let mut p = json!({"path": path, "format": "ai"});
            if let Some(v) = version {
                p["aiVersion"] = json!(v);
            }
            let r = s.execute("file.saveAs", &p).unwrap();
            let notes = r["warnings"].as_array().cloned().unwrap_or_default();
            let warned = notes.iter().any(|w| w.as_str().is_some_and(|w| w.starts_with("graphs are written as their art")));
            let mut again = Session::new();
            again.execute("document.open", &json!({"path": path})).unwrap();
            let mut graphs = vec![];
            again.doc().unwrap().doc.walk(|n| graphs.extend(n.extras().graph.as_deref().cloned()));
            assert_eq!(graphs.len(), usize::from(!warned), "{ty} {name}: {r}");
            if let Some(g) = graphs.first() {
                assert_eq!((g.kind, g.cells()), (written.kind, written.cells()), "{ty} {name}");
                assert_eq!((g.series.as_slice(), g.categories.as_slice()), (&written.series[..], &written.categories[..]), "{ty} {name}");
                live.push(format!("{ty} {name}"));
            }
        }
    }
    for ty in ["column", "stackedColumn", "line", "area", "scatter", "pie"] {
        assert!(live.contains(&format!("{ty} v7.ai")) && live.contains(&format!("{ty} pdf.ai")), "{ty}: {live:?}");
    }
}

/// Graphs drawn with column designs of each type and with marker designs, saved as `.ai` in either form,
/// open again with their designs and the options of each series, without a warning about graphs. New data
/// then draws the same copies as in the document that was saved.
#[test]
fn graphs_drawn_with_designs_saved_as_ai_draw_them_again() {
    let dir = vectorcraft_testkit::temp_dir("graph-ai-designs");
    let column = |ty: &str, options: serde_json::Value| (ty.to_string(), "graph.column", options);
    let cases = [
        column("column", json!({"columnType": "vertical"})),
        column("stackedColumn", json!({"columnType": "uniform"})),
        column("column", json!({"columnType": "repeating", "each": 2, "fractions": "chop"})),
        column("column", json!({"columnType": "repeating", "each": 0.75, "fractions": "scale"})),
        column("column", json!({"columnType": "sliding", "seriesIndexes": [1]})),
        ("line".to_string(), "graph.marker", json!({})),
        ("scatter".to_string(), "graph.marker", json!({})),
    ];
    // The bounds of the copies of designs in graph `id`.
    let copies = |s: &Session, id: NodeId| {
        let mut out = vec![];
        s.doc().unwrap().doc.node(id).unwrap().walk(&mut |n| {
            if n.extras().graph_design_art {
                out.push(n.geometric_bounds().unwrap());
            }
        });
        out
    };
    let data = |s: &mut Session, id: NodeId| {
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.execute("graph.setData", &json!({"id": id.0, "csv": ",2024,2025\nQ1,4,1\nQ2,2,7"})).unwrap();
    };
    for (i, (ty, command, options)) in cases.into_iter().enumerate() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
        save_design(&mut s, "Square");
        let csv = ",2024,2025\nQ1,3,2\nQ2,5,4\nQ3,1,6";
        let id = s.execute("graph.create", &json!({"type": ty, "x": 100, "y": 100, "width": 300, "height": 200, "csv": csv})).unwrap()["id"]
            .as_u64()
            .unwrap();
        let id = NodeId(id);
        let mut params = options.clone();
        params["id"] = json!(id.0);
        params["design"] = json!("Square");
        s.execute(command, &params).unwrap();
        let written = spec(&s, id);
        let mut opened = vec![];
        for (name, version) in [("v7.ai", Some("7")), ("pdf.ai", None)] {
            let path = dir.join(format!("{i}-{name}"));
            let mut p = json!({"path": path, "format": "ai"});
            if let Some(v) = version {
                p["aiVersion"] = json!(v);
            }
            let r = s.execute("file.saveAs", &p).unwrap();
            let notes = r["warnings"].as_array().cloned().unwrap_or_default();
            assert!(
                !notes.iter().any(|w| w.as_str().is_some_and(|w| w.starts_with("graphs are written as their art"))),
                "{ty} {options} {name}: {r}"
            );
            let mut again = Session::new();
            again.execute("document.open", &json!({"path": path})).unwrap();
            let mut found = vec![];
            again.doc().unwrap().doc.walk(|n| found.extend(n.extras().graph.is_some().then_some(n.id)));
            assert_eq!(found.len(), 1, "{ty} {options} {name}");
            let g = spec(&again, found[0]);
            assert_eq!((&g.series_columns, &g.series_markers), (&written.series_columns, &written.series_markers), "{ty} {options} {name}");
            let d = &again.doc().unwrap().doc;
            assert_eq!(d.graph_designs.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["Square"], "{ty} {options} {name}");
            data(&mut again, found[0]);
            opened.push((name, copies(&again, found[0])));
        }
        data(&mut s, id);
        let want = copies(&s, id);
        assert!(want.len() >= 3, "{ty} {options}: a copy for each value and the swatch: {want:?}");
        for (name, got) in opened {
            assert_eq!(got.len(), want.len(), "{ty} {options} {name}");
            for (a, b) in got.iter().zip(&want) {
                let apart = (a.x0 - b.x0).abs().max((a.y0 - b.y0).abs()).max((a.x1 - b.x1).abs()).max((a.y1 - b.y1).abs());
                assert!(apart < 0.05, "{ty} {options} {name}: {a:?}, not {b:?}");
            }
        }
    }
}

/// Graphs the graph tools draw with a series of another type, one series or all on the right axis, the value axis on the
/// right or on both sides, and painted axis lines, saved as `.ai` in either form, open again as the same graphs without a
/// warning about graphs. New data then draws as many marks for each series, and as many axis lines with the same stroke,
/// as in the document that was saved.
#[test]
fn drawn_graphs_with_customized_series_and_axes_saved_as_ai_open_with_them() {
    let dir = vectorcraft_testkit::temp_dir("graph-ai-customized");
    let line = json!({"seriesIndexes": [1], "type": "line"});
    let right = json!({"seriesIndexes": [1], "valueAxis": "right"});
    let both = json!({"valueAxis": "both", "separateScales": true});
    // The two axes have different numbers of divisions, so the count of tick marks tells which scale is shown.
    let values = json!({
        "ticks": 4, "axisMin": 0, "axisMax": 800, "tickMarks": 2, "suffix": " l",
        "rightTicks": 7, "rightAxisMin": 0, "rightAxisMax": 1400, "rightPrefix": "r ",
    });
    let cases = [
        ("a line", "column", vec![line.clone()], false),
        ("a filled line", "stackedColumn", vec![line.clone(), json!({"filledLines": true, "lineWidth": 8.0})], false),
        ("a column in an area graph", "area", vec![json!({"seriesIndexes": [0], "type": "column"})], false),
        ("the right axis", "column", vec![right.clone(), both.clone()], false),
        ("a line on the right axis with painted axis lines", "column", vec![line, right, both.clone()], true),
        ("painted axis lines", "line", vec![], true),
        ("the value axis on the right", "column", vec![json!({"valueAxis": "right"})], false),
        ("the value axis on the right with its values and painted axis lines", "column", vec![json!({"valueAxis": "right"}), values.clone()], true),
        ("the value axis on both sides", "area", vec![json!({"valueAxis": "both"})], false),
        (
            "the value axis on both sides with its values and painted axis lines",
            "stackedColumn",
            vec![json!({"valueAxis": "both"}), values.clone()],
            true,
        ),
        ("every series on the right axis", "column", vec![json!({"seriesIndexes": [0, 1], "valueAxis": "right"}), both, values], false),
    ];
    for (i, (what, ty, options, painted)) in cases.into_iter().enumerate() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
        let csv = ",2024,2025\nQ1,3,200\nQ2,5,400\nQ3,1,600";
        let id = s.execute("graph.create", &json!({"type": ty, "x": 100, "y": 100, "width": 300, "height": 200, "csv": csv})).unwrap()["id"]
            .as_u64()
            .unwrap();
        let id = NodeId(id);
        for mut options in options {
            options["id"] = json!(id.0);
            s.execute("graph.setType", &options).unwrap_or_else(|e| panic!("{what}: {options}: {e}"));
        }
        if painted {
            let lines: Vec<u64> = line_nodes(&s, id).iter().map(|n| n.id.0).collect();
            s.execute("paint.setStroke", &json!({"ids": lines, "color": "#0000ff"})).unwrap();
        }
        let written = spec(&s, id);
        assert_eq!(written.label_styles.axis_rows.is_some(), painted, "{what}");
        let customized = written.series_kinds.len() + written.right_series.len() > 0;
        assert!(ty == "line" || customized || written.value_axis != vectorcraft_doc::ValueAxisSide::Left, "{what}: a customized series or axis");
        let axes = |g: &GraphSpec| {
            let rows = g.label_styles.axis_rows.clone().map(|r| r.paint);
            rows.map(|p| (p.stroke.and_then(|p| p.color()).map(|c| c.to_hex()), p.stroke_width))
        };
        let series = |g: &GraphSpec| {
            let kinds = [g.series_kind(0), g.series_kind(1)];
            let scales = [(g.ticks, g.axis_min, g.axis_max, g.tick_marks), (g.right_ticks, g.right_axis_min, g.right_axis_max, g.right_tick_marks)];
            let text = [&g.prefix, &g.suffix, &g.right_prefix, &g.right_suffix].map(String::clone);
            (g.kind, kinds, g.filled_lines, g.line_width, g.value_axis, g.separate_scales, g.right_series.clone(), scales, text)
        };
        // Each series' marks and the axis lines after new data.
        let redraw = |s: &mut Session, id: NodeId| {
            s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
            s.execute("graph.setData", &json!({"id": id.0, "csv": ",2024,2025\nQ1,4,100\nQ2,2,700"})).unwrap();
            let looks = line_nodes(s, id).iter().map(line_look).collect::<Vec<_>>();
            (marks_of(s, id, 0).len(), marks_of(s, id, 1).len(), looks)
        };
        let mut opened = vec![];
        for (name, version) in [("v7.ai", Some("7")), ("pdf.ai", None)] {
            let path = dir.join(format!("{i}-{name}"));
            let mut p = json!({"path": path, "format": "ai"});
            if let Some(v) = version {
                p["aiVersion"] = json!(v);
            }
            let r = s.execute("file.saveAs", &p).unwrap();
            let notes = r["warnings"].as_array().cloned().unwrap_or_default();
            assert!(!notes.iter().any(|w| w.as_str().is_some_and(|w| w.starts_with("graphs are written as their art"))), "{what} {name}: {r}");
            let mut again = Session::new();
            again.execute("document.open", &json!({"path": path})).unwrap();
            let mut found = vec![];
            again.doc().unwrap().doc.walk(|n| found.extend(n.extras().graph.is_some().then_some(n.id)));
            assert_eq!(found.len(), 1, "{what} {name}");
            let g = spec(&again, found[0]);
            assert_eq!((series(&g), axes(&g)), (series(&written), axes(&written)), "{what} {name}");
            opened.push((name, redraw(&mut again, found[0])));
        }
        let want = redraw(&mut s, id);
        for (name, got) in opened {
            assert_eq!(got, want, "{what} {name}");
        }
    }
}

/// Graphs whose labels are set in 12 pt with tracking, the legend in 7 pt red, saved as `.ai` in either form, open
/// again as graphs that keep a character style for each kind of label they draw. New data then draws the labels in
/// the same styles as in the document that was saved.
#[test]
fn graphs_with_label_styles_saved_as_ai_draw_their_labels_in_them_again() {
    let dir = vectorcraft_testkit::temp_dir("graph-ai-labels");
    let labels = |s: &Session, id: NodeId| {
        let mut out = vec![];
        s.doc().unwrap().doc.node(id).unwrap().walk(&mut |n| {
            if let NodeKind::Text(t) = &n.kind {
                out.push((n.id, t.plain_text(), t.runs[0].style.clone()));
            }
        });
        out
    };
    let looks = |s: &Session, id: NodeId| {
        let look = |(_, text, st): (NodeId, String, CharStyle)| (text, st.size, st.tracking, st.fill.color().map(|c| c.to_hex()));
        labels(s, id).into_iter().map(look).collect::<Vec<_>>()
    };
    // Whether the graph keeps a style for its values, its categories and its legend.
    let cases = [("column", [true; 3]), ("pie", [false, true, true]), ("scatter", [true, false, true])];
    for (ty, kinds) in cases {
        let kept = |g: &GraphSpec| [&g.label_styles.values, &g.label_styles.categories, &g.label_styles.legend].map(Option::is_some);
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
        let csv = ",2024,2025\nQ1,3,2\nQ2,5,4\nQ3,1,6";
        let id = s.execute("graph.create", &json!({"type": ty, "x": 100, "y": 100, "width": 300, "height": 200, "csv": csv})).unwrap()["id"]
            .as_u64()
            .unwrap();
        let id = NodeId(id);
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.execute("text.setStyle", &json!({"size": 12, "tracking": 50})).unwrap();
        let legend: Vec<u64> = labels(&s, id).iter().filter(|(_, text, _)| text.starts_with("202")).map(|(id, ..)| id.0).collect();
        assert!(!legend.is_empty(), "{ty}: a legend");
        s.execute("select.set", &json!({"ids": legend})).unwrap();
        s.execute("text.setStyle", &json!({"size": 7, "fill": "#ff0000"})).unwrap();
        assert_eq!(kept(&spec(&s, id)), kinds, "{ty}");
        let redraw = |s: &mut Session, id: NodeId| {
            s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
            s.execute("graph.setData", &json!({"id": id.0, "csv": ",2024,2025\nQ1,4,1\nQ2,2,7"})).unwrap();
            looks(s, id)
        };
        let mut opened = vec![];
        for (name, version) in [("v7.ai", Some("7")), ("pdf.ai", None)] {
            let path = dir.join(format!("{ty}-{name}"));
            let mut p = json!({"path": path, "format": "ai"});
            if let Some(v) = version {
                p["aiVersion"] = json!(v);
            }
            let r = s.execute("file.saveAs", &p).unwrap();
            let notes = r["warnings"].as_array().cloned().unwrap_or_default();
            assert!(!notes.iter().any(|w| w.as_str().is_some_and(|w| w.starts_with("graphs are written as their art"))), "{ty} {name}: {r}");
            let mut again = Session::new();
            again.execute("document.open", &json!({"path": path})).unwrap();
            let mut found = vec![];
            again.doc().unwrap().doc.walk(|n| found.extend(n.extras().graph.is_some().then_some(n.id)));
            assert_eq!(found.len(), 1, "{ty} {name}");
            assert_eq!(kept(&spec(&again, found[0])), kinds, "{ty} {name}");
            opened.push((name, redraw(&mut again, found[0])));
        }
        let want = redraw(&mut s, id);
        let red = Some("#ff0000".to_string());
        let has = |size: f64, fill: Option<&String>| want.iter().any(|(_, s, _, f)| *s == size && fill.is_none_or(|fill| f.as_ref() == Some(fill)));
        assert!(has(12.0, None) && has(7.0, red.as_ref()), "{ty}: {want:?}");
        for (name, got) in opened {
            assert_eq!(got, want, "{ty} {name}");
        }
    }
}

/// Whether the fill and the stroke of each of `marks` overprint; one it does not have counts as knocking out.
fn overprints<'a>(marks: impl IntoIterator<Item = &'a vectorcraft_doc::Node>) -> Vec<(bool, bool)> {
    let on = |m: &vectorcraft_doc::Node, fill: bool| m.appearance.items.iter().any(|it| it.is_fill() == fill && it.overprint());
    marks.into_iter().map(|m| (on(m, true), on(m, false))).collect()
}

/// A column graph of three categories and two series in a CMYK document, the first column of series 0 black with a red 2 pt
/// stroke. Returns the graph and that column.
fn black_columns() -> (Session, NodeId, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 800, "colorMode": "cmyk"})).unwrap();
    let id = make(&mut s, "column", ",2024,2025\nQ1,3,2\nQ2,5,4\nQ3,1,6");
    let mark = series_parts(&s, id, 0)[0].id;
    s.execute("paint.setFill", &json!({"ids": [mark.0], "color": {"c": 0, "m": 0, "y": 0, "k": 100}})).unwrap();
    let row = top_row(&s, mark, false);
    s.execute("appearance.setItem", &json!({"ids": [mark.0], "index": row, "color": "#ff0000", "weight": 2})).unwrap();
    (s, id, mark)
}

/// The overprint the graph keeps for the fill and stroke of series `i`.
fn kept_overprint(s: &Session, id: NodeId, i: usize) -> (bool, bool) {
    spec(s, id).series_paints.get(i).map_or((false, false), |p| (p.fill_overprint, p.stroke_overprint))
}

/// The graphs of the open document.
fn graph_ids(s: &Session) -> Vec<NodeId> {
    let mut ids = vec![];
    s.doc().unwrap().doc.walk(|n| ids.extend(n.extras().graph.is_some().then_some(n.id)));
    ids
}

/// Overprint set on one column of a series by each command that can set it is kept by the graph as one undo step, and every
/// mark of that series, the legend swatch included, has it after a data change, a type change and a change of a graph
/// setting. The other series does not.
#[test]
fn a_series_keeps_the_overprint_each_command_sets_on_a_mark() {
    let both = (true, true);
    let fill = (true, false);
    let cases = [
        ("object.setOverprint", json!({"fill": true, "stroke": true}), both),
        ("attributes.set", json!({"overprintFill": true, "overprintStroke": true}), both),
        ("edit.colors.overprintBlack", json!({}), fill),
        ("addon.color.printFixes", json!({"overprintBlack": 100}), fill),
        ("graphicStyle.apply", json!({"name": "Over"}), both),
        ("appearance.copyFrom", json!({}), both),
        ("appearance.transfer", json!({"copy": true}), both),
    ];
    for (command, mut params, kept) in cases {
        let (mut s, id, mark) = black_columns();
        let source = NodeId(s.execute("shape.rectangle", &json!({"x": 700, "y": 700, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap());
        s.execute("paint.setFill", &json!({"ids": [source.0], "color": "#00ff00"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [source.0], "color": "#0000ff"})).unwrap();
        s.execute("object.setOverprint", &json!({"ids": [source.0], "fill": true, "stroke": true})).unwrap();
        s.execute("graphicStyle.new", &json!({"id": source.0, "name": "Over"})).unwrap();
        match command {
            "appearance.transfer" => (params["source"], params["target"]) = (json!(source.0), json!(mark.0)),
            _ => params["ids"] = json!([mark.0]),
        }
        if command == "appearance.copyFrom" {
            params["source"] = json!(source.0);
        }
        let steps = undo_len(&s);
        s.execute(command, &params).unwrap();
        assert_eq!((undo_len(&s), kept_overprint(&s, id, 0)), (steps + 1, kept), "{command}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(kept_overprint(&s, id, 0), (false, false), "{command} undone");
        s.execute("edit.redo", &json!({})).unwrap();

        for (redraw, params) in [
            ("graph.setData", json!({"id": id.0, "csv": ",2024,2025\nQ1,4,2\nQ2,1,4\nQ3,2,6"})),
            ("graph.setType", json!({"id": id.0, "type": "bar"})),
            ("graph.setType", json!({"id": id.0, "columnWidth": 50, "legendAcrossTop": true})),
        ] {
            s.execute(redraw, &params).unwrap();
            assert_eq!(overprints(&series_parts(&s, id, 0)), vec![kept; 4], "{command}, {redraw} {params}: three marks and the swatch");
            assert_eq!(overprints(&series_parts(&s, id, 1)), vec![(false, false); 4], "{command}, {redraw} {params}: the other series");
        }
        // The redraw replaced the first column.
        let mark = series_parts(&s, id, 0)[0].id;
        s.execute("object.setOverprint", &json!({"ids": [mark.0], "fill": false, "stroke": false})).unwrap();
        assert_eq!(kept_overprint(&s, id, 0), (false, false), "{command} turned off");
        s.execute("graph.setData", &json!({"id": id.0, "csv": ",2024,2025\nQ1,1,2\nQ2,2,4\nQ3,3,6"})).unwrap();
        assert_eq!(overprints(&series_parts(&s, id, 0)), vec![(false, false); 4], "{command} turned off");
    }
}

/// A mark that already shows an overprint sets what its series keeps, although no object changes: the edit is an undo step.
/// Repeating it is none. Only the topmost visible row of a kind counts.
#[test]
fn overprint_a_mark_already_shows_still_sets_what_its_series_keeps() {
    let (mut s, id, _) = black_columns();
    let marks: Vec<NodeId> = series_parts(&s, id, 0).iter().map(|m| m.id).collect();
    s.execute("object.setOverprint", &json!({"ids": [marks[0].0], "fill": true})).unwrap();
    assert_eq!(kept_overprint(&s, id, 0), (true, false));
    let steps = undo_len(&s);
    let set = json!({"ids": [marks[1].0], "fill": false});
    assert_eq!(s.execute("object.setOverprint", &set).unwrap()["changed"], json!(0));
    assert_eq!((kept_overprint(&s, id, 0), undo_len(&s)), ((false, false), steps + 1));
    s.execute("object.setOverprint", &set).unwrap();
    s.execute("attributes.set", &json!({"ids": [marks[1].0], "overprintFill": false})).unwrap();
    assert_eq!(undo_len(&s), steps + 1, "nothing changes");

    // A second fill on top knocks out: the overprint of the fill under it is not the series'.
    s.execute("appearance.addFill", &json!({"ids": [marks[2].0]})).unwrap();
    let under = s.doc().unwrap().doc.node(marks[2]).unwrap().appearance.items.iter().position(|it| it.is_fill()).unwrap();
    assert_ne!(under, top_row(&s, marks[2], true));
    s.execute("object.setOverprint", &json!({"ids": [marks[2].0], "item": under, "fill": true})).unwrap();
    assert_eq!(kept_overprint(&s, id, 0), (false, false));
}

/// An Eyedropper pick of the overprint alone gives a series the overprint of the source's fill, and a pick without it leaves
/// what the series keeps.
#[test]
fn an_eyedropper_pick_of_the_overprint_is_kept_for_the_series() {
    let (mut s, id, mark) = black_columns();
    let other = series_parts(&s, id, 1)[0].id;
    s.execute("object.setOverprint", &json!({"ids": [mark.0], "fill": true})).unwrap();
    let only =
        |overprint: bool| json!({"appearance": {"transparency": false, "fill": {"color": !overprint, "overprint": overprint}, "stroke": false}});
    s.execute("appearance.copyFrom", &json!({"source": mark.0, "ids": [other.0], "pickUp": only(false)})).unwrap();
    assert_eq!(kept_overprint(&s, id, 1), (false, false), "the color alone");
    s.execute("appearance.copyFrom", &json!({"source": mark.0, "ids": [other.0], "pickUp": only(true)})).unwrap();
    assert_eq!(kept_overprint(&s, id, 1), (true, false), "the overprint alone");
    s.execute("graph.setData", &json!({"id": id.0, "csv": ",2024,2025\nQ1,4,2\nQ2,1,4\nQ3,2,6"})).unwrap();
    assert_eq!(overprints(&series_parts(&s, id, 1)), vec![(true, false); 4]);
}

/// Hiding the overprinting fill on top of a mark, or removing it, leaves the series the overprint of the fill that shows then.
#[test]
fn a_series_keeps_the_overprint_of_the_row_that_shows_on_top() {
    for command in ["appearance.setItem", "appearance.removeItem"] {
        let (mut s, id, mark) = black_columns();
        s.execute("appearance.addFill", &json!({"ids": [mark.0]})).unwrap();
        let top = top_row(&s, mark, true);
        s.execute("object.setOverprint", &json!({"ids": [mark.0], "item": top, "fill": true})).unwrap();
        assert_eq!(kept_overprint(&s, id, 0), (true, false), "{command}");
        let mut params = json!({"ids": [mark.0], "index": top});
        if command == "appearance.setItem" {
            params["visible"] = json!(false);
        }
        s.execute(command, &params).unwrap();
        assert_eq!(kept_overprint(&s, id, 0), (false, false), "{command}");
    }
}

/// Overprint set on one axis line is kept for every axis line and tick mark, and on one label's characters and rows for every
/// label of its kind. The other kinds of label do not take it.
#[test]
fn axis_lines_and_labels_keep_their_overprint() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    let id = graph(&mut s, "column");
    let redraw = |s: &mut Session| s.execute("graph.setData", &json!({"id": id.0, "csv": ",2024,2025\nQ1,4,2\nQ2,1,4\nQ3,-2,6"})).unwrap();
    let line = line_nodes(&s, id)[0].id;
    let steps = undo_len(&s);
    s.execute("object.setOverprint", &json!({"ids": [line.0], "stroke": true})).unwrap();
    assert_eq!(undo_len(&s), steps + 1);
    redraw(&mut s);
    let lines = overprints(&line_nodes(&s, id));
    assert!(lines.len() > 3, "axes and tick marks: {lines:?}");
    assert_eq!(lines, vec![(false, true); lines.len()]);
    let line = line_nodes(&s, id)[1].id;
    s.execute("attributes.set", &json!({"ids": [line.0], "overprintStroke": false})).unwrap();
    assert_eq!(spec(&s, id).label_styles.axis_rows, None, "back to the default lines");

    let label = text_id(&s, id, "Axes", "Q2");
    s.execute("object.setOverprint", &json!({"ids": [label.0], "fill": true})).unwrap();
    redraw(&mut s);
    for (grp, text, on) in [("Axes", "Q1", true), ("Axes", "Q3", true), ("Axes", "0", false), ("Legend", "2024", false)] {
        assert_eq!(label_run_style(&s, id, grp, text).overprint_fill, on, "{text}");
    }
    let label = text_id(&s, id, "Legend", "2025");
    s.execute("appearance.addFill", &json!({"ids": [label.0]})).unwrap();
    s.execute("object.setOverprint", &json!({"ids": [label.0], "item": 0, "fill": true})).unwrap();
    redraw(&mut s);
    assert_eq!(overprints([&label_node(&s, id, "Legend", "2024")]), [(true, false)], "the row");
    assert!(!label_run_style(&s, id, "Legend", "2024").overprint_fill, "its characters");
}

/// Overprint set on the whole graph is kept for its series, lines and labels alike.
#[test]
fn overprint_on_a_whole_graph_is_kept_for_all_of_it() {
    let (mut s, id, _) = black_columns();
    s.execute("object.setOverprint", &json!({"ids": [id.0], "fill": true, "stroke": true})).unwrap();
    s.execute("graph.setData", &json!({"id": id.0, "csv": ",2024,2025\nQ1,4,2\nQ2,1,4\nQ3,2,6"})).unwrap();
    assert_eq!(overprints(&series_parts(&s, id, 0)), vec![(true, true); 4]);
    let strokes: Vec<bool> = overprints(&line_nodes(&s, id)).into_iter().map(|(_, stroke)| stroke).collect();
    assert!(strokes.len() > 3, "axes and tick marks: {strokes:?}");
    assert_eq!(strokes, vec![true; strokes.len()]);
    for (grp, text) in [("Axes", "Q1"), ("Axes", "0"), ("Legend", "2024")] {
        let st = label_run_style(&s, id, grp, text);
        assert!(st.overprint_fill && st.overprint_stroke, "{text}");
    }
}

/// Overprint set on a label that still shows an older fill row is kept with the paint its kind keeps, not with the older one.
#[test]
fn overprint_on_a_label_keeps_the_paint_its_kind_keeps() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    let id = graph(&mut s, "column");
    let (a, b) = (text_id(&s, id, "Axes", "Q1"), text_id(&s, id, "Axes", "Q2"));
    s.execute("appearance.addFill", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("appearance.setItem", &json!({"ids": [a.0, b.0], "index": 0, "color": "#ff0000"})).unwrap();
    s.execute("appearance.setItem", &json!({"ids": [a.0], "index": 0, "color": "#0000ff"})).unwrap();
    s.execute("object.setOverprint", &json!({"ids": [b.0], "item": 0, "fill": true})).unwrap();
    s.execute("graph.setData", &json!({"id": id.0, "csv": ",2024,2025\nQ1,4,2\nQ2,1,4\nQ3,-2,6"})).unwrap();
    for text in ["Q1", "Q2"] {
        let n = label_node(&s, id, "Axes", text);
        assert_eq!(n.appearance.fill_paint().color().map(|c| c.to_hex()).as_deref(), Some("#0000ff"), "{text}");
        assert_eq!(overprints([&n]), [(true, false)], "{text}");
    }
}

/// A label's fill row without paint keeps no overprint, whichever command sets it, and the color given to the row afterwards
/// brings the overprint along.
#[test]
fn a_label_row_without_paint_keeps_no_overprint() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    let id = graph(&mut s, "column");
    let label = text_id(&s, id, "Axes", "Q1");
    s.execute("appearance.addFill", &json!({"ids": [label.0]})).unwrap();
    s.execute("object.setOverprint", &json!({"ids": [label.0], "item": 0, "fill": true})).unwrap();
    let kept = |s: &Session| {
        let rows = spec(s, id).label_styles.categories_rows.expect("the added row");
        (rows.paint.fill.is_some_and(|p| !p.is_none()), rows.paint.fill_overprint)
    };
    assert_eq!(kept(&s), (true, true), "the added row");
    s.execute("appearance.setItem", &json!({"ids": [label.0], "index": 0, "none": true})).unwrap();
    assert_eq!(kept(&s), (false, false), "no paint");
    assert_eq!(overprints([&label_node(&s, id, "Axes", "Q1")]), [(true, false)], "the label's own row");
    s.execute("object.setOverprint", &json!({"ids": [label.0], "item": 0, "fill": true})).unwrap();
    assert_eq!(kept(&s), (false, false), "Overprint Fill on it");
    s.execute("appearance.setItem", &json!({"ids": [label.0], "index": 0, "color": "#ff0000"})).unwrap();
    assert_eq!(kept(&s), (true, true), "painted again");
}

/// Overprint Black on an axis line whose fill is not the one its kind keeps is still kept for the stroke, whose paint is: the
/// fill takes no overprint. The same goes for the characters of a label with another stroke, and with another fill only the
/// stroke keeps it.
#[test]
fn overprint_black_is_kept_for_each_paint_by_itself() {
    let black = json!({"c": 0, "m": 0, "y": 0, "k": 100});
    for (command, params) in [("edit.colors.overprintBlack", json!({})), ("addon.color.printFixes", json!({"overprintBlack": 100}))] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 800, "height": 800, "colorMode": "cmyk"})).unwrap();
        let id = graph(&mut s, "column");
        let run = |s: &mut Session, on: NodeId| {
            let mut p = params.clone();
            p["ids"] = json!([on.0]);
            s.execute(command, &p).unwrap();
        };
        let lines: Vec<u64> = line_nodes(&s, id).iter().map(|n| n.id.0).collect();
        s.execute("paint.setStroke", &json!({"ids": lines, "color": black})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [lines[0]], "color": black})).unwrap();
        run(&mut s, NodeId(lines[1]));
        let rows = spec(&s, id).label_styles.axis_rows.unwrap().paint;
        assert_eq!((rows.fill_overprint, rows.stroke_overprint), (false, true), "{command}: a line without the kept fill");

        let texts = |s: &Session, grp: &str, names: [&str; 2]| names.map(|name| text_id(s, id, grp, name).0);
        let categories = texts(&s, "Axes", ["Q1", "Q2"]);
        s.execute("paint.setFill", &json!({"ids": categories, "color": black})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [categories[0]], "color": black})).unwrap();
        run(&mut s, NodeId(categories[1]));
        let legend = texts(&s, "Legend", ["2024", "2025"]);
        s.execute("paint.setStroke", &json!({"ids": legend, "color": black})).unwrap();
        s.execute("paint.setFill", &json!({"ids": legend, "color": black})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [legend[0]], "color": "#0000ff"})).unwrap();
        run(&mut s, NodeId(legend[1]));
        s.execute("graph.setData", &json!({"id": id.0, "csv": ",2024,2025\nQ1,4,2\nQ2,1,4\nQ3,-2,6"})).unwrap();
        for (grp, name, overprint) in [("Axes", "Q3", (true, false)), ("Legend", "2025", (false, true))] {
            let st = label_run_style(&s, id, grp, name);
            assert_eq!((st.overprint_fill, st.overprint_stroke), overprint, "{command}: {name}");
        }
    }
}

/// Overprint Black on a label with a black and a red letter, of which the red one overprints already, so both do afterwards.
/// A kind that keeps black keeps the overprint its letter got, whichever letter that is. A kind that keeps red keeps none:
/// the edit left the red letter alone.
#[test]
fn overprint_black_is_kept_beside_letters_that_already_overprint() {
    for (kept, black_at) in [("black", 0), ("black", 1), ("red", 0), ("red", 1)] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 800, "height": 800, "colorMode": "cmyk"})).unwrap();
        let id = graph(&mut s, "column");
        let label = text_id(&s, id, "Axes", "Q1");
        let ink = |black: bool| vectorcraft_color::Color::cmyk(0.0, f32::from(!black), f32::from(!black), f32::from(black));
        let color = if kept == "black" { json!({"c": 0, "m": 0, "y": 0, "k": 100}) } else { json!({"c": 0, "m": 100, "y": 100, "k": 0}) };
        s.execute("paint.setFill", &json!({"ids": [label.0], "color": color})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [label.0], "color": color})).unwrap();
        s.edit("Letters", |d, _| {
            let NodeKind::Text(t) = &mut d.node_mut(label).unwrap().kind else { panic!("a label") };
            let base = t.runs[0].style.clone();
            let letter = |(i, text): (usize, &str)| {
                let black = i == black_at;
                let paint = Paint::solid(ink(black));
                let style = CharStyle { fill: paint.clone(), stroke: paint, overprint_fill: !black, overprint_stroke: !black, ..base.clone() };
                vectorcraft_doc::TextRun::new(text, style)
            };
            t.runs = ["Q", "1"].into_iter().enumerate().map(letter).collect();
            Ok(())
        })
        .unwrap();
        s.execute("edit.colors.overprintBlack", &json!({"ids": [label.0]})).unwrap();
        let NodeKind::Text(t) = &s.doc().unwrap().doc.node(label).unwrap().kind else { panic!("a label") };
        assert!(t.runs.iter().all(|r| r.style.overprint_fill && r.style.overprint_stroke), "both letters, black at {black_at}");
        let st = spec(&s, id).label_styles.categories.unwrap();
        assert_eq!((st.overprint_fill, st.overprint_stroke), (kept == "black", kept == "black"), "{kept} kept, black at {black_at}");
    }
}

/// Overprint Black on an axis line that shows an older gray, light or nearly black, stores nothing for the default black
/// lines the graph went back to.
#[test]
fn overprint_black_on_an_older_gray_leaves_the_default_lines() {
    for gray in ["#666666", "#1a1a1a"] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
        let id = graph(&mut s, "column");
        let lines: Vec<u64> = line_nodes(&s, id).iter().map(|n| n.id.0).collect();
        s.execute("paint.setStroke", &json!({"ids": [lines[0]], "color": gray})).unwrap();
        s.execute("edit.colors.toGrayscale", &json!({"ids": [lines[0]]})).unwrap();
        for color in ["#ff0000", "#000000"] {
            s.execute("paint.setStroke", &json!({"ids": [lines[1]], "color": color})).unwrap();
        }
        assert_eq!(spec(&s, id).label_styles.axis_rows, None, "{gray}: the default lines again");
        s.execute("edit.colors.overprintBlack", &json!({"ids": [lines[0]], "percentage": 40})).unwrap();
        assert_eq!(overprints([s.doc().unwrap().doc.node(NodeId(lines[0])).unwrap()]), [(false, true)], "{gray}: the line itself");
        assert_eq!(spec(&s, id).label_styles.axis_rows, None, "{gray}: the black lines");
    }
}

/// The characters of a legend label that a pie paints white knock out, and Overprint Black on it is still kept for their
/// stroke. On the whole graph it is kept for the fill of the black labels too, also beside a label with a red letter.
#[test]
fn overprint_black_is_kept_for_the_stroke_of_a_white_legend_label() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    let id = make(&mut s, "pie", ",a,b,cc\nP1,1,2,2");
    s.execute("graph.setType", &json!({"id": id.0, "pieLegend": "wedges"})).unwrap();
    let labels = ["a", "b", "cc"].map(|name| text_id(&s, id, "Legend", name).0);
    s.execute("paint.setStroke", &json!({"ids": labels, "color": "#000000"})).unwrap();
    s.execute("select.set", &json!({"ids": [labels[2]]})).unwrap();
    s.execute("text.setStyle", &json!({"fill": "#ff0000", "start": 0, "end": 1})).unwrap();
    s.execute("file.documentColorMode", &json!({"mode": "cmyk", "grays": "black"})).unwrap();
    for (ids, kept) in [(json!([labels[0]]), (false, true)), (json!([id.0]), (true, true))] {
        s.execute("edit.colors.overprintBlack", &json!({"ids": ids})).unwrap();
        let st = spec(&s, id).label_styles.legend.unwrap();
        assert_eq!((st.overprint_fill, st.overprint_stroke), kept, "on {ids}");
    }
}

/// Overprint Black is kept for the black legend labels of a pie that Convert to Grayscale turned into black ink, all of them
/// or some beside CMYK black ones.
#[test]
fn overprint_black_is_kept_for_legend_labels_converted_to_grayscale() {
    for some in [false, true] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
        let id = make(&mut s, "pie", ",a,b,c\nP1,1,2,2");
        s.execute("graph.setType", &json!({"id": id.0, "pieLegend": "wedges"})).unwrap();
        s.execute("file.documentColorMode", &json!({"mode": "cmyk", "grays": "black"})).unwrap();
        // The white label too, so that the graph keeps no fill of its own.
        let some_labels = ["a", "b"].map(|name| text_id(&s, id, "Legend", name).0);
        let ids = if some { json!(some_labels) } else { json!([id.0]) };
        s.execute("edit.colors.toGrayscale", &json!({"ids": ids})).unwrap();
        // Full black ink shows lighter than black, so its gray is below 100%.
        s.execute("edit.colors.overprintBlack", &json!({"ids": [id.0], "percentage": 85})).unwrap();
        for name in ["b", "c"] {
            assert!(label_run_style(&s, id, "Legend", name).overprint_fill, "{name}, some: {some}");
        }
        assert!(spec(&s, id).label_styles.legend.is_some_and(|st| st.overprint_fill), "their kind, some: {some}");
    }
}

/// The line of a line graph has no fill: Overprint Fill on it leaves the overprint its series keeps for the fill of its markers,
/// on or off.
#[test]
fn overprint_on_a_line_without_a_fill_leaves_that_of_the_markers() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    let id = graph(&mut s, "line");
    let parts = series_parts(&s, id, 0);
    let filled = |on: bool| parts.iter().find(|n| n.appearance.fill_paint().is_none() != on).unwrap().id;
    let (marker, line) = (filled(true), filled(false));
    s.execute("object.setOverprint", &json!({"ids": [line.0], "fill": true})).unwrap();
    assert_eq!(kept_overprint(&s, id, 0), (false, false), "off before");
    s.execute("object.setOverprint", &json!({"ids": [marker.0], "fill": true})).unwrap();
    s.execute("object.setOverprint", &json!({"ids": [line.0], "fill": false, "stroke": true})).unwrap();
    assert_eq!(kept_overprint(&s, id, 0), (true, true), "on before");
    // The line behind the markers takes the fill too, without the overprint of the markers.
    s.execute("paint.setFill", &json!({"ids": [id.0], "color": "#0000ff"})).unwrap();
    assert_eq!(kept_overprint(&s, id, 0), (true, true), "after a recolor");
}

/// Overprint Black on a graph whose series keeps a blue, set on one of its columns, does not make the blue overprint, although
/// the other columns are still black.
#[test]
fn overprint_black_leaves_a_series_that_keeps_another_color() {
    for (command, params) in [("edit.colors.overprintBlack", json!({})), ("addon.color.printFixes", json!({"overprintBlack": 100}))] {
        let (mut s, id, _) = black_columns();
        s.execute("graph.setData", &json!({"id": id.0, "csv": ",2024,2025\nQ1,4,2\nQ2,1,4\nQ3,2,6"})).unwrap();
        let column = series_parts(&s, id, 0)[0].id;
        s.execute("paint.setFill", &json!({"ids": [column.0], "color": "#0000ff"})).unwrap();
        let mut p = params.clone();
        p["ids"] = json!([id.0]);
        s.execute(command, &p).unwrap();
        let shown: Vec<bool> = overprints(&series_parts(&s, id, 0)).into_iter().map(|(fill, _)| fill).collect();
        assert_eq!(shown, [false, true, true, true], "{command}: the black columns and swatch");
        assert_eq!(kept_overprint(&s, id, 0), (false, false), "{command}");
        s.execute("graph.setData", &json!({"id": id.0, "csv": ",2024,2025\nQ1,1,2\nQ2,2,4\nQ3,3,6"})).unwrap();
        assert_eq!(overprints(&series_parts(&s, id, 0)), vec![(false, false); 4], "{command}: blue columns");
    }
}

/// On a pie with Legends in Wedges, the overprint kept for the legend labels is drawn on the black ones. The labels the graph
/// draws white on dark wedges knock out.
#[test]
fn white_legend_labels_on_dark_wedges_knock_out() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    let id = make(&mut s, "pie", ",a,b\nP1,1,2");
    s.execute("graph.setType", &json!({"id": id.0, "pieLegend": "wedges"})).unwrap();
    let black = text_id(&s, id, "Legend", "b");
    s.execute("object.setOverprint", &json!({"ids": [black.0], "fill": true})).unwrap();
    s.execute("graph.setData", &json!({"id": id.0, "rows": [[2, 1]]})).unwrap();
    for (text, fill, overprint) in [("a", Color::WHITE, false), ("b", Color::BLACK, true)] {
        let st = label_run_style(&s, id, "Legend", text);
        assert_eq!((st.fill, st.overprint_fill), (Paint::solid(fill), overprint), "{text}");
    }
}

/// Overprint Black reaches the default black labels and lines that Document Color Mode turned into 100% black ink, and Remove
/// takes the kept overprint away again. The legend labels keep the default black fill beside a size of their own.
#[test]
fn overprint_black_is_kept_and_removed_after_a_color_mode_change() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    let id = graph(&mut s, "column");
    let legend = text_id(&s, id, "Legend", "2024");
    s.execute("text.setStyle", &json!({"ids": [legend.0], "size": 14})).unwrap();
    s.execute("file.documentColorMode", &json!({"mode": "cmyk", "grays": "black"})).unwrap();
    for (remove, on) in [(false, true), (true, false)] {
        s.execute("edit.colors.overprintBlack", &json!({"ids": [id.0], "remove": remove})).unwrap();
        let styles = spec(&s, id).label_styles;
        for (kind, style) in [("values", &styles.values), ("categories", &styles.categories), ("legend", &styles.legend)] {
            assert_eq!(style.as_ref().is_some_and(|st| st.overprint_fill), on, "{kind}, remove {remove}");
        }
        assert_eq!(styles.axis_rows.is_some_and(|rows| rows.paint.stroke_overprint), on, "axis lines, remove {remove}");
    }
}

/// Overprint Stroke on a graph without strokes stores nothing, and the stroke color set after it brings the overprint along.
#[test]
fn a_stroke_painted_after_its_overprint_is_set_overprints() {
    let (mut s, id, _) = black_columns();
    s.execute("object.setOverprint", &json!({"ids": [id.0], "stroke": true})).unwrap();
    assert_eq!(kept_overprint(&s, id, 1), (false, false), "no stroke yet");
    s.execute("paint.setStroke", &json!({"ids": [id.0], "color": "#000000"})).unwrap();
    assert_eq!(kept_overprint(&s, id, 1), (false, true));
    s.execute("paint.setStroke", &json!({"ids": [id.0], "none": true})).unwrap();
    assert_eq!(kept_overprint(&s, id, 1), (false, false), "a stroke of none takes its overprint with it");
}

/// A fill of None on one column of an overprinting series clears the overprint the graph stores. The column that gives the
/// series its color again, the same one or another, brings its own overprint back.
#[test]
fn a_column_painted_after_a_fill_of_none_brings_its_overprint_back() {
    for painted in [0, 1] {
        let (mut s, id, mark) = black_columns();
        s.execute("object.setOverprint", &json!({"ids": [id.0], "fill": true})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [mark.0], "none": true})).unwrap();
        assert_eq!(kept_overprint(&s, id, 0), (false, false), "a fill of none");
        let column = series_parts(&s, id, 0)[painted].id;
        s.execute("paint.setFill", &json!({"ids": [column.0], "color": {"c": 100, "m": 0, "y": 0, "k": 0}})).unwrap();
        assert_eq!(kept_overprint(&s, id, 0), (true, false), "column {painted}");
        s.execute("graph.setData", &json!({"id": id.0, "csv": ",2024,2025\nQ1,4,2\nQ2,1,4\nQ3,2,6"})).unwrap();
        assert_eq!(overprints(&series_parts(&s, id, 0)), vec![(true, false); 4], "column {painted}");
    }
}

/// After a fill of None on one column, Overprint Fill goes on another column that still shows its color. The column that
/// gives the series a color again decides whether the series overprints.
#[test]
fn the_column_that_gives_a_series_its_color_again_sets_its_overprint() {
    for (painted, kept) in [(0, false), (1, true)] {
        let (mut s, id, mark) = black_columns();
        let columns: Vec<NodeId> = series_parts(&s, id, 0).iter().map(|n| n.id).collect();
        s.execute("paint.setFill", &json!({"ids": [mark.0], "none": true})).unwrap();
        s.execute("object.setOverprint", &json!({"ids": [columns[1].0], "fill": true})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [columns[painted].0], "color": {"c": 100, "m": 0, "y": 0, "k": 0}})).unwrap();
        assert_eq!(kept_overprint(&s, id, 0), (kept, false), "column {painted}");
    }
}

/// Overprint Fill on an axis line without a fill stores nothing, and the fill color the Appearance panel sets after it brings
/// the overprint along.
#[test]
fn an_axis_line_filled_after_its_overprint_is_set_overprints() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    let id = graph(&mut s, "column");
    let line = line_nodes(&s, id)[0].id;
    s.execute("object.setOverprint", &json!({"ids": [line.0], "fill": true})).unwrap();
    assert_eq!(spec(&s, id).label_styles.axis_rows, None, "no fill yet");
    let row = top_row(&s, line, true);
    s.execute("appearance.setItem", &json!({"ids": [line.0], "index": row, "color": "#ff0000"})).unwrap();
    assert!(spec(&s, id).label_styles.axis_rows.unwrap().paint.fill_overprint);
}

/// Overprint Black with a lower percentage reaches the default gray rings of a radar graph that Document Color Mode turned into
/// black ink, and Remove takes the kept overprint away again.
#[test]
fn overprint_black_is_kept_and_removed_on_converted_radar_rings() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    let id = graph(&mut s, "radar");
    s.execute("file.documentColorMode", &json!({"mode": "cmyk", "grays": "black"})).unwrap();
    for (remove, on) in [(false, true), (true, false)] {
        s.execute("edit.colors.overprintBlack", &json!({"ids": [id.0], "percentage": 10, "remove": remove})).unwrap();
        assert_eq!(spec(&s, id).label_styles.ring_rows.is_some_and(|rows| rows.paint.stroke_overprint), on, "remove {remove}");
    }
}

/// The overprint of a line does not move to the white separators of a pie or of stacked columns, and stays through a type
/// that has neither.
#[test]
fn the_overprint_of_a_line_stays_off_white_separators() {
    for (kind, kept) in [("pie", false), ("stackedColumn", false), ("column", true)] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
        let id = graph(&mut s, "line");
        s.execute("object.setOverprint", &json!({"ids": [id.0], "stroke": true})).unwrap();
        assert_eq!(kept_overprint(&s, id, 0), (false, true));
        s.execute("graph.setType", &json!({"id": id.0, "type": kind})).unwrap();
        assert_eq!(kept_overprint(&s, id, 0), (false, kept), "{kind}");
    }
}

/// A line changed to columns, which have no stroke, keeps its overprint, also when its series has a stroke of none again
/// after the change: a stroke painted on the columns later overprints, and does when the graph is drawn again.
#[test]
fn a_stroke_painted_on_columns_that_were_lines_overprints() {
    for no_outline in [false, true] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
        let id = graph(&mut s, "column");
        if no_outline {
            // The graph stores the stroke of none that a command takes a stroke away with.
            s.execute("paint.setStroke", &json!({"ids": [id.0], "color": "#ff0000"})).unwrap();
            s.execute("paint.setStroke", &json!({"ids": [id.0], "none": true})).unwrap();
        }
        s.execute("graph.setType", &json!({"id": id.0, "type": "line"})).unwrap();
        assert_eq!(spec(&s, id).series_paints.first().is_some_and(|p| p.no_outline), no_outline);
        s.execute("object.setOverprint", &json!({"ids": [id.0], "stroke": true})).unwrap();
        s.execute("graph.setType", &json!({"id": id.0, "type": "column"})).unwrap();
        assert_eq!(kept_overprint(&s, id, 0), (false, true), "no outline {no_outline}");
        s.execute("paint.setStroke", &json!({"ids": [id.0], "color": "#000000"})).unwrap();
        s.execute("graph.setData", &json!({"id": id.0, "csv": ",2024,2025\nQ1,4,2\nQ2,1,4\nQ3,2,6"})).unwrap();
        assert_eq!(kept_overprint(&s, id, 0), (false, true), "no outline {no_outline}");
        assert_eq!(overprints(&series_parts(&s, id, 0)), vec![(false, true); 4], "no outline {no_outline}");
    }
}

/// Overprint Black on Filled Lines bands reaches their black outlines. It is kept for a series whose line is black, not for the
/// gray one.
#[test]
fn overprint_black_on_band_outlines_leaves_a_gray_line() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    let id = graph(&mut s, "line");
    s.execute("graph.setType", &json!({"id": id.0, "filledLines": true})).unwrap();
    s.execute("file.documentColorMode", &json!({"mode": "cmyk", "grays": "black"})).unwrap();
    s.execute("edit.colors.overprintBlack", &json!({"ids": [id.0]})).unwrap();
    let gray = overprints(&series_parts(&s, id, 1));
    assert!(gray.contains(&(false, true)), "the outline of the gray band: {gray:?}");
    assert!(kept_overprint(&s, id, 0).1, "the black line");
    assert!(!kept_overprint(&s, id, 1).1, "the gray line");
    s.execute("object.setOverprint", &json!({"ids": [id.0], "stroke": true})).unwrap();
    assert!(kept_overprint(&s, id, 0).1 && kept_overprint(&s, id, 1).1, "set on every outline");
    s.execute("edit.colors.overprintBlack", &json!({"ids": [id.0], "remove": true})).unwrap();
    assert!(!kept_overprint(&s, id, 0).1 && !kept_overprint(&s, id, 1).1, "removed from every outline");
}

/// The graph's file holds a series' overprint only while it is on: a graph without it is saved without the names, and a file
/// without them opens with marks that knock out.
#[test]
fn a_native_file_keeps_a_series_overprint() {
    let (mut s, id, mark) = black_columns();
    let off = spec(&s, id);
    let text = serde_json::to_string(&off).unwrap();
    assert!(text.contains("seriesPaints") && !text.contains("verprint"), "{text}");
    s.execute("object.setOverprint", &json!({"ids": [mark.0], "fill": true})).unwrap();
    let kept = spec(&s, id);
    let mut file = serde_json::to_value(&kept).unwrap();
    let slot = &file["seriesPaints"][0];
    assert_eq!((&slot["fillOverprint"], slot.get("strokeOverprint")), (&json!(true), None));
    assert_eq!(serde_json::from_value::<GraphSpec>(file.clone()).unwrap().series_paints, kept.series_paints);
    file["seriesPaints"][0].as_object_mut().unwrap().remove("fillOverprint");
    assert_eq!(serde_json::from_value::<GraphSpec>(file).unwrap().series_paints, off.series_paints);

    let path = vectorcraft_testkit::temp_dir("graph-overprint").join("graph.vectorcraft");
    s.execute("file.saveAs", &json!({"path": path})).unwrap();
    let mut again = Session::new();
    again.execute("document.open", &json!({"path": path})).unwrap();
    let id = graph_ids(&again)[0];
    assert_eq!(kept_overprint(&again, id, 0), (true, false));
    again.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    again.execute("graph.setData", &json!({"id": id.0, "csv": ",2024,2025\nQ1,4,2\nQ2,1,4\nQ3,2,6"})).unwrap();
    assert_eq!(overprints(&series_parts(&again, id, 0)), vec![(true, false); 4]);
}

/// A graph whose series overprints, saved as `.ai` in either form, opens as the same graph, and a data change draws the series
/// with it again. One whose marks differ opens as plain art from a version 7 file, and as the same graph from the PDF form,
/// which carries the document itself. Overprint on the axis lines and labels leaves it a graph.
#[test]
fn an_overprinting_series_saved_as_ai_overprints_after_a_data_change() {
    let dir = vectorcraft_testkit::temp_dir("graph-ai-overprint");
    for (what, whole) in [("series", false), ("graph", true)] {
        for (name, version) in [("v7.ai", Some("7")), ("pdf.ai", None)] {
            for redrawn in [true, false] {
                let case = format!("{what} {name} redrawn {redrawn}");
                let (mut s, id, _) = black_columns();
                // Every mark takes the first one's paint, so only their overprint can differ.
                s.execute("graph.setData", &json!({"id": id.0, "csv": ",2024,2025\nQ1,4,2\nQ2,1,4\nQ3,2,6"})).unwrap();
                let mark = series_parts(&s, id, 0)[0].id;
                let target = if whole { id } else { mark };
                s.execute("object.setOverprint", &json!({"ids": [target.0], "fill": true, "stroke": true})).unwrap();
                if redrawn {
                    s.execute("graph.setData", &json!({"id": id.0, "csv": ",2024,2025\nQ1,4,2\nQ2,1,4\nQ3,2,6"})).unwrap();
                }
                let path = dir.join(format!("{what}-{redrawn}-{name}"));
                let mut p = json!({"path": path, "format": "ai"});
                if let Some(v) = version {
                    p["aiVersion"] = json!(v);
                }
                s.execute("file.saveAs", &p).unwrap();
                let mut again = Session::new();
                again.execute("document.open", &json!({"path": path})).unwrap();
                let graphs = graph_ids(&again);
                // Without a redraw only the first of the series' marks overprints, unless the whole graph was set. The PDF form
                // carries the document itself, so its graph opens with such marks too.
                assert_eq!(graphs.len(), usize::from(redrawn || whole || version.is_none()), "{case}");
                let Some(gid) = graphs.first().copied() else { continue };
                assert_eq!(kept_overprint(&again, gid, 0), (true, true), "{case}");
                assert_eq!(overprints(&series_parts(&again, gid, 0)), overprints(&series_parts(&s, id, 0)), "{case}: as saved");
                again.execute("select.set", &json!({"ids": [gid.0]})).unwrap();
                again.execute("graph.setData", &json!({"id": gid.0, "csv": ",2024,2025\nQ1,1,2\nQ2,2,4\nQ3,3,6"})).unwrap();
                assert_eq!(overprints(&series_parts(&again, gid, 0)), vec![(true, true); 4], "{case}");
                assert_eq!(overprints(&series_parts(&again, gid, 1))[0].0, whole, "{case}: the other series");
            }
        }
    }
}

/// The document of `s` saved as an `.ai` file of version `version` and opened from the art and records that other apps read,
/// and its one graph, selected: an opened file has nothing selected, and the graph commands need a selection.
fn through_ai(s: &mut Session, version: &str) -> (Session, NodeId) {
    use crate::cmd::fileio::{LoadOptions, load_with};
    let saved = s.execute("file.saveCopy", &json!({"format": "ai", "aiVersion": version})).unwrap();
    let bytes = vectorcraft_format::base64_decode(saved["dataBase64"].as_str().unwrap()).unwrap();
    let read = load_with("graph.ai", &bytes, &LoadOptions { native: false, ..Default::default() }).unwrap();
    let mut t = Session::new();
    t.add_document(read.doc, None);
    let [id] = graph_ids(&t)[..] else { panic!("version {version}: one graph: {saved}") };
    t.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    (t, id)
}

/// Every type of graph with axes that an `.ai` file holds stays live with its data when a value is below 0, on either
/// side and with set limits: its horizontal axis line is at the zero of its scale and not on the bottom edge of its plot.
#[test]
fn graphs_with_negative_values_stay_live_in_an_ai_file() {
    let around = json!({"ticks": 4, "axisMin": -4, "axisMax": 8});
    let below = json!({"ticks": 4, "axisMin": -8, "axisMax": -4});
    let sides = [json!({"valueAxis": "left"}), json!({"valueAxis": "right"}), json!({"valueAxis": "both"})];
    let settings: Vec<_> = sides.into_iter().chain([around, below]).map(|p| vec![p]).collect();
    // The second series on a scale of its own. Both scales go below 0, so neither one's zero is on the bottom edge.
    let two_scales = vec![
        json!({"seriesIndexes": [1], "valueAxis": "right"}),
        json!({
            "valueAxis": "both", "separateScales": true,
            "ticks": 4, "axisMin": -2, "axisMax": 6,
            "rightTicks": 4, "rightAxisMin": -6, "rightAxisMax": 6
        }),
    ];
    for version in ["7", "16"] {
        for (kind, scales) in [
            (GraphKind::Column, 2),
            (GraphKind::StackedColumn, 2),
            (GraphKind::Line, 2),
            (GraphKind::Area, 2),
            // A scatter graph has one scale.
            (GraphKind::Scatter, 1),
        ] {
            for steps in settings.iter().chain((scales == 2).then_some(&two_scales)) {
                let mut s = Session::new();
                s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
                let id = graph(&mut s, kind.id());
                for step in steps {
                    let mut params = step.clone();
                    params["id"] = json!(id.0);
                    s.execute("graph.setType", &params).unwrap();
                }
                let (written, what) = (spec(&s, id), format!("version {version}: {} {steps:?}", kind.id()));
                assert_eq!(written.rows[2][0], -1.0, "{what}");
                let rect = written.rect;
                // Measure the full-width horizontal axis lines up from the bottom of the plot.
                let mut heights: Vec<_> = line_nodes(&s, id)
                    .iter()
                    .filter_map(|n| n.geometric_bounds())
                    .filter(|b| b.x0 == rect.x0 && b.x1 == rect.x1 && b.y0 == b.y1)
                    .map(|b| rect.y1 - b.y0)
                    .collect();
                heights.sort_by(f64::total_cmp);
                assert!(matches!(heights.first(), Some(height) if *height > 0.0), "{what}: axis heights {heights:?}");
                if written.separate_scales {
                    // Zero is a quarter of the way up the left scale and halfway up the right scale.
                    assert_eq!(heights, [rect.height() / 4.0, rect.height() / 2.0], "{what}");
                } else {
                    assert_eq!(heights.len(), 1, "{what}: axis heights {heights:?}");
                    match written.axis_min {
                        Some(-4.0) => assert!((heights[0] - rect.height() / 3.0).abs() < 1e-9, "{what}: axis heights {heights:?}"),
                        Some(-8.0) => assert_eq!(heights, [rect.height()], "{what}"),
                        _ => {}
                    }
                }
                let (t, id) = through_ai(&mut s, version);
                let read = spec(&t, id);
                assert_eq!((read.kind, read.cells()), (kind, written.cells()), "{what}");
                let axes = |g: &GraphSpec| (g.value_axis, g.separate_scales, g.right_series.clone(), g.ticks, g.axis_min, g.axis_max);
                assert_eq!(axes(&read), axes(&written), "{what}");
                let right = |g: &GraphSpec| (g.right_ticks, g.right_axis_min, g.right_axis_max);
                assert_eq!(right(&read), right(&written), "{what}");
            }
        }
    }
}

/// Give the first series of graph `id` the paint `paint`, with the changes `f` to the graph.
fn paint_first_series(s: &mut Session, id: NodeId, paint: SeriesPaint, f: impl FnOnce(&mut GraphSpec)) {
    let mut g = spec(s, id);
    g.series_paints = vec![paint];
    f(&mut g);
    s.edit("Paint Series", |d, _| vectorcraft_graph::regenerate(d, id, g)).unwrap();
}

/// A line graph whose points aren't connected keeps the color of its connecting lines in an `.ai` file, also when a
/// gradient fills its markers: the lines have that color once the points are connected again.
#[test]
fn hidden_connecting_lines_keep_their_color_in_an_ai_file_with_gradient_markers() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    for version in ["7", "16"] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
        let id = graph(&mut s, "line");
        let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 1.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.1, 0.2, 0.8))];
        let ramp = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
        let paint = SeriesPaint { fill: Some(ramp), stroke: Some(Paint::solid(Color::rgb(0.0, 0.0, 1.0))), ..Default::default() };
        paint_first_series(&mut s, id, paint, |g| g.connect_points = false);
        let lines = |s: &Session, id: NodeId| -> Vec<(String, f64)> {
            let parts = series_parts(s, id, 0);
            let lines = parts.iter().filter(|m| m.appearance.fill_paint().is_none());
            lines.map(|m| (m.appearance.stroke_paint().color().unwrap().to_hex(), m.appearance.stroke_width())).collect()
        };
        assert_eq!(lines(&s, id).len(), 0, "version {version}");
        let (mut t, id) = through_ai(&mut s, version);
        assert_eq!(lines(&t, id).len(), 0, "version {version}");
        t.execute("graph.setType", &json!({"id": id.0, "connectPoints": true})).unwrap();
        assert_eq!(lines(&t, id), [("#0000ff".to_string(), 1.0)], "version {version}");
        let gradients = series_parts(&t, id, 0).iter().filter(|m| matches!(m.appearance.fill_paint(), Paint::Gradient(_))).count();
        assert_eq!(gradients, 4, "version {version}: three markers and the legend's");
    }
}

/// Filled lines with a marker design, a stroke and a fill in the graph's default color have that fill again after an `.ai`
/// file is opened and the graph is drawn again, and not the stroke's color, which bands without a fill have.
#[test]
fn filled_lines_with_a_marker_design_keep_a_default_fill_beside_their_stroke_in_an_ai_file() {
    let bands = |s: &Session, id: NodeId| -> Vec<String> {
        let parts = series_parts(s, id, 0);
        let bands = parts.iter().filter(|m| matches!(m.kind, NodeKind::Path { .. }));
        bands.map(|m| m.appearance.fill_paint().color().unwrap().to_hex()).collect()
    };
    for version in ["7", "16"] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
        let id = graph(&mut s, "line");
        save_design(&mut s, "Square");
        s.execute("graph.marker", &json!({"id": id.0, "seriesIndexes": [0], "design": "Square"})).unwrap();
        let color = super::default_series_color(0, ColorMode::Rgb);
        let (fill, stroke) = (Some(Paint::solid(color)), Some(Paint::solid(Color::rgb(0.0, 0.0, 1.0))));
        paint_first_series(&mut s, id, SeriesPaint { fill, stroke, stroke_width: Some(1.0), ..Default::default() }, |g| g.filled_lines = true);
        assert_eq!(bands(&s, id), [color.to_hex()], "version {version}");
        let (mut t, id) = through_ai(&mut s, version);
        let kept = spec(&t, id).series_paints.first().map(|p| (p.stroke.as_ref().and_then(Paint::color).map(|c| c.to_hex()), p.stroke_width));
        assert_eq!(kept, Some((Some("#0000ff".to_string()), Some(1.0))), "version {version}");
        t.execute("graph.setData", &json!({"id": id.0, "csv": ",2024,2025\nQ1,4,1\nQ2,2,7"})).unwrap();
        assert_eq!(bands(&t, id), [color.to_hex()], "version {version}");
    }
}

/// A series drawn with a graph design keeps its fill in an `.ai` file: the columns have it once the design is taken off.
#[test]
fn a_fill_under_a_graph_design_is_kept_in_an_ai_file() {
    for version in ["7", "16"] {
        let (mut s, id, ..) = design_art();
        let green = SeriesPaint { fill: Some(Paint::solid(Color::rgb(0.0, 1.0, 0.0))), ..Default::default() };
        paint_first_series(&mut s, id, green, |_| {});
        let (mut t, id) = through_ai(&mut s, version);
        assert_eq!(spec(&t, id).series_columns.first().and_then(Option::as_ref).map(|c| c.design.as_str()), Some("Square"), "version {version}");
        t.execute("graph.column", &json!({"id": id.0, "seriesIndexes": [0], "design": null})).unwrap();
        let fills: Vec<_> = series_parts(&t, id, 0).iter().map(|m| m.appearance.fill_paint().color().map(|c| c.to_hex())).collect();
        assert_eq!(fills, vec![Some("#00ff00".to_string()); 4], "version {version}: three columns and the legend's swatch");
    }
}

/// A line series with gradient markers keeps its connecting stroke in an `.ai` file when blank cells break the line.
#[test]
fn blank_cells_in_a_line_series_with_gradient_markers_keep_the_connecting_color_in_an_ai_file() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    for version in ["7", "16"] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
        let id = graph(&mut s, "line");
        s.execute("graph.setData", &json!({"id": id.0, "csv": ",2024,2025\nQ1,4,2\nQ2,,4\nQ3,2,6"})).unwrap();
        let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 1.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.1, 0.2, 0.8))];
        let ramp = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
        let paint = SeriesPaint { fill: Some(ramp), stroke: Some(Paint::solid(Color::rgb(0.0, 0.0, 1.0))), ..Default::default() };
        paint_first_series(&mut s, id, paint, |g| g.connect_points = true);
        let lines = |s: &Session, id: NodeId| -> Vec<(String, f64)> {
            let parts = series_parts(s, id, 0);
            let lines = parts.iter().filter(|m| m.appearance.fill_paint().is_none());
            lines.map(|m| (m.appearance.stroke_paint().color().unwrap().to_hex(), m.appearance.stroke_width())).collect()
        };
        assert!(lines(&s, id).is_empty(), "version {version}");
        let (mut t, id) = through_ai(&mut s, version);
        assert!(spec(&t, id).connect_points, "version {version}");
        assert!(lines(&t, id).is_empty(), "version {version}");
        t.execute("graph.setData", &json!({"id": id.0, "csv": ",2024,2025\nQ1,4,2\nQ2,1,4\nQ3,2,6"})).unwrap();
        assert_eq!(lines(&t, id), [("#0000ff".to_string(), 1.0)], "version {version}");
    }
}
