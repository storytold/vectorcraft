//! Effect → Crop Marks: live trim marks in the Registration colour around the object, which follow
//! it as it moves or changes size. The renderer, the exporters ([`crate::bake_document`]) and
//! Expand Appearance draw the object as [`crop_marks_art`]. Marks listed before a Transform effect
//! that makes copies are part of each copy ([`carried_marks`]).

use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::Arc;

use craft_geom::Rect;
use vectorcraft_doc::live::{PlacementCharges, RepeaterCharges, reserve_placement_work};
pub use vectorcraft_doc::marks::CROP_MARKS;
use vectorcraft_doc::marks::{MarkStyle, TrimMarks};
use vectorcraft_doc::{AppearanceItem, Document, Effect, Node, NodeId, NodeKind, SymbolBoxes};

use crate::group::PlacedTotal;

/// Is `e` a visible Crop Marks effect?
pub(crate) fn draws_marks(e: &Effect) -> bool {
    e.visible && e.id == CROP_MARKS
}

/// Does `n` carry a visible Crop Marks effect?
pub fn has_crop_marks(n: &Node) -> bool {
    n.appearance.has_crop_marks()
}

/// Does `n` carry a visible Crop Marks effect whose marks go around its whole art, rather than
/// around each copy that a later Transform effect makes ([`crate::outer_effects`])?
pub fn has_outer_crop_marks(n: &Node) -> bool {
    outer_marks(n).is_some()
}

/// `n` without the Crop Marks effects whose marks go around its whole art
/// ([`has_outer_crop_marks`]). Those that its copies carry stay among its effects, as they count
/// against the limits on copied art ([`without_carried_marks`] takes them out of the art).
pub fn without_outer_crop_marks(n: &Node) -> Node {
    let from = outer_marks(n).map_or(usize::MAX, |(_, from)| from);
    let mut object = n.clone();
    let mut listed = 0..;
    object.appearance.effects.retain(|e| listed.next().is_some_and(|i| i < from) || e.id != CROP_MARKS);
    object
}

/// `solids`, the art that the 3D effect of an object builds, without its visible Crop Marks effects:
/// an object with a 3D effect has its marks around itself ([`crop_marks_art`]), wherever they are
/// listed, and the copies of its solids carry none.
pub(crate) fn solids_without_marks(mut solids: Node) -> Node {
    if has_crop_marks(&solids) {
        solids.appearance.effects.retain(|e| !draws_marks(e));
    }
    solids
}

/// The last visible Crop Marks effect among the [`crate::outer_effects`] of `n`: its index in the
/// effects of `n`, and the index the outer effects start at.
fn outer_marks(n: &Node) -> Option<(usize, usize)> {
    let effects = &n.appearance.effects;
    let at = effects.iter().rposition(draws_marks)?;
    let from = effects.len() - crate::outer_effects(n).len();
    (at >= from).then_some((at, from))
}

/// Resolve the boxes of clipping type before effects move or copy them. A box that already has
/// different bounds keeps its shape.
fn with_inline_boxes<'a>(doc: Option<&Document>, n: &'a Node) -> Cow<'a, Node> {
    fn has_box(n: &Node) -> bool {
        n.extras().marks_around.is_some() || n.children().into_iter().flatten().any(|c| has_box(c))
    }
    fn resolve(n: &mut Node, symbols: &SymbolBoxes) {
        let text = n.extras().marks_around.clone();
        if text.is_some() {
            n.extras_mut().marks_around = None;
        }
        if let Some(text) = text
            && let Some(path) = n.path_data_mut()
            && let Some(own) = path.bounds()
            && text.visual_bounds() == Some(own)
            && let Some(bounds) = text.visual_bounds_with(symbols)
        {
            *path = craft_geom::shapes::rectangle(bounds);
        }
        for child in n.children_mut().into_iter().flatten() {
            if has_box(child) {
                resolve(Arc::make_mut(child), symbols);
            }
        }
    }
    let Some(doc) = doc.filter(|_| has_box(n)) else { return Cow::Borrowed(n) };
    let mut art = n.clone();
    resolve(&mut art, &doc.symbol_boxes());
    Cow::Owned(art)
}

/// The marks that the effect of `n` at `at` draws around `bounds`, with the id of `n`.
fn marks_around(n: &Node, at: usize, bounds: Rect) -> Node {
    let style = n.appearance.effects.get(at).and_then(|e| e.params.get("style")?.as_str().and_then(MarkStyle::parse)).unwrap_or_default();
    TrimMarks::of(style).group(bounds, &mut || n.id)
}

/// The visual bounds of `art`, symbol instances measured by their art in `doc`.
fn art_bounds(doc: Option<&Document>, art: &Node) -> Option<Rect> {
    match doc {
        Some(d) => art.visual_bounds_with(&d.symbol_boxes()),
        None => art.visual_bounds(),
    }
}

