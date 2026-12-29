//! Eyedropper Options and modes (M3.52): the Picks Up / Applies trees, type attributes, Alt-click
//! (reverse) and Shift+Alt-click (append), image pixels, colour models and the preference.

use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Node, NodeKind};

use crate::*;

include!("support/eyedropper.rs");

/// Reject unusable source or target transforms before any part of a multi-object pick changes.
#[test]
fn scaled_type_pick_rejects_unrepresentable_dimensions_atomically() {
    for (bad_source, factor) in [(true, 0.0), (false, 0.0), (false, 1e-306), (true, f64::from_bits(1))] {
        let mut s = session();
        let size = if bad_source && factor > 0.0 { 0.1 } else { 24.0 };
        let src = id_of(s.execute("text.create", &json!({"x": 100, "y": 100, "text": "Source", "size": size, "color": "#00ff00"})).unwrap());
        if bad_source {
            s.execute("object.transform", &json!({"matrix": [factor, 0, 0, factor, 0, 0]})).unwrap();
        }
        let good = id_of(s.execute("text.create", &json!({"x": 300, "y": 100, "text": "Good", "size": 10})).unwrap());
        let other = id_of(s.execute("text.create", &json!({"x": 300, "y": 200, "text": "Other", "size": 12})).unwrap());
        if !bad_source {
            s.execute("object.transform", &json!({"matrix": [factor, 0, 0, factor, 0, 0]})).unwrap();
        }
        s.execute("select.set", &json!({"ids": [good.0, other.0]})).unwrap();
        let doc = s.doc().unwrap().doc.clone();
        let selection = s.doc().unwrap().selection.clone();
        let paint = s.paint.clone();
        let sample = s.eyedropper_sample.clone();
        let history = undo_len(&s);
        let error = s.execute("appearance.copyFrom", &json!({"source": src.0})).unwrap_err();
        assert!(error.to_string().contains("transform"), "{error}");
        assert_eq!(s.doc().unwrap().doc, doc);
        assert_eq!(s.doc().unwrap().selection, selection);
        assert_eq!(s.paint, paint);
        assert_eq!(s.eyedropper_sample, sample);
        assert_eq!(undo_len(&s), history);
        // A paint-only pick does not need a usable text transform.
        s.execute("appearance.copyFrom", &json!({"source": src.0, "apply": {"character": false, "paragraph": false}})).unwrap();
    }
}

/// A failed dimensional pick retains highlighted characters and the previously remembered sample.
#[test]
fn scaled_type_pick_rejection_preserves_the_highlighted_range_and_sample() {
    let mut s = session();
    let saved = id_of(s.execute("text.create", &json!({"x": 100, "y": 100, "text": "Saved", "size": 18})).unwrap());
    s.execute("select.none", &json!({})).unwrap();
    s.execute("appearance.copyFrom", &json!({"source": saved.0})).unwrap();
    let src = id_of(s.execute("text.create", &json!({"x": 100, "y": 200, "text": "Source", "size": 24, "color": "#00ff00"})).unwrap());
    s.execute("object.transform", &json!({"matrix": [0, 0, 0, 0, 0, 0]})).unwrap();
    let dst = id_of(s.execute("text.create", &json!({"x": 300, "y": 100, "text": "Sample", "size": 10})).unwrap());
    s.select_tool("type", ViewInfo::default()).unwrap();
    s.set_tool_option("textSelection", &json!({"id": dst.0, "start": 1, "end": 4}));
    s.select_tool("eyedropper", ViewInfo::default()).unwrap();
    let doc = s.doc().unwrap().doc.clone();
    let selection = s.doc().unwrap().selection.clone();
    let range = s.tool_options();
    let paint = s.paint.clone();
    let sample = s.eyedropper_sample.clone();
    let history = undo_len(&s);
    assert!(s.execute("appearance.copyFrom", &json!({"source": src.0})).is_err());
    assert_eq!(s.doc().unwrap().doc, doc);
    assert_eq!(s.doc().unwrap().selection, selection);
    assert_eq!(s.tool_options(), range);
    assert_eq!(s.paint, paint);
    assert_eq!(s.eyedropper_sample, sample);
    assert_eq!(undo_len(&s), history);
    // Alt-click can still apply the last successful sample after the rejected pick.
    s.execute("select.none", &json!({})).unwrap();
    s.execute("appearance.copyFrom", &json!({"source": dst.0, "reverse": true})).unwrap();
    assert_eq!(sampled_type(&s, dst).first_style().size, 18.0);
}

