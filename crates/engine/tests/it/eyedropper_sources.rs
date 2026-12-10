//! Visible art is readable by the Eyedropper without making it editable (#1251).

use serde_json::json;
use vectorcraft_doc::{NodeId, NodeKind};
use vectorcraft_engine::{Session, UiRequest, ViewInfo};
use vectorcraft_tools::{Mods, PointerEvent, PointerKind};

fn fixture() -> (Session, NodeId, NodeId, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let layer = s.doc().unwrap().doc.layers[0].id;
    let source = NodeId(s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 60, "height": 60})).unwrap()["id"].as_u64().unwrap());
    s.execute("paint.setFill", &json!({"color": "#e23355"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 7})).unwrap();
    s.execute("layer.new", &json!({"name": "Target"})).unwrap();
    let target = NodeId(s.execute("shape.rectangle", &json!({"x": 140, "y": 100, "width": 120, "height": 80})).unwrap()["id"].as_u64().unwrap());
    s.execute("paint.setFill", &json!({"color": "#2255ee"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 1})).unwrap();
    (s, source, target, layer)
}

fn click(s: &mut Session, mods: Mods) {
    s.select_tool("eyedropper", ViewInfo::default()).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 40.0, 40.0).with_mods(mods), ViewInfo::default()).unwrap();
    }
}

fn assert_sample(s: &mut Session, source: NodeId, target: NodeId, mods: Mods) {
    let st = s.doc().unwrap();
    let before = st.doc.clone();
    let selection = st.selection.clone();
    let history = st.history.undo.len();
    click(s, mods);
    let st = s.doc().unwrap();
    let source_before = before.node(source).unwrap();
    let target_after = st.doc.node(target).unwrap();
    assert_eq!(json!(st.doc.node(source).unwrap()), json!(source_before), "sampling must not edit its source");
    assert_eq!(json!(st.selection), json!(selection));
    assert_eq!(target_after.geometric_bounds(), before.node(target).unwrap().geometric_bounds());
    if mods.alt {
        assert_eq!(target_after.appearance.items.len(), before.node(target).unwrap().appearance.items.len() + source_before.appearance.items.len());
    } else {
        assert_eq!(target_after.appearance.fill_paint(), source_before.appearance.fill_paint());
        assert_eq!(target_after.appearance.stroke().unwrap().width, if mods.shift { 1.0 } else { 7.0 });
    }
    assert_eq!(st.history.undo.len(), history + 1);
    let after = st.doc.clone();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(json!(s.doc().unwrap().doc), json!(before));
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(json!(s.doc().unwrap().doc), json!(after));
}

