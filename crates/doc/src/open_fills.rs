//! Document Setup › Don't Fill Open Paths ([`crate::DocSetup::dont_fill_open_paths`]): a path that
//! is not closed draws no fill. The objects keep their fills: whatever draws, prints, exports or
//! hit-tests a document asks [`Document::with_open_fills_hidden`] for the document as it is drawn.
//!
//! The rule, by object:
//!
//! - A path is open when none of its subpaths is closed. Ends that meet without being joined are
//!   open. All its fills go; its strokes, opacity and effects stay.
//! - A compound path, or a path of several subpaths, fills only its closed subpaths, so holes keep
//!   working ([`CLOSED_PARTS`]). Its effects stay where they are and reshape the whole path: which
//!   subpaths a fill paints goes by those the path has before them. A clipping path of that kind
//!   keeps its fill whole: its fill also decides what it clips to.
//! - The fills of a group or layer paint only the closed subpaths of its members.
//! - A blend's keys follow the rule, and so does each step ([`settle_step`]). An open key blends as a
//!   key without a fill, so a closed step beside it has the other key's fill.
//! - The members of a compound shape, and of a group or layer with a Pathfinder effect, keep their
//!   fills: what draws is the closed area the operation makes of them. A symbol instance among them
//!   shows its symbol's art, which follows the rule. On a blend, an envelope, a repeat, an
//!   Intertwine group or a clip group, a Pathfinder effect joins nothing and the members follow the
//!   rule, but on one of them other than a clip group, with a visible 3D effect, it joins the faces. A
//!   3D effect builds none from a live object that shows an image, in the art of its symbols and placed
//!   documents too.
//! - Type keeps its fills, its type path's included. A placed document follows its own setting.
//!
//! An open path left with no stroke to draw is marked [`OpenFill::Outline`], so that a vector file
//! still holds the path, unpainted.
//!
//! The tools that change the document work on the objects it has:
//!
//! - The Shape Builder and the Eraser take an open path as a line, and Artwork Cleanup and Document
//!   Info pass over a fill that is not drawn ([`Document::hides_open_fill_of`]).
//! - Expand makes art of what is drawn, and an open path that stays open keeps its fill
//!   ([`Document::leaf_with_open_fills_hidden`], [`Document::expandable_with_open_fills_hidden`]). An
//!   object that draws nothing because of the setting stays as it is where expanding, or an image of
//!   it, would take its fill away ([`Unseen`]).
//! - Live Paint colors faces from closed paths only, and Pathfinder operations work with the area an
//!   open path encloses, both with the setting on or off.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use craft_geom::PathData;
use vectorcraft_color::Paint;

use crate::coverage::draws_color;
use crate::node::Looked;
use crate::symbol_variants::VariantLookup;
use crate::{Appearance, AppearanceItem, Document, Effect, FillLayer, Node, NodeId, NodeKind};

/// The geometry effect that keeps the closed subpaths of the art a fill paints. It exists only in
/// the document [`Document::with_open_fills_hidden`] gives and is in no menu.
pub const CLOSED_PARTS: &str = "openFills.closedParts";
/// The geometry effect that keeps the open subpaths ([`CLOSED_PARTS`]).
pub const OPEN_PARTS: &str = "openFills.openParts";

/// The subpaths that a fill with [`CLOSED_PARTS`] or [`OPEN_PARTS`] paints ([`FillLayer::part`]), kept
/// when the path already has the object's effects in it, so that it no longer tells which those are.
/// They move with the object. Never saved.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FillPart {
    pub path: PathData,
    /// The place of each of its subpaths among those of the whole path, while the effects keep them
    /// apart.
    pub at: Option<Vec<usize>>,
    /// An effect that can close an open subpath made the path since: which of its subpaths are closed
    /// no longer tells these.
    pub reclosed: bool,
}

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
/// ([`Appearance::keeps_outline`])? Its transparency and masks then have nothing to act on. A hidden
/// object in it does not count, but a hidden layer does: a file can hold it turned off.
pub fn holds_only_outlines(n: &Node) -> bool {
    /// Can `n` draw something? `outlines`: whether an unpainted open path was found.
    fn draws(n: &Node, outlines: &mut bool) -> bool {
        match &n.kind {
            NodeKind::Path { .. } | NodeKind::Compound { .. } => {
                *outlines |= n.appearance.keeps_outline();
                n.appearance.items.iter().any(|i| i.visible() && !i.paint().is_none())
            }
            NodeKind::Group { children, clip: false } | NodeKind::Layer { children, clip: false, .. } => {
                n.appearance.items.iter().any(|i| i.visible() && !i.paint().is_none())
                    || children.iter().any(|c| (c.visible || matches!(c.kind, NodeKind::Layer { .. })) && draws(c, outlines))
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

/// Is `item` the row that holds the open subpaths of a path that Don't Fill Open Paths draws with the
/// fill of the closed ones? The path of the document has no such fill.
pub fn is_open_row(item: &AppearanceItem) -> bool {
    matches!(item, AppearanceItem::Fill(f) if f.paint.is_none() && f.effects.first().is_some_and(|e| e.id == OPEN_PARTS))
}

/// Does a fill of `ap` hold the subpaths it paints ([`FillPart`])?
pub(crate) fn has_part_paths(ap: &Appearance) -> bool {
    ap.items.iter().any(|i| matches!(i, AppearanceItem::Fill(f) if f.part.is_some()))
}

/// Move the subpaths that the fills of `ap` hold ([`FillPart`]) by `a`, as the object moves.
pub(crate) fn transform_part_paths(ap: &mut Appearance, a: craft_geom::Affine) {
    for i in &mut ap.items {
        if let AppearanceItem::Fill(FillLayer { part: Some(part), .. }) = i {
            Arc::make_mut(part).path.transform(a);
        }
    }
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
        close_parts_first(appearance);
    }
}

/// Give each fill of a path that paints [`CLOSED_PARTS`] once, before its other effects.
fn close_parts_first(ap: &mut Appearance) {
    for i in &mut ap.items {
        if i.is_fill() {
            i.effects_mut().retain(|e| e.id != CLOSED_PARTS);
        }
    }
    close_parts(ap);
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
    if let Some(f) = ap.fill_mut() {
        if let Some(kept) = f.plate_source.as_deref_mut() {
            kept.clone_from(source);
        }
        // The fill of the instance takes the place of every ink of a mesh piece.
        f.mesh_inks = None;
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
/// and a piece of a brush or pattern are not for. A row that no file holds keeps its effects: the
/// fills of a clipping path shape what it clips to, whether they paint or not.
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
        let AppearanceItem::Fill(f) = i else { continue };
        if open == OpenFill::Withheld {
            (f.paint, f.open) = (Paint::None, open);
        } else {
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

impl Within {
    /// The place of `n` given alone: a clipping path is still the clipping path of its group.
    fn alone(n: &Node) -> Self {
        Self { clip: n.is_clipping_path(), ..Self::default() }
    }
}

/// An object, the place it was asked for, and what it draws as: `None` when that is itself. While
/// the weak pointer is held, nothing else can be at the object's address, and an edit moves the
/// object, so an entry never answers for a changed one.
struct Entry {
    of: Weak<Node>,
    made: Option<Arc<Node>>,
    /// The live objects at or under `of` whose Pathfinder operation acts or not by what a symbol or a
    /// placed document shows. That can change while the objects do not.
    asked: Vec<Asked>,
}

/// A live object of [`Entry::asked`].
#[derive(Clone)]
struct Asked {
    of: Weak<Node>,
    /// Did its operation act?
    acts: bool,
    /// The art that decided it.
    looked: Arc<[Looked]>,
}

impl Asked {
    /// Does the operation still act as it did, given the art of `doc`? The object is searched again
    /// only when some of that art is other art now. `variants` looks up the symbols of `doc`.
    fn holds(&mut self, doc: &Document, variants: &VariantLookup) -> bool {
        if self.looked.iter().all(|art| art.is_current(doc, variants)) {
            return true;
        }
        let Some(n) = self.of.upgrade() else { return false };
        let (operation, looked) = operation_looking(Some(doc), &n);
        if operation.is_some() != self.acts {
            return false;
        }
        self.looked = looked.into();
        true
    }
}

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
    /// What the objects looked at so far in this call add to [`Entry::asked`].
    asked: Vec<Asked>,
    /// The symbols of the document, looked up once for all the entries of this call.
    variants: VariantLookup,
}

/// The least weight at which entries of dropped objects are let go.
const PRUNE_FROM: usize = 4096;

/// How much an entry holds: itself, the member list of the container it made, which is a copy, and
/// [`Entry::asked`].
fn weight(entry: &Entry) -> usize {
    1 + entry.made.as_ref().and_then(|n| n.children()).map_or(0, Vec::len) + entry.asked.len()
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
    /// The cache of `doc`, for one call.
    fn of(doc: &Document) -> MutexGuard<'_, Self> {
        let mut kept = doc.open_fill_cache.0.lock().unwrap_or_else(PoisonError::into_inner);
        kept.asked.clear();
        kept.variants = VariantLookup::default();
        kept
    }

    /// `n` as it draws in `doc`; `None` when that is `n` itself.
    fn shared(&mut self, doc: &Document, n: &Arc<Node>, at: Within) -> Option<Arc<Node>> {
        let key = (Arc::as_ptr(n) as usize, at);
        if let Some(entry) = self.made.get_mut(&key)
            && entry.asked.iter_mut().all(|asked| asked.holds(doc, &self.variants))
        {
            self.asked.extend_from_slice(&entry.asked);
            return entry.made.clone();
        }
        let before = self.asked.len();
        let made = self.node(doc, n, Some(n), at).map(Arc::new);
        // An unchanged object without members or a mask is as quick to look at as to look up.
        if made.is_some() || n.children().is_some() || n.extras().mask.is_some() {
            if self.held >= self.prune_at.max(PRUNE_FROM) {
                self.made.retain(|_, entry| entry.of.strong_count() > 0);
                self.held = self.made.values().map(weight).sum();
                self.prune_at = self.held * 2;
            }
            let entry = Entry { of: Arc::downgrade(n), made: made.clone(), asked: self.asked.get(before..).unwrap_or_default().to_vec() };
            self.held += weight(&entry);
            if let Some(old) = self.made.insert(key, entry) {
                self.held -= weight(&old);
            }
        }
        made
    }

    /// [`Self::shared`] of an object that need not be in a document. `held` is `n` where it is in one.
    fn node(&mut self, doc: &Document, n: &Node, held: Option<&Arc<Node>>, at: Within) -> Option<Node> {
        let mut out: Option<Node> = None;
        let own_mask = n.extras().mask.as_ref().filter(|_| !at.joined);
        let mask = own_mask.and_then(|m| self.shared(doc, &m.art, Within { piece: at.piece, ..Within::default() }));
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
                // Only an object with members has any to join.
                let (operation, looked) = if n.children().is_some() { operation_looking(Some(doc), n) } else { (None, Vec::new()) };
                if !looked.is_empty()
                    && let Some(held) = held
                {
                    self.asked.push(Asked { of: Arc::downgrade(held), acts: operation.is_some(), looked: looked.into() });
                }
                // A group in a joined one whose Crop applies after the paint draws its own members.
                let joins = n.is_compound_shape() || operation.is_some_and(|e| !crops_paint(e));
                let joined = joins || (at.joined && !operation.is_some_and(crops_paint));
                let inner = Within { blend: at.blend || matches!(n.kind, NodeKind::Blend { .. }), joined, ..at };
                let mask = n.clipping_path_index();
                let made: Vec<Option<Arc<Node>>> = n
                    .children()
                    .into_iter()
                    .flatten()
                    .enumerate()
                    .map(|(i, c)| self.shared(doc, c, Within { clip: at.clip || mask == Some(i), ..inner }))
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
                if !joined && (paints || at.symbol) && n.children().is_some() && !fills_closed_parts(&n.appearance) && holds_open(doc, n) {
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
/// is it a compound shape, or an object that a Pathfinder effect acts on (`Node::runs_pathfinder`)
/// whose first visible one of [`PATHFINDER_OPERATIONS`] is no Crop of the painted members? `doc` has
/// the symbols and placed documents of a live object: without it, their art is taken to show no image.
pub fn joins_members(doc: Option<&Document>, n: &Node) -> bool {
    n.is_compound_shape() || first_operation(doc, n).is_some_and(|e| !crops_paint(e))
}

/// Is `n`, a group or a layer, a compound shape or an object whose members a Pathfinder operation
/// replaces?
pub(crate) fn replaces_members(n: &Node) -> bool {
    n.is_compound_shape() || first_operation(None, n).is_some()
}

/// The first visible one of [`PATHFINDER_OPERATIONS`] that acts on `n` and gives its members other
/// shapes, with the symbols and placed documents of `doc`.
fn first_operation<'a>(doc: Option<&Document>, n: &'a Node) -> Option<&'a Effect> {
    operation_looking(doc, n).0
}

/// [`first_operation`], and the art of symbols and placed documents that the answer depends on.
fn operation_looking<'a>(doc: Option<&Document>, n: &'a Node) -> (Option<&'a Effect>, Vec<Looked>) {
    let operates = |e: &&Effect| e.visible && PATHFINDER_OPERATIONS.contains(&e.id.as_str()) && !e.leaves_members();
    let Some(operation) = n.appearance.effects.iter().find(operates) else { return (None, Vec::new()) };
    let (acts, looked) = n.runs_pathfinder_looking(doc);
    (acts.then_some(operation), looked)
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
fn holds_open(doc: &Document, n: &Node) -> bool {
    match &n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => count_parts(n).0 > 0,
        NodeKind::SymbolInstance { .. } => true,
        _ => n.children().is_some_and(|ch| ch.iter().any(|c| holds_open(doc, c))) && !joins_members(Some(doc), n),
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
    id.starts_with("distort.")
        || id.starts_with("warp.")
        || is_part_effect(id)
        || matches!(
            id,
            "stylize.roundCorners"
                | "path.outlineObject"
                | "addon.path.addAnchors"
                | "addon.path.extend"
                | "addon.path.smooth"
                | "addon.path.retract"
                | "addon.path.reverse"
                | "addon.path.simplify"
        )
}

/// Does the geometry effect `id` make one subpath of each subpath, in their order, or whole copies of
/// them all? Close Path does and can close an open one, unlike the effects of [`keeps_ends`].
pub fn keeps_places(id: &str) -> bool {
    keeps_ends(id) || id == "addon.path.close"
}

/// Does the geometry effect `id` leave each open subpath open, as one or as several (Dashes to
/// Geometry, Split at Anchors)? It can open a closed one.
pub fn keeps_open(id: &str) -> bool {
    keeps_ends(id) || matches!(id, "addon.path.dashes" | "addon.path.split")
}

/// Is `n` a path or compound path of open subpaths alone with a fill that would paint them?
pub fn fills_open_path(n: &Node) -> bool {
    let (open, closed) = count_parts(n);
    open > 0 && closed == 0 && n.appearance.items.iter().any(paints_fill)
}

/// Is the region of the clipping path `c` one closed area, whatever its subpaths are? It is for a
/// group, for a path that an effect closes, and for a compound path with such a path in it. The
/// pieces that several fills and strokes make when one of them has an effect are united, which closes
/// them too.
pub fn clips_to_area(c: &Node) -> bool {
    let reshapes = |e: &Effect| e.visible && crate::overprint::reshapes_only(&e.id);
    let closes = |e: &Effect| reshapes(e) && !keeps_open(&e.id);
    let items = &c.appearance.items;
    let member_closes = matches!(&c.kind, NodeKind::Compound { children, .. } if children.iter().any(|m| m.appearance.effects.iter().any(closes)));
    matches!(c.kind, NodeKind::Group { .. } | NodeKind::Layer { .. })
        || member_closes
        || c.appearance.effects.iter().any(closes)
        || items.iter().flat_map(|i| i.effects()).any(|e| closes(e) || (items.len() > 1 && reshapes(e)))
}

/// Has `n` a closed subpath, or art that does not follow the rule of this module, for a fill with
/// [`CLOSED_PARTS`] to paint?
pub fn has_closed_part(n: &Node) -> bool {
    match &n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => count_parts(n).1 > 0,
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
            if n.clips() {
                // The fill paints the region that a clip group clips to.
                return n.clipping_path().is_some_and(|c| clips_to_area(c) || has_closed_part(c));
            }
            joins_members(None, n) || children.iter().any(|c| c.visible && has_closed_part(c))
        }
        // The steps, copies and pieces made of members without a closed subpath have none either.
        NodeKind::Blend { .. } | NodeKind::Repeat(_) | NodeKind::Intertwine { .. } => {
            n.children().into_iter().flatten().any(|c| c.visible && has_closed_part(c))
        }
        // The own fills of a group take no shape from these.
        NodeKind::RulerGuide { .. } | NodeKind::Image(_) | NodeKind::SymbolInstance { .. } => false,
        _ => true,
    }
}

/// Is `item` a fill that goes by the closed subpaths of `n`, which has none?
pub fn fills_nothing(n: &Node, item: &AppearanceItem) -> bool {
    fills_only_closed(item) && !has_closed_part(n)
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
        withhold(&mut ap, at.blend || at.symbol || at.clip, held);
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
    if paints {
        close_parts(&mut ap);
    }
    // A blend's keys keep their rows, which the steps pair.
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
        let effects = if paints { vec![part_effect(OPEN_PARTS)] } else { vec![] };
        let open = FillLayer { open: OpenFill::held(painting_fill(&ap), stroked), effects, ..FillLayer::new(Paint::None) };
        ap.insert_item(0, AppearanceItem::Fill(open));
    }
    Some(ap)
}

fn is_leaf(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. })
}

