//! How far type can paint past its visual bounds ([`Node::visual_bounds_with`]), which hold the
//! weight of its characters' strokes but not their miter spikes, nor the glyphs outside a type area
//! or off a type path, nor the underline and strikethrough bars outside its lines. The canvas and
//! the exporters leave this room around an object before they decide that none of it shows. For the
//! exporters it holds what the art of placed files paints past their boxes too.

use std::borrow::Cow;
use std::sync::Arc;

use craft_geom::{Affine, Rect};
use vectorcraft_doc::color::Paint;
use vectorcraft_doc::image_quad::max_stretch;
use vectorcraft_doc::symbol_overrides::changed_parts;
use vectorcraft_doc::{
    AppearanceItem, BlendOrientation, Document, Effect, InlineBounds, MAX_INLINE_DEPTH, Node, NodeKind, RepeatKind, SymbolBoxes, TextKind,
    TextObject, TextRun, live,
};
use vectorcraft_text::FontDb;

/// Measures the art type in perspective draws, for the functions here that take it.
pub type ProjectedBounds = fn(&SymbolBoxes, &Node) -> Option<Rect>;

/// [`ProjectedBounds`] by the outlines of the type.
const OUTLINED: ProjectedBounds = |symbols, n| crate::reshape(Some(symbols.document()), n, None)?.visual_bounds_with(symbols);

/// The names a measure of symbol art is kept under, for each number of inline graphics that can
/// still draw inside one another there ([`Counting::inlines`]).
type Kinds = [&'static str; MAX_INLINE_DEPTH as usize + 1];

/// The [`Kinds`] of the measure named `$name`.
macro_rules! kinds {
    ($name:literal) => {{
        const KINDS: Kinds = [concat!($name, " 0"), concat!($name, " 1"), concat!($name, " 2"), concat!($name, " 3"), concat!($name, " 4")];
        KINDS
    }};
}

/// How the type in an object is measured.
#[derive(Clone, Copy)]
struct Counting {
    /// Measures type in perspective.
    projected: ProjectedBounds,
    /// The full reach of character paint, as in a Repeater ([`placed_type_reach`]).
    paint: bool,
    /// As an exporter counts: of a clip group, only the clipping path, of a compound shape, what its area
    /// shows ([`united_type`]), and the art that placed files paint past their boxes
    /// ([`crate::file_art_box`]).
    clips: bool,
    /// In an envelope, which can make shapes of the paint in a compound shape ([`united_type`]).
    bent: bool,
    /// In an object that can place type unevenly ([`stretches_type`]), or in more than one envelope,
    /// where the character strokes of type in a compound shape count.
    stretched: bool,
    /// In an object whose members join one area ([`clipping_type_in`]).
    joined: bool,
    /// In a clipping path, where [`clipping_type`] hides the symbol instances that count for nothing.
    /// The hidden keys of a blend elsewhere count, as its steps are drawn.
    clipping: bool,
    /// How many more inline graphics can draw inside one another ([`MAX_INLINE_DEPTH`]).
    inlines: u32,
}

impl Counting {
    /// Counts type outside any other object, with `clips` as clip groups and compound shapes show it.
    fn new(projected: ProjectedBounds, clips: bool) -> Self {
        Self { projected, paint: false, clips, bent: false, stretched: false, joined: false, clipping: false, inlines: MAX_INLINE_DEPTH }
    }

    /// The name [`SymbolBoxes::measured_width`] keeps the reach of type in a symbol's art under.
    fn kind(self) -> &'static str {
        let kinds = match (self.paint, self.clips, self.bent, self.joined) {
            (false, false, ..) => kinds!("type reach"),
            (true, false, ..) => kinds!("type paint reach"),
            (false, true, false, false) => kinds!("clipped type reach"),
            (true, true, false, false) => kinds!("clipped type paint reach"),
            (false, true, true, false) => kinds!("bent clipped type reach"),
            (true, true, true, false) => kinds!("bent clipped type paint reach"),
            (false, true, false, true) => kinds!("joined clipped type reach"),
            (true, true, false, true) => kinds!("joined clipped type paint reach"),
            (false, true, true, true) => kinds!("joined bent clipped type reach"),
            (true, true, true, true) => kinds!("joined bent clipped type paint reach"),
        };
        kinds[self.inlines as usize]
    }

    /// As [`Self::kind`], for the art of an inline graphic.
    fn inline_kind(self) -> &'static str {
        let kinds = if self.clips { kinds!("clipped inline reach") } else { kinds!("inline reach") };
        kinds[self.inlines as usize]
    }

    /// As [`Self::kind`], for the art of an instance that only moves it ([`only_moves_art`]).
    fn moved_kind(self) -> &'static str {
        let kinds = match (self.clips, self.joined) {
            (false, false) => kinds!("moved reach"),
            (true, false) => kinds!("clipped moved reach"),
            (false, true) => kinds!("joined moved reach"),
            (true, true) => kinds!("joined clipped moved reach"),
        };
        kinds[self.inlines as usize]
    }
}

/// Whether type `t` can draw underline or strikethrough bars: type on a path and vertical type draw
/// none ([`vectorcraft_text::decorations`]).
pub fn has_bars(t: &TextObject) -> bool {
    !t.vertical && !matches!(t.kind, TextKind::OnPath { .. }) && t.runs.iter().any(|r| r.style.underline || r.style.strikethrough)
}

