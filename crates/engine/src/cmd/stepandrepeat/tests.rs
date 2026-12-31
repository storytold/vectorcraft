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
    let [original, copy] = r["ids"].as_array().unwrap().as_slice() else { panic!("expected the original and one copy") };
    assert_eq!(original, &json!(cut));
    assert_ne!(copy, original);
    for id in [original, copy] {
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
fn cut_bridges_use_fallback_only_for_a_profile_with_no_reach() {
    use vectorcraft_doc::{Effect, WidthProfile};

    for (right, override_paint) in [(0.0, false), (1.0, false), (0.0, true), (1.0, true)] {
        let (mut s, cut) = setup();
        let id = NodeId(cut);
        let fill = Paint::solid(Color::from_hex("#123456").unwrap());
        s.edit("Set the profiled cut stroke", |doc, _| {
            let node = doc.node_mut(id).unwrap();
            node.appearance = vectorcraft_doc::Appearance::basic(fill.clone(), Paint::solid(Color::BLACK), 1.0).into();
            let stroke = node.appearance.stroke_mut().unwrap();
            stroke.profile = Some(WidthProfile { points: vec![(0.0, 0.0, right)] });
            stroke.effects.push(Effect { id: "rasterize".into(), params: json!({"background": "white"}), visible: true });
            Ok(())
        })
        .unwrap();
        let mut params = json!({"cutId": cut, "bridges": {"count": 4, "width": 2.25, "placement": "extremes"}});
        if override_paint {
            params["cutLayer"] = json!("Die Cut");
            params["cutStroke"] = json!({"color": "#ff00ff"});
        }
        let steps = undo_steps(&s);
        assert!(s.execute(CMD, &params).unwrap_err().to_string().contains("without live effects"));
        assert_eq!(undo_steps(&s), steps);
        assert!(s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths[0].closed);
        s.edit("Hide the stroke effect", |doc, _| {
            doc.node_mut(id).unwrap().appearance.stroke_mut().unwrap().effects[0].visible = false;
            Ok(())
        })
        .unwrap();
        s.execute(CMD, &params).unwrap();
        let node = s.doc().unwrap().doc.node(id).unwrap();
        let stroke = node.appearance.stroke().unwrap();
        assert!(!node.appearance.has_visible_fill());
        assert_eq!(stroke.profile.is_some(), right > 0.0);
        let color = if override_paint {
            "#ff00ff"
        } else if right > 0.0 {
            "#000000"
        } else {
            "#123456"
        };
        assert_eq!(stroke.paint.color().unwrap().to_hex(), color);
    }
}

/// A misspelled setting of the bridges is an error, not left out. A saved step still leaves it out.
#[test]
fn cut_bridges_refuse_a_key_they_do_not_have() {
    let (mut s, cut) = setup();
    let steps = undo_steps(&s);
    for key in ["placment", "gap"] {
        let mut bridges = json!({"count": 4, "width": 2.25});
        bridges[key] = json!("extremes");
        let error = s.execute(CMD, &json!({"cutId": cut, "bridges": bridges})).unwrap_err().to_string();
        assert!(error.contains(&format!("unknown key `{key}`")), "{error}");
        let saved = crate::cmd::reading_saved_step(true, || super::bridge_params(&json!({"bridges": bridges}))).unwrap().unwrap();
        assert!((saved.width - 2.25).abs() < 1e-9 && !saved.at_extremes, "{key}");
    }
    assert_eq!(undo_steps(&s), steps);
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
fn cut_bridges_refuse_an_inherited_stopless_conic_fill() {
    use serde_json::json;
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, Paint};
    use vectorcraft_doc::{AppearanceItem, FillLayer};

    use super::CMD;

    let (mut s, cut) = setup();
    s.edit("Give the cut layer a conic fill without stops", |doc, _| {
        let layer = doc.add_layer(Some("Die Cut"));
        let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Conic, vec![]))));
        doc.node_mut(layer).unwrap().appearance.items = vec![AppearanceItem::Fill(FillLayer::new(paint))];
        Ok(())
    })
    .unwrap();
    let params = json!({"cutId": cut, "cutLayer": "Die Cut", "bridges": {"count": 4, "width": 2.25}});
    assert!(s.execute(CMD, &params).unwrap_err().to_string().contains("inherited fill"));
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
fn every_repeated_contour_moves_to_the_cut_layer_with_its_new_stroke() {
    let (mut s, art) = setup();
    let cut = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 50, "height": 30})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setStroke", &json!({"ids": [cut], "none": true})).unwrap();
    s.execute("object.setPixelAligned", &json!({"ids": [cut], "on": true})).unwrap();
    s.execute("select.set", &json!({"ids": [art, cut]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    let steps = undo_steps(&s);

    let params = json!({"rows": 1, "columns": 3, "gap": 2, "cutId": cut, "cutLayer": "Die Cut", "cutStroke": {"color": "#ff00ff"}});
    let result = s.execute(CMD, &params).unwrap();
    let cut_layer = s.doc().unwrap().doc.layers.iter().find(|layer| layer.name.as_deref() == Some("Die Cut")).expect("the named cut layer exists");
    let cuts = cut_layer.children().unwrap();
    assert_eq!(cuts.len(), 3, "exactly one contour per cell");
    assert_eq!(result["count"], 3);
    assert_eq!(result["cutIds"], json!(cuts.iter().map(|cut| cut.id.0).collect::<Vec<_>>()));
    assert_eq!(cuts[0].id, NodeId(cut), "the original cut retains its identity");
    assert!(cuts.iter().all(|cut| cut.appearance.stroke_paint().color().is_some_and(|color| color.to_hex() == "#ff00ff")));
    assert_eq!(bounds(&s, cut), (0.0, 0.0, 50.0, 30.0), "the new stroke keeps the cut registered with its artwork");
    assert_eq!(bounds(&s, cuts[2].id.0), (104.0, 0.0, 154.0, 30.0));
    let artwork = &s.doc().unwrap().doc.layers[0];
    assert_eq!(artwork.children().unwrap().len(), 3, "the artwork also repeats on its own layer");
    assert_eq!(undo_steps(&s), steps + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.layers.len(), 1, "undo removes the new cut layer");
    assert!(s.doc().unwrap().doc.node(NodeId(cut)).is_some(), "undo returns the contour to its original group");
}

#[test]
fn cut_layer_rejects_effects_on_source_containers() {
    for effect in ["distort.transform", "pathfinder.add", "threeD.extrude", "addon.color.halftone"] {
        let (mut s, cut) = setup();
        let group = s
            .edit("Wrap cut", |d, sel| {
                let group = group_nodes(d, &[NodeId(cut)])?;
                sel.set([group]);
                Ok(group)
            })
            .unwrap();
        let source_layer = s.doc().unwrap().doc.layers[0].id;
        for owner in [group, source_layer] {
            let before = s.doc().unwrap().doc.clone();
            s.edit("Add container effect", |d, _| {
                let params = if effect == "distort.transform" { json!({"moveH": 20}) } else { json!({}) };
                let effect = vectorcraft_render::effects::new_effect(effect, &params).unwrap();
                d.node_mut(owner).unwrap().appearance.effects.push(effect);
                Ok(())
            })
            .unwrap();
            let with_effect = s.doc().unwrap().doc.clone();
            let selection = s.doc().unwrap().selection.clone();
            let steps = undo_steps(&s);
            let err = s.execute(CMD, &json!({"cutId": cut, "cutLayer": "Die Cut"})).unwrap_err().to_string();
            assert!(err.contains("source container"), "{effect}: {err}");
            assert_eq!(s.doc().unwrap().doc, with_effect);
            assert_eq!(s.doc().unwrap().selection, selection);
            assert_eq!(undo_steps(&s), steps);
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(s.doc().unwrap().doc, before);
        }
    }
}

#[test]
fn cut_layer_rejects_active_destination_effects_and_accepts_hidden_ones() {
    let (mut s, cut) = setup();
    let layer = s.edit("Add cut layer", |d, _| Ok(d.add_layer(Some("Die Cut")))).unwrap();
    s.execute("effect.apply", &json!({"ids": [layer.0], "item": null, "effect": "distort.transform", "params": {"moveH": 20}})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let selection = s.doc().unwrap().selection.clone();
    let steps = undo_steps(&s);
    let params = json!({"cutId": cut, "cutLayer": "Die Cut"});
    let err = s.execute(CMD, &params).unwrap_err().to_string();
    assert!(err.contains("destination layer"), "{err}");
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(s.doc().unwrap().selection, selection);
    assert_eq!(undo_steps(&s), steps);

    s.edit("Hide effect", |d, _| {
        d.node_mut(layer).unwrap().appearance.effects[0].visible = false;
        Ok(())
    })
    .unwrap();
    let bounds_before = bounds(&s, cut);
    let layer_before = s.doc().unwrap().doc.node(layer).unwrap().clone();
    let result = s.execute(CMD, &params).unwrap();
    assert_eq!(result["ids"], json!([cut]));
    assert_eq!(result["cutIds"], result["ids"]);
    assert_eq!(s.doc().unwrap().doc.parent_of(NodeId(cut)), Some(layer));
    assert_eq!(bounds(&s, cut), bounds_before);
    assert_eq!(s.doc().unwrap().doc.node(layer).unwrap().appearance, layer_before.appearance);
}

#[test]
fn cut_layer_ignores_geometry_effects_on_transparent_rows() {
    for (owner_index, reason) in [(0, "source container"), (1, "source container"), (2, "destination layer")] {
        for stroke in [false, true] {
            let (mut s, cut) = setup();
            let (owner, destination) = s
                .edit("Set up cut containers", |d, sel| {
                    let source = d.layers[0].id;
                    let group = group_nodes(d, &[NodeId(cut)])?;
                    sel.set([group]);
                    let destination = d.add_layer(Some("Die Cut"));
                    Ok(([group, source, destination][owner_index], destination))
                })
                .unwrap();
            for opacity in [0.5, 0.0] {
                s.edit("Set container appearance row", |d, _| {
                    let paint = Paint::solid(vectorcraft_color::Color::BLACK);
                    let mut item = if stroke {
                        AppearanceItem::Stroke(StrokeLayer { opacity, ..StrokeLayer::new(paint, 1.0) })
                    } else {
                        AppearanceItem::Fill(vectorcraft_doc::FillLayer { opacity, ..vectorcraft_doc::FillLayer::new(paint) })
                    };
                    item.effects_mut().push(effects::new_effect("distort.transform", &json!({"moveH": 20})).unwrap());
                    d.node_mut(owner).unwrap().appearance.items = vec![item];
                    Ok(())
                })
                .unwrap();
                let before = s.doc().unwrap().doc.clone();
                let params = json!({"cutId": cut, "cutLayer": "Die Cut"});
                let result = s.execute(CMD, &params);
                if opacity > 0.0 {
                    let err = result.unwrap_err().to_string();
                    assert!(err.contains(reason), "{err}");
                    assert_eq!(s.doc().unwrap().doc, before);
                } else {
                    assert_eq!(result.unwrap()["cutIds"], json!([cut]));
                    assert_eq!(s.doc().unwrap().doc.parent_of(NodeId(cut)), Some(destination));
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
    // Keep the gaps across the acute corners wide enough on the cutter's axes.
    let command = |spacing| json!({"bridges": {"spacing": spacing, "width": 0.3, "placement": "extremes"}});
    assert!(s.execute(CMD, &command(spacing)).unwrap_err().to_string().contains("512 bridges"));
    assert_eq!(undo_steps(&s), steps);
    s.execute(CMD, &command(0.67)).unwrap();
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
fn cut_bridges_reject_projecting_caps_covering_the_gap_center() {
    use craft_geom::kurbo::BezPath;
    use vectorcraft_color::{Gradient, GradientPaint, GradientStop};
    use vectorcraft_doc::LineCap;

    for (count, cap, clear_paint, accepted) in
        [(1, LineCap::Square, false, false), (2, LineCap::Round, false, false), (1, LineCap::Butt, false, true), (2, LineCap::Square, true, true)]
    {
        let (mut s, cut) = setup();
        let cut = NodeId(cut);
        s.edit("Set the stepped cut contour", |doc, _| {
            let node = doc.node_mut(cut).unwrap();
            // Shift the seam a quarter perimeter for two bridges to keep one centered on the step.
            let svg = if count == 1 { "M-10 8V0H-0.5V-2H0V10H-10Z" } else { "M-7 0H-0.5V-2H0V10H-10V0Z" };
            *node.path_data_mut().unwrap() = PathData::from_bezpath(&BezPath::from_svg(svg).unwrap());
            let paint = if clear_paint {
                let mut gradient = GradientPaint::new(Gradient {
                    stops: [(0.0, 1.0), (0.9, 0.0), (1.0, 0.0)]
                        .map(|(offset, opacity)| GradientStop { opacity, ..GradientStop::new(offset, Color::BLACK) })
                        .to_vec(),
                    ..Gradient::default()
                });
                gradient.pin(Rect::new(-10.0, 0.0, 0.0, 10.0));
                Paint::Gradient(Box::new(gradient))
            } else {
                Paint::solid(Color::BLACK)
            };
            node.appearance.items = vec![AppearanceItem::Stroke(StrokeLayer { cap, ..StrokeLayer::new(paint, 3.0) })];
            Ok(())
        })
        .unwrap();
        // The bridge center is (0, 0). The cap at (-1, 0) reaches it without
        // touching the opposite cap or stroke body.
        let before = s.doc().unwrap().doc.clone();
        let steps = undo_steps(&s);
        let result = s.execute(CMD, &json!({"bridges": {"count": count, "width": 10.0}}));
        if accepted {
            result.unwrap();
            let spans = &s.doc().unwrap().doc.node(cut).unwrap().path_data().unwrap().subpaths;
            assert_eq!(spans.len(), count);
            assert!(spans.iter().all(|span| !span.closed));
        } else {
            assert!(result.unwrap_err().to_string().contains("covers the center"), "{cap:?}");
            assert_eq!(s.doc().unwrap().doc, before);
            assert_eq!(undo_steps(&s), steps);
        }
    }
}

#[test]
fn cut_bridges_reject_stroke_bodies_covering_the_gap_center() {
    use craft_geom::kurbo::BezPath;

    for (count, inherited, painted, clear) in [
        (1, false, "M0 0H50V1H0Z", "M0 0H50V3H0Z"),
        // With four bridges, the return edge is separated from the top gap by other cuts.
        (4, true, "M0 0H50V20H40V1H10V20H0Z", "M0 0H50V20H40V3H10V20H0Z"),
    ] {
        let (mut s, cut) = setup();
        let cut = NodeId(cut);
        let set_path = |s: &mut Session, svg| {
            s.edit("Set the cut contour and stroke", |doc, _| {
                let node = doc.node_mut(cut).unwrap();
                *node.path_data_mut().unwrap() = PathData::from_bezpath(&BezPath::from_svg(svg).unwrap());
                node.appearance.items.clear();
                let stroke_owner = if inherited { doc.ancestry(cut).unwrap()[0] } else { cut };
                doc.node_mut(stroke_owner).unwrap().appearance.items =
                    vec![AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 3.0))];
                Ok(())
            })
            .unwrap();
        };
        let params = json!({"bridges": {"count": count, "width": 10.0, "placement": "extremes"}});
        set_path(&mut s, painted);
        let before = s.doc().unwrap().doc.clone();
        let steps = undo_steps(&s);
        assert!(s.execute(CMD, &params).unwrap_err().to_string().contains("covers the center"));
        assert_eq!(undo_steps(&s), steps);
        assert_eq!(s.doc().unwrap().doc, before);
        set_path(&mut s, clear);
        s.execute(CMD, &params).unwrap();
        assert_eq!(s.doc().unwrap().doc.node(cut).unwrap().path_data().unwrap().subpaths.len(), count);
    }
}

#[test]
fn cut_bridges_stay_clear_after_svg_rounds_the_geometry() {
    use craft_geom::kurbo::{BezPath, ParamCurve, ParamCurveArclen, Point, Shape};
    use vectorcraft_doc::{LineCap, LineJoin};
    use vectorcraft_render::effects::stroke::line_outline;

    let butt = |width| StrokeLayer { cap: LineCap::Butt, join: LineJoin::Miter, ..StrokeLayer::new(Paint::solid(Color::BLACK), width) };
    let bevel = |width| StrokeLayer { join: LineJoin::Bevel, ..butt(width) };
    let square = |width| StrokeLayer { cap: LineCap::Square, ..butt(width) };
    let mitered = |miter_limit| StrokeLayer { miter_limit, ..butt(3.0) };
    let narrow_miter = |miter_limit| StrokeLayer { miter_limit, ..butt(1.0) };
    let limit_four = |width| StrokeLayer { miter_limit: 4.0, ..butt(width) };
    let wide = "M0 0H50V30H0Z";
    let hairpin = "M8 30H0V0H1V20H10V30Z";
    let step = "M-10 8V0H-0.5V-2H0V10H-10Z";
    let trapezoid = "M.0016 0H50V1H10.0019Z";
    // The inner tip's miter ratio is 2.04964. A limit of 2.0496 bevels it on the canvas, but SVG
    // writes the limit as 2.05, and the miter then covers the gap center at (25, 0).
    let tip = "M0 0H50V30H40.65L25 2L9.35 30H0Z";
    // Rounding the short segments at this tip lowers its miter ratio from 2.145 to 2.118.
    let short_tip = "M0 0H50V30L38.353 27.347L25.04451 2.08449L25 2L24.95549 2.08449L11.647 27.347L0 30Z";
    // The plateau rounds to one vertex. The two diagonals then meet in a miter of about 4.90.
    let collapsed_tip = "M0 0H100V50H60L50.0004 2H49.9996L40 50H0Z";
    let collapsed_run = "M0 0H100V50H60L50.0004 2H50.0002H49.9998H49.9996L40 50H0Z";
    let collapsed_curve = "M0 0H100V50H60L50.0004 2C50.0003 2 50.0001 2 50 2H49.9996L40 50H0Z";
    let collapsed_tip_at_cap = "M0 0H100V50H55L45.0004 2H44.9996L35 50V100H0Z";
    let offset_tip_at_cap = "M0 0H100V50H54.5L44.5004 1H44.4996L34.5 50H0Z";
    let offset_tip = "M0 0H100V50H62L52.0004 1H51.9996L42 50H0Z";
    let raised_tip = "M0 0H100V50H60L50.0004 2.6H49.9996L40 50H0Z";
    let flat_tip = "M0 0H100V50H60L50.0104 2H49.9896L40 50H0Z";
    let rounded_tip = "M0 0H50V40H42.311951L25.11549 10.22L25 10.02L24.88451 10.22L7.688049 40H0Z";
    let tiny_tip = "M0 0H50V30H35V6.72049L25.01 1.70551L25 1.70049L24.99 1.70551L15 6.72049V30H0Z";
    let bevel_tip = "M0 0H200V100H149.755V64.355L100.09951 14.21049L100 14.11L99.90049 14.21049L50.245 64.355V100H0Z";
    let distant_join = "M0 0H200V30H110V2.02H90V30H10V30.11H0Z";
    // The short diagonals at the ends of the bridge round away, so the caps follow the vertical segments into the gap.
    let turned = "M10 -.051V-10H-.0004V.00059L0 .00061L-1.4 1.50059L-1.3996 1.50061V10H10Z";
    let extremes = |count, width| json!({"count": count, "width": width, "placement": "extremes"});
    let top = |width| extremes(1, width);
    let even = |count, width| json!({"count": count, "width": width});
    for (case, contour, stroke, bridges, refusal) in [
        ("body at the gap center", "M0 .00051H50V1.50149H0Z", butt(3.0016), top(10.0), Some("covers the center")),
        ("body clear of the gap center", "M0 .00051H50V1.50449H0Z", butt(3.0016), top(10.0), None),
        ("miter at the gap center", tip, mitered(2.0496), top(10.0), Some("covers the center")),
        ("bevel clear of the gap center", tip, mitered(1.9), top(10.0), None),
        ("short miter at the gap center", short_tip, mitered(2.13), top(10.0), Some("covers the center")),
        ("short bevel clear of the gap center", short_tip, mitered(2.0), top(10.0), None),
        ("miter formed by rounding at the gap center", collapsed_tip, narrow_miter(10.0), top(10.0), Some("covers the center")),
        ("miter formed after a straight run rounds away", collapsed_run, narrow_miter(10.0), top(10.0), Some("covers the center")),
        ("miter formed after a curve and a line round away", collapsed_curve, narrow_miter(10.0), top(10.0), Some("covers the center")),
        ("miter formed by rounding reaches the neighboring cap", collapsed_tip_at_cap, narrow_miter(10.0), top(10.0), Some("neighboring stroke")),
        ("bevel formed by rounding clear of the gap center", collapsed_tip, narrow_miter(4.0), top(10.0), None),
        ("round join formed by rounding clear of the gap center", collapsed_tip, StrokeLayer { join: LineJoin::Round, ..butt(1.0) }, top(10.0), None),
        (
            "round joins on a straight return edge stay clear",
            "M0 0H100V.75H50.0009H50.0004H49.9996H49.9991H0Z",
            StrokeLayer { join: LineJoin::Round, ..butt(1.0) },
            top(10.0),
            None,
        ),
        ("miter formed by rounding clear of the gap center", raised_tip, narrow_miter(10.0), top(10.0), None),
        ("miter formed by rounding points beside the gap center", offset_tip, narrow_miter(10.0), top(20.0), None),
        ("miter formed by rounding points beside the neighboring cap", offset_tip_at_cap, narrow_miter(10.0), top(10.0), None),
        ("plateau stays distinct after rounding", flat_tip, narrow_miter(10.0), top(10.0), None),
        ("rounded miter at the gap center", rounded_tip, limit_four(10.0), top(30.0), Some("covers the center")),
        ("rounded miter clear of the gap center", rounded_tip, limit_four(9.0), top(30.0), None),
        ("miter on tiny segments at the gap center", tiny_tip, limit_four(3.0), top(20.0), Some("covers the center")),
        ("short bevel at the gap center", bevel_tip, bevel(40.0), top(100.0), Some("covers the center")),
        ("narrower bevel clear of the gap center", bevel_tip, bevel(39.0), top(100.0), None),
        ("distant join clear of the gap center", distant_join, butt(4.0), top(100.0), None),
        ("cap at the gap center", step, square(1.999), even(1, 10.0), Some("covers the center")),
        ("cap clear of the gap center", step, square(1.99), even(1, 10.0), None),
        ("cap at the neighboring body", hairpin, butt(0.999), even(1, 10.0), Some("neighboring stroke")),
        ("cap clear of the neighboring body", hairpin, butt(0.99), even(1, 10.0), None),
        // The top center and the lower left butt end round to x = 25.001 at 10.0007 pt.
        // At 10.01 pt the lower left end rounds to 24.996, leaving the top center clear.
        (
            "butt end at the opposite gap center",
            trapezoid,
            StrokeLayer { join: LineJoin::Bevel, ..butt(3.0) },
            extremes(2, 10.0007),
            Some("covers the center"),
        ),
        ("butt end clear of the opposite gap center", trapezoid, StrokeLayer { join: LineJoin::Bevel, ..butt(3.0) }, extremes(2, 10.01), None),
        (
            "caps that rounding turns into the gap",
            turned,
            StrokeLayer { join: LineJoin::Bevel, ..square(2.0) },
            even(1, 2.052),
            Some("caps can close"),
        ),
        ("endpoints that round together", wide, butt(1.0), top(0.0002), Some("the stroke caps can close")),
        ("endpoints that stay apart", wide, butt(1.0), top(0.1), None),
        // SVG writes this width as 2.25, which closes the 2.25 pt gap.
        ("facing caps that round together", wide, square(2.2496), top(2.25), Some("the stroke caps can close")),
        ("facing caps that stay apart", wide, square(2.247), top(2.25), None),
        ("square caps on short horizontal segments stay apart", "M0 0H19.8H30.2H50V30H0Z", square(9.9), top(10.0), None),
        ("a cut that rounds to a point", wide, butt(1.0), even(4, 39.9995), Some("too short")),
        ("a cut within one HP-GL step", wide, butt(1.0), even(4, 39.99), Some("more than one HP-GL step")),
        ("a short cut that stays open", wide, butt(1.0), even(4, 39.8), None),
    ] {
        let (mut s, cut) = setup();
        let cut = NodeId(cut);
        s.edit("Set the cut contour and stroke", |doc, _| {
            let node = doc.node_mut(cut).unwrap();
            *node.path_data_mut().unwrap() = PathData::from_bezpath(&BezPath::from_svg(contour).unwrap());
            node.appearance.items = vec![AppearanceItem::Stroke(stroke.clone())];
            Ok(())
        })
        .unwrap();
        let before = s.doc().unwrap().doc.clone();
        let steps = undo_steps(&s);
        let extremes = bridges["placement"] == "extremes";
        let result = s.execute(CMD, &json!({"bridges": bridges}));
        if let Some(refusal) = refusal {
            let err = result.expect_err(case).to_string();
            assert!(err.contains(refusal), "{case}: {err}");
            assert_eq!(s.doc().unwrap().doc, before, "{case}");
            assert_eq!(undo_steps(&s), steps, "{case}");
        } else {
            result.unwrap_or_else(|err| panic!("{case}: {err}"));
            let doc = &s.doc().unwrap().doc;
            let cut_spans = &doc.node(cut).unwrap().path_data().unwrap().subpaths;
            let count = bridges["count"].as_u64().unwrap();
            assert_eq!(cut_spans.len() as u64, count, "{case}");
            let centers: Vec<_> = if extremes {
                cut_spans
                    .iter()
                    .zip(cut_spans.iter().cycle().skip(1))
                    .flat_map(|(before, after)| {
                        let center = before.anchors.last().unwrap().p.midpoint(after.anchors[0].p);
                        [-0.001, 0.0, 0.001].map(|dx| Point::new(center.x + dx, center.y))
                    })
                    .collect()
            } else {
                let contour = before.node(cut).unwrap().path_data().unwrap().to_bezpath();
                let segments: Vec<_> = contour.segments().map(|seg| (seg, seg.arclen(1e-6))).filter(|&(_, length)| length > 0.0).collect();
                let total: f64 = segments.iter().map(|&(_, length)| length).sum();
                (0..count)
                    .map(|k| {
                        let mut distance = total * (k as f64 + 0.5) / count as f64;
                        segments
                            .iter()
                            .find_map(|&(seg, length)| {
                                if distance <= length {
                                    return Some(seg.eval(seg.inv_arclen(distance, 1e-6)));
                                }
                                distance -= length;
                                None
                            })
                            .unwrap()
                    })
                    .collect()
            };
            let svg = vectorcraft_svg::export(doc, &vectorcraft_svg::ExportOptions::default());
            let (reopened, _) = vectorcraft_svg::import_with_report(&svg).unwrap();
            let mut spans = Vec::new();
            reopened.walk(|node| {
                if let Some(path) = node.path_data() {
                    spans.extend(&path.subpaths);
                    let line = path.to_bezpath();
                    let mut strokes = node.appearance.painted_strokes().peekable();
                    assert!(strokes.peek().is_some(), "{case}: SVG keeps the stroke");
                    for stroke in strokes {
                        let outline = line_outline(&line, stroke, stroke.width, 0.0001);
                        for &center in &centers {
                            assert_eq!(outline.winding(center), 0, "{case}: SVG keeps the gap center clear at {center:?}");
                        }
                    }
                }
            });
            assert_eq!(spans.len(), cut_spans.len(), "{case}");
            for (before, after) in spans.iter().zip(spans.iter().cycle().skip(1)) {
                assert!(!before.closed && before.anchors.iter().any(|a| a.p != before.anchors[0].p), "{case}: SVG keeps each cut");
                assert!(before.anchors.last().unwrap().p != after.anchors[0].p, "{case}: SVG keeps each gap open");
            }
        }
    }
}

#[test]
fn cut_bridges_check_rounded_joins_across_the_single_span_midpoint() {
    use craft_geom::kurbo::BezPath;

    let (mut s, cut) = setup();
    for (contour, refusal) in [
        ("M0 0H100V50H55L45.0004 2H44.9996L35 50H0V40H-5V20H0Z", true),
        // Both shoulders are 50 pt long, so the existing join lands exactly at the split.
        ("M0 0H100V50H59L45 2L31 50H0V40H-5V20H0Z", true),
        ("M0 0H100V50H55L45.01 2H44.99L35 50H0V40H-5V20H0Z", false),
    ] {
        s.edit("Set the cut contour and stroke", |doc, _| {
            let node = doc.node_mut(NodeId(cut)).unwrap();
            *node.path_data_mut().unwrap() = PathData::from_bezpath(&BezPath::from_svg(contour).unwrap());
            let stroke = StrokeLayer { miter_limit: 10.0, ..StrokeLayer::new(Paint::solid(Color::BLACK), 1.0) };
            node.appearance.items = vec![AppearanceItem::Stroke(stroke)];
            Ok(())
        })
        .unwrap();
        let before = s.doc().unwrap().doc.clone();
        let steps = undo_steps(&s);
        let result = s.execute(CMD, &json!({"bridges": {"count": 1, "width": 10.0, "placement": "extremes"}}));
        if refusal {
            let err = result.expect_err(contour).to_string();
            assert!(err.contains("neighboring stroke"), "{contour}: {err}");
            assert_eq!(s.doc().unwrap().doc, before);
            assert_eq!(undo_steps(&s), steps);
        } else {
            result.unwrap_or_else(|err| panic!("{contour}: {err}"));
            assert!(!s.doc().unwrap().doc.node(NodeId(cut)).unwrap().path_data().unwrap().subpaths[0].closed);
        }
    }
}

#[test]
fn cut_bridges_check_profiled_miters_across_the_single_span_midpoint() {
    use craft_geom::kurbo::BezPath;
    use vectorcraft_doc::WidthProfile;

    let (mut s, cut) = setup();
    let params = json!({"bridges": {"count": 1, "width": 10.0, "placement": "extremes"}});
    for (miter_limit, accepted) in [(10.0, false), (3.0, true)] {
        s.edit("Set a constant width profile on the cut contour", |doc, _| {
            let node = doc.node_mut(NodeId(cut)).unwrap();
            let contour = BezPath::from_svg("M0 0H100V50H59L45 2L31 50H0V40H-5V20H0Z").unwrap();
            *node.path_data_mut().unwrap() = PathData::from_bezpath(&contour);
            let profile = WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] };
            let stroke = StrokeLayer { profile: Some(profile), miter_limit, ..StrokeLayer::new(Paint::solid(Color::BLACK), 1.0) };
            node.appearance.items = vec![AppearanceItem::Stroke(stroke)];
            Ok(())
        })
        .unwrap();
        let before = s.doc().unwrap().doc.clone();
        let steps = undo_steps(&s);
        let result = s.execute(CMD, &params);
        if accepted {
            result.unwrap();
            assert!(!s.doc().unwrap().doc.node(NodeId(cut)).unwrap().path_data().unwrap().subpaths[0].closed);
        } else {
            assert!(result.expect_err("the native miter reaches the opposite cap").to_string().contains("neighboring stroke"));
            assert_eq!(s.doc().unwrap().doc, before);
            assert_eq!(undo_steps(&s), steps);
        }
    }
}

#[test]
fn cut_bridges_measure_short_segments_along_the_contour() {
    use craft_geom::kurbo::BezPath;

    for divisions in [0, 20_000] {
        let (mut s, cut) = setup();
        s.edit("Subdivide the straight edge at the top extreme", |doc, _| {
            let mut contour = BezPath::new();
            contour.move_to((0.0, 0.0));
            for i in 0..=divisions {
                contour.line_to((24.991 + f64::from(i) * 0.0000009, 0.0));
            }
            // A zero-length segment must not affect the measurement either.
            contour.line_to((25.009, 0.0));
            contour.line_to((25.009, 0.0));
            contour.line_to((50.0, 0.0));
            contour.line_to((50.0, 30.0));
            contour.line_to((0.0, 30.0));
            contour.close_path();
            *doc.node_mut(NodeId(cut)).unwrap().path_data_mut().unwrap() = PathData::from_bezpath(&contour);
            Ok(())
        })
        .unwrap();
        s.execute(CMD, &json!({"bridges": {"count": 1, "width": 2.25, "placement": "extremes"}})).unwrap();
        let path = s.doc().unwrap().doc.node(NodeId(cut)).unwrap().path_data().unwrap();
        let [span] = path.subpaths.as_slice() else { panic!("one bridge leaves one open span") };
        let gap = span.anchors[0].p - span.anchors.last().unwrap().p;
        assert!((gap.x - 2.25).abs() < 1e-6 && gap.y.abs() < 1e-6, "{divisions} subdivisions leave a gap of {gap:?}");
    }
}

#[test]
fn cut_bridges_bound_the_anchors_across_cells() {
    use craft_geom::kurbo::BezPath;

    for separate_layer in [false, true] {
        let (mut s, cut) = setup();
        let cut = NodeId(cut);
        let divisions = 6_500;
        s.edit("Subdivide a straight edge outside the bridge", |doc, _| {
            let mut contour = BezPath::new();
            contour.move_to((0.0, 0.0));
            for i in 0..=divisions {
                contour.line_to((44.6 + f64::from(i) * 0.0000009, 0.0));
            }
            contour.line_to((50.0, 0.0));
            contour.line_to((50.0, 30.0));
            contour.line_to((0.0, 30.0));
            contour.close_path();
            *doc.node_mut(cut).unwrap().path_data_mut().unwrap() = PathData::from_bezpath(&contour);
            Ok(())
        })
        .unwrap();
        let mut params = json!({"columns": 2, "bridges": {"count": 12, "width": 2.5, "placement": "extremes"}});
        if separate_layer {
            params["cutId"] = json!(cut.0);
            params["cutLayer"] = json!("Cuts");
            params["cutStroke"] = json!({"color": "#000000"});
        }

        let report = s.execute(CMD, &params).expect("a small repeat keeps the detailed cut");
        let ids = if separate_layer { &report["cutIds"] } else { &report["ids"] };
        let [first, second] = ids.as_array().unwrap().as_slice() else { panic!("expected the original and one copy") };
        assert_ne!(first, second);
        for id in [first, second] {
            let path = s.doc().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().path_data().unwrap();
            assert!(path.anchor_count() > divisions as usize);
        }
        s.execute("edit.undo", &json!({})).unwrap();

        let before = s.doc().unwrap().doc.clone();
        let selection = s.doc().unwrap().selection.clone();
        let steps = undo_steps(&s);
        let redo = s.doc().unwrap().history.redo.len();
        params["columns"] = json!(154);
        params["bridges"]["placement"] = json!("even");
        let result = s.execute(CMD, &params);
        assert!(result.is_err(), "the grid should refuse to materialize over a million cut anchors");
        assert!(result.unwrap_err().to_string().contains("too many cut anchors"));
        assert_eq!(s.doc().unwrap().doc, before);
        assert_eq!(s.doc().unwrap().selection, selection);
        assert_eq!(undo_steps(&s), steps);
        assert_eq!(s.doc().unwrap().history.redo.len(), redo);

        params["bridges"]["placement"] = json!("extremes");
        let report = s.execute(CMD, &params).expect("midpoint subdivision removes the dense run and fits the anchor budget");
        let ids = if separate_layer { &report["cutIds"] } else { &report["ids"] };
        let path = s.doc().unwrap().doc.node(NodeId(ids[0].as_u64().unwrap())).unwrap().path_data().unwrap();
        assert!(path.anchor_count() < divisions as usize);
        assert_eq!(ids.as_array().unwrap().len(), 154);
    }
}

#[test]
fn cut_bridges_retry_when_a_corner_gap_is_too_narrow_for_hpgl() {
    use craft_geom::kurbo::BezPath;

    let (mut s, cut) = setup();
    let cut = NodeId(cut);
    s.edit("Use a tall rectangle with a thin stroke", |doc, _| {
        let node = doc.node_mut(cut).unwrap();
        *node.path_data_mut().unwrap() = PathData::from_bezpath(&BezPath::from_svg("M0 0H50V100H0Z").unwrap());
        node.appearance.items = vec![AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 0.01))];
        Ok(())
    })
    .unwrap();
    let before = s.doc().unwrap().doc.clone();
    let steps = undo_steps(&s);
    for (mut bridges, expected) in [(json!({"count": 12}), 12), (json!({"spacing": 25.0}), 16)] {
        bridges["placement"] = json!("extremes");
        bridges["width"] = json!(0.06);
        assert!(s.execute(CMD, &json!({"bridges": bridges})).unwrap_err().to_string().contains("HP-GL"));
        assert_eq!(s.doc().unwrap().doc, before);
        assert_eq!(undo_steps(&s), steps);

        bridges["width"] = json!(0.09);
        s.execute(CMD, &json!({"bridges": bridges})).expect("midpoint subdivision moves the corner gaps onto the sides");
        let path = s.doc().unwrap().doc.node(cut).unwrap().path_data().unwrap();
        assert_eq!(path.subpaths.len(), expected);
        for (before, after) in path.subpaths.iter().zip(path.subpaths.iter().cycle().skip(1)) {
            let gap = after.anchors[0].p - before.anchors.last().unwrap().p;
            assert!((gap.x.abs().max(gap.y.abs()) - 0.09).abs() < 1e-6, "{gap:?}");
        }
        s.execute("edit.undo", &json!({})).unwrap();
    }
}

#[test]
fn cut_bridges_keep_butt_caps_aligned_with_a_subdivided_edge() {
    use craft_geom::kurbo::{Affine, BezPath};

    for (transform, half_segment) in [(Affine::IDENTITY, 2e-7), (Affine::new([0.0, 1.0, -1.0, 0.0, 0.0, 0.0]), 2e-13)] {
        let (mut s, cut) = setup();
        s.edit("Subdivide the edge at both bridge endpoints", |doc, _| {
            let contour = BezPath::from_svg(&format!(
                "M25 30H0V0H{}H{}H{}H{}H50V30Z",
                24.75 - half_segment,
                24.75 + half_segment,
                25.25 - half_segment,
                25.25 + half_segment
            ))
            .unwrap();
            let node = doc.node_mut(NodeId(cut)).unwrap();
            *node.path_data_mut().unwrap() = PathData::from_bezpath(&(transform * contour));
            node.appearance.items = vec![AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 1.0))];
            Ok(())
        })
        .unwrap();
        s.execute(CMD, &json!({"bridges": {"count": 1, "width": 0.5}})).expect("the retained straight runs keep both butt caps aligned");
        let path = s.doc().unwrap().doc.node(NodeId(cut)).unwrap().path_data().unwrap();
        let [span] = path.subpaths.as_slice() else { panic!("one bridge leaves one open span") };
        assert!(((span.anchors[0].p - span.anchors.last().unwrap().p).hypot() - 0.5).abs() < 1e-6);
    }
}

