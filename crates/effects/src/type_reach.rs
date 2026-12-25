//! How far type can paint past its visual bounds ([`Node::visual_bounds_with`]), which hold the
//! weight of its characters' strokes but not their miter spikes, nor the glyphs outside a type area
//! or off a type path, nor the underline and strikethrough bars outside its lines. The canvas and
//! the exporters leave this room around an object before they decide that none of it shows.

use std::borrow::Cow;
use std::sync::Arc;

use craft_geom::Rect;
use vectorcraft_doc::color::Paint;
use vectorcraft_doc::symbol_overrides::changed_parts;
use vectorcraft_doc::{AppearanceItem, BlendOrientation, Node, NodeKind, RepeatKind, SymbolBoxes, TextKind, TextObject, TextRun, live};
use vectorcraft_text::FontDb;

/// Measures the art type in perspective draws, for the functions here that take it.
pub type ProjectedBounds = fn(&SymbolBoxes, &Node) -> Option<Rect>;

/// Whether type `t` can draw underline or strikethrough bars: type on a path and vertical type draw
/// none ([`vectorcraft_text::decorations`]).
pub fn has_bars(t: &TextObject) -> bool {
    !t.vertical && !matches!(t.kind, TextKind::OnPath { .. }) && t.runs.iter().any(|r| r.style.underline || r.style.strikethrough)
}

/// The box of type `t`'s glyphs and lines in text space (its layout bounds, else laid out now),
/// with its underline and strikethrough bars. The bars follow a baseline shift and run under
/// trailing spaces, so they can stand outside the layout bounds: they come from the cached ink
/// ([`TextObject::ink`]), and type that has bars and no cached ink is laid out.
fn laid_box(t: &TextObject) -> Rect {
    let db = FontDb::global();
    if !has_bars(t) {
        return t.cached_bounds.unwrap_or_else(|| vectorcraft_text::layout(db, t).bounds);
    }
    let (bounds, ink) = match (t.cached_bounds, t.ink()) {
        (Some(bounds), Some(ink)) => (bounds, ink),
        (cached, _) => {
            let (laid, ink) = vectorcraft_text::layout_and_ink(db, t);
            (cached.unwrap_or(laid.bounds), ink)
        }
    };
    ink.map_or(bounds, |ink| bounds.union(ink))
}

/// The box of type `t`'s glyphs as laid out, with its underline and strikethrough bars, grown by
/// its characters' strokes, miter spikes included, the strokes in its inline graphics
/// ([`SymbolBoxes::inline_outset`]), and by `outset`: on a path they stand above it and run past its
/// ends, in an area they can hang past its frame, where its own box ([`Node::visual_bounds_with`])
/// doesn't.
pub fn glyphs_box(symbols: &SymbolBoxes, t: &TextObject, outset: f64) -> Option<Rect> {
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
/// out the strokes' miter spikes, the glyphs outside a type area or off a type path, and the
/// underline and strikethrough bars outside its lines ([`glyphs_box`]). Type in perspective is
/// measured by its outlines (`projected`). 0 for any other kind of object.
pub fn type_reach_past(symbols: &SymbolBoxes, n: &Node, projected: ProjectedBounds) -> f64 {
    let NodeKind::Text(t) = &n.kind else { return 0.0 };
    let drawn = if n.projection().is_some() { projected(symbols, n) } else { glyphs_box(symbols, t, n.appearance.outset()) };
    past_box(drawn, n.visual_bounds_with(symbols))
}

/// Clipping path `n` to measure for what the clip shows ([`type_reach_past`]). Type clips by its
/// glyphs alone ([`crate::clip_outline`]), so of its underline and strikethrough bars only those
/// that a stroke paints count, as strokes are not clipped ([`Node::clip_paint`]): every bar when the
/// type has a stroke of its own, else those of the characters with one. The type in a group, layer,
/// blend, repeat or intertwined object that clips paints nothing, so none of its bars count. Any
/// other clipping path as it is.
pub fn clipping_type(n: &Node) -> Cow<'_, Node> {
    let own_stroke = |i: &AppearanceItem| matches!(i, AppearanceItem::Stroke(s) if s.visible && !s.paint.is_none() && s.width > 0.0);
    match &n.kind {
        NodeKind::Text(_) if n.appearance.items.iter().any(own_stroke) => Cow::Borrowed(n),
        NodeKind::Text(_) => bars_kept(n, |r| r.style.has_stroke()),
        _ => without_bars(n),
    }
}