/// Whether `n` is type that can paint more than its letters: underline or strikethrough bars, a frame or
/// path with paint of its own, or inline graphics.
pub fn paints_beside_letters(n: &Node) -> bool {
    matches!(&n.kind, NodeKind::Text(t) if has_bars(t) || t.runs.iter().any(|r| r.inline.is_some())) || crate::has_painted_type_frame(n)
}

/// The box of type `t`'s glyphs and lines in text space (its layout bounds, else laid out now),
/// with its underline and strikethrough bars. The bars follow a baseline shift and run under
/// trailing spaces, so they can stand outside the layout bounds: they come from the cached ink
/// ([`TextObject::ink`]), and type that has bars and no cached ink is laid out.
pub(crate) fn laid_box(t: &TextObject) -> Rect {
    if !has_bars(t) {
        return t.cached_bounds.unwrap_or_else(|| vectorcraft_text::laid_out(t).bounds);
    }
    let (bounds, ink) = match (t.cached_bounds, t.ink()) {
        (Some(bounds), Some(ink)) => (bounds, ink),
        (cached, _) => {
            let (laid, ink) = vectorcraft_text::layout_and_ink(FontDb::global(), t);
            (cached.unwrap_or(laid.bounds), ink)
        }
    };
    ink.map_or(bounds, |ink| bounds.union(ink))
}

/// The box of type `t`'s glyphs as laid out, with its underline and strikethrough bars, grown by
/// its characters' strokes, miter spikes included, the strokes in its inline graphics
/// ([`SymbolBoxes::inline_outset`]), and by `outset`: on a path they stand above it and run past its
/// ends, in an area they can hang past its frame, where its own box ([`Node::visual_bounds_with`])
/// doesn't. The box also holds what the type in `t`'s inline graphics paints past them.
pub fn glyphs_box(symbols: &SymbolBoxes, t: &TextObject, outset: f64) -> Option<Rect> {
    glyphs_box_in(symbols, t, outset, Counting::new(OUTLINED, false))
}

/// [`glyphs_box`], with the type in inline graphics measured as `counting` says.
fn glyphs_box_in(symbols: &SymbolBoxes, t: &TextObject, outset: f64, counting: Counting) -> Option<Rect> {
    // Type that is not laid out yet is laid out once, for its box and the size it is drawn at.
    let laid = t.cached_bounds.is_none().then(|| {
        let (layout, ink) = vectorcraft_text::layout_and_ink(FontDb::global(), t);
        let mut laid = t.clone();
        laid.cached_bounds = Some(layout.bounds);
        laid.cached_ink = Some((layout.bounds, ink));
        laid.cache_fit(layout.fit_scale);
        laid
    });
    let t = laid.as_ref().unwrap_or(t);
    let b = laid_box(t);
    let strokes = symbols.inline_outset(t);
    let o = outset.max(t.char_paint_reach()).max(strokes);
    let glyphs = (b.width() > 0.0 || b.height() > 0.0).then(|| t.xf.transform_rect_bbox(b).inflate(o, o));
    // The type in a graphic reaches past the art's bounds, and the strokes of that art past the room
    // those bounds take, so the two add up.
    let drawn = |i: &ReachingInline| (t.xf * i.xf).transform_rect_bbox(i.bounds.inflate(i.past, i.past)).inflate(strokes, strokes);
    reaching_inlines(symbols, &symbols.document().inline_bounds(), t, counting)
        .iter()
        .fold(glyphs, |acc, i| craft_geom::union_opt(acc, Some(drawn(i))))
}

/// An inline graphic whose symbol's art holds type that paints past the art's visual bounds. The
/// glyphs and their character strokes stretch with the art, so the reach does too. The other strokes
/// in the art keep their weight at its natural size, which [`SymbolBoxes::inline_outset`] measures.
struct ReachingInline {
    /// The art's visual bounds at its natural size ([`vectorcraft_doc::Document::symbol_natural_xf`]).
    bounds: Rect,
    /// How far the type can paint past them, at that size.
    past: f64,
    /// Places the art in text space.
    xf: Affine,
    /// The run's font size and the graphic's scale, whose product `xf` scales the art by.
    size: f64,
    scale: f64,
}

/// How far type in the art of the symbol `name`, shown as one of [`Counting::inlines`] more inline
/// graphics, can paint past the art's visual bounds at its natural size. The art draws even when an
/// instance in it can't be placed ([`SymbolBoxes::measure_art`]).
fn inline_past(symbols: &SymbolBoxes, name: &str, counting: Counting) -> f64 {
    let Some(inlines) = counting.inlines.checked_sub(1) else { return 0.0 };
    let inside = Counting { inlines, ..Counting::new(OUTLINED, counting.clips) };
    let measure = || {
        let stretch = max_stretch(symbols.document().symbol_natural_xf(name));
        symbols.symbol(name).map(|s| reach_within(symbols, &s.art, inside) * stretch)
    };
    symbols.measured_width(inside.inline_kind(), name, measure).unwrap_or(0.0)
}

