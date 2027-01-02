//! The white strokes of halftoned art. They stay as they are: [`without_white_strokes`] takes them
//! out of the art the dots are made from and gives each as an object to draw with the dots, in its
//! place in the stacking order.

use std::collections::HashMap;
use std::ops::ControlFlow;
use std::sync::Arc;

use craft_geom::{Affine, BezPath, FillRule, PathData, Rect, shapes};
use craft_pathops::{BoolOp, DEFAULT_PRECISION, try_boolean};
use vectorcraft_brush::{BrushKind, BrushLookup, Colorization};
use vectorcraft_doc::color::{BlendMode, Color, Paint};
use vectorcraft_doc::depth::MAX_DRAWN_DEPTH;
use vectorcraft_doc::live::{is_live, reserve_placement_work, with_placement_work};
use vectorcraft_doc::{Appearance, AppearanceItem, BrushReach, Document, Effect, Knockout, Node, NodeId, NodeKind, StrokeLayer, SymbolBoxes};

use super::outline::{bare_strokes, keep_bare};

/// How many times a node is replaced by the art it draws on the way down to its strokes.
pub(super) const DEEPEST: usize = 16;
/// The shared limit on nodes made by evaluations.
pub(super) const MOST_EVALUATED: usize = 1_000_000;
/// The shared limit for clipping covers and cutting strokes.
const MOST_CUTS: usize = 4096;
/// The limit on clip path elements copied for kept strokes.
const MOST_CLIP_ELEMENTS: usize = 2_000_000;
/// The most pairs of a stroke and an area above it whose bounds are compared.
const MOST_PAIRS: usize = 4_000_000;
/// Later painted bounds are merged into the first rectangle at this limit.
const MOST_PAINTED: usize = 256;
/// The bounds of art that can paint anywhere.
const EVERYWHERE: Rect = Rect::new(f64::NEG_INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::INFINITY);

/// Art with its white strokes apart ([`without_white_strokes`]).
#[derive(Default)]
pub struct Unstroked {
    /// The art the dots are made from.
    pub art: Vec<Node>,
    /// The art without the strokes that `art` also samples, when it has any: its outline is the
    /// one that Clip to Art uses.
    pub shape: Option<Vec<Node>>,
    /// The strokes drawn below the dots, bottom to top.
    pub below: Vec<Node>,
    /// The strokes drawn above the dots, bottom to top.
    pub above: Vec<Node>,
    /// Whether strokes stay in the art because they could not be cut apart from the art over them
    /// or are nested too deep.
    pub uncut: bool,
}

/// How [`without_white_strokes`] takes strokes out.
pub struct Rules<'a> {
    /// Whether a stroke with no art beneath it can go below the dots.
    pub below: bool,
    /// Whether dots fill the whole area of a clip group or an unfilled path, as inverted ones do. A
    /// stroke that reaches one does not go below them.
    pub fills_clips: bool,
    /// How far dots can extend past painted bounds, in points.
    pub dot_reach: f64,
    /// Whether shadows can show outside the art's outline. With clipped dots, an object's shadow
    /// drops its white strokes only when it is the sole drawn leaf and has solid fills.
    pub shadows: bool,
    /// Whether a stroke draws all of itself in its paint, which some brushes do not.
    pub whole: &'a dyn Fn(&StrokeLayer) -> bool,
    /// How far the brush art of an object's own strokes can paint past them, in points.
    pub brush_reach: &'a dyn Fn(&SymbolBoxes, &Node) -> f64,
    /// How far the brush art in a symbol instance can paint past it, in points.
    pub symbol_brush_reach: BrushReach,
    /// How far past the paths they follow the brushed strokes in an object, and in the symbols it shows, paint
    /// when their art has live effects ([`crate::BrushArtBaker::reach_past_paths`]), in points. 0 without any.
    pub live_brush_reach: &'a dyn Fn(&SymbolBoxes, &Node) -> f64,
}

/// `nodes`, art drawn in `doc` bottom to top, with its white strokes apart. A white stroke is a
/// visible, opaque stroke in Normal mode whose paint is a solid white in its own color mode.
///
/// Without blended paint, a stroke with no other art below it can be drawn whole below the dots
/// ([`Rules::below`]). Other strokes are drawn above the dots wherever later art leaves them
/// uncovered. Portions under see-through art are drawn below the dots and kept in the sample.
///
/// A stroke is only in the art when it or something that holds it is see-through, blended or
/// masked, or has an effect other than a geometry effect, a Drop Shadow or an Outer Glow. A knockout
/// group keeps its strokes in the art when a see-through object in it lies over another object of it,
/// whose art it removes. Strokes also stay in the art when another effect reads the object's stroke, in
/// placed documents and in type with inline graphics, or when the strokes cannot be cut apart from the
/// art over them.
pub fn without_white_strokes(doc: &Document, nodes: Vec<Node>, rules: &Rules) -> Unstroked {
    without_white_strokes_bounded(doc, nodes, rules, MOST_EVALUATED)
}

fn without_white_strokes_bounded(doc: &Document, nodes: Vec<Node>, rules: &Rules, evaluated_left: usize) -> Unstroked {
    let mut depths = HashMap::new();
    let below = rules.below && nodes.iter().all(|n| plain_symbol_depth(doc, n, false, DEEPEST, &mut depths).is_some());
    let rules = Rules { below, fills_clips: rules.fills_clips && below, ..*rules };
    let mut leaves = HashMap::new();
    let only_drawn_leaf = nodes.iter().map(|n| drawn_leaves(doc, n, MAX_DRAWN_DEPTH, &mut leaves)).sum::<usize>() == 1;
    let walked = |seen, clip_elements_left, evaluated_left, painted| {
        let mut walk = Walk {
            doc,
            boxes: doc.symbol_boxes(),
            rules: &rules,
            only_drawn_leaf,
            seen,
            painted,
            filled: vec![],
            shadowed: false,
            clips: vec![],
            below: vec![],
            below_bounds: vec![],
            above: vec![],
            covers: vec![],
            uncut: false,
            deep: false,
            cuts_left: MOST_CUTS,
            clip_elements_left,
            pairs_left: MOST_PAIRS,
            evaluated_left,
            symbols: HashMap::new(),
        };
        if !nodes.iter().any(|n| walk.may_hold(n)) {
            return None;
        }
        let art: Vec<Node> = nodes.iter().filter_map(|n| walk.node(n, DEEPEST)).collect();
        Some((art, walk))
    };
    let Some((mut art, mut walk)) = walked(HashMap::new(), MOST_CLIP_ELEMENTS, evaluated_left, vec![]) else {
        return Unstroked { art: nodes, ..Default::default() };
    };
    // The dots of a later clip group also reach the strokes painted before it.
    let filled = std::mem::take(&mut walk.filled);
    // What the last walk started from: a walk that uses its stroke positions starts from it too.
    let mut painted = vec![];
    if !walk.uncut
        && walk.below_bounds.iter().any(|b| any_reaches(&filled, *b, rules.dot_reach))
        && let Some(again) = walked(HashMap::new(), MOST_CLIP_ELEMENTS, evaluated_left, filled.clone())
    {
        (art, walk) = again;
        painted = filled;
    }
    if !walk.uncut && walk.below.is_empty() && walk.above.is_empty() {
        return Unstroked { art: nodes, uncut: walk.deep, ..Default::default() };
    }
    let shown = if walk.uncut { None } else { cut(walk.above, &walk.covers, walk.cuts_left, walk.pairs_left) };
    let Some(Shown { above, through, seen }) = shown else {
        return Unstroked { art: nodes, uncut: true, ..Default::default() };
    };
    let mut shape = None;
    if !seen.is_empty() {
        let Some((sampled, _)) = walked(seen, walk.clip_elements_left, walk.evaluated_left, painted).filter(|(_, walk)| !walk.uncut) else {
            return Unstroked { art: nodes, uncut: true, ..Default::default() };
        };
        shape = Some(std::mem::replace(&mut art, sampled));
    }
    if !art.iter().any(draws) {
        art.clear();
    }
    let mut below = walk.below;
    below.extend(through);
    Unstroked { art, shape, below, above, uncut: walk.deep }
}