/// Does `n` have bounds in `doc` that Crop Marks can go around?
pub(crate) fn has_marked_bounds(doc: &Document, n: &Node) -> bool {
    art_bounds(Some(doc), n).is_some()
}

/// The marks that the effects of `source`, those of an object listed before a Transform effect that
/// makes copies, draw around `piece`, the art they make of the object: around what the piece
/// paints, without the reach of its raster effects and the marks already in it, in the style of the
/// last visible Crop Marks effect that an earlier copying Transform effect does not carry. Those of
/// type, and of a group or layer holding type, whose shapes no effect changes go around the type's
/// own box, such as its area frame, as they do when it has no copies. A painted type path whose own
/// effects change its shape is in `piece` as they draw it ([`draw_type_paths`]). The marks
/// have the id of `source` and its [`vectorcraft_doc::NodeExtras::untold_marks`], and `piece` is left
/// without Crop Marks effects. `None` when there are no such marks or nothing to go around.
pub(crate) fn carried_marks(doc: Option<&Document>, source: &Node, piece: &mut Node) -> Option<Node> {
    let (at, _) = outer_marks(source)?;
    piece.appearance.effects.retain(|e| e.id != CROP_MARKS);
    let bounds = if holds_type(source) && keeps_shape(source) {
        art_bounds(doc, &with_inline_boxes(doc, source))
    } else {
        // The piece as each copy draws it.
        let piece = without_carried_marks(piece);
        art_bounds(doc, &with_inline_boxes(doc, &piece))
    };
    let mut marks = marks_around(source, at, bounds?);
    if source.extras().untold_marks {
        marks.extras_mut().untold_marks = true;
    }
    Some(marks)
}

/// Draw the painted type paths in `piece`, the art of `source` that a Transform effect is about to
/// copy, with the effects of their own that change their shape, so that each copy turns and scales
/// what those effects draw and its marks go around it.
pub(crate) fn draw_type_paths(doc: Option<&Document>, source: &Node, piece: &mut Node) {
    if holds_reshaped_type_path(source) {
        crate::group::members_as_drawn(doc, piece);
    }
}

/// Is `n` type whose painted type path ([`Node::type_path_shape`]) has effects of its own, or of its
/// fills and strokes, that change the shape it draws?
fn reshapes_type_path(n: &Node) -> bool {
    n.type_path_shape().is_some_and(|path| path.appearance.items.iter().any(|i| crate::draws_effects(&path, i)) && !keeps_shape(&path))
}

/// Does `n` hold visible type that [`reshapes_type_path`], or is it such type?
fn holds_reshaped_type_path(n: &Node) -> bool {
    reshapes_type_path(n) || n.children().into_iter().flatten().any(|c| c.visible && holds_reshaped_type_path(c))
}

/// Is `n` type, or does it hold some?
fn holds_type(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Text(_)) || n.children().into_iter().flatten().any(|c| holds_type(c))
}

/// Does no geometry or Pathfinder effect of `n`, its fills and strokes, its type path or its members
/// change a shape in it? The effects of a hidden member, and those of a fill or stroke that draws nothing
/// ([`crate::draws_effects`]), change none, except in a clipping path, which clips by them all
/// ([`crate::clip::clip_takes_geometry`]).
fn keeps_shape(n: &Node) -> bool {
    !crate::has_geometry(&n.appearance.effects)
        && !crate::has_pathfinder(n)
        && !n.combines_letters()
        && !reshapes_type_path(n)
        && !n.appearance.items.iter().any(|i| crate::draws_effects(n, i) && crate::has_geometry(i.effects()))
        && !n.clipping_path().is_some_and(|c| crate::clip::clip_takes_geometry(c, true))
        && n.children().into_iter().flatten().all(|c| !c.visible || keeps_shape(c))
}

/// Whether an object whose effects copy it is drawn with copies here: not where it is baked again
/// without any, to count what they hold ([`vectorcraft_doc::live::without_copies`]).
fn draws_copies() -> bool {
    vectorcraft_doc::live::EffectCopies::default().take(0)
}

/// How many copies with marks of their own ([`with_marks`]) the effects before and at `t`, a
/// Transform effect that makes copies, make in all.
fn marked_copies(effects: &[Effect], t: usize) -> usize {
    let (mut marks, mut listed) = (0_usize, false);
    for e in effects.iter().take(t.saturating_add(1)).filter(|e| e.visible) {
        listed |= draws_marks(e);
        if e.id == "distort.transform" {
            let copies = crate::distort::transform_map(Rect::ZERO, &crate::merged_params(&e.id, &e.params), 0).1;
            if copies > 0 {
                marks = marks.saturating_add(usize::from(std::mem::take(&mut listed))).saturating_mul(copies.saturating_add(1));
            }
        }
    }
    marks
}