/// A pick that would extend text beyond the canvas keeps the previous sample and defaults.
#[test]
fn scaled_type_pick_canvas_rejection_preserves_sample_and_defaults() {
    for mode in ["selection", "ids", "reverse", "range"] {
        let mut s = session();
        let saved = id_of(s.execute("text.create", &json!({"x": 40, "y": 40, "text": "Saved", "size": 18, "color": "#0000ff"})).unwrap());
        let src = id_of(s.execute("text.create", &json!({"x": 100, "y": 100, "text": "Source", "size": 96, "color": "#ff0000"})).unwrap());
        let dst = id_of(s.execute("text.create", &json!({"x": MAX_COORD - 100.0, "y": 200, "text": "WWWW", "size": 10})).unwrap());
        s.execute("appearance.copyFrom", &json!({"source": saved.0, "ids": []})).unwrap();
        let pick = match mode {
            "ids" | "reverse" => {
                s.execute("select.none", &json!({})).unwrap();
                if mode == "ids" { json!({"source": src.0, "ids": [dst.0]}) } else { json!({"source": dst.0, "ids": [src.0], "reverse": true}) }
            }
            "range" => {
                s.select_tool("type", ViewInfo::default()).unwrap();
                s.set_tool_option("textSelection", &json!({"id": dst.0, "start": 0, "end": 3}));
                s.select_tool("eyedropper", ViewInfo::default()).unwrap();
                json!({"source": src.0})
            }
            _ => json!({"source": src.0}),
        };
        let doc = s.doc().unwrap().doc.clone();
        let selection = s.doc().unwrap().selection.clone();
        let range = s.tool_options();
        let paint = s.paint.clone();
        let sample = s.eyedropper_sample.clone();
        let history = undo_len(&s);

        let error = s.execute("appearance.copyFrom", &pick).unwrap_err();
        assert!(error.to_string().contains("coordinates out of range"), "{mode}: {error}");
        assert_eq!(s.doc().unwrap().doc, doc, "{mode}");
        assert_eq!(s.doc().unwrap().selection, selection, "{mode}");
        assert_eq!(s.tool_options(), range, "{mode}");
        assert_eq!(s.paint, paint, "{mode}");
        assert_eq!(s.eyedropper_sample, sample, "{mode}");
        assert_eq!(undo_len(&s), history, "{mode}");
    }
}

/// Changing justification can move explicitly targeted point text outside the canvas even
/// when character copying is disabled.
#[test]
fn paragraph_only_pick_rejects_out_of_bounds_explicit_target() {
    let mut s = session();
    let saved = id_of(s.execute("text.create", &json!({"x": 40, "y": 40, "text": "Saved", "color": "#0000ff"})).unwrap());
    let src = id_of(s.execute("text.create", &json!({"x": 100, "y": 100, "text": "Source", "color": "#ff0000"})).unwrap());
    s.execute("text.setStyle", &json!({"justify": "left"})).unwrap();
    let dst = id_of(s.execute("text.create", &json!({"x": MAX_COORD - 200.0, "y": 200, "text": "WWWW", "size": 16})).unwrap());
    s.execute("text.setStyle", &json!({"justify": "right"})).unwrap();
    s.execute("object.transform", &json!({"matrix": [1, 0, 0, 1, 199.0, 0]})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.execute("appearance.copyFrom", &json!({"source": saved.0, "ids": []})).unwrap();
    let doc = s.doc().unwrap().doc.clone();
    let selection = s.doc().unwrap().selection.clone();
    let paint = s.paint.clone();
    let sample = s.eyedropper_sample.clone();
    let history = undo_len(&s);

    let pick = json!({"source": src.0, "ids": [dst.0], "apply": {"character": false}});
    let error = s.execute("appearance.copyFrom", &pick).unwrap_err();
    assert!(error.to_string().contains("coordinates out of range"), "{error}");
    assert_eq!(s.doc().unwrap().doc, doc);
    assert_eq!(s.doc().unwrap().selection, selection);
    assert_eq!(s.paint, paint);
    assert_eq!(s.eyedropper_sample, sample);
    assert_eq!(undo_len(&s), history);
}

/// Undo of a copy that gave plain type its first row leaves no active row behind for the next copy to write.
#[test]
fn undo_of_a_copied_type_row_clears_the_active_row() {
    let mut s = session();
    let src = type_with_rows(&mut s, 300.0, "#ff0000", &[("#ffffff", Some(5.0))], &[]);
    let dst = type_with_rows(&mut s, 10.0, "#000000", &[], &[]);
    s.execute("appearance.copyFrom", &json!({"source": src.0})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(node(&s, dst).appearance.items.is_empty());
    assert!(s.active_appearance_item.is_none());
}

/// Scope rollback restores its row only while that document is active, for new and joined groups.
#[test]
fn appearance_history_scope_cancellation_preserves_the_active_document_row() {
    // New group, joined empty group, or joined group with an earlier edit.
    for (mode, background, cancel) in [
        (0, false, false),
        (0, false, true),
        (0, true, false),
        (0, true, true),
        (1, false, false),
        (1, false, true),
        (1, true, false),
        (1, true, true),
        (2, false, false),
        (2, false, true),
        (2, true, false),
        (2, true, true),
    ] {
        let mut s = session();
        let (src, dst) = source_and_target(&mut s);
        s.execute("appearance.addStroke", &json!({})).unwrap();
        s.execute("appearance.setItem", &json!({"index": 2, "color": "#00ff00"})).unwrap();
        s.execute("appearance.removeItem", &json!({"index": 0})).unwrap();
        s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
        if mode > 0 {
            s.begin_undo_group();
            if mode > 1 {
                s.execute("object.move", &json!({"dx": 1, "dy": 0})).unwrap();
            }
        }
        let uid = s.doc().unwrap().uid;
        let before = node(&s, dst);
        let scope = s.begin_undo_scope().unwrap();
        s.execute("appearance.copyFrom", &json!({"source": src.0, "pickUp": {"appearance": {"stroke": {"weight": false}}}})).unwrap();
        let after = node(&s, dst);
        assert_eq!(s.appearance_item(), Some(1));
        if background {
            s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
            rect(&mut s, 10.0);
            s.execute("appearance.setActiveItem", &json!({"index": 1})).unwrap();
        }
        let active = s.doc().unwrap().uid;
        s.end_undo_scope(scope, cancel);
        assert_eq!(s.doc().unwrap().uid, active);
        assert_eq!(s.appearance_item(), Some(if background || !cancel { 1 } else { 0 }));
        let restored = s.docs.iter().find(|st| st.uid == uid).unwrap().doc.node(dst).unwrap();
        assert_eq!(restored, if cancel { &before } else { &after });
        s.end_undo_group(false);
    }
}
