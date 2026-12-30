//! Pathfinder effects on type: they combine its letters as they combine the members of a group.

use std::borrow::Cow;
use std::convert::Infallible;
use std::sync::Arc;

use craft_geom::kurbo::PathEl;
use craft_geom::{Affine, FillRule, PathData};
use vectorcraft_doc::{Appearance, AppearanceItem, CharStyle, Document, Effect, Node, NodeKind, Scaling, TextObject};
use vectorcraft_text::{FontDb, TextLayout};

use crate::reshape::{filled_stroke, is_similarity, leaf_geometry};

/// The shapes that the visible Pathfinder effects of type leave of its letters ([`combined_letters`]).
pub(crate) struct CombinedLetters {
    /// The shapes in document space, back to front, with the paint they have in type. With Trap alone
    /// these are just the overlays. Each pair includes the area of its character stroke if the type
    /// is stretched or slanted ([`crate::paint_type_piece`]).
    pub pieces: Vec<(Node, Option<Node>)>,
    /// The shapes without trailing Trap overlays as one nonzero path, which the type's own fills and
    /// strokes paint. Trap alone leaves those rows painting the normal run outlines.
    pub outline: Option<PathData>,
}

impl CombinedLetters {
    /// How many objects the shapes are.
    pub fn count(&self) -> usize {
        self.pieces.iter().map(|(_, stroke)| 1 + usize::from(stroke.is_some())).sum()
    }
}

/// Place the combined letter shapes and their character strokes as drawn.
pub(crate) fn combined_letters(n: &Node, t: &TextObject, layout: &TextLayout, db: &FontDb) -> Option<CombinedLetters> {
    let combined = combined_shapes(n, t, layout, db)?;
    let first = if combined.trap_only { combined.shape_count } else { 0 };
    let pieces = combined.shapes.iter().skip(first).map(|shape| placed_piece(shape, t.xf, combined.stroke_placed)).collect();
    Some(CombinedLetters { pieces, outline: (!combined.trap_only).then_some(combined.outline) })
}

struct CombinedShapes {
    shapes: Vec<Arc<Node>>,
    outline: PathData,
    /// The number of shapes before trailing Trap overlays.
    shape_count: usize,
    /// Whether the effects add Trap overlays to the original letters.
    trap_only: bool,
    /// Whether the strokes already have their document-space widths.
    stroke_placed: bool,
}

/// What the visible Pathfinder effects of type `n`, laid out as `layout` from `t`, make of its letters.
/// Each glyph, ruby glyph and underline or strikethrough bar is a member of its own, in the order they
/// paint, with the fill and stroke of its run. A visible own fill of the type counts as the own fill of
/// a group. The art of color glyphs, inline graphics and the type path take no part. `None` when `n`
/// has no such effect ([`Node::combines_letters`]), when its transform flattens it, and past the
/// limits of an operation ([`crate::pathfinder_children`]): the letters then stay as they are.
fn combined_shapes(n: &Node, t: &TextObject, layout: &TextLayout, db: &FontDb) -> Option<CombinedShapes> {
    if !n.combines_letters() || !t.xf.inverse().is_finite() {
        return None;
    }
    let bars = vectorcraft_text::decorations(layout, db, t);
    let glyphs = layout.glyphs.iter().chain(&layout.ruby).map(|g| (g.run, &g.outline));
    let similarity = is_similarity(t.xf);
    let effects: Vec<Effect> = n.appearance.effects.iter().filter(|e| !e.goes_on_art()).cloned().collect();
    let trap_only = effects.iter().filter(|e| !e.leaves_members()).all(|e| e.id == crate::trap::TRAP);
    // Outline can use a character stroke's paint for a new hairline edge in the document.
    let edges = effects.iter().any(|e| e.visible && e.id == "pathfinder.outline");
    let looks = t.runs.iter().map(|run| placed_look(n, &run.style, layout, t.xf, similarity, edges));
    let mut runs: Vec<_> = looks.map(|look| (look, vec![])).collect();
    let mut segments = 0usize;
    for (run, outline) in glyphs.chain(bars.iter().map(|(run, bar)| (*run, bar))) {
        segments += outline.elements().iter().filter(|el| !matches!(el, PathEl::MoveTo(_) | PathEl::ClosePath)).count();
        if segments > crate::group::PATHFINDER_MAX_SEGMENTS {
            crate::note_incomplete_effect();
            return None;
        }
        if let Some((look, letters)) = runs.get_mut(run).filter(|_| !outline.elements().is_empty()) {
            letters.push(Arc::new(Node::path(n.id, PathData::from_bezpath(outline).transformed(t.xf), look.clone())));
        }
    }
    let mut group = Node::group(n.id, runs.into_iter().flat_map(|(_, letters)| letters).collect());
    group.appearance = Appearance { items: n.appearance.items.clone(), effects, ..Default::default() }.into();
    let shapes = crate::group::combined_paths(&group)?;
    let untrapped = if let Some(effects) = crate::group::without_trailing_traps(&group.appearance.effects) {
        group.appearance.effects = effects;
        if group.appearance.effects.is_empty() { group.children().cloned() } else { Some(crate::group::combined_paths(&group)?) }
    } else {
        None
    };
    let solid = untrapped.as_ref().unwrap_or(&shapes);
    let shape_count = solid.len();
    let outline = PathData::new(solid.iter().filter_map(|shape| leaf_geometry(shape)).flat_map(|(path, _)| path.subpaths).collect());
    Some(CombinedShapes { shapes, outline, shape_count, trap_only, stroke_placed: similarity || edges })
}