/// Whether stroke `s`, drawn in `doc`, paints all it draws in its own color ([`Rules::whole`]): a brush,
/// with the settings the stroke has for it, may paint in the colors of its art instead.
pub fn draws_whole(doc: &Document, brushes: &BrushLookup, s: &StrokeLayer) -> bool {
    let Some(brush) = brushes.stroke(doc, s) else { return true };
    let own = brush.with_stroke_options(&s.brush_options);
    let brush = own.as_ref().unwrap_or(&brush);
    if matches!(&brush.kind, BrushKind::Scatter(scatter) if scatter.brightness_jitter != 0.0) {
        return false;
    }
    matches!(&brush.kind, BrushKind::Calligraphic(_) | BrushKind::Bristle(_))
        || (brush.kind.colorization() == Colorization::Tints && brush.art().into_iter().all(tints_art))
}

fn tints_art(art: &Node) -> bool {
    let tints_paint = |paint: &Paint| matches!(paint, Paint::None | Paint::Solid { .. });
    let keeps_color = |effect: &Effect| !effect.visible || crate::is_geometry_only(&effect.id);
    let tints_item = |item: &AppearanceItem| item.blend() == BlendMode::Normal && tints_paint(item.paint()) && item.effects().iter().all(keeps_color);
    art.try_walk(&mut |n| {
        let tints_kind = match &n.kind {
            NodeKind::Layer { .. } | NodeKind::Group { .. } | NodeKind::Path { .. } | NodeKind::Compound { .. } => true,
            NodeKind::Text(t) => {
                t.runs.iter().all(|r| r.inline.is_none() && tints_paint(&r.style.fill) && tints_paint(&r.style.stroke))
                    && t.type_path_appearance().is_none()
            }
            _ => false,
        };
        if tints_kind && n.blend == BlendMode::Normal && n.appearance.items.iter().all(tints_item) && n.appearance.effects.iter().all(keeps_color) {
            ControlFlow::Continue(())
        } else {
            ControlFlow::Break(())
        }
    })
    .is_continue()
}

/// Is `c` white: no ink, or full light, in its own mode?
fn is_white(c: &Color) -> bool {
    const NEAR: f32 = 1e-4;
    let none = |v: &f32| v.abs() <= NEAR;
    let full = |v: &f32| *v >= 1.0 - NEAR;
    match c {
        Color::Rgb { r, g, b } => full(r) && full(g) && full(b),
        Color::Cmyk { c, m, y, k } => none(c) && none(m) && none(y) && none(k),
        Color::Gray { k } => none(k),
        Color::Lab { l, a, b } => *l >= 100.0 - NEAR && none(a) && none(b),
    }
}

fn is_white_paint(p: &Paint) -> bool {
    p.color().is_some_and(|c| is_white(&c))
}

/// Is `e` drawn below the object, whose own paint it leaves as it is?
fn is_shadow(e: &Effect) -> bool {
    matches!(e.id.as_str(), "stylize.dropShadow" | "stylize.outerGlow")
}

fn has_shadow(effects: &[Effect]) -> bool {
    effects.iter().any(|e| e.visible && is_shadow(e))
}

/// Do `effects` leave the paint as it is? Geometry effects move it, and shadows are drawn
/// below it. Outline Stroke makes the stroke an area that later effects read.
fn keep_paint(effects: &[Effect]) -> bool {
    effects.iter().filter(|e| e.visible).all(|e| is_shadow(e) || (crate::is_geometry_only(&e.id) && e.id != "path.outlineStroke"))
}

/// Do the effects on the whole of `n` leave its paint as it is ([`keep_paint`])? The Pathfinder
/// effects of a symbol instance do: they do nothing on it.
fn keeps_own_paint(n: &Node) -> bool {
    if matches!(n.kind, NodeKind::SymbolInstance { .. }) {
        return keep_paint(&vectorcraft_doc::symbol_overrides::art_effects(n));
    }
    keep_paint(&n.appearance.effects)
}

/// Whether effects on the object or its rows read the stroke from its appearance.
fn uses_object_stroke(n: &Node) -> bool {
    let outlines_stroke = |e: &Effect| e.visible && e.id == "path.outlineStroke";
    n.appearance.effects.iter().any(outlines_stroke)
        || n.appearance.items.iter().any(|item| matches!(item, AppearanceItem::Fill(_)) && shows(item) && item.effects().iter().any(outlines_stroke))
        || crate::has_plugin_effect(n)
}

pub(super) fn not_drawn(n: &Node, live_member: bool) -> bool {
    (!n.visible && !live_member) || n.is_ruler_guide() || n.hidden_by_view(true, true)
}

/// The bounds of each paint `nodes` draw in `doc`. Where two of them meet, an edge can hold more than
/// one paint. Art whose paints or their reach are not known from its outline (effects, brushes, type,
/// symbols, live art) counts as two paints everywhere.
pub fn paint_bounds(doc: &Document, nodes: &[Node]) -> Vec<Rect> {
    fn add(symbols: &SymbolBoxes, n: &Node, out: &mut Vec<Rect>) {
        // Once two paints are everywhere, no other bounds change the answer.
        if not_drawn(n, false) || n.opacity <= 0.0 || out.last() == Some(&EVERYWHERE) {
            return;
        }
        let changed = |effects: &[Effect]| effects.iter().any(|e| e.visible);
        let brushed = |item: &AppearanceItem| matches!(item, AppearanceItem::Stroke(s) if s.brush.is_some());
        let shown: Vec<_> = n.appearance.items.iter().filter(|item| shows(item)).collect();
        let unknown = n.is_compound_shape() || changed(&n.appearance.effects) || shown.iter().any(|item| changed(item.effects()) || brushed(item));
        match &n.kind {
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } if !unknown && shown.is_empty() => {
                let clip = n.clipping_path_index().filter(|_| !paints_clip(n));
                for (_, c) in children.iter().enumerate().filter(|(i, _)| Some(*i) != clip) {
                    add(symbols, c, out);
                }
            }
            NodeKind::Path { .. } | NodeKind::Compound { .. } if !unknown => {
                let bounds = crate::preview::visual_bounds(symbols, n);
                out.extend(bounds.into_iter().flat_map(|b| std::iter::repeat_n(b, shown.len().min(2))));
            }
            _ => out.extend([EVERYWHERE; 2]),
        }
    }
    let symbols = doc.symbol_boxes();
    let mut out = vec![];
    for n in nodes {
        add(&symbols, n, &mut out);
    }
    out
}

