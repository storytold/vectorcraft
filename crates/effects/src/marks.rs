//! Effect → Crop Marks: live trim marks in the Registration colour around the object, which follow
//! it as it moves or changes size. The renderer, the exporters ([`crate::bake_document`]) and
//! Expand Appearance draw the object as [`crop_marks_art`]. Marks listed before a Transform effect
//! that makes copies are part of each copy ([`carried_marks`]).

use std::borrow::Cow;
use std::cell::Cell;
use std::collections::HashSet;
use std::sync::Arc;

use craft_geom::kurbo::{ParamCurve, ParamCurveExtrema};
use craft_geom::{Affine, Homography, PathData, Point, Rect, shapes};
use vectorcraft_doc::color::{Color, Paint};
use vectorcraft_doc::live::{PlacementCharges, RepeaterCharges, reserve_placement_work};
pub use vectorcraft_doc::marks::CROP_MARKS;
use vectorcraft_doc::marks::{MarkStyle, TrimMarks};
use vectorcraft_doc::{
    Appearance, AppearanceItem, Document, Effect, LineJoin, Node, NodeId, NodeKind, StrokeLayer, SymbolBoxes, TextKind, TextObject,
};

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

/// Does `n` carry a visible Crop Marks effect whose marks go around each copy that a later Transform
/// effect makes ([`crate::outer_effects`])?
pub(crate) fn has_carried_crop_marks(n: &Node) -> bool {
    let effects = &n.appearance.effects;
    let from = effects.len() - crate::outer_effects(n).len();
    effects.iter().take(from).any(draws_marks)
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
/// the marks of an object with a 3D effect are drawn above the art that it draws ([`crop_marks_art`]),
/// those around each of its copies included, and the copies of its solids carry none.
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

/// [`art_bounds`] of `art`, evaluated art, with its symbol instances as the effects in their symbols draw
/// them.
fn symbol_art_bounds(doc: Option<&Document>, art: &Node) -> Option<Rect> {
    let drawn = doc.and_then(|d| drawn_reshaped_symbols(&d.symbol_boxes(), art));
    art_bounds(doc, drawn.as_ref().unwrap_or(art))
}

/// The drawn art when `art` contains a symbol instance with reshaped members.
fn drawn_reshaped_symbols(symbols: &SymbolBoxes, art: &Node) -> Option<Node> {
    if !crate::preview::shows_reshaped_symbol(symbols, art) {
        return None;
    }
    outside_copy_room(|| drawn_marks_art(symbols, art, false))
}

/// Does `n` have bounds in `doc` that Crop Marks can go around?
pub(crate) fn has_marked_bounds(doc: &Document, n: &Node) -> bool {
    let Some(at) = outer_marks(n) else { return art_bounds(Some(doc), n).is_some() };
    marked_bounds(Some(doc), &with_inline_boxes(Some(doc), n), at).flatten().is_some()
}

/// The marks that the effects of `source`, those of an object listed before a Transform effect that
/// makes copies, draw around `piece`, the art they make of the object: around what the piece
/// paints, without the reach of its raster effects and the marks already in it, in the style of the
/// last visible Crop Marks effect that an earlier copying Transform effect does not carry. Those of
/// type, and of a group or layer holding type, whose shapes no effect changes go around the type's
/// own box, such as its area frame, as they do when it has no copies, and where only Transform
/// effects change them, around that box as they place it ([`type_box_bounds`]). A painted type path whose own
/// effects change its shape is in `piece` as they draw it ([`draw_type_paths`]), and the marks leave out the
/// characters without paint beside it. The marks have the id of `source` and its
/// [`vectorcraft_doc::NodeExtras::untold_marks`], and `piece` is left without Crop Marks effects. They go
/// around `measured` in place of `piece` when it is given ([`measured_art`]). `None` when there are no
/// such marks or nothing to go around.
pub(crate) fn carried_marks(doc: Option<&Document>, source: &Node, piece: &mut Node, measured: Option<&Node>) -> Option<Node> {
    let (at, _) = outer_marks(source)?;
    piece.appearance.effects.retain(|e| e.id != CROP_MARKS);
    let shown = || with_measured_paint(&with_inline_boxes(doc, source)).into_owned();
    let reshaped_symbols = doc.is_some_and(|d| crate::preview::shows_reshaped_symbol(&d.symbol_boxes(), source));
    let measure_piece = reshaped_symbols && crate::has_geometry(&source.appearance.effects);
    let bounds = if holds_type(source) && keeps_shape(source) && !reshaped_symbols && !draws_three_d(doc, source) {
        art_bounds(doc, &shown())
    } else if let Some(boxes) = type_box_bounds(doc, &shown()) {
        Some(boxes)
    } else if let Some(bounds) = doc.filter(|d| !measure_piece && marks_reshaped_type(d, source)).and_then(|d| reshaped_type_bounds(d, &shown())) {
        Some(bounds)
    } else {
        // The evaluated piece supplies the bounds of earlier geometry effects and copies.
        let mut piece = without_carried_marks(measured.unwrap_or(piece));
        if doc.is_some() && holds_unpainted_letters(&piece) {
            remove_unpainted_letters(piece.to_mut(), false);
        }
        symbol_art_bounds(doc, &with_measured_paint(&with_inline_boxes(doc, &piece)))
    };
    let mut marks = marks_around(source, at, bounds?);
    if source.extras().untold_marks {
        marks.extras_mut().untold_marks = true;
    }
    Some(marks)
}

/// What `art` makes of `n` with the hidden fills and strokes that Crop Marks go around shown
/// ([`with_measured_paint`]), to measure in place of the art of `n`. `None` when `n` holds none.
pub(crate) fn measured_art(n: &Node, art: impl FnOnce(&Node) -> Node) -> Option<Node> {
    match with_measured_paint(n) {
        Cow::Owned(shown) => Some(outside_copy_room(|| art(&shown))),
        Cow::Borrowed(_) => None,
    }
}

/// Does `item` draw ([`crate::draws`]), or is it hidden for Crop Marks to go around
/// ([`AppearanceItem::measure_for_marks`]) and would paint if it were shown? The marks are listed and
/// carried by copies alike with both.
pub(crate) fn draws_or_measured(item: &AppearanceItem) -> bool {
    crate::draws(item) || (item.measure_for_marks() && crate::paints_when_shown(item))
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
pub(crate) fn reshapes_type_path(n: &Node) -> bool {
    reshaped_type_path_source(n).is_some()
}

/// The painted type path whose effects change its shape.
fn reshaped_type_path_source(n: &Node) -> Option<Node> {
    n.type_path_shape().filter(|path| path.appearance.items.iter().any(|i| crate::draws_effects(path, i)) && !keeps_shape(path))
}

/// Does `n` hold visible type that [`reshapes_type_path`], or is it such type?
fn holds_reshaped_type_path(n: &Node) -> bool {
    reshapes_type_path(n) || n.children().into_iter().flatten().any(|c| c.visible && holds_reshaped_type_path(c))
}

/// Do the marks that copies of `n` carry go around `n` as [`reshaped_type_bounds`] measures it: does it hold
/// such type ([`holds_reshaped_type_path`]), or does it show such type in a symbol and have no geometry or
/// Pathfinder effects of its own?
fn marks_reshaped_type(d: &Document, n: &Node) -> bool {
    let shows_symbols = || crate::reshape::geometry_effects(n).is_empty() && !crate::has_pathfinder(n);
    holds_reshaped_type_path(n) || shows_symbols() && crate::preview::holds_reshaped_type_path(&d.symbol_boxes(), n)
}

/// Is `n` a group or layer that holds such type, or shows it in a symbol
/// ([`crate::preview::holds_reshaped_type_path`]), and that only Transform effects of its own change as a
/// whole? Not one that clips or takes the shapes of its members.
pub(crate) fn places_reshaped_type(symbols: &SymbolBoxes, n: &Node) -> bool {
    let x = n.extras();
    let plain = x.shaper.is_none() && !x.compound_shape && x.measured_as.is_none();
    plain
        && matches!(n.kind, NodeKind::Group { clip: false, .. } | NodeKind::Layer { clip: false, .. })
        && !n.appearance.effects.iter().any(|e| e.visible && crate::is_geometry(&e.id) && !places(e))
        && crate::preview::holds_reshaped_type_path(symbols, n)
}

/// Does `n`, or a visible member of it at any depth, have a 3D effect that takes its art
/// ([`crate::takes_three_d_art`])? The symbols come from `doc`.
fn draws_three_d(doc: Option<&Document>, n: &Node) -> bool {
    crate::takes_three_d_art(doc, n) || n.children().into_iter().flatten().any(|c| c.visible && draws_three_d(doc, c))
}

/// The index of the object-level 3D effect that sets the cutoff for crop marks. A visible Revolve
/// on the object or on a visible fill or stroke limits the search to object-level Revolve, even
/// when the item has no paint. `None` if no matching effect takes the art.
fn three_d_index(d: &Document, n: &Node) -> Option<usize> {
    let found: fn(&str) -> bool = if crate::has_revolve(n) { crate::is_revolve } else { crate::is_three_d };
    n.appearance.effects.iter().position(|e| e.visible && found(&e.id)).filter(|_| crate::takes_three_d_art(Some(d), n))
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
    !crate::has_geometry(&n.appearance.effects) && only_places(n) && n.children().into_iter().flatten().all(|c| !c.visible || keeps_shape(c))
}

/// Is `e` a visible Transform effect?
fn places(e: &Effect) -> bool {
    e.visible && e.id == "distort.transform"
}

/// Does no effect of `n` itself but its Transform effects change a shape ([`keeps_shape`], which looks at
/// the members as well)?
fn only_places(n: &Node) -> bool {
    !n.appearance.effects.iter().any(|e| e.visible && crate::is_geometry(&e.id) && !places(e))
        && !crate::has_pathfinder(n)
        && !n.combines_letters()
        && !reshapes_type_path(n)
        && !n.appearance.items.iter().any(|i| crate::draws_effects(n, i) && crate::has_geometry(i.effects()))
        && !n.clipping_path().is_some_and(|c| crate::clip::clip_takes_geometry(c, true))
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

/// The index in [`marks_apart`]'s list (paint order, lowest first) of the original object's marks,
/// when there is no room for the copies. Follows the same order as [`marked_copies`]: each
/// Transform that copies with `"above"` keeps the original before its copies; `"below"` (default)
/// moves it after them.
fn original_mark(effects: &[Effect], t: usize) -> usize {
    let (mut total, mut orig, mut listed) = (0_usize, 0_usize, false);
    for e in effects.iter().take(t.saturating_add(1)).filter(|e| e.visible) {
        listed |= draws_marks(e);
        if e.id == "distort.transform" {
            let p = crate::merged_params(&e.id, &e.params);
            let copies = crate::distort::transform_map(Rect::ZERO, &p, 0).1;
            if copies > 0 {
                if std::mem::take(&mut listed) {
                    orig = total;
                    total = total.saturating_add(1);
                }
                if !crate::distort::TransformOptions::of(&p).copies_above {
                    orig = orig.saturating_add(copies.saturating_mul(total));
                }
                total = total.saturating_mul(copies.saturating_add(1));
            }
        }
    }
    orig
}

/// `piece` with its `marks` ([`carried_marks`]) as one object to copy: a group of both with the id
/// of the marks, marked as one ([`vectorcraft_doc::NodeExtras::carries_marks`]) for the art of a live
/// object, where all three have the id 0. `piece` as it is without marks.
pub(crate) fn with_marks(piece: Node, marks: Option<Node>) -> Node {
    let Some(marks) = marks else { return piece };
    let mut both = Node::group(marks.id, vec![Arc::new(piece), Arc::new(marks)]);
    both.extras_mut().carries_marks = true;
    both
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
    with_marks(piece, Some(marks))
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

/// [`uncounted`], in which the copies that effects make do not count toward a writer's room for them
/// ([`vectorcraft_doc::live::with_copy_room`]) either. Where no copies are made, `measure` makes none.
pub(crate) fn outside_copy_room<T>(measure: impl FnOnce() -> T) -> T {
    // Asking takes no room and is not noted as a copy made or left out.
    let room = vectorcraft_doc::live::CopyRoom::now();
    let copies = draws_copies();
    room.put_back();
    uncounted(|| if copies { vectorcraft_doc::live::without_copy_room(measure) } else { measure() })
}

/// Run `measure`, which makes art only to place marks or copies and which is made again where it is
/// drawn: the symbol art, images and Repeaters in it do not count toward the limits on them, nor its
/// objects toward a placement limit on those of the result ([`PlacementCharges`]).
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
    let marks = marks_of_copies(&art, n, t)?;
    let boxes: Vec<Rect> = marks.iter().filter_map(|m| m.visual_bounds()).collect();
    let first = *boxes.first()?;
    let alike = |b: &Rect| (b.width() - first.width()).abs() < 1e-6 && (b.height() - first.height()).abs() < 1e-6;
    let offsets: Vec<_> = boxes.iter().map(|b| b.origin() - first.origin()).collect();
    if boxes.len() != marks.len() || !boxes.iter().all(alike) || !crate::bake::apart(&offsets, first) {
        return None;
    }
    Some(if draws_copies() {
        marks
    } else {
        let at = original_mark(&n.appearance.effects, t);
        marks.into_iter().nth(at).into_iter().collect()
    })
}

/// The marks that the copies of `n` carry in `art`, which the effects of `n` make of it, in paint order,
/// lowest first. `t` is the index of the last effect that makes copies. `None` when a copy with marks is missing.
fn marks_of_copies(art: &Node, n: &Node, t: usize) -> Option<Vec<Arc<Node>>> {
    let mut marks = vec![];
    art.walk(&mut |c| marks.extend(marked_copy(c).filter(|_| c.id == n.id).map(|(_, m)| m.clone())));
    (marks.len() == marked_copies(&n.appearance.effects, t)).then_some(marks)
}

/// The marks around each copy that a Transform effect makes of `n`, an object with a 3D effect or type or a
/// symbol instance in perspective, when Crop Marks is listed before that effect: one group of the lines
/// around all the copies, with the id of `n`. They are moved, turned and scaled with the copies, as those
/// that copies carry are ([`carried_marks`]), and are projected with copies in perspective. The flag tells
/// whether Crop Marks is also listed after the copies, around all of them.
///
/// `None` for other objects, without marks before the copies, where `n` is drawn without copies, where its
/// copies carry no effects ([`crate::copies_carry_raster`]), where the 3D effect builds nothing or
/// is on a fill or stroke, for symbol art in perspective that shows 3D effects, when the copies with their
/// marks go past a limit and when the art or its marks reach past the horizon.
fn copied_marks(d: &Document, n: &Node) -> Option<(Node, bool)> {
    let effects = &n.appearance.effects;
    let copying = effects.iter().rposition(crate::reshape::makes_copies)?;
    if !effects.iter().take(copying).any(draws_marks) || !draws_copies() {
        return None;
    }
    let mut source = n.clone();
    source.visible = true;
    let source = with_measured_paint(&source);
    let (marks, listed, t, plane) = outside_copy_room(|| {
        if crate::takes_three_d_art(Some(d), &source) {
            // The solids are drawn upright, also those of an object in perspective.
            let solids = crate::three_d_bounds_art_in(Some(d), &source)?;
            let t = crate::reshape::copied_container_raster_at(&solids)?;
            let art = crate::evaluate_container(Some(d), &solids)?;
            return Some((marks_of_copies(&art, &solids, t)?, solids, t, None));
        }
        let flat = crate::reshape::unprojected(&source).filter(|_| !crate::preview::holds_three_d(&d.symbol_boxes(), &source))?;
        let t = crate::reshape::copied_raster_at(&flat)?;
        let art = match flat.kind {
            NodeKind::SymbolInstance { .. } => crate::reshape::own_effects_art(Some(d), &flat)?,
            _ => crate::reshape(Some(d), &flat, None)?,
        };
        let plane = n.projection();
        if plane.is_some_and(|h| reaches_past_horizon(&art, &h, &d.symbol_boxes())) {
            return None;
        }
        Some((marks_of_copies(&art, &flat, t)?, flat, t, plane))
    })?;
    let lines: Vec<Arc<Node>> = marks.iter().filter_map(|m| m.children()).flatten().cloned().collect();
    if lines.is_empty() {
        return None;
    }
    let mut group = Node::group(n.id, lines);
    group.name = Some(TrimMarks::GROUP_NAME.into());
    if plane.is_some() {
        crate::reshape::project_onto_plane(&mut group, n, Some(d));
    }
    let around = listed.appearance.effects.iter().skip(t + 1).any(draws_marks);
    Some((group, around))
}

/// Check anchors and curve extrema nearest the horizon in the direction of the projection denominator.
fn path_reaches_past_horizon(path: &PathData, h: &Homography) -> bool {
    let [x, y, _] = h.0[2];
    let scale = x.abs().max(y.abs()).max(f64::MIN_POSITIVE);
    let along = Affine::new([x / scale, 0.0, y / scale, 0.0, 0.0, 0.0]);
    path.subpaths.iter().any(|sp| {
        sp.anchors.iter().any(|a| h.apply(a.p).is_none())
            || (x != 0.0 || y != 0.0)
                && (0..sp.segment_count()).filter(|&i| !sp.segment_is_line(i)).any(|i| {
                    let curve = sp.segment(i);
                    (along * curve).extrema().into_iter().any(|t| h.apply(curve.eval(t)).is_none())
                })
    })
}

/// Test paths (including carried mark lines) and the bounds corners of other leaves.
/// A clipping path bounds what its group or layer draws.
fn reaches_past_horizon(art: &Node, h: &Homography, symbols: &SymbolBoxes) -> bool {
    if !art.visible || art.is_guide() {
        return false;
    }
    if art.clips() {
        return art.clipping_path().is_some_and(|clip| reaches_past_horizon(clip, h, symbols));
    }
    match &art.kind {
        NodeKind::Path { path, .. } => path_reaches_past_horizon(path, h),
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } | NodeKind::Compound { children, .. } => {
            children.iter().any(|child| reaches_past_horizon(child, h, symbols))
        }
        _ => art.geometric_bounds_with(symbols).is_some_and(|r| {
            let corners = [(r.x0, r.y0), (r.x1, r.y0), (r.x0, r.y1), (r.x1, r.y1)];
            corners.into_iter().any(|(x, y)| h.apply(Point::new(x, y)).is_none())
        }),
    }
}

/// `n` with the hidden fills and strokes that are in it for Crop Marks to go around
/// ([`AppearanceItem::measure_for_marks`]) shown with their own effects, including the arrowheads of
/// each copy. The effects of a group of clipping pieces use the bounds of all its pieces
/// ([`vectorcraft_doc::NodeExtras::measured_as`]), so the shown paint does not move its copies. The
/// fills and strokes of the groups around a [`vectorcraft_doc::NodeExtras::measured_piece`] paint it
/// too.
fn with_measured_paint(n: &Node) -> Cow<'_, Node> {
    fn holds(n: &Node) -> bool {
        n.extras().measured_piece
            || n.appearance.items.iter().any(AppearanceItem::measure_for_marks)
            || n.children().into_iter().flatten().any(|c| holds(c))
    }
    fn show(n: &mut Node) {
        if n.extras().measured_piece {
            let mut extras = n.extras_mut();
            (extras.operand_instance, extras.measured_piece) = (false, false);
        }
        if n.appearance.items.iter().any(AppearanceItem::measure_for_marks) {
            for item in &mut n.appearance.items {
                match item {
                    AppearanceItem::Fill(f) if f.measure_for_marks => (f.visible, f.measure_for_marks) = (true, false),
                    AppearanceItem::Stroke(s) if s.measure_for_marks => {
                        (s.visible, s.measure_for_marks, s.measure_in_clip_fill) = (true, false, false);
                    }
                    _ => {}
                }
            }
        }
        for child in n.children_mut().into_iter().flatten() {
            if holds(child) {
                show(Arc::make_mut(child));
            }
        }
    }
    if !holds(n) {
        return Cow::Borrowed(n);
    }
    let mut shown = n.clone();
    show(&mut shown);
    Cow::Owned(shown)
}

/// Remove from `n` the hidden fills and strokes that are in it for Crop Marks to go around
/// ([`AppearanceItem::measure_for_marks`]). An object in it with visible Crop Marks of its own keeps
/// them, for its marks.
pub fn remove_measured_paint(n: &mut Node) {
    fn holds(n: &Node) -> bool {
        !has_crop_marks(n)
            && (n.appearance.items.iter().any(AppearanceItem::measure_for_marks) || n.children().into_iter().flatten().any(|c| holds(c)))
    }
    if !holds(n) {
        return;
    }
    if n.appearance.items.iter().any(AppearanceItem::measure_for_marks) {
        n.appearance.items.retain(|i| !i.measure_for_marks());
    }
    for child in n.children_mut().into_iter().flatten() {
        if holds(child) {
            remove_measured_paint(Arc::make_mut(child));
        }
    }
}

/// Remove from the groups in `n` and in the opacity masks in it the copies whose bounds their effects
/// use ([`vectorcraft_doc::NodeExtras::measured_as`]), for art that becomes objects of a document: the
/// objects can be edited, and those copies would stay as they were. The effects that are to run on the
/// art before that need the copies.
pub fn remove_measured_groups(n: &mut Node) {
    fn holds(n: &Node) -> bool {
        let x = n.extras();
        x.measured_as.is_some() || x.mask.as_deref().is_some_and(|m| holds(&m.art)) || n.children().into_iter().flatten().any(|c| holds(c))
    }
    if n.extras().measured_as.is_some() {
        n.extras_mut().measured_as = None;
    }
    if let Some(m) = n.extras_if_any().and_then(|x| x.mask.as_mut()).filter(|m| holds(&m.art)) {
        remove_measured_groups(Arc::make_mut(&mut m.art));
    }
    for child in n.children_mut().into_iter().flatten() {
        if holds(child) {
            remove_measured_groups(Arc::make_mut(child));
        }
    }
}

/// The bounds that the marks of `n` listed at `at` go around where effects change the shapes that `n`
/// draws; its outer effects start at `from` ([`outer_marks`]). The effects listed before the marks,
/// those of the fills and strokes and those of the members count. Of the effects listed after them a
/// Transform effect without copies does, as it moves the object, and so do those listed before such an
/// effect, which places the object about what they draw. A Pathfinder effect combines the members before
/// any Transform effect runs, so with such an effect after the marks it counts wherever it is listed. Type
/// whose letters keep their shapes counts with its own box ([`type_box_bounds`]). A 3D effect of `n` counts
/// wherever it is listed ([`three_d_index`]), with the effects before it, which shape what it builds.
/// `None` where no effect in `n`, or in the symbols it shows, changes a shape: the marks then go around the
/// object as it is stored. An evaluated result without bounds is `Some(None)`.
fn drawn_bounds(d: &Document, n: &Node, (at, from): (usize, usize)) -> Option<Option<Rect>> {
    let at = three_d_index(d, n).map_or(at, |three_d| at.max(three_d));
    let symbols = d.symbol_boxes();
    let mut source = n.clone();
    source.visible = true;
    let effects = &n.appearance.effects;
    // The effects before `end` place the object. Without Transform Objects, an effect moves none.
    let moves = |e: &Effect| places(e) && !crate::reshape::makes_copies(e) && crate::distort::TransformOptions::of(&e.params).objects;
    let end = effects.iter().rposition(moves).map_or(at, |last| at.max(last + 1));
    let counts = |i: usize, e: &Effect| {
        let runs = if crate::is_pathfinder(&e.id) { i < end || at < end } else { i < end || !crate::is_geometry(&e.id) };
        runs && (i < from || e.id != CROP_MARKS)
    };
    if (at..end).any(|i| effects.get(i).is_some_and(crate::reshape::makes_copies)) {
        // Later transforms use the raster effects from the full list for their reference points.
        crate::raster::pin_list(&mut source.appearance.effects);
        let source = with_measured_paint(&source);
        // Type and symbol instances in perspective are copied and moved flat, and projected afterward.
        let flat = crate::reshape::unprojected(&source).filter(|_| !draws_three_d(Some(d), &source));
        let art = outside_copy_room(|| {
            let mut art = original_art(d, flat.as_ref().unwrap_or(&source), (at, from), end);
            if flat.is_some() {
                crate::reshape::project_onto_plane(&mut art, &source, Some(d));
            }
            art
        });
        return Some(art.visual_bounds_with(&symbols));
    }
    let mut listed = 0..;
    source.appearance.effects.retain(|e| listed.next().is_some_and(|i| counts(i, e)));
    let source = with_measured_paint(&source);
    if keeps_shape(&source) && !draws_three_d(Some(d), &source) && !crate::preview::shows_reshaped_symbol(&symbols, &source) {
        return None;
    }
    if let Some(boxes) = type_box_bounds(Some(d), &source) {
        return Some(Some(boxes));
    }
    let art = || drawn_marks_art(&symbols, &source, false);
    // Outlines of type that is drawn as type take no room for copies.
    let outlines = crate::bake::holds_type(&source) && draws_copies();
    let art = uncounted(|| if outlines { vectorcraft_doc::live::without_copy_room(art) } else { art() });
    Some(art?.visual_bounds_with(&symbols))
}

/// Preview art of `n` with its clipping paths, and the type whose painted type path has effects that
/// reshape it, as those effects draw them, at every depth of its groups and layers and of the symbol art
/// in it, and with the art that 3D effects build. The characters of such type that paint nothing are left
/// out unless `whole` includes all characters or an enclosing group or layer paints them. Where the effects
/// of that fill or stroke move or reshape what it paints, the art has the painted characters and not those
/// that they were made of.
fn drawn_marks_art(symbols: &SymbolBoxes, n: &Node, whole: bool) -> Option<Node> {
    let solids = draws_three_d(Some(symbols.document()), n) || crate::preview::shows_reshaped_symbol(symbols, n);
    let draw = if solids { crate::preview::drawn_solids_art } else { crate::preview::drawn_art };
    let _letters = MarkedLetters::enter();
    let type_art = |object: &Node, painted: bool| reshaped_type_art(symbols, object, painted, whole);
    let mut drawn = match crate::group::with_clips_and_type_drawn(symbols, n, false, &type_art) {
        Some(art) => draw(symbols, &art).unwrap_or(art),
        None => draw(symbols, n)?,
    };
    // The fills and strokes that `draw` made art of are no longer on their groups.
    if !whole && holds_unpainted_letters(&drawn) {
        remove_unpainted_letters(&mut drawn, false);
    }
    Some(drawn)
}

/// The bounds of `n`, which [`holds_reshaped_type_path`], as [`drawn_marks_art`] draws it, without the marks
/// that copies in it carry.
fn reshaped_type_bounds(d: &Document, n: &Node) -> Option<Rect> {
    let symbols = d.symbol_boxes();
    let art = outside_copy_room(|| drawn_marks_art(&symbols, &without_outer_crop_marks(n), false))?;
    without_carried_marks(&art).visual_bounds_with(&symbols)
}

thread_local! {
    /// Do the outlines of type mark the characters that Crop Marks leave out ([`MarkedLetters`])?
    static MARKED_LETTERS: Cell<bool> = const { Cell::new(false) };
}

/// While it lives, the outlines that effects make of type mark the characters without a paint beside a type
/// path whose own effects change its shape ([`vectorcraft_doc::NodeExtras::unpainted_letters`]).
pub(crate) struct MarkedLetters {
    outer: bool,
}

impl MarkedLetters {
    fn enter() -> Self {
        Self { outer: MARKED_LETTERS.replace(true) }
    }

    /// For the art of an object with `effects` that a Transform effect copies: its copies carry marks when one
    /// of `effects` draws them ([`carried_marks`]).
    pub(crate) fn for_marks_among(effects: &[Effect]) -> Option<Self> {
        effects.iter().any(draws_marks).then(Self::enter)
    }

    /// End `letters`, and take the marks on characters out of `art`, unless art around it is still measured.
    pub(crate) fn leave(letters: Option<Self>, art: &mut Node) {
        /// Is a character in `n` marked, one in an opacity mask included?
        fn marked(n: &Node) -> bool {
            let x = n.extras();
            x.unpainted_letters || x.mask.as_ref().is_some_and(|m| marked(&m.art)) || n.children().into_iter().flatten().any(|c| marked(c))
        }
        fn clear(n: &mut Node) {
            if let Some(x) = n.extras_if_any() {
                x.unpainted_letters = false;
                if let Some(m) = x.mask.as_mut().filter(|m| marked(&m.art)) {
                    clear(Arc::make_mut(&mut m.art));
                }
            }
            for c in n.children_mut().into_iter().flatten().filter(|c| marked(c)) {
                clear(Arc::make_mut(c));
            }
        }
        if letters.is_some_and(|letters| !letters.outer) && marked(art) {
            clear(art);
        }
    }
}

impl Drop for MarkedLetters {
    fn drop(&mut self) {
        MARKED_LETTERS.set(self.outer);
    }
}

/// Mark those of `letters`, the outlines of the characters of type `n`, that paint nothing, while
/// [`MarkedLetters`] asks for it. Inline graphics and type that clips are left as they are.
pub(crate) fn mark_unpainted_letters(n: &Node, letters: &mut [Arc<Node>]) {
    if MARKED_LETTERS.get() && !letters.is_empty() && !n.is_clipping_path() && reshapes_type_path(n) {
        mark_letters(letters);
    }
}

/// Mark those of `letters` that paint nothing, outside inline graphics.
fn mark_letters(letters: &mut [Arc<Node>]) {
    for c in letters.iter_mut().filter(|c| !c.extras().inline_art) {
        if crate::is_unpainted_path(c) {
            Arc::make_mut(c).extras_mut().unpainted_letters = true;
        } else if matches!(c.kind, NodeKind::Group { .. }) {
            mark_letters(Arc::make_mut(c).children_mut().map(Vec::as_mut_slice).unwrap_or_default());
        }
    }
}

/// Mark `piece`, which a Pathfinder operation made of `from`, when [`mark_unpainted_letters`] marked `from`.
pub(crate) fn keep_letter_mark(from: &Node, piece: &mut Node) {
    if from.extras().unpainted_letters {
        piece.extras_mut().unpainted_letters = true;
    }
}

/// Mark `art`, what an envelope bends in place of `n`, when `n` is a symbol instance, while
/// [`MarkedLetters`] asks for it: the fills and strokes of the groups around the envelope do not paint the
/// characters in it, and those of the groups in the envelope do.
pub(crate) fn mark_bent_instance(n: &Node, art: &mut Node) {
    if MARKED_LETTERS.get() && matches!(n.kind, NodeKind::SymbolInstance { .. }) && matches!(art.kind, NodeKind::Group { .. }) {
        art.extras_mut().unpainted_letters = true;
    }
}

/// Does `n` hold characters that [`mark_unpainted_letters`] marked, or art that [`mark_bent_instance`] did?
fn holds_unpainted_letters(n: &Node) -> bool {
    n.extras().unpainted_letters || n.children().into_iter().flatten().any(|c| holds_unpainted_letters(c))
}

/// Remove the characters in `art` that [`mark_unpainted_letters`] marked, except those that a group or layer
/// around them in `art` paints, or one around `art` (`painted`). That paint does not reach the art of a
/// symbol instance. Only the paint around `art` stops at an instance that an envelope bent
/// ([`mark_bent_instance`]). Inline graphics and clip groups in `art` stay as they are.
fn remove_unpainted_letters(art: &mut Node, painted: bool) {
    /// `outside` and `inside`: do the fills and strokes around the whole art, and those of the groups in it
    /// around `art`, paint `art`?
    fn remove(art: &mut Node, outside: bool, inside: bool) {
        let x = art.extras();
        if x.inline_art || art.clips() {
            return;
        }
        let instance = x.drawn_instance || x.operand_instance || x.symbol_art;
        let bent = x.unpainted_letters && matches!(art.kind, NodeKind::Group { .. });
        if bent && outside && !inside {
            art.extras_mut().symbol_art = true;
        }
        let outside = outside && !instance && !bent;
        let inside = (inside && !instance) || crate::group::has_own_paint(art);
        let Some(pieces) = art.children_mut() else { return };
        pieces.retain(|c| outside || inside || !(c.extras().unpainted_letters && crate::is_unpainted_path(c)));
        for c in pieces.iter_mut().filter(|c| holds_unpainted_letters(c)) {
            remove(Arc::make_mut(c), outside, inside);
        }
    }
    remove(art, painted, false);
}

/// The art that the geometry effects of `n` make of it, for a symbol instance, a group, a layer and an
/// Intertwine group with such effects, or that live object `n` makes of its objects, without the characters
/// that paint nothing beside a type path whose own effects reshape it, unless a group or layer around `n`
/// paints them (`painted`). The 3D effects in the symbols that `n` shows are drawn before the effects of `n`
/// where the canvas does so. `None` when it holds no such type, and when it draws no art.
fn made_type_art(symbols: &SymbolBoxes, n: &Node, painted: bool) -> Option<Node> {
    if !crate::preview::holds_reshaped_type_path(symbols, n) {
        return None;
    }
    let doc = Some(symbols.document());
    let instance = matches!(n.kind, NodeKind::SymbolInstance { .. });
    let live = matches!(n.kind, NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_));
    let art = if instance {
        crate::reshape::own_effects_art(doc, n)
    } else {
        let solids = crate::preview::holds_three_d(symbols, n);
        let own_art = if solids { crate::preview::drawn_own_solids_art } else { crate::preview::drawn_own_art };
        own_art(symbols, n).or_else(|| live.then(|| crate::expanded_live_group(doc, n)))
    }?;
    let mut art = without_carried_marks(&art).into_owned();
    remove_unpainted_letters(&mut art, painted && !instance);
    if instance {
        art.extras_mut().operand_instance = true;
    }
    art.visible = n.visible;
    Some(art)
}

