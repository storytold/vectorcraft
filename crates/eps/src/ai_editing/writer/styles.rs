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
use craft_geom::{Affine, BezPath, FillRule, PathData, Rect, Shape};
use serde_json::Value;
use vectorcraft_color::swatch::REGISTRATION;
use vectorcraft_color::{BlendMode, Color, Gradient, GradientGeom, GradientKind, GradientPaint, MidpointCurve, Paint};
use vectorcraft_doc::{
    Appearance, AppearanceItem, ColorMode, Document, Effect, FillLayer, GraphicStyle, ImageObject, Knockout, Node, NodeId, NodeKind, StrokeLayer,
    TextKind, TextObject,
};

use super::blends::LiveBlend;
use super::copies::{MAX_TRIES, long_text};
use super::envelopes::Record;
use super::meshes::StyledMesh;
use super::paints::{keeps_its_place, midpoints_read, unplaced_gradient, written_radial};
use super::{ImageEffects, ImageRoom, MAX_NEST, Writer, Xy, blend_code, clip_path, compound_path, hide, texts};
use crate::ai_ops;
use crate::ps;

pub(in crate::ai_editing) const PANEL_STYLES: &str = "graphic styles with fills, strokes or effects the editing data can't hold as a graphic style (gradient and pattern strokes and gradients with a position of their own among them), with a name another style has, with names over 1,024 bytes, or past 4,096 styles, are left out of the editing data for other apps";
pub(in crate::ai_editing) const LARGE_CANVAS_STYLES: &str = "on a large canvas, type in symbols, objects in the opacity masks of symbols and patterns, and objects whose appearance the editing data can't hold at the canvas's scale are written without an art style: their geometry effects are applied to the artwork, where they can no longer be edited, and their other effects are left out of the editing data for other apps";
pub(in crate::ai_editing) const PANEL_EMPTY: &str =
    "a Graphic Styles panel with no style written opens from the editing data with a new document's styles";
pub(in crate::ai_editing) const PANEL_DISTORTS: &str = "graphic styles with a Free Distort that bends the whole outline open from the editing data with one that moves each anchor and handle by itself, so they can draw another outline";
pub(in crate::ai_editing) const TYPE_DISTORTS: &str = "type with a Free Distort that bends the whole outline opens from the editing data with one that moves each anchor and handle by itself, so it can draw another outline";
pub(in crate::ai_editing) const WARPED_IMAGES: &str = "images with a Warp or a Transform past the 256 checks that envelopes and such images share, and images with a Warp that take more than 32 of them (one for each copy under each Warp and Transform), are written as their drawn look, without that Warp or Transform, in the editing data for other apps";
pub(in crate::ai_editing) const STYLE_LINKS: &str = "links to graphic styles are left out of the editing data for other apps on type written as its outlines, images, knockout shapes and other objects that aren't written with their graphic style";

/// The objects of a symbol instance written with an art style: its drawn look's group, the instance
/// in it and the instance itself.
const STYLED_INSTANCE: usize = 3;

/// How many objects of `doc`'s layers, opacity masks, symbols and pattern tiles are linked to a
/// graphic style.
pub(in crate::ai_editing) fn style_links(doc: &Document) -> usize {
    fn count(n: &Node) -> usize {
        // Ruler guides are not written as objects.
        if n.is_ruler_guide() {
            return 0;
        }
        let own = usize::from(n.extras().graphic_style.is_some());
        let mask = n.extras().mask.as_ref().map_or(0, |m| count(&m.art));
        own + mask + n.children().map_or(0, |c| c.iter().map(|m| count(m)).sum())
    }
    doc.layers.iter().map(|l| count(l)).sum::<usize>()
        + doc.symbols.iter().map(|s| count(&s.art)).sum::<usize>()
        + doc.patterns.iter().flat_map(|p| p.art.iter()).map(|a| count(a)).sum::<usize>()
}

/// The objects of `doc`'s layers and of their opacity masks' art that may be written with an art
/// style ([`Writer::styled_object`]), by id (a mask's art root shown, as [`Writer::mask`] writes
/// it): paths and compound paths with points and groups, with live effects, linked to a graphic
/// style or (paths and compound paths) with a paint stack ([`paint_stack`]) or a brush on a stroke,
/// images with one Warp ([`warped_image`]) or with other effects ([`live_effects_image`]), symbol
/// instances with live effects or linked to a graphic style, gradient meshes, blends without type or
/// an opacity mask and envelopes without type, with such effects or such a link, nothing baking
/// changes and no fills or strokes of their own, and type with fills, strokes or live
/// effects of its own or linked to a graphic style ([`Writer::with_style`] tells which of these
/// are), without Opacity & Mask Define Knockout Shape (the reader takes an object's transparency
/// from its look, which doesn't carry it). A group's members are paths, compound paths or such
/// groups, none with effects or anything baking changes; a clipping group clips by a path or
/// compound path with points, and no other member needs a style of its own ([`clips_plain_art`]).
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
            for n in art {
                vectorcraft_doc::swatches::walk_with_masks(n, &mut |n| times.get_mut(&n.id).into_iter().for_each(|t| t.0 += 1));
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

/// The objects of `nodes` that may be written with an art style ([`styled_objects`]): those of
/// `nodes` and their members that `own` takes and, with `masks`, all those of their opacity masks'
/// art.
pub(super) fn styled_in(nodes: &[Arc<Node>], own: fn(&Node) -> bool, masks: bool) -> StyledMap {
    // `wrapping`: `nodes` are in an object with text wrap options.
    fn walk(nodes: &[Arc<Node>], own: fn(&Node) -> bool, masks: bool, wrapping: bool, out: &mut StyledMap) {
        for n in nodes {
            let wrapping = wrapping || n.extras().wrap.is_some();
            if own(n) && candidate(n, wrapping) {
                out.insert(n.id, n.clone());
            }
            if let Some(m) = n.extras().mask.as_ref().filter(|_| masks) {
                walk(&[shown(&m.art)], |_| true, true, false, out);
            }
            // A group's members are written with a style of their own only when the group is written
            // without one. Baking a container with effects of its own changes its members, which
            // keep their ids: they are written as baking left them.
            if let NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } = &n.kind
                && !bakes_members(n)
            {
                walk(children, own, masks, wrapping, out);
            }
        }
    }
    let mut out = HashMap::new();
    walk(nodes, own, masks, false, &mut out);
    out
}

