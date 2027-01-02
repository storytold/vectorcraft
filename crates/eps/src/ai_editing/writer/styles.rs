//! Art styles: objects whose appearance a plain path can't hold, written as their drawn look, the
//! object itself on `%_` lines and `1 (style) XW`; the styles they name and the Graphic Styles
//! panel's styles in `%AI9_BeginArtStyles`, and the panel's order in `%AI9_BeginArtStyleList` (see
//! [`crate::ai_editing`] for the form). Each style is read back before it is written
//! (an object's with [`crate::import::read_parsed_style`], the `.ai` reader's style parser and its
//! reading of a style with the object's own gradients; the panel's with
//! [`crate::import::read_panel_style`], its reading of a graphic style with the file's gradients and
//! patterns): one that reads back differently is not written, and an object is then written as its
//! drawn look alone. Style texts are kept parsed for the save, up to a limit ([`Parsed`]).

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write;
use std::sync::Arc;

use craft_geom::bez::subpaths;
use craft_geom::{Affine, BezPath, FillRule, PathData, Point, Rect, Shape};
use serde_json::Value;
use vectorcraft_brush::{BrushKind, Variation};
use vectorcraft_color::swatch::REGISTRATION;
use vectorcraft_color::{BlendMode, Color, Gradient, GradientGeom, GradientKind, GradientPaint, MidpointCurve, Paint};
use vectorcraft_doc::live::MAX_HOOK_DEPTH;
use vectorcraft_doc::pattern::MaskScope;
use vectorcraft_doc::swatches::{walk_with_mask_uses, walk_with_masks_once};
use vectorcraft_doc::{
    Appearance, AppearanceItem, ColorMode, Document, Effect, FillLayer, GraphicStyle, ImageObject, Knockout, Node, NodeId, NodeKind, PatternDef,
    RepeatKind, RepeatSpec, StrokeAlign, StrokeLayer, SymbolBoxes, TextKind, TextObject, random_transform,
};

use super::blends::LiveBlend;
use super::copies::{MAX_TRIES, long_text};
use super::envelopes::Record;
use super::folds::TileForm;
use super::meshes::StyledMesh;
use super::paints::{
    DefinitionsMark, GradientDefs, StylePatterns, curve_as_stops, keeps_its_place, midpoints_read, unplaced_gradient, writable_gradient,
    written_radial,
};
use super::{ImageEffects, ImageRoom, MAX_NEST, Writer, Xy, blend_code, clip_path, compound_path, hide, texts};
use crate::ai_ops;
use crate::gradient_key::gradient_key;
use crate::import::{GradientLook, GradientPlaces, GradientRow, ImageLook, MAX_PATH_WARPS, gradient_rows_to_place, type_gradient_places};
use crate::ps;

pub(in crate::ai_editing) const PANEL_STYLES: &str = "graphic styles with fills, strokes or effects the editing data can't hold as a graphic style (including gradients with a position of their own), with a name another style has, with names over 1,024 bytes, or past 4,096 styles, are left out of the editing data for other apps";
pub(in crate::ai_editing) const LARGE_CANVAS_STYLES: &str = "on a large canvas, objects whose appearance the editing data can't hold at the canvas's scale are written without an art style: their geometry effects are applied to the artwork, where they can no longer be edited, and their other effects are left out of the editing data for other apps";
pub(in crate::ai_editing) const DEFINITION_STYLES: &str = "on a large canvas, objects in the opacity masks of symbols and patterns whose appearance the editing data can't hold are written without an art style: their geometry effects are applied to the artwork, their other effects are left out, and their fills and strokes are written as separate objects in the editing data for other apps";
pub(in crate::ai_editing) const FOLDED_STYLES: &str = "objects in the opacity masks of patterns written as one repeat of their tiles are written without an art style in the editing data for other apps: a plain fill and stroke stay editable, but live effects and stacks of fills and strokes no longer stay together as one editable style";
pub(in crate::ai_editing) const PANEL_EMPTY: &str =
    "a Graphic Styles panel with no style written opens from the editing data with a new document's styles";
pub(in crate::ai_editing) const WARPED_PATHS: &str = "paths and compound paths with a Warp on the object, or a Warp or another geometry effect on a fill or stroke, are written as their drawn look, without these effects, in the editing data for other apps when a Warp that shows and bends is one an earlier version of VectorCraft made, when one of these effects moves a gradient, when a fill or stroke has Roughen, Tweak, a Transform with copies or Random, a Free Distort whose corners don't make a parallelogram, a Scribble whose seed isn't 0, a Convert to Shape ellipse sized from the object, an Outline Stroke with a width of its own, an effect of a plug-in or add-on or an effect that isn't a geometry effect, when they have patterns, a gradient on a stroke or more than one, a gradient that repeats, reflects, is a freeform or contour gradient or has no stops or more than 256, brushes, arrowheads, dashes aligned to corners, or shadows, glows, feathers, blurs or Distort & Transform effects on the object, when they define a knockout shape or are clipping paths, when they are in a graph, blend, envelope, repeat, intertwine object or compound shape, in the art of a symbol or pattern, in an opacity mask of a symbol's art or a pattern's tile that is written as a copy of its art, in art cut to a clipping object that isn't a path, or in a group or layer whose own fills, strokes or effects change its objects, when they have more than 32 Warps on the object and effects on their fills and strokes in all or draw unlike their drawn look, and past the first 256 envelopes, images with a Warp or a Transform, paths with a Warp or an effect on a fill or stroke and objects of type with a Warp or 2,048 comparisons with artboards, or once the effects compared have made 8 million points or 32 million lines";
pub(in crate::ai_editing) const DISTORTED_PATHS: &str = "paths and compound paths with a geometry effect other than a Warp on the object, such as a Distort & Transform effect, are written as their drawn look, without this effect, in the editing data for other apps when the data can't hold it, as with Roughen, Tweak, a Transform with Random or an effect of a plug-in, when it can't hold it with the rest of the object's appearance, as with a Transform, Twist or Free Distort beside another effect, a gradient or an opacity mask, or a Twist or a Transform that scales or turns on an object with a stroke, when the last copy that a Transform makes doesn't show, past the first 256 objects with such copies or 1,000,000 parts drawn for them, when the object limit has no room for the object beside its drawn look, when they define a knockout shape or are clipping paths, and when they are in a graph, blend, envelope, repeat, intertwine object or compound shape, in the art of a symbol or pattern, in art cut to a clipping object that isn't a path, or in a group or layer whose own fills, strokes or effects change its objects";
pub(in crate::ai_editing) const OUTLINE_WORK: &str = "paths, compound paths and groups with Zig Zag or Pucker & Bloat are written as their drawn look, without their live effects, in the editing data for other apps when they have more than 100,000 segments, when the outline that the effect draws takes more than 2,000 lines or is too long to compare, when there is not enough room in the file's outline comparison limits, or once the effects compared with drawn looks have made 8 million points or 32 million lines";
pub(in crate::ai_editing) const COPY_WORK: &str = "objects other than type and images with a Transform that makes copies are written as their drawn look, without their live effects, in the editing data for other apps once the effects compared with drawn looks have made 8 million points or 32 million lines";
pub(in crate::ai_editing) const MASK_COMPARISONS: &str = "objects in opacity masks whose effects or dashes are compared with artboards when the file is opened are written as their drawn look, without live effects, in the editing data for other apps past the 2,048 comparisons with artboards that they share with envelopes, images, paths and type, and once the effects compared with drawn looks have made 8 million points or 32 million lines";
pub(in crate::ai_editing) const APPLIED_PATHFINDERS: &str = "groups whose Pathfinder effect the editing data can't hold are written as the pieces it makes, where it can no longer be edited, in the editing data for other apps; their other effects stay live";
pub(in crate::ai_editing) const PANEL_DISTORTS: &str = "graphic styles with a Free Distort that bends the whole outline open from the editing data with one that moves each anchor and handle by itself, so they can draw another outline";
pub(in crate::ai_editing) const TYPE_DISTORTS: &str = "type with a Free Distort that bends the whole outline opens from the editing data with one that moves each anchor and handle by itself, so it can draw another outline";
pub(in crate::ai_editing) const WARPED_IMAGES: &str = "images with a Warp or a Transform past the 256 checks that envelopes, such images, paths with a Warp or an effect on a fill or stroke and objects of type with a Warp share, images with a Warp that take more than 32 of them (one for each copy under each Warp and Transform), images past the 2,048 comparisons with artboards that they and envelopes share, and images left once the effects compared with drawn looks have made 8 million points or 32 million lines, are written as their drawn look, without that Warp or Transform, in the editing data for other apps";
pub(in crate::ai_editing) const STYLE_LINKS: &str = "links to graphic styles are left out of the editing data for other apps on type written as its outlines, images, knockout shapes, objects in the symbols and patterns of a large canvas whose graphic style has stroke weights or effect sizes, and other objects that aren't written with their graphic style";

/// The objects of a symbol instance written with an art style: its drawn look's group, the instance
/// in it and the instance itself.
const STYLED_INSTANCE: usize = 3;

/// Where a symbol's art is written ([`Writer::live_envelopes`]).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Place {
    /// Whether the instances it is written for only move it.
    moved: bool,
    /// Whether it is in a symbol's definition.
    in_symbol: bool,
    /// How deep, as [`Writer::nest`].
    nest: u32,
}

/// The envelopes counted for the art of each symbol in each place it is written.
type PlacedEnvelopes = HashMap<(String, Place), usize>;

/// What one drawing takes, how many extra drawings take that much again, and what its outline comparison takes.
#[derive(Clone, Copy)]
pub(super) struct FittedDrawing {
    cost: vectorcraft_effects::EffectWork,
    extra: usize,
    comparison: Option<OutlineWork>,
}

/// The work kept for an object, or `None` if it does not fit.
pub(super) type FittedWork = Option<FittedDrawing>;

/// What an object about to be written with its style takes ([`Writer::style_room`]).
struct StyleRoom {
    /// What is left of the reader's checks of Transform's copies ([`Writer::copies_after`]).
    copies_left: crate::import::CopyChecks,
    /// The comparisons with pages taken for it ([`Writer::take_mask_pages`]).
    pages: usize,
    /// What looking at its copies took of the work left for geometry effects.
    copies_work: vectorcraft_effects::EffectWork,
}

/// `f` with the envelopes in `n` outside art cut to a clipping object, and with the symbol instances
/// and the type in it, which may show more.
fn envelopes(n: &Node, f: &mut dyn FnMut(&Node)) {
    match &n.kind {
        NodeKind::Envelope { .. } | NodeKind::SymbolInstance { .. } | NodeKind::Text(_) => f(n),
        NodeKind::Group { clip: true, .. } | NodeKind::Layer { clip: true, .. }
            if n.clipping_path().is_none_or(|c| super::clip_path(c).is_none()) => {}
        _ => n.children().into_iter().flatten().for_each(|c| envelopes(c, f)),
    }
}

/// How many objects of `doc`'s layers, opacity masks, symbols and pattern tiles are linked to a
/// graphic style, at most [`usize::MAX`]. Those in an opacity mask that several objects share count for each
/// of them, as each is written with the mask.
pub(in crate::ai_editing) fn style_links(doc: &Document) -> usize {
    // `masks`: the counts of the art of opacity masks, by its address.
    fn count(n: &Node, masks: &mut HashMap<*const Node, usize>) -> usize {
        // Ruler guides are not written as objects.
        if n.is_ruler_guide() {
            return 0;
        }
        let mut links = usize::from(n.extras().graphic_style.is_some());
        if let Some(m) = n.extras().mask.as_ref() {
            let art = Arc::as_ptr(&m.art);
            let held = match masks.get(&art) {
                Some(&held) => held,
                None => {
                    let held = count(&m.art, masks);
                    masks.insert(art, held);
                    held
                }
            };
            links = links.saturating_add(held);
        }
        n.children().into_iter().flatten().fold(links, |links, c| links.saturating_add(count(c, masks)))
    }
    let roots = doc.layers.iter().chain(doc.symbols.iter().map(|s| &s.art)).chain(doc.patterns.iter().flat_map(|p| p.art.iter()));
    let mut masks = HashMap::new();
    roots.fold(0, |links: usize, n| links.saturating_add(count(n, &mut masks)))
}

/// The objects of `doc`'s layers and of their opacity masks' art that may be written with an art
/// style ([`Writer::styled_object`]), by id (a mask's art root shown, as [`Writer::mask`] writes
/// it): paths and compound paths with points and groups, with live effects, linked to a graphic
/// style or (paths and compound paths) with a paint stack ([`paint_stack`]), an effect that changes
/// geometry on a fill or stroke ([`bent_row`]), a brush on a stroke, a stroke inside or outside the path
/// or of varying width ([`sided_path`]) or a stroke with dashes aligned to
/// corners ([`dashed_path`]), images with one Warp ([`warped_image`]) or with other effects
/// ([`live_effects_image`]), symbol instances with live effects or linked to a graphic style, gradient meshes, blends without type or an opacity
/// mask and envelopes, with such effects or such a link, nothing baking changes and no fills or strokes
/// of their own, and type with fills, strokes or live effects of its own or linked to a graphic style
/// ([`Writer::with_style`] tells which of these are), without Opacity & Mask Define Knockout Shape (the
/// reader takes an object's transparency from its look, which doesn't carry it). A group's members are
/// those [`group_member`] accepts, and a clipping group clips by a path or compound path with points
/// ([`styled_group`]).
pub(in crate::ai_editing) fn styled_objects(doc: &Document) -> StyledMap {
    styled_in(&doc.layers, |_| true, true)
}

/// The objects that may be written with an art style, by id, as they are before baking.
pub(in crate::ai_editing) type StyledMap = HashMap<NodeId, Arc<Node>>;

/// The ids of the objects that [`Writer::lend_styles`] added, each with the object it took the place of.
pub(super) type LentStyles = Vec<(NodeId, Option<Arc<Node>>)>;

/// The type in each of `doc`'s symbols' art, by symbol name, and the objects of the opacity masks' art
/// there and in each of its patterns' tile art, by pattern name, that may be written with an art
/// style, as [`styled_objects`] finds them on the layers. A definition's other objects outside its
/// masks' art are not among them, and definitions without such objects are left out. A symbol's
/// objects are as its definition holds them ([`crate::symbol_guides::definition_art`]), its art's root
/// shown. Objects whose id another object that would look for a style has are left out, because the id
/// doesn't tell which of them is being written: any object of the masks' art looks for one, and in a
/// symbol an object outside them does for type ([`Writer::styled_symbol_type`]).
pub(in crate::ai_editing) fn styled_definitions(doc: &Document) -> (BTreeMap<String, StyledMap>, BTreeMap<String, StyledMap>) {
    let styled = |art: &[Arc<Node>], own: fn(&Node) -> bool| {
        let mut out = styled_in(art, own, true);
        if !out.is_empty() {
            // How many objects have each of the ids, and how many of them are outside the masks' art.
            let mut times: HashMap<NodeId, (usize, usize)> = out.keys().map(|id| (*id, (0, 0))).collect();
            walk_with_mask_uses(art.iter().map(|n| &**n), &mut |n, uses| {
                times.get_mut(&n.id).into_iter().for_each(|t| t.0 = t.0.saturating_add(uses));
            });
            for n in art {
                n.walk(&mut |n| times.get_mut(&n.id).into_iter().for_each(|t| t.1 += 1));
            }
            out.retain(|id, n| times.get(id).is_some_and(|(all, outside)| if own(n) { *all == 1 } else { all - outside == 1 }));
        }
        out
    };
    let art = |s| shown(&crate::symbol_guides::definition_art(doc, s));
    let symbols = doc.symbols.iter().map(|s| (s.name.clone(), styled(&[art(s)], is_type)));
    let patterns = doc.patterns.iter().map(|p| (p.name.clone(), styled(&p.art, |_| false)));
    let kept = |(_, m): &(String, StyledMap)| !m.is_empty();
    (symbols.filter(kept).collect(), patterns.filter(kept).collect())
}

/// `n`, shown.
fn shown(n: &Arc<Node>) -> Arc<Node> {
    let mut n = n.clone();
    if !n.visible {
        Arc::make_mut(&mut n).visible = true;
    }
    n
}

pub(super) fn is_type(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Text(_))
}

/// Does object `n`, other than type, have live effects, a paint stack ([`paint_stack`]) or an effect
/// that changes geometry on a fill or stroke ([`bent_row`]), which only an art style keeps? A brushed
/// stroke written as its brush's art has a warning of its own ([`super::STROKES`]).
fn loses_look(n: &Node) -> bool {
    !is_type(n) && (!n.appearance.effects.is_empty() || paint_stack(n) || bent_row(n))
}

/// The objects of `nodes` that may be written with an art style ([`styled_objects`]): those of
/// `nodes` and their members that `own` takes and, with `masks`, all those of their opacity masks'
/// art.
pub(super) fn styled_in(nodes: &[Arc<Node>], own: fn(&Node) -> bool, masks: bool) -> StyledMap {
    // `wrapping`: `nodes` are in an object with text wrap options. `seen`: the art of the opacity masks looked
    // at, by its address.
    fn walk(nodes: &[Arc<Node>], own: fn(&Node) -> bool, masks: bool, wrapping: bool, seen: &mut HashSet<*const Node>, out: &mut StyledMap) {
        for n in nodes {
            let wrapping = wrapping || n.extras().wrap.is_some();
            if own(n) && candidate(n, wrapping) {
                out.insert(n.id, n.clone());
            }
            if let Some(m) = n.extras().mask.as_ref().filter(|_| masks)
                && seen.insert(Arc::as_ptr(&m.art))
            {
                walk(&[shown(&m.art)], |_| true, true, false, seen, out);
            }
            // Baking a container with effects of its own that change its members' outlines changes the
            // members, which keep their ids: they are written as baking left them.
            if let NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } = &n.kind
                && !bakes_members(n)
            {
                walk(children, own, masks, wrapping, seen, out);
            }
        }
    }
    let mut out = HashMap::new();
    walk(nodes, own, masks, false, &mut HashSet::new(), &mut out);
    out
}

/// Type in a symbol's art that baking changes, as it is before baking ([`unbaked_type`]).
#[derive(Clone, Default)]
pub(in crate::ai_editing) struct UnbakedType {
    /// The type whose id no other object of the art has, by that id.
    by_id: StyledMap,
    /// The other type, by its place in the art: the index of each object on the way to it.
    by_place: BTreeMap<Vec<u32>, Arc<Node>>,
}

impl UnbakedType {
    /// All of the type.
    pub(in crate::ai_editing) fn values_mut(&mut self) -> impl Iterator<Item = &mut Arc<Node>> {
        self.by_id.values_mut().chain(self.by_place.values_mut())
    }
}

/// The type in each of `doc`'s symbols' art that baking changes, by symbol name, as it is before
/// baking: the type that may be written with an art style ([`styled_objects`]). Type that is a clipping
/// path, or in one, is left out, because baking makes it the path that clips, and so is type with a
/// color adjustment and inline graphics, whose images it adds to the document.
pub(in crate::ai_editing) fn unbaked_type(doc: &Document) -> BTreeMap<String, UnbakedType> {
    fn walk(n: &Arc<Node>, place: &mut Vec<u32>, wrapping: bool, out: &mut Vec<(Vec<u32>, Arc<Node>)>) {
        let wrapping = wrapping || n.extras().wrap.is_some();
        if is_type(n) && candidate(n, wrapping) && vectorcraft_effects::needs_bake(n) && !(inline_type(n) && vectorcraft_effects::has_adjustment(n)) {
            out.push((place.clone(), n.clone()));
        }
        let Some(members) = members(n).filter(|_| !bakes_members(n)) else { return };
        let clip_at = n.clipping_path_index().and_then(|at| u32::try_from(at).ok());
        for (i, c) in (0_u32..).zip(members).filter(|(i, _)| clip_at != Some(*i)) {
            place.push(i);
            walk(c, place, wrapping, out);
            place.pop();
        }
    }
    let of = |art: &Arc<Node>| {
        let mut found = vec![];
        walk(art, &mut vec![], false, &mut found);
        if found.is_empty() {
            return None;
        }
        let times = id_counts(art);
        let mut types = UnbakedType::default();
        for (place, n) in found {
            if times.get(&n.id) == Some(&1) {
                types.by_id.insert(n.id, n);
            } else {
                types.by_place.insert(place, n);
            }
        }
        Some(types)
    };
    doc.symbols.iter().filter_map(|s| Some((s.name.clone(), of(&s.art)?))).collect()
}

/// The members of layer or group `n`.
pub(super) fn members(n: &Node) -> Option<&[Arc<Node>]> {
    match &n.kind {
        NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } => Some(children),
        _ => None,
    }
}

/// Is `n` type with inline graphics?
pub(super) fn inline_type(n: &Node) -> bool {
    type_of(n).is_some_and(|t| t.runs.iter().any(|r| r.inline.is_some()))
}

/// Gives the object for the type at a place in the art, from the type and what baking made of it.
type LiveTypeAt<'a> = dyn FnMut(&[u32], &Arc<Node>, &Arc<Node>) -> Option<Arc<Node>> + 'a;

/// `made`, what baking left of `live`, with what `new` gives for each of its objects that is type in
/// `live`: `new` takes the object's `place` in the art, the type and the object. `None` when nothing
/// changes. The objects are told by their place, so those of a container that has other members than in
/// `live`, or that baking changes itself, stay as they are, and so do clipping paths.
pub(super) fn with_live_type(live: &Arc<Node>, made: &Arc<Node>, place: &mut Vec<u32>, new: &mut LiveTypeAt<'_>) -> Option<Arc<Node>> {
    if is_type(live) {
        return new(place, live, made);
    }
    let (before, after) = (members(live)?, members(made)?);
    if before.len() != after.len() || live.clips() != made.clips() || bakes_members(live) {
        return None;
    }
    let mut out: Option<Node> = None;
    let clip_at = live.clipping_path_index();
    for (i, (before, after)) in before.iter().zip(after).enumerate().filter(|(i, _)| clip_at != Some(*i)) {
        place.push(u32::try_from(i).unwrap_or(u32::MAX));
        let changed = with_live_type(before, after, place, new);
        place.pop();
        if let Some(changed) = changed
            && let Some(slot) = out.get_or_insert_with(|| (**made).clone()).children_mut().and_then(|c| c.get_mut(i))
        {
            *slot = changed;
        }
    }
    out.map(Arc::new)
}

/// How many objects of `art` have each id, those of opacity masks' art aside.
fn id_counts(art: &Node) -> HashMap<NodeId, usize> {
    let mut times: HashMap<NodeId, usize> = HashMap::new();
    art.walk(&mut |n| *times.entry(n.id).or_default() += 1);
    times
}

/// How many objects of `nodes` have each id, those of opacity masks' art included, for each object that has
/// the mask.
pub(super) fn id_counts_with_masks(nodes: &[Arc<Node>]) -> HashMap<NodeId, usize> {
    let mut times: HashMap<NodeId, usize> = HashMap::new();
    walk_with_mask_uses(nodes.iter().map(|n| &**n), &mut |n, uses| {
        let held = times.entry(n.id).or_default();
        *held = held.saturating_add(uses);
    });
    times
}

/// `n` with what `new` gives for it, or else for the objects in its layers and groups, in their place;
/// `None` when nothing changes.
pub(super) fn with_objects(n: &Arc<Node>, new: &mut dyn FnMut(&Arc<Node>) -> Option<Arc<Node>>) -> Option<Arc<Node>> {
    if let Some(made) = new(n) {
        return Some(made);
    }
    let (NodeKind::Layer { children, .. } | NodeKind::Group { children, .. }) = &n.kind else { return None };
    let made: Vec<Option<Arc<Node>>> = children.iter().map(|c| with_objects(c, new)).collect();
    if made.iter().all(Option::is_none) {
        return None;
    }
    let mut out = (**n).clone();
    for (c, made) in out.children_mut()?.iter_mut().zip(made) {
        if let Some(made) = made {
            *c = made;
        }
    }
    Some(Arc::new(out))
}

/// Give the objects of `n` that have the id `from` the id `to`.
pub(super) fn change_id(n: &mut Node, from: NodeId, to: NodeId) {
    if n.id == from {
        n.id = to;
    }
    for c in n.children_mut().into_iter().flatten() {
        change_id(Arc::make_mut(c), from, to);
    }
}

/// The type of `nodes`, art that baking made of a symbol instance or an envelope's contents, that may
/// be written with an art style ([`styled_objects`]), by id. Type that baking would change is left out,
/// because its drawn look isn't baked, and so is type whose id other objects there have.
pub(super) fn styled_copies(nodes: &[Arc<Node>]) -> StyledMap {
    let mut out = styled_in(nodes, is_type, false);
    out.retain(|_, n| !vectorcraft_effects::needs_bake(n));
    let (mut seen, mut stack) = (HashSet::new(), nodes.iter().collect::<Vec<_>>());
    while let Some(n) = stack.pop().filter(|_| !out.is_empty()) {
        if !seen.insert(n.id) {
            out.remove(&n.id);
        }
        stack.extend(n.children().into_iter().flatten());
    }
    out
}

/// The type of `nodes`, an envelope's contents, that may be written with an art style: type whose own
/// fills and strokes are solid colors, without effects. The reader compares the envelope with its
/// drawn art, which holds no shadow, glow, feather or blur, and draws gradients as one color.
pub(super) fn styled_contents(nodes: &[Arc<Node>]) -> StyledMap {
    let solid = |i: &AppearanceItem| i.effects().is_empty() && (i.paint().is_none() || i.paint().color().is_some());
    let mut out = styled_copies(nodes);
    out.retain(|_, n| n.appearance.effects.is_empty() && n.appearance.items.iter().all(solid));
    out
}

/// Adds to `linked` the graphic styles that type is linked to in the contents of the envelopes in `n`,
/// its opacity mask's art included, where it may be written with an art style ([`styled_contents`]).
/// `seen`: the art of the masks looked at, by its address, in trees that stay in memory and unchanged.
fn links_in_envelopes(n: &Node, seen: &mut HashSet<*const Node>, linked: &mut HashSet<u32>) {
    if let NodeKind::Envelope { content, .. } = &n.kind {
        linked.extend(styled_contents(content).values().filter_map(|t| t.extras().graphic_style));
    }
    if let Some(m) = &n.extras().mask
        && seen.insert(Arc::as_ptr(&m.art))
    {
        links_in_envelopes(&m.art, seen, linked);
    }
    n.children().into_iter().flatten().for_each(|m| links_in_envelopes(m, seen, linked));
}

/// Do the layers or symbols of `doc` hold a path or compound path with a Warp, or an effect on a fill
/// or stroke, that no art style is looked for ([`unstyled_path`])? `layers` and `symbols` are what
/// [`styled_objects`] and [`styled_definitions`] find in them.
pub(in crate::ai_editing) fn unstyled_warps(doc: &Document, layers: &StyledMap, symbols: &BTreeMap<String, StyledMap>) -> bool {
    unstyled_paths(doc, layers, symbols, loses_warp)
}

/// Do the layers or symbols of `doc` hold a path or compound path with another geometry effect on the
/// object ([`loses_distort`]) that no art style is looked for? The rest is as in [`unstyled_warps`].
pub(in crate::ai_editing) fn unstyled_distorts(doc: &Document, layers: &StyledMap, symbols: &BTreeMap<String, StyledMap>) -> bool {
    unstyled_paths(doc, layers, symbols, loses_distort)
}

/// Is there in the layers or symbols of `doc` a path that `loses` an effect ([`unstyled_path`])?
fn unstyled_paths(doc: &Document, layers: &StyledMap, symbols: &BTreeMap<String, StyledMap>, loses: fn(&Node) -> bool) -> bool {
    let mut seen = HashSet::new();
    doc.layers.iter().any(|l| unstyled_path(l, Some(layers), false, loses, &mut seen))
        || doc.symbols.iter().any(|s| unstyled_path(&s.art, symbols.get(&s.name), false, loses, &mut HashSet::new()))
}

/// The symbols of `doc` whose art, copied, has a path in an opacity mask that `loses` an effect there
/// ([`copy_loses`]): their own, or that of a symbol they place. `symbols` is what
/// [`styled_definitions`] finds in them.
fn warped_symbols<'a>(doc: &'a Document, symbols: &BTreeMap<String, StyledMap>, loses: fn(&Node) -> bool) -> HashSet<&'a str> {
    let own = doc.symbols.iter().filter(|s| copy_loses(symbols.get(&s.name), loses));
    let mut warped: HashSet<&str> = own.map(|s| s.name.as_str()).collect();
    let mut found = !warped.is_empty();
    while found {
        found = false;
        for s in &doc.symbols {
            if !warped.contains(s.name.as_str()) && places(&s.art, &warped) {
                found = warped.insert(&s.name);
            }
        }
    }
    warped
}

/// The symbols and patterns of a document whose own art, copied, loses the Warp of a path
/// ([`WarpedArt::of`]), or another geometry effect ([`WarpedArt::of_distorts`]).
#[derive(Default)]
pub(in crate::ai_editing) struct WarpedArt<'a> {
    symbols: HashSet<&'a str>,
    patterns: HashSet<&'a str>,
}

/// How the envelopes around art bend it.
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
struct Bend {
    /// How many of them distort pattern fills: each bends the tiles that the one inside it leaves.
    tiles: u32,
    /// Which opacity masks bend with the art they mask.
    masks: MaskScope,
}

/// What [`WarpedArt::bent_in`] has looked in, with how it is bent: symbols, each with the instance's
/// changes to its paints, patterns, and the art of opacity masks.
#[derive(Default)]
struct LookedIn {
    symbols: HashSet<(String, String, Bend)>,
    patterns: HashSet<(String, Bend)>,
    /// By the address of the art, which each entry keeps in memory.
    masks: HashMap<(*const Node, Option<Bend>), Arc<Node>>,
}

impl<'a> WarpedArt<'a> {
    /// Those of `doc`: `symbols` and `patterns` are what [`styled_definitions`] finds in them, and
    /// `tiles` the patterns of [`warped_patterns`].
    pub(in crate::ai_editing) fn of(
        doc: &'a Document,
        symbols: &BTreeMap<String, StyledMap>,
        patterns: &BTreeMap<String, StyledMap>,
        tiles: &HashSet<String>,
    ) -> Self {
        Self::losing(doc, symbols, patterns, tiles, loses_warp)
    }

    /// [`Self::of`] for the other geometry effects on a path ([`loses_distort`]), with `tiles` the
    /// patterns of [`distorted_tiles`].
    pub(in crate::ai_editing) fn of_distorts(
        doc: &'a Document,
        symbols: &BTreeMap<String, StyledMap>,
        patterns: &BTreeMap<String, StyledMap>,
        tiles: &HashSet<String>,
    ) -> Self {
        Self::losing(doc, symbols, patterns, tiles, loses_distort)
    }

    /// [`Self::of`] for the paths that `loses` names.
    fn losing(
        doc: &'a Document,
        symbols: &BTreeMap<String, StyledMap>,
        patterns: &BTreeMap<String, StyledMap>,
        tiles: &HashSet<String>,
        loses: fn(&Node) -> bool,
    ) -> Self {
        let symbols = doc.symbols.iter().filter(|s| copy_loses(symbols.get(&s.name), loses));
        let patterns = doc.patterns.iter().filter(|p| tiles.contains(&p.name) || copy_loses(patterns.get(&p.name), loses));
        WarpedArt { symbols: symbols.map(|s| s.name.as_str()).collect(), patterns: patterns.map(|p| p.name.as_str()).collect() }
    }

    /// Does an envelope that is `n` or in it, written as its art, copy the art of such a symbol or
    /// pattern of `doc`? An envelope has the art of its contents' instances in place of them, and
    /// one that distorts pattern fills has their tiles as art too. The type in it is outlines,
    /// without its inline graphics.
    pub(super) fn bent_in(&self, doc: &Document, n: &Node) -> bool {
        !(self.symbols.is_empty() && self.patterns.is_empty()) && self.bent(doc, n, None, &mut LookedIn::default())
    }

    /// [`Self::bent_in`] of `n`, bent by the envelopes around it as `within` says when there are any.
    fn bent(&self, doc: &Document, n: &Node, within: Option<Bend>, looked: &mut LookedIn) -> bool {
        let within = within.map(|b| Bend { masks: b.masks.at(n), ..b });
        if let Some(bend) = within {
            if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
                && self.symbol_bent(doc, symbol, n, bend, looked)
            {
                return true;
            }
            if bend.tiles > 0 && shown_patterns(n).into_iter().any(|name| self.tiles_bent(doc, name, bend, looked)) {
                return true;
            }
        }
        // A mask that doesn't move with its object isn't bent with it.
        if let Some(m) = n.extras().mask.as_ref() {
            let within = within.filter(|b| b.masks.moves(m)).map(|b| Bend { masks: b.masks.mask_art(), ..b });
            if looked.masks.insert((Arc::as_ptr(&m.art), within), m.art.clone()).is_none() && self.bent(doc, &m.art, within, looked) {
                return true;
            }
        }
        let inside = match &n.kind {
            // Symbols that place each other in envelopes would count without end.
            NodeKind::Envelope { options, .. } => {
                let around = within.unwrap_or_default();
                Some(Bend { tiles: (around.tiles + u32::from(options.patterns())).min(MAX_HOOK_DEPTH), ..around })
            }
            _ => within,
        };
        n.children().into_iter().flatten().any(|c| self.bent(doc, c, inside, looked))
    }

    /// Does the art of symbol `name`, as instance `n` of it paints it and bent as `bend` says, lose a
    /// Warp?
    fn symbol_bent(&self, doc: &Document, name: &str, n: &Node, bend: Bend, looked: &mut LookedIn) -> bool {
        self.symbols.contains(name)
            || (looked.symbols.insert((name.to_owned(), format!("{:?}", n.extras().symbol_overrides), bend))
                && doc
                    .symbols
                    .iter()
                    .find(|s| s.name == name)
                    .is_some_and(|s| self.bent(doc, &vectorcraft_doc::symbol_overrides::instance_art(&s.art, n), Some(bend), looked)))
    }

    /// Do the tiles of pattern `name`, bent by one of the envelopes of `bend`, lose a Warp? The
    /// patterns in them are left to the others.
    fn tiles_bent(&self, doc: &Document, name: &str, bend: Bend, looked: &mut LookedIn) -> bool {
        let inner = Bend { tiles: bend.tiles.saturating_sub(1), ..bend };
        self.patterns.contains(name)
            || (looked.patterns.insert((name.to_owned(), bend))
                && doc.patterns.iter().find(|p| p.name == name).is_some_and(|p| p.art.iter().any(|a| self.bent(doc, a, Some(inner), looked))))
    }
}

/// The patterns that fills and strokes of `n` itself show, its characters' and type path's included.
fn shown_patterns(n: &Node) -> Vec<&str> {
    fn name(p: &Paint) -> Option<&str> {
        match p {
            Paint::Pattern { pattern, .. } => Some(pattern),
            _ => None,
        }
    }
    let (runs, type_path) = match &n.kind {
        NodeKind::Text(t) => (t.runs.as_slice(), t.type_path_paint.as_deref()),
        _ => (&[][..], None),
    };
    let rows = n.appearance.items.iter().chain(type_path.into_iter().flat_map(|a| &a.items)).filter(|i| vectorcraft_effects::paints(i));
    let characters = runs.iter().flat_map(|r| [Some(&r.style.fill), (r.style.stroke_width > 0.0).then_some(&r.style.stroke)]).flatten();
    rows.map(AppearanceItem::paint).chain(characters).filter_map(name).collect()
}

/// Is there in `n`, opacity masks included, an instance of a symbol in `symbols` or type with one as an
/// inline graphic?
fn places(n: &Node, symbols: &HashSet<&str>) -> bool {
    let mut found = false;
    walk_with_masks_once(n, &mut HashSet::new(), &mut |c| found |= places_itself(c, symbols));
    found
}

/// Is `n` itself one of the objects that [`places`] looks for?
fn places_itself(n: &Node, symbols: &HashSet<&str>) -> bool {
    match &n.kind {
        NodeKind::SymbolInstance { symbol, .. } => symbols.contains(symbol.as_str()),
        NodeKind::Text(t) => t.runs.iter().filter_map(|r| r.inline.as_ref()).any(|art| symbols.contains(art.symbol.as_str())),
        _ => false,
    }
}

/// Does baking copy the art of a symbol that loses a Warp there ([`warped_symbols`]) in place of an
/// instance, or of an inline graphic, in the layers or symbols of `doc`, and in which patterns' tiles
/// does it? An effect on the instance or type does that, or one on a group it is in. `baked` is `doc`
/// after baking, which keeps the id of an object that it leaves as it is.
pub(in crate::ai_editing) fn baked_copies_lose_warp(
    doc: &Document,
    baked: &Document,
    symbols: &BTreeMap<String, StyledMap>,
) -> (bool, HashSet<String>) {
    baked_copies_lose(doc, baked, symbols, loses_warp)
}

/// [`baked_copies_lose_warp`] for the other geometry effects on a path ([`loses_distort`]).
pub(in crate::ai_editing) fn baked_copies_lose_distort(
    doc: &Document,
    baked: &Document,
    symbols: &BTreeMap<String, StyledMap>,
) -> (bool, HashSet<String>) {
    baked_copies_lose(doc, baked, symbols, loses_distort)
}

/// [`baked_copies_lose_warp`] for the paths that `loses` names.
fn baked_copies_lose(doc: &Document, baked: &Document, symbols: &BTreeMap<String, StyledMap>, loses: fn(&Node) -> bool) -> (bool, HashSet<String>) {
    // A blend, repeat or the like may be baked as copies of its art, instances included, which have
    // other ids. In one (`in_live`), an object is known to be copied when it or something it is in
    // (`bent`) has something of its own to bake. `seen`: the art of the opacity masks looked at, by its address.
    fn lost(n: &Node, in_live: bool, bent: bool, warped: &HashSet<&str>, kept: &HashSet<NodeId>, seen: &mut HashSet<*const Node>) -> bool {
        let bent = bent || bakes_members(n);
        if places_itself(n, warped) && !kept.contains(&n.id) && (bent || !in_live) {
            return true;
        }
        let in_live = in_live || !matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. });
        n.extras().mask.as_ref().is_some_and(|m| seen.insert(Arc::as_ptr(&m.art)) && lost(&m.art, false, false, warped, kept, seen))
            || n.children().into_iter().flatten().any(|c| lost(c, in_live, bent, warped, kept, seen))
    }
    let warped = warped_symbols(doc, symbols, loses);
    if warped.is_empty() {
        return (false, HashSet::new());
    }
    // Is one of `art` lost in `baked`, what baking makes of `art`?
    let copied = |art: &[&Arc<Node>], baked: &[&Arc<Node>]| {
        let (mut kept, mut seen) = (HashSet::new(), HashSet::new());
        for n in baked {
            walk_with_masks_once(n, &mut seen, &mut |c| {
                if matches!(c.kind, NodeKind::SymbolInstance { .. } | NodeKind::Text(_)) {
                    kept.insert(c.id);
                }
            });
        }
        seen.clear();
        art.iter().any(|n| lost(n, false, false, &warped, &kept, &mut seen))
    };
    let layers = copied(&doc.layers.iter().collect::<Vec<_>>(), &baked.layers.iter().collect::<Vec<_>>());
    let symbols = doc.symbols.iter().any(|s| copied(&[&s.art], &baked.symbol(&s.name).map(|b| &b.art).into_iter().collect::<Vec<_>>()));
    let patterns = doc.patterns.iter().filter(|p| {
        let tile = baked.pattern(&p.name).map(|b| &b.art).into_iter().flatten().collect::<Vec<_>>();
        copied(&p.art.iter().collect::<Vec<_>>(), &tile)
    });
    (layers || symbols, patterns.map(|p| p.name.clone()).collect())
}

/// The names of the patterns of `doc` whose tile art holds a path or compound path with a Warp, or an
/// effect on a fill or stroke, that no art style is looked for ([`unstyled_path`]). `patterns` is what
/// [`styled_definitions`] finds in them.
pub(in crate::ai_editing) fn warped_patterns(doc: &Document, patterns: &BTreeMap<String, StyledMap>) -> HashSet<String> {
    unstyled_patterns(doc, patterns, loses_warp)
}

/// The patterns of `doc` whose tile art, its opacity masks' art included, has a path or compound path
/// with another geometry effect on the object ([`loses_distort`]) that no art style is looked for.
pub(in crate::ai_editing) fn distorted_tiles(doc: &Document, patterns: &BTreeMap<String, StyledMap>) -> HashSet<String> {
    unstyled_patterns(doc, patterns, loses_distort)
}

/// The patterns of `doc` with a path in their tile art that `loses` an effect ([`unstyled_path`]).
fn unstyled_patterns(doc: &Document, patterns: &BTreeMap<String, StyledMap>, loses: fn(&Node) -> bool) -> HashSet<String> {
    let lost = |p: &&PatternDef| {
        let mut seen = HashSet::new();
        p.art.iter().any(|a| unstyled_path(a, patterns.get(&p.name), false, loses, &mut seen))
    };
    doc.patterns.iter().filter(lost).map(|p| p.name.clone()).collect()
}

/// Is there in `n` a path or compound path that `loses` an effect ([`loses_warp`], [`loses_distort`])
/// and that [`Writer::with_style`] never sees? Such a path is not in `styled`, the
/// objects that may have an art style: it defines a knockout shape, or is in the art of a symbol or
/// pattern, in a blend, or in a group whose effects change its members. Or it is a clipping object,
/// or in one (`clips`: `n` is, outside its opacity masks). `seen`: the art of the masks looked at for the
/// same `styled` and `loses`, by its address, in trees that stay in memory and unchanged.
fn unstyled_path(n: &Node, styled: Option<&StyledMap>, clips: bool, loses: fn(&Node) -> bool, seen: &mut HashSet<*const Node>) -> bool {
    if n.extras().mask.as_ref().is_some_and(|m| seen.insert(Arc::as_ptr(&m.art)) && unstyled_path(&m.art, styled, false, loses, seen)) {
        return true;
    }
    if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
        return loses(n) && (clips || styled.is_none_or(|s| !s.contains_key(&n.id)));
    }
    let clip_at = n.clipping_path_index();
    n.children().into_iter().flatten().enumerate().any(|(i, c)| unstyled_path(c, styled, clips || clip_at == Some(i), loses, seen))
}

/// Is group `n` a clipping group whose clipping object isn't a path or compound path with points? Its
/// art is written cut to that object, where effects that change outlines would take the new corners.
fn cuts_members(n: &Node) -> bool {
    n.clips() && n.clipping_path().is_some_and(|clip| clip_path(clip).is_none())
}

/// The groups of `doc`'s layers with a visible Pathfinder effect, by id, whatever their members are:
/// baking leaves the pieces its operation makes, which [`Writer::applied_style`] may give a style of
/// the group's other effects. Compound shapes, whose area their own fills and strokes paint, and the
/// members of containers that baking changes ([`bakes_members`]) are not among them.
pub(in crate::ai_editing) fn applied_groups(doc: &Document) -> HashSet<NodeId> {
    pathfinder_groups(doc.layers.iter())
}

/// The groups of `doc`'s symbols' and patterns' art that are as [`applied_groups`] finds them on the
/// layers.
pub(in crate::ai_editing) fn defined_groups(doc: &Document) -> HashSet<NodeId> {
    pathfinder_groups(doc.symbols.iter().map(|s| &s.art).chain(doc.patterns.iter().flat_map(|p| p.art.iter())))
}

/// The groups of `nodes` that [`applied_groups`] tells of.
fn pathfinder_groups<'a>(nodes: impl Iterator<Item = &'a Arc<Node>>) -> HashSet<NodeId> {
    // `seen`: the art of the opacity masks looked at, by its address.
    fn walk(n: &Node, seen: &mut HashSet<*const Node>, out: &mut HashSet<NodeId>) {
        if matches!(n.kind, NodeKind::Group { .. }) && !n.is_compound_shape() && vectorcraft_effects::has_pathfinder(n) {
            out.insert(n.id);
        }
        if let Some(m) = n.extras().mask.as_ref()
            && seen.insert(Arc::as_ptr(&m.art))
        {
            walk(&m.art, seen, out);
        }
        if let NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } = &n.kind
            && !bakes_members(n)
        {
            children.iter().for_each(|c| walk(c, seen, out));
        }
    }
    let (mut seen, mut out) = (HashSet::new(), HashSet::new());
    nodes.for_each(|n| walk(n, &mut seen, &mut out));
    out
}

/// Does container `n` need baking for what it has itself, whatever its members hold?
pub(super) fn bakes_members(n: &Node) -> bool {
    let mut own = n.clone();
    if let Some(children) = own.children_mut() {
        children.clear();
    }
    vectorcraft_effects::needs_bake(&own)
}

/// Is `item` a fill with a solid color that `doc`'s editing data holds in another color model: an RGB or
/// Lab color in a CMYK document ([`ai_ops::linked_in_mode`]), or a Lab color that names no spot or global
/// swatch in an RGB one, which is written as RGB?
fn changes_model(doc: &Document, item: &AppearanceItem) -> bool {
    let Some((color, link)) = solid_fill(item) else { return false };
    let unlinked_lab = matches!(color, Color::Lab { .. }) && !link.is_some_and(|(name, _)| ai_ops::full_color(doc, name).is_some());
    unlinked_lab || std::mem::discriminant(&color) != std::mem::discriminant(&ai_ops::linked_in_mode(doc, color, link))
}

/// Is `item` a fill in a gray of a spot or global swatch, which `doc`'s editing data holds as CMYK
/// ([`Writer::named`])? Such a gray mixes with RGB fills in another color model than it does here.
fn gray_written_as_cmyk(doc: &Document, item: &AppearanceItem) -> bool {
    matches!(solid_fill(item), Some((Color::Gray { .. }, Some((name, _)))) if ai_ops::full_color(doc, name).is_some())
}

/// The color of `item`, a fill with a solid color, and the name and tint of the swatch it links to.
fn solid_fill(item: &AppearanceItem) -> Option<(Color, Option<(&str, f32)>)> {
    let AppearanceItem::Fill(FillLayer { paint: Paint::Solid { color, swatch, tint }, .. }) = item else { return None };
    Some((*color, swatch.as_deref().map(|name| (name, *tint))))
}

/// Would the first shown Pathfinder effect of group `n` take other paint from the group's `members` as
/// they are written than it takes from them here ([`vectorcraft_effects::pathfinder_children`]), or draw
/// here and not there, where they have more paths than it takes in
/// ([`vectorcraft_effects::pathfinder_within_budget`])? A path or compound path written as a group
/// ([`super::splits`]) gives the paint of each path in that group, without the group's transparency,
/// and one without points isn't written. A clipping path's strokes written as paths of their own go
/// over the clipped art. Subtract gives its result the paint of the back member, and Add, Intersect,
/// Exclude and Minus Back that of the front member: of the front path in it when it is a group. The
/// other members give only their outlines, which stay the same. Every other effect takes the paint of
/// each path, and Hard Mix and Soft Mix leave out the opacity and blending mode of a fill but take
/// the object's, which hold a single fill's in the data. The two mix in the color model of the fills, so a
/// fill that `doc`'s data holds in another model changes the mix ([`changes_model`],
/// [`gray_written_as_cmyk`]). Any other later effect takes what the first one leaves.
fn pathfinder_changes(doc: &Document, n: &Node, members: &[Arc<Node>]) -> bool {
    /// The shown paths and compound paths in `m`, bottom first, each with whether it clips a group
    /// (`clips`: `m` does).
    fn leaves<'a>(m: &'a Node, clips: bool, out: &mut Vec<(&'a Node, bool)>) {
        match &m.kind {
            _ if !m.visible => {}
            NodeKind::Path { .. } | NodeKind::Compound { .. } => out.push((m, clips)),
            // The effect takes a clipping path below the members it clips.
            NodeKind::Group { clip, .. } => m.children_over_clipping_path().enumerate().for_each(|(i, c)| leaves(c, *clip && i == 0, out)),
            _ => {}
        }
    }
    fn written(m: &Node) -> bool {
        match &m.kind {
            NodeKind::Path { path, .. } => has_points(path),
            _ => has_points(&compound_path(m)),
        }
    }
    /// Does the paint that `m` gives change? `None` when the effect passes `m` over, as it has no shown
    /// path, or a single one without points. Several paths without points still take part as an
    /// empty shape, which isn't written.
    fn source_changes(m: &Arc<Node>) -> Option<bool> {
        let mut paths = vec![];
        leaves(m, false, &mut paths);
        let (front, _) = *paths.last()?;
        if !paths.iter().any(|(p, _)| written(p)) {
            return (paths.len() > 1).then_some(true);
        }
        Some(!written(front) || super::splits(front) || paths.iter().any(|(p, clips)| *clips && super::splits(p)))
    }
    let Some(effect) = n.appearance.effects.iter().find(|e| e.visible && vectorcraft_effects::is_pathfinder(&e.id)) else { return false };
    let mut paths = vec![];
    members.iter().for_each(|m| leaves(m, false, &mut paths));
    // Past the limit here too, the members are drawn as they are both times.
    if !vectorcraft_effects::pathfinder_within_budget(paths.iter().map(|(p, _)| *p)) {
        return false;
    }
    let split = paths.iter().any(|(p, _)| super::splits(p));
    // A path written as a group has a path there for each of its fills and strokes that paint, and a
    // clipping path is written unpainted beside them.
    let written_as = |p: &Node, clips: bool| if super::splits(p) { super::visible_items(p).len() + usize::from(clips) } else { 1 };
    if split && !vectorcraft_effects::pathfinder_within_budget(paths.iter().flat_map(|(p, clips)| std::iter::repeat_n(*p, written_as(p, *clips)))) {
        return true;
    }
    // After another effect too, which gives its results the members' fills with their transparency.
    let mixes = n.appearance.effects.iter().any(|e| e.visible && matches!(e.id.as_str(), "pathfinder.hardMix" | "pathfinder.softMix"));
    if mixes {
        let any = |test: &dyn Fn(&AppearanceItem) -> bool| paths.iter().any(|(p, _)| super::visible_items(p).iter().any(|i| test(i)));
        // Gray mixes with CMYK as CMYK does.
        let rgb = any(&|i| matches!(solid_fill(i), Some((Color::Rgb { .. }, _))));
        if any(&|i| super::translucent(i) || changes_model(doc, i) || (rgb && gray_written_as_cmyk(doc, i))) {
            return true;
        }
    }
    // After the group's paint, Subtract and Minus Back leave each path its own.
    if vectorcraft_effects::applies_after_paint(effect) {
        return split;
    }
    let front_changes = || members.iter().rev().find_map(source_changes).unwrap_or(false);
    match effect.id.as_str() {
        "pathfinder.subtract" => members.iter().find_map(source_changes).unwrap_or(false),
        "pathfinder.add" | "pathfinder.exclude" | "pathfinder.minusBack" => front_changes(),
        // Any empty shape leaves nothing of the others.
        "pathfinder.intersect" => {
            let empty = |m: &Arc<Node>| {
                let mut paths = vec![];
                leaves(m, false, &mut paths);
                paths.len() > 1 && !paths.iter().any(|(p, _)| written(p))
            };
            front_changes() || members.iter().any(empty)
        }
        _ => split,
    }
}

/// Whether `n` may be written with an art style ([`styled_objects`]). `wrapping`: it has text wrap
/// options, or is in an object with them. Area type stays type around an object that is one path in
/// its drawn look, and around one with an art style only where the style holds solid colors
/// ([`super::wraps_held`]), so such an object that shows one fill or stroke at most has no
/// style for its fills' and strokes' own transparency, which its one path holds, and one with a
/// hidden stroke of dashes aligned to corners has none for that stroke. A stroke that a plain line
/// can't draw ([`sided_path`]) isn't one path in the look, and has its style there too.
pub(super) fn candidate(n: &Node, wrapping: bool) -> bool {
    let brushed = brushed(n) && matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
    let one_path = || super::visible_items(n).len() <= 1 && n.appearance.items.iter().any(|i| !i.paint().is_none() && super::translucent(i));
    let stack = sided_path(n) || (paint_stack(n) && !(wrapping && one_path()));
    // Area type is outlined around an object that shows such a stroke, with an art style or not.
    let dashed = dashed_path(n) && (!wrapping || super::visible_items(n).into_iter().any(corner_dashed));
    let effects = !n.appearance.effects.is_empty() || bent_row(n);
    let styled = effects || n.extras().graphic_style.is_some() || brushed || stack || dashed || painted_type(n);
    if !styled || n.knockout_shape {
        return false;
    }
    match &n.kind {
        NodeKind::Path { path, guide: false, clipping: false, .. } => has_points(path),
        NodeKind::Compound { .. } => has_points(&compound_path(n)),
        NodeKind::Group { .. } => styled_group(n, true),
        NodeKind::Image(_) => warped_image(n) || live_effects_image(n),
        NodeKind::Text(_) | NodeKind::SymbolInstance { .. } => true,
        NodeKind::Mesh(_) | NodeKind::Blend { .. } | NodeKind::Envelope { .. } => live_art_reads(n) && !bakes_members(n),
        _ => false,
    }
}

/// Has group `n` only members that can be written with it when it has an art style
/// ([`group_members`])? With effects that change its members' outlines, a clipping group's members
/// need no art style of their own ([`clips_plain_art`]), nor do those of a group that holds live art
/// ([`is_live`]): the members are written without one then. `nesting`: a group in `n` may have live
/// effects of its own.
fn styled_group(n: &Node, nesting: bool) -> bool {
    let NodeKind::Group { children, clip } = &n.kind else { return false };
    let bent = bakes_members(n);
    let keeps_styles = match (*clip, bent) {
        (true, true) => clips_plain_art(children),
        (true, false) => vectorcraft_doc::split_clipping_path(children).is_some_and(|(clip, _)| clip_path(clip).is_some()),
        (false, true) => !holds(n, is_live) || !children.iter().any(|c| needs_style(c)),
        (false, false) => true,
    };
    !n.is_compound_shape() && keeps_styles && group_members(children, *clip, bent, nesting)
}

/// May gradient mesh, blend or envelope `n` be read back live after a drawn look: without fills or
/// strokes of its own, and a blend without an opacity mask or type in its key objects (the reader
/// keeps the drawn steps of a styled blend of type, [`crate::import`]'s `drop_styled_waiting_blend`)?
/// Whether an envelope of type is written live is known once its type is
/// ([`Writer::write_envelope`]).
fn live_art_reads(n: &Node) -> bool {
    n.appearance.items.is_empty() && !(matches!(n.kind, NodeKind::Blend { .. }) && (n.extras().mask.is_some() || holds_type(n)))
}

/// Does `n`, or an object in it when it isn't live art ([`is_live`]), need an art style of its own, which
/// the style of a group around it leaves it without: for a brush, a paint stack ([`paint_stack`]) or a
/// link to a graphic style?
fn needs_style(n: &Node) -> bool {
    let inner = || n.children().is_some_and(|c| c.iter().any(|c| needs_style(c)));
    brushed(n) || paint_stack(n) || n.extras().graphic_style.is_some() || (!is_live(n) && inner())
}

/// Is the clipping path of clipping group `children` a path or compound path with points, and does none
/// of the others need an art style of its own ([`needs_style`])?
fn clips_plain_art(children: &[Arc<Node>]) -> bool {
    vectorcraft_doc::split_clipping_path(children).is_some_and(|(clip, mut rest)| clip_path(clip).is_some() && !rest.any(|c| needs_style(c)))
}

/// Is `orig`, one of the [`styled_objects`], written without an art style in a graph, which then
/// stays a graph: type, a clipping group, live art ([`is_live`]), a group holding any, an image or a
/// member with live effects, an image with other effects than a Warp alone ([`live_effects_image`]), or
/// an object whose style only holds its fills and strokes ([`only_stacked`], which takes `doc`)?
pub(super) fn plain_in_graphs(orig: &Node, doc: &Document) -> bool {
    fn members_have_effects(n: &Node) -> bool {
        matches!(&n.kind, NodeKind::Group { children, .. }
            if children.iter().any(|c| !c.appearance.effects.is_empty() || members_have_effects(c)))
    }
    let kept = |n: &Node| is_live(n) || is_type(n) || matches!(n.kind, NodeKind::Image(_));
    only_stacked(orig, doc)
        || match &orig.kind {
            NodeKind::Group { clip, .. } => *clip || holds(orig, kept) || members_have_effects(orig),
            _ => is_type(orig) || is_live(orig) || live_effects_image(orig),
        }
}

/// Is `n` a gradient mesh, blend, envelope or symbol instance?
fn is_live(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Mesh(_) | NodeKind::Blend { .. } | NodeKind::Envelope { .. }) || is_instance(n)
}

fn is_instance(n: &Node) -> bool {
    matches!(n.kind, NodeKind::SymbolInstance { .. })
}

/// The art of `doc`'s symbol `name`; none when it doesn't have the symbol.
fn symbol_art<'d>(doc: &'d Document, name: &str) -> &'d [Arc<Node>] {
    doc.symbols.iter().find(|s| s.name == name).map_or(&[], |s| std::slice::from_ref(&s.art))
}

/// Is `n`, or an object in it when it is a group (at any depth in its groups), one that `is` accepts?
fn holds(n: &Node, is: fn(&Node) -> bool) -> bool {
    match &n.kind {
        NodeKind::Group { children, .. } => children.iter().any(|c| holds(c, is)),
        _ => is(n),
    }
}

/// Is `n` type, or does any object in it ([`Node::children`], at any depth) hold some? Opacity masks aren't
/// looked at.
pub(super) fn holds_type(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Text(_)) || n.children().is_some_and(|c| c.iter().any(|c| holds_type(c)))
}

/// Has type `n` fills or strokes of its own, apart from its characters' colors, shown or hidden?
fn painted_type(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Text(_)) && n.appearance.items.iter().any(|i| !i.paint().is_none())
}

/// Is `n` an image, embedded or linked, without an opacity mask whose appearance is one Warp, with
/// no fills or strokes that paint and no effects on them: an image the reader reads with its Warp
/// live ([`crate::import::read_parsed_style`]'s `image_shape`)?
fn warped_image(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Image(_))
        && n.extras().mask.is_none()
        && matches!(n.appearance.effects.as_slice(), [e] if e.id.starts_with("warp."))
        && n.appearance.items.iter().all(|i| i.paint().is_none() && i.effects().is_empty())
}

/// Has path or compound path `n` an effect that changes geometry, shown or hidden, on a fill or stroke
/// that paints? The effects Don't Fill Open Paths draws a fill with
/// ([`vectorcraft_doc::open_fills::is_part_effect`]) don't count: no one added them.
fn bent_row(n: &Node) -> bool {
    let bends = |e: &Effect| vectorcraft_effects::is_geometry(&e.id) && !vectorcraft_doc::open_fills::is_part_effect(&e.id);
    matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
        && n.appearance.items.iter().filter(|i| !i.paint().is_none()).flat_map(AppearanceItem::effects).any(bends)
}

fn is_warp(e: &Effect) -> bool {
    e.id.starts_with("warp.")
}

/// Is `n` a path or compound path with points, other than a guide, that has a Warp on the object or an
/// effect that changes geometry on a fill or stroke that paints ([`bent_row`]), shown or hidden: one
/// whose drawn look alone loses the effect?
pub(super) fn loses_warp(n: &Node) -> bool {
    (bent_row(n) || n.appearance.effects.iter().any(is_warp)) && drawn_path(n)
}

/// Is `n` a path other than a guide, or a compound path, with points?
fn drawn_path(n: &Node) -> bool {
    match &n.kind {
        NodeKind::Path { path, guide: false, .. } => has_points(path),
        NodeKind::Compound { .. } => has_points(&compound_path(n)),
        _ => false,
    }
}

/// Is `n` a path or compound path with points, other than a guide, that has an effect that changes
/// geometry on the object, shown or hidden, and doesn't lose a Warp or an effect on a fill or stroke
/// ([`loses_warp`]): one whose drawn look alone loses that effect?
pub(super) fn loses_distort(n: &Node) -> bool {
    n.appearance.effects.iter().any(|e| vectorcraft_effects::is_geometry(&e.id)) && !loses_warp(n) && drawn_path(n)
}

/// [`copy_loses_warp`] for the other geometry effects on the object ([`loses_distort`]).
pub(super) fn copy_loses_distort(styled: Option<&StyledMap>) -> bool {
    copy_loses(styled, loses_distort)
}

/// Does a path or compound path among `styled`, the objects of a definition that may have an art
/// style, lose an effect ([`loses_warp`]) in a copy of the definition's art, which has no art styles?
pub(super) fn copy_loses_warp(styled: Option<&StyledMap>) -> bool {
    copy_loses(styled, loses_warp)
}

/// Is there a path or compound path among `styled` that `loses` an effect ([`copy_loses_warp`])?
fn copy_loses(styled: Option<&StyledMap>, loses: fn(&Node) -> bool) -> bool {
    styled.is_some_and(|objects| objects.values().any(|n| loses(n)))
}

/// Has path or compound path `n` a Warp that shows on the object, or an effect that shows on a fill or
/// stroke that paints: one the reader compares with its drawn look, with one of its checks?
fn compared_path(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) && crate::import::bends_path(&n.appearance)
}

/// The most lines that the reader compares of one outline under Zig Zag or Pucker & Bloat.
const MAX_COMPARED_LINES: usize = 2_000;

/// The reader's limit on point-to-line distances for one object's outline comparison.
const MAX_COMPARED_DISTANCES: f64 = 4_000_000.0;

/// The reader's spacing in points between samples along each line.
const OUTLINE_SAMPLE_SPACING: f64 = 0.125;

/// The lines and distances left for outline comparisons or taken by one comparison.
#[derive(Clone, Copy, Default)]
pub(super) struct OutlineWork {
    pub(super) lines: usize,
    pub(super) pairs: usize,
}

impl OutlineWork {
    /// The reader allows 16 objects' worth of counted and flattened segments and point-to-segment distances per file.
    pub(super) const FILE: Self = Self { lines: 16 * crate::import::MAX_OUTLINE_LINES, pairs: 16 * 4_000_000 };
}

/// The reader counts a lone anchor as one segment.
fn outline_segments(path: &PathData) -> usize {
    path.subpaths.iter().map(|s| s.segment_count().max(1)).sum()
}

/// Count the source path and the segments Zig Zag reserves before drawing it. Pucker & Bloat
/// reserves one output segment per input segment. The members of a compound path or group count as
/// objects too, at any depth.
fn outline_reservation(orig: &Node) -> usize {
    fn counted(n: &Node, times: usize) -> usize {
        let own = n.path_data().map_or(0, outline_segments).saturating_mul(times).saturating_add(1);
        n.children().into_iter().flatten().fold(own, |total, child| total.saturating_add(counted(child, times)))
    }
    let times = orig
        .appearance
        .effects
        .iter()
        .filter(|e| e.visible && e.id == "distort.zigZag")
        .fold(1_usize, |times, e| times.saturating_mul(e.params["ridges"].as_f64().unwrap_or(4.0).clamp(0.0, 100.0) as usize + 1));
    counted(orig, times)
}

/// The outlines of the paths in the drawn look `look`, a path, a compound path or a group that doesn't
/// clip of them. Other art has none.
fn look_outline(look: &Node) -> Option<PathData> {
    match &look.kind {
        NodeKind::Path { path, .. } => Some(path.clone()),
        NodeKind::Compound { .. } => Some(compound_path(look)),
        NodeKind::Group { children, clip: false } => {
            Some(PathData::new(children.iter().filter_map(|c| look_outline(c)).flat_map(|p| p.subpaths).collect()))
        }
        _ => None,
    }
}

/// The segments the reader counts in the drawn look `look`: one at least for each path.
fn look_segments(look: &Node) -> usize {
    let members: usize = look.children().into_iter().flatten().map(|c| look_segments(c)).sum();
    members.saturating_add(look.path_data().map_or(0, outline_segments)).max(1)
}

/// Check the drawn path or compound path against the reader's line and distance limits, and it or a
/// drawn group against what the file has `left`. Flatten curves to within 0.025 points and count one
/// distance per sample in each direction, including both ends of each line, at `scale` times the size
/// of `look`: the reader compares at the document's size, and a large canvas is written smaller. The
/// reader can check additional distances. Other looks take no work here.
fn outline_comparable(look: &Node, orig: &Node, left: OutlineWork, scale: f64) -> Option<OutlineWork> {
    use kurbo::{PathEl, Point};

    let Some(path) = look_outline(look) else { return Some(OutlineWork::default()) };
    let (mut start, mut last) = (Point::ZERO, Point::ZERO);
    let mut lines = 0;
    let mut distances = 0.0;
    craft_geom::flatten(path.to_bezpath(), 0.025 / scale, |el| {
        let to = match el {
            PathEl::MoveTo(p) => {
                (start, last) = (p, p);
                return;
            }
            PathEl::LineTo(p) => p,
            PathEl::ClosePath => start,
            _ => return,
        };
        lines += 1;
        distances += 2.0 * (((to - last).hypot() * scale / OUTLINE_SAMPLE_SPACING).ceil() + 2.0);
        last = to;
    });
    // The objects of a group are compared each with its own part of the look.
    let group = matches!(look.kind, NodeKind::Group { .. });
    let comparable = group || (lines <= MAX_COMPARED_LINES && distances <= MAX_COMPARED_DISTANCES);
    if !comparable {
        return None;
    }
    // The reader counts the look, then the segments the effect makes and one object, and flattens
    // both outlines. It also keeps the count of segments that a later effect, such as Convert to
    // Shape, takes away.
    let made = outline_segments(&path).saturating_add(1);
    let made = made.max(outline_reservation(orig));
    let lines = look_segments(look).saturating_add(made).saturating_add(2 * lines);
    let work = OutlineWork { lines, pairs: distances as usize + 1 };
    (work.lines <= left.lines && work.pairs <= left.pairs).then_some(work)
}

/// Does the reader compare the object's outline for a visible Zig Zag or an active Pucker & Bloat?
/// Type uses a separate comparison. [`Writer::copies_after`] counts comparisons for Transform copies.
fn outline_compared(n: &Node) -> bool {
    let effects = &n.appearance.effects;
    !matches!(n.kind, NodeKind::Text(_)) && (effects.iter().any(|e| e.visible && e.id == "distort.zigZag") || crate::import::puckers_outline(effects))
}

/// Is `n` a path or compound path whose appearance the reader reads with its Warps and the effects on
/// its fills and strokes live ([`crate::import::read_parsed_style`]'s `path_warp`) where it draws as
/// its drawn look: a Warp on the object or effects on fills or strokes that paint, [`MAX_PATH_WARPS`]
/// of them at most, those on fills and strokes of the kinds the reader takes there
/// ([`crate::import::path_row_takes`]), and no Warp that the reader's map draws otherwise ([`warp_map_changes`]);
/// solid colors but for one gradient fill at most, shown, neither repeated nor reflected, and one the
/// data holds as a gradient ([`writable_gradient`]: not a freeform or contour one); no brushes, dashes
/// aligned to corners and path ends, or arrowheads; and on the object no effect the drawn look is
/// written without (shadows, glows, feathers and blurs) and no Distort & Transform effect?
fn warped_path(n: &Node) -> bool {
    let ap = &n.appearance;
    let rows = || ap.items.iter().filter(|i| !i.paint().is_none());
    let held = |i: &AppearanceItem| match i {
        AppearanceItem::Fill(f) => match &f.paint {
            Paint::Gradient(g) => f.visible && !g.gradient.is_spread() && writable_gradient(&g.gradient),
            Paint::Pattern { .. } => false,
            Paint::Solid { .. } | Paint::None => true,
        },
        AppearanceItem::Stroke(s) => {
            matches!(s.paint, Paint::Solid { .. })
                && s.brush.is_none()
                && s.start_arrow.is_none()
                && s.end_arrow.is_none()
                && !s.dash.as_ref().is_some_and(|d| d.align_corners && d.is_dashed())
        }
    };
    let counted = || ap.effects.iter().filter(|e| is_warp(e)).count() + rows().map(|i| i.effects().len()).sum::<usize>();
    let taken = |e: &Effect| crate::import::path_row_takes(&e.id, &vectorcraft_effects::merged_params(&e.id, &e.params));
    matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
        && (1..=MAX_PATH_WARPS).contains(&counted())
        && rows().next().is_some()
        && rows().all(|i| held(i) && i.effects().iter().all(taken))
        && rows().filter(|i| matches!(i.paint(), Paint::Gradient(_))).count() <= 1
        && !ap.effects.iter().chain(rows().flat_map(AppearanceItem::effects)).any(warp_map_changes)
        && !ap
            .effects
            .iter()
            .any(|e| ["distort.", "blur."].iter().any(|p| e.id.starts_with(p)) || (e.visible && vectorcraft_effects::is_raster(&e.id)))
}

/// Does the drawn look `look` of path or compound path `orig` have the gradient of `orig`'s fill, when
/// it has one, where `orig` places it before its effects? The reader takes the gradient's place from
/// the look and moves it with the effects from there, so one that an effect moved would be moved twice.
fn gradient_stays(look: &Node, orig: &Node) -> bool {
    fn placed(n: &Node, out: &mut Vec<GradientPaint>) {
        if super::visible_items(n).iter().any(|i| matches!(i.paint(), Paint::Gradient(_))) {
            let mut pinned = n.clone();
            pinned.pin_gradients();
            out.extend(super::visible_items(&pinned).into_iter().filter_map(|i| match i.paint() {
                Paint::Gradient(g) => Some((**g).clone()),
                _ => None,
            }));
        }
        n.children().into_iter().flatten().for_each(|c| placed(c, out));
    }
    let (mut own, mut drawn) = (vec![], vec![]);
    placed(orig, &mut own);
    let Some(own) = own.first() else { return true };
    placed(look, &mut drawn);
    !drawn.is_empty() && drawn.iter().all(|g| same_place(g, own))
}

/// `n`, in the art of an opacity mask, as the reader compares it with its drawn look on each page once the
/// layers are read ([`crate::import::compared_in_mask`]): shown, without its opacity mask and, for an
/// image, without shadows, glows, feathers and blurs.
fn as_compared_in_mask(n: &Node) -> Node {
    let mut n = if matches!(n.kind, NodeKind::Image(_)) { crate::import::without_raster_effects(n, &n.appearance) } else { n.clone() };
    n.visible = true;
    if n.extras().mask.is_some() {
        n.extras_mut().mask = None;
    }
    n
}

/// Add to `out` the ids of `n` and the objects in it that are visible, as all that holds them is. The art
/// of opacity masks is not among them.
fn shown_ids(n: &Node, out: &mut HashSet<NodeId>) {
    if n.visible {
        out.insert(n.id);
        n.children().into_iter().flatten().for_each(|c| shown_ids(c, out));
    }
}

/// The paths and compound paths among `objects` that take a check of the reader's ([`compared_path`],
/// [`warped_path`]). `art` is the art they are in as baking left it: a path whose gradient an effect
/// moves there is written as its drawn look ([`Writer::path_reads`]) and takes none.
fn weighed_paths<'a>(objects: &'a StyledMap, art: &[Arc<Node>]) -> Vec<&'a Arc<Node>> {
    let mut paths: HashMap<NodeId, &Arc<Node>> = objects.iter().filter(|(_, n)| compared_path(n) && warped_path(n)).map(|(id, n)| (*id, n)).collect();
    let graded = |n: &Node| super::visible_items(n).iter().any(|i| matches!(i.paint(), Paint::Gradient(_)));
    // The objects whose look isn't found yet. The pieces that baking makes of a path follow the group
    // that holds them, and have its id.
    let mut unseen: HashMap<NodeId, &Arc<Node>> = paths.iter().filter(|(_, n)| graded(n)).map(|(id, n)| (*id, *n)).collect();
    if !unseen.is_empty() {
        let mut seen = HashSet::new();
        for a in art {
            walk_with_masks_once(a, &mut seen, &mut |look| {
                if unseen.remove(&look.id).is_some_and(|n| !gradient_stays(look, n)) {
                    paths.remove(&look.id);
                }
            });
        }
    }
    paths.into_values().collect()
}

/// Is `n` an image, embedded or linked, with or without an opacity mask, whose appearance is Drop
/// Shadow, Inner Glow, Outer Glow, Feather and Gaussian Blur effects alone, one or several, with no
/// fills or strokes that paint and no effects on them? They leave the image's pixels and place as
/// they are, so the reader takes such a style without weighing it against the drawn look
/// ([`crate::import::read_parsed_style`]'s `simple`). Not a distorted image or one in perspective,
/// which isn't written as one image.
fn raster_effects_image(n: &Node) -> bool {
    flat_unpainted_image(n) && !n.appearance.effects.is_empty() && n.appearance.effects.iter().all(raster_effect)
}

/// Is `n` an image, embedded or linked, neither distorted nor in perspective, with no fills or
/// strokes that paint and no effects on them?
fn flat_unpainted_image(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Image(_))
        && !n.is_distorted_image()
        && n.projection().is_none()
        && n.appearance.items.iter().all(|i| i.paint().is_none() && i.effects().is_empty())
}

/// Is `e` one of the effects of a [`raster_effects_image`]?
pub(super) fn raster_effect(e: &Effect) -> bool {
    crate::import::IMAGE_RASTER_EFFECTS.contains(&e.id.as_str())
}

/// Is `n` an image as in [`raster_effects_image`] whose effects are one or several Warps and
/// Transforms, in any order, alone or with the effects of such an image, but not a [`warped_image`]?
/// The reader takes its style ([`crate::import::read_parsed_style`]'s `image_shape`) where the image
/// draws with the Warps and Transforms as its drawn look ([`draws_as_look`]).
fn shaped_image(n: &Node) -> bool {
    let mut shapes = n.appearance.effects.iter().filter(|e| !raster_effect(e)).peekable();
    flat_unpainted_image(n) && !warped_image(n) && shapes.peek().is_some() && shapes.all(|e| e.id.starts_with("warp.") || e.id == "distort.transform")
}

/// How many of the reader's checks `orig`, a [`warped_image`] or a [`shaped_image`], takes
/// ([`crate::import::image_checks`]).
fn checks_of(orig: &Node) -> usize {
    crate::import::image_checks(&orig.appearance)
}

/// Is `n` an image that may be written with its Warp or Transforms, which takes one of the reader's
/// checks ([`Writer::checks_left`])? One with a Warp of an earlier map is written as its drawn look
/// ([`Writer::check_left`]).
fn checked_image(n: &Node) -> bool {
    (warped_image(n) || shaped_image(n)) && !n.appearance.effects.iter().any(warp_map_changes)
}

/// Is `n` an image that keeps several effects, or one that isn't a Warp, in an art style
/// ([`raster_effects_image`], [`shaped_image`])?
pub(super) fn live_effects_image(n: &Node) -> bool {
    raster_effects_image(n) || shaped_image(n)
}

/// How deep the groups of an image's drawn look may nest for the image to have an art style.
const MAX_LOOK_DEPTH: usize = 32;

/// How many times over the drawn look of `orig`, an embedded image with a Warp, and the image itself
/// can hold its pixels: whole in the first piece and in the image itself, and in the other pieces of
/// the image and of each copy that Transforms make the boxes around them, which overlap.
fn warped_copies(orig: &Node) -> usize {
    crate::import::transform_copies(&orig.appearance).saturating_add(1).saturating_mul(2).saturating_add(2)
}

/// The objects and the images that [`Writer::styled_object`] writes in the group of a drawn look of
/// `n`, an image as baking left it: its copies in their clipping path, a compound path of a frame for
/// each copy of a Transform, or the pieces that its Warps cut it and its copies into. `None` for art
/// that isn't made of those.
fn look_size(n: &Node) -> Option<(usize, usize)> {
    match &n.kind {
        NodeKind::Group { children, clip: false } => members_size(children.iter(), 0),
        _ => art_size(n, 0),
    }
}

/// [`look_size`] of the members `nodes` of a group, at `depth`.
fn members_size<'a>(mut nodes: impl Iterator<Item = &'a Arc<Node>>, depth: usize) -> Option<(usize, usize)> {
    nodes.try_fold((0_usize, 0_usize), |(objects, images), c| {
        let (o, i) = art_size(c, depth)?;
        Some((objects.saturating_add(o), images.saturating_add(i)))
    })
}

/// [`look_size`] of `n`, itself counted, at `depth`.
fn art_size(n: &Node, depth: usize) -> Option<(usize, usize)> {
    match &n.kind {
        NodeKind::Image(_) if !n.is_distorted_image() => Some((1, 1)),
        NodeKind::Group { children, clip } if depth < MAX_LOOK_DEPTH => {
            let (own, (objects, images)) = if *clip {
                let (clip, rest) = vectorcraft_doc::split_clipping_path(children)?;
                let (path, _) = super::clip_path(clip)?;
                let subpaths: Vec<_> = path.subpaths.iter().filter(|sp| !sp.anchors.is_empty()).collect();
                (1 + super::clip_object_count(&subpaths, None, None), members_size(rest, depth + 1)?)
            } else {
                (1, members_size(children.iter(), depth + 1)?)
            };
            Some((objects.saturating_add(own), images))
        }
        _ => None,
    }
}

/// The box of all that `n` draws, effects included.
fn drawn_box(n: &Node, symbols: &SymbolBoxes<'_>) -> Option<Rect> {
    craft_geom::union_opt(n.visual_bounds_with(symbols), vectorcraft_render::effect_bounds(symbols, n))
}

/// The box the reader compares with pages for art on the layers. For an image, it leaves out the
/// opacity mask and raster effects.
fn comparison_box(n: &Node, symbols: &SymbolBoxes<'_>) -> Option<Rect> {
    if matches!(n.kind, NodeKind::Image(_)) {
        drawn_box(&crate::import::without_raster_effects(n, &n.appearance), symbols)
    } else {
        drawn_box(n, symbols)
    }
}

/// Does the reader find that `orig`, a [`shaped_image`] with style text `text`, draws as its drawn
/// look, `n` as baking left it, in the data of `doc` ([`crate::import::image_draws_as`])? `parsed`
/// holds the texts already parsed. What geometry effects make for the comparison is taken from `work`. A
/// comparison that finds it doesn't, or that needs more than `work` has left, takes its checks
/// ([`checks_of`]) from `checks_left`; an image that can't be compared, or whose blur draws in another
/// order ([`crate::import::blurs_follow`]), takes none, as in the reader. The reader draws the image
/// `more` times after that comparison ([`Writer::more_drawings`]). One that needs more than `work` has
/// left gives back what it took ([`give_back_work`], from `refunds`).
fn draws_as_look(
    doc: &Document,
    n: &Node,
    orig: &Node,
    text: &str,
    parsed: &mut Parsed,
    checks_left: &mut usize,
    (work, refunds, more): (&mut vectorcraft_effects::EffectWork, &mut vectorcraft_effects::EffectWork, usize),
) -> ImageLook {
    let ppi = parsed.ppi;
    let read = parsed.get(text).and_then(|st| crate::import::read_parsed_style(st, &[], false, None));
    let Some(read) = read.filter(|read| crate::import::blurs_follow(&read.appearance)) else { return ImageLook::NotCompared };
    let before = *work;
    let look = crate::import::image_draws_as(orig, &read.appearance, n, &doc.patterns, &doc.images, ppi, (&mut *work, more));
    if look == ImageLook::NoWork {
        give_back_work(work, before, refunds);
    }
    if matches!(look, ImageLook::Unlike | ImageLook::NoWork) {
        *checks_left = checks_left.saturating_sub(checks_of(orig));
    }
    look
}

/// Set `work`, what is left for the comparisons with drawn looks, back to what it was `before` an object
/// that turned out not to fit: that is written as its drawn look, which opening doesn't compare. What is
/// given back is taken from `refunds`, which limits how much a save works out for such objects, and stays
/// spent (`false`) with less left there.
fn give_back_work(
    work: &mut vectorcraft_effects::EffectWork,
    before: vectorcraft_effects::EffectWork,
    refunds: &mut vectorcraft_effects::EffectWork,
) -> bool {
    let given = refunds.take(work_spent(before, *work));
    if given {
        *work = before;
    }
    given
}

/// What was taken of the work left for geometry effects, `before`, when `left` is left of it.
fn work_spent(before: vectorcraft_effects::EffectWork, left: vectorcraft_effects::EffectWork) -> vectorcraft_effects::EffectWork {
    vectorcraft_effects::EffectWork::new(before.anchors().saturating_sub(left.anchors()), before.lines().saturating_sub(left.lines()))
}

/// What geometry effects may still make for this file's comparisons with drawn looks: what `save`, the
/// comparisons of paths and type under a Warp, holds once they are set up, `before` until then.
fn work_in<'a>(
    save: &'a mut Option<crate::import::WarpedTypeSave>,
    before: &'a mut vectorcraft_effects::EffectWork,
) -> &'a mut vectorcraft_effects::EffectWork {
    match save {
        Some(save) => &mut save.work,
        None => before,
    }
}

pub(in crate::ai_editing) const EARLIER_WARPS: &str = "images with a Warp that keeps its earlier shape (`version` 0) are written as their drawn look, without their Warp, in the editing data for other apps";

/// Does effect `e` draw otherwise once it is read back: a Warp with an earlier map than the one the
/// reader gives every Warp ([`vectorcraft_effects::WARP_NET`]), as the file holds no map version?
/// Not a hidden one, or one without a bend and a distortion, which draw the same with either map.
fn warp_map_changes(e: &Effect) -> bool {
    e.visible
        && e.id.starts_with("warp.")
        && vectorcraft_effects::map_version(&e.params) < vectorcraft_effects::WARP_NET
        && vectorcraft_effects::warp_bends(&e.id, &e.params)
}

/// Does `n` have a stroke with a brush that paints, one that its art style holds ([`Writer::style_text`]
/// leaves out what paints nothing)?
pub(super) fn brushed(n: &Node) -> bool {
    n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some() && !s.paint.is_none()))
}

/// Does `n`, other than type, have a hidden stroke with a brush, which only an art style keeps?
fn hides_brush(n: &Node) -> bool {
    let hidden = |i: &AppearanceItem| matches!(i, AppearanceItem::Stroke(s) if !s.visible && s.brush.is_some() && !s.paint.is_none());
    !is_type(n) && n.appearance.items.iter().any(hidden)
}

/// Are the fills and strokes of path or compound path `n` a stack that an art style holds and the
/// reader reads placed on the outline ([`crate::import::read_parsed_style`]'s `stacked`), with or
/// without live effects on the object: several fills or strokes, or some with an opacity or a
/// blending mode of their own, all solid colors or gradient fills, without brushes or effects of
/// their own? Each gradient fill is shown, as the reader places it where the drawn look has the
/// gradient of its name. Two fills whose gradients share a definition, and so a name, are refused
/// when their style is read back.
fn paint_stack(n: &Node) -> bool {
    if !stack_paints(n) {
        return false;
    }
    let painting = || n.appearance.items.iter().filter(|i| !i.paint().is_none());
    let fills = painting().filter(|i| i.is_fill()).count();
    painting().any(super::translucent) || fills > 1 || painting().count() - fills > 1
}

/// Is `n` a path or compound path whose fills and strokes that paint have only the paints a stack
/// ([`paint_stack`]) has, without brushes or effects of their own, however many they are?
fn stack_paints(n: &Node) -> bool {
    let held = |i: &AppearanceItem| match i.paint() {
        Paint::Solid { .. } => true,
        Paint::Gradient(_) => i.is_fill() && i.visible(),
        Paint::Pattern { .. } | Paint::None => false,
    };
    matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
        && n.appearance
            .items
            .iter()
            .filter(|i| !i.paint().is_none())
            .all(|i| held(i) && i.effects().is_empty() && !matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some()))
}

/// Does path or compound path `n` show a stroke inside or outside it, or one with a width profile,
/// that an art style holds ([`Writer::stroke_filter`]), among fills and strokes that one holds
/// ([`stack_paints`]), if only a single one? Without a style the stroke is written as its filled outline.
fn sided_path(n: &Node) -> bool {
    let sided = |i: &&AppearanceItem| match i {
        AppearanceItem::Stroke(s) => {
            (s.align != StrokeAlign::Center || s.profile.is_some()) && !s.overprint && s.start_arrow.is_none() && s.end_arrow.is_none()
        }
        AppearanceItem::Fill(_) => false,
    };
    stack_paints(n) && super::visible_items(n).iter().any(sided)
}

/// Is one pattern fill all that path or compound path `n` paints, shown, opaque, in Normal mode and
/// without effects? The reader takes a style with a pattern as a stack
/// ([`crate::import::read_parsed_style`]'s `stacked`), also one of a single fill, and places the
/// pattern where the drawn look has it.
fn pattern_filled(n: &Node) -> bool {
    let mut painting = n.appearance.items.iter().filter(|i| !i.paint().is_none());
    let (Some(item), None) = (painting.next(), painting.next()) else { return false };
    matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
        && item.is_fill()
        && matches!(item.paint(), Paint::Pattern { .. })
        && item.visible()
        && !super::translucent(item)
        && item.effects().is_empty()
        && n.appearance.effects.is_empty()
}

/// How many objects `orig` counts as without its look: type its stubs, `live` art one.
fn own_objects(orig: &Node, typed: Option<&StyledType>, live: Option<&LiveArt>) -> usize {
    match &orig.kind {
        NodeKind::Path { path, .. } => super::object_count(path.subpaths.iter().filter(|sp| !sp.anchors.is_empty()).count()),
        NodeKind::Compound { .. } => super::object_count(compound_path(orig).subpaths.iter().filter(|sp| !sp.anchors.is_empty()).count()),
        NodeKind::Group { .. } | NodeKind::Image(_) | NodeKind::SymbolInstance { .. } => 1,
        _ if live.is_some() => 1,
        _ => typed.map_or(0, |typed| texts::stub_objects(&typed.text)),
    }
}

/// How much of `room` for objects is left once `n`, a drawn look of paths, images and groups of them, and
/// the art of its opacity masks are written. `None` when they don't fit, or for other art, such as type
/// and strokes with a brush or a gradient, whose size is known only when it is written.
fn room_after(n: &Node, room: usize) -> Option<usize> {
    let objects = match &n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => {
            let items = super::visible_items(n);
            if items.iter().any(|i| matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some() || matches!(s.paint, Paint::Gradient(_)))) {
                return None;
            }
            let each = own_objects(n, None, None);
            // A group of an object for each fill and stroke.
            if super::splits(n) { each.saturating_mul(items.len()).saturating_add(1) } else { each }
        }
        NodeKind::Image(_) | NodeKind::Group { .. } => 1,
        _ => return None,
    };
    let left = room.checked_sub(objects)?;
    // A compound path is one object of all its parts.
    let members = if let NodeKind::Group { children, .. } = &n.kind { children.as_slice() } else { &[] };
    let mask = n.extras().mask.as_ref().map(|m| &m.art);
    members.iter().chain(mask).try_fold(left, |room, member| room_after(member, room))
}

/// Is `n` a stack ([`paint_stack`]) with a gradient fill?
fn graded_stack(n: &Node) -> bool {
    paint_stack(n) && n.appearance.items.iter().any(|i| matches!(i.paint(), Paint::Gradient(_)))
}

/// Is `orig`, one of the [`styled_objects`], written without an art style on a large canvas: a symbol
/// instance, a gradient mesh, a blend, an envelope, a stack with a gradient fill ([`graded_stack`]) on
/// an object other than type, or a path or compound path with a Warp ([`loses_warp`]) or with dashes
/// aligned to corners ([`dashed_path`]), which are compared with their drawn look at the document's
/// own size?
fn drawn_on_large_canvas(orig: &Node) -> bool {
    let live = matches!(orig.kind, NodeKind::SymbolInstance { .. } | NodeKind::Mesh(_) | NodeKind::Blend { .. } | NodeKind::Envelope { .. });
    live || (!is_type(orig) && graded_stack(orig)) || loses_warp(orig) || dashed_path(orig)
}

/// Does the reader give type `n` an art style of its appearance without weighing it against the drawn
/// look: solid colors alone, without a Warp, a brush on a stroke that paints, or dashes aligned to
/// corners and path ends (such type may come in as its drawn look)? Not type in perspective: its text
/// object is flat. [`Writer::type_style_reads`] says it for type that is compared with its look.
fn plain_type_style(n: &Node) -> bool {
    let ap = &n.appearance;
    let plain = |i: &AppearanceItem| match i {
        _ if i.paint().is_none() => true,
        AppearanceItem::Stroke(s) if s.brush.is_some() || corner_dashed(i) => false,
        _ => i.paint().color().is_some(),
    };
    let warps = |effects: &[Effect]| effects.iter().any(is_warp);
    n.projection().is_none() && !warps(&ap.effects) && ap.items.iter().all(|i| plain(i) && !warps(i.effects()))
}

/// Is `n` a path or compound path with a stroke whose dashes are aligned to corners and path ends? Its
/// art style holds the alignment, and the reader keeps the stroke where it draws as the object's
/// drawn look ([`Writer::dashed_style`]).
fn dashed_path(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) && crate::import::aligns_dashes(&n.appearance)
}

/// Is `i` a stroke with dashes aligned to corners and path ends?
pub(super) fn corner_dashed(i: &AppearanceItem) -> bool {
    matches!(i, AppearanceItem::Stroke(s) if s.dash.as_ref().is_some_and(|d| d.align_corners && d.is_dashed()))
}

/// Has `n`, one of the [`styled_objects`], an art style only for its fills and strokes
/// ([`paint_stack`], [`sided_path`], [`dashed_path`]) and the effects on them ([`warped_path`]): without live effects on
/// the object, one of `doc`'s graphic styles that it has the look of, or a brush?
fn only_stacked(n: &Node, doc: &Document) -> bool {
    n.appearance.effects.is_empty() && !brushed(n) && n.extras().graphic_style.is_none_or(|id| changed_since(n, id, doc))
}

/// Has object `n`, linked to the graphic style `id` of `doc`, another look than the style gives it, or has `doc` no such
/// style? The link of such an object isn't written ([`Writer::linked_style`]).
fn changed_since(n: &Node, id: u32, doc: &Document) -> bool {
    doc.graphic_style_by_id(id).is_none_or(|g| !g.transparency_matches(n) || !g.appearance_on(n).is_style_of(&n.appearance))
}

/// Does `path` write anything ([`Writer::plain_object`] skips subpaths without points)?
fn has_points(path: &craft_geom::PathData) -> bool {
    path.subpaths.iter().any(|sp| !sp.anchors.is_empty())
}

/// Has `n` no effects, on it or on its fills and strokes, and nothing that baking changes, in it or in
/// what it holds?
fn quiet(n: &Node) -> bool {
    n.appearance.effects.is_empty() && n.appearance.items.iter().all(|i| i.effects().is_empty()) && !vectorcraft_effects::needs_bake(n)
}

/// A path, a compound path or a group of these, written as it is, and read back as it is: in the art of
/// a symbol whose instance has effects that change its outlines.
fn plain_member(n: &Node) -> bool {
    quiet(n)
        && match &n.kind {
            NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } => true,
            NodeKind::Group { children, .. } => children.iter().all(|c| plain_member(c)),
            _ => false,
        }
}

/// May each of `children` be a member of a group written with an art style ([`group_member`])? The
/// clipping object of a clipping group (`clip`) is written as a path, without a style of its own, so it
/// has no live effects and is neither type nor an image.
fn group_members(children: &[Arc<Node>], clip: bool, bent: bool, nesting: bool) -> bool {
    let clips = |c: &Node| c.appearance.effects.is_empty() && !is_type(c) && !matches!(c.kind, NodeKind::Image(_));
    let clipping = vectorcraft_doc::split_clipping_path(children).filter(|_| clip).map(|(clip, _)| clip);
    children.iter().all(|c| group_member(c, bent, nesting) && (!clipping.is_some_and(|clip| Arc::ptr_eq(clip, c)) || clips(c)))
}

/// May `n` be a member of a group written with an art style, written as it is and read back as it is: a
/// path, a compound path, a symbol instance, or (unless the group's effects change its members'
/// outlines, `bent`) type, an image that isn't distorted, a gradient mesh, a blend or an envelope
/// ([`live_art_reads`]), a repeat of plain art, which is written as a group of its copies
/// ([`plain_copies`]), or a group of these? Whether type is written as type and live art live is
/// known once it is ([`Writer::at_group`]). Unless the group is `bent`, a member may have live effects
/// of its own that its own art style holds ([`styled_member`]). Not a graph: on `%_` lines it would be
/// its art, without its data.
fn group_member(n: &Node, bent: bool, nesting: bool) -> bool {
    if n.extras().graph.is_some() || n.appearance.items.iter().any(|i| !i.effects().is_empty()) {
        return false;
    }
    if !n.appearance.effects.is_empty() {
        return !bent && styled_member(n, nesting);
    }
    if let NodeKind::Group { children, clip } = &n.kind {
        return !bakes_members(n) && group_members(children, *clip, bent, nesting);
    }
    !vectorcraft_effects::needs_bake(n)
        && match &n.kind {
            NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } | NodeKind::SymbolInstance { .. } => true,
            NodeKind::Mesh(_) | NodeKind::Blend { .. } | NodeKind::Envelope { .. } => !bent && live_art_reads(n),
            NodeKind::Text(_) => !bent,
            NodeKind::Image(_) => !bent && !n.is_distorted_image(),
            NodeKind::Repeat(r) => !bent && plain_copies(r),
            _ => false,
        }
}

/// Is repeat `r`, a radial, grid or mirror one, of paths, compound paths and groups of them alone
/// ([`plain_member`]), without opacity masks and without an art style of their own ([`needs_style`])?
/// In a group written with an art style its copies are then the same art in the group's drawn look and
/// in the group itself.
fn plain_copies(r: &RepeatSpec) -> bool {
    let masked = |n: &Node| {
        let mut found = false;
        n.walk(&mut |m| found |= m.extras().mask.is_some());
        found
    };
    !matches!(r.kind, RepeatKind::Repeater(_)) && r.source.iter().all(|s| plain_member(s) && !needs_style(s) && !masked(s))
}

/// May `n`, a member of a group written with an art style, be written with an art style of its own for
/// its live effects ([`candidate`])? A group may where `nesting` allows it, and holds no group with
/// live effects of its own: each such group around an object writes the object's drawn look again. An
/// envelope of type may not, nor may an object whose style is compared with its drawn look
/// ([`compared_member`]).
fn styled_member(n: &Node, nesting: bool) -> bool {
    match &n.kind {
        _ if compared_member(n) => false,
        NodeKind::Group { .. } => nesting && !n.knockout_shape && styled_group(n, false),
        NodeKind::Envelope { .. } => !holds_type(n) && candidate(n, false),
        _ => candidate(n, false),
    }
}

/// Does the reader compare `n`, a path, compound path or type, with its drawn look before it keeps the
/// object's art style: with a Warp, dashes aligned to corners or (type) a brush? The object keeps such a
/// style by itself, not as a member of a group written with an art style.
fn compared_member(n: &Node) -> bool {
    let ap = &n.appearance;
    match n.kind {
        NodeKind::Text(_) => crate::import::warps(ap) || crate::import::aligns_dashes(ap) || brushed(n),
        _ => loses_warp(n) || dashed_path(n),
    }
}

/// The art styles written: the Graphic Styles panel's (listed, in its order) and those objects
/// name, each with its text after its name (`/ActiveStyle :` to `/Def ;`).
#[derive(Default)]
pub(in crate::ai_editing) struct Styles {
    /// Every style, in the order written: its name and text.
    known: Vec<(String, String)>,
    /// The panel's styles written that an object may name, by the graphic style's id: each one's
    /// place in [`Self::known`].
    panel: HashMap<u32, usize>,
    /// The panel's styles written: each one's place in the panel and its name.
    listed: Vec<(usize, String)>,
    /// The names in [`Self::listed`].
    listed_names: HashSet<String>,
    /// The places in the panel of the styles still to write, in order ([`Writer::panel_styles`]).
    waiting: Option<Vec<usize>>,
    /// The names of the styles an object may name that wait ([`Writer::panel_styles`]), by the
    /// graphic style's id, and the ids of those an object would have named.
    held: HashMap<u32, String>,
    wanted: HashSet<u32>,
    /// Pattern styles requested by an object, those confirmed in the first pass, and those whose
    /// final position still has to be confirmed in this pass.
    pattern_wanted: HashSet<u32>,
    pattern_links: HashSet<u32>,
    pending_pattern_links: HashSet<u32>,
    /// The names styles have, and the name of each object style by its text.
    names: HashSet<String>,
    by_text: HashMap<String, String>,
    next_anon: u64,
    /// How many objects were written with the graphic style they are linked to.
    pub(super) links_written: usize,
    /// The object styles. Those that no object in [`Self::uses`] is written with hold only type's
    /// paints, its colors' swatch links, its patterns and its gradients ([`Writer::type_paint_style`]),
    /// or are those of objects left out: they are written only when the text document names them.
    own: HashSet<String>,
    /// The objects written with a style, in the order written.
    uses: Vec<StyleUse>,
    /// The style each frame of a thread written as type has, until the frame is written
    /// ([`Writer::plan_thread`]).
    frames: HashMap<NodeId, FrameStyle>,
    /// The style texts checked so far, as the reader parses them.
    pub(super) parsed: Parsed,
}

/// An object written with a style.
struct StyleUse {
    name: String,
    /// It has a brush on its stroke and isn't linked to the style.
    brushed: bool,
    /// It is in a definition written, which stays when the art that first used it doesn't.
    kept: bool,
}

/// The style of a frame of a thread, looked for before the frame is written.
enum FrameStyle {
    Found {
        name: String,
        /// The gradient definitions it uses first ([`Writer::hold_gradients`]).
        gradients: Vec<usize>,
        /// The warnings about what it holds.
        warnings: Vec<String>,
    },
    /// The frame has a style that the reader reads, made again when the frame is written: the
    /// thread's styles define patterns, whose tiles take room only with a frame that has them.
    WithFrame,
}

/// The most style texts [`Parsed`] keeps parsed in one save.
const MAX_PARSED: usize = 4096;
/// The most bytes of style text [`Parsed`] keeps parsed in one save.
const MAX_PARSED_BYTES: usize = 8 << 20;

/// Style texts as the reader parses them ([`crate::import::parse_art_style`]). The first
/// [`MAX_PARSED`] texts, up to [`MAX_PARSED_BYTES`] bytes in all, are each parsed once however many
/// styles and objects are checked with them; a text the reader doesn't parse is kept as `None`.
/// Past that, only the last text checked is kept, and each other text is parsed again when checked.
#[derive(Default)]
pub(super) struct Parsed {
    kept: HashMap<String, Option<crate::import::ParsedStyle>>,
    /// The bytes of the texts in `kept`.
    bytes: usize,
    /// The last text checked that `kept` doesn't hold, with its parse.
    last: Option<(String, Option<crate::import::ParsedStyle>)>,
    /// The raster effects resolution the data gives, which the reader takes a Gaussian Blur's
    /// radius from.
    ppi: f64,
}

#[cfg(test)]
thread_local! {
    /// While set on this thread, [`Parsed`] keeps nothing: every check parses its style text again.
    pub(in crate::ai_editing) static REPARSE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// How many outlines [`bezpath_closure`] has read on this thread.
    pub(in crate::ai_editing) static OUTLINES_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many times [`Writer::with_style`] and [`Writer::plan_thread`] have looked for a type
    /// object's art style on this thread.
    pub(in crate::ai_editing) static TYPE_STYLES_TRIED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many groups [`Writer::with_style`] has tried to write with an art style on this thread.
    pub(in crate::ai_editing) static GROUP_STYLES_TRIED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Parsed {
    /// Style text `text` as the reader parses it (`None` when it doesn't).
    pub(super) fn get(&mut self, text: &str) -> Option<&crate::import::ParsedStyle> {
        #[cfg(test)]
        let reparse = REPARSE.get();
        #[cfg(not(test))]
        let reparse = false;
        if !reparse && self.kept.contains_key(text) {
            return self.kept.get(text).and_then(Option::as_ref);
        }
        if reparse || self.last.as_ref().is_none_or(|(last, _)| last != text) {
            let parsed = crate::import::parse_art_style(known_style("x", text).as_bytes(), "x", self.ppi);
            if !reparse && self.kept.len() < MAX_PARSED && self.bytes.saturating_add(text.len()) <= MAX_PARSED_BYTES {
                self.bytes += text.len();
                return self.kept.entry(text.to_owned()).or_insert(parsed).as_ref();
            }
            self.last = Some((text.to_owned(), parsed));
        }
        self.last.as_ref().and_then(|(_, parsed)| parsed.as_ref())
    }
}

/// The style that an object can be written with ([`Writer::found_style`]).
enum FoundStyle {
    /// The panel's style of this name, which is written already.
    Panel(String),
    /// A style of the object's own with this text, written once it is named ([`Styles::named`]).
    Own(String),
}

impl Styles {
    /// No styles yet, for the data of `doc`, which gives its raster effects resolution in whole
    /// pixels an inch.
    pub(super) fn new(doc: &Document) -> Self {
        Self { parsed: Parsed { ppi: doc.raster_ppi().round(), ..Parsed::default() }, ..Self::default() }
    }

    /// The name of `style`, which is among the styles written from here on (one of an object's own once
    /// an object is written with it).
    fn named(&mut self, style: FoundStyle) -> String {
        match style {
            FoundStyle::Panel(name) => name,
            FoundStyle::Own(text) => self.object_style(text),
        }
    }

    /// The name of an object style of `text`: a style with the same text already there, else a
    /// new one named `Anon` and a number no other style has, unwritten until an object is written
    /// with it.
    fn object_style(&mut self, text: String) -> String {
        if let Some(name) = self.by_text.get(&text) {
            return name.clone();
        }
        let name = loop {
            self.next_anon += 1;
            let name = format!("Anon {}", self.next_anon);
            if !self.names.contains(&name) {
                break name;
            }
        };
        self.names.insert(name.clone());
        self.own.insert(name.clone());
        self.by_text.insert(text.clone(), name.clone());
        self.known.push((name.clone(), text));
        name
    }

    /// How many styles there are and the last number given to an object style, for [`Self::forget`].
    pub(super) fn written(&self) -> (usize, u64) {
        (self.known.len(), self.next_anon)
    }

    /// Take out the object styles added since there were `known` styles and `next_anon` was the last
    /// number given to one ([`Self::written`]).
    pub(super) fn forget(&mut self, (known, next_anon): (usize, u64)) {
        for (name, text) in self.known.drain(known.min(self.known.len())..) {
            self.names.remove(&name);
            self.own.remove(&name);
            self.by_text.remove(&text);
        }
        self.next_anon = next_anon;
    }

    /// How many objects are written with a style.
    pub(super) fn used(&self) -> usize {
        self.uses.len()
    }

    /// The objects written since there were `used` ([`Self::used`]) are in a definition written.
    pub(super) fn keep_uses(&mut self, used: usize) {
        self.uses.iter_mut().skip(used).for_each(|u| u.kept = true);
    }

    /// The objects written since there were `used` aren't written, except those in the definitions
    /// written since.
    pub(super) fn take_back_uses(&mut self, used: usize) {
        let kept: Vec<StyleUse> = self.uses.drain(used.min(self.uses.len())..).filter(|u| u.kept).collect();
        self.uses.extend(kept);
    }

    /// The objects written since there were `used` aren't written, nor are the definitions since.
    pub(super) fn forget_uses(&mut self, used: usize) {
        self.uses.truncate(used);
    }

    /// Is an object written with a brush on its stroke?
    pub(super) fn brush_used(&self) -> bool {
        self.uses.iter().any(|u| u.brushed)
    }
}

/// What the fills of a style paint on ([`Writer::style_text`]).
#[derive(Clone, Copy)]
pub(super) enum PaintOn<'a> {
    /// Any object a graphic style is applied to: a gradient has no placement, only its angle, and a
    /// pattern the graphic style's own.
    Any,
    /// The object the style is written for, with its outline and fill rule when it is a path or
    /// compound path.
    Object(Option<(&'a BezPath, FillRule)>),
}

/// One style as the reader's section holds it: `/KnownStyle :`, `(name) /Name ,`, its text.
pub(super) fn known_style(name: &str, text: &str) -> String {
    format!("/KnownStyle :\n{} /Name ,\n{text}", ps::bytes(name.as_bytes()))
}

/// The number transparency's `Xy` gives the blending mode a live effect's `mode` names (any case,
/// spaces and dashes ignored).
fn mode_code(mode: &str) -> Option<u8> {
    let key: String = mode.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_ascii_lowercase();
    BlendMode::ALL.iter().find(|m| format!("{m:?}").to_ascii_lowercase() == key).map(|m| blend_code(*m))
}

/// A filter's `Xy` line: `mode opacity isolate knockout shape Xy`.
fn xy_line(s: &mut String, xy: Xy) {
    let knockout = match xy.knockout {
        Knockout::Off => 0,
        Knockout::On => 1,
        Knockout::Neutral => 2,
    };
    let _ = write!(s, "{} ", blend_code(xy.blend));
    ps::push_num(s, f64::from(xy.opacity));
    let _ = writeln!(s, " {} {knockout} {} Xy", u8::from(xy.isolate), u8::from(xy.shape));
}

/// The line style of a paint style that isn't a stroke's.
const NO_LINE: &str = "0 J 0 j 1 w 10 M []0 d\n";

/// The bytes counted for the name a gradient of type is defined under, past its swatch's: the reader
/// gives the type that name (`Gradient 12`).
const GRADIENT_NAME: usize = 32;

/// A basic filter's start: its name and kind numbers (`1 0` for an effect, `0 0` for the
/// style's own filters), `/Visible` and the dictionary's start.
fn basic(s: &mut String, name: &str, effect: bool, visible: bool) {
    let _ = write!(s, "/BasicFilter :\n{} {} 0 /Filter ,\n{} /Visible ,\n", ps::bytes(name.as_bytes()), u8::from(effect), u8::from(visible));
}

/// The filters written here that a plug-in draws, by name: the plug-in's file (`/PluginFileName`)
/// and the effect's or brush's name in its menu or panel (`/Title`), as files that hold them have
/// them.
const PLUGINS: [(&str, &str, &str); 21] = [
    ("Adobe Drop Shadow", "DropShadow.aip", "Drop Shadow"), // brand-ok: the filter's name in the files
    ("Adobe Inner Glow", "DropShadow.aip", "Inner Glow"),   // brand-ok: the filter's name in the files
    ("Adobe Outer Glow", "DropShadow.aip", "Outer Glow"),   // brand-ok: the filter's name in the files
    ("Adobe Fuzzy Mask", "FuzzyEffect.aip", "Feather"),     // brand-ok: the filter's name in the files
    ("Adobe Round Corners", "Round.aip", "Round Corners"),  // brand-ok: the filter's name in the files
    ("Adobe Scribble Fill", "ScribbleFill.aip", "Scribble"), // brand-ok: the filter's name in the files
    ("Adobe Shape Effects", "ShapeEffect.aip", "Shape"),    // brand-ok: the filter's name in the files
    ("Adobe Offset Path", "OffsetPath.aip", "Offset Path"), // brand-ok: the filter's name in the files
    ("Adobe Outline Stroke", "OffsetPath.aip", "Outline Stroke"), // brand-ok: the filter's name in the files
    ("Adobe Outline Type", "ArtConverters.aip", "Outline Object"), // brand-ok: the filter's name in the files
    ("Adobe Pathfinder", "Pathfinder.aip", "Pathfinder"),   // brand-ok: the filter's name in the files
    ("Adobe Deform", "Deform.aip", "Warp"),                 // brand-ok: the filter's name in the files
    ("Adobe Transform", "Transform.aip", "Transform"),      // brand-ok: the filter's name in the files
    ("Adobe Free Distort", "Distort.aip", "Free Distort"),  // brand-ok: the filter's name in the files
    ("Adobe Punk and Bloat", "Punk.aip", "Pucker & Bloat"), // brand-ok: the filter's name in the files
    ("Adobe Twirl", "TwirlTool.aip", "Twist"),              // brand-ok: the filter's name in the files
    ("Adobe Zigzag", "ZigZag.aip", "Zig Zag"),              // brand-ok: the filter's name in the files
    ("Adobe PSL Gaussian Blur", "PSLFilterAdapter.aip", "Gaussian Blur"), // brand-ok: the filter's name in the files
    ("Adobe Calligraphic Brush Tool", "CalligraphicBrushTool.aip", "Calligraphic Brush"), // brand-ok: the filter's name in the files
    ("Adobe ArtOnPath Brush Tool", "ArtOnPathBrushTool.aip", "Art Brush"), // brand-ok: the filter's name in the files
    (STROKE_OFFSET, "StrokeOffset.aip", "Stroke Offset Live Effect"),
];

/// The filter of a stroke aligned inside or outside its path.
const STROKE_OFFSET: &str = "Adobe Stroke Offset"; // brand-ok: the filter's name in the files

/// The start ([`basic`]) of the filter `name` that a plug-in draws, with its plug-in's file and its
/// title ([`PLUGINS`]). `None` for a filter whose plug-in isn't known: an app that finds the plug-in
/// by its file can't draw it, so it isn't written.
pub(super) fn plugin_filter(name: &str, visible: bool) -> Option<String> {
    let (_, file, title) = PLUGINS.iter().find(|(filter, ..)| *filter == name)?;
    let mut s = String::new();
    basic(&mut s, name, true, visible);
    let _ = write!(s, "{} /PluginFileName ,\n{} /Title ,\n", ps::bytes(file.as_bytes()), ps::bytes(title.as_bytes()));
    Some(s)
}

/// The start of the basic filter of a stroke on side `align` of its path: a Stroke Style Filter for a
/// centered one, else a Stroke Offset filter, whose side is an entry ([`stroke_side`]).
fn stroke_start(align: StrokeAlign, visible: bool) -> Option<String> {
    if align != StrokeAlign::Center {
        return plugin_filter(STROKE_OFFSET, visible);
    }
    let mut s = String::new();
    basic(&mut s, "Stroke Style Filter", false, visible);
    Some(s)
}

/// The entries of a Stroke Offset filter that say which side of the path the stroke is on: its name,
/// and `StrokeOffsetInside`, 1 for inside and 0 for outside. Empty for a centered stroke, whose filter
/// has no such entries.
fn stroke_side(align: StrokeAlign) -> &'static str {
    match align {
        StrokeAlign::Center => "",
        StrokeAlign::Inside => "(Inside) /String (DisplayString) ,\n1 /Bool (StrokeOffsetInside) ,\n",
        StrokeAlign::Outside => "(Outside) /String (DisplayString) ,\n0 /Bool (StrokeOffsetInside) ,\n",
    }
}

/// The filter that stands for the object's contents in its stack.
const CONDUIT: &str = "/BasicFilter :\n(Conduit Filter) 0 0 /Filter ,\n1 /Visible ,\n;\n /Part ,\n";

/// A basic filter's end.
pub(super) const END_BASIC: &str = "; /Dict ;\n /Part ,\n";

/// The blend filter of transparency `xy`.
fn blend_filter(s: &mut String, xy: Xy) {
    basic(s, "Blend Style Filter", false, true);
    s.push_str("/Dictionary : /NotRecorded ,\n/BlendStyle : ");
    xy_line(s, xy);
    s.push_str(NO_LINE);
    s.push_str("0 XR\n/Def ; \n (BlendStyle) ,\n");
    s.push_str(END_BASIC);
}

/// A live effect's dictionary entries.
#[derive(Default)]
struct Entries(String);

impl Entries {
    fn real(&mut self, key: &str, v: f64) {
        self.real_places(key, v, ps::PLACES);
    }

    /// `v` with at most `places` decimals.
    fn real_places(&mut self, key: &str, v: f64, places: u32) {
        ps::push_num_places(&mut self.0, v, places);
        let _ = writeln!(self.0, " /Real {} ,", ps::bytes(key.as_bytes()));
    }

    fn int(&mut self, key: &str, v: i64) {
        let _ = writeln!(self.0, "{v} /Int {} ,", ps::bytes(key.as_bytes()));
    }

    fn bool(&mut self, key: &str, v: bool) {
        let _ = writeln!(self.0, "{} /Bool {} ,", u8::from(v), ps::bytes(key.as_bytes()));
    }

    fn text(&mut self, key: &str, v: &str) {
        let _ = writeln!(self.0, "{} /UnicodeString {} ,", ps::bytes(v.as_bytes()), ps::bytes(key.as_bytes()));
    }
}

/// Decimals of a Gaussian Blur's standard deviation ([`blur_deviation`]). At 1 ppi the reader
/// multiplies it by 144.
const BLUR_PLACES: u32 = 9;

/// A Gaussian Blur of `radius` points as the data gives it: its standard deviation (half the
/// radius) in pixels at the raster effects resolution `ppi`, rounded to [`BLUR_PLACES`]. It is
/// rounded down where the reader would otherwise read the longest radius it takes
/// ([`vectorcraft_effects::GAUSSIAN_BLUR_MAX_RADIUS`]) as a longer one.
fn blur_deviation(radius: f64, ppi: f64) -> f64 {
    let longest = vectorcraft_effects::GAUSSIAN_BLUR_MAX_RADIUS;
    let scale = 10f64.powi(BLUR_PLACES as i32);
    let written = (radius / 2.0 * ppi / 72.0 * scale).round() / scale;
    if radius <= longest && written * (2.0 * 72.0 / ppi) > longest { written - 1.0 / scale } else { written }
}

/// `p`'s entry `key` as the number that the effect draws with, stored as a number or as text.
fn num(p: &Value, key: &str) -> Option<f64> {
    random_transform::number(p, key)
}

/// `p`'s entry `key` as text, for comparing: lower case, letters and digits only.
fn word(p: &Value, key: &str) -> Option<String> {
    Some(p.get(key)?.as_str()?.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_ascii_lowercase())
}

/// `p`'s entry `key` as the switch that the effect draws with, stored as a boolean or as a number.
fn flag(p: &Value, key: &str) -> Option<bool> {
    p.get(key).and_then(random_transform::read_switch)
}

impl Writer<'_> {
    /// What `paint` writes with [`Self::color`] (a color, a spot or global color, a pattern), as a
    /// string.
    pub(super) fn color_ops(&mut self, paint: &Paint, stroke: bool) -> String {
        let saved = std::mem::take(&mut self.body);
        self.color(paint, stroke);
        std::mem::replace(&mut self.body, saved)
    }

    /// Look at the swatch links of the colors of type `texts` and at its patterns and placed
    /// gradients ([`super::texts::TextDoc::set_link`]): each is held by an art style of one paint, its
    /// color with its swatch at its tint or its pattern or gradient as placed in the document (a
    /// pattern in a symbol's art, in the symbol's space), which key 5 of a run's paint names
    /// ([`Self::type_paint_style`]), or by none.
    pub(in crate::ai_editing) fn link_type_paints(&mut self, texts: &[&TextObject]) {
        // A style's pattern is placed in art space, in a symbol's art in the one its instances'
        // matrices are written in there: the reader takes it where it takes the type's own place.
        let to_art = self.to_art;
        if self.in_symbol {
            self.to_art = self.instance_space;
        }
        for p in self.texts.unlooked_links(texts) {
            let style = self.type_paint_style(&p);
            self.texts.set_link(&p, style);
        }
        self.to_art = to_art;
    }

    /// `texts`, one text object or the frames of a thread, as the text document is given them: each
    /// with its gradients placed ([`Self::type_with_placed_gradients`]) and with an art style that
    /// holds every pattern and gradient of its characters ([`Self::link_type_paints`], which looks at
    /// their swatch links too). `None` when one has none, and for type with a gradient in a symbol's
    /// definition or an envelope's contents: a gradient is placed in the document, which they aren't
    /// drawn in.
    pub(super) fn held_texts<'t>(&mut self, texts: &[&'t TextObject]) -> Option<Vec<Cow<'t, TextObject>>> {
        let in_contents = self.contents_level.is_some_and(|contents| contents.level == (self.hidden, self.nest));
        if (self.in_symbol || in_contents) && texts.iter().any(|t| texts::graded(t)) {
            return None;
        }
        // The first run of a story without characters has the story's style.
        let blank = !texts.iter().any(|t| texts::has_characters(t));
        let mut held = vec![];
        for (k, t) in texts.iter().enumerate() {
            held.push(self.type_with_placed_gradients(t, blank && k == 0)?);
        }
        let own: Vec<&TextObject> = held.iter().map(|t| &**t).collect();
        self.link_type_paints(&own);
        self.texts.places_held(&own).then_some(held)
    }

    /// Type `t` with each gradient its characters are painted with placed in the type's own space as
    /// it is drawn there: one without a place is fitted to the box of the type's layout, a stroke's
    /// to that box with its weight around it, and the stops of one that repeats or reflects are
    /// repeated over what it paints ([`Self::placed_over`]). With `first`, the first run's paints count
    /// without characters too. `None` when one can't be written as a gradient, with the warning, and
    /// when the gradients of all the type take more than the reader reads
    /// ([`super::texts::TextDoc::paint_bytes`]).
    fn type_with_placed_gradients<'t>(&mut self, t: &'t TextObject, first: bool) -> Option<Cow<'t, TextObject>> {
        let limit = crate::import::type_paint_limit();
        let written: Vec<bool> = t.runs.iter().enumerate().map(|(i, r)| !r.text.is_empty() || (first && i == 0)).collect();
        // The names of its patterns and swatches count too, but never make it outlines.
        for p in t.runs.iter().zip(&written).filter(|(_, w)| **w).flat_map(|(r, _)| [&r.style.fill, &r.style.stroke]) {
            if let Paint::Pattern { pattern: name, .. } | Paint::Solid { swatch: Some(name), .. } = p {
                self.texts.paint_bytes = self.texts.paint_bytes.saturating_add(name.len()).min(limit);
            }
        }
        let gradient = |p: &Paint| matches!(p, Paint::Gradient(_));
        if !t.runs.iter().zip(&written).any(|(r, w)| *w && (gradient(&r.style.fill) || gradient(&r.style.stroke))) {
            return Some(Cow::Borrowed(t));
        }
        let (layout, ink) = vectorcraft_text::layout_and_ink(vectorcraft_text::FontDb::global(), t);
        // Type that draws nothing (only a paragraph break in a thread's frame, or no room for its first
        // line) can have a box without extent: its gradients fit its frame or path.
        let shape = match &t.kind {
            TextKind::Area { frame } => frame.bounds(),
            TextKind::OnPath { path, .. } => path.bounds(),
            TextKind::Point => None,
        };
        let bounds = if ink.is_none() {
            // A straight path across or down the page, and characters without a width, give a box
            // that a gradient can't be fitted to: a point is enough where nothing is painted.
            let on = shape.unwrap_or(layout.bounds);
            Rect::from_center_size(on.center(), (on.width().max(1.0), on.height().max(1.0)))
        } else {
            layout.bounds
        };
        let area = ink.map_or(bounds, |i| i.union(bounds));
        let mut placed = t.clone();
        for (r, _) in placed.runs.iter_mut().zip(&written).filter(|(_, w)| **w) {
            let st = &mut r.style;
            if !gradient(&st.fill) && !gradient(&st.stroke) {
                continue;
            }
            // How far the stroke can reach past the glyphs, a miter join's spikes included.
            let stroke = st.stroke_layer();
            let (reach, stroke_box) = (stroke.reach(), stroke.paint_bounds(bounds));
            for (p, bounds, area) in [(&mut st.fill, bounds, area), (&mut st.stroke, stroke_box, area.inflate(reach, reach))] {
                if matches!(p, Paint::Gradient(_)) {
                    *p = self.placed_over(p, bounds, area);
                    let Paint::Gradient(g) = &*p else { return None };
                    let size = crate::import::gradient_size(g).saturating_add(GRADIENT_NAME);
                    self.texts.paint_bytes = self.texts.paint_bytes.checked_add(size).filter(|bytes| *bytes <= limit)?;
                }
            }
        }
        Some(Cow::Owned(placed))
    }

    /// The name of the art style that holds the swatch link of type colored `p`, or the pattern or
    /// gradient `p` placed in the document, or a pattern in a symbol's space
    /// ([`Self::link_type_paints`]): a style of one paint, its fill alone on (`0 1 Xd`), whose
    /// paint is `p` as a path's fill writes it (a spot or global process color by its name and tint,
    /// Registration, a pattern by its name and matrix, a gradient as its instance,
    /// [`Self::instance`]). The reader gives type whose paint names that style the style's color at
    /// its tint, linked to its swatch ([`crate::import::parsed_type_color`]), its pattern
    /// ([`crate::import::parsed_type_pattern`]) or its gradient
    /// ([`crate::import::parsed_type_gradient`]); `None`, and no style, when it wouldn't give the same
    /// swatch and tint (a swatch that is neither spot nor global, for one), the same pattern (one that
    /// can't be defined, [`Self::pattern_writable`]) or a gradient.
    fn type_paint_style(&mut self, p: &Paint) -> Option<String> {
        match p {
            Paint::Solid { swatch: Some(_), .. } => {}
            Paint::Pattern { pattern, .. } if self.pattern_writable(pattern) => {}
            Paint::Gradient(g) => return self.type_gradient_style(g),
            _ => return None,
        }
        let ops = self.color_ops(p, false);
        let text = format!("/SimpleStyle :\n0 O\n{ops}0 1 0 0 0 Xy\n{NO_LINE}0 XR\n0 1 Xd\n/Paint ;\n /Def ;\n");
        let back = self.styles.parsed.get(&text);
        let same = match p {
            Paint::Solid { swatch: Some(name), tint, .. } => {
                let back = back.and_then(crate::import::parsed_type_color);
                matches!(back, Some(Paint::Solid { swatch: Some(n), tint: t, .. }) if n == name && (t - tint).abs() <= 1e-4)
            }
            Paint::Pattern { pattern, .. } => {
                let back = back.and_then(crate::import::parsed_type_pattern);
                back.is_some() && back == self.patterns.written_name(pattern)
            }
            _ => false,
        };
        same.then(|| self.styles.object_style(text))
    }

    /// [`Self::type_paint_style`] for gradient `g` placed in the document: its instance after the
    /// style's `0 1 Xd`, as in a fill's basic filter ([`Self::fill_filter`]), with the matrices that
    /// place it in art space. Its `Bg` numbers are its place in its own square. `None` too for a
    /// radial gradient whose ellipse the written numbers don't keep ([`same_ellipse`]).
    fn type_gradient_style(&mut self, g: &GradientPaint) -> Option<String> {
        let geom = g.geom?;
        let mark = self.gradient_mark();
        let r = geom.length();
        let square = Rect::from_center_size(geom.start, (2.0 * r, 2.0 * r)).to_path(0.1);
        let saved = std::mem::take(&mut self.body);
        self.instance(g, false, false, &square);
        let instance = std::mem::replace(&mut self.body, saved);
        let text = format!("/SimpleStyle :\n0 O\n0 1 0 0 0 Xy\n{NO_LINE}0 XR\n0 1 Xd\n{instance}0 BB\n/Paint ;\n /Def ;\n");
        // The gradient as the reader reads its definition: linear or radial.
        let defined = self.define_gradient(&g.gradient, g.swatch.as_deref());
        let kind = if written_radial(g.gradient.kind) { GradientKind::Radial } else { GradientKind::Linear };
        let defs = HashMap::from([(defined, Gradient { kind, ..g.gradient.clone() })]);
        let to_doc = self.grad_space.inverse();
        let read = self.styles.parsed.get(&text).and_then(|st| crate::import::parsed_type_gradient(st, &defs, to_doc));
        let kept = matches!(&read, Some(Paint::Gradient(back)) if back.geom.is_some_and(|b| kind != GradientKind::Radial || same_ellipse(&b, &geom)));
        if !kept {
            self.gradient_rollback(mark);
            return None;
        }
        Some(self.styles.object_style(text))
    }

    /// A fill style holding a color, as an effect's entry `key` or a fill's own.
    fn fill_style(&mut self, s: &mut String, color: vectorcraft_color::Color, key: &str) {
        let ops = self.color_ops(&Paint::solid(color), false);
        let _ = write!(s, "/FillStyle : 0 O\n{ops}0 1 0 0 0 Xy\n{NO_LINE}0 XR\n0 1 Xd\n/Def ; \n {} ,\n", ps::bytes(key.as_bytes()));
    }

    /// A fill's basic filter, filling by the object's rule (`UseEvenOdd`) and, in a graphic style or
    /// on a group, by the non-zero rule: a color; a gradient, placed on the object's outline or, in a
    /// graphic style, at its angle; or a pattern, placed as in the document or, in a graphic style, as
    /// that places it. `None` for other paint, for a gradient or a pattern on an object without an
    /// outline, and for a graphic style's gradient that is placed or neither linear nor radial.
    fn fill_filter(&mut self, s: &mut String, f: &FillLayer, visible: bool, on: PaintOn<'_>) -> Option<()> {
        if f.overprint {
            return None;
        }
        // A color or a pattern comes before the paint state, a gradient's instance after it.
        let (color, gradient) = match (&f.paint, on) {
            (Paint::Solid { .. }, _) | (Paint::Pattern { .. }, PaintOn::Object(Some(_))) => (self.color_ops(&f.paint, false), String::new()),
            (Paint::Gradient(_), PaintOn::Object(outline)) => {
                let (path, _) = outline?;
                let Paint::Gradient(placed) = self.placed(&f.paint, path.bounding_box()) else { return None };
                (String::new(), format!("Bb\n{}0 BB\n", self.gradient_bg(&placed, path)?))
            }
            // The linear and radial gradients that stand for conic and diamond ones fit an object
            // another way than those do, and an instance without a placement has no aspect ratio.
            (Paint::Gradient(g), PaintOn::Any)
                if g.geom.is_none() && g.shape.is_none() && matches!(g.gradient.kind, GradientKind::Linear | GradientKind::Radial) =>
            {
                (String::new(), self.unplaced_instance(&g.gradient, g.angle, g.swatch.as_deref(), false)?)
            }
            (Paint::Pattern { pattern, xf }, PaintOn::Any) => (self.pattern_line(pattern, *xf, false).ok()?, String::new()),
            (Paint::Gradient(_) | Paint::Pattern { .. } | Paint::None, _) => return None,
        };
        basic(s, "Fill Style Filter", false, visible);
        let even_odd = u8::from(matches!(on, PaintOn::Object(Some((_, FillRule::EvenOdd)))));
        let _ = write!(
            s,
            "/Dictionary : /NotRecorded ,\n{even_odd} /Bool (UseEvenOdd) ,\n/FillStyle : 0 O\n{color}0 1 0 0 0 Xy\n{NO_LINE}0 XR\n0 1 Xd\n{gradient}"
        );
        s.push_str("/Def ; \n (FillStyle) ,\n");
        s.push_str(END_BASIC);
        Some(())
    }

    /// A stroke's basic filter: a color or a pattern, its line style, whether its dashes are aligned to
    /// corners and path ends (`BSDashAdj`), and its width profile as the arrays
    /// `BSVariableWidthTValuesArray`, `BSLeftWidthsArray` and `BSRightWidthsArray`. A stroke
    /// inside or outside its path gets a Stroke Offset filter ([`stroke_start`]) only without a brush.
    /// A brushed stroke gets its brush's filter ([`Self::brush_filter`]). A gradient within the stroke is an
    /// instance on the stroke (`1 Bb`), placed on its outline or written at the style's angle.
    /// A graphic style's pattern keeps the transform stored in the style.
    /// `None` for other paint, a shifted profile that cannot be expressed in path
    /// coordinates, a profile or aligned dashes in version 14 data, or a gradient in version 14 or 15
    /// data, which are older than them.
    fn stroke_filter(&mut self, s: &mut String, st: &StrokeLayer, visible: bool, on: PaintOn<'_>, closed: Option<bool>) -> Option<()> {
        if st.brush.is_some() {
            return self.brush_filter(s, st, visible, closed);
        }
        let graded = matches!(st.paint, Paint::Gradient(_)) && st.path_gradient().is_none();
        let aligned = st.dash.as_ref().is_some_and(|d| d.align_corners && d.is_dashed());
        if st.overprint
            || st.dash.as_ref().is_some_and(|d| d.is_dashed() && ai_ops::written_dashes(d).is_none())
            || (graded && !self.version.holds(16))
            || ((st.profile.is_some() || aligned) && !self.version.holds(15))
        {
            return None;
        }
        let rotated = match &st.profile {
            None => None,
            Some(p) => Some(path_profile(st, p, closed)?),
        };
        // A color or a pattern comes before the paint state, a gradient's instance after it.
        let (ops, gradient) = match (&st.paint, on) {
            (Paint::Solid { .. }, _) | (Paint::Pattern { .. }, PaintOn::Object(Some(_))) => (self.color_ops(&st.paint, true), String::new()),
            (Paint::Gradient(_), PaintOn::Object(Some((path, _)))) if graded => {
                let Paint::Gradient(placed) = self.placed(&st.paint, st.paint_bounds(path.bounding_box())) else { return None };
                (String::new(), format!("1 Bb\n{}0 BB\n", self.gradient_bg(&placed, path)?))
            }
            (Paint::Gradient(g), PaintOn::Any)
                if graded && g.geom.is_none() && g.shape.is_none() && matches!(g.gradient.kind, GradientKind::Linear | GradientKind::Radial) =>
            {
                (String::new(), self.unplaced_instance(&g.gradient, g.angle, g.swatch.as_deref(), true)?)
            }
            (Paint::Pattern { pattern, xf }, PaintOn::Any) => (self.pattern_line(pattern, *xf, true).ok()?, String::new()),
            _ => return None,
        };
        s.push_str(&stroke_start(st.align, visible)?);
        s.push_str("2 /FillOrStroke ,\n/Dictionary : /NotRecorded ,\n");
        if aligned {
            s.push_str("/Dictionary : /NotRecorded ,\n1 /Bool (BSDashAdj) ,\n; (kAIBeautifulStrokesParamsDictKey) ,\n");
        }
        s.push_str("/StrokeStyle : 0 R\n");
        s.push_str(&ops);
        s.push_str("0 1 0 0 0 Xy\n");
        ai_ops::line_style(s, st);
        s.push_str("0 XR\n1 0 Xd\n");
        s.push_str(&gradient);
        s.push_str("/Def ; \n (StrokeStyle) ,\n");
        s.push_str(stroke_side(st.align));
        if let Some(p) = &rotated {
            real_array(s, "BSVariableWidthTValuesArray", p.points.iter().map(|q| q.0));
            real_array(s, "BSLeftWidthsArray", p.points.iter().map(|q| q.1));
            real_array(s, "BSRightWidthsArray", p.points.iter().map(|q| q.2));
        }
        s.push_str(END_BASIC);
        Some(())
    }

    /// A gradient instance's focal point (`Bh`, radial gradients only) and its `flag (name) x y
    /// angle length a b c d tx ty 1 Bg` line for placed gradient `g` on `path`, as a fill's or a
    /// stroke's style holds them ([`Self::instance_head`]).
    fn gradient_bg(&mut self, g: &vectorcraft_color::GradientPaint, path: &BezPath) -> Option<String> {
        let saved = std::mem::take(&mut self.body);
        self.instance_head(g, false, path);
        let line = std::mem::replace(&mut self.body, saved);
        (!line.is_empty()).then_some(line)
    }

    /// An appearance item's filter: its basic filter, or a chain of it, its effects and its
    /// transparency. A stroke inside or outside its path is always in a chain, as files have it.
    /// `closed`: the closure of the outline `on` holds ([`bezpath_closure`]), for a stroke whose width
    /// profile starts along it.
    fn item_filter(&mut self, s: &mut String, item: &AppearanceItem, on: PaintOn<'_>, closed: Option<bool>) -> Option<()> {
        let offset = matches!(item, AppearanceItem::Stroke(st) if st.align != StrokeAlign::Center);
        let plain = !offset && item.opacity() >= 1.0 && item.blend() == BlendMode::Normal && item.effects().is_empty();
        let mut basic_text = String::new();
        // In a chain, the chain holds the item's visibility.
        let visible = item.visible() || !plain;
        match item {
            AppearanceItem::Fill(f) => self.fill_filter(&mut basic_text, f, visible, on)?,
            AppearanceItem::Stroke(st) => self.stroke_filter(&mut basic_text, st, visible, on, closed)?,
        }
        if plain {
            s.push_str(&basic_text);
            return Some(());
        }
        let _ = write!(s, "/CompoundFilter :\n(Chain Style Filter) 0 0 /Filter ,\n{} /Visible ,\n", u8::from(item.visible()));
        s.push_str(&basic_text);
        for e in item.effects() {
            s.push_str(&self.effect_filter(e)?);
        }
        blend_filter(s, Xy::of_item(item).object());
        s.push_str(";\n /Part ,\n");
        Some(())
    }

    /// The text of a style of appearance `ap` and transparency `xy` (after its name): the chain
    /// of its stack (the fills and strokes that paint, the top one first, the contents among them
    /// where the appearance puts them), its effects ([`chain_order`]) and its blend filter. Its fills and
    /// strokes paint on `on` ([`Self::fill_filter`], [`Self::stroke_filter`]). `None` when a fill, stroke
    /// or effect isn't one written here, or the effects have no order in the file.
    pub(super) fn style_text(&mut self, ap: &Appearance, xy: Xy, on: PaintOn<'_>) -> Option<String> {
        let mut s = String::from("/ActiveStyle :\n/CompoundFilter :\n(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n");
        let (before, after) = chain_order(&ap.effects)?;
        let painting: Vec<(usize, &AppearanceItem)> = ap.items.iter().enumerate().filter(|(_, i)| !i.paint().is_none()).collect();
        // Crop after the stack would drop the group's own paint in the file.
        if !painting.is_empty() && after.iter().any(|e| e.visible && e.id == "pathfinder.crop" && vectorcraft_effects::applies_after_paint(e)) {
            return None;
        }
        for e in before {
            s.push_str(&self.effect_filter(e)?);
        }
        s.push_str("/CompoundFilter :\n(Stack Style Filter) 0 0 /Filter ,\n1 /Visible ,\n");
        let ci = ap.contents_index.unwrap_or(0).min(ap.items.len());
        let below = painting.iter().filter(|(at, _)| *at < ci).count();
        // Found once for the stack, and only for a stroke that needs it: it reads the whole outline.
        let slid = painting.iter().any(|(_, i)| matches!(i, AppearanceItem::Stroke(st) if st.profile.is_some() && st.profile_start_norm() != 0.0));
        let closed = match on {
            PaintOn::Object(Some((bp, _))) if slid => bezpath_closure(bp),
            _ => None,
        };
        // Listed top first: the contents go above the `below` fills and strokes under them.
        for (written, (_, item)) in painting.iter().rev().enumerate() {
            if painting.len() - written == below {
                s.push_str(CONDUIT);
            }
            self.item_filter(&mut s, item, on, closed)?;
        }
        if below == 0 {
            s.push_str(CONDUIT);
        }
        s.push_str(";\n /Part ,\n");
        for e in after {
            s.push_str(&self.effect_filter(e)?);
        }
        blend_filter(&mut s, xy);
        s.push_str(";\n\n/Execution ;\n /Def ;\n");
        Some(s)
    }

    /// A live effect's basic filter, with the settings the reader reads
    /// ([`crate::import`]'s `.ai` reader, `style.rs`), in the units it reads them in. `None` for an
    /// effect, or a setting, that isn't written here.
    fn effect_filter(&mut self, e: &Effect) -> Option<String> {
        let p = vectorcraft_effects::merged_params(&e.id, &e.params);
        let mut d = Entries::default();
        let id = e.id.as_str();
        let name = if id.starts_with("stylize.") {
            self.stylize_entries(id, &p, &mut d)?
        } else if id == "blur.gaussian" {
            d.real_places("blur", blur_deviation(num(&p, "radius")?, self.styles.parsed.ppi), BLUR_PLACES);
            "Adobe PSL Gaussian Blur" // brand-ok: the filter's name in the files
        } else if id.starts_with("warp.") || id.starts_with("distort.") {
            Self::distort_entries(id, &p, &mut d)?
        } else {
            Self::path_entries(id, &p, &mut d)?
        };
        let mut s = plugin_filter(name, e.visible)?;
        s.push_str("/Dictionary : /NotRecorded ,\n");
        s.push_str(&d.0);
        s.push_str(END_BASIC);
        Some(s)
    }

    /// A Stylize effect's entries ([`Self::effect_filter`]) and its filter's name.
    fn stylize_entries(&mut self, id: &str, p: &Value, d: &mut Entries) -> Option<&'static str> {
        Some(match id {
            "stylize.dropShadow" => {
                d.int("blnd", i64::from(mode_code(p.get("mode")?.as_str()?)?));
                d.real("opac", num(p, "opacity")? / 100.0);
                let darkness = word(p, "shade").as_deref() == Some("darkness");
                // Written for a shadow in a color too, whose `csrc` says it isn't used.
                let dark = num(p, "darkness");
                d.real("dark", if darkness { dark? } else { dark.unwrap_or(100.0).clamp(0.0, 100.0) });
                d.real("vert", num(p, "y")?);
                d.real("horz", num(p, "x")?);
                d.real("blur", num(p, "blur")? / 2.0);
                let color = vectorcraft_effects::color_param(p, vectorcraft_color::Color::BLACK);
                self.fill_style(&mut d.0, color, "sclr");
                d.int("csrc", i64::from(darkness));
                "Adobe Drop Shadow" // brand-ok: the filter's name in the files
            }
            "stylize.innerGlow" => {
                d.int("blnd", i64::from(mode_code(p.get("mode")?.as_str()?)?));
                d.real("opac", num(p, "opacity")? / 100.0);
                d.real("blur", num(p, "blur")?);
                let color = vectorcraft_effects::color_param(p, vectorcraft_color::Color::WHITE);
                self.fill_style(&mut d.0, color, "gclr");
                d.int("gtyp", i64::from(word(p, "source").as_deref() == Some("edge")));
                "Adobe Inner Glow" // brand-ok: the filter's name in the files
            }
            "stylize.outerGlow" => {
                d.int("blnd", i64::from(mode_code(p.get("mode")?.as_str()?)?));
                d.real("opac", num(p, "opacity")? / 100.0);
                d.real("blur", num(p, "blur")? / 2.0);
                let color = vectorcraft_effects::color_param(p, vectorcraft_color::Color::BLACK);
                self.fill_style(&mut d.0, color, "sclr");
                "Adobe Outer Glow" // brand-ok: the filter's name in the files
            }
            "stylize.feather" => {
                d.real("Radius", num(p, "radius")?);
                "Adobe Fuzzy Mask" // brand-ok: the filter's name in the files
            }
            "stylize.roundCorners" => {
                d.real("radius", num(p, "radius")?);
                "Adobe Round Corners" // brand-ok: the filter's name in the files
            }
            "stylize.scribble" => {
                d.real("Angle", num(p, "angle")?);
                d.real("EdgeOverlap", num(p, "overlap")?);
                d.real("EdgeOverlapVariation", num(p, "overlapVariation")?);
                d.real("StrokeWidth", num(p, "strokeWidth")?);
                d.real("Scribbliness", num(p, "curviness")? / 100.0);
                d.real("ScribbleVariation", num(p, "curvinessVariation")? / 100.0);
                d.real("Spacing", num(p, "spacing")?);
                d.real("SpacingVariation", num(p, "spacingVariation")?);
                self.scribbles = true;
                "Adobe Scribble Fill" // brand-ok: the filter's name in the files
            }
            _ => return None,
        })
    }

    /// Convert to Shape's, a Path effect's or a Pathfinder effect's entries ([`Self::effect_filter`])
    /// and its filter's name. A Pathfinder effect is written with its `Command` number, its Pathfinder
    /// Options and Soft Mix's Mixing Rate as `Mix`. `ExtractUnpainted` is on for the operations that
    /// don't use it.
    fn path_entries(id: &str, p: &Value, d: &mut Entries) -> Option<&'static str> {
        Some(match id {
            "convertToShape.rectangle" | "convertToShape.roundedRectangle" | "convertToShape.ellipse" => {
                let shape = match id {
                    "convertToShape.rectangle" => 0,
                    "convertToShape.roundedRectangle" => 1,
                    _ => 2,
                };
                let relative = flag(p, "relative")?;
                d.int("Shape", shape);
                d.real("Absolute", if relative { 0.0 } else { 1.0 });
                d.real("AbsWidth", num(p, "width")?);
                d.real("AbsHeight", num(p, "height")?);
                d.real("RelWidth", num(p, "extraW")? / 2.0);
                d.real("RelHeight", num(p, "extraH")? / 2.0);
                if shape == 1 {
                    d.real("CornerRadius", num(p, "radius")?);
                }
                "Adobe Shape Effects" // brand-ok: the filter's name in the files
            }
            "path.offsetPath" => {
                d.real("ofst", num(p, "offset")?);
                let joins = match word(p, "joins")?.as_str() {
                    "round" => 0,
                    "bevel" => 1,
                    "miter" => 2,
                    _ => return None,
                };
                d.int("jntp", joins);
                d.real("mlim", num(p, "miterLimit")?);
                "Adobe Offset Path" // brand-ok: the filter's name in the files
            }
            "path.outlineObject" => "Adobe Outline Type",   // brand-ok: the filter's name in the files
            "path.outlineStroke" => "Adobe Outline Stroke", // brand-ok: the filter's name in the files
            id if vectorcraft_effects::takes_pathfinder_options(id) => {
                let options = vectorcraft_effects::PathfinderEffectOptions::from_params(p);
                d.int("Command", crate::import::pathfinder_command(id)?);
                d.bool("ConvertCustom", true);
                // The reader takes one after the stack without this text for one that an earlier version
                // wrote there, which applies to the members.
                if random_transform::flag(p, vectorcraft_effects::PATHFINDER_AFTER_PAINT, false) && vectorcraft_effects::after_paint_matters(id) {
                    let (_, label, _) = vectorcraft_effects::PATHFINDER_EFFECTS.iter().find(|(listed, ..)| *listed == id)?;
                    d.text("DisplayString", label);
                }
                d.bool("ExtractUnpainted", options.remove_unpainted || !crate::import::pathfinder_removes_unpainted(id));
                d.real("Mix", if id == "pathfinder.softMix" { num(p, "mixingRate")? / 100.0 } else { 0.5 });
                d.real("Precision", crate::import::pathfinder_precision(options.precision));
                d.bool("RemovePoints", options.remove_redundant_points);
                d.real("TrapAspect", 1.0);
                d.bool("TrapConvertCustom", false);
                d.real("TrapMaxTint", 1.0);
                d.bool("TrapReverse", false);
                d.real("TrapThickness", 0.25);
                d.real("TrapTint", 0.4);
                d.real("TrapTintTolerance", 0.05);
                "Adobe Pathfinder" // brand-ok: the filter's name in the files
            }
            _ => return None,
        })
    }

    /// A Warp or Distort & Transform effect's entries ([`Self::effect_filter`]) and its filter's
    /// name.
    fn distort_entries(id: &str, p: &Value, d: &mut Entries) -> Option<&'static str> {
        Some(match id {
            id if id.starts_with("warp.") => {
                let style = crate::import::warp_number(id.strip_prefix("warp.")?)?;
                d.int("DeformStyle", style);
                d.real("DeformValue", num(p, "bend")? / 100.0);
                d.real("DeformHoriz", num(p, "horizontal")? / 100.0);
                d.real("DeformVert", num(p, "vertical")? / 100.0);
                d.bool("Rotate", word(p, "orientation").as_deref() == Some("vertical"));
                "Adobe Deform" // brand-ok: the filter's name in the files
            }
            "distort.transform" => {
                // The scales and the angle are written twice, as the dialog shows them and as they are used.
                let (h, v, rotate) = (num(p, "scaleH")?, num(p, "scaleV")?, num(p, "rotate")?);
                d.real("scaleH_Percent", h);
                d.real("scaleV_Percent", v);
                d.real("scaleH_Factor", h / 100.0);
                d.real("scaleV_Factor", v / 100.0);
                d.real("moveH_Pts", num(p, "moveH")?);
                // Art space has y up.
                d.real("moveV_Pts", 0.0 - num(p, "moveV")?);
                d.real("rotate_Degrees", rotate);
                d.real("rotate_Radians", rotate.to_radians());
                d.int("numCopies", num(p, "copies")? as i64);
                d.int("pinPoint", num(p, "reference")? as i64);
                d.bool("reflectX", flag(p, "reflectX")?);
                d.bool("reflectY", flag(p, "reflectY")?);
                d.bool("transformObjects", flag(p, "objects")?);
                d.bool("scaleLines", flag(p, "strokes")?);
                d.bool("transformPatterns", flag(p, "patterns")?);
                d.bool("randomize", false);
                "Adobe Transform" // brand-ok: the filter's name in the files
            }
            "distort.freeDistort" => {
                let corners = p.get("corners")?.as_array()?;
                let corner = |i: usize| -> Option<(f64, f64)> {
                    let c = corners.get(i)?.as_array()?;
                    Some((c.first()?.as_f64()?, c.get(1)?.as_f64()?))
                };
                // The source frame is the unit square (y up); destination corners 0, 1, 3, 2 are
                // the catalog's top left, top right, bottom right, bottom left (y down).
                for (i, (h, v)) in [(0.0, 1.0), (1.0, 1.0), (0.0, 0.0), (1.0, 0.0)].into_iter().enumerate() {
                    d.real(&format!("src{i}h"), h);
                    d.real(&format!("src{i}v"), v);
                }
                for (i, from) in [0, 1, 3, 2].into_iter().enumerate() {
                    let (x, y) = corner(from)?;
                    d.real(&format!("dst{i}h"), x);
                    d.real(&format!("dst{i}v"), 1.0 - y);
                }
                "Adobe Free Distort" // brand-ok: the filter's name in the files
            }
            "distort.puckerBloat" => {
                d.real("d_factor", num(p, "amount")?);
                "Adobe Punk and Bloat" // brand-ok: the filter's name in the files
            }
            "distort.twist" => {
                d.real("angle", num(p, "angle")?);
                "Adobe Twirl" // brand-ok: the filter's name in the files
            }
            "distort.zigZag" => {
                let relative = flag(p, "relative")?;
                d.real("absoluteness", if relative { 0.0 } else { 1.0 });
                d.real(if relative { "relAmount" } else { "amount" }, num(p, "size")?);
                d.real("ridges", num(p, "ridges")?);
                d.real("roundness", if word(p, "points").as_deref() == Some("smooth") { 1.0 } else { 0.0 });
                "Adobe Zigzag" // brand-ok: the filter's name in the files
            }
            _ => return None,
        })
    }

    /// The Graphic Styles panel's styles that the reader reads as they are: each checked, and
    /// the others left out with a warning. Their names are taken before the art's styles are. `own`:
    /// the document's styles are not a new document's. Those
    /// with pattern fills wait for [`Self::patterned_panel_styles`], apart from those of the names in
    /// `refused`, which are left out. The list holds the first [`crate::import::MAX_LISTED`] styles in
    /// the panel's order that can be written: where those that wait decide whether it has a place for
    /// another style, that one waits too, unless an object is linked to it and may be written with it;
    /// one of a name in `past` waits also then.
    pub(in crate::ai_editing) fn panel_styles(
        &mut self,
        own: bool,
        refused: &HashSet<String>,
        past: &HashSet<String>,
        pattern_links: Option<&HashSet<u32>>,
    ) {
        if let Some(ids) = pattern_links {
            self.styles.pattern_links.clone_from(ids);
        }
        let doc = self.doc;
        // A new document's styles are what the reader gives a file without a style list; they are
        // still written when an object is linked to one of them, so that it keeps its link.
        let definitions = self.symbol_styled.values().chain(self.pattern_styled.values()).flat_map(HashMap::values);
        let mut linked: HashSet<u32> = self.styled.values().chain(definitions).filter_map(|n| n.extras().graphic_style).collect();
        // Type in envelopes' contents is only among the styled objects while these are written.
        let mut seen = HashSet::new();
        doc.layers.iter().chain(doc.symbols.iter().map(|s| &s.art)).for_each(|n| links_in_envelopes(n, &mut seen, &mut linked));
        if linked.is_empty() && !own {
            return;
        }
        for g in doc.graphic_styles.iter() {
            self.styles.names.insert(g.name.clone());
        }
        let mut waiting: Vec<usize> = vec![];
        let mut held: HashSet<&str> = HashSet::new();
        for (place, g) in doc.graphic_styles.iter().enumerate() {
            // The list is full.
            if self.styles.listed.len() >= crate::import::MAX_LISTED {
                self.warn(PANEL_STYLES);
                break;
            }
            let patterned = g.appearance.items.iter().any(|i| matches!(i.paint(), Paint::Pattern { .. }));
            let waits = if patterned {
                !refused.contains(&g.name) && self.patterned_style_fits(g)
            } else {
                self.styles.listed.len() + waiting.len() >= crate::import::MAX_LISTED
                    && (past.contains(&g.name) || !(linked.contains(&g.id) && objects_name(g)))
                    && self.name_free(&g.name)
                    && self.panel_style_fits(g)
            };
            // The first style of a name that can be written is: those after a style that waits wait
            // with it.
            if held.contains(g.name.as_str()) || waits {
                held.insert(&g.name);
                waiting.push(place);
                if objects_name(g) {
                    self.styles.held.insert(g.id, g.name.clone());
                }
            } else if patterned {
                self.warn(PANEL_STYLES);
            } else {
                self.panel_style(place, g);
            }
        }
        self.styles.waiting = Some(waiting);
    }

    /// The panel's styles that wait ([`Self::panel_styles`]), once the art and the palette are written:
    /// the tiles of their patterns then name the styles written before, and take the room the art and
    /// the pattern swatches leave. The first names returned are those of the styles written here that
    /// an object is linked to and was written without: the styles with pattern fills before them could
    /// not be written, and with those refused in [`Self::panel_styles`] the objects keep their links.
    /// The second are those of the styles objects may be written with that the list has no place for.
    pub(in crate::ai_editing) fn patterned_panel_styles(&mut self) -> (HashSet<String>, HashSet<String>) {
        let doc = self.doc;
        // None: the panel isn't written.
        let Some(waiting) = self.styles.waiting.take() else { return Default::default() };
        let early = self.styles.listed.len();
        for (place, g) in waiting.into_iter().filter_map(|place| Some((place, doc.graphic_styles.get(place)?))) {
            // The styles written that come before it in the panel: those written with the art, and
            // those written here.
            let listed = &self.styles.listed;
            let before = listed.get(..early).map_or(0, |l| l.partition_point(|(p, _)| *p < place)) + listed.len().saturating_sub(early);
            if before < crate::import::MAX_LISTED {
                self.panel_style(place, g);
            } else {
                self.warn(PANEL_STYLES);
            }
        }
        self.styles.listed.sort_by_key(|(place, _)| *place);
        // Only styles objects are linked to were written without knowing that the list has a place
        // for them.
        let kept = self.styles.listed.len().min(crate::import::MAX_LISTED);
        let past: HashSet<String> = self.styles.listed.drain(kept..).map(|(_, name)| name).collect();
        if !past.is_empty() {
            self.warn(PANEL_STYLES);
            self.warn(STYLE_LINKS);
        }
        // The reader gives a file without a style list a new document's styles.
        if self.styles.listed.is_empty() {
            self.warn(PANEL_EMPTY);
        }
        let Styles { panel, held, wanted, .. } = &self.styles;
        (wanted.iter().filter(|id| panel.contains_key(*id)).filter_map(|id| held.get(id).cloned()).collect(), past)
    }

    /// Try named pattern links only for styles the ordinary pass successfully listed.
    pub(in crate::ai_editing) fn plan_pattern_links(&self) -> Option<(HashSet<u32>, Vec<usize>)> {
        if self.styles.pattern_wanted.is_empty() {
            return None;
        }
        let listed_names: HashSet<&str> = self.styles.listed.iter().map(|(_, name)| name.as_str()).collect();
        let ids: HashSet<u32> = self
            .styles
            .pattern_wanted
            .iter()
            .copied()
            .filter(|id| {
                self.styles.panel.get(id).and_then(|i| self.styles.known.get(*i)).is_some_and(|(name, _)| listed_names.contains(name.as_str()))
            })
            .collect();
        (!ids.is_empty()).then(|| (ids, self.styles.listed.iter().map(|(index, _)| *index).collect()))
    }

    /// The retry may not change the set or order of listed styles or name a style that lost its slot.
    pub(in crate::ai_editing) fn keeps_pattern_links(&self, listed: &[usize]) -> bool {
        self.styles.pending_pattern_links.is_empty() && self.styles.listed.iter().map(|(index, _)| *index).eq(listed.iter().copied())
    }

    /// Does the reader read `name` in the style list, and has no style written it?
    fn name_free(&self, name: &str) -> bool {
        !self.styles.listed_names.contains(name) && name_listed(name)
    }

    /// Write graphic style `g`, at `place` in the panel, or leave it out with a warning. One whose Free
    /// Distort would draw another outline once reopened ([`distorts_apart`]) is written with a warning.
    fn panel_style(&mut self, place: usize, g: &GraphicStyle) {
        if !self.name_free(&g.name) {
            return self.warn(PANEL_STYLES);
        }
        let Some(text) = self.panel_text(g) else { return self.warn(PANEL_STYLES) };
        if self.styles.pending_pattern_links.contains(&g.id) {
            let same = self.styles.panel.get(&g.id).and_then(|i| self.styles.known.get(*i)).is_some_and(|(_, early)| early == &text);
            if !same {
                return self.warn(PANEL_STYLES);
            }
            self.styles.pending_pattern_links.remove(&g.id);
        } else {
            if objects_name(g) {
                self.styles.panel.insert(g.id, self.styles.known.len());
            }
            self.styles.known.push((g.name.clone(), text));
        }
        if distorts_apart(&g.appearance) {
            self.warn(PANEL_DISTORTS);
        }
        self.styles.listed_names.insert(g.name.clone());
        self.styles.listed.push((place, g.name.clone()));
    }

    /// The style text of graphic style `g`, `None` when the reader wouldn't read it as it is. The
    /// definitions only the panel's styles use are written with those only the palette uses. A style
    /// that isn't written leaves no definition behind, no objects counted for one and no warning but
    /// those of the limits art was left out for ([`Self::panel_definitions_rollback`]).
    fn panel_text(&mut self, g: &GraphicStyle) -> Option<String> {
        let mark = self.definitions_mark();
        let was = std::mem::replace(&mut self.in_palette, true);
        let xy = Xy { blend: g.blend, opacity: g.opacity.clamp(0.0, 1.0), isolate: g.isolate, knockout: g.knockout, shape: false };
        let text = self.style_text(&g.appearance, xy, PaintOn::Any).filter(|t| self.panel_reads(g, t));
        self.in_palette = was;
        if text.is_none() {
            self.panel_definitions_rollback(mark);
        }
        text
    }

    /// Can graphic style `g`, which has pattern fills, be written when there is room for its patterns:
    /// each can be defined and placed, no visible Scribble draws over them (the reader leaves such a
    /// style out), and the style is read with a color in their place? Defines nothing.
    fn patterned_style_fits(&mut self, g: &GraphicStyle) -> bool {
        let effects = g.appearance.effects.iter().chain(g.appearance.items.iter().filter(|i| !i.paint().is_none()).flat_map(AppearanceItem::effects));
        if effects.into_iter().any(|e| e.visible && e.id == "stylize.scribble") {
            return false;
        }
        let mut plain = g.clone();
        for item in &mut plain.appearance.items {
            if let Paint::Pattern { pattern, xf } = item.paint() {
                if !self.pattern_writable(pattern) || self.pattern_matrix(pattern, *xf).is_none() {
                    return false;
                }
                *item.paint_mut() = Paint::solid(Color::BLACK);
            }
        }
        self.panel_style_fits(&plain)
    }

    /// Does the reader read graphic style `g` as it is written now ([`Self::panel_text`])? Defines
    /// nothing.
    fn panel_style_fits(&mut self, g: &GraphicStyle) -> bool {
        let mark = self.definitions_mark();
        let fits = self.panel_text(g).is_some();
        self.panel_definitions_rollback(mark);
        fits
    }

    /// Does the reader read graphic style `g` from style text `text` as it is, a gradient as
    /// its definition holds it, without its link to a swatch, and a pattern under the name its
    /// definition is written under? It leaves out a graphic style with a brush on a stroke that
    /// paints. A style isn't read as it is either when a midpoint of its gradient would be moved
    /// ([`midpoints_read`]) or drawn Smooth in place of Straight, or its pattern's definition lacks a
    /// symbol's art.
    fn panel_reads(&mut self, g: &GraphicStyle, text: &str) -> bool {
        if g.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some() && !s.paint.is_none())) {
            return false;
        }
        let mut expected = in_document_colors(self.doc, &g.appearance).into_owned();
        let mut tiles: HashMap<String, Rect> = HashMap::new();
        for item in &mut expected.items {
            *item.paint_mut() = match item.paint() {
                Paint::Gradient(p) => {
                    // A stop's process inks beside its spot ink have no place in a definition, whose
                    // stops on a curve don't hold them.
                    if p.gradient.stops.iter().any(|s| s.plates.is_some()) {
                        return false;
                    }
                    let Some(mut gradient) = unplaced_gradient(&p.gradient, self.doc).filter(midpoints_read) else { return false };
                    // The reader draws midpoints Smooth where one is off center, and says nothing of
                    // them where none is.
                    gradient.midpoints = gradient.painted_midpoints();
                    Paint::Gradient(Box::new(GradientPaint { geom: p.geom, angle: p.angle, ..GradientPaint::new(gradient) }))
                }
                Paint::Pattern { pattern, xf } => {
                    let (Some(tile), Some(written)) = (self.patterns.tile(pattern), self.patterns.written_name(pattern)) else { return false };
                    if !self.patterns.is_read(pattern, self.design_definitions.len()) || !self.patterns.is_whole(pattern) {
                        return false;
                    }
                    tiles.insert(written.to_owned(), tile);
                    Paint::Pattern { pattern: written.to_owned(), xf: *xf }
                }
                Paint::Solid { .. } | Paint::None => continue,
            };
        }
        let (gradients, space) = (&self.gradients, self.to_art.inverse());
        // As the reader has a definition's gradient ([`Gradient::moves_midpoints`]).
        let named = |name: &str| {
            let mut gradient = gradients.named(name)?.clone();
            gradient.midpoints = if gradient.moves_midpoints() { MidpointCurve::Smooth } else { MidpointCurve::default() };
            gradient.midpoints = gradient.painted_midpoints();
            Some(gradient)
        };
        let read = |st| crate::import::read_panel_style(st, named, &tiles, space);
        let Some((appearance, transparency)) = self.styles.parsed.get(text).and_then(read) else { return false };
        // The opacity within the written number's precision.
        transparency.is_some_and(|t| (t.0 - g.opacity).abs() <= 1e-4 && (t.1, t.2, t.3) == (g.blend, g.isolate, g.knockout))
            && same_appearance(&appearance, &expected)
    }

    /// Warn when fewer objects were written with their graphic style than `links` are linked to one.
    pub(in crate::ai_editing) fn lost_links(&mut self, links: usize) {
        if self.styles.links_written < links {
            self.warn(STYLE_LINKS);
        }
    }

    /// The name of the style object `orig` (`n` before baking) is written with
    /// ([`Self::found_style`]), among the styles written from here on.
    pub(in crate::ai_editing) fn object_style(&mut self, n: &Node, orig: &Node) -> Option<String> {
        let style = self.found_style(n, orig)?;
        Some(self.styles.named(style))
    }

    /// The style object `orig` (`n` before baking) is written with: the graphic style it is linked
    /// to when it has that style's appearance and transparency, the panel's style is written and
    /// the object isn't filled by the even-odd rule (a panel's style fills by the non-zero rule),
    /// else a style of its own; `None` when the reader wouldn't read the object as it is with
    /// either, or has no place for one of its gradients or patterns ([`placed_appearance`]), and for an
    /// object with a brush on its stroke in a symbol's or a pattern's definition. A style of
    /// its own that isn't written leaves no gradient or pattern definition, no objects counted for one
    /// and no warning behind ([`Self::definitions_rollback`]).
    /// An image with Transforms, or with a Warp and other effects or an opacity mask, has one only where
    /// it draws as its drawn look `n` ([`draws_as_look`]); a comparison that finds it doesn't takes its
    /// checks from those left, so a save makes no more of them than the reader. On a large canvas,
    /// [`drawn_on_large_canvas`] tells which objects have none. `None` too, with a warning, for an object
    /// whose geometry effects need more than is left for the comparisons ([`Self::outline_fits`],
    /// [`ImageLook::NoWork`]), and for a drawn path whose outline exceeds the reader's line or
    /// distance limit ([`Self::outline_style_fits`]).
    fn found_style(&mut self, n: &Node, orig: &Node) -> Option<FoundStyle> {
        let warped = warped_image(orig);
        if !warped && !outline_compared(orig) {
            return self.style_read(n, orig);
        }
        // The pieces of an image's drawn look have its id: no style is looked for on them once it is refused.
        if !self.outlines_fit.get(&orig.id).is_some_and(Option::is_none) {
            let mark = self.definitions_mark();
            let style = self.style_read(n, orig)?;
            if self.outline_style_fits(n, orig, warped) {
                return Some(style);
            }
            self.definitions_rollback(mark);
        }
        self.drawn_warps += usize::from(warped);
        self.warn(if warped { WARPED_IMAGES } else { OUTLINE_WORK });
        None
    }

    /// Do the geometry effects of `orig`, drawn as `look`, fit in what is left for the file's outline
    /// comparisons and in [`Self::outline_fits`]? The comparison's work is taken once for each object.
    /// Effects that make more segments on the way than the reader takes for one object
    /// ([`crate::import::effects_countable`]) don't fit, however few the drawn look has.
    fn outline_style_fits(&mut self, look: &Node, orig: &Node, warped: bool) -> bool {
        if warped || brushed(orig) {
            return self.outline_fits(orig);
        }
        if !crate::import::effects_countable(orig) {
            self.outlines_fit.insert(orig.id, None);
            return false;
        }
        // The wrap preflight supplies the original object in place of its drawn look.
        let charge = !std::ptr::eq(look, orig) && self.outlines_fit.get(&orig.id).and_then(|fit| (*fit)?.comparison).is_none();
        let left = if charge { self.outline_work_left } else { OutlineWork::FILE };
        let Some(work) = outline_comparable(look, orig, left, self.canvas_scale) else {
            self.outlines_fit.insert(orig.id, None);
            return false;
        };
        if !self.outline_fits(orig) {
            return false;
        }
        if charge && let Some(Some(fit)) = self.outlines_fit.get_mut(&orig.id) {
            self.outline_work_left.lines -= work.lines;
            self.outline_work_left.pairs -= work.pairs;
            fit.comparison = Some(work);
        }
        true
    }

    /// Do the geometry effects of `orig` fit in what is left for this file's comparisons with drawn
    /// looks ([`crate::import::save_work`])? What they make is taken from it, once for each object, and
    /// for each four more drawings that the reader makes of it ([`Self::more_drawings`]). One too large for
    /// the reader to compare ([`crate::import::outlines_countable`]) doesn't fit, and takes nothing.
    fn outline_fits(&mut self, orig: &Node) -> bool {
        if !self.outlines_fit.contains_key(&orig.id) && !warped_image(orig) && !crate::import::outlines_countable(orig) {
            self.outlines_fit.insert(orig.id, None);
            return false;
        }
        self.drawings_fit(orig)
    }

    /// Do the drawings that the reader makes of `orig` fit in what is left for the effects
    /// ([`Self::work_left`])? The first takes what the effects make, and each four after it
    /// ([`Self::more_drawings`]) take as much again: the reader has four times what a save has, as
    /// [`crate::import::image_draws_as`] has it. They are taken once for each object. An image is on no
    /// page in a group being written with an art style. When that group is written again without its
    /// style, the image takes what its pages add. An object that didn't fit once doesn't fit later, and
    /// gives back what this took ([`give_back_work`]).
    fn drawings_fit(&mut self, orig: &Node) -> bool {
        let start = *self.work_left();
        let taken = match self.outlines_fit.get(&orig.id) {
            Some(None) => return false,
            Some(taken) => *taken,
            None => self.work_left().work_out(orig).map(|cost| FittedDrawing { cost, extra: 0, comparison: None }),
        };
        let extra = self.more_drawings(orig) / 4;
        let taken = taken.and_then(|fit| {
            let more = extra.saturating_sub(fit.extra);
            let work = vectorcraft_effects::EffectWork::new(fit.cost.anchors().saturating_mul(more), fit.cost.lines().saturating_mul(more));
            self.work_left().take(work).then_some(FittedDrawing { extra: fit.extra.max(extra), ..fit })
        });
        if taken.is_none() {
            give_back_work(work_in(&mut self.warped_type, &mut self.effect_work), start, &mut self.work_refunds);
        }
        self.outlines_fit.insert(orig.id, taken);
        taken.is_some()
    }

    /// How many drawings of `orig` the reader makes after the first one that a save counts: one for each
    /// page an image on the layers is on ([`Self::image_pages`]). For an object in an opacity mask, one for
    /// each page too, and those the save didn't count before: one for an image, or an object whose outline
    /// is compared, which the reader draws again once the layers are read, one for an object with a
    /// Transform's copies, whose comparisons take most of what [`Self::copies_after`] counts, and three for
    /// another group, which no comparison of the save counts. The comparisons of the other objects
    /// ([`Self::path_reads`], [`Self::dashed_style`]) are counted apart from these drawings. A group written
    /// with its style has no paint of its own ([`object_reads`]), which the reader would compare once more,
    /// and only an image is written with an effect that moves more than its outline
    /// ([`crate::import::parsed_moves_with`]).
    fn more_drawings(&mut self, orig: &Node) -> usize {
        let Some(pages) = self.mask_pages_of(orig) else { return self.image_pages(orig) };
        let before = if matches!(orig.kind, NodeKind::Image(_)) || crate::import::transform_copies(&orig.appearance) > 0 {
            1
        } else if matches!(orig.kind, NodeKind::Group { .. }) {
            3
        } else {
            usize::from(outline_compared(orig))
        };
        pages.saturating_add(before)
    }

    /// Object `id` isn't written with the style found for it, as its copies or its pages don't fit: what
    /// was taken of [`Self::work_left`] since `start` goes back ([`give_back_work`]), and so does what its
    /// style took before ([`Self::outline_style_fits`]), beyond what [`Self::outlines_fit`] held for it then,
    /// `fitted`, which is put back there.
    fn work_back(&mut self, id: NodeId, fitted: Option<FittedWork>, start: vectorcraft_effects::EffectWork) {
        let taken = self.outlines_fit.get(&id).copied().flatten();
        let drawings = |fit: FittedDrawing| fit.extra.saturating_add(1);
        let before = taken.map_or(start, |fit| {
            let times = drawings(fit).saturating_sub(fitted.flatten().map_or(0, drawings));
            let cost = fit.cost;
            start.plus(vectorcraft_effects::EffectWork::new(cost.anchors().saturating_mul(times), cost.lines().saturating_mul(times)))
        });
        let given = give_back_work(work_in(&mut self.warped_type, &mut self.effect_work), before, &mut self.work_refunds);
        if !given || taken.is_none() {
            return;
        }
        if fitted.flatten().and_then(|fit| fit.comparison).is_none()
            && let Some(work) = taken.and_then(|fit| fit.comparison)
        {
            self.outline_work_left.lines += work.lines;
            self.outline_work_left.pairs += work.pairs;
        }
        match fitted {
            Some(fitted) => self.outlines_fit.insert(id, fitted),
            None => self.outlines_fit.remove(&id),
        };
    }

    /// The room for object `orig` with the style found for it: that of the copies of `copied`, the object
    /// or what is left of it ([`Self::copies_after`]), and that of `orig` on the pages
    /// ([`Self::take_mask_pages`]). `None` when either doesn't fit, with the work it took given back
    /// ([`Self::work_back`], which has `fitted`).
    fn style_room(&mut self, copied: &Node, orig: &Node, fitted: Option<FittedWork>) -> Option<StyleRoom> {
        let start = *self.work_left();
        let room = self.copies_after(copied).and_then(|copies_left| {
            let copies_work = work_spent(start, *self.work_left());
            self.take_mask_pages(orig).map(|pages| StyleRoom { copies_left, pages, copies_work })
        });
        if room.is_none() {
            self.work_back(orig.id, fitted, start);
        }
        room
    }

    /// Object `id` isn't written with the style that `room` was taken for, as it doesn't fit within the
    /// object limit: its comparisons and its work go back ([`Self::work_back`], which has `fitted`). What
    /// the objects in its opacity mask took meanwhile stays taken, once for each of them
    /// ([`Self::outlines_fit`]).
    fn style_room_back(&mut self, id: NodeId, fitted: Option<FittedWork>, room: &StyleRoom) {
        self.mask_comparisons_left += room.pages;
        let start = self.work_left().plus(room.copies_work);
        self.work_back(id, fitted, start);
    }

    /// What geometry effects may still make for this file's comparisons with drawn looks.
    fn work_left(&mut self) -> &mut vectorcraft_effects::EffectWork {
        work_in(&mut self.warped_type, &mut self.effect_work)
    }

    /// [`Self::found_style`], whatever is left for comparing outlines.
    fn style_read(&mut self, n: &Node, orig: &Node) -> Option<FoundStyle> {
        if self.canvas_scale != 1.0 && drawn_on_large_canvas(orig) {
            return None;
        }
        // An instance's members are its symbol's art, which the reader has from the definition.
        let members = match &orig.kind {
            NodeKind::Group { children, .. } => children.as_slice(),
            NodeKind::SymbolInstance { symbol, .. } => symbol_art(self.symbol_doc, symbol),
            _ => &[],
        };
        if !members.is_empty() && bakes_members(orig) {
            let group = matches!(orig.kind, NodeKind::Group { .. });
            let keeps = |c: &Arc<Node>| if group { self.member_bends(c) } else { plain_member(c) && self.member_keeps_outline(c) };
            // [`pathfinder_changes`] doesn't weigh the paths of an instance's art.
            let instances = || members.iter().any(|c| holds(c, is_instance));
            let pathfinder = orig.appearance.effects.iter().any(|e| e.visible && vectorcraft_effects::is_pathfinder(&e.id));
            if cuts_members(orig) || !members.iter().all(keeps) || pathfinder_changes(self.doc, orig, members) || (pathfinder && instances()) {
                return None;
            }
        }
        let doc = self.doc;
        let compared = shaped_image(orig) && !std::ptr::eq(n, orig);
        // What the last comparison of the image with its drawn look found.
        let mut found = ImageLook::Alike;
        if let Some(name) = self.linked_style(n, orig, compared, &mut found) {
            return Some(FoundStyle::Panel(name));
        }
        // The comparison with its graphic style left too few checks for another, or needs more than is
        // left for the effects.
        if compared && (self.checks_left < checks_of(orig) || found == ImageLook::NoWork) {
            self.drawn_warps += 1;
            self.warn(WARPED_IMAGES);
            return None;
        }
        let brushed = brushed(orig);
        let warped = warped_path(orig);
        let own = paint_stack(orig) || sided_path(orig) || dashed_path(orig) || painted_type(orig);
        let styled = !orig.appearance.effects.is_empty() || brushed || own || warped;
        // Type takes any style the reader reads ([`object_reads`]).
        let held = matches!(orig.kind, NodeKind::Text(_)) || own_style_holds(orig) || warped_image(orig) || live_effects_image(orig) || warped;
        // The reader reads the art of symbols and pattern tiles without the document's brushes.
        if !styled || !held || (brushed && self.in_definition()) {
            return None;
        }
        let patterned = orig.appearance.items.iter().any(|i| matches!(i.paint(), Paint::Pattern { .. }));
        if patterned && !self.style_patterns_fit(&orig.appearance) {
            return None;
        }
        let (appearance, path) = placed_appearance(n, orig, &self.gradients, doc)?;
        let mark = self.definitions_mark();
        let rule = object_rule(orig);
        let parts = path.as_ref().map_or(0, |p| subpaths(p).len());
        let on = PaintOn::Object(path.as_ref().map(|p| (p, rule)));
        // A style the reader doesn't read with colors in place of its patterns writes no tile.
        let defined = !patterned || (self.reads_without_patterns(orig, &appearance, on) && self.define_patterns(orig));
        let text = if defined { self.style_text(&appearance, Xy::of(orig), on) } else { None };
        let patterns = patterned.then(|| self.style_patterns(&orig.appearance));
        let text = text
            .filter(|_| !brushed || self.brush_seeds_fit(orig))
            .filter(|t| object_reads(doc, orig, t, &mut self.styles.parsed, patterns.as_ref(), Some((n, &mut self.stroke_bound_pairs))))
            .filter(|t| !brushed || (self.shades_as_drawn(orig) && self.brushed_style_reads(t, parts, orig)));
        let checks = self.checks_left;
        found = ImageLook::Alike;
        if let Some(t) = text.as_ref().filter(|_| compared) {
            let more = self.more_drawings(orig);
            let work = work_in(&mut self.warped_type, &mut self.effect_work);
            let work = (work, &mut self.work_refunds, more);
            found = draws_as_look(doc, n, orig, t, &mut self.styles.parsed, &mut self.checks_left, work);
        }
        let Some(text) = text.filter(|_| found == ImageLook::Alike) else {
            // The check that the comparison took stays taken.
            let taken = checks - self.checks_left;
            self.definitions_rollback(mark);
            self.checks_left = self.checks_left.saturating_sub(taken);
            if found == ImageLook::NoWork {
                self.drawn_warps += 1;
                self.warn(WARPED_IMAGES);
            }
            return None;
        };
        Some(FoundStyle::Own(text))
    }

    /// The name of the graphic style that object `orig` (`n` before baking) is linked to, when it is
    /// written with it ([`Self::found_style`]): an image `compared` with its drawn look too, which sets
    /// `found` to what that comparison finds. A style that still waits ([`Self::panel_styles`]) is noted
    /// as one the object would have named.
    fn linked_style(&mut self, n: &Node, orig: &Node, compared: bool, found: &mut ImageLook) -> Option<String> {
        let id = orig.extras().graphic_style?;
        let doc = self.doc;
        let g = doc.graphic_style_by_id(id).filter(|_| self.styles.panel.contains_key(&id) || self.styles.held.contains_key(&id))?;
        let patterned = has_fill(g, |p| matches!(p, Paint::Pattern { .. }));
        // A plain path puts its fill on the same outline as the panel style. Other shapes and
        // paint stacks may give the fill's gradient or pattern another place.
        if (patterned || has_fill(g, |p| matches!(p, Paint::Gradient(_))))
            && (!matches!(orig.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
                || g.appearance.items.iter().filter(|i| !i.paint().is_none()).count() != 1
                || g.appearance.items.iter().any(|i| !i.effects().is_empty())
                || !g.appearance.effects.is_empty()
                || orig.extras().mask.is_some())
        {
            return None;
        }
        if g.appearance
            .items
            .iter()
            .any(|i| matches!(i, AppearanceItem::Stroke(stroke) if matches!(stroke.paint, Paint::Gradient(_) | Paint::Pattern { .. })))
        {
            return None;
        }
        if changed_since(orig, id, doc) || filled_even_odd(orig) {
            return None;
        }
        if patterned && !self.styles.panel.contains_key(&id) {
            self.styles.pattern_wanted.insert(id);
            if !self.styles.pattern_links.contains(&id) || !self.name_free(&g.name) {
                return None;
            }
            // This pass only prepares a pattern after the first pass found room for its panel style.
            // Here the same pattern is also used by the path's drawn look.
            let text = self.panel_text(g)?;
            self.styles.pending_pattern_links.insert(id);
            self.styles.panel.insert(id, self.styles.known.len());
            self.styles.known.push((g.name.clone(), text));
        }
        let more = self.more_drawings(orig);
        let Some((name, text)) = self.styles.panel.get(&id).and_then(|i| self.styles.known.get(*i)) else {
            self.styles.wanted.insert(id);
            return None;
        };
        let patterns = patterned.then(|| self.style_patterns(&orig.appearance));
        if !object_reads(doc, orig, text, &mut self.styles.parsed, patterns.as_ref(), Some((n, &mut self.stroke_bound_pairs))) {
            return None;
        }
        if compared {
            let work = work_in(&mut self.warped_type, &mut self.effect_work);
            let work = (work, &mut self.work_refunds, more);
            *found = draws_as_look(doc, n, orig, text, &mut self.styles.parsed, &mut self.checks_left, work);
        }
        (!compared || *found == ImageLook::Alike).then(|| name.clone())
    }

    /// Does the reader read `orig` with the style of `appearance`, placed on `on`
    /// ([`Self::style_text`]), when black stands for each pattern? Defines no pattern.
    fn reads_without_patterns(&mut self, orig: &Node, appearance: &Appearance, on: PaintOn<'_>) -> bool {
        let plain = |ap: &Appearance| {
            let mut ap = ap.clone();
            for item in &mut ap.items {
                if matches!(item.paint(), Paint::Pattern { .. }) {
                    *item.paint_mut() = Paint::solid(vectorcraft_color::Color::BLACK);
                }
            }
            ap
        };
        let Some(text) = self.style_text(&plain(appearance), Xy::of(orig), on) else { return false };
        let mut stand_in = orig.clone();
        stand_in.appearance = plain(&orig.appearance).into();
        object_reads(self.doc, &stand_in, &text, &mut self.styles.parsed, None, None)
    }

    /// Define the patterns that `n`'s own fills and strokes paint with. False when one can't be
    /// ([`Self::define_pattern`]).
    fn define_patterns(&mut self, n: &Node) -> bool {
        n.appearance.items.iter().all(|i| match i.paint() {
            Paint::Pattern { pattern, .. } => self.define_pattern(pattern).is_ok(),
            _ => true,
        })
    }

    /// Do effects that change the outlines of a styled group's members draw on member `m`, and on each
    /// of its own members, as they draw here: a path or compound path written on its outline
    /// ([`Self::member_keeps_outline`]), or a symbol instance without appearance changes whose
    /// symbol's art is such paths and groups of them?
    fn member_bends(&self, m: &Node) -> bool {
        match &m.kind {
            NodeKind::Group { children, .. } => self.member_keeps_paint(m) && children.iter().all(|c| self.member_bends(c)),
            NodeKind::SymbolInstance { symbol, .. } => {
                let art = symbol_art(self.symbol_doc, symbol);
                m.extras().symbol_overrides.is_empty() && !art.is_empty() && art.iter().all(|a| plain_member(a) && self.member_keeps_outline(a))
            }
            _ => self.member_keeps_outline(m),
        }
    }

    /// Write `n`, as baking left it, with an art style ([`Self::styled_object`]): the style of the
    /// object as it was before baking ([`Self::with_style`]), when it is one of the
    /// [`styled_objects`], else of what is left of a group whose Pathfinder effects are applied
    /// ([`Self::applied_style`]). `false`, with nothing written, when it has neither style, or when
    /// such a group doesn't fit within the object limit with its style, which writes its pieces
    /// twice ([`Self::with_applied_style`]). A member of a group being written with an art style has
    /// only the first of the two: when it has live effects and isn't written with it, the group is
    /// written without its style ([`Self::member_lost`]) and the member is looked at again. With
    /// `in_graph`, `n` is in the art of a graph written with its records, where only type has its
    /// style ([`Self::graph_records`], [`Self::keeps_type_styles`]).
    pub(super) fn with_any_style(&mut self, n: &Node, in_graph: bool) -> bool {
        if let Some(orig) = self.styled.get(&n.id).cloned() {
            let left = self.check_left(n, &orig);
            if left && self.with_style(n, &orig) {
                return true;
            }
            // The images its effects made of it have its id: a style isn't looked for on each. It is
            // looked for again when the art it is in is taken out and written once more. In a graph
            // written as a graph none is looked for on images, and a member of a group being written with
            // an art style costs the group the style.
            if shaped_image(&orig) && !self.at_group() && !(self.in_graph && self.hidden == 0) {
                self.lost_large_style(n.id);
                let entry = self.styled.remove(&orig.id);
                self.node(n);
                self.styled.extend(entry.map(|e| (orig.id, e)));
                return true;
            }
            if !left {
                return false;
            }
        }
        if in_graph || self.at_group() {
            return false;
        }
        let fitted = self.outlines_fit.get(&n.id).copied();
        let Some((applied, name)) = self.applied_style(n) else { return false };
        self.hidden_effects(n);
        self.with_applied_style(n, &applied, &name, fitted)
    }

    /// Writes object `n`, on the layers, in an opacity mask's art (a symbol's and a pattern tile's
    /// included) or in a group being written with an art style whose members keep theirs
    /// ([`Self::member_styles`]), and outside art cut to a clipping object, with its art style, when it has one
    /// ([`Self::with_any_style`]: nothing of a graph written as a graph has one but its type and its
    /// opacity masks' art). So is type of its own in a symbol's art, in an instance written as its art
    /// and in an envelope's contents, and a brushed path of a placed file's art ([`Self::placed_brushed`]).
    /// `graph`: `n` is a graph written with its records. False, for the caller to write it without one.
    #[inline(never)]
    pub(super) fn placed_with_style(&mut self, n: &Node, graph: bool) -> bool {
        if self.clip.is_none() && self.placed_brushed(n) {
            return true;
        }
        let member = self.at_group();
        let placed = (self.hidden == 0 && self.nest == 0 && !self.in_symbol)
            || self.mask_level == Some((self.hidden, self.nest))
            || (member && self.member_styles);
        let in_graph = self.in_graph && self.mask_level.is_none();
        if self.clip.is_none() && ((placed && !graph && self.with_any_style(n, in_graph)) || self.styled_symbol_type(n)) {
            return true;
        }
        // A member with live effects is written again with its group, which has no style then.
        if placed && !(member && self.has_effects(n)) {
            self.lost_large_style(n.id);
        }
        false
    }

    /// Writes path `n` of the art of a placed file on the layers ([`Self::placed_file_level`]) with its
    /// brush on its stroke. The path is as baking left it, and so has no style among [`Self::styled`].
    /// False for other objects, and when it can't be written so.
    fn placed_brushed(&mut self, n: &Node) -> bool {
        let level = self.placed_file_level.take_if(|level| *level == (self.hidden, self.nest));
        let path = matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
        // Without the level, the path is written as its brush's art if it is taken out again.
        let written = level.is_some() && path && brushed(n) && candidate(n, false) && self.with_style(n, n);
        self.placed_file_level = level.or(self.placed_file_level);
        written
    }

    /// Warns that object `id` is written without its art style, when it is one of the
    /// [`styled_objects`] of a large canvas with live effects or a paint stack. Type has warnings of its
    /// own, and a brushed stroke written as its brush's art has the one it has on any canvas
    /// ([`super::STROKES`]). So does a hidden one in a definition, which nothing is written of.
    fn lost_large_style(&mut self, id: NodeId) {
        if self.in_definition() && self.styled.get(&id).is_some_and(|n| hides_brush(n)) {
            self.warn(super::STROKES);
        }
        // Symbols are live on every other canvas.
        let (large, warning) = match self.in_definition() {
            true => (!self.symbols_live, DEFINITION_STYLES),
            false => (self.mask_canvas_scale != 1.0, LARGE_CANVAS_STYLES),
        };
        if large && self.styled.get(&id).is_some_and(|n| loses_look(n)) {
            self.warn(warning);
        }
    }

    /// Warns that the objects of the opacity masks in pattern `name`, whose definition holds copies of
    /// its art without ids ([`Self::folded_art`]), are written without their art styles, and notes it
    /// among the patterns that lose the geometry effects of a path ([`Self::warn_warped_patterns`]).
    pub(super) fn lost_folded_styles(&mut self, name: &str) {
        if copy_loses_warp(self.pattern_styled.get(name)) {
            self.warped_patterns.insert(name.to_string());
        }
        if copy_loses_distort(self.pattern_styled.get(name)) {
            self.distorted_tiles.insert(name.to_string());
        }
        if self.pattern_styled.get(name).is_some_and(|styled| styled.values().any(|n| loses_look(n))) {
            self.warn(FOLDED_STYLES);
        }
        if self.pattern_styled.get(name).is_some_and(|styled| styled.values().any(|n| hides_brush(n))) {
            self.warn(super::STROKES);
        }
    }

    /// Is a symbol's or a pattern's definition being written?
    fn in_definition(&self) -> bool {
        self.in_symbol || !self.defining.is_empty()
    }

    /// May the pieces of group `id` be written here with the style of the effects beside its Pathfinder
    /// effects: is it one of the [`applied_groups`], or of the [`defined_groups`] in a definition?
    pub(super) fn takes_applied_style(&self, id: NodeId) -> bool {
        self.applied_groups.contains(&id) || (self.in_definition() && self.defined_groups.contains(&id))
    }

    /// Group `id` is written as its pieces alone from here on.
    fn leave_applied_style(&mut self, id: NodeId) {
        self.applied_groups.remove(&id);
        self.defined_groups.remove(&id);
    }

    /// Write group `n`, with its Pathfinder effects applied, with the style `name` of `applied`
    /// ([`Self::applied_style`]). When part of it doesn't fit within the object limit,
    /// [`Self::styled_object`] takes it out again (false), and the group is written as its pieces
    /// alone from here on, without its other effects: the reader would take a copy with pieces missing
    /// for the whole group. Its opacity mask is such a part, because the pieces alone may leave room
    /// for it. Groups in one another's masks aren't each tried again. A group whose Transform's copies
    /// the reader's checks have no room for ([`Self::copies_after`]), or a group in an opacity mask that
    /// its comparisons with pages have none for ([`Self::take_mask_pages`]), is written as its pieces alone
    /// too. One written with the style warns that its Pathfinder effects are applied
    /// ([`APPLIED_PATHFINDERS`]). `fitted`: what [`Self::outlines_fit`] held for it before the style was
    /// looked for.
    fn with_applied_style(&mut self, n: &Node, applied: &Node, name: &str, fitted: Option<FittedWork>) -> bool {
        // The definitions that the group's masks ask for stay when it is taken out again, so they are
        // written before the marks: the stories of type in those masks go with the group.
        self.define_asked_symbols(n);
        let Some(room) = self.style_room(applied, n, fitted) else {
            self.leave_applied_style(n.id);
            return false;
        };
        let (charges, body, state, gs) = (self.charges(), self.body.len(), self.state, self.gs);
        let (bound, assets) = (self.bound.len(), self.asset_order.len());
        let (texts, typed) = (self.texts.written(), self.typed_definitions);
        if self.styled_object(&pieces(n), applied, name, None, room.copies_left, None) == Styling::Written {
            self.warn(APPLIED_PATHFINDERS);
            return true;
        }
        let lines = self.body.split_off(body);
        self.give_back(charges, &lines);
        self.style_room_back(n.id, fitted, &room);
        self.forget_left_out(charges);
        self.bound.truncate(bound);
        self.assets_back(assets);
        self.texts_back(texts, typed);
        (self.state, self.gs, self.block_end) = (state, gs, usize::MAX);
        self.leave_applied_style(n.id);
        false
    }

    /// Group `n` as baking left it, with its Pathfinder effects applied, and the style of the effects it
    /// still has, for a group that takes one ([`Self::takes_applied_style`]) whose own style isn't written
    /// ([`Self::object_style`]). `None` when it has no effects left, or the reader wouldn't read the
    /// group of the pieces as it is with that style (a member kept beside them, hidden or under a
    /// Trap, may be of any kind), or the group or an object in it is bound to a variable: a group
    /// written so loses its bindings, and one without a style keeps them. The link to a
    /// graphic style that holds the Pathfinder effects is left out.
    pub(super) fn applied_style(&mut self, n: &Node) -> Option<(Node, String)> {
        if !self.takes_applied_style(n.id) || n.appearance.effects.is_empty() {
            return None;
        }
        let bindings = &self.doc.variables.bindings;
        if !bindings.is_empty() {
            let mut bound = false;
            n.walk(&mut |m| bound |= bindings.contains_key(&m.id));
            if bound {
                return None;
            }
        }
        let mut applied = n.clone();
        if applied.extras().graphic_style.is_some() {
            applied.extras_mut().graphic_style = None;
        }
        if !candidate(&applied, false) || !applied.children().is_some_and(|c| c.iter().all(|c| plain_member(c))) {
            return None;
        }
        if !self.mask_pages_left(&applied) {
            return None;
        }
        let name = self.object_style(n, &applied)?;
        Some((applied, name))
    }

    /// Is member `m` of a styled group, or of a styled instance's symbol, whose effects change its
    /// members' outlines (and each of its own members) written on the outline those effects draw on:
    /// every fill and stroke as the object paints it ([`Self::direct`], [`Self::direct_stroke`]), not
    /// as filled outlines, brush art or pattern tiles, no gradient that fits its object, which
    /// the effects would fit to the new outline, and no art cut to a clipping object ([`cuts_members`])?
    fn member_keeps_outline(&self, m: &Node) -> bool {
        self.member_keeps_paint(m) && m.children().is_none_or(|c| c.iter().all(|c| self.member_keeps_outline(c)))
    }

    /// Is every fill and stroke of `m` itself, whatever it holds, painted as
    /// [`Self::member_keeps_outline`] asks, and its art not cut to a clipping object?
    fn member_keeps_paint(&self, m: &Node) -> bool {
        !cuts_members(m)
            && m.appearance.items.iter().all(|i| match i {
                AppearanceItem::Fill(f) => f.paint.is_none() || self.direct(&f.paint),
                AppearanceItem::Stroke(s) => s.paint.is_none() || self.direct_stroke(s),
            })
    }

    /// Whether `orig` (`n` as baking left it) may be written with its art style as far as the
    /// reader's checks go: an image with a Warp takes one of them, as an envelope does
    /// ([`Self::envelope`]); with none left, or with a Warp that would read back with another map
    /// ([`warp_map_changes`]), it is written as its drawn look, with a warning. One whose pixels
    /// can't be read takes none: it is written as its gray outline ([`Self::image`]). Nor does one
    /// whose alpha channel opens as an opacity mask ([`Self::style_image_bytes`]), which is written as
    /// its drawn look, as the reader would keep it.
    ///
    /// An image with shadows, glows, feathers and blurs alone ([`raster_effects_image`]) takes none
    /// either, and is written once, without its effects, when the data has no room for it twice, in the
    /// group of its drawn look and as itself ([`Self::style_image_bytes`]), or for all the document's
    /// images with such effects written so ([`Self::image_effects`]). One with Transforms, or with a Warp and
    /// such effects, a Transform, another Warp or an opacity mask, takes the checks it needs
    /// ([`checks_of`]) and needs room as well ([`Self::shape_check_left`]). Without room for its objects
    /// in a group being written with an art style, it costs the group the style
    /// ([`Self::crowded_member`]).
    pub(super) fn check_left(&mut self, n: &Node, orig: &Node) -> bool {
        if let NodeKind::Image(im) = &orig.kind
            && live_effects_image(orig)
        {
            let shown = self.doc.shown_image(orig, im);
            if shaped_image(orig) {
                return self.shape_check_left(n, orig, &shown);
            }
            if self.image_effects == ImageEffects::None {
                self.crowded_member(orig, &shown, self.images_crowded.raster);
                return false;
            }
            let Some(bytes) = self.style_image_bytes(orig, &shown) else { return false };
            let twice = ImageRoom { objects: 3, bytes: bytes.saturating_mul(2) };
            let past = self.payload_bytes.saturating_add(twice.bytes) > super::images::max_image_data();
            let fits = self.has_room(twice.objects);
            if !past && fits {
                return true;
            }
            self.crowded_member(orig, &shown, !fits);
            // Its opacity mask, whose room is estimated, may still have none then
            // ([`Self::image_effects_tried`]).
            if self.room_without_shapes(twice, ImageRoom::default()) {
                let whole = twice.plus(self.mask_room(orig));
                if self.room_without_shapes(whole, ImageRoom::default()) && self.style_holds(n, orig) {
                    self.count_short(past);
                }
            }
            return false;
        }
        let NodeKind::Image(im) = &orig.kind else { return true };
        let shown = self.doc.shown_image(orig, im);
        if !warped_image(orig) || !self.image_readable(&shown) {
            return true;
        }
        if self.style_image_bytes(orig, &shown).is_none() {
            return false;
        }
        let map_changes = orig.appearance.effects.iter().any(warp_map_changes);
        if self.checks_left > 0 && !map_changes && self.image_pages_left(orig) {
            return true;
        }
        self.drawn_warps += usize::from(!map_changes);
        self.warn(if map_changes { EARLIER_WARPS } else { WARPED_IMAGES });
        false
    }

    /// An estimate, made before it is written, of the objects and embedded image data in `orig`'s
    /// opacity mask, including masks in its art that [`Self::mask`] writes within the nesting limit. A
    /// plain root group counts only where it is written as a group, and each image counts whole.
    /// Art whose size is known only when written (type, live objects, and art cut by a clipping
    /// object other than a path) counts as less than it takes.
    fn mask_room(&mut self, orig: &Node) -> ImageRoom {
        self.mask_room_in(orig, &mut HashMap::new())
    }

    /// [`Self::mask_room`]. `known`: the room of the art of the masks in `orig`'s looked at already, by its
    /// address and [`Self::nest`] there.
    fn mask_room_in(&mut self, orig: &Node, known: &mut HashMap<(*const Node, u32), ImageRoom>) -> ImageRoom {
        fn room(w: &mut Writer<'_>, n: &Node, include_masks: bool, known: &mut HashMap<(*const Node, u32), ImageRoom>) -> ImageRoom {
            let with_points = |path: &PathData| path.subpaths.iter().filter(|sp| !sp.anchors.is_empty()).count();
            let objects = match &n.kind {
                NodeKind::Group { children, clip } => {
                    let mask = if include_masks { w.mask_room_in(n, known) } else { ImageRoom::default() };
                    let group = ImageRoom { objects: 1, bytes: 0 }.plus(mask);
                    if !clip {
                        return children.iter().fold(group, |total, c| total.plus(room(w, c, include_masks, known)));
                    }
                    let Some((first, rest)) = vectorcraft_doc::split_clipping_path(children) else { return group };
                    let Some((path, _)) = super::clip_path(first) else { return group };
                    let subpaths: Vec<_> = path.subpaths.iter().filter(|sp| !sp.anchors.is_empty()).collect();
                    let objects = super::clip_object_count(&subpaths, None, None);
                    let mask = if include_masks && objects > 0 { w.mask_room_in(first, known) } else { ImageRoom::default() };
                    let clipping = group.plus(ImageRoom { objects, bytes: 0 }).plus(mask);
                    return rest.fold(clipping, |total, c| total.plus(room(w, c, include_masks, known)));
                }
                NodeKind::Path { path, guide: true, .. } => with_points(path),
                NodeKind::Path { path, .. } => super::object_count(with_points(path)),
                NodeKind::Compound { .. } => super::object_count(with_points(&compound_path(n))),
                NodeKind::Image(_) if !n.is_distorted_image() => 1,
                NodeKind::SymbolInstance { symbol, .. } if w.doc.symbol(symbol).is_some() => 1,
                _ => 0,
            };
            let bytes = if let NodeKind::Image(im) = &n.kind {
                w.written_image_bytes(n, &w.doc.shown_image(n, im)).map_or(0, |(bytes, _)| bytes)
            } else {
                // Only count image data in art that may be written through a different structure.
                n.children().into_iter().flatten().fold(0_usize, |bytes, c| bytes.saturating_add(room(w, c, false, known).bytes))
            };
            let art = ImageRoom { objects, bytes };
            if include_masks && (objects > 0 || !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::RulerGuide { .. })) {
                art.plus(w.mask_room_in(n, known))
            } else {
                art
            }
        }

        if self.nest >= MAX_NEST {
            return ImageRoom::default();
        }
        let Some(mask) = &orig.extras().mask else { return ImageRoom::default() };
        let key = (Arc::as_ptr(&mask.art), self.nest);
        if let Some(needed) = known.get(&key) {
            return *needed;
        }
        self.hidden += 1;
        self.nest += 1;
        let mut needed = room(self, &mask.art, true, known);
        self.nest -= 1;
        self.hidden -= 1;
        if self.plain_mask_root(&mask.art) && mask.art.children().is_some_and(|c| c.len() != 1) {
            needed.objects = needed.objects.saturating_sub(1);
        }
        known.insert(key, needed);
        needed
    }

    /// Whether `orig`, a [`raster_effects_image`] (`n` as baking left it), has an art style that holds
    /// its effects where it is written ([`Self::with_style`]). The style isn't kept.
    fn style_holds(&mut self, n: &Node, orig: &Node) -> bool {
        if self.in_graph && self.hidden == 0 {
            return false;
        }
        let warned = self.warnings.len();
        // Nor does its graphic style wait to be written for it ([`Self::linked_style`]).
        let unasked = orig.extras().graphic_style.filter(|id| !self.styles.wanted.contains(id));
        let held = self.found_style(n, orig).is_some();
        if let Some(id) = unasked {
            self.styles.wanted.remove(&id);
        }
        self.warnings.truncate(warned);
        held
    }

    /// Does the reader give type `orig` an art style where the art is being written? On the layers of a
    /// canvas at its own size (`on_layers`) that is what [`Self::type_style_reads`] says. A large canvas,
    /// a symbol's own art, a graph and lent art have only what [`plain_type_style`] takes.
    fn type_style_held(&mut self, orig: &Node, on_layers: bool) -> bool {
        if on_layers && self.canvas_scale == 1.0 { self.type_style_reads(orig) } else { plain_type_style(orig) }
    }

    /// Does the reader give type `n` an art style of its appearance, as far as its fills, strokes and
    /// effects go: without a Warp, on the object or on a fill or stroke that paints, that the map the
    /// reader gives every Warp draws otherwise ([`warp_map_changes`]) or that is beside dashes aligned to
    /// corners and path ends, or a brush on a stroke that paints, unless it is one written live
    /// ([`Self::live_brush`]), and an Art brush only where the reader compares it with the look
    /// ([`crate::import::art_strokes`], [`Self::art_reads`])? Not type in perspective: its text object
    /// is flat. [`Self::warp_reads`] says whether type under a Warp stays type, and
    /// [`Self::dashes_read`] whether type with dashes aligned to corners does.
    fn type_style_reads(&mut self, n: &Node) -> bool {
        let ap = &n.appearance;
        let rows = ap.items.iter().filter(|i| !i.paint().is_none()).flat_map(AppearanceItem::effects);
        if n.projection().is_some() || ap.effects.iter().chain(rows).any(warp_map_changes) {
            return false;
        }
        if brushed(n) {
            self.brush_set();
        }
        let live = |name: &str| self.live_brush(name).is_some();
        !(crate::import::aligns_dashes(ap) && crate::import::warps(ap))
            && crate::import::art_strokes(ap, |name| self.art_brush(name)).is_some()
            && ap.items.iter().all(|i| match i {
                AppearanceItem::Stroke(s) if !s.paint.is_none() => s.brush.as_deref().is_none_or(live),
                _ => true,
            })
    }

    /// Is `name` an Art brush written live ([`Self::live_brush`])?
    pub(super) fn art_brush(&self, name: &str) -> bool {
        self.live_brush(name).is_some_and(|b| matches!(b.brush.kind, BrushKind::Art(_)))
    }

    /// Does the reader give type `orig` its Art brushes, which it does where the type draws as its
    /// drawn look ([`crate::import::draws_as_look`]): `n`, the type as baking left it, or its outlines?
    /// The same comparison is made here, within what the reader has for one file
    /// ([`Writer::art_left`], [`Writer::work_left`]). The look can take the type's place in the document
    /// ([`crate::import::replaceable`]). Type drawn for the comparison keeps its share of those limits
    /// though it is then written as its outlines: they bound the drawing done here too. True for type
    /// without a stroke that shows with an Art brush, which isn't compared.
    fn art_reads(&mut self, n: &Node, orig: &Node) -> bool {
        let Some(strokes) = crate::import::art_strokes(&orig.appearance, |name| self.art_brush(name)) else { return false };
        if strokes.is_empty() {
            return true;
        }
        if strokes.len() > self.art_left.0 || !crate::import::replaceable(self.doc, orig.id) {
            return false;
        }
        let outlines = if matches!(n.kind, NodeKind::Text(_)) { vectorcraft_effects::outline_text(n) } else { Some(n.clone()) };
        let Some(mut look) = outlines else { return false };
        let mut plain = orig.clone();
        // The transparency and opacity mask are the object's, on the type and its look alike.
        for n in [&mut plain, &mut look] {
            (n.visible, n.opacity, n.blend) = (true, 1.0, BlendMode::Normal);
            if n.extras().mask.is_some() {
                n.extras_mut().mask = None;
            }
        }
        // A frame that its thread's story doesn't reach has an empty look, and nothing is drawn.
        if look.children().is_some_and(|c| c.is_empty()) && crate::import::shows_nothing(&plain) {
            self.art_left.0 -= strokes.len();
            return true;
        }
        let mut room = self.art_left.1;
        let mut work = *self.work_left();
        let named = |name: &str| self.live_brush(name).map(|b| &b.read);
        let left = (&mut room, &mut work);
        let alike = crate::import::draws_as_look(self.doc, &named, &plain, &orig.appearance, &look, NodeId(u64::MAX), left);
        *self.work_left() = work;
        // Type refused before any of its brush art is made (art too thin to compare) takes no check.
        if room < self.art_left.1 {
            self.art_left = (self.art_left.0 - strokes.len(), room);
        }
        alike
    }

    /// Does the reader keep type `orig`, which is in no thread, under its Warps, on the object and on
    /// its fills and strokes: does it draw as `n`, the type as baking left it, or its outlines? The
    /// reader makes that comparison once the type is laid out, once for each object, within what it has
    /// for one file ([`crate::import::WarpedTypeSave`], [`Writer::checks_left`]), and the drawn look
    /// takes the type's place where it fails. True for type without a Warp that shows, which isn't
    /// compared.
    fn warp_reads(&mut self, n: &Node, orig: &Node) -> bool {
        if !crate::import::warps(&orig.appearance) {
            return true;
        }
        // The drawn look is written without raster effects, so it never draws as type with one.
        let raster = |e: &Effect| e.visible && vectorcraft_effects::is_raster(&e.id);
        let shows = |i: &&AppearanceItem| i.visible() && !i.paint().is_none();
        let rows = orig.appearance.items.iter().filter(shows);
        if self.checks_left == 0 || orig.appearance.effects.iter().chain(rows.clone().flat_map(AppearanceItem::effects)).any(raster) {
            return false;
        }
        // A brush value that varies at random depends on the exact points of the outline. The reader lays
        // the type out from rounded numbers, so it can draw another value than the drawn look has.
        let random = |name: &str| match self.live_brush(name).map(|b| &b.brush.kind) {
            Some(BrushKind::Calligraphic(c)) => c.modes().iter().zip(c.variation).any(|(m, v)| *m == Variation::Random && v != 0.0),
            _ => false,
        };
        if rows.clone().any(|i| matches!(i, AppearanceItem::Stroke(s) if s.brush.as_deref().is_some_and(random))) {
            return false;
        }
        let doc = self.doc;
        let shown = doc.ancestry(orig.id).is_some_and(|ids| ids.iter().all(|id| doc.node(*id).is_some_and(|n| n.visible)));
        let outlines = if matches!(n.kind, NodeKind::Text(_)) { vectorcraft_effects::outline_text(n) } else { Some(n.clone()) };
        let Some(look) = outlines else { return false };
        let mut save = self.warped_type.take().unwrap_or_else(|| self.warped_type_save());
        let live = save.opens_live(doc, orig, &look, shown);
        self.warped_type = Some(save);
        live
    }

    /// Does the reader keep path or compound path `orig` live with its Warps and the effects on its fills
    /// and strokes ([`warped_path`]): is its gradient where the reader takes it from, and does `orig`
    /// draw as `n`, the art baking left of it? The reader makes that comparison once for each object as it
    /// reads the layers, within what it has for one file ([`crate::import::WarpedTypeSave`],
    /// [`Writer::checks_left`]); a path none of whose Warps and effects show isn't compared.
    fn path_reads(&mut self, n: &Node, orig: &Node) -> bool {
        if !warped_path(orig) || !self.rows_written(orig) || !gradient_stays(n, orig) {
            return false;
        }
        if !compared_path(orig) {
            return true;
        }
        if self.checks_left == 0 {
            return false;
        }
        let doc = self.doc;
        // The reader looks at the object's own visibility, not at that of what holds it.
        let shown = self.hidden == 0 && orig.visible;
        let mut save = self.warped_type.take().unwrap_or_else(|| self.warped_type_save());
        let live = save.path_opens_live(doc, orig, n, shown);
        self.warped_type = Some(save);
        live
    }

    /// Can an art style hold the fills and strokes that paint of `n`, a [`warped_path`], shown or hidden:
    /// has none of them an overprint, dashes that the data can't hold or a width profile that its version
    /// is older than ([`Self::fill_filter`], [`Self::stroke_filter`])?
    fn rows_written(&self, n: &Node) -> bool {
        n.appearance.items.iter().filter(|i| !i.paint().is_none()).all(|i| match i {
            AppearanceItem::Fill(f) => !f.overprint,
            AppearanceItem::Stroke(s) => !s.overprint && ai_ops::dash_fits(s) && (s.profile.is_none() || self.version.holds(15)),
        })
    }

    /// Find what the comparisons of the file's paths ([`compared_path`]) may use ([`Self::warped_type_save`])
    /// before anything is written: the art of a symbol or a pattern is written with its own objects in
    /// place of the layers'.
    pub(in crate::ai_editing) fn weigh_warped_paths(&mut self) {
        let definitions = self.symbol_styled.values().chain(self.pattern_styled.values()).flat_map(HashMap::values);
        if self.styled.values().chain(definitions).any(|n| compared_path(n) && warped_path(n)) {
            self.warped_type = Some(self.warped_type_save());
        }
    }

    /// Find how many comparisons with pages the reader makes for the objects in the layers' opacity masks
    /// ([`Self::mask_pages`]), and how many the art on the layers and the type with a Warp, which it
    /// compares before them, leave ([`Self::mask_comparisons_left`]). What they leave isn't measured where
    /// all the objects on every page stay within the limit.
    pub(in crate::ai_editing) fn weigh_masked(&mut self) {
        let doc = self.doc;
        // Type in such art is written as its outlines.
        let compared = |n: &&Arc<Node>| !matches!(n.kind, NodeKind::Text(_)) && crate::import::compared_in_mask(n);
        let mut wanted: HashSet<NodeId> = self.styled.values().filter(compared).map(|n| n.id).collect();
        // The groups written as the pieces of their Pathfinder effects keep the effects that baking left.
        let (mut pieces, mut seen): (HashMap<NodeId, &Node>, _) = (HashMap::new(), HashSet::new());
        for l in doc.layers.iter().filter(|_| !self.applied_groups.is_empty()) {
            walk_with_masks_once(l, &mut seen, &mut |n| {
                if self.applied_groups.contains(&n.id) && !n.appearance.effects.is_empty() && crate::import::compared_in_mask(n) {
                    pieces.entry(n.id).or_insert(n);
                }
            });
        }
        wanted.extend(pieces.keys());
        if wanted.is_empty() {
            return;
        }
        let shown = crate::import::shown_in_masks(&doc.layers, &wanted, self.eps_page.is_some());
        if shown.is_empty() {
            return;
        }
        let (pages, symbols, full) = (self.compared_pages(), doc.symbol_boxes(), Affine::scale(self.canvas_scale));
        let on = |n: &Node| drawn_box(n, &symbols).map_or(0, |b| crate::import::page_comparisons(&pages, full.transform_rect_bbox(b)));
        let compared = pieces.into_values().chain(self.styled.values().map(|n| &**n)).filter(|n| shown.contains(&n.id));
        self.mask_pages = compared.map(|n| (n.id, on(&as_compared_in_mask(n)))).collect();
        let objects = self.styled.len().saturating_add(self.applied_groups.len()).saturating_add(crate::import::ENVELOPE_CHECKS);
        // The artboards, and the box of the art or an EPS's page.
        if objects.saturating_mul(doc.artboards.len() + 1) <= crate::import::MAX_PAGE_COMPARISONS {
            return;
        }
        // The masks are written among the objects on the layers, so all of these that may be written live
        // count, also those that turn out to have no comparisons left. A large canvas has no type with a
        // Warp ([`plain_type_style`]).
        let full_size = self.canvas_scale == 1.0;
        let mut outside = HashSet::new();
        doc.layers.iter().for_each(|l| shown_ids(l, &mut outside));
        let warped_type = |n: &&Arc<Node>| matches!(n.kind, NodeKind::Text(_)) && crate::import::warps(&n.appearance) && outside.contains(&n.id);
        let typed = self.styled.values().filter(|n| full_size && warped_type(n)).map(|n| on(n)).sum();
        let left = self.warped_type.as_ref().map(|save| save.left_for_masks(typed));
        self.mask_comparisons_left = left.unwrap_or_else(|| self.warped_type_save().left_for_masks(typed));
    }

    /// How many pages the reader compares `orig` with on its own when it is written live here, in a
    /// layer's opacity mask, members of styled groups included. `None` for an object it does not compare
    /// so, as in definitions and drawn looks. Nothing in a group whose effects change its members' outlines
    /// has pages here: the members aren't [`styled_objects`], and such a group with a member that has an
    /// opacity mask is written as its drawn look ([`object_reads`]).
    fn mask_pages_of(&self, orig: &Node) -> Option<usize> {
        let compared_here = !self.in_look && !self.in_definition();
        self.mask_pages.get(&orig.id).copied().filter(|_| compared_here)
    }

    /// Are the page comparisons that `orig` takes in an opacity mask ([`Self::mask_pages_of`]) left?
    /// Warns when they aren't. Asked before `orig` is compared with its drawn look, so that an object
    /// without them takes nothing of [`Self::work_left`].
    fn mask_pages_left(&mut self, orig: &Node) -> bool {
        let left = self.mask_pages_of(orig).unwrap_or(0) <= self.mask_comparisons_left;
        if !left {
            self.warn(MASK_COMPARISONS);
        }
        left
    }

    /// Take the page comparisons for the live style of `orig` in a layer's opacity mask
    /// ([`Self::mask_pages_of`]), and what its effects make for them ([`Self::drawings_fit`]), which an
    /// image and an object whose outline is compared took with their style. Return the count, or `None`
    /// with a warning if too little of either remains.
    fn take_mask_pages(&mut self, orig: &Node) -> Option<usize> {
        let Some(pages) = self.mask_pages_of(orig) else { return Some(0) };
        if !self.mask_pages_left(orig) {
            return None;
        }
        if !matches!(orig.kind, NodeKind::Image(_)) && !outline_compared(orig) && !self.drawings_fit(orig) {
            self.warn(MASK_COMPARISONS);
            return None;
        }
        self.mask_comparisons_left -= pages;
        Some(pages)
    }

    /// Add to `out` the objects in `n`, art of the layers, whose paths and images are written without an art style
    /// ([`Self::with_style`]): those of a graph written as a graph, clipping objects and those in art cut
    /// to a clipping object that isn't a path. `within`: `n` is in such art. A path that baking made a
    /// group keeps its id. Art of opacity masks is not looked at. `designs`: what the graphs may still
    /// draw of the file's graph designs ([`Self::writes_graph`]).
    fn drawn_without_style(&self, n: &Node, within: bool, designs: &mut crate::ai_graph::Designs<'_>, out: &mut HashSet<NodeId>) {
        if within {
            out.insert(n.id);
        }
        let clip_at = n.clipping_path_index();
        let cut = n.clips() && n.clipping_path().is_none_or(|c| super::clip_path(c).is_none());
        let within = within || cut || self.writes_graph(n, designs);
        // What baking made of an image is the image's look, whose members may have its id.
        if self.styled.get(&n.id).is_some_and(|orig| matches!(orig.kind, NodeKind::Image(_))) {
            return;
        }
        let members = n.children().into_iter().flatten().enumerate();
        members.for_each(|(i, c)| self.drawn_without_style(c, within || clip_at == Some(i), designs, out));
    }

    /// The comparisons of paths and type under a Warp for this file: with its artboards and the box of
    /// its art, or an EPS's page, beside its envelopes and images with a Warp or Transforms, which the
    /// reader compares with them too, but for hidden images and those whose Transforms make copies: those
    /// take their checks and are compared with no page. An image in a graph written as a graph or in art
    /// cut to a clipping object takes none. Envelopes in opacity masks, pattern tiles, art cut to a clipping
    /// object and other envelopes' contents are not among them, nor are those the reader opens in another shape, those
    /// of threaded type or type with text wrap options, or those of any type in a symbol's definition:
    /// they are written as their art ([`super::ENVELOPES`]). The boxes of the objects and the pages are at
    /// full size. A large canvas compares no paths or type ([`drawn_on_large_canvas`],
    /// [`plain_type_style`]).
    fn warped_type_save(&mut self) -> crate::import::WarpedTypeSave {
        let limit = crate::import::ENVELOPE_CHECKS;
        let doc = self.doc;
        let pages = self.compared_pages();
        let symbols = doc.symbol_boxes();
        let full = Affine::scale(self.canvas_scale);
        let reach = |n: &Node| comparison_box(n, &symbols).map(|b| full.transform_rect_bbox(b));
        // An object on the layers that is in a graph written as a graph or in art cut to a clipping object
        // takes no check.
        let mut drawn_alone = HashSet::new();
        // The objects outside opacity masks. One in a mask or hidden takes a check, but its box is on no
        // page: the reader compares a hidden one with none, and one in a mask after the type.
        let mut outside = HashSet::new();
        if self.styled.values().any(|n| compared_path(n) && warped_path(n) || checked_image(n)) {
            let mut designs = crate::ai_graph::Designs::new(doc);
            doc.layers.iter().for_each(|l| {
                self.drawn_without_style(l, false, &mut designs, &mut drawn_alone);
                l.walk(&mut |n| {
                    outside.insert(n.id);
                });
            });
        }
        let images: Vec<Arc<Node>> = self.styled.values().filter(|n| checked_image(n) && !drawn_alone.contains(&n.id)).cloned().collect();
        // An image's checks after its first are kept from the type too, on no page: the reader compares
        // it once with each page it is on.
        let no_page = Some(Rect::new(f64::INFINITY, f64::INFINITY, f64::INFINITY, f64::INFINITY));
        let more = |images: &[Arc<Node>]| images.iter().map(|n| checks_of(n).saturating_sub(1)).sum::<usize>();
        let images = self.compared_images(images);
        let place = |n: &Arc<Node>| if n.visible && outside.contains(&n.id) { reach(n) } else { no_page };
        // One whose Transforms make copies is compared by itself, with no page.
        let copied = |n: &Node| crate::import::transform_copies(&n.appearance) > 0;
        let mut others: Vec<Option<Rect>> = images.iter().map(|n| if copied(n) { no_page } else { place(n) }).collect();
        others.extend(std::iter::repeat_n(no_page, more(&images)));
        // Those of the symbols' art, and of its and the patterns' opacity masks, wherever they show.
        let mut held = HashMap::new();
        // A placed document's symbol copy that nothing shows has no definition ([`Self::symbols`]).
        let unshown = doc.unshown_unsliced_copies();
        let mut definitions = 0;
        for s in doc.symbols.iter().filter(|s| !unshown.contains(s.name.as_str())) {
            let defined = self.symbol_envelopes(&s.name, Place { moved: true, in_symbol: true, nest: 1 }, &mut held);
            definitions += defined.min(limit.saturating_sub(others.len() + definitions));
        }
        for l in &doc.layers {
            envelopes(l, &mut |n| {
                let count = self.live_envelopes(n, Place { moved: true, in_symbol: false, nest: 0 }, &mut held);
                let room = limit.saturating_sub(others.len() + definitions);
                if count > 0 && room > 0 {
                    // The reader compares an envelope in a symbol's art whole. Where a clipping path in
                    // that art cuts it, the box of what shows can miss pages the envelope is on.
                    let at = if self.cuts_envelope(n, false, &mut HashSet::new()) { None } else { reach(n) };
                    others.extend(std::iter::repeat_n(at, count.min(room)));
                }
            });
        }
        // The art of a pattern written as its tiles or as one period of its tiling is copied without
        // art styles, its opacity masks' too.
        let as_tile = |name: &str| self.tile_form(name).is_some_and(|(form, _)| form == TileForm::Tile);
        let kept = self.pattern_styled.iter().filter(|(name, objects)| !objects.is_empty() && as_tile(name));
        let defined = self.symbol_styled.iter().filter(|(name, _)| !unshown.contains(name.as_str()));
        // A path whose gradient an effect moves, or with a fill or stroke that no style holds, is written as
        // its drawn look and takes no check.
        let on_layers = weighed_paths(&self.styled, &doc.layers).into_iter().filter(|n| !drawn_alone.contains(&n.id));
        let mut warped: Vec<Option<Rect>> = on_layers.filter(|n| self.rows_written(n)).map(place).collect();
        let in_definition = |objects: &StyledMap, art: &[Arc<Node>]| weighed_paths(objects, art).into_iter().filter(|n| self.rows_written(n)).count();
        for (name, objects) in defined.clone() {
            let art = doc.symbol(name).map(|s| crate::symbol_guides::definition_art(doc, s));
            let art = art.as_ref().map(|art| std::slice::from_ref(&**art)).unwrap_or_default();
            warped.extend(std::iter::repeat_n(no_page, in_definition(objects, art)));
        }
        for (name, objects) in kept.clone() {
            let art = doc.pattern(name).map(|p| p.art.as_slice()).unwrap_or_default();
            warped.extend(std::iter::repeat_n(no_page, in_definition(objects, art)));
        }
        let definition_art = defined.chain(kept).flat_map(|(_, objects)| objects.values());
        // Once the others take all of the checks, no image is read: more of them only change what paths
        // under a Warp are compared with.
        if others.len() + definitions < limit || !warped.is_empty() {
            let images: Vec<Arc<Node>> = definition_art.filter(|n| checked_image(n)).cloned().collect();
            // A symbol's art and a pattern's tile hold their linked images embedded.
            let in_symbol = std::mem::replace(&mut self.in_symbol, true);
            let images = self.compared_images(images);
            self.in_symbol = in_symbol;
            definitions += images.len();
            others.extend(std::iter::repeat_n(no_page, more(&images)));
        }
        let mut save = crate::import::WarpedTypeSave::with_definitions(pages.iter().copied(), &others, &warped, definitions);
        save.work = self.effect_work;
        save
    }

    /// The reader compares this file's art against the full-size artboards and either the EPS page
    /// or the full-size bounds of the art ([`crate::import::compared_pages`]).
    fn compared_pages(&mut self) -> Arc<[Rect]> {
        if let Some(pages) = &self.compared_pages {
            return pages.clone();
        }
        let doc = self.doc;
        let symbols = doc.symbol_boxes();
        let drawn = || doc.layers.iter().filter(|l| l.visible).filter_map(|l| l.visual_bounds_with(&symbols)).reduce(|a, b| a.union(b));
        let full = Affine::scale(self.canvas_scale);
        let at_full_size = |rect| full.transform_rect_bbox(rect);
        let art = self.eps_page.or_else(|| drawn().map(at_full_size));
        let boxes = doc.artboards.iter().map(|a| at_full_size(a.rect)).chain(art);
        let pages: Arc<[Rect]> = crate::import::compared_pages(boxes).into();
        self.compared_pages = Some(pages.clone());
        pages
    }

    /// How many comparisons with pages `n`, an envelope or an image written live here, takes of those the
    /// reader makes for a file ([`Self::page_comparisons`]): one for each page it is on. An object that is
    /// hidden or in a definition is compared with no page. One in an opacity mask counts as none here: the
    /// reader compares those that show after the rest of the file, with the comparisons that are left, and
    /// opens the ones past them as their drawn looks.
    pub(super) fn page_comparisons_of(&mut self, n: &Node) -> usize {
        if self.in_definition() || (self.hidden > 0 && !self.at_group()) || !n.visible {
            return 0;
        }
        let Some(reach) = comparison_box(n, &self.doc.symbol_boxes()) else { return 0 };
        crate::import::page_comparisons(&self.compared_pages(), Affine::scale(self.canvas_scale).transform_rect_bbox(reach))
    }

    /// [`Self::page_comparisons_of`] for `orig` where it is an image that is compared with pages: one with
    /// a Warp or Transforms, none of which makes copies. Its opacity mask, shadows, glows, feathers and
    /// blurs are left out of the comparison ([`crate::import::without_raster_effects`]). An image on the
    /// `%_` lines of a group is compared with no page.
    fn image_pages(&mut self, orig: &Node) -> usize {
        let ap = &orig.appearance;
        if self.hidden > 0 || !checked_image(orig) || crate::import::transform_copies(ap) > 0 || crate::import::stores_too_many(ap) {
            return 0;
        }
        self.page_comparisons_of(orig)
    }

    /// Does the reader make as many comparisons with pages as `orig`, an image with a Warp or Transforms,
    /// takes beside the art written so far?
    fn image_pages_left(&mut self, orig: &Node) -> bool {
        let pages = self.image_pages(orig);
        self.pages_left(pages)
    }

    /// Does the reader make `pages` more comparisons with pages for the file
    /// ([`Self::page_comparisons`])?
    pub(super) fn pages_left(&self, pages: usize) -> bool {
        self.page_comparisons.saturating_add(pages) <= crate::import::MAX_PAGE_COMPARISONS
    }

    /// Those of `images` that the reader compares ([`Self::image_compared`]). Once they take all of its
    /// checks, the pixels of the rest aren't read: they count too.
    fn compared_images(&mut self, mut images: Vec<Arc<Node>>) -> Vec<Arc<Node>> {
        let mut compared = 0;
        images.retain(|n| {
            // One that needs more checks than any image may take isn't compared.
            let needed = checks_of(n);
            let counts = needed <= crate::import::ENVELOPE_CHECKS && (compared >= crate::import::ENVELOPE_CHECKS || self.image_compared(n));
            compared += needed * usize::from(counts);
            counts
        });
        images
    }

    /// Can the pixels of `n`, a [`checked_image`], be written with its Warp or Transforms, so that the
    /// reader compares it ([`Self::check_left`])? What the limits on objects and image data leave out
    /// depends on the order things are written in: such an image keeps its check. One with too many
    /// Transforms to compare ([`crate::import::stores_too_many`]) takes none. Warns of nothing.
    fn image_compared(&mut self, n: &Node) -> bool {
        let NodeKind::Image(im) = &n.kind else { return false };
        if crate::import::stores_too_many(&n.appearance) {
            return false;
        }
        let shown = self.doc.shown_image(n, im);
        if !shaped_image(n) {
            return self.image_readable(&shown);
        }
        let warned = self.warnings.len();
        let compared = self.image_effects.shapes() && self.style_image_bytes(n, &shown).is_some();
        self.warnings.truncate(warned);
        compared
    }

    /// The envelopes that the art of symbol `name` may be written with live at `place`, up to the
    /// reader's checks ([`crate::import::ENVELOPE_CHECKS`]); `held` keeps those worked out.
    fn symbol_envelopes(&mut self, name: &str, place: Place, held: &mut PlacedEnvelopes) -> usize {
        if place.nest >= super::MAX_NEST {
            return 0;
        }
        let key = (name.to_string(), place);
        if let Some(known) = held.get(&key) {
            return *known;
        }
        let doc = self.doc;
        let mut count = 0;
        if let Some(sym) = doc.symbols.iter().find(|s| s.name == name) {
            envelopes(&sym.art, &mut |n| {
                if count < crate::import::ENVELOPE_CHECKS {
                    count += self.live_envelopes(n, place, held);
                }
            });
        }
        count = count.min(crate::import::ENVELOPE_CHECKS);
        held.insert(key, count);
        count
    }

    /// Does a clipping path in `n`, or in the symbols that it shows, cut an envelope there that the
    /// reader opens in the shape it has ([`Self::recorded`]), at any depth? With `cut`, one cuts `n`
    /// itself. `seen` holds the symbols looked at, by name, each with whether the art was cut.
    fn cuts_envelope(&mut self, n: &Node, cut: bool, seen: &mut HashSet<(String, bool)>) -> bool {
        match &n.kind {
            NodeKind::Envelope { .. } => cut && self.recorded(n),
            NodeKind::SymbolInstance { symbol, .. } => self.cuts_envelope_of(symbol, cut, seen),
            NodeKind::Text(t) => t.runs.iter().filter_map(|r| r.inline.as_ref()).any(|i| self.cuts_envelope_of(&i.symbol, cut, seen)),
            NodeKind::Group { children, clip: true } | NodeKind::Layer { children, clip: true, .. } => {
                n.clipping_path().is_some_and(|c| super::clip_path(c).is_some()) && children.iter().any(|c| self.cuts_envelope(c, true, seen))
            }
            _ => n.children().into_iter().flatten().any(|c| self.cuts_envelope(c, cut, seen)),
        }
    }

    /// [`Self::cuts_envelope`] for the art of symbol `name`.
    fn cuts_envelope_of(&mut self, name: &str, cut: bool, seen: &mut HashSet<(String, bool)>) -> bool {
        if !seen.insert((name.to_string(), cut)) {
            return false;
        }
        let doc = self.doc;
        doc.symbols.iter().find(|s| s.name == name).is_some_and(|s| self.cuts_envelope(&s.art, cut, seen))
    }

    /// The envelopes that `n`, one of [`envelopes`], may be written with live at `place`: itself where
    /// the reader opens it in the shape it has ([`Self::recorded`]), but for one whose type is written as
    /// its outlines ([`super::envelopes::outlines_type`]), or those of the art of the symbols that an
    /// instance written as its art ([`Self::keeps_moved_definition`]) and type's inline graphics show.
    fn live_envelopes(&mut self, n: &Node, place: Place, held: &mut PlacedEnvelopes) -> usize {
        match &n.kind {
            NodeKind::Envelope { .. } => usize::from(!super::envelopes::outlines_type(n, place.in_symbol) && self.recorded(n)),
            NodeKind::SymbolInstance { symbol, xf } => {
                let moved = place.moved && super::symbols::only_moves(*xf);
                let count = self.symbol_envelopes(symbol, Place { moved, nest: place.nest + 1, ..place }, held);
                // A definition with an envelope takes only instances that move it.
                if count > 0 && place.moved && self.keeps_moved_definition(n, symbol, *xf, place.in_symbol) { 0 } else { count }
            }
            NodeKind::Text(t) => {
                let mut count = 0;
                for i in t.runs.iter().filter_map(|r| r.inline.as_ref()) {
                    if count < crate::import::ENVELOPE_CHECKS {
                        count += self.symbol_envelopes(&i.symbol, Place { moved: false, nest: place.nest + 1, ..place }, held);
                    }
                }
                count
            }
            _ => 0,
        }
    }

    /// Does the reader keep type `orig`, written as `t` in no thread, whose strokes have dashes aligned
    /// to corners and path ends: does it draw as `n`, the type as baking left it, or its outlines? The
    /// reader makes that comparison once everything is read and the type is laid out, for as many objects
    /// as [`crate::import::MAX_DASH_CHECKS`] less the paths it compared before ([`Self::dashed_style`]),
    /// and leaves the drawn look where it fails or none is left. One count for both, taken for each
    /// object written with such a stroke in its style, leaves a check for every one of them, whatever
    /// their order. Type without room for its look's group and itself isn't compared:
    /// [`Self::styled_object`] leaves it out.
    fn dashes_read(&mut self, n: &Node, orig: &Node, t: &TextObject) -> bool {
        if !self.may_compare_dashes(orig) {
            return false;
        }
        if !self.has_room(1 + texts::stub_objects(t)) {
            return true;
        }
        let mut live = Node { kind: NodeKind::Text(Box::new(self.texts.spaced_as_read(t, self.canvas))), ..orig.clone() };
        lines_as_written(&mut live);
        let look = || match n.kind {
            NodeKind::Text(_) => vectorcraft_effects::outline_text(n).map(|n| strokes_as_written(&n)),
            _ => Some(strokes_as_written(n)),
        };
        let doc = self.doc;
        let Some(alike) = crate::import::dashed_type_opens_live(doc, &live, look, self.work_left()) else { return false };
        self.dash_compares_left -= 1;
        alike
    }

    /// May `orig`, an object with a stroke of dashes aligned to corners, be drawn to compare it with its
    /// look? Not in version 14 data, which is older than the setting ([`Self::stroke_filter`]), past the
    /// reader's checks or the comparisons of a save, or with a brushed stroke: the look holds the
    /// brush's art, and the reader compares the object without the document's brushes.
    fn may_compare_dashes(&self, orig: &Node) -> bool {
        let brushed = |i: &AppearanceItem| matches!(i, AppearanceItem::Stroke(s) if s.visible && s.brush.is_some() && !s.paint.is_none());
        self.version.holds(15) && self.dash_checks_left > 0 && self.dash_compares_left > 0 && !orig.appearance.items.iter().any(brushed)
    }

    /// [`Self::object_style`] for `orig`, a path or compound path with a stroke whose dashes are
    /// aligned to corners and path ends, when the reader keeps the object with that style: it draws as
    /// its drawn look, by the comparison the reader makes ([`crate::import::dashed_path_opens_live`]).
    /// The look leaves out shadows, glows and feathers, so an object with one never does, and the
    /// reader takes Zig Zag and Pucker & Bloat only where the look has the path's own outline. One
    /// whose Transform's copies don't fit ([`Self::copies_after`]) isn't compared, and one that fails
    /// has taken its share of [`Self::copy_draws`]. An object that isn't written so leaves nothing of
    /// its style behind.
    fn dashed_style(&mut self, n: &Node, orig: &Node) -> Option<String> {
        let effects = || orig.appearance.effects.iter().chain(orig.appearance.items.iter().flat_map(AppearanceItem::effects));
        let outlined =
            |e: &Effect| e.id == "distort.zigZag" || (e.id == "distort.puckerBloat" && random_transform::number(&e.params, "amount") != Some(0.0));
        let unread = |e: &Effect| outlined(e) || (e.visible && !vectorcraft_effects::is_geometry(&e.id));
        if !dashed_path(orig) || !self.may_compare_dashes(orig) || effects().any(unread) {
            return None;
        }
        let live = self.path_as_written(orig);
        let mut draws = self.copy_draws;
        if crate::import::transform_copies(&orig.appearance) > 0 {
            self.copies_left.after_written(&live)?;
            draws = draws.after_written(&live)?;
        }
        let mark = self.definitions_mark();
        let name = self.object_style(n, orig)?;
        self.dash_compares_left -= 1;
        let doc = self.doc;
        if crate::import::dashed_path_opens_live(doc, &live, strokes_as_written(n), self.work_left()) {
            return Some(name);
        }
        self.copy_draws = draws;
        self.definitions_rollback(mark);
        None
    }

    /// Path or compound path `orig` with its points and the lengths of its strokes as the file holds them.
    fn path_as_written(&self, orig: &Node) -> Node {
        let mut live = orig.clone();
        lines_as_written(&mut live);
        outline_as_written(&mut live, self.to_art);
        live
    }

    /// [`Self::check_left`] for `orig`, a [`shaped_image`] of image object `shown`: the reader's
    /// checks it takes ([`checks_of`]) and its comparisons with pages ([`Self::image_pages`]) are left
    /// for it, and the data has room for the objects and the images of its drawn look `n`
    /// ([`look_size`]), one for each copy a Transform makes or the pieces of each ([`warped_copies`]),
    /// and for the image itself.
    /// Without that room it is written as its drawn look, where what doesn't fit is left out as in
    /// other art. So is one in a graph written as a graph.
    fn shape_check_left(&mut self, n: &Node, orig: &Node, shown: &ImageObject) -> bool {
        if !self.image_effects.shapes() || (self.in_graph && self.hidden == 0) {
            self.crowded_member(orig, shown, self.images_crowded.shapes);
            return false;
        }
        let Some((objects, images)) = look_size(n) else { return false };
        let effects = &orig.appearance.effects;
        // A placed file has its preview whole in each piece.
        let pieces = effects.iter().any(|e| e.visible && e.id.starts_with("warp.")) && !self.image_placed(shown);
        let copies = if pieces { warped_copies(orig) } else { images.saturating_add(1) };
        if !self.has_room(objects.saturating_add(2)) {
            self.crowded_member(orig, shown, true);
            return false;
        }
        let Some(bytes) = self.style_image_bytes(orig, shown) else { return false };
        if self.payload_bytes.saturating_add(bytes.saturating_mul(copies)) > super::images::max_image_data() {
            return false;
        }
        let map_changes = effects.iter().any(warp_map_changes);
        if self.checks_left >= checks_of(orig) && !map_changes && self.image_pages_left(orig) {
            return true;
        }
        self.drawn_warps += usize::from(!map_changes);
        self.warn(if map_changes { EARLIER_WARPS } else { WARPED_IMAGES });
        false
    }

    /// Image `orig` with live effects (`shown` its image object) isn't written with an art style, for
    /// the object limit when it is `crowded`. As a member of a group being written with one, it costs
    /// the group its own effects ([`Self::member_lost`]), which has the limit's warning, as where the
    /// group's other members have no room. An image that is no member loses its effects alone, which
    /// has the warning about effects ([`Self::effects`]). One that never has a style costs the group its
    /// effects at any limit.
    fn crowded_member(&mut self, orig: &Node, shown: &ImageObject, crowded: bool) {
        if crowded && self.at_group() && self.style_image_bytes(orig, shown).is_some() {
            self.warn_of_limit();
        }
    }

    /// What is left of the reader's checks of Transform's copies ([`crate::import::CopyChecks`]) once
    /// `orig`, which isn't type (the reader checks none of type's copies) and has a style the reader
    /// reads, is written with it. `None` when its copies don't fit, or the reader would keep its
    /// drawn look because its last copy doesn't show ([`crate::import::last_copy_shows`]; so too once
    /// drawing objects to see that has taken [`Self::copy_draws`], or [`Self::work_left`], which warns):
    /// it is written as its drawn look, with a warning for a path ([`Self::lost_path_effects`]), and its
    /// link to a graphic style counts as left out ([`STYLE_LINKS`]). An image takes none of them: the reader counts it with the envelopes
    /// ([`Self::shape_check_left`]), and its copies are compared with its drawn look before
    /// ([`draws_as_look`]).
    fn copies_after(&mut self, orig: &Node) -> Option<crate::import::CopyChecks> {
        if matches!(orig.kind, NodeKind::Image(_)) || crate::import::transform_copies(&orig.appearance) == 0 {
            return Some(self.copies_left);
        }
        // The number of aligned dashes depends on the lengths written, and the reader compares an
        // object with such dashes without its opacity mask too.
        let mut drawn = Cow::Borrowed(orig);
        if crate::import::aligns_dashes(&orig.appearance) {
            drawn = Cow::Owned(self.path_as_written(orig));
            if orig.extras().mask.is_some() {
                drawn.to_mut().extras_mut().mask = None;
            }
        }
        let checks = self.copies_left.after_written(&drawn).zip(self.copy_draws.after_written(&drawn));
        let doc = self.doc;
        let mut shown = None;
        if let Some((left, draws)) = checks {
            self.copy_draws = draws;
            let Some(shows) = crate::import::last_copy_shows(&drawn, doc, self.work_left()) else {
                self.warn(COPY_WORK);
                return None;
            };
            shown = shows.then_some(left);
        }
        if shown.is_none() && self.canvas_scale == 1.0 {
            self.lost_path_effects(orig);
        }
        shown
    }

    /// Writes object `n` (as baking left it; `orig` before baking) with an art style, when there is
    /// one that the reader reads as its appearance ([`Self::object_style`], [`Self::dashed_style`])
    /// with its copies ([`Self::copies_after`]). False, writing nothing, when there isn't, or the
    /// definitions of the symbols in an image's opacity mask leave too few of the reader's checks for
    /// the image, with a warning ([`Self::check_left`]), or those of an object with dashes aligned to
    /// corners leave none for its dashes, or the type's look or stub is cut short at the object limit
    /// ([`Styling::Cut`]); another object cut short so is written here without the style
    /// ([`Self::without_style`]), and a frame of a thread is left out. The look of a group with
    /// Pathfinder effects is its [`pieces`]. Type is written with a style on the layers (in a group being
    /// written with an art style too, unless its style is compared, [`compared_member`]), in a symbol's
    /// own art ([`Self::in_symbols_own_art`]) and, outside threads, where [`Self::keeps_type_styles`]
    /// tells, but not in opacity masks. A style that is compared with the drawn look
    /// ([`Self::type_style_reads`]) is written only on the layers of a canvas at its own size, and a plain
    /// one ([`plain_type_style`]) in the other places. Type has a style only when the text document
    /// holds its story ([`Self::styled_type`]), which is taken out again, with the room its paints took,
    /// when it isn't written with a style, or that of its thread ([`Self::styled_frame`]; in such a group,
    /// a frame of a thread has no style of its own). A style is looked for once outside such a group: the
    /// outlines the type is written as without one have its id. Type written with a Free Distort that
    /// would draw another outline once reopened ([`distorts_apart`]) warns ([`TYPE_DISTORTS`]). Type that
    /// baking made into its outlines warns here when it is written as them. A symbol instance is written so
    /// only when it is written as an instance ([`Self::styled_instance`]), and a gradient mesh, blend or
    /// envelope only when it is written live ([`Self::with_live_style`]). [`Self::group_held`] tells where
    /// a group has a style for what it holds. Other objects of a graph
    /// written as a graph have no style either, outside its opacity masks' art. A path or compound path
    /// with a Warp, or an effect on a fill or stroke ([`loses_warp`]), has one only where the reader keeps
    /// it live ([`Self::path_reads`]) with a check, taken before those symbols take theirs, and warns when
    /// it is written without.
    pub(in crate::ai_editing) fn with_style(&mut self, n: &Node, orig: &Node) -> bool {
        let NodeKind::Text(t) = &orig.kind else { return self.with_object_style(n, orig) };
        // In a group that is written again without its style, the type is looked at again.
        let at_group = self.at_group();
        let on_layers = at_group || (self.hidden == 0 && self.nest == 0 && !self.in_symbol && !self.in_graph);
        if on_layers && let Some(thread) = self.thread_of(orig.id) {
            // [`Self::text`] writes a frame in such a group, whose thread has no style of its own there.
            return !at_group && self.styled_frame(n, orig, t, thread);
        }
        if !at_group {
            self.styled.remove(&orig.id);
        }
        let mut name = None;
        let lent = self.keeps_type_styles() && self.thread_of(orig.id).is_none();
        let placed = on_layers || self.in_symbols_own_art() || lent;
        if placed && !(at_group && compared_member(orig)) && self.type_style_held(orig, on_layers) {
            // Type that baking leaves with an appearance of its own takes two objects at least, as type
            // with a style and as outlines: without room for them it is left out before it is laid out.
            // A copy of art that holds it keeps what fits, as it does when outlines have no room.
            if lent && !self.has_room(2) && !self.plain_type(n) {
                return !self.take_objects(2);
            }
            #[cfg(test)]
            TYPE_STYLES_TRIED.set(TYPE_STYLES_TRIED.get() + 1);
            // As for the objects above.
            self.define_mask_symbols(orig);
            let (before, definitions) = (self.texts.written(), self.typed_definitions);
            let aligned = crate::import::aligns_dashes(&orig.appearance);
            let typed = if aligned && !self.may_compare_dashes(orig) { None } else { self.styled_type(orig.id, t) };
            // Patterns are defined, and the art of Art brushes written, for the style only with room for
            // the objects it is written on beside them, which [`Self::styled_object`] counts.
            let defines = orig.appearance.items.iter().any(|i| matches!(i.paint(), Paint::Pattern { .. })) || !self.art_brushes(orig).is_empty();
            let own = if defines && typed.is_some() { 1 + texts::stub_objects(t) } else { 0 };
            if !self.has_room(own) {
                self.texts_back(before, definitions);
                self.leave_out(false);
                return true;
            }
            // The art of its brushes stays written whatever the type is written as, as the Brushes panel
            // holds it: it isn't among the definitions taken back below.
            let reads = typed.is_some() && self.warp_reads(n, orig) && self.art_reads(n, orig) && self.brush_art_beside(orig, own);
            let (patterns, mark, warned) = (self.definitions_mark(), self.style_mark(), self.warnings.len());
            name = if reads { self.style_beside(n, orig, own) } else { None };
            let defined = self.definition_objects;
            let told = self.warnings.get(warned..).unwrap_or_default().to_vec();
            // Its check is taken before images with a Warp in its opacity mask take theirs.
            let check = usize::from(name.is_some() && crate::import::warps(&orig.appearance));
            self.checks_left = self.checks_left.saturating_sub(check);
            // Dashes are compared once there is a style to write them with: a save makes only so many
            // comparisons.
            let styling = match (&name, &typed) {
                (Some(name), Some(typed)) if !aligned || self.dashes_read(n, orig, &typed.text) => {
                    // Taken first: the type's opacity mask, written with it, may hold paths that take more.
                    self.dash_checks_left -= usize::from(aligned);
                    let charges = self.charges();
                    let styling = self.styled_object(n, orig, name, Some(typed), self.copies_left, None);
                    if styling == Styling::Cut && self.has_own_stroke(orig.id) {
                        // [`Self::text`] writes the stroke on the characters, which may fit: the definition or
                        // envelope that holds the type isn't short of art.
                        self.forget_left_out(charges);
                    }
                    self.dash_checks_left += usize::from(aligned && styling != Styling::Written);
                    Some(styling)
                }
                _ => None,
            };
            self.note_definition_type(orig.id, styling == Some(Styling::Written));
            if styling == Some(Styling::Written) {
                if distorts_apart(&orig.appearance) {
                    self.warn(TYPE_DISTORTS);
                }
                if let Some(save) = self.warped_type.as_mut().filter(|_| check > 0) {
                    save.written();
                }
            } else {
                self.checks_left += check;
                // The stories of the type in its patterns' tiles go before its own.
                if name.is_some() {
                    self.type_style_taken_back(patterns, defined, mark, &told);
                }
                self.texts_back(before, definitions);
            }
            if matches!(styling, None | Some(Styling::Cut)) {
                name = None;
            }
        }
        if name.is_none() && !at_group && !holds_type(n) {
            self.warn(super::TYPE);
        }
        // Without room for its objects, the type is left out, as other objects are.
        name.is_some()
    }

    /// Warns that `orig` is written as its drawn look without the effect of its own that changes
    /// geometry, when it is a path or compound path with one ([`loses_warp`], [`loses_distort`]).
    pub(super) fn lost_path_effects(&mut self, orig: &Node) {
        if loses_warp(orig) {
            self.warn(WARPED_PATHS);
        } else if loses_distort(orig) {
            self.warn(DISTORTED_PATHS);
        }
    }

    /// [`Self::with_style`] for `orig`, which isn't type.
    fn with_object_style(&mut self, n: &Node, orig: &Node) -> bool {
        // A member of a group being written with an art style has none that the reader compares. Nor has
        // a group without live effects in two such groups: each one writes the drawn look of all it
        // holds again.
        let plain_group = matches!(orig.kind, NodeKind::Group { .. }) && orig.appearance.effects.is_empty();
        if self.at_group() && (compared_member(orig) || (plain_group && self.styled_around > 1)) {
            return false;
        }
        let warped = loses_warp(orig);
        let placed = (!self.in_graph || self.hidden > 0) && self.group_held(orig);
        // On a large canvas a path with a Warp has no style ([`drawn_on_large_canvas`]), and any object
        // without one has the warning about that ([`Self::lost_large_style`]).
        let full_size = self.canvas_scale == 1.0;
        let live_kind = matches!(orig.kind, NodeKind::Mesh(_) | NodeKind::Blend { .. } | NodeKind::Envelope { .. });
        if placed && !live_kind && !self.mask_pages_left(orig) {
            if warped && full_size {
                self.warn(WARPED_PATHS);
            }
            return false;
        }
        let reads = placed && (!warped || (full_size && self.path_reads(n, orig)));
        if reads && live_kind {
            return self.with_live_style(n, orig);
        }
        let (mark, warned) = (self.style_mark(), self.warnings.len());
        let charges = mark.charges;
        let instance = matches!(orig.kind, NodeKind::SymbolInstance { .. });
        let around = self.around_look(n, orig);
        let aligned = crate::import::aligns_dashes(&orig.appearance);
        let fitted = self.outlines_fit.get(&orig.id).copied();
        let name = match &orig.kind {
            _ if !reads => None,
            _ if aligned => self.dashed_style(n, orig),
            NodeKind::SymbolInstance { symbol, xf } => {
                let copied = std::mem::replace(&mut self.copied, around);
                let name = self.styled_instance(n, orig, symbol, *xf);
                self.copied = copied;
                name
            }
            _ => self.object_style(n, orig),
        };
        let Some(name) = name else {
            self.instance_texts_unused(charges);
            // [`OUTLINE_WORK`] tells of a path whose effects don't fit.
            if full_size && (warped || !self.outlines_fit.get(&orig.id).is_some_and(Option::is_none)) {
                self.lost_path_effects(orig);
            }
            return false;
        };
        let told = self.warnings.get(warned..).unwrap_or_default().to_vec();
        // A path's check is taken before the symbols and the objects with a Warp in its opacity mask take
        // theirs. With none left it takes none, and gives none back.
        let check = usize::from(compared_path(orig)).min(self.checks_left);
        self.checks_left -= check;
        let shares = self.warped_type.as_mut().filter(|_| check > 0).map(crate::import::WarpedTypeSave::path_written);
        let defined = self.definition_objects;
        self.define_masks_of(orig);
        // Without its style, a group whose symbols took room may still fit, as an instance may.
        let alone = instance || (matches!(orig.kind, NodeKind::Group { .. }) && self.definition_objects != defined);
        // An image with Transforms, checked before them, needs what they left.
        let unchecked = (shaped_image(orig) && self.checks_left < checks_of(orig)) || (compared_path(orig) && check == 0);
        // So does an object with dashes aligned to corners.
        let undashed = aligned && self.dash_checks_left == 0;
        // An object in an opacity mask takes comparisons with pages of those left for masks.
        let room = if unchecked || undashed {
            let start = *self.work_left();
            self.work_back(orig.id, fitted, start);
            None
        } else {
            self.style_room(orig, orig, fitted)
        };
        let Some(room) = room else {
            self.path_check_back(check, shares);
            self.style_taken_back(mark, &told);
            self.instance_texts_unused(charges);
            if instance {
                // The instance written without a style prepares its entries again.
                self.instance_entries = None;
            }
            if warped {
                self.warn(WARPED_PATHS);
            } else if unchecked {
                self.drawn_warps += 1;
                self.warn(WARPED_IMAGES);
            }
            return false;
        };
        // Taken first: the object's opacity mask, written with it, may hold objects that take more.
        self.dash_checks_left -= usize::from(aligned);
        let start = self.charges();
        let mut styling = self.styled_object(n, orig, &name, None, room.copies_left, None);
        if styling != Styling::Written {
            self.path_check_back(check, shares);
            self.dash_checks_left += usize::from(aligned);
            self.style_room_back(orig.id, fitted, &room);
            self.style_taken_back(mark, &told);
            self.instance_texts_unused(charges);
        }
        if alone && styling == Styling::NoRoom {
            self.forget_left_out(start);
            styling = Styling::Cut;
        }
        if styling == Styling::Cut {
            if instance {
                // The instance written without a style prepares its entries again.
                self.instance_entries = None;
            }
            self.lost_path_effects(orig);
            // The art baking made of an instance is counted as a copy again there.
            let copied = std::mem::replace(&mut self.copied, around);
            self.without_style(n, orig);
            self.copied = copied;
        }
        true
    }

    /// May `orig` have an art style here as far as the live art and the type in it go, when it is a
    /// group? A blend or envelope isn't written live in an opacity mask's art, nor an instance in a
    /// symbol's art, and a group's type is written as type on the layers only, so a group holding one
    /// elsewhere has no style. Nor has one with some of a thread's frames ([`Self::splits_thread`]). The
    /// group around a member was looked at with all that the member holds ([`Self::at_group`]).
    fn group_held(&mut self, orig: &Node) -> bool {
        if !matches!(orig.kind, NodeKind::Group { .. }) {
            return true;
        }
        let hidden_live = |n: &Node| matches!(n.kind, NodeKind::Blend { .. } | NodeKind::Envelope { .. });
        let on_layers = self.hidden == 0 && self.nest == 0 && !self.in_symbol;
        let held = !(self.in_symbol && holds(orig, is_instance))
            && (self.at_group()
                || (!(self.hidden > 0 && holds(orig, hidden_live)) && (on_layers || !holds(orig, is_type)) && !self.splits_thread(orig)));
        #[cfg(test)]
        if held && (!self.in_graph || self.hidden > 0) {
            GROUP_STYLES_TRIED.set(GROUP_STYLES_TRIED.get() + 1);
        }
        held
    }

    /// Write the definitions that the opacity masks of `orig` and those in its brushes' art ask for: they
    /// stay when it is taken out again, while the stories of type in those masks go with it. They take
    /// their checks before the object does. An instance's own symbol is defined last
    /// ([`Self::define_styled`]), or already is.
    fn define_masks_of(&mut self, orig: &Node) {
        if !matches!(orig.kind, NodeKind::SymbolInstance { .. }) {
            self.define_mask_symbols(orig);
        } else if let Some(m) = &orig.extras().mask {
            // The definitions may hold instances with entries of their own.
            let entries = self.instance_entries.take();
            self.define_mask_symbols(&m.art);
            self.instance_entries = entries;
        }
    }

    /// The texts that an instance was to be written with since `c` ([`Self::instance_changes`]) take no
    /// room, but for those of the definitions written since.
    fn instance_texts_unused(&mut self, c: super::Charges) {
        self.copied_anchors = c.copied_anchors + (self.definition_copied_anchors - c.kept_copied_anchors);
    }

    /// Does group `n` hold some of the frames of a thread and not all of them? The reader leaves out a
    /// text object on `%_` lines whose story a text object on plain lines names too
    /// ([`crate::import`]'s `drop_commented_copies`), so a group's `%_` lines hold whole threads.
    fn splits_thread(&mut self, n: &Node) -> bool {
        fn type_in(n: &Node, ids: &mut HashSet<NodeId>) {
            match &n.kind {
                NodeKind::Group { children, .. } => children.iter().for_each(|c| type_in(c, ids)),
                NodeKind::Text(_) => {
                    ids.insert(n.id);
                }
                _ => {}
            }
        }
        if self.doc.text_threads.is_empty() {
            return false;
        }
        let mut ids = HashSet::new();
        type_in(n, &mut ids);
        // The thread each frame is written in, looked at once.
        let mut seen: HashSet<*const Vec<NodeId>> = HashSet::new();
        ids.iter().filter_map(|id| self.thread_of(*id)).any(|t| seen.insert(std::ptr::from_ref(t)) && !t.iter().all(|id| ids.contains(id)))
    }

    /// Write object `n` (as baking left it; `orig` before baking), whose style was taken out again
    /// ([`Styling::Cut`]), without it.
    fn without_style(&mut self, n: &Node, orig: &Node) {
        if self.at_group() {
            return self.member_without_style(n, orig);
        }
        // Its drawn look, which may hold an object with its id, has no style.
        let entry = self.styled.remove(&orig.id);
        self.node(n);
        // A styled group around the mask it is in may be cut too and write it once more, with
        // more room. Each mask deeper would double the work.
        if self.nest <= MAX_RETRY_NEST {
            self.styled.extend(entry.map(|e| (orig.id, e)));
        }
    }

    /// [`Self::without_style`] for a member of a group being written with an art style. One with live
    /// effects isn't written: the group is written again without its own style ([`Self::member_lost`]).
    /// Another is written without the styles of the groups in it that have no live effects either.
    /// Each group deeper would double the work if they were looked for once more here.
    fn member_without_style(&mut self, n: &Node, orig: &Node) {
        if !orig.appearance.effects.is_empty() {
            self.member_lost = true;
            return;
        }
        let mut ids = vec![orig.id];
        orig.walk(&mut |m| {
            if matches!(m.kind, NodeKind::Group { .. }) && m.appearance.effects.is_empty() {
                ids.push(m.id);
            }
        });
        let entries: Vec<_> = ids.iter().filter_map(|id| self.styled.remove_entry(id)).collect();
        self.node(n);
        if self.nest <= MAX_RETRY_NEST {
            self.styled.extend(entries);
        }
    }

    /// [`Self::with_style`] for `orig`, a gradient mesh, blend or envelope, which has a style only when
    /// it is written live ([`Self::live_art`]). Cut short at a limit, it is written without the style.
    fn with_live_style(&mut self, n: &Node, orig: &Node) -> bool {
        let (budget, gradients) = (self.blend_budget, (self.wrote_gradient_art, self.wrote_freeform));
        let Some(mut live) = self.live_art(n) else { return false };
        let (mark, warned) = (self.style_mark(), self.warnings.len());
        let mut told = vec![];
        let fitted = self.outlines_fit.get(&orig.id).copied();
        let name = if self.mask_pages_left(orig) { self.object_style(n, orig) } else { None };
        let styling = name.and_then(|name| {
            told = self.warnings.get(warned..).unwrap_or_default().to_vec();
            // As for the other objects of [`Self::with_style`].
            self.define_mask_symbols(orig);
            let room = self.style_room(orig, orig, fitted)?;
            let styling = self.styled_object(n, orig, &name, None, room.copies_left, Some(&mut live));
            if styling != Styling::Written {
                self.style_room_back(orig.id, fitted, &room);
            }
            Some(styling)
        });
        if styling == Some(Styling::Written) {
            return true;
        }
        self.style_taken_back(mark, &told);
        // Without a style, the blend takes its share again.
        self.blend_budget = budget;
        (self.wrote_gradient_art, self.wrote_freeform) = gradients;
        if styling == Some(Styling::Cut) {
            self.without_style(n, orig);
        }
        styling.is_some()
    }

    /// Whether `orig`, an instance of `symbol` placed by `xf`, is written as an instance
    /// ([`Self::live_instance`], which prepares its dictionary's entries) when it is written with an
    /// art style: outside symbols' art, where the reader keeps an instance's drawn look, with
    /// nothing but its effects that baking changes, with a style that holds them
    /// ([`Self::found_style`]), and with room for its look's group, the instance
    /// in it and the instance itself ([`STYLED_INSTANCE`]), kept before its symbol's definition is
    /// written. The definition for an instance that baking made into its art is written last
    /// ([`Self::define_styled`]). Its style's name (`n` is the instance as baking left it), or `None`.
    /// An instance that only lacks that room is written without a style, with the limit's warning;
    /// without room for any object it isn't looked at, and is left out as other objects are. A member
    /// with live effects of a group being written with an art style isn't written then
    /// ([`Self::member_lost`]), so it has the limit's warning here.
    fn styled_instance(&mut self, n: &Node, orig: &Node, symbol: &str, xf: Affine) -> Option<String> {
        if self.in_symbol || vectorcraft_effects::needs_bake(&without_effects(orig)) {
            return None;
        }
        let member = self.at_group() && !orig.appearance.effects.is_empty();
        if self.objects >= self.max_objects {
            if member {
                self.warn_of_limit();
            }
            return None;
        }
        let style = self.found_style(n, orig)?;
        let limited = |w: &Self| w.warnings.iter().any(|w| w == super::OBJECT_LIMIT);
        let warned = limited(self);
        let charges = self.charges();
        let mut kept = STYLED_INSTANCE.min(self.max_objects - self.objects);
        // Without a style, an instance that baking made into its art takes no definition, whose objects
        // would leave its art less room.
        let baked = !matches!(n.kind, NodeKind::SymbolInstance { .. });
        if baked && kept < STYLED_INSTANCE {
            // The warning is for the style that the limit costs it: none is lost where it is written as
            // its art with any room.
            if member || self.instance_with_room(orig, symbol, xf) {
                self.warn_of_limit();
            }
            return None;
        }
        let mut live = if baked {
            // The definition is written after all else of the instance ([`Self::define_styled`]).
            self.instance_with_room(orig, symbol, xf) && self.instance_changes(orig, symbol)
        } else {
            self.live_instance_beside(kept, orig, symbol, xf)
        };
        if !live && !baked && !warned && limited(self) && kept > 1 {
            // The definition may fit beside the instance alone, which tells whether the room is all
            // that the instance lacks.
            self.warnings.retain(|w| w != super::OBJECT_LIMIT);
            kept = 1;
            live = self.live_instance_beside(kept, orig, symbol, xf);
        }
        if !live {
            // A definition that doesn't fit is tried again when the instance is written without a style.
            self.forget_left_out(charges);
            return None;
        }
        if kept < STYLED_INSTANCE {
            self.forget_left_out(charges);
            // The instance written without a style prepares its entries again.
            self.instance_entries = None;
            self.warn_of_limit();
            return None;
        }
        Some(self.styles.named(style))
    }

    /// [`Self::live_instance`] with room for `kept` objects kept beside the symbol's definition.
    fn live_instance_beside(&mut self, kept: usize, orig: &Node, symbol: &str, xf: Affine) -> bool {
        self.objects += kept;
        let live = self.live_instance(orig, symbol, xf);
        self.objects -= kept;
        live
    }

    /// What gradient mesh, blend or envelope `n` is written live with, apart from its effects, which its
    /// art style holds; `None` when it is written as its art ([`Self::styled_mesh`],
    /// [`Self::live_blend`], [`Self::envelope_record`]). A blend's share of the reader's budget is
    /// taken.
    fn live_art(&mut self, n: &Node) -> Option<LiveArt> {
        match &n.kind {
            NodeKind::Mesh(m) => self.styled_mesh(n.id, m).map(LiveArt::Mesh),
            NodeKind::Blend { .. } => {
                let plain = without_effects(n);
                self.live_blend(&plain).map(|b| LiveArt::Blend(plain, Box::new(b)))
            }
            NodeKind::Envelope { .. } => {
                let plain = without_effects(n);
                self.envelope_record(&plain).map(|r| LiveArt::Envelope(plain, r))
            }
            _ => None,
        }
    }

    /// Whether the symbol of `orig`, when it is an instance, has a definition that takes the instance,
    /// written here when it isn't yet. All else of the object is written and charged by then, so a
    /// definition that doesn't fit beside it takes no room from the art written without a style.
    fn define_styled(&mut self, orig: &Node) -> bool {
        match &orig.kind {
            NodeKind::SymbolInstance { symbol, xf } => self.live_instance_defined(symbol, *xf),
            _ => true,
        }
    }

    /// How many copies of art ([`Self::copied`]) object `orig` itself is in when it is written with an
    /// art style: `n`, as baking left it, is one more when baking made it of the symbol instance
    /// `orig`, which is no part of that copy.
    fn around_look(&self, n: &Node, orig: &Node) -> u32 {
        let made = matches!(orig.kind, NodeKind::SymbolInstance { .. })
            && !matches!(n.kind, NodeKind::SymbolInstance { .. })
            && self.instances.contains(&n.id);
        self.copied.saturating_sub(u32::from(made))
    }

    /// Is the art being written that of a symbol's definition itself: not an opacity mask's in it, nor
    /// art drawn for a live object or an instance in it?
    fn in_symbols_own_art(&self) -> bool {
        self.in_symbol && self.hidden == 0 && self.nest == 1
    }

    /// Is the art being written on the layers that of the document or of a symbol whose instance is
    /// written as its art ([`Self::instance_art`]), outside graphs written as graphs, art cut to a
    /// clipping object and drawn looks, and not on a large canvas?
    pub(super) fn on_live_layers(&self) -> bool {
        let level = self.nest == 0 || self.instance_nest == Some(self.nest);
        level && self.hidden == 0 && !self.in_symbol && !self.in_graph && !self.in_look && self.clip.is_none() && self.symbols_live
    }

    /// Is the art being written that of an instance on the layers written as its symbol's art, or the
    /// contents of a live envelope outside symbols' art, whose type with a style is in
    /// [`Self::styled`] while they are written ([`Self::lend_styles`])?
    fn in_lent_art(&self) -> bool {
        let level = (self.hidden, self.nest);
        let instance = self.hidden == 0 && self.instance_nest == Some(self.nest);
        !self.in_symbol && (instance || self.contents_level.is_some_and(|contents| contents.level == level))
    }

    /// The copies the reader makes of a text object written here: one in the contents that an
    /// envelope's dictionary holds.
    fn contents_copies(&self) -> usize {
        let level = (self.hidden, self.nest);
        usize::from(self.contents_level.is_some_and(|contents| contents.level == level && contents.copied))
    }

    /// Does type that isn't on the layers themselves nor in a symbol's own art keep its art style
    /// where the art is being written: in lent art ([`Self::in_lent_art`]), and in a graph written as a
    /// graph? A graph whose records give the style of its labels has no such type
    /// ([`Self::graph_records`]).
    fn keeps_type_styles(&self) -> bool {
        let in_graph = self.in_graph && self.hidden == 0 && self.nest == 0 && !self.in_symbol;
        in_graph || self.in_lent_art()
    }

    /// Add `lent` to the objects that may be written with an art style ([`Self::styled`]). Returns what
    /// was there by the same ids, for [`Self::styles_back`].
    pub(super) fn lend_styles(&mut self, lent: StyledMap) -> LentStyles {
        lent.into_iter().map(|(id, n)| (id, self.styled.insert(id, n))).collect()
    }

    /// Take the objects of [`Self::lend_styles`] out again.
    pub(super) fn styles_back(&mut self, lent: LentStyles) {
        for (id, before) in lent {
            match before {
                Some(n) => self.styled.insert(id, n),
                None => self.styled.remove(&id),
            };
        }
    }

    /// The art `art` of the document's symbol `symbol` with the type that baking changed as it was before
    /// ([`Self::unbaked_type`]), and how many objects baking made of that type.
    pub(super) fn unbaked_art(&mut self, symbol: &str, art: &Arc<Node>) -> (Arc<Node>, u64) {
        let Some(types) = self.unbaked_type.get(symbol) else { return (art.clone(), 0) };
        if let Some(known) = self.unbaked_symbols.get(symbol) {
            return known.clone();
        }
        let mut baked = 0_u64;
        let mut unbaked = with_objects(art, &mut |n| {
            let before = types.by_id.get(&n.id)?;
            baked = baked.saturating_add(n.count() as u64);
            Some(before.clone())
        })
        .unwrap_or_else(|| art.clone());
        if !types.by_place.is_empty()
            && let Some(live) = self.live.symbols.iter().find(|s| s.name == symbol)
        {
            let all = with_live_type(&live.art, &unbaked, &mut vec![], &mut |place, _, n| {
                let before = types.by_place.get(place)?;
                baked = baked.saturating_add(n.count() as u64);
                Some(before.clone())
            });
            unbaked = all.unwrap_or(unbaked);
        }
        let made = (unbaked, baked);
        self.unbaked_symbols.insert(symbol.to_string(), made.clone());
        made
    }

    /// The art of symbol `symbol`, `art`, that instance `n`, which is written as its art, places by `xf`, with the
    /// instance's own changes and stain, and how many more objects its type may be written as. On the
    /// layers ([`Self::on_live_layers`]) it is the art before baking changed its type
    /// ([`Self::unbaked_art`]): that type is baked where the instance puts it ([`Self::placed_type`]), as
    /// the canvas draws it. An instance cut by 9-slice guides (`sliced`) can have the type in each of its
    /// nine cells. When the third value is `true`, this returns the whole art before baking
    /// ([`Self::unbaked_instance_art`]) and zero for the second value. The writer charges the objects
    /// that [`Self::baked_where_placed`] adds after baking. The art has short names for the long ones
    /// ([`Self::art_to_copy`]).
    pub(super) fn instance_source(&mut self, n: &Node, symbol: &str, art: &Arc<Node>, xf: Affine, sliced: bool) -> (Node, u64, bool) {
        let cells = if sliced { 9 } else { 1 };
        let (art, baked) = if self.on_live_layers() { self.unbaked_art(symbol, art) } else { (art.clone(), 0) };
        let made = match self.unbaked_instance_art(n, symbol, &art, xf, sliced) {
            Some(live) => (live, 0, true),
            None => (vectorcraft_brush::instance_art(&self.art_to_copy(&art), n), baked.saturating_mul(cells), false),
        };
        #[cfg(test)]
        super::NAMES_COPIED.with(|c| c.set(c.get() + super::copies::long_names(&made.0)));
        made
    }

    /// `art`, the art of a symbol as an instance places it, ready for [`Self::instance_art`]: when the
    /// instance is `on_layers` ([`Self::on_live_layers`]), its type is as baking leaves it there, and the
    /// type that may be written with an art style ([`styled_objects`]) comes with it, by id, as it is
    /// before baking. Type whose id other objects of the art have, as the pieces that 9-slice guides cut
    /// it into do, gets an id of its own, but for the frames of a thread, which have no style here. So does
    /// type whose characters have a stroke beside their outlines ([`Self::own_placed_strokes`]).
    pub(super) fn placed_type(&mut self, art: Node, on_layers: bool) -> (Arc<Node>, StyledMap) {
        let art = Arc::new(art);
        if !on_layers || !holds_type(&art) {
            return (art, StyledMap::new());
        }
        let times = id_counts(&art);
        let shared = |id: NodeId| times.get(&id).is_some_and(|t| *t > 1);
        // The ids that the pieces had, by their own.
        let mut from = HashMap::new();
        let art = with_objects(&art, &mut |n| {
            if !is_type(n) || !shared(n.id) || !candidate(n, false) || self.thread_of(n.id).is_some() {
                return None;
            }
            let mut own = (**n).clone();
            own.id = self.scratch_doc().alloc_id();
            from.insert(own.id, n.id);
            Some(Arc::new(own))
        })
        .unwrap_or(art);
        let art = self.own_placed_strokes(&art, &mut from).unwrap_or(art);
        let mut lent = styled_in(std::slice::from_ref(&art), is_type, false);
        lent.retain(|id, _| !shared(*id));
        let baked = with_objects(&art, &mut |n| {
            if !is_type(n) || !vectorcraft_effects::needs_bake(n) {
                return None;
            }
            // Random effects draw by the id that the type has in the symbol.
            let mut source = (**n).clone();
            source.id = from.get(&n.id).copied().unwrap_or(n.id);
            let Some(mut baked) = self.baked_type(&source) else {
                lent.remove(&n.id);
                return None;
            };
            change_id(&mut baked, source.id, n.id);
            let baked = Arc::new(baked);
            // No style holds a color adjustment. Type that baking only recolors keeps its style in its
            // new colors.
            if vectorcraft_effects::has_adjustment(n) && is_type(&baked) && lent.remove(&n.id).is_some() {
                lent.extend(styled_copies(std::slice::from_ref(&baked)));
            }
            Some(baked)
        });
        (baked.unwrap_or(art), lent)
    }

    /// `art`, a symbol's art that [`Self::placed_type`] makes ready, with the stroke that the characters of
    /// type have beside their outlines as a stroke of the object's own ([`texts::with_own_stroke`]), at the
    /// weight that the instance draws it. Such type gets an id of its own, noted in
    /// [`Self::placed_strokes`] and in `from` with the id it had in the symbol. `None` when there is none.
    fn own_placed_strokes(&mut self, art: &Arc<Node>, from: &mut HashMap<NodeId, NodeId>) -> Option<Arc<Node>> {
        let (art, ids) = texts::own_strokes_in(std::slice::from_ref(art), &mut |n| {
            if self.thread_of(n.id).is_some() {
                return None;
            }
            let mut own = texts::with_own_stroke(n)?;
            own.id = self.scratch_doc().alloc_id();
            let before = from.get(&n.id).copied().unwrap_or(n.id);
            from.insert(own.id, before);
            Some(own)
        })?;
        self.placed_strokes.extend(ids);
        art.into_iter().next()
    }

    /// `root`, the art of the symbol being defined, with the stroke that the characters of type have beside
    /// their outlines as a stroke of the object's own ([`texts::with_own_stroke`]), which that type's art
    /// style holds: it is among [`Self::styled`] and [`Self::own_strokes`] then. Type that baking changes
    /// and type whose id another object of the art has are left as they are, and so is all of it in a symbol
    /// with 9-slice guides (`sliced`) when the art would have another box with its strokes, which the file
    /// measures the guides from. `None` when there is none.
    pub(super) fn own_symbol_strokes(&mut self, root: &Node, sliced: bool) -> Option<Arc<Node>> {
        if !holds_type(root) {
            return None;
        }
        let root = [Arc::new(root.clone())];
        let times = id_counts_with_masks(&root);
        let mut styled = vec![];
        let (art, ids) = texts::own_strokes_in(&root, &mut |n| {
            // The type before baking, whose opacity mask is baked for its style.
            let orig = self.styled.get(&n.id).map_or(n, Arc::as_ref);
            if times.get(&n.id) != Some(&1) || !is_type(orig) || vectorcraft_effects::needs_bake(orig) {
                return None;
            }
            let own = texts::with_own_stroke(n)?;
            styled.push((n.id, Arc::new(texts::with_own_stroke(orig)?)));
            Some(own)
        })?;
        if sliced {
            let boxes = self.doc.symbol_boxes();
            let drawn = |art: &[Arc<Node>]| art.first().and_then(|n| n.visual_bounds_with(&boxes));
            if drawn(&root) != drawn(&art) {
                return None;
            }
        }
        self.styled.extend(styled.into_iter().filter(|(id, _)| ids.contains(id)));
        self.own_strokes = ids;
        art.into_iter().next()
    }

    /// Is `id` that of type whose characters' stroke is a stroke of the object's own where the art is being
    /// written: on the layers, in the art of the symbol being defined, in an envelope's contents
    /// ([`Self::own_strokes`]) or in an instance written as its art ([`Self::placed_strokes`])? Other art
    /// can have objects with the ids of the first three.
    pub(super) fn has_own_stroke(&self, id: NodeId) -> bool {
        let on_layers = self.drawn == 0 && !self.in_symbol && self.defining.is_empty();
        let in_contents = self.contents_level.is_some_and(|contents| contents.level == (self.hidden, self.nest));
        let placed = on_layers || in_contents || self.in_symbols_own_art();
        self.placed_strokes.contains(&id) || (placed && self.own_strokes.contains(&id))
    }

    /// Type `n` as [`Self::text`] writes it without an art style, when that isn't as it is: with the stroke
    /// moved from its characters on them again ([`Self::has_own_stroke`]).
    pub(super) fn on_characters(&self, n: &Node) -> Option<Node> {
        if self.has_own_stroke(n.id) { texts::with_character_stroke(n) } else { None }
    }

    /// Is type `n` without fills, strokes and effects of its own when it is written without an art style
    /// ([`texts::plain`])?
    fn plain_type(&self, n: &Node) -> bool {
        texts::plain(self.on_characters(n).as_ref().unwrap_or(n))
    }

    /// The type of the symbol being defined was `written` with an art style as object `id`, when it is
    /// type of its own in the symbol's art ([`Self::in_symbols_own_art`]).
    fn note_definition_type(&mut self, id: NodeId, written: bool) {
        if written && self.in_symbols_own_art() {
            self.definition_type.insert(id);
        }
    }

    /// Symbol `symbol` of art `art` is defined with the objects `typed` written as type with an art
    /// style. Those whose id another object of the art has too are left out.
    pub(super) fn keep_definition_type(&mut self, symbol: &str, art: &Arc<Node>, mut typed: HashSet<NodeId>) {
        if typed.is_empty() {
            return;
        }
        let times = id_counts(&self.unbaked_art(symbol, art).0);
        typed.retain(|id| times.get(id) == Some(&1));
        self.symbol_type.insert(symbol.to_string(), typed);
    }

    /// Write `art`, the art of a symbol as an instance places it, one level deeper than the instance:
    /// when the instance is `on_layers` ([`Self::on_live_layers`]), its type in `lent` keeps its art
    /// styles ([`Self::placed_type`]).
    pub(super) fn instance_art(&mut self, art: &Node, lent: StyledMap, on_layers: bool) {
        let lent = self.lend_styles(lent);
        let around = std::mem::replace(&mut self.instance_nest, on_layers.then_some(self.nest));
        self.node(art);
        self.instance_nest = around;
        self.styles_back(lent);
    }

    /// Write `n` as type with its art style ([`Self::with_style`]) when it is type of its own in the art
    /// of the symbol being defined ([`Self::in_symbols_own_art`]) and is among the
    /// [`styled_definitions`], or type in lent art ([`Self::in_lent_art`]). False, writing nothing, when
    /// it isn't, or has no style. A symbol's art is no part of the graph that may first place it.
    pub(super) fn styled_symbol_type(&mut self, n: &Node) -> bool {
        if !self.in_symbols_own_art() && !self.in_lent_art() {
            return false;
        }
        let orig = self.styled.get(&n.id).filter(|orig| is_type(orig)).cloned();
        orig.is_some_and(|orig| self.with_style(n, &orig))
    }

    /// Write the art `root` of the symbol being defined in the group its definition holds, up to
    /// that group's end: `wrap` tells that it is written in one. So is type whose drawn look is a group,
    /// when it has an art style. False, writing nothing, for a group that is the definition's own.
    pub(super) fn wrapped_symbol_art(&mut self, root: &Node, wrap: bool) -> bool {
        let start = self.body.len();
        self.line("u");
        if wrap {
            self.node(root);
        } else if !self.styled_symbol_type(root) {
            self.body.truncate(start);
            return false;
        }
        true
    }

    /// What an object's style takes beside its text, for [`Self::style_taken_back`].
    fn style_mark(&self) -> StyleMark {
        StyleMark { charges: self.charges(), gradients: self.gradient_mark(), definitions: self.definition_objects }
    }

    /// A path isn't written with its style: the `check` it took and its `shares` of the comparisons with
    /// drawn looks go back.
    fn path_check_back(&mut self, check: usize, shares: Option<crate::import::PathShares>) {
        self.checks_left += check;
        if let Some((save, shares)) = self.warped_type.as_mut().zip(shares) {
            save.path_taken_back(shares);
        }
    }

    /// An object isn't written with the style found since `mark`: the comparisons for its own brush,
    /// its gradient definitions and its warnings, `told`, go too. Both stay when a definition has been
    /// written since: it stays in the file, may use the gradients and may be what the warnings are
    /// about, as in [`Self::hold_gradients`].
    fn style_taken_back(&mut self, mark: StyleMark, told: &[String]) {
        self.compare_back(mark.charges);
        if self.definition_objects == mark.definitions {
            self.gradient_rollback(mark.gradients);
            self.warnings.retain(|w| !told.contains(w));
        }
    }

    /// [`Self::style_taken_back`] for type, whose style may have defined patterns since `patterns`,
    /// with [`Self::definition_objects`] at `defined` once it was found. Those go too, and what is
    /// written in the type's place defines those it paints with, unless a definition has been written
    /// since, which may use them.
    fn type_style_taken_back(&mut self, patterns: DefinitionsMark, defined: usize, mark: StyleMark, told: &[String]) {
        if self.definition_objects != defined || !self.patterns_since(&patterns) {
            self.style_taken_back(mark, told);
            return;
        }
        self.definitions_back(patterns);
        self.warnings.retain(|w| !told.contains(w));
    }

    /// [`Self::object_style`], which defines its patterns only within the room that `own` more objects,
    /// those the type is written on, leave. They aren't counted here.
    fn style_beside(&mut self, n: &Node, orig: &Node, own: usize) -> Option<String> {
        self.objects += own;
        let name = self.object_style(n, orig);
        self.objects -= own;
        name
    }

    /// [`Self::brush_art_held`], which writes the brushes' art only within the room that `own` more
    /// objects leave, as [`Self::style_beside`] defines patterns.
    fn brush_art_beside(&mut self, orig: &Node, own: usize) -> bool {
        self.objects += own;
        let held = self.brush_art_held(orig);
        self.objects -= own;
        held
    }

    /// [`Self::with_style`] for `orig`, type `t` on the layers and a frame of `thread`: written with
    /// the style [`Self::plan_thread`] found for it, its text object naming its own frame of the
    /// thread's one story. Room for its drawn look's group and its text object is kept before the
    /// thread's story is written; without room, for them or for all of its look, the frame is left
    /// out and defines no pattern, and the story written for it is taken out again: the thread is
    /// looked at for the next frame, [`MAX_TRIES`] times at most. When the tiles of its patterns have no
    /// room, or leave none for its look, the frame is written without its fills, strokes and effects
    /// ([`Self::bare_frame`]). False when the frame
    /// has no style: its thread is written as its outlines, or it has nothing to draw but its
    /// characters and [`Self::text`] writes it, without a style for effects that are all hidden where its
    /// look doesn't fit. A Free Distort warns as in [`Self::with_style`].
    fn styled_frame(&mut self, n: &Node, orig: &Node, t: &TextObject, thread: &[NodeId]) -> bool {
        // As for the objects of [`Self::with_style`].
        self.define_mask_symbols(orig);
        let stub = texts::stub_objects(t);
        // A frame that shows only its characters is written without its style where only its text
        // object fits.
        let bare = texts::plain(orig) && !painted_type(orig);
        let look = !bare || self.has_room(1 + stub);
        let own = stub + usize::from(look);
        if !self.take_objects(own) {
            return true;
        }
        let first = self.texts.thread_held(thread).is_none();
        let (before, definitions) = (self.texts.written(), self.typed_definitions);
        let given_up = first && !bare && self.texts.times_cut(thread) >= MAX_TRIES;
        let placed = if given_up { None } else { self.placed_in_thread(thread, orig.id) };
        // [`Self::styled_object`] and [`Self::text`] count them again.
        self.objects -= own;
        self.painted -= own;
        if given_up {
            self.leave_out(false);
            return true;
        }
        let entry = self.styled.remove(&orig.id);
        let Some(((story, frame), lost)) = placed else {
            if !holds_type(n) {
                self.warn(super::TYPE);
            }
            return false;
        };
        if lost {
            self.warn(texts::TYPE_ATTRIBUTES);
        }
        let Some(style) = self.styles.frames.remove(&orig.id).filter(|_| look) else { return false };
        let (patterns, mark, warned) = (self.definitions_mark(), self.style_mark(), self.warnings.len());
        let name = match style {
            FrameStyle::Found { name, gradients, warnings } => {
                self.use_gradients(&gradients);
                for warning in &warnings {
                    self.warn(warning);
                }
                name
            }
            FrameStyle::WithFrame => {
                let Some(name) = self.style_beside(self.doc.node(orig.id).unwrap_or(orig), orig, own) else {
                    // The tiles fitted when the thread was planned: the objects written since took
                    // their room.
                    self.bare_frame(orig);
                    return true;
                };
                name
            }
        };
        let told = self.warnings.get(warned..).unwrap_or_default().to_vec();
        let defined = self.definition_objects;
        let typed = StyledType { text: Cow::Borrowed(t), fitted: t.dynamic_text, story, frame };
        let tiled = self.patterns_since(&patterns);
        let styling = self.styled_object(n, orig, &name, Some(&typed), self.copies_left, None);
        if styling != Styling::Written {
            self.type_style_taken_back(patterns, defined, mark, &told);
        }
        if styling == Styling::Cut && tiled && self.has_room(texts::stub_objects(t)) {
            // The tiles written for the frame left no room for the rest of it.
            self.bare_frame(orig);
            return true;
        }
        if styling == Styling::Cut {
            if bare {
                return false;
            }
            // Nothing is written in its place.
            self.leave_out(false);
        }
        if styling != Styling::Written {
            // The thread may be looked at again, as the frame was before baking.
            self.styled.extend(entry.map(|e| (orig.id, e)));
            if first && self.typed_definitions == definitions {
                self.texts.thread_back(thread, before);
            }
        } else if distorts_apart(&orig.appearance) {
            self.warn(TYPE_DISTORTS);
        }
        true
    }

    /// Write `orig`, a frame whose thread is written as one story, without its fills, strokes and
    /// effects, with the warning, as the tiles of its patterns have no room. The thread's story holds
    /// the frame's text, which its outlines would repeat. No object is left out.
    fn bare_frame(&mut self, orig: &Node) {
        self.warn_of_limit();
        self.node(&Node { appearance: Default::default(), ..orig.clone() });
    }

    /// The story and frame that `id`, a frame of `thread`, is written as, and whether the thread has
    /// attributes the text document leaves out (told once). `None` when the thread is written as
    /// its outlines: what the first of its frames written finds ([`Self::plan_thread`]) holds for
    /// all of them.
    pub(super) fn placed_in_thread(&mut self, thread: &[NodeId], id: NodeId) -> Option<((usize, usize), bool)> {
        let held = self.texts.thread_held(thread).unwrap_or_else(|| {
            let held = self.plan_thread(thread);
            self.texts.set_thread_held(thread, held);
            held
        });
        let placed = self.texts.threaded(id).filter(|_| held)?;
        Some((placed, self.texts.take_lost()))
    }

    /// Write the story of `thread` for all its frames ([`texts::TextDoc::thread`]), when every
    /// frame with fills, strokes or effects of its own has an art style that the reader reads as its
    /// appearance ([`Self::object_style`], kept in [`Styles::frames`] with its gradient definitions
    /// and warnings, which count only when the frame is written). As for type outside a thread
    /// ([`Self::styled_type`]), such a frame's text has no attributes that the text document leaves
    /// out. When the styles define or first use patterns, all of them are taken back and made again
    /// each with its frame ([`FrameStyle::WithFrame`]). A frame in a graph gets no style: the graph
    /// may be written as a graph. Nor does one in a group being written with an art style, which is
    /// written again without it when a frame has fills, strokes or effects of its own, shown or hidden
    /// ([`Self::member_lost`]). False, with no story, style or definition of a gradient or pattern of
    /// a frame's own left behind, when the thread isn't one story of type: all its frames are then
    /// written as their outlines.
    fn plan_thread(&mut self, thread: &[NodeId]) -> bool {
        let doc = self.doc;
        let at_group = self.at_group();
        // A frame that only has a link to a graphic style loses it in such a group.
        let needs_own = |n: &Arc<Node>| painted_type(n) || !n.appearance.effects.is_empty();
        if at_group && thread.iter().filter_map(|id| self.styled.get(id)).any(needs_own) {
            return false;
        }
        // On the layers (objects of opacity masks' art are in `styled` too), outside graphs.
        let on_layers = |id: NodeId| doc.ancestry(id).is_some_and(|ids| !ids.iter().filter_map(|a| doc.node(*a)).any(|a| a.extras().graph.is_some()));
        // The frames that may have a style, as they are before baking. The reader keeps the drawn look of
        // one with dashes aligned to corners, as the frames share one story.
        let frames: Vec<Arc<Node>> = thread.iter().filter(|_| !at_group).filter_map(|id| self.styled.get(id).cloned()).collect();
        // The art of their brushes stays written whatever the thread is written as, as the Brushes
        // panel holds it: it isn't taken back with the definitions below.
        let mut own: HashMap<NodeId, Arc<Node>> = HashMap::new();
        for n in frames {
            if on_layers(n.id) && !crate::import::aligns_dashes(&n.appearance) && self.type_style_held(&n, true) && self.brush_art_held(&n) {
                own.insert(n.id, n);
            }
        }
        let member = |id: &NodeId| own.get(id).map(|n| &**n).or_else(|| doc.node(*id));
        let typed: Vec<(&Node, &TextObject)> = thread.iter().filter_map(member).filter_map(|n| Some((n, type_of(n)?))).collect();
        let texts: Vec<&TextObject> = typed.iter().map(|(_, t)| *t).collect();
        // A thread that isn't written as its story leaves the room for the paints of type to other type.
        let paint_bytes = self.texts.paint_bytes;
        let Some(held) = self.held_texts(&texts) else {
            self.texts.paint_bytes = paint_bytes;
            return false;
        };
        // The frames whose gradients had to be placed, as they are written.
        let placed: HashMap<NodeId, Node> = typed
            .iter()
            .zip(held)
            .filter_map(|((n, _), t)| match t {
                Cow::Owned(t) => Some((n.id, with_type(n, t))),
                Cow::Borrowed(_) => None,
            })
            .collect();
        // The reader lays out the story to compare the frames with an Art brush.
        let flowed = own.values().any(|n| crate::import::art_strokes(&n.appearance, |name| self.art_brush(name)).is_some_and(|s| !s.is_empty()));
        let flow_left = if flowed { crate::import::flow_left(self.flow_left, &texts) } else { Some(self.flow_left) };
        let Some(flow_left) = flow_left else {
            self.texts.paint_bytes = paint_bytes;
            return false;
        };
        let mut mark = self.definitions_mark();
        let mut styled = HashMap::new();
        for orig in thread.iter().filter_map(|id| own.get(id)) {
            #[cfg(test)]
            TYPE_STYLES_TRIED.set(TYPE_STYLES_TRIED.get() + 1);
            let baked = doc.node(orig.id).unwrap_or(orig);
            let before = self.definitions_mark();
            if type_of(placed.get(&orig.id).unwrap_or(orig)).is_some_and(|t| !self.texts.loses_in_story(t))
                && self.art_reads(baked, orig)
                && let Some(name) = self.object_style(baked, orig)
            {
                let (gradients, warnings) = self.hold_gradients(&before);
                styled.insert(orig.id, FrameStyle::Found { name, gradients, warnings });
            }
        }
        if self.patterns_since(&mark) && doc.patterns.len() <= crate::import::MAX_PATTERNS {
            // A tile is written, and its objects counted, only with a frame that paints with it. In a
            // document of more patterns than the reader reads, the definitions made here keep their
            // places among those it reads. The stories of the tiles' type go before the thread has its own.
            self.definitions_rollback(mark);
            mark = self.definitions_mark();
            styled.values_mut().for_each(|style| *style = FrameStyle::WithFrame);
        }
        // A frame without a style is written as baking left it, with its gradients placed. Where baking
        // changed the type of such a frame, its gradients have no place, and the thread is outlines.
        let left: HashMap<NodeId, Node> = own
            .keys()
            .filter(|id| !styled.contains_key(id))
            .filter_map(|id| {
                let n = doc.node(*id)?;
                let same = type_of(n) == own.get(id).and_then(|o| type_of(o));
                Some((*id, with_type(n, type_of(placed.get(id).filter(|_| same)?)?.clone())))
            })
            .collect();
        let unplaced = |id: &NodeId| !left.contains_key(id) && doc.node(*id).and_then(type_of).is_some_and(texts::graded);
        let ok = !own.keys().any(|id| !styled.contains_key(id) && unplaced(id));
        let members = thread
            .iter()
            .map(|id| {
                if styled.contains_key(id) || !own.contains_key(id) {
                    placed.get(id).or_else(|| member(id))
                } else {
                    left.get(id).or_else(|| doc.node(*id))
                }
            })
            .collect();
        let writable = |id| !super::cut_to_clipping_object(doc, id);
        if !ok || !self.texts.thread(thread, members, &styled, self.canvas, &writable, &self.wraps_held) {
            self.definitions_rollback(mark);
            self.texts.paint_bytes = paint_bytes;
            return false;
        }
        self.styles.frames.extend(styled);
        self.flow_left = flow_left;
        true
    }

    /// The story of type `t` of object `id`, which is in no thread, added to the text document for
    /// the type to be written with an art style: type which the text document holds
    /// ([`texts::holds_type`]) with all its characters' patterns and gradients
    /// ([`Self::held_texts`]) and all its attributes ([`texts::TYPE_ATTRIBUTES`]): those left out (a
    /// list, a painted frame, tab stops the text document has no room for) show in the drawn look, which the reader replaces with
    /// the type. Dynamic Text is written as the sizes its layout draws the type at, and area type's as
    /// its word spacing too.
    fn styled_type<'t>(&mut self, id: NodeId, t: &'t TextObject) -> Option<StyledType<'t>> {
        let text = if t.dynamic_text { vectorcraft_text::drawn(t) } else { Cow::Borrowed(t) };
        if !texts::holds_type(&text, self.wraps_held.contains(&id)) {
            return None;
        }
        let placed = match self.held_texts(&[&*text])?.into_iter().next()? {
            Cow::Owned(t) => Some(t),
            Cow::Borrowed(_) => None,
        };
        let text = placed.map_or(text, Cow::Owned);
        let before = self.texts.written();
        let story = self.texts.add(&text, self.canvas)?;
        if self.texts.take_lost() || self.texts.loses(&text) {
            return None;
        }
        // A type object written later doesn't take them for its room either.
        self.texts.keep_options(story, before);
        Some(StyledType { text, fitted: t.dynamic_text, story, frame: 0 })
    }

    /// May object `n` (as baking left it; `orig` before baking), with no room for its look's group and
    /// itself, fit without its style: a stack with a gradient fill ([`graded_stack`]), a path with a stroke
    /// inside or outside it or of varying width ([`sided_path`]), a group that holds type, type with the
    /// stroke of its characters ([`Writer::has_own_stroke`]), or an object other than type whose drawn look
    /// fits whole ([`room_after`])?
    fn may_fit_unstyled(&self, n: &Node, orig: &Node, typed: bool) -> bool {
        let typed_group = matches!(orig.kind, NodeKind::Group { .. }) && holds_type(orig);
        let own_stroke = self.has_own_stroke(orig.id);
        graded_stack(orig)
            || sided_path(orig)
            || typed_group
            || own_stroke
            || (!typed && room_after(&drawn_look(n, orig), self.object_room()).is_some())
    }

    /// Object `n` (as baking left it; `orig` before baking) with the style `name`: its lock and
    /// hidden state; its drawn look (a group of its vector art as baking left it, without shadows,
    /// glows or feathers, the object's transparency
    /// after the group's end, `0 0 Xd`, `6 () XW`); the object itself on `%_` lines (a path's or
    /// compound path's points painted with nothing, or with its gradient fill when its style has
    /// one; a group with its members, a clipping group's as [`Self::clipped`] writes them; a symbol
    /// instance as its record; an image with its pixels, or on the layers a linked image as
    /// a placed file with its path, folder and preview; type as the text object of its story,
    /// `typed`; a gradient mesh, blend or envelope live, as `live` holds it, without the state block
    /// that would end what follows it), its name, opacity mask and visibility variables and, for type,
    /// text variables (those of a group's members too, [`Self::own_level`]); then `1 (name) XW`. The
    /// members of a group have art styles of their own after the group's drawn look, unless its effects
    /// change their outlines ([`Self::member_styles`]).
    /// The look's group, the object itself and in a copy of art the style's name are counted first
    /// ([`Self::take_art`]), and an image written before is checked against the limit on image data
    /// after writing: without room for the objects or all the image's pixels, nothing is
    /// written ([`Styling::NoRoom`]), and the object counts neither as written with its graphic style
    /// nor as written with a brush on its stroke. A stack with a gradient fill ([`graded_stack`]) and a
    /// path with a stroke inside or outside it or of varying width ([`sided_path`]) without
    /// room for the objects are written as their drawn look instead, which may fit
    /// ([`Styling::Cut`]), and so are live art, a group that holds type and type with the stroke of its
    /// characters ([`Writer::has_own_stroke`]), without the style, any object
    /// whose drawn look alone fits ([`Self::may_fit_unstyled`]) and in a copy of art any object without
    /// room for the name or for the text of its type. So too when some of the look's art, of
    /// the object or of its opacity mask's art is left out for a limit after that, live art, `live`
    /// itself or a member of a group ([`Self::member_lost`]), isn't
    /// written live, an instance's symbol then has no
    /// definition ([`Self::define_styled`]), the opacity mask of a group, symbol instance or live art has
    /// a gradient without room for it ([`Self::mask_gradients_cut`]), or the images in the mask of an
    /// image with effects
    /// ([`live_effects_image`]) go past the limit on image data ([`Styling::Cut`]): what was written
    /// is taken out again, with what it counted. An image with a Warp or Transforms written as an image
    /// takes the reader's checks it needs ([`checks_of`]), and an object written leaves
    /// `copies_left` of those of Transform's copies ([`Self::copies_after`]). A linked image is itself
    /// bound to its image variables, as a placed file ([`Self::image`]).
    fn styled_object(
        &mut self,
        n: &Node,
        orig: &Node,
        name: &str,
        typed: Option<&StyledType>,
        copies_left: crate::import::CopyChecks,
        live: Option<&mut LiveArt>,
    ) -> Styling {
        let own = own_objects(orig, typed, live.as_deref()) + typed.map_or(0, |_| self.contents_copies());
        // The type's text counts in a copy of art, as [`Self::text`] counts it.
        let text = typed.map_or(0, |typed| texts::stub_anchors(&typed.text).saturating_add(vectorcraft_brush::type_size(&typed.text)));
        let around = self.around_look(n, orig);
        let in_look = std::mem::replace(&mut self.copied, around);
        let copied = self.object_image_written(orig);
        let (charges, refused) = (self.charges(), self.refused_anchors);
        let room = self.take_art(1 + own, long_text(name.len()).saturating_add(text));
        self.copied = in_look;
        if !room {
            // In a copy of art, any object that has no room for its style's name or its type's text may
            // still fit without its look: its drawn look has neither.
            let texts_short = self.missing_anchors != charges.missing_anchors;
            if !texts_short && live.is_none() && !self.may_fit_unstyled(n, orig, typed.is_some()) {
                return Styling::NoRoom;
            }
            if texts_short {
                // No path was made for them.
                self.refused_anchors = refused;
            }
            self.replaced_since(charges);
            self.cut_on_path(charges);
            return Styling::Cut;
        }
        let mask_taken_out = std::mem::take(&mut self.mask_taken_out);
        let shaped = shaped_image(orig);
        self.image_effects_written |= raster_effects_image(orig);
        self.image_shapes_written |= shaped;
        let (images, shortfalls, limits) = (self.image_left_out, self.shortfalls, self.limits_untold());
        self.copies_left = copies_left;
        let start = self.body.len();
        let (state, gs, block_start, block_end) = (self.state, self.gs, self.block_start, self.block_end);
        let (bound_before, assets) = (self.bound.len(), self.asset_order.len());
        let (mut texts, mut definitions) = (self.texts.written(), self.typed_definitions);
        let (placed, was_typed, wrap_moved, deform) = (self.placed, self.typed, self.wrap_moved, self.deform);
        let (wrote_fixed, wrote_pattern, inner_scale) = (self.wrote_fixed, self.wrote_pattern, self.inner_scale);
        // An instance's entries ([`Self::styled_instance`]) go in the object's own dictionary; the
        // instance in its look, or written without a style, prepares them again for its own.
        let instance = is_instance(orig);
        let own_entries = if instance { self.instance_entries.take() } else { None };
        let entries = (self.root_entries.clone(), self.instance_entries.clone(), self.blend_role.clone());
        let blends = self.blend_budget;
        let groups_on_path = self.on_path_mark();
        let on_path = self.on_path.member();
        let clip = self.clip.clone();
        let windowed = copied.then(|| self.windowed.take());
        let gradients = (self.wrote_gradient_art, self.wrote_freeform, self.gradients_flat, self.gradients_limited);
        let warned = self.fits_once_warned();
        let linked = orig
            .extras()
            .graphic_style
            .and_then(|id| self.styles.panel.get(&id))
            .and_then(|i| self.styles.known.get(*i))
            .is_some_and(|(p, _)| p == name);
        if linked {
            // [`style_links`] counts the links in a symbol's art once, for its definition.
            self.styles.links_written += usize::from(around == 0);
        }
        self.styles.uses.push(StyleUse { name: name.to_string(), brushed: !linked && brushed(orig), kept: false });
        // Its images are checked together after writing: none is left out alone.
        let images_fit = self.images_fit;
        self.images_fit |= matches!(orig.kind, NodeKind::Image(_));
        self.state(orig.locked, !orig.visible);
        let xy = Xy::of(orig);
        let was = self.in_look;
        self.in_look = true;
        // Another group being written so may hold this one, in a member's opacity mask.
        let group = matches!(orig.kind, NodeKind::Group { .. });
        let outer_group = (
            std::mem::replace(&mut self.group_level, group.then_some((self.hidden, self.nest))),
            std::mem::replace(&mut self.member_styles, group && !bakes_members(orig)),
            std::mem::take(&mut self.member_lost),
        );
        // The reader draws the look apart from the clipping groups around the object to compare it
        // with the object's effects, and keeps the object itself: neither is cut to those groups.
        let shown_by = std::mem::take(&mut self.shown);
        self.line("u");
        let (flat, limited) = (self.gradients_flat, self.gradients_limited);
        let look = drawn_look(n, orig);
        match self.effect_look(&look, orig, live.is_some()) {
            Some(members) => members.iter().for_each(|m| self.node(m)),
            None => self.look_art(&look, live.as_deref()),
        }
        // How many of the members' gradients the drawn look has as their average color.
        let look_flat = self.gradients_flat - flat;
        self.line("U");
        self.write_xy(xy);
        self.line("0 0 Xd\n6 () XW");
        self.in_look = was;
        self.copied = around;
        if instance {
            // The masks in its look write their type as outlines, so the stories so far are those of the
            // definitions they asked for, which stay: only its own mask's go with it.
            (texts, definitions) = (self.texts.written(), self.typed_definitions);
        }
        // The object, on `%_` lines, in its own state (the look's members may have changed it).
        self.state(orig.locked, !orig.visible);
        let saved = std::mem::take(&mut self.body);
        // On the layers, a linked image's copy is a placed file, and so is that of one in a group; in an
        // opacity mask's art, it is embedded, as other linked images there are.
        let on_layers = self.hidden == 0 || self.at_styled_copy();
        self.hidden += 1;
        self.styled_around += 1;
        let places = on_layers && (group || matches!(orig.kind, NodeKind::Image(_)));
        let copy = std::mem::replace(&mut self.styled_copy, places.then_some((self.hidden, self.nest)));
        self.group_level = group.then_some((self.hidden, self.nest));
        let fit = drawn_outline(n, orig).map(|p| p.bounding_box());
        // A path's, an image's or live art's objects were kept for it above; it counts them itself.
        if !matches!(orig.kind, NodeKind::Group { .. } | NodeKind::Text(_) | NodeKind::SymbolInstance { .. }) {
            self.objects -= own;
        }
        if instance {
            self.instance_entries = own_entries;
        }
        // The document's own object, or its copy in a layer of its own: its dictionary and its
        // members' name their variables.
        let of_document = self.layered == Some(n.id) || self.of_document(n);
        // Another object being written so may hold this one, in a member's opacity mask.
        let outer_level = std::mem::replace(&mut self.own_level, of_document.then_some((self.hidden, self.nest)));
        let own_bytes = self.styled_itself(n, orig, typed, fit, xy);
        self.images_fit = images_fit;
        if group {
            // A gradient that is art in the look alone, as there was room for it once, has another look in
            // the group itself. Once each is enough for the count.
            self.member_lost |= self.gradients_flat - flat != 2 * look_flat;
            (self.gradients_flat, self.gradients_limited) = (flat + look_flat, limited);
        }
        let lost = self.member_lost;
        (self.group_level, self.member_styles, self.member_lost) = outer_group;
        self.styled_copy = copy;
        // A group, an instance and live art draw their art twice.
        let twice = group || instance || live.is_some();
        let lost = lost || live.is_some_and(|live| !self.styled_live(live, xy));
        // Taken before the dictionary, whose opacity mask art may hold envelopes of its own.
        let bent = std::mem::take(&mut self.deform);
        let mut cut = lost || self.art_left_out_since(charges);
        // Only the mask in this object's dictionary contributes to its retry.
        self.mask_taken_out = super::MaskRoom::default();
        if !cut {
            let took = self.took_gradient_room(charges);
            let unmasked = (self.gradients_flat, self.gradients_limited);
            self.shape_written(n, orig, ImageRoom { objects: own, bytes: own_bytes });
            self.dictionary(orig);
            // Its opacity mask is left out when its art has no room.
            cut = self.art_left_out_since(charges) || (twice && self.mask_gradients_cut(took, unmasked));
        }
        if bent {
            self.line(&super::envelopes::plugin_line());
        }
        self.own_level = outer_level;
        self.styled_around -= 1;
        self.copied = in_look;
        let taken_out = std::mem::replace(&mut self.mask_taken_out, mask_taken_out);
        // An image with effects had room beside its drawn look ([`Self::check_left`]): what its opacity
        // mask holds went past the limit, and there may be room for the mask without the effects.
        let past = self.payload_bytes > super::images::max_image_data();
        cut |= past && live_effects_image(orig);
        self.hidden -= 1;
        self.shown = shown_by;
        let part = std::mem::replace(&mut self.body, saved);
        cut = cut || !self.define_styled(orig);
        hide(&part, &mut self.body);
        self.block_end = usize::MAX;
        let _ = writeln!(self.body, "1 {} XW", ps::bytes(name.as_bytes()));
        if !cut && !(copied && past) {
            if self.brush_set.outline_effects.contains(&orig.id) {
                self.warn(super::brushes::BRUSH_EFFECTS);
            }
            return Styling::Written;
        }
        let missing = self.missing_since(charges).plus(taken_out.total);
        // Images refused for the object limit alone have bytes in `missing` too.
        let short_data = past || self.payload_bytes.saturating_add(missing.bytes) > super::images::max_image_data();
        let crowded = cut && raster_effects_image(orig) && self.room_without_shapes(missing, taken_out.shapes);
        let lines = self.body.split_off(start);
        let defines = self.definition_objects != charges.kept_objects;
        // The other warnings stay: definitions its mask's art wrote first are kept.
        self.fits_once_back(warned, defines);
        self.give_back(charges, &lines);
        self.bound.truncate(bound_before);
        self.assets_back(assets);
        // Type in the masks of its members, or in its own.
        self.texts_back(texts, definitions);
        (self.state, self.gs, self.block_start, self.block_end) = (state, gs, block_start, block_end);
        (self.placed, self.typed, self.wrap_moved, self.deform) = (placed, was_typed, wrap_moved, deform);
        (self.wrote_fixed, self.wrote_pattern, self.inner_scale) = (wrote_fixed, wrote_pattern, inner_scale);
        (self.root_entries, self.instance_entries, self.blend_role) = entries;
        // What a group's live members took of the reader's budget for blends, and what the object wrote as
        // gradient art; no definition holds a blend, and its flat gradients don't count.
        self.blend_budget = blends;
        (self.gradients_flat, self.gradients_limited) = (gradients.2, gradients.3);
        if !defines {
            (self.wrote_gradient_art, self.wrote_freeform) = (gradients.0, gradients.1);
        }
        self.on_path.member_back(on_path);
        self.clip = clip;
        if let Some(windowed) = windowed {
            self.windowed = windowed;
        }
        if cut {
            self.on_path_back(groups_on_path, defines);
            // What has no room when it is written without its style is counted then.
            self.replaced_since(charges);
            self.image_effects_back(orig, charges, images, (shortfalls, limits));
            self.cut_on_path(charges);
            if crowded {
                self.count_short(short_data);
            }
            return Styling::Cut;
        }
        self.forget_left_out(charges);
        self.left_out += 1;
        self.objects_left_out = self.objects_left_out.saturating_add(1);
        self.warn(super::images::IMAGE_DATA);
        self.image_left_out = true;
        Styling::NoRoom
    }

    /// Did what was written since `c`, apart from definitions, which stay ([`Self::give_back`]), take
    /// mesh patches or gradient stops of the file's ([`Self::freeform_patches`], [`Self::piece_stops`])?
    fn took_gradient_room(&self, c: super::Charges) -> bool {
        let patches = c.freeform_patches - (self.definition_freeform_patches - c.kept_freeform_patches);
        let stops = c.piece_stops - (self.definition_piece_stops - c.kept_piece_stops);
        (patches, stops) != (self.freeform_patches, self.piece_stops)
    }

    /// Does the opacity mask just written with an object drawn twice have a gradient without room for it
    /// that may have it after one copy: within the object limit, or in the file's mesh patches and stops
    /// when the copies `took` some? `unmasked`: [`Self::gradients_flat`] and [`Self::gradients_limited`]
    /// before the mask.
    fn mask_gradients_cut(&self, took: bool, unmasked: (usize, usize)) -> bool {
        self.gradients_limited != unmasked.1 || (took && self.gradients_flat != unmasked.0)
    }

    /// Which of the warnings [`FITS_ONCE`] have been given.
    fn fits_once_warned(&self) -> [bool; FITS_ONCE.len()] {
        FITS_ONCE.map(|note| self.warnings.iter().any(|w| w == note))
    }

    /// Take back the warnings [`FITS_ONCE`] of an object taken out again, except those `warned` before
    /// it: an image or a gradient that didn't fit twice may fit once. With `defines`, a definition
    /// written since keeps them.
    fn fits_once_back(&mut self, warned: [bool; FITS_ONCE.len()], defines: bool) {
        for (note, _) in FITS_ONCE.into_iter().zip(warned).filter(|(_, warned)| !warned && !defines) {
            self.warnings.retain(|w| w != note);
        }
    }

    /// Object `orig`, of drawn look `n`, is written itself with room `own`, for [`Self::styled_object`].
    /// The room for the opacity mask of a [`shaped_image`] includes its editable copy and look group.
    /// Its drawn look leaves out only effects that are visible.
    fn shape_written(&mut self, n: &Node, orig: &Node, own: ImageRoom) {
        if shaped_image(orig) {
            let group = usize::from(!matches!(n.kind, NodeKind::Group { clip: false, .. }));
            self.image_shapes = self.image_shapes.plus(ImageRoom { objects: own.objects + group, bytes: own.bytes });
            self.shaped_effects_written += usize::from(orig.appearance.effects.iter().any(|e| e.visible && raster_effect(e)));
        }
    }

    /// Write the object itself on its `%_` lines, for [`Self::styled_object`]: `orig` in the state and
    /// transparency already written for it (`n` as baking left it). `fit`: the bounds its gradient fill is
    /// placed on. The bytes of image data it took, of an image.
    fn styled_itself(&mut self, n: &Node, orig: &Node, typed: Option<&StyledType>, fit: Option<Rect>, xy: Xy) -> usize {
        let before = self.payload_bytes;
        match &orig.kind {
            NodeKind::Path { path, rule, .. } => self.styled_outline(orig, path, *rule, fit, xy),
            NodeKind::Compound { rule, .. } => self.styled_outline(orig, &compound_path(orig), *rule, fit, xy),
            // The reader checks the object only when it is an image with a Warp or Transforms, not
            // its gray outline.
            NodeKind::Image(im) => {
                if self.image(orig, &self.doc.shown_image(orig, im), xy) && (shaped_image(orig) || warped_image(orig)) {
                    self.checks_left = self.checks_left.saturating_sub(checks_of(orig));
                    // It is on the `%_` lines of its own style here, one level in.
                    self.hidden -= 1;
                    self.page_comparisons += self.image_pages(orig);
                    self.hidden += 1;
                }
                return self.payload_bytes.saturating_sub(before);
            }
            NodeKind::Group { .. } => self.styled_members(n, orig),
            NodeKind::SymbolInstance { symbol, xf } => self.instance_record(orig, symbol, *xf),
            _ => {
                if let Some(typed) = typed {
                    self.styled_stub(typed, xy);
                }
            }
        }
        0
    }

    /// The group of [`Self::styled_object`] itself (`n` as baking left it, `orig` before baking) with its
    /// members, on `%_` lines after its drawn look. Nothing when the look already lost a member: the
    /// group is taken out again.
    fn styled_members(&mut self, n: &Node, orig: &Node) {
        let NodeKind::Group { children, clip } = &orig.kind else { return };
        if self.member_lost {
            return;
        }
        // Members with live effects of their own are written after their drawn look, which is as
        // baking left them; effects of the group that change its members' outlines are only in
        // the group's drawn look. The hidden members of a group whose Pathfinder effects are applied
        // are in `orig` alone ([`pieces`]).
        let children = match &n.kind {
            NodeKind::Group { children: baked, .. } if self.member_styles && !self.takes_applied_style(orig.id) => baked,
            _ => children,
        };
        if orig.extras().objects_on_path.is_some() {
            self.warn(super::on_path::ON_PATH);
        }
        let at_q = self.state;
        self.line(if *clip { "q" } else { "u" });
        if *clip {
            self.clipped(children);
            self.state = at_q;
        } else {
            for c in children {
                self.node(c);
            }
        }
        self.line(if *clip { "Q" } else { "U" });
    }

    /// The art of the drawn look of object `n`, as baking left it, or of live art `live`: without the
    /// object's name, transparency and opacity mask, a group's members without their group.
    fn look_art(&mut self, n: &Node, live: Option<&LiveArt>) {
        let mut look = n.clone();
        (look.name, look.opacity, look.blend, look.isolate, look.knockout, look.knockout_shape) =
            (None, 1.0, BlendMode::Normal, false, Knockout::Neutral, false);
        if look.extras().mask.is_some() {
            look.extras_mut().mask = None;
        }
        match (&look.kind, live) {
            (_, Some(LiveArt::Mesh(mesh))) => self.mesh_look(mesh),
            (_, Some(LiveArt::Blend(plain, _) | LiveArt::Envelope(plain, _))) => self.live_look(plain, Xy::PLAIN),
            // `n` still has the knockout that tells the pieces of a bent image.
            (NodeKind::Group { children, clip: false }, _) => self.members(n, children, None),
            _ => self.node(&look),
        }
    }

    /// Live art `live` of transparency `xy` with an art style, on `%_` lines after its drawn look: as it
    /// is written without a style, but for the state block after it. The reader takes its transparency
    /// from the look. False when it isn't written: at a limit, or an envelope that isn't written live
    /// after all ([`Self::write_envelope`]).
    fn styled_live(&mut self, live: &mut LiveArt, xy: Xy) -> bool {
        match live {
            LiveArt::Mesh(mesh) => self.write_styled_mesh(mesh, xy),
            LiveArt::Blend(plain, blend) => self.write_blend(blend, plain),
            LiveArt::Envelope(plain, record) => {
                if !self.write_envelope(record, plain, Xy::PLAIN) {
                    return false;
                }
                if self.block_end == self.body.len() {
                    self.body.truncate(self.block_start);
                }
                self.block_end = usize::MAX;
                true
            }
        }
    }

    /// `orig`, cut short since `c` ([`Styling::Cut`]), is written again without its style. An image
    /// without its effects needs less room, as does a group or an instance whose art was written twice,
    /// so nothing is missing yet: art and images left out since
    /// then no longer count, nor do the images written without their shadows since
    /// ([`Self::image_effects_short`]) and the objects written without their effects
    /// ([`Self::effects_left_out`]), and the warnings about them go. A definition written since stays,
    /// and has all of its art, but the images and objects in it still count. Not when one fell short,
    /// which may not be tried again. At `c`, `image_left_out` was whether an image was left out,
    /// `shortfalls` how often definitions fell short, and `limits` what [`Self::limits_untold`] gave.
    ///
    /// The object limit's warning goes for an image alone, which loses only its effects and has the
    /// warning about those. A group or an instance keeps it for the style that the limit costs it, and
    /// so does a group for a member that is an image.
    fn image_effects_back(&mut self, orig: &Node, c: super::Charges, image_left_out: bool, (shortfalls, limits): (usize, Option<usize>)) {
        let twice = matches!(orig.kind, NodeKind::Group { .. }) || is_live(orig);
        if !(twice || live_effects_image(orig)) || self.shortfalls != shortfalls {
            return;
        }
        self.forget_left_out(c);
        self.effects_back(c);
        if !twice && !self.at_group() && limits == Some(self.limits_told) {
            self.warnings.retain(|w| w != super::OBJECT_LIMIT);
        }
        if !image_left_out {
            self.image_left_out = false;
            self.warnings.retain(|w| w != super::images::IMAGE_DATA);
        }
    }

    /// How often something was written another way at the object limit ([`Self::limits_told`]) while
    /// nothing has given the limit's warning yet, or `None` once something has.
    fn limits_untold(&self) -> Option<usize> {
        let told = self.warnings.iter().any(|w| w == super::OBJECT_LIMIT);
        (!told).then_some(self.limits_told)
    }

    /// The images written without their shadows ([`Self::image_effects_short`]) and the objects written
    /// without their effects ([`Self::effects_left_out`]) since `c` no longer count, but for those in
    /// the definitions written since, and the warning about effects goes with the last of them.
    fn effects_back(&mut self, c: super::Charges) {
        self.image_effects_short = c.image_effects_short + (self.definition_image_effects_short - c.kept_image_effects_short);
        self.effects_left_out = c.effects_left_out + (self.definition_effects_left_out - c.kept_effects_left_out);
        if self.effects_left_out == 0 {
            self.warnings.retain(|w| w != super::EFFECTS);
        }
    }

    /// The text object of type written with an art style ([`texts::stub`]), and the warning
    /// about Dynamic Text, as [`Self::text`] writes type without a style. Its transparency's
    /// isolation and knockout are its drawn look's.
    fn styled_stub(&mut self, typed: &StyledType, xy: Xy) {
        self.typed = true;
        self.wrapped_typed |= !typed.text.wrap.is_empty();
        if typed.fitted {
            self.warn(super::DYNAMIC_TEXT);
        }
        self.set_object_xy(xy.object());
        texts::stub(&mut self.body, typed.story, typed.frame, &typed.text, self.to_art, self.version.holds(15));
    }

    /// A styled path's or compound path's points: painted with nothing, or with its gradient fill
    /// (which its style's one gradient fill is; the bottom one of a stack of several), placed on
    /// `fit` (the outline's bounds when `None`).
    fn styled_outline(&mut self, orig: &Node, path: &craft_geom::PathData, rule: craft_geom::FillRule, fit: Option<Rect>, xy: Xy) {
        let bounds = fit.unwrap_or_else(|| path.to_bezpath().bounding_box());
        let gradient = orig.appearance.items.iter().find_map(|i| match i {
            AppearanceItem::Fill(f) if matches!(f.paint, Paint::Gradient(_)) => Some(f),
            _ => None,
        });
        match gradient {
            Some(f) => {
                let fill = FillLayer { paint: self.placed(&f.paint, bounds), ..f.clone() };
                self.plain_object(path, rule, Some(&fill), None, xy.object());
            }
            None => self.plain_object(path, rule, None, None, xy.object()),
        }
    }

    /// The art styles written, in a non-printing block: `%AI9_BeginArtStyles`, each style,
    /// `%AI9_EndArtStyles`.
    /// A style that no object is written with is written when the text document names it for a paint
    /// of type: type whose story isn't written (written as its outlines instead) leaves none behind,
    /// and neither does an object left out.
    ///
    /// So is an object's own style, once art was left out for the object limit, only when an object
    /// in the definitions `s` holds or on the layers names it: an object taken out again
    /// ([`Styling::Cut`]) leaves none behind, which may name a brush that isn't written.
    pub(in crate::ai_editing) fn art_styles(&self, s: &mut String) {
        let named = self.texts.named_styles();
        let used: HashSet<&str> = self.styles.uses.iter().map(|u| u.name.as_str()).collect();
        // A group or an image with effects written without its style leaves nothing counted
        // ([`Self::with_applied_style`], [`Self::styled_object`]).
        let images = self.image_effects_written || self.image_shapes_written;
        let limited = self.left_out > 0 || images || self.warnings.iter().any(|w| w == super::OBJECT_LIMIT);
        let marks: Option<HashSet<&str>> = limited.then(|| {
            let lines = s.lines().chain(self.body.lines()).map(|l| l.trim_start_matches("%_"));
            lines.filter(|l| l.starts_with("1 (") && l.ends_with(") XW")).collect()
        });
        let listed: HashSet<&str> = self.styles.listed.iter().map(|(_, name)| name.as_str()).collect();
        let keeps = |name: &String| {
            if named.contains(name.as_str()) {
                return true;
            }
            let marked = || marks.as_ref().is_none_or(|m| m.contains(format!("1 {} XW", ps::bytes(name.as_bytes())).as_str()));
            let own_unused = self.styles.own.contains(name) && !used.contains(name.as_str());
            !own_unused && (listed.contains(name.as_str()) || marked())
        };
        let written: Vec<&(String, String)> = self.styles.known.iter().filter(|(name, _)| keeps(name)).collect();
        if written.is_empty() {
            return;
        }
        s.push_str("%AI5_Begin_NonPrinting\nNp\n%AI9_BeginArtStyles\n");
        for (name, text) in written {
            s.push_str(&known_style(name, text));
        }
        s.push_str("%AI9_EndArtStyles\n%AI5_End_NonPrinting--\n");
    }

    /// The panel's styles written, in its order, in a non-printing block:
    /// `%AI9_BeginArtStyleList`, a name on each line, `%AI9_EndArtStyleList`.
    pub(in crate::ai_editing) fn art_style_list(&self, s: &mut String) {
        if self.styles.listed.is_empty() {
            return;
        }
        s.push_str("%AI5_Begin_NonPrinting\nNp\n%AI9_BeginArtStyleList\n");
        for (_, name) in &self.styles.listed {
            s.push_str(&ps::bytes(name.as_bytes()));
            s.push('\n');
        }
        s.push_str("%AI9_EndArtStyleList\n%AI5_End_NonPrinting--\n");
    }
}

/// The deepest opacity mask whose objects are tried with their art styles again after a cut
/// ([`Writer::with_style`]).
pub(super) const MAX_RETRY_NEST: u32 = 2;

/// What there was before an object's style was found ([`Writer::style_mark`]).
struct StyleMark {
    charges: super::Charges,
    gradients: super::paints::GradientMark,
    /// [`Writer::definition_objects`].
    definitions: usize,
}

/// What [`Writer::styled_object`] did with an object.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Styling {
    /// Written with its style.
    Written,
    /// Left out: no room for its look's group and the object ([`Writer::take_art`]) nor for its look
    /// alone ([`Writer::may_fit_unstyled`]), or none for the pixels of all its copies
    /// ([`Writer::payload_bytes`]).
    NoRoom,
    /// Not written, as a copy of art had no room for the style's name or the text of its type, or taken
    /// out again, as some of its look, of the object or of its opacity mask had no room, or the
    /// object itself or a member of the group isn't written as itself, or not written, as an object that
    /// may fit without its style ([`Writer::may_fit_unstyled`]) had none for its look's group and the
    /// object: it is written without its style, as its drawn look when it isn't live art; a frame of a
    /// thread is left out ([`Writer::styled_frame`]).
    Cut,
}

/// What the drawn look of `orig` holds, `n` as baking left it: a group's [`pieces`]. That of type without
/// characters, such as a frame that its thread's story doesn't reach, is empty, without the group that
/// would hold its letters: the reader keeps an Art brush of such type only over an empty look.
fn drawn_look<'a>(n: &'a Node, orig: &Node) -> Cow<'a, Node> {
    if vectorcraft_effects::has_pathfinder(orig) {
        return pieces(n);
    }
    let blank = matches!(&n.kind, NodeKind::Text(t) if t.runs.iter().all(|r| r.text.trim().is_empty()));
    if blank && crate::import::shows_nothing(n) { Cow::Owned(Node::group(n.id, vec![])) } else { Cow::Borrowed(n) }
}

/// What the drawn look of `n`, a group as baking its Pathfinder effects left it, holds: `n` without
/// the hidden members beside the pieces, which draw nothing.
pub(super) fn pieces(n: &Node) -> Cow<'_, Node> {
    if n.children().is_none_or(|c| c.iter().all(|m| m.visible)) {
        return Cow::Borrowed(n);
    }
    let mut look = n.clone();
    if let Some(children) = look.children_mut() {
        children.retain(|m| m.visible);
    }
    Cow::Owned(look)
}

/// Width profile `p` of stroke `st` along its path, from the path's start. `closed`: whether the
/// path's subpaths are closed (`None`: some are). `None` for a profile that starts elsewhere on a path
/// with open and closed subpaths, or that takes more points than the reader reads.
pub(super) fn path_profile<'a>(
    st: &StrokeLayer,
    p: &'a vectorcraft_doc::WidthProfile,
    closed: Option<bool>,
) -> Option<Cow<'a, vectorcraft_doc::WidthProfile>> {
    let start = st.profile_start_norm();
    match closed {
        _ if start == 0.0 => Some(Cow::Borrowed(p)),
        Some(true) => Some(p.shifted_by(start)).filter(|p| p.points.len() <= 1024).map(Cow::Owned),
        Some(false) => Some(Cow::Borrowed(p)),
        None => None,
    }
}

/// The width profile of brushed stroke `st`: `None` without one, and for one as wide as the stroke all
/// along, to within what the reader takes for that: a brush of a fixed width draws the same without it,
/// and the reader reads it as none there.
pub(super) fn varying_profile(st: &StrokeLayer) -> Option<&vectorcraft_doc::WidthProfile> {
    let full = |w: f64| (w - 1.0).abs() < 1e-9;
    st.profile.as_ref().filter(|p| !p.points.iter().all(|q| full(q.1) && full(q.2)))
}

/// Array `key` of a filter's dictionary. The numbers are written in full: a profile's ends are told
/// apart from a smooth seam by whether they have the width of the curve through the other points, and
/// rounding could take them on or off it.
pub(super) fn real_array(s: &mut String, key: &str, values: impl Iterator<Item = f64>) {
    s.push_str("/Array :");
    for v in values {
        s.push(' ');
        if v.is_finite() {
            let _ = write!(s, "{v}");
        } else {
            ps::push_num(s, v);
        }
        s.push_str(" /Real ,");
    }
    let _ = writeln!(s, " ; {} ,", ps::bytes(key.as_bytes()));
}

/// Type to be written with an art style ([`Writer::styled_type`], [`Writer::styled_frame`]).
struct StyledType<'t> {
    /// The type as its story holds it.
    text: Cow<'t, TextObject>,
    /// Whether the story holds the sizes Dynamic Text draws the type at, without the setting.
    fitted: bool,
    /// Its story in the text document, and which of the story's frames it is.
    story: usize,
    frame: usize,
}

/// Object `n` with `t` as its type.
fn with_type(n: &Node, t: TextObject) -> Node {
    let mut n = n.clone();
    n.kind = NodeKind::Text(t.into());
    n
}

/// The type of object `n`, when it is type.
fn type_of(n: &Node) -> Option<&TextObject> {
    match &n.kind {
        NodeKind::Text(t) => Some(t),
        _ => None,
    }
}

/// The warnings about what there is no room for twice, in an object's drawn look and in the object, where
/// there may be room once: a copy of an image left out, and a gradient written as its average color.
const FITS_ONCE: [&str; 2] = [super::images::IMAGE_DATA, super::paints::GRADIENTS];

/// What a gradient mesh, blend or envelope is written live with ([`Writer::live_art`]): the mesh with
/// its record, or the blend or envelope without its effects and what its data holds.
enum LiveArt {
    Mesh(StyledMesh),
    Blend(Node, Box<LiveBlend>),
    Envelope(Node, Record),
}

/// `n` without its live effects.
fn without_effects(n: &Node) -> Node {
    let mut plain = n.clone();
    plain.appearance.effects.clear();
    plain
}

/// The appearance of type `orig` (object type `t`; `n` as baking left it) with the gradients of its
/// fills and strokes placed where the type draws them, on the box of its layout in the document
/// ([`vectorcraft_effects::outline_text`]), and that box. The reader takes each gradient's place from
/// the drawn look by the gradient's name, so `None` when it finds a gradient of the type anywhere else
/// ([`shared_gradient_places`]): moved by another effect than a Transform, say. A placed
/// gradient that the look doesn't have (hidden, say) gives `None` too: the reader fits it to the
/// type. So does a gradient that repeats or reflects, whose stops the look repeats over each piece's
/// own box, and one too small for the written decimals ([`keeps_its_place`]). `defs`: the
/// definitions, which name the gradients of `doc`.
///
/// The reader takes a pattern's place from the look by the pattern's name too, whether a fill or a
/// stroke, the type's own or its characters', has it there: `None` when the look has a pattern of the
/// type's own fills and strokes at another place. A pattern that the look doesn't have (hidden, say)
/// is placed by the style.
fn type_paints(n: &Node, orig: &Node, t: &TextObject, defs: &GradientDefs, doc: &Document) -> Option<(Appearance, BezPath)> {
    let bounds = t.xf.transform_rect_bbox(vectorcraft_text::laid_out(t).bounds);
    let mut placed = (*orig.appearance).clone();
    placed.pin_gradients(bounds);
    let outlines;
    let look = if matches!(n.kind, NodeKind::Text(_)) {
        outlines = vectorcraft_effects::outline_text(n)?;
        &outlines
    } else {
        n
    };
    let mut drawn = LookPaints::default();
    look_paints(look, &mut drawn);
    // Whether the reader takes the place of each gradient that several fills and strokes have or a
    // Transform moves, by the item's place in the list, and to where.
    let shared = shared_gradient_places(look, orig, &placed, defs, doc)?;
    for (i, (item, placed)) in orig.appearance.items.iter().zip(&placed.items).enumerate() {
        let (own, placed) = match (item.paint(), placed.paint()) {
            (Paint::Gradient(own), Paint::Gradient(placed)) => (own, placed),
            (Paint::Pattern { pattern, xf }, _) => {
                if drawn.patterns.iter().any(|(name, at)| *name == pattern.as_str() && !same_pattern_place(at, xf)) {
                    return None;
                }
                continue;
            }
            _ => continue,
        };
        // The reader takes a stroke that shows only with its gradient in a look that draws anything.
        let shows = || matches!(item, AppearanceItem::Stroke(s) if s.visible && s.width > 0.0) && look.visual_bounds().is_some();
        if placed.geom.is_none() || placed.gradient.is_spread() || !keeps_its_place(placed, bounds) {
            return None;
        }
        // Gradients written with the same stops share a name in the file, unless they are of two swatches.
        let mut same = drawn.gradients.iter().filter(|g| defs.one_definition(g, placed, doc)).peekable();
        let fitted = same.peek().is_none();
        let read_there = match shared.get(&i) {
            Some(read) => same_place(read, placed),
            None => same.all(|g| same_place(g, placed)),
        };
        if (fitted && (own.geom.is_some() || shows())) || !read_there {
            return None;
        }
    }
    Some((placed, bounds.to_path(0.1)))
}

/// Where the reader puts the gradients of type `orig`'s own fills and strokes that several of them have
/// or that a Transform moves, by the item's place in the list, from the drawn `look`
/// ([`crate::import::type_gradient_places`]). `placed`: its appearance with the gradients placed. `None`
/// when it can't tell where one is, so the style isn't read.
fn shared_gradient_places(
    look: &Node,
    orig: &Node,
    placed: &Appearance,
    defs: &GradientDefs,
    doc: &Document,
) -> Option<HashMap<usize, GradientPaint>> {
    let gradients = || {
        placed.items.iter().enumerate().filter_map(|(i, item)| match item.paint() {
            Paint::Gradient(g) => Some((i, g.as_ref())),
            _ => None,
        })
    };
    let mut buckets: HashMap<_, Vec<usize>> = HashMap::new();
    let mut groups: Vec<(Cow<'_, Gradient>, &GradientPaint, Vec<usize>)> = vec![];
    for (i, g) in gradients() {
        let curve = curve_as_stops(&g.gradient, doc, false);
        // A swatch link shares the unnamed definition when it has no matching swatch definition.
        let swatch = g.swatch.as_deref().filter(|_| {
            let mut unnamed = g.clone();
            unnamed.swatch = None;
            !defs.one_definition(g, &unnamed, doc)
        });
        let bucket = buckets.entry((gradient_key(&curve), swatch)).or_default();
        if let Some(group) = bucket.iter().copied().find(|&j| groups[j].0 == curve) {
            groups[group].2.push(i);
        } else {
            bucket.push(groups.len());
            groups.push((curve, g, vec![i]));
        }
    }
    let mut out = HashMap::new();
    let rows = groups.iter().map(|(_, _, items)| (items.len(), items.iter().filter_map(|i| placed.items.get(*i)).flat_map(|i| i.effects())));
    if gradient_rows_to_place(&orig.appearance.effects, rows)? == 0 {
        return Some(out);
    }
    let look = &strokes_as_written(look);
    let framed = vectorcraft_effects::has_painted_type_frame(orig);
    let shows = |n: &Node| std::ptr::eq(n, look) || (n.visible && n.opacity > 0.0);
    for (_, gradient, items) in groups {
        let rows: Vec<GradientRow> = items.iter().filter_map(|i| placed.items.get(*i)).map(GradientRow::of).collect();
        let is = |g: &GradientPaint| defs.one_definition(g, gradient, doc);
        let drawn = GradientLook { look, drawn: &shows, is: &is, alike: &|_, _| true, framed };
        match type_gradient_places(drawn, &orig.appearance.effects, &rows) {
            GradientPlaces::AsDrawn => {}
            GradientPlaces::Unknown => return None,
            GradientPlaces::At(at) => out.extend(items.into_iter().zip(at)),
        }
    }
    Some(out)
}

/// The gradients and the patterns, by name and place, that a drawn look paints with
/// ([`look_paints`]).
#[derive(Default)]
struct LookPaints<'n> {
    gradients: Vec<&'n GradientPaint>,
    patterns: Vec<(&'n str, Affine)>,
}

/// The appearance that the style of object `orig` (`n` as baking left it) is written with, and the
/// outline its gradients are placed on. Gradient fills are placed on `n`'s outline, as the object
/// draws them, and the gradients of type where the type draws them ([`type_paints`]). `None` when
/// the reader wouldn't read one of them: on an object other than type, a pattern, a gradient on a
/// stroke, several gradients outside a stack ([`paint_stack`]), or one in a stack or beside a Warp
/// ([`warped_path`]) on an outline that the object's effects leave empty, or in a stack on one too
/// small for the written decimals ([`keeps_its_place`]), which has no place in the drawn look for the
/// reader to take.
fn placed_appearance<'n>(n: &Node, orig: &'n Node, defs: &GradientDefs, doc: &Document) -> Option<(Cow<'n, Appearance>, Option<BezPath>)> {
    let gradients = || orig.appearance.items.iter().filter(|i| matches!(i.paint(), Paint::Gradient(_)));
    let graded = gradients().next().is_some();
    let patterned = orig.appearance.items.iter().any(|i| matches!(i.paint(), Paint::Pattern { .. }));
    if (graded || patterned)
        && let NodeKind::Text(t) = &orig.kind
    {
        let (placed, bounds) = type_paints(n, orig, t, defs, doc)?;
        return Some((Cow::Owned(placed), Some(bounds)));
    }
    let stack = paint_stack(orig);
    if patterned || gradients().any(|i| !i.is_fill()) || (!stack && gradients().count() > 1) {
        return None;
    }
    let path = drawn_outline(n, orig);
    if graded && (stack || warped_path(orig)) {
        let bounds = path.as_ref().filter(|p| !p.is_empty())?.bounding_box();
        if stack && gradients().any(|i| matches!(i.paint(), Paint::Gradient(g) if !keeps_its_place(g, bounds))) {
            return None;
        }
    }
    Some((Cow::Borrowed(&*orig.appearance), path))
}

/// Adds the gradients and patterns that the fills and strokes in drawn look `n` paint with to `out`,
/// each at each place once in a row.
fn look_paints<'n>(n: &'n Node, out: &mut LookPaints<'n>) {
    for item in super::visible_items(n) {
        match item.paint() {
            Paint::Gradient(g) if out.gradients.last().is_none_or(|last| **last != **g) => out.gradients.push(g),
            Paint::Pattern { pattern, xf } if out.patterns.last() != Some(&(pattern.as_str(), *xf)) => out.patterns.push((pattern.as_str(), *xf)),
            _ => {}
        }
    }
    for c in n.children().into_iter().flatten() {
        look_paints(c, out);
    }
}

/// Do transforms `a` and `b` place a pattern at the same place, to a thousandth of a point at its
/// origin and a millionth in its scale?
fn same_pattern_place(a: &Affine, b: &Affine) -> bool {
    a.as_coeffs().iter().zip(b.as_coeffs()).enumerate().all(|(i, (a, b))| (a - b).abs() <= if i < 4 { 1e-6 } else { 1e-3 })
}

/// Do gradients `a` and `b` lie at the same place, to a thousandth of a point, and run the same way
/// however short they are, as the reader asks of them? The sign of an aspect ratio counts only where
/// it shows ([`GradientGeom::drawn_as`]). `false` when one of them has no place of its own.
fn same_place(a: &GradientPaint, b: &GradientPaint) -> bool {
    let place = |g: &GradientPaint| g.geom.map(|geom| geom.drawn_as(g.gradient.kind));
    let (Some(a), Some(b)) = (place(a), place(b)) else { return false };
    let near = |p: Point, q: Point| (p - q).hypot() <= 1e-3;
    let focal = match (a.focal, b.focal) {
        (Some(p), Some(q)) => near(p, q),
        (p, q) => p.is_none() && q.is_none(),
    };
    let (u, v) = (a.end - a.start, b.end - b.start);
    let same_way = u.cross(v).abs() <= 0.1 * u.dot(v);
    focal && near(a.start, b.start) && near(a.end, b.end) && same_way && (a.aspect - b.aspect).abs() <= 1e-6
}

/// The outline a path's or compound path's style places a gradient fill on.
fn object_outline(n: &Node) -> Option<BezPath> {
    match &n.kind {
        NodeKind::Path { path, .. } => Some(path.to_bezpath()),
        NodeKind::Compound { .. } => Some(compound_path(n).to_bezpath()),
        _ => None,
    }
}

/// The outline a styled path or compound path draws: `n`'s, as baking left it, when it is still a
/// path or compound path, else `orig`'s.
fn drawn_outline(n: &Node, orig: &Node) -> Option<BezPath> {
    object_outline(orig)?;
    object_outline(n).or_else(|| object_outline(orig))
}

/// Drawn art `n` with the strokes that a plain line can't draw as the filled outlines a drawn look
/// has them as ([`Writer::item`]), each fill and stroke of such a path an object of its own.
/// Brushed strokes stay strokes.
fn strokes_as_written(n: &Node) -> Node {
    let outlined = |i: &AppearanceItem| {
        matches!(i, AppearanceItem::Stroke(s) if s.visible && s.brush.is_none() && !s.paint.is_none()
            && s.width > 0.0 && s.width.is_finite() && !ai_ops::plain_stroke(s))
    };
    let mut out = n.clone();
    let path = match &n.kind {
        NodeKind::Path { path, .. } => path.clone(),
        NodeKind::Compound { .. } => compound_path(n),
        _ => {
            for c in out.children_mut().into_iter().flatten() {
                *c = Arc::new(strokes_as_written(c));
            }
            return out;
        }
    };
    if !n.appearance.items.iter().any(outlined) {
        return out;
    }
    let rule = object_rule(n);
    let mut appearance = (*n.appearance).clone();
    // An outline's box isn't its path's.
    appearance.pin_gradients(path.to_bezpath().bounding_box());
    let objects = appearance.items.into_iter().map(|item| {
        let (path, rule, item) = match item {
            AppearanceItem::Stroke(s) if outlined(&AppearanceItem::Stroke(s.clone())) => {
                let outline = vectorcraft_effects::stroke::outline_region(&path, rule, &s);
                let fill = FillLayer { opacity: s.opacity, blend: s.blend, overprint: s.overprint, ..FillLayer::new(s.paint) };
                (outline, FillRule::NonZero, AppearanceItem::Fill(fill))
            }
            item => (path.clone(), rule, item),
        };
        let kind = NodeKind::Path { path, rule, live: None, clipping: false, guide: false };
        let mut object = Node::new(n.id, kind);
        object.appearance = Appearance { items: vec![item], ..Appearance::default() }.into();
        Arc::new(object)
    });
    out.kind = NodeKind::Group { children: objects.collect(), clip: false };
    out.appearance = Appearance { effects: appearance.effects, ..Appearance::default() }.into();
    out
}

/// Give the strokes of `n` the widths, miter limits and dashes the data holds for them, to four
/// decimals ([`ai_ops::line_style`]).
fn lines_as_written(n: &mut Node) {
    let held = |v: &mut f64| *v = (*v * 1e4).round() / 1e4;
    for item in &mut n.appearance.items {
        let AppearanceItem::Stroke(s) = item else { continue };
        held(&mut s.width);
        held(&mut s.miter_limit);
        if let Some(d) = &mut s.dash {
            d.pattern.iter_mut().for_each(held);
            held(&mut d.offset);
        }
    }
}

/// Move the points of path or compound path `n` to where the data holds them, `to_art` taking them to
/// art space ([`texts::points_as_written`]).
fn outline_as_written(n: &mut Node, to_art: Affine) {
    if let NodeKind::Path { path, .. } = &mut n.kind {
        texts::points_as_written(path, to_art);
    }
    for c in n.children_mut().into_iter().flatten() {
        outline_as_written(Arc::make_mut(c), to_art);
    }
}

/// The fill rule of a path or compound path (a group's is the default).
fn object_rule(n: &Node) -> FillRule {
    match &n.kind {
        NodeKind::Path { rule, .. } | NodeKind::Compound { rule, .. } => *rule,
        _ => FillRule::NonZero,
    }
}

/// Does path or compound path `n` have a fill that paints by the even-odd rule?
fn filled_even_odd(n: &Node) -> bool {
    object_rule(n) == FillRule::EvenOdd && n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Fill(_)) && !i.paint().is_none())
}

/// Can the appearance of `n` be written as a style of its own: fills and strokes that paint without
/// effects of their own, and no Warp, Distort & Transform or Blur effect? Those are written only in
/// the Graphic Styles panel's styles, apart from those on images ([`warped_image`],
/// [`live_effects_image`]), Warps and the effects of fills and strokes on a path or compound path
/// ([`warped_path`]), Gaussian Blur on any object, Transform, Twist, Free Distort, Zig Zag
/// or Pucker & Bloat on a path or compound path painted with solid colors and no brush, and Zig Zag or
/// Pucker & Bloat with a brushed stroke.
/// With a brush, Pucker & Bloat requires the whole object to move with its outline ([`crate::import::reshapes_whole`]).
/// Gaussian Blur uses the file's radius setting, which has no linear-light option. [`object_reads`]
/// checks that the style preserves the effect's settings, and [`Writer::brushed_style_reads`] checks
/// the brushed stroke with its effects.
fn own_style_holds(n: &Node) -> bool {
    let ap = &n.appearance;
    let brushed = brushed(n);
    let path = matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
    let solid = || ap.items.iter().all(|i| i.paint().is_none() || i.paint().color().is_some());
    let panel_only = |e: &Effect| match e.id.as_str() {
        "distort.zigZag" if brushed => false,
        "distort.puckerBloat" if brushed && path => !crate::import::reshapes_whole(n, ap),
        "distort.transform" | "distort.twist" | "distort.freeDistort" | "distort.zigZag" | "distort.puckerBloat" if path && !brushed => !solid(),
        "blur.gaussian" => random_transform::flag(&e.params, "linear", false),
        id => ["warp.", "distort.", "blur."].iter().any(|p| id.starts_with(p)),
    };
    ap.items.iter().filter(|i| !i.paint().is_none()).all(|i| i.effects().is_empty()) && !ap.effects.iter().any(panel_only)
}

/// Does graphic style `g` have a fill whose paint `is` one?
fn has_fill(g: &GraphicStyle, is: impl Fn(&Paint) -> bool) -> bool {
    g.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Fill(f) if is(&f.paint)))
}

/// Can an object name graphic style `g`? The style needs a document identity to be linked.
fn objects_name(g: &GraphicStyle) -> bool {
    g.id != 0
}

/// Does the reader read `name` in a style list?
fn name_listed(name: &str) -> bool {
    name.len() <= crate::import::MAX_LISTED_NAME && crate::import::read_style_list((ps::bytes(name.as_bytes()) + "\n").as_bytes()) == [name]
}

/// `ap` with the colors its style text holds in `doc`'s color model ([`ai_ops::in_mode`]): its solid
/// colors that name no swatch the text names, and the colors of its shadows and glows. A full spot ink
/// with an RGB color for its tints ([`ai_ops::rgb_ink`]) has that color, as the style text alone is read
/// without the document's color model. An RGB document's appearance is unchanged. Gradients are left as
/// they are: the reader takes the object's own.
fn in_document_colors<'a>(doc: &Document, ap: &'a Appearance) -> Cow<'a, Appearance> {
    if doc.color_mode == ColorMode::Rgb {
        return Cow::Borrowed(ap);
    }
    let mut out = ap.clone();
    for item in &mut out.items {
        let paint = match item {
            AppearanceItem::Fill(f) => &mut f.paint,
            AppearanceItem::Stroke(s) => &mut s.paint,
        };
        let Paint::Solid { color, swatch, tint } = paint else { continue };
        match swatch.as_deref().filter(|name| *name == REGISTRATION || ai_ops::full_color(doc, name).is_some()) {
            Some(name) if *tint >= 1.0 => *color = ai_ops::rgb_ink(doc, name).unwrap_or(*color),
            Some(_) => {}
            None => *color = ai_ops::in_mode(*color, doc.color_mode),
        }
    }
    let effects = out.items.iter_mut().flat_map(|i| i.effects_mut().iter_mut());
    for e in out.effects.iter_mut().chain(effects) {
        if !matches!(e.id.as_str(), "stylize.dropShadow" | "stylize.innerGlow" | "stylize.outerGlow") {
            continue;
        }
        let mut p = vectorcraft_effects::merged_params(&e.id, &e.params);
        let color = vectorcraft_effects::color_param(&p, vectorcraft_color::Color::BLACK);
        if let Value::Object(m) = &mut p
            && let Ok(color) = serde_json::to_value(ai_ops::in_mode(color, doc.color_mode))
        {
            m.insert("color".into(), color);
            e.params = p;
        }
    }
    Cow::Owned(out)
}

/// Does the reader read object `n` written with style text `text` as it is: a path or compound
/// path with a style it reads on any object, a paint stack ([`paint_stack`]), a stroke inside or
/// outside it or of varying width ([`sided_path`]), one pattern fill
/// ([`pattern_filled`]) or Warps and effects on fills and strokes ([`warped_path`]), or a group, symbol instance, gradient mesh, blend or envelope with no fills or strokes of its own and no Zig Zag (which the reader compares with the drawn look
/// of a path or compound path), with Pucker & Bloat on a path or compound path only where the whole
/// object moves with its outline ([`crate::import::reshapes_whole`]), with effects that move the outline only where the reader reads them
/// ([`crate::import::parsed_moves_with`]), and Pucker & Bloat and Pathfinder effects only on a group
/// that doesn't clip, or an image with a style of one Warp ([`warped_image`]),
/// of Warps and Transforms with or without other effects ([`shaped_image`]) or of shadows, glows,
/// feathers and blurs ([`raster_effects_image`]) it reads on any object?
/// The reader takes an image's Warp and Transforms where it draws with them as its drawn look. A path
/// or compound path keeps its own fill rule, which the reader takes from the object and not from the
/// style. [`Writer::brushed_style_reads`] checks a brushed stroke's own brush settings. Whether the
/// reader keeps a stroke with dashes aligned to corners, which it takes only where the object draws as
/// its drawn look, is [`Writer::dashed_style`]'s and [`Writer::dashes_read`]'s. Type takes the
/// styles of [`type_reads`]. A Free Distort that would draw another outline once reopened
/// ([`distorts_apart`]) is read as it is on type only, which stays type with a warning
/// ([`Writer::with_style`]). `parsed` holds the texts already parsed, and `patterns` the patterns that
/// type's style paints with.
fn object_reads(
    doc: &Document,
    n: &Node,
    text: &str,
    parsed: &mut Parsed,
    patterns: Option<&StylePatterns>,
    look: Option<(&Node, &mut usize)>,
) -> bool {
    if !matches!(n.kind, NodeKind::Text(_)) && distorts_apart(&n.appearance) {
        return false;
    }
    let Some(st) = parsed.get(text) else { return false };
    // The object is painted with its gradient fill, wherever in the stack it is
    // ([`Writer::styled_outline`]), and its drawn look with each of several, as type's is with each
    // of its gradients.
    let own: Vec<&Paint> = n.appearance.items.iter().map(AppearanceItem::paint).filter(|p| matches!(p, Paint::Gradient(_))).collect();
    let tiles = patterns.map(|p| (&p.tiles, p.space));
    let Some(mut read) = crate::import::read_parsed_style(st, &own, matches!(n.kind, NodeKind::Text(_)), tiles) else { return false };
    if matches!(n.kind, NodeKind::Text(_)) {
        return read.plain && !read.pathfinder && !read.unplaced_gradient_stroke && type_reads(doc, n, read.appearance, patterns);
    }
    let group = matches!(n.kind, NodeKind::Group { .. });
    let instance = matches!(n.kind, NodeKind::SymbolInstance { .. });
    let image = matches!(n.kind, NodeKind::Image(_));
    let path = matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
    let live = matches!(n.kind, NodeKind::Mesh(_) | NodeKind::Blend { .. } | NodeKind::Envelope { .. });
    let zig_zag = || read.appearance.effects.iter().any(|e| e.id == "distort.zigZag");
    let image_reads = read.image_shape && (warped_image(n) || shaped_image(n)) || read.simple && raster_effects_image(n);
    if (image && !image_reads)
        || (!image && !(read.simple || read.stacked && (paint_stack(n) || sided_path(n) || pattern_filled(n)) || read.path_warp && warped_path(n)))
        || ((group || instance || live) && (!read.appearance.items.is_empty() || zig_zag()))
        || ((instance || matches!(n.kind, NodeKind::Group { clip: true, .. })) && crate::import::puckers_outline(&read.appearance.effects))
        || (!matches!(n.kind, NodeKind::Group { clip: false, .. }) && read.pathfinder)
        || (path && crate::import::puckers_outline(&read.appearance.effects) && !crate::import::reshapes_whole(n, &read.appearance))
        || !crate::import::parsed_moves_with(st, n)
    {
        return false;
    }
    if !group && !matches!(n.kind, NodeKind::Blend { .. } | NodeKind::Envelope { .. }) {
        // A path's contents are nothing: the reader keeps the object's own.
        read.appearance.contents_index = n.appearance.contents_index;
    }
    let colors = in_document_colors(doc, &n.appearance);
    let mut expected = appearance_in_path_coords(&colors, node_closure(n));
    leave_out_brush_settings(&mut expected);
    if let Some(patterns) = patterns {
        rename_style_patterns(expected.to_mut(), patterns);
    }
    let measured = |e: &Effect| e.visible && vectorcraft_effects::takes_stroke_bounds(&e.id);
    let key = vectorcraft_effects::STROKE_BOUNDS;
    if path && read.appearance.effects.iter().any(measured) {
        if let Some((look, left)) = look {
            if *left > 0 && read.appearance.has_drawn_stroke() {
                // The parsed style starts with stroke bounds off.
                crate::import::measure_with_strokes(n, &mut read.appearance, &strokes_as_written(look), &HashSet::new(), left);
            }
        } else {
            // The pattern preflight checks only the style text.
            for e in expected.to_mut().effects.iter_mut().filter(|e| measured(e) && random_transform::flag(&e.params, key, false)) {
                e.params[key] = false.into();
            }
        }
    }
    same_appearance(&read.appearance, &expected)
}

/// Take the settings of their own off the brushed strokes of `ap`, and a profile that doesn't vary the
/// width: without one, the brush draws the same whether it would follow one and wherever that starts.
/// What the pen recorded comes off too: a stroke whose brush draws differently with it isn't written with
/// the brush ([`Writer::brush_filter`]).
fn leave_out_brush_settings(ap: &mut Cow<'_, Appearance>) {
    if !ap.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some())) {
        return;
    }
    for item in &mut ap.to_mut().items {
        if let AppearanceItem::Stroke(s) = item
            && s.brush.is_some()
        {
            s.brush_options.clear();
            (s.pressure, s.tilt, s.bearing, s.rotation, s.wheel) = (None, None, None, None, None);
            if varying_profile(s).is_none() {
                (s.profile, s.profile_start, s.brush_uses_width_profile) = (None, 0.0, false);
            }
        }
    }
}

/// Is `read`, what the reader reads of the style of type `n`, the type's appearance? The reader takes
/// any style without Pathfinder effects that has a fill, a stroke or an effect and no gradient on a
/// stroke whose place the drawn look can't tell, with its characters where the style has them, and with
/// `patterns` any of these by the name its definition is written under, at its place.
fn type_reads(doc: &Document, n: &Node, mut read: Appearance, patterns: Option<&StylePatterns>) -> bool {
    // The reader leaves the style, and its link, off type when it reads nothing in it.
    if read.items.is_empty() && read.effects.is_empty() {
        return false;
    }
    let mut expected = in_document_colors(doc, &n.appearance);
    if let Some(patterns) = patterns {
        rename_style_patterns(expected.to_mut(), patterns);
    }
    // An untouched placement isn't in an appearance's data, so one that the written numbers move
    // by less than they are rounded to is compared as the object's.
    let painting = expected.items.iter().filter(|i| !i.paint().is_none());
    for (got, want) in read.items.iter_mut().zip(painting) {
        if let (Paint::Pattern { pattern, xf }, Paint::Pattern { pattern: name, xf: at }) = (got.paint_mut(), want.paint())
            && pattern == name
            && same_pattern_place(xf, at)
        {
            *xf = *at;
        }
    }
    same_appearance(&read, &expected)
}

/// Use the definition names that the reader sees, including names shortened for the file.
fn rename_style_patterns(appearance: &mut Appearance, patterns: &StylePatterns) {
    for item in &mut appearance.items {
        if let Paint::Pattern { pattern, .. } = item.paint_mut()
            && let Some(written) = patterns.names.get(pattern.as_str())
        {
            pattern.clone_from(written);
        }
    }
}

/// Does `ap` hold a Free Distort that bends the whole outline (map `version` 0 or none) and draws
/// another outline with `version` 1, which the reader gives every Free Distort: one onto corners
/// that make no parallelogram, or any with a later effect that works from each anchor or segment,
/// as only `version` 0 splits the outline into pieces? Pucker & Bloat at 0 and Round Corners at 0
/// leave the outline as it is; Zig Zag at 0 still draws a curve through its ridges. A Warp or Twist
/// moves every point of the outline by one map, in pieces of its own, so it draws the same outline
/// but for the rounding of those pieces, and doesn't count. A hidden effect counts, as it can be
/// shown again, and so does one after a Convert to Shape, whose shape has none of the pieces, as
/// the Convert to Shape can be hidden. A fill's or stroke's own effects come after the whole object's, as they are drawn.
/// Those of a fill or stroke whose paint is None don't count: its style text leaves it out
/// ([`Writer::style_text`]).
fn distorts_apart(ap: &Appearance) -> bool {
    let apart = |own: &[Effect]| {
        let mut split = false;
        ap.effects.iter().chain(own).any(|e| {
            let params = || vectorcraft_effects::merged_params(&e.id, &e.params);
            match e.id.as_str() {
                "distort.freeDistort" => {
                    split |= vectorcraft_effects::map_version(&e.params) == 0;
                    split && !crate::import::affine_corners(&params())
                }
                "distort.puckerBloat" => split && num(&params(), "amount") != Some(0.0),
                "stylize.roundCorners" => split && num(&params(), "radius").is_none_or(|r| r > 0.0),
                "distort.roughen" | "distort.tweak" | "distort.zigZag" => split,
                _ => false,
            }
        })
    };
    apart(&[]) || ap.items.iter().any(|i| !i.paint().is_none() && apart(i.effects()))
}

/// Whether every subpath of `bp` is closed (`Some(true)`), every subpath is open (`Some(false)`),
/// or the path is empty or mixes open and closed subpaths (`None`).
fn bezpath_closure(bp: &BezPath) -> Option<bool> {
    #[cfg(test)]
    OUTLINES_READ.set(OUTLINES_READ.get() + 1);
    let subs = subpaths(bp);
    if subs.is_empty() {
        return None;
    }
    let first = subs[0].1;
    subs.iter().all(|&(_, closed)| closed == first).then_some(first)
}

/// Uniform closure of path/compound node `n`: `Some(true)` when all subpaths are closed,
/// `Some(false)` when all are open, `None` when empty, mixed, or not a path/compound.
fn node_closure(n: &Node) -> Option<bool> {
    let mut saw = false;
    let mut all_closed = true;
    let mut any_closed = false;
    let mut visit = |path: &craft_geom::PathData| {
        for sp in &path.subpaths {
            saw = true;
            any_closed |= sp.closed;
            all_closed &= sp.closed;
        }
    };
    match &n.kind {
        NodeKind::Path { path, .. } => visit(path),
        NodeKind::Compound { children, .. } => {
            for c in children {
                if let NodeKind::Path { path, .. } = &c.kind {
                    visit(path);
                }
            }
        }
        _ => return None,
    }
    if !saw {
        None
    } else if all_closed {
        Some(true)
    } else if !any_closed {
        Some(false)
    } else {
        None
    }
}

/// Appearance with closed strokes' `profile_start` rotated into path coordinates (and open
/// strokes' ignored `profile_start` zeroed) to match `.ai` style read-back. A brushed stroke
/// with constant widths also ignores its start on mixed subpaths.
fn appearance_in_path_coords(ap: &Appearance, closed: Option<bool>) -> Cow<'_, Appearance> {
    let needs = ap.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(s) if s.profile_start_norm() > 0.0));
    if !needs {
        return Cow::Borrowed(ap);
    }
    let mut out = ap.clone();
    for item in &mut out.items {
        if let AppearanceItem::Stroke(st) = item {
            let ps = st.profile_start_norm();
            if ps > 0.0 {
                match closed {
                    Some(true) => {
                        if let Some(p) = &st.profile {
                            st.profile = Some(p.shifted_by(ps));
                            st.profile_start = 0.0;
                        }
                    }
                    Some(false) => {
                        st.profile_start = 0.0;
                    }
                    None if st.brush.is_some() && st.profile.as_ref().is_some_and(|p| p.is_even()) => {
                        st.profile_start = 0.0;
                    }
                    None => {}
                }
            }
        }
    }
    Cow::Owned(out)
}

/// The effects of an object in the order its chain lists them: the ones before the stack of its fills
/// and strokes, and the ones after it. The Pathfinder effects come first, in their order, ahead of a
/// shadow or other effect listed before them: they run first wherever they are listed, so the art draws
/// the same, and the reader takes them only there. Those up to the first that applies after the paint
/// ([`vectorcraft_effects::applies_after_paint`]) come before the stack. `None` when a later one would draw
/// something else after the paint than on the members, as the two have no order in the file.
fn chain_order(effects: &[Effect]) -> Option<(Vec<&Effect>, Vec<&Effect>)> {
    let (mut before, others): (Vec<&Effect>, Vec<&Effect>) = effects.iter().partition(|e| vectorcraft_effects::is_pathfinder(&e.id));
    let on_members = before.iter().take_while(|e| !vectorcraft_effects::applies_after_paint(e)).count();
    let mut after = before.split_off(on_members);
    if after.iter().any(|e| vectorcraft_effects::after_paint_matters(&e.id) && !vectorcraft_effects::applies_after_paint(e)) {
        return None;
    }
    after.extend(others);
    Some((before, after))
}

/// Do appearances `a` and `b` draw the same, as the reader reads one written from the other: the
/// fills and strokes that paint, within the written numbers' precision, and the effects in the order
/// they are written ([`chain_order`]) with their settings filled in from their defaults (blending modes
/// in any case, colors as colors). A width profile that a stroke's brush doesn't follow doesn't draw,
/// and the reader gives it none. One as wide as the stroke all along is read only with a brush whose
/// width follows the pen ([`Writer::brush_filter`]), so it isn't compared.
pub(in crate::ai_editing) fn same_appearance(a: &Appearance, b: &Appearance) -> bool {
    let norm = |ap: &Appearance| -> Value {
        let mut ap = ap.clone();
        let ci = ap.contents_index.unwrap_or(0).min(ap.items.len());
        let below = ap.items.iter().take(ci).filter(|i| !i.paint().is_none()).count();
        ap.items.retain(|i| !i.paint().is_none());
        ap.contents_index = (below > 0).then_some(below);
        for i in &mut ap.items {
            if let AppearanceItem::Stroke(st) = i
                && st.brush.is_some()
                && (!st.brush_uses_width_profile || varying_profile(st).is_none())
            {
                (st.profile, st.profile_start, st.brush_uses_width_profile) = (None, 0.0, false);
            }
        }
        // The writer shortens repeated dash lists without changing their painted period.
        // Compare those representations equally so a linked style can stay live.
        for i in &mut ap.items {
            if let AppearanceItem::Stroke(st) = i
                && let Some(d) = st.dash.as_mut().filter(|d| d.is_dashed())
                && let Some(pattern) = ai_ops::written_dashes(d).map(<[f64]>::to_vec)
            {
                d.pattern = pattern;
            }
        }
        if let Some((before, after)) = chain_order(&ap.effects) {
            ap.effects = before.into_iter().chain(after).cloned().collect();
        }
        let is_brushed = |i: &AppearanceItem| matches!(i, AppearanceItem::Stroke(st) if st.visible && st.brush.is_some());
        let any_brushed = ap.items.iter().any(is_brushed);
        for e in &mut ap.effects {
            e.params = normalized_params(e, any_brushed);
        }
        for i in &mut ap.items {
            let brushed = is_brushed(i);
            for e in i.effects_mut() {
                e.params = normalized_params(e, brushed);
            }
        }
        serde_json::to_value(&ap).unwrap_or(Value::Null)
    };
    near(&norm(a), &norm(b))
}

/// Effect `e`'s settings with its defaults filled in, its blending mode in lower case and its color as
/// `#rrggbb`. A Warp's or Free Distort's map `version` is left out: the file holds the effect's
/// settings, and the reader gives every one it reads the newest map, so a warp saved before the
/// version existed is written with its settings as before. An object whose Free Distort would draw
/// another way is told apart by [`distorts_apart`]. A switch that the defaults leave out
/// ([`vectorcraft_effects::is_optional_switch`]) counts only when it is on; the reader infers a Warp's or
/// Twist's `strokeBounds` from the drawn look. A Feather's `wide` is left out too: the file holds
/// its radius alone, and the reader gives every one it reads the wide fade. A Pathfinder effect's Pathfinder Options are the
/// ones it draws with, the defaults where it holds none, and no Divide and Outline Will Remove
/// Unpainted Artwork for an operation that doesn't use it. Its precision is the text of the number
/// written for it, which [`near`] compares exactly: precisions a few thousandths of a point apart are
/// different settings, and one scaled and scaled back is the same.
/// An explicit Transform `stackOrder: "below"` is left out when no brushed stroke is painted,
/// since the reader omits it and only brushed strokes paint differently with it set; `"above"` stays.
/// A number stored as text and a switch stored as a number are the ones that the effect draws with
/// ([`vectorcraft_effects::drawn_params`]).
fn normalized_params(e: &Effect, brushed: bool) -> Value {
    let mut p = vectorcraft_effects::drawn_params(&e.id, &e.params);
    if let Value::Object(m) = &mut p {
        m.retain(|key, v| !vectorcraft_effects::is_optional_switch(&e.id, key) || *v == Value::Bool(true));
    }
    if vectorcraft_effects::takes_pathfinder_options(&e.id) {
        let mut options = vectorcraft_effects::PathfinderEffectOptions::from_params(&p);
        options.remove_unpainted &= crate::import::pathfinder_removes_unpainted(&e.id);
        if let (Value::Object(m), Value::Object(options)) = (&mut p, options.to_params()) {
            m.extend(options);
        }
        p["precision"] = Value::String(format!("{:.4}", crate::import::pathfinder_precision(options.precision)));
        p[vectorcraft_effects::PATHFINDER_AFTER_PAINT] = Value::Bool(vectorcraft_effects::applies_after_paint(e));
    }
    if vectorcraft_effects::takes_map_version(&e.id)
        && let Value::Object(m) = &mut p
    {
        m.remove("version");
    }
    if e.id == "stylize.feather"
        && let Value::Object(m) = &mut p
    {
        m.remove("wide");
    }
    if e.id == "distort.transform"
        && !brushed
        && let Value::Object(m) = &mut p
        && m.get("stackOrder").and_then(Value::as_str) == Some("below")
    {
        m.remove("stackOrder");
    }
    if let Some(m) = word(&p, "mode") {
        p["mode"] = Value::String(m);
    }
    if p.get("color").is_some() {
        p["color"] = Value::String(vectorcraft_effects::color_param(&p, vectorcraft_color::Color::BLACK).to_hex());
    }
    for key in ["shade", "source", "joins", "points", "orientation"] {
        if let Some(w) = word(&p, key) {
            p[key] = Value::String(w);
        }
    }
    p
}

/// How far apart two numbers may read in [`near`]: a number written to 4 decimals, then converted
/// from a fraction to a percentage (`5e-3`) or from radians to degrees (`3e-3`).
const NEAR: f64 = 6e-3;

/// Are the ellipses of radial gradients placed at `a` and `b` as long and as wide, but for the
/// written numbers' precision? The reader names the longer axis first, the document either.
fn same_ellipse(a: &GradientGeom, b: &GradientGeom) -> bool {
    let radii = |g: &GradientGeom| {
        let (along, across) = (g.length(), g.length() * g.aspect.abs());
        (along.max(across), along.min(across))
    };
    let ((long_a, short_a), (long_b, short_b)) = (radii(a), radii(b));
    let within = NEAR + 1e-6 * long_b;
    (long_a - long_b).abs() <= within && (short_a - short_b).abs() <= within.min(0.1 * short_b)
}

/// JSON values equal but for numbers within the written numbers' precision.
pub(super) fn near(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => match (x.as_f64(), y.as_f64()) {
            (Some(x), Some(y)) => (x - y).abs() <= NEAR,
            _ => x == y,
        },
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(x, y)| near(x, y)),
        (Value::Object(x), Value::Object(y)) => x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| near(v, w))),
        _ => a == b,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A square linked to a graphic style counts for each object that has the opacity mask with it, and is found
    /// once as an object that may have an art style.
    #[test]
    fn linked_objects_in_shared_masks_count_for_each_use() {
        let mut ids = Document::new(100.0, 100.0);
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let mut linked = Node::path(ids.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look);
        linked.extras_mut().graphic_style = Some(7);
        for row in vectorcraft_doc::shared_mask_art::rows(&mut ids, &linked) {
            let uses = row.copies << row.shared;
            let mut doc = Document::new(100.0, 100.0);
            doc.layers = vec![Arc::new(row.art)];
            assert_eq!(style_links(&doc), uses, "{}", row.name);
            assert_eq!(id_counts_with_masks(&doc.layers).get(&linked.id), Some(&uses), "{}", row.name);
            let styled = styled_in(&doc.layers, |_| true, true);
            assert_eq!(styled.keys().collect::<Vec<_>>(), [&linked.id], "{}", row.name);

            // A path that no style holds loses an effect only where `loses` says so.
            let art = &doc.layers[0];
            let loses: [fn(&Node) -> bool; 2] = [|_| true, |_| false];
            let lost = loses.map(|loses| unstyled_path(art, None, false, loses, &mut HashSet::new()));
            assert_eq!(lost, [true, false], "{}", row.name);
            assert!(!unstyled_path(art, Some(&styled), false, |_| true, &mut HashSet::new()), "{}", row.name);
        }
    }

    /// An instance of a symbol, a group with a Pathfinder effect and the style of type in an envelope are each
    /// found in shared opacity masks.
    #[test]
    fn searches_for_styles_look_into_shared_masks() {
        use vectorcraft_doc::CharStyle;
        use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions, WARP_NET};

        let mut doc = Document::new(100.0, 100.0);
        let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::IDENTITY });
        let mut united = Node::group(doc.alloc_id(), vec![Arc::new(instance.clone())]);
        united.appearance.effects = vec![vectorcraft_effects::new_effect("pathfinder.add", &serde_json::json!({})).unwrap()];
        let mut text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(0.0, 0.0), "A", CharStyle::default()))));
        text.extras_mut().graphic_style = Some(7);
        let arc = EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: WARP_NET };
        let kind = NodeKind::Envelope {
            content: vec![Arc::new(text)],
            kind: Box::new(arc),
            fidelity: 50.0,
            editing: false,
            options: EnvelopeOptions::NEW,
            frame: Box::default(),
        };
        let envelope = Node::new(doc.alloc_id(), kind);
        for object in [&instance, &united, &envelope] {
            for row in vectorcraft_doc::shared_mask_art::rows(&mut doc, object) {
                let what = format!("object {:?}, {}", object.id, row.name);
                let is = |other: &Node| object.id == other.id;
                let art = Arc::new(row.art);
                assert_eq!(places(&art, &HashSet::from(["Dot"])), is(&instance) || is(&united), "{what}");
                assert!(!places(&art, &HashSet::from(["Other"])), "{what}");
                let groups: HashSet<NodeId> = is(&united).then_some(united.id).into_iter().collect();
                assert_eq!(pathfinder_groups(std::iter::once(&art)), groups, "{what}");
                let mut linked = HashSet::new();
                links_in_envelopes(&art, &mut HashSet::new(), &mut linked);
                assert_eq!(linked, if is(&envelope) { HashSet::from([7]) } else { HashSet::new() }, "{what}");
            }
        }
    }

    /// A group with a drop shadow takes an art style around a repeat of a square with one fill. It takes
    /// none around a repeat of a square with two fills or a Repeater, nor with an Offset Path, which
    /// changes the outlines of its members.
    #[test]
    fn a_group_takes_an_art_style_around_a_repeat_of_plain_art() {
        use craft_geom::shapes;
        let square = |size: f64, fills: usize| {
            let fill = AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK)));
            let look = Appearance { items: vec![fill; fills], ..Appearance::default() };
            Arc::new(Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, size, size)), look))
        };
        let grid = |fills: usize| RepeatSpec::grid(vec![square(5.0, fills)], 8.0, 12.0);
        let shadow = ("stylize.dropShadow", serde_json::json!({}));
        let offset = ("path.offsetPath", serde_json::json!({"offset": 3.0}));
        let cases = [
            ("a grid", grid(1), &shadow, true),
            ("a grid of a square with two fills", grid(2), &shadow, false),
            ("a Repeater", RepeatSpec::repeater(vec![square(5.0, 1)], square(50.0, 1)), &shadow, false),
            ("a grid, with an Offset Path", grid(1), &offset, false),
        ];
        for (what, repeat, (effect, params), styled) in cases {
            let mut n = Node::group(NodeId(2), vec![Arc::new(Node::new(NodeId(3), NodeKind::Repeat(repeat)))]);
            n.appearance.effects = vec![vectorcraft_effects::new_effect(effect, params).unwrap()];
            assert_eq!(styled_group(&n, true), styled, "{what}");
        }
    }

    /// A radial or diamond gradient with a negative aspect ratio is at the same place as one with the
    /// ratio's size, which is what a Transform effect makes of it. A conic one sweeps the other way.
    #[test]
    fn a_gradient_with_a_negative_aspect_ratio_is_where_it_is_drawn() {
        let graded = |kind: GradientKind, aspect: f64| {
            let geom = GradientGeom { start: Point::new(50.0, 50.0), end: Point::new(90.0, 50.0), aspect, focal: None };
            GradientPaint { geom: Some(geom), ..GradientPaint::new(Gradient { kind, ..Gradient::default() }) }
        };
        let filled = |g: GradientPaint| {
            let fill = AppearanceItem::Fill(FillLayer::new(Paint::Gradient(Box::new(g))));
            let shape = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
            Node::path(NodeId(7), shape, Appearance { items: vec![fill], ..Appearance::default() })
        };
        for (kind, alike) in [(GradientKind::Radial, true), (GradientKind::Diamond, true), (GradientKind::Conic, false)] {
            let stays = |look: f64, own: f64| gradient_stays(&filled(graded(kind, look)), &filled(graded(kind, own)));
            let found = [stays(0.5, -0.5), stays(-0.5, 0.5), stays(-0.5, -0.5), stays(0.5, -0.4)];
            assert_eq!(found, [alike, alike, true, false], "{kind:?}");
        }
        for kind in [GradientKind::Radial, GradientKind::Diamond] {
            let own = graded(kind, -0.5);
            let mut moved = own.clone();
            moved.transform(kurbo::Affine::translate((5.0, 0.0)));
            assert!(!same_place(&moved, &own), "{kind:?}: moved");
            moved.transform(kurbo::Affine::translate((-5.0, 0.0)));
            assert!(same_place(&moved, &own), "{kind:?}: moved back: {:?}", moved.geom);
        }
    }

    /// Only a written live brush style warns that its drawn look omits the fade.
    #[test]
    fn a_fade_warning_requires_a_written_live_style() {
        use craft_geom::shapes;
        use vectorcraft_brush::{ArtBrush, Brush, BrushKind};
        use vectorcraft_color::Color;
        let mut doc = Document::new(300.0, 200.0);
        let art = Node::path(
            doc.alloc_id(),
            shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 8.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 1.0),
        );
        let look = Node::group(doc.alloc_id(), std::iter::repeat_n(Arc::new(art.clone()), 4).collect());
        let brush = Brush { name: "Ribbon".into(), kind: BrushKind::Art(ArtBrush { art, ..ArtBrush::default() }) };
        vectorcraft_brush::store(&mut doc, &[brush]);
        let mut orig = Node::path(
            doc.alloc_id(),
            shapes::line((20.0, 50.0).into(), (180.0, 60.0).into()),
            Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0),
        );
        orig.appearance.stroke_mut().unwrap().brush = Some("Ribbon".into());
        orig.appearance.effects = vec![vectorcraft_effects::new_effect("stylize.feather", &serde_json::json!({"radius": 2.0})).unwrap()];
        for (limit, expected) in [(0, Styling::NoRoom), (2, Styling::Cut), (usize::MAX, Styling::Written)] {
            let mut w = Writer::new(&doc, kurbo::Affine::IDENTITY, (0.0, 0.0));
            let name = w.object_style(&look, &orig).unwrap();
            w.max_objects = limit;
            let copies = w.copies_left;
            assert!(w.styled_object(&look, &orig, &name, None, copies, None) == expected);
            assert_eq!(w.warnings.iter().any(|s| s == super::super::brushes::BRUSH_EFFECTS), expected == Styling::Written);
        }
    }

    /// At every raster effects resolution, the longest Gaussian Blur radius and a short one are written
    /// so that the reader's radius is no longer than the longest it takes, and within `1e-6` pt.
    #[test]
    fn a_blur_reads_back_at_every_resolution() {
        for ppi in (1..=2400).map(f64::from) {
            for radius in [1000.0, 10.0, 0.1] {
                let mut d = Entries::default();
                d.real_places("blur", blur_deviation(radius, ppi), BLUR_PLACES);
                let written: f64 = d.0.split(' ').next().unwrap().parse().unwrap();
                let read = written * (2.0 * 72.0 / ppi);
                assert!(read <= 1000.0 && (read - radius).abs() < 1e-6, "{radius} pt at {ppi} ppi: {read}");
            }
        }
    }

    /// A style text after its name: a stroke `width` pt wide.
    fn stroke_style(width: usize) -> String {
        format!(
            "/ActiveStyle :\n/CompoundFilter :\n(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n\
                /CompoundFilter :\n(Stack Style Filter) 0 0 /Filter ,\n1 /Visible ,\n/BasicFilter :\n(Stroke Style Filter) 0 0 /Filter ,\n1 /Visible ,\n\
                2 /FillOrStroke ,\n/Dictionary : /NotRecorded ,\n/StrokeStyle : 0 R\n0 0 0 0 0 0 1 XA\n0 J 0 j {width} w 10 M []0 d\n0 XR\n1 0 Xd\n/Def ;\n (StrokeStyle) ,\n\
                ; /Dict ;\n /Part ,\n/BasicFilter :\n(Conduit Filter) 0 0 /Filter ,\n1 /Visible ,\n;\n /Part ,\n;\n"
        )
    }

    /// `text` parsed on its own, as the reader parses it.
    fn fresh(text: &str) -> String {
        format!("{:?}", crate::import::parse_art_style(known_style("x", text).as_bytes(), "x", 72.0))
    }

    /// Art taken back out gives back the reader's checks its live objects took, however the art was
    /// written, but not those of the live objects in a definition it wrote first, which stays.
    #[test]
    fn art_taken_back_out_gives_back_its_checks() {
        // GUARDS: a rejected opacity mask kept the checks of the paths in it, so later type with a Warp
        // was written as its outlines.
        let doc = vectorcraft_doc::Document::new(200.0, 100.0);
        let mut w = Writer::new(&doc, craft_geom::Affine::IDENTITY, (0.0, 0.0));
        let full = w.checks_left;
        let art = w.charges();
        w.checks_left -= 1;
        let definition = w.charges();
        w.checks_left -= 1;
        w.keep_since(definition);
        w.checks_left -= 1;
        w.give_back(art, "");
        assert_eq!(w.checks_left, full - 1, "the definition's check stays taken");
        let next = w.charges();
        w.checks_left -= 2;
        w.give_back(next, "");
        assert_eq!(w.checks_left, full - 1, "nothing of the later art stays taken");
    }

    /// A group too large for the reader to compare with its drawn look doesn't fit, and takes nothing
    /// from what the objects after it may use. A small one takes what its effect makes.
    #[test]
    fn a_group_too_large_to_compare_leaves_the_limit_to_other_objects() {
        let doc = Document::new(200.0, 100.0);
        let mut w = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
        let group = |id: u64, count: usize| {
            let square = craft_geom::shapes::rectangle(Rect::new(10.0, 10.0, 50.0, 40.0));
            let black = Paint::solid(vectorcraft_color::Color::BLACK);
            let square = Arc::new(Node::path(NodeId(1), square, Appearance::basic(black, Paint::None, 0.0)));
            let mut group = Node::group(NodeId(id), vec![square; count]);
            group.appearance.effects.push(Effect { id: "distort.puckerBloat".into(), params: serde_json::json!({"amount": 20.0}), visible: true });
            group
        };
        let full = w.work_left().anchors();
        // Each square is an object of four segments.
        assert!(!w.outline_fits(&group(2, crate::import::MAX_OUTLINE_LINES / 5 + 1)));
        assert_eq!(w.work_left().anchors(), full, "the large group takes nothing");
        assert!(w.outline_fits(&group(3, 2)));
        assert!(w.work_left().anchors() < full, "the small one takes what its effect makes");
    }

    /// An object whose copies don't fit gives back what its outline took before, and one that had taken
    /// that for an earlier look at it keeps it taken.
    #[test]
    fn an_object_whose_copies_do_not_fit_gives_back_what_its_outline_took() {
        let doc = Document::new(200.0, 100.0);
        let square = craft_geom::shapes::rectangle(Rect::new(10.0, 10.0, 50.0, 40.0));
        let mut n = Node::path(NodeId(1), square, Appearance::basic(Paint::solid(vectorcraft_color::Color::BLACK), Paint::None, 0.0));
        for (id, params) in
            [("distort.puckerBloat", serde_json::json!({"amount": 20.0})), ("distort.transform", serde_json::json!({"moveH": 10.0, "copies": 3}))]
        {
            n.appearance.effects.push(vectorcraft_effects::new_effect(id, &params).unwrap());
        }
        let lines = 1_000_000;
        let once = vectorcraft_effects::EffectWork::new(100_000, lines).work_out(&n).unwrap().anchors();
        assert!(once > 0);
        for (again, left) in [(false, once), (true, 0)] {
            let mut w = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
            w.effect_work = vectorcraft_effects::EffectWork::new(once, lines);
            if again {
                assert!(w.outline_fits(&n));
            }
            let fitted = w.outlines_fit.get(&n.id).copied();
            assert!(w.outline_fits(&n));
            let start = *w.work_left();
            assert_eq!(start.anchors(), 0, "looked at again: {again}");
            assert!(w.copies_after(&n).is_none());
            assert!(w.warnings.iter().any(|s| s == COPY_WORK), "{:?}", w.warnings);
            w.work_back(n.id, fitted, start);
            assert_eq!(w.work_left().anchors(), left, "looked at again: {again}");
            assert_eq!(w.outlines_fit.contains_key(&n.id), again);
        }
    }

    /// An object of a mask whose style doesn't fit within the object limit gives back the comparisons and
    /// the effect work that its pages took.
    #[test]
    fn an_object_past_the_object_limit_gives_back_what_its_mask_pages_took() {
        let doc = Document::new(200.0, 100.0);
        let square = craft_geom::shapes::rectangle(Rect::new(10.0, 10.0, 50.0, 40.0));
        let look = Node::path(NodeId(1), square, Appearance::basic(Paint::solid(vectorcraft_color::Color::BLACK), Paint::None, 0.0));
        let mut orig = look.clone();
        let offset = serde_json::json!({"offset": 8.0, "joins": "miter", "miterLimit": 4.0});
        orig.appearance.effects.push(vectorcraft_effects::new_effect("path.offsetPath", &offset).unwrap());
        let left = |max: Option<usize>| {
            let mut w = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
            w.max_objects = max.unwrap_or(w.max_objects);
            w.mask_pages.insert(orig.id, 10);
            w.with_object_style(&look, &orig);
            (w.body.contains("XW"), w.effect_work, w.mask_comparisons_left, w.outlines_fit.contains_key(&orig.id))
        };
        let full = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
        let (written, work, comparisons, known) = left(None);
        assert_eq!((written, comparisons, known), (true, full.mask_comparisons_left - 10, true));
        assert!(work.anchors() < full.effect_work.anchors());
        for max in [0, 1] {
            assert_eq!(left(Some(max)), (false, full.effect_work, full.mask_comparisons_left, false), "room for {max}");
        }
    }

    /// A definition taken back out gives back what the copies of a Transform in it took of the
    /// reader's checks.
    #[test]
    fn a_definition_taken_back_out_gives_back_its_copy_checks() {
        let doc = Document::new(200.0, 100.0);
        let mut w = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
        let effect = Effect { id: "distort.transform".into(), params: serde_json::json!({"copies": 2, "moveH": 10.0}), visible: true };
        let black = Paint::solid(vectorcraft_color::Color::BLACK);
        let appearance = Appearance { effects: vec![effect], ..Appearance::basic(black, Paint::None, 0.0) };
        let square = craft_geom::shapes::rectangle(Rect::new(10.0, 10.0, 50.0, 40.0));
        let copied = Node::path(NodeId(1), square, appearance);
        let full = w.copies_left;
        let mark = w.definitions_mark();
        let definition = w.charges();
        w.copies_left = w.copies_left.after_written(&copied).expect("its copies fit");
        w.keep_since(definition);
        assert_ne!(w.copies_left, full, "the definition takes a check");
        w.definitions_rollback(mark);
        assert_eq!(w.copies_left, full, "and gives it back");
    }

    /// Type is compared with its strokes as the file holds them: their widths, miter limits and dashes to
    /// four decimals.
    #[test]
    fn strokes_are_compared_with_the_lengths_written() {
        use vectorcraft_color::Color;
        use vectorcraft_doc::Dash;
        let dash = |pattern: [f64; 2], offset| Some(Dash { pattern: pattern.to_vec(), offset, align_corners: true });
        let line = |width, miter_limit, dash| {
            AppearanceItem::Stroke(StrokeLayer { miter_limit, dash, ..StrokeLayer::new(Paint::solid(Color::BLACK), width) })
        };
        let with = |item| Node::path(NodeId(5), craft_geom::PathData::default(), Appearance { items: vec![item], ..Appearance::default() });
        let mut n = with(line(1.500_04, 3.999_96, dash([3.000_04, 2.333_36], 0.000_06)));
        lines_as_written(&mut n);
        assert_eq!(n.appearance, with(line(1.5, 4.0, dash([3.0, 2.333_4], 0.000_1))).appearance);
    }

    /// A look is compared as it is written: a stroke with dashes aligned to corners as a filled outline
    /// with the stroke's opacity, over the path's fill and under its plain stroke, in a group with the
    /// path's own opacity. A path with a plain stroke alone stays as it is.
    #[test]
    fn a_look_is_compared_with_its_strokes_outlined() {
        use vectorcraft_color::Color;
        use vectorcraft_doc::Dash;
        let path = craft_geom::shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 40.0));
        let dash = Some(Dash { pattern: vec![6.0, 4.0], offset: 0.0, align_corners: true });
        let aligned = StrokeLayer { dash, opacity: 0.5, ..StrokeLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), 2.0) };
        let fill = AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK)));
        let line = AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 1.0));
        let look = |items: Vec<AppearanceItem>| {
            let mut n = Node::path(NodeId(5), path.clone(), Appearance { items, ..Appearance::default() });
            n.opacity = 0.75;
            Node::group(NodeId(4), vec![Arc::new(n)])
        };
        let drawn = strokes_as_written(&look(vec![fill.clone(), AppearanceItem::Stroke(aligned.clone()), line.clone()]));
        let [group] = drawn.children().unwrap().as_slice() else { panic!("{drawn:?}") };
        assert_eq!(group.opacity, 0.75);
        let [under, outline, over] = group.children().unwrap().as_slice() else { panic!("{group:?}") };
        assert_eq!((&under.appearance.items, under.path_data()), (&vec![fill], Some(&path)));
        assert_eq!((&over.appearance.items, over.path_data()), (&vec![line.clone()], Some(&path)));
        let region = vectorcraft_effects::stroke::outline_region(&path, FillRule::NonZero, &aligned);
        assert!(!region.is_empty());
        assert_eq!(outline.path_data(), Some(&region));
        let [AppearanceItem::Fill(f)] = outline.appearance.items.as_slice() else { panic!("{outline:?}") };
        assert_eq!((&f.paint, f.opacity), (&aligned.paint, 0.5));

        let plain = strokes_as_written(&look(vec![line]));
        assert!(matches!(plain.children().unwrap()[0].kind, NodeKind::Path { .. }), "{plain:?}");
    }

    /// A save that checks more distinct style texts than [`Parsed`] keeps, stroke styles and texts
    /// that aren't styles, keeps at most [`MAX_PARSED`] texts and [`MAX_PARSED_BYTES`] bytes, and each
    /// check still gives the text's own parse, kept or not, the first time and again.
    #[test]
    fn parsed_styles_kept_in_a_save_stay_within_the_limits() {
        let mut parsed = Parsed::default();
        for i in 0..MAX_PARSED + 100 {
            let text = if i % 2 == 0 { stroke_style(i + 1) } else { format!("not a style {i}") };
            let got = format!("{:?}", parsed.get(&text).cloned());
            assert_eq!(got, fresh(&text), "{i}");
            assert_eq!(format!("{:?}", parsed.get(&text).cloned()), got, "{i}");
            assert!(parsed.kept.len() <= MAX_PARSED && parsed.bytes <= MAX_PARSED_BYTES, "{i}: {} texts", parsed.kept.len());
        }
        assert_eq!(parsed.kept.len(), MAX_PARSED);
        for i in [0, 1, MAX_PARSED - 1, MAX_PARSED, MAX_PARSED + 98, MAX_PARSED + 99] {
            let text = if i % 2 == 0 { stroke_style(i + 1) } else { format!("not a style {i}") };
            assert_eq!(format!("{:?}", parsed.get(&text).cloned()), fresh(&text), "{i}");
        }

        let mut parsed = Parsed::default();
        let long = |i: usize| format!("{i} {}", "x".repeat(1 << 20));
        for i in 0..MAX_PARSED_BYTES / (1 << 20) + 4 {
            assert_eq!(format!("{:?}", parsed.get(&long(i)).cloned()), fresh(&long(i)), "{i}");
            assert!(parsed.bytes <= MAX_PARSED_BYTES, "{i}: {} bytes", parsed.bytes);
            assert_eq!(parsed.bytes, parsed.kept.keys().map(String::len).sum::<usize>());
        }
        assert!(parsed.kept.len() < MAX_PARSED_BYTES / (1 << 20));
    }

    /// An image with a Transform that draws as its drawn look has a style while a check is left. With
    /// none left it isn't compared and has none, and a comparison that fails takes the last one.
    /// An image in the mask of a styled group's member takes the pages it is on.
    #[test]
    fn an_image_is_compared_with_its_look_only_with_a_check_left() {
        use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, SampleType, encode};
        let mut doc = Document::new(200.0, 100.0);
        let red = Image::from_raw(1, 1, ChannelLayout::Rgb, SampleType::U8, vec![255, 0, 0]).unwrap();
        let blob = vectorcraft_doc::ImageBlob::png(encode(&red, Format::Png, &EncodeOptions::default()).unwrap());
        let key = blob.content_key();
        doc.images.insert(key.clone(), blob);
        let at = |x: f64| {
            let xf = kurbo::Affine::new([40.0, 0.0, 0.0, 40.0, x, 10.0]);
            let im = ImageObject { key: key.clone(), width: 1, height: 1, xf, link: None, placement: Default::default(), pixels: None };
            Node::new(NodeId(7), NodeKind::Image(Box::new(im)))
        };
        let mut orig = at(20.0);
        let moved = vectorcraft_effects::new_effect("distort.transform", &serde_json::json!({"moveH": 50.0})).unwrap();
        orig.appearance = Appearance { effects: vec![moved], ..Appearance::default() }.into();
        // The checks left, the look, whether the image has a style and the checks left after.
        for (left, x, styled, after) in [(1, 70.0, true, 1), (0, 70.0, false, 0), (1, 20.0, false, 0)] {
            let mut w = Writer::new(&doc, kurbo::Affine::IDENTITY, (0.0, 0.0));
            w.checks_left = left;
            assert_eq!(w.object_style(&at(x), &orig).is_some(), styled, "{left} left, at {x}");
            assert_eq!(w.checks_left, after, "{left} left, at {x}");
            assert_eq!(w.warnings.iter().any(|s| s == WARPED_IMAGES), left == 0, "{left} left, at {x}: {:?}", w.warnings);
        }
        // With no room left for what its Transform makes it has no style, with a warning, and the
        // comparison refused takes a check.
        let mut w = Writer::new(&doc, kurbo::Affine::IDENTITY, (0.0, 0.0));
        (w.checks_left, w.effect_work) = (2, vectorcraft_effects::EffectWork::new(0, 0));
        assert!(w.object_style(&at(70.0), &orig).is_none());
        assert_eq!(w.checks_left, 1);
        assert!(w.warnings.iter().any(|s| s == WARPED_IMAGES), "{:?}", w.warnings);
        // What the comparison makes is taken from what the file has left.
        let before = vectorcraft_effects::EffectWork::new(100_000, 400_000);
        w.effect_work = before;
        assert!(w.object_style(&at(70.0), &orig).is_some());
        assert!(w.effect_work.anchors() < before.anchors(), "{:?}", w.effect_work);
        // The reader has four times that and draws the image once more for each page it compares it on.
        let compare = |work: &mut vectorcraft_effects::EffectWork, pages| {
            crate::import::image_draws_as(&orig, &orig.appearance, &at(70.0), &doc.patterns, &doc.images, 72.0, (work, pages))
        };
        let taken = |pages: usize| {
            let mut left = before;
            assert_eq!(compare(&mut left, pages), ImageLook::Alike, "{pages} pages");
            before.anchors() - left.anchors()
        };
        let once = taken(0);
        assert!(once > 0);
        assert_eq!([3, 4, 12].map(taken), [1, 2, 4].map(|times| times * once));
        let mut short = vectorcraft_effects::EffectWork::new(3 * once - 1, 400_000);
        let mut after_first = short;
        assert_eq!(compare(&mut after_first, 0), ImageLook::Alike);
        assert_eq!(compare(&mut short, 12), ImageLook::NoWork);
        assert_eq!(short, after_first);
        // In a mask that shows, the reader draws the image once more before it compares it with the pages.
        for (pages, times) in [(10, 3), (11, 4)] {
            let mut w = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
            w.effect_work = before;
            w.mask_pages.insert(orig.id, pages);
            assert!(w.object_style(&at(70.0), &orig).is_some());
            assert_eq!(before.anchors() - w.effect_work.anchors(), times * once, "{pages} pages");
        }
        // With too few comparisons left for its pages it isn't compared, and takes nothing.
        let mut w = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
        w.effect_work = before;
        w.mask_pages.insert(orig.id, 11);
        w.mask_comparisons_left = 10;
        assert!(!w.with_object_style(&at(70.0), &orig));
        assert_eq!((w.effect_work, w.mask_comparisons_left), (before, 10));
        assert!(w.warnings.iter().any(|s| s == MASK_COMPARISONS), "{:?}", w.warnings);
        // Room for one drawing too few: what the first ones took is given back, once.
        let short = vectorcraft_effects::EffectWork::new(3 * once - 1, 400_000);
        let mut w = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
        (w.effect_work, w.work_refunds) = (short, vectorcraft_effects::EffectWork::new(once, 400_000));
        w.mask_pages.insert(orig.id, 10);
        assert!(w.object_style(&at(70.0), &orig).is_none());
        assert_eq!((w.effect_work, w.work_refunds.anchors()), (short, 0));
        assert!(w.object_style(&at(70.0), &orig).is_none());
        assert_eq!(w.effect_work.anchors(), 2 * once - 1);

        // The group is inside a styled group in a mask, two levels into styled records.
        let mut member = Node::path(
            doc.alloc_id(),
            craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 100.0)),
            Appearance::basic(Paint::solid(vectorcraft_color::Color::BLACK), Paint::None, 0.0),
        );
        member.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(at(70.0), true)));
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(member)]);
        let copies = vectorcraft_effects::new_effect("distort.transform", &serde_json::json!({"moveH": 20.0, "copies": 1})).unwrap();
        let shadow = vectorcraft_effects::new_effect("stylize.dropShadow", &serde_json::json!({})).unwrap();
        for effects in [vec![], vec![shadow]] {
            let mut w = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
            (w.hidden, w.nest, w.mask_level) = (3, 1, Some((1, 1)));
            w.styled.insert(orig.id, Arc::new(orig.clone()));
            w.mask_pages.extend([(orig.id, 128), (group.id, 128)]);
            group.appearance.effects = effects;
            assert_eq!(w.more_drawings(&group), 128 + 3, "{:?}", group.appearance.effects);
            w.mask_comparisons_left = 128;
            w.styled_members(&group, &group);
            assert!(w.body.contains("1 (Anon 1) XW"), "{:?}", group.appearance.effects);
            assert_eq!(w.mask_comparisons_left, 0, "{:?}", group.appearance.effects);
        }
        // A group with copies is drawn once before its pages.
        let mut w = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
        w.mask_pages.insert(group.id, 128);
        group.appearance.effects = vec![copies];
        assert_eq!(w.more_drawings(&group), 128 + 1);

        // The image is compared with the artboard it is on, not with one that only its shadow reaches, and
        // a hidden one with none.
        let mut two = doc.clone();
        let beside = Rect::new(300.0, 0.0, 500.0, 100.0);
        two.artboards.push(vectorcraft_doc::Artboard { id: two.next_artboard_id(), rect: beside, ..two.artboards[0].clone() });
        let mut shadowed = orig.clone();
        let shadow = vectorcraft_effects::new_effect("stylize.dropShadow", &serde_json::json!({"x": 300.0})).unwrap();
        shadowed.appearance.effects.push(shadow);
        assert!(drawn_box(&shadowed, &two.symbol_boxes()).unwrap().x1 > beside.x0);
        let hidden = Node { visible: false, ..orig.clone() };
        {
            let mut w = Writer::new(&two, kurbo::Affine::IDENTITY, (0.0, 0.0));
            assert_eq!([&orig, &shadowed, &hidden].map(|n| w.image_pages(n)), [1, 1, 0]);
            // Nor is one on `%_` lines, as in the copy of a group with an art style.
            (w.hidden, w.group_level) = (1, Some((1, w.nest)));
            assert_eq!((w.at_group(), w.image_pages(&orig)), (true, 0));
        }
        // On a large canvas, artboards less than half a point apart there are more than that at full size.
        let near = Rect::new(0.0, 0.0, 200.0, 100.25);
        two.artboards[1].rect = near;
        for (scale, pages) in [(1.0, 1), (10.0, 2)] {
            let mut w = Writer::new(&two, kurbo::Affine::IDENTITY, (0.0, 0.0));
            w.canvas_scale = scale;
            assert_eq!(w.image_pages(&orig), pages, "at 1/{scale}");
        }
        let mut w = Writer::new(&two, kurbo::Affine::IDENTITY, (0.0, 0.0));
        w.canvas_scale = 10.0;
        w.eps_page = Some(Affine::scale(w.canvas_scale).transform_rect_bbox(near));
        assert_eq!(w.compared_pages().len(), 2);
        // The Transforms would store 20,100 glows: there is no comparison, and no check is taken.
        let glow = vectorcraft_effects::new_effect("stylize.outerGlow", &serde_json::json!({"radius": 3.0})).unwrap();
        let moved = vectorcraft_effects::new_effect("distort.transform", &serde_json::json!({"moveH": 1.0})).unwrap();
        let effects = std::iter::once(glow).chain(std::iter::repeat_n(moved, 200)).collect();
        orig.appearance = Appearance { effects, ..Appearance::default() }.into();
        let mut w = Writer::new(&doc, kurbo::Affine::IDENTITY, (0.0, 0.0));
        w.checks_left = 1;
        assert!(w.object_style(&at(220.0), &orig).is_none());
        assert_eq!(w.checks_left, 1);
        // Nor is a check kept from type with a Warp for such an image, on the layers or in a symbol. One
        // is for each image with fewer Transforms.
        let all = crate::import::ENVELOPE_CHECKS;
        for (kept, transforms) in [(0, 200), (2, 3)] {
            orig.appearance.effects.truncate(1 + transforms);
            let image = HashMap::from([(orig.id, Arc::new(orig.clone()))]);
            let mut w = Writer::new(&doc, kurbo::Affine::IDENTITY, (0.0, 0.0));
            w.symbol_styled.insert("Held".into(), image.clone());
            w.styled = image;
            assert_eq!(w.warped_type_save().room(), all - kept, "{transforms} Transforms");
        }
    }

    /// A switch that the defaults of an effect leave out is compared as on when it is stored as `1`, and is
    /// left out when it is off.
    #[test]
    fn a_switch_without_a_default_counts_only_when_it_is_on() {
        use serde_json::json;
        for (id, key) in [("warp.arc", vectorcraft_effects::STROKE_BOUNDS), ("blur.gaussian", "linear"), ("path.outlineStroke", "onArt")] {
            for (stored, compared) in [(json!(1), Some(true)), (json!(true), Some(true)), (json!(0), None), (json!(false), None)] {
                let effect = Effect { id: id.into(), params: json!({ key: stored }), visible: true };
                assert_eq!(normalized_params(&effect, false).get(key).and_then(Value::as_bool), compared, "{id}: {stored}");
            }
        }
    }

    /// A number stored as text and a switch stored as a number are written as the ones that the effect
    /// draws with, and compared with what is read back as those.
    #[test]
    fn text_and_numbers_for_switches_are_written_as_the_effect_draws_them() {
        use serde_json::json;
        let doc = Document::new(200.0, 200.0);
        let mut writer = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
        for (id, key, stored, entry, compared) in [
            ("stylize.feather", "radius", json!("8 pt"), "\n8 /Real (Radius) ,", json!(8.0)),
            ("distort.transform", "copies", json!("2"), "\n2 /Int (numCopies) ,", json!(2.0)),
            ("distort.transform", "reflectX", json!(1), "\n1 /Bool (reflectX) ,", json!(true)),
            ("distort.transform", "objects", json!(0), "\n0 /Bool (transformObjects) ,", json!(false)),
            ("convertToShape.ellipse", "relative", json!(1), "\n0 /Real (Absolute) ,", json!(true)),
            ("pathfinder.softMix", "mixingRate", json!("100 %"), "\n1 /Real (Mix) ,", json!(100.0)),
        ] {
            let effect = Effect { id: id.into(), params: json!({ key: stored }), visible: true };
            let filter = writer.effect_filter(&effect).unwrap();
            assert!(filter.contains(entry), "{id} {key}: {filter}");
            assert_eq!(normalized_params(&effect, false)[key], compared, "{id} {key}");
        }
        // A Pathfinder effect takes no precision from text.
        let precision =
            |params: Value| normalized_params(&Effect { id: "pathfinder.divide".into(), params, visible: true }, false)["precision"].clone();
        let (text, default) = (precision(json!({"precision": "5 pt"})), precision(json!({})));
        assert_eq!(text, default);
        assert_ne!(precision(json!({"precision": 5.0})), default);
    }

    /// A blur on a path or a group has a style of its own, and one in linear light has none, whichever way
    /// the switch is stored.
    #[test]
    fn a_blur_in_linear_light_stored_as_a_number_has_no_style_of_its_own() {
        for (linear, holds) in [(0, true), (1, false)] {
            let blur = Effect { id: "blur.gaussian".into(), params: serde_json::json!({"radius": 5.0, "linear": linear}), visible: true };
            let black = Appearance::basic(Paint::solid(vectorcraft_color::Color::BLACK), Paint::None, 1.0);
            let plain = Node::path(NodeId(8), craft_geom::shapes::rectangle(Rect::new(30.0, 30.0, 130.0, 110.0)), black);
            let mut group = Node::group(NodeId(9), vec![Arc::new(plain.clone())]);
            group.appearance.effects.push(blur.clone());
            let mut path = plain;
            path.appearance.effects.push(blur);
            assert_eq!([&path, &group].map(own_style_holds), [holds; 2], "{linear}");
        }
    }

    #[test]
    fn a_warp_style_requires_the_drawn_look_to_show_stroke_bounds() {
        let doc = Document::new(200.0, 200.0);
        let black = Paint::solid(vectorcraft_color::Color::BLACK);
        let mut ap = Appearance::basic(black.clone(), black, 30.0);
        ap.effects.push(vectorcraft_effects::new_effect("warp.arc", &serde_json::json!({"bend": 50.0})).unwrap());
        let mut path = Node::path(NodeId(8), craft_geom::shapes::rectangle(Rect::new(30.0, 30.0, 130.0, 110.0)), ap);
        let plain = vectorcraft_effects::bake_appearance(None, &path).unwrap();
        path.appearance.effects[0].params[vectorcraft_effects::STROKE_BOUNDS] = true.into();
        let stroked = vectorcraft_effects::bake_appearance(None, &path).unwrap();
        let mut writer = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
        assert!(writer.object_style(&plain, &path).is_none());
        assert!(writer.object_style(&stroked, &path).is_some());
        // The same Warp with its bend as text and the switch as a number draws the same look.
        let params = &mut path.appearance.effects[0].params;
        params["bend"] = "50 %".into();
        params[vectorcraft_effects::STROKE_BOUNDS] = 1.into();
        assert!(writer.object_style(&stroked, &path).is_some());
        assert!(writer.object_style(&plain, &path).is_none());
        // Without a drawn look, as before a pattern is defined, the style reads whether or not the switch is on.
        let (appearance, outline) = placed_appearance(&stroked, &path, &writer.gradients, &doc).unwrap();
        let on = PaintOn::Object(outline.as_ref().map(|p| (p, object_rule(&path))));
        assert!(writer.reads_without_patterns(&path, &appearance, on));
    }

    /// A path with a Warp that the object limit leaves out gives back what it took of the page: the
    /// path after it, which draws as far from its look, is still written live.
    #[test]
    fn a_warped_path_without_room_gives_its_share_of_the_page_back() {
        let doc = Document::new(200.0, 100.0);
        let page = Rect::new(0.0, 0.0, 200.0, 100.0);
        // A square, with `more` small ones in it that draw nothing else, moved down by `down`.
        let path = |id: u64, more: usize, down: f64| {
            let mut outline = Rect::new(20.0, 20.0 + down, 60.0, 60.0 + down).to_path(0.1);
            for _ in 0..more {
                outline.extend(Rect::new(35.0, 35.0 + down, 45.0, 45.0 + down).to_path(0.1));
            }
            let mut ap = Appearance::basic(Paint::solid(vectorcraft_color::Color::BLACK), Paint::None, 0.0);
            ap.effects.push(vectorcraft_effects::new_effect("warp.arc", &serde_json::json!({"bend": 20.0})).unwrap());
            Node::path(NodeId(id), craft_geom::PathData::from_bezpath(&outline), ap)
        };
        let drawn = |id: u64, more: usize, down: f64| {
            let mut look = vectorcraft_effects::bake_appearance(None, &path(id, more, down)).unwrap();
            look.id = NodeId(id);
            look
        };
        let save = || crate::import::WarpedTypeSave::new([page], &[None], &[None]);
        // The look is drawn a little lower, so far that one such path is written and not a second.
        let takes_most = |down: &f64| {
            let (orig, look, mut save) = (path(8, 0, 0.0), drawn(8, 0, *down), save());
            save.path_opens_live(&doc, &orig, &look, true) && {
                save.path_written();
                !save.path_opens_live(&doc, &orig, &look, true)
            }
        };
        let down = (1..60).map(|i| f64::from(i) * 0.05).find(takes_most).expect("a look that takes most of the share");
        let mut w = Writer::new(&doc, kurbo::Affine::IDENTITY, (0.0, 0.0));
        w.warped_type = Some(save());
        w.max_objects = 8;
        assert!(w.with_style(&drawn(7, 20, down), &path(7, 20, 0.0)), "left out");
        assert_eq!((w.styles.used(), w.warnings.len()), (0, 1), "{:?}", w.warnings);
        assert!(w.with_style(&drawn(8, 0, down), &path(8, 0, 0.0)), "{:?}", w.warnings);
        assert_eq!((w.styles.used(), w.warnings.len()), (1, 1), "{:?}", w.warnings);
        assert!(!w.warnings.iter().any(|s| s == WARPED_PATHS), "{:?}", w.warnings);
    }

    /// Art taken out gives back the room counted for the images with Transforms in it, those of them with
    /// effects of their own, and the objects written without their effects, except the ones in
    /// definitions.
    #[test]
    fn art_taken_out_gives_back_the_room_of_its_images() {
        let doc = Document::new(200.0, 100.0);
        let room = |objects: usize, bytes: usize| ImageRoom { objects, bytes };
        for (defined, left) in [(false, room(2, 5)), (true, room(5, 15))] {
            let mut w = Writer::new(&doc, kurbo::Affine::IDENTITY, (0.0, 0.0));
            (w.image_shapes, w.shaped_effects_written, w.effects_left_out) = (room(2, 5), 1, 1);
            let c = w.charges();
            (w.image_shapes, w.shaped_effects_written, w.effects_left_out) = (room(5, 15), 2, 2);
            if defined {
                w.keep_since(c);
            }
            (w.image_shapes, w.shaped_effects_written, w.effects_left_out) = (room(9, 115), 4, 4);
            w.give_back(c, "");
            let kept = 1 + usize::from(defined);
            assert_eq!((w.image_shapes, w.shaped_effects_written, w.effects_left_out), (left, kept, kept), "defined: {defined}");
        }
    }

    /// Effects of images that are given up for one limit keep that reason when others are given up for
    /// the other limit after them, and lose it once they are tried again.
    #[test]
    fn the_effects_of_images_keep_the_limit_they_were_given_up_for() {
        use super::super::ImagesCrowded;
        let (none, all) = (ImagesCrowded::default(), ImageEffects::All);
        for (objects, then) in [(true, false), (false, true)] {
            let first = none.after(all, ImageEffects::Raster, objects);
            assert_eq!(first, ImagesCrowded { shapes: objects, raster: false });
            let second = first.after(ImageEffects::Raster, ImageEffects::None, then);
            assert_eq!(second, ImagesCrowded { shapes: objects, raster: then });
        }
        assert_eq!(none.after(all, ImageEffects::None, true), ImagesCrowded { shapes: true, raster: true });
        let tried = none.after(all, ImageEffects::RasterTried(1), true);
        assert_eq!(tried, ImagesCrowded { shapes: true, raster: false });
        assert_eq!(tried.after(ImageEffects::RasterTried(1), ImageEffects::AllAgain, true), none);
    }

    /// An image without room for its shadow beside another image's Transform, for the limit on image
    /// data or for the object limit, makes the data be tried with the Transforms applied, once nothing
    /// else has it written again. Not when an image with a Transform has a shadow too, nor for an image
    /// taken out again, except one in a definition.
    #[test]
    fn a_shadow_without_room_is_counted_for_the_limit_it_lacks() {
        let doc = Document::new(200.0, 100.0);
        let writer = || {
            let mut w = Writer::new(&doc, kurbo::Affine::IDENTITY, (0.0, 0.0));
            w.image_shapes_written = true;
            w
        };
        let retries = |w: &Writer| (w.image_effects_cut(), w.image_effects_crowd(), w.image_effects_tried());
        let tried = (None, None, Some(ImageEffects::RasterTried(0)));
        for data in [true, false] {
            let mut w = writer();
            assert_eq!(retries(&w), (None, None, None), "data: {data}");
            w.count_short(data);
            assert_eq!(retries(&w), tried, "data: {data}");
            w.shaped_effects_written = 1;
            assert_eq!(retries(&w), (None, None, None), "data: {data}, its own shadow");
            for defined in [false, true] {
                let mut w = writer();
                let c = w.charges();
                w.count_short(data);
                w.shaped_effects_written += 1;
                if defined {
                    w.keep_since(c);
                }
                w.count_short(data);
                w.shaped_effects_written += 1;
                w.give_back(c, "");
                let left = usize::from(defined);
                let counted = if data { (left, 0) } else { (0, left) };
                assert_eq!((w.image_effects_short, w.image_effects_crowded), counted, "data: {data}, defined: {defined}");
                assert_eq!(w.shaped_effects_written, left, "data: {data}, defined: {defined}");
                w.count_short(data);
                let retry = if defined { (None, None, None) } else { tried };
                assert_eq!(retries(&w), retry, "data: {data}, defined: {defined}");
            }
        }
    }

    #[test]
    fn replaced_art_no_longer_counts_as_missing_image_data() {
        let doc = Document::new(200.0, 100.0);
        let mut w = Writer::new(&doc, kurbo::Affine::IDENTITY, (0.0, 0.0));
        let start = w.charges();
        w.left_out += 1;
        w.objects_left_out += 1;
        w.image_bytes_left_out += 5;
        let attempt = w.charges();
        w.left_out += 1;
        w.objects_left_out += 1;
        w.image_bytes_left_out += 10;

        assert_eq!(w.missing_since(attempt), ImageRoom { objects: 1, bytes: 10 });
        w.replaced_since(attempt);
        assert_eq!(w.missing_since(attempt), ImageRoom::default());
        assert_eq!(w.missing_since(start), ImageRoom { objects: 1, bytes: 5 });
    }

    #[test]
    fn refusing_three_objects_counts_all_three_as_missing() {
        let doc = Document::new(200.0, 100.0);
        let mut w = Writer::new(&doc, kurbo::Affine::IDENTITY, (0.0, 0.0));
        w.max_objects = 2;
        let start = w.charges();

        assert!(!w.take_objects(3));
        assert_eq!(w.missing_since(start), ImageRoom { objects: 3, bytes: 0 });
        w.replaced_since(start);
        assert_eq!(w.missing_since(start), ImageRoom::default());
    }

    #[test]
    fn an_image_rejected_for_objects_counts_its_payload_as_missing() {
        use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, SampleType, encode};

        use super::super::images::IMAGE_DATA_LIMIT;

        let mut doc = Document::new(200.0, 100.0);
        let red = Image::from_raw(8, 8, ChannelLayout::Rgb, SampleType::U8, [255, 0, 0].repeat(64)).unwrap();
        let blob = vectorcraft_doc::ImageBlob::png(encode(&red, Format::Png, &EncodeOptions::default()).unwrap());
        let key = blob.content_key();
        doc.images.insert(key.clone(), blob);
        let im = ImageObject { key, width: 8, height: 8, xf: kurbo::Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        let plain = Node::new(NodeId(7), NodeKind::Image(Box::new(im)));
        let mut measured = Writer::new(&doc, kurbo::Affine::IDENTITY, (0.0, 0.0));
        measured.node(&plain);
        let whole = measured.payload_bytes;
        assert!(whole > 0);
        let clip = PathData::from_bezpath(&Rect::new(0.0, 0.0, 8.0, 8.0).to_path(0.1));
        for (clip, objects) in [(None, 1), (Some(clip), 3)] {
            let mut w = Writer::new(&doc, kurbo::Affine::IDENTITY, (0.0, 0.0));
            w.max_objects = 0;
            w.clip = clip;
            let start = w.charges();
            w.node(&plain);
            assert_eq!(w.missing_since(start), ImageRoom { objects, bytes: whole });
            assert_eq!((w.objects, w.payload_bytes), (0, 0));
            w.image_shapes = ImageRoom { objects, bytes: 1 };
            IMAGE_DATA_LIMIT.with(|limit| {
                let previous = limit.replace(whole - 2);
                let fits = w.room_without_shapes(w.missing_since(start), ImageRoom::default());
                limit.set(previous);
                assert!(!fits);
            });
        }
    }

    #[test]
    fn a_masked_images_shadow_can_use_its_parents_shape_overhead() {
        use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, SampleType, encode};
        use vectorcraft_doc::OpacityMask;

        let mut doc = Document::new(200.0, 100.0);
        let red = Image::from_raw(1, 1, ChannelLayout::Rgb, SampleType::U8, vec![255, 0, 0]).unwrap();
        let blob = vectorcraft_doc::ImageBlob::png(encode(&red, Format::Png, &EncodeOptions::default()).unwrap());
        let key = blob.content_key();
        doc.images.insert(key.clone(), blob);
        let im = ImageObject { key, width: 1, height: 1, xf: kurbo::Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        let mask = Node::new(NodeId(8), NodeKind::Image(Box::new(im.clone())));
        let mut shadowed = mask.clone();
        shadowed.appearance.effects = vec![vectorcraft_effects::new_effect("stylize.dropShadow", &serde_json::json!({})).unwrap()];
        let look = Node::new(NodeId(7), NodeKind::Image(Box::new(im)));
        let mut parent = look.clone();
        parent.appearance.effects = vec![vectorcraft_effects::new_effect("distort.transform", &serde_json::json!({"moveH": 1.0})).unwrap()];
        parent.extras_mut().mask = Some(OpacityMask::new(mask, true).into());
        let mut w = Writer::new(&doc, kurbo::Affine::IDENTITY, (0.0, 0.0));
        w.styled.insert(shadowed.id, Arc::new(shadowed.clone()));
        w.max_objects = 5;
        let start = w.charges();
        let copies = w.copies_left;
        assert!(w.styled_object(&look, &parent, "parent", None, copies, None) == Styling::Written);
        assert_eq!(w.image_effects_crowded, 1);
        assert_eq!(w.image_effects_tried(), Some(ImageEffects::RasterTried(w.effects_left_out)));
        assert_eq!(w.image_shapes.objects, 2);
        assert!(w.image_shapes.bytes > 0);
        let lines = std::mem::take(&mut w.body);
        w.give_back(start, &lines);
        assert_eq!(w.image_shapes, ImageRoom::default());
        assert_eq!(w.shaped_effects_written, 0);
        assert_eq!(w.image_effects_crowded, 0);
        assert_eq!((w.objects, w.payload_bytes), (0, 0));

        let mut discarded = Writer::new(&doc, kurbo::Affine::IDENTITY, (0.0, 0.0));
        discarded.styled.insert(shadowed.id, Arc::new(shadowed));
        discarded.max_objects = 3;
        let copies = discarded.copies_left;
        assert!(discarded.styled_object(&look, &parent, "parent", None, copies, None) == Styling::Cut);
        assert_eq!(discarded.image_shapes, ImageRoom::default());
        assert_eq!(discarded.shaped_effects_written, 0);
        assert_eq!((discarded.objects, discarded.payload_bytes), (0, 0));
    }

    #[test]
    fn discarding_an_image_window_counts_the_whole_copy_as_missing() {
        use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, SampleType, encode};
        use vectorcraft_doc::OpacityMask;

        use super::super::images::IMAGE_DATA_LIMIT;

        let mut doc = Document::new(200.0, 100.0);
        let red = Image::from_raw(8, 8, ChannelLayout::Rgb, SampleType::U8, [255, 0, 0].repeat(8 * 8)).unwrap();
        let blob = vectorcraft_doc::ImageBlob::png(encode(&red, Format::Png, &EncodeOptions::default()).unwrap());
        let key = blob.content_key();
        doc.images.insert(key.clone(), blob);
        let im = ImageObject { key, width: 8, height: 8, xf: kurbo::Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        let plain = Node::new(NodeId(7), NodeKind::Image(Box::new(im)));
        // The mask's 2 by 1 bounds leave a 4 by 3 pixel window with the sampling margin.
        let square = |id, x| {
            let path = PathData::from_bezpath(&Rect::new(x, 0.0, x + 1.0, 1.0).to_path(0.1));
            let fill = FillLayer::new(Paint::solid(vectorcraft_color::Color::WHITE));
            let appearance = Appearance { items: vec![AppearanceItem::Fill(fill)], ..Appearance::default() };
            Arc::new(Node::path(NodeId(id), path, appearance))
        };
        let art = Node::group(NodeId(9), vec![square(10, 0.0), square(11, 1.0)]);
        let mut masked = plain.clone();
        masked.id = NodeId(8);
        masked.extras_mut().mask = Some(OpacityMask::new(art, true).into());
        let clip = PathData::from_bezpath(&Rect::new(0.0, 0.0, 8.0, 8.0).to_path(0.1));

        for (clip, image_objects) in [(None, 1), (Some(clip), 3)] {
            let mut w = Writer::new(&doc, kurbo::Affine::IDENTITY, (0.0, 0.0));
            w.node(&plain);
            let whole = w.payload_bytes;
            assert!(whole > 0);
            let objects = w.objects;
            let start = w.charges();
            w.clip = clip;
            w.max_objects = objects + image_objects;
            IMAGE_DATA_LIMIT.with(|limit| {
                let previous = limit.replace(2 * whole - 1);
                w.node(&masked);
                limit.set(previous);
            });

            assert_eq!(w.payload_bytes, whole);
            assert_eq!(w.objects, objects);
            assert_eq!(w.missing_since(start), ImageRoom { objects: 2 + image_objects, bytes: whole });
        }
    }
}