/// Add `bounds` to `list`, or to its first rectangle when the list is full.
fn add_bounds(list: &mut Vec<Rect>, bounds: Rect) {
    if list.len() < MOST_PAINTED {
        list.push(bounds);
    } else if let Some(first) = list.first_mut() {
        *first = first.union(bounds);
    }
}

/// Does a rectangle in `list` come within `reach` of `bounds`? Unknown bounds reach every one.
fn any_reaches(list: &[Rect], bounds: Option<Rect>, reach: f64) -> bool {
    let bounds = bounds.filter(|b| b.is_finite());
    list.iter().any(|p| {
        let p = p.inflate(reach, reach);
        bounds.is_none_or(|b| p.x0 <= b.x1 && p.x1 >= b.x0 && p.y0 <= b.y1 && p.y1 >= b.y0)
    })
}

/// How many leaf objects `n` draws, counted up to two, with the counts of the symbols met so far.
/// An instance with changes of its own can show objects that its symbol does not: it counts as two,
/// and so does art nested more than `left` levels deep.
fn drawn_leaves<'a>(doc: &'a Document, n: &'a Node, left: usize, symbols: &mut HashMap<&'a str, usize>) -> usize {
    if not_drawn(n, false) || n.opacity <= 0.0 {
        return 0;
    }
    let Some(left) = left.checked_sub(1) else { return 2 };
    // Each copy of a Transform effect is an object of its own, and so is each fill or stroke of a
    // container.
    let container = matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. } | NodeKind::SymbolInstance { .. });
    if crate::geometry_makes_copies(&n.appearance.effects) || container && n.appearance.items.iter().any(shows) {
        return 2;
    }
    match &n.kind {
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
            let mut leaves = 0;
            let clip = n.clipping_path_index().filter(|_| !paints_clip(n));
            for (_, c) in children.iter().enumerate().filter(|(i, _)| Some(*i) != clip) {
                leaves += drawn_leaves(doc, c, left, symbols);
                if leaves > 1 {
                    break;
                }
            }
            leaves
        }
        NodeKind::Path { .. } | NodeKind::Compound { .. } => usize::from(n.appearance.items.iter().any(shows)),
        NodeKind::SymbolInstance { symbol, .. } if n.extras().symbol_overrides.is_empty() => {
            if let Some(leaves) = symbols.get(symbol.as_str()) {
                return *leaves;
            }
            // A symbol inside its own art is not followed.
            symbols.insert(symbol, 2);
            let leaves = doc.symbols.iter().find(|s| s.name == *symbol).map_or(0, |s| drawn_leaves(doc, &s.art, left, symbols));
            symbols.insert(symbol, leaves);
            leaves
        }
        // They can hold several.
        NodeKind::SymbolInstance { .. } => 2,
        NodeKind::Text(t) if t.type_path_appearance().is_some() || t.runs.iter().any(|r| r.inline.is_some()) => 2,
        _ if is_live(n) => 2,
        _ => 1,
    }
}

/// The deepest symbol nesting in visible art, or `None` for blending or excess nesting.
fn plain_symbol_depth<'a>(doc: &'a Document, n: &'a Node, live_member: bool, left: usize, depths: &mut HashMap<&'a str, usize>) -> Option<usize> {
    if not_drawn(n, live_member) || n.opacity <= 0.0 {
        return Some(0);
    }
    let blended = |a: &Appearance| a.items.iter().any(|i| shows(i) && i.blend() != BlendMode::Normal);
    if n.blend != BlendMode::Normal || blended(&n.appearance) || matches!(&n.kind, NodeKind::Text(t) if t.type_path_appearance().is_some_and(blended))
    {
        return None;
    }
    if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
        if n.extras().symbol_overrides.iter().any(|o| o.blend.is_some_and(|b| b != BlendMode::Normal)) {
            return None;
        }
        let deeper = left.checked_sub(1)?;
        if let Some(&depth) = depths.get(symbol.as_str()) {
            return (depth <= left).then_some(depth);
        }
        // Treat a reference back to a symbol being visited as excess nesting.
        depths.insert(symbol.as_str(), DEEPEST + 1);
        let art = doc.symbols.iter().find(|s| s.name == *symbol);
        let depth = 1 + art.map_or(Some(0), |s| plain_symbol_depth(doc, &s.art, false, deeper, depths))?;
        depths.insert(symbol.as_str(), depth);
        return Some(depth);
    }
    n.children()
        .into_iter()
        .flatten()
        .try_fold(0, |depth, child| Some(depth.max(plain_symbol_depth(doc, child, live_member || is_live(n), left, depths)?)))
}

/// Do the members or strokes of `n` draw as they are: is `n` opaque, in Normal mode and unmasked,
/// with effects that keep their paint? The Knockout Group of `n` is not looked at
/// ([`Walk::knocks_out_art`]).
fn is_plain(n: &Node) -> bool {
    n.opacity >= 1.0
        && n.blend == BlendMode::Normal
        && !n.knockout_shape
        && n.extras().mask.is_none()
        && n.extras().shaper.is_none()
        && keeps_own_paint(n)
}

/// Does all that `n` paints hide what is under it? Live objects, images, symbols and placed documents
/// count as see-through, and so does art with an effect that can paint anything else.
fn is_opaque(n: &Node) -> bool {
    let only_geometry = |effects: &[Effect]| effects.iter().all(|e| !e.visible || crate::is_geometry_only(&e.id));
    let own = |a: &Appearance| a.items.iter().filter(|i| crate::paints(i)).all(|i| hides(i) && only_geometry(i.effects()));
    if !is_plain(n) || !only_geometry(&n.appearance.effects) {
        return false;
    }
    match &n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => own(&n.appearance),
        NodeKind::Text(t) => {
            let hides_all = |paint: &Paint| paint.is_none() || is_opaque_paint(paint);
            let characters = t.runs.iter().all(|r| {
                let s = &r.style;
                let stroke = !s.has_stroke() || (is_opaque_paint(&s.stroke) && !s.overprint_stroke);
                r.inline.is_none() && hides_all(&s.fill) && (s.fill.is_none() || !s.overprint_fill) && stroke
            });
            characters && t.type_path_appearance().is_none() && own(&n.appearance)
        }
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } if is_plain_container(n) => {
            let clip = n.clipping_path_index();
            children.iter().enumerate().all(|(i, c)| Some(i) == clip || not_drawn(c, false) || is_opaque(c))
        }
        _ => false,
    }
}

/// An area of the art and its bounds.
struct Cover {
    bounds: Rect,
    area: PathData,
    rule: FillRule,
    /// Whether it hides all that is under it.
    solid: bool,
}

/// One fill or stroke of a path as it draws: `item` without its effects along its own geometry.
pub(super) struct Piece {
    /// Its place in the path's appearance.
    index: usize,
    pub(super) item: AppearanceItem,
    keeps_paint: bool,
    pub(super) path: PathData,
    pub(super) rule: FillRule,
}

/// A stroke for above the dots.
struct Kept {
    stroke: Node,
    /// How many of [`Walk::covers`] lie below it.
    below: usize,
    /// The bounds used to cut the stroke, including its brush reach.
    bounds: Option<Rect>,
}

