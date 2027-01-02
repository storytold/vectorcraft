//! The 3D art of the members of a group or layer, drawn before the geometry effects of that group or
//! layer reshape it ([`with_three_d_members_drawn`]).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use vectorcraft_doc::{Document, Effect, Node, NodeKind, SymbolOverride};

use super::{DRAWN, DRAWN_IMAGES, DRAWN_PLACED, has_own_paint, has_pathfinder, is_container};
use crate::solids::Build;

/// What the evaluation of groups and layers running on this thread does with the 3D art of their
/// members.
#[derive(Clone, Copy)]
struct State {
    /// How many [`with_three_d_members_drawn`] calls that apply effects are running, one inside another.
    scopes: usize,
    /// How many objects the 3D art made since the outermost evaluation started has, the art of
    /// opacity masks counted; `u64::MAX` once a member had no room.
    nodes: u64,
    /// How many objects [`unprojected`] made since then.
    flat: u64,
    /// Do members keep their 3D effects after the effects around them?
    kept: bool,
    /// Is this an evaluation that is dropped when a limit leaves it incomplete?
    attempt: bool,
    /// Do effects around the members reshape paths and leave images unchanged? A rendered image would
    /// stay as it was, so the 3D art is then the shaded faces.
    paths_only: bool,
    /// Do members keep their 3D effects, with their 3D art beside them for the reference boxes of the
    /// effects around them ([`evaluate_container_unprojected`])?
    beside: bool,
    /// What the 3D art is built for.
    build: Build,
    /// What dropped evaluations made inside [`limiting_dropped_work`].
    dropped: Option<Dropped>,
}

/// What dropped evaluations made.
#[derive(Clone, Copy, Default)]
struct Dropped {
    /// How many objects they made under a limit on the work and in 3D art, and at least one for each.
    objects: u64,
    /// How many of these are objects in 3D art ([`State::nodes`]).
    solids: u64,
}

impl Dropped {
    /// Add an evaluation that did `work` under a limit on the work, started with `was` in the state and
    /// ended with `now`. The 3D art of the dropped evaluations in it is in both counts of the state, and
    /// counts once. Past the limit on 3D art, all the room that was left counts.
    fn add(&mut self, work: usize, was: State, now: State) {
        let made = match (was.nodes, now.nodes) {
            (u64::MAX, _) => 0,
            (from, u64::MAX) => crate::SYMBOL_ART_MAX_NODES.saturating_sub(from),
            (from, to) => to.saturating_sub(from),
        };
        let solids = made.saturating_sub(self.solids - was.dropped.unwrap_or_default().solids);
        self.solids = self.solids.saturating_add(solids);
        self.objects = self.objects.saturating_add(solids.saturating_add(work as u64).max(1));
    }
}

thread_local! {
    static STATE: std::cell::Cell<State> = const {
        std::cell::Cell::new(State {
            scopes: 0,
            nodes: 0,
            flat: 0,
            kept: false,
            attempt: false,
            paths_only: false,
            beside: false,
            build: Build::Vector,
            dropped: None,
        })
    };

    /// How many members [`draw`] made 3D art for on this thread ([`counting_three_d_members`]).
    static MADE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };

    /// How many members the 3D art was built for.
    #[cfg(test)]
    pub(super) static BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How the 3D effects of members are drawn at one moment. Two evaluations of the same members give the
/// same shapes only when it is the same for both.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct MembersArt {
    paths_only: bool,
    /// `None` where members keep their 3D effects ([`State::kept`]).
    drawn: Option<DrawnArt>,
}

/// What the 3D art of members is made with, and how much of its limits is taken.
#[derive(Clone, Copy, PartialEq, Eq)]
struct DrawnArt {
    beside: bool,
    build: Build,
    nodes: u64,
    flat: u64,
    /// Have dropped evaluations made too much for another try ([`limiting_dropped_work`])?
    no_more_tries: bool,
}

impl MembersArt {
    pub(super) fn now() -> Self {
        let State { nodes, flat, kept, paths_only, beside, build, dropped, .. } = STATE.get();
        let no_more_tries = dropped.is_some_and(|dropped| dropped.objects >= crate::SYMBOL_ART_MAX_NODES);
        Self { paths_only, drawn: (!kept).then_some(DrawnArt { beside, build, nodes, flat, no_more_tries }) }
    }
}

/// Run `f` with the state that `change` makes of the current one, and then put the current one back,
/// with the objects counted in between.
fn with_state<T>(change: impl FnOnce(&mut State), f: impl FnOnce() -> T) -> T {
    struct Restore(State);
    impl Drop for Restore {
        fn drop(&mut self) {
            let State { nodes, flat, dropped, .. } = STATE.get();
            STATE.set(State { nodes, flat, dropped: self.0.dropped.and(dropped), ..self.0 });
        }
    }
    let _restore = Restore(STATE.get());
    let mut state = STATE.get();
    change(&mut state);
    STATE.set(state);
    f()
}

