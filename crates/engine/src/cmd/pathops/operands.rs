//! The shapes that a Pathfinder panel operation takes from the selected objects, and how many they give.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{HashSet, VecDeque};
use std::ops::Range;
use std::sync::Arc;

use craft_geom::{FillRule, PathData, Rect, shapes};
use craft_pathops::{self as po, PathfinderOp};
use vectorcraft_color::BlendMode;
use vectorcraft_doc::{Appearance, Document, Node, NodeId, NodeKind, TextObject, WovenPart};
use vectorcraft_flatten::outline::each_leaf;
use vectorcraft_render::effects::{self, SymbolArtBudget};

use super::trap::stay_outside;
use super::{
    Clip, ClippedLeaf, Style, UNITE_RUN_PRECISION, clip_region, clipped, empty_operand, gives_nothing_hidden, has_points, joined_type_area,
    last_operation, leaves, members, operand_path, operated_leaves, operates, reshaped_art, shape_members, shows_emptied_letters, shows_shape,
    style_of, text_outline, type_operand, unclipping_shapes, unite_in_runs,
};
use crate::cmd::{EngineError, Result};

/// How type takes part with its inline graphics.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Graphics {
    /// As its letters alone, keeping the painted pieces of their Pathfinder effects.
    LeftOut,
    /// As the area of its letters alone.
    LettersArea,
    /// As one shape, the area of its letters and its graphics together.
    Joined,
    /// As its letters and, in front of them, the shapes of each graphic.
    Apart,
}

impl Graphics {
    pub(super) fn includes_inline(self) -> bool {
        matches!(self, Self::Joined | Self::Apart)
    }
}

/// The shapes that an operation takes from the objects given to [`Operands::take`] in turn.
pub(super) struct Operands<'a> {
    d: &'a Document,
    precision: f64,
    graphics: Graphics,
    /// Does the result depend on which shape is in front?
    ordered: bool,
    /// The shapes of the object taken last.
    pub(super) leaves: Vec<ClippedLeaf>,
    /// The areas where marked copies raise members of a group over others, by the
    /// [`WovenPart::weave`] of the shapes.
    pub(super) raised: Vec<Vec<po::Raised>>,
    area_segments: usize,
    compared: Cell<usize>,
    /// Do objects with geometry effects take part as the canvas shows them when the symbols in them hold
    /// more art than the limit? Otherwise they give an error.
    takes_no_symbols: bool,
    /// Has that limit left out symbol art so far?
    pub(super) symbols_left_out: bool,
}

impl<'a> Operands<'a> {
    pub(super) fn new(d: &'a Document, op: PathfinderOp, precision: f64, shape_mode: bool) -> Self {
        let graphics = if shape_mode { Graphics::Joined } else { Graphics::Apart };
        let ordered = matches!(op, PathfinderOp::Divide | PathfinderOp::Trim | PathfinderOp::Merge | PathfinderOp::Crop);
        Self {
            d,
            precision,
            graphics,
            ordered,
            leaves: vec![],
            raised: vec![],
            area_segments: 0,
            compared: Cell::new(0),
            takes_no_symbols: false,
            symbols_left_out: false,
        }
    }

    /// The shapes for one that takes type as its letters alone and the area of each shape, whichever is in
    /// front.
    pub(super) fn of_letters(d: &'a Document) -> Self {
        Self { graphics: Graphics::LeftOut, ..Self::new(d, PathfinderOp::Unite, UNITE_RUN_PRECISION, true) }
    }

    /// [`Self::of_letters`] for Trap, which takes no symbol instances. Those in an object with geometry
    /// effects that hold more art than the limit are left out ([`Self::symbols_left_out`]), and the other
    /// shapes in it are as the canvas shows them.
    pub(super) fn of_trap(d: &'a Document) -> Self {
        Self { takes_no_symbols: true, ..Self::of_letters(d) }
    }

    /// [`Self::take`] of `n` as the canvas shows it, and whether an effect in it was left incomplete. When one
    /// was, `n` is taken a second time ([`effects::noting_incomplete_effects_as_drawn`]), and what the first
    /// time added is dropped.
    pub(super) fn take_as_drawn(&mut self, n: &Node) -> (Result<()>, bool) {
        // Taking an object adds to these and changes nothing that is in them.
        let (leaves, raised) = (self.leaves.len(), self.raised.len());
        let (area_segments, compared, symbols_left_out) = (self.area_segments, self.compared.get(), self.symbols_left_out);
        effects::noting_incomplete_effects_as_drawn(|| {
            self.leaves.truncate(leaves);
            self.raised.truncate(raised);
            self.area_segments = area_segments;
            self.compared.set(compared);
            self.symbols_left_out = symbols_left_out;
            self.take(n, None)
        })
    }