#[test]
fn cut_bridges_keep_hpgl_endpoints_apart() {
    use craft_geom::kurbo::BezPath;
    use vectorcraft_cut::{Language, Options, encode, plan};

    for (contour, width, accepted) in [
        ("M25 0H50V30H0V0Z", 0.01, false),
        ("M25 0H50V30H0V0Z", 0.1, true),
        // This width exceeds one step along the edge, but its 45 degree projection does not.
        ("M25 25L50 50L20 80L-30 30L0 0Z", 0.09, false),
        ("M25 25L50 50L20 80L-30 30L0 0Z", 0.12, true),
    ] {
        let (mut s, cut) = setup();
        s.edit("Set the cutter contour", |doc, _| {
            let node = doc.node_mut(NodeId(cut)).unwrap();
            *node.path_data_mut().unwrap() = PathData::from_bezpath(&BezPath::from_svg(contour).unwrap());
            node.appearance.items = vec![AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 1.0))];
            Ok(())
        })
        .unwrap();
        let before = s.doc().unwrap().doc.clone();
        let steps = undo_steps(&s);
        let result = s.execute(CMD, &json!({"bridges": {"count": 1, "width": width}}));
        if !accepted {
            assert!(result.expect_err("the bridge is narrower than one step on both axes").to_string().contains("HP-GL"));
            assert_eq!(s.doc().unwrap().doc, before);
            assert_eq!(undo_steps(&s), steps);
            continue;
        }
        result.unwrap();
        let node = s.doc().unwrap().doc.node(NodeId(cut)).unwrap();
        let (bytes, _) = encode(&plan(&[node], &Options { language: Language::Hpgl, ..Options::default() }).unwrap()).unwrap();
        let program = std::str::from_utf8(&bytes).unwrap();
        let start = program.split(';').find_map(|command| command.trim().strip_prefix("PU").filter(|s| !s.is_empty())).unwrap();
        let draw = program.split(';').filter_map(|command| command.trim().strip_prefix("PD")).next_back().unwrap();
        let mut coordinates = draw.rsplitn(3, ',');
        let y = coordinates.next().unwrap();
        let x = coordinates.next().unwrap();
        assert_ne!(start, format!("{x},{y}"), "{program}");
    }
}

