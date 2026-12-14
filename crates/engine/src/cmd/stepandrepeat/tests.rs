use serde_json::json;
use vectorcraft_color::{Color, Paint};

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
fn a_single_unchanged_cell_keeps_undo_and_redo() {
    for fill in [false, true] {
        let (mut s, id) = setup();
        let copies = s.execute(CMD, &json!({"columns": 2})).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        let steps = undo_steps(&s);
        let redo = s.doc().unwrap().history.redo.len();
        assert!(redo > 0);
        let r = s.execute(CMD, &json!({"fill": fill, "sheet": {"x": 0, "y": 0, "width": 50, "height": 30}})).unwrap();
        assert_eq!(r, json!({"ids": [id], "rows": 1, "columns": 1, "count": 1}));
        assert_eq!(bounds(&s, id), (0.0, 0.0, 50.0, 30.0));
        assert_eq!(undo_steps(&s), steps);
        assert_eq!(s.doc().unwrap().history.redo.len(), redo);
        s.execute("edit.redo", &json!({})).unwrap();
        let copy = copies["ids"][1].as_u64().unwrap();
        assert_eq!(bounds(&s, copy), (50.0, 0.0, 100.0, 30.0));
    }
}

#[test]
fn a_single_unchanged_cell_clears_the_layer_target_in_one_undo_step() {
    for fill in [false, true] {
        let (mut s, id) = setup();
        let layer = s.doc().unwrap().doc.layers[0].id;
        s.execute("layer.target", &json!({"id": layer.0})).unwrap();
        let before = s.doc().unwrap().selection.clone();
        assert_eq!(before.objects, [NodeId(id)]);
        assert_eq!(before.target, Some(layer));
        let steps = undo_steps(&s);
        let sheet = json!({"x": 0, "y": 0, "width": 50, "height": 30});
        let r = s.execute(CMD, &json!({"fill": fill, "sheet": sheet})).unwrap();
        assert_eq!(r, json!({"ids": [id], "rows": 1, "columns": 1, "count": 1}));
        let mut expected = before.clone();
        expected.set([NodeId(id)]);
        assert_eq!(s.doc().unwrap().selection, expected);
        assert_eq!(bounds(&s, id), (0.0, 0.0, 50.0, 30.0));
        assert_eq!(undo_steps(&s), steps + 1);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().selection, before);
        assert_eq!(undo_steps(&s), steps);
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().selection, expected);
        assert_eq!(undo_steps(&s), steps + 1);
    }
}

#[test]
fn a_single_unchanged_cell_records_the_resolved_patterns_setting() {
    for fill in [false, true] {
        for patterns in [false, true] {
            let (mut s, id) = setup();
            s.execute("object.pattern.make", &json!({"name": "Dots", "width": 50, "height": 30})).unwrap();
            s.execute("object.pattern.done", &json!({})).unwrap();
            s.execute("paint.setFill", &json!({"ids": [id], "swatch": "Dots"})).unwrap();
            s.execute("select.set", &json!({"ids": [id]})).unwrap();
            s.prefs.transform_pattern_tiles = patterns;
            let sheet = json!({"x": 0, "y": 0, "width": 50, "height": 30});
            for explicit in [false, true] {
                let mut params = json!({"fill": fill, "sheet": sheet});
                let expected = if explicit { !patterns } else { patterns };
                if explicit {
                    params["patterns"] = json!(expected);
                }
                let start = s.journal.len();
                let steps = undo_steps(&s);
                let r = s.execute(CMD, &params).unwrap();
                assert_eq!(r, json!({"ids": [id], "rows": 1, "columns": 1, "count": 1}));
                params["patterns"] = json!(expected);
                assert_eq!(s.journal_for_action(start), [(CMD.to_string(), params)]);
                assert_eq!(undo_steps(&s), steps);
            }
        }
    }
}

#[test]
fn a_single_unchanged_cell_selects_the_compound_in_one_undo_step() {
    for fill in [false, true] {
        let (mut s, member) = setup();
        let inner_params = json!({"x": 10, "y": 5, "width": 20, "height": 10});
        let inner = s.execute("shape.rectangle", &inner_params).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [member, inner]})).unwrap();
        let compound = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap();
        let before = bounds(&s, compound);
        s.execute(CMD, &json!({"columns": 2})).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        s.select(|_, sel| sel.set([NodeId(member)])).unwrap();
        assert_eq!(s.doc().unwrap().selection.objects, [NodeId(member)]);
        let steps = undo_steps(&s);
        let redo = s.doc().unwrap().history.redo.len();
        assert!(redo > 0);
        let sheet = json!({"x": 0, "y": 0, "width": 50, "height": 30});
        let r = s.execute(CMD, &json!({"fill": fill, "sheet": sheet})).unwrap();
        assert_eq!(r, json!({"ids": [compound], "rows": 1, "columns": 1, "count": 1}));
        assert_eq!(s.doc().unwrap().selection.objects, [NodeId(compound)]);
        assert_eq!(bounds(&s, compound), before);
        assert_eq!(undo_steps(&s), steps + 1);
        assert!(s.doc().unwrap().history.redo.is_empty());
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().selection.objects, [NodeId(member)]);
        assert_eq!(bounds(&s, compound), before);
        assert_eq!(undo_steps(&s), steps);
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().selection.objects, [NodeId(compound)]);
        assert_eq!(bounds(&s, compound), before);
        assert_eq!(undo_steps(&s), steps + 1);
    }
}

#[test]
fn a_single_unchanged_cell_selects_the_whole_path_in_one_undo_step() {
    for fill in [false, true] {
        let (mut s, id) = setup();
        let id = NodeId(id);
        s.select(|_, sel| {
            sel.set([id]);
            sel.anchors.insert(id, [(0, 0), (0, 1)].into_iter().collect());
        })
        .unwrap();
        let before = s.doc().unwrap().selection.clone();
        let steps = undo_steps(&s);
        let sheet = json!({"x": 0, "y": 0, "width": 50, "height": 30});
        let r = s.execute(CMD, &json!({"fill": fill, "sheet": sheet})).unwrap();
        assert_eq!(r, json!({"ids": [id.0], "rows": 1, "columns": 1, "count": 1}));
        assert_eq!(s.doc().unwrap().selection.objects, [id]);
        assert!(s.doc().unwrap().selection.anchors.is_empty());
        assert!(s.doc().unwrap().selection.segments.is_empty());
        assert_eq!(bounds(&s, id.0), (0.0, 0.0, 50.0, 30.0));
        assert_eq!(undo_steps(&s), steps + 1);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().selection, before);
        assert_eq!(undo_steps(&s), steps);
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().selection.objects, [id]);
        assert!(s.doc().unwrap().selection.anchors.is_empty());
        assert_eq!(undo_steps(&s), steps + 1);
    }
}

