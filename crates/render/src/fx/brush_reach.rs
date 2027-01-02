//! Bounds of the brush art that brushed strokes draw, for the exports whose page or crop is the size
//! of their art, for Fit to Artwork Bounds and for Rasterize. [`super::effect_cull_bounds`] measures a
//! brushed stroke by the plain stroke's width.

use std::borrow::Cow;
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{BezPath, FillRule, PathData, PathEl, union_opt};
use vectorcraft_brush::{ART_SCALE, ArtScale, Brush, BrushKind, Room};
use vectorcraft_color::Paint;
use vectorcraft_doc::placed_document::ReadDocument;
use vectorcraft_doc::symbol_overrides::{count_images_around, dynamic_art, shared_art_in_images};
use vectorcraft_doc::{Document, Effect, StrokeLayer, SymbolOverride, TextKind, TextObject};
use vectorcraft_text::TextLayout;

use super::bounds::{
    any_shown_symbol, apply, dots_reach, each_brushed_piece, effect_cull_bounds, effected_path, item_effects, item_raster, node_bezpath, painted_art,
    painted_reach, paints, places, ran, rasterize_stage, repeat_brush_room, shown_symbol_art_holds, spread, staged_reach, stages_art,
    symbol_art_holds, symbol_art_holds_beside, symbol_counts_images, with_own_raster_reach, with_raster_reach,
};
use super::predicates::{has_fx, has_object_fx, keeps_undrawn};
use super::{Affine, AppearanceItem, GeomContext, Node, NodeId, NodeKind, Rect, Shape, SymbolBoxes, effects};

/// Budget for evaluating symbol instances, inline graphics, placed documents and live objects in one measurement.
/// Later placements use cached source brush bounds, and cull bounds grown by the farthest that the
/// brushes in the source can draw. A brush with random values counts at the farthest it can reach, as
/// each placement draws values of its own.
pub(super) const PLACEMENTS: usize = 4096;

/// The bounds of the brush art that the painted brushed strokes of `n` and of the objects in it draw,
/// with the raster effects on that art. The art is made along the path the stroke draws, after its
/// geometry effects. Hidden and fully transparent objects, guides and template layers draw none, but
/// for the template layers that the effects of a group or layer read ([`keeps_undrawn`]). A clip
/// group or clipping layer draws only its clipping path's. Inline graphics are measured by
/// their placed symbol art. Blends, envelopes and repeats are measured by their evaluated art,
/// with cull bounds grown by the brush reach of the source members and of a blend's steps as a
/// fallback when evaluation fails or the budget runs out. An object with a 3D effect gives the bounds of the
/// effect's art. `None` when no brush art is drawn.
pub(crate) fn brush_art_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    brush_art_bounds_each(symbols, |measure| measure(n))
}

/// What `f` returns, given the measure of [`brush_art_bounds`]. The objects it measures count as one
/// measurement: they share the brushes read, the placement budget and the cached source bounds.
/// Everything `f` measures leaves out the room for points ([`crate::brush_fx::without_points`]).
pub(crate) fn brush_art_bounds_each<R>(symbols: &SymbolBoxes, f: impl FnOnce(&dyn Fn(&Node) -> Option<Rect>) -> R) -> R {
    with_brush_art_bounds(symbols, |measure, _, _| f(measure))
}

/// [`brush_art_bounds_each`] with a second function, which takes a path or compound path without effects
/// whose contours are measured next, each once and in order: their brush art gets the random values it
/// has in the whole path. `None` ends that. The third argument is what the measures share.
pub(crate) fn with_brush_art_bounds<R>(
    symbols: &SymbolBoxes,
    f: impl FnOnce(&dyn Fn(&Node) -> Option<Rect>, &dyn Fn(Option<&Node>), BrushWork) -> R,
) -> R {
    let measure = |m: &Measure<'_, '_>| {
        let contours = |of: Option<&Node>| {
            let values = |n: &Node| n.appearance.items.iter().map(|_| Default::default()).collect();
            m.contours.replace(of.and_then(|n| Some((node_bezpath(n)?, values(n)))));
        };
        f(&|n| m.object(n), &contours, BrushWork { left: m.left, brushes: m.brushes })
    };
    crate::brush_fx::without_points(|| measured(symbols, measure))
}

/// What the measures of [`with_brush_art_bounds`] share.
#[derive(Clone, Copy)]
pub(crate) struct BrushWork<'a> {
    /// What is left of the placement budget.
    pub(crate) left: &'a Cell<usize>,
    /// The brushes of the document measured.
    pub(crate) brushes: &'a vectorcraft_brush::BrushLookup,
}

/// Brush bounds of one object with its own placement budget, reusing the document brush lookup.
pub(crate) fn object_brush_bounds(symbols: &SymbolBoxes, brushes: &vectorcraft_brush::BrushLookup, n: &Node, as_clip: bool) -> Option<Rect> {
    crate::brush_fx::without_points(|| {
        measured_with_lookup(symbols, brushes, &Cell::new(PLACEMENTS), None, |m| {
            if as_clip { clip_brush_art_bounds(n, |part| m.object(part)) } else { m.object(n) }
        })
    })
}

/// Brush art of a container's own stroke rows, with a box for each painted member.
pub(crate) fn container_brush_boxes(symbols: &SymbolBoxes, brushes: &vectorcraft_brush::BrushLookup, n: &Node) -> Vec<Rect> {
    fn row_boxes(m: &Measure<'_, '_>, row: &Node, clip: Option<Rect>, boxes: &mut Vec<Rect>) {
        if row.draws_nothing() {
            return;
        }
        if matches!(row.kind, NodeKind::Group { clip: false, .. }) {
            row.children().into_iter().flatten().for_each(|part| row_boxes(m, part, clip, boxes));
        } else if let Some(b) = m.object(row) {
            match clip {
                None => boxes.push(b),
                Some(clip) if b.overlaps(clip) => boxes.push(b.intersect(clip)),
                Some(_) => {}
            }
        }
    }

    if n.draws_nothing() {
        return Vec::new();
    }
    let whole = effects::copies_carry_raster(n)
        || effects::outer_effects(n).iter().any(|e| e.visible && effects::is_raster(&e.id) && !super::bounds::paints_near_each_object(&e.id));
    // Used past the limits below: it leaves room for brush art around every copy that is drawn.
    let cull = || crate::brush_fx::cull_bounds(symbols, n);
    if whole {
        // Copies can carry their own effects, and effects such as Radial Blur read the whole input.
        return crate::bounds::bounds_within_limit_or(symbols, n, crate::bounds::output_bounds, cull).into_iter().collect();
    }
    let mut left = vectorcraft_doc::live::max_generated();
    let make = || {
        let art = effects::drawn_container(Some(symbols.document()), n);
        let used = art.as_ref().map_or(0, Node::count_with_masks);
        (art, used)
    };
    let Some((art, _)) = vectorcraft_doc::live::with_inner_placement_work(&mut left, make) else {
        return cull().into_iter().collect();
    };
    let Some(art) = art else { return Vec::new() };
    let clip = art.clipping_path().and_then(|path| path.clip_box(Some(symbols)));
    if art.clips() && clip.is_none() {
        return Vec::new();
    }
    let mut boxes = Vec::new();
    crate::brush_fx::without_points(|| {
        measured_with_lookup(symbols, brushes, &Cell::new(PLACEMENTS), None, |m| {
            effects::each_own_paint_art(n, &art, &mut |_, row| row_boxes(m, row, clip, &mut boxes));
        });
    });
    // The container's outer effects draw around the art after its clipping path limits it.
    boxes.iter_mut().for_each(|b| *b = with_own_raster_reach(symbols, &art, *b));
    boxes
}

/// A conservative box for procedural brush paint. Effects and brushes with their own artwork can
/// extend beyond the source stroke's reach and use the exact measure.
pub(crate) fn object_brush_cull_bounds(symbols: &SymbolBoxes, brushes: &vectorcraft_brush::BrushLookup, n: &Node, as_clip: bool) -> Option<Rect> {
    let cull = |part: &Node| {
        if part.appearance.items.iter().any(|item| {
            matches!(item, AppearanceItem::Stroke(s) if s.brush.is_some() && paints(item)
                && (s.brush_placement.is_some() || brushes.stroke(symbols.document(), s).is_none_or(|brush| brush.has_art())))
        }) {
            return None;
        }
        let base = super::bounds::path_cull_bounds(symbols, part, || {
            let path = node_bezpath(part)?;
            let b = path.control_box();
            if path.elements().iter().any(|el| matches!(el, PathEl::QuadTo(..) | PathEl::CurveTo(..))) {
                // A brush track can interpolate a curved chord using cubic handles one third
                // of the chord length. The control box's diagonal bounds every chord.
                let room = b.width().hypot(b.height()) / 3.0;
                return Some(b.inflate(room, room));
            }
            Some(b)
        })??;
        let pad = crate::brush_fx::pad(symbols, part);
        // Once reach hits the canvas limit it may have been capped.
        let bounds = base.inflate(pad, pad);
        (pad < vectorcraft_doc::MAX_COORD && bounds.is_finite()).then_some(bounds)
    };
    if as_clip { clip_brush_parts(n).iter().flatten().try_fold(None, |acc, part| Some(union_opt(acc, Some(cull(part)?))))? } else { cull(n) }
}

/// The bounds of the brush art that `clip` paints as the clipping object of a clip group or clipping
/// layer ([`Node::clip_paint`]), `of` giving those of an object. A group's members paint none there.
pub(crate) fn clip_brush_art_bounds(clip: &Node, of: impl Fn(&Node) -> Option<Rect>) -> Option<Rect> {
    clip_brush_parts(clip).iter().flatten().fold(None, |acc, part| union_opt(acc, of(part)))
}

fn clip_brush_parts(clip: &Node) -> [Option<Node>; 2] {
    let paint = clip.clip_paint();
    [paint.background, paint.stroke]
}

/// `n`, shown even where it is hidden, without the raster effects around its whole art
/// ([`effects::outer_effects`]).
pub(super) fn before_raster(n: &Node) -> Node {
    let at = n.appearance.effects.len() - effects::outer_effects(n).len();
    let mut bare = n.clone();
    bare.visible = true;
    let outer = bare.appearance.effects.split_off(at);
    bare.appearance.effects.extend(outer.into_iter().filter(|e| !effects::is_raster(&e.id)));
    bare
}

/// [`brush_art_bounds`] of `n` drawn even where it is hidden, without the reach of the raster
/// effects around its whole art ([`before_raster`]).
pub(super) fn brush_art_bounds_before_raster(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    brush_art_bounds(symbols, &before_raster(n))
}

/// The bounds of the brush art that the painted brushed strokes of path or compound path `n` draw
/// along it, after its geometry effects and each stroke's own, without raster effects.
pub(super) fn path_brush_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    let path = effected_path(symbols.document(), n, &node_bezpath(n)?);
    let mut bare = n.clone();
    bare.appearance.effects.clear();
    bare.appearance.items.iter_mut().for_each(|i| i.effects_mut().clear());
    measured(symbols, |m| m.strokes(n, &bare, &path))
}

/// The limit on objects, anchors and bytes of type for a brushed row in [`each_brushed_stroke`], and
/// the starting limit shared by all brushes in [`each_brushed_stroke_in_art`]. Without a shared limit,
/// pattern brushes make all their pieces along each path until the pieces along the copies of the
/// object use up the limit of the row. Scatter and art brushes make all theirs on unchanged paths
/// other than type while their row has room. With a shared limit, every brush uses that room.
const COPIED_PIECES: usize = 200_000;

/// Calls `f` with each stroke that `n` of `doc` paints with a brush that has art of its own, and the
/// pieces of that art ([`vectorcraft_brush::node_pieces`]), made along the path that the renderer
/// draws the stroke on ([`crate::Renderer`]): the outline of a path as the effects of `n` and of the
/// stroke leave it, the type path and the outlines of the characters of type, the shapes of the
/// members of a group or layer for its own strokes, and the shapes that the effects of an image give
/// its strokes. The strokes of the members of `n` are not among them. A 3D effect draws no brush on
/// its faces, only on the strokes beside a fill or stroke that has the effect.
///
/// `layout` is that of type `n` when the caller has it. `f` also gets where the output draws the stroke
/// against its pieces: [`BrushPlace::Anywhere`] when an effect of `n` other than a geometry effect draws
/// it, the brush places its copies at random along a path that effects change, or a scatter or art brush,
/// whose every copy shows the same art, has more copies than the limit on them. Once a pattern brush has
/// used up that limit, `f` gets the art of each tile that it uses along each further copy of the object
/// once, as drawn [`BrushPlace::Anywhere`]. A transparent piece gives
/// its brush art in a group with zero opacity. Strokes without a width give none. `n` counts as visible,
/// as the output draws the art of a symbol. `brushes` keeps the brushes of `doc` it looks up.
pub fn each_brushed_stroke(
    brushes: &vectorcraft_brush::BrushLookup,
    doc: &Document,
    n: &Node,
    layout: Option<&TextLayout>,
    f: &mut dyn FnMut(&vectorcraft_doc::StrokeLayer, BrushPlace, Vec<Node>),
) {
    brushed_strokes(brushes, doc, n, layout, None, f);
}

/// Where the output draws a brushed stroke, against the pieces of its brush.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrushPlace {
    /// On the pieces.
    OnPieces,
    /// On the pieces and around them, as far as the raster effects of the stroke itself reach
    /// ([`effects::outset`]).
    Around,
    /// Possibly elsewhere, as with a Radial Blur, an SVG filter or Crystallize, which can move a piece or
    /// its colors farther than they reach around all of them.
    Anywhere,
}

/// What is left of the limit on the copies of brushes for the objects in the art that the effects of a
/// group or layer make, which can be many copies of one object.
pub struct BrushRoom(Cell<usize>);

impl Default for BrushRoom {
    fn default() -> Self {
        Self(Cell::new(COPIED_PIECES))
    }
}

/// [`each_brushed_stroke`] for object `n` in the art that geometry or Pathfinder effects around it make.
/// A brush that places its copies at random also draws them [`BrushPlace::Anywhere`]. The objects in
/// that art share `room`, and the pieces of every brush count toward it. When none is left, `f` gets
/// the first copy of a scatter or art brush. When a pattern brush starts with no room or uses up the
/// remaining room, `f` gets the art of each tile that the path uses once, as drawn
/// [`BrushPlace::Anywhere`]. The tile art is transparent when the stroke does not paint.
pub fn each_brushed_stroke_in_art(
    brushes: &vectorcraft_brush::BrushLookup,
    doc: &Document,
    n: &Node,
    layout: Option<&TextLayout>,
    room: &BrushRoom,
    f: &mut dyn FnMut(&vectorcraft_doc::StrokeLayer, BrushPlace, Vec<Node>),
) {
    brushed_strokes(brushes, doc, n, layout, Some(room), f);
}

fn brushed_strokes(
    brushes: &vectorcraft_brush::BrushLookup,
    doc: &Document,
    n: &Node,
    layout: Option<&TextLayout>,
    room: Option<&BrushRoom>,
    f: &mut dyn FnMut(&vectorcraft_doc::StrokeLayer, BrushPlace, Vec<Node>),
) {
    let laid_out = match &n.kind {
        NodeKind::Text(t) => layout.map(|layout| (&**t, layout)),
        _ => None,
    };
    let place = if room.is_some() { Place::Reshaped } else { Place::Kept };
    let mut strokes = BrushedStrokes { brushes, doc, laid_out, part: 0, left: vec![], room, f };
    if n.visible {
        strokes.node(n, place, false, None, true);
    } else {
        let mut shown = n.clone();
        shown.visible = true;
        strokes.node(&shown, place, false, None, true);
    }
}

/// `n` without its effects that draw its art again in place or around it, and how far they draw past that
/// art: a Vector Halftone alone, or the raster effects, color adjustments and Crop Marks of an object that
/// has no other visible effects. The brushes of `n` draw within that distance of those of the object given
/// back. `None` when it has none of these effects, and with a Vector Bevel. `None` as well when another
/// effect reshapes the art, and with a pixel filter, such as a Radial Blur, an SVG filter or Crystallize,
/// which can carry the colors of a piece farther. `bounds` gives where an object paints.
pub fn beneath_effects(n: &Node, bounds: impl FnOnce(&Node) -> Option<Rect>) -> Option<(Node, f64)> {
    use effects::addons::halftone::{HALFTONE, Halftone};
    if effects::has_vector_bevel(n) {
        return None;
    }
    let mut object = n.clone();
    if let Some(halftone) = Halftone::of(n) {
        object.appearance.effects.retain(|e| e.id != HALFTONE);
        return Some((object, halftone.unclipped_dot_reach()));
    }
    let in_place = |e: &Effect| e.id == effects::CROP_MARKS || effects::is_adjustment(&e.id) || effects::is_raster(&e.id);
    let mut shown = n.appearance.effects.iter().filter(|e| e.visible).peekable();
    if shown.peek().is_none() || !shown.all(in_place) {
        return None;
    }
    if effects::raster_effects_of(&n.appearance.effects, n.id.0).iter().any(|fx| matches!(fx, effects::RasterFx::Pixel(_))) {
        return None;
    }
    object.appearance.effects.clear();
    let reach = effects::outset(&n.appearance.effects, bounds(&object).unwrap_or_default(), n.id.0);
    Some((object, reach))
}

/// The art that the Vector Bevel of `n` of `doc` draws, or without one the art that its 3D effect builds,
/// with the brushes that the effect keeps on strokes. `None` without such an effect, and when it draws
/// nothing of its own. The objects made come off `left`, and art that needs more is `None` too.
pub fn kept_brush_art(doc: &Document, n: &Node, left: &mut usize) -> Option<Node> {
    if *left == 0 || !(effects::has_vector_bevel(n) || effects::exports_three_d(n)) {
        return None;
    }
    charged_art(left, || kept_art(doc, n))
}

/// The art that `make` gives, whose objects come off `left`.
fn charged_art(left: &mut usize, make: impl FnOnce() -> Option<Node>) -> Option<Node> {
    let made = || {
        let art = effects::measuring_effects(|| effects::measuring_three_d_members(make));
        let count = art.as_ref().map_or(0, Node::count_with_masks);
        (art, count)
    };
    vectorcraft_doc::live::with_inner_placement_work(left, made)?.0
}

/// [`kept_brush_art`] without a limit on the objects made.
fn kept_art(doc: &Document, n: &Node) -> Option<Node> {
    if effects::has_vector_bevel(n) {
        return effects::vector_bevel_art(doc, n);
    }
    let solids = effects::exports_three_d(n).then(|| effects::three_d_bounds_art_in(Some(doc), n)).flatten()?;
    Some(effects::finish_solids(Some(doc), solids).0)
}

/// The art that blend, envelope, repeat, Intertwine or symbol instance `n` draws, where it draws it, with
/// the brushes on its strokes, for [`each_brushed_stroke_in_art`]. Also that of a placed document which
/// effects reshape. It leaves out the Crop Marks around `n`. The objects made come off `left`. `symbols`:
/// those of the document that holds `n`. `None` for another kind of object, without a brushed stroke in
/// what `n` shows, and when the art needs more than `left`. Also `None` for `n` with a Vector Halftone,
/// and for a live object whose effects are only raster effects or color adjustments
/// ([`beneath_effects`]).
pub fn live_brush_art(symbols: &SymbolBoxes, n: &Node, left: &mut usize) -> Option<Node> {
    let kept = effects::exports_three_d(n) || effects::has_vector_bevel(n);
    let shows_art = match n.kind {
        NodeKind::SymbolInstance { .. } | NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) | NodeKind::Intertwine { .. } => {
            true
        }
        NodeKind::PlacedDocument(_) => kept || effects::has_geometry(&n.appearance.effects),
        _ => false,
    };
    if !shows_art || *left == 0 || effects::addons::halftone::has_halftone(n) || !shows_brushed_stroke(symbols, n) {
        return None;
    }
    let doc = Some(symbols.document());
    let unmarked = effects::has_outer_crop_marks(n).then(|| effects::without_outer_crop_marks(n));
    let n = unmarked.as_ref().unwrap_or(n);
    let has_effects = has_object_fx(n);
    if !has_effects && !matches!(n.kind, NodeKind::SymbolInstance { .. }) {
        return effects::measuring_effects(|| effects::expanded_live_group_charged(doc, n, left)).map(|(art, _)| art);
    }
    // The copy of a symbol's art is counted before it is made. Art that does not fit uses up what is
    // left, so that it is not counted again for each instance.
    if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
        && symbols.symbol(symbol)?.art.count_with_masks() > *left
    {
        *left = 0;
        return None;
    }
    charged_art(left, || {
        if kept {
            return kept_art(symbols.document(), n);
        }
        let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { return effects::reshape(doc, n, None) };
        let art_of = if has_effects { effects::instance_as_drawn } else { effects::instance_as_art };
        symbols.measure_art(symbol, |source| art_of(doc, n, Some(&dynamic_art(source, n))))?
    })
}

