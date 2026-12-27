//! Document Setup › Don't Fill Open Paths ([`crate::DocSetup::dont_fill_open_paths`]): a path that
//! is not closed draws no fill. The objects keep their fills: whatever draws, prints, exports or
//! hit-tests a document asks [`Document::with_open_fills_hidden`] for the document as it is drawn.
//!
//! The rule, by object:
//!
//! - A path is open when none of its subpaths is closed. Ends that meet without being joined are
//!   open. All its fills go; its strokes, opacity and effects stay.
//! - A compound path, or a path of several subpaths, fills only its closed subpaths, so holes keep
//!   working ([`CLOSED_PARTS`]). A clipping path of that kind keeps its fill whole: its fill also
//!   decides what it clips to.
//! - The fills of a group or layer paint only the closed subpaths of its members.
//! - A blend's keys follow the rule, and so does each step ([`settle_step`]). An open key blends as a
//!   key without a fill, so a closed step beside it has the other key's fill.
//! - The members of a compound shape, and of a group or layer with a Pathfinder effect, keep their
//!   fills: what draws is the closed area the operation makes of them. A symbol instance among them
//!   shows its symbol's art, which follows the rule. On a blend, an envelope, a repeat, an
//!   Intertwine group or a clip group, a Pathfinder effect joins nothing and the members follow the
//!   rule, but on a blend, an envelope, a repeat or a clip group with a visible 3D effect it joins
//!   the faces.
//! - Type keeps its fills, its type path's included. A placed document follows its own setting.
//!
//! An open path left with no stroke to draw is marked [`OpenFill::Outline`], so that a vector file
//! still holds the path, unpainted.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError, Weak};

use craft_geom::PathData;
use vectorcraft_color::Paint;

use crate::coverage::draws_color;
use crate::{Appearance, AppearanceItem, Document, Effect, FillLayer, Node, NodeKind};

/// The geometry effect that keeps the closed subpaths of the art a fill paints. It exists only in
/// the document [`Document::with_open_fills_hidden`] gives and is in no menu.
pub const CLOSED_PARTS: &str = "openFills.closedParts";
/// The geometry effect that keeps the open subpaths ([`CLOSED_PARTS`]).
pub const OPEN_PARTS: &str = "openFills.openParts";

/// What Don't Fill Open Paths did with a fill, in the document as it is drawn. Never saved.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OpenFill {
    /// The fill paints as the object has it.
    #[default]
    Kept,
    /// The fill of a blend's key: the blend's open steps draw without it.
    Key,
    /// [`Self::Key`], where no file holds an open step that nothing else paints
    /// ([`Self::Withheld`]).
    PieceKey,
    /// The fill of an open path that no file holds when nothing else paints it: a clipping path, or
    /// art of a brush or pattern.
    Withheld,
    /// The row for a fill that an open path does not have, in a symbol's art or a blend.
    Unfilled,
    /// A fill that painted an open path with a stroke. The path is [`Self::Outline`] once a symbol
    /// instance or a blend takes that stroke away. `colored`: whether the fill showed a color
    /// ([`draws_color`]), which a gradient with every stop at 0% opacity does not.
    Stroked { colored: bool },
    /// A fill that painted an open path with no stroke: a vector file still holds the path.
    /// `colored`: as for [`Self::Stroked`].
    Outline { colored: bool },
    /// The top fill, in a symbol's art, of a group that holds open paths or of a path with open and
    /// closed subpaths: a fill an instance gives it paints the closed subpaths.
    Members,
}

impl OpenFill {
    /// Does the path draw without this fill?
    fn is_withheld(self) -> bool {
        matches!(self, OpenFill::Withheld | OpenFill::Unfilled) || self.taken().is_some()
    }

    /// The mark on the row of an open path's fill that a file can hold unpainted. `taken`: whether
    /// the fill showed a color, `None` when it did not paint; `stroked`: whether a stroke paints the
    /// path.
    fn held(taken: Option<bool>, stroked: bool) -> OpenFill {
        match (taken, stroked) {
            (None, _) => OpenFill::Unfilled,
            (Some(colored), true) => OpenFill::Stroked { colored },
            (Some(colored), false) => OpenFill::Outline { colored },
        }
    }

    /// For the mark of a fill that painted an open path, whether the fill showed a color.
    fn taken(self) -> Option<bool> {
        match self {
            OpenFill::Stroked { colored } | OpenFill::Outline { colored } => Some(colored),
            _ => None,
        }
    }
}

impl Appearance {
    /// Does an unpainted path with this appearance still go in a vector file: does it only paint
    /// nothing because Don't Fill Open Paths took its fill ([`OpenFill::Outline`])?
    pub fn keeps_outline(&self) -> bool {
        self.items.iter().any(|i| matches!(i, AppearanceItem::Fill(f) if matches!(f.open, OpenFill::Outline { .. })))
    }

    /// Did Don't Fill Open Paths take a fill that showed a color from the open path with this
    /// appearance, whether or not a stroke still paints it?
    pub fn lost_colored_fill(&self) -> bool {
        self.items.iter().any(|i| matches!(i, AppearanceItem::Fill(f) if f.open.taken() == Some(true)))
    }

    /// Mark an open path that lost its fill as one that no stroke paints ([`Self::keeps_outline`]),
    /// for a format that does not draw the strokes the path has.
    pub fn hold_outline(&mut self) {
        settle_marks(self, false);
    }

    /// [`Self::lost_colored_fill`] for the open subpaths of a path with closed ones too.
    pub fn lost_open_parts(&self) -> bool {
        let row = |f: &FillLayer| f.open.taken() == Some(true) && f.effects.iter().any(|e| e.id == OPEN_PARTS);
        self.items.iter().any(|i| matches!(i, AppearanceItem::Fill(f) if row(f)))
    }

    /// Give the row that stands for the open subpaths of a path with closed ones too `paint`, for
    /// measuring a file that draws them: the other fills can leave them out. The row keeps the paint
    /// when an instance gives the path another fill.
    pub fn paint_open_parts(&mut self, paint: Paint) {
        let row = self.items.iter_mut().find_map(|i| if let AppearanceItem::Fill(f) = i { f.open.is_withheld().then_some(f) } else { None });
        if let Some(f) = row {
            f.paint = paint;
        }
    }
}

/// Does `n` draw nothing, but hold an open path that a vector file holds unpainted
/// ([`Appearance::keeps_outline`])? Its transparency and masks then have nothing to act on.
pub fn holds_only_outlines(n: &Node) -> bool {
    /// Can `n` draw something? `outlines`: whether an unpainted open path was found.
    fn draws(n: &Node, outlines: &mut bool) -> bool {
        match &n.kind {
            NodeKind::Path { .. } | NodeKind::Compound { .. } => {
                *outlines |= n.appearance.keeps_outline();
                n.appearance.items.iter().any(|i| i.visible() && !i.paint().is_none())
            }
            NodeKind::Group { children, clip: false } | NodeKind::Layer { children, clip: false, .. } => {
                n.appearance.items.iter().any(|i| i.visible() && !i.paint().is_none()) || children.iter().any(|c| draws(c, outlines))
            }
            _ => true,
        }
    }
    let mut outlines = false;
    !draws(n, &mut outlines) && outlines
}

/// `path` as the geometry effect `id` leaves it: [`CLOSED_PARTS`] or [`OPEN_PARTS`]. `None` for any
/// other id.
pub fn parts(id: &str, path: &PathData) -> Option<PathData> {
    let closed = match id {
        CLOSED_PARTS => true,
        OPEN_PARTS => false,
        _ => return None,
    };
    Some(PathData { subpaths: path.subpaths.iter().filter(|sp| sp.closed == closed).cloned().collect() })
}

