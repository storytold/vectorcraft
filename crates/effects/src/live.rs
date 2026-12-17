//! Live objects (blends, envelopes, gradient meshes, repeats) evaluated alike for the renderer and
//! every exporter, with what the pure evaluation in [`vectorcraft_doc::live`] can't do itself
//! ([`Hooks`]): type inside an envelope distorts as its glyph outlines, run by run
//! ([`outline_text`]); symbol instances as their symbol's art; with Distort Appearance strokes and
//! geometry effects bend with the art ([`bake_appearance`]), except type's strokes, which paint
//! along its bent outlines at their own weight ([`bake_type_appearance`], #6644); with Distort
//! Pattern Fills the pattern tiles do.

use std::sync::Arc;

use craft_geom::{Affine, Rect, Vec2};
use vectorcraft_doc::live::{self, Hooks, Outliner};
use vectorcraft_doc::placed_document::rebase_materialized_art;
use vectorcraft_doc::{Document, Node, NodeKind};

use crate::{bake_appearance, bake_type_appearance, outline_text};

/// The text outliner live evaluation uses: type as its glyph outlines, one path per run in the
/// run's paint ([`outline_text`]).
pub fn text_outliner() -> Outliner<'static> {
    Some(&outline_text)
}

/// Type outlined, or a symbol instance as its symbol's art (from `doc`) placed by the instance,
/// through the symbol's 9-slice guides when it has them ([`Document::place_symbol_art`], `None`
/// past its object limit). As an [`OutlineHook`](crate::OutlineHook), it gives compound shapes and
/// Pathfinder operations the symbol instances among their members. The group around the art takes
/// the instance's box angle, and the art's boxes turn with it, as Break Link turns them.
pub fn outline_object(doc: Option<&Document>, n: &Node) -> Option<Node> {
    match &n.kind {
        NodeKind::SymbolInstance { symbol, xf } => {
            let doc = doc?;
            let sym = doc.symbols.iter().find(|s| s.name == *symbol)?;
            let art = vectorcraft_doc::symbol_overrides::dynamic_art(&sym.art, n);
            let mut art = doc.place_symbol_art(symbol, &art, *xf)?;
            let turn = vectorcraft_doc::orient::placed_turn(n.bbox_angle, *xf);
            if turn != 0.0 {
                art.turn_boxes(turn);
            }
            let mut out = Node::group(n.id, vec![Arc::new(art)]);
            out.bbox_angle = n.bbox_angle;
            Some(out)
        }
        _ => outline_text(n),
    }
}

/// Run `f` with the hooks live evaluation needs; symbols and patterns come from `doc` (without a
/// document, symbol instances and pattern tiles stay as they are).
fn with_hooks<R>(doc: Option<&Document>, origin: Vec2, f: impl FnOnce(Hooks) -> R) -> R {
    // Envelopes map type from its glyphs here too, without an engine session.
    vectorcraft_text::register_envelope_ink();
    let outline = |n: &Node| {
        let mut placed = outline_object(doc, n)?;
        if matches!(n.kind, NodeKind::SymbolInstance { .. }) {
            rebase_materialized_art(&mut placed, origin);
        }
        Some(placed)
    };
    let tiles = |name: &str, xf: Affine, region: Rect| Some(doc?.pattern(name)?.instances_in(xf, region));
    let appearance = |n: &Node| bake_appearance(doc, n);
    let type_appearance = |n: &Node| bake_type_appearance(doc, n);
    f(Hooks {
        outline: Some(&outline),
        appearance: Some(&appearance),
        type_appearance: Some(&type_appearance),
        pattern: Some(&tiles),
        symbols: doc,
        ..Default::default()
    })
}

fn with_drawing_hooks<R>(doc: Option<&Document>, f: impl FnOnce(Hooks) -> R) -> R {
    with_hooks(doc, Vec2::ZERO, |h| f(Hooks { visible_appearance_only: crate::requires_complete_outlines(), ..h }))
}

/// One level of evaluation of live object `n` ([`live::expand_live_hooks`]).
pub fn expand_live(doc: Option<&Document>, n: &Node) -> Vec<Node> {
    with_hooks(doc, Vec2::ZERO, |h| live::expand_live_hooks(n, h))
}

/// One level of live evaluation for drawing, checking only drawn appearance when outlines must be complete.
pub fn expand_live_for_drawing(doc: Option<&Document>, n: &Node) -> Vec<Node> {
    with_drawing_hooks(doc, |h| live::expand_live_hooks(n, h))
}

/// Live object `n` evaluated into a plain group ([`live::expanded_group_hooks`]): Expand.
pub fn expanded_live_group(doc: Option<&Document>, n: &Node) -> Node {
    with_hooks(doc, Vec2::ZERO, |h| live::expanded_group_hooks(n, h))
}

/// Evaluate a live object for drawing into a plain group.
pub fn expanded_live_group_for_drawing(doc: Option<&Document>, n: &Node) -> Node {
    with_drawing_hooks(doc, |h| live::expanded_group_hooks(n, h))
}

/// `n` with every live object in it replaced by its evaluated art ([`live::expand_deep_hooks`]):
/// what the exporters write for live objects.
pub fn expand_live_deep(doc: Option<&Document>, n: &Node) -> Node {
    with_hooks(doc, Vec2::ZERO, |h| live::expand_deep_hooks(n, h))
}

/// Recursively evaluate live objects for drawing, checking only drawn appearance when outlines must be complete.
pub fn expand_live_deep_for_drawing(doc: Option<&Document>, n: &Node) -> Node {
    with_drawing_hooks(doc, |h| live::expand_deep_hooks(n, h))
}

/// Evaluate live objects for a writer that draws mounted placements rebased to `origin`.
pub fn expand_live_deep_mounted(doc: &Document, n: &Node, origin: Vec2) -> Node {
    with_hooks(Some(doc), origin, |h| live::expand_deep_mounted_hooks(n, h))
}