/// What Expand Appearance does with an effect, for [`Document::expandable_with_open_fills_hidden`].
#[derive(Clone, Copy)]
pub struct Bakes {
    /// Is it baked into the paths?
    pub bakes: fn(&Effect) -> bool,
    /// Is it baked into the paths, and can it close an open subpath?
    pub closes: fn(&Effect) -> bool,
    /// Is it baked into the paths, and can it close an open subpath or open a closed one?
    pub parts: fn(&Effect) -> bool,
    /// Does it make an image of the art?
    pub images: fn(&Effect) -> bool,
}

/// The objects under Expand Appearance that draw something only without Don't Fill Open Paths.
#[derive(Clone, Debug, Default)]
pub struct Unseen {
    /// Those that are not in a clipping path.
    pub objects: HashSet<NodeId>,
    /// The clipping paths among them, and the objects in one.
    pub clips: HashSet<NodeId>,
    /// The [`Self::objects`] that expanding would take away or leave without their fills. Expand
    /// Appearance leaves them as they are.
    pub left: HashSet<NodeId>,
    /// Objects that draw the Crop Marks around them alone with the setting on: an image of the art
    /// inside the marks would hold nothing.
    pub bare: HashSet<NodeId>,
}

/// What the effects around an object under Expand Appearance do ([`Bakes`]).
#[derive(Clone, Copy, Default)]
struct Around {
    bakes: bool,
    closes: bool,
    parts: bool,
}

impl Around {
    /// These with the effects of `ap`.
    fn with(self, ap: &Appearance, how: &Bakes) -> Self {
        let any = |is: fn(&Effect) -> bool| ap.effects.iter().any(is);
        Self { bakes: self.bakes || any(how.bakes), closes: self.closes || any(how.closes), parts: self.parts || any(how.parts) }
    }
}

/// [`expandable_form`] of `n`, a path or compound path without a closed subpath: its fills are hidden.
/// `closes`: an effect of `n` or around it can close it.
fn open_form(n: &Node, clip: bool, around: Around, how: &Bakes, unseen: &Unseen) -> Option<Node> {
    let closes = around.with(&n.appearance, how).closes;
    let has = |effects: &[Effect], is: fn(&Effect) -> bool| effects.iter().any(is);
    // The fills that an effect can close the path for.
    let shut = |i: &AppearanceItem| closes || has(i.effects(), how.closes);
    // Effects that would make an image of nothing.
    let blank = if clip { &unseen.clips } else { &unseen.objects }.contains(&n.id);
    let imaged = blank && has(&n.appearance.effects, how.images);
    if !imaged && !n.appearance.items.iter().any(|i| paints_fill(i) && (shut(i) || has(i.effects(), how.images))) {
        return None;
    }
    if blank && !clip && !around.closes {
        // Its own effects make nothing that is drawn: a basic path, which the command leaves as it is,
        // so that it keeps its fill and its effects.
        return Some(Node { appearance: Appearance::basic(Paint::None, Paint::None, 0.0).into(), ..n.clone() });
    }
    let mut ap = (*n.appearance).clone();
    if imaged {
        ap.effects.retain(|e| !(how.images)(e));
    }
    for i in ap.items.iter_mut().filter(|i| paints_fill(i)) {
        let shut = shut(i);
        // The fills of a clipping path shape what it clips to.
        if !shut || clip {
            i.effects_mut().retain(|e| !(how.images)(e));
        }
        if shut && let AppearanceItem::Fill(f) = i {
            if clip {
                f.paint = Paint::None;
            } else {
                *f = FillLayer::new(Paint::None);
            }
        }
    }
    Some(Node { appearance: ap.into(), ..n.clone() })
}

/// [`Document::expandable_with_open_fills_hidden`]; `None` when it is `n` itself. `around`: what the
/// effects of the groups and layers around `n` do. `doc` has the symbols and placed documents.
fn expandable_form(doc: &Document, n: &Node, at: Within, around: Around, how: &Bakes, unseen: &Unseen) -> Option<Node> {
    if !around.bakes && unseen.left.contains(&n.id) {
        return None;
    }
    let made = form_of(doc, n, at, around, how, unseen);
    if !unseen.bare.contains(&n.id) || !n.appearance.effects.iter().any(how.images) {
        return made;
    }
    let mut out = made.unwrap_or_else(|| n.clone());
    out.appearance.effects.retain(|e| !(how.images)(e));
    Some(out)
}

/// `art`, the art of a symbol of `doc`, as Expand Appearance takes it apart where the effects around its
/// instance close no open path: one that stays open keeps its fill, as in
/// [`Document::expandable_with_open_fills_hidden`]. `parts`: those effects can open a closed subpath.
/// The instance gives the art no fill of its own. `None` when the form is `art` itself.
pub fn expandable_symbol_art(doc: &Document, art: &Node, parts: bool, how: &Bakes) -> Option<Node> {
    let around = Around { bakes: true, closes: false, parts };
    expandable_form(doc, art, Within::default(), around, how, &Unseen::default())
}

/// [`expandable_form`] of an object that is not left as it is, with the raster effects of the object
/// itself.
fn form_of(doc: &Document, n: &Node, at: Within, around: Around, how: &Bakes, unseen: &Unseen) -> Option<Node> {
    let inner = around.with(&n.appearance, how);
    match &n.kind {
        NodeKind::Path { guide: true, .. } => None,
        NodeKind::Path { .. } | NodeKind::Compound { .. } => {
            let (open, closed) = count_parts(n);
            // A clipping path with closed subpaths keeps its fill whole.
            if open == 0 || (at.clip && closed > 0) {
                return None;
            }
            if closed == 0 {
                return open_form(n, at.clip, around, how, unseen);
            }
            let items = &n.appearance.items;
            // The fills that an effect can close the open subpaths of, or open the closed ones.
            let mut shut: Vec<bool> = items.iter().map(|i| paints_fill(i) && (inner.parts || i.effects().iter().any(how.parts))).collect();
            if !shut.contains(&true) {
                return None;
            }
            // An image of a path shows every fill as it is drawn. A path with one fill that goes by its
            // closed subpaths is drawn as it is, so the other fills in the image do as well.
            let all = n.appearance.effects.iter().any(how.images);
            for (i, shut) in items.iter().zip(&mut shut) {
                *shut |= paints_fill(i) && (all || i.effects().iter().any(how.images));
            }
            let mut ap = (*n.appearance).clone();
            // An unplaced gradient still runs across the whole path.
            if let Some(b) = n.geometric_bounds() {
                ap.pin_gradients(b);
            }
            for (i, _) in ap.items.iter_mut().zip(shut).filter(|(_, shut)| *shut) {
                i.effects_mut().insert(0, part_effect(CLOSED_PARTS));
            }
            Some(Node { appearance: ap.into(), ..n.clone() })
        }
        _ if joins_members(Some(doc), n) => None,
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
            let clip_at = n.clipping_path_index();
            let form =
                |(i, c): (usize, &Arc<Node>)| expandable_form(doc, c, Within { clip: at.clip || clip_at == Some(i), ..at }, inner, how, unseen);
            let made: Vec<Option<Node>> = children.iter().enumerate().map(form).collect();
            // The fills of the group paint its members as their own effects leave them.
            // A fill that paints none of the members makes an image of nothing, and there is no closed
            // subpath that an effect can open.
            let nothing = !has_closed_part(n);
            let changes = if nothing { how.closes } else { how.parts };
            let changed = (if nothing { inner.closes } else { inner.parts }) || members_close(doc, n, changes);
            let shut = |i: &AppearanceItem| paints_fill(i) && (changed || i.effects().iter().any(changes));
            let imaged = |i: &AppearanceItem| paints_fill(i) && nothing && i.effects().iter().any(how.images);
            let fills = n.appearance.items.iter().any(|i| shut(i) || imaged(i)) && holds_open(doc, n);
            if !fills && made.iter().all(Option::is_none) {
                return None;
            }
            let mut out = n.clone();
            if fills {
                for i in &mut out.appearance.items {
                    let (shut, imaged) = (shut(i), imaged(i));
                    if imaged {
                        i.effects_mut().retain(|e| !(how.images)(e));
                    }
                    if shut {
                        i.effects_mut().insert(0, part_effect(CLOSED_PARTS));
                    }
                }
            }
            for (c, new) in out.children_mut().into_iter().flatten().zip(made) {
                if let Some(new) = new {
                    *c = Arc::new(new);
                }
            }
            Some(out)
        }
        NodeKind::Text(_) | NodeKind::Image(_) | NodeKind::SymbolInstance { .. } => None,
        // The art a live object makes follows the subpaths of the objects in it.
        _ if inner.parts => {
            let mut out = Kept::default().node(doc, n, None, at)?;
            keep_masks(&mut out, n);
            Some(out)
        }
        _ => None,
    }
}

