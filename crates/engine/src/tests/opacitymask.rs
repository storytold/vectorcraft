//! Opacity-mask editing and the Transparency panel's command reach (M3.25): commands act on the
//! masked object while its mask is edited, accept ids without a selection, take opacity in percent,
//! report mixed values, and saves and exports never carry the editing layer. Mask editing is not
//! entered in isolation mode, and isolation mode is not entered while a mask is edited.

use serde_json::{Value, json};

use crate::cmd::maskedit::MASK_EDIT_LAYER;
use crate::*;

include!("support/opacitymask.rs");

fn has_edit_layer(d: &Document) -> bool {
    d.layers.iter().any(|l| l.name.as_deref() == Some(MASK_EDIT_LAYER))
}

#[test]
fn release_while_editing_leaves_editing_first() {
    let mut s = session();
    let obj = editing_mask(&mut s);
    // Widen the mask while editing; releasing keeps that edit.
    s.execute("object.move", &json!({"dx": 50, "dy": 0})).unwrap();
    s.execute("transparency.releaseOpacityMask", &json!({})).unwrap();
    let st = s.doc().unwrap();
    assert!(st.doc.mask_edit.is_none() && st.isolation.is_none() && !has_edit_layer(&st.doc));
    assert!(mask(&s, obj).is_none());
    let layer = &st.doc.layers[0];
    let kids = layer.children().unwrap();
    assert_eq!(kids.len(), 2, "the object and its released mask art");
    assert_eq!(kids[1].geometric_bounds().unwrap().x0, 50.0);
    assert_eq!(st.active_layer, Some(layer.id));
    // One undo step restores the mask and editing mode.
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(mask(&s, obj).is_some() && doc(&s).mask_edit.is_some());
}

/// Exit Isolation Mode while a mask is edited leaves mask editing as Stop Editing Opacity Mask
/// does: the mask keeps the edit, the editing layer is removed, nothing is isolated, the masked
/// object is selected on its layer, and one undo step returns to mask editing.
#[test]
fn exit_isolation_while_editing_leaves_mask_editing() {
    let mut s = session();
    let obj = editing_mask(&mut s);
    s.execute("object.move", &json!({"dx": 50, "dy": 0})).unwrap();
    s.execute("object.exitIsolation", &json!({})).unwrap();
    let st = s.doc().unwrap();
    assert!(st.doc.mask_edit.is_none() && st.isolation.is_none() && !has_edit_layer(&st.doc));
    assert_eq!(st.selection.objects, vec![obj]);
    assert_eq!(st.active_layer, Some(st.doc.layers[0].id));
    assert_eq!(st.history.undo.last().unwrap().label, "Stop Editing Opacity Mask");
    assert_eq!(mask(&s, obj).unwrap().art.geometric_bounds().unwrap().x0, 50.0);
    s.execute("edit.undo", &json!({})).unwrap();
    let st = s.doc().unwrap();
    let layer = st.doc.mask_edit.map(|m| m.layer);
    assert!(layer.is_some() && st.isolation == layer, "back in mask editing");
}

#[test]
fn saving_while_editing_writes_no_editing_layer() {
    let mut s = session();
    let obj = editing_mask(&mut s);
    s.execute("object.move", &json!({"dx": 50, "dy": 0})).unwrap();
    let bytes = data(&s.execute("document.save", &json!({})).unwrap());
    let back = vectorcraft_format::load(&bytes).unwrap();
    assert!(back.mask_edit.is_none() && !has_edit_layer(&back));
    assert_eq!(back.layers.len(), 1);
    // The edit made while editing is in the saved mask.
    assert_eq!(back.node(obj).unwrap().extras().mask.as_ref().unwrap().art.geometric_bounds().unwrap().x0, 50.0);
    // Still editing in the session.
    assert!(doc(&s).mask_edit.is_some() && has_edit_layer(doc(&s)));
    // A file saved mid-edit by an older version (editing record and layer written) opens clean.
    let mut v: Value = serde_json::from_slice(&vectorcraft_format::save(doc(&s), false)).unwrap();
    let full = serde_json::to_value(doc(&s)).unwrap();
    v["document"]["layers"] = full["layers"].clone();
    v["document"]["mask_edit"] = json!({"object": obj.0, "layer": doc(&s).mask_edit.unwrap().layer.0});
    let old = vectorcraft_format::load(&serde_json::to_vec(&v).unwrap()).unwrap();
    assert!(old.mask_edit.is_none() && !has_edit_layer(&old) && old.layers.len() == 1);
}

#[test]
fn undo_and_redo_walk_in_and_out_of_mask_editing() {
    let mut s = session();
    let obj = rect(&mut s, 0.0, 200.0);
    s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
    let layer = doc(&s).mask_edit.unwrap().layer;
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 200})).unwrap();
    s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
    let state = |s: &Session| {
        let st = s.doc().unwrap();
        (st.doc.mask_edit.map(|m| m.layer), st.isolation, st.active_layer == Some(layer), has_edit_layer(&st.doc))
    };
    let editing = (Some(layer), Some(layer), true, true);
    assert_eq!(state(&s), (None, None, false, false));
    // Back into editing with the drawn art, then before it, then before the mask.
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(state(&s), editing);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(state(&s), editing);
    assert!(doc(&s).node(layer).unwrap().children().unwrap().is_empty());
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(state(&s), (None, None, false, false));
    assert!(mask(&s, obj).is_none());
    // And forward again.
    s.execute("edit.redo", &json!({})).unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(state(&s), editing);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(state(&s), (None, None, false, false));
    assert_eq!(mask(&s, obj).unwrap().art.geometric_bounds().unwrap().x1, 100.0);
}