/// Whether `n`, an object in it or the art of a symbol that they show has a stroke with a brush, on its
/// own shape or on the type path of type, or is a placed document that can have one.
fn shows_brushed_stroke(symbols: &SymbolBoxes, n: &Node) -> bool {
    let brushed = |c: &Node| {
        let on_type_path = |i: &AppearanceItem| matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some());
        vectorcraft_brush::has_brush(c)
            || file_can_hold_brush(symbols.document(), c)
            || matches!(&c.kind, NodeKind::Text(t) if t.type_path_appearance().is_some_and(|a| a.items.iter().any(on_type_path)))
    };
    let mut found = false;
    n.walk(&mut |c| found = found || brushed(c) || shown_symbol_art_holds(symbols, c, "brushed stroke", &brushed));
    found
}

/// Whether the 3D effect of `n` of `doc`, such as a group, layer, symbol instance, blend, envelope or
/// repeat, draws the art in it as solids, whose faces draw the outlines of its strokes without a brush.
/// False, without building the solids, when no stroke in `n` can have a brush.
pub fn solid_hides_brushes(doc: &Document, n: &Node) -> bool {
    solid_keeps_brushes(doc, n) == Some(false)
}

/// Whether the art that the 3D effect of `n` of `doc` builds holds a brushed stroke, one beside a fill
/// or stroke with the effect. `None` when the effect builds no art, and, without trying to build it, when
/// nothing in `n` can have a brush ([`can_hold_brush`]). A Vector Bevel draws `n` with its brushes, so a
/// 3D effect counts there only when it is listed after the bevel.
pub fn solid_keeps_brushes(doc: &Document, n: &Node) -> Option<bool> {
    if !effects::exports_three_d(n) || !can_hold_brush(&doc.symbol_boxes(), n) {
        return None;
    }
    if effects::has_vector_bevel(n) {
        return solid_keeps_brushes(doc, &beveled_in_solid(doc, n)?);
    }
    let art = effects::three_d_bounds_art_in(Some(doc), n)?;
    let mut brushed = false;
    each_brushed_piece(&art, true, &mut |_, _| brushed = true);
    Some(brushed)
}

/// The art of the Vector Bevel of `n` of `doc`, when a 3D effect listed after the bevel builds a solid
/// from it.
fn beveled_in_solid(doc: &Document, n: &Node) -> Option<Node> {
    effects::vector_bevel_art(doc, n).filter(|art| effects::exports_three_d(art) && !effects::has_vector_bevel(art))
}

/// Whether `n` or an object in it has a brushed stroke, or shows a symbol, whose art can have one: a
/// symbol instance, or type with an inline graphic. A placed document counts when the art of its file
/// can have one. `symbols`: those of the document that holds `n`.
pub fn can_hold_brush(symbols: &SymbolBoxes, n: &Node) -> bool {
    let mut found = false;
    n.walk(&mut |c| found = found || object_can_hold_brush(symbols, c) || file_can_hold_brush(symbols.document(), c));
    found
}

/// [`can_hold_brush`] of `n` itself, without the objects in it and the file of a placed document.
fn object_can_hold_brush(symbols: &SymbolBoxes, n: &Node) -> bool {
    match &n.kind {
        NodeKind::SymbolInstance { .. } => true,
        NodeKind::Text(t) if t.runs.iter().any(|r| r.inline.is_some()) => true,
        _ => vectorcraft_brush::reach(symbols, n) > 0.0,
    }
}

/// Whether `n` is a placed document of `doc` whose file can have a brushed stroke. A document placed in
/// that file counts as having one.
fn file_can_hold_brush(doc: &Document, n: &Node) -> bool {
    let NodeKind::PlacedDocument(p) = &n.kind else { return false };
    let Some(read) = p.art_read(Some(doc)).0 else { return false };
    let symbols = read.doc.symbol_boxes();
    let mut found = false;
    read.art.walk(&mut |c| found = found || matches!(c.kind, NodeKind::PlacedDocument(_)) || object_can_hold_brush(&symbols, c));
    found
}

/// Where the output draws a stroke, against the pieces made for it.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Place {
    /// On the pieces: no effect changes the path.
    Kept,
    /// On the pieces, which follow the path that geometry effects make.
    Reshaped,
    /// On the pieces and around them ([`BrushPlace::Around`]).
    Around,
    /// Possibly elsewhere, as with the shadow of an object or an image of a stroke that is moved.
    Anywhere,
}

impl Place {
    /// The place of a stroke with the effects `list`.
    fn after(list: &[Effect]) -> Self {
        let place = |e: &Effect| if effects::is_geometry(&e.id) { Self::Reshaped } else { Self::Anywhere };
        list.iter().filter(|e| e.visible).map(place).max().unwrap_or(Self::Kept)
    }

    /// The place of a stroke with the effects `list` of its own, on a path that no other effect changes.
    fn after_own(list: &[Effect]) -> Self {
        // A pixel filter can take the colors around a pixel from farther than it paints past the art.
        let carries = |fx: &effects::RasterFx| matches!(fx, effects::RasterFx::Pixel(p) if p.reach(1.0).is_none_or(|reach| reach > 0.0));
        let stays_around = |e: &Effect| effects::is_raster(&e.id) && !effects::raster_effects(std::slice::from_ref(e)).iter().any(carries);
        let mut shown = list.iter().filter(|e| e.visible).skip_while(|e| effects::is_geometry(&e.id)).peekable();
        if shown.peek().is_some() && shown.all(stays_around) { Self::Around } else { Self::after(list) }
    }

    /// The place after the effects of every brushed stroke of `n` and of its type path, and those of a
    /// type path that has one.
    fn after_rows(n: &Node) -> Self {
        let type_path = match &n.kind {
            NodeKind::Text(t) => t.type_path_appearance(),
            _ => None,
        };
        let brushed = |i: &&AppearanceItem| matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some());
        let frame = type_path.filter(|a| a.items.iter().any(|i| brushed(&i)));
        let items = n.appearance.items.iter().chain(frame.into_iter().flat_map(|a| a.items.iter()));
        items.filter(brushed).map(|i| Self::after(i.effects())).fold(frame.map_or(Self::Kept, |a| Self::after(&a.effects)), Self::max)
    }
}

/// Identifies rows that share a copy budget for the same brush.
#[derive(Clone, Copy, PartialEq, Eq)]
struct BrushRow {
    /// The own fill or stroke of a group or layer that the row is part of.
    part: usize,
    index: usize,
    from_source: bool,
    has_effects: bool,
    paints: bool,
}

/// The copies of a brush's art that a row can still give.
struct RowCopies {
    brush: Arc<vectorcraft_brush::Brush>,
    row: BrushRow,
    /// What is left of [`COPIED_PIECES`].
    left: usize,
    /// Whether the art was given as drawing anywhere.
    anywhere: bool,
}

/// The walk of [`each_brushed_stroke`].
struct BrushedStrokes<'a> {
    brushes: &'a vectorcraft_brush::BrushLookup,
    doc: &'a Document,
    /// The type whose layout the caller has, and that layout.
    laid_out: Option<(&'a TextObject, &'a TextLayout)>,
    /// [`BrushRow::part`] of the art walked.
    part: usize,
    left: Vec<RowCopies>,
    /// What is left for the art that the walked object is in.
    room: Option<&'a BrushRoom>,
    f: &'a mut dyn FnMut(&vectorcraft_doc::StrokeLayer, BrushPlace, Vec<Node>),
}

impl BrushedStrokes<'_> {
    /// The strokes of `n`. `place`: what the effects around `n` leave of its place. `budgeted`: `n` can
    /// be one of many copies. With `source`, `n` is art made of that object.
    fn node(&mut self, n: &Node, place: Place, budgeted: bool, source: Option<&Node>, paints: bool) {
        let type_path = match &n.kind {
            NodeKind::Text(t) => t.type_path_appearance(),
            _ => None,
        };
        let brushed = self.draws_art(&n.appearance.items) || type_path.is_some_and(|a| self.draws_art(&a.items));
        if !brushed && !effects::has_painted_effects(n) {
            return;
        }
        // An object in perspective draws on its plane, not where its path is.
        let on_plane = if n.projection().is_some() { Place::Anywhere } else { Place::Kept };
        let place = place.max(on_plane).max(Place::after(&n.appearance.effects));
        let paints = paints && n.opacity > 0.0;
        if self.three_d(n, place, source, paints) {
            return;
        }
        let container = matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. });
        if !container && !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Text(_) | NodeKind::Image(_)) {
            return;
        }
        // The image of a Rasterize effect is made of the art before the Transform effects that place it.
        if let Some(group) = effects::placed_image_group(n) {
            if container {
                // The strokes are those of the group or layer that the image is made of.
                if let Some([image]) = group.children().map(|c| &c[..]) {
                    self.node(image, place, budgeted, source, paints);
                }
                return;
            }
            return each_brushed_piece(&group, paints, &mut |piece, paints| self.node(piece, place, budgeted, source, paints));
        }
        if let Some((stage, _)) = rasterize_stage(self.doc, n) {
            return self.node(&stage, place, budgeted, source, paints);
        }
        if container {
            return self.container(n, place, paints);
        }
        if matches!(n.kind, NodeKind::Text(_) | NodeKind::Image(_)) {
            return self.type_or_image(n, place, budgeted, source, paints);
        }
        if effects::has_transform_art(n)
            && let Some(art) = effects::reshape(Some(self.doc), n, None)
        {
            let original_path = (place == Place::Kept).then(|| node_bezpath(n)).flatten();
            let moved = place.max(Place::Reshaped).max(Place::after_rows(n));
            return each_brushed_piece(&art, paints, &mut |piece, paints| {
                let same_path = original_path.as_ref().is_some_and(|path| node_bezpath(piece).as_ref() == Some(path));
                self.strokes(piece, if same_path { place } else { moved }, Some(source.unwrap_or(n)), true, paints, None);
            });
        }
        self.strokes(n, place, source, budgeted, paints, None);
    }

    /// Whether one of `items` paints with a brush that has art of its own.
    fn draws_art(&self, items: &[AppearanceItem]) -> bool {
        items
            .iter()
            .filter(|i| paints(i))
            .any(|i| matches!(i, AppearanceItem::Stroke(s) if s.width > 0.0 && self.brushes.stroke(self.doc, s).is_some_and(|brush| brush.has_art())))
    }

    /// The strokes of `n` in the art of its 3D effect. False when it has none, or one that builds
    /// nothing: the effect then draws nothing of its own. Also false with a Vector Bevel listed after the
    /// 3D effect, which draws the strokes of `n` on its path.
    fn three_d(&mut self, n: &Node, place: Place, source: Option<&Node>, paints: bool) -> bool {
        if !effects::has_revolve(n) && !effects::has_solid(n) {
            return false;
        }
        if effects::has_vector_bevel(n) {
            let art = beveled_in_solid(self.doc, n);
            return art.is_some_and(|art| self.three_d(&art, place, Some(source.unwrap_or(n)), paints));
        }
        let Some(art) = effects::three_d_bounds_art_in(Some(self.doc), n) else { return false };
        let mut brushed = false;
        each_brushed_piece(&art, true, &mut |_, _| brushed = true);
        if brushed {
            let (art, _) = effects::finish_solids(Some(self.doc), art);
            let original_path = (place == Place::Kept).then(|| node_bezpath(n)).flatten();
            each_brushed_piece(&art, paints, &mut |piece, paints| {
                let same_path = original_path.as_ref().is_some_and(|path| node_bezpath(piece).as_ref() == Some(path));
                let place = if same_path { place } else { Place::Anywhere };
                self.node(piece, place, true, Some(source.unwrap_or(n)), paints);
            });
        }
        true
    }

    /// The own strokes of group or layer `n`, on the shapes of its members.
    fn container(&mut self, n: &Node, place: Place, paints: bool) {
        let Some(art) = effects::evaluate_container(Some(self.doc), n) else { return };
        effects::each_own_paint_art_in(Some(self.doc), n, &art, &mut |row, art| {
            self.part = row;
            each_brushed_piece(art, paints, &mut |piece, paints| self.node(piece, place, true, None, paints));
        });
    }

    /// The strokes of type `n`, on its type path and on the outlines of its characters, or of image
    /// `n`, on the shapes that its effects give them.
    fn type_or_image(&mut self, n: &Node, place: Place, budgeted: bool, source: Option<&Node>, paints: bool) {
        if let Some(art) = effects::reshape(Some(self.doc), n, None) {
            let place = place.max(Place::Reshaped).max(Place::after_rows(n));
            return each_brushed_piece(&art, paints, &mut |piece, paints| self.node(piece, place, true, Some(source.unwrap_or(n)), paints));
        }
        let NodeKind::Text(t) = &n.kind else { return };
        if let Some(path) = n.type_path_shape() {
            self.node(&path, place, budgeted, None, paints);
        }
        if self.draws_art(&n.appearance.items) {
            // The characters around inline graphics take the room that the symbols have now.
            let t = &*self.doc.inline_resolved(t);
            let geom = match self.laid_out {
                Some((of, layout)) if std::ptr::eq(of, t) || of == t => crate::text_geom::laid_out_geom(t, layout),
                _ => crate::text_geom::text_geom(t),
            };
            let mut outlines = geom.stroke(None).into_owned();
            outlines.apply_affine(t.xf);
            self.strokes(n, place, source, budgeted, paints, Some(outlines));
        }
    }

    /// The strokes of path or compound path `n`, or those of type `n` along the `outlines` of its
    /// characters. With `source`, `n` is a piece made of that object.
    fn strokes(&mut self, n: &Node, place: Place, source: Option<&Node>, budgeted: bool, piece_paints: bool, outlines: Option<BezPath>) {
        let place = place.max(Place::after(&n.appearance.effects));
        let ctx = GeomContext { doc: Some(self.doc), ..GeomContext::of(n) };
        let is_type = outlines.is_some();
        let mut path = outlines;
        for (index, item) in n.appearance.items.iter().enumerate() {
            let AppearanceItem::Stroke(stroke) = item else { continue };
            if !paints(item) || stroke.width <= 0.0 {
                continue;
            }
            let Some(brush) = self.brushes.stroke(self.doc, stroke).filter(|b| b.has_art()) else { continue };
            let same_art = !matches!(brush.kind, BrushKind::Pattern(_));
            let row = self.row(n, (index, item), source, piece_paints && stroke.opacity > 0.0);
            // Effects that reshape a stroke of type make other art of the type.
            let own_effects: &[Effect] = if is_type { &[] } else { &stroke.effects };
            let changed = row.has_effects || source.is_some_and(|source| !source.appearance.items.contains(item));
            let place = if changed {
                // A piece of `source` need not carry the effects that draw it.
                let rows = source.map_or(Place::Kept, Place::after_rows);
                let own = if place == Place::Kept { Place::after_own(item.effects()) } else { Place::after(item.effects()) };
                place.max(Place::Reshaped).max(own).max(rows)
            } else {
                place
            };
            let at = self.left.iter().position(|r| Arc::ptr_eq(&r.brush, &brush) && r.row == row).unwrap_or_else(|| {
                self.left.push(RowCopies { brush, row, left: COPIED_PIECES, anywhere: false });
                self.left.len() - 1
            });
            let copies = &mut self.left[at];
            copies.left = self.room.map_or(copies.left, |room| room.0.get().min(copies.left));
            if budgeted && same_art && copies.left == 0 && copies.anywhere {
                continue;
            }
            if path.is_none() {
                path = node_bezpath(n).map(|path| effected_path(self.doc, n, &path));
            }
            let Some(path) = &path else { return };
            let path = reshaped(own_effects, path, &ctx.item(item));
            if !same_art && copies.left == 0 && (budgeted || self.room.is_some()) {
                self.give_tiles(stroke, &path, row.paints);
                continue;
            }
            // Pattern brushes make all their pieces along a path without a shared limit. Scatter and art
            // brushes make all their pieces on unchanged paths other than type while the row has room.
            let whole = !same_art && self.room.is_none() || same_art && !is_type && place == Place::Kept && copies.left > 0;
            let most = if whole { usize::MAX } else { copies.left.max(1) };
            let mut room = most;
            let Some(pieces) = self.brushes.pieces_along(self.doc, &path, stroke, &mut room) else { continue };
            copies.left = copies.left.saturating_sub(most - room);
            if let Some(shared) = self.room {
                shared.0.set(shared.0.get().saturating_sub(most - room));
                if !same_art && room == 0 {
                    self.give_tiles(stroke, &path, row.paints);
                    continue;
                }
            }
            let drawn = match place {
                _ if room == 0 => BrushPlace::Anywhere,
                Place::Kept => BrushPlace::OnPieces,
                Place::Reshaped | Place::Around if self.brushes.places_at_random(self.doc, stroke) => BrushPlace::Anywhere,
                Place::Reshaped => BrushPlace::OnPieces,
                Place::Around => BrushPlace::Around,
                Place::Anywhere => BrushPlace::Anywhere,
            };
            copies.anywhere |= drawn == BrushPlace::Anywhere && !pieces.is_empty();
            self.give_art(stroke, drawn, pieces, piece_paints);
        }
    }

    /// Gives each tile that the pattern brush of `stroke` uses along `path` once, for a brush whose pieces
    /// do not fit in the limit.
    fn give_tiles(&mut self, stroke: &StrokeLayer, path: &BezPath, paints: bool) {
        if let Some(tiles) = self.brushes.tiles_along(self.doc, path, stroke) {
            self.give_art(stroke, BrushPlace::Anywhere, tiles, paints);
        }
    }

    fn give_art(&mut self, stroke: &vectorcraft_doc::StrokeLayer, place: BrushPlace, pieces: Vec<Node>, paints: bool) {
        (self.f)(stroke, place, if paints { pieces } else { vec![transparent(pieces)] });
    }

    /// The row of `item`, the fill or stroke at `index` of `n`, a piece made of `source`.
    fn row(&self, n: &Node, (index, item): (usize, &AppearanceItem), source: Option<&Node>, paints: bool) -> BrushRow {
        let split = source.filter(|source| n.appearance.items.len() != source.appearance.items.len());
        let original = split.and_then(|source| {
            let mut matches = source.appearance.items.iter().enumerate().filter(|(_, i)| *i == item);
            let (index, _) = matches.next()?;
            matches.next().is_none().then_some(index)
        });
        BrushRow {
            part: self.part,
            index: original.unwrap_or(index),
            from_source: split.is_none() || original.is_some(),
            has_effects: item.effects().iter().any(|e| e.visible),
            paints,
        }
    }
}

/// `path` as the geometry effects in `list` leave it ([`apply`]).
fn reshaped<'p>(list: &[Effect], path: &'p BezPath, ctx: &GeomContext) -> Cow<'p, BezPath> {
    if effects::has_geometry(list) { Cow::Owned(apply(list, path, ctx)) } else { Cow::Borrowed(path) }
}

/// `pieces` in a group with zero opacity.
fn transparent(pieces: Vec<Node>) -> Node {
    let mut group = Node::group(NodeId(0), pieces.into_iter().map(Arc::new).collect());
    group.opacity = 0.0;
    group.isolate = true;
    group
}

/// [`brush_art_bounds`] of `n`, with its placements and live objects and the objects made for them taken
/// from `left`. `None` when some of its brush art is estimated instead of made: past `left`, or where a
/// live object is not evaluated. `brushes` looks up the brushes of the document of `symbols`.
pub(super) fn made_brush_art_bounds_with(
    symbols: &SymbolBoxes,
    brushes: &vectorcraft_brush::BrushLookup,
    n: &Node,
    left: &Cell<usize>,
) -> Option<Option<Rect>> {
    let estimated = Cell::new(false);
    let b = measured_with_lookup(symbols, brushes, left, Some(&estimated), |m| m.object(n));
    (!estimated.get()).then_some(b)
}