struct Clip {
    area: PathData,
    rule: FillRule,
    bounds: Option<Rect>,
    elements: usize,
}

impl Clip {
    fn new(outline: &BezPath, rule: FillRule) -> Self {
        let area = PathData::from_bezpath(outline);
        let bounds = area.bounds();
        Self { area, rule, bounds, elements: outline.elements().len() }
    }
}

/// A walk over the art, bottom to top.
struct Walk<'a> {
    doc: &'a Document,
    /// The boxes that keep what the brushes measure for the whole walk.
    boxes: SymbolBoxes<'a>,
    rules: &'a Rules<'a>,
    only_drawn_leaf: bool,
    /// The clipped parts of strokes that show through, indexed by position in `above`.
    seen: HashMap<usize, Option<Node>>,
    /// Bounds of the art painted so far, excluding kept strokes, and of the clip groups' areas from
    /// an earlier walk.
    painted: Vec<Rect>,
    /// Bounds of the areas of the clip groups met, with [`Rules::fills_clips`].
    filled: Vec<Rect>,
    /// Whether the current node casts a shadow that is made with its strokes in it.
    shadowed: bool,
    /// The areas the clip groups around the current node clip to, outermost first.
    clips: Vec<Clip>,
    below: Vec<Node>,
    /// The bounds of each stroke in `below`, with the reach of its brush.
    below_bounds: Vec<Option<Rect>>,
    above: Vec<Kept>,
    /// The areas of the art painted after the first stroke in `above`.
    covers: Vec<Cover>,
    /// Whether the walk could not separate strokes from the sampled art.
    uncut: bool,
    /// Whether strokes nested deeper than the walk goes stay in the art.
    deep: bool,
    cuts_left: usize,
    clip_elements_left: usize,
    pairs_left: usize,
    evaluated_left: usize,
    /// Which symbols may hold a white stroke.
    symbols: HashMap<String, bool>,
}