#[test]
fn a_single_moved_cell_records_an_undo_step() {
    let (mut s, id) = setup();
    let steps = undo_steps(&s);
    let r = s.execute(CMD, &json!({"fill": true, "sheet": {"x": 5, "y": 5, "width": 50, "height": 30}})).unwrap();
    assert_eq!(r, json!({"ids": [id], "rows": 1, "columns": 1, "count": 1}));
    assert_eq!(bounds(&s, id), (5.0, 5.0, 55.0, 35.0));
    assert_eq!(undo_steps(&s), steps + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(bounds(&s, id), (0.0, 0.0, 50.0, 30.0));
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
fn each_cut_contour_leaves_four_real_bridges_of_measured_width() {
    use craft_geom::kurbo::ParamCurveArclen as _;

    let (mut s, cut) = setup();
    s.edit("Filled cut path with no drawable stroke", |doc, _| {
        let node = doc.node_mut(NodeId(cut)).unwrap();
        node.appearance = vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 0.0).into();
        Ok(())
    })
    .unwrap();
    let r = s.execute(CMD, &json!({"columns": 2, "cutId": cut, "bridges": {"count": 4, "width": 2.25, "placement": "extremes"}})).unwrap();
    for id in r["ids"].as_array().unwrap() {
        let node = s.doc().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap();
        let contour = node.path_data().unwrap();
        assert_eq!(contour.subpaths.len(), 4, "one open cut span lies between each pair of bridges");
        assert!(contour.subpaths.iter().all(|span| !span.closed));
        assert!(!node.appearance.has_visible_fill(), "filling an open cut path would draw an implicit edge across a bridge");
        assert!(node.appearance.has_drawn_stroke(), "converting a filled contour produces visible cut spans");
        let length: f64 = contour.to_bezpath().segments().map(|segment| segment.arclen(1e-7)).sum();
        assert!((length - (160.0 - 4.0 * 2.25)).abs() < 1e-6, "the contour's cut length was {length}");
        let spans = &contour.subpaths;
        for (left, right) in spans.iter().zip(spans.iter().cycle().skip(1)) {
            let gap = left.anchors.last().unwrap().p.distance(right.anchors.first().unwrap().p);
            assert!((gap - 2.25).abs() < 1e-6, "each bridge spans 2.25 points on its straight edge, got {gap}");
        }
    }
}

#[test]
fn cut_bridges_leave_global_edit_matches_untouched() {
    let (mut s, cut) = setup();
    let other = s.execute("shape.rectangle", &json!({"x": 70, "y": 0, "width": 100, "height": 60})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [cut]})).unwrap();
    let global_edit = s.execute("select.globalEdit", &json!({"size": false})).unwrap();
    assert_eq!(global_edit["count"], json!(2));
    let steps = undo_steps(&s);
    let command = json!({"bridges": {"count": 4, "width": 2.25, "placement": "extremes"}});
    assert!(s.execute(CMD, &command).unwrap_err().to_string().contains("Global Edit"));
    let is_closed = |s: &Session, id| s.doc().unwrap().doc.node(NodeId(id)).unwrap().path_data().unwrap().subpaths[0].closed;
    assert!(is_closed(&s, cut) && is_closed(&s, other));
    assert_eq!(undo_steps(&s), steps);

    assert_eq!(s.execute(CMD, &json!({})).unwrap()["ids"], json!([cut]));
    assert_eq!(s.execute("select.globalEdit", &json!({})).unwrap()["active"], json!(false));
    assert_eq!(s.execute(CMD, &command).unwrap()["ids"], json!([cut]));
    assert!(!is_closed(&s, cut) && is_closed(&s, other));
}

#[test]
fn cut_bridges_refuse_unplaced_fallback_gradients_and_keep_placed_paint() {
    use vectorcraft_color::{Gradient, GradientPaint};

    let (mut s, cut) = setup();
    let cut = NodeId(cut);
    let set_fill = |s: &mut Session, paint: Paint| {
        s.edit("Set cut fill", |doc, _| {
            doc.node_mut(cut).unwrap().appearance = vectorcraft_doc::Appearance::basic(paint, Paint::None, 0.0).into();
            Ok(())
        })
        .unwrap();
    };
    let mut gradient = Gradient::default();
    gradient.stops[0].opacity = 0.0;
    let mut gradient = GradientPaint::new(gradient);
    set_fill(&mut s, Paint::Gradient(Box::new(gradient.clone())));
    let steps = undo_steps(&s);
    let command = json!({"bridges": {"count": 1, "width": 70, "placement": "extremes"}});
    assert!(s.execute(CMD, &command).unwrap_err().to_string().contains("gradients that keep their placement"));
    assert_eq!(undo_steps(&s), steps);
    assert!(s.doc().unwrap().doc.node(cut).unwrap().path_data().unwrap().subpaths[0].closed);

    gradient.pin(Rect::new(0.0, 0.0, 50.0, 30.0));
    let placed = Paint::Gradient(Box::new(gradient));
    set_fill(&mut s, placed.clone());
    s.execute(CMD, &command).unwrap();
    let node = s.doc().unwrap().doc.node(cut).unwrap();
    assert!(!node.path_data().unwrap().subpaths[0].closed);
    assert_eq!(node.appearance.stroke_paint(), placed);
}

#[test]
fn cut_bridges_use_drawn_fill_for_the_fallback_stroke() {
    use vectorcraft_color::{Gradient, GradientPaint};

    let (mut s, cut) = setup();
    let cut = NodeId(cut);
    let drawn = Paint::solid(Color::gray(0.6));
    s.edit("Stack invisible fills above the cut fill", |doc, _| {
        let appearance = &mut doc.node_mut(cut).unwrap().appearance;
        **appearance = vectorcraft_doc::Appearance::basic(drawn.clone(), Paint::None, 0.0);
        let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        let mut hidden = vectorcraft_doc::FillLayer::new(gradient);
        hidden.visible = false;
        let mut transparent = vectorcraft_doc::FillLayer::new(Paint::solid(Color::BLACK));
        transparent.opacity = 0.0;
        appearance.items.extend([AppearanceItem::Fill(hidden), AppearanceItem::Fill(transparent)]);
        Ok(())
    })
    .unwrap();
    s.execute(CMD, &json!({"bridges": {"count": 4, "width": 2.25}})).unwrap();
    assert_eq!(s.doc().unwrap().doc.node(cut).unwrap().appearance.stroke_paint(), drawn);
}

#[test]
fn cut_bridges_skip_clear_gradients_when_choosing_cut_paint() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint};
    use vectorcraft_doc::{FillLayer, StrokeLayer};

    let (mut s, cut) = setup();
    let cut = NodeId(cut);
    let black = Paint::solid(Color::BLACK);
    let gray = Paint::solid(Color::gray(0.6));
    for (kind, lower, with_clear_stroke, expected) in [
        (GradientKind::Linear, Paint::None, false, &black),
        (GradientKind::Linear, gray.clone(), true, &gray),
        (GradientKind::Freeform, gray.clone(), false, &gray),
    ] {
        let mut gradient = Gradient { kind, ..Gradient::default() };
        gradient.stops.iter_mut().for_each(|stop| stop.opacity = 0.0);
        let mut gradient = GradientPaint::new(gradient);
        gradient.pin(Rect::new(0.0, 0.0, 50.0, 30.0));
        let paint = Paint::Gradient(Box::new(gradient));
        s.edit("Stack clear paints on a closed contour", |doc, _| {
            let items = &mut doc.node_mut(cut).unwrap().appearance.items;
            *items = [lower, paint.clone(), Paint::None].into_iter().map(|paint| AppearanceItem::Fill(FillLayer::new(paint))).collect();
            if with_clear_stroke {
                items.push(AppearanceItem::Stroke(StrokeLayer::new(paint.clone(), 1.0)));
                let parent = doc.ancestry(cut).unwrap()[0];
                doc.node_mut(parent).unwrap().appearance.items.push(AppearanceItem::Fill(FillLayer::new(paint)));
            }
            Ok(())
        })
        .unwrap();
        s.execute(CMD, &json!({"bridges": {"count": 4, "width": 2.25}})).unwrap();
        let node = s.doc().unwrap().doc.node(cut).unwrap();
        assert!(node.path_data().unwrap().subpaths.iter().all(|span| !span.closed));
        assert_eq!(&node.appearance.stroke_paint(), expected);
        s.execute("edit.undo", &json!({})).unwrap();
    }
}

#[test]
fn cut_bridges_space_subdivisions_equally_between_extremes() {
    use craft_geom::kurbo::{ParamCurveArclen as _, Point};

    let (mut s, cut) = setup();
    let cut = NodeId(cut);
    let steps = undo_steps(&s);
    let spaced = |spacing, width| json!({"bridges": {"spacing": spacing, "width": width, "placement": "extremes"}});
    assert!(s.execute(CMD, &spaced(15.0, 13.5)).unwrap_err().to_string().contains("overlap"));
    assert!(s.execute(CMD, &spaced(0.25, 0.1)).unwrap_err().to_string().contains("512 bridges"));
    assert_eq!(undo_steps(&s), steps);

    s.execute(CMD, &spaced(15.0, 12.0)).unwrap();
    let path = s.doc().unwrap().doc.node(cut).unwrap().path_data().unwrap();
    assert_eq!(path.subpaths.len(), 12);
    for span in &path.subpaths {
        let length: f64 = PathData::single(span.clone()).to_bezpath().segments().map(|seg| seg.arclen(1e-7)).sum();
        assert!(!span.closed && (length - (40.0 / 3.0 - 12.0)).abs() < 1e-6);
    }
    for center in [Point::new(25.0, 0.0), Point::new(50.0, 15.0), Point::new(25.0, 30.0), Point::new(0.0, 15.0)] {
        assert!(
            path.subpaths
                .iter()
                .zip(path.subpaths.iter().cycle().skip(1))
                .any(|(a, b)| { a.anchors.last().unwrap().p.midpoint(b.anchors[0].p).distance(center) < 1e-6 })
        );
    }
}