    /// Add [`super::pf_leaves`] of `n` to the shapes, each with the region the clip groups it is in show
    /// it through (#8093). An error when the symbol instances in an object with geometry effects hold more
    /// art than the limit of the live effects, which would leave some of it out, but not for Trap
    /// ([`Self::of_trap`]).
    /// A clip group's clipping path is not a leaf, and the members of one whose
    /// clipping path clips by nothing are hidden, as on the canvas: their region is empty. An object whose
    /// effects leave nothing of the shapes it shows gives an [`empty_operand`], and one whose effects leave
    /// shapes gives those ([`operated_leaves`], [`reshaped_art`]).
    pub(super) fn take(&mut self, n: &Node, clip: Option<&Arc<Clip>>) -> Result<()> {
        if !n.visible {
            return Ok(());
        }
        // One count for `n` and the reshaped groups inside it, as the canvas has.
        let budget = SymbolArtBudget::default();
        let art = reshaped_art(self.d, n, self.graphics, &budget);
        if budget.spent() {
            if !self.takes_no_symbols || art.is_none() {
                return Err(symbols_past_limit());
            }
            self.symbols_left_out = true;
        }
        if let Some(art) = art {
            if self.graphics.includes_inline() {
                check_graphics(self.d, n, self.graphics)?;
            }
            let first = self.leaves.len();
            self.take(&art, clip)?;
            for (leaf, _) in self.leaves.iter_mut().skip(first).filter(|(leaf, _)| !has_points(leaf)) {
                *leaf = empty_operand(leaf);
            }
            return Ok(());
        }
        let operated = operated_leaves(self.d, n);
        if self.graphics.includes_inline() && (n.is_compound_shape() || last_operation(n).is_some()) {
            // The shapes that a Pathfinder effect of `n` leaves are not joined here.
            check_graphics(self.d, n, if operated.is_some() { Graphics::Apart } else { self.graphics })?;
        }
        let graphics = if self.graphics.includes_inline() { inline_graphics(self.d, n, false)? } else { vec![] };
        if let Some(mut lv) = operated {
            if lv.is_empty() && shows_before_operation(self.d, n) {
                lv.push(empty_operand(n));
            }
            lv.into_iter().for_each(|l| self.push(l, clip));
            return graphics.iter().try_for_each(|g| self.take(g, clip));
        }
        let (NodeKind::Group { children, clip: clips } | NodeKind::Layer { children, clip: clips, .. }) = &n.kind else {
            return self.take_object(n, &graphics, clip);
        };
        let hook = |c: &Node| effects::outline_object(Some(self.d), c);
        if let Some(art) = effects::compound_shape_art(Some(self.d), n, Some(&hook)) {
            // One that shows no shape, such as one with only hidden members, takes no part.
            if has_points(&art) || shows_shape(self.d, n) {
                self.push(art, clip);
            }
            return Ok(());
        }
        if !*clips {
            return self.take_members(&members(n).iter().collect::<Vec<_>>(), clip);
        }
        let Some((first, clipped)) = vectorcraft_doc::split_clipping_path(children) else { return Ok(()) };
        let region = Arc::new(clip_region(first, clip.map(|c| &**c), self.precision)?);
        self.take_members(&clipped.collect::<Vec<_>>(), Some(&region))
    }

    /// Add a shape. Marks that the evaluation of a live effect left on it are dropped.
    fn push(&mut self, mut leaf: Node, clip: Option<&Arc<Clip>>) {
        if !leaf.extras().woven.is_empty() {
            leaf.extras_mut().woven.clear();
        }
        self.leaves.push((leaf, clip.cloned()));
    }

    /// [`Self::take`] for `n`, which is no group, with the art of its inline `graphics`.
    fn take_object(&mut self, n: &Node, graphics: &[Node], clip: Option<&Arc<Clip>>) -> Result<()> {
        if let NodeKind::Text(t) = &n.kind {
            let resolved = self.d.inline_resolved(t);
            // Past the limits of its Pathfinder effect the letters are drawn as they are, and stay a shape of their own.
            if self.graphics == Graphics::Joined && !graphics.is_empty() && !operates_on_letters(n) {
                let letters = Node::path(n.id, text_outline(&resolved), Appearance::default());
                let mut leaf = Node::path(n.id, joined_graphics(self.d, &letters, graphics)?, Appearance::default());
                style_of(n).apply(&mut leaf);
                leaf.name = n.name.clone();
                self.push(leaf, clip);
                return Ok(());
            }
            let mut leaf = n.clone();
            if let Cow::Owned(resolved) = resolved {
                leaf.kind = NodeKind::Text(Box::new(resolved));
            }
            self.push(leaf, clip);
        } else {
            let mut lv = vec![];
            leaves(n, &mut lv);
            lv.into_iter().for_each(|l| self.push(l, clip));
        }
        graphics.iter().try_for_each(|g| self.take(g, clip))
    }

    /// Take `members`, the members of a group back to front without its clipping path. The marked copies of
    /// raised members ([`vectorcraft_doc::NodeExtras::raised_copy`]) are no shapes. Each tells where a member
    /// is raised.
    fn take_members(&mut self, members: &[&Arc<Node>], clip: Option<&Arc<Clip>>) -> Result<()> {
        let mut parts: Vec<Range<usize>> = Vec::with_capacity(members.len());
        let mut copied = false;
        for c in members {
            let from = self.leaves.len();
            if c.extras().raised_copy {
                copied |= c.visible;
            } else {
                self.take(c, clip)?;
            }
            parts.push(from..self.leaves.len());
        }
        if copied && self.ordered { self.raise(members, &parts) } else { Ok(()) }
    }