#[test]
fn eyedropper_clicks_respect_the_selected_text_fill() {
    let (mut s, source, other, _) = fixture();
    s.execute("paint.setStroke", &json!({"ids": [source], "color": "#d83461"})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let picked = doc.node(source).unwrap().appearance.clone();
    let seed = doc.node(other).unwrap().appearance.clone();
    assert_ne!(picked.stroke_paint(), seed.stroke_paint());
    assert_ne!(picked.stroke_width(), seed.stroke_width());
    let text = NodeId(s.execute("text.create", &json!({"x": 130, "y": 170, "text": "Type", "size": 30})).unwrap()["id"].as_u64().unwrap());
    s.execute("text.setRangeStyle", &json!({"id": text, "start": 0, "end": 4, "fill": "#6224ad", "stroke": "#20a46d", "strokeWidth": 2})).unwrap();
    s.execute("select.set", &json!({"ids": [text]})).unwrap();
    s.execute("appearance.addFill", &json!({})).unwrap();
    s.execute("appearance.setItem", &json!({"id": text, "index": 0, "color": "#1265ba"})).unwrap();
    s.execute("appearance.addFill", &json!({})).unwrap();
    s.execute("appearance.setItem", &json!({"id": text, "index": 1, "color": "#f5cc36"})).unwrap();

    for (active, shift) in [(Some(0), false), (Some(0), true), (None, false)] {
        s.execute("appearance.setActiveItem", &json!({"index": active})).unwrap();
        let before = s.doc().unwrap().doc.clone();
        let history = s.doc().unwrap().history.undo.len();
        let original = before.node(text).unwrap();
        let sample = picked.fill_paint();
        s.paint.stroke = seed.stroke_paint();
        s.paint.stroke_width = seed.stroke_width();

        click(&mut s, Mods { shift, ..Default::default() });

        if active.is_some() && !shift {
            assert_eq!(s.paint.stroke, picked.stroke_paint());
            assert_eq!(s.paint.stroke_width, picked.stroke_width());
        }

        let st = s.doc().unwrap();
        let actual = st.doc.node(text).unwrap();
        let NodeKind::Text(actual_text) = &actual.kind else { panic!("the target is still live text") };
        assert_eq!(st.selection.objects, [text]);
        assert_eq!(st.history.undo.len(), history + 1);
        assert_eq!(json!(st.doc.node(source).unwrap()), json!(before.node(source).unwrap()));
        if let Some(item) = active {
            assert_eq!(json!(actual.kind), json!(original.kind), "the Characters paint and stroke stay as they were");
            let mut expected = original.appearance.clone();
            expected.fill_at_mut(Some(item)).unwrap().paint = sample;
            assert_eq!(json!(actual.appearance), json!(expected), "only the selected Fill's paint changes");
        } else {
            assert_eq!(actual_text.runs[0].style.fill, sample);
            assert_eq!(json!(actual.appearance), json!(original.appearance), "Characters leaves the additional Fill alone");
        }
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(json!(s.doc().unwrap().doc), json!(before));
    }

    s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
    for (color, weight) in [(true, true), (false, true), (true, false), (false, false)] {
        let appearance = json!({"fill": {"color": false}, "stroke": {"color": color, "weight": weight}});
        s.execute("eyedropper.setOptions", &json!({"apply": {"appearance": appearance}})).unwrap();
        s.paint.fill = seed.fill_paint();
        s.paint.stroke = seed.stroke_paint();
        s.paint.stroke_width = seed.stroke_width();
        let before = json!(s.doc().unwrap().doc);
        let history = s.doc().unwrap().history.undo.len();

        click(&mut s, Mods::default());

        assert_eq!(json!(s.doc().unwrap().doc), before, "a disabled fill pick leaves the selected row and Characters alone");
        assert_eq!(s.doc().unwrap().history.undo.len(), history);
        assert_eq!(s.paint.fill, seed.fill_paint());
        assert_eq!(s.paint.stroke, if color { picked.stroke_paint() } else { seed.stroke_paint() });
        assert_eq!(s.paint.stroke_width, if weight { picked.stroke_width() } else { seed.stroke_width() });
    }
}

fn read_modes() -> [Mods; 3] {
    [Mods::default(), Mods { shift: true, ..Default::default() }, Mods { shift: true, alt: true, ..Default::default() }]
}

#[test]
fn locked_objects_and_layers_are_sources_in_all_read_modes() {
    for lock_layer in [false, true] {
        for mods in read_modes() {
            let (mut s, source, target, layer) = fixture();
            s.execute("layer.setProps", &json!({"id": if lock_layer { layer } else { source }, "locked": true})).unwrap();
            assert_sample(&mut s, source, target, mods);
        }
    }
}

#[test]
fn isolation_allows_reading_surrounding_art_without_leaving_the_group() {
    for mods in read_modes() {
        let (mut s, source, target, _) = fixture();
        let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
        s.execute("object.isolate", &json!({"id": group})).unwrap();
        s.execute("select.set", &json!({"ids": [target]})).unwrap();
        assert_sample(&mut s, source, target, mods);
        assert_eq!(s.doc().unwrap().isolation, Some(group));
    }
}

#[test]
fn alt_reverse_still_respects_locks_and_isolation_and_hidden_sources_are_skipped() {
    for restriction in ["object", "layer", "isolation", "hidden"] {
        let (mut s, source, target, layer) = fixture();
        match restriction {
            "isolation" => {
                let group = s.execute("object.group", &json!({})).unwrap()["id"].clone();
                s.execute("object.isolate", &json!({"id": group})).unwrap();
                s.execute("select.set", &json!({"ids": [target]})).unwrap();
            }
            "hidden" => {
                s.execute("layer.setProps", &json!({"id": layer, "visible": false})).unwrap();
            }
            _ => {
                s.execute("layer.setProps", &json!({"id": if restriction == "layer" { layer } else { source }, "locked": true})).unwrap();
            }
        }
        let before = json!(s.doc().unwrap().doc);
        let history = s.doc().unwrap().history.undo.len();
        click(&mut s, Mods { alt: restriction != "hidden", ..Default::default() });
        assert_eq!(json!(s.doc().unwrap().doc), before);
        assert_eq!(s.doc().unwrap().history.undo.len(), history);
        s.select_tool("selection", ViewInfo::default()).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Down, 40.0, 40.0), ViewInfo::default()).unwrap();
        assert!(!s.doc().unwrap().selection.objects.contains(&source));
    }
}

#[test]
fn a_gradient_stop_can_read_a_locked_source_and_return_to_the_gradient_tool() {
    let (mut s, source, target, layer) = fixture();
    s.execute("paint.editGradient", &json!({})).unwrap();
    s.execute("gradient.selectStop", &json!({"index": 1})).unwrap();
    s.execute("layer.setProps", &json!({"id": layer, "locked": true})).unwrap();
    s.select_tool("eyedropper", ViewInfo::default()).unwrap();
    s.set_tool_option("stop", &json!("gradient"));
    let before = json!(s.doc().unwrap().doc.node(source).unwrap());
    let requests = s
        .pointer(&PointerEvent::new(PointerKind::Down, 40.0, 40.0).with_mods(Mods { alt: true, ..Default::default() }), ViewInfo::default())
        .unwrap();
    assert!(matches!(requests.as_slice(), [UiRequest::SwitchTool(tool)] if tool == "gradient"));
    assert_eq!(s.tool_options()["stop"], json!(null));
    assert_eq!(json!(s.doc().unwrap().doc.node(source).unwrap()), before);
    let paint = s.doc().unwrap().doc.node(target).unwrap().appearance.fill_paint();
    let vectorcraft_color::Paint::Gradient(g) = paint else { panic!("gradient retained") };
    assert_eq!(g.gradient.stops[1].color.to_hex(), "#e23355");
}