#[test]
fn cut_bridges_keep_extreme_spacing_at_a_rounded_boundary() {
    let (mut s, _) = setup();
    let cut = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 50.1, "height": 29.9})).unwrap()["id"].as_u64().unwrap();
    let command = |spacing| json!({"bridges": {"spacing": spacing, "width": 25, "placement": "extremes"}});
    let steps = undo_steps(&s);
    assert!(s.execute(CMD, &command(39.99999)).unwrap_err().to_string().contains("overlap"));
    assert_eq!(undo_steps(&s), steps);

    s.execute(CMD, &command(40.0)).expect("a rounded extreme interval should still fit one bridge");
    let path = s.doc().unwrap().doc.node(NodeId(cut)).unwrap().path_data().unwrap();
    assert_eq!(path.subpaths.len(), 4);
    assert!(path.subpaths.iter().all(|span| !span.closed));
}

#[test]
fn cut_bridges_keep_even_spacing_at_a_rounded_perimeter_boundary() {
    let (mut s, _) = setup();
    let cut = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 50.10000000000002, "height": 29.9})).unwrap()["id"].as_u64().unwrap();
    let command = |spacing| json!({"bridges": {"spacing": spacing, "width": 35, "placement": "even"}});
    let steps = undo_steps(&s);
    assert!(s.execute(CMD, &command(39.99999)).unwrap_err().to_string().contains("leave room"));
    assert_eq!(undo_steps(&s), steps);

    s.execute(CMD, &command(40.0)).expect("a rounded perimeter should still fit four bridges");
    let path = s.doc().unwrap().doc.node(NodeId(cut)).unwrap().path_data().unwrap();
    assert_eq!(path.subpaths.len(), 4);
    assert!(path.subpaths.iter().all(|span| !span.closed));
}

#[test]
fn cut_bridges_with_an_extreme_count_leave_room_for_the_cuts() {
    let (mut s, cut) = setup();
    let cut = NodeId(cut);
    let steps = undo_steps(&s);
    let counted = |width| json!({"bridges": {"count": 9, "width": width, "placement": "extremes"}});
    assert!(s.execute(CMD, &counted(14.0)).unwrap_err().to_string().contains("overlap"));
    assert_eq!(undo_steps(&s), steps);
    s.execute(CMD, &counted(12.0)).unwrap();
    let path = s.doc().unwrap().doc.node(cut).unwrap().path_data().unwrap();
    assert_eq!(path.subpaths.len(), 9);
    assert!(path.subpaths.iter().all(|span| !span.closed));
}

#[test]
fn cut_bridges_respect_micropoint_spacing_maxima() {
    use craft_geom::kurbo::{BezPath, ParamCurveArclen as _};

    for (placement, expected_count) in [("even", 10), ("extremes", 12)] {
        let (mut s, cut) = setup();
        let cut = NodeId(cut);
        s.edit("Use a tiny cut contour", |doc, _| {
            let square = BezPath::from_svg("M0 0H0.00001V0.00001H0Z").unwrap();
            let node = doc.node_mut(cut).unwrap();
            *node.path_data_mut().unwrap() = PathData::from_bezpath(&square);
            node.appearance.stroke_mut().unwrap().width = 0.1e-6;
            Ok(())
        })
        .unwrap();
        let (spacing, width) = (4.1e-6, 1.9e-6);
        s.execute(CMD, &json!({"bridges": {"spacing": spacing, "width": width, "placement": placement}})).unwrap();
        let path = s.doc().unwrap().doc.node(cut).unwrap().path_data().unwrap();
        assert_eq!(path.subpaths.len(), expected_count, "{placement}");
        for span in &path.subpaths {
            let length: f64 = PathData::single(span.clone()).to_bezpath().segments().map(|seg| seg.arclen(1e-12)).sum();
            assert!(!span.closed && length + width <= spacing + 1e-12, "{placement} must leave open spans within the requested spacing");
        }
    }
}

#[test]
fn cut_bridges_keep_clear_of_corners_between_extremes() {
    use craft_geom::kurbo::ParamCurveArclen as _;
    use vectorcraft_doc::LineCap;

    for bridges in [json!({"count": 9, "width": 4, "placement": "extremes"}), json!({"spacing": 13.5, "width": 4, "placement": "extremes"})] {
        let (mut s, cut) = setup();
        let cut = NodeId(cut);
        for cap in [LineCap::Square, LineCap::Butt] {
            s.edit("Set a thick cut stroke", |doc, _| {
                let stroke = doc.node_mut(cut).unwrap().appearance.stroke_mut().unwrap();
                stroke.width = 9.0;
                stroke.cap = cap;
                Ok(())
            })
            .unwrap();
            let steps = undo_steps(&s);
            let result = s.execute(CMD, &json!({"bridges": bridges}));
            let path = s.doc().unwrap().doc.node(cut).unwrap().path_data().unwrap();
            if cap == LineCap::Square {
                assert!(result.is_err(), "square caps close a gap in either layout");
                assert_eq!(undo_steps(&s), steps);
                assert!(path.subpaths[0].closed);
                continue;
            }
            result.expect("midpoint subdivision leaves bridges with clear butt caps");
            assert!(path.subpaths.iter().all(|span| !span.closed));
            if let Some(count) = bridges["count"].as_u64() {
                assert_eq!(path.subpaths.len() as u64, count);
            }
            if let Some(spacing) = bridges["spacing"].as_f64() {
                for span in &path.subpaths {
                    let length: f64 = PathData::single(span.clone()).to_bezpath().segments().map(|seg| seg.arclen(1e-7)).sum();
                    assert!(length + 4.0 <= spacing);
                }
            }
        }
    }
}

#[test]
fn cut_bridges_keep_midpoint_validation_within_budget() {
    use craft_geom::kurbo::{BezPath, ParamCurveArclen as _};
    use vectorcraft_doc::StrokeLayer;

    let width = 4.0;
    let spacing = 102.4;
    // Both requests divide the perimeter into 500 equal intervals before the retry.
    for bridges in
        [json!({"count": 500, "width": width, "placement": "extremes"}), json!({"spacing": spacing, "width": width, "placement": "extremes"})]
    {
        let (mut s, cut) = setup();
        let cut = NodeId(cut);
        s.edit("Set a large cut contour with ten distinct butt strokes", |doc, _| {
            let rectangle = BezPath::from_svg("M0 0H18432V7168H0Z").unwrap();
            let node = doc.node_mut(cut).unwrap();
            *node.path_data_mut().unwrap() = PathData::from_bezpath(&rectangle);
            node.appearance.items =
                (41..=50).map(|tenths| AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), f64::from(tenths) / 10.0))).collect();
            Ok(())
        })
        .unwrap();

        s.execute(CMD, &json!({"bridges": bridges})).expect("the clear midpoint layout should fit its paint validation budget");
        let path = s.doc().unwrap().doc.node(cut).unwrap().path_data().unwrap();
        assert!(path.subpaths.iter().all(|span| !span.closed));
        if let Some(count) = bridges["count"].as_u64() {
            assert_eq!(path.subpaths.len() as u64, count);
        } else {
            assert!((500..=512).contains(&path.subpaths.len()));
            for span in &path.subpaths {
                let length: f64 = PathData::single(span.clone()).to_bezpath().segments().map(|seg| seg.arclen(1e-7)).sum();
                assert!(length + width <= spacing);
            }
        }
    }
}