    /// Mark the shapes of the `members` that pass over each other, those of each member in one of `parts`,
    /// and add the areas where the marked copies among them raise some of them. An error past the limits of
    /// a live Pathfinder effect on this work.
    fn raise(&mut self, members: &[&Arc<Node>], parts: &[Range<usize>]) -> Result<()> {
        let too_complex = || EngineError::Other("the raised objects are too complex to keep in front; select fewer objects".into());
        let members: Vec<Arc<Node>> = members.iter().map(|c| Arc::clone(c)).collect();
        let runs = vectorcraft_doc::intertwine::raised_runs(&members, &self.compared);
        if self.compared.get() == usize::MAX {
            return Err(too_complex());
        }
        for run in runs {
            let first = run.members.start;
            let parts = parts.get(run.members).unwrap_or_default();
            // A member with no other one to pass over needs no areas.
            if parts.iter().filter(|leaves| !leaves.is_empty()).count() < 2 {
                continue;
            }
            let mut raised = vec![];
            for (copy, member) in run.copies {
                let Some((area, rule)) = members.get(copy).and_then(|c| effects::clipped_area(c.clipping_path()?)) else { continue };
                self.area_segments += area.subpaths.iter().map(|sp| sp.segment_count()).sum::<usize>();
                if self.area_segments > effects::PATHFINDER_MAX_SEGMENTS {
                    return Err(too_complex());
                }
                raised.push(po::Raised { part: member - first, area, rule });
            }
            if raised.is_empty() {
                continue;
            }
            let weave = self.raised.len();
            for (part, leaves) in parts.iter().enumerate() {
                for (leaf, _) in self.leaves.get_mut(leaves.clone()).into_iter().flatten() {
                    leaf.extras_mut().woven.push(WovenPart { weave, part, level: 0 });
                }
            }
            self.raised.push(raised);
        }
        Ok(())
    }
}

/// The error for an object with geometry effects whose symbol instances hold more art than the limit of the
/// live effects.
pub(super) fn symbols_past_limit() -> EngineError {
    EngineError::Other("the symbols in a selected object with effects hold too much art; select fewer objects".into())
}

/// Does the object show an operand before its Pathfinder effects? Inline graphics are taken separately.
fn shows_before_operation(d: &Document, n: &Node) -> bool {
    match &n.kind {
        NodeKind::Text(t) => shows_emptied_letters(d, n, t),
        _ => shows_shape(d, n),
    }
}

const DIVIDE_RAISED_AREAS_WARNING: &str =
    "the art with open paths is too complex to cut by the raised areas, so the raised objects may not be in front in the Divide result.";

/// The pieces that `op`, which is not Unite, leaves of `shapes`, with a warning if Divide with open paths
/// gives the same pieces as without the raised areas though these change what is in front
/// ([`changes_front`]). `woven` has the [`vectorcraft_doc::NodeExtras::woven`] of each shape and `raised`
/// the areas they name ([`Operands::raised`]).
pub(super) fn pieces(
    op: PathfinderOp,
    shapes: &[po::Shape],
    woven: &[Vec<WovenPart>],
    raised: &[Vec<po::Raised>],
    precision: f64,
) -> std::result::Result<(Vec<po::Shape>, Option<&'static str>), String> {
    // Crop cuts the others to its last shape and gives nothing of that one, wherever it is raised.
    let shown = woven.len().saturating_sub(usize::from(op == PathfinderOp::Crop));
    let weaves = effects::raised_weaves(raised, woven.get(..shown).unwrap_or_default());
    let open_paths = |e: po::TooManyPieces| format!("{e} to cut with the open paths; select fewer paths");
    if weaves.is_empty() {
        return po::try_pathfinder_with(op, shapes, precision).map(|pieces| (pieces, None)).map_err(open_paths);
    }
    if op == PathfinderOp::Divide && po::has_open_path(shapes) {
        let plain = po::try_pathfinder_with(op, shapes, precision).map_err(open_paths)?;
        let pieces = po::pathfinder_woven(op, shapes, &weaves, precision);
        let unchanged = plain.len() == pieces.len() && plain.iter().zip(&pieces).all(|(a, b)| a.key == b.key && a.rule == b.rule && a.path == b.path);
        return Ok((pieces, (unchanged && changes_front(shapes, &weaves)).then_some(DIVIDE_RAISED_AREAS_WARNING)));
    }
    // Past the limit of one planar map the shapes would keep their stacking order.
    let areas = weaves.iter().flat_map(|w| &w.raised).map(|r| (&r.area, r.rule));
    let refs: Vec<(&PathData, FillRule)> = shapes.iter().map(|s| (&s.path, s.rule)).chain(areas).collect();
    po::try_boolean_n(&refs, |_| false).map_err(|e| format!("{e}; select fewer objects"))?;
    Ok((po::pathfinder_woven(op, shapes, &weaves, precision), None))
}

/// The places in `shapes` of those that show in each of `pieces`, which Merge leaves of them
/// ([`effects::merged_from`]). `woven` and `raised` are those given to [`pieces`].
pub(super) fn merged_from(
    shapes: &[po::Shape],
    woven: &[Vec<WovenPart>],
    raised: &[Vec<po::Raised>],
    precision: f64,
    pieces: &[po::Shape],
) -> std::result::Result<Vec<Vec<usize>>, po::PathOpsError> {
    effects::merged_from(shapes, &effects::raised_weaves(raised, woven), precision, pieces)
}

