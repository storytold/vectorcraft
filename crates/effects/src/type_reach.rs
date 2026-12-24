//! How far type can paint past its visual bounds ([`Node::visual_bounds_with`]), which hold the
//! weight of its characters' strokes but not their miter spikes, nor the glyphs outside a type area
//! or off a type path. The canvas and the exporters leave this room around an object before they
//! decide that none of it shows.

use std::sync::Arc;

use craft_geom::{Affine, Rect};
use vectorcraft_doc::color::Paint;
use vectorcraft_doc::image_quad::max_stretch;
use vectorcraft_doc::symbol_overrides::changed_parts;
use vectorcraft_doc::{BlendOrientation, InlineBounds, MAX_INLINE_DEPTH, Node, NodeKind, RepeatKind, SymbolBoxes, TextObject, live};
use vectorcraft_text::FontDb;

/// Measures the art type in perspective draws, for the functions here that take it.
pub type ProjectedBounds = fn(&SymbolBoxes, &Node) -> Option<Rect>;

/// [`ProjectedBounds`] by the outlines of the type.
const OUTLINED: ProjectedBounds = |symbols, n| crate::reshape(Some(symbols.document()), n, None)?.visual_bounds_with(symbols);

/// How the type in an object is measured.
#[derive(Clone, Copy)]
struct Measure {
    /// Measures type in perspective.
    projected: ProjectedBounds,
    /// Count the full reach of character paint, as in a Repeater ([`placed_type_reach`]).
    count_paint: bool,
    /// Of a clip group, count only the clipping path.
    clips: bool,
    /// How many more inline graphics can draw inside one another ([`MAX_INLINE_DEPTH`]).
    inlines: u32,
}

impl Measure {
    fn new(projected: ProjectedBounds, clips: bool) -> Self {
        Self { projected, count_paint: false, clips, inlines: MAX_INLINE_DEPTH }
    }

    /// The name [`SymbolBoxes::measured_width`] keeps the reach of type in a symbol's art under.
    fn kind(self) -> &'static str {
        let kinds = match (self.count_paint, self.clips) {
            (false, false) => REACH,
            (true, false) => PAINT_REACH,
            (false, true) => CLIPPED_REACH,
            (true, true) => CLIPPED_PAINT_REACH,
        };
        kinds[self.inlines as usize]
    }

    /// As [`Self::kind`], for the art of an inline graphic.
    fn inline_kind(self) -> &'static str {
        let kinds = if self.clips { CLIPPED_INLINE_REACH } else { INLINE_REACH };
        kinds[self.inlines as usize]
    }

    /// As [`Self::kind`], for the art of an instance that only moves it ([`only_moves_art`]).
    fn moved_kind(self) -> &'static str {
        let kinds = if self.clips { CLIPPED_MOVED_REACH } else { MOVED_REACH };
        kinds[self.inlines as usize]
    }
}