#[test]
fn cut_bridges_retry_when_equal_subdivision_exhausts_its_budget() {
    use craft_geom::kurbo::{BezPath, ParamCurveArclen as _};
    use vectorcraft_doc::StrokeLayer;

    let (mut s, cut) = setup();
    let cut = NodeId(cut);
    s.edit("Add dense segments within a midpoint bridge", |doc, _| {
        let mut rectangle = BezPath::new();
        rectangle.move_to((0.0, 0.0));
        for i in 0..=6_500 {
            rectangle.line_to((44.5 + 0.75 * f64::from(i) / 6_500.0, 0.0));
        }
        rectangle.line_to((50.0, 0.0));
        rectangle.line_to((50.0, 30.0));
        rectangle.line_to((0.0, 30.0));
        rectangle.close_path();
        let node = doc.node_mut(cut).unwrap();
        *node.path_data_mut().unwrap() = PathData::from_bezpath(&rectangle);
        node.appearance.items =
            (20..44).map(|hundredths| AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), f64::from(hundredths) / 100.0))).collect();
        Ok(())
    })
    .unwrap();

    let width = 2.5;
    let spacing = 13.5;
    let steps = undo_steps(&s);
    let even = json!({"bridges": {"count": 12, "width": width, "placement": "even"}});
    assert!(s.execute(CMD, &even).unwrap_err().to_string().contains("too complex to check"));
    assert_eq!(undo_steps(&s), steps);
    assert!(s.doc().unwrap().doc.node(cut).unwrap().path_data().unwrap().subpaths[0].closed);

    for mut bridges in [json!({"count": 12}), json!({"spacing": spacing})] {
        bridges["width"] = json!(width);
        bridges["placement"] = json!("extremes");
        s.execute(CMD, &json!({"bridges": bridges})).expect("midpoint placement cuts away the dense segments");
        let path = s.doc().unwrap().doc.node(cut).unwrap().path_data().unwrap();
        assert!(path.subpaths.iter().all(|span| !span.closed && span.anchors.iter().all(|a| !(44.5..=45.25).contains(&a.p.x) || a.p.y != 0.0)));
        if bridges["count"].is_number() {
            assert_eq!(path.subpaths.len(), 12);
        } else {
            assert!(path.subpaths.len() >= 12);
            for span in &path.subpaths {
                let length: f64 = PathData::single(span.clone()).to_bezpath().segments().map(|seg| seg.arclen(1e-7)).sum();
                assert!(length + width <= spacing);
            }
        }
        s.execute("edit.undo", &json!({})).unwrap();
    }
}

#[test]
fn cut_bridges_limit_the_count_after_subdividing_unequal_extreme_intervals() {
    use craft_geom::kurbo::BezPath;

    let (mut s, cut) = setup();
    let cut = NodeId(cut);
    s.edit("Use a triangular cut contour", |doc, _| {
        let contour = BezPath::from_svg("M0 0L100 0L0 100Z").unwrap();
        let node = doc.node_mut(cut).unwrap();
        *node.path_data_mut().unwrap() = PathData::from_bezpath(&contour);
        node.appearance.stroke_mut().unwrap().width = 0.01;
        Ok(())
    })
    .unwrap();
    let steps = undo_steps(&s);
    // 512 bridges could cover the perimeter at this spacing, but the required extreme centers
    // split it into four intervals that need 513 bridges in total.
    let spacing = (200.0 + 100.0 * 2.0_f64.sqrt()) / 511.99;
    let command = json!({"bridges": {"spacing": spacing, "width": 0.1, "placement": "extremes"}});
    assert!(s.execute(CMD, &command).unwrap_err().to_string().contains("512 bridges"));
    assert_eq!(undo_steps(&s), steps);
    s.execute(CMD, &json!({"bridges": {"spacing": 0.67, "width": 0.1, "placement": "extremes"}})).unwrap();
    let path = s.doc().unwrap().doc.node(cut).unwrap().path_data().unwrap();
    assert_eq!(path.subpaths.len(), 512);
}

fn bridge_stroke_case(inherited: bool, strokes: impl IntoIterator<Item = vectorcraft_doc::StrokeLayer>, accepted: bool) {
    let (mut s, cut) = setup();
    let cut = NodeId(cut);
    s.edit("Set cut stroke", |doc, _| {
        let target = if inherited { doc.ancestry(cut).unwrap()[0] } else { cut };
        doc.node_mut(target).unwrap().appearance.items = strokes.into_iter().map(AppearanceItem::Stroke).collect();
        Ok(())
    })
    .unwrap();
    let steps = undo_steps(&s);
    let result = s.execute(CMD, &json!({"bridges": {"count": 4, "width": 2.25, "placement": "extremes"}}));
    let path = s.doc().unwrap().doc.node(cut).unwrap().path_data().unwrap();
    if accepted {
        assert!(result.is_ok(), "{result:?}");
        assert!(path.subpaths.iter().all(|span| !span.closed));
        assert_eq!(undo_steps(&s), steps + 1);
    } else {
        assert!(result.is_err(), "the stroke must be refused before opening the contour");
        assert!(path.subpaths[0].closed);
        assert_eq!(undo_steps(&s), steps);
    }
}

#[test]
fn cut_bridges_refuse_caps_that_can_close_the_painted_gap() {
    use vectorcraft_doc::{LineCap, StrokeLayer, WidthProfile};

    for inherited in [false, true] {
        for cap in [LineCap::Round, LineCap::Square] {
            let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 8.0);
            stroke.cap = cap;
            bridge_stroke_case(inherited, [stroke.clone()], false);
            stroke.width = 2.0;
            bridge_stroke_case(inherited, [stroke.clone()], true);
            stroke.width = 1.0;
            stroke.profile = Some(WidthProfile { points: vec![(0.0, 3.0, 3.0)] });
            bridge_stroke_case(inherited, [stroke], false);
        }
        bridge_stroke_case(inherited, [StrokeLayer::new(Paint::solid(Color::BLACK), 8.0)], true);
    }
}

#[test]
fn cut_bridges_account_for_square_cap_corners_at_a_bend() {
    use craft_geom::kurbo::BezPath;
    use vectorcraft_doc::{LineCap, StrokeLayer};

    let (mut s, cut) = setup();
    let cut = NodeId(cut);
    let params = json!({"bridges": {"count": 1, "width": 2.25, "placement": "extremes"}});
    for (width, accepted) in [(1.2, false), (1.0, true)] {
        s.edit("Set stroke on a cut corner", |doc, _| {
            let node = doc.node_mut(cut).unwrap();
            let contour = BezPath::from_svg("M25 0L50 25L25 50L0 25Z").unwrap();
            *node.path_data_mut().unwrap() = PathData::from_bezpath(&contour);
            let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), width);
            stroke.cap = LineCap::Square;
            node.appearance.items = vec![AppearanceItem::Stroke(stroke)];
            Ok(())
        })
        .unwrap();
        let steps = undo_steps(&s);
        let result = s.execute(CMD, &params);
        if accepted {
            assert!(result.is_ok(), "{result:?}");
        } else {
            assert!(result.unwrap_err().to_string().contains("the stroke caps can close"));
            assert_eq!(undo_steps(&s), steps);
        }
    }
}

#[test]
fn cut_bridges_refuse_butt_ends_that_meet_at_a_sharp_tip() {
    use craft_geom::kurbo::BezPath;
    use vectorcraft_doc::StrokeLayer;

    for (stroke, width, accepted) in [(Some(4.0), 2.25, false), (Some(4.0), 9.0, true), (None, 1.0, false)] {
        let (mut s, cut) = setup();
        let contour = BezPath::from_svg("M0 20L10 0L20 20H40L50 0L60 20V60H0Z").unwrap();
        s.edit("Set pointed cut contour", |doc, _| {
            let node = doc.node_mut(NodeId(cut)).unwrap();
            *node.path_data_mut().unwrap() = PathData::from_bezpath(&contour);
            node.appearance.items =
                stroke.into_iter().map(|weight| AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), weight))).collect();
            Ok(())
        })
        .unwrap();
        let steps = undo_steps(&s);
        let result = s.execute(CMD, &json!({"bridges": {"count": 1, "width": width, "placement": "extremes"}}));
        if accepted {
            assert!(result.is_ok(), "{result:?}");
            assert_eq!(undo_steps(&s), steps + 1);
        } else {
            assert!(result.unwrap_err().to_string().contains("the stroke caps can close"));
            assert_eq!(undo_steps(&s), steps);
        }
    }
}

#[test]
fn cut_bridges_keep_separated_caps_at_a_step() {
    use craft_geom::kurbo::BezPath;
    use vectorcraft_doc::{LineCap, StrokeLayer};

    for (cap, step, accepted) in [
        (LineCap::Butt, 2.0, true),
        (LineCap::Square, 2.0, false),
        (LineCap::Round, 2.0, false),
        (LineCap::Square, 3.0, false),
        (LineCap::Square, 3.25, true),
    ] {
        let (mut s, cut) = setup();
        let cut = NodeId(cut);
        // Center the bridge on the step. It removes the step and 0.5 pt from each horizontal run.
        let contour = BezPath::from_svg(&format!("M{} 0H0V10H20V{}H40V0Z", 20.0 + step / 2.0, 10.0 + step)).unwrap();
        s.edit("Set stepped cut contour", |doc, _| {
            let node = doc.node_mut(cut).unwrap();
            *node.path_data_mut().unwrap() = PathData::from_bezpath(&contour);
            let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 3.0);
            stroke.cap = cap;
            node.appearance.items = vec![AppearanceItem::Stroke(stroke)];
            Ok(())
        })
        .unwrap();
        let steps = undo_steps(&s);
        let result = s.execute(CMD, &json!({"bridges": {"count": 1, "width": step + 1.0}}));
        let path = s.doc().unwrap().doc.node(cut).unwrap().path_data().unwrap();
        if accepted {
            assert!(result.is_ok(), "{cap:?}: {result:?}");
            let [span] = path.subpaths.as_slice() else { panic!("one bridge leaves one span") };
            assert!(!span.closed);
            let start = span.anchors.first().unwrap().p;
            let end = span.anchors.last().unwrap().p;
            assert!(end.x < 20.0 && start.x > 20.0, "the bridge straddles the step");
            assert_eq!(undo_steps(&s), steps + 1);
        } else {
            assert!(result.unwrap_err().to_string().contains("the stroke caps can close"), "{cap:?}");
            assert!(path.subpaths[0].closed);
            assert_eq!(undo_steps(&s), steps);
        }
    }
}

