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
    projected: ProjectedBounds,
    /// Count the full reach of character paint, as in a Repeater ([`placed_type_reach`]).
    count_paint: bool,
    /// How many more inline graphics can draw inside one another ([`MAX_INLINE_DEPTH`]).
    inlines: u32,
}

/// The names [`SymbolBoxes::measured_width`] keeps a measure of symbol art under, for each number
/// of inline graphics that can still draw inside one another there ([`Measure::inlines`]).
type Kinds = [&'static str; MAX_INLINE_DEPTH as usize + 1];
const REACH: Kinds = ["type reach, 0", "type reach, 1", "type reach, 2", "type reach, 3", "type reach"];
const PAINT_REACH: Kinds = ["type paint reach, 0", "type paint reach, 1", "type paint reach, 2", "type paint reach, 3", "type paint reach"];
const INLINE_REACH: Kinds = ["inline type reach, 0", "inline type reach, 1", "inline type reach, 2", "inline type reach, 3", "inline type reach"];

/// The box of type `t`'s glyphs as laid out (its layout bounds, else laid out now), grown by its
/// characters' strokes, miter spikes included, and by `outset`: on a path they stand above it and
/// run past its ends, in an area they can hang past its frame, where its own box
/// ([`Node::visual_bounds_with`]) doesn't. The box also holds what the type in `t`'s inline graphics
/// paints past them.
pub fn glyphs_box(symbols: &SymbolBoxes, t: &TextObject, outset: f64) -> Option<Rect> {
    glyphs_box_in(symbols, t, outset, MAX_INLINE_DEPTH)
}

/// [`glyphs_box`] with `inlines` more inline graphics that can draw inside one another.
fn glyphs_box_in(symbols: &SymbolBoxes, t: &TextObject, outset: f64, inlines: u32) -> Option<Rect> {
    let b = t.cached_bounds.unwrap_or_else(|| vectorcraft_text::layout(FontDb::global(), t).bounds);
    let o = outset.max(t.char_paint_reach());
    let glyphs = (b.width() > 0.0 || b.height() > 0.0).then(|| t.xf.transform_rect_bbox(b).inflate(o, o));
    reaching_inlines(symbols, &symbols.document().inline_bounds(), t, inlines)
        .into_iter()
        .fold(glyphs, |acc, i| craft_geom::union_opt(acc, Some((t.xf * i.xf).transform_rect_bbox(i.bounds.inflate(i.past, i.past)))))
}

/// An inline graphic whose symbol's art holds type that paints past the art's visual bounds. The
/// graphic scales the strokes in its art, so the reach stretches with the art.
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

/// How far type in the art of the symbol `name`, shown as one of `inlines` more inline graphics, can
/// paint past the art's visual bounds at its natural size. The art draws even when an instance in it
/// can't be placed ([`SymbolBoxes::measure_art`]).
fn inline_past(symbols: &SymbolBoxes, name: &str, inlines: u32) -> f64 {
    let Some(inside) = inlines.checked_sub(1) else { return 0.0 };
    let measure = || {
        let stretch = max_stretch(symbols.document().symbol_natural_xf(name));
        symbols.symbol(name).map(|s| reach_within(symbols, &s.art, inside) * stretch)
    };
    symbols.measured_width(INLINE_REACH[inside as usize], name, measure).unwrap_or(0.0)
}

/// The inline graphics of `t` that type in their art reaches past, their art measured by `bounds`.
/// `t` is laid out only when it has one.
fn reaching_inlines(symbols: &SymbolBoxes, bounds: &InlineBounds, t: &TextObject, inlines: u32) -> Vec<ReachingInline> {
    let past = |name: &str| inline_past(symbols, name, inlines);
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
    reach_past(symbols, n, projected, MAX_INLINE_DEPTH)
}

/// [`type_reach_past`] with `inlines` more inline graphics that can draw inside one another.
fn reach_past(symbols: &SymbolBoxes, n: &Node, projected: ProjectedBounds, inlines: u32) -> f64 {
    let NodeKind::Text(t) = &n.kind else { return 0.0 };
    let drawn = if n.projection().is_some() { projected(symbols, n) } else { glyphs_box_in(symbols, t, n.appearance.outset(), inlines) };
    past_box(drawn, n.visual_bounds_with(symbols))
}

/// Bounds the character strokes of interpolated type using the largest weight, stroke shape
/// factor, contour margin and transform stretch among the keys, and the type in its inline graphics
/// using their largest reach and scale and the largest font size of any run. A step interpolates the
/// font sizes and takes the graphic and its scale from one key.
fn blend_type_reach(symbols: &SymbolBoxes, n: &Node, inlines: u32) -> f64 {
    let (mut weight, mut factor, mut contour, mut stretch) = (0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64);
    let (mut inline, mut size, mut scale) = (0.0_f64, 0.0_f64, 0.0_f64);
    let mut stroked = false;
    let bounds = symbols.document().inline_bounds();
    n.walk_art(&mut |c| {
        let NodeKind::Text(t) = &c.kind else { return };
        stretch = stretch.max(max_stretch(t.xf));
        let t = bounds.resolve(t);
        for i in reaching_inlines(symbols, &bounds, &t, inlines).into_iter().filter(|i| i.size > 0.0) {
            inline = inline.max(i.past * max_stretch(i.xf) / (i.size * i.scale));
        }
        for r in &t.runs {
            size = size.max(r.style.size);
            // A graphic that the key has no room for can fit in a step. Its art is as tall as the
            // font size times its scale.
            if let Some(art) = &r.inline
                && let past = inline_past(symbols, &art.symbol, inlines)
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

/// How far type in `n` can paint past its own geometric bounds when it, or its characters without
/// its own or its type path's fills and strokes, paint past its visual bounds ([`type_reach_past`]),
/// else 0. The reach of type in symbol art is cached per symbol, enlarged to include type changed
/// by the instance's overrides, and stretched as the instance
/// places it ([`SymbolBoxes::placed_stretch`]). Repeat copies stretch it as they are placed
/// ([`vectorcraft_doc::RepeatSpec::reach_of_copies`]). A Repeater counts the full reach of character
/// paint because its copies scale the strokes while its visual bounds keep the source margin.
/// Copies, spine-aligned steps and instances that don't keep the axes can turn it, which takes the
/// corners of its box up to √2 as far. The copies are laid out but not made.
pub fn placed_type_reach(symbols: &SymbolBoxes, n: &Node, projected: ProjectedBounds) -> f64 {
    placed_type_reach_inner(symbols, n, Measure { projected, count_paint: false, inlines: MAX_INLINE_DEPTH })
}

fn placed_type_reach_inner(symbols: &SymbolBoxes, n: &Node, how: Measure) -> f64 {
    let Measure { projected, count_paint, inlines } = how;
    let members = |nodes: &[Arc<Node>]| nodes.iter().map(|c| placed_type_reach_inner(symbols, c, how)).fold(0.0, f64::max);
    match &n.kind {
        NodeKind::Text(t) => {
            let past = if count_paint { 0.0 } else { reach_past(symbols, n, projected, inlines) };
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
                let drawn = if n.projection().is_some() { projected(symbols, n) } else { glyphs_box_in(symbols, t, 0.0, inlines) };
                past_box(drawn, n.geometric_bounds_with(symbols))
            } else {
                0.0
            }
        }
        NodeKind::SymbolInstance { symbol, xf } => {
            let measure = || symbols.measure_art(symbol, |art| placed_type_reach_inner(symbols, art, how));
            let kinds = if count_paint { PAINT_REACH } else { REACH };
            let reach = symbols.measured_width(kinds[inlines as usize], symbol, measure).unwrap_or(0.0);
            let overrides = &n.extras().symbol_overrides;
            let reach = if overrides.is_empty() {
                reach
            } else {
                // Override paths step through groups and layers only, so they cannot change type inside a live object or nested instance.
                symbols
                    .measure_art(symbol, |art| {
                        changed_parts(art, overrides)
                            .filter(|part| matches!(part.kind, NodeKind::Text(_)))
                            .map(|part| placed_type_reach_inner(symbols, &part, how))
                            .fold(reach, f64::max)
                    })
                    .unwrap_or(0.0)
            };
            let [a, b, c, d, _, _] = xf.as_coeffs();
            let keeps_axes = (b == 0.0 && c == 0.0) || (a == 0.0 && d == 0.0);
            reach * symbols.placed_stretch(symbol, *xf) * if keeps_axes { 1.0 } else { std::f64::consts::SQRT_2 }
        }
        NodeKind::Repeat(r) => {
            let how = Measure { count_paint: count_paint || matches!(&r.kind, RepeatKind::Repeater(_)), ..how };
            let reach: Vec<f64> = r.repeated().iter().map(|c| placed_type_reach_inner(symbols, c, how)).collect();
            r.reach_of_copies(symbols, &reach) * std::f64::consts::SQRT_2
        }
        NodeKind::Blend { children, spec } => {
            let reach = members(children).max(blend_type_reach(symbols, n, inlines));
            if spec.orientation == BlendOrientation::AlignToPath { reach * std::f64::consts::SQRT_2 } else { reach }
        }
        _ => n.children().map_or(0.0, |c| members(c)),
    }
}

/// How far type in `n` can paint past the visual bounds of `n`, for an exporter that leaves out
/// what does not reach its page: that of type itself ([`type_reach_past`]), of type in symbol art
/// and live objects as `n` places it ([`placed_type_reach`]), and the largest of the members of
/// other objects. Of a group or layer with a clipping path only the clipping path counts, as the
/// clip keeps its members' type inside it.
pub fn type_reach_within(symbols: &SymbolBoxes, n: &Node) -> f64 {
    reach_within(symbols, n, MAX_INLINE_DEPTH)
}

/// [`type_reach_within`] with `inlines` more inline graphics that can draw inside one another.
fn reach_within(symbols: &SymbolBoxes, n: &Node, inlines: u32) -> f64 {
    let placed = || placed_type_reach_inner(symbols, n, Measure { projected: OUTLINED, count_paint: false, inlines });
    let members = match &n.kind {
        NodeKind::Text(_) => return reach_past(symbols, n, OUTLINED, inlines),
        NodeKind::SymbolInstance { .. } => return placed(),
        _ if live::is_live(n) => return placed(),
        NodeKind::Group { children, clip: true } | NodeKind::Layer { children, clip: true, .. } => children.get(..1).unwrap_or_default(),
        _ => n.children().map_or(&[][..], |c| &c[..]),
    };
    members.iter().map(|c| reach_within(symbols, c, inlines)).fold(0.0, f64::max)
}
