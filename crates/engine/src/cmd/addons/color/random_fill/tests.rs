//! Randomize Fill Colors: the colors each scheme gives, which objects take them, one undo step, and
//! bad params refused without a change.

use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{NodeId, NodeKind};

use crate::Session;

const C: &str = "addon.color.randomFill";

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s
}

fn rect(s: &mut Session, x: f64) -> NodeId {
    NodeId(s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 5, "height": 5})).unwrap()["id"].as_u64().unwrap())
}

fn rects(s: &mut Session, n: usize) -> Vec<NodeId> {
    (0..n).map(|i| rect(s, i as f64 * 10.0)).collect()
}

fn select(s: &mut Session, ids: &[NodeId]) {
    s.execute("select.set", &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()})).unwrap();
}

fn fill(s: &Session, id: NodeId) -> Paint {
    s.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint()
}

fn fills(s: &Session, ids: &[NodeId]) -> Vec<Paint> {
    ids.iter().map(|id| fill(s, *id)).collect()
}

fn steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

fn enabled(s: &Session, cmd: &str) -> bool {
    s.commands().into_iter().find(|c| c.id == cmd).unwrap().enabled
}

#[test]
fn each_object_gets_its_own_color_from_the_seed() {
    let mut s = session();
    let ids = rects(&mut s, 12);
    select(&mut s, &ids);
    let before = fills(&s, &ids);
    let n = steps(&s);
    let r = s.execute(C, &json!({"seed": 7})).unwrap();
    assert_eq!(r["count"], json!(12));
    assert_eq!(steps(&s), n + 1, "one undo step");
    let first = fills(&s, &ids);
    assert_eq!(first.len(), 12);
    assert!(first.iter().all(|p| matches!(p, Paint::Solid { color: Color::Rgb { .. }, swatch: None, .. })), "{first:?}");
    assert!(first.windows(2).all(|w| w[0] != w[1]), "each its own: {first:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(fills(&s, &ids), before, "undone");
    // The same seed repeats them; another seed doesn't.
    s.execute(C, &json!({"seed": 7})).unwrap();
    assert_eq!(fills(&s, &ids), first);
    s.execute(C, &json!({"seed": 8})).unwrap();
    assert_ne!(fills(&s, &ids), first);
}

#[test]
fn repeated_ids_take_one_color_from_the_seed() {
    let mut s = session();
    let a = rect(&mut s, 0.0);
    assert_eq!(s.execute(C, &json!({"ids": [a.0], "seed": 7})).unwrap()["count"], json!(1));
    let once = fill(&s, a);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.execute(C, &json!({"ids": [a.0, a.0], "seed": 7})).unwrap()["count"], json!(1));
    assert_eq!(fill(&s, a), once);
}

#[test]
fn a_cmyk_document_gets_cmyk_colors() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300, "colorMode": "cmyk"})).unwrap();
    let ids = rects(&mut s, 3);
    select(&mut s, &ids);
    s.execute(C, &json!({"scheme": "color"})).unwrap();
    assert_eq!(fills(&s, &ids).len(), 3);
    assert!(fills(&s, &ids).iter().all(|p| matches!(p, Paint::Solid { color: Color::Cmyk { .. }, .. })), "{:?}", fills(&s, &ids));
}

#[test]
fn grays_and_tints_stay_within_the_range() {
    let mut s = session();
    let ids = rects(&mut s, 20);
    select(&mut s, &ids);
    s.execute(C, &json!({"scheme": "gray", "min": 20, "max": 40, "seed": 3})).unwrap();
    let grays: Vec<f32> = fills(&s, &ids)
        .into_iter()
        .map(|p| match p {
            Paint::Solid { color: Color::Gray { k }, swatch: None, .. } => k,
            other => panic!("not a gray: {other:?}"),
        })
        .collect();
    assert!(grays.iter().all(|k| (0.2..=0.4).contains(k)), "{grays:?}");
    assert!(grays.windows(2).any(|w| w[0] != w[1]), "{grays:?}");
    s.execute("swatch.new", &json!({"name": "Ink", "color": "#e01020", "spot": true})).unwrap();
    s.execute(C, &json!({"scheme": "tint", "swatch": "Ink", "min": 10, "max": 50, "seed": 3})).unwrap();
    for p in fills(&s, &ids) {
        let Paint::Solid { swatch: Some(name), tint, .. } = p else { panic!("not linked: {p:?}") };
        assert_eq!(name, "Ink");
        assert!((0.1..=0.5).contains(&tint), "{tint}");
    }
    // min = max gives every object that gray.
    s.execute(C, &json!({"scheme": "gray", "min": 45, "max": 45})).unwrap();
    assert!(fills(&s, &ids).iter().all(|p| *p == Paint::solid(Color::gray(0.45))));
}