pub(super) fn undoing_failed_work<T, E>(attempt: impl FnOnce() -> Result<T, E>) -> Result<T, E> {
    let before = STATE.get();
    let out = attempt();
    if out.is_err() {
        STATE.set(before);
    }
    out
}

/// Run `f`, which evaluates groups or layers to draw or export them: the members' 3D effects in Render
/// Settings › Rendered give their image, at Low quality with `draft`, as those of an object outside a
/// group do ([`crate::solid_art_drawn_in`], [`crate::solid_art_draft_in`]). Outside such a call they give
/// the shaded faces.
pub fn drawing_three_d_members<T>(draft: bool, f: impl FnOnce() -> T) -> T {
    with_state(|s| s.build = if draft { Build::Draft } else { Build::Draw }, f)
}

/// Run `f`, which evaluates groups or layers to measure what they paint: the images of
/// [`drawing_three_d_members`] have their size and no pixels ([`crate::three_d_bounds_art_in`]).
pub fn measuring_three_d_members<T>(f: impl FnOnce() -> T) -> T {
    with_state(|s| s.build = Build::Bounds, f)
}

/// Run `f`, which can evaluate groups or layers, and count the members whose 3D art those evaluations made,
/// the art of dropped evaluations included.
pub fn counting_three_d_members<T>(f: impl FnOnce() -> T) -> (T, usize) {
    let before = MADE.get();
    let out = f();
    (out, MADE.get().wrapping_sub(before))
}

/// Run `f`, whose limits count the work ([`vectorcraft_doc::live::counts_work`]). A dropped evaluation
/// gives its work back to them, and each outermost evaluation in `f` counts its own 3D art, so `f` tries
/// no more 3D art of members once the dropped evaluations in it have made
/// [`crate::SYMBOL_ART_MAX_NODES`] objects, those in their 3D art included.
pub(crate) fn limiting_dropped_work<T>(f: impl FnOnce() -> T) -> T {
    with_state(|s| s.dropped = Some(s.dropped.unwrap_or_default()), f)
}

/// Run `f` with the 3D effects of members running after the effects of the groups and layers around them.
pub(crate) fn keeping_three_d_members<T>(f: impl FnOnce() -> T) -> T {
    with_state(|s| s.kept = true, f)
}

/// Run `f`, which evaluates groups or layers for clicks: members keep their 3D effects and their ids, and
/// the effects around them reshape them in the reference boxes that the canvas uses, those of the 3D art.
/// [`take_measured_art`] takes that art, which only the boxes need, out of the result.
pub(crate) fn measuring_beside_members<T>(f: impl FnOnce() -> T) -> T {
    let beside = |s: &mut State| {
        s.beside = true;
        s.build = Build::Bounds;
    };
    with_state(beside, f)
}

/// Replace each group in `n` that its last member measures
/// ([`vectorcraft_doc::NodeExtras::measured_by_last`]) by the object it holds.
pub(crate) fn take_measured_art(n: &mut Node) {
    if n.extras().measured_by_last
        && let Some(object) = n.children().and_then(|ch| ch.first()).cloned()
    {
        *n = Arc::unwrap_or_clone(object);
    }
    for c in n.children_mut().into_iter().flatten().filter(|c| holds_measured_art(c)) {
        take_measured_art(Arc::make_mut(c));
    }
}

/// Is `n`, or an object in it, a group that its last member measures?
fn holds_measured_art(n: &Node) -> bool {
    n.extras().measured_by_last || n.children().into_iter().flatten().any(|c| holds_measured_art(c))
}

/// The geometric bounds of `n`, its symbol instances measured by their art in `doc`
/// ([`Node::geometric_bounds_in`]), with each group in it that its last member measures measured by that
/// member.
pub(crate) fn measured_bounds(doc: Option<&Document>, n: &Node) -> Option<craft_geom::Rect> {
    fn keep_last(n: &mut Node) {
        let marked = n.extras().measured_by_last;
        let Some(children) = n.children_mut() else { return };
        if marked {
            children.drain(..children.len().saturating_sub(1));
        }
        for c in children.iter_mut().filter(|c| holds_measured_art(c)) {
            keep_last(Arc::make_mut(c));
        }
    }
    if !holds_measured_art(n) {
        return n.geometric_bounds_in(doc);
    }
    let mut art = n.clone();
    keep_last(&mut art);
    art.geometric_bounds_in(doc)
}