impl Walk<'_> {
    fn clipped_bounds(&self, bounds: Rect) -> Option<Rect> {
        self.clips.iter().try_fold(bounds, |bounds, clip| {
            let inside = bounds.intersect(clip.bounds?);
            (inside.width() > 0.0 && inside.height() > 0.0).then_some(inside)
        })
    }

    fn record_paint(&mut self, bounds: Option<Rect>) {
        // Unknown bounds overlap every stroke.
        let bounds = bounds.filter(|b| b.is_finite()).unwrap_or(EVERYWHERE);
        let Some(bounds) = self.clipped_bounds(bounds) else { return };
        add_bounds(&mut self.painted, bounds);
    }

    /// With [`Rules::fills_clips`], note the bounds of the area the dots of `n` are clipped to when it
    /// may have parts without paint, and of the strokes of `n` in that area ([`super::art_outline`]).
    fn fill_outline(&mut self, n: &Node) {
        if !self.rules.fills_clips {
            return;
        }
        let n = &*self.doc.with_open_fills_hidden_in(n);
        let outline = if has_empty_area(n) { crate::clip_outline(n) } else { None };
        let outline = outline.and_then(|(outline, _)| PathData::from_bezpath(&outline).bounds());
        if let Some(bounds) = craft_geom::union_opt(outline, self.outlined_strokes(n)).and_then(|b| self.clipped_bounds(b)) {
            add_bounds(&mut self.filled, bounds);
        }
    }

    /// The bounds of the strokes of `n` that the outline of the dots takes in: the same ones as in
    /// [`super::art_outline`]. Art that draws them only when it is evaluated counts with all it paints.
    fn outlined_strokes(&self, n: &Node) -> Option<Rect> {
        if not_drawn(n, false) || n.opacity <= 0.0 || n.clips() || crate::has_revolve(n) || crate::has_solid(n) || crate::has_plugin_effect(n) {
            return None;
        }
        match &n.kind {
            NodeKind::Path { .. } | NodeKind::Compound { .. } if !crate::has_transform_art(n) && !crate::has_transform_copies(n) => {
                let strokes = bare_strokes(n).into_iter();
                strokes.filter_map(|(piece, bare)| self.outlined_stroke(n.id, piece, &bare)).reduce(|a, b| a.union(b))
            }
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } if is_plain_container(n) => {
                let members = children.iter().skip(usize::from(n.extras().shaper.is_some()));
                members.filter_map(|c| self.outlined_strokes(c)).reduce(|a, b| a.union(b))
            }
            NodeKind::Text(_) | NodeKind::Image(_) | NodeKind::PlacedDocument(_) | NodeKind::SymbolInstance { .. } => None,
            _ if has_empty_area(n) => self.painted_extent(n),
            _ => None,
        }
    }

    /// The bounds of what the stroke `piece` paints along its `bare` subpaths, or along all of them
    /// with a brush.
    fn outlined_stroke(&self, id: NodeId, piece: Piece, bare: &[bool]) -> Option<Rect> {
        let mut path = piece.path;
        if !matches!(&piece.item, AppearanceItem::Stroke(s) if s.brush.is_some()) {
            keep_bare(&mut path, bare);
        }
        let stroke = path_node(id, path, piece.rule, Appearance { items: vec![piece.item], ..Default::default() });
        let reach = self.brush_reach(&stroke);
        stroke.visual_bounds().map(|b| b.inflate(reach, reach)).filter(|b| b.is_finite())
    }

    /// How far the brush art of `n`'s own strokes, its type path's included, can paint past them. The live
    /// effects in the art count.
    fn brush_reach(&self, n: &Node) -> f64 {
        let plain = self.plain_brush_reach(n);
        if plain > 0.0 { plain.max((self.rules.live_brush_reach)(&self.boxes, n)) } else { plain }
    }

    /// [`Self::brush_reach`] without the live effects in the art.
    fn plain_brush_reach(&self, n: &Node) -> f64 {
        let brushed = |item: &AppearanceItem| shows(item) && matches!(item, AppearanceItem::Stroke(s) if s.brush.is_some());
        let own = |n: &Node| n.appearance.items.iter().any(brushed);
        if own(n) || n.type_path_shape().is_some_and(|frame| own(&frame)) { (self.rules.brush_reach)(&self.boxes, n) } else { 0.0 }
    }

    /// The largest [`Self::brush_reach`] of `n` and the objects in it, and of the symbols they show.
    fn brush_reach_within(&self, n: &Node) -> f64 {
        let mut reach = (self.rules.live_brush_reach)(&self.boxes, n);
        n.walk(&mut |node| reach = reach.max(self.plain_brush_reach(node)));
        reach
    }

    fn painted_extent(&self, n: &Node) -> Option<Rect> {
        use crate::preview::{self, Measure};

        let symbols = self.boxes.unmeasured().with_brush_art(self.rules.symbol_brush_reach);
        let bounds = preview::bounds_in_with(&symbols, n, Affine::IDENTITY, Measure { preview: true, glyphs: false })?;
        let reach = self.brush_reach_within(n);
        Some(bounds.inflate(reach, reach))
    }

    /// Whether an object of `n`, a group or layer whose members knock each other out, may remove art of
    /// another one under it that would show without the knockout. Opaque objects hide that art anyway, and
    /// a see-through one removes nothing where its bounds meet none of the art below it in the group.
    fn knocks_out_art(&self, n: &Node) -> bool {
        let (NodeKind::Group { children, .. } | NodeKind::Layer { children, .. }) = &n.kind else { return true };
        if !is_plain_container(n) {
            return true;
        }
        let clip = n.clipping_path().map(|c| c.id);
        let elements = Node::knockout_elements(children).into_iter().filter(|e| Some(e.id) != clip && !not_drawn(e, false));
        let elements: Vec<(&Arc<Node>, bool)> = elements.map(|e| (e, is_opaque(e))).collect();
        if elements.iter().all(|(_, opaque)| *opaque) {
            return false;
        }
        let mut painted = vec![];
        for (e, opaque) in elements {
            let extent = self.painted_extent(e);
            // A group in this one takes its knockout, unless it is off there.
            if !opaque && (any_reaches(&painted, extent, 0.0) || (e.members_knock_out(true) && self.knocks_out_art(e))) {
                return true;
            }
            add_bounds(&mut painted, extent.filter(|b| b.is_finite()).unwrap_or(EVERYWHERE));
        }
        false
    }

    /// Whether `item` is a stroke that stays out of the dots.
    fn stays(&self, item: &AppearanceItem) -> bool {
        let AppearanceItem::Stroke(s) = item else { return false };
        s.visible
            && s.width > 0.0
            && s.opacity >= 1.0
            && s.blend == BlendMode::Normal
            && !s.overprint
            && is_white_paint(&s.paint)
            && keep_paint(&s.effects)
            && (self.rules.whole)(s)
    }

    /// Whether a white stroke may be found in `n`, as a quick test before its art is evaluated.
    fn may_hold(&mut self, n: &Node) -> bool {
        self.may_hold_within(n, MAX_DRAWN_DEPTH, false)
    }

    /// [`Self::may_hold`] for symbols nested up to `deeper` levels, the most a document draws.
    fn may_hold_within(&mut self, n: &Node, deeper: usize, live_member: bool) -> bool {
        if not_drawn(n, live_member) || (n.opacity <= 0.0 && !live_member) {
            return false;
        }
        let image = matches!(n.kind, NodeKind::Image(_));
        if n.appearance.items.iter().any(|i| self.stays(i) && (!image || crate::reshape::gives_image_shape(i.effects()))) {
            return true;
        }
        match &n.kind {
            NodeKind::Text(t) => {
                t.runs.iter().any(|r| r.style.has_stroke() && is_white_paint(&r.style.stroke))
                    || t.type_path_appearance().is_some_and(|a| a.items.iter().any(|i| self.stays(i)))
            }
            NodeKind::SymbolInstance { symbol, .. } => {
                if vectorcraft_doc::symbol_overrides::repaints(n) {
                    return true;
                }
                if let Some(held) = self.symbols.get(symbol) {
                    return *held;
                }
                let doc = self.doc;
                let Some(art) = doc.symbols.iter().find(|s| s.name == *symbol).filter(|_| deeper > 0) else { return false };
                // A symbol inside its own art adds nothing.
                self.symbols.insert(symbol.clone(), false);
                let held = self.may_hold_within(&art.art, deeper - 1, false);
                self.symbols.insert(symbol.clone(), held);
                held
            }
            // Live objects can draw art from hidden members.
            _ => n.children().is_some_and(|ch| ch.iter().any(|c| self.may_hold_within(c, deeper, live_member || is_live(n)))),
        }
    }

    /// `n` without its white strokes, which are added to the walk's; `None` when nothing of it is
    /// left. A node evaluated to find them is returned as that art.
    fn node(&mut self, n: &Node, deeper: usize) -> Option<Node> {
        if self.uncut {
            return None;
        }
        if !self.may_hold(n) || !is_plain(n) || (n.knockout == Knockout::On && self.knocks_out_art(n)) {
            self.paint_over(n, deeper, true);
            return Some(n.clone());
        }
        // A shadow is art below the strokes.
        let shadow = has_shadow(&n.appearance.effects);
        let outer = self.shadowed;
        if shadow {
            self.shadowed |= self.rules.shadows || !self.only_drawn_leaf || !has_solid_fills(n);
            self.record_paint(self.painted_extent(n));
        }
        let left = match &n.kind {
            NodeKind::Path { clipping: false, .. } | NodeKind::Compound { .. } if !crate::has_transform_art(n) && !crate::has_transform_copies(n) => {
                self.leaf(n)
            }
            NodeKind::Group { .. } | NodeKind::Layer { .. } if is_plain_container(n) => self.container(n, deeper),
            _ => {
                self.deep |= deeper == 0;
                let art = if deeper > 0 { self.evaluated(n) } else { None };
                match art {
                    Some(art) => self.node(&art, deeper - 1),
                    None if self.uncut => None,
                    None => {
                        self.paint_over(n, deeper, true);
                        Some(n.clone())
                    }
                }
            }
        };
        self.shadowed = outer;
        // The shadow of strokes alone still draws, from the strokes themselves.
        left.or_else(|| (shadow && !self.uncut).then(|| n.clone()))
    }

    /// `n` as the art it draws, when that takes evaluating.
    /// When there is no evaluated art, separation leaves `n` as it is and sampling checks its effects.
    fn evaluated(&mut self, n: &Node) -> Option<Node> {
        let made = drawn_art_within(self.doc, n, &mut self.evaluated_left);
        self.uncut |= made.is_none();
        made.flatten()
    }

    /// [`Self::node`] for a group or layer [`is_plain_container`] takes.
    fn container(&mut self, n: &Node, deeper: usize) -> Option<Node> {
        self.cover_effects(n);
        let mut kept: Vec<Arc<Node>> = vec![];
        let clips = n.clips();
        let clip_at = n.clipping_path_index();
        if clips {
            let Some((outline, rule)) = crate::clip_outline(n.clipping_path()?) else {
                // Everything in it is hidden.
                return Some(n.clone());
            };
            self.clips.push(Clip::new(&outline, rule));
        }
        let frame = usize::from(clips);
        for (i, c) in n.children()?.iter().enumerate() {
            // The clipping path stays where it is among the members.
            if Some(i) == clip_at {
                kept.push(c.clone());
                continue;
            }
            if self.uncut {
                continue;
            }
            if self.may_hold(c) {
                kept.extend(self.node(c, deeper).map(Arc::new));
            } else {
                self.paint_over(c, deeper, true);
                kept.push(c.clone());
            }
        }
        if clips {
            self.clips.pop();
        }
        if kept.len() <= frame {
            return None;
        }
        let mut out = n.clone();
        if let Some(ch) = out.children_mut() {
            *ch = kept;
        }
        if clips {
            self.fill_outline(&out);
        }
        Some(out)
    }

    /// [`Self::node`] for a path or compound path.
    fn leaf(&mut self, n: &Node) -> Option<Node> {
        self.cover_path_effects(n);
        let uses_stroke = uses_object_stroke(n);
        let top = n.appearance.items.iter().rposition(shows);
        let mut gone = vec![];
        let mut sample = None;
        for piece in pieces(n) {
            let Some(item) = n.appearance.items.get(piece.index) else { continue };
            self.cover_item_effects(n, item);
            let shadow = has_shadow(item.effects());
            if !uses_stroke && self.stays(item) {
                let index = piece.index;
                let seen = self.keep(n.id, piece).and_then(|kept| self.seen.get(&kept));
                if shadow || self.shadowed || (seen.is_some() && top != Some(index)) {
                    continue;
                }
                gone.push(index);
                if let Some(Some(through)) = seen {
                    sample = Some(without_inner_clips(through, self.clips.len()));
                }
            } else {
                self.cover(piece, true);
            }
        }
        let mut out = n.clone();
        let mut index = 0;
        out.appearance.items.retain(|_| {
            index += 1;
            !gone.contains(&(index - 1))
        });
        let out = out.appearance.items.iter().any(crate::paints).then_some(out);
        if let Some(out) = &out {
            self.fill_outline(out);
        }
        match (out, sample) {
            (Some(out), Some(through)) => Some(Node::group(n.id, vec![Arc::new(out), Arc::new(through)])),
            (out, sample) => out.or(sample),
        }
    }

    /// Add the stroke and return its index if it goes above the dots.
    fn keep(&mut self, id: NodeId, piece: Piece) -> Option<usize> {
        if self.uncut {
            return None;
        }
        let mut stroke = path_node(id, piece.path, piece.rule, Appearance { items: vec![piece.item], ..Default::default() });
        let brush_reach = self.brush_reach(&stroke);
        let bounds = stroke.visual_bounds();
        let mut brush_bounds = bounds.map(|b| b.inflate(brush_reach, brush_reach)).filter(|b| b.is_finite());
        if let Some(b) = brush_bounds {
            brush_bounds = Some(self.clipped_bounds(b)?);
        }
        let below = self.rules.below && !any_reaches(&self.painted, brush_bounds, self.rules.dot_reach);
        for clip in self.clips.iter().rev() {
            let Some(left) = self.clip_elements_left.checked_sub(clip.elements) else {
                self.uncut = true;
                return None;
            };
            self.clip_elements_left = left;
            stroke = clipped(stroke, clip.area.clone(), clip.rule);
        }
        if below {
            self.below.push(stroke);
            self.below_bounds.push(brush_bounds);
            return None;
        }
        let index = self.above.len();
        let reach = 1.0 + brush_reach;
        let bounds = if self.clips.is_empty() { bounds } else { stroke.visual_bounds() };
        let bounds = bounds.map(|b| b.inflate(reach, reach));
        self.above.push(Kept { stroke, below: self.covers.len(), bounds });
        Some(index)
    }

    /// Note that `n` is painted over the art so far. `solid` tracks whether its containers are
    /// opaque, unmasked, and in Normal mode with effects that keep their paint and no knockout that
    /// removes art ([`Self::knocks_out_art`]).
    fn paint_over(&mut self, n: &Node, deeper: usize, solid: bool) {
        if self.uncut || !n.visible {
            return;
        }
        if not_drawn(n, false) || n.opacity <= 0.0 {
            // The outline of the dots includes it.
            self.fill_outline(n);
            return;
        }
        let draws_other_art = |e: &Effect| e.visible && (e.id == crate::CROP_MARKS || crate::addons::color::is_color_effect(&e.id));
        if super::has_halftone(n) || n.appearance.effects.iter().any(draws_other_art) {
            self.cover_replacement(n);
            return;
        }
        let solid = solid
            && n.opacity >= 1.0
            && n.blend == BlendMode::Normal
            && !n.knockout_shape
            && n.extras().mask.is_none()
            && keeps_own_paint(n)
            // Covers count only over the strokes kept so far.
            && (self.above.is_empty() || n.knockout != Knockout::On || !self.knocks_out_art(n));
        match &n.kind {
            NodeKind::Path { .. } | NodeKind::Compound { .. } if !crate::has_transform_art(n) && !crate::has_transform_copies(n) => {
                self.cover_path_effects(n);
                self.fill_outline(n);
                for piece in pieces(n) {
                    if let Some(item) = n.appearance.items.get(piece.index) {
                        self.cover_item_effects(n, item);
                    }
                    self.cover(piece, solid);
                }
            }
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. }
                if !n.is_compound_shape() && !crate::has_container_appearance(n) && !paints_clip(n) && n.extras().shaper.is_none() =>
            {
                self.cover_effects(n);
                let clips = n.clips();
                if clips {
                    let Some((outline, rule)) = n.clipping_path().and_then(|clip| crate::clip_outline(clip)) else { return };
                    self.fill_outline(n);
                    self.clips.push(Clip::new(&outline, rule));
                }
                let clip = n.clipping_path_index();
                children.iter().enumerate().filter(|(i, _)| Some(*i) != clip).for_each(|(_, c)| self.paint_over(c, deeper, solid));
                if clips {
                    self.clips.pop();
                }
            }
            _ => self.paint_other(n, deeper, solid),
        }
    }

    fn cover_replacement(&mut self, n: &Node) {
        let reach = super::reach(n);
        let bounds = self.painted_extent(n).map(|b| b.inflate(reach, reach));
        self.record_paint(bounds);
        self.fill_outline(n);
        if let Some(bounds) = bounds {
            self.cover_area(shapes::rectangle(bounds), FillRule::NonZero, false);
        }
    }

    fn paint_other(&mut self, n: &Node, deeper: usize, solid: bool) {
        self.record_paint(self.painted_extent(n));
        self.fill_outline(n);
        if self.above.is_empty() {
            return;
        }
        let art = if deeper > 0 { self.evaluated(n) } else { None };
        if let Some(art) = art {
            // The outline of the dots reads `n` itself, noted above.
            let filled = std::mem::take(&mut self.filled);
            self.paint_over(&art, deeper - 1, solid);
            self.filled = filled;
        } else if !self.uncut {
            self.cover_effects(n);
            self.cover_unknown(n);
        }
    }

    /// Record raster effects over earlier strokes before keeping any strokes of this object.
    fn cover_effects(&mut self, n: &Node) {
        let has_raster = |effects: &[Effect]| !crate::raster_effects(effects).is_empty();
        if has_raster(&n.appearance.effects) && self.cover_effect_bounds(n) {
            return;
        }
        for item in n.appearance.items.iter().filter(|i| shows(i) && has_raster(i.effects())) {
            let mut row = n.clone();
            row.appearance.items = vec![item.clone()];
            row.appearance.contents_index = None;
            self.cover_effect_bounds(&row);
        }
    }

    /// Record the path's object-level raster effects before its paint items.
    fn cover_path_effects(&mut self, n: &Node) {
        if crate::raster_effects(&n.appearance.effects).is_empty() {
            return;
        }
        let mut object = n.clone();
        crate::pin_transforms(&mut object);
        for item in &mut object.appearance.items {
            item.effects_mut().retain(|e| crate::is_geometry_only(&e.id));
        }
        self.cover_effect_bounds(&object);
    }

    /// Record one paint item's raster effects before the item.
    fn cover_item_effects(&mut self, n: &Node, item: &AppearanceItem) {
        if crate::raster_effects(item.effects()).is_empty() {
            return;
        }
        let mut row = n.clone();
        crate::pin_transforms(&mut row);
        row.appearance.effects.retain(|e| crate::is_geometry_only(&e.id));
        row.appearance.items = vec![item.clone()];
        row.appearance.contents_index = None;
        self.cover_effect_bounds(&row);
    }

    /// Add a cover when raster effects extend the visual bounds.
    fn cover_effect_bounds(&mut self, n: &Node) -> bool {
        use crate::preview::{self, Measure};

        let painted = self.painted_extent(n);
        self.record_paint(painted);
        if self.above.is_empty() {
            return painted.is_some();
        }
        let symbols = self.doc.symbol_boxes();
        let extent = preview::bounds_in_with(&symbols, n, Affine::IDENTITY, Measure { preview: true, glyphs: false });
        let Some(extent) = extent else { return false };
        if preview::visual_bounds(&symbols, n).is_some_and(|b| b.contains_rect(extent)) {
            return false;
        }
        self.cover_area(shapes::rectangle(extent), FillRule::NonZero, false);
        true
    }

    /// [`Self::paint_over`] for an image or other art that may show what is under parts of it.
    fn cover_unknown(&mut self, n: &Node) {
        let area = match crate::clip_outline(n) {
            Some((outline, rule)) if !outline.is_empty() => Some((PathData::from_bezpath(&outline), rule)),
            _ => n.geometric_bounds().map(|b| (shapes::rectangle(b), FillRule::NonZero)),
        };
        if let Some((area, rule)) = area {
            self.cover_area(area, rule, false);
        }
    }

    /// Note that `piece` is painted over the art so far, with `solid` as for [`Self::paint_over`].
    fn cover(&mut self, piece: Piece, solid: bool) {
        if !shows(&piece.item) {
            return;
        }
        let solid = solid && piece.keeps_paint && hides(&piece.item);
        let outset = piece.item.paint().contour_outset();
        let (area, rule) = match &piece.item {
            AppearanceItem::Fill(_) => (piece.path, piece.rule),
            AppearanceItem::Stroke(s) => {
                let Ok(outline) = crate::stroke::try_outline_region(&piece.path, piece.rule, s) else {
                    self.record_paint(None);
                    self.uncut |= !self.above.is_empty();
                    return;
                };
                if s.brush.is_some() {
                    let nominal = craft_geom::union_opt(piece.path.bounds(), outline.bounds());
                    let brushed = path_node(NodeId(0), piece.path, piece.rule, Appearance { items: vec![piece.item], ..Default::default() });
                    let reach = self.brush_reach(&brushed).max(outset);
                    let bounds = nominal.map(|b| b.inflate(reach, reach));
                    self.record_paint(bounds);
                    if let Some(bounds) = bounds {
                        self.cover_area(shapes::rectangle(bounds), FillRule::NonZero, false);
                    }
                    return;
                }
                (outline, FillRule::NonZero)
            }
        };
        let bounds = area.bounds().map(|b| b.inflate(outset, outset));
        self.record_paint(bounds);
        if outset > 0.0
            && let Some(bounds) = bounds
        {
            self.cover_area(shapes::rectangle(bounds), FillRule::NonZero, false);
        }
        self.cover_area(area, rule, solid);
    }

    fn cover_area(&mut self, mut area: PathData, mut rule: FillRule, solid: bool) {
        if self.above.is_empty() || self.uncut {
            return;
        }
        if !self.clips.is_empty() && !self.overlaps_kept_stroke(&area) {
            return;
        }
        for clip in &self.clips {
            let Some(left) = self.cuts_left.checked_sub(1) else {
                self.uncut = true;
                return;
            };
            self.cuts_left = left;
            let Ok(inside) = try_boolean(&area, rule, &clip.area, clip.rule, BoolOp::Intersect, DEFAULT_PRECISION) else {
                self.uncut = true;
                return;
            };
            if inside.is_empty() {
                return;
            }
            (area, rule) = (inside, FillRule::NonZero);
        }
        if let Some(bounds) = area.bounds() {
            self.covers.push(Cover { bounds, area, rule, solid });
        }
    }

    fn overlaps_kept_stroke(&mut self, area: &PathData) -> bool {
        let Some(bounds) = area.bounds().and_then(|b| self.clipped_bounds(b)) else { return false };
        for stroke in &self.above {
            let Some(left) = self.pairs_left.checked_sub(1) else {
                self.uncut = true;
                return false;
            };
            self.pairs_left = left;
            if stroke.bounds.is_some_and(|b| overlaps(bounds, b)) {
                return true;
            }
        }
        false
    }
}