/// `n`, a path or compound path, with only its closed subpaths, which are all that a fill with
/// [`CLOSED_PARTS`] on the group or layer around it paints of it. `None` when it has no open subpath
/// and for other objects. The members of a compound path stay in their places, without subpaths
/// when they have only open ones.
pub fn with_closed_parts(n: &Node) -> Option<Node> {
    if count_parts(n).0 == 0 {
        return None;
    }
    let mut out = n.clone();
    match &mut out.kind {
        NodeKind::Path { path, live, .. } => {
            path.subpaths.retain(|sp| sp.closed);
            *live = None;
        }
        NodeKind::Compound { children, .. } => {
            for c in children {
                if let Some(closed) = with_closed_parts(c) {
                    *c = Arc::new(closed);
                }
            }
        }
        _ => {}
    }
    Some(out)
}

/// Is `id` one of the effects of this module?
pub fn is_part_effect(id: &str) -> bool {
    matches!(id, CLOSED_PARTS | OPEN_PARTS)
}

/// A step of a blend as Don't Fill Open Paths draws it: `appearance`, interpolated between the keys'
/// fills and strokes, for the step's path or compound path `n`. An open step draws no fill, one of
/// open and closed subpaths fills the closed ones, and a closed one is no unpainted path, whichever
/// key its rows are from. Leaves the appearance alone when the keys carry no [`OpenFill`].
pub(crate) fn settle_step(appearance: &mut Appearance, n: &Node) {
    let ruled = appearance.items.iter().any(|i| matches!(i, AppearanceItem::Fill(f) if f.open != OpenFill::Kept));
    if !ruled {
        return;
    }
    let (open, closed) = count_parts(n);
    if open > 0 && closed == 0 {
        withhold(appearance, true, true);
        return;
    }
    for i in &mut appearance.items {
        if let AppearanceItem::Fill(f) = i
            && f.open.is_withheld()
        {
            f.open = if f.open == OpenFill::Withheld { OpenFill::PieceKey } else { OpenFill::Key };
        }
    }
    if open > 0 {
        if let Some(b) = n.geometric_bounds() {
            appearance.pin_gradients(b);
        }
        for i in &mut appearance.items {
            if paints_fill(i) && !i.effects().iter().any(|e| e.id == CLOSED_PARTS) {
                i.effects_mut().insert(0, part_effect(CLOSED_PARTS));
            }
        }
    }
}

/// An instance gave an object of its symbol's art another stroke: an open path that a stroke paints
/// now is no unpainted path ([`OpenFill::Outline`]), and one that lost its stroke is.
pub(crate) fn settle_stroke(ap: &mut Appearance) {
    let stroked = ap.items.iter().any(paints_stroke);
    settle_marks(ap, stroked);
}

/// Mark the fills taken from an open path for whether a stroke paints it (`stroked`).
fn settle_marks(ap: &mut Appearance, stroked: bool) {
    for i in &mut ap.items {
        if let AppearanceItem::Fill(f) = i
            && let taken @ Some(_) = f.open.taken()
        {
            f.open = OpenFill::held(taken, stroked);
        }
    }
}

/// Give `n`, an object of a symbol's art, an instance's own fill `p`. An open path draws it no more
/// than its symbol's, and it paints the closed subpaths of a path with both and of a group's members
/// ([`OpenFill::Members`]). It decides whether the path is an unpainted one ([`OpenFill::Outline`]).
pub(crate) fn set_instance_fill(n: &mut Node, p: &Paint, source: &Paint) {
    let bounds = if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) { n.geometric_bounds() } else { None };
    let ap = &mut n.appearance;
    let stroked = ap.items.iter().any(paints_stroke);
    if let Some(f) = ap.fill_mut()
        && f.open.is_withheld()
    {
        if f.open != OpenFill::Withheld {
            f.open = OpenFill::held(shows_color(p), stroked);
        }
        return;
    }
    ap.set_fill(p.clone());
    if let Some(kept) = ap.fill_mut().and_then(|f| f.plate_source.as_deref_mut()) {
        kept.clone_from(source);
    }
    if !ap.fill().is_some_and(|f| f.open == OpenFill::Members) {
        return;
    }
    if !p.is_none() {
        // An unplaced gradient still runs across the whole path.
        if let Some(b) = bounds {
            ap.pin_gradients(b);
        }
        if let Some(f) = ap.fill_mut()
            && !f.effects.iter().any(|e| e.id == CLOSED_PARTS)
        {
            f.effects.insert(0, part_effect(CLOSED_PARTS));
        }
    }
    // The row for the open subpaths of the path, if it has one.
    let taken = painting_fill(ap);
    let row = ap.items.iter_mut().find_map(|i| if let AppearanceItem::Fill(f) = i { f.open.is_withheld().then_some(f) } else { None });
    if let Some(f) = row {
        f.open = OpenFill::held(taken, stroked);
        if taken.is_some() && !f.effects.iter().any(|e| e.id == OPEN_PARTS) {
            f.effects.insert(0, part_effect(OPEN_PARTS));
        }
    }
}

fn paints_fill(i: &AppearanceItem) -> bool {
    matches!(i, AppearanceItem::Fill(f) if f.visible && !f.paint.is_none() && f.opacity > 0.0)
}

fn paints_stroke(i: &AppearanceItem) -> bool {
    matches!(i, AppearanceItem::Stroke(s) if s.visible && !s.paint.is_none() && s.opacity > 0.0 && s.width > 0.0)
}

/// Whether a fill with paint `p` shows a color; `None` when `p` is no paint.
fn shows_color(p: &Paint) -> Option<bool> {
    (!p.is_none()).then(|| draws_color(p))
}

/// Whether a fill of `ap` that paints shows a color; `None` when none paints. The row of the open
/// subpaths, which has a paint while they are measured ([`Appearance::paint_open_parts`]), is none.
fn painting_fill(ap: &Appearance) -> Option<bool> {
    let own = |i: &&AppearanceItem| paints_fill(i) && !matches!(i, AppearanceItem::Fill(f) if f.open.is_withheld());
    ap.items.iter().filter(own).filter_map(|i| shows_color(i.paint())).max()
}

/// Take the fills of an open path's appearance: one row without paint stands for them, or with
/// `keep_rows` one for each, so that a blend still pairs them and an instance's own fill replaces
/// the top one alone. `held`: a file holds the path when nothing paints it, which a clipping path
/// and a piece of a brush or pattern are not for.
fn withhold(ap: &mut Appearance, keep_rows: bool, held: bool) {
    let stroked = ap.items.iter().any(paints_stroke);
    let mark = |i: &AppearanceItem| {
        let AppearanceItem::Fill(f) = i else { return OpenFill::Kept };
        // A fill that is hidden stays so with the paint an instance gives it.
        if !held || matches!(f.open, OpenFill::Withheld | OpenFill::PieceKey) || !f.visible || f.opacity <= 0.0 {
            return OpenFill::Withheld;
        }
        OpenFill::held(shows_color(&f.paint).max(f.open.taken()), stroked)
    };
    let mut marks: Vec<OpenFill> = ap.items.iter().map(mark).collect();
    if !keep_rows {
        let taken = marks.iter().filter_map(|m| m.taken()).max();
        let all = if held { OpenFill::held(taken, stroked) } else { OpenFill::Withheld };
        let first = ap.items.iter().position(AppearanceItem::is_fill);
        for i in (0..marks.len()).rev() {
            if Some(i) == first {
                marks[i] = all;
            } else if marks[i] != OpenFill::Kept {
                marks.remove(i);
                ap.remove_item(i);
            }
        }
    }
    for (i, open) in ap.items.iter_mut().zip(marks) {
        if let AppearanceItem::Fill(f) = i {
            *f = FillLayer { open, ..FillLayer::new(Paint::None) };
        }
    }
}