/// [`super::evaluate_container`] of `n` with the 3D effects of its members left on them, unprojected: each
/// member keeps its id and lies where the canvas places the art of its 3D effect.
pub fn evaluate_container_unprojected(doc: Option<&Document>, n: &Node) -> Option<Node> {
    let mut art = measuring_beside_members(|| super::evaluate_container(doc, n))?;
    take_measured_art(&mut art);
    Some(art)
}

/// Run `f`, which draws members that visible `effects` then reshape.
pub(super) fn under_effects<T>(effects: &[vectorcraft_doc::Effect], f: impl FnOnce() -> T) -> T {
    with_state(|s| s.paths_only |= crate::rendered::reshapes_paths_only(effects), f)
}

/// Run `f`, which draws objects taken out of the groups and layers around them. `faces` is whether the
/// effects of those reshape paths and leave images unchanged ([`crate::rendered::reshapes_paths_only`]).
pub(crate) fn taken_from_around<T>(faces: bool, f: impl FnOnce() -> T) -> T {
    with_state(|s| s.paths_only = faces, f)
}

/// Is `n` drawn under effects that reshape paths and leave images unchanged, and do the objects in it
/// keep their 3D effects past those ([`keeps_members_three_d`])?
pub(crate) fn ends_paths_only(n: &Node) -> bool {
    STATE.get().paths_only && keeps_members_three_d(n)
}

/// Do the objects in `n` keep their 3D effects past the geometry effects of the groups and layers around
/// `n`? They do in a group or layer whose members' 3D art does not follow ([`reshapes_three_d_members`])
/// and in a symbol instance without geometry effects of its own ([`crate::reshape::has_own_effects_art`]),
/// which those effects leave live unless they reshape its art ([`super::reaches_instances`]).
pub fn keeps_members_three_d(n: &Node) -> bool {
    let live = matches!(n.kind, NodeKind::SymbolInstance { .. }) && !crate::reshape::has_own_effects_art(n);
    live || is_container(n) && !reshapes_three_d_members(n)
}

/// Start the count of the objects in 3D art again, unless a group or layer around is being evaluated.
pub(super) fn start_count() {
    let state = STATE.get();
    if state.scopes == 0 {
        STATE.set(State { nodes: 0, flat: 0, ..state });
    }
}

/// Members keep their own effects past those around them: the evaluation of the group or layer around
/// them whose members' 3D art was drawn ([`with_three_d_members_drawn`]), if there is one, is incomplete.
pub(super) fn note_members_left() {
    if STATE.get().attempt {
        crate::note_incomplete_effect();
    }
}

/// Do the geometry effects of `n`, or of a group or layer around it, reshape the 3D art of the members of
/// `n`? Not for an object other than a group or layer, a compound shape, a group or layer with a
/// Pathfinder effect or a fill or stroke of its own that paints (they take the geometry of the
/// members, not their faces), and one with crop marks around its whole art, a Vector Halftone or a 3D
/// effect of its own.
pub fn reshapes_three_d_members(n: &Node) -> bool {
    is_container(n) && !n.is_compound_shape() && !has_pathfinder(n) && !has_own_paint(n) && !is_marked(n) && !has_three_d(n)
}

fn has_three_d(n: &Node) -> bool {
    crate::has_solid(n) || crate::has_revolve(n)
}

/// Is `n` a group or layer that only holds its members: [`holds_or_clips_members`], and no clip group or
/// clipping layer?
pub fn only_holds_members(n: &Node) -> bool {
    !n.clips() && holds_or_clips_members(n)
}

/// Is `n` a group or layer that draws its members as they are, whole or inside its clipping path: no compound
/// shape or Shaper group, and one without a Pathfinder effect, a fill or stroke of its own that paints, crop
/// marks around its whole art or a Vector Halftone?
pub fn holds_or_clips_members(n: &Node) -> bool {
    is_container(n) && !n.is_compound_shape() && n.extras().shaper.is_none() && !has_pathfinder(n) && !has_own_paint(n) && !is_marked(n)
}

/// Does `n`, a group or layer that only holds its members ([`only_holds_members`]), draw as the solids that a
/// 3D effect of its own builds from them? The solids of type with a fill or stroke of its own that paints
/// have the paint of those alone, without that of its characters ([`crate::solids::solid_paints`]). An effect
/// that builds nothing leaves the members as they are, and a Vector Bevel draws in place of the solids.
pub fn draws_member_solids(doc: &Document, n: &Node) -> bool {
    has_three_d(n) && only_holds_members(n) && !crate::has_vector_bevel(n) && crate::bake::builds_three_d_art(Some(doc), n)
}