/// The inline graphics of `t` that type in their art reaches past, their art measured by `bounds`.
/// `t` is laid out only when it has one.
fn reaching_inlines(symbols: &SymbolBoxes, bounds: &InlineBounds, t: &TextObject, counting: Counting) -> Vec<ReachingInline> {
    let past = |name: &str| inline_past(symbols, name, counting);
    if !t.runs.iter().filter_map(|r| r.inline.as_ref()).any(|art| past(&art.symbol) > 0.0) {
        return vec![];
    }
    let t = bounds.resolve(t);
    let layout = vectorcraft_text::laid_out(&t);
    let placed = layout.inlines.iter().filter_map(|inline| {
        let run = t.runs.get(inline.run)?;
        let art = run.inline.as_ref()?;
        let past = Some(past(&art.symbol)).filter(|past| *past > 0.0)?;
        Some(ReachingInline { bounds: art.bounds?, past, xf: inline.xf, size: run.style.size, scale: art.safe_scale() })
    });
    placed.collect()
}

/// How far `outer` reaches past `inner` on its farthest side: 0 when either has no box, and for
/// differences that only rounding makes.
pub fn past_box(outer: Option<Rect>, inner: Option<Rect>) -> f64 {
    let (Some(o), Some(i)) = (outer, inner) else { return 0.0 };
    let past = [i.x0 - o.x0, i.y0 - o.y0, o.x1 - i.x1, o.y1 - i.y1].into_iter().fold(0.0, f64::max);
    if past > 1e-6 { past } else { 0.0 }
}

/// How far the glyphs and inline graphics of type `n` and their strokes can paint past its visual
/// bounds, which leave out the strokes' miter spikes, the glyphs outside a type area or off a type
/// path, and the underline and strikethrough bars outside its lines ([`glyphs_box`]). Type in
/// perspective is measured by its outlines (`projected`). 0 for any other kind of object.
pub fn type_reach_past(symbols: &SymbolBoxes, n: &Node, projected: ProjectedBounds) -> f64 {
    reach_past(symbols, n, Counting::new(projected, false))
}

/// [`type_reach_past`], measured as `counting` says.
fn reach_past(symbols: &SymbolBoxes, n: &Node, counting: Counting) -> f64 {
    let NodeKind::Text(t) = &n.kind else { return 0.0 };
    let drawn = if n.projection().is_some() { (counting.projected)(symbols, n) } else { glyphs_box_in(symbols, t, n.appearance.outset(), counting) };
    past_box(drawn, n.visual_bounds_with(symbols))
}

/// Clipping path `n` to measure for what the clip shows ([`type_reach_past`]). Type clips by its
/// glyphs alone ([`crate::clip_outline`]), so of its underline and strikethrough bars only those
/// that a stroke paints count, as strokes are not clipped ([`Node::clip_paint`]): every bar when the
/// type has a stroke of its own, else those of the characters with one. The type in a group, layer,
/// blend, repeat, envelope or intertwined object that clips paints nothing, so neither its bars nor
/// its fills and strokes count, and symbol instances there add nothing to the region. An Outline
/// Stroke effect takes the strokes into the region, so type under one keeps them.
pub fn clipping_type(n: &Node) -> Cow<'_, Node> {
    let own_stroke = |i: &AppearanceItem| matches!(i, AppearanceItem::Stroke(s) if s.visible && !s.paint.is_none() && s.width > 0.0);
    match &n.kind {
        NodeKind::Text(_) if n.appearance.items.iter().any(own_stroke) => Cow::Borrowed(n),
        NodeKind::Text(_) => Kept { bars: |r| r.style.has_stroke(), paint: true }.of(n),
        _ => Kept { bars: |_| false, paint: false }.of(n),
    }
}

/// [`clipping_type`] of a clipping path that the objects around it can have `joined`: a compound
/// shape and a group or layer with a Pathfinder effect ([`crate::has_pathfinder`]) join the members
/// of a clip group to their area, where the strokes of type placed unevenly are shapes, so all
/// strokes and symbol instances in a group that clips count. An envelope around the clip bends the
/// glyphs of clipping type without its bars ([`crate::clipping_text_runs`]), so the same bars count
/// there.
pub fn clipping_type_in(n: &Node, joined: bool) -> Cow<'_, Node> {
    if joined && !matches!(n.kind, NodeKind::Text(_)) { without_bars(n) } else { clipping_type(n) }
}

/// `n` without the underline and strikethrough bars of its type, that in groups, layers, blends,
/// repeats and intertwined objects included. Envelopes and symbol instances keep theirs.
pub fn without_bars(n: &Node) -> Cow<'_, Node> {
    Kept { bars: |_| false, paint: true }.of(n)
}

/// What an object to measure keeps of the type in it.
#[derive(Clone, Copy)]
struct Kept {
    /// Whether a run keeps its underline and strikethrough bars.
    bars: fn(&TextRun) -> bool,
    /// Whether type keeps its fills and strokes, those of its characters and of its type path, and
    /// symbol instances stay.
    paint: bool,
}