/// Where the pass is in the art, which the rule depends on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct Within {
    /// In a blend's keys.
    blend: bool,
    /// The clipping path of a clip group or layer, or part of one.
    clip: bool,
    /// In a symbol's art, whose objects an instance can give a fill of its own.
    symbol: bool,
    /// In the art of a brush or a pattern, which strokes and fills draw in copies: a file does not
    /// hold its unpainted paths.
    piece: bool,
    /// Among the members that [`joins_members`] is about, whose fills stay.
    joined: bool,
}

/// An object, the place it was asked for, and what it draws as: `None` when that is itself. While
/// the weak pointer is held, nothing else can be at the object's address, and an edit moves the
/// object, so an entry never answers for a changed one.
type Entry = (Weak<Node>, Option<Arc<Node>>);

/// The objects as they are drawn, kept from one call to the next so that an unchanged object stays
/// the same `Arc`, which is what the renderer's caches go by. Clones of a document share it.
#[derive(Clone, Default)]
pub(crate) struct OpenFillCache(Arc<Mutex<Kept>>);

#[derive(Default)]
struct Kept {
    made: HashMap<(usize, Within), Entry>,
    /// What the entries hold together ([`weight`]).
    held: usize,
    /// The weight at which entries of dropped objects are let go.
    prune_at: usize,
}

/// The least weight at which entries of dropped objects are let go.
const PRUNE_FROM: usize = 4096;

/// How much an entry holds: itself and the member list of the container it made, which is a copy.
fn weight((_, made): &Entry) -> usize {
    1 + made.as_ref().and_then(|n| n.children()).map_or(0, Vec::len)
}

impl PartialEq for OpenFillCache {
    /// A cache, not document content: two documents are equal whatever their caches hold.
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl std::fmt::Debug for OpenFillCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OpenFillCache")
    }
}

impl Kept {
    /// `n` as it draws; `None` when that is `n` itself.
    fn shared(&mut self, n: &Arc<Node>, at: Within) -> Option<Arc<Node>> {
        let key = (Arc::as_ptr(n) as usize, at);
        if let Some((_, made)) = self.made.get(&key) {
            return made.clone();
        }
        let made = self.node(n, at).map(Arc::new);
        // An unchanged object without members or a mask is as quick to look at as to look up.
        if made.is_some() || n.children().is_some() || n.extras().mask.is_some() {
            if self.held >= self.prune_at.max(PRUNE_FROM) {
                self.made.retain(|_, (w, _)| w.strong_count() > 0);
                self.held = self.made.values().map(weight).sum();
                self.prune_at = self.held * 2;
            }
            let entry = (Arc::downgrade(n), made.clone());
            self.held += weight(&entry);
            self.made.insert(key, entry);
        }
        made
    }

    /// [`Self::shared`] of an object that no document holds.
    fn node(&mut self, n: &Node, at: Within) -> Option<Node> {
        let mut out: Option<Node> = None;
        let own_mask = n.extras().mask.as_ref().filter(|_| !at.joined);
        let mask = own_mask.and_then(|m| self.shared(&m.art, Within { piece: at.piece, ..Within::default() }));
        if let Some(art) = mask
            && let Some(m) = out.get_or_insert_with(|| n.clone()).extras_if_any().and_then(|e| e.mask.as_mut())
        {
            m.art = art;
        }
        match &n.kind {
            NodeKind::Path { guide: true, .. } => {}
            NodeKind::Path { .. } | NodeKind::Compound { .. } => {
                if !at.joined
                    && let Some(ap) = leaf_appearance(n, at)
                {
                    out.get_or_insert_with(|| n.clone()).appearance = ap.into();
                }
            }
            _ => {
                // A group in a joined one whose Crop applies after the paint draws its own members.
                let joined = joins_members(n) || (at.joined && !first_operation(n).is_some_and(crops_paint));
                let inner = Within { blend: at.blend || matches!(n.kind, NodeKind::Blend { .. }), joined, ..at };
                let mask = n.clipping_path_index();
                let made: Vec<Option<Arc<Node>>> = n
                    .children()
                    .into_iter()
                    .flatten()
                    .enumerate()
                    .map(|(i, c)| self.shared(c, Within { clip: at.clip || mask == Some(i), ..inner }))
                    .collect();
                if made.iter().any(Option::is_some)
                    && let Some(children) = out.get_or_insert_with(|| n.clone()).children_mut()
                {
                    for (c, new) in children.iter_mut().zip(made) {
                        if let Some(new) = new {
                            *c = new;
                        }
                    }
                }
                let paints = n.appearance.items.iter().any(paints_fill);
                if !joined && (paints || at.symbol) && n.children().is_some() && !fills_closed_parts(&n.appearance) && holds_open(n) {
                    let ap = &mut out.get_or_insert_with(|| n.clone()).appearance;
                    close_parts(ap);
                    if at.symbol {
                        await_fill(ap);
                    }
                }
            }
        }
        out
    }
}

/// The ids of the Pathfinder effects that replace the members of a group or layer by the areas their
/// operation makes of them. Trap keeps the members.
pub const PATHFINDER_OPERATIONS: [&str; 12] = [
    "pathfinder.add",
    "pathfinder.intersect",
    "pathfinder.exclude",
    "pathfinder.subtract",
    "pathfinder.minusBack",
    "pathfinder.divide",
    "pathfinder.trim",
    "pathfinder.merge",
    "pathfinder.crop",
    "pathfinder.outline",
    "pathfinder.hardMix",
    "pathfinder.softMix",
];

/// Does what `n` draws replace its members by the closed areas a Pathfinder operation makes of them:
/// is it a compound shape, or an object that a Pathfinder effect acts on ([`Node::runs_pathfinder`])
/// whose first operation ([`first_operation`]) is no Crop of the painted members?
fn joins_members(n: &Node) -> bool {
    n.is_compound_shape() || first_operation(n).is_some_and(|e| !crops_paint(e))
}

/// Is `n` a compound shape, or an object whose members a Pathfinder operation replaces?
pub(crate) fn replaces_members(n: &Node) -> bool {
    n.is_compound_shape() || first_operation(n).is_some()
}

/// The first visible one of [`PATHFINDER_OPERATIONS`] that acts on `n` and gives its members other
/// shapes.
fn first_operation(n: &Node) -> Option<&Effect> {
    let operates = |e: &&Effect| e.visible && PATHFINDER_OPERATIONS.contains(&e.id.as_str()) && !e.leaves_members();
    n.appearance.effects.iter().find(operates).filter(|_| n.runs_pathfinder())
}

/// Is `e` a Crop that applies after the paint? It leaves the front object by the fill that it shows.
fn crops_paint(e: &Effect) -> bool {
    e.id == "pathfinder.crop" && e.is_after_paint()
}

/// How many open and closed subpaths the path or compound path `n` has.
fn count_parts(n: &Node) -> (usize, usize) {
    match &n.kind {
        NodeKind::Path { path, guide: false, .. } => {
            let closed = path.subpaths.iter().filter(|sp| sp.closed).count();
            (path.subpaths.len() - closed, closed)
        }
        NodeKind::Compound { children, .. } => children.iter().map(|c| count_parts(c)).fold((0, 0), |(open, closed), (o, c)| (open + o, closed + c)),
        _ => (0, 0),
    }
}