/// Type `n` as a group of its painted type path, as the effects of that path's fills and strokes draw it,
/// and the outlines of its characters that paint, or of them all where a group around it paints them
/// (`painted`) or the measurement takes the `whole` type. Type with geometry effects of its own gives the
/// art that they make of both, in which the path keeps the effects of its fills and strokes. Another object
/// gives the art it draws without such characters ([`made_type_art`]). `None` where no effect reshapes the
/// path, for an object with a 3D effect, and for another object than type with `whole`.
fn reshaped_type_art(symbols: &SymbolBoxes, n: &Node, painted: bool, whole: bool) -> Option<Node> {
    let doc = symbols.document();
    if draws_three_d(Some(doc), n) {
        return None;
    }
    if !matches!(n.kind, NodeKind::Text(_)) {
        return if whole { None } else { made_type_art(symbols, n, painted) };
    }
    let painted = painted || whole;
    if crate::preview::reshapes(n) {
        let art = reshaped_type_path_source(n).and_then(|_| crate::reshape(Some(doc), n, None))?;
        let mut art = without_carried_marks(&art).into_owned();
        remove_unpainted_letters(&mut art, painted);
        return Some(art);
    }
    let path = crate::reshape::own_effects_art(Some(doc), &reshaped_type_path_source(n)?)?;
    let mut text = n.clone();
    if let NodeKind::Text(t) = &mut text.kind {
        t.type_path_paint = None;
    }
    let mut pieces = vec![Arc::new(without_carried_marks(&path).into_owned())];
    if let Some(mut letters) = crate::outline_text_with_graphics(doc, &text) {
        if let Some(outlines) = letters.children_mut() {
            outlines.retain(|c| painted || !crate::is_unpainted_path(c));
            if !whole {
                mark_letters(outlines);
            }
        }
        pieces.push(Arc::new(letters));
    }
    let mut art = Node::group(n.id, pieces);
    art.visible = n.visible;
    Some(art)
}