#[test]
fn groups_are_entered_and_unfilled_hidden_and_locked_objects_left_alone() {
    let mut s = session();
    let [a, b, c, hidden, locked] = [0.0, 10.0, 20.0, 30.0, 40.0].map(|x| rect(&mut s, x));
    select(&mut s, &[a, b, c, hidden, locked]);
    let g = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.execute("paint.setFill", &json!({"ids": [c.0], "none": true})).unwrap();
    s.execute("object.hide", &json!({"ids": [hidden.0]})).unwrap();
    s.execute("object.lock", &json!({"ids": [locked.0]})).unwrap();
    select(&mut s, &[g]);
    let (before_hidden, before_locked) = (fill(&s, hidden), fill(&s, locked));
    assert!(!before_hidden.is_none() && !before_locked.is_none());
    let r = s.execute(C, &json!({"scheme": "gray", "min": 50, "max": 50})).unwrap();
    assert_eq!(r["count"], json!(2));
    let gray = Paint::solid(Color::gray(0.5));
    assert_eq!((fill(&s, a), fill(&s, b), fill(&s, c)), (gray.clone(), gray.clone(), Paint::None), "the unfilled one keeps None");
    assert_eq!(fill(&s, g), Paint::None, "the group gets no fill of its own");
    assert_eq!((fill(&s, hidden), fill(&s, locked)), (before_hidden, before_locked));
    // `ids` stand in for the selection; with nothing selected the menu item is off.
    s.execute("select.none", &json!({})).unwrap();
    assert!(!enabled(&s, C));
    let d = rect(&mut s, 50.0);
    s.execute("paint.setFill", &json!({"ids": [d.0], "color": "#336699"})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.execute(C, &json!({"ids": [d.0], "scheme": "gray", "min": 10, "max": 10})).unwrap();
    assert_eq!(fill(&s, d), Paint::solid(Color::gray(0.1)));
    assert_eq!(fill(&s, a), gray, "not among ids");
    // An object given by id inside a hidden or locked group keeps its fill.
    for hide in [true, false] {
        let e = rect(&mut s, 60.0);
        s.execute("paint.setFill", &json!({"ids": [e.0], "color": "#336699"})).unwrap();
        select(&mut s, &[e]);
        let outer = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
        s.execute(if hide { "object.hide" } else { "object.lock" }, &json!({"ids": [outer.0]})).unwrap();
        let kept = fill(&s, e);
        assert_eq!(s.execute(C, &json!({"ids": [e.0], "scheme": "gray"})).unwrap()["count"], json!(0), "hidden group: {hide}");
        assert_eq!(fill(&s, e), kept);
    }
}

#[test]
fn a_compound_path_takes_one_color_and_a_clipping_path_none() {
    let mut s = session();
    let [a, b] = [0.0, 2.0].map(|x| rect(&mut s, x));
    select(&mut s, &[a, b]);
    let compound = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    // The topmost becomes the clipping path.
    let [art, mask] = [100.0, 102.0].map(|x| rect(&mut s, x));
    select(&mut s, &[art, mask]);
    let clip = NodeId(s.execute("object.clippingMask.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    let is_clipping = |s: &Session, id: NodeId| matches!(s.doc().unwrap().doc.node(id).unwrap().kind, NodeKind::Path { clipping: true, .. });
    assert!(is_clipping(&s, mask) && !is_clipping(&s, art));
    // A clipping path given a fill still keeps it.
    s.execute("paint.setFill", &json!({"ids": [mask.0], "color": "#00ff00"})).unwrap();
    let mask_fill = fill(&s, mask);
    assert!(!mask_fill.is_none());
    select(&mut s, &[compound, clip]);
    let r = s.execute(C, &json!({"scheme": "gray", "min": 30, "max": 30})).unwrap();
    assert_eq!(r["count"], json!(2), "the compound path and the clipped art");
    assert_eq!(fill(&s, compound), Paint::solid(Color::gray(0.3)));
    assert_eq!(fill(&s, art), Paint::solid(Color::gray(0.3)));
    assert_eq!(fill(&s, mask), mask_fill, "the clipping path keeps its fill");
    // Given by id, the clipping path keeps it too.
    assert_eq!(s.execute(C, &json!({"ids": [mask.0], "scheme": "gray"})).unwrap()["count"], json!(0));
    assert_eq!(fill(&s, mask), mask_fill);
}

#[test]
fn a_compound_member_given_by_id_colors_the_compound() {
    let mut s = session();
    let [a, b] = [0.0, 2.0].map(|x| rect(&mut s, x));
    select(&mut s, &[a, b]);
    let compound = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    let before = fill(&s, compound);
    let members = fills(&s, &[a, b]);
    assert_eq!(s.execute(C, &json!({"ids": [a.0], "seed": 7})).unwrap()["count"], json!(1));
    assert_ne!(fill(&s, compound), before);
    assert_eq!(fills(&s, &[a, b]), members);
}

#[test]
fn a_compound_clipping_path_keeps_its_fill() {
    let mut s = session();
    let art = rect(&mut s, 0.0);
    let [a, b] = [0.0, 2.0].map(|x| rect(&mut s, x));
    select(&mut s, &[a, b]);
    let compound = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    select(&mut s, &[art, compound]);
    let clip = NodeId(s.execute("object.clippingMask.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    let group = s.doc().unwrap().doc.node(clip).unwrap();
    assert_eq!(group.children().unwrap().last().map(|c| c.id), Some(compound));
    assert_eq!(group.clipping_path().map(|c| c.id), Some(compound));
    s.execute("paint.setFill", &json!({"ids": [compound.0], "color": "#00ff00"})).unwrap();
    let mask_fill = fill(&s, compound);
    assert!(!mask_fill.is_none());
    select(&mut s, &[clip]);
    assert_eq!(s.execute(C, &json!({"scheme": "gray", "min": 30, "max": 30})).unwrap()["count"], json!(1), "the clipped art only");
    assert_eq!(fill(&s, art), Paint::solid(Color::gray(0.3)));
    assert_eq!(fill(&s, compound), mask_fill);
}

#[test]
fn a_live_compound_shape_takes_one_color_and_keeps_its_members_fills() {
    for target in ["shape", "group", "member"] {
        let mut s = session();
        let [a, b] = [0.0, 2.0].map(|x| rect(&mut s, x));
        select(&mut s, &[a, b]);
        let shape = NodeId(s.execute("object.compoundShape.make", &json!({})).unwrap()["id"].as_u64().unwrap());
        assert!(s.doc().unwrap().doc.node(shape).unwrap().is_compound_shape());
        let id = match target {
            "group" => NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap()),
            "member" => a,
            _ => shape,
        };
        let before = fill(&s, shape);
        let members = fills(&s, &[a, b]);
        let n = steps(&s);
        assert_eq!(s.execute(C, &json!({"ids": [id.0], "scheme": "gray", "min": 30, "max": 30})).unwrap()["count"], json!(1), "{target}");
        assert_eq!(fill(&s, shape), Paint::solid(Color::gray(0.3)), "{target}");
        assert_eq!(fills(&s, &[a, b]), members, "{target}");
        assert_eq!(steps(&s), n + 1);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(fill(&s, shape), before);
        assert_eq!(fills(&s, &[a, b]), members);
    }
}

#[test]
fn a_selected_graph_keeps_the_fills_of_generated_design_art() {
    let mut s = session();
    let a = rect(&mut s, 0.0);
    s.execute("paint.setFill", &json!({"ids": [a.0], "color": "#336699"})).unwrap();
    select(&mut s, &[a]);
    s.execute("graph.design", &json!({"new": "Tile"})).unwrap();
    let graph = NodeId(
        s.execute("graph.create", &json!({"type": "column", "x": 100, "y": 100, "width": 200, "height": 150, "series": ["A"], "rows": [[20], [30]]}))
            .unwrap()["id"]
            .as_u64()
            .unwrap(),
    );
    s.execute("graph.column", &json!({"id": graph.0, "design": "Tile"})).unwrap();
    let mut design_paths = vec![];
    let d = &s.doc().unwrap().doc;
    d.node(graph).unwrap().walk(&mut |n| {
        if matches!(n.kind, NodeKind::Path { .. }) && super::is_design_art(d, n.id) && !n.appearance.fill_paint().is_none() {
            design_paths.push(n.id);
        }
    });
    assert!(!design_paths.is_empty());
    let before = fills(&s, &design_paths);
    select(&mut s, &[graph]);
    s.execute(C, &json!({"scheme": "gray", "min": 30, "max": 30})).unwrap();
    assert_eq!(fills(&s, &design_paths), before);
}

#[test]
fn a_compound_path_in_a_graph_series_takes_a_color() {
    let mut s = session();
    let graph = NodeId(
        s.execute("graph.create", &json!({"type": "column", "x": 100, "y": 100, "width": 200, "height": 150, "series": ["A"], "rows": [[20], [30]]}))
            .unwrap()["id"]
            .as_u64()
            .unwrap(),
    );
    let d = &s.doc().unwrap().doc;
    let series = d.node(graph).unwrap().children().into_iter().flatten().find(|n| n.extras().series_index.is_some()).unwrap();
    let group = series.id;
    let marks: Vec<NodeId> = series.children().into_iter().flatten().filter(|m| matches!(m.kind, NodeKind::Path { .. })).map(|m| m.id).collect();
    assert!(marks.len() >= 2);
    let marks = &marks[..2];
    select(&mut s, marks);
    let compound = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    assert_eq!(s.doc().unwrap().doc.parent_of(compound), Some(group), "the compound path is directly in the series group");
    for ids in [vec![compound], vec![marks[0]], vec![group]] {
        let before = fill(&s, compound);
        let r = s.execute(C, &json!({"scheme": "gray", "min": 40, "max": 40, "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()})).unwrap();
        assert!(r["count"].as_u64().unwrap() >= 1, "{ids:?}");
        assert_ne!(fill(&s, compound), before, "{ids:?}");
        s.execute("edit.undo", &json!({})).unwrap();
    }
}

#[test]
fn a_compound_in_a_graph_series_takes_a_color_after_its_design_is_deleted() {
    for kind in ["column", "line", "scatter"] {
        let mut s = session();
        let a = rect(&mut s, 0.0);
        select(&mut s, &[a]);
        s.execute("graph.design", &json!({"new": "Tile"})).unwrap();
        let graph = NodeId(
            s.execute(
                "graph.create",
                &json!({"type": kind, "x": 100, "y": 100, "width": 200, "height": 150, "series": ["X", "A"], "rows": [[10, 20], [20, 30]]}),
            )
            .unwrap()["id"]
                .as_u64()
                .unwrap(),
        );
        s.execute(if kind == "column" { "graph.column" } else { "graph.marker" }, &json!({"id": graph.0, "design": "Tile"})).unwrap();
        s.execute("graph.design", &json!({"delete": "Tile"})).unwrap();
        let d = &s.doc().unwrap().doc;
        assert!(d.graph_designs.is_empty());
        let series = d.node(graph).unwrap().children().into_iter().flatten().find(|n| n.extras().series_index.is_some()).unwrap();
        let group = series.id;
        let index = series.extras().series_index.unwrap() as usize;
        let spec = d.node(graph).unwrap().extras().graph.as_deref().unwrap();
        if kind == "column" {
            assert_eq!(spec.series_columns[index].as_ref().unwrap().design, "Tile");
        } else {
            assert_eq!(spec.series_markers[index].as_deref(), Some("Tile"));
        }
        let marks: Vec<NodeId> = series
            .children()
            .into_iter()
            .flatten()
            .filter(|m| matches!(m.kind, NodeKind::Path { .. }) && !m.appearance.fill_paint().is_none())
            .map(|m| m.id)
            .collect();
        assert!(marks.len() >= 2, "{kind}");
        let marks = &marks[..2];
        select(&mut s, marks);
        let compound = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());
        assert_eq!(s.doc().unwrap().doc.parent_of(compound), Some(group), "{kind}");
        let before = fill(&s, compound);
        let members = fills(&s, marks);
        select(&mut s, &[graph]);
        let result = s.execute(C, &json!({"scheme": "gray", "min": 40, "max": 40})).unwrap();
        assert!(result["count"].as_u64().unwrap() >= 1, "{kind}");
        assert_ne!(fill(&s, compound), before, "{kind}");
        assert_eq!(fills(&s, marks), members, "{kind}");
    }
}

#[test]
fn a_user_compound_in_a_series_with_a_plain_path_design_takes_a_color() {
    for kind in ["column", "line", "scatter"] {
        let mut s = session();
        let a = rect(&mut s, 0.0);
        select(&mut s, &[a]);
        s.execute("graph.design", &json!({"new": "Tile"})).unwrap();
        assert!(matches!(s.doc().unwrap().doc.graph_designs[0].art.kind, NodeKind::Path { .. }));
        let graph = NodeId(
            s.execute(
                "graph.create",
                &json!({"type": kind, "x": 100, "y": 100, "width": 200, "height": 150, "series": ["X", "A"], "rows": [[10, 20], [20, 30]]}),
            )
            .unwrap()["id"]
                .as_u64()
                .unwrap(),
        );
        s.execute(if kind == "column" { "graph.column" } else { "graph.marker" }, &json!({"id": graph.0, "design": "Tile"})).unwrap();
        let designed = s.doc().unwrap().doc.node(graph).unwrap().extras().graph.clone();
        s.execute("edit.undo", &json!({})).unwrap();
        s.edit("Set series design without replacing ordinary marks", |d, _| {
            d.node_mut(graph).unwrap().extras_mut().graph = designed;
            Ok(())
        })
        .unwrap();
        let d = &s.doc().unwrap().doc;
        let series = d.node(graph).unwrap().children().into_iter().flatten().find(|n| n.extras().series_index.is_some()).unwrap();
        let group = series.id;
        let marks: Vec<NodeId> = series
            .children()
            .into_iter()
            .flatten()
            .filter(|m| matches!(m.kind, NodeKind::Path { .. }) && !m.appearance.fill_paint().is_none())
            .map(|m| m.id)
            .collect();
        assert!(marks.len() >= 2, "{kind}");
        let marks = &marks[..2];
        select(&mut s, marks);
        let compound = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());
        assert_eq!(s.doc().unwrap().doc.parent_of(compound), Some(group), "{kind}");
        assert!(!s.doc().unwrap().doc.node(compound).unwrap().extras().graph_design_art, "{kind}");
        let members = fills(&s, marks);
        for ids in [vec![compound], vec![marks[0]], vec![group], vec![graph]] {
            let before = fill(&s, compound);
            let result = s.execute(C, &json!({"scheme": "gray", "min": 40, "max": 40, "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()})).unwrap();
            assert!(result["count"].as_u64().unwrap() >= 1, "{kind}: {ids:?}");
            assert_eq!(fill(&s, compound), Paint::solid(Color::gray(0.4)), "{kind}: {ids:?}");
            assert_ne!(fill(&s, compound), before, "{kind}: {ids:?}");
            assert_eq!(fills(&s, marks), members, "{kind}: {ids:?}");
            s.execute("edit.undo", &json!({})).unwrap();
        }
    }
}

#[test]
fn a_user_compound_in_a_column_series_naming_an_undrawn_compound_marker_takes_a_color() {
    let mut s = session();
    let tile = rects(&mut s, 2);
    select(&mut s, &tile);
    let design = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    select(&mut s, &[design]);
    s.execute("graph.design", &json!({"new": "Tile"})).unwrap();
    assert!(matches!(s.doc().unwrap().doc.graph_designs[0].art.kind, NodeKind::Compound { .. }));
    let graph = NodeId(
        s.execute(
            "graph.create",
            &json!({"type": "column", "x": 100, "y": 100, "width": 200, "height": 150, "series": ["X", "A"], "rows": [[10, 20], [20, 30]]}),
        )
        .unwrap()["id"]
            .as_u64()
            .unwrap(),
    );
    // A column series keeps a marker design it was given as a line series, and does not draw it.
    s.edit("Name a marker design on a column series", |d, _| {
        let mut extras = d.node_mut(graph).unwrap().extras_mut();
        let spec = extras.graph.as_deref_mut().unwrap();
        spec.series_markers = vec![Some("Tile".into()), Some("Tile".into())];
        Ok(())
    })
    .unwrap();
    let d = &s.doc().unwrap().doc;
    let series = d.node(graph).unwrap().children().into_iter().flatten().find(|n| n.extras().series_index.is_some()).unwrap();
    let group = series.id;
    let marks: Vec<NodeId> = series
        .children()
        .into_iter()
        .flatten()
        .filter(|m| matches!(m.kind, NodeKind::Path { .. }) && !m.appearance.fill_paint().is_none())
        .map(|m| m.id)
        .collect();
    assert!(marks.len() >= 2);
    let marks = &marks[..2];
    select(&mut s, marks);
    let compound = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    assert_eq!(s.doc().unwrap().doc.parent_of(compound), Some(group));
    for ids in [vec![compound], vec![group], vec![graph]] {
        s.execute(C, &json!({"scheme": "gray", "min": 40, "max": 40, "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()})).unwrap();
        assert_eq!(fill(&s, compound), Paint::solid(Color::gray(0.4)), "{ids:?}");
        s.execute("edit.undo", &json!({})).unwrap();
    }
}

#[test]
fn grouped_paths_in_a_graph_series_keep_their_fills_as_for_paint_set_fill() {
    for kind in ["column", "line", "scatter"] {
        let mut s = session();
        let graph = NodeId(
            s.execute(
                "graph.create",
                &json!({"type": kind, "x": 100, "y": 100, "width": 200, "height": 150, "series": ["X", "A"], "rows": [[10, 20], [20, 30]]}),
            )
            .unwrap()["id"]
                .as_u64()
                .unwrap(),
        );
        let d = &s.doc().unwrap().doc;
        let series = d.node(graph).unwrap().children().into_iter().flatten().find(|n| n.extras().series_index.is_some()).unwrap();
        let group = series.id;
        let marks: Vec<NodeId> = series
            .children()
            .into_iter()
            .flatten()
            .filter(|m| matches!(m.kind, NodeKind::Path { .. }) && !m.appearance.fill_paint().is_none())
            .map(|m| m.id)
            .collect();
        assert!(marks.len() >= 2, "{kind}");
        let marks = &marks[..2];
        select(&mut s, marks);
        let nested = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
        assert_eq!(s.doc().unwrap().doc.parent_of(nested), Some(group), "{kind}");
        let before = fills(&s, marks);
        select(&mut s, &[graph]);
        // `paint.setFill` on the graph leaves a group inside a series alone, as design art; so does this command.
        s.execute("paint.setFill", &json!({"color": "#aa0000"})).unwrap();
        let after_set_fill = fills(&s, marks);
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute(C, &json!({"scheme": "gray", "min": 40, "max": 40})).unwrap();
        assert_eq!(fills(&s, marks), before, "{kind}");
        assert_eq!(after_set_fill, before, "{kind}: paint.setFill keeps grouped marks too");
    }
}

#[test]
fn generated_compound_design_copies_in_a_graph_series_keep_their_fills() {
    // `legacy` clears the design flags and keeps the series' design reference; `flag_only` keeps the flags and clears the
    // reference, so each check keeps the copies' fills on its own.
    let modes = [(false, false), (true, false), (false, true)];
    for (kind, (legacy, flag_only)) in ["column", "line", "scatter"].into_iter().flat_map(|kind| modes.map(|mode| (kind, mode))) {
        let mut s = session();
        let marks = rects(&mut s, 2);
        select(&mut s, &marks);
        let compound = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());
        s.execute("paint.setFill", &json!({"ids": [compound.0], "color": "#336699"})).unwrap();
        select(&mut s, &[compound]);
        s.execute("graph.design", &json!({"new": "Tile"})).unwrap();
        let graph = NodeId(
            s.execute(
                "graph.create",
                &json!({"type": kind, "x": 100, "y": 100, "width": 200, "height": 150, "series": ["X", "A"], "rows": [[10, 20], [20, 30]]}),
            )
            .unwrap()["id"]
                .as_u64()
                .unwrap(),
        );
        s.execute(if kind == "column" { "graph.column" } else { "graph.marker" }, &json!({"id": graph.0, "design": "Tile"})).unwrap();
        let d = &s.doc().unwrap().doc;
        let series = d.node(graph).unwrap().children().into_iter().flatten().find(|n| n.extras().series_index.is_some()).unwrap();
        let group = series.id;
        let copies: Vec<NodeId> =
            series.children().into_iter().flatten().filter(|m| matches!(m.kind, NodeKind::Compound { .. })).map(|m| m.id).collect();
        assert!(!copies.is_empty(), "{kind}: the generated compound is directly in the series group");
        for id in &copies {
            assert!(d.node(*id).unwrap().extras().graph_design_art, "{kind}");
            assert!(super::is_design_art(d, *id), "{kind}");
        }
        let mut art = vec![];
        series.walk(&mut |n| {
            if super::is_design_art(d, n.id) {
                art.push(n.id);
            }
        });
        if legacy {
            s.edit("Clear graph design flags", |d, _| {
                for id in &art {
                    d.node_mut(*id).unwrap().extras_mut().graph_design_art = false;
                }
                Ok(())
            })
            .unwrap();
        }
        if flag_only {
            s.edit("Clear series design reference", |d, _| {
                let mut extras = d.node_mut(graph).unwrap().extras_mut();
                let spec = extras.graph.as_deref_mut().unwrap();
                spec.series_columns.iter_mut().for_each(|c| *c = None);
                spec.series_markers.iter_mut().for_each(|m| *m = None);
                Ok(())
            })
            .unwrap();
            for id in &copies {
                assert!(s.doc().unwrap().doc.node(*id).unwrap().extras().graph_design_art, "{kind}");
            }
        }
        let before = fills(&s, &art);
        let runs = if flag_only { vec![copies.clone()] } else { vec![vec![graph], vec![group], copies] };
        for ids in runs {
            s.execute(C, &json!({"scheme": "gray", "min": 40, "max": 40, "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()})).unwrap();
            assert_eq!(fills(&s, &art), before, "{kind}, legacy: {legacy}, flag only: {flag_only}: {ids:?}");
        }
    }
}

#[test]
fn hidden_or_locked_compound_members_given_by_id_keep_the_compounds_fill() {
    for hide in [true, false] {
        let mut s = session();
        let [a, b] = [0.0, 2.0].map(|x| rect(&mut s, x));
        select(&mut s, &[a, b]);
        let compound = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());
        s.execute("object.setProps", &if hide { json!({"id": a.0, "visible": false}) } else { json!({"id": a.0, "locked": true}) }).unwrap();
        let member = s.doc().unwrap().doc.node(a).unwrap();
        assert!(if hide { !member.visible } else { member.locked });
        let parent = s.doc().unwrap().doc.node(compound).unwrap();
        assert!(parent.visible && !parent.locked);
        let before = s.doc().unwrap().doc.clone();
        let n = steps(&s);
        assert_eq!(s.execute(C, &json!({"ids": [a.0], "scheme": "gray", "min": 30, "max": 30})).unwrap()["count"], json!(0), "hidden: {hide}");
        assert_eq!(fill(&s, compound), before.node(compound).unwrap().appearance.fill_paint());
        assert!(*s.doc().unwrap().doc == *before);
        assert_eq!(steps(&s), n);
    }
}

#[test]
fn seeded_colors_follow_ids_order_without_repeating_objects() {
    let mut s = session();
    let ids = rects(&mut s, 3);
    s.execute(C, &json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>(), "seed": 7})).unwrap();
    let first = fills(&s, &ids);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.execute(C, &json!({"ids": [ids[2].0, ids[0].0, ids[2].0, ids[1].0], "seed": 7})).unwrap()["count"], json!(3));
    assert_eq!(fills(&s, &[ids[2], ids[0], ids[1]]), first);
}

#[test]
fn nested_members_color_the_outermost_compound_unless_an_ancestor_is_blocked() {
    for blocked in ["none", "hidden", "locked", "artboard"] {
        let mut s = session();
        let [a, b, c] = [0.0, 2.0, 4.0].map(|x| rect(&mut s, x));
        select(&mut s, &[a]);
        let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
        select(&mut s, &[group, b]);
        let inner = NodeId(s.execute("object.compoundShape.make", &json!({})).unwrap()["id"].as_u64().unwrap());
        select(&mut s, &[inner, c]);
        let outer = NodeId(s.execute("object.compoundShape.make", &json!({})).unwrap()["id"].as_u64().unwrap());
        match blocked {
            "hidden" => {
                s.execute("object.setProps", &json!({"id": group.0, "visible": false})).unwrap();
            }
            "locked" => {
                s.execute("object.setProps", &json!({"id": inner.0, "locked": true})).unwrap();
            }
            "artboard" => {
                s.execute("artboard.setProps", &json!({"index": 0, "locked": true})).unwrap();
            }
            _ => {}
        }
        let before = s.doc().unwrap().doc.clone();
        let members = fills(&s, &[a, b, c, group, inner]);
        let n = steps(&s);
        let r = s.execute(C, &json!({"ids": [a.0], "scheme": "gray", "min": 30, "max": 30})).unwrap();
        assert_eq!(fills(&s, &[a, b, c, group, inner]), members, "{blocked}");
        if blocked == "none" {
            assert_eq!(r["count"], json!(1));
            assert_eq!(fill(&s, outer), Paint::solid(Color::gray(0.3)));
            assert_eq!(steps(&s), n + 1);
            s.execute("edit.undo", &json!({})).unwrap();
        } else {
            assert_eq!(r["count"], json!(0), "{blocked}");
            assert_eq!(steps(&s), n, "{blocked}");
        }
        assert!(*s.doc().unwrap().doc == *before, "{blocked}");
    }
}

#[test]
fn an_invalid_series_index_keeps_ordinary_subgroups_reachable() {
    let mut s = session();
    let graph = NodeId(
        s.execute("graph.create", &json!({"type": "column", "x": 100, "y": 100, "width": 200, "height": 150, "series": ["A"], "rows": [[20], [30]]}))
            .unwrap()["id"]
            .as_u64()
            .unwrap(),
    );
    let series = s.doc().unwrap().doc.node(graph).unwrap().children().unwrap().iter().find(|n| n.extras().series_index == Some(0)).unwrap();
    let group = series.id;
    let marks: Vec<NodeId> = series.children().unwrap().iter().filter(|n| matches!(n.kind, NodeKind::Path { .. })).map(|n| n.id).collect();
    assert!(!marks.is_empty());
    select(&mut s, &marks);
    s.execute("object.group", &json!({})).unwrap();
    s.edit("Set series index", |d, _| {
        d.node_mut(group).unwrap().extras_mut().series_index = Some(u32::MAX);
        Ok(())
    })
    .unwrap();
    let before = fills(&s, &marks);
    let r = s.execute(C, &json!({"ids": [group.0], "scheme": "gray", "min": 30, "max": 30})).unwrap();
    assert_eq!(r["count"], json!(marks.len()));
    assert!(fills(&s, &marks).iter().all(|p| *p == Paint::solid(Color::gray(0.3))));
    assert_ne!(fills(&s, &marks), before);
    assert!(s.doc().unwrap().doc.node(graph).unwrap().extras().graph.as_ref().unwrap().series_paints.is_empty());
}

#[test]
fn a_tint_swatch_with_a_deleted_base_is_refused_without_a_change() {
    let mut s = session();
    let ids = rects(&mut s, 2);
    select(&mut s, &ids);
    s.execute("swatch.new", &json!({"name": "Ink", "color": "#e01020", "spot": true})).unwrap();
    let tint = s.execute("swatch.new", &json!({"name": "Pale", "swatch": "Ink", "tint": 40})).unwrap()["name"].as_str().unwrap().to_string();
    s.execute("swatch.delete", &json!({"name": "Ink", "unlink": false})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert!(d.swatch("Ink").is_none());
    assert_eq!(d.swatch_link(&tint), Some(("Ink".to_string(), 0.4)));
    let before = d.clone();
    let n = steps(&s);
    let e = s.execute(C, &json!({"scheme": "tint", "swatch": tint, "min": 10, "max": 80})).unwrap_err().to_string();
    assert!(e.contains("base swatch `Ink`"), "{e}");
    assert!(*s.doc().unwrap().doc == *before);
    assert_eq!(steps(&s), n);
}

#[test]
fn an_inverted_range_that_rounds_to_equal_f32_bounds_is_refused() {
    let mut s = session();
    let a = rect(&mut s, 0.0);
    select(&mut s, &[a]);
    s.execute("swatch.new", &json!({"name": "Ink", "color": "#e01020", "spot": true})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let n = steps(&s);
    for p in [json!({"scheme": "gray", "min": 50.0000001, "max": 50}), json!({"scheme": "tint", "swatch": "Ink", "min": 50.0000001, "max": 50})] {
        let e = s.execute(C, &p).unwrap_err().to_string();
        assert!(e.contains("`min` is greater than `max`"), "{p}: {e}");
        assert!(*s.doc().unwrap().doc == *before);
        assert_eq!(steps(&s), n);
    }
}

#[test]
fn no_undo_step_when_no_fill_changes() {
    let mut s = session();
    let ids = rects(&mut s, 2);
    select(&mut s, &ids);
    s.execute(C, &json!({"scheme": "gray", "min": 40, "max": 40})).unwrap();
    let n = steps(&s);
    let r = s.execute(C, &json!({"scheme": "gray", "min": 40, "max": 40})).unwrap();
    assert_eq!((r["count"].clone(), steps(&s)), (json!(0), n), "the same grays again");
    // Only unfilled objects: nothing to color.
    s.execute("paint.setFill", &json!({"none": true})).unwrap();
    let n = steps(&s);
    assert_eq!(s.execute(C, &json!({})).unwrap()["count"], json!(0));
    assert_eq!(steps(&s), n);
}

#[test]
fn bad_params_are_refused() {
    let mut s = session();
    let a = rect(&mut s, 0.0);
    select(&mut s, &[a]);
    s.execute("swatch.new", &json!({"name": "Process", "color": "#336699"})).unwrap();
    s.execute("swatch.new", &json!({"name": "Ink", "color": "#e01020", "spot": true})).unwrap();
    let (before, n) = (s.doc().unwrap().doc.clone(), steps(&s));
    let bad: [(Value, &str); 14] = [
        (json!({"scheme": "rainbow"}), "`scheme` must be color, tint or gray"),
        (json!({"scheme": 3}), "`scheme` must be a string"),
        (json!({"min": 10}), "`min` and `max` go with scheme tint or gray"),
        (json!({"scheme": "gray", "swatch": "Ink"}), "`swatch` goes with scheme tint"),
        (json!({"scheme": "gray", "min": -1}), "`min` must be from 0 to 100"),
        (json!({"scheme": "gray", "max": 101}), "`max` must be from 0 to 100"),
        (json!({"scheme": "gray", "min": 80, "max": 20}), "`min` is greater than `max`"),
        (json!({"scheme": "gray", "max": "50"}), "`max` must be a number"),
        (json!({"scheme": "tint"}), "scheme tint needs a `swatch`"),
        (json!({"scheme": "tint", "swatch": "Nope"}), "no swatch `Nope`"),
        (json!({"scheme": "tint", "swatch": "Process"}), "is a process colour"),
        (json!({"seed": -1}), "`seed` must be a whole number"),
        (json!({"seed": 1.5}), "`seed` must be a whole number"),
        (json!({"ids": [999_999]}), "no such object id"),
    ];
    for (p, want) in bad {
        let e = s.execute(C, &p).unwrap_err().to_string();
        assert!(e.contains(want), "{p}: {e}");
    }
    assert_eq!(steps(&s), n);
    assert!(*s.doc().unwrap().doc == *before, "the document is unchanged");
}

#[test]
fn art_on_a_locked_artboard_given_by_id_keeps_its_fill() {
    let mut s = session();
    let a = rect(&mut s, 0.0);
    let before = fill(&s, a);
    s.execute("artboard.setProps", &json!({"index": 0, "locked": true})).unwrap();
    let n = steps(&s);
    assert_eq!(s.execute(C, &json!({"ids": [a.0], "seed": 3})).unwrap()["count"], json!(0));
    assert_eq!(fill(&s, a), before);
    assert_eq!(steps(&s), n);
}