/// `piece` with its `marks` ([`carried_marks`]) as one object to copy: a group of both with the id
/// of the marks. `piece` as it is without marks.
pub(crate) fn with_marks(piece: Node, marks: Option<Node>) -> Node {
    match marks {
        Some(marks) => Node::group(marks.id, vec![Arc::new(piece), Arc::new(marks)]),
        None => piece,
    }
}

/// `text`, the characters of type, with `frame`, its type path that only Crop Marks draw, as marks that
/// they carry ([`carrying`]).
pub(crate) fn with_frame_marks(text: Node, frame: Arc<Node>) -> Node {
    carrying(text, vec![frame])
}

/// `piece` with `boxes`, unpainted art whose own effects draw Crop Marks, as marks that it carries
/// ([`with_marks`]), also in the art of a live object, whose pieces have the id 0. The boxes keep their
/// effects and take the id of `piece`.
pub(crate) fn carrying(piece: Node, mut boxes: Vec<Arc<Node>>) -> Node {
    for c in &mut boxes {
        if c.id != piece.id {
            Arc::make_mut(c).id = piece.id;
        }
    }
    let mut marks = Node::group(piece.id, boxes);
    marks.name = Some(TrimMarks::GROUP_NAME.into());
    let mut both = with_marks(piece, Some(marks));
    both.extras_mut().carries_marks = true;
    both
}

/// The copy and its marks when `n` is a group that [`with_marks`] made. The three and the lines of the
/// marks share an id, which objects of a document never do, or did before print gave them ids of their own
/// ([`vectorcraft_doc::NodeExtras::told_pieces`]). The two copies of a path that an effect
/// makes share one too, so the marks have to be a group. Copies that live objects make have the id 0
/// and are told apart only where the group is marked ([`vectorcraft_doc::NodeExtras::carries_marks`]),
/// also once print gives them ids ([`copy_in_marks`]). An object and its 3D art in a group that the
/// art measures ([`vectorcraft_doc::NodeExtras::measured_by_last`]) share one as well, and are no copy.
fn marked_copy(n: &Node) -> Option<(&Arc<Node>, &Arc<Node>)> {
    copy_and_marks(n).filter(|(_, marks)| !marks.extras().untold_marks)
}

/// The copy and its marks when `n` is a group that [`with_marks`] made, also of an object whose marks are
/// not told apart from its shapes: under the id that print gave it
/// ([`vectorcraft_doc::NodeExtras::untold_marks`]), or under the id 0 with [`flagged_marks`]. Marks that
/// [`carrying`] gave are told under the id 0 too.
pub(crate) fn copy_in_marks(n: &Node) -> Option<(&Arc<Node>, &Arc<Node>)> {
    let flagged = || {
        let [piece, marks] = n.children()?.as_slice() else { return None };
        (marks.extras().clip_apart && marks.name.as_deref() == Some(TrimMarks::GROUP_NAME)).then_some((piece, marks))
    };
    if n.id == NodeId(0) && !n.extras().carries_marks { flagged() } else { copy_and_marks(n) }
}

/// `marks`, those that each copy of an object carries ([`carried_marks`]), flagged when they have
/// the id 0, for [`copy_in_marks`] to find them.
pub(crate) fn flagged_marks(mut marks: Node) -> Node {
    if marks.id == NodeId(0) {
        marks.extras_mut().clip_apart = true;
    }
    marks
}

/// The two members of `n`, a group that [`with_marks`] made of a copy with an id and its marks, or that
/// [`carrying`] made.
fn copy_and_marks(n: &Node) -> Option<(&Arc<Node>, &Arc<Node>)> {
    if n.extras().measured_by_last {
        return None;
    }
    let NodeKind::Group { children, clip: false } = &n.kind else { return None };
    let [piece, marks] = children.as_slice() else { return None };
    let NodeKind::Group { children: lines, clip: false } = &marks.kind else { return None };
    let named = marks.name.as_deref() == Some(TrimMarks::GROUP_NAME);
    let shared = || piece.id == n.id && marks.id == n.id && lines.iter().all(|l| l.id == n.id);
    // A group around a clip group and the stroke of its clipping type is marked too, and so is that clip group.
    let told = n.extras().told_pieces && !(piece.clips() && piece.extras().told_pieces);
    let ids_tell = n.id != NodeId(0) || n.extras().carries_marks;
    (ids_tell && named && (told || shared())).then_some((piece, marks))
}

/// Is `n`, in evaluated art, a copy with the crop marks it carries: a group of the copy, and of its
/// marks above it?
pub fn is_marked_copy(n: &Node) -> bool {
    marked_copy(n).is_some()
}