/// [`made_brush_art_bounds_with`] a new brush lookup.
#[cfg(test)]
pub(crate) fn made_brush_art_bounds(symbols: &SymbolBoxes, n: &Node, left: &Cell<usize>) -> Option<Option<Rect>> {
    made_brush_art_bounds_with(symbols, &Default::default(), n, left)
}

/// The outline, to fill non-zero, of what the first stroke of path or compound path `n` paints along
/// its geometry with the object's geometry effects: the area of its brush art ([`pieces_outline`]) or,
/// without a brush or when the art paints nothing, the outline of its line and arrowheads. `None`
/// without a stroke.
pub(super) fn stroke_outline(symbols: &SymbolBoxes, n: &Node) -> Option<(BezPath, FillRule)> {
    let doc = symbols.document();
    let st = n.appearance.items.iter().find_map(|i| if let AppearanceItem::Stroke(st) = i { Some(st) } else { None })?;
    let path = effected_path(doc, n, &node_bezpath(n)?);
    let brushed = measured(symbols, |m| {
        let brush = m.brushes.stroke(doc, st)?;
        let pieces = vectorcraft_brush::without_counting_cuts(|| vectorcraft_brush::stroke_pieces(doc, &brush, &path, st));
        Some(pieces_outline(symbols, &pieces, pieces_bounds(symbols, &pieces)?, false).0)
    });
    let outline = brushed.unwrap_or_else(|| {
        let width = effects::stroke::aligned_width(st, effects::stroke::is_closed(&path));
        crate::stroke::painted_outline(&path, GeomContext::of(n).rule, st, width, effects::stroke::OUTLINE_TOL)
    });
    Some((outline, FillRule::NonZero))
}

/// The brush art bounds of objects by their address, `None` for one that is not measured yet.
type LiveBrushArt = BTreeMap<*const Node, Option<Option<Rect>>>;

thread_local! {
    /// The objects of the measure under way whose brush art [`keep_live_brush_art`] keeps. Empty outside
    /// [`keeping_live_brush_art`].
    static LIVE_BRUSH_ART: RefCell<LiveBrushArt> = const { RefCell::new(BTreeMap::new()) };
}

/// What `measure` returns, with the brush art of the blends, envelopes, repeats and objects with effects in
/// `objects` made once for both parts of an output's bounds: the bounds of what the objects draw
/// ([`super::export_cull_bounds`]), measured first, and those of all their brush art
/// ([`brush_art_bounds_each`]). Only objects reached through plain groups and layers count, as both parts
/// measure those where they lie in the document.
pub(crate) fn keeping_live_brush_art<'n, T>(objects: impl IntoIterator<Item = &'n Node>, measure: impl FnOnce() -> T) -> T {
    fn list(n: &Node, art: &mut LiveBrushArt) {
        if !n.visible || n.opacity <= 0.0 || n.is_guide() || n.is_template() {
            return;
        }
        if holds_plain_members(n) {
            if !n.clips() {
                n.children().into_iter().flatten().for_each(|c| list(c, art));
            }
        } else if super::bounds::draws_as_live(n) {
            art.insert(std::ptr::from_ref(n), None);
        }
    }

    struct Around(LiveBrushArt);
    impl Drop for Around {
        fn drop(&mut self) {
            LIVE_BRUSH_ART.set(std::mem::take(&mut self.0));
        }
    }
    let mut art = LiveBrushArt::new();
    objects.into_iter().for_each(|n| list(n, &mut art));
    // The objects outlive `measure`, so nothing made in it has one of their addresses.
    let _around = Around(LIVE_BRUSH_ART.replace(art));
    measure()
}

/// Keeps `art`, the bounds of all the brush art of `n`, when [`keeping_live_brush_art`] lists `n`.
pub(super) fn keep_live_brush_art(n: &Node, art: Option<Rect>) {
    LIVE_BRUSH_ART.with_borrow_mut(|kept| {
        if let Some(slot) = kept.get_mut(&std::ptr::from_ref(n)) {
            *slot = Some(art);
        }
    });
}

/// What `measure` returns, which measures `drawn`, a copy of `n` without the hidden objects, guides and
/// template layers in it, or `n` itself. The brush art of the two is the same, so what [`keep_live_brush_art`]
/// keeps for the copy goes to `n` when [`keeping_live_brush_art`] lists `n`. The copy is listed only while
/// `measure` runs, so no address of a dropped copy stays in the list.
pub(crate) fn keeping_brush_art_for<T>(n: &Node, drawn: &Node, measure: impl FnOnce() -> T) -> T {
    /// Takes the copy off the list when dropped, and gives its brush art to the object it stands for.
    struct StandIn {
        of: *const Node,
        copy: *const Node,
    }
    impl Drop for StandIn {
        fn drop(&mut self) {
            LIVE_BRUSH_ART.with_borrow_mut(|kept| {
                if let Some(art) = kept.remove(&self.copy).flatten() {
                    kept.insert(self.of, Some(art));
                }
            });
        }
    }

    let (of, copy) = (std::ptr::from_ref(n), std::ptr::from_ref(drawn));
    let listed = of != copy && LIVE_BRUSH_ART.with_borrow(|kept| kept.contains_key(&of));
    let _stand_in = listed.then(|| {
        LIVE_BRUSH_ART.with_borrow_mut(|kept| kept.insert(copy, None));
        StandIn { of, copy }
    });
    measure()
}

/// Is `n` a group or layer without effects, whose brush art is that of its members?
fn holds_plain_members(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) && !has_object_fx(n) && !effects::has_pathfinder(n)
}

#[cfg(test)]
thread_local! {
    /// How many times [`Measure::live`] has measured an object on this thread.
    pub(crate) static LIVE_OBJECTS_MEASURED: Cell<usize> = const { Cell::new(0) };
}

/// What `f` measures with a new [`Measure`] of the document of `symbols`.
fn measured<'d, R>(symbols: &SymbolBoxes<'d>, f: impl FnOnce(&Measure<'_, 'd>) -> R) -> R {
    measured_with(symbols, &Cell::new(PLACEMENTS), None, f)
}

/// [`measured`] with the budget `left`, and with `estimated` for a measure of made brush art only
/// ([`Measure::estimated`]).
fn measured_with<'d, R>(symbols: &SymbolBoxes<'d>, left: &Cell<usize>, estimated: Option<&Cell<bool>>, f: impl FnOnce(&Measure<'_, 'd>) -> R) -> R {
    measured_with_lookup(symbols, &Default::default(), left, estimated, f)
}

fn measured_with_lookup<'d, R>(
    symbols: &SymbolBoxes<'d>,
    brushes: &vectorcraft_brush::BrushLookup,
    left: &Cell<usize>,
    estimated: Option<&Cell<bool>>,
    f: impl FnOnce(&Measure<'_, 'd>) -> R,
) -> R {
    f(&Measure {
        symbols,
        brushes,
        brush_effects: Default::default(),
        left,
        estimated,
        reach: Default::default(),
        depth: 0,
        mounted: false,
        inline_depth: Cell::new(0),
        in_step: Cell::new(false),
        nested_blends: Cell::new(PLACEMENTS),
        symbol_brushes: Default::default(),
        file_brushes: &RefCell::new(HashMap::new()),
        contours: Default::default(),
    })
}

struct SymbolBrushBounds {
    inline_depth: u32,
    /// Whether the template layers in the art count ([`reads_templates`]).
    templates: bool,
    /// The counts of surrounding placed images ([`images_around`]), or the default when they do not affect image placement.
    images_around: (usize, usize),
    changes: Vec<SymbolOverride>,
    plate_strokes: Option<Box<[Option<Paint>]>>,
    bounds: Option<Rect>,
    reach: Reach,
}

/// The file's document and art, the depths of placed files and inline graphics, and the images around the
/// placed document ([`images_around`]).
type FileBrushKey = (*const Document, *const Node, usize, u32, (usize, usize));
type BrushMeasurement = (Option<Rect>, Reach);

/// How far the brush art measured can paint past the paths it follows, apart for the art that a
/// symbol instance scales in different ways.
#[derive(Clone, Copy, Debug, Default)]
struct Reach {
    /// The art of strokes that keep their weights in an instance.
    strokes: Room,
    /// The art of strokes in inline graphics, whose weights scale with the instance.
    inlines: Room,
    /// The art that scales with the instance as a picture does: the art in placed files, and brush
    /// art with effects of its own.
    whole: f64,
}

impl Reach {
    fn max(self, other: Reach) -> Reach {
        Reach { strokes: self.strokes.max(other.strokes), inlines: self.inlines.max(other.inlines), whole: self.whole.max(other.whole) }
    }

    /// The farthest any of the art can paint.
    fn past(self) -> f64 {
        self.strokes.past().max(self.inlines.past()).max(self.whole)
    }

    /// The reach of art in the symbol named `symbol` once its instance `n` places it by `xf`. `inline`
    /// is what an inline graphic scales the strokes in its art by, `None` for a symbol instance; type
    /// can be turned by any angle, which takes the art of those strokes up to √2 times as far.
    fn placed(self, symbols: &SymbolBoxes, n: &Node, (symbol, xf): (&str, Affine), inline: Option<f64>) -> Reach {
        let (weight, scale) = (n.art_stroke_scale(), geometric_scale(xf));
        let most = weight.max(scale).max(inline.map_or(0.0, |s| s * std::f64::consts::SQRT_2));
        let scaled = |room: Room| room.placed_at(symbols, n, (symbol, xf), most);
        let whole = self.whole * most;
        if inline.is_some() {
            return Reach { strokes: Room::default(), inlines: scaled(self.strokes.max(self.inlines)), whole };
        }
        Reach { strokes: self.strokes.placed_at(symbols, n, (symbol, xf), weight), inlines: scaled(self.inlines), whole }
    }

    /// The reach of art in a live object whose copies are up to `stretch` times as large and turned
    /// by any angle, which takes art up to √2 times as far along an axis. The copies keep the
    /// weights of their strokes. `keeps_turns`: as [`Room::scaled`] takes it, for art that has
    /// corners.
    fn copied(self, stretch: f64, keeps_turns: bool) -> Reach {
        let turned = std::f64::consts::SQRT_2;
        let scaled = |room: Room, weight: f64| room.scaled(turned * weight, stretch, keeps_turns || !room.has_corners());
        Reach { strokes: scaled(self.strokes, 1.0), inlines: scaled(self.inlines, stretch), whole: self.whole * turned * stretch }
    }

    /// The reach of art in an image placed `scale` times as large.
    fn enlarged(self, scale: f64) -> Reach {
        let scaled = |room: Room| room.scaled(scale, 1.0, true);
        Reach { strokes: scaled(self.strokes), inlines: scaled(self.inlines), whole: self.whole * scale }
    }
}

// The retained read keeps both source addresses valid for the lifetime of the cache.
type FileBrushes = RefCell<HashMap<FileBrushKey, (Arc<ReadDocument>, BrushMeasurement)>>;

struct Measure<'a, 'd> {
    symbols: &'a SymbolBoxes<'d>,
    /// The brushes of the document `symbols` measures.
    brushes: &'a vectorcraft_brush::BrushLookup,
    /// [`Self::effects_past`] of the art of each brush in `brushes`, which keeps the brushes alive.
    brush_effects: RefCell<HashMap<*const Brush, f64>>,
    /// The remaining budget for evaluating placements and live art.
    left: &'a Cell<usize>,
    /// In a measure of made brush art only ([`made_brush_art_bounds_with`]): set when an estimate stands in
    /// for some of it.
    estimated: Option<&'a Cell<bool>>,
    /// The farthest the brushes measured can draw past the paths they follow.
    reach: Cell<Reach>,
    /// How many placed documents the measured art is in.
    depth: usize,
    /// Whether the document of `symbols` holds the resources of its placed files
    /// ([`Self::with_placed_resources`]).
    mounted: bool,
    /// How many inline graphics enclose the measured art.
    inline_depth: Cell<u32>,
    /// Whether the measured art is a step of a blend.
    in_step: Cell<bool>,
    /// The remaining blends inside steps whose painted keys count.
    nested_blends: Cell<usize>,
    /// Source brush bounds and reach, one per symbol and set of appearance changes in this document.
    symbol_brushes: RefCell<HashMap<String, Vec<SymbolBrushBounds>>>,
    /// Source brush bounds and reach of placed files, shared across documents at each placed document and inline nesting depth.
    file_brushes: &'a FileBrushes,
    /// The whole path of the contours measured one by one, and the random values of each of its
    /// appearance items so far.
    contours: RefCell<Option<(BezPath, Vec<vectorcraft_brush::ContourValues>)>>,
}