#[test]
fn cut_bridges_refuse_caps_that_touch_the_neighboring_stroke_body() {
    use craft_geom::kurbo::BezPath;
    use vectorcraft_doc::{LineCap, StrokeLayer};

    for (inherited, count, svg) in
        [(false, 1, "M8 30H0V0H1V20H10V30Z"), (true, 1, "M8 30H10V20H1V0H0Q-0.5 15 0 30Z"), (false, 2, "M0 18V0H1V20H10V30H0Z")]
    {
        for cap in [LineCap::Square, LineCap::Butt, LineCap::Round] {
            let (mut s, cut) = setup();
            let cut = NodeId(cut);
            let set_stroke = |s: &mut Session, width| {
                s.edit("Set hairpin cut contour", |doc, _| {
                    let node = doc.node_mut(cut).unwrap();
                    *node.path_data_mut().unwrap() = PathData::from_bezpath(&BezPath::from_svg(svg).unwrap());
                    node.appearance.items.clear();
                    let target = if inherited { doc.ancestry(cut).unwrap()[0] } else { cut };
                    let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), width);
                    stroke.cap = cap;
                    doc.node_mut(target).unwrap().appearance.items = vec![AppearanceItem::Stroke(stroke)];
                    Ok(())
                })
                .unwrap();
            };
            let params = json!({"bridges": {"count": count, "width": 10.0}});
            // The straight legs end at (0, 3) and (1, 6). Their caps are disjoint, but the lower
            // cap reaches the stroke that continues past it on the opposite leg.
            set_stroke(&mut s, 2.0);
            let steps = undo_steps(&s);
            assert!(s.execute(CMD, &params).unwrap_err().to_string().contains("neighboring stroke"));
            assert!(s.doc().unwrap().doc.node(cut).unwrap().path_data().unwrap().subpaths[0].closed);
            assert_eq!(undo_steps(&s), steps);

            set_stroke(&mut s, 0.75);
            s.execute(CMD, &params).unwrap();
            assert!(!s.doc().unwrap().doc.node(cut).unwrap().path_data().unwrap().subpaths[0].closed);
        }
    }
}

#[test]
fn cut_bridges_bound_work_by_distinct_stroke_geometry() {
    use craft_geom::kurbo::BezPath;
    use vectorcraft_doc::{LineCap, StrokeLayer};

    let (mut s, cut) = setup();
    let cut = NodeId(cut);
    let set_strokes = |s: &mut Session, styles: Vec<(f64, f64)>| {
        s.edit("Set the cut appearance stack", |doc, _| {
            let node = doc.node_mut(cut).unwrap();
            *node.path_data_mut().unwrap() = PathData::from_bezpath(&BezPath::from_svg("M0 0H2048V2048H0Z").unwrap());
            node.appearance.items = styles
                .into_iter()
                .map(|(width, miter_limit)| {
                    let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), width);
                    stroke.cap = LineCap::Square;
                    stroke.miter_limit = miter_limit;
                    AppearanceItem::Stroke(stroke)
                })
                .collect();
            Ok(())
        })
        .unwrap();
    };
    let params = |placement| json!({"bridges": {"count": 512, "width": 2.0, "placement": placement}});
    let distinct_widths = (1..=32).map(|n| (f64::from(n) / 32.0, 10.0)).collect();
    let distinct_miters = (1..=64).map(|n| (1.0, f64::from(n))).collect();
    // Distinct caps exceed the up-front budget in either layout. Distinct joins consume
    // their budget during validation, where an extreme layout can hit a corner first.
    for (styles, placements) in [(distinct_widths, &["even", "extremes"][..]), (distinct_miters, &["even"][..])] {
        set_strokes(&mut s, styles);
        let steps = undo_steps(&s);
        for &placement in placements {
            assert!(s.execute(CMD, &params(placement)).unwrap_err().to_string().contains("too complex to check"));
        }
        assert_eq!(undo_steps(&s), steps);
        assert!(s.doc().unwrap().doc.node(cut).unwrap().path_data().unwrap().subpaths[0].closed);
    }

    set_strokes(&mut s, vec![(1.0, 10.0); 1_000]);
    s.execute(CMD, &params("even")).unwrap();
    let node = s.doc().unwrap().doc.node(cut).unwrap();
    assert_eq!(node.path_data().unwrap().subpaths.len(), 512);
    assert_eq!(node.appearance.painted_strokes().count(), 1_000);
}

#[test]
fn cut_bridges_use_the_reach_of_asymmetric_round_caps() {
    use vectorcraft_doc::{LineCap, StrokeLayer, WidthProfile};

    for (left, right) in [(0.0, 4.0), (4.0, 0.0)] {
        for (width, accepted) in [(3.0, true), (2.0, false)] {
            let (mut s, cut) = setup();
            s.edit("Set asymmetric stroke", |doc, _| {
                let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
                stroke.cap = LineCap::Round;
                stroke.profile = Some(WidthProfile { points: vec![(0.0, left, right)] });
                doc.node_mut(NodeId(cut)).unwrap().appearance.items = vec![AppearanceItem::Stroke(stroke)];
                Ok(())
            })
            .unwrap();
            let steps = undo_steps(&s);
            let result = s.execute(CMD, &json!({"bridges": {"count": 4, "width": width, "placement": "extremes"}}));
            if accepted {
                assert!(result.is_ok(), "{result:?}");
                assert_eq!(undo_steps(&s), steps + 1);
            } else {
                assert!(result.unwrap_err().to_string().contains("the stroke caps can close"));
                assert_eq!(undo_steps(&s), steps);
            }
        }
    }
}

#[test]
fn cut_bridges_refuse_varying_width_profiles_and_keep_constant_profiles() {
    use vectorcraft_doc::{StrokeLayer, WidthProfile};

    for inherited in [false, true] {
        let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
        stroke.profile = Some(WidthProfile::lens());
        bridge_stroke_case(inherited, [stroke.clone()], false);
        stroke.profile = Some(WidthProfile { points: vec![(0.0, 0.75, 1.25), (1.0, 0.75, 1.25)] });
        bridge_stroke_case(inherited, [stroke], true);
    }
}

#[test]
fn cut_bridges_refuse_stroke_styles_that_change_on_open_spans() {
    use vectorcraft_color::{Gradient, GradientPaint};
    use vectorcraft_doc::{Dash, StrokeAlign, StrokeGradientMode, StrokeLayer};

    for inherited in [false, true] {
        let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
        stroke.dash = Some(Dash { pattern: vec![3.0, 2.0], ..Dash::default() });
        bridge_stroke_case(inherited, [stroke.clone()], false);
        stroke.dash = Some(Dash::default());
        bridge_stroke_case(inherited, [stroke.clone()], true);
        for align in [StrokeAlign::Inside, StrokeAlign::Outside] {
            stroke.align = align;
            bridge_stroke_case(inherited, [stroke.clone()], false);
        }
        stroke.align = StrokeAlign::Center;
        stroke.paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        stroke.gradient_mode = StrokeGradientMode::Along;
        bridge_stroke_case(inherited, [stroke.clone()], false);
        stroke.gradient_mode = StrokeGradientMode::Across;
        bridge_stroke_case(inherited, [stroke.clone()], true);
        stroke.gradient_mode = StrokeGradientMode::Within;
        bridge_stroke_case(inherited, [stroke.clone()], false);
        if let Paint::Gradient(gradient) = &mut stroke.paint {
            gradient.pin(Rect::new(0.0, 0.0, 50.0, 30.0));
        }
        bridge_stroke_case(inherited, [stroke], true);
    }
}