/// Does `t` draw a glyph, an underline or a strikethrough that a Pathfinder effect can combine?
pub(crate) fn has_letters(t: &TextObject) -> bool {
    !crate::reshape::glyph_outlines(t).elements().is_empty()
}

/// Type `n` as the one nonzero path in document space that the shapes of its letters fill: what its
/// Pathfinder effects leave of them, or all its glyphs, underlines and strikethroughs as the fills or
/// strokes of a group take them ([`crate::reshape::group_glyph_outlines`]). `stroked`: strokes of the
/// type itself go along that path. `None` for other objects. `doc` gives the inline graphics their size
/// ([`Document::inline_resolved`]).
pub(crate) fn letters_outline(doc: Option<&Document>, n: &Node, stroked: bool) -> Option<PathData> {
    let NodeKind::Text(t) = &n.kind else { return None };
    combined_type_outline(doc, n).or_else(|| {
        let t = resolved(doc, t);
        Some(PathData::from_bezpath(&crate::reshape::group_glyph_outlines(&t, stroked)).transformed(t.xf))
    })
}

/// The shapes in document space that the art of type `n` paints apart: each one its Pathfinder effects
/// leave, or one path for each run, which a stroke of the run follows too. None for other objects.
/// `doc`: [`letters_outline`].
pub(crate) fn letter_shapes(doc: Option<&Document>, n: &Node) -> Vec<(PathData, FillRule)> {
    let NodeKind::Text(t) = &n.kind else { return vec![] };
    let shapes: Vec<_> = if let Some(pieces) = combined_type_pieces(doc, n) {
        pieces.iter().filter_map(leaf_geometry).collect()
    } else {
        let runs = crate::reshape::glyph_outlines_by_run(&resolved(doc, t), n.extras().hidden_text_strokes);
        runs.iter().map(|run| (PathData::from_bezpath(run).transformed(t.xf), FillRule::NonZero)).collect()
    };
    shapes.into_iter().filter(|(path, _)| !path.is_empty()).collect()
}

/// The one nonzero path in document space of the shapes that the visible Pathfinder effects of type
/// `n` leave of its letters. `None` when they combine nothing ([`Node::combines_letters`]) or the type
/// passes the limits of an operation. `doc` gives the inline graphics their size
/// ([`Document::inline_resolved`]).
pub fn combined_type_outline(doc: Option<&Document>, n: &Node) -> Option<PathData> {
    Some(layout_combined_type(doc, n)?.outline)
}

/// The painted pieces in document space that the visible Pathfinder effects of type `n` leave, in
/// paint order and without trailing Trap overlays. Character strokes are stroke rows on their pieces,
/// with the run's stroke weight on stretched or slanted type. Returns `None` in the same cases as
/// [`combined_type_outline`].
pub fn combined_type_pieces(doc: Option<&Document>, n: &Node) -> Option<Vec<Node>> {
    let combined = layout_combined_type(doc, n)?;
    Some(combined.shapes.iter().take(combined.shape_count).map(|shape| piece_with_rows(shape)).collect())
}

/// Lay out the type and evaluate its Pathfinder effects.
fn layout_combined_type(doc: Option<&Document>, n: &Node) -> Option<CombinedShapes> {
    let NodeKind::Text(t) = &n.kind else { return None };
    if !n.combines_letters() {
        return None;
    }
    let (db, t) = (FontDb::global(), resolved(doc, t));
    let layout = vectorcraft_text::layout(db, &t);
    combined_shapes(n, &t, &layout, db)
}

/// `t` with the inline graphics as large as `doc` has them.
fn resolved<'a>(doc: Option<&Document>, t: &'a TextObject) -> Cow<'a, TextObject> {
    doc.map_or(Cow::Borrowed(t), |doc| doc.inline_resolved(t))
}

/// Place the fill so Trap samples it in document space. Keep a stretched or slanted character stroke
/// in text space for outlining its area, unless Outline replaces it using its paint.
fn placed_look(n: &Node, style: &CharStyle, layout: &TextLayout, xf: Affine, similarity: bool, edges: bool) -> Appearance {
    let mut look = style.appearance();
    look.pin_gradients(layout.bounds);
    let stroke = if !similarity && !edges && matches!(look.items.last(), Some(AppearanceItem::Stroke(_))) { look.items.pop() } else { None };
    let mut painted = Node::path(n.id, PathData::default(), look);
    painted.transform(xf, Scaling { strokes: similarity, patterns: true, ..Default::default() });
    painted.appearance.items.extend(stroke);
    (*painted.appearance).clone()
}

/// Keep the fill and stroke rows of a combined shape.
fn piece_with_rows(shape: &Node) -> Node {
    let mut piece = shape.clone();
    piece.appearance = Appearance { items: shape.appearance.items.clone(), ..Default::default() }.into();
    piece
}

/// Keep the placed fill and stroke of `shape`. If a character stroke is still in text space, place
/// the area it paints as a separate node. Outline's edges are already hairlines in the document.
fn placed_piece(shape: &Node, xf: Affine, stroke_placed: bool) -> (Node, Option<Node>) {
    let mut piece = piece_with_rows(shape);
    if stroke_placed {
        return (piece, None);
    }
    let stroke = shape.path_data().and_then(|path| {
        let in_text = Node::path(shape.id, path.transformed(xf.inverse()), Appearance::default());
        filled_stroke(&in_text, &mut piece.appearance, xf, &|_| Ok::<_, Infallible>(())).unwrap_or_else(|never| match never {})
    });
    let stroke = stroke.map(|mut stroke| {
        stroke.transform(xf, Scaling { strokes: true, patterns: true, ..Default::default() });
        stroke
    });
    (piece, stroke)
}