/// Do the raised areas of `weaves` put a shape with another key in front anywhere? Open contours cover
/// nothing, as they only cut. Also true when the shapes are too complex to tell.
fn changes_front(shapes: &[po::Shape], weaves: &[po::Weave]) -> bool {
    /// The part of `weave` that shape `i` is in.
    fn part(weave: &po::Weave, i: usize) -> Option<usize> {
        let at = weave.parts.partition_point(|p| p.end <= i);
        weave.parts.get(at).is_some_and(|p| p.contains(&i)).then_some(at)
    }
    let closed: Vec<PathData> = shapes.iter().map(|s| PathData::new(s.path.subpaths.iter().filter(|sp| sp.closed).cloned().collect())).collect();
    let areas: Vec<(&po::Weave, &po::Raised)> = weaves.iter().flat_map(|w| w.raised.iter().map(move |r| (w, r))).collect();
    let covers = closed.iter().zip(shapes).map(|(path, s)| (path, s.rule));
    let refs: Vec<(&PathData, FillRule)> = covers.chain(areas.iter().map(|(_, r)| (&r.area, r.rule))).collect();
    let key = |i: usize| shapes.get(i).map(|s| s.key);
    let changed = |inside: &[usize]| {
        let (cover, raised) = inside.split_at(inside.partition_point(|i| *i < shapes.len()));
        let Some(&last) = cover.last() else { return false };
        let mut front = last;
        // The areas are back to front.
        for (weave, r) in raised.iter().filter_map(|i| areas.get(i - shapes.len())) {
            // A shape in front of all the parts stays in front, and a raised part keeps its own order.
            if part(weave, front).is_some_and(|p| p != r.part)
                && let Some(&top) = cover.iter().rev().find(|i| part(weave, **i) == Some(r.part))
            {
                front = top;
            }
        }
        key(front) != key(last)
    };
    po::try_boolean_n(&refs, changed).map_or(true, |area| !area.is_empty())
}

/// The art of the inline graphics of `n`, back to front, with the opacity and blend mode of `n` on its
/// shapes. With `drawn`, the art includes the type's geometry effects and perspective.
/// Empty for other objects than type. An error when a limit leaves some of the art out.
pub(super) fn inline_graphics(d: &Document, n: &Node, drawn: bool) -> Result<Vec<Node>> {
    /// Give `art` the opacity and blend mode of `around`, and the shapes in it those of their groups.
    fn within(art: &mut Node, around: &Node) {
        Style::of(art).within(around).apply(art);
        if let NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } = &mut art.kind {
            let mut own = Node::group(art.id, vec![]);
            own.opacity = std::mem::replace(&mut art.opacity, 1.0);
            own.blend = std::mem::replace(&mut art.blend, BlendMode::Normal);
            children.iter_mut().for_each(|c| within(Arc::make_mut(c), &own));
        }
    }
    let too_large = || EngineError::Other("the inline graphics of the selected type hold too much art; select fewer objects".into());
    let art = if drawn { effects::drawn_inline_graphics_art(d, n) } else { effects::inline_graphics_art(d, n) };
    let mut graphics = art.ok_or_else(too_large)?;
    graphics.iter_mut().for_each(|g| within(g, n));
    Ok(graphics)
}

/// The error of [`inline_graphics`], and with [`Graphics::Joined`] that of [`joined_graphics`], for the type
/// that takes part in `n`, a group with geometry effects, a compound shape or an object with a Pathfinder
/// effect.
fn check_graphics(d: &Document, n: &Node, graphics: Graphics) -> Result<()> {
    if !n.visible {
        return Ok(());
    }
    let NodeKind::Text(t) = &n.kind else {
        // A Pathfinder effect gives shapes of its own, except past its limits, and a compound shape its area:
        // the graphics in them are not joined here. The effects are worked out only where that is not known yet.
        let combined = graphics == Graphics::Apart || n.is_compound_shape() || last_operation(n).is_some() && operated_leaves(d, n).is_some();
        let graphics = if combined { Graphics::Apart } else { graphics };
        return unclipping_shapes(n).try_for_each(|c| check_graphics(d, c, graphics));
    };
    let drawn = inline_graphics(d, n, true)?;
    if graphics == Graphics::Joined && !operates_on_letters(n) && !drawn.is_empty() {
        joined_type_area(d, n, &type_operand(d, n, t, style_of(n)), &drawn)?;
    }
    Ok(())
}

/// Do the Pathfinder effects of `n` make shapes of the letters of type?
pub(super) fn operates_on_letters(n: &Node) -> bool {
    n.combines_letters() && n.appearance.effects.iter().any(operates)
}