fn overlaps(a: Rect, b: Rect) -> bool {
    a.x0 < b.x1 && a.x1 > b.x0 && a.y0 < b.y1 && a.y1 > b.y0
}

fn item_opacity(item: &AppearanceItem) -> f32 {
    match item {
        AppearanceItem::Fill(f) => f.opacity,
        AppearanceItem::Stroke(s) => s.opacity,
    }
}

/// Does `item` leave a mark: does it paint, and not at 0% opacity?
fn shows(item: &AppearanceItem) -> bool {
    crate::paints(item) && item_opacity(item) > 0.0
}

/// Does `item` hide all that is under its area?
fn hides(item: &AppearanceItem) -> bool {
    let (blend, overprint, brushed) = match item {
        AppearanceItem::Fill(f) => (f.blend, f.overprint, false),
        AppearanceItem::Stroke(s) => (s.blend, s.overprint, s.brush.is_some()),
    };
    is_opaque_paint(item.paint()) && item_opacity(item) >= 1.0 && blend == BlendMode::Normal && !overprint && !brushed
}

/// Is `paint` opaque in all of the area it paints?
fn is_opaque_paint(paint: &Paint) -> bool {
    match paint {
        Paint::Solid { .. } => true,
        Paint::Gradient(g) => {
            g.gradient.stops.iter().all(|s| s.opacity >= 1.0) && g.freeform.as_ref().is_none_or(|f| f.points.iter().all(|p| p.opacity >= 1.0))
        }
        Paint::Pattern { .. } | Paint::None => false,
    }
}

