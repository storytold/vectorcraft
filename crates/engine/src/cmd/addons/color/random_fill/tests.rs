//! Randomize Fill Colors: the colors each scheme gives, which objects take them, one undo step, and
//! bad params refused without a change.

use serde_json::json;
use vectorcraft_color::Paint;
use vectorcraft_doc::{NodeId, NodeKind};

use crate::Session;

include!("../../../../tests/support/cmd/addons/color/random_fill/tests.rs");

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