/// Does `n` have crop marks around its whole art ([`crate::has_outer_crop_marks`]) or a Vector Halftone,
/// which take its 3D art as their object? Marks that its copies carry are made with the copies.
fn is_marked(n: &Node) -> bool {
    crate::has_outer_crop_marks(n) || crate::addons::halftone::has_halftone(n)
}

/// The index of the member of `n` that its effects do not reshape as art: its clipping path, or the source
/// art of a Shaper group.
pub(crate) fn source_member(n: &Node) -> Option<usize> {
    n.clipping_path_index().or_else(|| n.extras().shaper.is_some().then_some(0))
}

/// The members of `n` that its effects reshape: without its [`source_member`].
pub(crate) fn art_members(n: &Node) -> impl Iterator<Item = &Arc<Node>> {
    let source = source_member(n);
    n.children().into_iter().flatten().enumerate().filter(move |(i, _)| Some(*i) != source).map(|(_, c)| c)
}

/// Does the linked opacity mask of `n` take the effects around `n` as its paths do?
fn mask_follows(n: &Node) -> bool {
    !matches!(n.kind, NodeKind::Image(_) | NodeKind::SymbolInstance { .. }) && n.extras().mask.as_ref().is_some_and(|m| m.linked)
}

/// [`mask_follows`] for `n` once [`draw`] has drawn it: the art of a 3D effect of its own, a group that
/// carries its mask, takes the place of a symbol instance too.
pub(crate) fn drawn_mask_follows(n: &Node) -> bool {
    let art = matches!(n.kind, NodeKind::SymbolInstance { .. }) && has_three_d(n);
    mask_follows(n) || art && n.extras().mask.as_ref().is_some_and(|m| m.linked)
}

/// Does [`draw`] leave `n` as it is, a hidden object, a guide or one with crop marks or a Vector Halftone?
pub(crate) fn stays(n: &Node) -> bool {
    !n.visible || stays_shown(n)
}

/// [`stays`] for `n` as if it were visible.
fn stays_shown(n: &Node) -> bool {
    n.is_ruler_guide() || matches!(n.kind, NodeKind::Path { guide: true, .. }) || is_marked(n) || n.extras().measured_by_last
}

/// Does `n`, a visible member, have a 3D effect whose art [`draw`] makes, or hold a member that does?
fn holds_three_d(n: &Node) -> bool {
    n.visible && holds_three_d_shown(n)
}

/// [`holds_three_d`] for `n` as if it were visible.
fn holds_three_d_shown(n: &Node) -> bool {
    !stays_shown(n)
        && (has_three_d(n)
            || drawn_mask_follows(n) && n.extras().mask.as_deref().is_some_and(mask_holds_three_d)
            || reshapes_three_d_members(n) && art_members(n).any(|c| holds_three_d(c)))
}

/// [`holds_three_d`] for the art of `mask`. An enabled mask draws the root of its art whether that is shown
/// or hidden ([`vectorcraft_doc::OpacityMask::drawn_art`]); a disabled one keeps a hidden root as it is.
fn mask_holds_three_d(mask: &vectorcraft_doc::OpacityMask) -> bool {
    (mask.art.visible || !mask.disabled) && holds_three_d_shown(&mask.art)
}

/// The 3D art of members is not used: it had no room ([`State::nodes`]), or an effect or the evaluation it
/// is for is incomplete.
struct NoRoom;

/// Replace each member of `n` with a 3D effect, at any depth of the groups and layers whose members'
/// 3D art follows ([`reshapes_three_d_members`]), and each one in their linked opacity masks, by the art
/// that effect draws, with the effects listed after it still on that art. `faces` asks for the shaded
/// faces in place of a rendered image. A member whose art cannot be built stays as it is. With
/// [`State::beside`] each member stays, in a group with its art ([`vectorcraft_doc::NodeExtras::measured_by_last`]).
fn draw_members(doc: &Document, n: &mut Node, faces: bool) -> Result<(), NoRoom> {
    let faces = faces || crate::rendered::reshapes_paths_only(&n.appearance.effects);
    let source = source_member(n);
    // The members' raster effects then follow the Transform effects of `n` as well.
    let _later = crate::raster::LaterGroups::enter(n);
    for (_, c) in n.children_mut().into_iter().flatten().enumerate().filter(|(i, c)| Some(*i) != source && holds_three_d(c)) {
        draw(doc, Arc::make_mut(c), faces)?;
    }
    Ok(())
}

/// Replace the 3D effects of the members of `art`, the group of art that a symbol instance without geometry
/// effects of its own places, by the art they draw, as [`draw_members`] does for those of a group, so that
/// the effects around the instance reshape that art. They stay where members keep theirs ([`State::kept`]).
/// `false`, with `art` drawn in part, when what they draw has no room.
#[must_use]
pub(crate) fn draw_placed_three_d(doc: &Document, art: &mut Node) -> bool {
    let state = STATE.get();
    if state.kept || !art_members(art).any(|c| holds_three_d(c)) || draw_members(doc, art, state.paths_only).is_ok() {
        return true;
    }
    note_members_left();
    false
}

