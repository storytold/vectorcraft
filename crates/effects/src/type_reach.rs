//! How far type can paint past its visual bounds ([`Node::visual_bounds_with`]), which hold the
//! weight of its characters' strokes but not their miter spikes, nor the glyphs outside a type area
//! or off a type path. The canvas and the exporters leave this room around an object before they
//! decide that none of it shows.

use std::sync::Arc;

use craft_geom::Rect;
use vectorcraft_doc::color::Paint;
use vectorcraft_doc::symbol_overrides::changed_parts;
use vectorcraft_doc::{BlendOrientation, Node, NodeKind, RepeatKind, SymbolBoxes, TextObject, live};
use vectorcraft_text::FontDb;

/// Measures the art type in perspective draws, for the functions here that take it.
pub type ProjectedBounds = fn(&SymbolBoxes, &Node) -> Option<Rect>;

/// The box of type `t`'s glyphs as laid out (its layout bounds, else laid out now), grown by its
/// characters' strokes, miter spikes included, the strokes in its inline graphics
/// ([`SymbolBoxes::inline_outset`]), and by `outset`: on a path they stand above it and run past its
/// ends, in an area they can hang past its frame, where its own box ([`Node::visual_bounds_with`])
/// doesn't.
pub fn glyphs_box(symbols: &SymbolBoxes, t: &TextObject, outset: f64) -> Option<Rect> {
    let laid = t.cached_bounds.is_none().then(|| {
        let layout = vectorcraft_text::layout(FontDb::global(), t);
        let mut laid = t.clone();
        laid.cached_bounds = Some(layout.bounds);
        laid.cache_fit(layout.fit_scale);
        laid
    });
    let t = laid.as_ref().unwrap_or(t);
    let b = t.cached_bounds?;
    let o = outset.max(t.char_paint_reach()).max(symbols.inline_outset(t));
    (b.width() > 0.0 || b.height() > 0.0).then(|| t.xf.transform_rect_bbox(b).inflate(o, o))
}

/// How far `outer` reaches past `inner` on its farthest side: 0 when either has no box, and for
/// differences that only rounding makes.
pub fn past_box(outer: Option<Rect>, inner: Option<Rect>) -> f64 {
    let (Some(o), Some(i)) = (outer, inner) else { return 0.0 };
    let past = [i.x0 - o.x0, i.y0 - o.y0, o.x1 - i.x1, o.y1 - i.y1].into_iter().fold(0.0, f64::max);
    if past > 1e-6 { past } else { 0.0 }
}

/// How far the glyphs of type `n` and their strokes can paint past its visual bounds, which leave
/// out the strokes' miter spikes and the glyphs outside a type area or off a type path
/// ([`glyphs_box`]). Type in perspective is measured by its outlines (`projected`). 0 for any other
/// kind of object.
pub fn type_reach_past(symbols: &SymbolBoxes, n: &Node, projected: ProjectedBounds) -> f64 {
    let NodeKind::Text(t) = &n.kind else { return 0.0 };
    let drawn = if n.projection().is_some() { projected(symbols, n) } else { glyphs_box(symbols, t, n.appearance.outset()) };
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
/// factor, contour margin and transform stretch among the keys. With `clips`, of a clip group only
/// the clipping path counts: the steps between clip groups clip as well.
fn blend_type_reach(n: &Node, clips: bool) -> f64 {
    let (mut weight, mut factor, mut contour, mut stretch) = (0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64);
    let mut stroked = false;
    walk_counted(n, clips, &mut |c| {
        let NodeKind::Text(t) = &c.kind else { return };
        stretch = stretch.max(vectorcraft_doc::image_quad::max_stretch(t.xf));
        for r in &t.runs {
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
    if stroked { (weight * factor + contour) * stretch * std::f64::consts::SQRT_2 } else { 0.0 }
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
    placed_type_reach_inner(symbols, n, Counting { projected, paint: false, clips: false })
}

/// What [`placed_type_reach_inner`] counts.
#[derive(Clone, Copy)]
struct Counting {
    /// Measures type in perspective.
    projected: ProjectedBounds,
    /// The full reach of character paint, as in a Repeater.
    paint: bool,
    /// Of a clip group, only the clipping path.
    clips: bool,
}

fn placed_type_reach_inner(symbols: &SymbolBoxes, n: &Node, counting: Counting) -> f64 {
    let Counting { projected, paint: count_paint, clips } = counting;
    let members = |nodes: &[Arc<Node>]| nodes.iter().map(|c| placed_type_reach_inner(symbols, c, counting)).fold(0.0, f64::max);
    match &n.kind {
        NodeKind::Text(t) => {
            let past = if count_paint { 0.0 } else { type_reach_past(symbols, n, projected) };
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
                let drawn = if n.projection().is_some() { projected(symbols, n) } else { glyphs_box(symbols, t, 0.0) };
                past_box(drawn, n.geometric_bounds_with(symbols))
            } else {
                0.0
            }
        }
        NodeKind::SymbolInstance { symbol, xf } => {
            let measure = || symbols.measure_art(symbol, |art| placed_type_reach_inner(symbols, art, counting));
            let key = match (count_paint, clips) {
                (false, false) => "type reach",
                (true, false) => "type paint reach",
                (false, true) => "clipped type reach",
                (true, true) => "clipped type paint reach",
            };
            let reach = symbols.measured_width(key, symbol, measure).unwrap_or(0.0);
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
                            .map(|part| placed_type_reach_inner(symbols, &part, counting))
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
            let counting = Counting { paint: count_paint || matches!(&r.kind, RepeatKind::Repeater(_)), ..counting };
            let reach: Vec<f64> = r.repeated().iter().map(|c| placed_type_reach_inner(symbols, c, counting)).collect();
            r.reach_of_copies(symbols, &reach) * std::f64::consts::SQRT_2
        }
        NodeKind::Blend { children, spec } => {
            let reach = members(children).max(blend_type_reach(n, clips));
            if spec.orientation == BlendOrientation::AlignToPath { reach * std::f64::consts::SQRT_2 } else { reach }
        }
        _ => members(counted_children(n, clips)),
    }
}

/// How far type in `n` can paint past the visual bounds of `n`, for an exporter that leaves out
/// what does not reach its page: that of type itself ([`type_reach_past`]), of type in symbol art
/// and live objects as `n` places it ([`placed_type_reach`]), and the largest of the members of
/// other objects. Of a group or layer with a clipping path, in symbol art and live objects too, only
/// the clipping path counts, as the clip keeps its members' type inside it. That holds for a format
/// without clipping too: a clip group whose clipping path is off the page shows nothing on it.
pub fn type_reach_within(symbols: &SymbolBoxes, n: &Node) -> f64 {
    let projected: ProjectedBounds = |symbols, n| crate::reshape(Some(symbols.document()), n, None)?.visual_bounds_with(symbols);
    let placed = || placed_type_reach_inner(symbols, n, Counting { projected, paint: false, clips: true });
    let members = match &n.kind {
        NodeKind::Text(_) => return type_reach_past(symbols, n, projected),
        NodeKind::SymbolInstance { .. } => return placed(),
        _ if live::is_live(n) => return placed(),
        _ => counted_children(n, true),
    };
    members.iter().map(|c| type_reach_within(symbols, c)).fold(0.0, f64::max)
}