/// The original art and any copies made before the marks. Later effects place this art, with type
/// boxes where only Transform effects reshape the type, about the bounds of the full art. Pathfinder
/// effects combine the members before the copies are made, wherever they are listed.
fn original_art(d: &Document, n: &Node, (at, from): (usize, usize), end: usize) -> Node {
    let symbols = d.symbol_boxes();
    let mut listed = n.appearance.effects.iter().take(end).enumerate();
    let mut source = n.clone();
    source.appearance.effects.clear();
    let mut copying = None;
    for (i, e) in listed.by_ref() {
        if i >= at && crate::reshape::makes_copies(e) {
            let combining = n.appearance.effects.iter().skip(i + 1).filter(|e| crate::is_pathfinder(&e.id));
            source.appearance.effects.extend(combining.cloned());
            copying = Some(e);
            break;
        }
        if i < from || e.id != CROP_MARKS {
            source.appearance.effects.push(e.clone());
        }
    }
    let shown = drawn_marks_art(&symbols, &source, false);
    let Some(copying) = copying else { return shown.unwrap_or(source) };
    // The characters without paint beside a reshaped type path get no marks, and effects still use them.
    let (shown, full) =
        if crate::preview::holds_reshaped_type_path(&symbols, &source) { (shown, drawn_marks_art(&symbols, &source, true)) } else { (None, shown) };
    let later: Vec<Effect> = listed.filter(|(_, e)| e.id != CROP_MARKS && !crate::is_pathfinder(&e.id)).map(|(_, e)| e.clone()).collect();
    let boxes =
        if holds_type(&source) && !draws_three_d(Some(d), &source) && later.iter().all(|e| !e.visible || places(e) || !crate::is_geometry(&e.id)) {
            box_type(Some(&symbols), &source).map(|boxes| {
                let art = draw_type_boxes(Some(d), &boxes);
                let art = drawn_reshaped_symbols(&symbols, &art).unwrap_or(art);
                without_carried_marks(&art).into_owned()
            })
        } else {
            None
        };
    let full = Arc::new(full.unwrap_or(source));
    let mut original = Node::group(n.id, vec![boxes.or(shown).map_or_else(|| Arc::clone(&full), Arc::new)]);
    let mut reference = Node::group(n.id, vec![full]);
    let mut copying = Some(copying);
    // Copy only the reference. Between copies, apply the same effects to both sets of art.
    for segment in later.split_inclusive(crate::reshape::makes_copies) {
        let (effects, next_copy) = match segment.split_last() {
            Some((last, before)) if crate::reshape::makes_copies(last) => (before, Some(last)),
            _ => (segment, None),
        };
        if let Some(copy) = copying {
            reference = place_marks_stage(d, reference, std::slice::from_ref(copy));
        }
        if !effects.is_empty() {
            original.extras_mut().measured_as = Some(Arc::new(reference.clone()));
            original = place_marks_stage(d, original, effects);
            if next_copy.is_some() {
                reference = place_marks_stage(d, reference, effects);
            }
        }
        copying = next_copy;
    }
    original
}