impl Kept {
    /// `n` with only what is kept, borrowed when that is all of it.
    fn of(self, n: &Node) -> Cow<'_, Node> {
        if !self.leaves_out(n) {
            return Cow::Borrowed(n);
        }
        let mut n = n.clone();
        self.strip(&mut n);
        Cow::Owned(n)
    }

    /// What is kept in `n` and its members.
    fn within(self, n: &Node) -> Self {
        let paint = self.paint || crate::reshape::keeps_strokes(&n.appearance.effects);
        match n.kind {
            // Its shape is placed by the box of its contents with their bars.
            NodeKind::Envelope { .. } => Self { bars: |_| true, paint },
            _ => Self { paint, ..self },
        }
    }

    fn drops_bars(self, r: &TextRun) -> bool {
        (r.style.underline || r.style.strikethrough) && !(self.bars)(r)
    }

    fn leaves_out(self, n: &Node) -> bool {
        let kept = self.within(n);
        match &n.kind {
            NodeKind::Text(t) => {
                let painted = || !n.appearance.items.is_empty() || t.type_path_paint.is_some() || t.runs.iter().any(|r| r.style.has_stroke());
                t.runs.iter().any(|r| kept.drops_bars(r)) || (!kept.paint && painted())
            }
            NodeKind::SymbolInstance { .. } => !kept.paint && n.visible,
            _ => n.children().is_some_and(|children| children.iter().any(|c| kept.leaves_out(c))),
        }
    }

    fn strip(self, n: &mut Node) {
        let kept = self.within(n);
        match &mut n.kind {
            NodeKind::Text(t) => {
                if t.runs.iter().any(|r| kept.drops_bars(r)) {
                    for r in t.runs.iter_mut().filter(|r| kept.drops_bars(r)) {
                        (r.style.underline, r.style.strikethrough) = (false, false);
                    }
                    // The ink measured with every bar.
                    t.cached_ink = None;
                }
                if !kept.paint {
                    t.runs.iter_mut().for_each(|r| r.style.stroke = Paint::None);
                    t.type_path_paint = None;
                    n.appearance.items.clear();
                }
            }
            // Hidden, it keeps its box, which an envelope and a repeat place the type beside it by.
            NodeKind::SymbolInstance { .. } if !kept.paint => n.visible = false,
            _ => {
                let members = n.children_mut().into_iter().flatten().filter(|c| kept.leaves_out(c));
                members.for_each(|c| kept.strip(Arc::make_mut(c)));
            }
        }
    }
}

/// Can `n`, a symbol instance or a Repeater, place the type in it with a transform that is not a
/// similarity? That makes the strokes of the characters shapes of their own
/// ([`crate::paint_type_piece`]), which join the area of a compound shape in `n`.
pub fn stretches_type(n: &Node) -> bool {
    match &n.kind {
        NodeKind::SymbolInstance { .. } => true,
        NodeKind::Repeat(r) => matches!(r.kind, RepeatKind::Repeater(_)),
        _ => false,
    }
}

/// Compound shape `n` to measure for what it draws: its area is made of its members' shapes and
/// painted by its own fills and strokes, so the character strokes of the type in it do not count. Any
/// other object is given as it is, and so is a compound shape whose area could take in such strokes or
/// not be made:
///
/// - one with clip groups, compound shapes, live objects, symbol instances, inline graphics, effects or
///   perspective in it, or a geometry or Pathfinder effect of its own;
/// - when `bent`, one with strokes of paths, gradients or patterns in it, as an envelope with Distort
///   Appearance can make any number of shapes of them;
/// - one with so many shapes that the area could pass the budget of a live Pathfinder
///   ([`crate::pathfinder_within_budget`]) where a live object places or, when `bent`, bends it: past
///   that, the members are drawn as they are.
///
/// Type placed unevenly keeps its strokes, as they are shapes of the area ([`stretches_type`]). No
/// area is made here; the type is outlined only when it has strokes to leave out.
pub fn united_type<'n>(doc: &Document, n: &'n Node, bent: bool) -> Cow<'n, Node> {
    fn effected(n: &Node) -> bool {
        let shown = |effects: &[Effect]| effects.iter().any(|e| e.visible);
        shown(&n.appearance.effects) || n.appearance.items.iter().any(|i| shown(i.effects()))
    }
    fn is_plain(n: &Node) -> bool {
        !n.visible
            || !effected(n)
                && n.projection().is_none()
                && match &n.kind {
                    NodeKind::Path { .. } | NodeKind::Compound { .. } => true,
                    NodeKind::Text(t) => t.runs.iter().all(|r| r.inline.is_none()),
                    NodeKind::Group { children, clip: false } => !n.is_compound_shape() && children.iter().all(|c| is_plain(c)),
                    _ => false,
                }
    }
    // Can an envelope with Distort Appearance make shapes of the strokes, gradients and patterns in `n`?
    fn paint_bends(n: &Node) -> bool {
        let flat = |p: &Paint| matches!(p, Paint::None | Paint::Solid { .. });
        let own = n.appearance.items.iter().any(|i| i.visible() && if i.is_fill() { !flat(i.paint()) } else { !i.paint().is_none() });
        own || match &n.kind {
            NodeKind::Text(t) => t.type_path_paint.is_some() || t.runs.iter().any(|r| !flat(&r.style.fill) || !flat(&r.style.stroke)),
            NodeKind::Group { children, .. } => children.iter().any(|c| paint_bends(c)),
            _ => false,
        }
    }
    fn holds_stroke(n: &Node) -> bool {
        match &n.kind {
            NodeKind::Text(t) => crate::reshape::is_similarity(t.xf) && t.runs.iter().any(|r| r.style.has_stroke()),
            NodeKind::Group { children, .. } => children.iter().any(|c| holds_stroke(c)),
            _ => false,
        }
    }
    fn drop_strokes(n: &mut Node) {
        match &mut n.kind {
            NodeKind::Text(t) => t.runs.iter_mut().for_each(|r| r.style.stroke = Paint::None),
            _ => n.children_mut().into_iter().flatten().filter(|c| holds_stroke(c)).for_each(|c| drop_strokes(Arc::make_mut(c))),
        }
    }
    let changed = |e: &Effect| e.visible && (crate::is_geometry(&e.id) || crate::is_pathfinder(&e.id));
    let members = n.children().map_or(&[][..], |c| c.as_slice());
    if !n.is_compound_shape() || n.appearance.effects.iter().any(changed) || !holds_stroke(n) || !members.iter().all(|c| is_plain(c)) {
        return Cow::Borrowed(n);
    }
    if bent && members.iter().any(|c| paint_bends(c)) {
        return Cow::Borrowed(n);
    }
    let hook = |c: &Node| crate::outline_object(Some(doc), c);
    // Each member is outlined only while those before it are within the budget.
    let leaves = members.iter().flat_map(|c| crate::member_leaves(Some(doc), c, Some(&hook)));
    if !crate::group::within_budget_anywhere(leaves, if bent { live::MAX_WARP_PIECES } else { 1 }) {
        return Cow::Borrowed(n);
    }
    let mut n = n.clone();
    drop_strokes(&mut n);
    Cow::Owned(n)
}