/// Does a path or compound path have fills that all hide the shadow beneath them?
fn has_solid_fills(n: &Node) -> bool {
    let solid = |item: &AppearanceItem| hides(item) && item.effects().iter().all(|e| !e.visible || is_shadow(e));
    let mut fills = n.appearance.items.iter().filter(|item| item.is_fill() && crate::paints(item));
    matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) && fills.next().is_some_and(solid) && fills.all(solid)
}

/// Does group or layer `n` draw its members as they are, with nothing of its own but a shadow?
pub(super) fn is_plain_container(n: &Node) -> bool {
    !n.is_compound_shape() && !crate::group::has_own_paint(n) && !crate::has_geometry(&n.appearance.effects) && !paints_clip(n)
}

/// Is a clip group, live art that can make one, a path without a visible fill or see-through art at
/// 0% opacity in the visible art of `n`?
fn has_empty_area(n: &Node) -> bool {
    if !n.visible {
        return false;
    }
    if not_drawn(n, false) || n.opacity <= 0.0 {
        return true;
    }
    match &n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => {
            // An effect can shrink the fill or put a stroke outside it.
            let items = &n.appearance.items;
            !items.iter().any(|i| matches!(i, AppearanceItem::Fill(_)) && shows(i)) || items.iter().any(|i| !i.effects().is_empty())
        }
        NodeKind::Text(t) => t.runs.iter().any(|r| r.style.fill.is_none()),
        _ => n.clips() || is_live(n) || n.children().is_some_and(|ch| ch.iter().any(|c| has_empty_area(c))),
    }
}

/// Does `n` clip to a path that has a fill or stroke?
fn paints_clip(n: &Node) -> bool {
    n.clipping_path().is_some_and(|clip| crate::clip_paints(clip))
}