#[test]
fn cut_bridges_ignore_non_drawing_strokes() {
    use vectorcraft_doc::{Dash, StrokeLayer};

    let solid = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
    let mut dashed = solid.clone();
    dashed.dash = Some(Dash { pattern: vec![3.0, 2.0], ..Dash::default() });
    for inherited in [false, true] {
        bridge_stroke_case(inherited, [solid.clone(), dashed.clone()], false);
        bridge_stroke_case(inherited, [solid.clone(), StrokeLayer { width: 0.0, ..dashed.clone() }], true);
        bridge_stroke_case(inherited, [solid.clone(), StrokeLayer { opacity: 0.0, ..dashed.clone() }], true);
    }
}

#[test]
fn cut_bridges_refuse_rasterizing_zero_width_strokes() {
    use vectorcraft_doc::{Effect, StrokeLayer};

    let solid = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
    let mut rasterized = StrokeLayer::new(Paint::solid(Color::BLACK), 0.0);
    rasterized.effects.push(Effect { id: "rasterize".into(), params: json!({"background": "white", "addAround": 10}), visible: true });
    for inherited in [false, true] {
        bridge_stroke_case(inherited, [solid.clone(), rasterized.clone()], false);
        bridge_stroke_case(inherited, [solid.clone(), StrokeLayer { width: 1.0, opacity: 0.0, ..rasterized.clone() }], false);
        let mut hidden = rasterized.clone();
        hidden.effects[0].visible = false;
        bridge_stroke_case(inherited, [solid.clone(), hidden], true);
    }
}

#[test]
fn cut_bridges_center_on_whole_flat_runs() {
    use craft_geom::kurbo::BezPath;

    let gaps = |svg: &str| {
        let (mut s, cut) = setup();
        let cut = NodeId(cut);
        s.edit("Set cut contour", |doc, _| {
            *doc.node_mut(cut).unwrap().path_data_mut().unwrap() = PathData::from_bezpath(&BezPath::from_svg(svg).unwrap());
            Ok(())
        })
        .unwrap();
        s.execute(CMD, &json!({"bridges": {"count": 4, "width": 16, "placement": "extremes"}})).unwrap();
        let spans = &s.doc().unwrap().doc.node(cut).unwrap().path_data().unwrap().subpaths;
        let mut gaps: Vec<_> = spans
            .iter()
            .zip(spans.iter().cycle().skip(1))
            .map(|(a, b)| {
                let end = a.anchors.last().unwrap().p;
                let start = b.anchors.first().unwrap().p;
                end.midpoint(start)
            })
            .collect();
        gaps.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
        gaps
    };
    let unsplit = gaps("M0 0H50V10H0Z");
    for split in ["M0 0H20H35H50V10H0Z", "M20 0H35H50V10H0V0Z", "M0 0H20Q27 0 35 0H50V10H0Z"] {
        let split = gaps(split);
        assert_eq!(split.len(), unsplit.len());
        assert!(split.iter().zip(&unsplit).all(|(a, b)| a.distance(*b) < 1e-6));
    }
    let disconnected = gaps("M0 0H20V15H40V0H50V40H0Z");
    assert!(disconnected.iter().any(|center| (center.x - 10.0).abs() < 1e-6 && center.y.abs() < 1e-6));
}

#[test]
fn cut_bridges_center_on_nearly_level_runs() {
    use craft_geom::kurbo::{Affine, BezPath};

    let contour = BezPath::from_svg("M0 0H20Q30 0 40 0.000000000001H50V10H0Z").unwrap();
    for axis in [Affine::IDENTITY, Affine::new([0.0, 1.0, 1.0, 0.0, 0.0, 0.0])] {
        let (mut s, cut) = setup();
        s.edit("Set nearly level contour", |doc, _| {
            *doc.node_mut(NodeId(cut)).unwrap().path_data_mut().unwrap() = PathData::from_bezpath(&(axis * &contour));
            Ok(())
        })
        .unwrap();
        s.execute(CMD, &json!({"bridges": {"count": 4, "width": 8, "placement": "extremes"}})).unwrap();
        let spans = &s.doc().unwrap().doc.node(NodeId(cut)).unwrap().path_data().unwrap().subpaths;
        assert_eq!(spans.len(), 4);
        let center = axis * craft_geom::kurbo::Point::new(25.0, 0.0);
        assert!(
            spans
                .iter()
                .zip(spans.iter().cycle().skip(1))
                .any(|(before, after)| { before.anchors.last().unwrap().p.midpoint(after.anchors.first().unwrap().p).distance(center) < 1e-6 })
        );
    }
}

#[test]
fn cut_bridges_place_an_extreme_inside_a_curve_and_refuse_overlapping_bridges() {
    use craft_geom::kurbo::{BezPath, Point};

    let (mut s, cut) = setup();
    let cut = NodeId(cut);
    s.edit("Curved cut contour", |doc, _| {
        let contour = BezPath::from_svg("M0 20Q20 -20 40 20L40 60L0 60Z").unwrap();
        *doc.node_mut(cut).unwrap().path_data_mut().unwrap() = PathData::from_bezpath(&contour);
        Ok(())
    })
    .unwrap();
    let steps = undo_steps(&s);
    let placement = "extremes";
    assert!(s.execute(CMD, &json!({"bridges": {"count": 4, "width": 42, "placement": placement}})).is_err());
    assert_eq!(undo_steps(&s), steps);
    s.execute(CMD, &json!({"bridges": {"count": 1, "width": 2.25, "placement": placement}})).unwrap();
    let path = s.doc().unwrap().doc.node(cut).unwrap().path_data().unwrap();
    let [span] = path.subpaths.as_slice() else { panic!("one bridge leaves one open span") };
    assert!(!span.closed);
    let (a, b) = (span.anchors.first().unwrap().p, span.anchors.last().unwrap().p);
    let top = Point::new(20.0, 0.0);
    assert!(a.x > top.x && b.x < top.x && a.distance(top) < 1.125 && b.distance(top) < 1.125);
}

#[test]
fn cut_bridges_keep_tied_extremes_off_the_notch_between_them() {
    use craft_geom::kurbo::{BezPath, Point};

    let (mut s, cut) = setup();
    s.edit("Notched contour", |doc, _| {
        let contour = BezPath::from_svg("M0 0L15 20L30 0L30 60L0 60Z").unwrap();
        *doc.node_mut(NodeId(cut)).unwrap().path_data_mut().unwrap() = craft_geom::PathData::from_bezpath(&contour);
        Ok(())
    })
    .unwrap();
    let params = json!({"bridges": {"count": 4, "width": 2.25, "placement": "extremes"}});
    assert!(s.execute(CMD, &params).unwrap_err().to_string().contains("the stroke caps can close"));
    s.edit("Use a thinner stroke at the sharp tips", |doc, _| {
        let node = doc.node_mut(NodeId(cut)).unwrap();
        node.appearance.items = vec![AppearanceItem::Stroke(vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 0.5))];
        Ok(())
    })
    .unwrap();
    s.execute(CMD, &params).unwrap();
    let path = s.doc().unwrap().doc.node(NodeId(cut)).unwrap().path_data().unwrap();
    assert!(path.subpaths.iter().flat_map(|span| &span.anchors).any(|anchor| anchor.p == Point::new(15.0, 20.0)));
    assert!(path.subpaths.iter().any(|span| {
        let start = span.anchors[0].p;
        start.distance(Point::ORIGIN).min(start.distance(Point::new(30.0, 0.0))) < 1.125 + 1e-6
    }));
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
fn pixel_aligned_pitch_preserves_requested_gaps_near_whole_points() {
    for gap in [0.0, 0.25, -0.25] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 210, "height": 297})).unwrap();
        let params = json!({"x": 0, "y": 0, "width": 50.0000005 - gap, "height": 30.0000005 - gap});
        let cut = s.execute("shape.rectangle", &params).unwrap()["id"].as_u64().unwrap();
        let art = s.execute("shape.rectangle", &json!({"x": 10, "y": 5, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        s.execute("object.setPixelAligned", &json!({"ids": [art], "on": true})).unwrap();
        s.execute("select.set", &json!({"ids": [cut, art]})).unwrap();
        let r = s.execute(CMD, &json!({"rows": 2, "columns": 2, "gap": gap, "cutId": cut})).unwrap();
        assert_eq!(r["count"], json!(4));
        let d = &s.doc().unwrap().doc;
        let cut_bounds = |id: &Value| {
            let group = d.node(NodeId(id.as_u64().unwrap())).unwrap();
            group.children().unwrap()[0].geometric_bounds().unwrap()
        };
        let ids = r["ids"].as_array().unwrap();
        for row in 0..2 {
            let left = cut_bounds(&ids[row * 2]);
            let right = cut_bounds(&ids[row * 2 + 1]);
            assert!(right.x0 - left.x1 >= gap - EPS, "the horizontal gap shrank: {left:?} {right:?}");
            let pitch = right.x0 - left.x0;
            assert!((pitch - pitch.round()).abs() < EPS);
        }
        for col in 0..2 {
            let top = cut_bounds(&ids[col]);
            let bottom = cut_bounds(&ids[col + 2]);
            assert!(bottom.y0 - top.y1 >= gap - EPS, "the vertical gap shrank: {top:?} {bottom:?}");
            let pitch = bottom.y0 - top.y0;
            assert!((pitch - pitch.round()).abs() < EPS);
        }
    }
}

#[test]
fn a_pixel_aligned_cut_keeps_its_place_against_its_artwork_in_every_copy() {
    let (mut s, cut) = setup();
    s.execute("object.setPixelAligned", &json!({"ids": [cut], "on": true})).unwrap();
    let art = s.execute("shape.rectangle", &json!({"x": 1, "y": 1, "width": 48, "height": 28})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [cut, art]})).unwrap();
    let r = s.execute(CMD, &json!({"rows": 2, "columns": 3, "gapX": 0.6, "gapY": 1.3, "cutId": cut})).unwrap();
    let d = &s.doc().unwrap().doc;
    let inset = |id: &Value| {
        let mut rects = vec![];
        d.node(NodeId(id.as_u64().unwrap())).unwrap().walk(&mut |c| {
            if matches!(c.kind, vectorcraft_doc::NodeKind::Path { .. }) {
                rects.push(c.geometric_bounds().unwrap());
            }
        });
        (rects[1].x0 - rects[0].x0, rects[1].y0 - rects[0].y0)
    };
    let ids = r["ids"].as_array().unwrap();
    let first = inset(&ids[0]);
    for id in &ids[1..] {
        let (x, y) = inset(id);
        assert!((x - first.0).abs() < 1e-9 && (y - first.1).abs() < 1e-9, "the artwork moved against the cut: {:?} against {first:?}", (x, y));
    }
}