/// Has an object in the group or layer `n` an effect that `closes` accepts?
fn members_close(doc: &Document, n: &Node, closes: fn(&Effect) -> bool) -> bool {
    let mut members = n.children().into_iter().flatten().filter(|c| !joins_members(Some(doc), c));
    members.any(|c| c.appearance.effects.iter().any(closes) || members_close(doc, c, closes))
}

/// Give the objects in `drawn`, which is `n` as it is drawn, the opacity masks they have in `n`.
pub fn keep_masks(drawn: &mut Node, n: &Node) {
    let mask = &n.extras().mask;
    if mask.is_some() && drawn.extras().mask != *mask {
        drawn.extras_mut().mask = mask.clone();
    }
    for (c, n) in drawn.children_mut().into_iter().flatten().zip(n.children().into_iter().flatten()) {
        if !Arc::ptr_eq(c, n) {
            keep_masks(Arc::make_mut(c), n);
        }
    }
}

/// Make `art`, which Expand Appearance made of `form` ([`Document::expandable_with_open_fills_hidden`]
/// of `kept`), art for the document: no fill keeps an [`OpenFill`] or an effect of this module, and an
/// object that keeps its subpaths and appearance, a copy of one too, has the appearance of `kept` again.
/// An object of `unseen` that an effect around it left with nothing that paints is the one in `kept`
/// again, once. Returns whether there is such an object: what is in it can then share ids with `art`.
pub fn settle_expanded(art: &mut Node, kept: &Node, form: &Node, unseen: &Unseen) -> bool {
    type Changed<'a> = HashMap<&'a str, (&'a Node, &'a Node)>;
    fn changed<'a>(kept: &'a Node, form: &'a Node, out: &mut Changed<'a>) {
        if kept.name != form.name
            && let Some(name) = &form.name
        {
            out.insert(name, (kept, form));
        }
        for (k, f) in kept.children().into_iter().flatten().zip(form.children().into_iter().flatten()) {
            changed(k, f, out);
        }
    }
    /// `restored`: the objects of `unseen` that are in the art again.
    fn settle(art: &mut Node, changed: &Changed, unseen: &Unseen, restored: &mut HashSet<NodeId>) {
        if let Some((kept, form)) = art.name.as_deref().and_then(|name| changed.get(name)) {
            art.name.clone_from(&kept.name);
            // An effect of a group around a path can close it and leave its appearance.
            let (parts, own) = (count_parts(art), count_parts(kept));
            let open = own.1 == 0 && parts.1 == 0 && parts.0 > 0;
            let settled = form.appearance == art.appearance && (!is_leaf(kept) || (is_leaf(art) && (open || parts == own)));
            let whole = !matches!(kept.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) && unseen.objects.contains(&kept.id);
            if whole && !(settled && is_leaf(kept)) && paints_nothing(art) && restored.insert(kept.id) {
                *art = Node { id: art.id, ..(*kept).clone() };
                return;
            }
            if settled {
                art.appearance = kept.appearance.clone();
            }
        }
        clear_marks(&mut art.appearance);
        for c in art.children_mut().into_iter().flatten().filter(|c| holds_marks(c) || holds_any(c, changed)) {
            settle(Arc::make_mut(c), changed, unseen, restored);
        }
    }
    fn holds_any(n: &Node, changed: &Changed) -> bool {
        n.name.as_deref().is_some_and(|name| changed.contains_key(name)) || n.children().into_iter().flatten().any(|c| holds_any(c, changed))
    }
    let mut formed = HashMap::new();
    changed(kept, form, &mut formed);
    let mut restored = HashSet::new();
    settle(art, &formed, unseen, &mut restored);
    !restored.is_empty()
}

/// Is `n` a path, or a group or layer of paths, without a fill or stroke that paints?
fn paints_nothing(n: &Node) -> bool {
    let own = n.appearance.items.iter().any(|i| paints_fill(i) || paints_stroke(i));
    let members = |children: &[Arc<Node>]| children.iter().all(|c| paints_nothing(c));
    !own && match &n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => true,
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => members(children),
        _ => false,
    }
}

/// Give each object in `form`, made of `kept`, that has another appearance or is in `unseen` a name
/// that begins with `tag`. The copies an effect makes of the object keep the name, and get other ids.
fn name_changed(kept: &Node, form: &mut Node, unseen: &Unseen, tag: &str, count: &mut usize) {
    fn holds_unseen(n: &Node, unseen: &Unseen) -> bool {
        unseen.objects.contains(&n.id) || n.children().into_iter().flatten().any(|c| holds_unseen(c, unseen))
    }
    if kept.appearance != form.appearance || unseen.objects.contains(&kept.id) {
        *count += 1;
        form.name = Some(format!("{tag}{count}"));
    }
    for (k, f) in kept.children().into_iter().flatten().zip(form.children_mut().into_iter().flatten()) {
        if !Arc::ptr_eq(k, f) || (!unseen.objects.is_empty() && holds_unseen(k, unseen)) {
            name_changed(k, Arc::make_mut(f), unseen, tag, count);
        }
    }
}

/// Make `art`, a blend expanded as it is drawn or an object in it, art for the document, as
/// [`settle_expanded`] does. `kept` is what the blend with the fills its keys have expands to: open
/// paths take their fills from it.
pub fn settle_blend_art(art: &mut Node, kept: Option<&Node>) {
    if let Some(mask) = art.extras().mask.clone() {
        let mask = match kept.and_then(|k| k.extras().mask.clone()) {
            Some(kept) => kept,
            None => {
                let mut mask = mask;
                settle_blend_art(Arc::make_mut(&mut mask.art), None);
                mask
            }
        };
        art.extras_mut().mask = Some(mask);
    }
    if is_leaf(art) {
        let parts = count_parts(art);
        // A key is the object the document has. A step has id 0.
        let same = |k: &&Node| count_parts(k) == parts && (parts.1 == 0 || (art.id == k.id && art.id != NodeId(0)));
        match kept.filter(same) {
            // One that had its random effects settled has an id of its own, and that of `kept` has none.
            Some(k) if art.id == NodeId(0) || k.id == NodeId(0) => {
                // The strokes and effects are those the step draws with.
                let strokes: Vec<AppearanceItem> = art.appearance.items.iter().filter(|i| !i.is_fill()).cloned().collect();
                let mut ap = (*k.appearance).clone();
                if ap.items.iter().filter(|i| !i.is_fill()).count() == strokes.len() {
                    ap.items.iter_mut().filter(|i| !i.is_fill()).zip(strokes).for_each(|(i, stroke)| *i = stroke);
                    ap.effects.clone_from(&art.appearance.effects);
                }
                art.appearance = ap.into();
            }
            Some(k) => art.appearance = k.appearance.clone(),
            None => clear_marks(&mut art.appearance),
        }
        return;
    }
    clear_marks(&mut art.appearance);
    let kept = kept.and_then(Node::children);
    let Some(children) = art.children_mut() else { return };
    let from = kept.map(|kept| paired(children, kept)).unwrap_or_default();
    for (i, c) in children.iter_mut().enumerate() {
        let kept = from.get(i).and_then(|at| kept?.get(*at)).map(Arc::as_ref);
        settle_blend_art(Arc::make_mut(c), kept);
    }
}

/// For each of `drawn`, the objects of an expanded blend, the place in `kept` of the one it takes its
/// fills from. A key is paired with itself. A blend that counts its steps by the colors of its keys can
/// have other steps with the fills the keys keep: those between two keys are spread over them.
fn paired(drawn: &[Arc<Node>], kept: &[Arc<Node>]) -> Vec<usize> {
    let key = |n: &Arc<Node>| n.id != NodeId(0);
    let places: HashMap<NodeId, usize> = kept.iter().enumerate().filter(|(_, n)| key(n)).map(|(i, n)| (n.id, i)).collect();
    let mut out = vec![0; drawn.len()];
    // The steps from `start` on, and the first of `kept` that is not paired yet.
    let (mut start, mut from) = (0, 0);
    let mut spread = |steps: std::ops::Range<usize>, over: std::ops::Range<usize>| {
        let (count, first) = (steps.len(), steps.start);
        for i in steps {
            // Without a step of its own there, the object before it.
            out[i] = if over.is_empty() { over.start.saturating_sub(1) } else { over.start + (i - first) * over.len() / count };
        }
    };
    for (i, n) in drawn.iter().enumerate().filter(|(_, n)| key(n)) {
        let Some(&at) = places.get(&n.id).filter(|at| **at >= from) else { continue };
        spread(start..i, from..at);
        spread(i..i + 1, at..at + 1);
        (start, from) = (i + 1, at + 1);
    }
    spread(start..drawn.len(), from..kept.len().max(from));
    out
}

/// Take from `art`, made of an object as it is drawn, what only the document as it is drawn has: the
/// [`OpenFill`] marks, the subpaths a fill holds ([`FillPart`]), the effects of this module and the
/// rows that hold open subpaths unpainted.
pub fn clear_open_fills(art: &mut Node) {
    clear_marks(&mut art.appearance);
    // A compound path paints with its own appearance.
    if !is_leaf(art) {
        for c in art.children_mut().into_iter().flatten().filter(|c| holds_marks(c)) {
            clear_open_fills(Arc::make_mut(c));
        }
    }
}

/// Has `ap` a fill or stroke that only the document as it is drawn has?
fn is_marked(ap: &Appearance) -> bool {
    let marked = |i: &AppearanceItem| {
        matches!(i, AppearanceItem::Fill(f) if f.open != OpenFill::Kept || f.part.is_some()) || i.effects().iter().any(|e| is_part_effect(&e.id))
    };
    ap.items.iter().any(marked)
}

/// [`is_marked`] of `n` or an object in it.
fn holds_marks(n: &Node) -> bool {
    is_marked(&n.appearance) || n.children().is_some_and(|ch| ch.iter().any(|c| holds_marks(c)))
}