/// The objects in `n` whose type counts: the source art of a Repeat, and with `clips` only the
/// clipping path of a clip group or clipping layer.
fn counted_children(n: &Node, clips: bool) -> &[Arc<Node>] {
    match &n.kind {
        NodeKind::Repeat(r) => r.repeated(),
        _ if clips && n.clips() => n.clipping_path().map(std::slice::from_ref).unwrap_or_default(),
        _ => n.children().map_or(&[][..], |c| c.as_slice()),
    }
}

/// Visits `n` and the objects in it that count ([`counted_children`]), at any depth, with `clips` the
/// clipping paths as they clip ([`clipping_type_in`]), `joined` by the objects around `n`. `f` takes
/// whether each one is joined. The symbol instances that a clip hides do not count, nor do hidden
/// instances when `clipping`, in a clipping path around `n`.
fn walk_counted(n: &Node, clips: bool, joined: bool, clipping: bool, f: &mut impl FnMut(&Node, bool)) {
    if hidden_by_clip(n, clipping) {
        return;
    }
    let joined = joined || crate::has_pathfinder(n);
    f(n, joined);
    let clip = clips && n.clips();
    let clipping = if clip { !joined } else { clipping };
    for c in counted_children(n, clips) {
        let c = if clip { clipping_type_in(c, joined) } else { Cow::Borrowed(&**c) };
        walk_counted(&c, clips, joined, clipping, f);
    }
}

/// Is `n` a symbol instance that counts for nothing, hidden in a clipping path ([`clipping_type`])?
fn hidden_by_clip(n: &Node, clipping: bool) -> bool {
    clipping && !n.visible && matches!(n.kind, NodeKind::SymbolInstance { .. })
}

/// Whether the object at `path` in symbol art `art` counts ([`counted_children`]).
fn counts_at<'a>(art: &'a Node, path: &[u32], clips: bool) -> bool {
    let counted = |n: &'a Node, i: usize| match n.clipping_path_index().filter(|_| clips) {
        Some(at) => n.clipping_path().filter(|_| at == i),
        None => counted_children(n, clips).get(i),
    };
    path.iter().try_fold(art, |n, &i| counted(n, i as usize).map(|c| &**c)).is_some()
}

/// Bounds the character strokes of interpolated type using the largest weight, stroke shape
/// factor, contour margin and transform stretch among the keys, and the type in its inline graphics
/// using their largest reach and scale and the largest font size of any run. A step interpolates the
/// font sizes and takes the graphic and its scale from one key. With `clips`, of a clip group only
/// the clipping path counts: the steps between clip groups clip as well. The type in a compound shape
/// counts with its strokes: a step between compound shapes can hold more than a live Pathfinder takes
/// ([`crate::group::PATHFINDER_MAX_SEGMENTS`]), and then paints its members, strokes included. `joined`
/// as in [`clipping_type_in`].
pub fn blend_type_reach(symbols: &SymbolBoxes, n: &Node, clips: bool, joined: bool) -> f64 {
    blend_reach(symbols, n, Counting { joined, ..Counting::new(OUTLINED, clips) })
}

/// [`blend_type_reach`], measured as `counting` says.
fn blend_reach(symbols: &SymbolBoxes, n: &Node, counting: Counting) -> f64 {
    let (mut weight, mut factor, mut contour, mut stretch) = (0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64);
    let (mut inline, mut size, mut scale) = (0.0_f64, 0.0_f64, 0.0_f64);
    let mut stroked = false;
    let bounds = symbols.document().inline_bounds();
    walk_counted(n, counting.clips, counting.joined, false, &mut |c, _| {
        let NodeKind::Text(t) = &c.kind else { return };
        stretch = stretch.max(max_stretch(t.xf));
        let t = bounds.resolve(t);
        for i in reaching_inlines(symbols, &bounds, &t, counting).into_iter().filter(|i| i.size > 0.0) {
            inline = inline.max(i.past * max_stretch(i.xf) / (i.size * i.scale));
        }
        for r in &t.runs {
            size = size.max(r.style.size);
            // A graphic that the key has no room for can fit in a step. Its art is as tall as the
            // font size times its scale.
            if let Some(art) = &r.inline
                && let past = inline_past(symbols, &art.symbol, counting)
                && past > 0.0
                && let Some(b) = art.bounds.filter(|b| b.height() > 1e-9)
            {
                inline = inline.max(past / b.height());
                scale = scale.max(art.safe_scale());
            }
            stroked |= r.style.has_stroke();
            let mut stroke = r.style.stroke_layer();
            weight = weight.max(stroke.width);
            contour = contour.max(stroke.paint.contour_outset());
            stroke.width = 1.0;
            stroke.paint = Paint::None;
            factor = factor.max(stroke.reach());
        }
    });
    // The interpolated scale and shear stretch at most as much as the largest key stretch.
    // Rotation preserves that stretch, and the glyphs' square margin extends √2 times its radius.
    let characters = if stroked { weight * factor + contour } else { 0.0 };
    characters.max(inline * size * scale) * stretch * std::f64::consts::SQRT_2
}