/// Apply one segment to the art, keeping the previous art if the result exceeds the drawing depth.
fn place_marks_stage(d: &Document, mut art: Node, effects: &[Effect]) -> Node {
    let before = art.appearance.effects.len();
    art.appearance.effects.extend_from_slice(effects);
    let drawn = crate::evaluate_container(Some(d), &art);
    art.appearance.effects.truncate(before);
    art.extras_mut().measured_as = None;
    if let Some(drawn) = drawn {
        if !vectorcraft_doc::depth::nested_deeper(drawn.children().map_or(&[], Vec::as_slice), 1) {
            return drawn;
        }
        crate::note_incomplete_effect();
    }
    art
}

/// Draw the effects of the boxes and of the other members beside them.
fn draw_type_boxes(doc: Option<&Document>, boxes: &Node) -> Node {
    crate::evaluate_container(doc, boxes).unwrap_or_else(|| {
        let mut art = boxes.clone();
        crate::group::members_as_drawn(doc, &mut art);
        art
    })
}

/// The bounds of `n` with each type box, such as its area frame, moved and copied with the art when only
/// Transform effects reshape the type and its enclosing groups or layers ([`box_type`]). `None` for other objects, and
/// where a limit leaves out copies of the art: the boxes, which cost less, can have more of them.
fn type_box_bounds(doc: Option<&Document>, n: &Node) -> Option<Rect> {
    if !holds_type(n) || draws_three_d(doc, n) {
        return None;
    }
    let symbols = doc.map(Document::symbol_boxes);
    let boxes = box_type(symbols.as_ref(), n)?;
    let draw = |n: &Node| {
        if matches!(n.kind, NodeKind::Text(_)) {
            return crate::reshape(doc, n, None);
        }
        Some(draw_type_boxes(doc, n))
    };
    let (_, short) = crate::noting_incomplete_effects(|| outside_copy_room(|| draw(n)));
    if short {
        return None;
    }
    let art = outside_copy_room(|| draw(&boxes))?;
    symbol_art_bounds(doc, &without_carried_marks(&art))
}

