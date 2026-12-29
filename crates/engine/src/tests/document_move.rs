//! `document.move` (#5663): a document tab dragged along the tab strip moves its document to
//! another place among the open documents, and the current document stays the current one.

use serde_json::{Value, json};

use crate::*;

include!("support/document_move.rs");

#[test]
fn a_move_keeps_the_tool_and_the_documents_edits() {
    let mut s = four();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    let resets = s.tool_resets;
    let nodes = s.doc().unwrap().doc.node_count();
    let history = super::history(&s);
    moved(&mut s, json!({"from": 3, "to": 0}));
    assert_eq!(super::history(&s), history, "a move is no undo step, and it keeps Redo");
    assert_eq!(s.tool_resets, resets, "no document was switched to, so the tool is not reset");
    assert_eq!(s.doc().unwrap().doc.node_count(), nodes);
    assert!(s.doc().unwrap().is_dirty(), "the document keeps its unsaved edit");
}