#[test]
fn cut_bridges_bound_checks_for_joins_created_by_svg_rounding() {
    use craft_geom::kurbo::BezPath;

    let bridges = json!({"bridges": {"count": 1, "width": 10.0, "placement": "extremes"}});
    for (case, vertices, turns, vertical, fails) in [
        ("a few turns", 8, true, false, false),
        ("redundant horizontal lines", 960, false, false, false),
        ("redundant vertical lines and curves", 960, false, true, false),
        ("many turns", 960, true, false, true),
    ] {
        let (mut s, cut) = setup();
        s.edit("Put short segments in one SVG rounding cell", |doc, _| {
            let mut contour = BezPath::new();
            contour.move_to((0.0, 0.0));
            contour.line_to((100.0, 0.0));
            contour.line_to((100.0, 30.0));
            let mut last_x = 100.0;
            let step = 0.0008 / f64::from(vertices);
            for i in 0..vertices {
                let x = 50.0004 - f64::from(i) * step;
                let y = if turns && i % 2 == 0 { 30.0 + step / 2.0 } else { 30.0 };
                if vertical && i % 2 == 0 {
                    contour.curve_to(((last_x + x) / 2.0, y), (x, y), (x, y));
                } else {
                    contour.line_to((x, y));
                }
                last_x = x;
            }
            contour.line_to((0.0, 30.0));
            contour.close_path();
            if vertical {
                contour.apply_affine(craft_geom::kurbo::Affine::new([0.0, 1.0, -1.0, 0.0, 0.0, 0.0]));
            }
            let node = doc.node_mut(NodeId(cut)).unwrap();
            *node.path_data_mut().unwrap() = PathData::from_bezpath(&contour);
            node.appearance.items = vec![AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 1.0))];
            Ok(())
        })
        .unwrap();
        let before = s.doc().unwrap().doc.clone();
        let steps = undo_steps(&s);
        let result = s.execute(CMD, &bridges);
        if fails {
            let err = result.expect_err(case).to_string();
            assert!(err.contains("too complex to check"), "{case}: {err}");
            assert_eq!(s.doc().unwrap().doc, before);
            assert_eq!(undo_steps(&s), steps);
        } else {
            result.unwrap_or_else(|err| panic!("{case}: {err}"));
            assert!(!s.doc().unwrap().doc.node(NodeId(cut)).unwrap().path_data().unwrap().subpaths[0].closed);
        }
    }
}

#[test]
fn cut_bridges_refuse_protected_source_containers_before_grouping() {
    for command in ["object.clippingMask.make", "object.compoundShape.make"] {
        let (mut s, cut) = setup();
        let member = s.execute("shape.rectangle", &json!({"x": 10, "y": 5, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [cut, member]})).unwrap();
        let source = s.execute(command, &json!({})).unwrap()["id"].as_u64().unwrap();
        let art = s.execute("shape.rectangle", &json!({"x": 100, "y": 0, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [cut, art]})).unwrap();

        let before = s.doc().unwrap().doc.clone();
        let selection = s.doc().unwrap().selection.clone();
        let steps = undo_steps(&s);
        assert!(before.ancestry(NodeId(cut)).unwrap().contains(&NodeId(source)));
        assert!(!before.ancestry(NodeId(art)).unwrap().contains(&NodeId(source)));
        for cut_layer in [None, Some("Die Cut")] {
            let mut params = json!({"cutId": cut, "columns": 2, "bridges": {"count": 4, "width": 2.25, "placement": "extremes"}});
            if let Some(layer) = cut_layer {
                params["cutLayer"] = json!(layer);
            }
            let error = s.execute(CMD, &params).expect_err(command).to_string();
            assert!(error.contains("outside a clipped or live object") || error.contains("source container"), "{command}: {error}");
            assert_eq!(s.doc().unwrap().doc, before);
            assert_eq!(s.doc().unwrap().selection, selection);
            assert_eq!(undo_steps(&s), steps);
        }
    }
}

