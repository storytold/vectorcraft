//! The document's canvas (`file.new` and `document.setup` `canvas`): an infinite canvas takes
//! coordinates past a standard canvas's limit, and a standard one keeps refusing them.

use serde_json::json;
use vectorcraft_doc::{Document, MAX_COORD, NodeKind, TextKind};

use crate::*;

include!("support/canvas.rs");

/// Type measured outside a command, in a document in front or in the back or in one being opened, is
/// measured with its own document's limit: an Auto Size frame past the standard limit still fits its
/// text.
#[test]
fn type_measured_outside_a_command_takes_its_own_documents_limit() {
    for how in ["front", "back", "back type", "opening"] {
        let mut s = new_doc("infinite");
        let id = auto_size(&mut s, [2.0 * MAX_COORD, 20.0, 100.0, 300.0], "One line", 12.0);
        let uid = s.doc().unwrap().uid;
        let fitted = frame(&s.doc().unwrap().doc, id);
        assert!(fitted.height() < 100.0, "{fitted:?}");
        if how != "front" {
            s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        }
        // A frame taller than its text, not measured yet.
        let d = std::sync::Arc::make_mut(&mut s.document_mut(uid).unwrap().doc);
        d.type_measured.set(u64::MAX);
        let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) else { panic!("no type object {id:?}") };
        let tall = craft_geom::Rect::new(fitted.x0, fitted.y0, fitted.x1, fitted.y0 + 300.0);
        t.kind = TextKind::Area { frame: craft_geom::PathData::from_bezpath(&craft_geom::Shape::to_path(&tall, 0.1)) };
        t.cached_bounds = None;
        let mut opening = d.clone();
        match how {
            "back type" => s.measure_back_type(uid),
            "opening" => drop(Session::refresh_text_bounds(&mut opening)),
            _ => assert!(!s.poll_fonts(), "{how}: nothing waits"),
        }
        let measured = if how == "opening" { &opening } else { &*s.document_mut(uid).unwrap().doc };
        assert_eq!(frame(measured, id), fitted, "{how}");
        assert_eq!(crate::coord_limit(), MAX_COORD, "{how}: the limit is put back");
    }
}
