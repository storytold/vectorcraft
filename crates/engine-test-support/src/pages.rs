//! Running commands that must succeed, and comparing the pages that documents draw.

use craft_geom::Affine;
use serde_json::Value;
use vectorcraft_doc::{Document, NodeId};
use vectorcraft_engine::Session;
use vectorcraft_render::{RenderOptions, Renderer};

/// What `command` with `params` returns. It must succeed.
pub fn run(s: &mut Session, command: &str, params: Value) -> Value {
    s.execute(command, &params).unwrap_or_else(|e| panic!("{command} {params}: {e}"))
}

/// The object that `command` with `params` makes, by the `id` it returns.
pub fn made(s: &mut Session, command: &str, params: Value) -> NodeId {
    NodeId(run(s, command, params)["id"].as_u64().unwrap())
}

/// The page of `doc`, 160 pt wide and high, on white at 2 pixels a point.
pub fn page(doc: &Document) -> Vec<[u8; 3]> {
    let opts = RenderOptions { background: Some([255; 4]), ..Default::default() };
    let image = Renderer::new().render(doc, 320, 320, Affine::scale(2.0), &opts);
    image.pixels.as_chunks::<4>().0.iter().map(|&[r, g, b, _]| [r, g, b]).collect()
}

/// How many pixels differ clearly between two pages.
pub fn differing(a: &[[u8; 3]], b: &[[u8; 3]]) -> usize {
    assert_eq!(a.len(), b.len());
    a.iter().zip(b).filter(|(a, b)| a.iter().zip(*b).any(|(x, y)| x.abs_diff(*y) > 96)).count()
}