/// Is `n` a marked copy ([`is_marked_copy`]), or does it hold one?
fn holds_marked_copy(n: &Node) -> bool {
    is_marked_copy(n) || n.children().into_iter().flatten().any(|c| holds_marked_copy(c))
}

/// Which paths of `art` are lines of the marks that copies carry: their places among its paths and
/// compound paths in paint order, without guides and the triangles that clip the pieces of a warped
/// image ([`crate::reshape::is_drawn_piece`]), which the effects that leave those lines alone do not
/// count either, nor the paths of the members that the effect leaves whole, which `whole` tells. Only
/// Transform effects change the lines.
pub(crate) fn mark_lines(art: &Node, whole: fn(&Node) -> bool) -> HashSet<usize> {
    fn find(n: &Node, whole: fn(&Node) -> bool, in_marks: bool, drawn: bool, at: &mut usize, out: &mut HashSet<usize>) {
        let drawn = drawn || n.extras().drawn_object;
        match &n.kind {
            NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } => {
                if in_marks {
                    out.insert(*at);
                }
                *at += 1;
            }
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
                let marked = is_marked_copy(n);
                for (i, c) in children.iter().enumerate() {
                    if !(whole(c) || drawn && crate::reshape::is_drawn_piece(c)) {
                        find(c, whole, in_marks || (marked && i == 1), drawn, at, out);
                    }
                }
            }
            _ => {}
        }
    }
    let mut out = HashSet::new();
    find(art, whole, false, false, &mut 0, &mut out);
    out
}

/// Evaluated art `n` without the marks that copies in it carry, at every depth: each group that
/// [`with_marks`] made of a copy is that copy alone. Effects place art about its bounds without
/// those marks, and so are a group's own fills and strokes, clicks and outlines.
pub fn without_carried_marks(n: &Node) -> Cow<'_, Node> {
    fn strip(n: &mut Node) {
        while let Some(piece) = marked_copy(n).map(|(piece, _)| Node::clone(piece)) {
            *n = piece;
        }
        for c in n.children_mut().into_iter().flatten() {
            if holds_marked_copy(c) {
                strip(Arc::make_mut(c));
            }
        }
    }
    if !holds_marked_copy(n) {
        return Cow::Borrowed(n);
    }
    let mut out = n.clone();
    strip(&mut out);
    Cow::Owned(out)
}

/// Recolor evaluated art `n` with `recolor`, which changes paints alone, except the marks that
/// copies in it carry, at every depth: they stay in Registration, as the marks around a whole
/// object do.
pub(crate) fn keeping_marks(n: &mut Node, recolor: impl FnOnce(&mut Node)) {
    fn find(n: &Node, out: &mut Vec<Arc<Node>>) {
        if let Some((piece, marks)) = marked_copy(n) {
            find(piece, out);
            out.push(marks.clone());
            return;
        }
        for c in n.children().into_iter().flatten() {
            find(c, out);
        }
    }
    fn put_back(n: &mut Node, kept: &mut impl Iterator<Item = Arc<Node>>) {
        let marked = is_marked_copy(n);
        for (i, c) in n.children_mut().into_iter().flatten().enumerate() {
            if marked && i == 1 {
                if let Some(marks) = kept.next() {
                    *c = marks;
                }
            } else if holds_marked_copy(c) {
                put_back(Arc::make_mut(c), kept);
            }
        }
    }
    let mut kept = vec![];
    find(n, &mut kept);
    recolor(n);
    if !kept.is_empty() {
        put_back(n, &mut kept.into_iter());
    }
}

/// Is a visible raster effect that paints listed among the effects of `n` before the one at `t`? An
/// SVG filter without a filter to draw ([`crate::svg_filter::draws`]) paints nothing.
pub(crate) fn raster_before(n: &Node, t: usize) -> bool {
    let paints = |e: &Effect| e.id != crate::SVG_FILTER || crate::svg_filter::draws(&e.params);
    n.appearance.effects.iter().take(t).any(|e| e.visible && crate::is_raster(&e.id) && paints(e))
}