/// Type in a symbol's art that baking changes, as it is before baking ([`unbaked_type`]).
#[derive(Default)]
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
        for (i, c) in (0_u32..).zip(members).skip(usize::from(n.clips())) {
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
    for (i, (before, after)) in before.iter().zip(after).enumerate().skip(usize::from(live.clips())) {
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
fn links_in_envelopes(n: &Node, linked: &mut HashSet<u32>) {
    if let NodeKind::Envelope { content, .. } = &n.kind {
        linked.extend(styled_contents(content).values().filter_map(|t| t.extras().graphic_style));
    }
    if let Some(m) = &n.extras().mask {
        links_in_envelopes(&m.art, linked);
    }
    n.children().into_iter().flatten().for_each(|m| links_in_envelopes(m, linked));
}

/// The groups of `doc`'s layers, and with `definitions` of its symbols' and patterns' art, with a
/// visible Pathfinder effect, by id, whatever their members are: baking leaves the pieces its
/// operation makes, which [`Writer::applied_style`] may give a style of the group's other effects.
/// Compound shapes, whose area their own fills and strokes paint, and the members of containers that
/// baking changes ([`bakes_members`]) are not among them.
pub(in crate::ai_editing) fn applied_groups(doc: &Document, definitions: bool) -> HashSet<NodeId> {
    fn walk(n: &Node, out: &mut HashSet<NodeId>) {
        if matches!(n.kind, NodeKind::Group { .. }) && !n.is_compound_shape() && vectorcraft_effects::has_pathfinder(n) {
            out.insert(n.id);
        }
        if let Some(m) = n.extras().mask.as_ref() {
            walk(&m.art, out);
        }
        if let NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } = &n.kind
            && !bakes_members(n)
        {
            children.iter().for_each(|c| walk(c, out));
        }
    }
    let mut out = HashSet::new();
    doc.layers.iter().for_each(|n| walk(n, &mut out));
    if definitions {
        doc.symbols.iter().map(|s| &s.art).chain(doc.patterns.iter().flat_map(|p| p.art.iter())).for_each(|n| walk(n, &mut out));
    }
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
/// the object's, which hold a single fill's in the data. Any other later effect takes what the first one
/// leaves.
fn pathfinder_changes(n: &Node, members: &[Arc<Node>]) -> bool {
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
    if mixes && paths.iter().any(|(p, _)| super::visible_items(p).iter().any(|i| super::translucent(i))) {
        return true;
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
/// style for its fills' and strokes' own transparency, which its one path holds.
pub(super) fn candidate(n: &Node, wrapping: bool) -> bool {
    let brushed = brushed(n) && matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
    let one_path = || super::visible_items(n).len() <= 1 && n.appearance.items.iter().any(|i| !i.paint().is_none() && super::translucent(i));
    let stack = paint_stack(n) && !(wrapping && one_path());
    let styled = !n.appearance.effects.is_empty() || n.extras().graphic_style.is_some() || brushed || stack || painted_type(n);
    if !styled || n.knockout_shape {
        return false;
    }
    match &n.kind {
        NodeKind::Path { path, guide: false, clipping: false, .. } => has_points(path),
        NodeKind::Compound { .. } => has_points(&compound_path(n)),
        NodeKind::Group { children, clip } => {
            !n.is_compound_shape() && (!clip || clips_plain_art(children)) && children.iter().all(|c| plain_member(c))
        }
        NodeKind::Image(_) => warped_image(n) || live_effects_image(n),
        NodeKind::Text(_) | NodeKind::SymbolInstance { .. } => true,
        NodeKind::Mesh(_) | NodeKind::Blend { .. } | NodeKind::Envelope { .. } => {
            let read = match n.kind {
                // The reader makes a blend or an envelope of type once its type is laid out, after it
                // reads styles.
                NodeKind::Blend { .. } => n.extras().mask.is_none() && !holds_type(n),
                NodeKind::Envelope { .. } => !holds_type(n),
                _ => true,
            };
            read && n.appearance.items.is_empty() && !bakes_members(n)
        }
        _ => false,
    }
}

/// Is the clipping path of clipping group `children` a path or compound path with points, and does none
/// of the others, which a group's style leaves without styles, need an art style of its own: for a brush,
/// a paint stack ([`paint_stack`]) or a link to a graphic style?
fn clips_plain_art(children: &[Arc<Node>]) -> bool {
    fn needs_style(n: &Node) -> bool {
        brushed(n) || paint_stack(n) || n.extras().graphic_style.is_some() || n.children().is_some_and(|c| c.iter().any(|c| needs_style(c)))
    }
    vectorcraft_doc::split_clipping_path(children).is_some_and(|(clip, mut rest)| clip_path(clip).is_some() && !rest.any(|c| needs_style(c)))
}

/// Is `orig`, one of the [`styled_objects`], written without an art style in a graph, which then
/// stays a graph: type, a symbol instance, a clipping group, a gradient mesh, a blend, an envelope, an
/// object whose style only holds its fills and strokes ([`only_stacked`]) or an image with other
/// effects than a Warp alone ([`live_effects_image`])?
pub(super) fn plain_in_graphs(orig: &Node) -> bool {
    matches!(
        orig.kind,
        NodeKind::Text(_)
            | NodeKind::SymbolInstance { .. }
            | NodeKind::Group { clip: true, .. }
            | NodeKind::Mesh(_)
            | NodeKind::Blend { .. }
            | NodeKind::Envelope { .. }
    ) || only_stacked(orig)
        || live_effects_image(orig)
}

/// Is `n` type, or a group holding any?
fn holds_type(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Text(_)) || n.children().is_some_and(|c| c.iter().any(|c| holds_type(c)))
}

/// Has type `n` fills or strokes of its own, apart from its characters' colors, shown or hidden?
fn painted_type(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Text(_)) && n.appearance.items.iter().any(|i| !i.paint().is_none())
}

/// Does the reader give type `n` an art style of its appearance without weighing it against the drawn
/// look: without a Warp, a brush on a stroke that paints, or dashes aligned to corners and path ends
/// (such type may come in as its drawn look)? Not type in perspective: its text object is flat.
fn type_style_reads(n: &Node) -> bool {
    let ap = &n.appearance;
    let warp = |e: &Effect| e.id.starts_with("warp.");
    let plain_line = |i: &AppearanceItem| match i {
        AppearanceItem::Stroke(s) if !s.paint.is_none() => s.brush.is_none() && !s.dash.as_ref().is_some_and(|d| d.align_corners && d.is_dashed()),
        _ => true,
    };
    n.projection().is_none() && !ap.effects.iter().any(warp) && ap.items.iter().all(|i| plain_line(i) && !i.effects().iter().any(warp))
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
fn raster_effect(e: &Effect) -> bool {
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

/// Does the reader find that `orig`, a [`shaped_image`] with style text `text`, draws as its drawn
/// look, `n` as baking left it, in the data of `doc` ([`crate::import::image_draws_as`])? `parsed`
/// holds the texts already parsed. A comparison that finds it doesn't takes its checks ([`checks_of`])
/// from `checks_left`; an image that can't be compared, or whose blur draws in another order
/// ([`crate::import::blurs_follow`]), takes none, as in the reader.
fn draws_as_look(doc: &Document, n: &Node, orig: &Node, text: &str, parsed: &mut Parsed, checks_left: &mut usize) -> bool {
    let ppi = parsed.ppi;
    let read = parsed.get(text).and_then(|st| crate::import::read_parsed_style(st, &[]));
    let read = read.filter(|read| crate::import::blurs_follow(orig, &read.appearance));
    let alike = read.and_then(|read| crate::import::image_draws_as(orig, &read.appearance, n, &doc.patterns, &doc.images, ppi));
    if alike == Some(false) {
        *checks_left = checks_left.saturating_sub(checks_of(orig));
    }
    alike == Some(true)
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
fn brushed(n: &Node) -> bool {
    n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some() && !s.paint.is_none()))
}

/// Are the fills and strokes of path or compound path `n` a stack that an art style holds and the
/// reader reads placed on the outline ([`crate::import::read_parsed_style`]'s `stacked`), with or
/// without live effects on the object: several fills or strokes, or some with an opacity or a
/// blending mode of their own, all solid colors or gradient fills, without brushes or effects of
/// their own? Each gradient fill is shown, as the reader places it where the drawn look has the
/// gradient of its name. Two fills whose gradients share a definition, and so a name, are refused
/// when their style is read back.
fn paint_stack(n: &Node) -> bool {
    if !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
        return false;
    }
    let (mut fills, mut strokes, mut own) = (0usize, 0usize, false);
    for i in n.appearance.items.iter().filter(|i| !i.paint().is_none()) {
        match i.paint() {
            Paint::Solid { .. } => {}
            Paint::Gradient(_) if i.is_fill() && i.visible() => {}
            Paint::Gradient(_) | Paint::Pattern { .. } | Paint::None => return false,
        }
        if !i.effects().is_empty() || matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some()) {
            return false;
        }
        own |= super::translucent(i);
        if i.is_fill() {
            fills += 1;
        } else {
            strokes += 1;
        }
    }
    own || fills > 1 || strokes > 1
}

/// Is `n` a stack ([`paint_stack`]) with a gradient fill?
fn graded_stack(n: &Node) -> bool {
    paint_stack(n) && n.appearance.items.iter().any(|i| matches!(i.paint(), Paint::Gradient(_)))
}

/// Is `orig`, one of the [`styled_objects`], written without an art style on a large canvas: a symbol
/// instance, a gradient mesh, a blend, an envelope, or a stack with a gradient fill
/// ([`graded_stack`]) on an object other than type?
fn drawn_on_large_canvas(orig: &Node) -> bool {
    let live = matches!(orig.kind, NodeKind::SymbolInstance { .. } | NodeKind::Mesh(_) | NodeKind::Blend { .. } | NodeKind::Envelope { .. });
    live || (!is_type(orig) && graded_stack(orig))
}

/// Has `n`, one of the [`styled_objects`], an art style only for its fills and strokes
/// ([`paint_stack`]): without live effects, a graphic style or a brush?
fn only_stacked(n: &Node) -> bool {
    n.appearance.effects.is_empty() && n.extras().graphic_style.is_none() && !brushed(n)
}

/// Does `path` write anything ([`Writer::plain_object`] skips subpaths without points)?
fn has_points(path: &craft_geom::PathData) -> bool {
    path.subpaths.iter().any(|sp| !sp.anchors.is_empty())
}

/// A member of a group written with an art style: written as it is, and read back as it is.
fn plain_member(n: &Node) -> bool {
    let quiet = n.appearance.effects.is_empty() && n.appearance.items.iter().all(|i| i.effects().is_empty()) && !vectorcraft_effects::needs_bake(n);
    quiet
        && match &n.kind {
            NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } => true,
            NodeKind::Group { children, .. } => children.iter().all(|c| plain_member(c)),
            _ => false,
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
    /// The names styles have, and the name of each object style by its text.
    names: HashSet<String>,
    by_text: HashMap<String, String>,
    next_anon: u64,
    /// How many objects were written with the graphic style they are linked to.
    pub(super) links_written: usize,
    /// The styles that only hold type's paints, its colors' swatch links, its patterns and its
    /// gradients ([`Writer::type_paint_style`]): written only when the text document names them.
    type_paints: HashSet<String>,
    /// The style each frame of a thread written as type has, until the frame is written
    /// ([`Writer::plan_thread`]).
    frames: HashMap<NodeId, String>,
    /// The style texts checked so far, as the reader parses them.
    pub(super) parsed: Parsed,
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

    /// The name of `style`, which is among the styles written from here on.
    fn named(&mut self, style: FoundStyle) -> String {
        match style {
            FoundStyle::Panel(name) => name,
            FoundStyle::Own(text) => self.object_style(text),
        }
    }

    /// The name of an object style of `text`: a style with the same text already written, else a
    /// new one named `Anon` and a number no other style has.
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
        self.by_text.insert(text.clone(), name.clone());
        self.known.push((name.clone(), text));
        name
    }

    /// Take out the object styles added since there were `known` styles and `next_anon` was the last
    /// number given to one.
    fn forget(&mut self, known: usize, next_anon: u64) {
        self.truncate(known);
        self.next_anon = next_anon;
    }

    /// How many styles are written so far, for [`Self::truncate`].
    pub(super) fn written(&self) -> usize {
        self.known.len()
    }

    /// Keep the first `len` styles written, when those after them are object styles.
    pub(super) fn truncate(&mut self, len: usize) {
        for (name, text) in self.known.drain(len.min(self.known.len())..) {
            self.names.remove(&name);
            self.by_text.remove(&text);
        }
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
const PLUGINS: [(&str, &str, &str); 20] = [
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
];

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

/// `p`'s entry `key` as a number.
fn num(p: &Value, key: &str) -> Option<f64> {
    p.get(key)?.as_f64().filter(|v| v.is_finite())
}

/// `p`'s entry `key` as text, for comparing: lower case, letters and digits only.
fn word(p: &Value, key: &str) -> Option<String> {
    Some(p.get(key)?.as_str()?.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_ascii_lowercase())
}

/// `p`'s entry `key` as a switch.
fn flag(p: &Value, key: &str) -> Option<bool> {
    p.get(key)?.as_bool()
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
        let name = same.then(|| self.styles.object_style(text))?;
        self.styles.type_paints.insert(name.clone());
        Some(name)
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
        let name = self.styles.object_style(text);
        self.styles.type_paints.insert(name.clone());
        Some(name)
    }

    /// A fill style holding a color, as an effect's entry `key` or a fill's own.
    fn fill_style(&mut self, s: &mut String, color: vectorcraft_color::Color, key: &str) {
        let ops = self.color_ops(&Paint::solid(color), false);
        let _ = write!(s, "/FillStyle : 0 O\n{ops}0 1 0 0 0 Xy\n{NO_LINE}0 XR\n0 1 Xd\n/Def ; \n {} ,\n", ps::bytes(key.as_bytes()));
    }

    /// A fill's basic filter, filling by the object's rule (`UseEvenOdd`) and, in a graphic style or
    /// on a group, by the non-zero rule: a color; a gradient, placed on the object's outline or, in a
    /// graphic style, at its angle; or, in a graphic style, a pattern. `None` for other paint, and for
    /// a graphic style's gradient that is placed or neither linear nor radial.
    fn fill_filter(&mut self, s: &mut String, f: &FillLayer, visible: bool, on: PaintOn<'_>) -> Option<()> {
        if f.overprint {
            return None;
        }
        // A color or a pattern comes before the paint state, a gradient's instance after it.
        let (color, gradient) = match (&f.paint, on) {
            (Paint::Solid { .. }, _) => (self.color_ops(&f.paint, false), String::new()),
            (Paint::Gradient(_), PaintOn::Object(outline)) => {
                let (path, _) = outline?;
                let Paint::Gradient(placed) = self.placed(&f.paint, path.bounding_box()) else { return None };
                (String::new(), format!("Bb\n{}0 BB\n", self.gradient_bg(&placed, path)?))
            }
            // The linear and radial gradients that stand for conic and diamond ones fit an object
            // another way than those do.
            (Paint::Gradient(g), PaintOn::Any) if g.geom.is_none() && matches!(g.gradient.kind, GradientKind::Linear | GradientKind::Radial) => {
                (String::new(), self.unplaced_instance(&g.gradient, g.angle, g.swatch.as_deref())?)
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

    /// A stroke's basic filter: a color, its line style, and its width profile as the arrays
    /// `BSVariableWidthTValuesArray`, `BSLeftWidthsArray` and `BSRightWidthsArray`; a stroke with a
    /// brush, the brush's filter ([`Self::brush_filter`]). `None` for other paint, a shifted
    /// profile that cannot be expressed in path coordinates, or any profile in version 14 data, which
    /// is older than them.
    fn stroke_filter(&mut self, s: &mut String, st: &StrokeLayer, visible: bool, closed: Option<bool>) -> Option<()> {
        if st.brush.is_some() {
            return self.brush_filter(s, st, visible, closed);
        }
        if !matches!(st.paint, Paint::Solid { .. }) || st.overprint || !ai_ops::dash_fits(st) || (!self.version.holds(15) && st.profile.is_some()) {
            return None;
        }
        let rotated = match &st.profile {
            None => None,
            Some(p) => Some(path_profile(st, p, closed)?),
        };
        let ops = self.color_ops(&st.paint, true);
        basic(s, "Stroke Style Filter", false, visible);
        s.push_str("2 /FillOrStroke ,\n/Dictionary : /NotRecorded ,\n/StrokeStyle : 0 R\n");
        s.push_str(&ops);
        s.push_str("0 1 0 0 0 Xy\n");
        ai_ops::line_style(s, st);
        s.push_str("0 XR\n1 0 Xd\n/Def ; \n (StrokeStyle) ,\n");
        if let Some(p) = &rotated {
            real_array(s, "BSVariableWidthTValuesArray", p.points.iter().map(|q| q.0));
            real_array(s, "BSLeftWidthsArray", p.points.iter().map(|q| q.1));
            real_array(s, "BSRightWidthsArray", p.points.iter().map(|q| q.2));
        }
        s.push_str(END_BASIC);
        Some(())
    }

    /// A gradient instance's focal point (`Bh`, radial gradients only) and its `flag (name) x y
    /// angle length a b c d tx ty 1 Bg` line for placed gradient `g` on `path`, as a fill's style
    /// holds them ([`Self::instance_head`]).
    fn gradient_bg(&mut self, g: &vectorcraft_color::GradientPaint, path: &BezPath) -> Option<String> {
        let saved = std::mem::take(&mut self.body);
        self.instance_head(g, false, path);
        let line = std::mem::replace(&mut self.body, saved);
        (!line.is_empty()).then_some(line)
    }

    /// An appearance item's filter: its basic filter, or a chain of it, its effects and its
    /// transparency. `closed`: the closure of the outline `on` holds ([`bezpath_closure`]), for a
    /// stroke whose width profile starts along it.
    fn item_filter(&mut self, s: &mut String, item: &AppearanceItem, on: PaintOn<'_>, closed: Option<bool>) -> Option<()> {
        let plain = item.opacity() >= 1.0 && item.blend() == BlendMode::Normal && item.effects().is_empty();
        let mut basic_text = String::new();
        // In a chain, the chain holds the item's visibility.
        let visible = item.visible() || !plain;
        match item {
            AppearanceItem::Fill(f) => self.fill_filter(&mut basic_text, f, visible, on)?,
            AppearanceItem::Stroke(st) => self.stroke_filter(&mut basic_text, st, visible, closed)?,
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
    /// where the appearance puts them), its effects and its blend filter. Its fills paint on `on`
    /// ([`Self::fill_filter`]). `None` when a fill, stroke or effect isn't one written here.
    pub(super) fn style_text(&mut self, ap: &Appearance, xy: Xy, on: PaintOn<'_>) -> Option<String> {
        let mut s = String::from(
            "/ActiveStyle :\n/CompoundFilter :\n(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n\
             /CompoundFilter :\n(Stack Style Filter) 0 0 /Filter ,\n1 /Visible ,\n",
        );
        let ci = ap.contents_index.unwrap_or(0).min(ap.items.len());
        let painting: Vec<(usize, &AppearanceItem)> = ap.items.iter().enumerate().filter(|(_, i)| !i.paint().is_none()).collect();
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
        for e in &ap.effects {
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
    pub(in crate::ai_editing) fn panel_styles(&mut self, own: bool, refused: &HashSet<String>, past: &HashSet<String>) {
        let doc = self.doc;
        // A new document's styles are what the reader gives a file without a style list; they are
        // still written when an object is linked to one of them, so that it keeps its link.
        let definitions = self.symbol_styled.values().chain(self.pattern_styled.values()).flat_map(HashMap::values);
        let mut linked: HashSet<u32> = self.styled.values().chain(definitions).filter_map(|n| n.extras().graphic_style).collect();
        // Type in envelopes' contents is only among the styled objects while these are written.
        doc.layers.iter().chain(doc.symbols.iter().map(|s| &s.art)).for_each(|n| links_in_envelopes(n, &mut linked));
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
            let patterned = has_fill(g, |p| matches!(p, Paint::Pattern { .. }));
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

    /// Does the reader read `name` in the style list, and has no style written it?
    fn name_free(&self, name: &str) -> bool {
        !self.styles.listed_names.contains(name) && name_listed(name)
    }

    /// Write graphic style `g`, at `place` in the panel, or leave it out with a warning. One whose Free
    /// Distort would draw another outline once reopened ([`distorts_apart`]) is written with a warning.
    fn panel_style(&mut self, place: usize, g: &GraphicStyle) {
        let Some(text) = self.name_free(&g.name).then(|| self.panel_text(g)).flatten() else { return self.warn(PANEL_STYLES) };
        if distorts_apart(&g.appearance) {
            self.warn(PANEL_DISTORTS);
        }
        if objects_name(g) {
            self.styles.panel.insert(g.id, self.styles.known.len());
        }
        self.styles.listed_names.insert(g.name.clone());
        self.styles.listed.push((place, g.name.clone()));
        self.styles.known.push((g.name.clone(), text));
    }

    /// The style text of graphic style `g`, `None` when the reader wouldn't read it as it is. The
    /// definitions only the panel's styles use are written with those only the palette uses. A style
    /// that isn't written leaves no definition behind, no objects counted for one and no warning but
    /// those of the limits art was left out for ([`Self::definitions_rollback`]).
    fn panel_text(&mut self, g: &GraphicStyle) -> Option<String> {
        let mark = self.definitions_mark();
        let was = std::mem::replace(&mut self.in_palette, true);
        let xy = Xy { blend: g.blend, opacity: g.opacity.clamp(0.0, 1.0), isolate: g.isolate, knockout: g.knockout, shape: false };
        let text = self.style_text(&g.appearance, xy, PaintOn::Any).filter(|t| self.panel_reads(g, t));
        self.in_palette = was;
        if text.is_none() {
            self.definitions_rollback(mark);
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
            if let AppearanceItem::Fill(f) = item
                && let Paint::Pattern { pattern, xf } = &f.paint
            {
                if !self.pattern_writable(pattern) || self.pattern_matrix(pattern, *xf).is_none() {
                    return false;
                }
                f.paint = Paint::solid(Color::BLACK);
            }
        }
        self.panel_style_fits(&plain)
    }

    /// Does the reader read graphic style `g` as it is written now ([`Self::panel_text`])? Defines
    /// nothing.
    fn panel_style_fits(&mut self, g: &GraphicStyle) -> bool {
        let mark = self.definitions_mark();
        let fits = self.panel_text(g).is_some();
        self.definitions_rollback(mark);
        fits
    }

    /// Does the reader read graphic style `g` from style text `text` as it is, a gradient fill as
    /// its definition holds it, without its link to a swatch, and a pattern fill under the name its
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
            let AppearanceItem::Fill(f) = item else { continue };
            f.paint = match &f.paint {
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
    /// either. Gradient fills are placed on `n`'s outline, as the object draws them; those in a stack
    /// ([`paint_stack`]) on an outline that the object's effects leave empty, or too small there
    /// for the written decimals ([`keeps_its_place`]), have no place in the drawn look for the reader
    /// to take. A style of its own that isn't written leaves no gradient definition or warning behind.
    /// An image with Transforms, or with a Warp and other effects or an opacity mask, has one only where
    /// it draws as its drawn look `n` ([`draws_as_look`]); a comparison that finds it doesn't takes its
    /// checks from those left, so a save makes no more of them than the reader. On a large canvas,
    /// [`drawn_on_large_canvas`] tells which objects have none.
    fn found_style(&mut self, n: &Node, orig: &Node) -> Option<FoundStyle> {
        if self.canvas_scale != 1.0 && drawn_on_large_canvas(orig) {
            return None;
        }
        // An instance's members are its symbol's art, which the reader has from the definition.
        let symbols = self.symbol_doc;
        let members = match &orig.kind {
            NodeKind::Group { children, .. } => children.as_slice(),
            NodeKind::SymbolInstance { symbol, .. } => {
                symbols.symbols.iter().find(|s| &s.name == symbol).map_or(&[][..], |s| std::slice::from_ref(&s.art))
            }
            _ => &[],
        };
        if !members.is_empty()
            && bakes_members(orig)
            && (!members.iter().all(|c| plain_member(c) && self.member_keeps_outline(c)) || pathfinder_changes(orig, members))
        {
            return None;
        }
        let doc = self.doc;
        let compared = shaped_image(orig) && !std::ptr::eq(n, orig);
        if let Some(name) = self.linked_style(n, orig, compared) {
            return Some(FoundStyle::Panel(name));
        }
        // The comparison with its graphic style left too few checks for another.
        if compared && self.checks_left < checks_of(orig) {
            self.drawn_warps += 1;
            self.warn(WARPED_IMAGES);
            return None;
        }
        let brushed = brushed(orig);
        let styled = !orig.appearance.effects.is_empty() || brushed || paint_stack(orig) || painted_type(orig);
        // Type takes any style the reader reads ([`object_reads`]).
        let held = matches!(orig.kind, NodeKind::Text(_)) || own_style_holds(orig) || warped_image(orig) || live_effects_image(orig);
        if !styled || !held {
            return None;
        }
        let gradients = || orig.appearance.items.iter().filter(|i| matches!(i.paint(), Paint::Gradient(_)));
        // One gradient fill is read as the object's own, and several only in a paint stack.
        if !paint_stack(orig) && gradients().filter(|i| i.is_fill()).count() > 1 {
            return None;
        }
        let graded = gradients().next().is_some();
        let path = drawn_outline(n, orig);
        // Is each of the stack's gradients large enough on the outline to be read back?
        let placeable = |p: &BezPath| {
            let bounds = p.bounding_box();
            gradients().all(|i| !matches!(i.paint(), Paint::Gradient(g) if !keeps_its_place(g, bounds)))
        };
        if graded && paint_stack(orig) && !path.as_ref().is_some_and(|p| !p.is_empty() && placeable(p)) {
            return None;
        }
        let saved = (graded.then(|| self.gradient_mark()), self.warnings.len());
        let rule = object_rule(orig);
        let parts = path.as_ref().map_or(0, |p| subpaths(p).len());
        let text = self
            .style_text(&orig.appearance, Xy::of(orig), PaintOn::Object(path.as_ref().map(|p| (p, rule))))
            .filter(|_| !brushed || self.brush_seeds_fit(orig))
            .filter(|t| object_reads(doc, orig, t, &mut self.styles.parsed))
            .filter(|t| !brushed || (self.shades_as_drawn(orig) && self.brushed_style_reads(t, parts, orig)))
            .filter(|t| !compared || draws_as_look(doc, n, orig, t, &mut self.styles.parsed, &mut self.checks_left));
        let Some(text) = text else {
            if let Some(mark) = saved.0 {
                self.gradient_rollback(mark);
            }
            self.warnings.truncate(saved.1);
            return None;
        };
        Some(FoundStyle::Own(text))
    }

    /// The name of the graphic style that object `orig` (`n` before baking) is linked to, when it is
    /// written with it ([`Self::found_style`]): an image `compared` with its drawn look too. A style
    /// that still waits ([`Self::panel_styles`]) is noted as one the object would have named.
    fn linked_style(&mut self, n: &Node, orig: &Node, compared: bool) -> Option<String> {
        let id = orig.extras().graphic_style?;
        let doc = self.doc;
        let g = doc.graphic_style_by_id(id).filter(|_| self.styles.panel.contains_key(&id) || self.styles.held.contains_key(&id))?;
        if !g.transparency_matches(orig) || !g.appearance_on(orig).approx_eq(&orig.appearance) || filled_even_odd(orig) {
            return None;
        }
        let Some((name, text)) = self.styles.panel.get(&id).and_then(|i| self.styles.known.get(*i)) else {
            self.styles.wanted.insert(id);
            return None;
        };
        let reads = object_reads(doc, orig, text, &mut self.styles.parsed)
            && (!compared || draws_as_look(doc, n, orig, text, &mut self.styles.parsed, &mut self.checks_left));
        reads.then(|| name.clone())
    }

    /// Write `n`, as baking left it, with an art style ([`Self::styled_object`]): the style of the
    /// object as it was before baking ([`Self::with_style`]), when it is one of the
    /// [`styled_objects`], else of what is left of a group whose Pathfinder effects are applied
    /// ([`Self::applied_style`]). `false`, with nothing written, when it has neither style, or when
    /// such a group doesn't fit within the object limit with its style, which writes its pieces
    /// twice ([`Self::with_applied_style`]). With `in_graph`, `n` is a graph written with its
    /// records, or in the art of one, where only type has its style ([`Self::graph_records`],
    /// [`Self::keeps_type_styles`]).
    pub(super) fn with_any_style(&mut self, n: &Node, in_graph: bool) -> bool {
        if let Some(orig) = self.styled.get(&n.id).cloned() {
            let left = self.check_left(n, &orig);
            if left && self.with_style(n, &orig) {
                return true;
            }
            // The images its effects made of it have its id: a style isn't looked for on each. It is
            // looked for again when the art it is in is taken out and written once more. In a graph
            // written as a graph none is looked for on images.
            if shaped_image(&orig) && !(self.in_graph && self.hidden == 0) {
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
        if in_graph {
            return false;
        }
        let Some((applied, name)) = self.applied_style(n) else { return false };
        self.hidden_effects(n);
        self.with_applied_style(n, &applied, &name)
    }

    /// Writes object `n`, on the layers or in an opacity mask's art (a symbol's and a pattern tile's
    /// included) and outside art cut to a clipping object, with its art style, when it has one
    /// ([`Self::with_any_style`]: nothing of a graph written as a graph has one but its type and its
    /// opacity masks' art). So is type of its own in a symbol's art, in an instance written as its art
    /// and in an envelope's contents. `graph`: `n` is a graph written with its records. False, for the
    /// caller to write it without one.
    pub(super) fn placed_with_style(&mut self, n: &Node, graph: bool) -> bool {
        let placed = (self.hidden == 0 && self.nest == 0 && !self.in_symbol) || self.mask_level == Some((self.hidden, self.nest));
        let drawn_graph = graph || (self.in_graph && self.mask_level.is_none());
        if self.clip.is_none() && ((placed && self.with_any_style(n, drawn_graph)) || self.styled_symbol_type(n)) {
            return true;
        }
        if placed {
            self.lost_large_style(n.id);
        }
        false
    }

    /// Warns that object `id` is written without its art style, when it is one of the
    /// [`styled_objects`] of a large canvas with live effects or a paint stack. Type has warnings of its
    /// own, and a brushed stroke written as its brush's art has the one it has on any canvas
    /// ([`super::STROKES`]).
    fn lost_large_style(&mut self, id: NodeId) {
        let lost = |n: &Arc<Node>| !is_type(n) && (!n.appearance.effects.is_empty() || paint_stack(n));
        if self.mask_canvas_scale != 1.0 && self.styled.get(&id).is_some_and(lost) {
            self.warn(LARGE_CANVAS_STYLES);
        }
    }

    /// Write group `n`, with its Pathfinder effects applied, with the style `name` of `applied`
    /// ([`Self::applied_style`]). When part of it doesn't fit within the object limit, it is taken out
    /// again (false), and the group is written as its pieces alone from here on, without its other
    /// effects: the reader would take a copy with pieces missing for the whole group. Its opacity mask
    /// is such a part, because the pieces alone may leave room for it. Groups in one another's masks
    /// aren't each tried again. A group whose Transform's copies the reader's checks have no room for
    /// ([`Self::copies_after`]) is written as its pieces alone too.
    fn with_applied_style(&mut self, n: &Node, applied: &Node, name: &str) -> bool {
        // The definitions that the group's masks ask for stay when it is taken out again, so they are
        // written before the marks: the stories of type in those masks go with the group.
        self.define_asked_symbols(n);
        let Some(copies_left) = self.copies_after(applied) else {
            self.applied_groups.remove(&n.id);
            return false;
        };
        let (charges, body, state, gs) = (self.charges(), self.body.len(), self.state, self.gs);
        let (bound, assets) = (self.bound.len(), self.asset_order.len());
        let (texts, typed) = (self.texts.written(), self.typed_definitions);
        if self.styled_object(&pieces(n), applied, name, None, copies_left, None) == Styling::Written {
            return true;
        }
        let lines = self.body.split_off(body);
        self.give_back(charges, &lines);
        self.forget_left_out(charges);
        self.bound.truncate(bound);
        self.assets_back(assets);
        self.texts_back(texts, typed);
        (self.state, self.gs, self.block_end) = (state, gs, usize::MAX);
        self.applied_groups.remove(&n.id);
        false
    }

    /// Group `n` as baking left it, with its Pathfinder effects applied, and the style of the effects it
    /// still has, for one of the [`applied_groups`] whose own style isn't written
    /// ([`Self::object_style`]). `None` when it has no effects left, or the reader wouldn't read the
    /// group of the pieces as it is with that style (a member kept beside them, hidden or under a
    /// Trap, may be of any kind), or the group or an object in it is bound to a variable: a group
    /// written so loses its bindings, and one without a style keeps them. The link to a
    /// graphic style that holds the Pathfinder effects is left out.
    pub(super) fn applied_style(&mut self, n: &Node) -> Option<(Node, String)> {
        if !self.applied_groups.contains(&n.id) || n.appearance.effects.is_empty() {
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
        if !candidate(&applied, false) {
            return None;
        }
        let name = self.object_style(n, &applied)?;
        Some((applied, name))
    }

    /// Is member `m` of a styled group, or of a styled instance's symbol, whose effects change its
    /// members' outlines (and each of its own members) written on the outline those effects draw on:
    /// every fill and stroke as the object paints it ([`Self::direct`], [`Self::direct_stroke`]), not
    /// as filled outlines, brush art or pattern tiles, and no gradient that fits its object, which
    /// the effects would fit to the new outline?
    fn member_keeps_outline(&self, m: &Node) -> bool {
        let items_keep = m.appearance.items.iter().all(|i| match i {
            AppearanceItem::Fill(f) => f.paint.is_none() || self.direct(&f.paint),
            AppearanceItem::Stroke(s) => s.paint.is_none() || self.direct_stroke(s),
        });
        items_keep && m.children().is_none_or(|c| c.iter().all(|c| self.member_keeps_outline(c)))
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
    /// ([`checks_of`]) and needs room as well ([`Self::shape_check_left`]).
    pub(super) fn check_left(&mut self, n: &Node, orig: &Node) -> bool {
        if let NodeKind::Image(im) = &orig.kind
            && live_effects_image(orig)
        {
            let shown = self.doc.shown_image(orig, im);
            if shaped_image(orig) {
                return self.shape_check_left(n, orig, &shown);
            }
            if self.image_effects == ImageEffects::None {
                return false;
            }
            let Some(bytes) = self.style_image_bytes(orig, &shown) else { return false };
            let twice = ImageRoom { objects: 3, bytes: bytes.saturating_mul(2) };
            let past = self.payload_bytes.saturating_add(twice.bytes) > super::images::max_image_data();
            if !past && self.has_room(twice.objects) {
                return true;
            }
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
        if self.checks_left > 0 && !map_changes {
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
        fn room(w: &mut Writer<'_>, n: &Node, include_masks: bool) -> ImageRoom {
            let with_points = |path: &PathData| path.subpaths.iter().filter(|sp| !sp.anchors.is_empty()).count();
            let objects = match &n.kind {
                NodeKind::Group { children, clip } => {
                    let mask = if include_masks { w.mask_room(n) } else { ImageRoom::default() };
                    let group = ImageRoom { objects: 1, bytes: 0 }.plus(mask);
                    let (group, members) = if *clip {
                        let Some((first, rest)) = children.split_first() else { return group };
                        let Some((path, _)) = super::clip_path(first) else { return group };
                        let subpaths: Vec<_> = path.subpaths.iter().filter(|sp| !sp.anchors.is_empty()).collect();
                        let objects = super::clip_object_count(&subpaths, None, None);
                        let mask = if include_masks && objects > 0 { w.mask_room(first) } else { ImageRoom::default() };
                        (group.plus(ImageRoom { objects, bytes: 0 }).plus(mask), rest)
                    } else {
                        (group, children.as_slice())
                    };
                    return members.iter().fold(group, |total, c| total.plus(room(w, c, include_masks)));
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
                n.children().into_iter().flatten().fold(0_usize, |bytes, c| bytes.saturating_add(room(w, c, false).bytes))
            };
            let art = ImageRoom { objects, bytes };
            if include_masks && (objects > 0 || !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::RulerGuide { .. })) {
                art.plus(w.mask_room(n))
            } else {
                art
            }
        }

        if self.nest >= MAX_NEST {
            return ImageRoom::default();
        }
        let Some(mask) = &orig.extras().mask else { return ImageRoom::default() };
        self.hidden += 1;
        self.nest += 1;
        let mut needed = room(self, &mask.art, true);
        self.nest -= 1;
        self.hidden -= 1;
        if self.plain_mask_root(&mask.art) && mask.art.children().is_some_and(|c| c.len() != 1) {
            needed.objects = needed.objects.saturating_sub(1);
        }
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

    /// [`Self::check_left`] for `orig`, a [`shaped_image`] of image object `shown`: the reader's
    /// checks it takes ([`checks_of`]) are left for it, and the data has room for the objects and the
    /// images of its drawn look `n` ([`look_size`]), one for each copy a Transform makes or the pieces
    /// of each ([`warped_copies`]), and for the image itself.
    /// Without that room it is written as its drawn look, where what doesn't fit is left out as in
    /// other art. So is one in a graph written as a graph.
    fn shape_check_left(&mut self, n: &Node, orig: &Node, shown: &ImageObject) -> bool {
        if self.image_effects != ImageEffects::All || (self.in_graph && self.hidden == 0) {
            return false;
        }
        let Some((objects, images)) = look_size(n) else { return false };
        let effects = &orig.appearance.effects;
        // A placed file has its preview whole in each piece.
        let pieces = effects.iter().any(|e| e.visible && e.id.starts_with("warp.")) && !self.image_placed(shown);
        let copies = if pieces { warped_copies(orig) } else { images.saturating_add(1) };
        if !self.has_room(objects.saturating_add(2)) {
            return false;
        }
        let Some(bytes) = self.style_image_bytes(orig, shown) else { return false };
        if self.payload_bytes.saturating_add(bytes.saturating_mul(copies)) > super::images::max_image_data() {
            return false;
        }
        let map_changes = effects.iter().any(warp_map_changes);
        if self.checks_left >= checks_of(orig) && !map_changes {
            return true;
        }
        self.drawn_warps += usize::from(!map_changes);
        self.warn(if map_changes { EARLIER_WARPS } else { WARPED_IMAGES });
        false
    }

    /// What is left of the reader's checks of Transform's copies ([`crate::import::CopyChecks`]) once
    /// `orig`, which isn't type (the reader checks none of type's copies) and has a style the reader
    /// reads, is written with it. `None` when its copies don't fit, or the reader would keep its
    /// drawn look because its last copy doesn't show ([`crate::import::last_copy_shows`]; so too once
    /// drawing objects to see that has taken [`Self::copy_draws`]): it is written as its drawn look,
    /// and its link to a graphic style counts as left out ([`STYLE_LINKS`]). An image takes none of
    /// them: the reader counts it with the envelopes ([`Self::shape_check_left`]), and its copies are
    /// compared with its drawn look before ([`draws_as_look`]).
    fn copies_after(&mut self, orig: &Node) -> Option<crate::import::CopyChecks> {
        if matches!(orig.kind, NodeKind::Image(_)) || crate::import::transform_copies(&orig.appearance) == 0 {
            return Some(self.copies_left);
        }
        let left = self.copies_left.after_written(orig)?;
        self.copy_draws = self.copy_draws.after_written(orig)?;
        crate::import::last_copy_shows(orig, self.doc).then_some(left)
    }

    /// Writes object `n` (as baking left it; `orig` before baking) with an art style, when there is
    /// one that the reader reads as its appearance ([`Self::object_style`]) with its copies
    /// ([`Self::copies_after`]). False, writing nothing, when there isn't, or the definitions of the
    /// symbols in an image's opacity mask leave too few of the reader's checks for the image, with a
    /// warning ([`Self::check_left`]), or the type's look or stub is
    /// cut short at the object limit ([`Styling::Cut`]); another object cut short so is written here
    /// as its drawn look, and a frame of a thread is left out. The look of a group with Pathfinder
    /// effects is its [`pieces`]. Type is written with a style on the layers, in a symbol's own art
    /// ([`Self::in_symbols_own_art`]) and, outside threads, where [`Self::keeps_type_styles`] tells, but
    /// not in opacity masks, and only when the text document
    /// holds its story ([`Self::styled_type`]), which is taken out again, with the room its paints took,
    /// when it isn't written with a style, or that of its thread ([`Self::styled_frame`]). A style is
    /// looked for once: the outlines the type is written as without one have its id. Type written with a Free Distort that would draw
    /// another outline once reopened ([`distorts_apart`]) warns ([`TYPE_DISTORTS`]). Type that baking
    /// made into its outlines warns here when it is written as them. A symbol instance is written so
    /// only when it is written as an instance ([`Self::styled_instance`]), and a gradient mesh, blend or
    /// envelope only when it is written live ([`Self::with_live_style`]). Other objects of a graph
    /// written as a graph have no style, outside its opacity masks' art.
    pub(super) fn with_style(&mut self, n: &Node, orig: &Node) -> bool {
        let NodeKind::Text(t) = &orig.kind else {
            if self.in_graph && self.hidden == 0 {
                return false;
            }
            if matches!(orig.kind, NodeKind::Mesh(_) | NodeKind::Blend { .. } | NodeKind::Envelope { .. }) {
                return self.with_live_style(n, orig);
            }
            let charges = self.charges();
            let instance = matches!(orig.kind, NodeKind::SymbolInstance { .. });
            let around = self.around_look(n, orig);
            let name = match &orig.kind {
                NodeKind::SymbolInstance { symbol, xf } => {
                    let copied = std::mem::replace(&mut self.copied, around);
                    let name = self.styled_instance(n, orig, symbol, *xf);
                    self.copied = copied;
                    name
                }
                _ => self.object_style(n, orig),
            };
            let texts_unused = |w: &mut Self| {
                // The texts an instance was to be written with ([`Self::instance_changes`]) take no room.
                w.copied_anchors = charges.copied_anchors + (w.definition_copied_anchors - charges.kept_copied_anchors);
            };
            let Some(name) = name else {
                texts_unused(self);
                return false;
            };
            // The definitions that its opacity masks and those in its brushes' art ask for stay when it
            // is taken out again; the stories of type in those masks go with it. They take their checks
            // before the object does. An instance's own symbol is defined last ([`Self::define_styled`]),
            // or already is.
            if !instance {
                self.define_mask_symbols(orig);
            } else if let Some(m) = &orig.extras().mask {
                // The definitions may hold instances with entries of their own.
                let entries = self.instance_entries.take();
                self.define_mask_symbols(&m.art);
                self.instance_entries = entries;
            }
            // An image with Transforms, checked before them, needs what they left.
            let unchecked = shaped_image(orig) && self.checks_left < checks_of(orig);
            if unchecked {
                self.drawn_warps += 1;
                self.warn(WARPED_IMAGES);
            }
            let Some(copies_left) = self.copies_after(orig).filter(|_| !unchecked) else {
                self.compare_back(charges);
                texts_unused(self);
                if instance {
                    // The instance written without a style prepares its entries again.
                    self.instance_entries = None;
                }
                return false;
            };
            let start = self.charges();
            let mut styling = self.styled_object(n, orig, &name, None, copies_left, None);
            if styling != Styling::Written {
                // Its style took comparisons for its own brush.
                self.compare_back(charges);
                texts_unused(self);
            }
            if instance && styling == Styling::NoRoom {
                // The instance alone, without a style, may still fit.
                self.forget_left_out(start);
                self.instance_entries = None;
                styling = Styling::Cut;
            }
            if styling == Styling::Cut {
                // The art baking made of an instance is counted as a copy again there.
                let copied = std::mem::replace(&mut self.copied, around);
                self.without_style(n, orig);
                self.copied = copied;
            }
            return true;
        };
        let on_layers = self.hidden == 0 && self.nest == 0 && !self.in_symbol && !self.in_graph;
        if on_layers && let Some(thread) = self.thread_of(orig.id) {
            return self.styled_frame(n, orig, t, thread);
        }
        self.styled.remove(&orig.id);
        let mut name = None;
        let lent = self.keeps_type_styles() && self.thread_of(orig.id).is_none();
        let placed = on_layers || self.in_symbols_own_art() || lent;
        if placed && type_style_reads(orig) {
            // Type that baking leaves with an appearance of its own takes two objects at least, as type
            // with a style and as outlines: without room for them it is left out before it is laid out.
            // A copy of art that holds it keeps what fits, as it does when outlines have no room.
            if lent && !self.has_room(2) && !texts::plain(n) {
                return !self.take_objects(2);
            }
            #[cfg(test)]
            TYPE_STYLES_TRIED.set(TYPE_STYLES_TRIED.get() + 1);
            // As for the objects above.
            self.define_mask_symbols(orig);
            let (before, definitions) = (self.texts.written(), self.typed_definitions);
            let typed = self.styled_type(orig.id, t);
            name = typed.as_ref().and_then(|_| self.object_style(n, orig));
            let styling = match (&name, &typed) {
                (Some(name), Some(typed)) => Some(self.styled_object(n, orig, name, Some(typed), self.copies_left, None)),
                _ => None,
            };
            self.note_definition_type(orig.id, styling == Some(Styling::Written));
            if styling != Some(Styling::Written) {
                self.texts_back(before, definitions);
            } else if distorts_apart(&orig.appearance) {
                self.warn(TYPE_DISTORTS);
            }
            if styling == Some(Styling::Cut) {
                name = None;
            }
        }
        if name.is_none() && !holds_type(n) {
            self.warn(super::TYPE);
        }
        // Without room for its objects, the type is left out, as other objects are.
        name.is_some()
    }

    /// Write object `n` (as baking left it; `orig` before baking), whose style was taken out again
    /// ([`Styling::Cut`]), without it.
    fn without_style(&mut self, n: &Node, orig: &Node) {
        // Its drawn look, which may hold an object with its id, has no style.
        let entry = self.styled.remove(&orig.id);
        self.node(n);
        // A styled group around the mask it is in may be cut too and write it once more, with
        // more room. Each mask deeper would double the work.
        if self.nest <= MAX_RETRY_NEST {
            self.styled.extend(entry.map(|e| (orig.id, e)));
        }
    }

    /// [`Self::with_style`] for `orig`, a gradient mesh, blend or envelope, which has a style only when
    /// it is written live ([`Self::live_art`]). Cut short at a limit, it is written without the style.
    fn with_live_style(&mut self, n: &Node, orig: &Node) -> bool {
        let (budget, gradients) = (self.blend_budget, (self.wrote_gradient_art, self.wrote_freeform));
        let Some(mut live) = self.live_art(n) else { return false };
        let charges = self.charges();
        let styling = self.object_style(n, orig).and_then(|name| {
            // As for the other objects of [`Self::with_style`].
            self.define_mask_symbols(orig);
            let copies_left = self.copies_after(orig)?;
            Some(self.styled_object(n, orig, &name, None, copies_left, Some(&mut live)))
        });
        if styling == Some(Styling::Written) {
            return true;
        }
        self.compare_back(charges);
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
    /// without room for any object it isn't looked at, and is left out as other objects are.
    fn styled_instance(&mut self, n: &Node, orig: &Node, symbol: &str, xf: Affine) -> Option<String> {
        if self.in_symbol || self.objects >= self.max_objects || vectorcraft_effects::needs_bake(&without_effects(orig)) {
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
            if self.instance_with_room(orig, symbol, xf) {
                self.warn(super::OBJECT_LIMIT);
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
            self.warn(super::OBJECT_LIMIT);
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
                self.live_blend(&plain).map(|b| LiveArt::Blend(plain, b))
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
    /// art drawn for a live object or an instance in it, nor on a large canvas, whose symbols the reader
    /// doesn't open with type in them?
    fn in_symbols_own_art(&self) -> bool {
        self.in_symbol && self.symbols_live && self.hidden == 0 && self.nest == 1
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

    /// The art of symbol `symbol`, `art`, that instance `n`, which is written as its art, places, with the
    /// instance's own changes and stain, and how many more objects its type may be written as. On the
    /// layers ([`Self::on_live_layers`]) it is the art before baking changed its type
    /// ([`Self::unbaked_art`]): that type is baked where the instance puts it ([`Self::placed_type`]), as
    /// the canvas draws it. An instance cut by 9-slice guides (`sliced`) can have the type in each of its
    /// nine cells. When the third value is `true`, this returns the whole art before baking
    /// ([`Self::unbaked_instance_art`]) and zero for the second value. The writer charges the objects
    /// that [`Self::baked_where_placed`] adds after baking.
    pub(super) fn instance_source(&mut self, n: &Node, symbol: &str, art: &Arc<Node>, sliced: bool) -> (Node, u64, bool) {
        let cells = if sliced { 9 } else { 1 };
        let (art, baked) = if self.on_live_layers() { self.unbaked_art(symbol, art) } else { (art.clone(), 0) };
        match self.unbaked_instance_art(n, symbol, &art, sliced) {
            Some(live) => (live, 0, true),
            None => (vectorcraft_brush::instance_art(&art, n), baked.saturating_mul(cells), false),
        }
    }

    /// `art`, the art of a symbol as an instance places it, ready for [`Self::instance_art`]: when the
    /// instance is `on_layers` ([`Self::on_live_layers`]), its type is as baking leaves it there, and the
    /// type that may be written with an art style ([`styled_objects`]) comes with it, by id, as it is
    /// before baking. Type whose id other objects of the art have, as the pieces that 9-slice guides cut
    /// it into do, gets an id of its own, but for the frames of a thread, which have no style here.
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

    /// [`Self::with_style`] for `orig`, type `t` on the layers and a frame of `thread`: written with
    /// the style [`Self::plan_thread`] found for it, its text object naming its own frame of the
    /// thread's one story. Room for its drawn look's group and its text object is kept before the
    /// thread's story is written; without room, for them or for all of its look, the frame is left
    /// out, and the story written for it is taken out again: the thread is looked at for the next
    /// frame, [`MAX_TRIES`] times at most. False when the frame has no style: its thread is written
    /// as its outlines, or the frame has nothing to draw but its characters and [`Self::text`]
    /// writes it. A Free Distort warns as in [`Self::with_style`].
    fn styled_frame(&mut self, n: &Node, orig: &Node, t: &TextObject, thread: &[NodeId]) -> bool {
        // As for the objects of [`Self::with_style`].
        self.define_mask_symbols(orig);
        let own = 1 + texts::stub_objects(t);
        if !self.take_objects(own) {
            return true;
        }
        let first = self.texts.thread_held(thread).is_none();
        let (before, definitions) = (self.texts.written(), self.typed_definitions);
        let given_up = first && self.texts.times_cut(thread) >= MAX_TRIES;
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
        let Some(name) = self.styles.frames.remove(&orig.id) else { return false };
        let typed = StyledType { text: Cow::Borrowed(t), fitted: t.dynamic_text, story, frame };
        let styling = self.styled_object(n, orig, &name, Some(&typed), self.copies_left, None);
        if styling == Styling::Cut {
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
    /// appearance ([`Self::object_style`], kept in [`Styles::frames`]). As for type outside a thread
    /// ([`Self::styled_type`]), such a frame's text has no attributes that the text document leaves
    /// out. A frame in a graph gets no style: the graph may be written as a graph. False, with no
    /// story and no style left behind, when the thread isn't one story of type: all its frames
    /// are then written as their outlines.
    fn plan_thread(&mut self, thread: &[NodeId]) -> bool {
        let doc = self.doc;
        // On the layers (objects of opacity masks' art are in `styled` too), outside graphs.
        let on_layers = |id: NodeId| doc.ancestry(id).is_some_and(|ids| !ids.iter().filter_map(|a| doc.node(*a)).any(|a| a.extras().graph.is_some()));
        // The frames that may have a style, as they are before baking.
        let own: HashMap<NodeId, Arc<Node>> = thread
            .iter()
            .filter_map(|id| self.styled.get(id))
            .filter(|n| type_style_reads(n) && on_layers(n.id))
            .map(|n| (n.id, n.clone()))
            .collect();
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
        let (known, next_anon, warned) = (self.styles.known.len(), self.styles.next_anon, self.warnings.len());
        let mut styled = HashMap::new();
        for orig in thread.iter().filter_map(|id| own.get(id)) {
            #[cfg(test)]
            TYPE_STYLES_TRIED.set(TYPE_STYLES_TRIED.get() + 1);
            if type_of(placed.get(&orig.id).unwrap_or(orig)).is_some_and(|t| !self.texts.loses_in_story(t))
                && let Some(name) = self.object_style(orig, orig)
            {
                styled.insert(orig.id, name);
            }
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
            self.texts.paint_bytes = paint_bytes;
            self.styles.forget(known, next_anon);
            self.warnings.truncate(warned);
            return false;
        }
        self.styles.frames.extend(styled);
        true
    }

    /// The story of type `t` of object `id`, which is in no thread, added to the text document for
    /// the type to be written with an art style: type which the text document holds
    /// ([`texts::holds_type`]) with all its characters' patterns and gradients
    /// ([`Self::held_texts`]) and all its attributes ([`texts::TYPE_ATTRIBUTES`]): those left out (an
    /// underline, a painted frame, tab stops the text document has no room for) show in the drawn look, which the reader replaces with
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
    /// text variables (those of a group's members too, [`Self::own_level`]); then `1 (name) XW`.
    /// The look's group, the object itself and in a copy of art the style's name are counted first
    /// ([`Self::take_art`]), and an image written before is checked against the limit on image data
    /// after writing: without room for the objects, the name or all the image's pixels, nothing is
    /// written ([`Styling::NoRoom`]), and the object counts neither as written with its graphic style
    /// nor as written with a brush on its stroke. A stack with a gradient fill ([`graded_stack`]) without
    /// room for the objects or the name is written as its drawn look instead, which may fit
    /// ([`Styling::Cut`]), and so is live art, without the style. So too when some of the look's art, of
    /// the object or of its opacity mask's art is left out for a limit after that, live art isn't
    /// written live, an instance's symbol then has no
    /// definition ([`Self::define_styled`]), or the images in the mask of an image with effects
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
        let own = match &orig.kind {
            NodeKind::Path { path, .. } => super::object_count(path.subpaths.iter().filter(|sp| !sp.anchors.is_empty()).count()),
            NodeKind::Compound { .. } => super::object_count(compound_path(orig).subpaths.iter().filter(|sp| !sp.anchors.is_empty()).count()),
            NodeKind::Group { .. } | NodeKind::Image(_) | NodeKind::SymbolInstance { .. } => 1,
            _ if live.is_some() => 1,
            _ => typed.map_or(0, |typed| texts::stub_objects(&typed.text) + self.contents_copies()),
        };
        // The type's text counts in a copy of art, as [`Self::text`] counts it.
        let text = typed.map_or(0, |typed| texts::stub_anchors(&typed.text).saturating_add(vectorcraft_brush::type_size(&typed.text)));
        let around = self.around_look(n, orig);
        let in_look = std::mem::replace(&mut self.copied, around);
        let copied = if let NodeKind::Image(im) = &orig.kind {
            let im = self.doc.shown_image(orig, im);
            self.image_written(self.doc.image_blob(&im).map(|b| &b.bytes), self.image_placed(&im))
        } else {
            false
        };
        let charges = self.charges();
        let room = self.take_art(1 + own, long_text(name.len()).saturating_add(text));
        self.copied = in_look;
        if !room {
            // One object, such as a mesh, may still fit without its look.
            if !graded_stack(orig) && live.is_none() {
                return Styling::NoRoom;
            }
            self.replaced_since(charges);
            self.cut_on_path(charges);
            return Styling::Cut;
        }
        let mask_taken_out = std::mem::take(&mut self.mask_taken_out);
        let shaped = shaped_image(orig);
        self.image_effects_written |= raster_effects_image(orig);
        self.image_shapes_written |= shaped;
        let (images, shortfalls) = (self.image_left_out, self.shortfalls);
        self.copies_left = copies_left;
        let start = self.body.len();
        let (state, gs, block_start, block_end) = (self.state, self.gs, self.block_start, self.block_end);
        let (bound_before, assets) = (self.bound.len(), self.asset_order.len());
        let (mut texts, mut definitions) = (self.texts.written(), self.typed_definitions);
        let (placed, was_typed, wrap_moved, deform) = (self.placed, self.typed, self.wrap_moved, self.deform);
        let (wrote_fixed, wrote_pattern, inner_scale) = (self.wrote_fixed, self.wrote_pattern, self.inner_scale);
        // An instance's entries ([`Self::styled_instance`]) go in the object's own dictionary; the
        // instance in its look, or written without a style, prepares them again for its own.
        let own_entries = match &orig.kind {
            NodeKind::SymbolInstance { .. } => self.instance_entries.take(),
            _ => None,
        };
        let entries = (self.root_entries.clone(), self.instance_entries.clone(), self.blend_role.clone());
        let on_path = self.on_path.member();
        let clip = self.clip.clone();
        let windowed = copied.then(|| self.windowed.take());
        let linked = orig
            .extras()
            .graphic_style
            .and_then(|id| self.styles.panel.get(&id))
            .and_then(|i| self.styles.known.get(*i))
            .is_some_and(|(p, _)| p == name);
        if linked {
            // [`style_links`] counts the links in a symbol's art once, for its definition.
            self.styles.links_written += usize::from(around == 0);
        } else if brushed(orig) {
            self.brush_set.live_written += 1;
        }
        // Its images are checked together after writing: none is left out alone.
        let images_fit = self.images_fit;
        self.images_fit |= matches!(orig.kind, NodeKind::Image(_));
        self.state(orig.locked, !orig.visible);
        let xy = Xy::of(orig);
        let was = self.in_look;
        self.in_look = true;
        // The reader draws the look apart from the clipping groups around the object to compare it
        // with the object's effects, and keeps the object itself: neither is cut to those groups.
        let shown_by = std::mem::take(&mut self.shown);
        self.line("u");
        if vectorcraft_effects::has_pathfinder(orig) {
            self.look_art(&pieces(n), live.as_deref());
        } else {
            self.look_art(n, live.as_deref());
        }
        self.line("U");
        self.write_xy(xy);
        self.line("0 0 Xd\n6 () XW");
        self.in_look = was;
        self.copied = around;
        if matches!(orig.kind, NodeKind::SymbolInstance { .. }) {
            // The masks in its look write their type as outlines, so the stories so far are those of the
            // definitions they asked for, which stay: only its own mask's go with it.
            (texts, definitions) = (self.texts.written(), self.typed_definitions);
        }
        // The object, on `%_` lines, in its own state (the look's members may have changed it).
        self.state(orig.locked, !orig.visible);
        let saved = std::mem::take(&mut self.body);
        // On the layers, a linked image's copy is a placed file; in an opacity mask's art, it is
        // embedded, as other linked images there are.
        let on_layers = self.hidden == 0;
        self.hidden += 1;
        let fit = drawn_outline(n, orig).map(|p| p.bounding_box());
        // A path's, an image's or live art's objects were kept for it above; it counts them itself.
        if !matches!(orig.kind, NodeKind::Group { .. } | NodeKind::Text(_) | NodeKind::SymbolInstance { .. }) {
            self.objects -= own;
        }
        if matches!(orig.kind, NodeKind::SymbolInstance { .. }) {
            self.instance_entries = own_entries;
        }
        // The document's own object, or its copy in a layer of its own: its dictionary and its
        // members' name their variables.
        let of_document = self.layered == Some(n.id) || self.doc.node(n.id).is_some_and(|d| std::ptr::eq(d, n));
        // Another object being written so may hold this one, in a member's opacity mask.
        let outer_level = std::mem::replace(&mut self.own_level, of_document.then_some((self.hidden, self.nest)));
        let own_bytes = self.styled_itself(orig, typed, on_layers, fit, xy);
        self.images_fit = images_fit;
        let lost = live.is_some_and(|live| !self.styled_live(live, xy));
        // Taken before the dictionary, whose opacity mask art may hold envelopes of its own.
        let bent = std::mem::take(&mut self.deform);
        let mut cut = lost || self.art_left_out_since(charges);
        if shaped && !cut {
            // The mask's room check includes the parent's editable copy and look group.
            let group = usize::from(!matches!(n.kind, NodeKind::Group { clip: false, .. }));
            self.image_shapes = self.image_shapes.plus(ImageRoom { objects: own + group, bytes: own_bytes });
            self.shaped_effects_written += usize::from(orig.appearance.effects.iter().any(raster_effect));
        }
        // Only the mask in this object's dictionary contributes to its retry.
        self.mask_taken_out = super::MaskRoom::default();
        if !cut {
            self.dictionary(orig);
            // Its opacity mask is left out when its art has no room.
            cut = self.art_left_out_since(charges);
        }
        if bent {
            self.line(&super::envelopes::plugin_line());
        }
        self.own_level = outer_level;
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
        // The warnings stay: definitions its mask's art wrote first are kept.
        self.give_back(charges, &lines);
        self.bound.truncate(bound_before);
        self.assets_back(assets);
        // Type in the masks of its members, or in its own.
        self.texts_back(texts, definitions);
        (self.state, self.gs, self.block_start, self.block_end) = (state, gs, block_start, block_end);
        (self.placed, self.typed, self.wrap_moved, self.deform) = (placed, was_typed, wrap_moved, deform);
        (self.wrote_fixed, self.wrote_pattern, self.inner_scale) = (wrote_fixed, wrote_pattern, inner_scale);
        (self.root_entries, self.instance_entries, self.blend_role) = entries;
        self.on_path.member_back(on_path);
        self.clip = clip;
        if let Some(windowed) = windowed {
            self.windowed = windowed;
        }
        if cut {
            // What has no room when it is written without its style is counted then.
            self.replaced_since(charges);
            self.image_effects_back(orig, charges, images, shortfalls);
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

    /// Write the object itself on its `%_` lines, for [`Self::styled_object`]: `orig` in the state and
    /// transparency already written for it. `fit`: the bounds its gradient fill is placed on. `on_layers`:
    /// it isn't in an opacity mask's art. The bytes of image data it took, of an image.
    fn styled_itself(&mut self, orig: &Node, typed: Option<&StyledType>, on_layers: bool, fit: Option<Rect>, xy: Xy) -> usize {
        let before = self.payload_bytes;
        match &orig.kind {
            NodeKind::Path { path, rule, .. } => self.styled_outline(orig, path, *rule, fit, xy),
            NodeKind::Compound { rule, .. } => self.styled_outline(orig, &compound_path(orig), *rule, fit, xy),
            // The reader checks the object only when it is an image with a Warp or Transforms, not
            // its gray outline.
            NodeKind::Image(im) => {
                let was = std::mem::replace(&mut self.styled_copy, on_layers);
                if self.image(orig, &self.doc.shown_image(orig, im), xy) && (shaped_image(orig) || warped_image(orig)) {
                    self.checks_left = self.checks_left.saturating_sub(checks_of(orig));
                }
                self.styled_copy = was;
                return self.payload_bytes.saturating_sub(before);
            }
            NodeKind::Group { children, clip } => {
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
            NodeKind::SymbolInstance { symbol, xf } => self.instance_record(orig, symbol, *xf),
            _ => {
                if let Some(typed) = typed {
                    self.styled_stub(typed, xy);
                }
            }
        }
        0
    }

    /// `orig`, cut short since `c` ([`Styling::Cut`]), is written again without its style. An image
    /// without its effects needs less room, so nothing is missing yet: art and images left out since
    /// then no longer count, nor do the objects written without their effects since
    /// ([`Self::effects_left_out`]), and the warnings about them go. A definition written since stays,
    /// and has all of its art, but the objects in it still count. Not when one fell short, which may
    /// not be tried again. At `c`, `image_left_out` was whether an image was left out, and `shortfalls`
    /// how often definitions fell short.
    fn image_effects_back(&mut self, orig: &Node, c: super::Charges, image_left_out: bool, shortfalls: usize) {
        if !live_effects_image(orig) || self.shortfalls != shortfalls {
            return;
        }
        self.forget_left_out(c);
        self.effects_left_out = c.effects_left_out + (self.definition_effects_left_out - c.kept_effects_left_out);
        if self.effects_left_out == 0 {
            self.warnings.retain(|w| w != super::EFFECTS);
        }
        if !image_left_out {
            self.image_left_out = false;
            self.warnings.retain(|w| w != super::images::IMAGE_DATA);
        }
    }

    /// The art of the drawn look of object `n`, as baking left it, or of live art `live`: without the
    /// object's name, transparency and opacity mask, a group's members without their group. A blend's
    /// steps and an envelope's art have the gradients the live object after the look has
    /// ([`Self::flat_gradients`]).
    fn look_art(&mut self, n: &Node, live: Option<&LiveArt>) {
        let mut look = n.clone();
        (look.name, look.opacity, look.blend, look.isolate, look.knockout, look.knockout_shape) =
            (None, 1.0, BlendMode::Normal, false, Knockout::Neutral, false);
        if look.extras().mask.is_some() {
            look.extras_mut().mask = None;
        }
        match (&look.kind, live) {
            (_, Some(LiveArt::Mesh(mesh))) => self.mesh_look(mesh),
            (_, Some(LiveArt::Blend(plain, _) | LiveArt::Envelope(plain, _))) => {
                let flat = std::mem::replace(&mut self.flat_gradients, true);
                self.drawn_art(plain, Xy::PLAIN, None, false);
                self.flat_gradients = flat;
            }
            (NodeKind::Group { children, clip: false }, _) => {
                for c in children {
                    self.node(c);
                }
            }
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
    /// A style that only holds a paint of type is written when the text document names it: type
    /// whose story isn't written (written as its outlines instead) leaves none behind.
    ///
    /// So is an object's own style, once art was left out for the object limit, only when an object
    /// in the definitions `s` holds or on the layers names it: an object taken out again
    /// ([`Styling::Cut`]) leaves none behind, which may name a brush that isn't written.
    pub(in crate::ai_editing) fn art_styles(&self, s: &mut String) {
        let named = self.texts.named_styles();
        // A group or an image with effects written without its style leaves nothing counted
        // ([`Self::with_applied_style`], [`Self::styled_object`]).
        let images = self.image_effects_written || self.image_shapes_written;
        let limited = self.left_out > 0 || images || self.warnings.iter().any(|w| w == super::OBJECT_LIMIT);
        let used: Option<HashSet<&str>> = limited.then(|| {
            let lines = s.lines().chain(self.body.lines()).map(|l| l.trim_start_matches("%_"));
            lines.filter(|l| l.starts_with("1 (") && l.ends_with(") XW")).collect()
        });
        let listed: HashSet<&str> = self.styles.listed.iter().map(|(_, name)| name.as_str()).collect();
        let keeps = |name: &String| {
            if named.contains(name.as_str()) {
                return true;
            }
            let marked = || used.as_ref().is_none_or(|u| u.contains(format!("1 {} XW", ps::bytes(name.as_bytes())).as_str()));
            !self.styles.type_paints.contains(name) && (listed.contains(name.as_str()) || marked())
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

/// What [`Writer::styled_object`] did with an object.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Styling {
    /// Written with its style.
    Written,
    /// Left out: no room for its look's group, the object and in a copy of art the style's name
    /// ([`Writer::take_art`]), or for the pixels of all its copies ([`Writer::payload_bytes`]).
    NoRoom,
    /// Taken out again, as some of its look, of the object or of its opacity mask had no room, or not
    /// written, as a stack with a gradient fill had none for its look's group and the object: it is
    /// written as its drawn look, without its style; a frame of a thread is left out
    /// ([`Writer::styled_frame`]).
    Cut,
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
/// along, to within what the reader takes for that: the brush draws the same without it, and the reader
/// reads it as none.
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

/// What a gradient mesh, blend or envelope is written live with ([`Writer::live_art`]): the mesh with
/// its record, or the blend or envelope without its effects and what its data holds.
enum LiveArt {
    Mesh(StyledMesh),
    Blend(Node, LiveBlend),
    Envelope(Node, Record),
}

/// `n` without its live effects.
fn without_effects(n: &Node) -> Node {
    let mut plain = n.clone();
    plain.appearance.effects.clear();
    plain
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
/// [`live_effects_image`]) and Zig Zag, Pucker & Bloat, or Gaussian Blur with a brushed stroke.
/// Pucker & Bloat requires the whole object to move with its outline ([`crate::import::reshapes_whole`]).
/// Gaussian Blur on a path or compound path uses the file's radius setting, which has no linear-light
/// option. [`object_reads`] checks that the style preserves the effect's settings, and
/// [`Writer::brushed_style_reads`] checks the brushed stroke with its effects.
fn own_style_holds(n: &Node) -> bool {
    let ap = &n.appearance;
    let brushed = brushed(n);
    let path = matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
    let panel_only = |e: &Effect| match e.id.as_str() {
        "distort.zigZag" if brushed => false,
        "distort.puckerBloat" if brushed && path => !crate::import::reshapes_whole(n, ap),
        "blur.gaussian" if brushed && path => e.params["linear"].as_bool() == Some(true),
        id => ["warp.", "distort.", "blur."].iter().any(|p| id.starts_with(p)),
    };
    ap.items.iter().filter(|i| !i.paint().is_none()).all(|i| i.effects().is_empty()) && !ap.effects.iter().any(panel_only)
}

/// Does graphic style `g` have a fill whose paint `is` one?
fn has_fill(g: &GraphicStyle, is: impl Fn(&Paint) -> bool) -> bool {
    g.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Fill(f) if is(&f.paint)))
}

/// Can an object be written with graphic style `g` when the panel has it? The reader reads no pattern
/// on an object's style, and an object's gradient has a placement, which the style's doesn't: it links
/// no object to a style with either.
fn objects_name(g: &GraphicStyle) -> bool {
    g.id != 0 && !has_fill(g, |p| matches!(p, Paint::Gradient(_) | Paint::Pattern { .. }))
}

/// Does the reader read `name` in a style list?
fn name_listed(name: &str) -> bool {
    name.len() <= crate::import::MAX_LISTED_NAME && crate::import::read_style_list((ps::bytes(name.as_bytes()) + "\n").as_bytes()) == [name]
}

/// `ap` with the colors its style text holds in `doc`'s color model ([`ai_ops::in_mode`]): its solid
/// colors that name no swatch the text names, and the colors of its shadows and glows. An RGB
/// document's appearance is unchanged. Gradients are left as they are: the reader takes the object's own.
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
        if let Paint::Solid { color, swatch, .. } = paint
            && !swatch.as_deref().is_some_and(|name| name == REGISTRATION || ai_ops::full_color(doc, name).is_some())
        {
            *color = ai_ops::in_mode(*color, doc.color_mode);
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
/// path with a style it reads on any object or a paint stack ([`paint_stack`]), or a group, symbol instance,
/// gradient mesh, blend or envelope with no fills or strokes of its own and no Zig Zag (which the reader compares with the drawn look
/// of a path or compound path), with effects that move the outline only where the reader reads them
/// ([`crate::import::parsed_moves_with`]), and Pucker & Bloat and Pathfinder effects only on a group
/// that doesn't clip, or an image with a style of one Warp ([`warped_image`]),
/// of Warps and Transforms with or without other effects ([`shaped_image`]) or of shadows, glows,
/// feathers and blurs ([`raster_effects_image`]) it reads on any object?
/// The reader takes an image's Warp and Transforms where it draws with them as its drawn look. A path
/// or compound path keeps its own fill rule, which the reader takes from the object and not from the
/// style. [`Writer::brushed_style_reads`] checks a brushed stroke's own brush settings. Type takes any
/// style without Pathfinder effects that has a fill, a stroke or an effect, with its characters where
/// the style has them. A Free Distort that would draw another outline once reopened ([`distorts_apart`]) is
/// read as it is on type only, which stays type with a warning ([`Writer::with_style`]). `parsed`
/// holds the texts already parsed.
fn object_reads(doc: &Document, n: &Node, text: &str, parsed: &mut Parsed) -> bool {
    if !matches!(n.kind, NodeKind::Text(_)) && distorts_apart(&n.appearance) {
        return false;
    }
    let Some(st) = parsed.get(text) else { return false };
    // The object is painted with its gradient fill, wherever in the stack it is
    // ([`Writer::styled_outline`]), and its drawn look with each of several.
    let own: Vec<&Paint> =
        n.appearance.items.iter().filter(|i| i.is_fill()).map(AppearanceItem::paint).filter(|p| matches!(p, Paint::Gradient(_))).collect();
    let Some(mut read) = crate::import::read_parsed_style(st, &own) else { return false };
    if matches!(n.kind, NodeKind::Text(_)) {
        // The reader leaves the style, and its link, off type when it reads nothing in it.
        let empty = read.appearance.items.is_empty() && read.appearance.effects.is_empty();
        return !empty && !read.pathfinder && same_appearance(&read.appearance, &in_document_colors(doc, &n.appearance));
    }
    let group = matches!(n.kind, NodeKind::Group { .. });
    let instance = matches!(n.kind, NodeKind::SymbolInstance { .. });
    let image = matches!(n.kind, NodeKind::Image(_));
    let live = matches!(n.kind, NodeKind::Mesh(_) | NodeKind::Blend { .. } | NodeKind::Envelope { .. });
    let zig_zag = || read.appearance.effects.iter().any(|e| e.id == "distort.zigZag");
    let image_reads = read.image_shape && (warped_image(n) || shaped_image(n)) || read.simple && raster_effects_image(n);
    if (image && !image_reads)
        || (!image && !(read.simple || read.stacked && paint_stack(n)))
        || ((group || instance || live) && (!read.appearance.items.is_empty() || zig_zag()))
        || ((instance || matches!(n.kind, NodeKind::Group { clip: true, .. })) && crate::import::puckers_outline(&read.appearance.effects))
        || (!matches!(n.kind, NodeKind::Group { clip: false, .. }) && read.pathfinder)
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
/// strokes' ignored `profile_start` zeroed) to match `.ai` style read-back.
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
                    None => {}
                }
            }
        }
    }
    Cow::Owned(out)
}

/// Do appearances `a` and `b` draw the same, as the reader reads one written from the other: the
/// fills and strokes that paint, within the written numbers' precision, and the effects with
/// their settings filled in from their defaults (blending modes in any case, colors as colors). A
/// width profile that a stroke's brush doesn't follow doesn't draw, and the reader gives it none.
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
                && !st.brush_uses_width_profile
            {
                (st.profile, st.profile_start) = (None, 0.0);
            }
        }
        // The writer shortens repeated dash lists without changing their painted period.
        // Compare those representations equally so a linked style can stay live.
        for i in &mut ap.items {
            if let AppearanceItem::Stroke(st) = i
                && let Some(d) = st.dash.as_mut().filter(|d| d.is_dashed())
                && let Some(pattern) = ai_ops::dash_pattern(&d.pattern)
            {
                d.pattern = pattern.to_vec();
            }
        }
        for e in ap.effects.iter_mut().chain(ap.items.iter_mut().flat_map(|i| i.effects_mut().iter_mut())) {
            e.params = normalized_params(e);
        }
        serde_json::to_value(&ap).unwrap_or(Value::Null)
    };
    near(&norm(a), &norm(b))
}

/// Effect `e`'s settings with its defaults filled in, its blending mode in lower case and its color as
/// `#rrggbb`. A Warp's or Free Distort's map `version` is left out: the file holds the effect's
/// settings, and the reader gives every one it reads the newest map, so a warp saved before the
/// version existed is written with its settings as before. An object whose Free Distort would draw
/// another way is told apart by [`distorts_apart`]. A Pathfinder effect's Pathfinder Options are the
/// ones it draws with, the defaults where it holds none, and no Divide and Outline Will Remove
/// Unpainted Artwork for an operation that doesn't use it. Its precision is the text of the number
/// written for it, which [`near`] compares exactly: precisions a few thousandths of a point apart are
/// different settings, and one scaled and scaled back is the same.
fn normalized_params(e: &Effect) -> Value {
    let mut p = vectorcraft_effects::merged_params(&e.id, &e.params);
    if vectorcraft_effects::takes_pathfinder_options(&e.id) {
        let mut options = vectorcraft_effects::PathfinderEffectOptions::from_params(&p);
        options.remove_unpainted &= crate::import::pathfinder_removes_unpainted(&e.id);
        if let (Value::Object(m), Value::Object(options)) = (&mut p, options.to_params()) {
            m.extend(options);
        }
        p["precision"] = Value::String(format!("{:.4}", crate::import::pathfinder_precision(options.precision)));
    }
    if vectorcraft_effects::takes_map_version(&e.id)
        && let Value::Object(m) = &mut p
    {
        m.remove("version");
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
        // The Transforms would store 20,100 glows: there is no comparison, and no check is taken.
        let glow = vectorcraft_effects::new_effect("stylize.outerGlow", &serde_json::json!({"radius": 3.0})).unwrap();
        let moved = vectorcraft_effects::new_effect("distort.transform", &serde_json::json!({"moveH": 1.0})).unwrap();
        let effects = std::iter::once(glow).chain(std::iter::repeat_n(moved, 200)).collect();
        orig.appearance = Appearance { effects, ..Appearance::default() }.into();
        let mut w = Writer::new(&doc, kurbo::Affine::IDENTITY, (0.0, 0.0));
        w.checks_left = 1;
        assert!(w.object_style(&at(220.0), &orig).is_none());
        assert_eq!(w.checks_left, 1);
    }

    /// Art taken out gives back the room counted for the images with Transforms in it, except those in
    /// definitions.
    #[test]
    fn art_taken_out_gives_back_the_room_of_its_images() {
        let doc = Document::new(200.0, 100.0);
        let room = |objects: usize, bytes: usize| ImageRoom { objects, bytes };
        for (defined, left) in [(false, room(2, 5)), (true, room(5, 15))] {
            let mut w = Writer::new(&doc, kurbo::Affine::IDENTITY, (0.0, 0.0));
            w.image_shapes = room(2, 5);
            let c = w.charges();
            w.image_shapes = room(5, 15);
            if defined {
                w.keep_since(c);
            }
            w.image_shapes = room(9, 115);
            w.give_back(c, "");
            assert_eq!(w.image_shapes, left, "defined: {defined}");
        }
    }

    /// An image without room for its shadow beside another image's Transform makes the Transforms be
    /// applied: before a graph is written as its art for the limit on image data, and after it for the
    /// object limit. Not when an image with a Transform has a shadow too, nor for an image taken out
    /// again, except one in a definition.
    #[test]
    fn a_shadow_without_room_is_counted_for_the_limit_it_lacks() {
        let doc = Document::new(200.0, 100.0);
        let writer = || {
            let mut w = Writer::new(&doc, kurbo::Affine::IDENTITY, (0.0, 0.0));
            w.image_shapes_written = true;
            w
        };
        for (data, before, after) in [(true, Some(ImageEffects::Raster), None), (false, None, Some(ImageEffects::Raster))] {
            let mut w = writer();
            assert_eq!((w.image_effects_cut(), w.image_effects_crowd()), (None, None), "data: {data}");
            w.count_short(data);
            assert_eq!((w.image_effects_cut(), w.image_effects_crowd()), (before, after), "data: {data}");
            w.shaped_effects_written = 1;
            assert_eq!((w.image_effects_cut(), w.image_effects_crowd()), (None, None), "data: {data}, its own shadow");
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
                let retry = if defined { (None, None) } else { (before, after) };
                assert_eq!((w.image_effects_cut(), w.image_effects_crowd()), retry, "data: {data}, defined: {defined}");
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
        assert_eq!(w.image_effects_crowd(), Some(ImageEffects::Raster));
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