/// Can `n` hold an open path whose area its own fills would paint? A symbol instance can, whatever
/// its symbol's art is now.
fn holds_open(n: &Node) -> bool {
    match &n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => count_parts(n).0 > 0,
        NodeKind::SymbolInstance { .. } => true,
        _ => !joins_members(n) && n.children().is_some_and(|ch| ch.iter().any(|c| holds_open(c))),
    }
}

/// Is `item` a fill that paints only closed subpaths ([`CLOSED_PARTS`])?
pub fn fills_only_closed(item: &AppearanceItem) -> bool {
    matches!(item, AppearanceItem::Fill(f) if f.effects.iter().any(|e| e.id == CLOSED_PARTS))
}

fn fills_closed_parts(ap: &Appearance) -> bool {
    ap.items.iter().any(fills_only_closed)
}

fn part_effect(id: &str) -> Effect {
    Effect { id: id.into(), params: serde_json::Value::Null, visible: true }
}

/// Give each fill that paints [`CLOSED_PARTS`], before its other effects.
fn close_parts(ap: &mut Appearance) {
    for i in &mut ap.items {
        if paints_fill(i) {
            i.effects_mut().insert(0, part_effect(CLOSED_PARTS));
        }
    }
}

/// Does the geometry effect `id` leave open subpaths open and closed ones closed?
pub fn keeps_ends(id: &str) -> bool {
    id.starts_with("distort.") || id.starts_with("warp.") || matches!(id, "stylize.roundCorners" | "path.outlineObject")
}

/// Move the effects of the object itself that reshape it, from the first that can close an open
/// subpath or open a closed one (Offset Path, Outline Stroke), to the start of each fill's and
/// stroke's own: they draw the same there, and [`CLOSED_PARTS`] and [`OPEN_PARTS`] before them go by
/// the subpaths as the object has them. Returns the effects moved.
fn take_closing_effects(ap: &mut Appearance) -> Vec<Effect> {
    let reshapes = |e: &Effect| e.visible && crate::overprint::reshapes_only(&e.id);
    let Some(first) = ap.effects.iter().position(|e| reshapes(e) && !keeps_ends(&e.id)) else { return vec![] };
    let (own, rest): (Vec<Effect>, Vec<Effect>) = ap.effects.split_off(first).into_iter().partition(reshapes);
    ap.effects.extend(rest);
    for i in &mut ap.items {
        i.effects_mut().splice(0..0, own.iter().cloned());
    }
    own
}

/// Mark the top fill of an object in a symbol's art, or a new row without paint, for the fill an
/// instance can give the object ([`set_instance_fill`]). A mark, and not an effect on a fill that
/// paints nothing: the files of a symbol whose art has effects hold a copy for each instance.
fn await_fill(ap: &mut Appearance) {
    if ap.fill().is_none() {
        ap.insert_item(0, AppearanceItem::Fill(FillLayer::new(Paint::None)));
    }
    if let Some(f) = ap.fill_mut() {
        f.open = OpenFill::Members;
    }
}

/// The appearance the path or compound path `n` draws with; `None` when that is its own.
fn leaf_appearance(n: &Node, at: Within) -> Option<Appearance> {
    let ruled = |i: &AppearanceItem| matches!(i, AppearanceItem::Fill(f) if f.open != OpenFill::Kept);
    // The art of a document that is already as it is drawn.
    if n.appearance.items.iter().any(ruled) || fills_closed_parts(&n.appearance) {
        return None;
    }
    let (open, closed) = count_parts(n);
    let paints = n.appearance.items.iter().any(paints_fill);
    // Does a file hold the path when nothing paints it?
    let held = !at.clip && !at.piece;
    let mark_key = |ap: &mut Appearance| {
        for i in &mut ap.items {
            if let AppearanceItem::Fill(f) = i {
                f.open = if held { OpenFill::Key } else { OpenFill::PieceKey };
            }
        }
    };
    if open == 0 {
        if !(at.blend && paints) {
            return None;
        }
        let mut ap = (*n.appearance).clone();
        mark_key(&mut ap);
        return Some(ap);
    }
    if closed == 0 {
        let rows = n.appearance.items.iter().any(AppearanceItem::is_fill);
        // In a symbol's art, a path without a fill is marked as well: an instance's own fill for it
        // ([`crate::SymbolOverride`]) is not drawn either. In a blend, a key without a fill is paired
        // with one that has it.
        if !paints && !at.symbol && !(at.blend && rows) {
            return None;
        }
        let mut ap = (*n.appearance).clone();
        if !rows {
            if at.blend {
                return None;
            }
            ap.insert_item(0, AppearanceItem::Fill(FillLayer::new(Paint::None)));
        }
        withhold(&mut ap, at.blend || at.symbol, held);
        return Some(ap);
    }
    if at.clip || !(paints || (at.symbol && !at.blend)) {
        return None;
    }
    let mut ap = (*n.appearance).clone();
    if paints {
        // An unplaced gradient still runs across the whole path.
        if let Some(b) = n.geometric_bounds() {
            ap.pin_gradients(b);
        }
    }
    // A blend's keys keep their rows and effects, which the steps pair.
    let mut own = if at.blend { vec![] } else { take_closing_effects(&mut ap) };
    if paints {
        close_parts(&mut ap);
    }
    if at.blend {
        mark_key(&mut ap);
        return Some(ap);
    }
    if at.symbol {
        await_fill(&mut ap);
    }
    // The row that holds the open subpaths. An instance can take the stroke away, or give the path a
    // fill ([`set_instance_fill`]), and an HP-GL plot does not draw a stroke that shows no color.
    let stroked = ap.items.iter().any(paints_stroke);
    let colored = ap.items.iter().any(|i| paints_stroke(i) && draws_color(i.paint()));
    if held && (at.symbol || !colored) {
        if paints {
            own.insert(0, part_effect(OPEN_PARTS));
        }
        let open = FillLayer { open: OpenFill::held(painting_fill(&ap), stroked), effects: own, ..FillLayer::new(Paint::None) };
        ap.insert_item(0, AppearanceItem::Fill(open));
    }
    Some(ap)
}

/// Whether the symbol or pattern named `name` follows this document's Don't Fill Open Paths. The art
/// a placed document brings follows its own file's setting.
fn follows_setting(name: &str) -> bool {
    !name.starts_with(crate::placed_document::RESOURCE_PREFIX)
}