/// The area of `letters`, the outlines of type, and of its inline `graphics` ([`inline_graphics`])
/// together, each graphic where its own clip groups show it.
pub(super) fn joined_graphics(d: &Document, letters: &Node, graphics: &[Node]) -> Result<PathData> {
    let mut inside = Operands { graphics: Graphics::LettersArea, ..Operands::of_letters(d) };
    inside.take(letters, None)?;
    graphics.iter().try_for_each(|g| inside.take(g, None))?;
    let mut parts = vec![];
    for (leaf, clip) in &inside.leaves {
        let Some((path, rule)) = operand_path(leaf) else { continue };
        parts.push(match clip {
            Some(clip) => clipped(path, rule, clip, false, UNITE_RUN_PRECISION)?,
            None => (path, rule),
        });
    }
    parts.retain(|(path, _)| !path.is_empty());
    if parts.is_empty() {
        return Ok(PathData::default());
    }
    let refs: Vec<(&PathData, FillRule)> = parts.iter().map(|(path, rule)| (path, *rule)).collect();
    unite_in_runs(&refs, UNITE_RUN_PRECISION).map_err(|e| EngineError::Other(e.to_string()))
}

/// What takes the shapes that [`operand_count`] counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OperandTaker {
    /// Unite, Minus Front, Intersect, Exclude or Minus Back.
    ShapeMode,
    /// Divide, Trim, Merge, Crop or Outline.
    Pathfinder,
    Trap,
}

/// The most inline graphics that [`count_shapes`] looks into.
const MAX_COUNTED_GRAPHICS: usize = 256;

/// The most answers that [`draws_bars`] keeps.
const MAX_KEPT_BARS: usize = 4;

/// Does the laid-out `t` draw an underline or strikethrough of a run that is not an inline graphic? The last
/// answers are kept, as the panel asks every frame.
fn draws_bars(t: &TextObject) -> bool {
    use vectorcraft_text::{FontDb, LayoutStamp};

    thread_local! {
        static KEPT: RefCell<VecDeque<(LayoutStamp, TextObject, bool)>> = const { RefCell::new(VecDeque::new()) };
    }
    let stamp = LayoutStamp::now();
    let kept = KEPT.with_borrow(|kept| kept.iter().find(|(s, text, _)| *s == stamp && text == t).map(|(.., draws)| *draws));
    if let Some(draws) = kept {
        return draws;
    }
    #[cfg(test)]
    BARS_LAID_OUT.set(BARS_LAID_OUT.get() + 1);
    let db = FontDb::global();
    let bars = vectorcraft_text::decorations(&vectorcraft_text::layout(db, t), db, t);
    let draws = bars.iter().any(|(run, _)| t.runs.get(*run).is_some_and(|r| r.inline.is_none()));
    KEPT.with_borrow_mut(|kept| {
        kept.truncate(MAX_KEPT_BARS - 1);
        kept.push_front((stamp, t.clone(), draws));
    });
    draws
}