/// Bounds how far the type in symbol art can paint past the steps between the symbol instances in
/// blend `n`. A step shows the symbol of the nearer key at a size between the keys, so it can draw
/// the art of one key nearly as large as the other key is. `art_reach` gives how far the type in the
/// art of an instance paints at the size of the art, with whether the instance is joined
/// ([`clipping_type_in`]). `clips` and `joined` as in [`blend_type_reach`]; with `clipping`, `n` is in
/// a clipping path, where hidden instances count for nothing.
pub fn blend_instance_reach(
    symbols: &SymbolBoxes,
    n: &Node,
    clips: bool,
    joined: bool,
    clipping: bool,
    art_reach: impl Fn(&Node, bool) -> f64,
) -> f64 {
    let mut keys: Vec<(Node, f64)> = vec![];
    // The box of the points that the keys place the origin of their symbols at.
    let mut origins: Option<Rect> = None;
    let (mut stretch, mut turns) = (0.0_f64, false);
    let (mut shear, mut least_height, mut upright, mut mirrored) = (0.0_f64, f64::INFINITY, false, false);
    walk_counted(n, clips, joined, clipping, &mut |c, joined| {
        let NodeKind::SymbolInstance { xf, .. } = &c.kind else { return };
        let [a, b, c0, d0, ..] = xf.as_coeffs();
        let origin = xf.translation().to_point();
        origins = Some(origins.map_or(Rect::from_points(origin, origin), |b| b.union_pt(origin)));
        stretch = stretch.max(max_stretch(*xf));
        turns |= a < 0.0 || b != 0.0 || c0 != 0.0;
        let (width, area) = (a.hypot(b), xf.determinant());
        if width > 1e-9 && area.abs() > 1e-9 * width {
            shear = shear.max((a * c0 + b * d0).abs() / width);
            least_height = least_height.min(area.abs() / width);
            upright |= area > 0.0;
            mirrored |= area < 0.0;
        }
        let reach = art_reach(c, joined);
        if reach > 0.0 {
            keys.push((c.clone(), reach));
        }
    });
    if upright && mirrored {
        // A step between them can have next to no height.
        least_height = 0.0;
    }
    // The shear of an instance of a 9-slice symbol, in proportion to its height, applies to the sized
    // cells. Below the height that the outer cells fill, they shrink with the instance.
    let sheared = |symbol: &str| {
        let doc = symbols.document();
        let Some(guides) = doc.symbol_nine_slice(symbol).filter(|_| shear > 0.0) else { return 1.0 };
        let [_, _, _, natural, _, _] = doc.symbol_natural_xf(symbol).as_coeffs();
        let filled = (guides.top + guides.bottom).clamp(0.0, 1.0) * natural.abs();
        let height = least_height.max(filled.min(stretch));
        if height > 1e-9 { 1.0 + shear / height } else { 1.0 }
    };
    // The scale and shear of a step stretch at most as much as those of the most stretched key, and no
    // cell of a 9-slice symbol shrinks when the instance grows. A step that is turned takes the
    // corners of the type's box up to √2 as far.
    let corners = if turns { std::f64::consts::SQRT_2 } else { 1.0 };
    let reach_of = |(key, reach): &(Node, f64)| {
        let NodeKind::SymbolInstance { symbol, .. } = &key.kind else { return 0.0 };
        let placed = (symbols.placed_stretch(symbol, Affine::scale(stretch)) * sheared(symbol)).max(stretch);
        let reach = reach * placed * corners;
        // A step keeps the perspective of its key and moves toward the other keys, where the
        // perspective can enlarge the art more. This box holds the art of every step, however it turns.
        let steps = || {
            let art = symbols.art_bounds(symbol)?;
            let far = art.x0.abs().max(art.x1.abs()).hypot(art.y0.abs().max(art.y1.abs())) * placed;
            past_in_perspective(key, origins?.inflate(far, far), reach)
        };
        reach_in_perspective(symbols, key, reach).max(steps().unwrap_or(0.0))
    };
    keys.iter().map(reach_of).fold(0.0, f64::max)
}

/// How far `b` grown by `reach` passes `b` itself on the farthest side when the perspective of `n`
/// draws both, or `None` without a perspective and when it sends a corner of either to infinity.
fn past_in_perspective(n: &Node, b: Rect, reach: f64) -> Option<f64> {
    let h = n.projection()?;
    Some(past_box(Some(h.map_rect_bbox(b.inflate(reach, reach))?), Some(h.map_rect_bbox(b)?)))
}

