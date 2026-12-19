//! Visible art is readable by the Eyedropper without making it editable (#1251).

use craft_geom::Point;
use serde_json::json;
use vectorcraft_doc::NodeId;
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

fn locked_reference(s: &mut Session, target: NodeId, nested: bool) -> NodeId {
    let root = s.execute("layer.new", &json!({"name": "References", "top": true})).unwrap()["id"].clone();
    let layer = if nested { s.execute("layer.newSublayer", &json!({"parent": root, "name": "Reference"})).unwrap()["id"].clone() } else { root };
    let source = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 60, "height": 60})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"color": "#337744"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 7})).unwrap();
    s.execute("layer.setProps", &json!({"id": layer, "locked": true})).unwrap();
    s.execute("select.set", &json!({"ids": [target.0]})).unwrap();
    NodeId(source)
}

#[test]
fn ignore_locked_layers_picks_the_unlocked_source_for_hover_and_click() {
    let at = Point::new(40.0, 40.0);
    for nested in [false, true] {
        for mods in read_modes() {
            let (mut s, below, target, _) = fixture();
            let front = locked_reference(&mut s, target, nested);
            s.select_tool("eyedropper", ViewInfo::default()).unwrap();
            assert_eq!(s.hover_object(at, mods, ViewInfo::default()).map(|target| target.id), Some(front));
            assert_sample(&mut s, front, target, mods);
            s.execute("edit.undo", &json!({})).unwrap();

            s.execute("eyedropper.setOptions", &json!({"ignoreLockedLayers": true})).unwrap();
            assert_eq!(s.hover_object(at, mods, ViewInfo::default()).map(|target| target.id), Some(below));
            assert_sample(&mut s, below, target, mods);
        }
    }
}

#[test]
fn a_gradient_stop_skips_a_locked_layer_and_stays_armed_on_a_miss() {
    let (mut s, _, target, below) = fixture();
    locked_reference(&mut s, target, true);
    s.execute("eyedropper.setOptions", &json!({"ignoreLockedLayers": true})).unwrap();
    s.execute("paint.editGradient", &json!({})).unwrap();
    s.execute("gradient.selectStop", &json!({"index": 1})).unwrap();
    s.select_tool("eyedropper", ViewInfo::default()).unwrap();
    s.set_tool_option("stop", &json!("gradient"));
    let at = PointerEvent::new(PointerKind::Down, 40.0, 40.0);
    s.execute("layer.setProps", &json!({"id": below.0, "visible": false})).unwrap();
    let before = json!(s.doc().unwrap().doc);
    let history = s.doc().unwrap().history.undo.len();
    assert_eq!(s.hover_object(at.pos, at.mods, ViewInfo::default()), None);
    assert!(s.pointer(&at, ViewInfo::default()).unwrap().is_empty());
    assert_eq!(s.tool_options()["stop"], "gradient");
    assert_eq!(json!(s.doc().unwrap().doc), before);
    assert_eq!(s.doc().unwrap().history.undo.len(), history);

    s.execute("layer.setProps", &json!({"id": below.0, "visible": true})).unwrap();
    let requests = s.pointer(&at, ViewInfo::default()).unwrap();
    assert!(matches!(requests.as_slice(), [UiRequest::SwitchTool(tool)] if tool == "gradient"));
    let paint = s.doc().unwrap().doc.node(target).unwrap().appearance.fill_paint();
    let vectorcraft_color::Paint::Gradient(g) = paint else { panic!("gradient retained") };
    assert_eq!(g.gradient.stops[1].color.to_hex(), "#e23355");
}

#[test]
fn isolation_allows_reading_surrounding_art_without_leaving_the_group() {
    for ignore_locked_layers in [false, true] {
        for mods in read_modes() {
            let (mut s, source, target, _) = fixture();
            let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
            s.execute("object.isolate", &json!({"id": group})).unwrap();
            s.execute("select.set", &json!({"ids": [target]})).unwrap();
            s.execute("eyedropper.setOptions", &json!({"ignoreLockedLayers": ignore_locked_layers})).unwrap();
            assert_sample(&mut s, source, target, mods);
            assert_eq!(s.doc().unwrap().isolation, Some(group));
        }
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

#[test]
fn eyedropper_row_history_keeps_saved_documents_without_lookup_tables() {
    let (mut s, source, target, _) = fixture();
    s.execute("appearance.addStroke", &json!({})).unwrap();
    s.execute("appearance.removeItem", &json!({"index": 0})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
    let history = s.doc().unwrap().history.undo.len();
    let pick = json!({"source": source.0, "pickUp": {"appearance": {"stroke": {"weight": false}}}});
    s.execute("appearance.copyFrom", &pick).unwrap();
    let st = s.doc().unwrap();
    assert_eq!(st.doc.node(target).unwrap().appearance.fill_paint(), st.doc.node(source).unwrap().appearance.fill_paint());
    assert_eq!(st.history.undo.len(), history + 1);
    assert!(!st.history.undo.last().unwrap().doc.has_lookup_cache(), "the row remap must not retain a lookup table on the saved document");
    s.execute("appearance.copyFrom", &pick).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), history + 1);
    assert!(!s.doc().unwrap().history.undo.last().unwrap().doc.has_lookup_cache());
    assert!(s.execute("appearance.copyFrom", &json!({"source": u64::MAX})).is_err());
    assert_eq!(s.doc().unwrap().history.undo.len(), history + 1);
    assert!(!s.doc().unwrap().history.undo.last().unwrap().doc.has_lookup_cache());
}

/// More targets must not add separate root walks through the saved undo document.
#[test]
fn eyedropper_row_history_batches_saved_stack_lookups() {
    fn walks(count: usize, append: bool) -> u64 {
        let (mut s, source, target, _) = fixture();
        let mut targets = vec![target.0];
        for i in 1..count {
            let value = s.execute("shape.rectangle", &json!({"x": 140 + i, "y": 100, "width": 60, "height": 60})).unwrap();
            targets.push(value["id"].as_u64().unwrap());
        }
        s.execute("select.set", &json!({"ids": targets})).unwrap();
        let before = vectorcraft_doc::tree_walks();
        s.execute("appearance.copyFrom", &json!({"source": source.0, "append": append})).unwrap();
        let walks = vectorcraft_doc::tree_walks() - before;
        assert!(!s.doc().unwrap().history.undo.last().unwrap().doc.has_lookup_cache());
        walks
    }
    for append in [false, true] {
        let small = walks(4, append);
        let large = walks(32, append);
        assert!(large <= small * 2, "saved stack lookup walks grow with the selection: {small} -> {large}");
    }
}