/// Replace the 3D effects left in `art`, what [`crate::reshape`] made of a symbol instance in perspective, by
/// the art they draw on the page. The projection leaves them, as they build from what the plane draws. A
/// member whose art has no room keeps its effect.
pub fn draw_three_d_on_page(doc: &Document, art: &mut Node) {
    start_count();
    let _fits = draw_placed_three_d(doc, art);
}

/// [`draw_members`] for `n` itself, a member that [`holds_three_d`].
fn draw(doc: &Document, n: &mut Node, faces: bool) -> Result<(), NoRoom> {
    if has_three_d(n) {
        let state = STATE.get();
        if state.nodes == u64::MAX {
            return Err(NoRoom);
        }
        #[cfg(test)]
        BUILT.set(BUILT.get() + 1);
        let build = if faces { Build::Vector } else { state.build };
        if let Some(mut art) = with_state(|s| s.beside = false, || crate::rendered::three_d_art(Some(doc), n, build)) {
            MADE.set(MADE.get().wrapping_add(1));
            let nodes = STATE.get().nodes.saturating_add(art.count_with_masks() as u64);
            let fits = nodes <= crate::SYMBOL_ART_MAX_NODES;
            STATE.set(State { nodes: if fits { nodes } else { u64::MAX }, ..STATE.get() });
            if !fits {
                return Err(NoRoom);
            }
            without_three_d(&mut art);
            // The raster effects of an object take the effects around it as those of its paths do.
            if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::SymbolInstance { .. }) {
                art.extras_mut().drawn_object = true;
            }
            // One element: its pieces never knock each other out. The members of a group still do.
            if !is_container(n) {
                art.knockout = vectorcraft_doc::Knockout::Off;
            }
            if state.beside {
                // Its mask bounds nothing, so it is left as it is.
                // Such art keeps to a limit on its objects: once a member's does not fit, that member and
                // those after it keep their own effects.
                let room = crate::SYMBOL_ART_MAX_NODES.saturating_sub(STATE.get().flat);
                let made = (room > 0).then(|| unprojected(doc, n)).map(|object| (object.count_with_masks() as u64, object));
                let (used, object) = made.filter(|(nodes, _)| *nodes <= room).unwrap_or_else(|| (u64::MAX, n.clone()));
                STATE.set(State { flat: STATE.get().flat.saturating_add(used), ..STATE.get() });
                let mut both = Node::group(n.id, vec![Arc::new(object), Arc::new(art)]);
                both.extras_mut().measured_by_last = true;
                *n = both;
                return Ok(());
            }
            *n = art;
        } else {
            // Its mask keeps its 3D effects as well.
            return Ok(());
        }
    } else if reshapes_three_d_members(n) {
        draw_members(doc, n, faces)?;
    }
    // An image in an opacity mask takes only Transform effects, so the mask has the shaded faces.
    if mask_follows(n)
        && let Some(mask) = n.extras_if_any().and_then(|x| x.mask.as_mut())
        && mask_holds_three_d(mask)
    {
        // The root of the art keeps its visibility.
        let root = Arc::make_mut(&mut mask.art);
        let shown = std::mem::replace(&mut root.visible, true);
        draw(doc, root, true)?;
        root.visible = shown;
    }
    Ok(())
}

/// `n`, a member with a 3D effect, with its own geometry effects and those of the objects in it applied and
/// the 3D effect left out of what it draws, for clicks. A group or layer still holds its members.
fn unprojected(doc: &Document, n: &Node) -> Node {
    if is_container(n) {
        if has_pathfinder(n) || !crate::reshape::geometry_effects(n).is_empty() {
            return super::evaluate_container(Some(doc), n).unwrap_or_else(|| n.clone());
        }
        let mut group = n.clone();
        keeping_three_d_members(|| super::members_as_drawn(Some(doc), &mut group));
        return group;
    }
    let mut flat = n.clone();
    without_three_d(&mut flat);
    if !crate::reshape::has_own_effects_art(&flat) {
        // Type and live objects, and any other object without geometry effects.
        return crate::reshape::reshape(Some(doc), &flat, None).unwrap_or_else(|| n.clone());
    }
    let mut group = Node::group(n.id, vec![Arc::new(flat)]);
    super::members_as_drawn(Some(doc), &mut group);
    group.children().and_then(|ch| ch.first()).map_or_else(|| n.clone(), |c| (**c).clone())
}