#[test]
fn cut_bridges_refuse_a_live_paint_edge() {
    use vectorcraft_tools::builder::edges;

    let (mut s, _) = setup();
    s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
    let group = NodeId(s.execute("livePaint.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    let before = s.doc().unwrap().doc.clone();
    let selection = s.doc().unwrap().selection.clone();
    let steps = undo_steps(&s);
    let cut = edges(before.node(group).unwrap())[0];
    assert!(cut.path_data().unwrap().subpaths[0].closed);
    let params = json!({"cutId": cut.id.0, "columns": 2, "bridges": {"count": 4, "width": 2.25}});
    let error = s.execute(CMD, &params).expect_err("a Live Paint edge cannot be opened for bridges");
    assert!(error.to_string().contains("outside a Live Paint group"), "{error}");
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(s.doc().unwrap().selection, selection);
    assert_eq!(undo_steps(&s), steps);
}

#[test]
fn cut_bridges_check_source_effects_before_regrouping() {
    for (on_row, active) in [(false, true), (false, false), (true, true), (true, false)] {
        let (mut s, cut) = setup();
        let member = s.execute("shape.rectangle", &json!({"x": 10, "y": 5, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        let art = s.execute("shape.rectangle", &json!({"x": 100, "y": 0, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        let source = s
            .edit("Add an effect to the cut's source group", |doc, selection| {
                let source = group_nodes(doc, &[NodeId(cut), NodeId(member)])?;
                let appearance = &mut doc.node_mut(source).unwrap().appearance;
                let mut effect = effects::new_effect("path.offsetPath", &json!({"offset": 5.0})).unwrap();
                if on_row {
                    let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
                    stroke.opacity = if active { 1.0 } else { 0.0 };
                    stroke.effects.push(effect);
                    appearance.items.push(AppearanceItem::Stroke(stroke));
                } else {
                    effect.visible = active;
                    appearance.effects.push(effect);
                }
                selection.set([NodeId(cut), NodeId(art)]);
                Ok(source)
            })
            .unwrap();
        let before = s.doc().unwrap().doc.clone();
        let selection = s.doc().unwrap().selection.clone();
        let steps = undo_steps(&s);
        let params = json!({"cutId": cut, "columns": 2, "bridges": {"count": 4, "width": 2.25}});
        let result = s.execute(CMD, &params);
        if active {
            assert!(result.expect_err("the source effect must protect the contour").to_string().contains("source container"));
            assert_eq!(s.doc().unwrap().doc, before);
            assert_eq!(s.doc().unwrap().selection, selection);
            assert_eq!(undo_steps(&s), steps);
        } else {
            assert_eq!(result.unwrap()["count"], 2);
            let doc = &s.doc().unwrap().doc;
            assert!(!doc.ancestry(NodeId(cut)).unwrap().contains(&source));
            assert_eq!(doc.parent_of(NodeId(member)), Some(source));
        }
    }
}

#[test]
fn cut_bridges_check_the_parent_used_after_grouping() {
    use craft_geom::kurbo::BezPath;

    let (mut s, cut) = setup();
    let cut = NodeId(cut);
    let art = s.execute("shape.rectangle", &json!({"x": 100, "y": 0, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    let (source, destination) = s
        .edit("Put the cut and artwork in separate groups", |doc, selection| {
            let node = doc.node_mut(cut).unwrap();
            *node.path_data_mut().unwrap() = PathData::from_bezpath(&BezPath::from_svg("M0 0H50V1H0Z").unwrap());
            node.appearance.items.clear();
            let source = group_nodes(doc, &[cut])?;
            let destination = group_nodes(doc, &[NodeId(art)])?;
            doc.node_mut(destination).unwrap().appearance.items = vec![AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 3.0))];
            selection.set([cut, NodeId(art)]);
            Ok((source, destination))
        })
        .unwrap();
    let params = json!({"cutId": cut, "columns": 2, "gapX": 120.0, "bridges": {"count": 1, "width": 10.0, "placement": "extremes"}});
    let before = s.doc().unwrap().doc.clone();
    let selection = s.doc().unwrap().selection.clone();
    let steps = undo_steps(&s);
    assert!(s.execute(CMD, &params).unwrap_err().to_string().contains("covers the center"));
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(s.doc().unwrap().selection, selection);
    assert_eq!(undo_steps(&s), steps);

    s.edit("Move the inherited stroke to the source group", |doc, _| {
        let paint = std::mem::take(&mut doc.node_mut(destination).unwrap().appearance.items);
        doc.node_mut(source).unwrap().appearance.items = paint;
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [source, art]})).unwrap();
    assert!(s.execute(CMD, &params).unwrap_err().to_string().contains("covers the center"));
    s.execute("select.set", &json!({"ids": [cut, art]})).unwrap();
    let result = s.execute(CMD, &params).unwrap();
    let doc = &s.doc().unwrap().doc;
    let ids = result["ids"].as_array().unwrap();
    assert_eq!(ids.len(), 2);
    for id in ids {
        let group = NodeId(id.as_u64().unwrap());
        assert!(doc.ancestry(group).unwrap().contains(&destination));
        let children = doc.node(group).unwrap().children().unwrap();
        assert!(!children[0].path_data().unwrap().subpaths[0].closed);
        assert!(children[0].appearance.has_drawn_stroke());
    }
    assert!(doc.node(source).unwrap().children().unwrap().is_empty());
}

#[test]
fn cut_bridges_sample_placed_gradient_opacity_at_the_gap_center() {
    use craft_geom::kurbo::BezPath;
    use vectorcraft_color::{Gradient, GradientPaint, GradientStop};
    use vectorcraft_doc::LineCap;

    for (extra_first, shifted_gradient) in [(None, false), (Some(false), false), (Some(true), false), (Some(false), true)] {
        let (mut s, cut) = setup();
        let cut = NodeId(cut);
        let mut gradient = GradientPaint::new(Gradient {
            stops: [(0.0, 1.0), (0.4, 0.0), (0.6, 0.0), (1.0, 1.0)]
                .map(|(offset, opacity)| GradientStop { opacity, ..GradientStop::new(offset, Color::BLACK) })
                .to_vec(),
            ..Gradient::default()
        });
        gradient.pin(Rect::new(0.0, 0.0, 50.0, 1.0));
        let covering_paint = if shifted_gradient {
            let mut shifted = gradient.clone();
            shifted.transform(Affine::translate((25.0, 0.0)));
            Paint::Gradient(Box::new(shifted))
        } else {
            Paint::solid(Color::BLACK)
        };
        let paint = Paint::Gradient(Box::new(gradient));
        s.edit("Set the cut contour and strokes", |doc, _| {
            let node = doc.node_mut(cut).unwrap();
            *node.path_data_mut().unwrap() = PathData::from_bezpath(&BezPath::from_svg("M0 0H50V1H0Z").unwrap());
            let stroke = |paint| AppearanceItem::Stroke(StrokeLayer { cap: LineCap::Butt, ..StrokeLayer::new(paint, 3.0) });
            node.appearance.items = vec![stroke(paint.clone())];
            if let Some(first) = extra_first {
                node.appearance.items.insert(usize::from(!first), stroke(covering_paint));
            }
            Ok(())
        })
        .unwrap();
        let before = s.doc().unwrap().doc.clone();
        let result = s.execute(CMD, &json!({"columns": 2, "bridges": {"count": 1, "width": 10.0, "placement": "extremes"}}));
        if extra_first.is_some() {
            assert!(result.unwrap_err().to_string().contains("covers the center"));
            assert_eq!(s.doc().unwrap().doc, before);
        } else {
            let result = result.unwrap();
            let ids = result["ids"].as_array().unwrap();
            assert_eq!(ids.len(), 2);
            for id in ids {
                let node = s.doc().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap();
                let [span] = node.path_data().unwrap().subpaths.as_slice() else { panic!("expected one retained span") };
                assert!(!span.closed);
            }
            assert_eq!(s.doc().unwrap().doc.node(cut).unwrap().appearance.stroke_paint(), paint);
        }
    }
}

#[test]
fn cut_bridges_check_rasterized_gradient_coverage_at_the_gap_center() {
    use craft_geom::kurbo::{BezPath, Point};
    use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientMethod, GradientPaint, GradientStop};

    for (kind, method, height) in [
        (GradientKind::Diamond, GradientMethod::Classic, 1.0),
        (GradientKind::Diamond, GradientMethod::Classic, 30.0),
        (GradientKind::Conic, GradientMethod::Classic, 1.0),
        (GradientKind::Linear, GradientMethod::Perceptual, 1.0),
        (GradientKind::Linear, GradientMethod::Classic, 1.0),
    ] {
        let (mut s, cut) = setup();
        let mut gradient = GradientPaint::new(Gradient {
            kind,
            method,
            stops: [(0.0, 0.0), (0.001, 0.0), (0.002, 1.0), (1.0, 1.0)]
                .map(|(offset, opacity)| GradientStop { opacity, ..GradientStop::new(offset, Color::BLACK) })
                .to_vec(),
            ..Gradient::default()
        });
        gradient.geom = Some(GradientGeom { start: Point::new(25.0, 0.0), end: Point::new(50.0, 0.0), aspect: 1.0, focal: None });
        s.edit("Set a gradient stroke over a cut contour", |doc, _| {
            let node = doc.node_mut(NodeId(cut)).unwrap();
            *node.path_data_mut().unwrap() = PathData::from_bezpath(&BezPath::from_svg(&format!("M0 0H50V{height}H0Z")).unwrap());
            node.appearance.items = vec![AppearanceItem::Stroke(StrokeLayer::new(Paint::Gradient(Box::new(gradient)), 3.0))];
            Ok(())
        })
        .unwrap();
        let before = s.doc().unwrap().doc.clone();
        let result = s.execute(CMD, &json!({"bridges": {"count": 1, "width": 10.0, "placement": "extremes"}}));
        if height == 1.0 && (kind != GradientKind::Linear || method != GradientMethod::Classic) {
            assert!(result.expect_err("the retained gradient can paint the gap").to_string().contains("covers the center"));
            assert_eq!(s.doc().unwrap().doc, before);
        } else if kind == GradientKind::Diamond {
            assert_eq!(result.unwrap()["count"], 1);
            let node = s.doc().unwrap().doc.node(NodeId(cut)).unwrap();
            assert!(node.appearance.painted_strokes().any(|stroke| stroke.paint == Paint::solid(Color::BLACK)));
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(s.doc().unwrap().doc, before);
            s.edit("Add a solid cut stroke under the diamond", |doc, _| {
                let items = &mut doc.node_mut(NodeId(cut)).unwrap().appearance.items;
                items.insert(0, AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 1.0)));
                Ok(())
            })
            .unwrap();
            assert_eq!(s.execute(CMD, &json!({"bridges": {"count": 1, "width": 10.0, "placement": "extremes"}})).unwrap()["count"], 1);
        } else {
            assert_eq!(result.unwrap()["count"], 1);
        }
    }
}

#[test]
fn cut_bridges_keep_placed_gradient_coverage_in_the_paint_space() {
    use craft_geom::kurbo::BezPath;
    use vectorcraft_color::{Gradient, GradientPaint, GradientSpread, GradientStop};
    use vectorcraft_doc::FillLayer;

    for (inherited, fallback, columns, repeats, clear) in
        [(false, false, 2, 3, true), (false, false, 1, 2, false), (true, false, 1, 1, true), (true, false, 2, 1, false), (false, true, 1, 3, true)]
    {
        let (mut s, cut) = setup();
        let cut = NodeId(cut);
        let mut gradient = GradientPaint::new(Gradient {
            spread: GradientSpread::Repeat,
            repeats,
            stops: [(0.0, 1.0), (0.4, 0.0), (0.6, 0.0), (1.0, 1.0)]
                .map(|(offset, opacity)| GradientStop { opacity, ..GradientStop::new(offset, Color::BLACK) })
                .to_vec(),
            ..Gradient::default()
        });
        gradient.pin(Rect::new(0.0, 0.0, 50.0, 1.0));
        let paint = Paint::Gradient(Box::new(gradient));
        s.edit("Set the cut contour and stroke", |doc, _| {
            let node = doc.node_mut(cut).unwrap();
            let svg = if fallback { "M0 0H50V0.25H0Z" } else { "M0 0H50V1H0Z" };
            *node.path_data_mut().unwrap() = PathData::from_bezpath(&BezPath::from_svg(svg).unwrap());
            node.appearance.items.clear();
            let owner = if inherited { doc.ancestry(cut).unwrap()[0] } else { cut };
            let item = if fallback { AppearanceItem::Fill(FillLayer::new(paint)) } else { AppearanceItem::Stroke(StrokeLayer::new(paint, 3.0)) };
            doc.node_mut(owner).unwrap().appearance.items = vec![item];
            Ok(())
        })
        .unwrap();
        let params = json!({"columns": columns, "gapX": 20.0, "bridges": {"count": 1, "width": 10.0, "placement": "extremes"}});
        if clear {
            assert_eq!(s.execute(CMD, &params).unwrap()["count"], columns);
        } else {
            let before = s.doc().unwrap().doc.clone();
            assert!(s.execute(CMD, &params).unwrap_err().to_string().contains("covers the center"));
            assert_eq!(s.doc().unwrap().doc, before);
        }
    }
}

#[test]
fn cut_bridges_sample_inherited_gradients_in_a_copied_subtree() {
    use craft_geom::kurbo::BezPath;
    use vectorcraft_color::{Gradient, GradientPaint, GradientStop};

    let (mut s, cut) = setup();
    let cut = NodeId(cut);
    let root = s
        .edit("Place the cut under a painted group", |doc, selection| {
            let node = doc.node_mut(cut).unwrap();
            *node.path_data_mut().unwrap() = PathData::from_bezpath(&BezPath::from_svg("M0 0H50V1H0Z").unwrap());
            node.appearance.items.clear();
            let mut gradient = GradientPaint::new(Gradient {
                stops: [(0.0, 1.0), (0.4, 0.0), (0.6, 0.0), (1.0, 1.0)]
                    .map(|(offset, opacity)| GradientStop { opacity, ..GradientStop::new(offset, Color::BLACK) })
                    .to_vec(),
                ..Gradient::default()
            });
            gradient.pin(Rect::new(0.0, 0.0, 50.0, 1.0));
            let owner = group_nodes(doc, &[cut])?;
            let paint = Paint::Gradient(Box::new(gradient));
            doc.node_mut(owner).unwrap().appearance.items = vec![AppearanceItem::Stroke(StrokeLayer::new(paint, 3.0))];
            let root = group_nodes(doc, &[owner])?;
            selection.set([root]);
            Ok(root)
        })
        .unwrap();
    let params =
        json!({"cutId": cut, "columns": 2, "gapX": 20.0, "rotate": "columns", "bridges": {"count": 1, "width": 10.0, "placement": "extremes"}});
    let result = s.execute(CMD, &params).unwrap();
    let [original, copy] = result["ids"].as_array().unwrap().as_slice() else { panic!("expected two groups") };
    assert_eq!(original.as_u64(), Some(root.0));
    assert_ne!(original, copy);
    for id in [original, copy] {
        let root = s.doc().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap();
        let owner = &root.children().unwrap()[0];
        let node = &owner.children().unwrap()[0];
        assert!(node.appearance.items.is_empty(), "the inherited stroke is the only cut paint");
        let path = node.path_data().unwrap();
        let [span] = path.subpaths.as_slice() else { panic!("expected one retained span") };
        assert!(!span.closed);
        let Paint::Gradient(gradient) = owner.appearance.stroke_paint() else { panic!("expected inherited gradient") };
        let geom = gradient.geom.unwrap();
        let center = span.anchors.first().unwrap().p.midpoint(span.anchors.last().unwrap().p);
        let t = geom.param_at(gradient.gradient.kind, center) as f32;
        assert_eq!(gradient.gradient.sample_with(t, |a, _, _| *a).1, 0.0);
    }
}

#[test]
fn cut_bridges_use_the_destination_layers_stroke_before_falling_back() {
    use vectorcraft_doc::Dash;

    for (visible, dashed) in [(true, false), (false, false), (true, true)] {
        let (mut s, cut) = setup();
        let layer = s
            .edit("Set the cut layer stroke", |doc, _| {
                doc.node_mut(NodeId(cut)).unwrap().appearance.items.clear();
                let layer = doc.add_layer(Some("Die Cut"));
                let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 2.0);
                stroke.visible = visible;
                if dashed {
                    stroke.dash = Some(Dash { pattern: vec![3.0, 2.0], ..Dash::default() });
                }
                doc.node_mut(layer).unwrap().appearance.items = vec![AppearanceItem::Stroke(stroke)];
                Ok(layer)
            })
            .unwrap();
        let before = s.doc().unwrap().doc.clone();
        let result = s.execute(CMD, &json!({"cutId": cut, "cutLayer": "Die Cut", "columns": 2, "bridges": {"count": 4, "width": 2.25}}));
        let doc = &s.doc().unwrap().doc;
        if dashed {
            assert!(result.expect_err("the destination stroke is dashed").to_string().contains("undashed strokes"));
            assert_eq!(*doc, before);
        } else {
            let result = result.unwrap();
            let [original, copy] = result["cutIds"].as_array().unwrap().as_slice() else { panic!("expected two cuts") };
            assert_eq!(original.as_u64(), Some(cut));
            assert_ne!(original, copy);
            for id in [original, copy] {
                let id = NodeId(id.as_u64().unwrap());
                assert_eq!(doc.parent_of(id), Some(layer));
                assert_eq!(doc.node(id).unwrap().appearance.has_drawn_stroke(), !visible);
            }
        }
    }
}

#[test]
fn cut_bridges_refuse_unverified_gradient_cut_paint() {
    use vectorcraft_color::{Gradient, GradientPaint, GradientStop};
    use vectorcraft_doc::FillLayer;

    for (owner, left, expect_visible) in [
        ("destination", -200.0, false),
        ("destination", -55.0, false),
        ("destination", 100.0, true),
        ("local", -200.0, false),
        ("fallback", -200.0, false),
    ] {
        let (mut s, cut) = setup();
        s.edit("Place the visible part of the gradient away from the cuts", |doc, _| {
            let mut gradient = GradientPaint::new(Gradient {
                stops: vec![GradientStop::new(0.0, Color::BLACK), GradientStop { opacity: 0.0, ..GradientStop::new(1.0, Color::BLACK) }],
                ..Gradient::default()
            });
            gradient.pin(Rect::new(left, 0.0, left + 100.0, 30.0));
            let paint = Paint::Gradient(Box::new(gradient));
            let layer = doc.add_layer(Some("Die Cut"));
            let node = doc.node_mut(NodeId(cut)).unwrap();
            node.appearance.items.clear();
            node.appearance.items.push(AppearanceItem::Fill(FillLayer::new(if owner == "fallback" {
                paint.clone()
            } else {
                Paint::solid(Color::BLACK)
            })));
            if owner != "fallback" {
                let id = if owner == "destination" { layer } else { NodeId(cut) };
                doc.node_mut(id).unwrap().appearance.items.push(AppearanceItem::Stroke(StrokeLayer::new(paint, 2.0)));
            }
            Ok(())
        })
        .unwrap();
        let before = s.doc().unwrap().doc.clone();
        let params = json!({"cutId": cut, "cutLayer": "Die Cut", "columns": 2, "bridges": {"count": 4, "width": 2.25}});
        let result = s.execute(CMD, &params);
        if expect_visible {
            let result = result.unwrap();
            let [first, second] = result["cutIds"].as_array().unwrap().as_slice() else { panic!("expected the original and one copy") };
            assert_ne!(first, second);
            for id in [first, second] {
                let node = s.doc().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap();
                assert!(node.appearance.items.is_empty(), "the inherited gradient supplies cut paint");
            }
        } else {
            let err = result.expect_err("the only gradient cannot be confirmed to paint the retained cuts");
            assert!(err.to_string().contains("cannot verify paint"), "{owner} at {left}: {err}");
            assert_eq!(s.doc().unwrap().doc, before);
        }
    }
}

#[test]
fn cut_bridges_verify_gradient_paint_on_each_retained_span() {
    use vectorcraft_color::{Gradient, GradientPaint, GradientSpread, GradientStop};

    // The last gradient ends left of the cut, which lies in its mirrored run.
    for (stops, spread, from, to, accepted) in [
        (vec![(0.0, 1.0), (0.08, 1.0), (0.1, 0.0), (1.0, 0.0)], GradientSpread::Pad, 0.0, 50.0, false),
        (vec![(0.0, 1.0), (0.9, 1.0), (1.0, 0.0)], GradientSpread::Pad, 0.0, 50.0, true),
        (vec![(0.0, 0.0), (0.1, 1.0), (0.9, 1.0), (1.0, 0.0)], GradientSpread::Reflect, -65.0, -5.0, true),
    ] {
        let (mut s, cut) = setup();
        let cut = NodeId(cut);
        let mut gradient = GradientPaint::new(Gradient {
            stops: stops.into_iter().map(|(offset, opacity)| GradientStop { opacity, ..GradientStop::new(offset, Color::BLACK) }).collect(),
            spread,
            ..Gradient::default()
        });
        gradient.pin(Rect::new(from, 0.0, to, 30.0));
        let paint = Paint::Gradient(Box::new(gradient));
        s.edit("Stroke the cut with a gradient that has clear stops", |doc, _| {
            doc.node_mut(cut).unwrap().appearance.items = vec![AppearanceItem::Stroke(StrokeLayer::new(paint.clone(), 1.0))];
            Ok(())
        })
        .unwrap();
        let before = s.doc().unwrap().doc.clone();
        let result = s.execute(CMD, &json!({"cutId": cut.0, "bridges": {"count": 4, "width": 2.25}}));
        if accepted {
            result.unwrap();
            let node = s.doc().unwrap().doc.node(cut).unwrap();
            assert_eq!(node.path_data().unwrap().subpaths.len(), 4);
            assert_eq!(node.appearance.stroke_paint(), paint, "the gradient paints every span, so no fallback stroke is added");
        } else {
            let err = result.expect_err("a span on the right side is clear along its whole length");
            assert!(err.to_string().contains("cannot verify paint"), "{err}");
            assert_eq!(s.doc().unwrap().doc, before);
        }
    }
}

#[test]
fn cut_bridges_retry_when_an_extreme_subdivision_leaves_an_unpainted_cut() {
    use craft_geom::kurbo::{BezPath, Point};
    use vectorcraft_color::{Gradient, GradientGeom, GradientPaint, GradientStop};

    let (mut s, cut) = setup();
    let cut = NodeId(cut);
    let mut gradient = GradientPaint::new(Gradient {
        stops: [(0.0, 1.0), (0.0075, 0.0), (0.2425, 0.0), (0.25, 1.0), (1.0, 1.0)]
            .map(|(offset, opacity)| GradientStop { opacity, ..GradientStop::new(offset, Color::BLACK) })
            .to_vec(),
        ..Gradient::default()
    });
    gradient.geom = Some(GradientGeom { start: Point::ORIGIN, end: Point::new(0.0, 100.0), aspect: 1.0, focal: None });
    let paint = Paint::Gradient(Box::new(gradient));
    s.edit("Leave the first quarter of each upright edge clear", |doc, _| {
        let node = doc.node_mut(cut).unwrap();
        *node.path_data_mut().unwrap() = PathData::from_bezpath(&BezPath::from_svg("M12.5 0H50V100H0V0Z").unwrap());
        node.appearance.items = vec![AppearanceItem::Stroke(StrokeLayer::new(paint.clone(), 0.01))];
        Ok(())
    })
    .unwrap();
    let before = s.doc().unwrap().doc.clone();
    let steps = undo_steps(&s);
    // Even placement has the same centers as the first extreme layout on this contour.
    let even = json!({"bridges": {"spacing": 25.0, "width": 2.0}});
    assert!(s.execute(CMD, &even).unwrap_err().to_string().contains("cannot verify paint"));
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(undo_steps(&s), steps);

    s.execute(CMD, &json!({"bridges": {"spacing": 25.0, "width": 2.0, "placement": "extremes"}}))
        .expect("midpoint subdivision extends each cut into painted parts of the contour");
    let node = s.doc().unwrap().doc.node(cut).unwrap();
    assert_eq!(node.path_data().unwrap().subpaths.len(), 16);
    assert_eq!(node.appearance.stroke_paint(), paint);
}

#[test]
fn cut_bridges_fall_back_when_svg_writes_the_cut_paint_as_clear() {
    use craft_geom::kurbo::Point;
    use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientMethod, GradientPaint, GradientSpread, GradientStop};
    use vectorcraft_doc::{StrokeGradientMode, WidthProfile};

    let faint = |opacity: f32| {
        let mut gradient = GradientPaint::new(Gradient {
            stops: [0.0, 1.0].map(|offset| GradientStop { opacity, ..GradientStop::new(offset, Color::BLACK) }).to_vec(),
            ..Gradient::default()
        });
        gradient.pin(Rect::new(0.0, 0.0, 50.0, 30.0));
        Paint::Gradient(Box::new(gradient))
    };
    // SVG writes the stop offsets with four decimals, so the first stripe's three middle stops
    // share the offset 0.5 and leave the opaque one nothing to paint. Across a stroke, SVG writes
    // the offsets of all 100 repeats, which are a hundredth as far apart.
    let stripe = |start: f32, step: f32, repeats: u32| {
        let stops = [(0.0, 0.0), (start, 0.0), (start + step, 1.0), (start + 2.0 * step, 0.0), (1.0, 0.0)];
        let mut gradient = GradientPaint::new(Gradient {
            stops: stops.map(|(offset, opacity)| GradientStop { opacity, ..GradientStop::new(offset, Color::BLACK) }).to_vec(),
            spread: if repeats > 1 { GradientSpread::Repeat } else { GradientSpread::Pad },
            repeats,
            ..Gradient::default()
        });
        gradient.pin(Rect::new(0.0, 0.0, 50.0, 30.0));
        Paint::Gradient(Box::new(gradient))
    };
    let solid = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
    let across = |paint| StrokeLayer { gradient_mode: StrokeGradientMode::Across, ..StrokeLayer::new(paint, 1.0) };
    // SVG writes an ellipse as a matrix with three decimals, so an aspect of 0.0004 becomes 0.
    let radial = |aspect| {
        let Paint::Gradient(mut gradient) = faint(1.0) else { panic!("expected a gradient") };
        gradient.gradient.kind = GradientKind::Radial;
        gradient.geom = Some(GradientGeom { start: Point::new(25.0, 15.0), end: Point::new(125.0, 15.0), aspect, focal: None });
        Paint::Gradient(gradient)
    };
    let radial_center = || {
        let Paint::Gradient(mut gradient) = radial(1.0) else { panic!("expected a gradient") };
        let stops = [(0.0, 1.0), (0.00004, 0.0), (1.0, 0.0)];
        gradient.gradient.stops = stops.map(|(offset, opacity)| GradientStop { opacity, ..GradientStop::new(offset, Color::BLACK) }).to_vec();
        Paint::Gradient(gradient)
    };
    let rasterized = || {
        let Paint::Gradient(mut gradient) = faint(1.0) else { panic!("expected a gradient") };
        gradient.gradient.method = GradientMethod::Perceptual;
        Paint::Gradient(gradient)
    };
    let mut stopless_conic = GradientPaint::new(Gradient { method: GradientMethod::Perceptual, ..Gradient::new(GradientKind::Conic, vec![]) });
    stopless_conic.pin(Rect::new(0.0, 0.0, 50.0, 30.0));
    let edge = || {
        let Paint::Gradient(mut gradient) = faint(1.0) else { panic!("expected a gradient") };
        let stops = [(0.0, 1.0), (0.1, 0.0), (1.0, 0.0)];
        gradient.gradient.stops = stops.map(|(offset, opacity)| GradientStop { opacity, ..GradientStop::new(offset, Color::BLACK) }).to_vec();
        Paint::Gradient(gradient)
    };
    // A 1 pt row that paints 0.0005 pt on the left and half of `right` on the other side.
    let profiled = |right| StrokeLayer { profile: Some(WidthProfile { points: vec![(0.0, 0.001, right)] }), ..solid.clone() };
    // SVG keeps three decimals of opacity, so 0.00001 is written as 0 and 0.01 stays visible.
    let cases = [
        ("solid row", StrokeLayer { opacity: 0.00001, ..solid.clone() }, true),
        ("solid row", StrokeLayer { opacity: 0.01, ..solid.clone() }, false),
        ("gradient stops", StrokeLayer::new(faint(0.00001), 1.0), true),
        ("gradient stops", StrokeLayer::new(faint(0.01), 1.0), false),
        ("gradient stripe", StrokeLayer::new(stripe(0.50001, 0.00001, 1), 1.0), true),
        ("stops across", across(faint(0.00001)), true),
        ("stops across", across(faint(0.01)), false),
        ("stripe across", across(stripe(0.50001, 0.00001, 1)), true),
        ("stripe across", across(stripe(0.4, 0.1, 1)), false),
        ("repeated stripe across", across(stripe(0.496, 0.004, 100)), true),
        ("repeated stripe across", across(stripe(0.4, 0.1, 100)), false),
        // SVG writes a plain stroke's width with three decimals, and the others as outlines whose
        // edges can round together.
        ("thin row", StrokeLayer::new(Paint::solid(Color::BLACK), 0.0004), true),
        ("thin row", StrokeLayer::new(Paint::solid(Color::BLACK), 0.001), false),
        ("thin gradient", StrokeLayer::new(faint(1.0), 0.001), false),
        ("thin rasterized gradient", StrokeLayer::new(rasterized(), 0.001), true),
        ("thin rasterized gradient", StrokeLayer::new(rasterized(), 0.002), false),
        ("stopless Perceptual conic", StrokeLayer::new(Paint::Gradient(Box::new(stopless_conic)), 1.0), true),
        // The rounded outline can miss the offsets at the edges of a thin stroke.
        ("paint at one edge", StrokeLayer { width: 0.0024, ..across(edge()) }, true),
        ("paint at one edge", across(edge()), false),
        ("flat radial", StrokeLayer::new(radial(0.0004), 1.0), true),
        ("flat radial", StrokeLayer::new(radial(0.01), 1.0), false),
        ("radial center stripe", StrokeLayer::new(radial_center(), 1.0), true),
        ("thin across", StrokeLayer { width: 0.001, ..across(faint(1.0)) }, true),
        ("thin across", StrokeLayer { width: 0.002, ..across(faint(1.0)) }, false),
        ("thin profile", profiled(0.0), true),
        ("thin profile", profiled(0.003), false),
    ];
    for (case, stroke, fallback) in cases {
        let (mut s, cut) = setup();
        let cut = NodeId(cut);
        s.edit("Stroke the cut with faint paint", |doc, _| {
            doc.node_mut(cut).unwrap().appearance.items = vec![AppearanceItem::Stroke(stroke.clone())];
            Ok(())
        })
        .unwrap();
        s.execute(CMD, &json!({"cutId": cut.0, "bridges": {"count": 4, "width": 2.25}})).unwrap();
        let node = s.doc().unwrap().doc.node(cut).unwrap();
        let strokes: Vec<_> = node
            .appearance
            .items
            .iter()
            .filter_map(|item| match item {
                AppearanceItem::Stroke(stroke) => Some(stroke),
                AppearanceItem::Fill(_) => None,
            })
            .collect();
        if fallback {
            let [kept, added] = strokes.as_slice() else { panic!("{case}: expected the faint stroke and a fallback, got {strokes:?}") };
            assert_eq!(*kept, &stroke, "{case}");
            assert_eq!(added.paint, Paint::solid(Color::BLACK), "{case}");
            assert_eq!(added.opacity, 1.0, "{case}");
        } else {
            assert_eq!(strokes, [&stroke], "{case}: the stroke stays visible in SVG, so no fallback is added");
        }
    }
}

#[test]
fn cut_bridges_check_the_gap_center_with_the_offsets_svg_writes() {
    use craft_geom::kurbo::BezPath;
    use vectorcraft_color::{Gradient, GradientPaint, GradientStop};
    use vectorcraft_doc::LineCap;

    // The top bridge's center lies at 0.50004 along the gradient. SVG writes the offsets with four
    // decimals: 0.500049 and 0.500149 become 0.5 and 0.5001, which leaves 40% opacity there, while
    // 0.50006 and 0.5001 both become 0.5001 and leave it clear.
    for (clear_until, opaque_from, accepted) in [(0.500049, 0.500149, false), (0.50006, 0.5001, true)] {
        let (mut s, cut) = setup();
        let cut = NodeId(cut);
        let mut gradient = GradientPaint::new(Gradient {
            stops: [(0.0, 0.0), (clear_until, 0.0), (opaque_from, 1.0), (1.0, 1.0)]
                .map(|(offset, opacity)| GradientStop { opacity, ..GradientStop::new(offset, Color::BLACK) })
                .to_vec(),
            ..Gradient::default()
        });
        gradient.pin(Rect::new(-12476.0, 0.0, 12524.0, 1.0));
        let paint = Paint::Gradient(Box::new(gradient));
        s.edit("Set the cut contour and its gradient stroke", |doc, _| {
            let node = doc.node_mut(cut).unwrap();
            *node.path_data_mut().unwrap() = PathData::from_bezpath(&BezPath::from_svg("M0 0H50V1H0Z").unwrap());
            node.appearance.items = vec![AppearanceItem::Stroke(StrokeLayer { cap: LineCap::Butt, ..StrokeLayer::new(paint.clone(), 3.0) })];
            Ok(())
        })
        .unwrap();
        let before = s.doc().unwrap().doc.clone();
        let result = s.execute(CMD, &json!({"cutId": cut.0, "bridges": {"count": 1, "width": 10.0, "placement": "extremes"}}));
        if accepted {
            result.unwrap();
            let [span] = s.doc().unwrap().doc.node(cut).unwrap().path_data().unwrap().subpaths.as_slice() else { panic!("expected one span") };
            assert!(!span.closed);
        } else {
            let err = result.expect_err("SVG paints the retained bottom stroke at the gap center");
            assert!(err.to_string().contains("covers the center"), "{err}");
            assert_eq!(s.doc().unwrap().doc, before);
        }
    }
}

#[test]
fn cut_bridges_allow_for_svg_coordinate_rounding_at_the_gap_center() {
    use craft_geom::kurbo::{BezPath, Point};
    use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientPaint, GradientSpread, GradientStop};
    use vectorcraft_doc::LineCap;

    let gradient = |kind, stops: &[(f32, f32)], start, end, aspect| {
        let stops = stops.iter().map(|&(offset, opacity)| GradientStop { opacity, ..GradientStop::new(offset, Color::BLACK) }).collect();
        let mut gradient = GradientPaint::new(Gradient::new(kind, stops));
        gradient.geom = Some(GradientGeom { start, end, aspect, focal: None });
        gradient
    };
    // The linear gradient clears 0.0003 pt after it starts. Starting at 24.9996, it is clear at the
    // top bridge's center (25, 0), but SVG writes the start as 25, which paints that center.
    let linear = |start| {
        gradient(
            GradientKind::Linear,
            &[(0.0, 1.0), (0.0003, 0.0), (0.5, 0.0), (1.0, 0.0)],
            Point::new(start, 0.0),
            Point::new(start + 1.0, 0.0),
            1.0,
        )
    };
    // SVG rounds both y coordinates to -100. The horizontal vector then paints the center.
    let tilted =
        gradient(GradientKind::Linear, &[(0.0, 0.0), (0.0, 1.0), (1.0, 1.0)], Point::new(24.996, -99.9996), Point::new(34.996, -100.0004), 1.0);
    // This short vector lies 200 pt above the cut and steps from opaque to clear at x = 20.5. The
    // rounding can move the center by 0.4 pt, which leaves it clear.
    let distant =
        gradient(GradientKind::Linear, &[(0.0, 1.0), (0.5, 1.0), (0.5, 0.0), (1.0, 0.0)], Point::new(20.0, -200.0), Point::new(21.0, -200.0), 1.0);
    let padded = gradient(GradientKind::Linear, &[(0.0, 0.0), (1.0, 0.0), (1.0, 1.0)], Point::new(0.0, 0.0), Point::new(40.0, 0.0), 1.0);
    // At an aspect of 0.10049 the center is clear at 0.9951 along the radius, but SVG writes the
    // aspect as 0.1, which moves the center to the opaque edge. The shorter ellipse with aspect
    // 2 leaves the center clear at 0.985 and paints the corners.
    let radial = |length, aspect| {
        gradient(
            GradientKind::Radial,
            &[(0.0, 0.0), (0.996, 0.0), (0.999, 1.0), (1.0, 1.0)],
            Point::new(25.0, -100.0),
            Point::new(25.0 + length, -100.0),
            aspect,
        )
    };
    // SVG keeps the radial vector horizontal, leaving the gap center in the transparent band.
    let tall_radial =
        gradient(GradientKind::Radial, &[(0.48, 1.0), (0.49, 0.0), (0.51, 0.0), (0.52, 1.0)], Point::new(24.0, 0.0), Point::new(26.0, 0.0), 105.0);
    let repeat = |stops: &[(f32, f32)]| {
        let mut paint = gradient(GradientKind::Linear, stops, Point::new(25.0, 0.0), Point::new(45.0, 0.0), 1.0);
        paint.gradient.spread = GradientSpread::Repeat;
        paint
    };
    // The seam lies at the gap center. The probe at x = 35, a quarter of the way along the
    // retained top segment from x = 30 to x = 50, samples the opaque stop at offset 0.5.
    let clear_seam = repeat(&[(0.0, 0.0), (0.2, 0.0), (0.5, 1.0), (0.8, 0.0), (1.0, 0.0)]);
    // The vector ends at x = 20, so the center lies at 0.8 of the mirrored run, which is clear.
    // The left side lies at 0.2, which is opaque.
    let mut mirrored =
        gradient(GradientKind::Linear, &[(0.0, 1.0), (0.4, 1.0), (0.6, 0.0), (1.0, 0.0)], Point::new(-5.0, 0.0), Point::new(20.0, 0.0), 1.0);
    mirrored.gradient.spread = GradientSpread::Reflect;
    let painted_before_seam = repeat(&[(0.0, 0.0), (0.2, 0.0), (0.5, 1.0), (0.8, 1.0), (1.0, 1.0)]);
    for (gradient, accepted) in [
        (linear(24.9996), false),
        (linear(20.0), true),
        (tilted, false),
        (distant, true),
        (padded, true),
        (radial(1000.0, 0.10049), false),
        (radial(50.75, 2.0), true),
        (tall_radial, true),
        (mirrored, true),
        (clear_seam, true),
        (painted_before_seam, false),
    ] {
        let (mut s, cut) = setup();
        let cut = NodeId(cut);
        let paint = Paint::Gradient(Box::new(gradient));
        s.edit("Set the cut contour and its gradient stroke", |doc, _| {
            let node = doc.node_mut(cut).unwrap();
            *node.path_data_mut().unwrap() = PathData::from_bezpath(&BezPath::from_svg("M0 0H50V1H0Z").unwrap());
            node.appearance.items = vec![AppearanceItem::Stroke(StrokeLayer { cap: LineCap::Butt, ..StrokeLayer::new(paint.clone(), 3.0) })];
            Ok(())
        })
        .unwrap();
        let before = s.doc().unwrap().doc.clone();
        let result = s.execute(CMD, &json!({"cutId": cut.0, "bridges": {"count": 1, "width": 10.0, "placement": "extremes"}}));
        if accepted {
            result.unwrap();
            let node = s.doc().unwrap().doc.node(cut).unwrap();
            let [span] = node.path_data().unwrap().subpaths.as_slice() else { panic!("expected one span") };
            assert!(!span.closed);
            assert_eq!(node.appearance.painted_strokes().count(), 1);
        } else {
            let err = result.expect_err("SVG paints the retained bottom stroke at the gap center");
            assert!(err.to_string().contains("covers the center"), "{err}");
            assert_eq!(s.doc().unwrap().doc, before);
        }
    }
}

#[test]
fn cut_bridges_use_the_requested_cut_color_when_its_row_exports_clear() {
    let opaque = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
    let faint = StrokeLayer { opacity: 0.0004, ..opaque.clone() };
    let thin = StrokeLayer { width: 0.0004, ..opaque.clone() };
    // The topmost stroke is faint or thin, alone or above one that SVG shows.
    for strokes in [vec![faint.clone()], vec![opaque.clone(), faint], vec![thin.clone()], vec![opaque, thin]] {
        let (mut s, cut) = setup();
        s.edit("Set a topmost stroke that SVG writes as clear", |doc, _| {
            doc.add_layer(Some("Die Cut"));
            doc.node_mut(NodeId(cut)).unwrap().appearance.items = strokes.iter().cloned().map(AppearanceItem::Stroke).collect();
            Ok(())
        })
        .unwrap();
        let params =
            json!({"cutId": cut, "cutLayer": "Die Cut", "cutStroke": {"color": "#ff00ff"}, "columns": 2, "bridges": {"count": 4, "width": 2.25}});
        let result = s.execute(CMD, &params).unwrap();
        let cuts = result["cutIds"].as_array().unwrap();
        assert_eq!(cuts.len(), 2);
        for id in cuts {
            let node = s.doc().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap();
            let painted: Vec<_> = node.appearance.painted_strokes().cloned().collect();
            let [kept @ .., added] = painted.as_slice() else { panic!("expected an added stroke") };
            assert_eq!(kept, strokes);
            assert_eq!((added.opacity, added.paint.color().unwrap().to_hex().as_str()), (1.0, "#ff00ff"));
        }
    }
}

#[test]
fn cut_bridges_recolor_a_thin_perceptual_gradient_in_place() {
    use vectorcraft_color::{Gradient, GradientMethod, GradientPaint};

    let (mut s, cut) = setup();
    let mut gradient = GradientPaint::new(Gradient { method: GradientMethod::Perceptual, ..Gradient::default() });
    gradient.pin(Rect::new(0.0, 0.0, 50.0, 30.0));
    s.edit("Set a thin gradient stroke", |doc, _| {
        doc.add_layer(Some("Die Cut"));
        let stroke = StrokeLayer::new(Paint::Gradient(Box::new(gradient)), 0.001);
        doc.node_mut(NodeId(cut)).unwrap().appearance.items = vec![AppearanceItem::Stroke(stroke)];
        Ok(())
    })
    .unwrap();
    let params = json!({"cutId": cut, "cutLayer": "Die Cut", "cutStroke": {"color": "#ff00ff"}, "bridges": {"count": 4, "width": 2.25}});
    let result = s.execute(CMD, &params).unwrap();
    let id = NodeId(result["cutIds"][0].as_u64().unwrap());
    let node = s.doc().unwrap().doc.node(id).unwrap();
    let [AppearanceItem::Stroke(stroke)] = node.appearance.items.as_slice() else { panic!("expected one recolored stroke") };
    assert_eq!(stroke.width, 0.001);
    assert_eq!(stroke.paint.color().unwrap().to_hex(), "#ff00ff");
}

#[test]
fn cut_bridges_refuse_a_cut_that_its_final_container_hides() {
    // A container on the cut's source side does not count once extraction moves the cut out of it.
    for (owner, opacity, cut_layer, accepted) in [
        ("layer", 0.0, true, false),
        ("layer", 0.0004, true, false),
        ("layer", 0.5, true, true),
        ("cut", 0.0004, true, false),
        ("cut", 0.5, false, true),
        ("group", 0.0, false, false),
        ("group", 0.0, true, true),
    ] {
        let (mut s, cut) = setup();
        s.edit("Set the opacity of the cut or a container", |doc, sel| {
            let layer = doc.add_layer(Some("Die Cut"));
            let target = match owner {
                "layer" => layer,
                "group" => {
                    let group = group_nodes(doc, &[NodeId(cut)])?;
                    sel.set([group]);
                    group
                }
                _ => NodeId(cut),
            };
            doc.node_mut(target).unwrap().opacity = opacity;
            Ok(())
        })
        .unwrap();
        let before = s.doc().unwrap().doc.clone();
        let mut params = json!({"cutId": cut, "columns": 2, "bridges": {"count": 4, "width": 2.25}});
        if cut_layer {
            params["cutLayer"] = json!("Die Cut");
        }
        let result = s.execute(CMD, &params);
        if accepted {
            assert_eq!(result.unwrap()["ids"].as_array().unwrap().len(), 2, "{owner} at {opacity}");
        } else {
            let err = result.expect_err("the exported cut would be invisible");
            assert!(err.to_string().contains("not fully transparent"), "{owner} at {opacity}: {err}");
            assert_eq!(s.doc().unwrap().doc, before);
        }
    }
}

#[test]
fn cut_bridges_fall_back_when_a_pattern_misses_its_cut() {
    use vectorcraft_doc::{FillLayer, PatternDef};

    for owner in ["destination", "local", "fallback"] {
        let (mut s, cut) = setup();
        let cut = NodeId(cut);
        s.edit("Place pattern marks away from the contour", |doc, _| {
            let mut mark = doc.node(cut).unwrap().clone();
            mark.appearance.items = vec![AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK)))];
            let mut tile = PatternDef::new("Sparse", vec![Arc::new(doc.reid(&mark))]);
            tile.tile = Rect::new(0.0, 0.0, 200.0, 100.0);
            doc.patterns.push(tile);
            let layer = doc.add_layer(Some("Die Cut"));
            let paint = Paint::Pattern { pattern: "Sparse".into(), xf: Affine::translate((0.0, 50.0)) };
            doc.node_mut(cut).unwrap().appearance.items.clear();
            let target = if owner == "destination" { layer } else { cut };
            doc.node_mut(target).unwrap().appearance.items = vec![if owner == "fallback" {
                AppearanceItem::Fill(FillLayer::new(paint))
            } else {
                AppearanceItem::Stroke(StrokeLayer::new(paint, 2.0))
            }];
            Ok(())
        })
        .unwrap();
        let before = s.doc().unwrap().doc.clone();
        let params = json!({"cutId": cut, "cutLayer": "Die Cut", "columns": 2, "bridges": {"count": 4, "width": 2.25}});
        let result = s.execute(CMD, &params);
        if owner == "fallback" {
            let err = result.expect_err("the replacement stroke uses the same sparse pattern");
            assert!(err.to_string().contains("cannot verify paint"), "{owner}: {err}");
            assert_eq!(s.doc().unwrap().doc, before);
        } else {
            assert_solid_bridge_fallback(&s, cut.0, result.unwrap());
            s.execute("edit.undo", &json!({})).unwrap();
        }
        let mut params = params;
        params["cutStroke"] = json!({"color": "#ff00ff"});
        assert_eq!(s.execute(CMD, &params).unwrap()["cutIds"].as_array().unwrap().len(), 2);
    }
}