#[test]
fn pixel_aligned_art_stays_registered_in_turned_cells_and_gaps_never_shrink() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 210, "height": 297})).unwrap();
    let cut = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 50.25, "height": 30})).unwrap()["id"].as_u64().unwrap();
    let art = s.execute("shape.rectangle", &json!({"x": 10, "y": 5, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.setPixelAligned", &json!({"ids": [art], "on": true})).unwrap();
    s.execute("select.set", &json!({"ids": [cut, art]})).unwrap();
    let r = s.execute(CMD, &json!({"columns": 3, "gapX": 0.1, "rotate": "columns", "cutId": cut})).unwrap();
    let d = &s.doc().unwrap().doc;
    let rects = |id: &Value| {
        let mut rects = vec![];
        d.node(NodeId(id.as_u64().unwrap())).unwrap().walk(&mut |c| {
            if matches!(c.kind, vectorcraft_doc::NodeKind::Path { .. }) {
                rects.push(c.geometric_bounds().unwrap());
            }
        });
        (rects[0], rects[1])
    };
    let ids = r["ids"].as_array().unwrap();
    let (c0, a0) = rects(&ids[0]);
    let (c1, a1) = rects(&ids[1]);
    let (c2, a2) = rects(&ids[2]);
    // The turned cell mirrors the art inside its cut; the next unturned cell repeats it.
    assert!(((c1.x1 - a1.x1) - (a0.x0 - c0.x0)).abs() < 1e-9, "turned art moved against its cut: {c1:?} {a1:?}");
    assert!(((a2.x0 - c2.x0) - (a0.x0 - c0.x0)).abs() < 1e-9);
    assert!(c2.x0 - c0.x0 > 2.0 * (50.25 + 0.1) - 1e-9, "the pitch was rounded down: {c2:?}");
    assert!(c1.x0 - c0.x1 >= 0.1 - 1e-9 && c2.x0 - c1.x1 >= 0.1 - 1e-9, "a gap next to the turned cell shrank: {c0:?} {c1:?} {c2:?}");
}

#[test]
fn turned_pixel_aligned_cells_stay_on_the_sheet() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 210, "height": 297})).unwrap();
    let cut = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 50, "height": 30.75})).unwrap()["id"].as_u64().unwrap();
    let art = s.execute("shape.rectangle", &json!({"x": 10, "y": 5, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.setPixelAligned", &json!({"ids": [art], "on": true})).unwrap();
    s.execute("select.set", &json!({"ids": [cut, art]})).unwrap();
    let sheet = json!({"x": 0, "y": 0, "width": 101, "height": 30.75});
    let steps = undo_steps(&s);
    let r = s.execute(CMD, &json!({"fill": true, "rotate": "columns", "cutId": cut, "sheet": sheet})).unwrap();
    assert_eq!(r["columns"], json!(1));
    assert_eq!(r["count"], json!(1));
    assert_eq!(undo_steps(&s), steps + 1);
    let group = NodeId(r["ids"][0].as_u64().unwrap());
    assert!(matches!(s.doc().unwrap().doc.node(group).unwrap().kind, vectorcraft_doc::NodeKind::Group { .. }));
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [cut, art]})).unwrap();
    let sheet = json!({"x": 0, "y": 0, "width": 102, "height": 31.75});
    let r = s.execute(CMD, &json!({"fill": true, "rotate": "columns", "cutId": cut, "sheet": sheet})).unwrap();
    assert_eq!(r["columns"], json!(2));
    let d = &s.doc().unwrap().doc;
    for id in r["ids"].as_array().unwrap() {
        let b = d.node(NodeId(id.as_u64().unwrap())).unwrap().geometric_bounds().unwrap();
        assert!(b.x0 >= -1e-9 && b.y0 >= -1e-9 && b.x1 <= 102.0 + 1e-9 && b.y1 <= 31.75 + 1e-9, "a cell runs past the sheet: {b:?}");
    }
}