/// Can a fill or stroke of `n`, or an object in it, paint past the box that its crop marks go around
/// ([`carried_marks`]), which leaves out raster effects, 3D art, Vector Halftone, the members' own
/// crop marks and brush art: does one have such an effect or a stroke with a brush, does a symbol
/// that an instance or type shows have effects or brushes in its art, or is that art changed for the
/// instance? The path of type counts with its own fills, strokes and object effects. The object
/// effects of `n` itself are not looked at.
fn paints_past_marks(symbols: &SymbolBoxes, n: &Node) -> bool {
    let reaches = |effects: &[Effect]| {
        let past =
            |e: &Effect| crate::is_raster(&e.id) || crate::is_three_d(&e.id) || e.id == CROP_MARKS || e.id == crate::addons::halftone::HALFTONE;
        effects.iter().any(|e| e.visible && past(e))
    };
    let symbol_reaches = |name: &str| symbols.has_effects(name) || symbols.brush_width(name).is_some();
    // A type path without a fill or stroke that paints draws only what an effect such as a Rasterize
    // on white paints, and its own Crop Marks.
    let type_path_reaches = |path: &Node| {
        let effects = &path.appearance.effects;
        let object = if path.appearance.items.iter().any(crate::paints) {
            reaches(effects)
        } else {
            has_crop_marks(path) || crate::preview::needs_extent(&crate::raster_effects(effects))
        };
        object || paints_past_marks(symbols, path)
    };
    let shown = match &n.kind {
        NodeKind::SymbolInstance { symbol, .. } => symbol_reaches(symbol) || !n.extras().symbol_overrides.is_empty(),
        NodeKind::Text(t) => {
            t.runs.iter().filter_map(|r| r.inline.as_ref()).any(|a| symbol_reaches(&a.symbol))
                || n.type_path_shape().is_some_and(|path| type_path_reaches(&path))
        }
        _ => false,
    };
    let item_reaches = |i: &AppearanceItem| reaches(i.effects()) || matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some());
    shown
        || n.appearance.items.iter().any(|i| i.visible() && item_reaches(i))
        || n.children().into_iter().flatten().any(|c| c.visible && (reaches(&c.appearance.effects) || paints_past_marks(symbols, c)))
}

/// Run `measure`, which makes art only to place marks and which is made again where it is drawn: the
/// symbol art, images and Repeaters in it do not count toward the limits on them, nor its objects
/// toward a placement limit on those of the result ([`PlacementCharges`]).
fn uncounted<T>(measure: impl FnOnce() -> T) -> T {
    let (placed, nested, repeaters) = (PlacedTotal::placed(), crate::bake::nested_counts(), RepeaterCharges::now());
    let charges = PlacementCharges::now();
    let out = measure();
    // A limit that refused some of the art keeps its refusal: the marks would miss that art.
    if reserve_placement_work(|| 0) {
        charges.take_back();
    }
    PlacedTotal::restore(placed);
    crate::bake::restore_nested(nested);
    repeaters.take_back();
    out
}

/// The marks that the copies of `n` carry in the art it draws, which `art` gives, when they can be
/// drawn above all the copies: when no raster effect is listed among the effects before the one that
/// makes the copies, whose index is `t`, nothing in `n` paints past what the marks go around
/// ([`paints_past_marks`]), the art has every copy, and the marks around each copy are as large and
/// clear of those around the others. The symbols of instances are found in `d`. `None` otherwise.
/// Only the marks of that art are used, and the art is made again where `n` is drawn, so the symbol
/// art, images and Repeaters in it do not count toward the limits on them here. A writer's room for
/// copies ([`vectorcraft_doc::live::with_copy_room`]) neither limits its copies nor is taken by them:
/// the type outlined here is drawn as type. Where `n` is drawn without copies, the marks are those of
/// the original alone, when those of every copy can be drawn so.
pub(crate) fn marks_apart(d: &Document, n: &Node, t: usize, art: impl FnOnce() -> Option<Node>) -> Option<Vec<Arc<Node>>> {
    if raster_before(n, t) || paints_past_marks(&d.symbol_boxes(), n) {
        return None;
    }
    let art = uncounted(|| vectorcraft_doc::live::without_copy_room(art))?;
    let mut marks = vec![];
    art.walk(&mut |c| marks.extend(marked_copy(c).filter(|_| c.id == n.id).map(|(_, m)| m.clone())));
    let boxes: Vec<Rect> = marks.iter().filter_map(|m| m.visual_bounds()).collect();
    let first = *boxes.first()?;
    let alike = |b: &Rect| (b.width() - first.width()).abs() < 1e-6 && (b.height() - first.height()).abs() < 1e-6;
    let offsets: Vec<_> = boxes.iter().map(|b| b.origin() - first.origin()).collect();
    let every = marks.len() == marked_copies(&n.appearance.effects, t) && boxes.len() == marks.len();
    if !every || !boxes.iter().all(alike) || !crate::bake::apart(&offsets, first) {
        return None;
    }
    // The original is above its copies.
    Some(if draws_copies() { marks } else { marks.pop().into_iter().collect() })
}