#[cfg(test)]
thread_local! {
    /// Tests: how many times [`draws_bars`] laid type out.
    static BARS_LAID_OUT: Cell<usize> = const { Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn shape_count(d: &Document, n: &Node, taker: OperandTaker) -> usize {
    count_shapes(d, n, taker, &[], false)
}

/// How many shapes a Pathfinder operation takes from `n` selected alone: its shown leaf shapes, however
/// deep its groups nest (an expanded stroke is a group inside the group, #1635). Inside a compound
/// shape or an object with a Pathfinder or geometry effect, a blend, an envelope or another live object
/// and a symbol instance count as one shape each, as the area or the effect takes the art they draw. A
/// symbol instance that only geometry effects take counts as the shapes of its symbol. Trap takes neither
/// from geometry effects, so it counts them only in a compound shape or an object with a Pathfinder effect.
/// The clipping path of a group or layer, a path, compound path or type, counts only when a Pathfinder
/// effect of a clipping layer takes it. The effects are not evaluated: a shape that a Transform copies into
/// separate shapes counts as two, and so does a live object that it copies. Trap counts separate copies
/// where traps stay outside the group with the effect or a group around it, and type as its letters alone.
/// For the others type counts as one shape with its inline graphics, or as one for its letters and those of
/// the symbol of each graphic in `d` for a Pathfinder, and for a Shape Mode when its Pathfinder effects
/// combine its letters. In a compound shape or an object with a Pathfinder effect, type counts for all of
/// them as one shape for its letters and one for each inline graphic. Counting inline graphics and
/// their letters stops once the total reaches two. It also stops at [`MAX_COUNTED_GRAPHICS`] graphics and
/// instances, and then the total is at least two, as the shapes of the others are not known.
fn count_shapes(d: &Document, n: &Node, taker: OperandTaker, ancestors: &[&Node], traps_outside: bool) -> usize {
    // Counted without copying the shapes: the panel asks every frame.
    struct Count<'a> {
        d: &'a Document,
        taker: OperandTaker,
        total: usize,
        copied: bool,
        /// Do inline graphics take part here as the shapes of their symbols?
        graphics: bool,
        /// Does a compound shape or a Pathfinder effect around the shapes take their art?
        combined: bool,
        /// The symbols of the inline graphics and instances around the shapes.
        inside: Vec<&'a str>,
        /// The inline graphics and instances looked into.
        looked_at: usize,
        /// Were inline graphics or instances left out of the count at the limit?
        cut_short: bool,
    }
    /// Count the shapes of the symbol `name`, which is drawn inside `around`.
    fn count_symbol(name: &str, around: Option<&Around>, out: &mut Count) {
        let d = out.d;
        let Some(symbol) = d.symbol(name) else { return };
        // Two shapes are enough for every operation, and the panel asks every frame. The art of a symbol can
        // hold a graphic or an instance of the same symbol, which draws nothing.
        if out.total >= 2 || out.inside.contains(&symbol.name.as_str()) {
            return;
        }
        if out.looked_at >= MAX_COUNTED_GRAPHICS {
            out.cut_short = true;
            return;
        }
        out.looked_at += 1;
        out.inside.push(&symbol.name);
        // Placement draws the symbol root even when its definition is hidden.
        count(&symbol.art, true, around, true, false, out);
        out.inside.pop();
    }
    /// Does `t` draw a letter, or an underline or strikethrough, which spaces have too? A line separator is no
    /// wider than a line break and has none. Vertical type and type on a path draw no such bars
    /// ([`vectorcraft_text::decorations`]). Spaces past the end of an area draw none.
    fn draws_letters(t: &vectorcraft_doc::TextObject) -> bool {
        use vectorcraft_doc::TextKind;

        let runs = || t.runs.iter().filter(|r| r.inline.is_none());
        if runs().any(|r| !r.text.trim().is_empty()) {
            return true;
        }
        let barred = runs().any(|r| (r.style.underline || r.style.strikethrough) && r.text.contains(|c: char| !c.is_control() && c != '\u{2028}'));
        if !barred || t.vertical {
            return false;
        }
        match &t.kind {
            TextKind::Point => true,
            TextKind::OnPath { .. } => false,
            TextKind::Area { .. } => draws_bars(t),
        }
    }
    /// Count `leaf`, a leaf shape or a live object or symbol instance that counts as one.
    fn count_leaf(leaf: &Node, around: Option<&Around>, out: &mut Count) {
        if let NodeKind::Text(t) = &leaf.kind
            && out.combined
            && t.runs.iter().any(|r| r.inline.is_some())
        {
            // Two shapes are enough for every operation, and the letters can need a layout.
            if out.total >= 2 {
                return;
            }
            // A graphic without a symbol draws nothing. Each name is looked up among all the symbols, a missing one once.
            let (mut shown, mut missing) = (0, HashSet::new());
            for graphic in t.runs.iter().filter_map(|r| r.inline.as_ref()) {
                if shown >= 2 || out.cut_short {
                    break;
                }
                let name = graphic.symbol.as_str();
                if missing.contains(name) {
                    continue;
                }
                if out.d.symbol(name).is_some() {
                    shown += 1;
                } else if missing.len() < MAX_COUNTED_GRAPHICS {
                    missing.insert(name);
                } else {
                    out.cut_short = true;
                }
            }
            out.total += if shown == 0 { 1 } else { shown + usize::from(out.total + shown < 2 && draws_letters(t)) };
            out.copied = out.total == 1 && is_copied(leaf, around);
            return;
        }
        if let NodeKind::Text(t) = &leaf.kind
            && out.graphics
            && (out.taker == OperandTaker::Pathfinder || !out.inside.is_empty() || operates_on_letters(leaf))
            && t.runs.iter().any(|r| r.inline.is_some())
        {
            let here = Around(leaf, around);
            let around = around.map(|_| &here);
            // The symbols in which this type found no shape, which have none in its other graphics either.
            let mut blank = HashSet::new();
            for graphic in t.runs.iter().filter_map(|r| r.inline.as_ref()) {
                if out.total >= 2 || out.cut_short {
                    break;
                }
                let (name, before) = (graphic.symbol.as_str(), out.total);
                if blank.contains(name) {
                    continue;
                }
                // Each name is looked up among all the symbols, a missing one too.
                if blank.len() >= MAX_COUNTED_GRAPHICS {
                    out.cut_short = true;
                    break;
                }
                count_symbol(name, around, out);
                if out.total == before {
                    blank.insert(name);
                }
            }
            out.total += usize::from(out.total < 2 && draws_letters(t));
            return;
        }
        out.total += 1;
        // Only a lone shape needs its copies counted.
        out.copied = out.total == 1 && is_copied(leaf, around);
    }
    /// The geometry effects of the groups around the shapes, from the innermost.
    struct Around<'a>(&'a Node, Option<&'a Around<'a>>);
    fn is_copied(leaf: &Node, around: Option<&Around>) -> bool {
        // The effects of an object outside such groups stay live, so it takes part without its copies.
        if around.is_none() {
            return false;
        }
        let owners = || std::iter::once(leaf).chain(std::iter::successors(around, |a| a.1).map(|a| a.0));
        if !owners().any(|n| effects::geometry_makes_copies(&n.appearance.effects)) {
            return false;
        }
        // The art of a live object is not made here. It usually has several shapes or paints.
        if !matches!(&leaf.kind, NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Text(_)) {
            return true;
        }
        let apart = |shape: &Node| owners().any(|n| effects::makes_separate_copies(&n.appearance.effects, shape));
        if !matches!(&leaf.kind, NodeKind::Text(_)) {
            return apart(leaf);
        }
        // A small closed path in the first style represents type. Its outlines have no ends for arrowheads, so only paint matters.
        let mut path = Node::path(leaf.id, shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0)), Appearance::default());
        style_of(leaf).apply(&mut path);
        apart(&path)
    }
    fn count(n: &Node, in_shape: bool, around: Option<&Around>, visible: bool, traps_outside: bool, out: &mut Count) {
        if !visible {
            return;
        }
        match &n.kind {
            NodeKind::Group { .. } | NodeKind::Layer { .. } => {
                let reshaped = effects::has_geometry(&n.appearance.effects);
                let operates = last_operation(n).is_some();
                // Trap takes only leaf shapes from the art that geometry effects reshape.
                let in_shape = in_shape || n.is_compound_shape() || operates || reshaped && out.taker != OperandTaker::Trap;
                // A top-level layer holds its traps and moves them with its geometry effects.
                let traps_outside = traps_outside
                    || out.taker == OperandTaker::Trap
                        && stay_outside(n)
                        && !(matches!(n.kind, NodeKind::Layer { .. }) && out.d.index_path(n.id).is_some_and(|place| place.len() == 1));
                let here = Around(n, around);
                let around = if reshaped && (out.taker != OperandTaker::Trap || traps_outside) { Some(&here) } else { around };
                let clip = n.clipping_path().map(Arc::as_ptr);
                let kept = (out.graphics, out.combined);
                out.combined |= operates || n.is_compound_shape();
                out.graphics &= !out.combined;
                for c in shape_members(n) {
                    if clip != Some(Arc::as_ptr(c)) {
                        count(c, in_shape, around, c.visible, traps_outside, out);
                    } else if operates && c.visible && has_points(c) {
                        out.total += 1;
                    }
                }
                (out.graphics, out.combined) = kept;
            }
            // Geometry effects and inline graphics take the shapes of the instance, and other effects its area.
            NodeKind::SymbolInstance { symbol, .. } if in_shape && out.graphics => {
                let here = Around(n, around);
                count_symbol(symbol, around.map(|_| &here), out);
            }
            NodeKind::SymbolInstance { .. } if in_shape => count_leaf(n, around, out),
            _ if in_shape && vectorcraft_doc::live::is_live(n) => count_leaf(n, around, out),
            _ => each_leaf(n, &mut |leaf| count_leaf(leaf, around, out)),
        }
    }
    fn count_root(n: &Node, ancestors: &[&Node], around: Option<&Around>, traps_outside: bool, out: &mut Count) {
        if let Some((ancestor, rest)) = ancestors.split_first() {
            count_root(n, rest, Some(&Around(ancestor, around)), traps_outside, out);
        } else {
            count(n, false, around, n.visible, traps_outside, out);
        }
    }
    let graphics = taker != OperandTaker::Trap;
    let mut out = Count { d, taker, total: 0, copied: false, graphics, combined: false, inside: vec![], looked_at: 0, cut_short: false };
    count_root(n, ancestors, None, traps_outside, &mut out);
    if out.cut_short {
        return out.total.max(2);
    }
    out.total + usize::from(out.total == 1 && out.copied)
}