#[test]
fn cut_bridges_fall_back_when_rasterized_stroke_alpha_can_round_to_zero() {
    use vectorcraft_color::{Gradient, GradientKind, GradientMethod, GradientPaint, GradientStop};
    use vectorcraft_doc::FillLayer;

    for (owner, kind, method, [min_alpha, max_alpha], expect_visible) in [
        ("destination", GradientKind::Linear, GradientMethod::Perceptual, [0.0, 0.001], false),
        ("local", GradientKind::Linear, GradientMethod::Perceptual, [0.0005, 0.001], false),
        ("fallback", GradientKind::Linear, GradientMethod::Perceptual, [0.0005, 0.001], false),
        ("destination", GradientKind::Conic, GradientMethod::Classic, [0.0005, 0.001], false),
        ("destination", GradientKind::Diamond, GradientMethod::Classic, [0.0005, 0.001], false),
        ("local", GradientKind::Freeform, GradientMethod::Classic, [0.0005, 0.001], false),
        ("destination", GradientKind::Linear, GradientMethod::Perceptual, [0.2, 0.5], true),
    ] {
        let (mut s, cut) = setup();
        let cut = NodeId(cut);
        s.edit("Set the cut gradient and its stop opacities", |doc, _| {
            let mut gradient = GradientPaint::new(Gradient {
                kind,
                method,
                stops: [(0.0, min_alpha), (1.0, max_alpha)]
                    .map(|(offset, opacity)| GradientStop { opacity, ..GradientStop::new(offset, Color::BLACK) })
                    .to_vec(),
                ..Gradient::default()
            });
            gradient.pin(Rect::new(0.0, 0.0, 50.0, 30.0));
            let paint = Paint::Gradient(Box::new(gradient));
            let layer = doc.add_layer(Some("Die Cut"));
            doc.node_mut(cut).unwrap().appearance.items.clear();
            let target = if owner == "destination" { layer } else { cut };
            doc.node_mut(target).unwrap().appearance.items = vec![if owner == "fallback" {
                AppearanceItem::Fill(FillLayer::new(paint))
            } else {
                AppearanceItem::Stroke(StrokeLayer::new(paint, 2.0))
            }];
            Ok(())
        })
        .unwrap();
        let before = s.doc().unwrap().doc.clone();
        let params = json!({"cutId": cut, "cutLayer": "Die Cut", "columns": 2, "bridges": {"count": 4, "width": 2.25}});
        let result = s.execute(CMD, &params);
        let doc = &s.doc().unwrap().doc;
        if expect_visible {
            let result = result.unwrap();
            let ids = result["cutIds"].as_array().unwrap();
            assert_eq!(ids.len(), 2);
            for id in ids {
                assert!(doc.node(NodeId(id.as_u64().unwrap())).unwrap().appearance.items.is_empty());
            }
        } else if owner == "fallback" {
            let err = result.expect_err("the replacement stroke uses the same near-transparent gradient");
            assert!(err.to_string().contains("cannot verify paint"), "{owner} {kind:?}: {err}");
            assert_eq!(*doc, before);
        } else {
            assert_solid_bridge_fallback(&s, cut.0, result.unwrap());
        }
    }
}