impl Document {
    /// This document as it is drawn, printed and exported: with Document Setup › Don't Fill Open
    /// Paths on, its open paths without their fills (see [`crate::open_fills`]). The document
    /// itself when the setting is off, when nothing changes, or when it is such a document already.
    /// Never save the result as a VectorCraft document: its open paths have lost their fills.
    pub fn with_open_fills_hidden(&self) -> Cow<'_, Document> {
        if self.open_fills_hidden || !self.setup.dont_fill_open_paths {
            return Cow::Borrowed(self);
        }
        let mut d = self.clone();
        {
            let mut kept = self.open_fill_cache.0.lock().unwrap_or_else(PoisonError::into_inner);
            let mut settle = |n: &mut Arc<Node>, at: Within| {
                if let Some(new) = kept.shared(n, at) {
                    *n = new;
                }
            };
            let object = Within::default();
            d.layers.iter_mut().for_each(|n| settle(n, object));
            d.symbols.iter_mut().filter(|s| follows_setting(&s.name)).for_each(|s| settle(&mut s.art, Within { symbol: true, ..object }));
            d.graph_designs.iter_mut().for_each(|g| settle(&mut g.art, object));
            let tiles = d.patterns.iter_mut().filter(|p| follows_setting(&p.name)).flat_map(|p| p.art.iter_mut());
            tiles.for_each(|n| settle(n, Within { piece: true, ..object }));
        }
        d.open_fills_hidden = true;
        Cow::Owned(d)
    }

    /// `n`, an object of this document or art drawn in it, as it is drawn
    /// ([`Self::with_open_fills_hidden`]).
    pub fn with_open_fills_hidden_in<'a>(&self, n: &'a Node) -> Cow<'a, Node> {
        self.drawn_in(n, Within::default())
    }

    /// [`Self::with_open_fills_hidden_in`] of art that a brush draws in copies: a file does not hold
    /// the open paths in it that nothing paints.
    pub fn piece_with_open_fills_hidden<'a>(&self, n: &'a Node) -> Cow<'a, Node> {
        self.drawn_in(n, Within { piece: true, ..Within::default() })
    }

    /// `art`, the art of the symbol named `name` in this document, as instances draw it, before their
    /// overrides: the art of the symbol in [`Self::with_open_fills_hidden`].
    pub(crate) fn symbol_art_with_open_fills_hidden<'a>(&self, name: &str, art: &'a Node) -> Cow<'a, Node> {
        if self.open_fills_hidden || !follows_setting(name) {
            return Cow::Borrowed(art);
        }
        self.drawn_in(art, Within { symbol: true, ..Within::default() })
    }

    /// `n`, an object in the tile of the pattern named `name` in this document, as the pattern draws
    /// it: the object in [`Self::with_open_fills_hidden`].
    pub(crate) fn tile_with_open_fills_hidden<'a>(&self, name: &str, n: &'a Node) -> Cow<'a, Node> {
        if follows_setting(name) { self.piece_with_open_fills_hidden(n) } else { Cow::Borrowed(n) }
    }

    fn drawn_in<'a>(&self, n: &'a Node, at: Within) -> Cow<'a, Node> {
        if !self.open_fills_hidden && !self.setup.dont_fill_open_paths {
            return Cow::Borrowed(n);
        }
        let made = self.open_fill_cache.0.lock().unwrap_or_else(PoisonError::into_inner).node(n, at);
        made.map_or(Cow::Borrowed(n), Cow::Owned)
    }

    /// [`Self::with_open_fills_hidden_in`] of an object held in an `Arc`, which stays the same one
    /// while the object does not change.
    pub fn held_with_open_fills_hidden(&self, n: &Arc<Node>) -> Arc<Node> {
        if !self.open_fills_hidden && !self.setup.dont_fill_open_paths {
            return n.clone();
        }
        let made = self.open_fill_cache.0.lock().unwrap_or_else(PoisonError::into_inner).shared(n, Within::default());
        made.unwrap_or_else(|| n.clone())
    }

    /// Is this the document [`Self::with_open_fills_hidden`] gives with the setting on? The art it
    /// reads from its other data (its brushes') then takes [`Self::with_open_fills_hidden_in`].
    pub fn hides_open_fills(&self) -> bool {
        self.open_fills_hidden
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NodeId, Symbol};
    use craft_geom::{Affine, FillRule, Point, SubPath};
    use vectorcraft_color::Color;

    fn triangle(x: f64, closed: bool) -> SubPath {
        SubPath::polyline(&[Point::new(x, 0.0), Point::new(x + 10.0, 0.0), Point::new(x, 10.0)], closed)
    }

    fn red() -> Paint {
        Paint::solid(Color::rgb(1.0, 0.0, 0.0))
    }

    fn path(id: u64, closed: &[bool], ap: Appearance) -> Node {
        Node::path(NodeId(id), PathData::new(closed.iter().enumerate().map(|(i, c)| triangle(20.0 * i as f64, *c)).collect()), ap)
    }

    fn filled() -> Appearance {
        Appearance::basic(red(), Paint::None, 0.0)
    }

    fn stroked() -> Appearance {
        Appearance::basic(red(), Paint::solid(Color::BLACK), 1.0)
    }

    fn doc(nodes: Vec<Node>) -> Document {
        let mut d = Document::new(100.0, 100.0);
        d.setup.dont_fill_open_paths = true;
        let layer = Arc::make_mut(&mut d.layers[0]);
        layer.children_mut().unwrap().extend(nodes.into_iter().map(Arc::new));
        d
    }

    /// The fills of object `id` that paint, and their marks.
    fn fills(d: &Document, id: u64) -> (usize, Vec<OpenFill>) {
        let ap = &d.node(NodeId(id)).unwrap().appearance;
        let marks = ap.items.iter().filter_map(|i| if let AppearanceItem::Fill(f) = i { Some(f.open) } else { None }).collect();
        (ap.items.iter().filter(|i| paints_fill(i)).count(), marks)
    }

    #[test]
    fn only_open_paths_draw_without_their_fills_and_only_with_the_setting() {
        let mut d = doc(vec![path(10, &[false], stroked()), path(11, &[true], stroked()), path(12, &[false], filled())]);
        let drawn = d.with_open_fills_hidden();
        assert_eq!(fills(&drawn, 10), (0, vec![OpenFill::Stroked { colored: true }]));
        assert_eq!(fills(&drawn, 11).0, 1);
        // Nothing else paints it, so a file has to hold it unpainted.
        assert_eq!(fills(&drawn, 12), (0, vec![OpenFill::Outline { colored: true }]));
        assert!(drawn.node(NodeId(12)).unwrap().appearance.keeps_outline());
        assert_eq!(d.node(NodeId(10)).unwrap().appearance.stroke_paint(), drawn.node(NodeId(10)).unwrap().appearance.stroke_paint());
        assert_eq!(fills(&d, 10).0, 1, "the object keeps its fill");
        d.setup.dont_fill_open_paths = false;
        assert!(matches!(d.with_open_fills_hidden(), Cow::Borrowed(_)));
    }

    #[test]
    fn ends_that_meet_without_being_joined_are_open() {
        let sp = SubPath::polyline(&[Point::ZERO, Point::new(10.0, 0.0), Point::new(0.0, 10.0), Point::ZERO], false);
        let d = doc(vec![Node::path(NodeId(10), PathData::single(sp), stroked())]);
        assert_eq!(fills(&d.with_open_fills_hidden(), 10).0, 0);
    }

    #[test]
    fn a_compound_path_fills_only_its_closed_subpaths() {
        let children = [false, true].iter().enumerate().map(|(i, c)| Arc::new(path(20 + i as u64, &[*c], Appearance::default()))).collect();
        let mut n = Node::new(NodeId(10), NodeKind::Compound { children, rule: FillRule::EvenOdd });
        n.appearance = filled().into();
        let d = doc(vec![n]);
        let drawn = d.with_open_fills_hidden();
        let items = &drawn.node(NodeId(10)).unwrap().appearance.items;
        let ids: Vec<&str> = items.iter().flat_map(|i| i.effects()).map(|e| e.id.as_str()).collect();
        assert_eq!(ids, [OPEN_PARTS, CLOSED_PARTS], "the unpainted open subpath, then the fill of the closed one");
        let both = PathData::new(vec![triangle(0.0, false), triangle(20.0, true)]);
        assert_eq!(parts(CLOSED_PARTS, &both).unwrap().subpaths, [triangle(20.0, true)]);
        assert_eq!(parts(OPEN_PARTS, &both).unwrap().subpaths, [triangle(0.0, false)]);
        assert!(parts("distort.twist", &both).is_none());
    }

    #[test]
    fn the_closed_subpaths_are_told_before_an_effect_closes_the_open_ones() {
        let effect = |id: &str| Effect { id: id.into(), params: serde_json::Value::Null, visible: true };
        let mut look = filled();
        look.effects = ["distort.transform", "path.offsetPath", "stylize.dropShadow", "distort.roughen"].map(effect).to_vec();
        let d = doc(vec![path(10, &[false, true], look)]);
        let drawn = d.with_open_fills_hidden();
        let ap = &drawn.node(NodeId(10)).unwrap().appearance;
        let ids = |list: &[Effect]| list.iter().map(|e| e.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&ap.effects), ["distort.transform", "stylize.dropShadow"]);
        let rows: Vec<_> = ap.items.iter().map(|i| ids(i.effects())).collect();
        let moved = ["path.offsetPath", "distort.roughen"];
        assert_eq!(
            rows,
            [vec![OPEN_PARTS, moved[0], moved[1]], vec![CLOSED_PARTS, moved[0], moved[1]], moved.to_vec()],
            "the fills, then the stroke"
        );
    }

    #[test]
    fn a_groups_fill_paints_only_the_closed_members_and_a_compound_shape_keeps_its_members() {
        let mut g = Node::group(NodeId(10), vec![Arc::new(path(11, &[false], stroked())), Arc::new(path(12, &[true], stroked()))]);
        g.appearance = filled().into();
        let mut shape = Node::group(NodeId(20), vec![Arc::new(path(21, &[false], filled()))]);
        shape.extras_mut().compound_shape = true;
        shape.appearance = filled().into();
        let d = doc(vec![g, shape]);
        let drawn = d.with_open_fills_hidden();
        assert!(fills_closed_parts(&drawn.node(NodeId(10)).unwrap().appearance));
        assert_eq!(fills(&drawn, 11).0, 0);
        assert_eq!(fills(&drawn, 20), (1, vec![OpenFill::Kept]));
        assert_eq!(fills(&drawn, 21), (1, vec![OpenFill::Kept]));
    }

    fn effect(id: &str, visible: bool) -> Effect {
        Effect { id: id.into(), params: serde_json::json!({}), visible }
    }

    /// The members of an object `kind` with `effects`, as they are drawn.
    fn drawn_members(kind: &NodeKind, effects: &[Effect]) -> Vec<Arc<Node>> {
        let mut n = Node::new(NodeId(10), kind.clone());
        n.appearance.effects = effects.to_vec();
        doc(vec![]).with_open_fills_hidden_in(&n).children().unwrap().clone()
    }

    fn keeps_fill(n: &Node) -> bool {
        n.appearance.items.iter().any(paints_fill)
    }

    /// A closed path and an open one, both filled.
    fn closed_and_open() -> Vec<Arc<Node>> {
        vec![Arc::new(path(11, &[true], filled())), Arc::new(path(12, &[false], filled()))]
    }

    /// An envelope of a closed path and an open one.
    fn envelope() -> NodeKind {
        let warp = crate::EnvelopeKind::Warp { style: "arc".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
        NodeKind::Envelope {
            content: closed_and_open(),
            kind: Box::new(warp),
            fidelity: 100.0,
            editing: false,
            options: Default::default(),
            frame: Box::new(Affine::IDENTITY),
        }
    }

    #[test]
    fn a_pathfinder_effect_on_a_live_object_or_clip_group_joins_no_members() {
        let kinds = [
            ("blend", NodeKind::Blend { children: closed_and_open(), spec: Default::default() }),
            ("envelope", envelope()),
            ("repeat", NodeKind::Repeat(crate::RepeatSpec::grid(closed_and_open(), 2.0, 2.0))),
            ("Intertwine group", NodeKind::Intertwine { children: closed_and_open() }),
            ("clip group", NodeKind::Group { children: closed_and_open(), clip: true }),
        ];
        for (what, kind) in kinds {
            let plain = drawn_members(&kind, &[]);
            assert_eq!(plain.len(), 2, "{what}");
            assert!(keeps_fill(&plain[0]) && !keeps_fill(&plain[1]), "{what}: the open path loses its fill");
            for id in ["pathfinder.add", "pathfinder.divide"] {
                assert_eq!(drawn_members(&kind, &[effect(id, true)]), plain, "{what} with {id}");
            }
            // A 3D effect builds no faces from an Intertwine group.
            if matches!(kind, NodeKind::Intertwine { .. }) {
                let solid = [effect("threeD.extrude", true), effect("pathfinder.add", true)];
                assert_eq!(drawn_members(&kind, &solid), plain, "{what} with a 3D effect too");
            }
            // The fill of a group around it paints the closed subpaths alone.
            let mut inner = Node::new(NodeId(10), kind);
            inner.appearance.effects = vec![effect("pathfinder.add", true)];
            let mut g = Node::group(NodeId(20), vec![Arc::new(inner)]);
            g.appearance = filled().into();
            assert!(fills_closed_parts(&doc(vec![]).with_open_fills_hidden_in(&g).appearance), "{what} in a group with a fill");
        }
    }

    #[test]
    fn a_pathfinder_effect_joins_the_members_of_groups_layers_and_solids() {
        let (add, extrude) = (effect("pathfinder.add", true), effect("threeD.extrude", true));
        let mut layer = Node::layer(NodeId(10), "Layer", crate::LayerColor::Preset(0));
        layer.children_mut().unwrap().extend(closed_and_open());
        let group = |clip: bool| NodeKind::Group { children: closed_and_open(), clip };
        let blend = NodeKind::Blend { children: closed_and_open(), spec: Default::default() };
        // Whether the Pathfinder effect joins something only when a 3D effect gives the object faces.
        let repeat = NodeKind::Repeat(crate::RepeatSpec::grid(closed_and_open(), 2.0, 2.0));
        let kinds = [
            ("group", group(false), false),
            ("layer", layer.kind, false),
            ("blend", blend, true),
            ("envelope", envelope(), true),
            ("repeat", repeat, true),
            ("clip group", group(true), true),
        ];
        for (what, kind, solid) in kinds {
            let open_keeps = |effects: &[Effect]| {
                let members = drawn_members(&kind, effects);
                assert_eq!(members.len(), 2, "{what}");
                keeps_fill(&members[1])
            };
            assert!(open_keeps(&[extrude.clone(), add.clone()]), "{what}: with a 3D effect");
            assert_eq!(open_keeps(std::slice::from_ref(&add)), !solid, "{what}: alone");
            assert_eq!(open_keeps(&[effect("threeD.extrude", false), add.clone()]), !solid, "{what}: with a hidden 3D effect");
            assert!(!open_keeps(&[extrude.clone(), effect("pathfinder.add", false)]), "{what}: hidden");
            assert!(!open_keeps(&[extrude.clone(), effect("pathfinder.trap", true)]), "{what}: Trap");
        }
        let mut shape = Node::group(NodeId(10), closed_and_open());
        shape.extras_mut().compound_shape = true;
        let drawn = doc(vec![]).with_open_fills_hidden_in(&shape).into_owned();
        assert!(keeps_fill(&drawn.children().unwrap()[1]), "a compound shape");
    }

    #[test]
    fn crop_after_the_paint_hides_the_open_members_fill() {
        let kind = NodeKind::Group { children: closed_and_open(), clip: false };
        let mut crop = effect("pathfinder.crop", true);
        assert!(keeps_fill(&drawn_members(&kind, std::slice::from_ref(&crop))[1]));
        crop.params = serde_json::json!({"afterPaint": true});
        let drawn = drawn_members(&kind, std::slice::from_ref(&crop));
        assert!(keeps_fill(&drawn[0]));
        assert!(!keeps_fill(&drawn[1]));
        let add = effect("pathfinder.add", true);
        assert!(!keeps_fill(&drawn_members(&kind, &[crop.clone(), add.clone()])[1]));
        assert!(keeps_fill(&drawn_members(&kind, &[add.clone(), crop.clone()])[1]));
        // Its group hides the fill as well when an operation joins the group with other members.
        for (what, own, keeps) in [("Crop", vec![crop], false), ("no effect", vec![], true)] {
            let mut inner = Node::new(NodeId(20), kind.clone());
            inner.appearance.effects = own;
            let mut members = closed_and_open();
            members.push(Arc::new(inner));
            let outer = drawn_members(&NodeKind::Group { children: members, clip: false }, std::slice::from_ref(&add));
            assert!(keeps_fill(&outer[1]), "{what}: the open member next to the group");
            assert_eq!(keeps_fill(&outer[2].children().unwrap()[1]), keeps, "{what}");
        }
    }

    #[test]
    fn a_clipping_path_is_not_kept_as_an_unpainted_path() {
        for on_top in [false, true] {
            let mut clip = path(11, &[false], filled());
            clip.set_clipping_path(true);
            let mut members = vec![Arc::new(clip), Arc::new(path(12, &[false], filled()))];
            if on_top {
                members.reverse();
            }
            let mut g = Node::group(NodeId(10), members);
            g.set_clips(true);
            let d = doc(vec![g]);
            let drawn = d.with_open_fills_hidden();
            assert_eq!(fills(&drawn, 11), (0, vec![OpenFill::Withheld]), "clipping path on top: {on_top}");
            assert_eq!(fills(&drawn, 12), (0, vec![OpenFill::Outline { colored: true }]), "the clipped path, clipping path on top: {on_top}");
        }
    }

    #[test]
    fn a_piece_of_a_brush_or_pattern_loses_its_fill_without_being_kept_as_an_object() {
        let d = doc(vec![]);
        let art = path(10, &[false], filled());
        let marks = |n: &Node| {
            let mark = |i: &AppearanceItem| if let AppearanceItem::Fill(f) = i { Some(f.open) } else { None };
            n.appearance.items.iter().filter_map(mark).collect::<Vec<_>>()
        };
        assert_eq!(marks(&d.piece_with_open_fills_hidden(&art)), [OpenFill::Withheld]);
        assert_eq!(marks(&d.with_open_fills_hidden_in(&art)), [OpenFill::Outline { colored: true }]);
        // Of open and closed subpaths, the fill of the closed one alone.
        let mixed = path(11, &[false, true], filled());
        assert_eq!(marks(&d.piece_with_open_fills_hidden(&mixed)), [OpenFill::Kept]);
        assert_eq!(marks(&d.with_open_fills_hidden_in(&mixed)), [OpenFill::Outline { colored: true }, OpenFill::Kept]);
    }

    /// The marks tell a fill that showed a color from a gradient with every stop at 0% opacity, also
    /// after an instance gives the path another fill.
    #[test]
    fn a_mark_says_whether_the_fill_taken_showed_a_color() {
        let mut g = vectorcraft_color::GradientPaint::new(Default::default());
        g.gradient.stops.iter_mut().for_each(|s| s.opacity = 0.0);
        let clear = Paint::Gradient(Box::new(g));
        let d = doc(vec![]);
        for closed in [&[false][..], &[false, true]] {
            for (fill, stroke, colored) in [(&clear, Paint::None, false), (&red(), clear.clone(), true)] {
                let n = path(10, closed, Appearance::basic(fill.clone(), stroke.clone(), 1.0));
                let drawn = d.with_open_fills_hidden_in(&n);
                assert_eq!(drawn.appearance.lost_colored_fill(), colored, "{closed:?}");
                assert_eq!(drawn.appearance.keeps_outline(), stroke.is_none(), "{closed:?}");
            }
        }
        let mut n = d.with_open_fills_hidden_in(&path(10, &[false], filled())).into_owned();
        for (fill, colored) in [(&clear, false), (&red(), true)] {
            set_instance_fill(&mut n, fill, fill);
            assert_eq!(n.appearance.lost_colored_fill(), colored);
        }
    }

    #[test]
    fn only_the_open_subpaths_are_taken_out_of_a_path_or_compound_path() {
        let mixed = path(10, &[false, true], filled());
        assert_eq!(with_closed_parts(&mixed).unwrap().path_data().unwrap().subpaths, [triangle(20.0, true)]);
        assert!(with_closed_parts(&path(10, &[true], filled())).is_none());
        let children = vec![Arc::new(path(11, &[false], filled())), Arc::new(path(12, &[true], filled()))];
        let compound = Node::new(NodeId(13), NodeKind::Compound { children, rule: FillRule::EvenOdd });
        let closed = with_closed_parts(&compound).unwrap();
        let left: Vec<usize> = closed.children().unwrap().iter().map(|c| c.path_data().unwrap().subpaths.len()).collect();
        assert_eq!(left, [0, 1], "the members keep their places");
    }

    #[test]
    fn the_copies_of_replaced_objects_are_let_go() {
        let members = PRUNE_FROM / 2;
        let mut nodes: Vec<Node> = (0..members as u64).map(|i| path(100 + i, &[true], filled())).collect();
        nodes.push(path(10, &[false], filled()));
        let mut d = doc(nodes);
        for step in 0..12 {
            d.node_mut(NodeId(10)).unwrap().opacity = 1.0 - 0.01 * step as f32;
            drop(d.with_open_fills_hidden());
        }
        let kept = d.open_fill_cache.0.lock().unwrap();
        // The layer as it is and a few that it was, each with its list of members.
        assert!(kept.made.len() < 12 && kept.held <= 3 * PRUNE_FROM, "{} entries hold {}", kept.made.len(), kept.held);
        assert_eq!(kept.held, kept.made.values().map(weight).sum::<usize>());
    }

    #[test]
    fn an_open_step_of_a_blend_draws_no_fill() {
        let mut ap = filled();
        let step = |closed: bool| path(1, &[closed], Appearance::default());
        settle_step(&mut ap, &step(false));
        assert!(ap.items.iter().any(paints_fill), "keys the setting did not touch");
        for i in &mut ap.items {
            if let AppearanceItem::Fill(f) = i {
                f.open = OpenFill::Key;
            }
        }
        settle_step(&mut ap, &step(true));
        assert!(ap.items.iter().any(paints_fill) && !fills_closed_parts(&ap), "a closed step");
        let mut mixed = ap.clone();
        settle_step(&mut mixed, &path(1, &[false, true], Appearance::default()));
        assert!(fills_closed_parts(&mixed), "a step of open and closed subpaths");
        settle_step(&mut ap, &step(false));
        assert!(!ap.items.iter().any(paints_fill), "an open step");
        // A closed step with the rows of the open key is no unpainted path: its stroke is written.
        assert!(ap.keeps_outline());
        settle_step(&mut ap, &step(true));
        assert!(!ap.keeps_outline(), "a closed step near an open key");
    }

    #[test]
    fn a_group_holds_only_outlines_while_nothing_in_it_draws() {
        let holds = |nodes: Vec<Node>| {
            let g = Node::group(NodeId(1), nodes.into_iter().map(Arc::new).collect());
            holds_only_outlines(&doc(vec![g]).with_open_fills_hidden().layers[0].children().unwrap()[0])
        };
        assert!(holds(vec![path(10, &[false], filled())]));
        assert!(!holds(vec![path(10, &[false], filled()), path(11, &[true], filled())]), "a closed path draws");
        assert!(!holds(vec![path(10, &[false], stroked())]), "a stroke draws");
        assert!(!holds(vec![path(10, &[false], Appearance::default())]), "a path with no fill of its own");
    }

    #[test]
    fn a_symbols_art_and_an_instances_own_fill_follow_the_setting() {
        let mut d = doc(vec![]);
        d.symbols.push(Symbol { name: "Mark".into(), art: Arc::new(path(30, &[false], stroked())), dynamic: true });
        let drawn = d.with_open_fills_hidden();
        let mut art = (*drawn.symbols.last().unwrap().art).clone();
        assert!(!art.appearance.items.iter().any(paints_fill));
        let over = crate::SymbolOverride { path: vec![], fill: Some(red()), stroke: None, opacity: None, blend: None };
        crate::symbol_overrides::apply(&mut art, std::slice::from_ref(&over));
        assert!(!art.appearance.items.iter().any(paints_fill), "the instance's own fill");
        let mut art = (*d.symbols.last().unwrap().art).clone();
        crate::symbol_overrides::apply(&mut art, &[over]);
        assert!(art.appearance.items.iter().any(paints_fill), "with the setting off");
    }

    #[test]
    fn an_instances_paint_on_open_and_closed_subpaths() {
        let paint = |fill: Option<Paint>, stroke: Option<Paint>| crate::SymbolOverride { path: vec![], fill, stroke, opacity: None, blend: None };
        let drawn = |art: Node, over: crate::SymbolOverride| {
            let mut d = doc(vec![]);
            d.symbols.push(Symbol { name: "Mark".into(), art: Arc::new(art), dynamic: true });
            let mut art = (*d.with_open_fills_hidden().symbols.last().unwrap().art).clone();
            crate::symbol_overrides::apply(&mut art, &[over]);
            art.appearance
        };
        let mut unfilled = stroked();
        unfilled.items.retain(|i| !i.is_fill());
        let ap = drawn(path(30, &[false, true], unfilled), paint(Some(red()), None));
        assert!(ap.items.iter().any(paints_fill) && fills_closed_parts(&ap), "its fill paints the closed subpath alone");
        // A stroke of the instance's own paints the path: it is no unpainted path any more.
        assert!(!drawn(path(30, &[false], filled()), paint(None, Some(red()))).keeps_outline());
        assert!(drawn(path(30, &[false], filled()), paint(None, Some(Paint::None))).keeps_outline());
        // An instance that takes the stroke away leaves an unpainted path, also beside a closed subpath.
        for closed in [&[false][..], &[false, true]] {
            assert!(!drawn(path(30, closed, stroked()), paint(None, Some(red()))).keeps_outline(), "{closed:?}");
            assert!(drawn(path(30, closed, stroked()), paint(None, Some(Paint::None))).keeps_outline(), "{closed:?}");
        }
        let mut line = stroked();
        line.items.retain(|i| !i.is_fill());
        assert!(!drawn(path(30, &[false], line), paint(None, Some(Paint::None))).keeps_outline(), "it had no fill");
        // An instance's own fill decides whether the setting took one.
        for closed in [&[false][..], &[false, true]] {
            assert!(!drawn(path(30, closed, filled()), paint(Some(Paint::None), None)).keeps_outline(), "{closed:?}");
            assert!(!drawn(path(30, closed, stroked()), paint(Some(Paint::None), Some(Paint::None))).keeps_outline(), "{closed:?}");
            let ap = drawn(path(30, closed, Appearance::default()), paint(Some(red()), None));
            assert!(ap.keeps_outline(), "{closed:?}");
            assert_eq!(ap.items.iter().any(paints_fill), closed.len() > 1, "{closed:?}");
        }
    }

    #[test]
    fn an_instances_fill_is_the_top_one_of_several() {
        let over = |fill: Paint| crate::SymbolOverride { path: vec![], fill: Some(fill), stroke: None, opacity: None, blend: None };
        let mut two = filled();
        two.items.push(AppearanceItem::Fill(FillLayer::new(Paint::None)));
        for closed in [&[false][..], &[false, true]] {
            let mut d = doc(vec![]);
            d.symbols.push(Symbol { name: "Mark".into(), art: Arc::new(path(30, closed, two.clone())), dynamic: true });
            let art = d.with_open_fills_hidden().symbols.last().unwrap().art.clone();
            let mut painted = (*art).clone();
            crate::symbol_overrides::apply(&mut painted, &[over(red())]);
            let open_drawn = |i: &AppearanceItem| paints_fill(i) && !i.effects().iter().any(|e| e.id == CLOSED_PARTS);
            assert!(!painted.appearance.items.iter().any(open_drawn), "{closed:?}");
            let mut cleared = (*art).clone();
            crate::symbol_overrides::apply(&mut cleared, &[over(Paint::None)]);
            assert!(cleared.appearance.keeps_outline(), "the fill under it was taken: {closed:?}");
        }
    }

    #[test]
    fn the_open_steps_of_a_blend_in_a_piece_are_not_kept_as_objects() {
        let d = doc(vec![]);
        let marks = |open: OpenFill| {
            let mut ap = filled();
            ap.fill_mut().unwrap().open = open;
            settle_step(&mut ap, &path(1, &[false], Appearance::default()));
            ap.keeps_outline()
        };
        assert!(marks(OpenFill::Key) && !marks(OpenFill::PieceKey));
        let kind = NodeKind::Blend {
            children: vec![Arc::new(path(11, &[true], filled())), Arc::new(path(12, &[false], filled()))],
            spec: Default::default(),
        };
        let blend = Node::new(NodeId(10), kind);
        let key = |n: &Node| n.children().unwrap()[0].appearance.fill().unwrap().open;
        assert_eq!(key(&d.piece_with_open_fills_hidden(&blend)), OpenFill::PieceKey);
        assert_eq!(key(&d.with_open_fills_hidden_in(&blend)), OpenFill::Key);
    }

    #[test]
    fn a_group_in_a_symbols_art_has_no_effect_until_an_instance_fills_it() {
        let mut d = doc(vec![]);
        let art = Node::group(NodeId(30), vec![Arc::new(path(31, &[false], stroked())), Arc::new(path(32, &[true], filled()))]);
        d.symbols.push(Symbol { name: "Mark".into(), art: Arc::new(art), dynamic: true });
        let mut art = (*d.with_open_fills_hidden().symbols.last().unwrap().art).clone();
        // Instances can share the art in a file.
        let effects: Vec<usize> = art.appearance.items.iter().map(|i| i.effects().len()).collect();
        assert_eq!(effects, [0]);
        let over = crate::SymbolOverride { path: vec![], fill: Some(red()), stroke: None, opacity: None, blend: None };
        crate::symbol_overrides::apply(&mut art, &[over]);
        assert!(fills_closed_parts(&art.appearance));
    }

    #[test]
    fn a_groups_fill_leaves_out_the_open_paths_of_an_instance() {
        let mut g =
            Node::group(NodeId(10), vec![Arc::new(Node::new(NodeId(11), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY }))]);
        g.appearance = filled().into();
        assert!(fills_closed_parts(&doc(vec![g]).with_open_fills_hidden().node(NodeId(10)).unwrap().appearance));
    }

    #[test]
    fn unchanged_objects_stay_the_same_and_an_edited_one_is_made_again() {
        let mut d = doc(vec![path(10, &[false], filled()), path(11, &[true], filled())]);
        let first = d.with_open_fills_hidden().into_owned();
        let again = d.with_open_fills_hidden().into_owned();
        assert!(Arc::ptr_eq(&first.layers[0], &again.layers[0]));
        assert!(matches!(first.with_open_fills_hidden(), Cow::Borrowed(_)), "a document already as it is drawn");
        if let NodeKind::Path { path, .. } = &mut d.node_mut(NodeId(10)).unwrap().kind {
            path.subpaths[0].closed = true;
        }
        let closed = d.with_open_fills_hidden();
        assert_eq!(fills(&closed, 10).0, 1, "closing the path brings its fill back");
        assert_eq!(fills(&first, 10).0, 0);
    }
}
