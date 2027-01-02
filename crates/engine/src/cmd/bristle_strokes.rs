//! The warning that saving, printing and Flatten Transparency give for a document with many bristle
//! brush strokes.

use std::collections::HashMap;

use vectorcraft_brush::{BrushKind, BrushLookup};
use vectorcraft_doc::appearance::{AppearanceItem, StrokeLayer};
use vectorcraft_doc::{Document, Node, NodeKind, owns_members_appearance};
use vectorcraft_tools::builder::{is_live_paint, sources};

use super::shaper::source_group;

/// The most bristle brush strokes a document holds without the warning.
pub const LIMIT: usize = 30;

/// The warning for a document with more than [`LIMIT`] bristle brush strokes.
pub const WARNING: &str = "the document has more than 30 bristle brush strokes, which can make saving, printing and flattening transparency slow";

/// [`WARNING`] when `doc` has more than [`LIMIT`] bristle brush strokes. Counting ends at the first
/// stroke past the limit.
pub fn warning(doc: &Document) -> Option<&'static str> {
    has_more_than(doc, LIMIT).then_some(WARNING)
}

/// Whether `doc` has more than `limit` strokes painted with a bristle brush. A brush counts by its
/// type, whatever its name. Every painted stroke of an object counts, hidden or locked ones and
/// those on hidden or locked objects too, with the strokes of the path that type sits on or in and
/// of opacity mask art. The art of a symbol, pattern or graph design counts once, however often the
/// document uses it. A compound path or compound shape counts by its own strokes, as it draws none
/// of its members', and a Live Paint or Shaper group by the pieces it draws and not by the originals
/// it keeps. Guides and the strokes inside a placed file do not count.
fn has_more_than(doc: &Document, limit: usize) -> bool {
    let doc = doc.without_edit_modes();
    let doc = doc.as_ref();
    // The layers hold the tile of the pattern being edited.
    let edited = doc.pattern_edit.as_ref().map(|edit| edit.pattern.as_str());
    // test-lint: allow art-walk the stored tile of the edited pattern would count twice
    let mut art: Vec<&Node> = doc
        .layers
        .iter()
        .chain(doc.symbols.iter().map(|symbol| &symbol.art))
        .chain(doc.graph_designs.iter().map(|design| &design.art))
        .chain(doc.patterns.iter().filter(|pattern| Some(pattern.name.as_str()) != edited).flat_map(|pattern| &pattern.art))
        .map(|node| &**node)
        .collect();
    let brushes = BrushLookup::default();
    // Whether each brush that a stroke names is a bristle brush.
    let mut known: HashMap<(Option<&str>, &str), bool> = HashMap::new();
    let is_bristle = |stroke: &StrokeLayer| brushes.stroke(doc, stroke).is_some_and(|brush| matches!(brush.kind, BrushKind::Bristle(_)));
    let mut count = 0;
    while let Some(node) = art.pop() {
        if node.is_guide() {
            continue;
        }
        for stroke in strokes(node).filter(|stroke| !stroke.paint.is_none() && stroke.width > 0.0) {
            let Some(name) = stroke.brush.as_deref() else { continue };
            if *known.entry((stroke.brush_placement.as_deref(), name)).or_insert_with(|| is_bristle(stroke)) {
                count += 1;
                if count > limit {
                    return true;
                }
            }
        }
        let members = node.children().filter(|_| !owns_members_appearance(node));
        let mask = node.extras().mask.as_ref().map(|mask| &mask.art);
        let kept = kept_originals(node);
        art.extend(
            members.into_iter().flatten().chain(mask).map(|child| &**child).filter(|child| kept.is_none_or(|kept| !std::ptr::eq(kept, *child))),
        );
    }
    false
}

/// The group in a Live Paint or Shaper group that keeps the original paths, which the group's own
/// pieces are drawn in place of.
fn kept_originals(node: &Node) -> Option<&Node> {
    if is_live_paint(node) { sources(node).map(AsRef::as_ref) } else { source_group(node) }
}

/// The strokes of a node's appearance and of the path that its type sits on or in.
fn strokes(node: &Node) -> impl Iterator<Item = &StrokeLayer> {
    let type_path = match &node.kind {
        NodeKind::Text(text) => text.type_path_appearance(),
        _ => None,
    };
    node.appearance.items.iter().chain(type_path.into_iter().flat_map(|appearance| &appearance.items)).filter_map(|item| match item {
        AppearanceItem::Stroke(stroke) => Some(stroke),
        _ => None,
    })
}