fn assert_solid_bridge_fallback(s: &Session, cut: u64, result: serde_json::Value) {
    let [original, copy] = result["cutIds"].as_array().unwrap().as_slice() else { panic!("expected two cuts") };
    assert_eq!(original.as_u64(), Some(cut));
    assert_ne!(original, copy);
    for id in [original, copy] {
        let node = s.doc().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap();
        assert!(node.appearance.painted_strokes().any(|stroke| stroke.paint == Paint::solid(Color::BLACK)));
    }
}

thread_local! {
    pub(super) static STROKE_ROW_LOOKUPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[test]
fn cut_color_resolves_the_stroke_row_once_for_rotated_and_translated_cells() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};

    let (mut s, cut) = setup();
    let gradient = Gradient::new(
        GradientKind::Freeform,
        [(0.0, 0.0), (0.05, 1.0), (0.1, 0.0), (1.0, 0.0)]
            .map(|(offset, opacity)| GradientStop { opacity, ..GradientStop::new(offset, Color::BLACK) })
            .to_vec(),
    );
    let clear = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
    s.edit("Stack an automatic freeform stroke whose generated points are transparent", |doc, _| {
        let node = doc.node_mut(NodeId(cut)).unwrap();
        node.appearance.items = vec![
            AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 1.0)),
            AppearanceItem::Stroke(StrokeLayer::new(clear.clone(), 2.0)),
        ];
        Ok(())
    })
    .unwrap();
    STROKE_ROW_LOOKUPS.set(0);
    let result =
        s.execute(CMD, &json!({"cutId": cut, "cutLayer": "Die Cut", "cutStroke": {"color": "#ff00ff"}, "columns": 5, "rotate": "columns"})).unwrap();
    assert_eq!(result["cutIds"].as_array().unwrap().len(), 5);
    assert_eq!(STROKE_ROW_LOOKUPS.get(), 1);
    for id in result["cutIds"].as_array().unwrap() {
        let cut = s.doc().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap();
        let strokes: Vec<_> = cut.appearance.painted_strokes().collect();
        let [solid, freeform] = strokes.as_slice() else { panic!("expected two strokes") };
        assert_eq!(solid.paint.color().unwrap().to_hex(), "#ff00ff");
        assert!(matches!(&freeform.paint, Paint::Gradient(_)));
    }
}

#[test]
fn cut_bridges_use_fallback_for_an_empty_destination_pattern() {
    use vectorcraft_doc::{Dash, FillLayer, PatternDef};

    let cases = [
        ("empty", false),
        ("visible", false),
        ("visible", true),
        ("hidden", false),
        ("transparent", false),
        ("unpainted", false),
        ("nested empty", false),
        ("missing", false),
        ("missing", true),
    ];
    for (tile_kind, dashed) in cases {
        let (mut s, cut) = setup();
        let fallback = Paint::solid(Color::gray(0.6));
        let layer = s
            .edit("Set a patterned destination stroke", |doc, _| {
                let node = doc.node_mut(NodeId(cut)).unwrap();
                node.appearance = vectorcraft_doc::Appearance::basic(fallback.clone(), Paint::None, 0.0).into();
                let mut tile = node.clone();
                if tile_kind == "unpainted" {
                    tile.appearance.items.clear();
                }
                if tile_kind == "nested empty" {
                    doc.patterns.push(PatternDef::new("Inner", vec![]));
                    tile.appearance.items =
                        vec![AppearanceItem::Fill(FillLayer::new(Paint::Pattern { pattern: "Inner".into(), xf: Affine::IDENTITY }))];
                }
                tile.visible = tile_kind != "hidden";
                tile.opacity = if tile_kind == "transparent" { 0.0 } else { 1.0 };
                let art = match tile_kind {
                    "empty" | "missing" => vec![],
                    "hidden" | "transparent" | "unpainted" => {
                        let group = Node::group(NodeId(0), vec![Arc::new(tile)]);
                        vec![Arc::new(doc.reid(&group))]
                    }
                    _ => vec![Arc::new(doc.reid(&tile))],
                };
                if tile_kind != "missing" {
                    doc.patterns.push(PatternDef::new("Tile", art));
                }
                let pattern = Paint::Pattern { pattern: "Tile".into(), xf: Affine::IDENTITY };
                let layer = doc.add_layer(Some("Die Cut"));
                let mut stroke = StrokeLayer::new(pattern, 2.0);
                if dashed {
                    stroke.dash = Some(Dash { pattern: vec![3.0, 2.0], ..Dash::default() });
                }
                doc.node_mut(layer).unwrap().appearance.items = vec![AppearanceItem::Stroke(stroke)];
                Ok(layer)
            })
            .unwrap();
        let before = s.doc().unwrap().doc.clone();
        let result = s.execute(CMD, &json!({"cutId": cut, "cutLayer": "Die Cut", "columns": 2, "bridges": {"count": 4, "width": 2.25}}));
        let doc = &s.doc().unwrap().doc;
        if dashed {
            assert!(result.unwrap_err().to_string().contains("undashed strokes"));
            assert_eq!(*doc, before);
            continue;
        }
        let result = result.unwrap();
        let [original, copy] = result["cutIds"].as_array().unwrap().as_slice() else { panic!("expected two cuts") };
        assert_eq!(original.as_u64(), Some(cut));
        assert_ne!(original, copy);
        let exported = vectorcraft_svg::import(&vectorcraft_svg::export(doc, &Default::default())).unwrap();
        for id in [original, copy] {
            let id = NodeId(id.as_u64().unwrap());
            assert_eq!(doc.parent_of(id), Some(layer));
            let node = doc.node(id).unwrap();
            assert!(node.path_data().unwrap().subpaths.iter().all(|span| !span.closed));
            let b = node.geometric_bounds().unwrap();
            let kept_edge = Rect::new(b.x0 + 10.0, b.y0, b.x0 + 16.0, b.y0 + 1.0);
            let image = vectorcraft_render::Renderer::new().render_region(&exported, kept_edge, 4.0, false);
            assert!(image.pixels.as_chunks::<4>().0.iter().any(|px| px[3] > 0), "{tile_kind}: exported cut {id:?} has no visible stroke");
            assert_eq!(node.appearance.stroke_paint(), fallback, "{tile_kind}");
        }
    }
}

#[test]
fn cut_bridges_skip_empty_patterns_when_choosing_paint() {
    use vectorcraft_doc::{Dash, FillLayer, PatternDef};

    let gray = Paint::solid(Color::gray(0.6));
    for (lower, expected) in [(gray.clone(), gray), (Paint::None, Paint::solid(Color::BLACK))] {
        let (mut s, cut) = setup();
        s.edit("Use an unpainted tile in local and inherited appearance rows", |doc, _| {
            doc.patterns.push(PatternDef::new("Tile", vec![]));
            let pattern = Paint::Pattern { pattern: "Tile".into(), xf: Affine::IDENTITY };
            let mut stroke = StrokeLayer::new(pattern.clone(), 2.0);
            stroke.dash = Some(Dash { pattern: vec![3.0, 2.0], ..Dash::default() });
            let parent = doc.parent_of(NodeId(cut)).unwrap();
            doc.node_mut(parent).unwrap().appearance.items.push(AppearanceItem::Fill(FillLayer::new(pattern.clone())));
            doc.node_mut(NodeId(cut)).unwrap().appearance.items = vec![
                AppearanceItem::Fill(FillLayer::new(lower.clone())),
                AppearanceItem::Fill(FillLayer::new(pattern)),
                AppearanceItem::Fill(FillLayer::new(Paint::Pattern { pattern: "Missing".into(), xf: Affine::IDENTITY })),
                AppearanceItem::Stroke(stroke),
            ];
            Ok(())
        })
        .unwrap();
        let params = json!({"bridges": {"count": 4, "width": 2.25}});
        s.execute(CMD, &params).unwrap();
        let node = s.doc().unwrap().doc.node(NodeId(cut)).unwrap();
        assert_eq!(node.appearance.stroke_paint(), expected);
        s.execute("edit.undo", &json!({})).unwrap();
        s.edit("Give the patterned stroke a brush with its own artwork", |doc, _| {
            let stroke = doc.node_mut(NodeId(cut)).unwrap().appearance.stroke_mut().unwrap();
            stroke.brush = Some("Leaves".into());
            stroke.dash = None;
            Ok(())
        })
        .unwrap();
        assert!(s.execute(CMD, &params).unwrap_err().to_string().contains("without brushes or arrowheads"));
    }
}

#[test]
fn cut_bridges_skip_pattern_tiles_that_round_to_zero_opacity() {
    use std::sync::Arc;

    use craft_geom::kurbo::Affine;
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    use vectorcraft_doc::{AppearanceItem, FillLayer, NodeId, PatternDef};

    use super::CMD;

    let lower = Paint::solid(Color::gray(0.6));
    let black = Paint::solid(Color::BLACK);
    let stops = [0.0, 1.0].map(|offset| GradientStop { opacity: 0.0004, ..GradientStop::new(offset, Color::BLACK) });
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops.to_vec()))));
    for (object_opacity, fill_opacity, paint) in [(0.0004, 1.0, black.clone()), (1.0, 0.0004, black), (1.0, 1.0, gradient)] {
        let (mut s, cut) = setup();
        let cut = NodeId(cut);
        s.edit("Put a faint pattern above a solid fill", |doc, _| {
            let node = doc.node_mut(cut).unwrap();
            let mut tile = node.clone();
            tile.opacity = object_opacity;
            let mut fill = FillLayer::new(paint);
            fill.opacity = fill_opacity;
            tile.appearance.items = vec![AppearanceItem::Fill(fill)];
            let pattern = Paint::Pattern { pattern: "Tile".into(), xf: Affine::IDENTITY };
            node.appearance.items = vec![AppearanceItem::Fill(FillLayer::new(lower.clone())), AppearanceItem::Fill(FillLayer::new(pattern))];
            let tile = doc.reid(&tile);
            doc.patterns.push(PatternDef::new("Tile", vec![Arc::new(tile)]));
            Ok(())
        })
        .unwrap();
        s.execute(CMD, &json!({"bridges": {"count": 4, "width": 2.25}})).unwrap();
        assert_eq!(s.doc().unwrap().doc.node(cut).unwrap().appearance.stroke_paint(), lower);
    }
}

/// A pattern nested too deep for its tiles draws one color of its art, or nothing where its art
/// paints nothing (as a clear stroke that names a brush the document lacks), where SVG export writes
/// the color's opacity as 0, and where no transform undoes its placement.
#[test]
fn cut_bridges_skip_an_unpainted_pattern_nested_too_deep() {
    use vectorcraft_color::{GradientKind, GradientPaint, GradientStop};

    let lower = Paint::solid(Color::gray(0.6));
    let fill = |paint: Paint| vec![AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(paint))];
    let black = fill(Paint::solid(Color::BLACK));
    let clear = [0.0, 1.0].map(|offset| GradientStop { opacity: 0.0, ..GradientStop::new(offset, Color::BLACK) });
    let clear = Paint::Gradient(Box::new(GradientPaint::new(vectorcraft_color::Gradient::new(GradientKind::Linear, clear.to_vec()))));
    let mut unbrushed = vectorcraft_doc::StrokeLayer::new(clear, 1.0);
    unbrushed.brush = Some("Missing".into());
    for (deepest, opacity, first) in [
        (fill(Paint::None), 1.0, Affine::IDENTITY),
        (vec![AppearanceItem::Stroke(unbrushed)], 1.0, Affine::IDENTITY),
        (black.clone(), 0.0004, Affine::IDENTITY),
        (black, 1.0, Affine::scale(0.0)),
    ] {
        let (mut s, cut) = setup();
        let cut = NodeId(cut);
        s.edit("Fill with five patterns inside one another", |doc, _| {
            let pattern = |level: u32, xf: Affine| Paint::Pattern { pattern: level.to_string(), xf };
            for level in 1..=5 {
                let mut tile = doc.node(cut).unwrap().clone();
                tile.appearance.items = if level < 5 { fill(pattern(level + 1, Affine::IDENTITY)) } else { deepest.clone() };
                tile.opacity = if level < 5 { 1.0 } else { opacity };
                let tile = doc.reid(&tile);
                doc.patterns.push(vectorcraft_doc::PatternDef::new(&level.to_string(), vec![Arc::new(tile)]));
            }
            doc.node_mut(cut).unwrap().appearance.items = [fill(lower.clone()), fill(pattern(1, first))].concat();
            Ok(())
        })
        .unwrap();
        s.execute(CMD, &json!({"bridges": {"count": 4, "width": 2.25}})).unwrap();
        let taken = s.doc().unwrap().doc.node(cut).unwrap().appearance.stroke_paint();
        assert_eq!(taken, lower, "{deepest:?} at {opacity}, placed by {first:?}");
    }
}

#[test]
fn cut_bridges_skip_pattern_tiles_with_strokes_that_round_to_zero_width() {
    use std::sync::Arc;

    use vectorcraft_doc::{FillLayer, PatternDef};

    let lower = Paint::solid(Color::gray(0.6));
    let params = json!({"bridges": {"count": 4, "width": 2.25}});
    for width in [0.0004, 0.001] {
        let (mut s, cut) = setup();
        let cut = NodeId(cut);
        s.edit("Use a pattern whose tile has only a fine stroke", |doc, _| {
            let node = doc.node_mut(cut).unwrap();
            let mut tile = node.clone();
            tile.appearance.items = vec![AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), width))];
            let pattern = Paint::Pattern { pattern: "Tile".into(), xf: Affine::IDENTITY };
            node.appearance.items = vec![AppearanceItem::Fill(FillLayer::new(lower.clone())), AppearanceItem::Fill(FillLayer::new(pattern))];
            let tile = doc.reid(&tile);
            doc.patterns.push(PatternDef::new("Tile", vec![Arc::new(tile)]));
            Ok(())
        })
        .unwrap();
        let before = s.doc().unwrap().doc.clone();
        let result = s.execute(CMD, &params);
        let doc = &s.doc().unwrap().doc;
        if width < 0.001 {
            result.expect("a tile that SVG exports with zero stroke width cannot supply cut paint");
            assert_eq!(doc.node(cut).unwrap().appearance.stroke_paint(), lower);
        } else {
            assert!(result.unwrap_err().to_string().contains("cannot verify paint on every retained cut"));
            assert_eq!(*doc, before);
        }
    }
}