impl Measure<'_, '_> {
    fn object(&self, n: &Node) -> Option<Rect> {
        if self.has_estimate() {
            return None;
        }
        if !n.visible || n.opacity <= 0.0 || n.is_guide() || n.is_template() {
            return None;
        }
        let doc = self.symbols.document();
        // Plain groups and layers are looked into; everything below evaluates art to measure it.
        if holds_plain_members(n) {
            return self.members(n);
        }
        if let Some(art) = LIVE_BRUSH_ART.with_borrow(|kept| kept.get(&std::ptr::from_ref(n)).copied().flatten()) {
            return art;
        }
        if !self.may_draw_brush(n) {
            return None;
        }
        // The effects of `n` read the art of the template layers in it, which counts as other art does.
        if reads_templates(n) && holds_shown_template(n) {
            let mut shown = n.clone();
            show_templates(&mut shown);
            return self.object(&shown);
        }
        if let Some(b) = self.with_placed_resources(n) {
            return b;
        }
        if let Some(art) = effects::crop_marks_art(Some(doc), n) {
            return self.object(&art);
        }
        if effects::addons::halftone::has_halftone(n) {
            let reach = dots_reach(self.symbols, n);
            return self.object(&effects::addons::halftone::split(n).0).map(|b| b.inflate(reach, reach));
        }
        if effects::has_revolve(n) || effects::has_solid(n) {
            // The art of the 3D effect, with the copies its later Transform effects make, comes out of
            // the budget. Without 3D art, the effects draw what they do for other objects.
            if self.estimated.is_some() {
                self.made(|| {
                    let art = effects::three_d_bounds_art_in(Some(doc), n).map(|art| effects::finish_solids(Some(doc), art).0);
                    art.or_else(|| effects::reshape(Some(doc), n, None)).or_else(|| effects::evaluate_container(Some(doc), n))
                })?;
            }
            // This measures that art, the brush art of its strokes included.
            return painted_reach(self.symbols, n);
        }
        let live = matches!(n.kind, NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_));
        if live || effects::has_container_appearance(n) {
            // A group, layer or live object whose image its Transform effects place is measured in those
            // places, which are found from its evaluated art.
            if stages_art(n) {
                if let Some(group) = effects::placed_image_group(n) {
                    return self.art(&group);
                }
                if effects::rasterize_stage(n).is_some()
                    && let Some((stage, maps)) = self.made_counting(|| rasterize_stage(doc, n), |(stage, _)| stage.count_with_masks())?
                {
                    return self.staged(&stage, &maps);
                }
            }
            return if live { self.live(n) } else { self.container(n) };
        }
        self.painted_object(n)
    }

    /// [`Self::object`] of `n` other than a blend, an envelope, a repeat, or a group or layer with an
    /// appearance of its own that places no image: measured by the art its effects make, or by its own
    /// strokes and members.
    fn painted_object(&self, n: &Node) -> Option<Rect> {
        let doc = self.symbols.document();
        // Copies that carry raster effects are measured below, each with its own.
        if effects::has_painted_effects(n)
            && !effects::copies_carry_raster(n)
            && let Some(art) = self.made(|| painted_art(self.symbols, n))?
        {
            // `art` carries the raster effects of `n`, which `with_raster_reach` adds once.
            let b = art.children().into_iter().flatten().fold(None, |acc, c| union_opt(acc, self.pieces(c)));
            return b.map(|b| with_raster_reach(self.symbols, n, b));
        }
        // Raster effects after the Transform effects that place a Rasterize image reach past what is
        // placed.
        if let Some(group) = effects::placed_image_group(n) {
            return self.art(&group);
        }
        if let Some((stage, maps)) = rasterize_stage(doc, n) {
            return self.staged(&stage, &maps);
        }
        if has_object_fx(n)
            && !matches!(n.kind, NodeKind::SymbolInstance { .. })
            && let Some(art) = self.made(|| effects::reshape(Some(doc), n, None))?
        {
            return self.art(&art);
        }
        match &n.kind {
            NodeKind::Path { .. } | NodeKind::Compound { .. } => {
                let ran = ran(doc, n);
                let b = self.strokes(n, &ran, &effected_path(doc, n, &node_bezpath(n)?))?;
                Some(spread(self.symbols, &effects::raster_effects_of(&ran.appearance.effects, n.id.0), b))
            }
            NodeKind::Text(t) => {
                // The type path is painted below the characters, and type's own strokes along the
                // glyphs' outlines.
                let below = n.type_path_shape().and_then(|shape| self.object(&shape));
                if self.has_estimate() {
                    return None;
                }
                let own = vectorcraft_brush::has_brush(n)
                    .then(|| {
                        let mut path = crate::text_geom::text_geom(t).stroke(None).into_owned();
                        path.apply_affine(t.xf);
                        self.strokes(n, n, &path)
                    })
                    .flatten();
                let inlines = self.inlines(n, t);
                union_opt(union_opt(below, own), inlines).map(|b| with_own_raster_reach(self.symbols, n, b))
            }
            NodeKind::Group { .. } | NodeKind::Layer { .. } => {
                // A Pathfinder effect draws its result, in a clipping layer without the clip.
                let count = |items: &Vec<Arc<Node>>| {
                    let retained: HashSet<*const Node> = n.children().into_iter().flatten().map(Arc::as_ptr).collect();
                    items.iter().filter(|c| !retained.contains(&Arc::as_ptr(c))).map(|c| c.count_with_masks()).sum::<usize>()
                };
                let items = self.made_counting(|| crate::bounds::container_result_members(doc, n), count)??;
                items.iter().fold(None, |acc, c| union_opt(acc, self.object(c)))
            }
            NodeKind::Intertwine { children } => children.iter().fold(None, |acc, c| union_opt(acc, self.object(c))),
            NodeKind::SymbolInstance { symbol, xf } => self.symbol_instance(n, symbol, *xf, None),
            NodeKind::PlacedDocument(p) => {
                if self.depth >= vectorcraft_doc::placed_document::MAX_DEPTH {
                    return None;
                }
                let read = p.art_read(Some(doc)).0?;
                let place = p.art_xf(read.frame)?;
                let exact = self.take_placement();
                if self.has_estimate() {
                    return None;
                }
                let (b, reach) = if exact {
                    self.file_brush_bounds(n, &read)
                } else {
                    let key = (Arc::as_ptr(&read.doc), Arc::as_ptr(&read.art), self.depth, self.inline_depth.get(), images_around(n));
                    let cached = self.file_brushes.borrow().get(&key).map(|(_, b)| *b);
                    if let Some(b) = cached {
                        b
                    } else {
                        let b = self.file_brush_bounds(n, &read);
                        self.file_brushes.borrow_mut().insert(key, (read, b));
                        b
                    }
                };
                // The file's art is drawn once and then placed, so all of its reach scales alike.
                self.record(Reach { whole: reach.past() * geometric_scale(place), ..Default::default() });
                let b = b.map(|b| with_own_raster_reach(self.symbols, n, place.transform_rect_bbox(b)));
                if exact || b.is_none() { b } else { union_opt(crate::brush_fx::cull_bounds(self.symbols, n), b) }
            }
            _ => None,
        }
    }

    /// The brush art of `stage`, the object a Rasterize image is made of, as `maps` place the image
    /// ([`rasterize_stage`]). They enlarge the brush art with it.
    fn staged(&self, stage: &Node, maps: &[Affine]) -> Option<Rect> {
        let previous = self.reach.take();
        let b = self.object(stage);
        let scale = maps.iter().filter(|m| places(**m)).map(|m| geometric_scale(*m)).fold(0.0, f64::max);
        let reach = self.reach.replace(previous);
        self.record(reach.enlarged(scale));
        staged_reach(maps, b?)
    }

    /// [`Self::object`] of `n`, a blend, envelope or repeat: the brush art of its evaluated art, or an
    /// estimate from its source members and a blend's steps where that art is not made.
    fn live(&self, n: &Node) -> Option<Rect> {
        #[cfg(test)]
        LIVE_OBJECTS_MEASURED.set(LIVE_OBJECTS_MEASURED.get() + 1);
        let doc = self.symbols.document();
        if self.take_placement() {
            if has_object_fx(n)
                && let Some(art) = self.made(|| effects::reshape(Some(doc), n, None))?
            {
                return self.art(&art);
            }
            let mut left = self.left.get();
            let art = effects::expanded_live_group_charged(Some(doc), n, &mut left);
            self.left.set(left);
            if let Some((art, _)) = art {
                let b = if has_object_fx(&art) { self.object(&art) } else { self.art(&art) };
                return b.map(|b| with_own_raster_reach(self.symbols, n, b));
            }
        }
        if self.has_estimate() {
            return None;
        }
        let previous = self.reach.take();
        let drawn = Cell::new(false);
        let source = |n: &Node| drawn.set(self.object(n).is_some() || drawn.get());
        // The steps of a blend can draw brush art that its keys do not, or draw it wider: a step
        // takes the brush of the nearer key, and its opacity, stroke weight and shape lie between
        // those of both keys. A step copies the blends in its keys: painted keys count in the first
        // `PLACEMENTS` blends met inside steps, as each level of nested blends multiplies the steps.
        if let NodeKind::Blend { children, spec } = &n.kind {
            let in_step = self.in_step.replace(true);
            let undrawn = |n: &Node| {
                let faint = |i: &AppearanceItem| matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some() && (s.opacity <= 0.0 || s.width <= 0.0));
                !n.visible || n.opacity <= 0.0 || n.appearance.items.iter().any(faint)
            };
            let left = self.nested_blends.get();
            if in_step {
                self.nested_blends.set(left.saturating_sub(1));
            }
            let painted = |n: &Node| {
                (!in_step || left > 0)
                    && (vectorcraft_brush::has_brush(n) || effects::has_painted_effects(n) || n.children().is_none() && self.may_draw_brush(n))
            };
            vectorcraft_doc::blend::blend_steps_from_undrawn(children, spec, undrawn, painted, |step| source(&step));
            // Few steps between painted keys are made, and an inline graphic can fit in another one only.
            if !in_step || left > 0 {
                children.iter().filter_map(|c| showing_every_inline(c)).for_each(|c| source(&c));
            }
            self.in_step.set(in_step);
        }
        for c in n.children().into_iter().flatten() {
            source(c);
        }
        // The copies draw brush art, also when that of the source stays in the boxes of its paths.
        if drawn.get() {
            self.estimate();
        }
        let reach = self.reach.replace(previous);
        if self.has_estimate() {
            return None;
        }
        let stretch = match &n.kind {
            NodeKind::Repeat(r) if reach.past() > 0.0 => self.copy_stretch(r),
            _ => 1.0,
        };
        // The copies of a repeat keep the turns of the source's corners, and the steps of a blend
        // are taken to turn no more sharply than its objects do. Envelopes and copies distorted or
        // stretched unevenly can turn corners more sharply, and art without corners is taken to
        // stay without them.
        let keeps_turns = match &n.kind {
            NodeKind::Repeat(r) => {
                let distorted =
                    matches!(&r.kind, vectorcraft_doc::RepeatKind::Repeater(grid) if grid.distorted || grid.boundary_distortion.is_some());
                !distorted && !r.shears_copies()
            }
            NodeKind::Blend { .. } => true,
            _ => false,
        };
        self.fallback(n, None, reach.copied(stretch, keeps_turns))
    }

    /// The most a copy of repeat `r` stretches its source, and at least 1. Only a Repeater stretches
    /// it. The 9-slice guides of a symbol the source shows can stretch its art more than the copy.
    fn copy_stretch(&self, r: &vectorcraft_doc::RepeatSpec) -> f64 {
        if !matches!(r.kind, vectorcraft_doc::RepeatKind::Repeater(_)) {
            return 1.0;
        }
        let even = r.reach_of_copies(self.symbols, |_| 1.0).max(1.0);
        let placed = |n: &Node| {
            let mut most = 0.0f64;
            n.walk(&mut |c| {
                if let NodeKind::SymbolInstance { symbol, xf } = &c.kind {
                    most = most.max(self.symbols.placed_stretch(symbol, *xf));
                }
            });
            most
        };
        let sliced = r.repeated().iter().filter(|c| self.symbols.draws_sliced_symbols(c));
        let own = sliced.map(|c| placed(c)).filter(|s| *s > 0.0).fold(f64::INFINITY, f64::min);
        if own.is_finite() { even.max(r.reach_of_copies(self.symbols, placed) / own) } else { even }
    }

    /// Measures `n` with the resources of the placed files it shows, whose symbols have names of
    /// their own in the art its effects or its evaluation make
    /// ([`crate::placed_document::shown_resources`]). `None` when it makes no such art, or when this
    /// measurement has those resources already.
    fn with_placed_resources(&self, n: &Node) -> Option<Option<Rect>> {
        // An object with children here is a live object or a group with effects.
        if self.mounted || !(has_object_fx(n) || n.children().is_some()) {
            return None;
        }
        let doc = crate::placed_document::shown_resources(self.symbols, n)?;
        let symbols = doc.symbol_boxes();
        let mounted = Measure {
            symbols: &symbols,
            brushes: &Default::default(),
            brush_effects: Default::default(),
            left: self.left,
            estimated: self.estimated,
            reach: Cell::new(self.reach.get()),
            depth: self.depth,
            mounted: true,
            inline_depth: Cell::new(self.inline_depth.get()),
            in_step: Cell::new(self.in_step.get()),
            nested_blends: Cell::new(self.nested_blends.get()),
            symbol_brushes: Default::default(),
            file_brushes: self.file_brushes,
            contours: Default::default(),
        };
        let b = mounted.object(n);
        self.reach.set(mounted.reach.get());
        self.nested_blends.set(mounted.nested_blends.get());
        Some(b)
    }

    /// Measures inline graphics with their layout transforms and the renderer's nesting limit.
    fn inlines(&self, n: &Node, t: &vectorcraft_doc::TextObject) -> Option<Rect> {
        let depth = self.inline_depth.get();
        if depth >= vectorcraft_doc::MAX_INLINE_DEPTH || !t.runs.iter().any(|r| r.inline.is_some()) {
            return None;
        }
        let doc = self.symbols.document();
        let t = doc.inline_resolved(t);
        self.inline_depth.set(depth + 1);
        let b = crate::text_geom::text_geom(&t).inlines.iter().fold(None, |acc, ig| {
            let Some(art) = t.runs.get(ig.run).and_then(|r| r.inline.as_ref()) else { return acc };
            let placement = doc.inline_placement(&art.symbol, t.xf * ig.xf);
            let mut instance = Node::new(n.id, NodeKind::SymbolInstance { symbol: art.symbol.clone(), xf: placement.xf });
            if let Some(marks) = &n.extras().image_marks {
                instance.extras_mut().image_marks = Some(marks.clone());
            }
            union_opt(acc, self.symbol_instance(&instance, &art.symbol, placement.xf, Some(placement.stroke_scale)))
        });
        self.inline_depth.set(depth);
        b
    }

    /// Measures a symbol placement. `inline` is what an inline graphic scales the strokes in its art by
    /// ([`vectorcraft_doc::InlinePlacement::stroke_scale`]), `None` for a symbol instance.
    fn symbol_instance(&self, n: &Node, symbol: &str, xf: Affine, inline: Option<f64>) -> Option<Rect> {
        if self.has_estimate() {
            return None;
        }
        if !self.take_placement() {
            if self.has_estimate() {
                return None;
            }
            let (bounds, reach) = self.symbol_brush_bounds(symbol, n);
            let b = bounds.map(|b| {
                let slice = if inline.is_some() { None } else { self.symbols.slice_map(symbol, xf) };
                let placed = slice.as_ref().map_or_else(|| xf.transform_rect_bbox(b), |map| map.placement_bounds(b));
                with_own_raster_reach(self.symbols, n, placed)
            });
            return self.fallback(n, b, reach.placed(self.symbols, n, (symbol, xf), inline));
        }
        let doc = self.symbols.document();
        let art = self.symbols.measure_art(symbol, |source| {
            if inline.is_some() {
                let mut art = crate::node_checks::place(source, xf, inline, None);
                let shown = Arc::make_mut(&mut art);
                shown.visible = true;
                count_images_around(shown, n);
                Some(art)
            } else {
                let has_effects = has_object_fx(n);
                let art_of = if has_effects { effects::instance_as_drawn } else { effects::instance_as_art };
                let make = || art_of(Some(doc), n, Some(&dynamic_art(source, n)));
                // Effects evaluate the live objects in the instance's art. Outlining type can
                // evaluate live objects in its inline graphics even for an instance without effects.
                let art = if has_effects { self.made(make)? } else { self.made_counting(make, |_| 0)? };
                art.map(|mut art| {
                    if reads_templates(n) {
                        show_templates(&mut art);
                    }
                    Arc::new(art)
                })
            }
        })??;
        if inline.is_some() { self.object(&art) } else { self.art(&art) }
    }

    /// Measures brush bounds and per-stroke reach once per set of appearance changes and inline
    /// nesting depth after the placement budget runs out. Stroke scaling is applied at placement, so
    /// nested scales need no extra cache entries. The cache distinguishes counts of surrounding placed
    /// images only when they affect which images the art places. The symbol boxes refuse recursive
    /// symbols, and an empty entry guards reentry during measurement.
    fn symbol_brush_bounds(&self, symbol: &str, n: &Node) -> BrushMeasurement {
        let extras = n.extras();
        let changes = &extras.symbol_overrides;
        let plate_strokes = &extras.plate_override_strokes;
        let templates = reads_templates(n);
        let images_around = if symbol_counts_images(self.symbols, symbol, n) { images_around(n) } else { (1, 0) };
        let matches = |entry: &SymbolBrushBounds| {
            entry.inline_depth == self.inline_depth.get()
                && entry.templates == templates
                && entry.images_around == images_around
                && entry.plate_strokes == *plate_strokes
                && if plate_strokes.is_some() {
                    entry.changes == *changes
                } else {
                    entry.changes.iter().filter(|o| !o.is_empty()).eq(changes.iter().filter(|o| !o.is_empty()))
                }
        };
        if let Some(entry) = self.symbol_brushes.borrow().get(symbol).and_then(|entries| entries.iter().find(|entry| matches(entry))) {
            return (entry.bounds, entry.reach);
        }
        let measured = self.symbols.measure_art(symbol, |source| {
            let index = {
                let mut cache = self.symbol_brushes.borrow_mut();
                let entries = cache.entry(symbol.into()).or_default();
                let index = entries.len();
                entries.push(SymbolBrushBounds {
                    inline_depth: self.inline_depth.get(),
                    templates,
                    images_around,
                    changes: changes.clone(),
                    plate_strokes: plate_strokes.clone(),
                    bounds: None,
                    reach: Reach::default(),
                });
                index
            };
            let mut instance = n.clone();
            instance.extras_mut().art_stroke_scale = None;
            let mut art = dynamic_art(source, &instance);
            art.visible = true;
            if templates {
                show_templates(&mut art);
            }
            let previous = self.reach.take();
            // The entry also counts for instances outside a blend's steps.
            let in_step = self.in_step.replace(false);
            let b = self.object(&art);
            self.in_step.set(in_step);
            let reach = self.reach.replace(previous);
            if let Some(entry) = self.symbol_brushes.borrow_mut().get_mut(symbol).and_then(|entries| entries.get_mut(index)) {
                entry.bounds = b;
                entry.reach = reach;
            }
            (b, reach)
        });
        measured.unwrap_or_default()
    }

    /// The bounds and reach of the brush art in the file that `n` shows, in the file's coordinates.
    fn file_brush_bounds(&self, n: &Node, read: &ReadDocument) -> BrushMeasurement {
        // The file's strokes draw with its own brushes, and its type with its composite fonts.
        let _reads = read.doc.use_prepared_placed_reads();
        let _lent = vectorcraft_text::FontDb::global().lend_document_composite_fonts(&read.doc.composite_fonts);
        let symbols = read.doc.symbol_boxes();
        let file = Measure {
            symbols: &symbols,
            brushes: &Default::default(),
            brush_effects: Default::default(),
            left: self.left,
            estimated: self.estimated,
            reach: Default::default(),
            depth: self.depth + 1,
            mounted: false,
            inline_depth: Cell::new(self.inline_depth.get()),
            in_step: Cell::new(false),
            nested_blends: Cell::new(PLACEMENTS),
            symbol_brushes: Default::default(),
            file_brushes: self.file_brushes,
            contours: Default::default(),
        };
        let counted = shared_art_in_images(&read.art, n);
        (file.object(counted.as_ref().unwrap_or(&read.art)), file.reach.get())
    }

    /// Leaves room for brush reach `reach`, as `n` places it, around the object's cull box, including
    /// its placement and effects. Returns `None` when there are no placed brush bounds and no reach.
    /// In a measure of made brush art, records an estimate and skips the cull bounds.
    fn fallback(&self, n: &Node, placed: Option<Rect>, reach: Reach) -> Option<Rect> {
        if placed.is_none() && reach.past() <= 0.0 {
            return None;
        }
        self.estimate();
        if self.has_estimate() {
            return None;
        }
        // The Transform effects of `n` can enlarge the art.
        let reach = reach.enlarged(self.effect_scale(n));
        let past = reach.past();
        self.record(reach);
        // Effects of the object's own can lengthen the brushed paths, which the reach leaves out.
        let own = if has_object_fx(n) { crate::brush_fx::pad(self.symbols, n) } else { 0.0 };
        // The cull box of a repeat holds room for its copies' brush art already.
        let held = repeat_brush_room(self.symbols, n);
        union_opt(crate::brush_fx::cull_bounds_leaving(self.symbols, n, past + own - held), placed)
    }

    /// How many times farther the Transform effects of `n`, and those a symbol instance's top stroke
    /// gives the strokes in its art, can make its brush art reach.
    fn effect_scale(&self, n: &Node) -> f64 {
        let passes = |s: &&vectorcraft_doc::StrokeLayer| s.visible && s.opacity > 0.0 && matches!(n.kind, NodeKind::SymbolInstance { .. });
        let row = n.appearance.stroke().filter(passes).map_or(&[][..], |s| &s.effects);
        let (own, row) = (effects::transform_growth(&n.appearance.effects, Some(n.id.0)), effects::transform_growth(row, None));
        let (strokes, paths) = (own.strokes * row.strokes, own.paths * row.paths);
        // Without larger paths, no art needs more room than its strokes do.
        let grown = if paths > 1.0 { self.art_growth(n, strokes, paths) } else { strokes };
        let turned = if own.turned || row.turned { std::f64::consts::SQRT_2 } else { 1.0 };
        (grown * turned).max(1.0)
    }

    /// How many times wider the brush art in `n` gets, and in the symbols it shows, when its strokes
    /// get `strokes` times wider and its paths `paths` times longer. Placed files and raster effects
    /// scale as the paths do, and an art brush with Scale Proportionately widens with its path too.
    /// Each symbol, at any depth, uses its kept answer about proportional brushes unless its art holds
    /// a brush from an unprepared placed file, itself or in the symbols it shows. Reading that file can
    /// change the answer ([`Document::placed_brush_owner`]).
    fn art_growth(&self, n: &Node, strokes: f64, paths: f64) -> f64 {
        use std::ops::ControlFlow::{Break, Continue};
        let doc = self.symbols.document();
        let stroked = |c: &Node, wanted: &dyn Fn(&StrokeLayer) -> bool| {
            c.appearance.items.iter().any(|item| matches!(item, AppearanceItem::Stroke(s) if wanted(s)))
        };
        let unprepared = |c: &Node| stroked(c, &|s| s.brush.is_some() && s.brush_placement.as_ref().is_some_and(|key| !doc.prepared_placement(key)));
        let proportional = |c: &Node| {
            stroked(c, &|s| {
                let Some(brush) = self.brushes.stroke(doc, s) else { return false };
                // A stroke can have a scale of its own.
                let own = s.brush_options.contains_key(ART_SCALE).then(|| brush.with_stroke_options(&s.brush_options).ok()).flatten();
                let kind = own.as_ref().map_or(&brush.kind, |b| &b.kind);
                matches!(kind, BrushKind::Art(a) if a.scale == ArtScale::Proportional)
            })
        };
        let whole = |c: &Node| matches!(c.kind, NodeKind::PlacedDocument(_)) || effects::has_raster_effects(c);
        let unkept = OnceCell::new();
        let kind = "proportional art brush";
        let settled = |name: &str| {
            let changes = symbol_art_holds(self.symbols, name, "brush of an unprepared file", &unprepared);
            (!changes).then(|| symbol_art_holds(self.symbols, name, kind, &proportional))
        };
        let holds_proportional = |name: &str| {
            settled(name).unwrap_or_else(|| {
                let symbols = unkept.get_or_init(|| self.symbols.unmeasured());
                symbol_art_holds_beside(symbols, name, kind, &proportional, &settled)
            })
        };
        let mut as_paths = false;
        let widened = n.try_walk(&mut |c| {
            if proportional(c) || any_shown_symbol(c, holds_proportional) {
                return Break(());
            }
            as_paths = as_paths || whole(c) || shown_symbol_art_holds(self.symbols, c, "art scaled as paths", &whole);
            Continue(())
        });
        match (widened.is_break(), as_paths) {
            (true, _) => strokes.max(1.0) * paths,
            (false, true) => strokes.max(paths),
            (false, false) => strokes,
        }
    }

    /// The brush art of `art`, the evaluated form of a live object, an object with effects or a symbol instance.
    fn art(&self, art: &Node) -> Option<Rect> {
        if !art.visible || art.opacity <= 0.0 {
            return None;
        }
        match &art.kind {
            NodeKind::Group { .. } | NodeKind::Layer { .. } => self.members(art).map(|b| with_own_raster_reach(self.symbols, art, b)),
            _ => self.object(art),
        }
    }

    /// The brush art of `piece`, a piece or a group of pieces in the art [`painted_art`] makes, with
    /// the raster effects the plug-in gives it. A plug-in can return a piece at 0% opacity, which
    /// draws none.
    fn pieces(&self, piece: &Node) -> Option<Rect> {
        if !piece.visible || piece.opacity <= 0.0 {
            return None;
        }
        let b = match &piece.kind {
            NodeKind::Group { children, .. } => children.iter().fold(None, |acc, c| union_opt(acc, self.pieces(c))),
            _ if vectorcraft_brush::has_brush(piece) => self.strokes(piece, piece, &node_bezpath(piece)?),
            _ => None,
        };
        b.map(|b| spread(self.symbols, &effects::raster_effects_of(effects::outer_effects(piece), piece.id.0), b))
    }

    /// The brush art of the members of group or layer `n`: those a clip leaves whole, which is its
    /// clipping path alone, as far as it paints there, and not a Shaper group's source art.
    fn members(&self, n: &Node) -> Option<Rect> {
        let children = n.children()?;
        if n.clips() {
            let clip = n.clipping_path().filter(|clip| self.may_draw_brush(clip))?;
            return clip_brush_art_bounds(clip, |part| self.object(part));
        }
        let shown = children.get(usize::from(n.extras().shaper.is_some())..);
        shown.unwrap_or_default().iter().fold(None, |acc, c: &Arc<Node>| union_opt(acc, self.object(c)))
    }

    /// Measures the brush art of each stroke of `n` along `path`, with the stroke's raster effects in
    /// `ran`, a copy of `n`. It records the farthest that the stroke's brush can draw past the path
    /// it follows, as brush art with random variation differs along each copy of the path. A stroke
    /// whose path is too short for the brush to draw on has a reach too: a larger copy can draw.
    fn strokes(&self, n: &Node, ran: &Node, path: &BezPath) -> Option<Rect> {
        let doc = self.symbols.document();
        let ctx = GeomContext { doc: Some(doc), ..GeomContext::of(n) };
        n.appearance.items.iter().zip(&ran.appearance.items).enumerate().fold(None, |acc, (i, (item, drawn))| {
            let AppearanceItem::Stroke(stroke) = item else { return acc };
            if !paints(item) || stroke.width <= 0.0 || stroke.opacity <= 0.0 {
                return acc;
            }
            let Some(brush) = self.brushes.stroke(doc, stroke) else { return acc };
            let along = apply(item_effects(item), path, &ctx.item(item));
            if along.elements().is_empty() {
                return acc;
            }
            let raster = item_raster(ran, drawn);
            let make = || match self.contours.borrow_mut().as_mut().and_then(|(whole, values)| Some((whole, values.get_mut(i)?))) {
                Some((whole, values)) => vectorcraft_brush::contour_pieces(doc, &brush, whole, &along, stroke, values),
                None => vectorcraft_brush::stroke_pieces(doc, &brush, &along, stroke),
            };
            let pieces = vectorcraft_brush::without_counting_cuts(make);
            let art = pieces_bounds(self.symbols, &pieces).map(|b| spread(self.symbols, &raster, b));
            let frame = along.bounding_box();
            let past = |b: Rect| (frame.x0 - b.x0).max(frame.y0 - b.y0).max(b.x1 - frame.x1).max(b.y1 - frame.y1);
            let room = vectorcraft_brush::room_along(self.symbols, &along, stroke);
            // With the raster effects on the art, the most the brush can draw and what it draws here.
            // The effects of the brush's own art reach past the room, and those that follow the size
            // of the art farther on a larger copy.
            let effects = self.brush_effects(&brush) * vectorcraft_brush::largest_copy(&brush, stroke).max(1.0);
            let most = Some(room.past()).filter(|p| *p > 0.0).map(|p| spread(self.symbols, &raster, frame.inflate(p + effects, p + effects)));
            // The same stroke placed elsewhere takes other random values, which can paint farther than
            // these do, or paint where these draw nothing.
            let random = vectorcraft_brush::random_reach_in(doc, &brush, &along, stroke, |art| pieces_bounds(self.symbols, &[art]));
            let random = random.map(|r| spread(self.symbols, &raster, frame.inflate(r, r)));
            let past = [most, random, art].into_iter().flatten().map(past).fold(0.0, f64::max);
            // An instance that lengthens the path can enlarge the art along it, and its effects with it.
            let whole = if effects > 0.0 { past } else { 0.0 };
            self.record(Reach { strokes: room.holding(past), whole, ..Default::default() });
            union_opt(acc, art)
        })
    }

    /// The largest [`Self::effects_past`] of the art of `brush`, one of [`Self::brushes`], measured
    /// once for all the strokes it paints.
    fn brush_effects(&self, brush: &Arc<Brush>) -> f64 {
        let key = Arc::as_ptr(brush);
        let kept = self.brush_effects.borrow().get(&key).copied();
        kept.unwrap_or_else(|| {
            let past = brush.art().into_iter().map(|art| self.effects_past(art)).fold(0.0, f64::max);
            self.brush_effects.borrow_mut().insert(key, past);
            past
        })
    }

    /// How far the live effects of brush art `art` paint past its visual box, whichever way the art
    /// turns around its center.
    fn effects_past(&self, art: &Node) -> f64 {
        let (Some(drawn), Some(b)) = (pieces_bounds(self.symbols, &[art]), art.visual_bounds_with(self.symbols)) else { return 0.0 };
        let center = art.geometric_bounds().unwrap_or(b).center();
        let radius = |b: Rect| (b.x1 - center.x).max(center.x - b.x0).hypot((b.y1 - center.y).max(center.y - b.y0));
        [b.x0 - drawn.x0, b.y0 - drawn.y0, drawn.x1 - b.x1, drawn.y1 - b.y1, radius(drawn) - radius(b)].into_iter().fold(0.0, f64::max)
    }

    /// Takes `reach` into the largest reach measured.
    fn record(&self, reach: Reach) {
        self.reach.set(self.reach.get().max(reach));
    }

    /// Can `n` or an object in it draw brush art, as far as its strokes, its plug-in effects and the
    /// art of its symbols, with the paint its instances change, tell?
    fn may_draw_brush(&self, n: &Node) -> bool {
        let mut found = false;
        n.walk(&mut |c| {
            found = found
                || match &c.kind {
                    NodeKind::PlacedDocument(_) => true,
                    NodeKind::SymbolInstance { symbol, .. } => {
                        self.symbols.instance_brush_width(c, symbol).is_some()
                            || super::instance_painted_brush(self.symbols, c).is_some()
                            || shown_symbol_art_holds(self.symbols, c, "other art", &shows_other_art)
                    }
                    NodeKind::Text(t) if t.runs.iter().any(|r| r.inline.is_some()) => true,
                    _ => vectorcraft_brush::reach(self.symbols, c) > 0.0 || effects::has_painted_effects(c),
                };
        });
        found
    }

    /// Takes one evaluation from the placement budget; false when it is exhausted.
    fn take_placement(&self) -> bool {
        let left = self.left.get();
        if left == 0 {
            self.estimate();
        }
        self.left.set(left.saturating_sub(1));
        left > 0
    }

    /// Whether an estimate has replaced some brush art in a measure of made brush art.
    fn has_estimate(&self) -> bool {
        self.estimated.is_some_and(Cell::get)
    }

    /// Notes that an estimate stands in for brush art.
    fn estimate(&self) {
        if let Some(estimated) = self.estimated {
            estimated.set(true);
        }
    }

    /// [`Self::object`] of `n`, a group or layer with fills, strokes or effects of its own.
    fn container(&self, n: &Node) -> Option<Rect> {
        let art = self.made(|| effects::drawn_container(Some(self.symbols.document()), n))?;
        self.members(art.as_ref().unwrap_or(n)).map(|b| with_own_raster_reach(self.symbols, n, b))
    }

    /// The art `make` gives when it applies the effects of an object, with [`Self::made_counting`]'s limit.
    fn made(&self, make: impl FnOnce() -> Option<Node>) -> Option<Option<Node>> {
        self.made_counting(make, Node::count_with_masks)
    }

    /// What `make` gives when it applies the effects of an object, which evaluate the live objects in it.
    /// A measure of made brush art only takes the objects that `count` finds in it from the budget, and
    /// live art twice: before it is made and when it is done. When they do not fit, this notes an estimate
    /// and returns `None`. The copies of a repeat and the steps of a blend that do not fit are not made.
    /// Refused work takes at least one object.
    fn made_counting<T>(&self, make: impl FnOnce() -> Option<T>, count: impl FnOnce(&T) -> usize) -> Option<Option<T>> {
        if self.estimated.is_none() {
            return Some(make());
        }
        let before = self.left.get();
        let mut left = before;
        let made = vectorcraft_doc::live::with_placement_work(&mut left, || {
            let art = make();
            let count = art.as_ref().map_or(0, count);
            (art, count)
        });
        if made.is_none() {
            left = left.min(before.saturating_sub(1));
            self.estimate();
        }
        self.left.set(left);
        made.map(|(art, _)| art)
    }
}

