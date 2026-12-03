use serde_json::json;

use super::*;

const A4: (f64, f64) = (210.0, 297.0);

#[test]
fn fills_a4_with_50_by_30_items_and_3_gap() {
    assert_eq!(fill_counts(A4.0, A4.1, 0.0, 50.0, 30.0, 3.0, 3.0), (9, 4));
    assert_eq!(fill_counts(A4.0, A4.1, 5.0, 50.0, 30.0, 3.0, 3.0), (8, 3));
    assert_eq!(fill_counts(40.0, 297.0, 0.0, 50.0, 30.0, 3.0, 3.0), (9, 0));
}

#[test]
fn layout_places_cells_at_the_pitch_and_alternates_rotation() {
    let c = layout(50.0, 30.0, 3.0, 3.0, 9, 4, Alternate::Columns);
    assert_eq!(c.len(), 36);
    let at = |r: usize, k: usize| c[r * 4 + k];
    assert_eq!((at(0, 0).dx, at(0, 0).dy), (0.0, 0.0));
    assert_eq!((at(2, 3).dx, at(2, 3).dy), (159.0, 66.0));
    assert_eq!(c.iter().filter(|c| c.turned).count(), 18);
    assert!(at(4, 1).turned && at(4, 3).turned && !at(4, 0).turned && !at(4, 2).turned);
    let rows = layout(50.0, 30.0, 3.0, 3.0, 3, 2, Alternate::Rows);
    assert_eq!(rows.iter().map(|c| c.turned).collect::<Vec<_>>(), [false, false, true, true, false, false]);
    assert!(layout(50.0, 30.0, 3.0, 3.0, 3, 2, Alternate::None).iter().all(|c| !c.turned));
}

fn setup() -> (Session, u64) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 210, "height": 297})).unwrap();
    let id = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 50, "height": 30})).unwrap()["id"].as_u64().unwrap();
    (s, id)
}

fn bounds(s: &Session, id: u64) -> (f64, f64, f64, f64) {
    let b = s.doc().unwrap().doc.node(NodeId(id)).unwrap().geometric_bounds().unwrap();
    (b.x0, b.y0, b.x1, b.y1)
}

fn undo_steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

#[test]
fn creates_the_grid_in_one_undo_step_and_undoes_cleanly() {
    let (mut s, _) = setup();
    let (before, steps) = (s.doc().unwrap().doc.clone(), undo_steps(&s));
    let r = s.execute(CMD, &json!({"rows": 2, "columns": 3, "gap": 3})).unwrap();
    assert_eq!((r["count"].clone(), r["rows"].clone(), r["columns"].clone()), (json!(6), json!(2), json!(3)));
    assert_eq!(undo_steps(&s), steps + 1);
    let ids: Vec<u64> = r["ids"].as_array().unwrap().iter().map(|i| i.as_u64().unwrap()).collect();
    assert_eq!(bounds(&s, ids[0]), (0.0, 0.0, 50.0, 30.0));
    assert_eq!(bounds(&s, ids[4]), (53.0, 33.0, 103.0, 63.0));
    assert_eq!(bounds(&s, ids[5]), (106.0, 33.0, 156.0, 63.0));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(undo_steps(&s), steps);
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.artboards.len(), before.artboards.len());
    assert!(d.node(NodeId(ids[0])).is_some());
    assert!(ids[1..].iter().all(|i| d.node(NodeId(*i)).is_none()));
}

#[test]
fn fill_sheet_with_margin_moves_the_first_copy_to_the_corner() {
    let (mut s, _) = setup();
    let r = s.execute(CMD, &json!({"fill": true, "gap": 3, "margin": 0})).unwrap();
    assert_eq!((r["rows"].clone(), r["columns"].clone(), r["count"].clone()), (json!(9), json!(4), json!(36)));
    let (mut s, _) = setup();
    let r = s.execute(CMD, &json!({"fill": true, "gap": 3, "margin": 5})).unwrap();
    assert_eq!(r["count"], json!(24));
    let first = r["ids"][0].as_u64().unwrap();
    assert_eq!(bounds(&s, first), (5.0, 5.0, 55.0, 35.0));
}