#[test]
fn cut_color_skips_an_empty_pattern_stroke() {
    use vectorcraft_doc::{Dash, PatternDef};

    for bridges in [false, true] {
        let (mut s, cut) = setup();
        let pattern = Paint::Pattern { pattern: "Tile".into(), xf: Affine::IDENTITY };
        s.edit("Put an empty patterned stroke above the solid stroke", |doc, _| {
            doc.patterns.push(PatternDef::new("Tile", vec![]));
            let mut stroke = StrokeLayer::new(pattern.clone(), 2.0);
            stroke.dash = Some(Dash { pattern: vec![3.0, 2.0], ..Dash::default() });
            doc.node_mut(NodeId(cut)).unwrap().appearance.items =
                vec![AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 1.0)), AppearanceItem::Stroke(stroke)];
            Ok(())
        })
        .unwrap();
        let mut params = json!({"cutId": cut, "cutLayer": "Die Cut", "cutStroke": {"color": "#ff00ff"}, "columns": 2, "rotate": "columns"});
        if bridges {
            params["bridges"] = json!({"count": 4, "width": 2.25});
        }
        let result = s.execute(CMD, &params).unwrap();
        let doc = &s.doc().unwrap().doc;
        let [first, second] = result["cutIds"].as_array().unwrap().as_slice() else { panic!("expected the original and one copy") };
        assert_ne!(first, second);
        for id in [first, second] {
            let node = doc.node(NodeId(id.as_u64().unwrap())).unwrap();
            let strokes: Vec<_> = node.appearance.painted_strokes().collect();
            let [solid, patterned] = strokes.as_slice() else { panic!("expected two stroke rows") };
            assert_eq!(solid.paint.color().unwrap().to_hex(), "#ff00ff");
            assert_eq!(patterned.paint, pattern);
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
fn invalid_cut_layer_settings_leave_the_document_and_selection_intact() {
    let (mut s, cut) = setup();
    s.edit("Add incompatible cut layers", |d, _| {
        let layer = d.add_layer(Some("Locked"));
        d.node_mut(layer).unwrap().locked = true;
        let masked = d.add_layer(Some("Masked"));
        let mask_art = d.alloc_id();
        let mask = vectorcraft_doc::OpacityMask::new(Node::group(mask_art, vec![]), true);
        d.node_mut(masked).unwrap().extras_mut().mask = Some(Box::new(mask));
        d.add_layer(Some("Duplicate"));
        d.add_layer(Some("Duplicate"));
        Ok(())
    })
    .unwrap();
    let before = s.doc().unwrap().doc.clone();
    let selection = s.doc().unwrap().selection.clone();
    let steps = undo_steps(&s);
    for (params, reason) in [
        (json!({"cutStroke": {"color": "#ff00ff"}}), "needs a cut layer"),
        (json!({"cutId": cut, "cutLayer": "   "}), "needs a layer name"),
        (json!({"cutLayer": "Die Cut"}), "choose a cut path"),
        (json!({"cutId": cut, "cutLayer": "Locked"}), "visible, unlocked and unclipped"),
        (json!({"cutId": cut, "cutLayer": "Masked"}), "no opacity mask"),
        (json!({"cutId": cut, "cutLayer": "Duplicate"}), "more than one layer"),
        (json!({"cutId": cut, "cutLayer": "Die Cut", "cutStroke": {"none": true}}), "needs a solid color or swatch"),
        (json!({"cutId": cut, "cutLayer": "Die Cut", "cutStroke": {"color": "#ff00ff", "tint": 50}}), "global or spot `swatch`"),
        (json!({"cutId": cut, "cutLayer": "Die Cut", "cutStroke": {"color": "#ff00ff", "tint": "50"}}), "`tint` must be a number"),
    ] {
        let err = s.execute(CMD, &params).unwrap_err().to_string();
        assert!(err.contains(reason), "{params}: {err}");
        assert_eq!(s.doc().unwrap().doc, before);
        assert_eq!(s.doc().unwrap().selection, selection);
        assert_eq!(undo_steps(&s), steps);
    }
}

#[test]
fn cut_layer_recolors_an_existing_stroke_in_place() {
    let (mut s, cut) = setup();
    let id = NodeId(cut);
    s.edit("Give the contour a stroke", |d, _| {
        let stroke = StrokeLayer::new(Paint::solid(vectorcraft_color::Color::BLACK), 3.0);
        d.node_mut(id).unwrap().appearance.items.push(AppearanceItem::Stroke(stroke));
        Ok(())
    })
    .unwrap();
    let position = bounds(&s, cut);
    let before = s.doc().unwrap().doc.node(id).unwrap().appearance.items.len();
    s.execute(CMD, &json!({"cutId": cut, "cutLayer": "Die Cut", "cutStroke": {"color": "#ff00ff"}})).unwrap();
    let appearance = &s.doc().unwrap().doc.node(id).unwrap().appearance;
    assert_eq!(appearance.items.len(), before);
    let stroke = appearance.stroke().unwrap();
    assert_eq!(stroke.width, 3.0);
    assert_eq!(stroke.paint.color().unwrap().to_hex(), "#ff00ff");
    assert_eq!(bounds(&s, cut), position);
}

#[test]
fn cut_layer_refuses_to_prune_an_export_asset_member() {
    for shared_asset in [false, true] {
        let (mut s, cut) = setup();
        let other = s.execute("shape.rectangle", &json!({"x": 60, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
        let (inner, root) = s
            .edit("Wrap cut", |d, sel| {
                let inner = group_nodes(d, &[NodeId(cut)])?;
                let root = group_nodes(d, &[inner])?;
                sel.set([root]);
                Ok((inner, root))
            })
            .unwrap();
        let ids = if shared_asset { vec![inner.0, other] } else { vec![root.0] };
        s.execute("assets.add", &json!({"ids": ids, "multiple": false, "name": "Cut artwork"})).unwrap();
        let state = s.doc().unwrap();
        let (before, selection, steps) = (state.doc.clone(), state.selection.clone(), undo_steps(&s));

        let err = s.execute(CMD, &json!({"cutId": cut, "cutLayer": "Die Cut", "columns": 2})).unwrap_err().to_string();
        assert!(err.contains("export asset"), "{err}");
        let state = s.doc().unwrap();
        assert_eq!(state.doc, before);
        assert_eq!(state.selection, selection);
        assert_eq!(undo_steps(&s), steps);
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
    use vectorcraft_doc::{Arrowhead, Dash, StrokeLayer, WidthProfile};

    let solid = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
    let mut dashed = solid.clone();
    dashed.dash = Some(Dash { pattern: vec![3.0, 2.0], ..Dash::default() });
    let zero = WidthProfile { points: vec![(0.0, 0.0, 0.0)] };
    for inherited in [false, true] {
        bridge_stroke_case(inherited, [solid.clone(), dashed.clone()], false);
        bridge_stroke_case(inherited, [solid.clone(), StrokeLayer { width: 0.0, ..dashed.clone() }], true);
        bridge_stroke_case(inherited, [solid.clone(), StrokeLayer { opacity: 0.0, ..dashed.clone() }], true);
        bridge_stroke_case(inherited, [solid.clone(), StrokeLayer { profile: Some(zero.clone()), ..dashed.clone() }], true);
        let arrow = StrokeLayer { profile: Some(zero.clone()), end_arrow: Some(Arrowhead::Triangle), ..solid.clone() };
        bridge_stroke_case(inherited, [solid.clone(), arrow], false);
    }
}

#[test]
fn cut_bridges_keep_zero_reach_gradient_rows_when_setting_cut_color() {
    use vectorcraft_color::{Gradient, GradientPaint};
    use vectorcraft_doc::{Effect, WidthProfile};

    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    for has_lower_stroke in [false, true] {
        let (mut s, cut) = setup();
        let cut = NodeId(cut);
        s.edit("Add an unplaced gradient on a zero-reach stroke", |doc, _| {
            let items = &mut doc.node_mut(cut).unwrap().appearance.items;
            items.clear();
            if has_lower_stroke {
                items.push(AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 0.5)));
            }
            let mut stroke = StrokeLayer::new(gradient.clone(), 1.0);
            stroke.profile = Some(WidthProfile { points: vec![(0.0, 0.0, 0.0)] });
            stroke.effects.push(Effect { id: "rasterize".into(), params: json!({"background": "white"}), visible: true });
            items.push(AppearanceItem::Stroke(stroke));
            Ok(())
        })
        .unwrap();
        let params = json!({"cutId": cut, "cutLayer": "Die Cut", "cutStroke": {"color": "#ff00ff"}, "bridges": {"count": 4, "width": 2.25}});
        let before = s.doc().unwrap().doc.clone();
        let steps = undo_steps(&s);
        assert!(s.execute(CMD, &params).unwrap_err().to_string().contains("without live effects"));
        assert_eq!(s.doc().unwrap().doc, before);
        assert_eq!(undo_steps(&s), steps);

        s.edit("Hide the gradient stroke's effect", |doc, _| {
            doc.node_mut(cut).unwrap().appearance.stroke_mut().unwrap().effects[0].visible = false;
            Ok(())
        })
        .unwrap();
        s.execute(CMD, &params).unwrap();
        let node = s.doc().unwrap().doc.node(cut).unwrap();
        assert!(node.path_data().unwrap().subpaths.iter().all(|span| !span.closed));
        let strokes: Vec<_> = node.appearance.painted_strokes().collect();
        assert_eq!(strokes.len(), 2);
        let (drawn, skipped) = if has_lower_stroke { (strokes[0], strokes[1]) } else { (strokes[1], strokes[0]) };
        assert_eq!(drawn.paint.color().unwrap().to_hex(), "#ff00ff");
        assert_eq!(skipped.paint, gradient);
        assert_eq!(skipped.reach(), 0.0);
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
fn cut_layer_refuses_to_prune_a_variable_target() {
    let (mut s, cut) = setup();
    let group = s
        .edit("Wrap cut", |d, sel| {
            let group = group_nodes(d, &[NodeId(cut)])?;
            sel.set([group]);
            Ok(group)
        })
        .unwrap();
    s.execute("variable.define", &json!({"name": "Show cut", "kind": "visibility"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Show cut", "ids": [group.0]})).unwrap();
    let state = s.doc().unwrap();
    let (before, selection, steps) = (state.doc.clone(), state.selection.clone(), undo_steps(&s));

    let err = s.execute(CMD, &json!({"cutId": cut, "cutLayer": "Die Cut"})).unwrap_err().to_string();
    assert!(err.contains("variable binding"), "{err}");
    let state = s.doc().unwrap();
    assert_eq!(state.doc, before);
    assert_eq!(state.selection, selection);
    assert_eq!(undo_steps(&s), steps);
}

#[test]
fn cut_layer_refuses_to_prune_a_saved_selection_member() {
    let (mut s, cut) = setup();
    let (inner, root) = s
        .edit("Wrap cut", |d, sel| {
            let inner = group_nodes(d, &[NodeId(cut)])?;
            let root = group_nodes(d, &[inner])?;
            sel.set([inner]);
            Ok((inner, root))
        })
        .unwrap();
    s.execute("select.save", &json!({"name": "Cut group"})).unwrap();
    s.select(|_, sel| sel.set([root])).unwrap();
    let state = s.doc().unwrap();
    let (before, selection, steps) = (state.doc.clone(), state.selection.clone(), undo_steps(&s));

    let err = s.execute(CMD, &json!({"cutId": cut, "cutLayer": "Die Cut", "columns": 2})).unwrap_err().to_string();
    assert!(err.contains("saved selection"), "{err}");
    let state = s.doc().unwrap();
    assert_eq!(state.doc, before);
    assert_eq!(state.selection, selection);
    assert_eq!(undo_steps(&s), steps);
    s.execute("select.recall", &json!({"name": "Cut group"})).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, [inner]);
}

#[test]
fn cut_layer_refuses_to_prune_an_object_slice() {
    let (mut s, cut) = setup();
    let root = s
        .edit("Wrap cut", |d, sel| {
            let inner = group_nodes(d, &[NodeId(cut)])?;
            let root = group_nodes(d, &[inner])?;
            sel.set([root]);
            Ok(root)
        })
        .unwrap();
    s.execute("object.slice.make", &json!({})).unwrap();
    let state = s.doc().unwrap();
    assert!(state.doc.slice_options(root).is_some());
    let (before, selection, steps) = (state.doc.clone(), state.selection.clone(), undo_steps(&s));

    let err = s.execute(CMD, &json!({"cutId": cut, "cutLayer": "Die Cut", "columns": 2})).unwrap_err().to_string();
    assert!(err.contains("object slice"), "{err}");
    let state = s.doc().unwrap();
    assert_eq!(state.doc, before);
    assert_eq!(state.selection, selection);
    assert_eq!(undo_steps(&s), steps);
}

#[test]
fn cut_layer_refuses_to_prune_a_group_with_metadata() {
    use vectorcraft_doc::{ObjectAttributes, ObjectTag};

    let cases = [
        (Some("Cut artwork".into()), ObjectAttributes::default()),
        (None, ObjectAttributes { note: "Cut after printing".into(), ..Default::default() }),
        (None, ObjectAttributes { tags: vec![ObjectTag { id: 1, name: "job".into(), value: "labels".into() }], ..Default::default() }),
        (None, ObjectAttributes { data: vec![("stock".into(), "paper".into())], ..Default::default() }),
    ];
    for (name, metadata) in cases {
        let (mut s, cut) = setup();
        s.edit("Wrap cut", |d, sel| {
            let inner = group_nodes(d, &[NodeId(cut)])?;
            let root = group_nodes(d, &[inner])?;
            // Pruning would remove the inner group before reaching the metadata on the root.
            let group = d.node_mut(root).unwrap();
            group.name = name;
            group.edit_attrs(|attrs| *attrs = metadata);
            sel.set([root]);
            Ok(())
        })
        .unwrap();
        let state = s.doc().unwrap();
        let (before, selection, steps) = (state.doc.clone(), state.selection.clone(), undo_steps(&s));

        let err = s.execute(CMD, &json!({"cutId": cut, "cutLayer": "Die Cut", "columns": 2})).unwrap_err().to_string();
        assert!(err.contains("discard metadata on group"), "{err}");
        let state = s.doc().unwrap();
        assert_eq!(state.doc, before);
        assert_eq!(state.selection, selection);
        assert_eq!(undo_steps(&s), steps);
    }
}

#[test]
fn cut_layer_prunes_only_groups_emptied_inside_selected_artwork() {
    for keep_art in [false, true] {
        let (mut s, cut) = setup();
        let sibling = s.execute("shape.rectangle", &json!({"x": 20, "y": 10, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
        let (inner, selected, parent) = s
            .edit("Wrap art", |d, sel| {
                let inner = group_nodes(d, &[NodeId(cut)])?;
                let mut children = vec![inner];
                if keep_art {
                    children.push(NodeId(sibling));
                }
                let selected = group_nodes(d, &children)?;
                let parent = group_nodes(d, &[selected])?;
                sel.set([selected]);
                Ok((inner, selected, parent))
            })
            .unwrap();
        s.execute("assets.add", &json!({"ids": [cut]})).unwrap();
        if keep_art {
            s.execute("assets.add", &json!({"ids": [selected.0]})).unwrap();
        }
        let before = s.doc().unwrap().doc.clone();
        let result = s.execute(CMD, &json!({"cutId": cut, "cutLayer": "Die Cut", "columns": 2})).unwrap();
        let state = s.doc().unwrap();
        assert_eq!(state.doc.assets, before.assets, "assets still point to the original cut and any surviving artwork");
        assert!(state.doc.node(inner).is_none(), "the emptied inner group is removed");
        let artwork = state.doc.node(parent).unwrap().children().unwrap();
        if keep_art {
            assert_eq!(artwork.len(), 2);
            assert!(artwork.iter().all(|group| group.children().unwrap().len() == 1));
            assert_eq!(state.doc.parent_of(NodeId(sibling)), Some(selected));
            assert_eq!(result["ids"][0], selected.0);
            assert_eq!(state.selection.objects.len(), 4);
        } else {
            assert!(artwork.is_empty(), "the unselected parent stays in the drawing");
            assert_eq!(result["ids"], result["cutIds"]);
            assert_eq!(state.selection.objects.len(), 2);
        }
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc, before);
    }
}

#[test]
fn cut_layer_copy_budget_skips_pruned_groups() {
    let (mut s, cut) = setup();
    let art = s.execute("shape.rectangle", &json!({"x": 5, "y": 5, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    let root = s
        .edit("Wrap cut", |d, sel| {
            let mut root = NodeId(cut);
            for _ in 0..25 {
                root = group_nodes(d, &[root])?;
            }
            sel.set([root, NodeId(art)]);
            Ok(root)
        })
        .unwrap();

    let result = s.execute(CMD, &json!({"cutId": cut, "cutLayer": "Die Cut", "rows": 100, "columns": 100})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert!(doc.node(root).is_none());
    assert_eq!(result["ids"][0], art, "the only surviving artwork needs no wrapper group");
    assert_eq!(result["count"], 10_000);
    assert_eq!(result["cutIds"].as_array().unwrap().len(), 10_000);
}

#[test]
fn cut_layer_copy_budget_counts_masks_and_rolls_back_extraction() {
    let (mut s, cut) = setup();
    let art: Vec<_> = (1..=23)
        .map(|i| {
            let id = s.execute("shape.rectangle", &json!({"x": i, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
            NodeId(id)
        })
        .collect();
    s.edit("Wrap cut and mask artwork", |d, sel| {
        let root = group_nodes(d, &[NodeId(cut)])?;
        let mask = vectorcraft_doc::OpacityMask::new(Node::group(d.alloc_id(), vec![]), true);
        d.node_mut(art[0]).unwrap().extras_mut().mask = Some(Box::new(mask));
        sel.set(art.iter().copied().chain([root]));
        Ok(())
    })
    .unwrap();
    let state = s.doc().unwrap();
    let (before, selection, steps) = (state.doc.clone(), state.selection.clone(), undo_steps(&s));

    // The 23 art objects, their wrapper, the mask and the cut make 26 objects per new cell.
    let error = s.execute(CMD, &json!({"cutId": cut, "cutLayer": "Die Cut", "rows": 100, "columns": 100})).unwrap_err();
    assert!(error.to_string().contains("the copies would hold more than"), "{error}");
    let state = s.doc().unwrap();
    assert_eq!(state.doc, before);
    assert_eq!(state.selection, selection);
    assert_eq!(undo_steps(&s), steps);
}

#[test]
fn alternating_tapered_contours_nest_with_the_requested_clearance() {
    use craft_geom::kurbo::{ParamCurve as _, ParamCurveNearest as _};
    use craft_geom::{PathData, Point, SubPath};

    let (mut s, cut) = setup();
    let contour =
        PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(80.0, 0.0), Point::new(60.0, 100.0), Point::new(20.0, 100.0)], true));
    s.edit("Tapered cut fixture", |doc, _| {
        let node = doc.node_mut(NodeId(cut)).unwrap();
        let vectorcraft_doc::NodeKind::Path { path, live, .. } = &mut node.kind else { panic!("a path") };
        *path = contour;
        *live = None;
        Ok(())
    })
    .unwrap();
    let r = s.execute(CMD, &json!({"rows": 2, "columns": 3, "gap": 36, "cutId": cut, "spacing": "contour", "rotate": "columns"})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let cuts: Vec<_> =
        r["ids"].as_array().unwrap().iter().map(|id| doc.node(NodeId(id.as_u64().unwrap())).unwrap().path_data().unwrap().to_bezpath()).collect();
    let distance = |i: usize, j: usize| {
        let mut near = f64::INFINITY;
        for a in cuts[i].segments() {
            for b in cuts[j].segments() {
                for point in [a.start(), a.end()] {
                    near = near.min(b.nearest(point, 1e-8).distance_sq);
                }
                for point in [b.start(), b.end()] {
                    near = near.min(a.nearest(point, 1e-8).distance_sq);
                }
            }
        }
        near.sqrt()
    };
    assert!((distance(0, 1) - 36.0).abs() < 1e-6, "the measured contour clearance is {}", distance(0, 1));
    assert!((distance(1, 2) - 36.0).abs() < 1e-6, "the other half-turn pair also keeps exactly 36 points");
    assert!((distance(0, 3) - 36.0).abs() < 1e-6, "the next row keeps the vertical clearance");
    assert!(distance(1, 3) >= 36.0 - 1e-6, "diagonal neighbors keep the clearance");
    let box_of = |index: usize| bounds(&s, r["ids"][index].as_u64().unwrap());
    assert!(box_of(1).0 - box_of(0).0 < 116.0, "the tapered contours nest closer than their boxes");
}

#[test]
fn contour_spacing_rejects_an_enveloped_path_before_copying_but_allows_groups() {
    let (mut s, cut) = setup();
    let art = s.execute("shape.rectangle", &json!({"x": 5, "y": 5, "width": 10, "height": 10})).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [cut, art]})).unwrap();
    let group = s.execute("object.group", &json!({})).unwrap()["id"].clone();
    let params = json!({"spacing": "contour", "cutId": cut, "columns": 2, "gap": 15});
    assert_eq!(s.execute(CMD, &params).unwrap()["count"], 2);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [group]})).unwrap();

    let envelope = s.execute("object.envelope.makeWithMesh", &json!({"rows": 1, "cols": 1})).unwrap()["id"].as_u64().unwrap();
    for (index, y) in [(1, 0), (3, 30)] {
        s.execute("object.envelope.setMeshPoint", &json!({"id": envelope, "index": index, "x": 100, "y": y})).unwrap();
    }
    let (left, _, right, _) = bounds(&s, envelope);
    assert!(right - left > 65.0, "the deformed contour is wider than the undeformed pitch");
    let before = s.doc().unwrap().doc.clone();
    let selection = s.doc().unwrap().selection.clone();
    let undo = undo_steps(&s);
    let err = s.execute(CMD, &params).unwrap_err();
    assert!(err.to_string().contains("expand the envelope before measuring contour spacing"));
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(s.doc().unwrap().selection, selection);
    assert_eq!(undo_steps(&s), undo);
}

#[test]
fn contour_spacing_requires_a_closed_path_and_nonnegative_gaps() {
    let (mut s, cut) = setup();
    let before = s.doc().unwrap().doc.clone();
    for (params, reason) in [
        (json!({"spacing": "unknown"}), "`spacing` must be `bounds` or `contour`"),
        (json!({"spacing": "contour", "gapX": -1.0}), "contour gaps must be 0 or more"),
    ] {
        assert!(s.execute(CMD, &params).unwrap_err().to_string().contains(reason));
        assert_eq!(s.doc().unwrap().doc, before);
    }

    s.edit("Open cut fixture", |doc, _| {
        let node = doc.node_mut(NodeId(cut)).unwrap();
        let vectorcraft_doc::NodeKind::Path { path, live, .. } = &mut node.kind else { panic!("a path") };
        path.subpaths[0].closed = false;
        *live = None;
        Ok(())
    })
    .unwrap();
    let before = s.doc().unwrap().doc.clone();
    let err = s.execute(CMD, &json!({"spacing": "contour", "columns": 2})).unwrap_err();
    assert!(err.to_string().contains("choose one closed cut contour to measure"));
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(s.execute(CMD, &json!({"spacing": "bounds", "columns": 2})).unwrap()["count"], 2);
}

#[test]
fn contour_spacing_accepts_long_flat_cubics() {
    use craft_geom::PathData;
    use craft_geom::kurbo::BezPath;

    for rise in [0.0, 0.0005] {
        let (mut s, cut) = setup();
        let mut outline = BezPath::new();
        outline.move_to((0.0, 0.0));
        outline.curve_to((0.0, rise), (0.0, rise), (1500.0, 0.0));
        outline.line_to((1500.0, 30.0));
        outline.curve_to((1500.0, 30.0 - rise), (1500.0, 30.0 - rise), (0.0, 30.0));
        outline.close_path();
        s.edit("Flat cubic cut fixture", |doc, _| {
            let node = doc.node_mut(NodeId(cut)).unwrap();
            let vectorcraft_doc::NodeKind::Path { path, live, .. } = &mut node.kind else { panic!("a path") };
            *path = PathData::from_bezpath(&outline);
            *live = None;
            Ok(())
        })
        .unwrap();
        let r = s.execute(CMD, &json!({"spacing": "contour", "columns": 2, "gap": 15})).unwrap();
        let ids = r["ids"].as_array().unwrap();
        assert_eq!(ids.len(), 2);
        let first = bounds(&s, ids[0].as_u64().unwrap());
        let second = bounds(&s, ids[1].as_u64().unwrap());
        assert!((15.0..15.01).contains(&(second.0 - first.2)));
    }
}

fn assert_ellipse_contour_clearance(width: f64, height: f64, anchors: usize) {
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    s.execute("shape.ellipse", &json!({"x": 0, "y": 0, "width": width, "height": height, "anchors": anchors})).unwrap();

    let r = s.execute(CMD, &json!({"spacing": "contour", "columns": 2, "gap": 15})).unwrap();
    let ids = r["ids"].as_array().unwrap();
    assert_eq!(ids.len(), 2);
    let first = bounds(&s, ids[0].as_u64().unwrap());
    let second = bounds(&s, ids[1].as_u64().unwrap());
    assert!((15.0..15.01).contains(&(second.0 - first.2)));
}

#[test]
fn contour_spacing_accepts_circles_with_the_requested_clearance() {
    for diameter in [600.0, 1400.0] {
        assert_ellipse_contour_clearance(diameter, diameter, 4);
    }
}

#[test]
fn contour_spacing_accepts_an_ellipse_near_the_edge_budget() {
    assert_ellipse_contour_clearance(1810.0, 1130.0, 4);
}

#[test]
fn contour_spacing_accepts_an_elongated_ellipse_with_the_requested_clearance() {
    assert_ellipse_contour_clearance(5000.0, 500.0, 4);
}

#[test]
fn contour_spacing_accepts_a_thin_two_anchor_ellipse_with_the_requested_clearance() {
    assert_ellipse_contour_clearance(10.0, 0.0012, 2);
}

#[test]
fn contour_spacing_rejects_a_large_ellipse_before_copying() {
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    let size = vectorcraft_doc::MAX_COORD / 4.0;
    s.execute("shape.ellipse", &json!({"x": 0, "y": 0, "width": size, "height": size, "anchors": 3})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let undo = undo_steps(&s);
    let err = s.execute(CMD, &json!({"spacing": "contour", "columns": 2})).unwrap_err();
    assert!(err.to_string().contains("the cut contour is too complex"));
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(undo_steps(&s), undo);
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
    assert_eq!(walks(40), walks(3), "the walks of the document do not grow with the number of copies");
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

/// An instance of a symbol that is aligned to the pixel grid snaps after a move as an aligned object
/// does, so its cells are whole points apart too and it keeps its place against the art beside it.
#[test]
fn an_instance_of_a_pixel_aligned_symbol_keeps_its_place_in_every_copy() {
    let (mut s, id) = setup();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let made = s.execute("symbol.new", &json!({"name": "Aligned", "alignToPixelGrid": true})).unwrap();
    let instance = made["id"].as_u64().unwrap();
    let beside = s.execute("shape.rectangle", &json!({"x": 1, "y": 1, "width": 48, "height": 28})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [instance, beside]})).unwrap();
    let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    let r = s.execute(CMD, &json!({"rows": 1, "columns": 3, "gapX": 0.6})).unwrap();
    let d = &s.doc().unwrap().doc;
    let inset = |id: &Value| {
        let parts = d.node(NodeId(id.as_u64().unwrap())).unwrap().children().unwrap().iter().map(|c| c.id).collect::<Vec<_>>();
        assert_eq!(parts.len(), 2);
        let (a, b) = (d.bounds_of(&parts[..1], false).unwrap(), d.bounds_of(&parts[1..], false).unwrap());
        b.x0 - a.x0
    };
    let ids = r["ids"].as_array().unwrap();
    assert_eq!((ids.len(), &ids[0]), (3, &json!(group)));
    let first = inset(&ids[0]);
    for id in &ids[1..] {
        assert!((inset(id) - first).abs() < 1e-9, "{} against {first}", inset(id));
    }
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
                assert!(c.appearance.has_drawn_fill() && c.appearance.has_drawn_stroke(), "a copy keeps its paint: {id}");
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
                assert!(c.appearance.has_drawn_fill() && c.appearance.has_drawn_stroke(), "a copy keeps its paint: {id}");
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
                assert!(c.appearance.has_drawn_fill() && c.appearance.has_drawn_stroke(), "a copy keeps its paint: {id}");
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

/// Every member of a clip group repeated with other art: each copy holds the clip group, and the hidden
/// objects in it count toward the copy limit.
#[test]
fn a_whole_clip_repeated_with_other_art_keeps_its_clip_and_counts_its_hidden_members() {
    let (mut s, art) = setup();
    let art = NodeId(art);
    let mut rect = |x: f64| {
        let r = s.execute("shape.rectangle", &json!({"x": x, "y": 5, "width": 20, "height": 20})).unwrap();
        NodeId(r["id"].as_u64().unwrap())
    };
    let (path, other) = (rect(10.0), rect(100.0));
    let clip = s.execute("object.clippingMask.make", &json!({"ids": [art.0, path.0]})).unwrap()["id"].as_u64().unwrap();
    s.edit("Select the members and the other art", |_, sel| {
        sel.set([art, path, other]);
        Ok(())
    })
    .unwrap();
    let r = s.execute(CMD, &json!({"rows": 1, "columns": 2})).unwrap();
    // The clipping path begins at 10 and the other art ends at 120: the art outside the path adds no width.
    assert_eq!(bounds(&s, r["ids"][1].as_u64().unwrap()).0, 120.0);
    let doc = &s.doc().unwrap().doc;
    for id in r["ids"].as_array().unwrap() {
        let copy = doc.node(NodeId(id.as_u64().unwrap())).unwrap();
        assert!(!copy.clips());
        let [first, second] = copy.children().unwrap().as_slice() else { panic!("the clip group and the other art") };
        assert_eq!((first.clipping_path_index(), second.clips()), (Some(1), false));
    }
    s.execute("edit.undo", &json!({})).unwrap();

    s.edit("Hidden objects in the clip group", |d, _| {
        let members = (0..30).map(|_| Arc::new(Node::group(d.alloc_id(), vec![]))).collect();
        let mut hidden = Node::group(d.alloc_id(), members);
        hidden.visible = false;
        d.insert(Some(NodeId(clip)), 0, hidden)?;
        Ok(())
    })
    .unwrap();
    let before = s.doc().unwrap().doc.clone();
    let error = s.execute(CMD, &json!({"rows": 100, "columns": 100})).unwrap_err();
    assert!(error.to_string().contains("the copies would hold more than"), "{error}");
    assert_eq!(s.doc().unwrap().doc, before);
}

#[test]
fn repeats_a_whole_clip_with_an_independent_bridged_cut() {
    for separate in [false, true] {
        let (mut s, cut) = setup();
        let art = repeat_rectangle(&mut s, 70.0, 40.0);
        let mask = repeat_rectangle(&mut s, 80.0, 20.0);
        let hidden = repeat_rectangle(&mut s, 75.0, 30.0);
        let clip = s.execute("object.clippingMask.make", &json!({"ids": [art, mask]})).unwrap()["id"].as_u64().unwrap();
        s.execute("object.setPixelAligned", &json!({"ids": [hidden], "on": true})).unwrap();
        s.edit("Hide aligned art inside the clip", |d, _| {
            d.move_node(NodeId(hidden), Some(NodeId(clip)), 0)?;
            d.node_mut(NodeId(hidden)).unwrap().visible = false;
            Ok(())
        })
        .unwrap();
        s.execute("select.set", &json!({"ids": [art, mask, cut]})).unwrap();
        let mut p = json!({"columns": 2, "gap": 0.5, "cutId": cut, "bridges": {"count": 4, "width": 2.25}});
        if separate {
            p["cutLayer"] = json!("Die Cut");
        }
        let r = s.execute(CMD, &p).unwrap();
        let d = &s.doc().unwrap().doc;
        let ids = r["ids"].as_array().unwrap();
        assert_eq!(ids.len(), 2);
        assert_eq!(r.get("cutIds").is_some(), separate);
        let mut cut_ids = Vec::new();
        for (i, id) in ids.iter().enumerate() {
            let artwork = d.node(NodeId(id.as_u64().unwrap())).unwrap();
            let cut = if separate {
                assert!(artwork.clipping_path().is_some());
                assert_eq!(artwork.children().unwrap().len(), 2);
                let cut = NodeId(r["cutIds"][i].as_u64().unwrap());
                let layer = d.parent_of(cut).and_then(|id| d.node(id)).unwrap();
                assert!(layer.is_layer());
                assert_eq!(layer.name.as_deref(), Some("Die Cut"));
                d.node(cut).unwrap()
            } else {
                assert!(!artwork.clips());
                let [cut, clip] = artwork.children().unwrap().as_slice() else { panic!("expected the cut and clip") };
                assert!(clip.clipping_path().is_some());
                cut.as_ref()
            };
            let spans = &cut.path_data().unwrap().subpaths;
            assert_eq!(spans.len(), 4);
            assert!(spans.iter().all(|span| !span.closed));
            cut_ids.push(cut.id.0);
        }
        assert_eq!(cut_ids[0], cut);
        let pitch = if separate { 50.5 } else { 51.0 };
        assert!((bounds(&s, cut_ids[1]).0 - bounds(&s, cut_ids[0]).0 - pitch).abs() < EPS);
    }
}

/// Only the separate cut is on the pixel grid, and the clip group beside it is not.
#[test]
fn a_separate_pixel_aligned_cut_keeps_its_place_against_a_whole_clip_in_every_copy() {
    let (mut s, cut) = setup();
    s.execute("object.setPixelAligned", &json!({"ids": [cut], "on": true})).unwrap();
    let art = repeat_rectangle(&mut s, 70.0, 40.0);
    let mask = repeat_rectangle(&mut s, 80.0, 20.0);
    s.execute("object.clippingMask.make", &json!({"ids": [art, mask]})).unwrap();
    s.execute("select.set", &json!({"ids": [art, mask, cut]})).unwrap();
    let r = s.execute(CMD, &json!({"columns": 3, "gapX": 0.25, "cutId": cut, "cutLayer": "Die Cut"})).unwrap();
    let places = |key: &str| r[key].as_array().unwrap().iter().map(|id| bounds(&s, id.as_u64().unwrap()).0).collect::<Vec<_>>();
    let (artwork, cuts) = (places("ids"), places("cutIds"));
    assert_eq!((artwork.len(), cuts.len()), (3, 3));
    for i in 0..3 {
        let moved = 51.0 * i as f64;
        assert!((cuts[i] - cuts[0] - moved).abs() < EPS, "cut {i}: {cuts:?}");
        assert!((artwork[i] - artwork[0] - moved).abs() < EPS, "artwork {i}: {artwork:?}");
    }
}

fn repeat_rectangle(s: &mut Session, x: f64, width: f64) -> u64 {
    s.execute("shape.rectangle", &json!({"x": x, "y": 5, "width": width, "height": 20})).unwrap()["id"].as_u64().unwrap()
}

#[test]
fn a_separate_cut_with_a_whole_clip_cannot_empty_an_export_asset_group() {
    let (mut s, cut) = setup();
    let cut_group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("assets.add", &json!({"ids": [cut_group], "multiple": false, "name": "Cut artwork"})).unwrap();
    let art = repeat_rectangle(&mut s, 70.0, 40.0);
    let mask = repeat_rectangle(&mut s, 80.0, 20.0);
    s.execute("object.clippingMask.make", &json!({"ids": [art, mask]})).unwrap();
    s.execute("select.set", &json!({"ids": [art, mask, cut_group]})).unwrap();
    let state = s.doc().unwrap();
    let (before, selection, steps) = (state.doc.clone(), state.selection.clone(), undo_steps(&s));

    let err = s.execute(CMD, &json!({"cutId": cut, "cutLayer": "Die Cut", "columns": 2})).unwrap_err().to_string();
    assert!(err.contains("export asset"), "{err}");
    let state = s.doc().unwrap();
    assert_eq!(state.doc, before);
    assert_eq!(state.selection, selection);
    assert_eq!(undo_steps(&s), steps);
}

#[test]
fn a_separate_cut_leaves_a_template_repeaters_only_source_in_place() {
    let (mut s, cut) = setup();
    let art = repeat_rectangle(&mut s, 75.0, 30.0);
    let mask = repeat_rectangle(&mut s, 80.0, 20.0);
    let clip = s.execute("object.clippingMask.make", &json!({"ids": [art, mask]})).unwrap()["id"].as_u64().unwrap();
    let area = repeat_rectangle(&mut s, 150.0, 20.0);
    let boundary = repeat_rectangle(&mut s, 5.0, 80.0);
    s.edit("Name the source and template area", |d, _| {
        for id in [clip, area] {
            d.node_mut(NodeId(id)).unwrap().name = Some("Tile".into());
        }
        Ok(())
    })
    .unwrap();
    let template = s.execute("object.group", &json!({"ids": [area]})).unwrap()["id"].as_u64().unwrap();
    let params = json!({
        "ids": [boundary, clip], "boundary": boundary, "geometry": "template", "templateId": template, "clipped": false
    });
    let repeater = s.execute("object.repeater.make", &params).unwrap()["id"].as_u64().unwrap();

    s.execute("select.set", &json!({"ids": [art, mask, cut]})).unwrap();
    let r = s.execute(CMD, &json!({"columns": 2, "cutId": cut, "cutLayer": "Die Cut"})).unwrap();
    let ids = r["ids"].as_array().unwrap();
    assert_eq!(ids.len(), 2);
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.parent_of(NodeId(clip)), Some(NodeId(repeater)));
    for id in ids {
        assert_eq!(d.parent_of(NodeId(id.as_u64().unwrap())), Some(NodeId(clip)));
    }
    let NodeKind::Repeat(spec) = &d.node(NodeId(repeater)).unwrap().kind else { panic!("expected a Template Repeater") };
    assert!(spec.has_template_source(&d.symbol_boxes()));
}

#[test]
fn a_promoted_clip_records_patterns_from_its_group_or_hidden_art() {
    for hidden in [false, true] {
        let (mut s, other) = setup();
        let art = repeat_rectangle(&mut s, 75.0, 30.0);
        let mask = repeat_rectangle(&mut s, 80.0, 20.0);
        let clip = s.execute("object.clippingMask.make", &json!({"ids": [art, mask]})).unwrap()["id"].as_u64().unwrap();
        let sibling = repeat_rectangle(&mut s, 85.0, 10.0);
        s.edit("Add a pattern to the clip artwork", |d, _| {
            d.move_node(NodeId(sibling), Some(NodeId(clip)), 0)?;
            d.node_mut(NodeId(sibling)).unwrap().visible = false;
            let tile = d.node(NodeId(other)).unwrap().clone();
            let tile = d.reid(&tile);
            d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(tile)]));
            let owner = NodeId(if hidden { sibling } else { clip });
            d.node_mut(owner).unwrap().appearance.set_fill(Paint::Pattern { pattern: "Tile".into(), xf: Affine::IDENTITY });
            Ok(())
        })
        .unwrap();
        s.execute("select.set", &json!({"ids": [art, mask, other]})).unwrap();
        s.prefs.transform_pattern_tiles = hidden;
        let start = s.journal.len();
        s.execute(CMD, &json!({"columns": 2})).unwrap();
        assert_eq!(s.journal_for_action(start), [(CMD.to_string(), json!({"columns": 2, "patterns": hidden}))]);
    }
}

#[test]
fn fill_uses_clipped_art_and_cut_to_choose_the_artboard_but_cut_for_pitch() {
    for separate in [false, true] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 30})).unwrap();
        for x in [100, 200] {
            s.execute("artboard.new", &json!({"x": x, "y": 0, "width": 100, "height": 30})).unwrap();
        }
        let cut = repeat_rectangle(&mut s, 10.0, 30.0);
        // The art centers on the first board, its clip on the third, and the clip plus cut on the second.
        let art = repeat_rectangle(&mut s, -50.0, 275.0);
        let mask = repeat_rectangle(&mut s, 205.0, 10.0);
        s.execute("object.clippingMask.make", &json!({"ids": [art, mask]})).unwrap();
        s.execute("select.set", &json!({"ids": [art, mask, cut]})).unwrap();
        let mut params = json!({"fill": true, "cutId": cut, "gap": 5});
        if separate {
            params["cutLayer"] = json!("Die Cut");
        }
        let r = s.execute(CMD, &params).unwrap();
        assert_eq!(r["rows"], 1);
        assert_eq!(r["columns"], 3);
        let repeated = &r[if separate { "cutIds" } else { "ids" }];
        let x = |i: usize| bounds(&s, repeated[i].as_u64().unwrap()).0;
        assert!((x(0) - 100.0).abs() < EPS);
        assert!((x(1) - x(0) - 35.0).abs() < EPS);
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