/// [`clear_open_fills`] of one appearance.
fn clear_marks(ap: &mut crate::Shared<Appearance>) {
    if !is_marked(ap) {
        return;
    }
    for i in (0..ap.items.len()).rev() {
        if ap.items[i].effects().iter().any(|e| e.id == OPEN_PARTS) {
            ap.remove_item(i);
        }
    }
    for i in &mut ap.items {
        i.effects_mut().retain(|e| !is_part_effect(&e.id));
        if let AppearanceItem::Fill(f) = i {
            (f.open, f.part) = (OpenFill::Kept, None);
        }
    }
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
            let mut kept = Kept::of(self);
            let mut settle = |n: &mut Arc<Node>, at: Within| {
                if let Some(new) = kept.shared(self, n, at) {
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
    /// ([`Self::with_open_fills_hidden`]). A clipping path given alone is drawn as in its group.
    pub fn with_open_fills_hidden_in<'a>(&self, n: &'a Node) -> Cow<'a, Node> {
        self.drawn_in(n, Within::alone(n))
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
        let made = Kept::of(self).node(self, n, None, at);
        made.map_or(Cow::Borrowed(n), Cow::Owned)
    }

    /// [`Self::with_open_fills_hidden_in`] of an object held in an `Arc`, which stays the same one
    /// while the object does not change.
    pub fn held_with_open_fills_hidden(&self, n: &Arc<Node>) -> Arc<Node> {
        if !self.open_fills_hidden && !self.setup.dont_fill_open_paths {
            return n.clone();
        }
        let made = Kept::of(self).shared(self, n, Within::alone(n));
        made.unwrap_or_else(|| n.clone())
    }

    /// Does Don't Fill Open Paths keep the fills of object `id` from painting its open subpaths? The
    /// members of a compound shape, and of a group or layer with a Pathfinder effect, keep theirs, and
    /// so does a clipping path that has closed subpaths.
    pub fn hides_open_fill_of(&self, id: NodeId) -> bool {
        if !self.open_fills_hidden && !self.setup.dont_fill_open_paths {
            return false;
        }
        let nodes: Vec<&Node> = self.ancestry(id).unwrap_or_default().iter().filter_map(|a| self.node(*a)).collect();
        if nodes.iter().rev().skip(1).any(|n| joins_members(Some(self), n)) {
            return false;
        }
        let clips = nodes.windows(2).any(|w| matches!(w, [n, c] if n.clips_by(c)));
        !clips || nodes.iter().find(|n| is_leaf(n)).is_none_or(|leaf| count_parts(leaf).1 == 0)
    }

    /// Path or compound path `l` of this document with the fills it draws with: `l` itself when Don't
    /// Fill Open Paths takes none. Its opacity mask stays as the document has it.
    pub fn leaf_with_open_fills_hidden<'a>(&self, l: &'a Node) -> Cow<'a, Node> {
        if self.open_fills_hidden || !self.setup.dont_fill_open_paths || count_parts(l).0 == 0 || !self.hides_open_fill_of(l.id) {
            return Cow::Borrowed(l);
        }
        leaf_appearance(l, Within::alone(l)).map_or(Cow::Borrowed(l), |ap| Cow::Owned(Node { appearance: ap.into(), ..l.clone() }))
    }

    /// Object `n` of this document as Expand Appearance takes it apart, so that the art it makes shows
    /// what is drawn: `n` itself when Don't Fill Open Paths changes nothing. An open path whose shape
    /// stays open keeps its fill, since the setting hides the fill of the art too. Where an effect can
    /// close an open path, each fill that the effect reaches goes without the open path. `clip`: `n` is
    /// a clipping path or part of one. Before expanding the form, name its objects
    /// ([`Self::name_expandable`]), and give the art to [`settle_expanded`].
    pub fn expandable_with_open_fills_hidden<'a>(&self, n: &'a Node, clip: bool, bakes: &Bakes, unseen: &Unseen) -> Cow<'a, Node> {
        if self.open_fills_hidden || !self.hides_open_fill_of(n.id) {
            return Cow::Borrowed(n);
        }
        let at = Within { clip, ..Within::default() };
        expandable_form(self, n, at, Around::default(), bakes, unseen).map_or(Cow::Borrowed(n), Cow::Owned)
    }

    /// Name the objects of `form` ([`Self::expandable_with_open_fills_hidden`] of `kept`) that
    /// [`settle_expanded`] looks for. No object in `kept` or in the art of a symbol has such a name.
    pub fn name_expandable(&self, kept: &Node, form: &mut Node, unseen: &Unseen) {
        let mut tag = String::from("\0open fills ");
        let taken = |tag: &str| {
            let mut taken = false;
            let mut look = |n: &Node| taken |= n.name.as_deref().is_some_and(|name| name.starts_with(tag));
            kept.walk(&mut look);
            self.symbols.iter().for_each(|s| s.art.walk(&mut look));
            taken
        };
        while taken(&tag) {
            tag.insert(0, '\0');
        }
        name_changed(kept, form, unseen, &tag, &mut 0);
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
    use crate::Symbol;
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

    /// A step of a blend takes its fill from the stored blend and keeps the effects it is drawn with,
    /// also when it has an id of its own already.
    #[test]
    fn a_step_with_an_id_keeps_the_effects_it_is_drawn_with() {
        let effect = |random: bool| Effect { id: "distort.transform".into(), params: serde_json::json!({"random": random}), visible: true };
        for id in [0, 30] {
            let mut stored = path(0, &[false], stroked());
            stored.appearance.effects = vec![effect(true)];
            let mut step = path(id, &[false], Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0));
            step.appearance.effects = vec![effect(false)];
            settle_blend_art(&mut step, Some(&stored));
            assert_eq!(step.appearance.effects, [effect(false)], "id {id}");
            assert!(step.appearance.items.iter().any(paints_fill), "id {id}");
        }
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

    fn effect(id: &str) -> Effect {
        Effect { id: id.into(), params: serde_json::Value::Null, visible: true }
    }

    fn ids(list: &[Effect]) -> Vec<&str> {
        list.iter().map(|e| e.id.as_str()).collect()
    }

    /// The effects of the object also reshape its strokes and move its shadow, in the order it has them.
    #[test]
    fn the_effects_of_a_path_of_open_and_closed_subpaths_stay_where_they_are() {
        let own = ["distort.transform", "path.offsetPath", "stylize.dropShadow", "distort.roughen"];
        let mut look = filled();
        look.effects = own.map(effect).to_vec();
        for i in &mut look.items {
            i.effects_mut().push(effect("distort.twist"));
        }
        let d = doc(vec![path(10, &[false, true], look)]);
        let drawn = d.with_open_fills_hidden();
        let ap = &drawn.node(NodeId(10)).unwrap().appearance;
        assert_eq!(ids(&ap.effects), own);
        let rows: Vec<_> = ap.items.iter().map(|i| ids(i.effects())).collect();
        assert_eq!(rows, [vec![OPEN_PARTS], vec![CLOSED_PARTS, "distort.twist"], vec!["distort.twist"]], "the fills, then the stroke");
    }

    /// Art that goes into the document holds no subpaths for its fills, which an edit would leave behind.
    #[test]
    fn a_fill_that_goes_into_the_document_holds_no_subpaths() {
        let mut art = path(10, &[true], filled());
        for i in &mut art.appearance.items {
            if let AppearanceItem::Fill(f) = i {
                f.part = Some(Arc::new(FillPart { path: PathData::single(triangle(0.0, true)), ..Default::default() }));
            }
        }
        assert!(has_part_paths(&art.appearance));
        let mut group = Node::group(NodeId(11), vec![Arc::new(art)]);
        clear_open_fills(&mut group);
        group.walk(&mut |n| assert!(!has_part_paths(&n.appearance)));
    }

    /// Its fills shape what a clipping path clips to, so each keeps its effects.
    #[test]
    fn the_fills_of_an_open_clipping_path_keep_their_effects() {
        let mut look = filled();
        look.items.insert(1, look.items[0].clone());
        for (i, id) in look.items.iter_mut().zip(["path.offsetPath", "distort.transform"]) {
            i.effects_mut().push(effect(id));
        }
        let mut g = Node::group(NodeId(10), vec![Arc::new(path(11, &[false], look)), Arc::new(path(12, &[true], filled()))]);
        if let NodeKind::Group { clip, .. } = &mut g.kind {
            *clip = true;
        }
        let d = doc(vec![g]);
        let drawn = d.with_open_fills_hidden();
        assert_eq!(fills(&drawn, 11), (0, vec![OpenFill::Withheld; 2]));
        let ap = &drawn.node(NodeId(11)).unwrap().appearance;
        let rows: Vec<_> = ap.items.iter().filter(|i| i.is_fill()).map(|i| ids(i.effects())).collect();
        assert_eq!(rows, [["path.offsetPath"], ["distort.transform"]]);
    }

    #[test]
    fn the_fill_of_a_clip_group_goes_by_its_clipping_path() {
        let effect = |id: &str| Effect { id: id.into(), params: serde_json::Value::Null, visible: true };
        // A compound path of `subpaths` goes by them, as a path does.
        let compound = |subpaths: &[bool]| {
            let children = subpaths.iter().enumerate().map(|(i, c)| Arc::new(path(20 + i as u64, &[*c], Appearance::default()))).collect();
            Node::new(NodeId(11), NodeKind::Compound { children, rule: FillRule::EvenOdd })
        };
        let one = |closed: bool, own: Option<&str>| {
            let mut n = path(11, &[closed], Appearance::default());
            n.appearance.effects.extend(own.map(effect));
            n
        };
        // `id` on the stroke, which is the only item without `both`.
        let on_stroke = |id: &str, both: bool| {
            let mut look = stroked();
            look.items.retain(|i| both || !i.is_fill());
            look.items.iter_mut().filter(|i| !i.is_fill()).for_each(|i| i.effects_mut().push(effect(id)));
            path(11, &[false], look)
        };
        let mut offset_member = compound(&[false, false]);
        if let Some(first) = offset_member.children_mut().and_then(|members| members.first_mut()) {
            Arc::make_mut(first).appearance.effects.push(effect("path.offsetPath"));
        }
        let cases = [
            ("an open path", one(false, None), true),
            ("a closed path", one(true, None), false),
            ("an open path that an effect closes", one(false, Some("path.offsetPath")), false),
            ("an open path cut into dashes", one(false, Some("addon.path.dashes")), true),
            ("an open path split at its anchors", one(false, Some("addon.path.split")), true),
            ("a closed path cut into dashes", one(true, Some("addon.path.dashes")), false),
            ("a stroke cut into dashes", on_stroke("addon.path.dashes", false), true),
            ("a stroke that an effect closes", on_stroke("path.offsetPath", false), false),
            ("the united pieces of a fill and a dashed stroke", on_stroke("addon.path.dashes", true), false),
            ("the united pieces of a fill and a roughened stroke", on_stroke("distort.roughen", true), false),
            ("open paths in a compound path", compound(&[false, false]), true),
            ("open and closed paths in a compound path", compound(&[false, true]), false),
            ("an open path that an effect closes in a compound path", offset_member, false),
        ];
        for (what, clip, nothing) in cases {
            let mut g = Node::group(NodeId(10), vec![Arc::new(clip), Arc::new(path(12, &[true], filled()))]);
            if let NodeKind::Group { clip, .. } = &mut g.kind {
                *clip = true;
            }
            let mut ap = filled();
            close_parts(&mut ap);
            assert!(ap.items.iter().any(fills_only_closed));
            let paints_nothing = ap.items.iter().filter(|i| fills_only_closed(i)).all(|i| fills_nothing(&g, i));
            assert_eq!(paints_nothing, nothing, "{what}");
        }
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

    fn hidden_effect(id: &str) -> Effect {
        Effect { visible: false, ..effect(id) }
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
                assert_eq!(drawn_members(&kind, &[effect(id)]), plain, "{what} with {id}");
            }
            // The faces that a 3D effect builds from a clip group stay apart.
            if matches!(kind, NodeKind::Group { .. }) {
                let solid = [effect("threeD.extrude"), effect("pathfinder.add")];
                assert_eq!(drawn_members(&kind, &solid), plain, "{what} with a 3D effect too");
            }
            // The fill of a group around it paints the closed subpaths alone.
            let mut inner = Node::new(NodeId(10), kind);
            inner.appearance.effects = vec![effect("pathfinder.add")];
            let mut g = Node::group(NodeId(20), vec![Arc::new(inner)]);
            g.appearance = filled().into();
            assert!(fills_closed_parts(&doc(vec![]).with_open_fills_hidden_in(&g).appearance), "{what} in a group with a fill");
        }
    }

    #[test]
    fn a_pathfinder_effect_joins_the_members_of_groups_layers_and_solids() {
        let (add, extrude) = (effect("pathfinder.add"), effect("threeD.extrude"));
        let mut layer = Node::layer(NodeId(10), "Layer", crate::LayerColor::Preset(0));
        layer.children_mut().unwrap().extend(closed_and_open());
        let group = NodeKind::Group { children: closed_and_open(), clip: false };
        let blend = NodeKind::Blend { children: closed_and_open(), spec: Default::default() };
        // Whether the Pathfinder effect joins something only when a 3D effect gives the object faces.
        let repeat = NodeKind::Repeat(crate::RepeatSpec::grid(closed_and_open(), 2.0, 2.0));
        let kinds = [
            ("group", group, false),
            ("layer", layer.kind, false),
            ("blend", blend, true),
            ("envelope", envelope(), true),
            ("repeat", repeat, true),
            ("Intertwine group", NodeKind::Intertwine { children: closed_and_open() }, true),
        ];
        for (what, kind, solid) in kinds {
            let open_keeps = |effects: &[Effect]| {
                let members = drawn_members(&kind, effects);
                assert_eq!(members.len(), 2, "{what}");
                keeps_fill(&members[1])
            };
            assert!(open_keeps(&[extrude.clone(), add.clone()]), "{what}: with a 3D effect");
            assert_eq!(open_keeps(std::slice::from_ref(&add)), !solid, "{what}: alone");
            assert_eq!(open_keeps(&[hidden_effect("threeD.extrude"), add.clone()]), !solid, "{what}: with a hidden 3D effect");
            assert!(!open_keeps(&[extrude.clone(), hidden_effect("pathfinder.add")]), "{what}: hidden");
            assert!(!open_keeps(&[extrude.clone(), effect("pathfinder.trap")]), "{what}: Trap");
        }
        let mut shape = Node::group(NodeId(10), closed_and_open());
        shape.extras_mut().compound_shape = true;
        let drawn = doc(vec![]).with_open_fills_hidden_in(&shape).into_owned();
        assert!(keeps_fill(&drawn.children().unwrap()[1]), "a compound shape");
    }

    /// A 3D effect builds nothing from a live object that shows an image, so its Pathfinder effect
    /// joins nothing and the open path loses its fill. Hidden images and plain images outside the
    /// clipping box are left out. An image's own effects can move it into the clip. A group is
    /// joined whatever it shows.
    #[test]
    fn a_live_object_that_shows_an_image_has_no_faces_to_join() {
        let image = |visible: bool| {
            let pixels = crate::ImageObject {
                key: "k".into(),
                width: 2,
                height: 2,
                xf: Affine::IDENTITY,
                link: None,
                placement: Default::default(),
                pixels: None,
            };
            let mut n = Node::new(NodeId(13), NodeKind::Image(Box::new(pixels)));
            n.visible = visible;
            Arc::new(n)
        };
        let holding = |member: Arc<Node>| {
            let mut members = closed_and_open();
            members.push(member);
            members
        };
        // In a group, clipped by a triangle at `clip`.
        let in_group = |clip: Option<f64>, member| {
            let area = clip.map(|x| Arc::new(Node::path(NodeId(15), PathData::new(vec![triangle(x, true)]), filled())));
            let children = area.into_iter().chain([member]).collect();
            Arc::new(Node::new(NodeId(14), NodeKind::Group { children, clip: clip.is_some() }))
        };
        let plain = image(true);
        let mut moving = plain.clone();
        let mut transform = effect("distort.transform");
        transform.params = serde_json::json!({"moveH": 40.0});
        Arc::make_mut(&mut moving).appearance.effects.push(transform.clone());
        let mut inner_path = Node::path(NodeId(17), PathData::new(vec![triangle(0.0, true)]), filled());
        inner_path.appearance.effects.push(transform);
        let inner = Arc::new(Node::new(NodeId(16), NodeKind::Group { children: vec![Arc::new(inner_path), plain.clone()], clip: true }));
        let empty_path = Arc::new(Node::path(NodeId(19), PathData::default(), filled()));
        let in_empty = Arc::new(Node::new(NodeId(18), NodeKind::Group { children: vec![empty_path, plain.clone()], clip: true }));
        let effects = [effect("threeD.extrude"), effect("pathfinder.add")];
        for (what, member, joined) in [
            ("an image in an empty clipping path", in_empty, true),
            ("an image", plain.clone(), false),
            ("an image in a group", in_group(None, plain.clone()), false),
            ("an image in its clipping path", in_group(Some(0.0), plain.clone()), false),
            ("an image outside its clipping path", in_group(Some(40.0), plain), true),
            ("an image moved into its clip by Transform", in_group(Some(40.0), moving), false),
            ("an image outside the outer clip with a visible effect on the inner clipping path", in_group(Some(40.0), inner), true),
            ("a hidden image", image(false), true),
        ] {
            let kinds = [
                ("blend", NodeKind::Blend { children: holding(member.clone()), spec: Default::default() }, joined),
                ("repeat", NodeKind::Repeat(crate::RepeatSpec::grid(holding(member.clone()), 2.0, 2.0)), joined),
                ("Intertwine group", NodeKind::Intertwine { children: holding(member.clone()) }, joined),
                ("group", NodeKind::Group { children: holding(member), clip: false }, true),
            ];
            for (object, kind, joined) in kinds {
                assert_eq!(keeps_fill(&drawn_members(&kind, &effects)[1]), joined, "{object} with {what}");
            }
        }
    }

    fn picture(id: u64) -> Node {
        let pixels = crate::ImageObject {
            key: "k".into(),
            width: 2,
            height: 2,
            xf: Affine::IDENTITY,
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        Node::new(NodeId(id), NodeKind::Image(Box::new(pixels)))
    }

    fn instance(id: u64, symbol: &str, xf: Affine) -> Node {
        Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf })
    }

    /// A clip group of `art` under a triangle at `x`.
    fn clipped(id: u64, x: f64, art: Node) -> Node {
        let area = Node::path(NodeId(id + 1), PathData::new(vec![triangle(x, true)]), filled());
        Node::new(NodeId(id), NodeKind::Group { children: vec![Arc::new(area), Arc::new(art)], clip: true })
    }

    fn with_symbols(mut d: Document, symbols: Vec<(&str, Node)>) -> Document {
        d.symbols.extend(symbols.into_iter().map(|(name, art)| Symbol { dynamic: false, name: name.into(), art: Arc::new(art) }));
        d
    }

    /// An image in a live object is stored at 0..2. It shows where a copy, a step or the envelope's shape lies
    /// in the clip, and not past all that the object draws.
    #[test]
    fn an_image_in_a_live_object_shows_where_the_object_draws_it() {
        let mut repeat = crate::RepeatSpec::grid(vec![Arc::new(picture(40))], 20.0, 20.0);
        let crate::RepeatKind::Grid { rows, cols, .. } = &mut repeat.kind else { panic!("expected a grid") };
        (*rows, *cols) = (1, 3);
        let mut last = picture(41);
        last.transform(Affine::translate((100.0, 0.0)), true);
        let blend = NodeKind::Blend { children: vec![Arc::new(picture(40)), Arc::new(last)], spec: Default::default() };
        let shape = craft_geom::shapes::rectangle(craft_geom::Rect::new(50.0, 0.0, 100.0, 50.0));
        let envelope = NodeKind::Envelope {
            content: vec![Arc::new(picture(40))],
            kind: Box::new(crate::EnvelopeKind::top_object(shape)),
            fidelity: 50.0,
            editing: false,
            options: crate::live::EnvelopeOptions::default(),
            frame: Box::new(Affine::IDENTITY),
        };
        let d = Document::new(200.0, 200.0);
        for (what, kind, x, shows) in [
            ("the last copy of a Repeat", NodeKind::Repeat(repeat.clone()), 44.0, true),
            ("past a Repeat", NodeKind::Repeat(repeat), 100.0, false),
            ("a step of a blend", blend.clone(), 45.0, true),
            ("past a blend", blend, 200.0, false),
            ("an envelope", envelope.clone(), 60.0, true),
            ("past an envelope", envelope, 200.0, false),
        ] {
            let art = clipped(50, x, Node::new(NodeId(42), kind));
            assert_eq!(art.shows_image_in(Some(&d)).shows, shows, "{what}");
        }
    }

    /// A Repeat is measured without the steps that a blend in it moves along a spine, and an envelope by its
    /// surface, past which it draws content outside the box that it maps from. An image in such an object, or
    /// under a clipping path of one, shows in a clip that meets only what is drawn past the box. In an object
    /// that draws inside its box it does not show there.
    #[test]
    fn an_image_shows_where_a_live_object_draws_past_its_measured_box() {
        // Two keys on the ends of a spine that goes to x = 200 and back, with one step at its far point.
        let blend = |key: &Node, on_spine: bool| {
            let ends = [Point::new(1.0, 1.0), Point::new(200.0, 1.0), Point::new(1.0, 1.0)];
            let spine = on_spine.then(|| PathData::single(SubPath::polyline(&ends, false)));
            let spec = crate::BlendSpec { spine, spacing: crate::BlendSpacing::Steps(1), ..Default::default() };
            let drawn = crate::blend::blend_expand(&[Arc::new(key.clone()), Arc::new(key.clone())], &spec);
            let end = drawn.iter().filter_map(Node::geometric_bounds).map(|b| b.x1).fold(0.0, f64::max);
            assert_eq!(end > 200.5, on_spine, "the step ends at {end}");
            Node::new(NodeId(41), NodeKind::Blend { children: vec![Arc::new(key.clone()), Arc::new(key.clone())], spec: Box::new(spec) })
        };
        let repeat = |art: Node| {
            let mut one = crate::RepeatSpec::grid(vec![Arc::new(art)], 20.0, 20.0);
            let crate::RepeatKind::Grid { rows, cols, .. } = &mut one.kind else { panic!("expected a grid") };
            (*rows, *cols) = (1, 1);
            Node::new(NodeId(42), NodeKind::Repeat(one))
        };
        // The envelope puts the left half of its content on its surface, which ends at x = 200, when half the
        // width of the content is taken from the box that it maps from, and the right half past it.
        let d = Document::new(400.0, 400.0);
        let envelope = |art: Node, right: f64| {
            let shape = craft_geom::shapes::rectangle(craft_geom::Rect::new(100.0, 0.0, 200.0, 50.0));
            let options = crate::live::EnvelopeOptions { bounds_shift: [0.0, 0.0, 0.0, right], ..Default::default() };
            let kind = NodeKind::Envelope {
                content: vec![Arc::new(art)],
                kind: Box::new(crate::EnvelopeKind::top_object(shape)),
                fidelity: 50.0,
                editing: false,
                options,
                frame: Box::new(Affine::IDENTITY),
            };
            let n = Node::new(NodeId(43), kind);
            let end = n.reach_bounds_with(&d.symbol_boxes()).unwrap().x1;
            assert_eq!(end > 250.0, right < 0.0, "the envelope draws to {end}");
            n
        };
        // A clip group of an image at `x` under the clipping path `area`.
        let under_at = |area: Node, x: f64| {
            let mut image = picture(44);
            image.transform(Affine::translate((x, 0.0)), true);
            Node::new(NodeId(45), NodeKind::Group { children: vec![Arc::new(area), Arc::new(image)], clip: true })
        };
        // The clip begins at 200.5, and the image lies in it.
        let under = |area: Node| under_at(area, 201.5);
        let shape = Node::path(NodeId(40), PathData::new(vec![triangle(0.0, true)]), filled());
        // The envelope draws to x = 300. Without a document it has no box past its surface.
        for (x, shows) in [(250.0, true), (320.0, false)] {
            let direct = clipped(50, x, envelope(picture(40), -0.5));
            let as_path = clipped(50, x, under_at(envelope(shape.clone(), -0.5), x + 1.0));
            for (what, art) in [("an envelope", direct), ("a clipping path of an envelope", as_path)] {
                assert_eq!(art.shows_image_in(Some(&d)).shows, shows, "{what} at {x}");
                assert!(art.shows_image_in(None).shows, "{what} at {x} without a document");
            }
        }
        for visible in [true, false] {
            let beside = Node { visible, ..blend(&picture(40), true) };
            let art = repeat(Node::group(NodeId(46), vec![Arc::new(picture(44)), Arc::new(beside)]));
            assert_eq!(clipped(50, 200.5, art).shows_image_in(Some(&d)).shows, visible, "a blend in a Repeat, visible: {visible}");
        }
        // The last envelope maps from a box that is wider than its content.
        for (past, right) in [(true, -0.5), (false, 0.0), (false, 1.0)] {
            for (what, art) in [
                ("a blend in a Repeat", repeat(blend(&picture(40), past))),
                ("a blend in a group in a Repeat", repeat(Node::group(NodeId(46), vec![Arc::new(blend(&picture(40), past))]))),
                ("an envelope", envelope(picture(40), right)),
                ("an envelope in a Repeat", repeat(envelope(picture(40), right))),
                ("a clipping path of a blend in a Repeat", under(repeat(blend(&shape, past)))),
                ("a clipping path of an envelope", under(envelope(shape.clone(), right))),
            ] {
                let bounds = art.clipping_path().map_or_else(|| art.geometric_bounds(), |path| path.geometric_bounds());
                assert!(bounds.is_some_and(|b| b.x1 <= 200.0 + 1e-6), "{what}: {bounds:?}");
                assert_eq!(clipped(50, 200.5, art).shows_image_in(Some(&d)).shows, past, "{what}, drawn past its box: {past}");
            }
        }
    }

    /// The step halfway between two long images that are turned to either side of it reaches past both of them. An
    /// image in a live object around such a blend shows in a clip that meets only the step. Between images that
    /// are turned alike no step is there.
    #[test]
    fn an_image_shows_where_a_step_between_turned_images_reaches_past_them() {
        let d = Document::new(400.0, 400.0);
        // An image 300 long that starts at the origin.
        let turned = |degrees: f64| {
            let mut image = picture(40);
            image.transform(craft_geom::rotate_deg(degrees) * Affine::scale_non_uniform(150.0, 1.0), true);
            Arc::new(image)
        };
        for (first, past) in [(-60.0, true), (60.0, false)] {
            let spec = crate::BlendSpec { spacing: crate::BlendSpacing::Steps(1), ..Default::default() };
            let keys = vec![turned(first), turned(60.0)];
            let drawn = crate::blend::blend_expand(&keys, &spec);
            let end = drawn.iter().filter_map(Node::geometric_bounds).map(|b| b.x1).fold(0.0, f64::max);
            assert_eq!(end > 290.0, past, "the blend ends at {end}");
            let blend = Node::new(NodeId(41), NodeKind::Blend { children: keys, spec: Box::new(spec) });
            let mut bent = envelope();
            let NodeKind::Envelope { content, kind, .. } = &mut bent else { panic!("expected an envelope") };
            *content = vec![Arc::new(blend.clone())];
            **kind = crate::EnvelopeKind::top_object(craft_geom::shapes::rectangle(craft_geom::Rect::new(100.0, 0.0, 200.0, 50.0)));
            let repeat = |art: Node| {
                let mut one = crate::RepeatSpec::grid(vec![Arc::new(art)], 20.0, 20.0);
                let crate::RepeatKind::Grid { rows, cols, .. } = &mut one.kind else { panic!("expected a grid") };
                (*rows, *cols) = (1, 1);
                Node::new(NodeId(42), NodeKind::Repeat(one))
            };
            for (what, art) in [
                ("a Repeat", repeat(blend.clone())),
                ("a group in a Repeat", repeat(Node::group(NodeId(46), vec![Arc::new(blend)]))),
                ("an envelope", Node::new(NodeId(43), bent)),
            ] {
                let bounds = art.geometric_bounds();
                assert!(bounds.is_some_and(|b| b.x1 <= 200.0 + 1e-6), "{what}: {bounds:?}");
                assert_eq!(clipped(50, 200.5, art).shows_image_in(Some(&d)).shows, past, "{what}, drawn past its box: {past}");
            }
        }
    }

    /// Effects can move the region of a clipping path in a live object past the box of that object, and the
    /// letters of type can lie past theirs. An image under such a path counts as shown in a clip beside the box,
    /// and not in two clips that do not meet. Under a path without visible effects it does not show there.
    #[test]
    fn an_image_under_a_clipping_path_with_effects_shows_past_the_box_of_a_live_object() {
        let plain = Node::path(NodeId(41), PathData::new(vec![triangle(0.0, true)]), filled());
        let mut transform = effect("distort.transform");
        transform.params = serde_json::json!({"moveH": 200.0});
        let mut moved = plain.clone();
        moved.appearance.effects.push(transform.clone());
        let mut moved_fill = plain.clone();
        moved_fill.appearance.items[0].effects_mut().push(transform.clone());
        let mut hidden_effect = plain.clone();
        hidden_effect.appearance.effects.push(Effect { visible: false, ..transform });
        let type_path = NodeKind::Text(Box::new(crate::TextObject::point(Point::ZERO, "Hi", crate::CharStyle::default())));
        let in_group = Node::new(NodeId(39), NodeKind::Group { children: vec![Arc::new(moved.clone())], clip: false });
        let d = Document::new(300.0, 300.0);
        // A Repeat of an image beside a clip group. The image alone does not show past the Repeat.
        for (what, visible, art, shows) in [
            ("a clip group of an image", true, picture(40), true),
            ("a hidden clip group of an image", false, picture(40), false),
            ("a clip group of a path", true, plain.clone(), false),
        ] {
            let children = vec![Arc::new(moved.clone()), Arc::new(art)];
            let group = Node { visible, ..Node::new(NodeId(43), NodeKind::Group { children, clip: true }) };
            let repeat = crate::RepeatSpec::grid(vec![Arc::new(picture(44)), Arc::new(group)], 20.0, 20.0);
            let beside = clipped(50, 200.0, Node::new(NodeId(42), NodeKind::Repeat(repeat)));
            assert_eq!(beside.shows_image_in(Some(&d)).shows, shows, "an image beside {what}");
        }
        for (what, path, shows) in [
            ("a path", plain, false),
            ("a path with a hidden effect", hidden_effect, false),
            ("a path with an effect", moved, true),
            ("a path with an effect on its fill", moved_fill, true),
            ("a group of a path with an effect", in_group, true),
            ("type", Node::new(NodeId(41), type_path), true),
        ] {
            let member = Arc::new(Node::new(NodeId(43), NodeKind::Group { children: vec![Arc::new(path), Arc::new(picture(40))], clip: true }));
            let mut bent = envelope();
            let NodeKind::Envelope { content, .. } = &mut bent else { panic!("expected an envelope") };
            *content = vec![member.clone()];
            let mut repeat = crate::RepeatSpec::grid(vec![member.clone()], 20.0, 20.0);
            let crate::RepeatKind::Grid { rows, cols, .. } = &mut repeat.kind else { panic!("expected a grid") };
            (*rows, *cols) = (1, 2);
            for (object, kind) in [
                ("a Repeat", NodeKind::Repeat(repeat)),
                ("a blend", NodeKind::Blend { children: vec![member.clone(), member], spec: Default::default() }),
                ("an envelope", bent),
            ] {
                let object_node = Node::new(NodeId(42), kind);
                let bounds = object_node.geometric_bounds();
                assert!(bounds.is_some_and(|b| b.x1 < 200.0), "{object} with {what}: {bounds:?}");
                let beside = clipped(50, 200.0, object_node);
                assert_eq!(beside.shows_image_in(Some(&d)).shows, shows, "{object} with {what}");
                assert!(!clipped(60, 100.0, beside).shows_image_in(Some(&d)).shows, "{object} with {what} in two clips that do not meet");
            }
        }
    }

    /// A Grid Repeat that is flipped lays its copies out to the right again, past the flipped box of the
    /// Grid. An image in such a copy shows, and none shows past those copies or past a Grid that only moves.
    #[test]
    fn an_image_shows_in_the_copies_that_a_flipped_repeat_lays_out_again() {
        // Copies at 0..2, 22..24 and 44..46.
        let mut row = crate::RepeatSpec::grid(vec![Arc::new(picture(40))], 20.0, 20.0);
        let crate::RepeatKind::Grid { rows, cols, .. } = &mut row.kind else { panic!("expected a grid") };
        (*rows, *cols) = (1, 3);
        let row = Node::new(NodeId(41), NodeKind::Repeat(row));
        // The flipped copies are at 198..200, 220..222 and 242..244, and the flipped box ends at 200.
        let flip = Affine::new([-1.0, 0.0, 0.0, 1.0, 200.0, 0.0]);
        let mirror = crate::RepeatSpec {
            kind: crate::RepeatKind::Mirror { angle: 90.0, center: Point::new(100.0, 0.0) },
            source: vec![Arc::new(row.clone())],
        };
        let mirror = Node::new(NodeId(42), NodeKind::Repeat(mirror));
        assert!(mirror.geometric_bounds().is_some_and(|b| b.x1 < 201.0), "{:?}", mirror.geometric_bounds());
        let mut moving = crate::RepeatSpec::grid(vec![Arc::new(row.clone())], 20.0, 20.0);
        let crate::RepeatKind::Grid { rows, cols, .. } = &mut moving.kind else { panic!("expected a grid") };
        (*rows, *cols) = (1, 2);
        let moving = Node::new(NodeId(42), NodeKind::Repeat(moving));
        let envelope = NodeKind::Envelope {
            content: vec![Arc::new(mirror.clone())],
            kind: Box::new(crate::EnvelopeKind::top_object(craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 200.0, 50.0)))),
            fidelity: 50.0,
            editing: false,
            options: crate::live::EnvelopeOptions::default(),
            frame: Box::new(Affine::IDENTITY),
        };
        let envelope = Node::new(NodeId(42), envelope);
        let d = with_symbols(Document::new(300.0, 300.0), vec![("Row", row)]);
        for (x, art, shows) in [(241.0, &mirror, true), (241.0, &moving, false)] {
            assert_eq!(clipped(50, x, art.clone()).shows_image_in(None).shows, shows, "without a document: {:?}", art.kind);
        }
        for (what, art, x, shows) in [
            ("an envelope of a flipped copy", envelope.clone(), 241.0, true),
            ("an envelope of a flipped copy in two clips that do not meet", clipped(60, 100.0, envelope), 241.0, false),
            ("a flipped copy", mirror.clone(), 241.0, true),
            ("past a flipped copy", mirror.clone(), 280.0, false),
            ("past a copy that moves", moving, 241.0, false),
            ("a flipped instance", instance(42, "Row", flip), 241.0, true),
            ("past a flipped instance", instance(42, "Row", flip), 280.0, false),
            ("past an instance that moves", instance(42, "Row", Affine::translate((100.0, 0.0))), 241.0, false),
        ] {
            assert_eq!(clipped(50, x, art).shows_image_in(Some(&d)).shows, shows, "{what}");
        }
    }

    /// An image in a symbol does not show in two clips that do not meet, wherever its instance places it: in a
    /// live object, by 9-slice guides or in perspective. An instance with effects and a missing symbol count
    /// there too, because the 3D effects refuse both. In one clip over the image all of them count.
    #[test]
    fn an_image_in_a_symbol_does_not_show_in_clips_that_do_not_meet() {
        let photo = || instance(40, "Photo", Affine::IDENTITY);
        let repeat = |art: Node| Node::new(NodeId(42), NodeKind::Repeat(crate::RepeatSpec::grid(vec![Arc::new(art)], 20.0, 20.0)));
        let blend = NodeKind::Blend { children: vec![Arc::new(photo()), Arc::new(photo())], spec: Default::default() };
        let mut bent = envelope();
        let NodeKind::Envelope { content, .. } = &mut bent else { panic!("expected an envelope") };
        *content = vec![Arc::new(photo())];
        let mut projected = photo();
        let projection = Some([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.001, 0.0, 1.0]);
        projected.extras_mut().perspective = Some(Box::new(crate::PerspectiveAttachment { projection, ..Default::default() }));
        assert!(projected.projection().is_some());
        let mut with_effect = photo();
        with_effect.appearance.effects.push(effect("distort.transform"));
        let mut d = with_symbols(Document::new(100.0, 100.0), vec![("Photo", picture(30)), ("Sliced", picture(31))]);
        d.set_symbol_nine_slice("Sliced", Some(crate::SymbolNineSlice::default()));
        assert!(d.symbol_nine_slice("Sliced").is_some());
        for (what, art, shows) in [
            ("a Repeat of an instance", repeat(photo()), false),
            ("a blend of instances", Node::new(NodeId(42), blend), false),
            ("an envelope of an instance", Node::new(NodeId(42), bent), false),
            ("an instance with 9-slice guides", instance(40, "Sliced", Affine::IDENTITY), false),
            ("an instance in perspective", projected, false),
            ("an instance with an effect", with_effect, true),
            ("a Repeat of a missing symbol", repeat(instance(40, "Gone", Affine::IDENTITY)), true),
        ] {
            let inner = clipped(50, 0.0, art);
            assert!(inner.shows_image_in(Some(&d)).shows, "{what} in one clip");
            assert_eq!(clipped(60, 20.0, inner).shows_image_in(Some(&d)).shows, shows, "{what} in two clips that do not meet");
        }
    }

    /// A live clipping path can draw past its own box, as a flipped Repeat does with the copies that it lays out
    /// again, and a blend with a step at the far end of its spine. An image that an outer clip shows there counts.
    /// Past all that the path draws none does, also where the keys of a blend have pulled its spine away.
    #[test]
    fn an_image_shows_where_a_live_clipping_path_draws_past_its_box() {
        // Copies at 0..10, 30..40 and 60..70.
        let triangle_at_0 = Node::path(NodeId(40), PathData::new(vec![triangle(0.0, true)]), filled());
        let mut row = crate::RepeatSpec::grid(vec![Arc::new(triangle_at_0.clone())], 20.0, 20.0);
        let crate::RepeatKind::Grid { rows, cols, .. } = &mut row.kind else { panic!("expected a grid") };
        (*rows, *cols) = (1, 3);
        let row = Node::new(NodeId(41), NodeKind::Repeat(row));
        // The flipped copies are at 190..200, 220..230 and 250..260, and the flipped box ends at 200.
        let mirror = crate::RepeatSpec {
            kind: crate::RepeatKind::Mirror { angle: 90.0, center: Point::new(100.0, 0.0) },
            source: vec![Arc::new(row.clone())],
        };
        let mirror = Node::new(NodeId(42), NodeKind::Repeat(mirror));
        assert!(mirror.geometric_bounds().is_some_and(|b| b.x1 < 201.0), "{:?}", mirror.geometric_bounds());
        let mut bent = envelope();
        let NodeKind::Envelope { content, .. } = &mut bent else { panic!("expected an envelope") };
        *content = vec![Arc::new(mirror.clone())];
        // A blend of two keys at 0..10 with one step, and how far to the right it draws.
        let along = |spine: &[Point]| {
            let spine = PathData::single(SubPath::polyline(spine, false));
            let spec = crate::BlendSpec { spine: Some(spine), spacing: crate::BlendSpacing::Steps(1), ..Default::default() };
            let keys = vec![Arc::new(triangle_at_0.clone()), Arc::new(triangle_at_0.clone())];
            let drawn = crate::blend::blend_expand(&keys, &spec).iter().filter_map(Node::geometric_bounds).map(|b| b.x1).fold(0.0, f64::max);
            (Node::new(NodeId(42), NodeKind::Blend { children: keys, spec: Box::new(spec) }), drawn)
        };
        let (start, end) = (Point::new(5.0, 5.0), Point::new(200.0, 5.0));
        // The spine goes out and back, so both keys sit on its ends and the step is centered on its far point.
        let (blend, drawn) = along(&[start, end, start]);
        assert!((drawn - 205.0).abs() < 1e-6, "{drawn}");
        assert!(blend.geometric_bounds().is_some_and(|b| b.x1 < 200.5), "{:?}", blend.geometric_bounds());
        // The last key lies off the end of this spine and takes that end along, so nothing is drawn there.
        let (pulled, drawn) = along(&[start, end]);
        assert!((drawn - 10.0).abs() < 1e-6, "{drawn}");
        // A clip group of an image at `x` under the clipping path `area`.
        let under = |area: Node, x: f64| {
            let mut image = picture(44);
            image.transform(Affine::translate((x, 0.0)), true);
            Node::new(NodeId(45), NodeKind::Group { children: vec![Arc::new(area), Arc::new(image)], clip: true })
        };
        // The flipped instance places the image of its symbol at 250..252.
        let d = with_symbols(Document::new(300.0, 300.0), vec![("Row", under(row.clone(), -52.0))]);
        let flip = Affine::new([-1.0, 0.0, 0.0, 1.0, 200.0, 0.0]);
        for (what, art, x, shows) in [
            ("a flipped Repeat", under(mirror.clone(), 250.0), 250.0, true),
            ("past a flipped Repeat", under(mirror, 290.0), 290.0, false),
            ("a Repeat in a flipped instance", instance(46, "Row", flip), 250.0, true),
            ("an envelope of a flipped Repeat", under(Node::new(NodeId(42), bent), 250.0), 250.0, true),
            ("a blend", under(blend.clone(), 201.0), 201.0, true),
            ("past a blend", under(blend, 290.0), 290.0, false),
            ("a blend whose key pulled its spine away", under(pulled, 201.0), 201.0, false),
            ("past a Repeat", under(row, 250.0), 250.0, false),
        ] {
            assert_eq!(clipped(50, x, art).shows_image_in(Some(&d)).shows, shows, "{what}");
        }
    }

    /// The search for an image counts the objects of a clipping path toward its limit at each place: art
    /// without an image passes it with 300 instances of a clipping path of 500 paths, and not with 100.
    #[test]
    fn the_objects_of_clipping_paths_count_toward_the_search_for_an_image() {
        let closed = |id| Node::path(NodeId(id), PathData::new(vec![triangle(0.0, true)]), filled());
        let paths = (100..600).map(|id| Arc::new(closed(id))).collect();
        let area = Node::new(NodeId(31), NodeKind::Compound { children: paths, rule: craft_geom::FillRule::NonZero });
        let clip = Node::new(NodeId(30), NodeKind::Group { children: vec![Arc::new(area), Arc::new(closed(32))], clip: true });
        let d = with_symbols(Document::new(100.0, 100.0), vec![("Mark", clip)]);
        for (instances, past) in [(100, false), (300, true)] {
            let members = (0..instances).map(|i| Arc::new(instance(1000 + i, "Mark", Affine::IDENTITY))).collect();
            assert_eq!(Node::group(NodeId(10), members).shows_image_in(Some(&d)).shows, past, "{instances} instances");
        }
    }

    /// Hidden objects count toward that limit too, in a group and in a painted compound shape: 300 instances
    /// of 1,000 hidden paths pass it, and 100 do not.
    #[test]
    fn hidden_objects_count_toward_the_search_for_an_image() {
        let hidden: Vec<Arc<Node>> = (100..1100)
            .map(|id| {
                let mut n = Node::path(NodeId(id), PathData::new(vec![triangle(0.0, true)]), filled());
                n.visible = false;
                Arc::new(n)
            })
            .collect();
        let mut area = Node::group(NodeId(30), hidden.clone());
        area.extras_mut().compound_shape = true;
        area.appearance = filled().into();
        for (what, art) in [("a group", Node::group(NodeId(30), hidden)), ("a compound shape", area)] {
            let d = with_symbols(Document::new(100.0, 100.0), vec![("Mark", art)]);
            for (instances, past) in [(100, false), (300, true)] {
                let members = (0..instances).map(|i| Arc::new(instance(2000 + i, "Mark", Affine::IDENTITY))).collect();
                assert_eq!(Node::group(NodeId(10), members).shows_image_in(Some(&d)).shows, past, "{what}, {instances} instances");
            }
        }
    }

    /// A blend with a 3D effect and a Pathfinder effect, of a closed path, an open one and `member`.
    fn solid_blend(member: Node) -> Node {
        let mut children = closed_and_open();
        children.push(Arc::new(member));
        let mut n = Node::new(NodeId(10), NodeKind::Blend { children, spec: Default::default() });
        n.appearance.effects = vec![effect("threeD.extrude"), effect("pathfinder.add")];
        n
    }

    /// Does the open path in [`solid_blend`] `n` keep its fill, as `d` draws it?
    fn open_member_keeps(d: &Document, n: &Node) -> bool {
        keeps_fill(&d.with_open_fills_hidden_in(n).children().unwrap()[1])
    }

    /// A live object with more objects than the 3D effect takes draws flat, so its Pathfinder effect has no
    /// faces to join and the open path loses its fill. At the limit the effect still builds faces. Hidden
    /// members and those without paint are not counted.
    #[test]
    fn more_objects_than_a_3d_effect_takes_leave_no_faces_to_join() {
        use crate::{BlendSpacing, BlendSpec, MAX_THREE_D_MEMBERS, RepeatSpec};
        let member = |count: usize, change: &dyn Fn(&mut Node)| {
            let mut one = path(21, &[true], filled());
            change(&mut one);
            Arc::new(Node::group(NodeId(20), std::iter::repeat_n(Arc::new(one), count).collect()))
        };
        let with_member = |count: usize, change: &dyn Fn(&mut Node)| {
            let mut children = closed_and_open();
            children.push(member(count, change));
            children
        };
        let keep = |_: &mut Node| {};
        let intertwine = |children| NodeKind::Intertwine { children };
        // `keys` paths and the two before them, with 1,000 steps between each two neighbors.
        let blend = |keys: usize| {
            let mut children = closed_and_open();
            children.extend(std::iter::repeat_n(Arc::new(path(21, &[true], filled())), keys));
            NodeKind::Blend { children, spec: Box::new(BlendSpec { spacing: BlendSpacing::Steps(1000), ..Default::default() }) }
        };
        // Eight copies of `count` paths and the two before them.
        let repeat = |count| NodeKind::Repeat(RepeatSpec::radial(with_member(count, &keep), 8, None));
        let most = MAX_THREE_D_MEMBERS;
        let cases = [
            ("an Intertwine at the limit", intertwine(with_member(most - 2, &keep)), true),
            ("an Intertwine past the limit", intertwine(with_member(most - 1, &keep)), false),
            ("hidden members", intertwine(with_member(most, &|n| n.visible = false)), true),
            ("members without paint", intertwine(with_member(most, &|n| n.appearance = Appearance::default().into())), true),
            ("a repeat at the limit", repeat(most / 8 - 2), true),
            ("a repeat past the limit", repeat(most / 8 - 1), false),
            ("a blend of 3,004 objects", blend(2), true),
            ("a blend of 5,006 objects", blend(4), false),
        ];
        let d = doc(vec![]);
        for (what, kind, joined) in cases {
            let mut n = Node::new(NodeId(10), kind);
            n.appearance.effects = vec![effect("threeD.extrude"), effect("pathfinder.add")];
            assert_eq!(open_member_keeps(&d, &n), joined, "{what}");
        }
    }

    /// The art of a symbol instance counts as the instance shows it: an image in it leaves the 3D effect
    /// without faces, so the open path loses its fill.
    #[test]
    fn an_image_in_the_art_of_a_symbol_leaves_no_faces_to_join() {
        let nested = Node::group(NodeId(32), vec![Arc::new(instance(33, "Photo", Affine::IDENTITY))]);
        let mut hidden = picture(37);
        hidden.visible = false;
        let symbols = vec![
            ("Photo", picture(30)),
            ("Hidden", hidden),
            ("Plain", path(31, &[true], filled())),
            ("Nested", nested),
            ("Outside", clipped(34, 40.0, picture(36))),
        ];
        let d = with_symbols(doc(vec![]), symbols);
        let moved = Affine::translate((40.0, 0.0));
        for (what, member, joined) in [
            ("an image", instance(20, "Photo", Affine::IDENTITY), false),
            ("a path", instance(20, "Plain", Affine::IDENTITY), true),
            ("an image that is hidden in the symbol, which its instances show", instance(20, "Hidden", Affine::IDENTITY), false),
            ("an instance of a symbol with an image", instance(20, "Nested", Affine::IDENTITY), false),
            ("an image outside a clipping path in the symbol", instance(20, "Outside", Affine::IDENTITY), true),
            ("an image that the instance moves out of a clipping path", clipped(20, 0.0, instance(22, "Photo", moved)), true),
            ("an image that the instance moves into a clipping path", clipped(20, 40.0, instance(22, "Photo", moved)), false),
        ] {
            assert_eq!(open_member_keeps(&d, &solid_blend(member)), joined, "{what}");
        }
    }

    /// The paints that an instance gives a compound shape in its symbol decide whether that shape is built from
    /// the area of its members, which leaves an image out, or as a group.
    #[test]
    fn the_paints_of_an_instance_decide_whether_an_image_leaves_no_faces() {
        let shape = |look: Appearance| {
            let mut shape = Node::group(NodeId(30), vec![Arc::new(path(31, &[true], filled())), Arc::new(picture(32))]);
            shape.extras_mut().compound_shape = true;
            shape.appearance = look.into();
            shape
        };
        let d = with_symbols(doc(vec![]), vec![("Bare", shape(Appearance::default())), ("Painted", shape(filled()))]);
        let painted_by = |symbol: &str, fill: Paint| {
            let mut n = instance(20, symbol, Affine::IDENTITY);
            n.extras_mut().symbol_overrides = vec![crate::SymbolOverride { fill: Some(fill), ..Default::default() }];
            n
        };
        for (what, member, joined) in [
            ("no paint", instance(20, "Bare", Affine::IDENTITY), false),
            ("a paint of the instance", painted_by("Bare", red()), true),
            ("a paint", instance(20, "Painted", Affine::IDENTITY), true),
            ("a paint that the instance takes away", painted_by("Painted", Paint::None), false),
        ] {
            assert_eq!(open_member_keeps(&d, &solid_blend(member)), joined, "{what}");
        }
    }

    /// The boundary of a Repeater only clips the copies, so an image there leaves the faces of the copies to
    /// join. One that is repeated does not.
    #[test]
    fn an_image_as_the_boundary_of_a_repeater_is_not_drawn() {
        let repeat = |member: Node, boundary: Node| {
            Node::new(NodeId(20), NodeKind::Repeat(crate::RepeatSpec::repeater(vec![Arc::new(member)], Arc::new(boundary))))
        };
        let square = || path(21, &[true], filled());
        let d = doc(vec![]);
        for (what, member, joined) in [
            ("an image as the boundary", repeat(square(), picture(22)), true),
            ("an image that is repeated", repeat(picture(21), path(22, &[true], filled())), false),
            ("no image", repeat(square(), path(22, &[true], filled())), true),
        ] {
            assert_eq!(open_member_keeps(&d, &solid_blend(member)), joined, "{what}");
        }
    }

    /// The 3D effect refuses art with an instance of a symbol that the document does not have, so the open
    /// path loses its fill. A hidden instance is no part of that art. A painted compound shape is built from
    /// the area of its members, for which only the symbols of its own instances have to be there. One
    /// without paint is built as a group.
    #[test]
    fn a_missing_symbol_leaves_no_faces_to_join() {
        let shape = |symbol: &str, look: Appearance| {
            let mut shape = Node::group(NodeId(20), vec![Arc::new(path(21, &[true], filled())), Arc::new(instance(22, symbol, Affine::IDENTITY))]);
            shape.extras_mut().compound_shape = true;
            shape.appearance = look.into();
            shape
        };
        let bare = Appearance::default;
        let symbols = vec![
            ("Plain", path(31, &[true], filled())),
            ("Photo", picture(30)),
            ("Holder", Node::group(NodeId(32), vec![Arc::new(instance(33, "Gone", Affine::IDENTITY))])),
            ("Shape", shape("Holder", filled())),
        ];
        let d = with_symbols(doc(vec![]), symbols);
        let mut hidden = instance(20, "Gone", Affine::IDENTITY);
        hidden.visible = false;
        for (what, member, joined) in [
            ("a missing symbol", instance(20, "Gone", Affine::IDENTITY), false),
            ("a missing symbol in the art of another", instance(20, "Holder", Affine::IDENTITY), false),
            ("a hidden instance", hidden, true),
            ("a missing symbol in a painted compound shape", shape("Gone", filled()), false),
            ("a symbol in a painted compound shape", shape("Plain", filled()), true),
            ("a symbol with an image in a painted compound shape", shape("Photo", filled()), true),
            ("a symbol that misses another in a painted compound shape", shape("Holder", filled()), true),
            ("a symbol whose art is that compound shape", instance(20, "Shape", Affine::IDENTITY), true),
            ("a symbol in a compound shape without paint", shape("Plain", bare()), true),
            ("a symbol with an image in a compound shape without paint", shape("Photo", bare()), false),
            ("a symbol that misses another in a compound shape without paint", shape("Holder", bare()), false),
        ] {
            assert_eq!(open_member_keeps(&d, &solid_blend(member)), joined, "{what}");
        }
    }

    /// An envelope keeps the instances of missing symbols in the art that it bends, those in a painted group
    /// too, with and without Distort Appearance. The 3D effect refuses that art.
    #[test]
    fn a_missing_symbol_in_an_envelope_leaves_no_faces_to_join() {
        let painted = |symbol: &str| {
            let members = vec![Arc::new(path(21, &[true], filled())), Arc::new(instance(22, symbol, Affine::IDENTITY))];
            let mut group = Node::group(NodeId(20), members);
            group.appearance = stroked().into();
            group
        };
        let d = with_symbols(doc(vec![]), vec![("Plain", path(31, &[true], filled()))]);
        for (what, member, distorts, joined) in [
            ("a missing symbol in a painted group", painted("Gone"), true, false),
            ("a missing symbol in a painted group, without Distort Appearance", painted("Gone"), false, false),
            ("a missing symbol", instance(22, "Gone", Affine::IDENTITY), true, false),
            ("a symbol in a painted group", painted("Plain"), true, true),
        ] {
            let mut n = solid_blend(member);
            let members = n.children().unwrap().clone();
            n.kind = envelope();
            if let NodeKind::Envelope { content, options, .. } = &mut n.kind {
                *content = members;
                options.distort_appearance = distorts;
            }
            assert_eq!(open_member_keeps(&d, &n), joined, "{what}");
        }
    }

    /// An edit of only the symbol changes what the unchanged live object that shows it draws, also when the
    /// object was drawn before.
    #[test]
    fn an_edited_symbol_changes_the_fills_of_the_live_object_that_shows_it() {
        let layer = doc(vec![Node::group(NodeId(9), vec![Arc::new(solid_blend(instance(20, "Art", Affine::IDENTITY)))])]);
        let mut d = with_symbols(layer, vec![("Art", path(30, &[true], filled()))]);
        let group = d.layers[0].children().unwrap()[0].clone();
        for (what, art, joined) in
            [("a path", path(30, &[true], filled()), true), ("an image", picture(30), false), ("a path again", path(30, &[true], filled()), true)]
        {
            d.symbols[0].art = Arc::new(art);
            let drawn = d.with_open_fills_hidden();
            let blend = &drawn.layers[0].children().unwrap()[0].children().unwrap()[0];
            assert_eq!(keeps_fill(&blend.children().unwrap()[1]), joined, "{what}");
            assert!(Arc::ptr_eq(&group, &d.layers[0].children().unwrap()[0]), "{what}: the object is unchanged");
        }
    }

    /// The copies of a Repeat in the opacity mask of a repeated object count toward the limit on the copies of the
    /// Repeat around it. An edit of a symbol in that mask can take the outer Repeat past the most objects that a 3D
    /// effect takes or below it, so it changes what the unchanged Repeat draws.
    #[test]
    fn an_edited_symbol_in_an_opacity_mask_changes_the_fills_of_the_repeat_around_it() {
        use crate::{OpacityMask, RepeatKind, RepeatSpec};
        let plain = || path(30, &[true], filled());
        let ring = || Node::new(NodeId(31), NodeKind::Repeat(RepeatSpec::radial(vec![Arc::new(plain())], 100, None)));
        let mut open = path(12, &[false], filled());
        open.extras_mut().mask = Some(Box::new(OpacityMask::new(instance(20, "Art", Affine::IDENTITY), true)));
        let mut repeat = RepeatSpec::grid(vec![Arc::new(open)], 2.0, 2.0);
        let RepeatKind::Grid { rows, cols, .. } = &mut repeat.kind else { panic!("a grid") };
        (*rows, *cols) = (100, 100);
        let mut n = Node::new(NodeId(10), NodeKind::Repeat(repeat));
        n.appearance.effects = vec![effect("threeD.extrude"), effect("pathfinder.add")];
        let mut d = with_symbols(doc(vec![Node::group(NodeId(9), vec![Arc::new(n)])]), vec![("Art", plain())]);
        for (what, art, copies, joined) in
            [("a path", plain(), 10_000, false), ("a repeat of 100 copies", ring(), 2_500, true), ("a path again", plain(), 10_000, false)]
        {
            d.symbols[0].art = Arc::new(art);
            let NodeKind::Repeat(repeat) = &d.layers[0].children().unwrap()[0].children().unwrap()[0].kind else { panic!("a repeat") };
            assert_eq!(repeat.instances(Some(&d)), copies, "{what}");
            let drawn = d.with_open_fills_hidden();
            let repeat = &drawn.layers[0].children().unwrap()[0].children().unwrap()[0];
            assert_eq!(keeps_fill(&repeat.children().unwrap()[0]), joined, "{what}");
        }
    }

    /// An area of a Template takes an unnamed instance of a variant by the name of the variant's symbol. Making a
    /// symbol a variant, or no longer one, changes what the unchanged live object draws, though no art changed.
    #[test]
    fn a_symbol_made_a_variant_changes_the_fills_of_the_template_that_draws_it() {
        use crate::repeater::RepeaterGeometry;
        use crate::repeater_template::{RepeaterTemplate, TemplateArea};
        use crate::{RepeatKind, RepeatSpec, SymbolVariant};
        let mut repeat = RepeatSpec::repeater(vec![Arc::new(instance(21, "Photo", Affine::IDENTITY))], Arc::new(path(22, &[true], filled())));
        let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("a Repeater") };
        grid.geometry = RepeaterGeometry::Template;
        let bounds = craft_geom::Rect::new(0.0, 0.0, 20.0, 20.0);
        grid.template = RepeaterTemplate::new(vec![TemplateArea { name: "Tile".into(), bounds }]).map(Box::new);
        let blend = solid_blend(Node::new(NodeId(20), NodeKind::Repeat(repeat)));
        let layer = doc(vec![Node::group(NodeId(9), vec![Arc::new(blend)])]);
        let mut d = with_symbols(layer, vec![("Tile", path(30, &[true], filled())), ("Photo", picture(31))]);
        let variant = SymbolVariant { of: "Tile".into(), swaps: vec![] };
        for (what, made, joined) in [("no variant", None, true), ("a variant of Tile", Some(&variant), false), ("no variant again", None, true)] {
            d.set_symbol_variant("Photo", made);
            let drawn = d.with_open_fills_hidden();
            let blend = &drawn.layers[0].children().unwrap()[0].children().unwrap()[0];
            assert_eq!(keeps_fill(&blend.children().unwrap()[1]), joined, "{what}");
        }
    }

    /// The art of a placed document counts too, with the symbols of its own file. A file that is not read
    /// yet shows nothing to count, nor does the crossed box of Outline mode, whose answer is not kept for
    /// Preview.
    #[test]
    fn an_image_in_a_placed_document_leaves_no_faces_to_join() {
        let frame = craft_geom::Rect::new(0.0, 0.0, 40.0, 20.0);
        let cases = [
            ("open-fills-image", Some(picture(40)), false),
            ("open-fills-path", Some(path(40, &[true], filled())), true),
            ("open-fills-symbol", Some(instance(40, "Art", Affine::IDENTITY)), false),
            ("open-fills-unread", None, true),
        ];
        for (key, art, joined) in cases {
            let placed = crate::PlacedDocument {
                link: crate::LinkInfo::new("/art/open-fills.vectorcraft"),
                key: key.into(),
                bounding: false,
                page_box: crate::PageBox::Crop,
                width: 40.0,
                height: 20.0,
                xf: Affine::IDENTITY,
                placement: Default::default(),
            };
            // The document has a symbol of the same name without an image.
            let member = Node::new(NodeId(20), NodeKind::PlacedDocument(Box::new(placed.clone())));
            let mut host = with_symbols(doc(vec![solid_blend(member)]), vec![("Art", path(30, &[true], filled()))]);
            let blob = crate::ImageBlob::new("application/json", key.as_bytes().to_vec());
            if let Some(art) = art {
                let file = with_symbols(Document::new(40.0, 20.0), vec![("Art", picture(41))]);
                crate::placed_document::prime(&placed, blob.bytes.clone(), (file, art, frame));
            }
            host.images.insert(key.into(), blob);
            for (outline, keeps) in [(true, true), (false, joined)] {
                let _mode = crate::placed_document::Crossed::set(outline);
                let drawn = host.with_open_fills_hidden();
                let blend = &drawn.layers[0].children().unwrap()[0];
                assert_eq!(keeps_fill(&blend.children().unwrap()[1]), keeps, "{key}, in Outline mode: {outline}");
            }
        }
    }

    #[test]
    fn crop_after_the_paint_hides_the_open_members_fill() {
        let kind = NodeKind::Group { children: closed_and_open(), clip: false };
        let mut crop = effect("pathfinder.crop");
        assert!(keeps_fill(&drawn_members(&kind, std::slice::from_ref(&crop))[1]));
        crop.params = serde_json::json!({"afterPaint": true});
        let drawn = drawn_members(&kind, std::slice::from_ref(&crop));
        assert!(keeps_fill(&drawn[0]));
        assert!(!keeps_fill(&drawn[1]));
        let add = effect("pathfinder.add");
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
    fn a_clipping_path_drawn_alone_has_the_fills_it_has_in_its_group() {
        for closed in [&[false, true][..], &[false]] {
            let mut clip = path(11, closed, filled());
            clip.set_clipping_path(true);
            let mut g = Node::group(NodeId(10), vec![Arc::new(clip), Arc::new(path(12, &[true], filled()))]);
            if let NodeKind::Group { clip, .. } = &mut g.kind {
                *clip = true;
            }
            let d = doc(vec![g]);
            let drawn = d.with_open_fills_hidden();
            let in_group = &drawn.node(NodeId(11)).unwrap().appearance;
            let clip = d.node(NodeId(11)).unwrap();
            assert_eq!(&d.with_open_fills_hidden_in(clip).appearance, in_group, "{closed:?}");
            assert_eq!(&d.held_with_open_fills_hidden(&Arc::new(clip.clone())).appearance, in_group, "held, {closed:?}");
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
        let hidden = |n: Node| Node { visible: false, ..n };
        assert!(holds(vec![path(10, &[false], filled()), hidden(path(11, &[true], filled()))]), "a hidden path does not draw");
        assert!(!holds(vec![hidden(path(10, &[false], filled()))]), "a hidden open path is not in the file");
        let mut layer = Node::layer(NodeId(12), "Layer 2", crate::LayerColor::Preset(0));
        *layer.children_mut().unwrap() = vec![Arc::new(path(13, &[true], filled()))];
        assert!(!holds(vec![path(10, &[false], filled()), hidden(layer)]), "a file can hold a hidden layer turned off");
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
        let over = crate::SymbolOverride { path: vec![], fill: Some(red()), stroke: None, ..Default::default() };
        crate::symbol_overrides::apply(&mut art, std::slice::from_ref(&over));
        assert!(!art.appearance.items.iter().any(paints_fill), "the instance's own fill");
        let mut art = (*d.symbols.last().unwrap().art).clone();
        crate::symbol_overrides::apply(&mut art, &[over]);
        assert!(art.appearance.items.iter().any(paints_fill), "with the setting off");
    }

    #[test]
    fn an_instances_paint_on_open_and_closed_subpaths() {
        let paint = |fill: Option<Paint>, stroke: Option<Paint>| crate::SymbolOverride { path: vec![], fill, stroke, ..Default::default() };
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
        let over = |fill: Paint| crate::SymbolOverride { path: vec![], fill: Some(fill), stroke: None, ..Default::default() };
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
        let over = crate::SymbolOverride { path: vec![], fill: Some(red()), stroke: None, ..Default::default() };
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