/// The bounds of `pieces`, a stroke's brush art, without the unpainted objects in them such as a
/// tile's frame. A piece draws whatever its own visibility.
pub(crate) fn pieces_bounds<P: std::borrow::Borrow<Node>>(symbols: &SymbolBoxes, pieces: &[P]) -> Option<Rect> {
    painted_pieces(symbols, pieces).fold(None, |acc, art| union_opt(acc, effect_cull_bounds(symbols, &art)))
}

/// The area that `pieces`, a stroke's brush art, paint, as one clean path to fill non-zero, and
/// whether the art can leave parts of that area clear. The fills and strokes of paths give their own
/// shapes, strokes without their dashes when `solid_dashes` draws them so. Images give their frames
/// and clip groups their clipping paths, which their art may not fill. Other art, such as type,
/// symbol instances and art with effects or an opacity mask, gives its whole box. Pieces whose
/// paths and shapes reach [`OUTLINE_ANCHORS`] anchors, and an area that is empty or cannot be united,
/// give `bounds`, those of the pieces ([`pieces_bounds`]).
pub(crate) fn pieces_outline<P: std::borrow::Borrow<Node>>(symbols: &SymbolBoxes, pieces: &[P], bounds: Rect, solid_dashes: bool) -> (BezPath, bool) {
    let mut painted = PaintedShapes { symbols, solid_dashes, shapes: vec![], left: OUTLINE_ANCHORS, loose: false };
    for art in painted_pieces(symbols, pieces) {
        if !painted.object(&art) {
            break;
        }
    }
    let shapes: Vec<_> = painted.shapes.iter().map(|(path, rule)| (path, *rule)).collect();
    let area = if painted.left > 0 { craft_pathops::try_unite_all(&shapes).ok() } else { None };
    match area.filter(|area| !area.is_empty()) {
        Some(area) => (area.to_bezpath(), painted.loose),
        None => (bounds.to_path(0.1), true),
    }
}

/// [`pieces_outline`] unites pieces with fewer anchors than this. Each path counts once, and the shape
/// of each of its fills and strokes counts too, so a path with one fill counts twice.
const OUTLINE_ANCHORS: usize = 1 << 14;

/// The painted art of each of `pieces` that paints, visible whatever its own visibility.
fn painted_pieces<P: std::borrow::Borrow<Node>>(symbols: &SymbolBoxes, pieces: &[P]) -> impl Iterator<Item = Node> {
    pieces.iter().map(<P as std::borrow::Borrow<Node>>::borrow).filter(|p| crate::bounds::result_piece_paints(p)).map(|piece| {
        let mut art = crate::bounds::painted_result_art(symbols.document(), piece);
        art.visible = true;
        art
    })
}

/// The shapes that brush art covers ([`pieces_outline`]).
struct PaintedShapes<'a, 'd> {
    symbols: &'a SymbolBoxes<'d>,
    solid_dashes: bool,
    shapes: Vec<(PathData, FillRule)>,
    /// How many more anchors the shapes may have.
    left: usize,
    /// Whether a shape can reach past the art it stands for.
    loose: bool,
}

impl PaintedShapes<'_, '_> {
    /// Add the shapes of painted art `n`; false once they have too many anchors.
    fn object(&mut self, n: &Node) -> bool {
        // Effects and an opacity mask change the shape, as does an appearance on anything but a path.
        let plain = n.extras().mask.is_none()
            && !n.appearance.effects.iter().any(|e| e.visible)
            && !has_fx(n)
            && !has_object_fx(n)
            && !effects::has_pathfinder(n);
        let painted: Vec<_> = n.appearance.items.iter().filter(|i| paints(i) && i.opacity() > 0.0).collect();
        match &n.kind {
            NodeKind::Path { rule, .. } | NodeKind::Compound { rule, .. } if plain => {
                let path = PathData::from_bezpath(&node_bezpath(n).unwrap_or_default());
                // Outlining a stroke takes as long as its path has anchors.
                if !self.take(&path) {
                    return false;
                }
                let areas: Option<Vec<_>> = painted.iter().map(|item| self.area(&path, *rule, item)).collect();
                if let Some(areas) = areas {
                    return areas.into_iter().all(|(area, rule)| self.add(area, rule));
                }
            }
            NodeKind::Group { children, clip: false } | NodeKind::Layer { children, clip: false, .. } if plain && painted.is_empty() => {
                // The first member of a Shaper group is its source art, which is not drawn.
                let drawn = children.iter().skip(usize::from(n.extras().shaper.is_some()));
                return drawn.filter(|c| c.visible && c.opacity > 0.0 && !c.is_guide() && !c.is_template()).all(|c| self.object(c));
            }
            NodeKind::Group { clip: true, .. } if plain && n.clipping_path().is_none_or(|c| clips_alone(c)) => return self.clip_region(n),
            NodeKind::Image(_) if plain && painted.is_empty() => return self.clip_region(n),
            _ => {}
        }
        self.loose = true;
        effect_cull_bounds(self.symbols, n).is_none_or(|b| self.add(craft_geom::shapes::rectangle(b), FillRule::NonZero))
    }

    /// The area that `item` of a path without effects paints along `path`; `None` when it is not
    /// known.
    fn area(&self, path: &PathData, rule: FillRule, item: &AppearanceItem) -> Option<(PathData, FillRule)> {
        // An outward contour gradient paints past the path.
        if item.paint().contour_outset() > 0.0 {
            return None;
        }
        match item {
            AppearanceItem::Fill(_) => Some((path.clone(), rule)),
            AppearanceItem::Stroke(s) if s.brush.is_some() => None,
            AppearanceItem::Stroke(s) => {
                let solid = (self.solid_dashes && s.dash.is_some()).then(|| vectorcraft_doc::StrokeLayer { dash: None, ..s.clone() });
                let area = effects::stroke::try_outline_region(path, rule, solid.as_ref().unwrap_or(s)).ok()?;
                Some((area, FillRule::EvenOdd))
            }
        }
    }

    /// Add the region that image or clip group `n` is drawn in.
    fn clip_region(&mut self, n: &Node) -> bool {
        self.loose = true;
        effects::clip_outline(n).is_none_or(|(path, rule)| self.add(PathData::from_bezpath(&path), rule))
    }

    fn add(&mut self, shape: PathData, rule: FillRule) -> bool {
        let fits = self.take(&shape);
        self.shapes.push((shape, rule));
        fits
    }

    /// Count the anchors of `path`; false when there are too many.
    fn take(&mut self, path: &PathData) -> bool {
        self.left = self.left.saturating_sub(path.subpaths.iter().map(|s| s.anchors.len()).sum());
        self.left > 0
    }
}

/// Whether clipping path `c` paints nothing outside the region it clips to: strokes and the frame
/// of type are not clipped.
fn clips_alone(c: &Node) -> bool {
    let paint = c.clip_paint();
    paint.stroke.is_none() && paint.background.is_none()
}

/// Is `n` a placed document, a symbol instance or type, or does its opacity mask hold a placed
/// document or type? Instances and inline graphics can show brush art or placed documents.
fn shows_other_art(n: &Node) -> bool {
    use crate::node_checks::{holds_placed_document, holds_type};
    matches!(n.kind, NodeKind::PlacedDocument(_) | NodeKind::SymbolInstance { .. } | NodeKind::Text(_))
        || n.extras().mask.as_ref().is_some_and(|m| holds_placed_document(&m.art) || holds_type(&m.art))
}

/// Do the effects of `n` read the art of the template layers in it, or in its symbol's art?
fn reads_templates(n: &Node) -> bool {
    has_object_fx(n) && keeps_undrawn(n)
}

/// Does `n` hold a visible template layer?
fn holds_shown_template(n: &Node) -> bool {
    let mut holds = false;
    n.walk(&mut |c| holds |= c.visible && c.is_template());
    holds
}

/// How often the placed images around `n`, which shows a symbol or a placed file, draw it, and how many
/// there are. Every count past [`effects::MAX_IMAGE_DRAWS`] is the same, as none leaves room for an image
/// in the art.
pub(super) fn images_around(n: &Node) -> (usize, usize) {
    match n.extras().image_marks.as_deref().filter(|marks| marks.images > 0) {
        Some(marks) if marks.draws > effects::MAX_IMAGE_DRAWS => (usize::MAX, usize::MAX),
        Some(marks) => (marks.draws, marks.images),
        None => (1, 0),
    }
}

/// Make the template layers in `n` ordinary layers.
fn show_templates(n: &mut Node) {
    if let NodeKind::Layer { template, .. } = &mut n.kind {
        *template = false;
    }
    for c in n.children_mut().into_iter().flatten() {
        if holds_shown_template(c) {
            show_templates(Arc::make_mut(c));
        }
    }
}

/// `n` with its area type and type on a path that hold inline graphics made point type, in which every
/// graphic shows, or `None` when it holds no such type.
fn showing_every_inline(n: &Node) -> Option<Node> {
    fn can_hide(t: &TextObject) -> bool {
        !matches!(t.kind, TextKind::Point) && t.runs.iter().any(|r| r.inline.is_some())
    }
    fn show(n: &mut Node) {
        if let NodeKind::Text(t) = &mut n.kind
            && can_hide(t)
        {
            t.kind = TextKind::Point;
            t.cached_bounds = None;
        }
        n.children_mut().into_iter().flatten().for_each(|c| show(Arc::make_mut(c)));
    }
    let mut hides = false;
    n.walk(&mut |c| hides |= matches!(&c.kind, NodeKind::Text(t) if can_hide(t)));
    hides.then(|| {
        let mut shown = n.clone();
        show(&mut shown);
        shown
    })
}

/// The largest axis-aligned expansion of a square under the linear transform.
fn geometric_scale(xf: Affine) -> f64 {
    let [a, b, c, d, _, _] = xf.as_coeffs();
    (a.abs() + c.abs()).max(b.abs() + d.abs())
}

#[cfg(test)]
mod tests {
    use craft_geom::{Point, shapes};
    use vectorcraft_color::Color;
    use vectorcraft_doc::text::{InlineArt, TextRun};
    use vectorcraft_doc::{Appearance, CharStyle, LinkInfo, NodeId, PlacedDocument, Symbol};

    use super::*;
    use crate::tests_fontchange::with_fonts_unchanged;

    /// A document whose symbol Nib is a line drawn with a 100 pt nib, and type that shows the symbol
    /// inline.
    fn inline_nib_file() -> (Document, Node) {
        let mut file = Document::new(200.0, 100.0);
        let mut lib = vectorcraft_brush::library(&file);
        let Some(vectorcraft_brush::BrushKind::Calligraphic(c)) = lib.iter_mut().find(|b| b.name == "3 pt. Round").map(|b| &mut b.kind) else {
            panic!("the 3 pt. Round brush")
        };
        c.size = 100.0;
        vectorcraft_brush::store(&mut file, &lib);
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        look.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
        let line = Node::path(NodeId(1), shapes::line(Point::new(50.0, 40.0), Point::new(50.0, 60.0)), look);
        file.symbols.push(Symbol { dynamic: false, name: "Nib".into(), art: Arc::new(line) });
        let style = CharStyle { size: 20.0, ..Default::default() };
        let mut t = TextObject::point(Point::new(20.0, 50.0), "A", style.clone());
        t.runs.push(TextRun::inline(InlineArt::new("Nib"), style));
        (file, Node::new(NodeId(2), NodeKind::Text(Box::new(t))))
    }

    fn effect(id: &str, params: serde_json::Value) -> vectorcraft_doc::Effect {
        vectorcraft_doc::Effect { id: id.into(), params, visible: true }
    }

    /// Past the placement budget, the brush art of a symbol whose object places an image is measured by
    /// the images around the type or instance that shows it, whichever is measured first. Without room
    /// for the image, its Transform effect enlarges the art directly. Art without image-placing effects
    /// shares one cache entry across different image counts.
    #[test]
    fn estimated_brush_art_in_placed_images_does_not_depend_on_what_is_measured_first() {
        let (mut doc, _) = inline_nib_file();
        let shown = |marks: Option<(usize, usize)>| {
            let mut n = Node::new(NodeId(5), NodeKind::SymbolInstance { symbol: "Nib".into(), xf: Affine::IDENTITY });
            n.extras_mut().image_marks = marks.map(|(draws, images)| Box::new(vectorcraft_doc::ImageMarks { draws, images, ..Default::default() }));
            n
        };
        let (none, few, many) = (shown(None), shown(Some((2, 1))), shown(Some((4004, 9))));
        let measure = |symbols: &SymbolBoxes<'_>, first: &Node, second: &Node, entries| {
            let mut second_box = None;
            let first_box = measured_with(symbols, &Cell::new(0), None, |m| {
                let b = m.symbol_brush_bounds("Nib", first).0;
                second_box = m.symbol_brush_bounds("Nib", second).0;
                assert_eq!(m.symbol_brushes.borrow()["Nib"].len(), entries);
                let runs = symbols.art_measured();
                assert_eq!(m.symbol_brush_bounds("Nib", second).0, second_box);
                assert_eq!(symbols.art_measured(), runs, "a kept measurement is found without a search of the art");
                b
            });
            (first_box.expect("the first box"), second_box.expect("the second box"))
        };
        let (plain_few, plain_many) = measure(&doc.symbol_boxes(), &few, &many, 1);
        assert_eq!(plain_few, plain_many);