/// Take the 3D effects left on `n`, the art of a 3D effect, off it and the objects in it: an object draws
/// one of its 3D effects.
fn without_three_d(n: &mut Node) {
    let three_d = |fx: &[vectorcraft_doc::Effect]| fx.iter().any(|e| crate::is_three_d(&e.id));
    if three_d(&n.appearance.effects) {
        n.appearance.effects.retain(|e| !crate::is_three_d(&e.id));
    }
    if n.appearance.items.iter().any(|i| three_d(i.effects())) {
        for item in &mut n.appearance.items {
            item.effects_mut().retain(|e| !crate::is_three_d(&e.id));
        }
    }
    let holds = |c: &Node| {
        let mut any = false;
        c.walk(&mut |c| any |= three_d(&c.appearance.effects) || c.appearance.items.iter().any(|i| three_d(i.effects())));
        any
    };
    for c in n.children_mut().into_iter().flatten().filter(|c| holds(c)) {
        without_three_d(Arc::make_mut(c));
    }
}

/// `evaluate` of group or layer `n`, which applies its geometry effects to its members, given `n` with the
/// 3D effects of its members drawn ([`draw_members`]), so that its effects reshape their 3D art, with the
/// effects each member lists after its 3D effect applied to that art first.
///
/// The members' 3D effects run after the effects of `n` instead, as those of all the members around them
/// do, without `doc`, which evaluates only the region that clipping art covers; when `n` is not one whose
/// members' 3D art follows ([`reshapes_three_d_members`]); when the 3D art made since the outermost
/// evaluation started has no room for a member, past [`crate::SYMBOL_ART_MAX_NODES`] objects, after which
/// no more is built; once dropped evaluations have made too much ([`limiting_dropped_work`]); and when an
/// effect of `n` or of an object in it cannot be applied in full ([`crate::try_whole_effects`]) or a
/// limit of [`super::members_as_drawn`] leaves a member as it is.
/// `evaluate` then runs on `n` itself, without another try inside it, so nested groups and symbols do
/// not multiply the work.
pub(crate) fn with_three_d_members_drawn<T>(doc: Option<&Document>, n: &Node, evaluate: impl Fn(&Node) -> T) -> T {
    if STATE.get().kept {
        return evaluate(n);
    }
    let Some(doc) = doc.filter(|_| reshapes_three_d_members(n)) else { return keeping_three_d_members(|| evaluate(n)) };
    if crate::reshape::geometry_effects(n).is_empty() {
        return evaluate(n);
    }
    if DRAWN.get().0 == 0 {
        start_count();
    }
    let scope = |s: &mut State| {
        s.scopes += 1;
        s.paths_only |= crate::rendered::reshapes_paths_only(&n.appearance.effects);
    };
    with_state(scope, || {
        if !art_members(n).any(|c| holds_three_d(c)) {
            return evaluate(n);
        }
        if STATE.get().dropped.is_some_and(|dropped| dropped.objects >= crate::SYMBOL_ART_MAX_NODES) {
            note_members_left();
            return keeping_three_d_members(|| evaluate(n));
        }
        let counts = (DRAWN.get(), DRAWN_PLACED.get(), DRAWN_IMAGES.get());
        let (nested, inlines) = (crate::bake::nested_counts(), crate::reshape::inline_counts());
        let whole = || {
            let mut drawn = n.clone();
            draw_members(doc, &mut drawn, STATE.get().paths_only)?;
            Ok(evaluate(&drawn))
        };
        let attempt = || {
            let left = || vectorcraft_doc::live::work_left().unwrap_or(0);
            let (before, was) = (left(), STATE.get());
            let art = with_state(|s| s.attempt = true, || crate::try_whole_effects(whole)).unwrap_or(Err(NoRoom));
            let mut now = STATE.get();
            if art.is_err()
                && let Some(mut dropped) = now.dropped
            {
                dropped.add(before.saturating_sub(left()), was, now);
                now.dropped = Some(dropped);
                STATE.set(now);
            }
            art
        };
        if let Ok(art) = crate::geometry::dropping_failed_outlines(|| vectorcraft_doc::live::undoing_failed_work(attempt)) {
            return art;
        }
        DRAWN.set(counts.0);
        DRAWN_PLACED.set(counts.1);
        DRAWN_IMAGES.set(counts.2);
        crate::bake::restore_nested(nested);
        crate::reshape::set_inline_counts(inlines);
        note_members_left();
        keeping_three_d_members(|| evaluate(n))
    })
}

/// Does `n`, a member with a 3D effect, draw its shaded faces for the effects of a group or layer around it
/// in `doc`, which reshape paths and leave images unchanged?
pub fn has_paths_only_effects_around(doc: &Document, n: &Node) -> bool {
    reshaped_around(doc, n, |p| crate::rendered::reshapes_paths_only(&p.appearance.effects))
}