/// The fills and strokes of path or compound path `n` that paint, bottom to top.
pub(super) fn pieces(n: &Node) -> Vec<Piece> {
    let Some((path, rule, ctx, base)) = crate::bake::leaf_base(n) else { return vec![] };
    let items = n.appearance.items.iter().zip(&base.appearance.items).enumerate();
    items
        .filter(|(_, (item, _))| shows(item))
        .map(|(index, (item, carried))| {
            let keeps_paint = keep_paint(item.effects());
            let (path, mut item) = crate::bake::apply_item(item, carried, &path, &ctx);
            item.effects_mut().clear();
            Piece { index, item, keeps_paint, path, rule }
        })
        .collect()
}

fn path_node(id: NodeId, path: PathData, rule: FillRule, appearance: Appearance) -> Node {
    let mut n = Node::path(id, path, appearance);
    if let NodeKind::Path { rule: r, .. } = &mut n.kind {
        *r = rule;
    }
    n
}

/// `n` in a clip group that shows it inside `area`.
fn clipped(n: Node, area: PathData, rule: FillRule) -> Node {
    let id = n.id;
    let mut clip = path_node(id, area, rule, Appearance::default());
    clip.set_clipping_path(true);
    Node::new(id, NodeKind::Group { children: vec![Arc::new(clip), Arc::new(n)], clip: true })
}

/// `n` as the art it draws in `doc`, when that takes evaluating ([`Walk::evaluated`]).
pub(super) fn drawn_art(doc: &Document, n: &Node) -> Option<Node> {
    let of = Some(doc);
    match &n.kind {
        NodeKind::Group { .. } if n.is_compound_shape() => {
            let hook = |c: &Node| crate::outline_object(of, c);
            if n.appearance.effects.is_empty() { crate::compound_shape_art(of, n, Some(&hook)) } else { None }
        }
        NodeKind::Group { .. } | NodeKind::Layer { .. } if paints_clip(n) => crate::expand_clipping(n),
        NodeKind::Group { .. } | NodeKind::Layer { .. } => crate::evaluate_container(of, n),
        NodeKind::Path { .. } | NodeKind::Compound { .. } => crate::expand_outlined(of, n, None),
        NodeKind::Text(t) if t.runs.iter().all(|r| r.inline.is_none()) => crate::reshape::as_art(of, n, None),
        NodeKind::Image(_) if n.appearance.items.iter().any(|i| shows(i) && crate::reshape::gives_image_shape(i.effects())) => {
            crate::reshape::as_art(of, n, None)
        }
        NodeKind::SymbolInstance { symbol, .. } => {
            let sym = doc.symbols.iter().find(|s| s.name == *symbol)?;
            if !reserve_placement_work(|| sym.art.count_with_masks()) {
                return None;
            }
            let art = vectorcraft_doc::symbol_overrides::instance_art(&sym.art, n);
            crate::reshape::as_art(of, n, Some(&art))
        }
        NodeKind::PlacedDocument(_) => None,
        _ if is_live(n) => Some(crate::expand_live_deep(of, n)).filter(|m| !is_live(m)),
        _ => None,
    }
}

/// [`drawn_art`], with its copies and live art reserved before they are made and its nodes taken from
/// the `left` that evaluations share. `None` means the work exceeds that budget. `Some(None)` means
/// the evaluation produced no art, and `Some(Some(art))` returns the art it produced. An incomplete
/// effect is reported to a whole-effect evaluation ([`crate::try_whole_effects`]) only when art is
/// returned.
pub(super) fn drawn_art_within(doc: &Document, n: &Node, left: &mut usize) -> Option<Option<Node>> {
    let (made, incomplete) = crate::geometry::trial_effects(|| {
        with_placement_work(left, || {
            let art = drawn_art(doc, n);
            let nodes = art.as_ref().map_or(0, Node::count_with_masks);
            (art, nodes)
        })
    });
    let (art, _) = made?;
    if incomplete && art.is_some() {
        crate::note_incomplete_effect();
    }
    Some(art)
}

/// `n`, a group [`clipped`] made, without the `count` clip groups [`Walk::keep`] put directly
/// inside it, for a place where those clips already apply.
fn without_inner_clips(n: &Node, count: usize) -> Node {
    let inner = |m: &Arc<Node>| m.children().and_then(|ch| ch.get(1)).cloned();
    let mut out = n.clone();
    if let Some(shown) = out.children_mut().and_then(|ch| ch.get_mut(1)) {
        for _ in 0..count {
            let Some(next) = inner(shown) else { break };
            *shown = next;
        }
    }
    out
}

/// Strokes cut by the art above them ([`cut`]).
#[derive(Default)]
struct Shown {
    /// The parts with nothing above them.
    above: Vec<Node>,
    /// The parts under covers that may show them, and under no other.
    through: Vec<Node>,
    /// The clipped parts, by stroke index, for strokes under see-through covers.
    seen: HashMap<usize, Option<Node>>,
}

/// `strokes` without the parts that the `covers` painted after them hide.
fn cut(strokes: Vec<Kept>, covers: &[Cover], mut left: usize, pairs_left: usize) -> Option<Shown> {
    if strokes.len().saturating_mul(covers.len()) > pairs_left {
        return None;
    }
    let less = |area: &PathData, c: &Cover| try_boolean(area, FillRule::NonZero, &c.area, c.rule, BoolOp::Difference, DEFAULT_PRECISION).ok();
    let mut out = Shown::default();
    for (index, Kept { stroke, below, bounds }) in strokes.into_iter().enumerate() {
        let Some(b) = bounds else { continue };
        let over = |c: &&Cover| overlaps(c.bounds, b);
        let over: Vec<&Cover> = covers.get(below..).unwrap_or_default().iter().filter(over).collect();
        if over.is_empty() {
            out.above.push(stroke);
            continue;
        }
        left = left.checked_sub(over.len())?;
        let (hiding, showing): (Vec<&Cover>, Vec<&Cover>) = over.into_iter().partition(|c| c.solid);
        let mut open = shapes::rectangle(b);
        for c in hiding {
            open = less(&open, c)?;
        }
        let mut shown = open.clone();
        for c in &showing {
            shown = less(&shown, c)?;
        }
        if !showing.is_empty() {
            let through = try_boolean(&open, FillRule::NonZero, &shown, FillRule::NonZero, BoolOp::Difference, DEFAULT_PRECISION).ok()?;
            let through = (!through.is_empty()).then(|| clipped(stroke.clone(), through, FillRule::NonZero));
            out.through.extend(through.clone());
            out.seen.insert(index, through);
        }
        if !shown.is_empty() {
            out.above.push(clipped(stroke, shown, FillRule::NonZero));
        }
    }
    Some(out)
}

/// Does `n` draw anything?
fn draws(n: &Node) -> bool {
    if not_drawn(n, false) || n.opacity <= 0.0 {
        return false;
    }
    if n.appearance.effects.iter().any(|e| e.visible && !is_shadow(e)) {
        return true;
    }
    match &n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => n.appearance.items.iter().any(shows),
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } if is_plain_container(n) => {
            let clip = n.clipping_path_index();
            children.iter().enumerate().any(|(i, c)| Some(i) != clip && draws(c))
        }
        _ => true,
    }
}

#[cfg(test)]
mod tests;