/// The art of an object with Crop Marks: a group (with the object's id, name and transparency) of
/// the object itself, without the effect, and the marks around its visual bounds (the last Crop
/// Marks effect's style). Marks listed after a Transform effect that makes copies go around all the
/// copies the object draws, except with a 3D effect. Marks that each of those copies carries stay
/// among the object's effects, and the marks here go around the copies without them. The symbols of
/// instances are found in `doc`; without it, the marks go around the object itself. `None` without a
/// visible Crop Marks effect around the whole object ([`has_outer_crop_marks`]).
pub fn crop_marks_art(doc: Option<&Document>, n: &Node) -> Option<Node> {
    let (at, _) = outer_marks(n)?;
    let resolved = with_inline_boxes(doc, n);
    let mut object = without_outer_crop_marks(&resolved);
    // The group takes over the object's identity, hidden state, lock, transparency, mask and link:
    // shown or unlocked again, so are the object and its marks. A layer in it keeps its lock, which
    // the exporters read on layers alone.
    object.visible = true;
    object.locked &= object.is_layer();
    let before = n.appearance.effects.get(..at).unwrap_or_default();
    let copies = crate::geometry_makes_copies(before) && !crate::has_solid(n) && !crate::has_revolve(n);
    let drawn = doc.filter(|_| copies).and_then(|d| {
        let symbols = d.symbol_boxes();
        let art = || crate::preview::drawn_art(&symbols, &object);
        // Outlines of type that is drawn as type take no room for copies.
        let outlines = crate::bake::holds_type(&object) && draws_copies();
        let art = uncounted(|| if outlines { vectorcraft_doc::live::without_copy_room(art) } else { art() });
        art?.visual_bounds_with(&symbols)
    });
    let marks = marks_around(n, at, drawn.or_else(|| art_bounds(doc, &resolved))?);
    let mut g = Node::group(n.id, vec![]);
    (g.visible, g.locked) = (n.visible, n.locked);
    g.name = object.name.take();
    g.opacity = std::mem::replace(&mut object.opacity, 1.0);
    g.blend = std::mem::take(&mut object.blend);
    g.isolate = std::mem::take(&mut object.isolate);
    g.extras_mut().mask = object.extras_mut().mask.take();
    g.extras_mut().design_mask_link = object.extras_mut().design_mask_link.take();
    // The group of a graph's copy of a design is still that copy, so its mask follows the graph.
    if n.extras().graph_design_art {
        g.extras_mut().graph_design_art = true;
    }
    // The group carries the attributes. The object keeps tool data and slice options so the slice
    // follows the object's bounds without the marks.
    let slice = object.extras().slice.clone();
    crate::reshape::move_attributes(&mut object, &mut g);
    if slice.is_some() {
        g.extras_mut().slice = None;
        object.extras_mut().slice = slice;
    }
    if let Some(ch) = g.children_mut() {
        *ch = vec![Arc::new(object), Arc::new(marks)];
    }
    Some(g)
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::shapes;
    use serde_json::json;
    use vectorcraft_doc::{Appearance, SliceOptions};

    #[test]
    fn the_marks_surround_the_object_and_follow_it() {
        let mut n = Node::path(NodeId(7), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), Appearance::default_art());
        assert!(crop_marks_art(None, &n).is_none());
        n.opacity = 0.5;
        n.appearance.effects.push(Effect { id: CROP_MARKS.into(), params: json!({"style": "japanese"}), visible: true });
        let art = crop_marks_art(None, &n).unwrap();
        assert_eq!((art.id, art.opacity), (NodeId(7), 0.5));
        let [object, marks] = art.children().unwrap().as_slice() else { panic!() };
        assert!(object.appearance.effects.is_empty() && object.opacity == 1.0);
        assert_eq!(marks.children().unwrap().len(), 24, "Japanese marks");
        // Around the stroked bounds (0.5 outside the path), by the marks' reach.
        let reach = TrimMarks::of(MarkStyle::Japanese).reach() + 0.5;
        let b = art.visual_bounds().unwrap();
        assert!((b.x0 + reach).abs() < 2.0 && (b.x1 - 100.0 - reach).abs() < 2.0, "{b:?}");
        // Moved, the marks move along.
        n.transform(craft_geom::Affine::translate((40.0, 0.0)), false);
        let b2 = crop_marks_art(None, &n).unwrap().visual_bounds().unwrap();
        assert!((b2.x0 - b.x0 - 40.0).abs() < 1e-6);
        // Hidden and locked, the group alone is.
        (n.visible, n.locked) = (false, true);
        let art = crop_marks_art(None, &n).unwrap();
        let [object, marks] = art.children().unwrap().as_slice() else { panic!() };
        assert_eq!([art.visible, object.visible, marks.visible], [false, true, true]);
        assert_eq!([art.locked, object.locked, marks.locked], [true, false, false]);
    }

    /// The copies of an object that a live object made without an id carry marks that are not told apart,
    /// also under the id that print gives the object.
    #[test]
    fn copies_of_an_object_with_untold_marks_are_no_marked_copies() {
        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        let square = Node::path(NodeId(8), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        for (id, untold, told) in [(7, false, 2), (0, false, 0), (7, true, 0)] {
            let mut n = Node::group(NodeId(id), vec![Arc::new(square.clone())]);
            n.appearance.effects = vec![effect(CROP_MARKS, json!({})), effect("distort.transform", json!({"moveH": 200, "copies": 1}))];
            n.extras_mut().untold_marks = untold;
            let art = crate::evaluate_container(None, &n).unwrap();
            let (mut marks, mut copies) = (0, 0);
            art.walk(&mut |c| {
                marks += usize::from(c.name.as_deref() == Some(TrimMarks::GROUP_NAME));
                copies += usize::from(is_marked_copy(c));
            });
            assert_eq!((marks, copies), (2, told), "id {id}, untold: {untold}");
        }
    }

    /// The shadows in the copies that a first Transform effect makes turn with the copy that a second one
    /// makes of them, also when print gives a group without an id an id of its own.
    #[test]
    fn shadows_in_copies_with_untold_marks_turn_with_a_second_transform() {
        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        let square = Node::path(NodeId(8), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        for (id, untold) in [(7, false), (0, false), (7, true)] {
            let mut n = Node::group(NodeId(id), vec![Arc::new(square.clone())]);
            n.appearance.effects = vec![
                effect("stylize.dropShadow", json!({"x": 7, "y": 3})),
                effect(CROP_MARKS, json!({})),
                effect("distort.transform", json!({"moveH": 200, "copies": 1})),
                effect("distort.transform", json!({"rotate": 90, "copies": 1})),
            ];
            n.extras_mut().untold_marks = untold;
            let art = crate::evaluate_container(None, &n).unwrap();
            let mut offsets = vec![];
            art.walk(&mut |c| {
                for e in c.appearance.effects.iter().filter(|e| e.id == "stylize.dropShadow") {
                    offsets.push(["x", "y"].map(|key| e.params[key].as_f64().unwrap().round() as i64));
                }
            });
            offsets.sort_unstable();
            assert_eq!(offsets, [[3, -7], [3, -7], [7, 3], [7, 3]], "id {id}, untold: {untold}");
        }
    }

    #[test]
    fn crop_marks_group_carries_attributes_and_the_object_keeps_its_slice() {
        let mut n = Node::path(NodeId(7), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), Appearance::default_art());
        n.edit_attrs(|attrs| {
            attrs.svg_id = Some("art".into());
            attrs.url = "https://example.com/art".into();
        });
        n.extras_mut().slice = Some(Box::new(SliceOptions { name: "art-slice".into(), ..Default::default() }));
        n.appearance.effects.push(Effect { id: CROP_MARKS.into(), params: json!({}), visible: true });

        let art = crop_marks_art(None, &n).unwrap();
        let [object, _] = art.children().unwrap().as_slice() else { panic!() };
        assert_eq!(art.extras().attrs, n.extras().attrs);
        assert!(art.extras().slice.is_none());
        assert_eq!(object.extras().slice, n.extras().slice);
        assert!(object.extras().attrs.is_none());
    }

    /// A locked layer stays locked in the group with its marks.
    #[test]
    fn a_locked_layer_keeps_its_lock_among_its_marks() {
        let square = Node::path(NodeId(8), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), Appearance::default_art());
        let mut layer = Node::layer(NodeId(7), "Locked", vectorcraft_doc::LayerColor::Preset(0));
        *layer.children_mut().unwrap() = vec![Arc::new(square)];
        layer.appearance.effects.push(Effect { id: CROP_MARKS.into(), params: json!({}), visible: true });
        layer.locked = true;
        let art = crop_marks_art(None, &layer).unwrap();
        let [object, marks] = art.children().unwrap().as_slice() else { panic!() };
        assert!(object.is_layer());
        assert_eq!([art.locked, object.locked, marks.locked], [true, true, false]);
    }

    /// An effect that changes shapes counts when it is drawn or when a clipping path has it, shown or
    /// hidden: one on a hidden fill, on a fill without a paint or on a hidden member changes nothing.
    #[test]
    fn only_effects_that_are_drawn_or_clip_change_shapes() {
        let offset = || Effect { id: "path.offsetPath".into(), params: json!({"offset": 5}), visible: true };
        let fill = |visible: bool, paint: vectorcraft_color::Paint| {
            AppearanceItem::Fill(vectorcraft_doc::FillLayer { effects: vec![offset()], visible, ..vectorcraft_doc::FillLayer::new(paint) })
        };
        let square = |items: Vec<AppearanceItem>, effects: Vec<Effect>, visible: bool| {
            let appearance = Appearance { items, effects, ..Default::default() };
            let mut n = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), appearance);
            n.visible = visible;
            n
        };
        let ink = || vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
        let none = || vectorcraft_color::Paint::None;
        for (case, member, plain, clipping) in [
            ("no effect", square(vec![], vec![], true), true, true),
            ("a drawn fill", square(vec![fill(true, ink())], vec![], true), false, false),
            ("a hidden fill", square(vec![fill(false, ink())], vec![], true), true, false),
            ("a fill without a paint", square(vec![fill(true, none())], vec![], true), true, false),
            ("a shown member", square(vec![], vec![offset()], true), false, false),
            ("a hidden member", square(vec![], vec![offset()], false), true, false),
        ] {
            let mut group = Node::group(NodeId(2), vec![Arc::new(member)]);
            assert_eq!(keeps_shape(&group), plain, "{case}");
            if let NodeKind::Group { clip, .. } = &mut group.kind {
                *clip = true;
            }
            assert_eq!(keeps_shape(&group), clipping, "{case} of a clipping path");
        }
    }

    /// Give `n` and the objects in it ids from `next` on.
    fn renumber(n: &mut Node, next: &mut u64) {
        n.id = NodeId(*next);
        *next += 1;
        for c in n.children_mut().into_iter().flatten() {
            renumber(Arc::make_mut(c), next);
        }
    }

    /// The marks of a copy stay told apart from its shapes when the pieces get ids of their own, but for a
    /// copy with the id 0 of an object with Crop Marks, whose marks were not told apart before. Characters
    /// with the id 0 carry the marks of their frame.
    #[test]
    fn marks_stay_told_apart_under_ids_of_their_own() {
        let square = |id| Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        for (id, framed, told) in [(7, true, true), (0, true, true), (7, false, true), (0, false, false)] {
            let mut copy = if framed {
                with_frame_marks(square(id), Arc::new(square(id)))
            } else {
                let mut marks = Node::group(NodeId(id), vec![Arc::new(square(id))]);
                marks.name = Some(TrimMarks::GROUP_NAME.into());
                with_marks(square(id), Some(marks))
            };
            let what = format!("id {id}, marks of a type frame: {framed}");
            assert_eq!(is_marked_copy(&copy), told, "{what}, the ids that the pieces share");
            assert_eq!(copy_in_marks(&copy).is_some(), told, "{what}, the copy in its marks");
            crate::keep_pieces_told(&mut copy);
            renumber(&mut copy, &mut 20);
            assert_eq!(is_marked_copy(&copy), told, "{what}, ids of their own");
        }
    }

    /// A clip group stays told apart from the stroke that its clipping type paints beside it when the pieces
    /// get ids of their own. That stroke is no crop marks, whatever the name of the type.
    #[test]
    fn a_clip_group_stays_told_apart_from_the_stroke_of_its_clipping_type() {
        let square = |id| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art()));
        let mut inner = Node::group(NodeId(2), vec![square(3), square(4)]);
        inner.set_clips(true);
        let mut stroke = Node::group(NodeId(3), vec![square(3)]);
        stroke.name = Some(TrimMarks::GROUP_NAME.into());
        let mut art = Node::group(NodeId(2), vec![Arc::new(inner), Arc::new(stroke)]);
        crate::keep_pieces_told(&mut art);
        renumber(&mut art, &mut 20);
        let clip = crate::reshape::painted_clip_inner(&art).map(|inner| inner.id);
        assert_eq!(clip, Some(art.children().unwrap()[0].id), "the clip group is found");
        assert!(!is_marked_copy(&art), "the stroke is no crop marks");
    }

    /// The unlinked mask of a graph's copy of a design moves with the graph when the copy has become
    /// its art with crop marks. The mask of another object, and of a copy outside a graph, stays.
    #[test]
    fn the_unlinked_mask_of_a_design_copy_with_crop_marks_follows_the_graph() {
        let square = |id| Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        for (in_graph, design) in [(true, true), (true, false), (false, true)] {
            let mut copy = square(1);
            let mut mask = vectorcraft_doc::OpacityMask::new(square(2), true);
            mask.linked = false;
            copy.extras_mut().mask = Some(Box::new(mask));
            copy.extras_mut().graph_design_art = design;
            copy.appearance.effects.push(Effect { id: CROP_MARKS.into(), params: json!({}), visible: true });
            let mut graph = Node::group(NodeId(3), vec![Arc::new(crop_marks_art(None, &copy).unwrap())]);
            graph.extras_mut().graph = in_graph.then(Default::default);
            graph.transform(craft_geom::Affine::translate((40.0, 0.0)), false);
            let mask = graph.children().unwrap()[0].extras().mask.as_deref().unwrap();
            let want = if in_graph && design { 40.0 } else { 0.0 };
            assert_eq!(mask.art.geometric_bounds().unwrap().x0, want, "in a graph: {in_graph}, a design's copy: {design}");
            assert!(!mask.linked, "the mask stays unlinked");
        }
    }
}