/// How many shapes a Pathfinder operation takes from the `selected` objects: those of the only object that
/// takes part ([`count_shapes`]), or two when several do, which is enough for every operation. An object that
/// is hidden, that is in a hidden group or layer, or that holds only hidden art takes no part.
/// When type with inline graphics follows other shapes, the count is exact only up to two.
pub fn operand_count(d: &Document, selected: &[NodeId], taker: OperandTaker) -> usize {
    // The panel asks every frame, so the objects after the second one that takes part are not looked up.
    let mut shown = selected.iter().filter_map(|id| {
        let place = d.index_path(*id)?;
        let (&last, parents) = place.split_last()?;
        let mut nodes = &d.layers;
        let mut ancestors = vec![];
        let mut traps_outside = false;
        for (depth, &i) in parents.iter().enumerate() {
            let parent = nodes.get(i).filter(|n| n.visible)?;
            if taker == OperandTaker::Trap && depth > 0 && matches!(parent.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) {
                traps_outside = traps_outside || stay_outside(parent);
                if traps_outside && effects::has_geometry(&parent.appearance.effects) {
                    ancestors.push(parent.as_ref());
                }
            }
            nodes = parent.children()?;
        }
        let n = nodes.get(last)?.as_ref();
        (!gives_nothing_hidden(d, n)).then_some((n, ancestors, traps_outside))
    });
    match (shown.next(), shown.next()) {
        (Some((only, ancestors, traps_outside)), None) => count_shapes(d, only, taker, &ancestors, traps_outside),
        (first, _) => 2 * usize::from(first.is_some()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A raised area changes the front only where the raised shape and a shape of another key in front of
    /// it overlap, and where no shape in front of both hides them.
    #[test]
    fn a_raised_area_changes_the_front_where_another_shape_was_in_front() {
        let square = |x: f64, key| po::Shape::new(shapes::rectangle(Rect::new(x, 0.0, x + 40.0, 40.0)), FillRule::NonZero, key);
        let changes = |shapes: &[po::Shape], area: Rect| {
            let raised = vec![po::Raised { part: 0, area: shapes::rectangle(area), rule: FillRule::NonZero }];
            changes_front(shapes, &[po::Weave { parts: vec![0..1, 1..2], raised }])
        };
        let overlap = Rect::new(20.0, 0.0, 40.0, 20.0);
        let two = [square(0.0, 1), square(20.0, 2)];
        assert_eq!([changes(&two, overlap), changes(&two, Rect::new(0.0, 0.0, 15.0, 20.0))], [true, false]);
        assert_eq!([changes(&[square(0.0, 1), square(20.0, 1)], overlap), changes(&[square(0.0, 1), square(50.0, 2)], overlap)], [false; 2]);
        assert!(!changes(&[square(0.0, 1), square(20.0, 2), square(10.0, 3)], overlap), "hidden by a third square");
    }

    /// Underlined spaces in an area count as a shape only when the laid-out type draws the line. The type is
    /// laid out only while fewer than two shapes are found.
    #[test]
    fn type_that_follows_two_shapes_is_not_laid_out() {
        use vectorcraft_doc::{CharStyle, Effect, InlineArt, Symbol, TextKind, TextRun};

        let square = |id| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art()));
        let mut d = Document::new(400.0, 400.0);
        d.symbols.push(Symbol { name: "Square".into(), art: square(900), dynamic: false });
        for (effect, spaces) in [("pathfinder.divide", 10), ("distort.transform", 20)] {
            for (before, want) in [1, 0, 0].into_iter().enumerate() {
                let style = CharStyle { underline: true, ..CharStyle::default() };
                // An answer is kept for each text, so each case has its own.
                let mut text = TextObject::point(craft_geom::Point::ZERO, &" ".repeat(spaces + before), style);
                text.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 300.0, 200.0)) };
                text.runs.push(TextRun::inline(InlineArt::new("Square"), CharStyle::default()));
                let mut members: Vec<_> = (0..before).map(|i| square(910 + i as u64)).collect();
                members.push(Arc::new(Node::new(NodeId(920), NodeKind::Text(Box::new(text)))));
                let mut group = Node::group(NodeId(930), members);
                group.appearance.effects.push(Effect { id: effect.into(), params: serde_json::json!({"moveH": 5}), visible: true });
                BARS_LAID_OUT.set(0);
                assert_eq!(shape_count(&d, &group, OperandTaker::Pathfinder), 2, "{effect}, {before} before");
                assert_eq!(BARS_LAID_OUT.get(), want, "{effect}, {before} before");
            }
        }
    }

    /// Graphics that draw nothing do not hide the shapes of those after the limit on the graphics looked into.
    /// Type with one shape in fewer graphics counts as it is.
    #[test]
    fn type_with_more_graphics_than_are_counted_has_shapes_to_combine() {
        use vectorcraft_doc::{CharStyle, InlineArt, Symbol, TextRun};

        let square = Arc::new(Node::path(NodeId(900), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art()));
        let mut d = Document::new(400.0, 400.0);
        d.symbols.push(Symbol { name: "Square".into(), art: square, dynamic: false });
        for i in 0..=MAX_COUNTED_GRAPHICS {
            d.symbols.push(Symbol { name: format!("Empty {i}"), art: Arc::new(Node::group(NodeId(1000 + i as u64), vec![])), dynamic: false });
        }
        // The first effect takes the shapes of the graphics, and the second combines each graphic into one shape
        // with the type. The graphics named Missing have no symbol.
        for (effect, blank, alone) in [("distort.transform", "Empty", 0), ("distort.transform", "Missing", 0), ("pathfinder.divide", "Missing", 1)] {
            let limit = MAX_COUNTED_GRAPHICS;
            // How many graphics are blank, of how many names, before how many squares, and the count.
            for (blanks, names, squares, expected) in [
                (1, 1, 1, 1),
                (limit, limit, 2, 2),
                (limit + 1, limit + 1, 2, 2),
                (2 * limit, 1, 2, 2),
                (2 * limit, 1, 1, 1),
                (2 * limit, 1, 0, alone),
            ] {
                let mut text = TextObject::point(craft_geom::Point::ZERO, "", CharStyle::default());
                let graphics = (0..blanks).map(|i| format!("{blank} {}", i % names)).chain(std::iter::repeat_n("Square".to_owned(), squares));
                text.runs.extend(graphics.map(|name| TextRun::inline(InlineArt::new(name), CharStyle::default())));
                let mut group = Node::group(NodeId(930), vec![Arc::new(Node::new(NodeId(920), NodeKind::Text(Box::new(text))))]);
                group.appearance.effects.push(vectorcraft_doc::Effect { id: effect.into(), params: serde_json::json!({}), visible: true });
                let case = format!("{effect}: {blanks} {blank} of {names} names and {squares}");
                assert_eq!(shape_count(&d, &group, OperandTaker::Pathfinder), expected, "{case}");
            }
        }
    }

    #[test]
    fn ordinary_type_after_two_shapes_still_counts_in_a_pathfinder_group() {
        let d = Document::new(100.0, 100.0);
        let mut members: Vec<_> = (1..=2)
            .map(|id| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art())))
            .collect();
        let text = TextObject::point(craft_geom::Point::ZERO, "Type", vectorcraft_doc::CharStyle::default());
        members.push(Arc::new(Node::new(NodeId(3), NodeKind::Text(Box::new(text)))));
        let mut group = Node::group(NodeId(4), members);
        group.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.divide".into(), params: serde_json::json!({}), visible: true });
        let with_type = shape_count(&d, &group, OperandTaker::Pathfinder);
        group.children_mut().unwrap().pop();
        assert_eq!(with_type, shape_count(&d, &group, OperandTaker::Pathfinder) + 1);
    }
}
