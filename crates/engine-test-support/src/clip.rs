//! A 100 × 100 document, selecting in it, and drawing it.

use craft_geom::Affine;
use serde_json::{Value, json};
use vectorcraft_doc::NodeId;
use vectorcraft_engine::Session;
use vectorcraft_render::Rendered;

include!("../../engine/src/tests/support/shared/clip.rs");

/// The active document's 100×100 artboard, rendered transparent.
pub fn render(s: &Session) -> Rendered {
    vectorcraft_render::Renderer::new().render(&s.doc().unwrap().doc, 100, 100, Affine::IDENTITY, &Default::default())
}
