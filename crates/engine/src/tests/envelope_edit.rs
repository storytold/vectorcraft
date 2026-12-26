//! Editing envelopes on the canvas: Edit Contents hit-testing, mesh points and handles.

use serde_json::{Value, json};
use vectorcraft_tools::{PointerEvent, PointerKind};

use crate::*;

include!("support/envelope_edit.rs");

/// A tool that lends its place while a key is held unpicks the anchors that got other numbers
/// meanwhile, so it doesn't come back with other anchors picked.
#[test]
fn the_lending_tool_drops_renumbered_outline_picks() {
    let mut s = session();
    let e = in_top_object(&mut s);
    let v = ViewInfo::default();
    click(&mut s, (300.0, 100.0), false);
    let picked = s.tool_mesh_points().unwrap().clone();
    s.select_tool("eyedropper", v).unwrap();
    let lent = s.make_tool("selection");
    s.lender = Some(std::mem::replace(&mut s.tool, lent));

    s.execute("object.move", &json!({"ids": [e.0], "dx": 10, "dy": 0})).unwrap();
    assert_eq!(s.lender.as_ref().unwrap().held_mesh_points(), Some(&picked));
    s.execute("object.mesh.deletePoint", &json!({"id": e.0, "index": 1})).unwrap();
    s.give_back_tool(v).unwrap();
    s.select_tool("directSelection", v).unwrap();
    assert!(s.tool_mesh_points().is_none_or(|points| points.iter().all(|(id, _)| *id != e)));
}