#[test]
fn fill_places_every_cell_from_the_original_when_it_starts_away_from_the_margin() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 210, "height": 297})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 20, "y": 40, "width": 50, "height": 30})).unwrap();
    let r = s.execute(CMD, &json!({"fill": true, "gap": 3, "margin": 5, "rotate": "columns"})).unwrap();
    let ids: Vec<u64> = r["ids"].as_array().unwrap().iter().map(|i| i.as_u64().unwrap()).collect();
    assert_eq!((r["rows"].clone(), r["columns"].clone()), (json!(8), json!(3)));
    assert_eq!(bounds(&s, ids[0]), (5.0, 5.0, 55.0, 35.0));
    assert_eq!(bounds(&s, ids[1]), (58.0, 5.0, 108.0, 35.0));
    assert_eq!(bounds(&s, ids[2]), (111.0, 5.0, 161.0, 35.0));
    assert_eq!(bounds(&s, ids[3]), (5.0, 38.0, 55.0, 68.0));
}

#[test]
fn alternate_columns_turn_by_180_degrees_about_the_cell_center() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 210, "height": 297})).unwrap();
    let id = s.execute("shape.polygon", &json!({"cx": 25, "cy": 15, "radius": 10, "sides": 3})).unwrap()["id"].as_u64().unwrap();
    let b0 = bounds(&s, id);
    let r = s.execute(CMD, &json!({"rows": 1, "columns": 2, "gap": 4, "rotate": "columns"})).unwrap();
    let ids: Vec<u64> = r["ids"].as_array().unwrap().iter().map(|i| i.as_u64().unwrap()).collect();
    let (w, b1) = (b0.2 - b0.0, bounds(&s, ids[1]));
    assert!((b1.0 - (b0.0 + w + 4.0)).abs() < 1e-6 && ((b1.2 - b1.0) - w).abs() < 1e-6);
    assert!((b1.1 - b0.1).abs() < 1e-6 && (b1.3 - b0.3).abs() < 1e-6);
    let tri = |s: &Session, id: u64| format!("{:?}", s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind);
    assert_ne!(tri(&s, ids[0]), tri(&s, ids[1]));
}

#[test]
fn a_cut_contour_stays_grouped_with_its_artwork_in_every_copy() {
    let (mut s, art) = setup();
    let cut = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 50, "height": 30})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [art, cut]})).unwrap();
    let r = s.execute(CMD, &json!({"rows": 1, "columns": 3, "gap": 2, "cutId": cut})).unwrap();
    assert_eq!(r["count"], json!(3));
    let d = &s.doc().unwrap().doc;
    for id in r["ids"].as_array().unwrap() {
        let n = d.node(NodeId(id.as_u64().unwrap())).unwrap();
        assert!(matches!(n.kind, vectorcraft_doc::NodeKind::Group { .. }));
        let mut paths = 0;
        n.walk(&mut |c| paths += usize::from(matches!(c.kind, vectorcraft_doc::NodeKind::Path { .. })));
        assert_eq!(paths, 2);
    }
}

#[test]
fn rejects_bad_params_and_a_selection_that_does_not_fit() {
    let (mut s, _) = setup();
    assert!(s.execute(CMD, &json!({"rows": 0})).is_err());
    assert!(s.execute(CMD, &json!({"rows": 1000, "columns": 1000})).is_err());
    assert!(s.execute(CMD, &json!({"rotate": "diagonal"})).is_err());
    assert!(s.execute(CMD, &json!({"cutId": 999999})).is_err());
    assert!(s.execute(CMD, &json!({"fill": true, "sheet": {"x": 0, "y": 0, "width": 40, "height": 40}})).is_err());
    let mut e = Session::new();
    e.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    assert!(e.execute(CMD, &json!({})).is_err());
}

#[test]
fn rejects_a_grid_whose_copies_would_hold_too_many_objects() {
    let (mut s, _) = setup();
    for i in 1..25 {
        s.execute("shape.rectangle", &json!({"x": i, "y": 0, "width": 10, "height": 10})).unwrap();
    }
    s.execute("select.all", &json!({})).unwrap();
    let (count, steps) = (s.doc().unwrap().doc.node_count(), undo_steps(&s));
    // 25 objects and the group they go into, in each of 9,999 copies, are more than the limit,
    // though the cells are not.
    let e = s.execute(CMD, &json!({"rows": 100, "columns": 100})).unwrap_err();
    assert!(e.to_string().contains("objects"), "{e}");
    assert_eq!((s.doc().unwrap().doc.node_count(), undo_steps(&s)), (count, steps));
}