/// The names a measure of symbol art is kept under, for each number of inline graphics that can
/// still draw inside one another there ([`Measure::inlines`]).
type Kinds = [&'static str; MAX_INLINE_DEPTH as usize + 1];
const REACH: Kinds = ["reach 0", "reach 1", "reach 2", "reach 3", "reach 4"];
const PAINT_REACH: Kinds = ["paint reach 0", "paint reach 1", "paint reach 2", "paint reach 3", "paint reach 4"];
const CLIPPED_REACH: Kinds = ["clipped reach 0", "clipped reach 1", "clipped reach 2", "clipped reach 3", "clipped reach 4"];
const CLIPPED_PAINT_REACH: Kinds =
    ["clipped paint reach 0", "clipped paint reach 1", "clipped paint reach 2", "clipped paint reach 3", "clipped paint reach 4"];
const INLINE_REACH: Kinds = ["inline reach 0", "inline reach 1", "inline reach 2", "inline reach 3", "inline reach 4"];
const CLIPPED_INLINE_REACH: Kinds =
    ["clipped inline reach 0", "clipped inline reach 1", "clipped inline reach 2", "clipped inline reach 3", "clipped inline reach 4"];
const MOVED_REACH: Kinds = ["moved reach 0", "moved reach 1", "moved reach 2", "moved reach 3", "moved reach 4"];
const CLIPPED_MOVED_REACH: Kinds =
    ["clipped moved reach 0", "clipped moved reach 1", "clipped moved reach 2", "clipped moved reach 3", "clipped moved reach 4"];

/// The box of type `t`'s glyphs as laid out (its layout bounds, else laid out now), grown by its
/// characters' strokes, miter spikes included, the strokes in its inline graphics
/// ([`SymbolBoxes::inline_outset`]), and by `outset`: on a path they stand above it and run past its
/// ends, in an area they can hang past its frame, where its own box ([`Node::visual_bounds_with`])
/// doesn't. The box also holds what the type in `t`'s inline graphics paints past them.
pub fn glyphs_box(symbols: &SymbolBoxes, t: &TextObject, outset: f64) -> Option<Rect> {
    glyphs_box_in(symbols, t, outset, Measure::new(OUTLINED, false))
}

/// [`glyphs_box`], with the type in inline graphics measured as `how` says.
fn glyphs_box_in(symbols: &SymbolBoxes, t: &TextObject, outset: f64, how: Measure) -> Option<Rect> {
    let b = t.cached_bounds.unwrap_or_else(|| vectorcraft_text::layout(FontDb::global(), t).bounds);
    let strokes = symbols.inline_outset(t);
    let o = outset.max(t.char_paint_reach()).max(strokes);
    let glyphs = (b.width() > 0.0 || b.height() > 0.0).then(|| t.xf.transform_rect_bbox(b).inflate(o, o));
    // The type in a graphic reaches past the art's bounds, and the strokes of that art past the room
    // those bounds take, so the two add up.
    let drawn = |i: &ReachingInline| (t.xf * i.xf).transform_rect_bbox(i.bounds.inflate(i.past, i.past)).inflate(strokes, strokes);
    reaching_inlines(symbols, &symbols.document().inline_bounds(), t, how).iter().fold(glyphs, |acc, i| craft_geom::union_opt(acc, Some(drawn(i))))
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

/// How far type in the art of the symbol `name`, shown as one of [`Measure::inlines`] more inline
/// graphics, can paint past the art's visual bounds at its natural size. The art draws even when an
/// instance in it can't be placed ([`SymbolBoxes::measure_art`]).
fn inline_past(symbols: &SymbolBoxes, name: &str, how: Measure) -> f64 {
    let Some(inlines) = how.inlines.checked_sub(1) else { return 0.0 };
    let inside = Measure { inlines, ..Measure::new(OUTLINED, how.clips) };
    let measure = || {
        let stretch = max_stretch(symbols.document().symbol_natural_xf(name));
        symbols.symbol(name).map(|s| reach_within(symbols, &s.art, inside) * stretch)
    };
    symbols.measured_width(inside.inline_kind(), name, measure).unwrap_or(0.0)
}

/// The inline graphics of `t` that type in their art reaches past, their art measured by `bounds`.
/// `t` is laid out only when it has one.
fn reaching_inlines(symbols: &SymbolBoxes, bounds: &InlineBounds, t: &TextObject, how: Measure) -> Vec<ReachingInline> {
    let past = |name: &str| inline_past(symbols, name, how);
    if !t.runs.iter().filter_map(|r| r.inline.as_ref()).any(|art| past(&art.symbol) > 0.0) {
        return vec![];
    }
    let t = bounds.resolve(t);
    let layout = vectorcraft_text::layout(FontDb::global(), &t);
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
fn past_box(outer: Option<Rect>, inner: Option<Rect>) -> f64 {
    let (Some(o), Some(i)) = (outer, inner) else { return 0.0 };
    let past = [i.x0 - o.x0, i.y0 - o.y0, o.x1 - i.x1, o.y1 - i.y1].into_iter().fold(0.0, f64::max);
    if past > 1e-6 { past } else { 0.0 }
}

/// How far the glyphs and inline graphics of type `n` and their strokes can paint past its visual
/// bounds, which leave out the strokes' miter spikes and the glyphs outside a type area or off a type
/// path ([`glyphs_box`]). Type in perspective is measured by its outlines (`projected`). 0 for any
/// other kind of object.
pub fn type_reach_past(symbols: &SymbolBoxes, n: &Node, projected: ProjectedBounds) -> f64 {
    reach_past(symbols, n, Measure::new(projected, false))
}

/// [`type_reach_past`], measured as `how` says.
fn reach_past(symbols: &SymbolBoxes, n: &Node, how: Measure) -> f64 {
    let NodeKind::Text(t) = &n.kind else { return 0.0 };
    let drawn = if n.projection().is_some() { (how.projected)(symbols, n) } else { glyphs_box_in(symbols, t, n.appearance.outset(), how) };
    past_box(drawn, n.visual_bounds_with(symbols))
}

/// The objects in `n` whose type counts: the source art of a Repeat, and with `clips` only the
/// clipping path of a clip group or clipping layer.
fn counted_children(n: &Node, clips: bool) -> &[Arc<Node>] {
    match &n.kind {
        NodeKind::Repeat(r) => r.repeated(),
        NodeKind::Group { children, clip: true } | NodeKind::Layer { children, clip: true, .. } if clips => children.get(..1).unwrap_or_default(),
        _ => n.children().map_or(&[][..], |c| c.as_slice()),
    }
}

/// Visits `n` and the objects in it that count ([`counted_children`]), at any depth.
fn walk_counted(n: &Node, clips: bool, f: &mut impl FnMut(&Node)) {
    f(n);
    counted_children(n, clips).iter().for_each(|c| walk_counted(c, clips, f));
}

/// Whether the object at `path` in symbol art `art` counts ([`counted_children`]).
fn counts_at(art: &Node, path: &[u32], clips: bool) -> bool {
    path.iter().try_fold(art, |n, &i| counted_children(n, clips).get(i as usize).map(|c| &**c)).is_some()
}

/// Bounds the character strokes of interpolated type using the largest weight, stroke shape
/// factor, contour margin and transform stretch among the keys, and the type in its inline graphics
/// using their largest reach and scale and the largest font size of any run. A step interpolates the
/// font sizes and takes the graphic and its scale from one key. With [`Measure::clips`], of a clip
/// group only the clipping path counts: the steps between clip groups clip as well.
fn blend_type_reach(symbols: &SymbolBoxes, n: &Node, how: Measure) -> f64 {
    let (mut weight, mut factor, mut contour, mut stretch) = (0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64);
    let (mut inline, mut size, mut scale) = (0.0_f64, 0.0_f64, 0.0_f64);
    let mut stroked = false;
    let bounds = symbols.document().inline_bounds();
    walk_counted(n, how.clips, &mut |c| {
        let NodeKind::Text(t) = &c.kind else { return };
        stretch = stretch.max(max_stretch(t.xf));
        let t = bounds.resolve(t);
        for i in reaching_inlines(symbols, &bounds, &t, how).into_iter().filter(|i| i.size > 0.0) {
            inline = inline.max(i.past * max_stretch(i.xf) / (i.size * i.scale));
        }
        for r in &t.runs {
            size = size.max(r.style.size);
            // A graphic that the key has no room for can fit in a step. Its art is as tall as the
            // font size times its scale.
            if let Some(art) = &r.inline
                && let past = inline_past(symbols, &art.symbol, how)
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

/// `reach`, how far type can paint past the flat box of symbol instance `n`, as the perspective of
/// `n` draws it: how far the grown box, drawn in perspective, passes the box itself, and at least
/// `reach`, as strokes keep their weight in perspective. `reach` for an instance that is not in
/// perspective, and when the perspective sends a corner of either box to infinity.
fn reach_in_perspective(symbols: &SymbolBoxes, n: &Node, reach: f64) -> f64 {
    let Some(h) = n.projection().filter(|_| reach > 0.0) else { return reach };
    let mut flat = n.clone();
    flat.extras_mut().perspective = None;
    let drawn = flat.geometric_bounds_with(symbols).and_then(|b| Some((h.map_rect_bbox(b.inflate(reach, reach))?, h.map_rect_bbox(b)?)));
    drawn.map_or(reach, |(grown, own)| past_box(Some(grown), Some(own)).max(reach))
}

/// How far type in `n` can paint past its own geometric bounds when it, or its characters without
/// its own or its type path's fills and strokes, paint past its visual bounds ([`type_reach_past`]),
/// else 0. The reach of type in symbol art is cached per symbol, enlarged to include type changed
/// by the instance's overrides, and stretched as the instance
/// places it ([`SymbolBoxes::placed_stretch`]). Repeat copies stretch it as they are placed
/// ([`vectorcraft_doc::RepeatSpec::reach_of_copies`]). A Repeater counts the full reach of character
/// paint because its copies scale the strokes while its visual bounds keep the source margin.
/// Copies, spine-aligned steps and instances that don't keep the axes can turn it, which takes the
/// corners of its box up to √2 as far. The copies are laid out but not made. Every member of a clip
/// group counts, as Outline view draws them past the clip.
pub fn placed_type_reach(symbols: &SymbolBoxes, n: &Node, projected: ProjectedBounds) -> f64 {
    placed_type_reach_inner(symbols, n, Measure::new(projected, false))
}

fn placed_type_reach_inner(symbols: &SymbolBoxes, n: &Node, how: Measure) -> f64 {
    let Measure { projected, count_paint, clips, .. } = how;
    let members = |nodes: &[Arc<Node>]| nodes.iter().map(|c| placed_type_reach_inner(symbols, c, how)).fold(0.0, f64::max);
    match &n.kind {
        NodeKind::Text(t) => {
            let past = if count_paint { 0.0 } else { reach_past(symbols, n, how) };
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
                placed_type_reach_inner(symbols, &characters, how)
            } else if count_paint {
                let drawn = if n.projection().is_some() { projected(symbols, n) } else { glyphs_box_in(symbols, t, 0.0, how) };
                past_box(drawn, n.geometric_bounds_with(symbols))
            } else {
                0.0
            }
        }
        NodeKind::SymbolInstance { symbol, xf } => {
            let measure = || symbols.measure_art(symbol, |art| placed_type_reach_inner(symbols, art, how));
            let reach = symbols.measured_width(how.kind(), symbol, measure).unwrap_or(0.0);
            let overrides = &n.extras().symbol_overrides;
            let reach = if overrides.is_empty() {
                reach
            } else {
                // Override paths step through groups and layers only, so they cannot change type inside a live object or nested instance.
                symbols
                    .measure_art(symbol, |art| {
                        // A copy of a clipped object no longer shows the clip it is in.
                        let counted = overrides.iter().filter(|o| counts_at(art, &o.path, clips));
                        counted
                            .flat_map(|o| changed_parts(art, std::slice::from_ref(o)))
                            .filter(|part| matches!(part.kind, NodeKind::Text(_)))
                            .map(|part| placed_type_reach_inner(symbols, &part, how))
                            .fold(reach, f64::max)
                    })
                    .unwrap_or(0.0)
            };
            let [a, b, c, d, _, _] = xf.as_coeffs();
            let keeps_axes = (b == 0.0 && c == 0.0) || (a == 0.0 && d == 0.0);
            let reach = reach * symbols.placed_stretch(symbol, *xf) * if keeps_axes { 1.0 } else { std::f64::consts::SQRT_2 };
            reach_in_perspective(symbols, n, reach)
        }
        NodeKind::Repeat(r) => {
            let how = Measure { count_paint: count_paint || matches!(&r.kind, RepeatKind::Repeater(_)), ..how };
            let reach: Vec<f64> = r.repeated().iter().map(|c| placed_type_reach_inner(symbols, c, how)).collect();
            r.reach_of_copies(symbols, &reach) * std::f64::consts::SQRT_2
        }
        NodeKind::Blend { children, spec } => {
            let reach = members(children).max(blend_type_reach(symbols, n, how));
            if spec.orientation == BlendOrientation::AlignToPath { reach * std::f64::consts::SQRT_2 } else { reach }
        }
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

/// How far type in `n` can paint past the visual bounds of `n`, for an exporter that leaves out
/// what does not reach its page: that of type itself ([`type_reach_past`]), of type in symbol art
/// and live objects as `n` places it ([`placed_type_reach`]), and the largest of the members of
/// other objects. An instance that only moves its symbol's art has the visual box of the art
/// ([`only_moves_art`]), so its type counts as in the art itself. Of a group or layer with a
/// clipping path, in symbol art and live objects too, only the clipping path counts, as the clip
/// keeps its members' type inside it. That holds for a format without clipping too: a clip group
/// whose clipping path is off the page shows nothing on it.
pub fn type_reach_within(symbols: &SymbolBoxes, n: &Node) -> f64 {
    reach_within(symbols, n, Measure::new(OUTLINED, true))
}

/// [`type_reach_within`], measured as `how` says.
fn reach_within(symbols: &SymbolBoxes, n: &Node, how: Measure) -> f64 {
    let placed = || placed_type_reach_inner(symbols, n, how);
    let members = match &n.kind {
        NodeKind::Text(_) => return reach_past(symbols, n, how),
        NodeKind::SymbolInstance { symbol, .. } if only_moves_art(symbols, n) => {
            let measure = || symbols.measure_art(symbol, |art| reach_within(symbols, art, how));
            return symbols.measured_width(how.moved_kind(), symbol, measure).unwrap_or(0.0);
        }
        NodeKind::SymbolInstance { .. } => return placed(),
        _ if live::is_live(n) => return placed(),
        _ => counted_children(n, how.clips),
    };
    members.iter().map(|c| reach_within(symbols, c, how)).fold(0.0, f64::max)
}