/// The box of type `n` that holds `t`, as a filled path: its area frame, its path or the box of its lines,
/// turned as the type is, with a stroke as wide as its paint reaches. For type that clips or is in
/// perspective, and where the paint reaches further one way than the other, a box of its visual bounds.
fn type_area(symbols: Option<&SymbolBoxes>, n: &Node, t: &TextObject) -> Node {
    let filled = |path: PathData| Node::path(n.id, path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let Some(bounds) = symbols.map_or_else(|| n.visual_bounds(), |symbols| n.visual_bounds_with(symbols)) else {
        return filled(PathData::new(vec![]));
    };
    let reach = t.bounds().filter(|_| n.projection().is_none() && !n.is_clipping_path()).and_then(|own| {
        let by = own.x0 - bounds.x0;
        let even = [own.y0 - bounds.y0, bounds.x1 - own.x1, bounds.y1 - own.y1].iter().all(|side| (side - by).abs() < 1e-6);
        even.then_some(by)
    });
    let Some(reach) = reach else {
        let mut area = filled(shapes::rectangle(bounds));
        area.set_clipping_path(n.is_clipping_path());
        return area;
    };
    let mut area = filled(match &t.kind {
        TextKind::Point => shapes::rectangle(t.cached_bounds.unwrap_or_else(|| t.estimate_bounds())),
        TextKind::Area { frame: path } | TextKind::OnPath { path, .. } => path.clone(),
    });
    area.transform(t.xf, false);
    if reach > 1e-6 {
        let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 2.0 * reach);
        stroke.join = LineJoin::Round;
        area.appearance.items.push(AppearanceItem::Stroke(stroke));
    }
    area
}