/// `n` without the underline and strikethrough bars of its type, that in groups, layers, blends,
/// repeats and intertwined objects included. Envelopes and symbol instances keep theirs.
pub fn without_bars(n: &Node) -> Cow<'_, Node> {
    bars_kept(n, |_| false)
}

/// `n` with the bars of its type only in the runs that `keep` holds for ([`without_bars`]).
fn bars_kept(n: &Node, keep: fn(&TextRun) -> bool) -> Cow<'_, Node> {
    fn dropped(r: &TextRun, keep: fn(&TextRun) -> bool) -> bool {
        (r.style.underline || r.style.strikethrough) && !keep(r)
    }
    fn holds(n: &Node, keep: fn(&TextRun) -> bool) -> bool {
        match &n.kind {
            NodeKind::Text(t) => t.runs.iter().any(|r| dropped(r, keep)),
            // Its shape is placed by the box of its contents with their bars.
            NodeKind::Envelope { .. } => false,
            _ => n.children().is_some_and(|children| children.iter().any(|c| holds(c, keep))),
        }
    }
    fn drop_bars(n: &mut Node, keep: fn(&TextRun) -> bool) {
        if let NodeKind::Text(t) = &mut n.kind {
            for r in t.runs.iter_mut().filter(|r| dropped(r, keep)) {
                (r.style.underline, r.style.strikethrough) = (false, false);
            }
            // The ink measured with every bar.
            t.cached_ink = None;
        } else if let Some(children) = n.children_mut() {
            children.iter_mut().filter(|c| holds(c, keep)).for_each(|c| drop_bars(Arc::make_mut(c), keep));
        }
    }
    if !holds(n, keep) {
        return Cow::Borrowed(n);
    }
    let mut n = n.clone();
    drop_bars(&mut n, keep);
    Cow::Owned(n)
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
    placed_type_reach_inner(symbols, n, Counting { projected, paint: false, clips: false, bent: false })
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
    /// In an envelope, which bends clipping type as its glyphs and bars together
    /// ([`crate::clipping_text_runs`]), so all of its bars count.
    bent: bool,
}

fn placed_type_reach_inner(symbols: &SymbolBoxes, n: &Node, counting: Counting) -> f64 {
    let Counting { projected, paint: count_paint, clips, bent } = counting;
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
            let key = match (count_paint, clips, bent) {
                (false, false, _) => "type reach",
                (true, false, _) => "type paint reach",
                (false, true, false) => "clipped type reach",
                (true, true, false) => "clipped type paint reach",
                (false, true, true) => "bent clipped type reach",
                (true, true, true) => "bent clipped type paint reach",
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
        NodeKind::Envelope { content, .. } => {
            let counting = Counting { bent: true, ..counting };
            content.iter().map(|c| placed_type_reach_inner(symbols, c, counting)).fold(0.0, f64::max)
        }
        NodeKind::Group { children, clip: true } | NodeKind::Layer { children, clip: true, .. } if clips => children.first().map_or(0.0, |c| {
            let clip = if bent { Cow::Borrowed(&**c) } else { clipping_type(c) };
            placed_type_reach_inner(symbols, &clip, counting)
        }),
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
    let placed = || placed_type_reach_inner(symbols, n, Counting { projected, paint: false, clips: true, bent: false });
    let members = match &n.kind {
        NodeKind::Text(_) => return type_reach_past(symbols, n, projected),
        NodeKind::SymbolInstance { .. } => return placed(),
        _ if live::is_live(n) => return placed(),
        NodeKind::Group { children, clip: true } | NodeKind::Layer { children, clip: true, .. } => {
            return children.first().map_or(0.0, |c| type_reach_within(symbols, &clipping_type(c)));
        }
        _ => counted_children(n, true),
    };
    members.iter().map(|c| type_reach_within(symbols, c)).fold(0.0, f64::max)
}
