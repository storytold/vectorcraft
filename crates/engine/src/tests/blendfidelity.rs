//! Blend fidelity (M8.20): start points that don't twist, strokes, groups, compound paths, text
//! and symbols interpolating, knockout on the canvas, and Expand / Release keeping what the
//! blend carries.

use craft_geom::Point;
use serde_json::{Value, json};
use vectorcraft_doc::{Node, NodeKind};

use crate::*;

include!("support/blendfidelity.rs");

/// A refused Expand during a move puts the art back, and the move's step still names its objects.
#[test]
fn a_refused_object_expand_leaves_the_name_of_the_interactions_step() {
    let mut s = session();
    let (.., one_blend) = dimension_and_two_blends(&mut s);
    s.begin_interaction("Move").unwrap();
    let before = s.doc().unwrap().doc.clone();
    let result = vectorcraft_doc::live::with_generation_budget(one_blend, || {
        s.run_nested(|s| s.execute("object.expand", &json!({"object": true, "fill": false, "stroke": false})))
    });
    assert!(result.unwrap_err().to_string().contains("the blends would make too many objects"));
    let st = s.doc().unwrap();
    assert!(st.doc == before);
    assert!(!st.interaction.as_ref().unwrap().suppress_subject, "the step of the move names its objects");
}