/// `n`, type or a group or layer holding some, with a filled box in place of each type ([`type_area`]).
/// The Transform effects of `n` and of the objects in it place the boxes about the reference box of the
/// letters ([`vectorcraft_doc::NodeExtras::measured_as`]). Members without type keep their effects.
/// Type in perspective with a Transform effect gives its box as that effect places it, projected
/// afterward. `None` where another effect reshapes the type or an enclosing group or layer, for
/// type that has a Transform effect and clips or holds inline graphics, and for type in
/// a Shaper group, a compound shape or a live object.
fn box_type(symbols: Option<&SymbolBoxes>, n: &Node) -> Option<Node> {
    if !only_places(n) {
        return None;
    }
    let moves = n.appearance.effects.iter().any(places);
    let mut still = n.clone();
    still.appearance.effects.clear();
    if let NodeKind::Text(t) = &n.kind {
        if moves && (n.is_clipping_path() || t.runs.iter().any(|r| r.inline.is_some())) {
            return None;
        }
        if let Some(flat) = crate::reshape::unprojected(n).filter(|_| moves) {
            let doc = symbols.map(SymbolBoxes::document);
            let boxes = box_type(symbols, &flat)?;
            let mut art = outside_copy_room(|| draw_type_boxes(doc, &boxes));
            crate::reshape::project_onto_plane(&mut art, n, doc);
            return Some(art);
        }
        let mut area = type_area(symbols, n, t);
        if !moves {
            area.visible = n.visible;
            return Some(area);
        }
        // The box and the letters are copied as the members of a group.
        let mut boxes = Node::group(n.id, vec![Arc::new(area)]);
        boxes.visible = n.visible;
        boxes.appearance.effects = n.appearance.effects.clone();
        still.visible = true;
        boxes.extras_mut().measured_as = Some(Arc::new(Node::group(n.id, vec![Arc::new(still)])));
        return Some(boxes);
    }
    let x = n.extras();
    let plain = x.shaper.is_none() && !x.compound_shape && x.measured_as.is_none();
    if !plain || !matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) {
        return None;
    }
    let mut boxes = n.clone();
    for c in boxes.children_mut().into_iter().flatten().filter(|c| c.visible) {
        if holds_type(c) {
            *c = Arc::new(box_type(symbols, c)?);
        }
    }
    if moves {
        boxes.extras_mut().measured_as = Some(Arc::new(still));
    }
    Some(boxes)
}