/// `reach`, how far type can paint past the flat box of symbol instance `n`, as the perspective of
/// `n` draws it: how far the grown box, drawn in perspective, passes the box itself, and at least
/// `reach`, as strokes keep their weight in perspective. `reach` for an instance that is not in
/// perspective, and when the perspective sends a corner of either box to infinity.
fn reach_in_perspective(symbols: &SymbolBoxes, n: &Node, reach: f64) -> f64 {
    if reach <= 0.0 || n.projection().is_none() {
        return reach;
    }
    let mut flat = n.clone();
    flat.extras_mut().perspective = None;
    let past = flat.geometric_bounds_with(symbols).and_then(|b| past_in_perspective(n, b, reach));
    past.map_or(reach, |past| past.max(reach))
}

/// How far type in `n` can paint past its own geometric bounds when it, or its characters without
/// its own or its type path's fills and strokes, paint past its visual bounds ([`type_reach_past`]),
/// else 0. The reach of type in symbol art is cached per symbol, enlarged to include type changed
/// by the instance's overrides, and stretched as the instance
/// places it ([`SymbolBoxes::placed_stretch`]). Repeat copies stretch it as they are placed
/// ([`vectorcraft_doc::RepeatSpec::reach_of_copies`]). A Repeater counts the full reach of character
/// paint because its copies scale the strokes while its visual bounds keep the source margin.
/// Copies, spine-aligned steps and instances that don't keep the axes can turn it, which takes the
/// corners of its box up to √2 as far. The copies are laid out but not made, except those that show
/// how far 9-slice guides stretch the source of a Repeater. Every member of a clip group counts, as
/// Outline view draws them past the clip.
pub fn placed_type_reach(symbols: &SymbolBoxes, n: &Node, projected: ProjectedBounds) -> f64 {
    placed_type_reach_inner(symbols, n, Counting::new(projected, false))
}

/// [`placed_type_reach_inner`] of `n`, a member of another object.
fn member_type_reach(symbols: &SymbolBoxes, n: &Node, counting: Counting) -> f64 {
    if hidden_by_clip(n, counting.clipping) {
        return 0.0;
    }
    placed_type_reach_inner(symbols, n, counting)
}

/// How far the type in the art of symbol instance `n` can paint past its own bounds
/// ([`placed_type_reach`]), at the size of the art, with the type that the instance's overrides change.
fn instance_art_reach(symbols: &SymbolBoxes, n: &Node, counting: Counting) -> f64 {
    let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { return 0.0 };
    // An instance can stretch its art, whatever it is measured for, as the reach is kept for all of them.
    let counting = Counting { stretched: true, clipping: false, ..counting };
    let measure = || symbols.measure_art(symbol, |art| placed_type_reach_inner(symbols, art, counting));
    let reach = symbols.measured_width(counting.kind(), symbol, measure).unwrap_or(0.0);
    let overrides = &n.extras().symbol_overrides;
    if overrides.is_empty() {
        return reach;
    }
    // Override paths step through groups and layers only, so they cannot change type inside a live object or nested instance.
    symbols
        .measure_art(symbol, |art| {
            // A copy of a clipped object no longer shows the clip it is in.
            let counted = overrides.iter().filter(|o| counts_at(art, &o.path, counting.clips));
            counted
                .flat_map(|o| changed_parts(art, std::slice::from_ref(o)))
                .filter(|part| matches!(part.kind, NodeKind::Text(_)))
                .map(|part| placed_type_reach_inner(symbols, &part, counting))
                .fold(reach, f64::max)
        })
        .unwrap_or(0.0)
}

fn placed_type_reach_inner(symbols: &SymbolBoxes, n: &Node, counting: Counting) -> f64 {
    let (stretched, joined) = (counting.stretched || stretches_type(n), counting.joined || crate::has_pathfinder(n));
    let counting = Counting { stretched, joined, ..counting };
    let Counting { projected, paint: count_paint, clips, bent, .. } = counting;
    let members = |nodes: &[Arc<Node>]| nodes.iter().map(|c| member_type_reach(symbols, c, counting)).fold(0.0, f64::max);
    match &n.kind {
        NodeKind::Text(t) => {
            let past = if count_paint { 0.0 } else { reach_past(symbols, n, counting) };
            if past > 0.0 {
                // The visual bounds hold the strokes' weight, which the copies of a Repeat stretch as well.
                past + past_box(n.visual_bounds_with(symbols), n.geometric_bounds_with(symbols))
            } else if (count_paint && (!n.appearance.items.is_empty() || t.type_path_paint.is_some()))
                || n.appearance.outset() > 0.0
                || (n.projection().is_none() && t.type_path_outset() > 0.0)
            {
                // The type's own strokes and type path strokes keep their weight in a symbol
                // instance or Repeater that scales the characters' strokes.
                // Measure the characters alone.
                let mut characters = n.clone();
                characters.appearance.items.clear();
                if let NodeKind::Text(t) = &mut characters.kind {
                    t.type_path_paint = None;
                }
                placed_type_reach_inner(symbols, &characters, counting)
            } else if count_paint {
                let drawn = if n.projection().is_some() { projected(symbols, n) } else { glyphs_box_in(symbols, t, 0.0, counting) };
                past_box(drawn, n.geometric_bounds_with(symbols))
            } else {
                0.0
            }
        }
        NodeKind::SymbolInstance { symbol, xf } => {
            let [a, b, c, d, _, _] = xf.as_coeffs();
            let keeps_axes = (b == 0.0 && c == 0.0) || (a == 0.0 && d == 0.0);
            let corners = if keeps_axes { 1.0 } else { std::f64::consts::SQRT_2 };
            let reach = instance_art_reach(symbols, n, counting) * symbols.placed_stretch(symbol, *xf) * corners;
            reach_in_perspective(symbols, n, reach)
        }
        NodeKind::Repeat(r) => {
            let counting = Counting { paint: count_paint || matches!(&r.kind, RepeatKind::Repeater(_)), ..counting };
            r.reach_of_copies(symbols, |c| member_type_reach(symbols, c, counting)) * std::f64::consts::SQRT_2
        }
        NodeKind::Blend { children, spec } => {
            let art_reach = |c: &Node, joined: bool| instance_art_reach(symbols, c, Counting { joined, ..counting });
            let instances = blend_instance_reach(symbols, n, clips, joined, counting.clipping, art_reach);
            let reach = members(children).max(blend_reach(symbols, n, counting)).max(instances);
            if spec.orientation == BlendOrientation::AlignToPath { reach * std::f64::consts::SQRT_2 } else { reach }
        }
        NodeKind::Envelope { content, .. } => {
            let counting = Counting { bent: true, stretched: stretched || bent, ..counting };
            content.iter().map(|c| member_type_reach(symbols, c, counting)).fold(0.0, f64::max)
        }
        NodeKind::Group { clip: true, .. } | NodeKind::Layer { clip: true, .. } if clips => n.clipping_path().map_or(0.0, |c| {
            let counting = Counting { clipping: !joined, ..counting };
            member_type_reach(symbols, &clipping_type_in(c, joined), counting)
        }),
        // The art of a placed file stretches with the objects around it, as letters do.
        NodeKind::PlacedDocument(p) if clips => crate::file_reach::file_reach(symbols, p),
        _ if clips && !stretched && n.is_compound_shape() => members(counted_children(&united_type(symbols.document(), n, bent), clips)),
        _ => members(counted_children(n, clips)),
    }
}

