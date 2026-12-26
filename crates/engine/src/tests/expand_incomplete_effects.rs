//! A geometry effect that can't be applied in full keeps its object: Expand Appearance, Expand,
//! Outline Stroke, Expand Envelope and the legacy `.ai` writer report it instead of dropping the
//! effect.

use serde_json::json;
use vectorcraft_doc::{Effect, Node};

use super::clip::id_of;
use crate::*;

include!("support/expand_incomplete_effects.rs");

/// An object with a stroke too complex to outline and an effect that can't be applied is named
/// under both reasons.
#[test]
fn expand_appearance_gives_both_reasons_for_one_object() {
    let (mut s, kept) = crate::cmd::effectcmd::tests::path_with_a_missing_brush();
    add_effect(&mut s, kept, missing_plugin());
    let expanded = rect_with_offset(&mut s);
    let out = s.execute("effect.expandAppearance", &json!({"ids": [kept.0, expanded.0]})).unwrap();
    assert_eq!(out["warningDetails"], json!([crate::cmd::effectcmd::STROKES_LEFT, APPEARANCE_WARNING]));
}