#[test]
fn rejects_a_negative_margin_and_gaps_that_fold_the_grid_back() {
    let (mut s, _) = setup();
    let steps = undo_steps(&s);
    assert!(s.execute(CMD, &json!({"fill": true, "margin": -5})).is_err());
    assert!(s.execute(CMD, &json!({"rows": 1, "columns": 3, "gapX": -50})).is_err());
    assert!(s.execute(CMD, &json!({"rows": 3, "columns": 1, "gapY": -40})).is_err());
    assert!(s.execute(CMD, &json!({"fill": true, "gap": -50})).is_err());
    assert_eq!(undo_steps(&s), steps, "a refusal records no undo step");
    let r = s.execute(CMD, &json!({"rows": 1, "columns": 2, "gapX": -10})).unwrap();
    assert_eq!(bounds(&s, r["ids"][1].as_u64().unwrap()), (40.0, 0.0, 90.0, 30.0), "a gap above minus the width overlaps neighbors");
}

#[test]
fn copies_go_in_with_one_walk_of_the_document_whatever_the_count() {
    let walks = |columns: u64| {
        let (mut s, _) = setup();
        for i in 0..50 {
            s.execute("shape.rectangle", &json!({"x": 0, "y": 100 + i, "width": 5, "height": 5})).unwrap();
        }
        let id = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 2, "height": 2})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [id]})).unwrap();
        let before = vectorcraft_doc::tree_walks();
        let r = s.execute(CMD, &json!({"rows": 1, "columns": columns, "gap": 1})).unwrap();
        assert_eq!(r["count"], json!(columns));
        vectorcraft_doc::tree_walks() - before
    };
    assert_eq!(walks(40), walks(2), "the walks of the document do not grow with the number of copies");
}

#[test]
fn the_last_cells_copy_sits_directly_above_the_original() {
    let (mut s, id) = setup();
    let r = s.execute(CMD, &json!({"rows": 1, "columns": 3, "gap": 1})).unwrap();
    let ids: Vec<u64> = r["ids"].as_array().unwrap().iter().map(|i| i.as_u64().unwrap()).collect();
    let d = &s.doc().unwrap().doc;
    let order: Vec<u64> = d.layers[0].children().unwrap().iter().map(|n| n.id.0).collect();
    assert_eq!(order, [id, ids[2], ids[1]]);
}

#[test]
fn fill_ignores_explicit_counts() {
    let (mut s, _) = setup();
    let r = s.execute(CMD, &json!({"fill": true, "rows": 0, "columns": 0, "gap": 3})).unwrap();
    assert_eq!((r["rows"].clone(), r["columns"].clone()), (json!(9), json!(4)));
    assert!(s.execute(CMD, &json!({"rows": 0})).is_err());
}

#[test]
fn fractional_gaps_are_exact_except_for_pixel_aligned_objects_which_stay_on_the_grid() {
    let gap = |aligned: bool| {
        let (mut s, id) = setup();
        if aligned {
            s.execute("object.setPixelAligned", &json!({"ids": [id], "on": true})).unwrap();
        }
        let r = s.execute(CMD, &json!({"rows": 1, "columns": 2, "gapX": 0.5})).unwrap();
        let ids: Vec<u64> = r["ids"].as_array().unwrap().iter().map(|i| i.as_u64().unwrap()).collect();
        let (a, c) = (bounds(&s, ids[0]), bounds(&s, ids[1]));
        (c.0 - a.2, c.0 - a.0)
    };
    assert!((gap(false).0 - 0.5).abs() < 1e-9);
    let pitch = gap(true).1;
    assert!((pitch - pitch.round()).abs() < 1e-9);
}

#[test]
fn fill_picks_the_artboard_of_the_selection_not_of_the_cut_contour() {
    let first_x = |sheet: Option<Value>| {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        s.execute("artboard.new", &json!({"x": 100, "y": 0, "width": 100, "height": 100})).unwrap();
        let art = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 60, "height": 20})).unwrap()["id"].as_u64().unwrap();
        let cut = s.execute("shape.rectangle", &json!({"x": 105, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [art, cut]})).unwrap();
        let mut p = json!({"fill": true, "cutId": cut});
        if let Some(sh) = sheet {
            p["sheet"] = sh;
        }
        let r = s.execute(CMD, &p).unwrap();
        bounds(&s, r["ids"][0].as_u64().unwrap()).0
    };
    let default = first_x(None);
    let explicit = first_x(Some(json!({"x": 100, "y": 0, "width": 100, "height": 100})));
    assert!((explicit - default - 100.0).abs() < 1e-9);
}