/// Does symbol instance `n` draw its symbol's art moved and otherwise unchanged: without scaling or
/// turning it or scaling its strokes, 9-slice guides, overrides or a perspective of its own?
fn only_moves_art(symbols: &SymbolBoxes, n: &Node) -> bool {
    let NodeKind::SymbolInstance { symbol, xf } = &n.kind else { return false };
    let [a, b, c, d, _, _] = xf.as_coeffs();
    (a, b, c, d) == (1.0, 0.0, 0.0, 1.0)
        && n.art_stroke_scale() == 1.0
        && n.extras().symbol_overrides.is_empty()
        && n.projection().is_none()
        && symbols.slice_map(symbol, *xf).is_none()
}

/// How far type in `n`, and the art of the files placed in it, can paint past the visual bounds of `n`,
/// for an exporter that leaves out what does not reach its page: that of type itself
/// ([`type_reach_past`]), of type in symbol art and live objects as `n` places it
/// ([`placed_type_reach`]), and the largest of the members of other objects. An instance that only
/// moves its symbol's art has the visual box of the art ([`only_moves_art`]), so its type counts as in
/// the art itself. Of a group or layer with a clipping path, in symbol art and live objects too, only
/// the clipping path counts, as the clip keeps its members' type inside it. That holds for a format
/// without clipping too: a clip group whose clipping path is off the page shows nothing on it. The
/// character strokes of the type in a compound shape do not count where its area leaves them out
/// ([`united_type`]). A placed file counts when its art paints past the box that the file is placed by
/// ([`crate::file_art_box`]), in a document that has it mounted.
pub fn type_reach_within(symbols: &SymbolBoxes, n: &Node) -> f64 {
    reach_within(symbols, n, Counting::new(OUTLINED, true))
}

/// [`type_reach_within`] of `n`, in the objects that `counting` tells of.
fn reach_within(symbols: &SymbolBoxes, n: &Node, counting: Counting) -> f64 {
    let united = if counting.clips { united_type(symbols.document(), n, false) } else { Cow::Borrowed(n) };
    let counting = Counting { joined: counting.joined || crate::has_pathfinder(n), ..counting };
    let members = match &united.kind {
        NodeKind::Text(_) => return reach_past(symbols, n, counting),
        NodeKind::SymbolInstance { symbol, .. } if only_moves_art(symbols, n) && !hidden_by_clip(n, counting.clipping) => {
            // The reach is kept for all the instances that only move the art, in clipping paths too.
            let counting = Counting { clipping: false, ..counting };
            let measure = || symbols.measure_art(symbol, |art| reach_within(symbols, art, counting));
            return symbols.measured_width(counting.moved_kind(), symbol, measure).unwrap_or(0.0);
        }
        NodeKind::SymbolInstance { .. } => return member_type_reach(symbols, n, counting),
        // The steps between keys that only move their art only move it too.
        NodeKind::Blend { children, spec }
            if spec.orientation != BlendOrientation::AlignToPath
                && n.projection().is_none()
                && !children.is_empty()
                && children.iter().all(|c| only_moves_art(symbols, c)) =>
        {
            children.as_slice()
        }
        _ if live::is_live(n) => return member_type_reach(symbols, n, counting),
        NodeKind::Group { clip: true, .. } | NodeKind::Layer { clip: true, .. } if counting.clips => {
            let clip = united.clipping_path().map(|c| clipping_type_in(c, counting.joined));
            let counting = Counting { clipping: !counting.joined, ..counting };
            return clip.map_or(0.0, |c| reach_within(symbols, &c, counting));
        }
        _ => counted_children(&united, counting.clips),
    };
    members.iter().map(|c| reach_within(symbols, c, counting)).fold(0.0, f64::max)
}