/// Does an effect of a group or layer around the symbol instance `n` in `doc`, one that reshapes paths and leaves
/// images unchanged, have the art that `n` places show the shaded faces of an object that `renders`
/// ([`places_faces`])?
pub(crate) fn instance_shows_faces(doc: &Document, n: &Node, renders: fn(&Node) -> bool, masks: bool) -> bool {
    let reshapes = |effects: &[Effect]| crate::rendered::reshapes_paths_only(effects) && super::reaches_instances(effects);
    matches!(n.kind, NodeKind::SymbolInstance { .. })
        && reshaped_around(doc, n, |p| reshapes(&p.appearance.effects))
        && places_faces(doc, n, renders, masks)
}

/// Do the geometry effects around `n`, as if it were visible, have it drawn with the shaded faces of an object
/// that `renders`: `n` itself, a member, one in the art that a symbol instance without geometry effects of its
/// own places ([`draw_placed_three_d`]), or with `masks` one in a linked opacity mask of these? Members, symbol
/// art and mask art at 0% opacity draw nothing and do not count, and neither does an object whose paints draw nothing,
/// each with the opacity and the paints that the instance around it gives it. Each symbol is looked through once for
/// all the instances that hide and show the same objects in it and give them the same paints. Their other overrides do
/// not change effects.
pub(crate) fn places_faces(doc: &Document, n: &Node, renders: fn(&Node) -> bool, masks: bool) -> bool {
    use vectorcraft_doc::symbol_overrides::{apply, opacity_switches, root_opacity};

    // The objects that `overrides` paint, by path, with the whole paints and tints, as text. The size of a paint
    // decides whether faces with a copy of it each can be drawn.
    let paints = |overrides: &[SymbolOverride]| {
        let painted = overrides.iter().filter(|o| o.fill.is_some() || o.stroke.is_some());
        format!("{:?}", painted.map(|o| (&o.path, &o.fill, &o.stroke, &o.tint)).collect::<Vec<_>>())
    };
    let mut symbols = HashSet::new();
    // Does an effect around an instance of the symbol with this name take its art?
    let mut takes_effects: HashMap<&str, bool> = HashMap::new();
    let mut looked_at = MasksLookedAt::new();
    // Does `n` itself draw such faces? If not, what it holds goes into `left`.
    let mut draws = |n: &Node, left: &mut Vec<Arc<Node>>| {
        if stays_shown(n) {
            return false;
        }
        let mut masked = || masks && mask_draws_faces(doc, n, renders, &mut looked_at);
        if has_three_d(n) {
            return (renders(n) || masked()) && draws_as_member(doc, n);
        }
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
            let overrides = &n.extras().symbol_overrides;
            if !crate::reshape::has_own_effects_art(n)
                && !super::has_placed_mask(n)
                && let Some(symbol) = doc.symbols.iter().find(|s| s.name == *symbol)
                && symbols.insert((symbol.name.as_str(), opacity_switches(&symbol.art, overrides), paints(overrides)))
                && root_opacity(&symbol.art, overrides) > 0.0
                && *takes_effects
                    .entry(symbol.name.as_str())
                    .or_insert_with(|| !super::keeps_plain_instances(doc, symbol) && !crate::reshape::holds_placed_mask(&symbol.art))
            {
                let mut art = symbol.art.clone();
                if !overrides.is_empty() {
                    apply(Arc::make_mut(&mut art), overrides);
                }
                left.push(art);
            }
            return false;
        }
        if masked() {
            return true;
        }
        if reshapes_three_d_members(n) {
            left.extend(art_members(n).filter(|c| c.visible && c.opacity > 0.0).cloned());
        }
        false
    };
    let mut left = vec![];
    if draws(n, &mut left) {
        return true;
    }
    while let Some(n) = left.pop() {
        if draws(&n, &mut left) {
            return true;
        }
    }
    false
}

/// Does the linked opacity mask of `n`, a visible member in `doc`, hold an object that `renders`, with a 3D
/// effect whose shaded faces the mask shows for the geometry effects of a group or layer around `n`? Every
/// such effect takes the faces in a mask ([`draw`]). A disabled mask shows nothing, and neither does a 3D
/// effect that makes no art.
pub(crate) fn mask_shows_faces(doc: &Document, n: &Node, renders: fn(&Node) -> bool) -> bool {
    mask_draws_faces(doc, n, renders, &mut MasksLookedAt::new()) && reshaped_around(doc, n, |p| !crate::reshape::geometry_effects(p).is_empty())
}

