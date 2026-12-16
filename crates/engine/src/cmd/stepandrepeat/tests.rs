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