        Arc::make_mut(&mut doc.symbols[0].art).appearance.effects = vec![
            effect("rasterize", serde_json::json!({"useDocumentResolution": false, "resolution": 72, "addAround": 30})),
            effect("distort.transform", serde_json::json!({"scaleH": 300, "scaleV": 300})),
        ];
        let symbols = doc.symbol_boxes();
        let (few_first, many_second) = measure(&symbols, &few, &many, 2);
        let (many_first, few_second) = measure(&symbols, &many, &few, 2);
        assert_eq!([few_first, many_second], [few_second, many_first]);
        assert!(few_first.width() > many_first.width() + 1.0, "the room is enlarged with the image: {few_first:?}, {many_first:?}");
        let (alone, in_images) = measure(&symbols, &none, &many, 2);
        assert_eq!([alone, in_images], [few_first, many_first]);
    }

    /// The brush art of an inline graphic places its Rasterize image within the limits with the images
    /// around the type that shows the graphic. With eight around it, a Transform effect enlarges the
    /// image and the room in it. With nine, it enlarges the art, and the room keeps its size. Past the
    /// placement budget, the two are measured apart.
    #[test]
    fn brush_art_in_an_inline_graphic_counts_the_images_around_its_type() {
        let (mut doc, text) = inline_nib_file();
        Arc::make_mut(&mut doc.symbols[0].art).appearance.effects = vec![
            effect("rasterize", serde_json::json!({"useDocumentResolution": false, "resolution": 72, "addAround": 30})),
            effect("distort.transform", serde_json::json!({"scaleH": 300, "scaleV": 300})),
        ];
        let symbols = doc.symbol_boxes();
        let in_images = |images: usize| {
            let mut n = text.clone();
            n.extras_mut().image_marks = Some(Box::new(vectorcraft_doc::ImageMarks { draws: 1, images, ..Default::default() }));
            n
        };
        let (eight, nine) = (in_images(8), in_images(9));
        let [none, few, many] = with_fonts_unchanged(|| [&text, &eight, &nine].map(|n| brush_art_bounds(&symbols, n).expect("brush art")));
        assert_eq!(few, none);
        assert!(few.width() > many.width() + 1.0, "the room is enlarged with the image: {few:?}, {many:?}");

        measured_with(&symbols, &Cell::new(0), None, |m| {
            let bounds = [&eight, &nine].map(|n| m.object(n).is_some());
            assert_eq!(bounds, [true, true]);
            assert_eq!(m.symbol_brushes.borrow()["Nib"].len(), 2);
        });
    }

    /// The brush art in a placed file places its Rasterize image within the limits with the images around the
    /// placed document. With eight around it, a Transform effect enlarges the image and the room in it. With
    /// nine, it enlarges the art, and the room keeps its size. Past the placement budget, the two are
    /// measured apart.
    #[test]
    fn brush_art_in_a_placed_file_counts_the_images_around_the_placed_document() {
        let (file, _) = inline_nib_file();
        let mut art = (*file.symbols[0].art).clone();
        art.appearance.effects = vec![
            effect("rasterize", serde_json::json!({"useDocumentResolution": false, "resolution": 72, "addAround": 30})),
            effect("distort.transform", serde_json::json!({"scaleH": 300, "scaleV": 300})),
        ];
        let placed = PlacedDocument {
            link: LinkInfo::new("/art/nib.vectorcraft"),
            key: "nib-in-images".into(),
            bounding: false,
            page_box: Default::default(),
            width: 200.0,
            height: 100.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        let mut doc = Document::new(200.0, 100.0);
        doc.keep_placed_read(&placed, Arc::new(b"nib".to_vec()), (file, art, Rect::new(0.0, 0.0, 200.0, 100.0)));
        let _reads = doc.use_prepared_placed_reads();
        let symbols = doc.symbol_boxes();
        let in_images = |images: usize| {
            let mut n = Node::new(NodeId(3), NodeKind::PlacedDocument(Box::new(placed.clone())));
            n.extras_mut().image_marks = (images > 0).then(|| Box::new(vectorcraft_doc::ImageMarks { draws: 1, images, ..Default::default() }));
            n
        };
        let [none, few, many] = [0, 8, 9].map(|images| brush_art_bounds(&symbols, &in_images(images)).expect("brush art"));
        assert_eq!(few, none);
        assert!(few.width() > many.width() + 1.0, "the room is enlarged with the image: {few:?}, {many:?}");

        measured_with(&symbols, &Cell::new(0), None, |m| {
            let [few, many] = [8, 9].map(|images| m.object(&in_images(images)).expect("brush art"));
            assert!(few.width() > many.width() + 1.0, "past the budget: {few:?}, {many:?}");
            assert_eq!(m.file_brushes.borrow().len(), 2);
        });
    }

    /// The brush art under a group's Drop Shadow is measured without the shadow's reach, and in a
    /// hidden group as in a shown one.
    #[test]
    fn brush_art_before_raster_leaves_out_the_objects_own_effects_and_visibility() {
        let (doc, _) = inline_nib_file();
        let symbols = doc.symbol_boxes();
        let mut group = Node::group(NodeId(3), vec![doc.symbols[0].art.clone()]);
        let plain = brush_art_bounds(&symbols, &group).unwrap();
        group.appearance.effects.push(effect("stylize.dropShadow", serde_json::json!({"x": 0, "y": 0, "blur": 20})));
        assert_ne!(brush_art_bounds(&symbols, &group), Some(plain), "the shadow reaches past the brush art");
        for visible in [true, false] {
            group.visible = visible;
            assert_eq!(brush_art_bounds_before_raster(&symbols, &group), Some(plain), "visible: {visible}");
        }
    }

    /// The outline of brush art covers overlapping shapes once, whichever way they run, strokes by
    /// their width and a symbol instance by its box. It leaves out unpainted and hidden objects, and
    /// stops at the clipping path of a clip group.
    #[test]
    fn the_outline_of_brush_art_covers_what_it_paints() {
        let (doc, _) = inline_nib_file();
        let symbols = doc.symbol_boxes();
        let square = |x: f64, y: f64| shapes::rectangle(Rect::new(x, y, x + 20.0, y + 20.0));
        let black = || Paint::solid(Color::BLACK);
        let filled = |path| Arc::new(Node::path(NodeId(9), path, Appearance::basic(black(), Paint::None, 0.0)));
        // Mirrored, the second square runs the other way.
        let back = square(-30.0, 10.0).transformed(Affine::scale_non_uniform(-1.0, 1.0));
        let frame = Node::path(NodeId(9), square(-200.0, 0.0), Appearance::basic(Paint::None, Paint::None, 0.0));
        let mut hidden = (*filled(square(-100.0, 0.0))).clone();
        hidden.visible = false;
        let line = Node::path(NodeId(9), shapes::line(Point::new(50.0, 0.0), Point::new(50.0, 40.0)), Appearance::basic(Paint::None, black(), 10.0));
        let clip = Node::new(NodeId(9), NodeKind::Group { children: vec![filled(square(100.0, 0.0)), filled(square(110.0, 0.0))], clip: true });
        let nib = Node::new(NodeId(9), NodeKind::SymbolInstance { symbol: "Nib".into(), xf: Affine::translate((300.0, 0.0)) });
        let overlap = Node::group(NodeId(9), vec![filled(square(0.0, 0.0)), filled(back), Arc::new(frame), Arc::new(hidden)]);
        let pieces = [overlap, line, clip, nib];
        let bounds = pieces_bounds(&symbols, &pieces).unwrap();
        let (outline, loose) = pieces_outline(&symbols, &pieces, bounds, false);
        assert!(loose, "the instance's box");
        assert!(!pieces_outline(&symbols, &pieces[..2], bounds, false).1, "paths give their own shapes");
        let inside = |x: f64, y: f64| outline.winding(Point::new(x, y));
        for (what, x, y) in [
            ("the first square", 5.0, 5.0),
            ("where the squares overlap", 15.0, 15.0),
            ("the second square", 25.0, 25.0),
            ("within the line's width", 46.0, 20.0),
            ("the clipping path", 105.0, 10.0),
            ("the instance", 350.0, 50.0),
        ] {
            assert_eq!(inside(x, y).abs(), 1, "{what}");
        }
        for (what, x, y) in [
            ("past the line's width", 57.0, 20.0),
            ("the clipped art past the clipping path", 125.0, 10.0),
            ("the unpainted frame", -190.0, 10.0),
            ("the hidden square", -90.0, 10.0),
            ("between the squares and the line", 35.0, 5.0),
        ] {
            assert_eq!(inside(x, y), 0, "{what}");
        }
    }

    /// Rasterize's 72 pt pixels at 1 ppi start at the top left corner of a 3D object with a brushed
    /// stroke, so its image reaches no further left or up than the object.
    #[test]
    fn a_coarse_image_of_brushed_3d_art_starts_at_its_corner() {
        let (doc, _) = inline_nib_file();
        let symbols = doc.symbol_boxes();
        let mut solid = (*doc.symbols[0].art).clone();
        let mut fill = vectorcraft_doc::FillLayer::new(Paint::solid(Color::BLACK));
        fill.effects.push(effect("threeD.extrude", serde_json::json!({"depth": 20.0, "position": "isometricTop"})));
        solid.appearance.items.insert(0, AppearanceItem::Fill(fill));
        solid.kind = Node::path(NodeId(1), shapes::rectangle(Rect::new(40.0, 40.0, 60.0, 60.0)), Default::default()).kind;
        let plain = brush_art_bounds(&symbols, &solid).unwrap();
        solid.appearance.effects.push(effect("rasterize", serde_json::json!({"useDocumentResolution": false, "resolution": 1})));
        let image = brush_art_bounds(&symbols, &solid).unwrap();
        assert!((image.x0 - plain.x0).abs() < 1e-6 && (image.y0 - plain.y0).abs() < 1e-6, "{image:?} of {plain:?}");
        assert!(image.x1 > plain.x1 + 1.0, "{image:?} of {plain:?}");
    }

    /// The bounds of what a repeat, or a group or symbol instance with a Drop Shadow that holds one, draws
    /// leave the bounds of all its brush art for the second measure. A repeat past the limit of
    /// [`PLACEMENTS`] objects, or in a group with a placed file, leaves none.
    #[test]
    fn only_brush_art_that_is_made_in_full_is_kept_for_the_second_measure() {
        let (mut doc, _) = inline_nib_file();
        let (file, _) = inline_nib_file();
        let line = file.symbols[0].art.clone();
        let grid = |side: u32| {
            let mut spec = vectorcraft_doc::RepeatSpec::grid(vec![line.clone()], 10.0, 10.0);
            let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut spec.kind else { panic!("a grid") };
            (*rows, *cols) = (side, side);
            Node::new(NodeId(3), NodeKind::Repeat(spec))
        };
        doc.symbols.push(Symbol { dynamic: false, name: "Grid".into(), art: Arc::new(grid(2)) });
        let placed = PlacedDocument {
            link: LinkInfo::new("/art/nib.vectorcraft"),
            key: "nib-beside-a-repeat".into(),
            bounding: false,
            page_box: Default::default(),
            width: 200.0,
            height: 100.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        doc.keep_placed_read(&placed, Arc::new(b"nib".to_vec()), (file, (*line).clone(), Rect::new(0.0, 0.0, 200.0, 100.0)));
        let _reads = doc.use_prepared_placed_reads();
        let symbols = doc.symbol_boxes();
        let shadowed = |mut n: Node| {
            n.appearance.effects.push(effect("stylize.dropShadow", serde_json::json!({"x": 8, "y": 0, "blur": 0})));
            n
        };
        let group = |members: Vec<Node>| shadowed(Node::group(NodeId(5), members.into_iter().map(Arc::new).collect()));
        let instance = Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "Grid".into(), xf: Affine::IDENTITY });
        let file = Node::new(NodeId(6), NodeKind::PlacedDocument(Box::new(placed)));
        for (what, n, made) in [
            ("a repeat", grid(2), true),
            ("a group", group(vec![grid(2)]), true),
            ("an instance", shadowed(instance), true),
            // 46 × 46 copies and their groups are 4,232 objects.
            ("a repeat past the limit", grid(46), false),
            ("a group with a placed file", group(vec![grid(2), file]), false),
        ] {
            let kept = keeping_live_brush_art([&n], || {
                assert!(crate::fx::export_cull_bounds(&symbols, &n).is_some(), "{what} draws");
                LIVE_BRUSH_ART.with_borrow(|art| art[&std::ptr::from_ref(&n)])
            });
            let all = brush_art_bounds(&symbols, &n);
            assert!(all.is_some(), "{what} has brush art");
            assert_eq!(kept, made.then_some(all), "{what}");
        }
    }

    /// A document with the pattern brush Dots: a 4 pt dot in the middle of each 20 pt tile.
    fn dots_doc() -> Document {
        let mut doc = Document::new(200.0, 100.0);
        let dot = shapes::rectangle(Rect::new(8.0, 3.0, 12.0, 7.0));
        let side = Node::path(NodeId(1), dot, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let tiles = vectorcraft_brush::PatternBrush { side, side_frame: Some(Rect::new(0.0, 0.0, 20.0, 10.0)), ..Default::default() };
        vectorcraft_brush::store(&mut doc, &[vectorcraft_brush::Brush { name: "Dots".into(), kind: BrushKind::Pattern(tiles) }]);
        doc
    }

    /// A grid repeat with nine copies of a line drawn with the brush of [`dots_doc`].
    fn dots_grid(opacity: f32) -> Node {
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        let stroke = look.stroke_mut().unwrap();
        (stroke.brush, stroke.opacity) = (Some("Dots".into()), opacity);
        let line = Node::path(NodeId(2), shapes::line(Point::new(50.0, 40.0), Point::new(90.0, 80.0)), look);
        Node::new(NodeId(3), NodeKind::Repeat(vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(line)], 10.0, 10.0)))
    }

    #[test]
    fn a_group_measures_its_members_turned_brush_image_within_the_budget() {
        let doc = dots_doc();
        let symbols = doc.symbol_boxes();
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        look.stroke_mut().unwrap().brush = Some("Dots".into());
        let mut member = Node::path(NodeId(1), shapes::line(Point::new(20.0, 40.0), Point::new(80.0, 40.0)), look);
        member.appearance.effects = vec![
            effect("rasterize", serde_json::json!({"useDocumentResolution": false, "resolution": 1})),
            effect("distort.transform", serde_json::json!({"rotate": 90})),
        ];
        let expected = Affine::translate((100.0, 0.0)).transform_rect_bbox(brush_art_bounds(&symbols, &member).unwrap());
        let mut group = Node::group(NodeId(2), vec![Arc::new(member)]);
        group.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 100})));

        let measured = made_brush_art_bounds(&symbols, &group, &Cell::new(32)).flatten().unwrap();
        assert!(expected.inflate(1e-6, 1e-6).contains_rect(measured), "{measured:?} exceeds the moved image {expected:?}");
        assert!(measured.inflate(1e-6, 1e-6).contains_rect(expected), "{measured:?} misses the moved image {expected:?}");
        assert_eq!(made_brush_art_bounds(&symbols, &group, &Cell::new(0)), None);
    }

    /// The brush art of a repeat whose nine copies do not fit in the budget is not made, also when that
    /// of the repeated line stays in the line's box: a 4 pt dot in the middle of each 20 pt tile. A
    /// transparent stroke draws none, so none is missing.
    #[test]
    fn a_repeat_past_the_budget_is_not_made_brush_art() {
        let doc = dots_doc();
        let symbols = doc.symbol_boxes();
        let (dots, clear) = (dots_grid(1.0), dots_grid(0.0));
        let within = made_brush_art_bounds(&symbols, &dots, &Cell::new(PLACEMENTS));
        assert!(within.is_some_and(|b| b.is_some()), "within the budget: {within:?}");
        assert_eq!(made_brush_art_bounds(&symbols, &dots, &Cell::new(5)), None, "past the budget");
        assert_eq!(made_brush_art_bounds(&symbols, &clear, &Cell::new(5)), Some(None), "transparent");
    }

    /// A second repeat takes nothing from the budget after one that does not fit in it.
    #[test]
    fn a_repeat_past_the_budget_stops_measurement_of_later_members() {
        let doc = dots_doc();
        let symbols = doc.symbol_boxes();
        let first = Arc::new(dots_grid(1.0));
        let second = Arc::new(dots_grid(1.0));
        // The repeat and its expanded root each take one. Its nine copies need 18 more.
        let (alone, together) = (Cell::new(5), Cell::new(5));

        assert_eq!(made_brush_art_bounds(&symbols, &first, &alone), None);
        let group = Node::group(NodeId(4), vec![first, second]);
        assert_eq!(made_brush_art_bounds(&symbols, &group, &together), None);
        assert!(alone.get() > 0);
        assert_eq!(together.get(), alone.get());
    }

    /// A second inline graphic takes nothing from the budget after the first graphic's repeat is refused.
    #[test]
    fn an_inline_repeat_past_the_budget_stops_measurement_of_later_graphics() {
        let mut doc = dots_doc();
        doc.symbols.push(Symbol { dynamic: false, name: "Grid".into(), art: Arc::new(dots_grid(1.0)) });
        let symbols = doc.symbol_boxes();
        let style = CharStyle { size: 20.0, ..Default::default() };
        let inline = TextRun::inline(InlineArt::new("Grid"), style.clone());
        let mut text = TextObject::point(Point::new(20.0, 50.0), "", style);
        text.runs.push(inline.clone());
        let (alone, together) = (Cell::new(7), Cell::new(7));

        let one = Node::new(NodeId(4), NodeKind::Text(Box::new(text.clone())));
        assert_eq!(made_brush_art_bounds(&symbols, &one, &alone), None);
        text.runs.push(inline);
        let two = Node::new(NodeId(4), NodeKind::Text(Box::new(text)));
        assert_eq!(made_brush_art_bounds(&symbols, &two, &together), None);
        assert!(alone.get() > 0);
        assert_eq!(together.get(), alone.get());
    }

    /// A measure of made brush art with an empty budget does not make the steps of a blend, so the count
    /// of blends inside steps stays as it is.
    #[test]
    fn an_empty_placement_budget_skips_nested_blend_steps() {
        let doc = dots_doc();
        let symbols = doc.symbol_boxes();
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        look.stroke_mut().unwrap().brush = Some("Dots".into());
        let key = |id, y| Arc::new(Node::path(NodeId(id), shapes::line(Point::new(0.0, y), Point::new(20.0, y)), look.clone()));
        let blend = Node::new(
            NodeId(3),
            NodeKind::Blend {
                children: vec![key(1, 0.0), key(2, 20.0)],
                spec: Box::new(vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(1), ..Default::default() }),
            },
        );
        let estimated = Cell::new(false);
        let bounds = measured_with(&symbols, &Cell::new(0), Some(&estimated), |m| {
            m.in_step.set(true);
            let remaining = m.nested_blends.get();
            let bounds = m.object(&blend);
            assert_eq!(m.nested_blends.get(), remaining);
            bounds
        });
        assert!(bounds.is_none() && estimated.get());
    }

    /// Past the placement budget, a blend of area type leaves room for the brush art of an inline graphic
    /// that fits in none of the steps it samples: another step may show it. Type without inline graphics
    /// has no brush art.
    #[test]
    fn a_blend_past_the_budget_keeps_the_reach_of_an_inline_graphic_that_no_sampled_step_shows() {
        let (doc, text) = inline_nib_file();
        let symbols = doc.symbol_boxes();
        let key = |id, inline: bool| {
            let mut key = text.clone();
            key.id = NodeId(id);
            let NodeKind::Text(t) = &mut key.kind else { panic!("the type") };
            // Too small for the type.
            t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 2.0, 2.0)) };
            t.runs.retain(|r| inline || r.inline.is_none());
            Arc::new(key)
        };
        let blend = |inline: bool| {
            let spec = vectorcraft_doc::live::BlendSpec { spacing: vectorcraft_doc::live::BlendSpacing::Steps(9), ..Default::default() };
            Node::new(NodeId(20), NodeKind::Blend { children: vec![key(10, inline), key(11, inline)], spec: Box::new(spec) })
        };
        let measure = |n: &Node| measured_with(&symbols, &Cell::new(0), None, |m| m.object(n));
        assert_eq!(measure(&key(10, true)), None, "the graphic does not fit in the key");
        let b = measure(&blend(true)).expect("room for the graphic's brush art");
        assert!(b.width() > 90.0 && b.height() > 90.0, "the 100 pt nib's reach: {b:?}");
        assert_eq!(measure(&blend(false)), None, "no inline graphic");
    }

    /// The effects of a repeat, of a group around it and of an instance of it do not make its nine
    /// copies, which count 18, in a budget of 17: little comes out of the budget, and the copies would
    /// take most of it. The evaluation of the effects counts a refusal, also for the instance, whose
    /// geometry effects reshape what the repeat in its symbol draws. The 19 objects of the repeat come out
    /// of a budget that has room for them.
    #[test]
    fn effects_do_not_make_the_copies_of_a_repeat_past_the_budget() {
        let mut doc = dots_doc();
        let art = Arc::new(dots_grid(1.0));
        doc.symbols.push(Symbol { dynamic: false, name: "Grid".into(), art: art.clone() });
        let symbols = doc.symbol_boxes();
        let instance = Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "Grid".into(), xf: Affine::IDENTITY });
        for (what, mut n) in [("a repeat", (*art).clone()), ("a group", Node::group(NodeId(5), vec![art.clone()])), ("an instance", instance)] {
            n.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 30})));
            let left = Cell::new(60);
            let within = made_brush_art_bounds(&symbols, &n, &left);
            assert!(within.is_some_and(|b| b.is_some()), "{what} within the budget: {within:?}");
            assert!(left.get() <= 41, "{what} takes at least its 19 objects: {}", left.get());

            let (left, refusals) = (Cell::new(17), vectorcraft_doc::live::generation_refusals());
            assert_eq!(made_brush_art_bounds(&symbols, &n, &left), None, "{what} past the budget");
            assert!(vectorcraft_doc::live::generation_refusals() > refusals, "{what}: the evaluation refuses the copies it would make");
            assert!((10..17).contains(&left.get()), "{what}: refused work takes a little of the budget: {}", left.get());
        }
    }

    /// The art that a 3D effect builds comes out of the budget with the nine copies that a Transform
    /// effect makes of it. Each of the ten is a group of its own, as it carries the Drop Shadow, so they
    /// do not fit in a budget of 15.
    #[test]
    fn copies_of_brushed_3d_art_come_out_of_the_budget() {
        let (doc, _) = inline_nib_file();
        let symbols = doc.symbol_boxes();
        let mut solid = (*doc.symbols[0].art).clone();
        solid.appearance.items.insert(0, AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(Paint::solid(Color::BLACK))));
        solid.kind = Node::path(NodeId(1), shapes::rectangle(Rect::new(40.0, 40.0, 60.0, 60.0)), Default::default()).kind;
        solid.appearance.effects = vec![
            effect("threeD.extrude", serde_json::json!({"depth": 20.0, "position": "isometricTop"})),
            effect("stylize.dropShadow", serde_json::json!({"x": 0, "y": 0, "blur": 2})),
            effect("distort.transform", serde_json::json!({"moveH": 30, "copies": 9})),
        ];
        for (what, n) in [("an object", solid.clone()), ("a member of a group", Node::group(NodeId(5), vec![Arc::new(solid)]))] {
            let drawn = brush_art_bounds(&symbols, &n);
            assert!(drawn.is_some(), "{what}");
            let left = Cell::new(PLACEMENTS);
            assert_eq!(made_brush_art_bounds(&symbols, &n, &left), Some(drawn), "{what} within the budget");
            assert!(left.get() <= PLACEMENTS - 20, "{what} takes its ten groups and what they hold: {}", left.get());
            assert_eq!(made_brush_art_bounds(&symbols, &n, &Cell::new(15)), None, "{what} past the budget");
        }
    }

    /// An instance without effects shows type whose inline graphic is a repeat with nine copies, which
    /// count 18. They are not made in a budget of 17.
    #[test]
    fn an_instances_inline_repeat_reserves_its_copies_before_measuring_brush_art() {
        let mut doc = dots_doc();
        doc.symbols.push(Symbol { dynamic: false, name: "Grid".into(), art: Arc::new(dots_grid(1.0)) });
        let style = CharStyle { size: 20.0, ..Default::default() };
        let mut text = TextObject::point(Point::new(20.0, 50.0), "", style.clone());
        text.runs = vec![TextRun::inline(InlineArt::new("Grid"), style)];
        let art = Arc::new(Node::new(NodeId(4), NodeKind::Text(Box::new(text))));
        doc.symbols.push(Symbol { dynamic: false, name: "Type".into(), art });
        let symbols = doc.symbol_boxes();
        let n = Node::new(NodeId(5), NodeKind::SymbolInstance { symbol: "Type".into(), xf: Affine::IDENTITY });

        assert!(made_brush_art_bounds(&symbols, &n, &Cell::new(60)).is_some_and(|b| b.is_some()));
        let refusals = vectorcraft_doc::live::generation_refusals();
        assert_eq!(made_brush_art_bounds(&symbols, &n, &Cell::new(17)), None);
        assert!(vectorcraft_doc::live::generation_refusals() > refusals, "the inline repeat refuses its copies");
    }

    /// Trap keeps the brushed operand and adds no pieces when there is only one operand.
    #[test]
    fn trap_keeps_its_operand_without_charging_the_budget() {
        let (doc, _) = inline_nib_file();
        let mut group = Node::group(NodeId(3), vec![doc.symbols[0].art.clone()]);
        group.appearance.effects.push(effect("pathfinder.trap", serde_json::json!({})));
        let left = Cell::new(1);

        assert!(made_brush_art_bounds(&doc.symbol_boxes(), &group, &left).is_some_and(|b| b.is_some()));
        assert_eq!(left.get(), 1);
    }

    /// The document of [`inline_nib_file`] with the art brush Grows, which has Scale Proportionately.
    fn growing_doc() -> Document {
        let (mut doc, _) = inline_nib_file();
        let mut lib = vectorcraft_brush::library(&doc);
        let art = vectorcraft_brush::ArtBrush { art: plain_square(1), scale: ArtScale::Proportional, ..Default::default() };
        lib.push(vectorcraft_brush::Brush { name: "Grows".into(), kind: BrushKind::Art(art) });
        vectorcraft_brush::store(&mut doc, &lib);
        doc
    }

    /// A 10 pt square, object `id`.
    fn plain_square(id: u64) -> Node {
        Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art())
    }

    /// A 20 pt line drawn with `brush`, object `id`.
    fn brushed_line(id: u64, brush: &str) -> Node {
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        look.stroke_mut().unwrap().brush = Some(brush.into());
        Node::path(NodeId(id), shapes::line(Point::new(50.0, 40.0), Point::new(50.0, 60.0)), look)
    }

    /// `n` with a hard drop shadow.
    fn shadowed(mut n: Node) -> Node {
        n.appearance.effects.push(effect("stylize.dropShadow", serde_json::json!({"x": 5, "y": 5, "blur": 0})));
        n
    }

    fn instance_of(id: u64, symbol: &str) -> Node {
        Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY })
    }

    /// Type with the symbol named `symbol` as an inline graphic, object `id`.
    fn type_showing(id: u64, symbol: &str) -> Node {
        let style = CharStyle { size: 20.0, ..Default::default() };
        let mut t = TextObject::point(Point::new(20.0, 50.0), "A", style.clone());
        t.runs.push(TextRun::inline(InlineArt::new(symbol), style));
        Node::new(NodeId(id), NodeKind::Text(Box::new(t)))
    }

    /// Adds the symbol named `name`, whose art is a group of `members`.
    fn add_symbol(doc: &mut Document, name: &str, members: Vec<Node>) {
        let art = Arc::new(Node::group(NodeId(900), members.into_iter().map(Arc::new).collect()));
        doc.symbols.push(Symbol { dynamic: false, name: name.into(), art });
    }

    /// `n` with a Transform effect that makes its paths up to 4 times longer and its strokes 2 times
    /// wider, the square root of 4 × 1. The stretch turns directions, which takes the square root of 2
    /// more room.
    fn stretched(mut n: Node) -> Node {
        n.appearance.effects.push(effect("distort.transform", serde_json::json!({"scaleH": 400, "scaleV": 100, "strokes": true})));
        n
    }

    /// Ten objects with an enlarging Transform effect show one symbol of 20 objects, five of them as an
    /// inline graphic. Their brush art gets as wide as its strokes do, as the paths get long where the
    /// symbol holds a raster effect, and as both together where it holds a brush with Scale
    /// Proportionately. The art of the symbol, the group and the 20 objects, is searched for the first
    /// object and not again for the other nine.
    #[test]
    fn a_symbol_that_many_enlarged_objects_show_is_searched_once() {
        let searched = &super::super::bounds::SYMBOL_OBJECTS_SEARCHED;
        for (what, last, growth) in [
            ("neither", plain_square(20), 2.0),
            ("a raster effect", shadowed(plain_square(20)), 4.0),
            ("a brush with Scale Proportionately", brushed_line(20, "Grows"), 8.0),
        ] {
            let mut doc = growing_doc();
            add_symbol(&mut doc, "Shared", (1..=19).map(plain_square).chain([last]).collect());
            let symbols = doc.symbol_boxes();
            let grows = |id: u64| {
                let n = stretched(if id % 2 == 0 { instance_of(id, "Shared") } else { type_showing(id, "Shared") });
                measured(&symbols, |m| {
                    let got = m.effect_scale(&n);
                    assert!((got - growth * std::f64::consts::SQRT_2).abs() < 1e-9, "{what}, object {id}: {got}");
                });
            };
            let before = searched.get();
            grows(100);
            let first = searched.get();
            assert!(first - before >= 21, "{what}: the first object searches the symbol: {}", first - before);
            (101..110).for_each(grows);
            assert_eq!(searched.get(), first, "{what}: the other objects do not search it");
        }
    }

    /// `Loop` shows `Found` and `Other`, `Other` shows `Loop`, and only `Found` has a brush with Scale
    /// Proportionately. The brush art of an instance of any of them widens as that brush does, whichever
    /// is measured first. Once two of them are measured, one of them `Loop` or `Other`, all three have
    /// been searched. `Holder` shows a symbol with a raster effect, which is searched with it.
    #[test]
    fn enlarged_instances_of_nested_symbols_grow_the_same_in_any_order() {
        let searched = &super::super::bounds::SYMBOL_OBJECTS_SEARCHED;
        let mut doc = growing_doc();
        add_symbol(&mut doc, "Loop", vec![instance_of(1, "Found"), instance_of(2, "Other")]);
        add_symbol(&mut doc, "Other", vec![instance_of(3, "Loop")]);
        add_symbol(&mut doc, "Found", vec![brushed_line(4, "Grows")]);
        add_symbol(&mut doc, "Holder", vec![type_showing(5, "Shadowed")]);
        add_symbol(&mut doc, "Shadowed", vec![shadowed(plain_square(6))]);
        for order in [["Loop", "Other", "Found"], ["Other", "Loop", "Found"], ["Found", "Other", "Loop"], ["Other", "Found", "Loop"]] {
            let symbols = doc.symbol_boxes();
            let before = searched.get();
            measured(&symbols, |m| {
                let growth = |name: &str| m.effect_scale(&stretched(instance_of(100, name))) / std::f64::consts::SQRT_2;
                let [first, second, third] = order;
                assert!((growth(first) - 8.0).abs() < 1e-9, "{first} in {order:?}");
                assert!((growth(second) - 8.0).abs() < 1e-9, "{second} in {order:?}");
                let cycle = searched.get();
                assert!(cycle - before >= 7, "{order:?}: 3 objects in Loop, 2 in Other and 2 in Found: {}", cycle - before);
                assert!((growth(third) - 8.0).abs() < 1e-9, "{third} in {order:?}");
                assert_eq!(searched.get(), cycle, "{order:?}: {third} is not searched again");
                assert!((growth("Holder") - 4.0).abs() < 1e-9, "Holder after {order:?}");
                let nested = searched.get();
                assert!(nested - cycle >= 4, "{order:?}: 2 objects in Holder and 2 in Shadowed: {}", nested - cycle);
                assert!((growth("Shadowed") - 4.0).abs() < 1e-9, "Shadowed after {order:?}");
                assert_eq!(searched.get(), nested, "{order:?}: Shadowed is not searched again");
            });
        }
    }

    /// Enlarged type shows a settled symbol and one that nests a brush from a placed file. When the
    /// file is read, the growth reflects the proportional brush and the settled symbol keeps its answer.
    #[test]
    fn enlarged_type_updates_growth_for_a_placed_brush_and_keeps_the_settled_symbols_answer() {
        let placed = PlacedDocument {
            link: LinkInfo::new("/art/brushes.vectorcraft"),
            key: "late-proportional-brush".into(),
            bounding: false,
            page_box: Default::default(),
            width: 200.0,
            height: 100.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        let mut line = brushed_line(1, "Grows");
        line.appearance.stroke_mut().unwrap().brush_placement = Some(placed.key.as_str().into());
        let mut doc = Document::new(200.0, 100.0);
        add_symbol(&mut doc, "Mounted", vec![line]);
        add_symbol(&mut doc, "Holder", vec![instance_of(22, "Mounted")]);
        let settled: Vec<_> = (2..22).map(|id| brushed_line(id, "3 pt. Round")).collect();
        let settled_size = settled.len();
        add_symbol(&mut doc, "Settled", settled);
        let mut text = type_showing(100, "Settled");
        let NodeKind::Text(t) = &mut text.kind else { panic!("type_showing makes type") };
        t.runs.push(TextRun::inline(InlineArt::new("Holder"), CharStyle { size: 20.0, ..Default::default() }));
        let text = stretched(text);
        let symbols = doc.symbol_boxes();
        let searched = &super::super::bounds::SYMBOL_OBJECTS_SEARCHED;
        let growth = || {
            let growth = Cell::new(0.0);
            measured(&symbols, |m| {
                growth.set(m.effect_scale(&text) / std::f64::consts::SQRT_2);
            });
            growth.get()
        };
        let before = growth();
        assert!((before - 2.0).abs() < 1e-9, "before the file is read: {before}");
        let frame = Rect::new(0.0, 0.0, 200.0, 100.0);
        vectorcraft_doc::placed_document::prime(&placed, Arc::new(vec![]), (growing_doc(), plain_square(1), frame));
        let first = searched.get();
        let after = growth();
        assert!((after - 8.0).abs() < 1e-9, "after the file is read: {after}");
        let second_cost = searched.get() - first;
        assert!(second_cost < settled_size, "the second measurement searches {second_cost} objects for a settled symbol of size {settled_size}");
    }

    /// `Mixed` holds a brush from a placed file that is not read and shows `Settled`, a symbol of 20
    /// brushed lines. Each measurement of an enlarged instance of `Mixed` searches the group and the two
    /// objects of `Mixed` again, and uses the kept answer for `Settled`.
    #[test]
    fn a_symbol_with_an_unread_placed_brush_keeps_the_answers_of_the_symbols_it_shows() {
        let mut line = brushed_line(1, "Grows");
        line.appearance.stroke_mut().unwrap().brush_placement = Some("brush-file-never-read".into());
        let mut doc = Document::new(200.0, 100.0);
        add_symbol(&mut doc, "Mixed", vec![line, instance_of(2, "Settled")]);
        add_symbol(&mut doc, "Settled", (3..23).map(|id| brushed_line(id, "3 pt. Round")).collect());
        let instance = stretched(instance_of(100, "Mixed"));
        let symbols = doc.symbol_boxes();
        let searched = &super::super::bounds::SYMBOL_OBJECTS_SEARCHED;
        let measure = || {
            let before = searched.get();
            measured(&symbols, |m| {
                let growth = m.effect_scale(&instance) / std::f64::consts::SQRT_2;
                assert!((growth - 2.0).abs() < 1e-9, "{growth}");
            });
            searched.get() - before
        };
        let first = measure();
        assert!(first >= 24, "the first measurement searches both symbols: {first}");
        assert_eq!([measure(), measure()], [3, 3]);
    }

    /// Past the placement budget, the room for the brush art of an instance grows with its Transform
    /// effect as the strokes, a raster effect or a brush with Scale Proportionately in its symbol do.
    #[test]
    fn the_estimated_brush_reach_of_an_enlarged_instance_grows_with_its_symbols_art() {
        let mut doc = growing_doc();
        add_symbol(&mut doc, "Shadowed", vec![shadowed(brushed_line(2, "3 pt. Round"))]);
        add_symbol(&mut doc, "Growing", vec![brushed_line(3, "Grows")]);
        let symbols = doc.symbol_boxes();
        let reach = |n: &Node| {
            let reach = Cell::new(0.0);
            measured_with(&symbols, &Cell::new(0), None, |m| {
                let b = m.object(n);
                reach.set(m.reach.get().past());
                b
            });
            reach.get()
        };
        for (name, growth) in [("Nib", 2.0), ("Shadowed", 4.0), ("Growing", 8.0)] {
            let plain = reach(&instance_of(100, name));
            assert!(plain > 1.0, "{name}: {plain}");
            let grown = reach(&stretched(instance_of(100, name))) / plain;
            assert!((grown - growth * std::f64::consts::SQRT_2).abs() < 1e-6, "{name}: {grown}");
        }
    }

    /// The art of a symbol without brushed strokes is searched for an instance or type when its first
    /// instance is measured, and not again for the next one.
    #[test]
    fn a_symbol_is_searched_once_for_art_that_can_show_a_brush() {
        let searched = &super::super::bounds::SYMBOL_OBJECTS_SEARCHED;
        let mut doc = Document::new(200.0, 100.0);
        add_symbol(&mut doc, "Square", vec![plain_square(1)]);
        add_symbol(&mut doc, "Holder", vec![plain_square(2), instance_of(3, "Square")]);
        add_symbol(&mut doc, "Typed", vec![plain_square(4), type_showing(5, "Square")]);
        let symbols = doc.symbol_boxes();
        for (name, may) in [("Square", false), ("Holder", true), ("Typed", true)] {
            let looks = |id: u64| {
                measured(&symbols, |m| {
                    assert_eq!(m.may_draw_brush(&instance_of(id, name)), may, "{name}, object {id}");
                });
                searched.get()
            };
            let before = searched.get();
            let first = looks(100);
            assert!(first > before, "{name}: the first instance searches the symbol");
            assert_eq!(looks(101), first, "{name}: the next one does not");
        }
    }

    /// Past the placement budget, a placed file's cached measurement counts for one inline nesting
    /// depth: at the deepest one its type draws no inline graphics, and outside inline graphics it
    /// does.
    #[test]
    fn the_cached_brush_reach_of_a_placed_file_is_per_inline_depth() {
        let (file, art) = inline_nib_file();
        let placed = PlacedDocument {
            link: LinkInfo::new("/art/card.vectorcraft"),
            key: "inline-depth".into(),
            bounding: false,
            page_box: Default::default(),
            width: 200.0,
            height: 100.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        let mut doc = Document::new(200.0, 100.0);
        doc.keep_placed_read(&placed, Arc::new(b"inline nib".to_vec()), (file, art, Rect::new(0.0, 0.0, 200.0, 100.0)));
        let _reads = doc.use_prepared_placed_reads();
        let node = Node::new(NodeId(3), NodeKind::PlacedDocument(Box::new(placed)));

        let symbols = doc.symbol_boxes();
        let measure = Measure {
            symbols: &symbols,
            brushes: &Default::default(),
            brush_effects: Default::default(),
            left: &Cell::new(0),
            estimated: None,
            reach: Default::default(),
            depth: 0,
            mounted: false,
            inline_depth: Cell::new(vectorcraft_doc::MAX_INLINE_DEPTH),
            in_step: Cell::new(false),
            nested_blends: Cell::new(PLACEMENTS),
            symbol_brushes: Default::default(),
            contours: Default::default(),
            file_brushes: &RefCell::new(HashMap::new()),
        };
        measure.object(&node);
        assert_eq!(measure.reach.get().past(), 0.0, "at the deepest inline nesting");
        measure.inline_depth.set(0);
        measure.object(&node);
        let past = measure.reach.get().past();
        assert!(past > 1.0, "outside inline graphics: {past}");
    }

    /// A document whose Scatter brush draws 10 × 10 pt copies, each up to 100 pt to one side of the
    /// path.
    fn scatter_doc() -> Document {
        let square = Node::path(
            NodeId(1),
            shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        let scatter = vectorcraft_brush::Scatter { art: square, scatter: (0.0, 1000.0), ..Default::default() };
        let mut d = Document::new(200.0, 100.0);
        let kind = vectorcraft_brush::BrushKind::Scatter(scatter);
        vectorcraft_brush::store(&mut d, &[vectorcraft_brush::Brush { name: "Scatter".into(), kind }]);
        d
    }

    /// A line `length` long to the right of (`x`, 0) with a 1 pt stroke the Scatter brush paints: one
    /// copy when it is 10 pt long, none under 5 pt.
    fn scatter_line(x: f64, length: f64) -> Node {
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        look.stroke_mut().unwrap().brush = Some("Scatter".into());
        Node::path(NodeId(2), shapes::line(Point::new(x, 0.0), Point::new(x + length, 0.0)), look)
    }

    /// The brush art of `n` measured one by one, and once the placement budget is spent.
    fn exact_and_estimate(d: &Document, n: &Node) -> (Option<Rect>, Option<Rect>) {
        let symbols = d.symbol_boxes();
        let estimate = crate::brush_fx::without_points(|| measured_with(&symbols, &Cell::new(0), None, |m| m.object(n)));
        (brush_art_bounds(&symbols, n), estimate)
    }

    /// Of the variations the Scatter brush draws along 10 pt lines, the line whose copy is the
    /// nearest to it, and how far that copy reaches past the line.
    fn least_scattered(d: &Document) -> (Node, f64) {
        let past = |n: &Node| off_path(brush_art_bounds(&d.symbol_boxes(), n).unwrap());
        let lines = (0..64).map(|i| scatter_line(f64::from(i) * 20.0, 10.0));
        lines.map(|n| (past(&n), n)).min_by(|a, b| a.0.total_cmp(&b.0)).map(|(past, n)| (n, past)).unwrap()
    }

    /// How far past the path at y = 0 `b` reaches above or below it.
    fn off_path(b: Rect) -> f64 {
        (-b.y0).max(b.y1)
    }

    /// The effects on a scatter brush's art count at the farthest a copy can lie, not only at the
    /// place of the source's copy, and at the size of the largest copy.
    #[test]
    fn copies_past_the_budget_hold_the_effects_of_scattered_art() {
        // Each size and spacing draws one copy along a 10 pt line.
        let blur = ("blur.gaussian", serde_json::json!({"radius": 40}), (100.0, 100.0));
        let larger = ("distort.transform", serde_json::json!({"scaleH": 500, "scaleV": 500}), (300.0, 60.0));
        for (id, params, (size, spacing)) in [blur, larger] {
            let mut d = scatter_doc();
            let mut brushes = vectorcraft_brush::library(&d);
            for brush in &mut brushes {
                let vectorcraft_brush::BrushKind::Scatter(s) = &mut brush.kind else { panic!("a scatter brush") };
                (s.size, s.spacing) = ((size, size), (spacing, spacing));
                s.art.appearance.effects.push(vectorcraft_doc::Effect { id: id.into(), params: params.clone(), visible: true });
            }
            vectorcraft_brush::store(&mut d, &brushes);
            let (line, near) = least_scattered(&d);
            d.symbols.push(Symbol { dynamic: false, name: "Dots".into(), art: Arc::new(line) });
            let mut far = 0.0f64;
            for i in 0..64 {
                let xf = Affine::translate((f64::from(i) * 20.0, 0.0));
                let instance = Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "Dots".into(), xf });
                let (exact, estimate) = exact_and_estimate(&d, &instance);
                assert_holds(estimate.unwrap(), exact.unwrap(), id);
                far = far.max(off_path(exact.unwrap()));
            }
            assert!(far > near + 30.0, "{id}: a copy reaches {far} pt, the source {near} pt");
        }
    }

    /// A scatter copy that turns reaches as far as the corner of its art as the art's effect
    /// enlarges it.
    #[test]
    fn turned_copies_past_the_budget_hold_the_effects_of_their_art() {
        let mut d = scatter_doc();
        let mut brushes = vectorcraft_brush::library(&d);
        for brush in &mut brushes {
            let vectorcraft_brush::BrushKind::Scatter(s) = &mut brush.kind else { panic!("a scatter brush") };
            (s.scatter, s.rotation) = ((0.0, 0.0), (0.0, 90.0));
            let params = serde_json::json!({"scaleH": 500, "scaleV": 500});
            s.art.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
        }
        vectorcraft_brush::store(&mut d, &brushes);
        let (line, near) = least_scattered(&d);
        d.symbols.push(Symbol { dynamic: false, name: "Dots".into(), art: Arc::new(line) });
        let mut far = 0.0f64;
        for i in 0..64 {
            let xf = Affine::translate((f64::from(i) * 20.0, 0.0));
            let instance = Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "Dots".into(), xf });
            let (exact, estimate) = exact_and_estimate(&d, &instance);
            assert_holds(estimate.unwrap(), exact.unwrap(), "a turned copy");
            far = far.max(off_path(exact.unwrap()));
        }
        assert!(far > near + 5.0, "a copy reaches {far} pt, the source {near} pt");
    }

    /// Art along a path that an instance lengthens is longer, and its effect reaches farther. A
    /// repeat of such an instance past the placement budget is measured with it.
    #[test]
    fn a_repeat_past_the_budget_holds_the_effects_of_art_an_instance_enlarges() {
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let mut art = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, -1.0, 10.0, 1.0)), look);
        let params = serde_json::json!({"scaleH": 500, "scaleV": 500});
        art.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
        let brush = vectorcraft_brush::ArtBrush { art, ..Default::default() };
        let mut d = Document::new(200.0, 100.0);
        vectorcraft_brush::store(&mut d, &[vectorcraft_brush::Brush { name: "Scatter".into(), kind: vectorcraft_brush::BrushKind::Art(brush) }]);
        d.symbols.push(Symbol { dynamic: false, name: "Line".into(), art: Arc::new(scatter_line(0.0, 10.0)) });
        let instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Line".into(), xf: Affine::scale(10.0) });
        let spec = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(instance)], 100.0, 100.0);
        let (exact, estimate) = exact_and_estimate(&d, &Node::new(NodeId(4), NodeKind::Repeat(spec)));
        assert_holds(estimate.unwrap(), exact.unwrap(), "the repeat");
    }

    /// Past the placement budget, art scaled in proportion widens as much as an instance lengthens
    /// its path, as the instance keeps the stroke's weight, and a blend of straight lines gets no
    /// room for corners.
    #[test]
    fn estimates_past_the_budget_stay_near_the_art() {
        let square = |y: f64| {
            let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, y, 10.0, y + 10.0)), look)
        };
        let art = vectorcraft_brush::ArtBrush { art: square(-5.0), scale: vectorcraft_brush::ArtScale::Proportional, ..Default::default() };
        let source = Some(vectorcraft_brush::CornerSource::AutoSliced);
        let pattern = vectorcraft_brush::PatternBrush { side: square(-5.0), outer_source: source, inner_source: source, ..Default::default() };
        let mut d = Document::new(200.0, 100.0);
        let brushes = [("Art", vectorcraft_brush::BrushKind::Art(art)), ("Pattern", vectorcraft_brush::BrushKind::Pattern(pattern))];
        vectorcraft_brush::store(&mut d, &brushes.map(|(name, kind)| vectorcraft_brush::Brush { name: name.into(), kind }));
        let line = |brush: &str, y: f64| {
            let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
            look.stroke_mut().unwrap().brush = Some(brush.into());
            Node::path(NodeId(2), shapes::line(Point::new(0.0, y), Point::new(10.0, y)), look)
        };
        d.symbols.push(Symbol { dynamic: false, name: "Wide".into(), art: Arc::new(line("Art", 0.0)) });
        let instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Wide".into(), xf: Affine::scale(10.0) });
        let children = vec![Arc::new(line("Pattern", 0.0)), Arc::new(line("Pattern", 50.0))];
        let blend = Node::new(NodeId(4), NodeKind::Blend { children, spec: Default::default() });
        for (what, n) in [("an instance 10 times as large", instance), ("a blend of lines", blend)] {
            let (exact, estimate) = exact_and_estimate(&d, &n);
            let (exact, estimate) = (exact.unwrap(), estimate.unwrap());
            assert_holds(estimate, exact, what);
            assert!(exact.y0 - estimate.y0 < 40.0, "above {what}: {estimate:?} for {exact:?}");
            assert!(estimate.y1 - exact.y1 < 40.0, "below {what}: {estimate:?} for {exact:?}");
        }
    }

    /// Past the placement budget, a repeat of a line with a wide scatter brush, or of an instance
    /// with such a line, leaves the room for brush art once: 107 pt for the farthest copy, and √2
    /// times that for copies that turn.
    #[test]
    fn a_repeat_past_the_budget_leaves_the_room_for_brush_art_once() {
        let mut d = scatter_doc();
        let line = scatter_line(0.0, 10.0);
        d.symbols.push(Symbol { dynamic: false, name: "Dots".into(), art: Arc::new(line.clone()) });
        let instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Dots".into(), xf: Affine::IDENTITY });
        for (what, source) in [("a line", line), ("an instance", instance)] {
            let repeat = Node::new(NodeId(4), NodeKind::Repeat(vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(source)], 100.0, 100.0)));
            let (exact, estimate) = exact_and_estimate(&d, &repeat);
            let estimate = estimate.unwrap();
            assert_holds(estimate, exact.unwrap(), what);
            let paths = repeat.visual_bounds_with(&d.symbol_boxes()).unwrap();
            for room in [paths.x0 - estimate.x0, paths.y0 - estimate.y0, estimate.x1 - paths.x1, estimate.y1 - paths.y1] {
                assert!((107.0..160.0).contains(&room), "{what}: {room} pt of room");
            }
        }
    }

    /// A Repeater that fits its copies to the cells of a grid can enlarge a path too short for a
    /// scatter brush, and the copies draw brush art. Their strokes keep their weight, so the art
    /// reaches no farther than on a path of that length.
    #[test]
    fn a_repeater_past_the_budget_holds_art_its_source_is_too_short_for() {
        let d = scatter_doc();
        let boundary = Node::path(NodeId(3), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
        let mut spec = vectorcraft_doc::RepeatSpec::repeater(vec![Arc::new(scatter_line(0.0, 4.0))], Arc::new(boundary));
        let vectorcraft_doc::RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        (grid.extent_w, grid.extent_h, grid.clipped) = (40.0, 40.0, false);
        let repeater = Node::new(NodeId(4), NodeKind::Repeat(spec));
        let (exact, estimate) = exact_and_estimate(&d, &repeater);
        let (exact, estimate) = (exact.unwrap(), estimate.unwrap());
        assert_holds(estimate, exact, "the Repeater");
        // The least room a brush is given, the room for the farthest copy turned by 45°, and the
        // farthest that the copies' art can lie inside the paths' box.
        assert!(exact.y0 - estimate.y0 < 400.0, "{estimate:?} for {exact:?}");
    }

    /// The backdrop of a Repeater can enlarge the copies it fits to cells. Art scaled in proportion
    /// widens as much as the copy's path lengthens, 16 times here: to 80 pt on each side.
    #[test]
    fn a_repeater_past_the_budget_holds_art_its_backdrop_enlarges() {
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let art = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, -5.0, 10.0, 5.0)), look);
        let brush = vectorcraft_brush::ArtBrush { art, scale: vectorcraft_brush::ArtScale::Proportional, ..Default::default() };
        let mut d = Document::new(200.0, 100.0);
        vectorcraft_brush::store(&mut d, &[vectorcraft_brush::Brush { name: "Scatter".into(), kind: vectorcraft_brush::BrushKind::Art(brush) }]);
        let boundary = Node::path(NodeId(3), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
        let mut spec = vectorcraft_doc::RepeatSpec::repeater(vec![Arc::new(scatter_line(0.0, 10.0))], Arc::new(boundary));
        let vectorcraft_doc::RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        (grid.extent_w, grid.extent_h, grid.clipped) = (40.0, 40.0, false);
        grid.backdrop.scaling = vectorcraft_doc::repeater::BackdropMode::BackdropContent;
        (grid.backdrop.scale_min, grid.backdrop.scale_max) = (400.0, 400.0);
        let repeater = Node::new(NodeId(4), NodeKind::Repeat(spec));
        let (exact, estimate) = exact_and_estimate(&d, &repeater);
        let (exact, paths) = (exact.unwrap(), repeater.visual_bounds_with(&d.symbol_boxes()).unwrap());
        assert!(paths.y0 - exact.y0 > 60.0, "{exact:?} past {paths:?}");
        assert_holds(estimate.unwrap(), exact, "the Repeater");
    }

    /// Transform effects listed after a Rasterize effect enlarge the image with the brush art in it.
    /// The copies of such a path past the placement budget are measured with the larger art.
    #[test]
    fn copies_past_the_budget_hold_brush_art_in_an_enlarged_image() {
        let d = scatter_doc();
        let (line, _) = least_scattered(&d);
        let group = Node::group(NodeId(4), vec![Arc::new(line.clone())]);
        for (what, mut source) in [("a line", line), ("a group", group)] {
            for (id, params) in [("rasterize", serde_json::json!({})), ("distort.transform", serde_json::json!({"scaleH": 500, "scaleV": 500}))] {
                source.appearance.effects.push(vectorcraft_doc::Effect { id: id.into(), params, visible: true });
            }
            assert!(rasterize_stage(&d, &source).is_some(), "{what}: the Transform effect places an image");
            let mut spec = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(source)], 100.0, 100.0);
            let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut spec.kind else { panic!("a grid repeat") };
            (*rows, *cols) = (1, 64);
            let (exact, estimate) = exact_and_estimate(&d, &Node::new(NodeId(3), NodeKind::Repeat(spec)));
            // A copy lies up to 100 pt off its line, five times as far in the enlarged image.
            let far = off_path(exact.unwrap());
            assert!(far > 400.0, "{what}: a copy draws {far} pt away");
            assert_holds(estimate.unwrap(), exact.unwrap(), what);
        }
    }

    /// The effects of a brush's art are measured once for all the strokes the brush paints.
    #[test]
    fn the_effects_of_brush_art_are_measured_once_per_brush() {
        let mut d = scatter_doc();
        let mut brushes = vectorcraft_brush::library(&d);
        for brush in &mut brushes {
            let vectorcraft_brush::BrushKind::Scatter(s) = &mut brush.kind else { panic!("a scatter brush") };
            let params = serde_json::json!({"radius": 40});
            s.art.appearance.effects.push(vectorcraft_doc::Effect { id: "blur.gaussian".into(), params, visible: true });
        }
        vectorcraft_brush::store(&mut d, &brushes);
        let symbols = d.symbol_boxes();
        let measure = Measure {
            symbols: &symbols,
            brushes: &Default::default(),
            brush_effects: Default::default(),
            left: &Cell::new(0),
            estimated: None,
            reach: Default::default(),
            depth: 0,
            mounted: false,
            inline_depth: Cell::new(0),
            in_step: Cell::new(false),
            nested_blends: Cell::new(PLACEMENTS),
            symbol_brushes: Default::default(),
            file_brushes: &RefCell::new(HashMap::new()),
            contours: Default::default(),
        };
        measure.object(&scatter_line(0.0, 10.0));
        // A second measurement takes what the first one kept.
        for past in measure.brush_effects.borrow_mut().values_mut() {
            assert!(*past > 1.0, "the blur reaches {past} pt");
            *past = 5000.0;
        }
        measure.object(&scatter_line(50.0, 4.0));
        assert_eq!(measure.brush_effects.borrow().len(), 1);
        let past = measure.reach.get().past();
        assert!(past > 5000.0, "{past}");
    }

    fn assert_holds(estimate: Rect, exact: Rect, what: &str) {
        let held = estimate.union(exact);
        let off = (estimate.x0 - held.x0).max(estimate.y0 - held.y0).max(held.x1 - estimate.x1).max(held.y1 - estimate.y1);
        assert!(off < 1e-6, "{what}: {estimate:?} does not hold {exact:?}");
    }

    /// A brush with random variation draws another variation along each copy of a path. Past the
    /// placement budget, a repeat, moved symbol instances and enlarged inline graphics whose source
    /// draws close to its path are measured as far as their copies can draw.
    #[test]
    fn copies_past_the_budget_hold_every_variation_of_a_random_brush() {
        let mut d = scatter_doc();
        let (line, near) = least_scattered(&d);
        let mut spec = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(line.clone())], 100.0, 100.0);
        let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut spec.kind else { panic!("a grid repeat") };
        (*rows, *cols) = (1, 64);
        let (exact, estimate) = exact_and_estimate(&d, &Node::new(NodeId(3), NodeKind::Repeat(spec)));
        let exact = exact.unwrap();
        // The square of a copy is 10 pt high, and the estimate allows for the source turned by 45°.
        let far = off_path(exact);
        assert!(far > near * 1.5 + 5.0, "a copy draws {far} pt away, the source {near} pt");
        assert_holds(estimate.unwrap(), exact, "the repeat");

        d.symbols.push(Symbol { dynamic: false, name: "Dots".into(), art: Arc::new(line) });
        for i in 0..64 {
            let xf = Affine::translate((0.0, f64::from(i) * 20.0));
            let instance = Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "Dots".into(), xf });
            let (exact, estimate) = exact_and_estimate(&d, &instance);
            assert_holds(estimate.unwrap(), exact.unwrap(), "a moved instance");
            let style = CharStyle { size: 200.0, ..Default::default() };
            let mut t = TextObject::point(Point::new(0.0, f64::from(i) * 20.0), "A", style.clone());
            t.runs.push(TextRun::inline(InlineArt::new("Dots"), style));
            let (exact, estimate) = exact_and_estimate(&d, &Node::new(NodeId(5), NodeKind::Text(Box::new(t))));
            assert_holds(estimate.unwrap(), exact.unwrap(), "an inline graphic");
        }
    }

    /// A symbol whose path is too short for a scatter brush to draw a copy has no brush art, and an
    /// instance that enlarges it does. Past the placement budget the instance is measured with it,
    /// and so is a repeat of the instance.
    #[test]
    fn an_enlarged_instance_past_the_budget_holds_art_its_symbol_is_too_short_for() {
        let mut d = scatter_doc();
        let short = scatter_line(0.0, 4.0);
        assert_eq!(brush_art_bounds(&d.symbol_boxes(), &short), None, "the first copy is 5 pt along the path");
        d.symbols.push(Symbol { dynamic: false, name: "Short".into(), art: Arc::new(short) });
        let xf = Affine::scale(4.0);
        let instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Short".into(), xf });
        let (exact, estimate) = exact_and_estimate(&d, &instance);
        assert_holds(estimate.unwrap(), exact.unwrap(), "the enlarged instance");
        let spec = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(instance)], 100.0, 100.0);
        let (exact, estimate) = exact_and_estimate(&d, &Node::new(NodeId(4), NodeKind::Repeat(spec)));
        assert_holds(estimate.unwrap(), exact.unwrap(), "a repeat of the enlarged instance");
    }

    /// Past the placement budget, the brush art of an inline graphic in type turned by 45° has room for
    /// the turned corners of its 50 pt reach, also when the symbol's natural size is a tenth of its art.
    #[test]
    fn the_estimated_brush_reach_of_an_inline_graphic_allows_for_turned_type() {
        let (mut doc, mut node) = inline_nib_file();
        doc.unknown.insert(vectorcraft_doc::SYMBOL_SIZES.into(), serde_json::json!({ "Nib": [2.0, 2.0] }));
        let NodeKind::Text(t) = &mut node.kind else { panic!("type") };
        t.xf = Affine::rotate(std::f64::consts::FRAC_PI_4);
        let symbols = doc.symbol_boxes();
        let measure = Measure {
            symbols: &symbols,
            brushes: &Default::default(),
            brush_effects: Default::default(),
            left: &Cell::new(0),
            estimated: None,
            reach: Default::default(),
            depth: 0,
            mounted: false,
            inline_depth: Cell::new(0),
            in_step: Cell::new(false),
            nested_blends: Cell::new(PLACEMENTS),
            symbol_brushes: Default::default(),
            file_brushes: &RefCell::new(HashMap::new()),
            contours: Default::default(),
        };
        measure.object(&node);
        let reach = measure.reach.get().past();
        assert!(reach >= 70.0, "the room for the turned reach: {reach}");
    }
}