/// What [`draws_faces`] gives for the art of each opacity mask looked at, by its address. The art of a mask
/// that objects share is looked at once. The stored art keeps its address reserved for its entry.
type MasksLookedAt = HashMap<*const Node, (Arc<Node>, bool)>;

/// Does [`draw`] make the faces of an object that `renders` in the enabled, linked opacity mask of `n`? Not when
/// the art of the mask is at 0% opacity, which draws nothing.
fn mask_draws_faces(doc: &Document, n: &Node, renders: fn(&Node) -> bool, looked_at: &mut MasksLookedAt) -> bool {
    let Some(mask) = n.extras().mask.as_deref().filter(|m| !m.disabled && m.art.opacity > 0.0 && drawn_mask_follows(n)) else {
        return false;
    };
    let key = Arc::as_ptr(&mask.art);
    if let Some((_, faces)) = looked_at.get(&key) {
        return *faces;
    }
    let faces = draws_faces(doc, &mask.art, renders, looked_at);
    looked_at.insert(key, (mask.art.clone(), faces));
    faces
}

/// [`mask_draws_faces`] for `n` as if it were visible, an object in that mask. Members at 0% opacity do not count.
/// An object whose 3D effect makes no art keeps its own mask as it is too.
fn draws_faces(doc: &Document, n: &Node, renders: fn(&Node) -> bool, looked_at: &mut MasksLookedAt) -> bool {
    if stays_shown(n) {
        return false;
    }
    if has_three_d(n) {
        return (renders(n) || mask_draws_faces(doc, n, renders, looked_at)) && draws_as_member(doc, n);
    }
    let mut members = art_members(n).filter(|c| c.visible && c.opacity > 0.0);
    mask_draws_faces(doc, n, renders, looked_at) || reshapes_three_d_members(n) && members.any(|c| draws_faces(doc, c, renders, looked_at))
}

/// Does `reshapes` hold for a group or layer around `n` in `doc` whose effects reshape the 3D art of the
/// members in it? Not for a clipping path or the source art of a Shaper group, nor an object in one, nor for
/// an object whose own 3D effect makes no art, such as one on a group that holds an image. The
/// effects are taken as listed: one that cannot be applied in full, which leaves the 3D effects after those
/// around them ([`with_three_d_members_drawn`]), counts too.
fn reshaped_around(doc: &Document, n: &Node, reshapes: impl Fn(&Node) -> bool) -> bool {
    if stays(n) {
        return false;
    }
    let up = doc.ancestry(n.id).unwrap_or_default();
    let (mut around, mut kept, mut inside) = (false, false, n.id);
    for p in up.iter().rev().skip(1).filter_map(|id| doc.node(*id)) {
        let source = source_member(p).and_then(|i| p.children()?.get(i)).is_some_and(|c| c.id == inside);
        inside = p.id;
        kept |= source || !reshapes_three_d_members(p);
        // The effects of a group or layer whose members keep their 3D effects run before those.
        if kept && (has_pathfinder(p) || !crate::reshape::geometry_effects(p).is_empty()) {
            return false;
        }
        around |= !kept && reshapes(p);
    }
    around && draws_as_member(doc, n)
}

/// Does [`draw`] go on to the opacity mask of `n`, an object without a 3D effect or one whose 3D effect makes
/// art?
pub(crate) fn draws_as_member(doc: &Document, n: &Node) -> bool {
    !has_three_d(n) || crate::rendered::three_d_art(Some(doc), n, Build::Vector).is_some()
}

/// Run `f` as if the evaluation running had room for `left` more objects in the 3D art of members.
#[cfg(test)]
pub(super) fn with_three_d_room<T>(left: u64, f: impl FnOnce() -> T) -> T {
    let before = STATE.get();
    STATE.set(State { scopes: 1, nodes: crate::SYMBOL_ART_MAX_NODES - left, ..before });
    let out = f();
    STATE.set(State { dropped: STATE.get().dropped, ..before });
    out
}

/// Run `f` in [`limiting_dropped_work`] as if dropped evaluations could make `left` more objects.
#[cfg(test)]
pub(super) fn with_dropped_room<T>(left: u64, f: impl FnOnce() -> T) -> T {
    let dropped = Dropped { objects: crate::SYMBOL_ART_MAX_NODES - left, solids: 0 };
    with_state(|s| s.dropped = Some(dropped), f)
}

/// Run `f` as if the evaluation running had room for `left` more objects in the flat outlines for clicks.
#[cfg(test)]
pub(super) fn with_flat_room<T>(left: u64, f: impl FnOnce() -> T) -> T {
    let before = STATE.get();
    STATE.set(State { scopes: 1, flat: crate::SYMBOL_ART_MAX_NODES - left, ..before });
    let out = f();
    STATE.set(before);
    out
}