/// The bounds of the artwork at the Crop Marks effect, with `Some(None)` for empty evaluated art.
fn marked_bounds(doc: Option<&Document>, n: &Node, at: (usize, usize)) -> Option<Option<Rect>> {
    doc.and_then(|d| drawn_bounds(d, n, at)).or_else(|| art_bounds(doc, &with_measured_paint(n)).map(Some))
}

/// The art of an object with Crop Marks: a group (with the object's id, name and transparency) of
/// the object itself, without the effect, and the marks around its visual bounds (the last Crop
/// Marks effect's style). The marks go around what the effects listed before them draw, all the copies
/// of a Transform effect included, and the art of a 3D effect wherever it is listed ([`drawn_bounds`]).
/// Marks that each of those copies carries stay among the object's effects, and the marks here go around
/// the copies without them. Where the copies cannot carry the marks listed before them, those around each
/// copy are here ([`copied_marks`]). The symbols of instances are found in `doc`; without it, the marks go around
/// the object itself. The marks group is empty when the evaluated art has no bounds. `None` without a
/// visible Crop Marks effect around the whole object ([`has_outer_crop_marks`]) or when the stored art has no bounds to mark.
pub fn crop_marks_art(doc: Option<&Document>, n: &Node) -> Option<Node> {
    let (at, from) = outer_marks(n)?;
    let resolved = with_inline_boxes(doc, n);
    let mut object = without_outer_crop_marks(&resolved);
    // The group takes over the object's identity, hidden state, lock, transparency, mask and link:
    // shown or unlocked again, so are the object and its marks. A layer in it keeps its lock, which
    // the exporters read on layers alone.
    object.visible = true;
    object.locked &= object.is_layer();
    let marks = match doc.and_then(|d| copied_marks(d, &resolved)) {
        Some((copied, false)) => copied,
        copied => {
            let bounds = marked_bounds(doc, &resolved, (at, from))?;
            let mut marks = bounds.map_or_else(|| Node::group(n.id, vec![]), |bounds| marks_around(n, at, bounds));
            if let Some((mut copied, _)) = copied {
                if let (Some(lines), Some(around)) = (copied.children_mut(), marks.children_mut()) {
                    lines.append(around);
                }
                marks = copied;
            }
            marks
        }
    };
    remove_measured_paint(&mut object);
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
    use serde_json::json;
    use vectorcraft_doc::SliceOptions;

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