#[test]
fn fill_keeps_rounded_turn_offsets_inside_the_sheet_near_whole_points() {
    for (height, columns) in [(30.0000005, 1), (31.0000005, 2)] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 210, "height": 297})).unwrap();
        let cut = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 50, "height": 30.0000005})).unwrap()["id"].as_u64().unwrap();
        let art = s.execute("shape.rectangle", &json!({"x": 10, "y": 5, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        s.execute("object.setPixelAligned", &json!({"ids": [art], "on": true})).unwrap();
        s.execute("select.set", &json!({"ids": [cut, art]})).unwrap();
        let sheet = json!({"x": 0, "y": 0, "width": 100, "height": height});
        let r = s.execute(CMD, &json!({"fill": true, "rotate": "columns", "cutId": cut, "sheet": sheet})).unwrap();
        assert_eq!((r["rows"].clone(), r["columns"].clone(), r["count"].clone()), (json!(1), json!(columns), json!(columns)));
        for id in r["ids"].as_array().unwrap() {
            let (x0, y0, x1, y1) = bounds(&s, id.as_u64().unwrap());
            assert!(x0 >= -1e-9 && y0 >= -1e-9 && x1 <= 100.0 + 1e-9 && y1 <= height + 1e-9, "a cell runs past the sheet");
        }
    }
}

#[test]
fn fill_accepts_exact_fit_when_the_doubled_turn_center_has_roundoff() {
    for (rotate, x, y, width, height, sw, sh, rows, columns) in
        [("columns", 0.0, 0.1, 50.0, 29.8, 100.0, 29.8, 1, 2), ("rows", 0.1, 0.0, 29.8, 50.0, 29.8, 100.0, 2, 1)]
    {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 210, "height": 297})).unwrap();
        let params = json!({"x": x, "y": y, "width": width, "height": height});
        let cut = s.execute("shape.rectangle", &params).unwrap()["id"].as_u64().unwrap();
        let art = s.execute("shape.rectangle", &json!({"x": 10, "y": 5, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
        s.execute("object.setPixelAligned", &json!({"ids": [art], "on": true})).unwrap();
        s.execute("select.set", &json!({"ids": [cut, art]})).unwrap();
        let b = s.doc().unwrap().doc.node(NodeId(cut)).unwrap().geometric_bounds().unwrap();
        let c2 = if rotate == "columns" { b.center().y * 2.0 } else { b.center().x * 2.0 };
        assert!(c2 > c2.round() && c2 - c2.round() < EPS);
        let sheet = json!({"x": x, "y": y, "width": sw, "height": sh});
        let r = s.execute(CMD, &json!({"fill": true, "rotate": rotate, "cutId": cut, "sheet": sheet})).unwrap();
        assert_eq!((r["rows"].clone(), r["columns"].clone(), r["count"].clone()), (json!(rows), json!(columns), json!(2)));
        for id in r["ids"].as_array().unwrap() {
            let (x0, y0, x1, y1) = bounds(&s, id.as_u64().unwrap());
            assert!(x0 >= x - EPS && y0 >= y - EPS && x1 <= x + sw + EPS && y1 <= y + sh + EPS, "a cell runs past the sheet");
        }
    }
}

#[test]
fn fill_reserves_turn_clearance_only_for_turned_cells() {
    for (rotate, width, height, rows, columns) in [
        ("columns", 101.25, 31.0, 1, 1),
        ("columns", 102.0, 31.0, 1, 2),
        ("columns", 152.25, 31.0, 1, 3),
        ("columns", 152.25, 30.75, 1, 1),
        ("rows", 51.0, 61.75, 1, 1),
        ("rows", 51.0, 62.0, 2, 1),
        ("rows", 51.0, 92.75, 3, 1),
        ("rows", 50.25, 92.75, 1, 1),
    ] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 210, "height": 297})).unwrap();
        let cut = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 50.25, "height": 30.75})).unwrap()["id"].as_u64().unwrap();
        let art = s.execute("shape.rectangle", &json!({"x": 10, "y": 5, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        s.execute("object.setPixelAligned", &json!({"ids": [art], "on": true})).unwrap();
        s.execute("select.set", &json!({"ids": [cut, art]})).unwrap();
        let sheet = json!({"x": 0, "y": 0, "width": width, "height": height});
        let r = s.execute(CMD, &json!({"fill": true, "rotate": rotate, "cutId": cut, "sheet": sheet})).unwrap();
        assert_eq!((r["rows"].clone(), r["columns"].clone()), (json!(rows), json!(columns)), "{rotate} on {width} by {height}");
        let d = &s.doc().unwrap().doc;
        for id in r["ids"].as_array().unwrap() {
            let b = d.node(NodeId(id.as_u64().unwrap())).unwrap().geometric_bounds().unwrap();
            assert!(b.x0 >= -1e-9 && b.y0 >= -1e-9 && b.x1 <= width + 1e-9 && b.y1 <= height + 1e-9, "a cell runs past the sheet: {b:?}");
        }
    }
}

#[test]
fn turned_columns_keep_the_vertical_pitch_without_turn_clearance() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 210, "height": 297})).unwrap();
    let cut = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 50, "height": 30.75})).unwrap()["id"].as_u64().unwrap();
    let art = s.execute("shape.rectangle", &json!({"x": 10, "y": 5, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.setPixelAligned", &json!({"ids": [art], "on": true})).unwrap();
    s.execute("select.set", &json!({"ids": [cut, art]})).unwrap();
    let r = s.execute(CMD, &json!({"rows": 2, "columns": 2, "gapY": 0.2, "rotate": "columns", "cutId": cut})).unwrap();
    let d = &s.doc().unwrap().doc;
    let cut_bounds = |id: &Value| {
        let mut rects = vec![];
        d.node(NodeId(id.as_u64().unwrap())).unwrap().walk(&mut |c| {
            if matches!(c.kind, vectorcraft_doc::NodeKind::Path { .. }) {
                rects.push(c.geometric_bounds().unwrap());
            }
        });
        rects[0]
    };
    let ids = r["ids"].as_array().unwrap();
    for col in 0..2 {
        let first = cut_bounds(&ids[col]);
        let second = cut_bounds(&ids[col + 2]);
        assert!((second.y0 - first.y0 - 31.0).abs() < 1e-9, "the vertical pitch includes turn clearance: {first:?} {second:?}");
        assert!(second.y0 - first.y1 >= 0.2 - 1e-9, "the vertical gap shrank: {first:?} {second:?}");
    }
}

#[test]
fn fill_counts_only_the_pixel_aligned_copies_that_stay_on_the_sheet() {
    let (mut s, id) = setup();
    // The 1 pt stroke puts the snapped rectangle at (0.5, 0.5), 50 by 30.
    s.execute("object.setPixelAligned", &json!({"ids": [id], "on": true})).unwrap();
    assert_eq!(bounds(&s, id), (0.5, 0.5, 50.5, 30.5));
    let steps = undo_steps(&s);
    let r = s.execute(CMD, &json!({"fill": true, "gapX": 0.6, "sheet": {"x": 0.5, "y": 0.5, "width": 100.6, "height": 30}})).unwrap();
    assert_eq!(r["columns"], json!(1));
    assert_eq!(undo_steps(&s), steps);
    let (mut s, id) = setup();
    s.execute("object.setPixelAligned", &json!({"ids": [id], "on": true})).unwrap();
    let r = s.execute(CMD, &json!({"fill": true, "gapX": 0.6, "sheet": {"x": 0.5, "y": 0.5, "width": 101, "height": 30}})).unwrap();
    assert_eq!(r["columns"], json!(2));
    let d = &s.doc().unwrap().doc;
    for id in r["ids"].as_array().unwrap() {
        let b = d.node(NodeId(id.as_u64().unwrap())).unwrap().geometric_bounds().unwrap();
        assert!(b.x1 <= 101.5 + 1e-9, "a copy runs past the sheet: {b:?}");
    }
}

#[test]
fn fill_rounds_pixel_aligned_origins_inside_the_sheet_near_whole_points() {
    for (dx, dy) in [(0.0000005, 0.0), (0.0, 0.0000005), (-0.9999995, -0.9999995)] {
        let (mut s, id) = setup();
        s.execute("object.setPixelAligned", &json!({"ids": [id], "on": true})).unwrap();
        let (x, y, _, _) = bounds(&s, id);
        let (sx, sy) = (x + dx, y + dy);
        let steps = undo_steps(&s);
        let tight = json!({"x": sx, "y": sy, "width": 50, "height": 30});
        assert!(s.execute(CMD, &json!({"fill": true, "sheet": tight})).is_err());
        assert_eq!(undo_steps(&s), steps);
        let sheet = json!({"x": sx, "y": sy, "width": 51, "height": 31});
        let r = s.execute(CMD, &json!({"fill": true, "sheet": sheet})).unwrap();
        assert_eq!(r, json!({"ids": [id], "rows": 1, "columns": 1, "count": 1}));
        let (x0, y0, x1, y1) = bounds(&s, id);
        assert!(x0 >= sx && y0 >= sy && x1 <= sx + 51.0 && y1 <= sy + 31.0);
    }
}

#[test]
fn fill_accepts_exact_fit_when_the_origin_subtraction_has_roundoff() {
    for (x, y, sx, sy) in [(1.2, 0.0, 2.2, 0.0), (0.0, 1.2, 0.0, 2.2), (1.2, 1.2, 2.2, 2.2)] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 210, "height": 297})).unwrap();
        let cut_params = json!({"x": x, "y": y, "width": 50, "height": 30});
        let cut = s.execute("shape.rectangle", &cut_params).unwrap()["id"].as_u64().unwrap();
        let art_params = json!({"x": 10, "y": 5, "width": 20, "height": 20});
        let art = s.execute("shape.rectangle", &art_params).unwrap()["id"].as_u64().unwrap();
        s.execute("object.setPixelAligned", &json!({"ids": [art], "on": true})).unwrap();
        s.execute("select.set", &json!({"ids": [cut, art]})).unwrap();
        let sheet = json!({"x": sx, "y": sy, "width": 50, "height": 30});
        let r = s.execute(CMD, &json!({"fill": true, "cutId": cut, "sheet": sheet})).unwrap();
        assert_eq!((r["rows"].clone(), r["columns"].clone(), r["count"].clone()), (json!(1), json!(1), json!(1)));
        let (x0, y0, x1, y1) = bounds(&s, cut);
        assert!((x0 - sx).abs() < EPS && (y0 - sy).abs() < EPS);
        assert!((x1 - (sx + 50.0)).abs() < EPS && (y1 - (sy + 30.0)).abs() < EPS);
    }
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
