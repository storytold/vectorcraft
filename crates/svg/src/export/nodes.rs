use std::collections::{HashSet, VecDeque};
use std::sync::Arc;

use craft_geom::kurbo::PathEl;
use vectorcraft_doc::{MaskId, OpacityMask};

use super::output::{sanitize_id, valid_xml_value, xml_attr_escape};
use super::paint::{StrokePlan, exact_matrix, has_raster, pixel_gradient};
use super::text::OUTLINE_TOLERANCE;
use super::{
    Affine, AppearanceItem, BezPath, BlendMode, Document, FillRule, FilterContext, HashMap, ImageTag, Node, NodeKind, Paint, PathData, Props, Rect,
    StrokeAlign, StrokeLayer, StrokeSpace, Writer, Written, WrittenShape, blend_css, css, fmt_num, stroke,
};

#[cfg(test)]
thread_local! {
    static ART_PATH_FORMATS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Nodes inspected for strokes in nested symbol art on this thread.
    static NESTED_STROKE_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The limit exports on this thread use in place of [`MAX_SYMBOL_TEXT`].
    static SYMBOL_TEXT_LIMIT: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_SYMBOL_TEXT) };
}

/// A symbol's definitions and the instance transforms that can `<use>` them.
pub(super) struct SymbolDef {
    reuse: Reuse,
    nested_strokes: NestedStrokes,
    /// The art can hold the pieces of a mesh-warped image ([`holds_warp_pieces`]) and the file
    /// writes them wider ([`Writer::page_pieces`]).
    warp_pieces: bool,
    /// The regular definition and, when needed, one that retains clear bounds for live filters: for
    /// the symbol's own size and axes (`None`) and, when the art holds `warp_pieces`, for each
    /// other size and turn on the page (the bits of the placement's rounded linear part).
    written: HashMap<Option<[u32; 4]>, [Option<WrittenSymbol>; 2]>,
}

struct WrittenSymbol {
    id: String,
    filter_dependent: bool,
    /// The objects in the placed art of the 9-slice instances in the def (see
    /// [`Writer::symbol_nodes`]), charged again for each `<use>` of it.
    nodes: u64,
    /// The copies of symbol art written in the def ([`MaskLog::copies`]).
    copies: usize,
    /// The masks written with the def ([`MaskLog`]).
    masks: Vec<Arc<WrittenMasks>>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct SymbolKey {
    name: String,
    appearance: SymbolAppearance,
    nesting: Option<u32>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum SymbolAppearance {
    Base,
    Sampled([u32; 3]),
    Scaled(u64),
}

impl SymbolAppearance {
    /// The instance art that can be shared, independent of placement.
    fn of(inst: &Node) -> Option<Self> {
        if !inst.extras().symbol_overrides.is_empty() || vectorcraft_brush::stain(inst).is_some() {
            return None;
        }
        let scale = inst.art_stroke_scale();
        match (scale != 1.0, inst.extras().repeater_color.is_some()) {
            (false, false) => Some(Self::Base),
            (false, true) => sampled_symbol_ink(inst).map(Self::Sampled),
            (true, false) => Some(Self::Scaled(scale.to_bits())),
            (true, true) => None,
        }
    }
}

/// The exact Lab components used by a generated Repeater color. Other stored paints
/// can require placement-specific work and stay in the existing per-instance path.
fn sampled_symbol_ink(node: &Node) -> Option<[u32; 3]> {
    let Paint::Solid { color: vectorcraft_color::Color::Lab { l, a, b }, swatch: None, tint } = node.extras().repeater_color.as_deref()? else {
        return None;
    };
    (*tint == 1.0 && [*l, *a, *b].iter().all(|value| value.is_finite())).then(|| [l.to_bits(), a.to_bits(), b.to_bits()])
}

/// Which instance transforms paint a symbol's art exactly as the def under that transform (the
/// canvas transforms the art's geometry alone: stroke weights, effects, patterns and unlinked
/// masks stay put).
#[derive(Clone, Copy)]
pub(crate) struct Reuse {
    /// Translations (no pattern paints or unlinked masks).
    moves: bool,
    /// Rigid transforms (nor effects or brushes).
    turns: bool,
    /// Reflections when the other restrictions allow them (no uneven width profiles).
    reflects: bool,
    /// Any other transform (nor strokes or live objects).
    scales: bool,
}

/// Can `art`, with the symbols and patterns it shows, hold the pieces of a mesh-warped image? They
/// overlap by a set distance along the page's axes, so a def of such art stands only for placements
/// with the size and the axes it was written for ([`keeps_page_axes`]). `find` finds a symbol of
/// `doc` by name.
pub(super) fn holds_warp_pieces<'d>(doc: &'d Document, find: &dyn Fn(&str) -> Option<&'d vectorcraft_doc::Symbol>, art: Vec<&'d Node>) -> bool {
    let bends = |e: &vectorcraft_doc::Effect| e.visible && (e.id.starts_with("warp.") || e.id.starts_with("distort."));
    let (mut stack, mut symbols, mut patterns) = (art, HashSet::new(), HashSet::new());
    while let Some(n) = stack.pop() {
        if n.extras().warp_piece || n.is_distorted_image() || matches!(n.kind, NodeKind::Envelope { .. } | NodeKind::PlacedDocument(_)) {
            return true;
        }
        let mut show = |name: &'d str| {
            if symbols.insert(name)
                && let Some(s) = find(name)
            {
                stack.push(&s.art);
            }
        };
        let mut paints = vec![];
        for ap in node_appearances(n) {
            if ap.effects.iter().chain(ap.items.iter().flat_map(|i| i.effects())).any(bends) {
                return true;
            }
            paints.extend(ap.items.iter().map(|i| i.paint()));
        }
        match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => show(symbol),
            NodeKind::Text(t) => {
                for run in &t.runs {
                    paints.extend([&run.style.fill, &run.style.stroke]);
                    if let Some(art) = &run.inline {
                        show(&art.symbol);
                    }
                }
            }
            _ => {}
        }
        for p in paints {
            if let Paint::Pattern { pattern, .. } = p
                && patterns.insert(pattern.as_str())
                && let Some(def) = doc.pattern(pattern)
            {
                stack.extend(def.art.iter().map(|a| &**a));
            }
        }
        stack.extend(n.extras().mask.as_ref().map(|m| &*m.art));
        stack.extend(n.children().into_iter().flatten().map(|c| &**c));
    }
    false
}

/// How deep symbols may sit in one another's art (deeper instances are left out).
const MAX_SYMBOL_NEST: u32 = 8;

/// How many symbol defs an export writes for a size or turn of their own because the symbol holds a
/// bent image ([`holds_warp_pieces`]). Further sizes and turns use the symbol's regular def.
const MAX_PLACED_SYMBOLS: u32 = 256;

/// How much text (in bytes) copies of symbol art add to one file before no more are started, as
/// much as an EPS file may hold: each instance that can't share a definition writes its symbol's
/// art again, with every such instance nested in it, so nesting depth alone doesn't bound the file.
/// The text of a copy counts when the copy ends, so copies nested in it can start after its own text
/// has passed the limit.
const MAX_SYMBOL_TEXT: usize = 256 << 20;

/// What an export that reaches [`MAX_SYMBOL_TEXT`] leaves out.
const SYMBOL_TEXT: &str = "the symbol art is too large for SVG: symbol instances past 256 MB of copied symbol art were left out";

/// A copy of symbol art being written ([`Writer::start_symbol_copy`]).
struct SymbolCopy {
    /// [`Writer::symbol_text`] before the copy's own text.
    counted: usize,
    /// The length of the body before the copy.
    body: usize,
    /// [`Writer::shared_len`] before the copy.
    shared: usize,
    /// How many times the copy's text in the body counts: once, and once for each knockout shape
    /// that will repeat it. 0 in such a shape.
    times: usize,
}

/// Whether writing this art can try to place another symbol, whose output depends on depth.
fn has_symbol_placements(n: &Node) -> bool {
    matches!(n.kind, NodeKind::SymbolInstance { .. })
        || matches!(&n.kind, NodeKind::Text(t) if t.runs.iter().any(|r| r.inline.is_some()))
        || vectorcraft_doc::live::is_live(n)
        || n.extras().mask.as_ref().is_some_and(|m| has_symbol_placements(&m.art))
        || n.children().into_iter().flatten().any(|child| has_symbol_placements(child))
}

/// Gradient placement and outside-aligned stroke masks need the shape's geometric box.
/// Solid colours and patterns do not, so avoid walking their path geometry for a box.
fn export_shape_bounds(n: &Node) -> Option<Rect> {
    n.appearance
        .items
        .iter()
        .any(|item| match item {
            AppearanceItem::Fill(f) => f.visible && matches!(f.paint, Paint::Gradient(_)),
            AppearanceItem::Stroke(s) => {
                s.visible && s.width > 0.0 && !s.paint.is_none() && (matches!(s.paint, Paint::Gradient(_)) || s.align == StrokeAlign::Outside)
            }
        })
        .then(|| n.geometric_bounds())
        .flatten()
}

fn uneven_width(stroke: &StrokeLayer) -> bool {
    stroke.profile.as_ref().is_some_and(|profile| profile.points.iter().any(|&(_, left, right)| left != right))
}

/// The canvas places the centerline before stroking it. When SVG outlines in local coordinates,
/// a reflection reverses the path normal, so exchange the two widths before forming the outline.
fn reflected_width_appearance(appearance: &vectorcraft_doc::Appearance) -> Option<vectorcraft_doc::Appearance> {
    if !appearance.painted_strokes().any(|s| s.width > 0.0 && uneven_width(s)) {
        return None;
    }
    let mut appearance = appearance.clone();
    for item in &mut appearance.items {
        if let AppearanceItem::Stroke(stroke) = item
            && uneven_width(stroke)
            && let Some(profile) = &mut stroke.profile
        {
            for (_, left, right) in &mut profile.points {
                std::mem::swap(left, right);
            }
            if stroke.gradient_mode == vectorcraft_doc::StrokeGradientMode::Across
                && stroke.path_gradient().is_some()
                && let Paint::Gradient(paint) = &mut stroke.paint
            {
                // Across uses the same path normal. Reverse its complete visible ramp, including
                // repeated runs, so its colors reach the same sides as on the canvas.
                if let std::borrow::Cow::Owned(ramp) = paint.gradient.unrolled() {
                    paint.gradient = ramp;
                }
                paint.gradient.reverse();
            }
        }
    }
    Some(appearance)
}

/// The node's appearance and, for type outside perspective, its drawable type path's appearance.
fn node_appearances(n: &Node) -> impl Iterator<Item = &vectorcraft_doc::Appearance> {
    let type_path = match &n.kind {
        NodeKind::Text(t) if n.extras().perspective.is_none() => t.type_path_appearance(),
        _ => None,
    };
    std::iter::once(&*n.appearance).chain(type_path)
}

#[derive(Default)]
struct NestedStrokes {
    ordinary: bool,
    inline: bool,
    inline_lobes: bool,
    inline_uneven_width: bool,
    own_lobes: bool,
}

/// Find the symbol's own strokes and the nested strokes that can depend on placement. Visit each
/// symbol once per placement mode and stretch state.
fn nested_strokes<'d>(doc: &Document, find: &dyn Fn(&str) -> Option<&'d vectorcraft_doc::Symbol>, art: &Node) -> NestedStrokes {
    let mut found = NestedStrokes::default();
    let mut visited = HashSet::new();
    let mut pending = VecDeque::from([(art, None, false, 0)]);
    while let Some((art, is_inline, stretched, depth)) = pending.pop_front() {
        let mut enqueue = |name: &str, is_inline: bool, xf: Affine| {
            let stretched = stretched || !is_similarity(xf) || (is_inline && !is_similarity(doc.symbol_natural_xf(name)));
            if depth < MAX_SYMBOL_NEST
                && let Some(s) = find(name)
                && visited.insert((s.name.as_str(), is_inline, stretched))
            {
                pending.push_back((&*s.art, Some(is_inline), stretched, depth + 1));
            }
        };
        scan_nested_strokes(art, is_inline, stretched, &mut enqueue, &mut found);
        if found.ordinary && found.inline_lobes && found.inline_uneven_width {
            break;
        }
    }
    found
}

/// Scan this art's own nodes and collect the symbol references to visit next.
fn scan_nested_strokes(n: &Node, is_inline: Option<bool>, stretched: bool, enqueue: &mut impl FnMut(&str, bool, Affine), found: &mut NestedStrokes) {
    #[cfg(test)]
    NESTED_STROKE_VISITS.with(|count| count.set(count.get() + 1));

    let unknown = matches!(n.kind, NodeKind::PlacedDocument(_) | NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_));
    let strokes = || node_appearances(n).flat_map(|ap| ap.painted_strokes()).filter(|s| s.width > 0.0);
    if is_inline == Some(false) {
        found.ordinary = found.ordinary || unknown || strokes().next().is_some();
    } else {
        if is_inline == Some(true) {
            found.inline = found.inline || unknown || strokes().next().is_some();
            found.inline_uneven_width = found.inline_uneven_width || strokes().any(uneven_width);
        }
        let lobes = if is_inline == Some(true) { &mut found.inline_lobes } else { &mut found.own_lobes };
        let mut line = None;
        *lobes = *lobes
            || unknown
            || strokes().any(|s| {
                if s.dash.is_some()
                    || s.brush.is_some()
                    || s.effects.iter().any(|e| e.visible)
                    || n.appearance.effects.iter().any(|e| e.visible)
                    || matches!(&s.paint, Paint::Gradient(g) if g.contour().is_some())
                {
                    return true;
                }
                let NodeKind::Path { path, live: None, .. } = &n.kind else { return true };
                let line = line.get_or_insert_with(|| path.to_bezpath());
                if s.profile.is_some() {
                    // The normals along one straight segment per open subpath cannot cross.
                    let (subpaths, remainder) = line.elements().as_chunks::<2>();
                    return !subpaths.iter().all(|els| matches!(els, [PathEl::MoveTo(_), PathEl::LineTo(_)])) || !remainder.is_empty();
                }
                if stretched {
                    return line.segments().any(|seg| !matches!(seg, craft_geom::kurbo::PathSeg::Line(_)));
                }
                stroke::may_have_inner_lobe(line, s, stroke::aligned_width(s, stroke::is_closed(line)))
            });
    }
    match &n.kind {
        NodeKind::SymbolInstance { .. } if !n.extras().symbol_overrides.is_empty() => found.ordinary = true,
        NodeKind::SymbolInstance { symbol, xf } => enqueue(symbol, false, *xf),
        NodeKind::Text(t) => {
            for art in t.runs.iter().filter_map(|r| r.inline.as_ref()) {
                enqueue(&art.symbol, true, t.xf);
            }
        }
        _ => {}
    }
    if let Some(m) = &n.extras().mask {
        scan_nested_strokes(&m.art, is_inline, stretched, enqueue, found);
    }
    for c in n.children().into_iter().flatten() {
        scan_nested_strokes(c, is_inline, stretched, enqueue, found);
    }
}

impl Reuse {
    const NONE: Self = Self { moves: false, turns: false, reflects: false, scales: false };
    const RIGID: Self = Self { moves: true, turns: true, reflects: true, scales: false };
    const MOVES: Self = Self { moves: true, ..Self::NONE };

    /// What a def of symbol art `art` stands for, in `doc`. `find` finds the symbol of each
    /// instance in it by name.
    pub(crate) fn of<'d>(doc: &'d Document, find: &dyn Fn(&str) -> Option<&'d vectorcraft_doc::Symbol>, art: &'d Node) -> Self {
        let mut r = Self { scales: true, ..Self::RIGID };
        r.scan(doc, find, art, 0, false, &mut HashSet::new());
        r
    }

    /// Narrow down to what `n` (inside symbols nested `depth` deep) allows, including its type
    /// path's stroke weights, brush orientation and visible stack and row effects. `inline` is
    /// set inside the art of an inline graphic.
    fn scan<'d>(
        &mut self,
        doc: &'d Document,
        find: &dyn Fn(&str) -> Option<&'d vectorcraft_doc::Symbol>,
        n: &'d Node,
        depth: u32,
        inline: bool,
        seen: &mut HashSet<(&'d str, u32, bool)>,
    ) {
        if !self.moves {
            return;
        }
        let pattern = |p: &Paint| matches!(p, Paint::Pattern { .. });
        let text_patterns = matches!(&n.kind, NodeKind::Text(t) if t.runs.iter().any(|r| pattern(&r.style.fill) || pattern(&r.style.stroke)));
        let unlinked_mask = n.extras().mask.as_ref().is_some_and(|m| !m.linked);
        if depth > MAX_SYMBOL_NEST || text_patterns || unlinked_mask || vectorcraft_doc::pattern::uses_pattern(n, None) {
            *self = Self::NONE;
            return;
        }
        let effects = |fx: &[vectorcraft_doc::Effect]| fx.iter().any(|e| e.visible);
        if inline && brushed(n) {
            // Its strokes scale with the placement, but the brush follows the placed path.
            (self.turns, self.scales) = (false, false);
        }
        for ap in node_appearances(n).filter(|_| !inline) {
            if effects(&ap.effects) || ap.items.iter().any(|i| effects(i.effects())) {
                (self.turns, self.scales) = (false, false);
            }
            for i in &ap.items {
                if i.visible() && matches!(i.paint(), Paint::Gradient(g) if g.contour().is_some()) {
                    // A baked raster would scale the distance along with the geometry.
                    self.scales = false;
                }
                if let AppearanceItem::Stroke(s) = i
                    && s.visible
                    && !s.paint.is_none()
                    && s.width > 0.0
                {
                    // Stroke weights don't scale; brushes can orient their art to the page.
                    self.scales = false;
                    self.turns &= s.brush.is_none();
                    self.reflects &= !uneven_width(s);
                }
            }
        }
        match &n.kind {
            NodeKind::Blend { .. }
            | NodeKind::Envelope { .. }
            | NodeKind::Mesh(_)
            | NodeKind::Repeat(_)
            | NodeKind::PlacedDocument(_)
            | NodeKind::Intertwine { .. }
                if !inline =>
            {
                (self.turns, self.scales) = (false, false);
            }
            NodeKind::Image(_) if !inline && n.is_distorted_image() => (self.turns, self.scales) = (false, false),
            NodeKind::Text(text) => {
                // Inline graphics scale with the placement, including their own strokes.
                for art in text.runs.iter().filter_map(|run| run.inline.as_ref()) {
                    self.scan_symbol(doc, find, &art.symbol, depth + 1, true, seen);
                }
            }
            NodeKind::SymbolInstance { symbol, .. } => {
                // A scale reaching an instance of a symbol with 9-slice guides changes how its
                // cells are sized.
                if doc.symbol_nine_slice(symbol).is_some() {
                    self.scales = false;
                }
                let overrides = &n.extras().symbol_overrides;
                if overrides.iter().flat_map(|part| [part.fill.as_ref(), part.stroke.as_ref()]).flatten().any(pattern) {
                    *self = Self::NONE;
                    return;
                }
                // An override can enable a stroke absent from the painted definition.
                // Its weight stays fixed under scaling, and its brush can stay page-aligned.
                if overrides.iter().any(|part| part.stroke.as_ref().is_some_and(|paint| !paint.is_none())) {
                    self.scales = false;
                    self.turns = false;
                }
                self.scan_symbol(doc, find, symbol, depth + 1, false, seen);
            }
            _ => {}
        }
        if let Some(m) = &n.extras().mask {
            self.scan(doc, find, &m.art, depth, inline, seen);
        }
        for c in n.children().into_iter().flatten() {
            self.scan(doc, find, c, depth, inline, seen);
        }
    }

    /// Restrictions only remove reuse options, so each definition contributes once per depth.
    /// A deeper visit still matters because its children can exceed the nesting limit.
    fn scan_symbol<'d>(
        &mut self,
        doc: &'d Document,
        find: &dyn Fn(&str) -> Option<&'d vectorcraft_doc::Symbol>,
        name: &'d str,
        depth: u32,
        inline: bool,
        seen: &mut HashSet<(&'d str, u32, bool)>,
    ) {
        if self.moves
            && seen.insert((name, depth, inline))
            && let Some(symbol) = find(name)
        {
            self.scan(doc, find, &symbol.art, depth, inline, seen);
        }
    }

    /// Can the def stand for an instance with transform `xf`?
    pub(crate) fn allows(self, xf: Affine) -> bool {
        if !self.reflects && xf.determinant() < 0.0 {
            return false;
        }
        const EPS: f64 = 1e-9;
        let [a, b, c, d, _, _] = xf.as_coeffs();
        if (a - 1.0).abs() < EPS && b.abs() < EPS && c.abs() < EPS && (d - 1.0).abs() < EPS {
            return self.moves;
        }
        if preserves_stroke_width(xf) { self.turns } else { self.scales }
    }
}

/// Whether the transform's linear part is a rotation or reflection, preserving distances.
pub(super) fn preserves_stroke_width(xf: Affine) -> bool {
    const EPS: f64 = 1e-9;
    let [a, b, c, d, _, _] = xf.as_coeffs();
    (a * a + b * b - 1.0).abs() < EPS && (c * c + d * d - 1.0).abs() < EPS && (a * c + b * d).abs() < EPS
}

/// Whether the transform's linear part is a quarter turn, a reflection along an axis or a
/// combination of them: distances along the page's axes stay the same.
pub(super) fn keeps_page_axes(xf: Affine) -> bool {
    const EPS: f64 = 1e-9;
    let [a, b, c, d, _, _] = xf.as_coeffs();
    preserves_stroke_width(xf) && ((b.abs() < EPS && c.abs() < EPS) || (a.abs() < EPS && d.abs() < EPS))
}

/// Whether the transform scales all directions equally, including under reflection.
pub(super) fn is_similarity(xf: Affine) -> bool {
    let [a, b, c, d, ..] = xf.as_coeffs();
    let (x, y) = (a.hypot(b), c.hypot(d));
    let tol = 1e-9 * x.max(y);
    x.is_finite() && y.is_finite() && x > 0.0 && y > 0.0 && (x - y).abs() <= tol && (a * c + b * d).abs() <= tol * x.max(y)
}

fn contour_art(n: &Node) -> bool {
    let contour = |p: &Paint| matches!(p, Paint::Gradient(g) if g.contour().is_some());
    let mut used = false;
    vectorcraft_doc::swatches::walk_with_masks(n, &mut |n| {
        used |= node_appearances(n).any(|ap| ap.items.iter().any(|i| i.visible() && contour(i.paint())))
            || matches!(&n.kind, NodeKind::Text(t) if t.runs.iter().any(|r| contour(&r.style.fill) || contour(&r.style.stroke)));
    });
    used
}

/// Whether `n` itself paints a stroke with a brush.
fn brushed(n: &Node) -> bool {
    node_appearances(n).any(|ap| ap.painted_strokes().any(|s| s.width > 0.0 && s.brush.is_some()))
}

/// Whether symbol art `art`, which the instances around it place by `xf`, must be placed before it
/// is written, as the canvas places all symbol art: a brush then follows the placed path at its
/// own size, and a contour gradient's image keeps its falloff.
fn placed_first(art: &Node, xf: Affine) -> bool {
    let holds_brush = || {
        let mut found = false;
        vectorcraft_doc::swatches::walk_with_masks(art, &mut |n| found = found || brushed(n));
        found
    };
    (!Reuse::RIGID.allows(xf) && contour_art(art)) || (!Reuse::MOVES.allows(xf) && holds_brush())
}

/// The editable path marker for the first element that `allowed` lets carry it.
fn editable_marker(slot: &mut bool, allowed: bool) -> String {
    if allowed && std::mem::take(slot) { format!(" {}=\"true\"", crate::source::PATH_KEY) } else { String::new() }
}

/// Art about to be written moved by `m.inverse()` (a symbol instance's): map what the canvas
/// leaves on the page by `m` first, so it stays there. That is every pattern paint's placement
/// and the art of the opacity masks that do not move with their objects, as `outer`, the scope
/// around `n`, says.
fn pin_to_page(n: &mut Node, m: Affine, outer: vectorcraft_doc::pattern::MaskScope) {
    let scope = outer.at(n);
    vectorcraft_doc::pattern::transform_pattern_paints(n, m);
    if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_deref_mut()) {
        let moves = scope.moves(mask);
        let art = std::sync::Arc::make_mut(&mut mask.art);
        if !moves {
            art.transform(m, false);
        }
        pin_to_page(art, m, scope.mask_art());
    }
    for c in n.children_mut().into_iter().flatten() {
        pin_to_page(std::sync::Arc::make_mut(c), m, scope);
    }
}

/// What SVG Tiny 1.2 does without masks.
const TINY_MASKS: &str = "SVG Tiny 1.2 has no masks: opacity masks are left out and knockout groups written as plain groups";

/// What a knockout group too large to mask is written as.
const KNOCKOUT_SIZE: &str = "knockout groups with too many overlapping elements to mask are written as plain groups";

/// The most knockout shapes the masks of one knockout group's elements use between them: each
/// mask uses the shapes of the elements above its own element that overlap it.
const MAX_KNOCKOUT_MASK_SHAPES: usize = 1 << 16;

/// The most elements of one knockout group drawn through masks: finding the elements that
/// overlap compares every pair.
const MAX_MASKED_ELEMENTS: usize = 2048;

pub(super) const UNDECODED: &str = "an image couldn't be decoded and is missing from the picture";

/// The least region of a mask or filter over art whose painted box can't be told.
const BIG: Rect = Rect::new(-100_000.0, -100_000.0, 100_000.0, 100_000.0);

/// How deep [`Writer::paint_reach`] looks into members and symbol art.
const MAX_REACH_DEPTH: u32 = 64;

/// Attributes of every `<mask>`: user-space units, and luminance taken from the sRGB values (as the
/// canvas and PDF take it) rather than from linearised ones.
pub(super) const MASK: &str = "maskUnits=\"userSpaceOnUse\" color-interpolation=\"sRGB\"";

/// Attribute of an exported opacity mask listing its options that differ from the defaults
/// (clipping, not inverted): `noclip`, `invert`.
pub(crate) const MASK_FLAGS: &str = "data-vectorcraft-mask";

/// The masks one object with an opacity mask, or one knockout group, was written with.
struct WrittenMasks {
    of: Masked,
    /// The mask ids: the object's one, or one per element of the group (`None` for an element
    /// with nothing over it).
    ids: Vec<Option<String>>,
    /// The symbol art that defining them placed ([`Writer::symbol_nodes`]), charged again for
    /// each use, so that the art after them is written as it was the first time.
    nodes: u64,
}

/// What [`WrittenMasks`] were written for, enough to tell the same object written again.
#[derive(PartialEq)]
enum Masked {
    Opacity { art: vectorcraft_doc::NodeId, clip: bool, invert: bool, region: String },
    Knockout { elements: usize, region: String },
}

/// The masks written with the art of the picture being written, in order. An element of a
/// knockout group is written twice, as itself and as its knockout shape: the shape takes the masks
/// written with the element instead of defining them again, which would double the file with each
/// knockout group nested in another.
#[derive(Default)]
pub(super) struct MaskLog {
    written: Vec<std::sync::Arc<WrittenMasks>>,
    /// While a knockout shape is written: the masks its element was written with that the shape
    /// has not come to yet.
    again: VecDeque<std::sync::Arc<WrittenMasks>>,
    /// The copies of symbol art written in the picture ([`Writer::start_symbol_copy`]).
    copies: usize,
    /// While a knockout shape is written: the copies its element was written with that the shape
    /// has not come to yet. The shape holds those copies and no others.
    copies_again: Option<usize>,
    /// How many knockout shapes will repeat the art being written, one for each knockout group
    /// around it that has an element over it. While copies are repeated: how often each counts.
    shapes: usize,
}

impl MaskLog {
    /// The masks of `of`, from the element being written again, or as `define` writes them.
    fn masks(w: &mut Writer, of: Masked, define: impl FnOnce(&mut Writer) -> Vec<Option<String>>) -> std::sync::Arc<WrittenMasks> {
        let masks = if let Some(known) = w.masks.again.pop_front().filter(|k| k.of == of) {
            w.symbol_nodes = w.symbol_nodes.saturating_add(known.nodes);
            known
        } else {
            // Out of step with the element: the rest of the shape defines its own masks.
            w.masks.again.clear();
            let before = w.symbol_nodes;
            let ids = define(w);
            std::sync::Arc::new(WrittenMasks { of, ids, nodes: w.symbol_nodes.saturating_sub(before) })
        };
        w.masks.written.push(masks.clone());
        masks
    }
}

/// The opacity masks that the painted parts of a clipping path share.
pub(super) type SharedMasks = HashMap<MaskId, SharedMask>;

/// One `<mask>` for every object that uses it.
pub(super) struct SharedMask {
    /// The region that covers all of those objects and the mask art, measured in user space `xf`.
    region: String,
    xf: Affine,
    /// [`Writer::anonymous`] and [`Writer::suppress_identity`] where the clip group is written: the
    /// mask art is written once, so its objects keep the ids they have there.
    anonymous: bool,
    suppress_identity: bool,
    /// The mask's id, once it is defined.
    id: Option<String>,
}

struct ShapePaint {
    rule: FillRule,
    bounds: Option<Rect>,
    stroke_scale: Option<f64>,
}

fn glyph_stroke_plan(path: &PathData, rule: FillRule, stroke: &StrokeLayer, scale: f64) -> Option<StrokePlan> {
    if !(stroke.width > 0.0 && stroke.width.is_finite()) || path.is_empty() {
        return Some(StrokePlan::Written { stroke: Written { shape: WrittenShape::Fill(Vec::new()), side: None }, placed: None });
    }
    let region = if scale > 1.0 {
        // Outline at the displayed scale so the geometry tolerance stays in document units.
        // The returned geometry is mapped back to the paint space for SVG serialization.
        let mut scaled = stroke.clone();
        scaled.width *= scale;
        if let Some(dash) = &mut scaled.dash {
            dash.scale(scale);
        }
        let path = path.transformed(Affine::scale(scale));
        let outline = stroke::outline_region(&path, rule, &scaled);
        Affine::scale(scale.recip()) * outline.to_bezpath()
    } else {
        stroke::outline_region(path, rule, stroke).to_bezpath()
    };
    if region.elements().is_empty() {
        return None;
    }
    Some(StrokePlan::Written { stroke: Written { shape: WrittenShape::Fill(vec![region]), side: None }, placed: None })
}

impl Writer<'_> {
    /// Paint a shape (`d`) with a node's appearance stack. `paths` is the same shape in document
    /// space, for strokes that aren't plain (it may be empty when all are). `basic` is the shape
    /// as an SVG basic shape element ([`Writer::basic_shape`]) to paint instead of `<path>`.
    pub(super) fn shape(&mut self, n: &Node, d: &str, basic: Option<(&str, String)>, paths: &[&PathData], rule: FillRule, bounds: Option<Rect>) {
        self.shape_with_path_data(n, |_| d, basic, paths, ShapePaint { rule, bounds, stroke_scale: None });
    }

    /// Write a run of glyph outlines. A native stroke under a stretch would become isotropic
    /// when reopened, so write the painted region of such strokes as a filled path.
    pub(super) fn glyph_shape(&mut self, n: &Node, path: &PathData, bounds: Rect, stroke_scale: Option<f64>) {
        let d = self.path_d(path, self.xf);
        self.shape_with_path_data(n, |_| d.as_str(), None, &[path], ShapePaint { rule: FillRule::NonZero, bounds: Some(bounds), stroke_scale });
    }

    /// Whether a group of appearance items can carry the object's editable path, and whether a
    /// native fill carries it.
    fn editable_geometry(&self, n: &Node, tag: &str, items: &[(&AppearanceItem, &AppearanceItem)], bounds: Option<Rect>) -> (bool, bool) {
        let editable = self.opts.editor_markers
            && !self.anonymous
            && !self.suppress_identity
            && tag == "path"
            && n.appearance.effects.is_empty()
            && matches!(&n.kind, NodeKind::Path { live: None, guide: false, clipping: false, .. });
        let native_fill = editable
            && items.iter().any(|(item, _)| match item {
                AppearanceItem::Fill(fill) => pixel_gradient(&fill.paint, true).zip(bounds).is_none(),
                AppearanceItem::Stroke(_) => false,
            });
        (editable, native_fill)
    }

    /// Returns the fill, stroke, and paint order properties for a single SVG element.
    fn simple_shape_props(&mut self, items: &[(&AppearanceItem, &AppearanceItem)], fills: usize, rule: FillRule, bounds: Option<Rect>) -> Props {
        let mut p = Props::new();
        match items.iter().find_map(|(i, _)| if let AppearanceItem::Fill(f) = i { Some(f) } else { None }) {
            Some(f) => self.fill_props(f, rule, bounds, &mut p),
            None => {
                p.push(("fill", "none".into()));
                if rule == FillRule::EvenOdd {
                    p.push(("fill-rule", "evenodd".into()));
                }
            }
        }
        if let Some(s) = items.iter().find_map(|(i, _)| if let AppearanceItem::Stroke(s) = i { Some(s) } else { None }) {
            self.stroke_props(s, s.width, bounds.map(|b| s.paint_bounds(b)), &mut p);
            if matches!(items.first(), Some((AppearanceItem::Stroke(_), _))) && fills == 1 {
                p.push(("paint-order", "stroke".into()));
            }
        }
        p
    }

    /// Returns the stroke layer for painting, the transform from local to paint space, and the paint box.
    fn written_stroke_paint<'s>(
        &mut self,
        s: &'s StrokeLayer,
        placed: Option<&BezPath>,
        bounds: Option<Rect>,
        plan_xf: Affine,
    ) -> (std::borrow::Cow<'s, StrokeLayer>, Affine, Option<Rect>) {
        // A stroke's paint box is the bounds grown by half its weight, as on the canvas.
        let local_bounds = bounds.map(|b| s.paint_bounds(b));
        let mut paint_from_local = Affine::IDENTITY;
        let mut paint_box = local_bounds;
        let mut paint_stroke =
            if placed.is_some() && matches!(s.paint, Paint::Gradient(_)) { self.placed_stroke(s, plan_xf) } else { std::borrow::Cow::Borrowed(s) };
        // Fit the gradient to the placed stroke and map it back with the outlines.
        if let (Some(line), Paint::Gradient(g)) = (placed, &s.paint)
            && s.path_gradient().is_none()
        {
            paint_from_local = plan_xf;
            paint_box = Some(paint_stroke.paint_bounds(craft_geom::kurbo::Shape::bounding_box(line)));
            let mut g = g.clone();
            if !vectorcraft_doc::node::keeps_gradient_fit(paint_from_local)
                && let Some(b) = local_bounds
            {
                g.pin(b);
            }
            g.transform(paint_from_local);
            paint_stroke.to_mut().paint = Paint::Gradient(g);
            self.xf *= paint_from_local.inverse();
        }
        (paint_stroke, paint_from_local, paint_box)
    }

    /// The clean outline of plain stroke `s` whose gradient is an image, in local space and already
    /// on its side of an aligned stroke's path. `None` when it can't be made: the line's own
    /// outline is then clipped to its side.
    fn image_stroke_region(
        &self,
        s: &StrokeLayer,
        placed: Option<&BezPath>,
        plan_xf: Affine,
        bp: &mut Option<BezPath>,
        paths: &[&PathData],
        rule: FillRule,
    ) -> Option<BezPath> {
        let clean = |line: &BezPath, st: &StrokeLayer| stroke::written_region(&PathData::from_bezpath(line), rule, st);
        match placed {
            Some(line) => clean(line, &self.placed_stroke(s, plan_xf)).map(|region| plan_xf.inverse() * region.to_bezpath()),
            None => clean(bp.get_or_insert_with(|| doc_path(paths)), s).map(|region| region.to_bezpath()),
        }
    }

    /// Basic SVG elements need full path data only when a mask, clip, or raster fill uses it.
    fn shape_with_path_data<'p>(
        &mut self,
        n: &Node,
        path_data: impl Fn(&Self) -> &'p str,
        basic: Option<(&str, String)>,
        paths: &[&PathData],
        paint: ShapePaint,
    ) {
        let ShapePaint { rule, bounds, stroke_scale } = paint;
        let (tag, geom) = basic.unwrap_or_else(|| ("path", format!(" d=\"{}\"", path_data(self))));
        let id = self.id_attr(n);
        let clear_contour =
            |i: &AppearanceItem| (i.opacity() <= 0.0 || i.opacity().is_nan()) && matches!(i.paint(), Paint::Gradient(g) if g.contour().is_some());
        let reflected = if self.xf.determinant() < 0.0 { reflected_width_appearance(&n.appearance) } else { None };
        let appearance = reflected.as_ref().unwrap_or(&n.appearance);
        let items: Vec<(&AppearanceItem, &AppearanceItem)> = appearance
            .items
            .iter()
            .zip(&n.appearance.items)
            .filter(|(i, _)| !clear_contour(i) || has_raster(i.effects()))
            .filter(|(i, _)| match i {
                AppearanceItem::Fill(f) => f.visible && !f.paint.is_none(),
                AppearanceItem::Stroke(s) => s.visible && !s.paint.is_none() && s.width > 0.0,
            })
            .collect();
        let mut bp = None;
        let plans: Vec<Option<StrokePlan>> = items
            .iter()
            .map(|&(i, original)| match (i, original) {
                (AppearanceItem::Stroke(s), AppearanceItem::Stroke(original)) if !clear_contour(i) => match stroke_scale {
                    Some(scale) => paths
                        .first()
                        .map(|path| glyph_stroke_plan(path, rule, s, scale).unwrap_or_else(|| self.stroke_plan(s, original, &mut bp, paths, rule))),
                    None => Some(self.stroke_plan(s, original, &mut bp, paths, rule)),
                },
                _ => None,
            })
            .collect();
        let fills = items.iter().filter(|(i, _)| matches!(i, AppearanceItem::Fill(_))).count();
        let strokes = items.len() - fills;
        let simple = fills <= 1
            && strokes <= 1
            && !items.iter().any(|(i, _)| has_raster(i.effects()))
            && items.iter().all(|(i, _)| i.blend() == BlendMode::Normal)
            && !items.iter().any(|(i, _)| pixel_gradient(i.paint(), matches!(i, AppearanceItem::Fill(_))).is_some())
            && items.iter().zip(&plans).all(|((item, _), plan)| match plan {
                None => true,
                Some(StrokePlan::Written { stroke: Written { shape: WrittenShape::Stroke { .. }, side: None }, placed }) => {
                    placed.is_none() || !matches!(item.paint(), Paint::Gradient(_))
                }
                _ => false,
            });
        if simple {
            let mut p = self.simple_shape_props(&items, fills, rule, bounds);
            p.extend(css::transparency(n));
            let a = self.attrs(&p);
            self.line(&format!("<{tag}{id}{geom}{a}/>"));
            return;
        }
        let a = self.attrs(&css::transparency(n));
        self.line(&format!("<g{id}{a}>"));
        self.depth += 1;
        // The group keeps the object's ID and classes. A native fill, or a native stroke when
        // there is no native fill, carries its single editable path.
        let (mut editable_geometry, native_fill) = self.editable_geometry(n, tag, &items, bounds);
        for ((local, original), plan) in items.into_iter().zip(plans) {
            let it = if matches!(&plan, Some(StrokePlan::Written { placed: Some(_), .. })) { original } else { local };
            // The item's own raster effects filter that item alone, with its opacity.
            let (filters, _) = self.open_filters(n, it.effects(), &mut None);
            if clear_contour(it) {
                self.close_filters(filters);
                continue;
            }
            let mut p = Props::new();
            match (it, plan) {
                (AppearanceItem::Fill(f), _) => {
                    let blend = (f.blend != BlendMode::Normal).then(|| ("mix-blend-mode", blend_css(f.blend).to_string()));
                    if let Paint::Gradient(g) = &f.paint
                        && g.contour().is_some()
                    {
                        p.extend((f.opacity < 1.0).then(|| ("opacity", fmt_num(f.opacity as f64, 3))));
                        p.extend(blend);
                        let bp = bp.get_or_insert_with(|| doc_path(paths));
                        self.contour_image(g, bp, rule, &p, true);
                    } else if let (Some(g), Some(b)) = (pixel_gradient(&f.paint, true), bounds) {
                        p.extend((f.opacity < 1.0).then(|| ("opacity", fmt_num(f.opacity as f64, 3))));
                        p.extend(blend);
                        let d = path_data(self).to_string();
                        self.raster_paint(g, b, b, &[d], rule, &p, "", true);
                    } else {
                        self.fill_props(f, rule, bounds, &mut p);
                        p.extend(blend);
                        let a = self.attrs(&p);
                        let editable = editable_marker(&mut editable_geometry, true);
                        self.line(&format!("<{tag}{geom}{editable}{a}/>"));
                    }
                }
                (AppearanceItem::Stroke(s), Some(StrokePlan::Brush { art })) => {
                    // The brush art takes the stroke's opacity and blend mode as a group.
                    if s.opacity < 1.0 {
                        p.push(("opacity", fmt_num(s.opacity as f64, 3)));
                    }
                    if s.blend != BlendMode::Normal {
                        p.push(("mix-blend-mode", blend_css(s.blend).into()));
                    }
                    let a = self.attrs(&p);
                    self.line(&format!("<g{a}>"));
                    self.depth += 1;
                    for piece in &art {
                        self.node(piece);
                    }
                    self.depth -= 1;
                    self.line("</g>");
                }
                (AppearanceItem::Stroke(s @ StrokeLayer { paint: Paint::Gradient(g), .. }), Some(StrokePlan::Written { .. }))
                    if g.contour().is_some() =>
                {
                    if g.has_only_transparent_stops() && !self.filter_context.check_clear_bounds() {
                        self.close_filters(filters);
                        continue;
                    }
                    p.extend((s.opacity < 1.0).then(|| ("opacity", fmt_num(s.opacity as f64, 3))));
                    p.extend((s.blend != BlendMode::Normal).then(|| ("mix-blend-mode", blend_css(s.blend).into())));
                    let bp = bp.get_or_insert_with(|| doc_path(paths));
                    match stroke::contour_region(&PathData::from_bezpath(bp), rule, s, 0.0) {
                        Ok(region) => self.contour_image(g, &region.to_bezpath(), FillRule::NonZero, &p, false),
                        Err(_) if !g.has_only_transparent_stops() || self.filter_context.active => {
                            self.warn("a contour stroke outline could not be written and was left out");
                        }
                        Err(_) => {}
                    }
                }
                (AppearanceItem::Stroke(s), Some(StrokePlan::Written { stroke: w, placed })) => {
                    let xf = self.xf;
                    let plan_xf = self.stroke_plan_xf();
                    let image = matches!(w.shape, WrittenShape::Stroke { .. }) && pixel_gradient(&s.paint, false).is_some();
                    let region = image.then(|| self.image_stroke_region(s, placed.as_ref(), plan_xf, &mut bp, paths, rule)).flatten();
                    let sided = w.side.filter(|_| region.is_none());
                    let d = sided.map_or("", |_| path_data(self));
                    let side = self.side_attr(sided, d, rule, w.reach(s, bounds.unwrap_or_default()));
                    let blend = (s.blend != BlendMode::Normal).then(|| ("mix-blend-mode", blend_css(s.blend).to_string()));
                    let opacity = (s.opacity < 1.0).then(|| ("opacity", fmt_num(s.opacity as f64, 3)));
                    let (paint_stroke, paint_from_local, paint_box) = self.written_stroke_paint(s, placed.as_ref(), bounds, plan_xf);
                    let paint_reach = |outline: &BezPath| {
                        let b = craft_geom::kurbo::Shape::bounding_box(outline);
                        if placed.is_some() { paint_from_local.transform_rect_bbox(b) } else { b }
                    };
                    match (&w.shape, pixel_gradient(&paint_stroke.paint, false).zip(paint_box)) {
                        // Empty outlines paint no ink, including gradients clipped to them.
                        (WrittenShape::Fill(outlines), _) if outlines.is_empty() => {}
                        (WrittenShape::Stroke { width }, Some((g, b))) => {
                            // The stroke's outline clips the gradient's image.
                            let outline = if let Some(region) = region {
                                region
                            } else if let Some(line) = &placed {
                                plan_xf.inverse() * stroke::line_outline(line, s, *width, OUTLINE_TOLERANCE)
                            } else {
                                let bp = bp.get_or_insert_with(|| doc_path(paths));
                                stroke::line_outline(bp, s, *width, OUTLINE_TOLERANCE)
                            };
                            if !outline.elements().is_empty() {
                                let clip = self.path_d(&PathData::from_bezpath(&outline), xf);
                                p.extend(opacity);
                                p.extend(blend);
                                let reach = b.union(paint_reach(&outline));
                                self.raster_paint(g, b, reach, &[clip], FillRule::NonZero, &p, &side, false);
                            }
                        }
                        (WrittenShape::Fill(outlines), Some((g, b))) if s.path_gradient().is_none() => {
                            let clip: Vec<String> = outlines.iter().map(|o| self.path_d(&PathData::from_bezpath(o), xf)).collect();
                            p.extend(opacity);
                            p.extend(blend);
                            let reach = outlines.iter().filter(|o| !o.elements().is_empty()).fold(b, |r, o| r.union(paint_reach(o)));
                            self.raster_paint(g, b, reach, &clip, FillRule::NonZero, &p, &side, false);
                        }
                        (WrittenShape::Stroke { width }, _) => {
                            p.push(("fill", "none".into()));
                            self.stroke_props(&paint_stroke, *width, paint_box, &mut p);
                            p.extend(blend);
                            let a = self.attrs(&p);
                            let editable = editable_marker(&mut editable_geometry, !native_fill);
                            self.line(&format!("<{tag}{geom}{editable}{a}{side}/>"));
                        }
                        (WrittenShape::Fill(outlines), _) if s.path_gradient().is_some() => {
                            // A gradient along or across the stroke: slices clipped to its outlines.
                            let (slices, slice_xf) = if let Some(line) = &placed {
                                let outlines: Vec<_> = outlines.iter().map(|o| plan_xf * o).collect();
                                (stroke::written_slices(line, rule, &paint_stroke, &outlines), xf * plan_xf.inverse())
                            } else {
                                (bp.as_ref().and_then(|bp| stroke::written_slices(bp, rule, s, outlines)), xf)
                            };
                            if let Some(ws) = slices {
                                // Note original stops as well as colors derived for the slices.
                                self.note_paint(&s.paint);
                                p.extend(opacity);
                                p.extend(blend);
                                self.xf = slice_xf;
                                self.sliced(&ws, &p, &side);
                            }
                        }
                        (WrittenShape::Fill(outlines), _) => {
                            self.note_sources(&s.paint, &s.source_inks);
                            let paint = self.paint(&paint_stroke.paint, paint_box);
                            let ds: Vec<String> = outlines.iter().map(|o| self.path_d(&PathData::from_bezpath(o), xf)).collect();
                            let opacity = (s.opacity < 1.0).then(|| fmt_num(s.opacity as f64, 3));
                            if let [one] = &ds[..] {
                                p.push(("fill", paint));
                                p.extend(opacity.map(|o| ("fill-opacity", o)));
                                p.extend(blend);
                                let a = self.attrs(&p);
                                self.line(&format!("<path d=\"{one}\"{a}{side}/>"));
                            } else if !ds.is_empty() {
                                // The line and its arrowheads overlap: one group takes the opacity.
                                p.extend(opacity.map(|o| ("opacity", o)));
                                p.extend(blend);
                                let a = self.attrs(&p);
                                self.line(&format!("<g{a}{side}>"));
                                self.depth += 1;
                                let fill = self.attrs(&vec![("fill", paint)]);
                                for one in &ds {
                                    self.line(&format!("<path d=\"{one}\"{fill}/>"));
                                }
                                self.depth -= 1;
                                self.line("</g>");
                            }
                        }
                    }
                    self.xf = xf;
                }
                (AppearanceItem::Stroke(_), None) => {}
            }
            self.close_filters(filters);
        }
        self.depth -= 1;
        self.line("</g>");
    }

    /// A stroke whose gradient runs along or across it ([`stroke::written_slices`]): a group (with
    /// `props` and the `side` attribute) of its slices, clipped to its outlines.
    fn sliced(&mut self, ws: &stroke::WrittenSlices, props: &Props, side: &str) {
        self.warn("gradients along or across strokes are written as slices of linear gradients");
        let cid = self.fresh_id("clip-path");
        let clip = self.path_d(&PathData::from_bezpath(&ws.clip), self.xf);
        self.def(1, &format!("<clipPath id=\"{cid}\">"));
        self.def(2, &format!("<path d=\"{clip}\"/>"));
        self.def(1, "</clipPath>");
        let a = self.attrs(props);
        self.line(&format!("<g{a}{side}>"));
        self.depth += 1;
        self.line(&format!("<g clip-path=\"url(#{cid})\">"));
        self.depth += 1;
        for (shape, paint) in &ws.slices {
            let fill = self.paint(paint, None);
            let fill = self.attrs(&vec![("fill", fill)]);
            let d = self.path_d(&PathData::from_bezpath(shape), self.xf);
            self.line(&format!("<path d=\"{d}\"{fill}/>"));
        }
        self.depth -= 1;
        self.line("</g>");
        self.depth -= 1;
        self.line("</g>");
    }

    /// An object with an opacity mask: `<g mask="url(#…)">` around the unmasked object. The mask
    /// art goes in `<defs>`; no-clip adds a white backdrop and invert a colour-inverting filter.
    fn masked(&mut self, n: &Node, m: &OpacityMask) {
        if self.tiny() {
            self.warn(TINY_MASKS);
            let mut bare = n.clone();
            bare.extras_mut().mask = None;
            return self.node_body(&bare);
        }
        let mut bare = n.clone();
        bare.extras_mut().mask = None;
        // A `<g mask>` isolates what is in it from the art below: the object's blend mode goes on it.
        bare.blend = BlendMode::Normal;
        let blend: Props = css::transparency(n).into_iter().filter(|(k, _)| *k == "mix-blend-mode").collect();
        // The region covers what the object and the mask art paint: readers draw the mask into an
        // image of the region's size.
        let shared = self.shared_masks.get(&m.id()).filter(|s| s.xf == self.xf).map(|s| s.region.clone());
        let is_shared = shared.is_some();
        let region = shared.unwrap_or_else(|| self.region_attrs(&[&bare, &m.art]));
        let of = Masked::Opacity { art: m.art.id, clip: m.clip, invert: m.invert, region: region.clone() };
        let masks = MaskLog::masks(self, of, |w| vec![Some(if is_shared { w.shared_mask_def(m, &region) } else { w.mask_def(m, &region) })]);
        let mid = masks.ids.first().and_then(Option::as_deref).unwrap_or_default();
        let blend = self.attrs(&blend);
        self.line(&format!("<g mask=\"url(#{mid})\"{blend}>"));
        self.depth += 1;
        self.spanning_rect(&bare, &region);
        self.node_body(&bare);
        self.depth -= 1;
        self.line("</g>");
    }

    /// Writes `part` of what a clipping path paints, whose parts share the masks in `shared`.
    fn clip_part(&mut self, part: &Node, shared: &mut SharedMasks) {
        std::mem::swap(&mut self.shared_masks, shared);
        self.node(part);
        std::mem::swap(&mut self.shared_masks, shared);
    }

    /// The masks that the painted `parts` of a clipping path share, none of them defined yet.
    fn shared_masks_of<'n>(&mut self, parts: impl IntoIterator<Item = &'n Arc<Node>>) -> SharedMasks {
        if self.tiny() {
            return SharedMasks::new();
        }
        let mut shared = SharedMasks::new();
        for (id, users) in OpacityMask::shared_by(parts) {
            let art = users.first().and_then(|n| n.extras().mask.as_deref()).map(|m| m.art.clone());
            let painted: Vec<&Node> = users.iter().copied().chain(&art).map(|n| &**n).collect();
            let region = self.region_attrs(&painted);
            let (xf, anonymous, suppress_identity) = (self.xf, self.anonymous, self.suppress_identity);
            shared.insert(id, SharedMask { region, xf, anonymous, suppress_identity, id: None });
        }
        shared
    }

    /// [`Self::mask_def`] of a mask in [`Writer::shared_masks`], which is defined by the first
    /// object that uses it. Returns its id.
    fn shared_mask_def(&mut self, m: &OpacityMask, region: &str) -> String {
        let Some(shared) = self.shared_masks.get(&m.id()) else { return self.mask_def(m, region) };
        if let Some(id) = &shared.id {
            return id.clone();
        }
        let anonymous = std::mem::replace(&mut self.anonymous, shared.anonymous);
        let suppressed = std::mem::replace(&mut self.suppress_identity, shared.suppress_identity);
        let id = self.mask_def(m, region);
        (self.anonymous, self.suppress_identity) = (anonymous, suppressed);
        if let Some(shared) = self.shared_masks.get_mut(&m.id()) {
            shared.id = Some(id.clone());
        }
        id
    }

    /// The `<mask>` of opacity mask `m` over `region` ([`Self::region_attrs`]). Returns its id.
    fn mask_def(&mut self, m: &OpacityMask, region: &str) -> String {
        let mid = self.fresh_id("mask");
        // Mask art is a picture of its own: it takes no part in a knockout group around the object,
        // nor shares masks with the object.
        let knockout = std::mem::take(&mut self.knockout);
        let shared_masks = std::mem::take(&mut self.shared_masks);
        let art = self.detached_picture(2, |w| w.node(&m.art));
        self.shared_masks = shared_masks;
        self.knockout = knockout;
        let inv = m.invert.then(|| {
            let fid = self.fresh_id("invert");
            self.def(1, &format!("<filter id=\"{fid}\" filterUnits=\"userSpaceOnUse\" color-interpolation-filters=\"sRGB\" {region}>"));
            self.def(2, "<feColorMatrix type=\"matrix\" values=\"-1 0 0 0 1 0 -1 0 0 1 0 0 -1 0 1 0 0 0 1 0\"/>");
            self.def(1, "</filter>");
            fid
        });
        // The mask's options, so import restores them (and its art without backdrop and filter).
        let flags: Vec<&str> = [(!m.clip).then_some("noclip"), m.invert.then_some("invert")].into_iter().flatten().collect();
        let data = if flags.is_empty() { String::new() } else { format!(" {MASK_FLAGS}=\"{}\"", flags.join(" ")) };
        self.def(1, &format!("<mask id=\"{mid}\" {MASK} {region}{data}>"));
        if let Some(fid) = &inv {
            self.def(1, &format!("<g filter=\"url(#{fid})\">"));
        }
        if !m.clip || m.invert {
            let c = if m.clip { "black" } else { "white" };
            self.def(1, &format!("<rect {region} fill=\"{c}\"/>"));
        }
        self.defs.push_str(&art);
        if inv.is_some() {
            self.def(1, "</g>");
        }
        self.def(1, "</mask>");
        mid
    }

    /// Some readers draw a masked group only inside the bounding box of its shapes, which leaves
    /// out a drop shadow, blur, glow or feather that paints past them. When `n`, written inside a
    /// `<g mask>`, holds one ([`Self::holds_raster`]), a hidden, unpainted rectangle over the
    /// mask's `region` makes that box cover what it paints.
    fn spanning_rect(&mut self, n: &Node, region: &str) {
        if self.holds_raster(n) {
            self.line(&format!("<rect {region} fill=\"none\" visibility=\"hidden\"/>"));
        }
    }

    /// Do `n`, its drawable type path, their fills and strokes, its members at any depth, its
    /// symbols' art or the art its live objects are written as have a visible raster effect
    /// (shadow, glow, blur, feather)?
    /// Objects that aren't written (hidden ones, unless the options keep them) are skipped, and so
    /// are fills and strokes that [`Self::shape`] doesn't write (hidden, unpainted or zero-width).
    /// An instance with overrides is looked at in the art it is written as
    /// ([`vectorcraft_brush::instance_art`]). The walk keeps its own stack, and looks at each
    /// shared symbol appearance at its shallowest visited depth.
    fn holds_raster(&self, n: &Node) -> bool {
        let mut stack: Vec<(std::sync::Arc<Node>, u32)> = vec![];
        let mut symbols = HashMap::new();
        let paints = |i: &AppearanceItem| match i {
            AppearanceItem::Fill(f) => f.visible && !f.paint.is_none(),
            AppearanceItem::Stroke(s) => s.visible && !s.paint.is_none() && s.width > 0.0,
        };
        // Whether `n` itself has one; else its members, symbol art or expanded art go on the stack.
        let mut visit = |n: &Node, nesting: u32, stack: &mut Vec<(std::sync::Arc<Node>, u32)>| {
            if !(n.visible || self.opts.hidden_layers) {
                return false;
            }
            if node_appearances(n).any(|ap| has_raster(&ap.effects) || ap.items.iter().any(|i| paints(i) && has_raster(i.effects()))) {
                return true;
            }
            // A live object is written as its expanded art ([`Self::node_body`]), which holds no
            // live objects.
            if vectorcraft_doc::live::is_live(n) {
                let g = vectorcraft_effects::expand_live_deep(Some(self.doc), n);
                if !vectorcraft_doc::live::is_live(&g) {
                    stack.push((std::sync::Arc::new(g), nesting));
                    return false;
                }
            }
            if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
                && nesting <= MAX_SYMBOL_NEST
                && let Some(s) = self.symbol_lookup.symbol(symbol)
            {
                let appearance = SymbolAppearance::of(n);
                // Resolved copies of a nested definition can retain its authored IDs even
                // when they paint differently. Only share visits with the same effective art.
                if appearance.is_none_or(|key| {
                    let shallowest = symbols.entry((symbol.clone(), key)).or_insert(u32::MAX);
                    if nesting >= *shallowest {
                        return false;
                    }
                    *shallowest = nesting;
                    true
                }) {
                    let art = if appearance == Some(SymbolAppearance::Base) {
                        vectorcraft_doc::symbol_overrides::root_shown(&s.art)
                    } else {
                        std::sync::Arc::new(vectorcraft_brush::instance_art(&s.art, n))
                    };
                    stack.push((art, nesting + 1));
                }
            }
            stack.extend(n.children().into_iter().flatten().map(|child| (child.clone(), nesting)));
            false
        };
        if visit(n, self.symbol_nest, &mut stack) {
            return true;
        }
        while let Some((c, nesting)) = stack.pop() {
            if visit(&c, nesting, &mut stack) {
                return true;
            }
        }
        false
    }

    /// What `write` would write to the body.
    fn detached(&mut self, depth: usize, write: impl FnOnce(&mut Self)) -> String {
        let (body, saved) = (std::mem::take(&mut self.body), self.depth);
        self.depth = depth;
        write(self);
        self.depth = saved;
        std::mem::replace(&mut self.body, body)
    }

    /// Independent pictures, such as masks, start outside the body's filters and with no masks.
    fn detached_picture(&mut self, depth: usize, write: impl FnOnce(&mut Self)) -> String {
        let enclosing_filter = std::mem::take(&mut self.filter_context);
        let masks = std::mem::take(&mut self.masks);
        let art = self.detached(depth, write);
        self.masks = masks;
        self.filter_context = enclosing_filter;
        art
    }

    /// The `x`, `y`, `width` and `height` of a mask or filter region over `nodes`, in the current
    /// user space: the box of everything they paint ([`Self::paint_reach`]), 2 larger on each
    /// side for antialiasing. It also covers [`BIG`] when none of them has a box, when one holds
    /// type (a reader sets live type in its own font, which can be wider, and type on a path is
    /// measured by its path), or when one nests deeper than [`MAX_REACH_DEPTH`]; those two count
    /// with their visual boxes, wherever they lie. The art of a symbol instance
    /// written in place keeps its strokes and effects at their own size while the instance scales
    /// its geometry, so the region also covers the geometry's box, placed, grown by the strokes'
    /// and effects' reach unscaled.
    fn region_attrs(&mut self, nodes: &[&Node]) -> String {
        let symbols = self.region_boxes.take().unwrap_or_else(|| self.symbol_lookup.unmeasured());
        let mut art_reach = std::mem::take(&mut self.art_reach);
        let region = self.region_of(&symbols, &mut art_reach, nodes);
        self.region_boxes = Some(symbols);
        self.art_reach = art_reach;
        region
    }

    /// The box of what each of `nodes` paints, as [`Self::paint_box`] measures it.
    fn paint_boxes(&mut self, nodes: &[&Node]) -> Vec<Option<Option<Rect>>> {
        let symbols = self.region_boxes.take().unwrap_or_else(|| self.symbol_lookup.unmeasured());
        let mut art_reach = std::mem::take(&mut self.art_reach);
        let boxes = nodes.iter().map(|n| self.paint_box(&symbols, &mut art_reach, n)).collect();
        self.region_boxes = Some(symbols);
        self.art_reach = art_reach;
        boxes
    }

    /// The box of what `n` paints in the current user space, as [`Self::region_attrs`] measures
    /// it: `Some(None)` when it has no box, `None` when the box can't be told (type, or nesting
    /// deeper than [`MAX_REACH_DEPTH`]).
    fn paint_box(&self, symbols: &vectorcraft_doc::SymbolBoxes, art_reach: &mut HashMap<String, f64>, n: &Node) -> Option<Option<Rect>> {
        let Some(v) = n.visual_bounds_with(symbols) else { return Some(None) };
        let r = self.paint_reach(symbols, art_reach, n, v, 0)?;
        let g = n.geometric_bounds_with(symbols).unwrap_or(v);
        let stroke = [g.x0 - v.x0, g.y0 - v.y0, v.x1 - g.x1, v.y1 - g.y1].into_iter().fold(0.0, f64::max);
        let scaled = self.xf.transform_rect_bbox(v.inflate(r, r));
        let unscaled = self.xf.transform_rect_bbox(g).inflate(stroke + r, stroke + r);
        Some(Some(scaled.union(unscaled)))
    }

    /// [`Self::region_attrs`] with the document's symbol boxes and the symbols' art reach so far.
    fn region_of(&self, symbols: &vectorcraft_doc::SymbolBoxes, art_reach: &mut HashMap<String, f64>, nodes: &[&Node]) -> String {
        let mut painted: Option<Rect> = None;
        let mut measured = true;
        for n in nodes {
            let b = self.paint_box(symbols, art_reach, n).unwrap_or_else(|| {
                measured = false;
                n.visual_bounds_with(symbols).map(|v| self.xf.transform_rect_bbox(v))
            });
            painted = craft_geom::union_opt(painted, b);
        }
        let b = match painted.map(|b| b.inflate(2.0, 2.0)).filter(|b| b.is_finite()) {
            Some(b) if measured => b,
            Some(b) => b.union(BIG),
            None => BIG,
        };
        format!("x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\"", self.num(b.x0), self.num(b.y0), self.num(b.width()), self.num(b.height()))
    }

    /// How far what `n` paints reaches past its visual box `b`: the reach of its own raster effects
    /// and of those of its fills and strokes (measured as [`Self::open_filters`] measures them),
    /// how far brush art can paint past its brushed strokes (`16 × w + 8` for the widest brushed
    /// stroke `w`, as the canvas allows for it), and the most that one of its members or its
    /// symbol's art reaches past its own box, spread by its own effects. `art_reach` keeps each
    /// symbol's art reach by name once measured, so art used many times is measured once. An
    /// instance that enlarges its art strokes grows that reach by its stroke scale. A live
    /// object is measured as the art it is written as: expanded on its own, as [`Self::node`]
    /// expands it, so with the same limits. `None` when `n`, its members or its symbol's art hold
    /// type, or nest deeper than [`MAX_REACH_DEPTH`].
    fn paint_reach(
        &self,
        symbols: &vectorcraft_doc::SymbolBoxes,
        art_reach: &mut HashMap<String, f64>,
        n: &Node,
        b: Rect,
        depth: u32,
    ) -> Option<f64> {
        use vectorcraft_effects::RasterFx;
        // Type draws past its measured box in a reader's own font.
        if matches!(n.kind, NodeKind::Text(_)) {
            return None;
        }
        // An Outer Glow's silhouette grows by a quarter of a pixel of the document's raster grid first.
        let grow = 18.0 / self.doc.raster_ppi();
        let reach = |effects: &[vectorcraft_doc::Effect]| -> f64 {
            vectorcraft_effects::raster_effects(effects)
                .iter()
                .map(|f| f.outset(b) + if matches!(f, RasterFx::OuterGlow { .. }) { grow } else { 0.0 })
                .sum()
        };
        let items = n.appearance.items.iter().map(|i| reach(i.effects())).fold(0.0, f64::max);
        let brush = if vectorcraft_brush::has_brush(n) {
            let w =
                n.appearance.items.iter().filter_map(|i| if let AppearanceItem::Stroke(s) = i { Some(s.width) } else { None }).fold(1.0, f64::max);
            16.0 * w + 8.0
        } else {
            0.0
        };
        let own = reach(&n.appearance.effects) + items + brush;
        if vectorcraft_doc::live::is_live(n) {
            if depth >= MAX_REACH_DEPTH {
                return None;
            }
            let g = vectorcraft_effects::expand_live_deep(Some(self.doc), n);
            let Some(gb) = g.visual_bounds_with(symbols) else { return Some(own) };
            let past = [b.x0 - gb.x0, b.y0 - gb.y0, gb.x1 - b.x1, gb.y1 - b.y1].into_iter().fold(0.0, f64::max);
            return Some(own + past + self.paint_reach(symbols, art_reach, &g, gb, depth + 1)?);
        }
        let symbol = match &n.kind {
            NodeKind::SymbolInstance { symbol, xf } => self.symbol_lookup.symbol(symbol).map(|s| (s, xf)),
            _ => None,
        };
        if n.children().is_none_or(|c| c.is_empty()) && symbol.is_none() {
            return Some(own);
        }
        if depth >= MAX_REACH_DEPTH {
            return None;
        }
        let mut inner: f64 = 0.0;
        for c in n.children().into_iter().flatten() {
            if let Some(cb) = c.visual_bounds_with(symbols) {
                inner = inner.max(self.paint_reach(symbols, art_reach, c, cb, depth + 1)?);
            }
        }
        if let Some((s, xf)) = symbol {
            let art = match art_reach.get(&s.name) {
                Some(r) => *r,
                None => {
                    let r = match s.art.visual_bounds_with(symbols) {
                        Some(ab) => self.paint_reach(symbols, art_reach, &s.art, ab, depth + 1)?,
                        None => 0.0,
                    };
                    art_reach.insert(s.name.clone(), r);
                    r
                }
            };
            let art = if vectorcraft_doc::symbol_overrides::scales_art_strokes(n) { art * n.art_stroke_scale().max(1.0) } else { art };
            // The art's reach, measured in symbol space, as far as the instance can stretch it.
            let [xx, xy, yx, yy, _, _] = xf.as_coeffs();
            inner = inner.max(art * xx.hypot(xy).max(yx.hypot(yy)).max(1.0));
        }
        Some(own + inner)
    }

    /// Props of a group (or layer): a knockout group is isolated, a hidden one not displayed.
    fn group_props(&self, n: &Node) -> Props {
        let mut p = css::transparency(n);
        if !n.isolate && n.knocks_out(self.knockout) {
            p.push(("isolation", "isolate".into()));
        }
        p
    }

    /// The children of group `n`, as the elements of a knockout group when it is one.
    fn group_children(&mut self, n: &Node, children: &[std::sync::Arc<Node>]) {
        let knockout = n.knocks_out(self.knockout);
        let enclosing = std::mem::replace(&mut self.knockout, knockout);
        self.children(children);
        self.knockout = enclosing;
    }

    /// Children of the group being written. SVG has no knockout groups: in one, each element is
    /// drawn through one mask of where the elements above it that overlap it don't paint (the
    /// same look for Normal blending). The masks share one copy of each element's knockout shape,
    /// and the elements stay siblings however many there are. A group whose masks would hold more
    /// than [`MAX_KNOCKOUT_MASK_SHAPES`] shapes is written as a plain group, with a warning.
    /// Hidden members that the options keep are written in their place and knock out nothing.
    pub(super) fn children(&mut self, children: &[std::sync::Arc<Node>]) {
        if self.knockout && self.tiny() {
            self.warn(TINY_MASKS);
        }
        if !self.knockout || self.tiny() {
            // Without knockout masks, a wider overlap of partly transparent pieces would show.
            let pieces = if self.knockout { self.page_pieces(&children.iter().collect::<Vec<_>>()) } else { None };
            let children = pieces.as_ref().filter(|(_, translucent)| !translucent).map_or(children, |(pieces, _)| pieces.as_slice());
            for c in children {
                self.node(c);
            }
            return;
        }
        let elements = Node::knockout_elements(children);
        let mut hidden = self.kept_hidden(children);
        if let Some((pieces, translucent)) = self.page_pieces(&elements) {
            let elements: Vec<&std::sync::Arc<Node>> = pieces.iter().collect();
            if translucent {
                return self.warp_pieces(&elements, hidden);
            }
            return self.plain_elements(&elements, hidden);
        }
        // Where every element over another covers it fully, drawing them in order knocks out as
        // much: the masks would only add seams along the shapes' antialiased edges.
        if elements.iter().skip(1).all(|c| paints_opaque(c)) {
            return self.plain_elements(&elements, hidden);
        }
        let all: Vec<&Node> = elements.iter().map(|c| &***c).collect();
        let Some(above) = self.knockout_masks(&all) else {
            self.warn(KNOCKOUT_SIZE);
            return self.plain_elements(&elements, hidden);
        };
        // The elements are written first, in paint order, so that each shape copies an element
        // with the symbol art count the element itself was written with
        // (`Self::symbol_nodes`): an instance left out of an element is left out of its shape.
        let depth = self.depth;
        let mut written = Vec::with_capacity(elements.len());
        let mut shaped = vec![false; elements.len()];
        for &j in above.iter().flatten() {
            shaped[j] = true;
        }
        for ((c, above), shaped) in elements.iter().zip(&above).zip(shaped) {
            let (before, masks, copies) = (self.symbol_nodes, self.masks.written.len(), self.masks.copies);
            // A shape that repeats this group takes the masks written with it, and none of the
            // group's own shapes are written again.
            let shapes = usize::from(shaped && self.masks.copies_again.is_none());
            self.masks.shapes += shapes;
            let body = self.detached(depth + usize::from(!above.is_empty()), |w| w.node(c));
            self.masks.shapes -= shapes;
            written.push((before, body, masks..self.masks.written.len(), self.masks.copies - copies));
        }
        // Each mask covers what the group's elements paint.
        let region = self.region_attrs(&all);
        let masks = MaskLog::masks(self, Masked::Knockout { elements: elements.len(), region: region.clone() }, |w| {
            let after = w.symbol_nodes;
            let mut shapes: Vec<Option<String>> = vec![None; elements.len()];
            for &j in above.iter().flatten() {
                if shapes[j].is_none() {
                    let (before, _, masks, copies) = &written[j];
                    w.symbol_nodes = *before;
                    let masks = w.masks.written.get(masks.clone()).unwrap_or_default().iter().cloned().collect();
                    shapes[j] = Some(w.knockout_shape(elements[j], masks, *copies));
                }
            }
            w.symbol_nodes = after;
            let mask = |above: &Vec<usize>| {
                let ids: Vec<&str> = above.iter().filter_map(|&j| shapes[j].as_deref()).collect();
                (!ids.is_empty()).then(|| w.knockout_mask(&ids, &region))
            };
            above.iter().map(mask).collect()
        });
        for (i, ((c, mid), (_, body, ..))) in elements.iter().zip(&masks.ids).zip(written).enumerate() {
            self.hidden_up_to(&mut hidden, i);
            let Some(mid) = mid else {
                self.body.push_str(&body);
                continue;
            };
            self.line(&format!("<g mask=\"url(#{mid})\">"));
            // An element that paints past its shapes starts its mask group with a spanning
            // rectangle (`Self::spanning_rect`).
            self.depth += 1;
            self.spanning_rect(c, &region);
            self.depth -= 1;
            self.body.push_str(&body);
            self.line("</g>");
        }
        self.hidden_up_to(&mut hidden, elements.len());
    }

    /// The hidden members of a knockout group made of `children` that the options keep, bottom
    /// first, each with the number of the group's elements ([`Node::knockout_elements`]) below it.
    fn kept_hidden<'n>(&self, children: &'n [std::sync::Arc<Node>]) -> VecDeque<(usize, &'n Node)> {
        fn push<'n>(children: &'n [std::sync::Arc<Node>], elements: &mut usize, out: &mut VecDeque<(usize, &'n Node)>) {
            for c in children.iter().filter(|c| !c.is_ruler_guide()) {
                match c.children() {
                    _ if !c.visible => out.push_back((*elements, c)),
                    Some(ch) if c.passes_knockout_through() => push(ch, elements, out),
                    _ => *elements += 1,
                }
            }
        }
        let mut out = VecDeque::new();
        if self.opts.hidden_layers {
            push(children, &mut 0, &mut out);
        }
        out
    }

    /// Writes the members from `hidden` ([`Self::kept_hidden`]) that have at most `elements`
    /// elements below them, and takes them out of it.
    fn hidden_up_to(&mut self, hidden: &mut VecDeque<(usize, &Node)>, elements: usize) {
        while let Some((_, n)) = hidden.pop_front_if(|(below, _)| *below <= elements) {
            self.node(n);
        }
    }

    /// The `elements` of a knockout group and its `hidden` members, in order and without masks.
    fn plain_elements(&mut self, elements: &[&std::sync::Arc<Node>], mut hidden: VecDeque<(usize, &Node)>) {
        for (i, c) in elements.iter().enumerate() {
            self.hidden_up_to(&mut hidden, i);
            self.node(c);
        }
        self.hidden_up_to(&mut hidden, elements.len());
    }

    /// For each element of a knockout group, the indices of the elements above it whose painted
    /// boxes overlap its own (every one above it when a box can't be told). `None` when there are
    /// more than [`MAX_MASKED_ELEMENTS`] elements or the masks would hold more than
    /// [`MAX_KNOCKOUT_MASK_SHAPES`] shapes.
    fn knockout_masks(&mut self, elements: &[&Node]) -> Option<Vec<Vec<usize>>> {
        if elements.len() > MAX_MASKED_ELEMENTS {
            return None;
        }
        let boxes = self.paint_boxes(elements);
        let overlap = |a: Option<Option<Rect>>, b: Option<Option<Rect>>| match (a, b) {
            (Some(None), _) | (_, Some(None)) => false,
            (Some(Some(a)), Some(Some(b))) => a.x0 <= b.x1 + 2.0 && b.x0 <= a.x1 + 2.0 && a.y0 <= b.y1 + 2.0 && b.y0 <= a.y1 + 2.0,
            _ => true,
        };
        let mut shapes = 0usize;
        let mut out = Vec::with_capacity(elements.len());
        for (i, &below) in boxes.iter().enumerate() {
            let mut above = vec![];
            for (j, &over) in boxes.iter().enumerate().skip(i + 1) {
                if overlap(below, over) {
                    shapes = shapes.checked_add(1).filter(|&s| s <= MAX_KNOCKOUT_MASK_SHAPES)?;
                    above.push(j);
                }
            }
            out.push(above);
        }
        Some(out)
    }

    /// One copy of the knockout shape of `c` in the definitions: `c` at full object opacity
    /// without its own mask, unless those define its shape. `masks` are the ones `c` itself was
    /// written with, which the shape uses again, and `copies` the copies of symbol art it was
    /// written with, which the shape repeats ([`MaskLog`]). Returns its id.
    fn knockout_shape(&mut self, c: &Node, mut masks: VecDeque<std::sync::Arc<WrittenMasks>>, copies: usize) -> String {
        if !c.knockout_shape && c.extras().mask.as_deref().is_some_and(|m| !m.disabled) {
            // The object's own mask comes before those of the art in it and still counts toward the symbol budget.
            if let Some(mask) = masks.pop_front() {
                self.symbol_nodes = self.symbol_nodes.saturating_add(mask.nodes);
            }
        }
        let shape = if c.knockout_shape {
            c.clone()
        } else {
            let mut s = c.clone().with_mask(None);
            s.opacity = 1.0;
            s
        };
        let anonymous = std::mem::replace(&mut self.anonymous, true);
        let art = self.detached_picture(2, |w| {
            (w.masks.again, w.masks.copies_again) = (masks, Some(copies));
            w.node(&shape);
        });
        self.anonymous = anonymous;
        let id = self.fresh_id("knockout-art");
        self.def(1, &format!("<g id=\"{id}\">"));
        self.defs.push_str(&art);
        self.def(1, "</g>");
        id
    }

    /// A mask that is 1 − the knockout shapes `ids` ([`Self::knockout_shape`]): white, then the
    /// shapes painted black. `region` is the attributes of the mask's region
    /// ([`Self::region_attrs`]), which the filter that paints the shapes black shares. Returns
    /// the mask id.
    fn knockout_mask(&mut self, ids: &[&str], region: &str) -> String {
        let filter = match self.knockout_filters.get(region) {
            Some(f) => f.clone(),
            None => {
                let f = self.fresh_id("knockout-shape");
                self.def(1, &format!("<filter id=\"{f}\" filterUnits=\"userSpaceOnUse\" {region}>"));
                self.def(2, "<feColorMatrix type=\"matrix\" values=\"0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 1 0\"/>");
                self.def(1, "</filter>");
                self.knockout_filters.insert(region.to_string(), f.clone());
                f
            }
        };
        let mid = self.fresh_id("knockout");
        self.def(1, &format!("<mask id=\"{mid}\" {MASK} {region}>"));
        self.def(2, &format!("<rect {region} fill=\"white\"/>"));
        self.def(2, &format!("<g filter=\"url(#{filter})\">"));
        for id in ids {
            self.def(3, &format!("<use xlink:href=\"#{id}\"/>"));
        }
        self.def(2, "</g>");
        self.def(1, "</mask>");
        mid
    }

    /// When `elements` are the pieces of a mesh-warped image: each reaching past its triangle by a
    /// set distance on the page ([`vectorcraft_effects::page_warp_piece`]), so that a viewer shows
    /// no seams between them, and whether the image is partly transparent. With
    /// [`super::ExportOptions::editor_markers`] the pieces stay as they are: that SVG holds the
    /// document's own shapes.
    fn page_pieces(&self, elements: &[&std::sync::Arc<Node>]) -> Option<(Vec<std::sync::Arc<Node>>, bool)> {
        if elements.is_empty() || !elements.iter().all(|c| c.knockout_outline().is_some()) {
            return None;
        }
        let pieces: Vec<&Node> = elements.iter().map(|c| &***c).collect();
        let translucent = vectorcraft_effects::warp_pieces_translucent(self.doc, &pieces);
        let placed = self.outer_xf * self.xf;
        let widen = |c: &Node| if self.opts.editor_markers { None } else { vectorcraft_effects::page_warp_piece(c, placed, translucent) };
        Some((elements.iter().map(|c| widen(c).map_or_else(|| (*c).clone(), std::sync::Arc::new)).collect(), translucent))
    }

    /// The decimal places for the pieces of a bent image written in a user space that `placed` puts
    /// on the page. Enlarged, they keep the page's precision, or their overlap could be rounded
    /// away.
    pub(super) fn placed_decimals(&self, placed: Affine) -> u8 {
        let extra = (vectorcraft_doc::image_quad::max_stretch(placed).log10() - 1e-9).ceil().clamp(0.0, 6.0) as u8;
        self.decimals.max(self.opts.decimals.saturating_add(extra))
    }

    /// The pieces of a partly transparent mesh-warped image (`elements`) as the elements of a
    /// knockout group ([`vectorcraft_effects::warp_pieces_translucent`]). Each piece is drawn
    /// through one mask of where the pieces above it that reach it don't cover
    /// (their triangles, [`vectorcraft_effects::knockout_silhouette`], black over white):
    /// only neighbors overlap, so each mask holds a few triangles and no mask nests in another.
    /// A piece above that overlaps it only over opaque pixels ([`vectorcraft_effects::WarpSeams`])
    /// is left out of its mask. The `hidden` pieces ([`Self::kept_hidden`]) are written in their
    /// place.
    fn warp_pieces(&mut self, elements: &[&std::sync::Arc<Node>], mut hidden: VecDeque<(usize, &Node)>) {
        // Each piece's triangle and its box: a piece paints inside its triangle only.
        let silhouette = |c: &Node| {
            let b = c.knockout_outline()?.geometric_bounds()?;
            Some((vectorcraft_effects::knockout_silhouette(c, vectorcraft_doc::color::Color::BLACK)?, b))
        };
        let silhouettes: Vec<Option<(Node, Rect)>> = elements.iter().map(|c| silhouette(c)).collect();
        let pieces: Vec<&Node> = elements.iter().map(|c| &***c).collect();
        let seams = vectorcraft_effects::WarpSeams::new(self.doc, &pieces);
        for (i, c) in elements.iter().enumerate() {
            self.hidden_up_to(&mut hidden, i);
            let Some((own, reach)) = &silhouettes[i] else { continue };
            let reach = reach.inflate(1.0, 1.0);
            let overlaps = |b: &Rect| b.x0 <= reach.x1 && reach.x0 <= b.x1 && b.y0 <= reach.y1 && reach.y0 <= b.y1;
            let above: Vec<&Node> = silhouettes
                .iter()
                .enumerate()
                .skip(i + 1)
                .filter_map(|(j, s)| s.as_ref().filter(|(_, b)| overlaps(b) && seams.shows_through(i, j)))
                .map(|(n, _)| n)
                .collect();
            if above.is_empty() {
                self.node(c);
                continue;
            }
            let region = self.region_attrs(&[own]);
            let anonymous = std::mem::replace(&mut self.anonymous, true);
            let art: Vec<String> = above.iter().map(|a| self.detached_picture(2, |w| w.node(a))).collect();
            self.anonymous = anonymous;
            let mid = self.fresh_id("knockout");
            self.def(1, &format!("<mask id=\"{mid}\" {MASK} {region}>"));
            self.def(2, &format!("<rect {region} fill=\"white\"/>"));
            for a in art {
                self.defs.push_str(&a);
            }
            self.def(1, "</mask>");
            self.line(&format!("<g mask=\"url(#{mid})\">"));
            self.depth += 1;
            self.node(c);
            self.depth -= 1;
            self.line("</g>");
        }
        self.hidden_up_to(&mut hidden, elements.len());
    }

    /// An object, inside `<a>` when it links to a URL (Attributes panel).
    pub(super) fn node(&mut self, n: &Node) {
        // Ruler guides are not written, not even as a link.
        if n.is_ruler_guide() {
            return;
        }
        let layer = usize::from(n.is_layer());
        self.layer_nest += layer;
        match n.url().filter(|_| n.visible && !self.anonymous) {
            Some(url) => {
                if !valid_xml_value(url) {
                    self.warn("Link URLs containing invalid XML characters had those characters removed");
                }
                self.line(&format!("<a xlink:href=\"{}\">", xml_attr_escape(url)));
                self.depth += 1;
                self.node_body(n);
                self.depth -= 1;
                self.line("</a>");
            }
            None => self.node_body(n),
        }
        self.layer_nest -= layer;
    }

    pub(super) fn node_body(&mut self, n: &Node) {
        // Hidden layers and objects are left out, unless the options keep them (hidden). Template
        // layers never print.
        if !(n.visible || self.opts.hidden_layers) {
            return;
        }
        stroke::note_baked_lobe_fallback(n);
        // As on the canvas, the mask applies to the object with its effects.
        if let Some(m) = n.extras().mask.as_deref()
            && !m.disabled
        {
            return self.masked(n, m);
        }
        if has_raster(&n.appearance.effects) {
            return self.filtered(n);
        }
        match &n.kind {
            NodeKind::Layer { template: true, .. } => {}
            NodeKind::Layer { children, clip: false, .. } | NodeKind::Group { children, clip: false } => {
                let id = self.id_attr(n);
                let a = self.attrs(&self.group_props(n));
                self.line(&format!("<g{id}{a}>"));
                self.depth += 1;
                self.group_children(n, children);
                self.depth -= 1;
                self.line("</g>");
            }
            NodeKind::Group { children, clip: true } | NodeKind::Layer { children, clip: true, .. } => {
                let Some((clip, rest)) = children.split_first() else { return };
                let cid = self.fresh_id("clip-path");
                self.def(1, &format!("<clipPath id=\"{cid}\">"));
                // The region every output clips to; with nothing to clip by, an empty clip path
                // hides the clipped art.
                if let Some((bp, rule)) = vectorcraft_effects::clip_outline_for_output(clip) {
                    let d = self.path_d(&PathData::from_bezpath(&bp), self.xf);
                    let r = if rule == FillRule::EvenOdd { " clip-rule=\"evenodd\"" } else { "" };
                    self.def(2, &format!("<path d=\"{d}\"{r}/>"));
                }
                self.def(1, "</clipPath>");
                let id = self.id_attr(n);
                let a = self.attrs(&self.group_props(n));
                // The clipping path's fill paints behind the clipped art and its stroke over it,
                // outside the clip (the group then wraps both).
                let paint = clip.clip_paint();
                let (background, fill, stroke) = (paint.background.map(Arc::new), paint.fill.map(Arc::new), paint.stroke.map(Arc::new));
                let mut shared = self.shared_masks_of([&background, &fill, &stroke].into_iter().flatten());
                let wrapped = background.is_some() || stroke.is_some();
                if wrapped {
                    self.line(&format!("<g{id}{a}>"));
                    self.depth += 1;
                    if let Some(background) = &background {
                        // A synthetic background can wrap several pieces with the same source
                        // id. Give its identity to one wrapper when no character part owns it.
                        let owns_identity = fill.is_none() && stroke.is_none();
                        if owns_identity {
                            let id = self.id_attr(clip);
                            self.line(&format!("<g{id}>"));
                            self.depth += 1;
                        }
                        let suppressed = std::mem::replace(&mut self.suppress_identity, true);
                        self.clip_part(background, &mut shared);
                        self.suppress_identity = suppressed;
                        if owns_identity {
                            self.depth -= 1;
                            self.line("</g>");
                        }
                    }
                    self.line(&format!("<g clip-path=\"url(#{cid})\">"));
                } else {
                    self.line(&format!("<g{id} clip-path=\"url(#{cid})\"{a}>"));
                }
                self.depth += 1;
                if let Some(fill) = &fill {
                    self.clip_part(fill, &mut shared);
                }
                self.group_children(n, rest);
                self.depth -= 1;
                self.line("</g>");
                if let Some(stroke) = &stroke {
                    // One element keeps the clipping path's id.
                    let suppressed = self.suppress_identity;
                    self.suppress_identity |= fill.is_some();
                    self.clip_part(stroke, &mut shared);
                    self.suppress_identity = suppressed;
                }
                if wrapped {
                    self.depth -= 1;
                    self.line("</g>");
                }
            }
            NodeKind::Path { guide: true, .. } | NodeKind::RulerGuide { .. } => {}
            NodeKind::Path { path, rule, live, clipping, .. } => {
                if path.is_empty() {
                    return;
                }
                let xf = self.xf;
                let format_path = |writer: &Self| {
                    #[cfg(test)]
                    ART_PATH_FORMATS.with(|count| count.set(count.get() + 1));
                    writer.path_d(path, xf)
                };
                let data = std::cell::OnceCell::new();
                let path_data = |writer: &Self| data.get_or_init(|| format_path(writer)).as_str();
                let dashed =
                    n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(s) if s.dash.as_ref().is_some_and(|d| d.is_dashed())));
                let editable = self.opts.editor_markers && live.is_none() && !clipping && n.appearance.effects.is_empty();
                // A native path shown in SVG Source must keep an editable d attribute.
                let basic = (!editable).then(|| self.basic_shape(path, xf, dashed)).flatten();
                let paint = ShapePaint { rule: *rule, bounds: export_shape_bounds(n), stroke_scale: None };
                self.shape_with_path_data(n, path_data, basic, &[path], paint);
            }
            NodeKind::Compound { children, rule } => {
                let paths: Vec<&PathData> = children
                    .iter()
                    .filter(|c| c.visible)
                    .filter_map(|c| {
                        let path = c.path_data().filter(|p| !p.is_empty())?;
                        stroke::note_baked_lobe_fallback(c);
                        Some(path)
                    })
                    .collect();
                if paths.is_empty() {
                    return;
                }
                let d: Vec<String> = paths.iter().map(|p| self.path_d(p, self.xf)).collect();
                self.shape(n, &d.join(" "), None, &paths, *rule, export_shape_bounds(n));
            }
            NodeKind::Text(t) => self.text_node(n, t),
            NodeKind::Image(im) if !n.is_distorted_image() => {
                let shown = self.doc.shown_image(n, im);
                let im = &*shown;
                if let Some(Paint::Solid { color, swatch, .. }) = n.extras().colorize.as_deref()
                    && let Some(blob) = self.doc.image_blob(im)
                    && blob.gray_source().is_some()
                {
                    self.colorized_image(n, im, *color, swatch.as_deref(), blob);
                    return;
                }
                if matches!(n.extras().colorize.as_deref(), Some(Paint::Solid { .. })) && self.doc.image_blob(im).is_none_or(|b| b.bytes.is_empty()) {
                    // Missing pixels cannot show the original file in place of a colorized image.
                    self.warn(UNDECODED);
                    return;
                }
                let id = self.id_attr(n);
                let m = self.matrix(self.xf * im.xf);
                let mut props = css::transparency(n);
                if n.extras().pixelated {
                    props.push(("image-rendering", "pixelated".into()));
                }
                let a = self.attrs(&props);
                let Some(ImageTag { name, size, aspect, href }) = self.placed_image_tag(im) else { return };
                self.line(&format!("<{name}{id}{size} transform=\"{m}\"{aspect}{a} xlink:href=\"{href}\"/>"));
            }
            NodeKind::SymbolInstance { symbol, xf } => {
                let doc = self.doc;
                // The instances nested in an inline graphic's art are ordinary instances again.
                let inline = std::mem::take(&mut self.inline_graphic);
                let Some(sym) = self.symbol_lookup.symbol(symbol) else { return };
                if self.symbol_nest > MAX_SYMBOL_NEST {
                    return;
                }
                'instance_art: {
                    let id = self.id_attr(n);
                    let a = self.attrs(&css::transparency(n));
                    // A scaled instance of a symbol with 9-slice guides is written as its placed art,
                    // as the canvas draws it, instead of one `<use>` transform. The scale counts the
                    // transforms of the instances it sits in. The placed art of all such instances in
                    // the export holds at most `MAX_SYMBOL_NODES` objects: an instance that would take
                    // it past that is left out, as the canvas leaves it out. One left out for its text
                    // is not placed and takes nothing from that number.
                    if let Some(map) = doc.symbol_slice_map(symbol, self.xf * *xf).filter(|_| !inline) {
                        if !self.symbol_copy_fits() {
                            break 'instance_art;
                        }
                        let stained = vectorcraft_brush::instance_art(&sym.art, n);
                        let most = map.most_placed(&stained, doc);
                        let Some(art) = vectorcraft_doc::charge_symbol_art(&mut self.symbol_nodes, most, || {
                            let a = map.place(&stained, doc);
                            let c = a.count_with_masks() as u64;
                            (a, c)
                        }) else {
                            break 'instance_art;
                        };
                        let Some(copy) = self.start_symbol_copy(&art) else { break 'instance_art };
                        let saved = (self.xf, self.instance_xf, self.stroke_instance_xf, self.stroke_space);
                        (self.xf, self.instance_xf, self.stroke_instance_xf, self.stroke_space) =
                            (Affine::IDENTITY, Affine::IDENTITY, Affine::IDENTITY, StrokeSpace::Placed);
                        self.line(&format!("<g{id}{a}>"));
                        self.depth += 1;
                        let knockout = std::mem::take(&mut self.knockout);
                        self.symbol_nest += 1;
                        self.node(&art);
                        self.symbol_nest -= 1;
                        self.knockout = knockout;
                        self.depth -= 1;
                        self.line("</g>");
                        self.end_symbol_copy(copy);
                        (self.xf, self.instance_xf, self.stroke_instance_xf, self.stroke_space) = saved;
                        break 'instance_art;
                    }
                    let m = self.xf * *xf;
                    let stroke_xf = self.stroke_instance_xf * *xf;
                    if let Some((def, exact)) = self.symbol_use(sym, n, m, stroke_xf, inline) {
                        let matrix = if exact { exact_matrix(m) } else { self.matrix(m) };
                        let tr = if m == Affine::IDENTITY { String::new() } else { format!(" transform=\"{matrix}\"") };
                        self.line(&format!("<use{id} xlink:href=\"#{def}\"{tr}{a}/>"));
                        break 'instance_art;
                    }
                    // An instance of its own: the (stained) art moved by the instance, its pattern
                    // paints and unlinked masks left in place as on the canvas.
                    let Some(copy) = self.start_symbol_copy(&sym.art) else { break 'instance_art };
                    let mut art = vectorcraft_brush::instance_art(&sym.art, n);
                    let moved = self.instance_xf * *xf;
                    let saved = (self.xf, self.instance_xf, self.stroke_instance_xf, self.stroke_space);
                    self.xf = saved.0 * *xf;
                    self.instance_xf = moved;
                    self.stroke_instance_xf = stroke_xf;
                    self.stroke_space = if inline { StrokeSpace::Inline } else { StrokeSpace::Placed };
                    if moved.determinant().abs() > 1e-12 {
                        // `stroke_xf` and `moved` are the same here: both start again in symbol defs
                        // and in pattern tiles.
                        if placed_first(&art, stroke_xf) {
                            art.transform(stroke_xf, inline);
                            self.xf = saved.0 * saved.2.inverse();
                            (self.instance_xf, self.stroke_instance_xf) = (Affine::IDENTITY, Affine::IDENTITY);
                        } else {
                            pin_to_page(&mut art, moved.inverse(), Default::default());
                        }
                    }
                    self.line(&format!("<g{id}{a}>"));
                    self.depth += 1;
                    // The symbol's art is the instance's own picture, outside any knockout around it.
                    let knockout = std::mem::take(&mut self.knockout);
                    self.symbol_nest += 1;
                    self.node(&art);
                    self.symbol_nest -= 1;
                    self.knockout = knockout;
                    self.depth -= 1;
                    self.line("</g>");
                    self.end_symbol_copy(copy);
                    (self.xf, self.instance_xf, self.stroke_instance_xf, self.stroke_space) = saved;
                }
            }
            // Live blends/envelopes/meshes (and distorted images) export their evaluated
            // (expanded) form.
            NodeKind::Blend { .. }
            | NodeKind::Envelope { .. }
            | NodeKind::Mesh(_)
            | NodeKind::Repeat(_)
            | NodeKind::PlacedDocument(_)
            | NodeKind::Intertwine { .. }
            | NodeKind::Image(_) => {
                let written = vectorcraft_effects::WrittenArt { hidden: self.opts.hidden_layers, masks: !self.tiny(), ..Default::default() };
                if vectorcraft_effects::holds_distorted_repeater(self.doc, n, written) {
                    self.warn(vectorcraft_effects::REPEATER_UNDISTORTED);
                }
                let mut g = vectorcraft_effects::expand_live_deep(Some(self.doc), n);
                // A distorted image inside instances that scale it is cut as finely on the page as
                // one placed directly.
                let stretch = vectorcraft_doc::image_quad::max_stretch(self.instance_xf);
                if n.is_distorted_image()
                    && (stretch - 1.0).abs() > 1e-9
                    && let Some(art) = vectorcraft_doc::image_quad::distorted_art_at(n, vectorcraft_doc::image_quad::Density::page_at(stretch))
                    && let NodeKind::Group { children, .. } = &mut g.kind
                    && let [only] = &mut children[..]
                    && only.id == n.id
                {
                    *only = std::sync::Arc::new(art);
                }
                self.node_body(&g);
            }
        }
    }

    /// How much is written to the definitions, and the images and the style declarations (CSS
    /// classes or style entities) made so far. A knockout shape uses those its element was written
    /// with, so they count as often as they are written.
    fn shared_len(&self) -> usize {
        self.defs.len() + self.images.made + self.class_text
    }

    /// Whether the copies of symbol art are still below [`MAX_SYMBOL_TEXT`].
    fn symbol_text_left(&self) -> bool {
        #[cfg(test)]
        let limit = SYMBOL_TEXT_LIMIT.get();
        #[cfg(not(test))]
        let limit = MAX_SYMBOL_TEXT;
        self.symbol_text.saturating_add(self.symbol_objects) < limit
    }

    /// Whether [`Self::start_symbol_copy`] starts another copy. If not, the export warns, but not for
    /// a knockout shape: its element gave the warning, unless it left the instance out for the number
    /// of its objects ([`Self::symbol_nodes`]).
    fn symbol_copy_fits(&mut self) -> bool {
        if let Some(left) = self.masks.copies_again {
            return left > 0;
        }
        let fits = self.symbol_text_left();
        if !fits {
            self.warn(SYMBOL_TEXT);
        }
        fits
    }

    /// Starts a copy of `art`, a symbol's art that is written again for an instance. `None`, with a
    /// warning, once the copies have reached [`MAX_SYMBOL_TEXT`]: the instance is then left out.
    /// A knockout shape holds the copies its element holds ([`MaskLog::copies_again`]) instead:
    /// none are written after the first one left out, so their number tells which. Each object of
    /// the art counts as a byte besides the text it writes, as hidden ones write none. What knockout
    /// shapes will repeat counts when it is first written.
    fn start_symbol_copy(&mut self, art: &Node) -> Option<SymbolCopy> {
        if !self.symbol_copy_fits() {
            return None;
        }
        if let Some(left) = &mut self.masks.copies_again {
            *left = left.saturating_sub(1);
        }
        self.masks.copies += 1;
        let times = self.masks.shapes + usize::from(self.masks.copies_again.is_none());
        self.symbol_objects = self.symbol_objects.saturating_add(art.count_with_masks().saturating_mul(times));
        Some(SymbolCopy { counted: self.symbol_text, body: self.body.len(), shared: self.shared_len(), times })
    }

    /// Counts the text written since `copy` started. The text of the copies in it is part of that
    /// text and counts once. Their objects were counted when they started.
    fn end_symbol_copy(&mut self, copy: SymbolCopy) {
        let written = self.body.len().saturating_sub(copy.body).saturating_mul(copy.times);
        let written = written.saturating_add(self.shared_len().saturating_sub(copy.shared));
        self.symbol_text = self.symbol_text.max(copy.counted.saturating_add(written));
    }

    /// The reusable SVG definition for this symbol's base, sampled Lab or stroke-scaled art, which
    /// instance `inst` can `<use>` with transform `xf` (the `<use>`'s own: the instance's
    /// transform after those of the instances it sits in), written on first use. Instances whose
    /// appearance ([`SymbolAppearance::of`]) or transform ([`Reuse`]) prevents reuse get their own
    /// art. When trimming, check stroke placement even when writing into a transformed definition.
    /// The flag is set for a bent image at a size or turn of its own, whose transform is written
    /// exactly: rounded, it would move the image and change the overlap of its pieces.
    fn symbol_use(&mut self, sym: &vectorcraft_doc::Symbol, inst: &Node, xf: Affine, stroke_xf: Affine, inline: bool) -> Option<(String, bool)> {
        // SVG Tiny has no `<symbol>`.
        if self.tiny() {
            return None;
        }
        let appearance = SymbolAppearance::of(inst)?;
        let modified_art = || (appearance != SymbolAppearance::Base).then(|| vectorcraft_brush::instance_art(&sym.art, inst));
        let nesting = (appearance != SymbolAppearance::Base
            && *self.symbol_has_placements.entry(sym.name.clone()).or_insert_with(|| has_symbol_placements(&sym.art)))
        .then_some(self.symbol_nest);
        let key = SymbolKey { name: sym.name.clone(), appearance, nesting };
        let trim = stroke::trims_inner_lobes();
        let mut painted = None;
        if !self.symbols.contains_key(&key) {
            painted = modified_art();
            let lookup = &self.symbol_lookup;
            let find = |name: &str| lookup.symbol(name);
            let art = painted.as_ref().unwrap_or(&sym.art);
            let reuse = Reuse::of(self.doc, &find, art);
            let nested_strokes = if trim { nested_strokes(self.doc, &find, art) } else { NestedStrokes::default() };
            let warp_pieces = !self.opts.editor_markers && holds_warp_pieces(self.doc, &find, vec![art]);
            self.symbols.insert(key.clone(), SymbolDef { reuse, nested_strokes, warp_pieces, written: HashMap::new() });
        }
        let def = self.symbols.get(&key)?;
        if !def.reuse.allows(xf) {
            return None;
        }
        if trim {
            // The canvas decides the lobes of strokes that scale with the art at their placed size,
            // so the def stands for them only under placements that keep stroke weights.
            let resized = !preserves_stroke_width(stroke_xf);
            let stretched = !is_similarity(stroke_xf);
            let nested = &def.nested_strokes;
            let own_strokes_change =
                if inline { (!def.reuse.scales && stretched) || (nested.own_lobes && resized) } else { !def.reuse.allows(stroke_xf) };
            let inline_widths_reverse = nested.inline_uneven_width && stroke_xf.determinant() < 0.0;
            if own_strokes_change || inline_widths_reverse || (resized && (nested.ordinary || nested.inline_lobes || (stretched && nested.inline))) {
                return None;
            }
        }
        let active = self.filter_context.active;
        let variant = usize::from(active);
        // The pieces of a bent image are written for their size and turn on the page. Past
        // `MAX_PLACED_SYMBOLS` or `MAX_SYMBOL_TEXT`, further sizes and turns share the def written
        // for the symbol's own.
        let placed = self.outer_xf * xf;
        let (mut def_xf, mut placement) = (Affine::IDENTITY, None);
        // A knockout shape takes the def its element used, or writes its own like it, also past the
        // limit.
        let shape = self.masks.copies_again.is_some();
        let usable =
            |defs: &[Option<WrittenSymbol>; 2]| defs[variant].is_some() || defs[1 - variant].as_ref().is_some_and(|w| shape || !w.filter_dependent);
        let own_placement = def.warp_pieces && !keeps_page_axes(placed);
        let mut shares = false;
        if own_placement {
            let [a, b, c, d, ..] = placed.as_coeffs();
            // Rounded, so that transforms composed in another order give the same def. What is as good
            // as zero is measured against the same axis's other part: the axes can differ in scale.
            let rounded = |v: f64, other: f64| if v.abs() > other.abs() * 1e-9 { (v as f32).to_bits() } else { 0 };
            let own = Some([rounded(a, b), rounded(b, a), rounded(c, d), rounded(d, c)]);
            let written = def.written.get(&own);
            let known = written.is_some();
            if written.is_some_and(usable) || ((known || self.placed_symbols < MAX_PLACED_SYMBOLS) && self.symbol_text_left()) {
                self.placed_symbols += u32::from(!known);
                (def_xf, placement) = (Affine::new([a, b, c, d, 0.0, 0.0]), own);
            } else {
                shares = true;
            }
        }
        // Past `MAX_SYMBOL_TEXT` only the base art still gets the def for the symbol's own size. Art
        // with another appearance shares a def it has: that one, or else one for another size.
        if placement.is_none() && appearance != SymbolAppearance::Base && !self.symbol_text_left() {
            let had = def.written.iter().filter(|(_, defs)| usable(defs)).map(|(size, _)| *size).min();
            shares = had.is_some_and(|size| shares || size.is_some());
            if let Some(Some(size)) = had {
                let [a, b, c, d] = size.map(|v| f64::from(f32::from_bits(v)));
                (def_xf, placement) = (Affine::new([a, b, c, d, 0.0, 0.0]), Some(size));
            }
        }
        if shares {
            self.warn("some symbol instances that hold bent images share a definition at another size or turn, so faint lines can show");
        }
        let defs = self.symbols.get_mut(&key)?.written.entry(placement).or_default();
        // A `<use>` that would take the placed 9-slice art past `MAX_SYMBOL_NODES` gives way to
        // the instance's own art, which leaves out the instances that don't fit.
        if let Some(written) = defs[variant].as_ref().or_else(|| defs[1 - variant].as_ref().filter(|w| !w.filter_dependent)) {
            let nodes = written.nodes;
            if nodes > 0 && vectorcraft_doc::charge_symbol_art(&mut self.symbol_nodes, nodes, || ((), nodes)).is_none() {
                return None;
            }
            if written.filter_dependent {
                self.filter_context.note_filter_dependent_art();
            }
            return Some((written.id.clone(), own_placement));
        }
        // A knockout shape shares its element's definitions, so they are no copies it repeats. Where
        // the element took the one written for use in a live filter, the shape's own holds the same
        // copies and uses its masks.
        let first = self.masks.copies_again.and_then(|_| defs[1 - variant].as_ref());
        let again = first.map(|w| (w.copies, VecDeque::from(w.masks.clone())));
        // Nested instances multiply the appearances a symbol is defined with, and the sizes and turns
        // a bent image is defined for, as they multiply its copies. The base definition at the
        // symbol's own size is written once.
        let copy = if appearance == SymbolAppearance::Base && placement.is_none() {
            None
        } else {
            let start = MaskLog { copies_again: again.as_ref().map(|_| 1), shapes: usize::from(again.is_some()), ..MaskLog::default() };
            let masks = std::mem::replace(&mut self.masks, start);
            let copy = self.start_symbol_copy(&sym.art);
            self.masks = masks;
            Some(copy?)
        };
        // The art in symbol space, as its own picture: no knockout around it, and no object ids
        // (every instance shows it).
        let mut suggested_id = sanitize_id(&sym.name);
        match appearance {
            SymbolAppearance::Base => {}
            SymbolAppearance::Sampled(_) => suggested_id.push_str("-repeater"),
            SymbolAppearance::Scaled(bits) => suggested_id.push_str(&format!("-stroke-{bits:x}")),
        }
        let id = self.unique_id(&suggested_id);
        let saved = (self.xf, self.instance_xf, std::mem::take(&mut self.knockout), std::mem::take(&mut self.names), self.anonymous);
        let saved_stroke_xf = std::mem::replace(&mut self.stroke_instance_xf, Affine::IDENTITY);
        let saved_stroke_space = std::mem::take(&mut self.stroke_space);
        let saved_outer_xf = std::mem::replace(&mut self.outer_xf, def_xf);
        let saved_decimals = self.decimals;
        self.decimals = self.placed_decimals(def_xf);
        (self.xf, self.instance_xf, self.anonymous) = (Affine::IDENTITY, Affine::IDENTITY, false);
        self.symbol_nest += 1;
        let before = self.symbol_nodes;
        let painted = painted.or_else(modified_art);
        let enclosing_filter = std::mem::replace(&mut self.filter_context, FilterContext { active, symbol_depends_on_filter: Some(false) });
        let log = again.map_or_else(MaskLog::default, |(copies, masks)| MaskLog {
            again: masks,
            copies_again: Some(copies),
            shapes: 1,
            ..MaskLog::default()
        });
        let enclosing_masks = std::mem::replace(&mut self.masks, log);
        let base = vectorcraft_doc::symbol_overrides::root_shown(&sym.art);
        let art = self.detached(3, |w| w.node(painted.as_ref().unwrap_or(&base)));
        let MaskLog { written: masks, copies, .. } = std::mem::replace(&mut self.masks, enclosing_masks);
        let filter_dependent = self.filter_context.symbol_depends_on_filter == Some(true);
        self.filter_context = enclosing_filter;
        if filter_dependent {
            self.filter_context.note_filter_dependent_art();
        }
        let nodes = self.symbol_nodes.saturating_sub(before);
        self.symbol_nest -= 1;
        (self.xf, self.instance_xf, self.knockout, self.names, self.anonymous) = saved;
        (self.outer_xf, self.decimals) = (saved_outer_xf, saved_decimals);
        self.stroke_instance_xf = saved_stroke_xf;
        self.stroke_space = saved_stroke_space;
        // Restore the base symbol's name on import. Modified art has its own name.
        let name = if appearance != SymbolAppearance::Base || id == sym.name {
            String::new()
        } else if valid_xml_value(&sym.name) {
            format!(" data-name=\"{}\"", xml_attr_escape(&sym.name))
        } else {
            self.warn("Symbol names containing invalid XML characters were left out of SVG name attributes");
            String::new()
        };
        self.def(1, &format!("<symbol id=\"{id}\"{name} overflow=\"visible\">"));
        self.defs.push_str(&art);
        self.def(1, "</symbol>");
        if let Some(copy) = copy {
            self.end_symbol_copy(copy);
        }
        if let Some(defs) = self.symbols.get_mut(&key).and_then(|def| def.written.get_mut(&placement)) {
            defs[variant] = Some(WrittenSymbol { id: id.clone(), filter_dependent, nodes, copies, masks });
        }
        Some((id, own_placement))
    }
}

/// A shape's paths as one path (document space).
pub(super) fn doc_path(paths: &[&PathData]) -> BezPath {
    let mut bp = BezPath::new();
    for p in paths {
        bp.extend(p.to_bezpath());
    }
    bp
}

/// Does `n` paint opaquely wherever it paints (no transparency, blending, masks or effects in
/// it)? Anything this can't tell is taken as not.
fn paints_opaque(n: &Node) -> bool {
    use vectorcraft_doc::{AppearanceItem, NodeKind};
    let paint = |p: &Paint| match p {
        Paint::None | Paint::Solid { .. } => true,
        Paint::Gradient(g) => g.gradient.stops.iter().all(|s| s.opacity >= 1.0),
        _ => false,
    };
    let items = n.appearance.items.iter().all(|i| match i {
        AppearanceItem::Fill(f) => !f.visible || (f.opacity >= 1.0 && f.blend == BlendMode::Normal && f.effects.is_empty() && paint(&f.paint)),
        // Brush art draws as pieces with opacities of their own (bristles vary theirs).
        AppearanceItem::Stroke(s) => {
            !s.visible || (s.opacity >= 1.0 && s.blend == BlendMode::Normal && s.effects.is_empty() && s.brush.is_none() && paint(&s.paint))
        }
    });
    let own = n.opacity >= 1.0 && n.blend == BlendMode::Normal && n.extras().mask.is_none() && n.appearance.effects.is_empty() && items;
    own && match &n.kind {
        NodeKind::Path { .. } => true,
        NodeKind::Group { children, .. } | NodeKind::Compound { children, .. } => children.iter().all(|c| paints_opaque(c)),
        NodeKind::Mesh(m) => m.points.iter().all(|p| p.opacity >= 1.0),
        _ => false,
    }
}

#[cfg(test)]
mod path_format_tests {
    use super::*;
    use craft_geom::shapes;
    use vectorcraft_color::Color;
    use vectorcraft_doc::Appearance;

    fn inline_refs(names: &[&str]) -> Node {
        use vectorcraft_doc::{CharStyle, InlineArt, TextObject, TextRun};

        let style = CharStyle::default();
        let mut text = TextObject::point(craft_geom::Point::ZERO, "", style.clone());
        text.runs = names
            .iter()
            .map(|name| TextRun::inline(InlineArt { symbol: (*name).into(), scale: 1.0, baseline_shift: 0.0, bounds: None }, style.clone()))
            .collect();
        Node::new(vectorcraft_doc::NodeId(0), NodeKind::Text(Box::new(text)))
    }

    /// In an instance's art, a graph's copy of a design keeps its unlinked mask over it, and an
    /// unlinked mask outside a graph is held where it lies on the page.
    #[test]
    fn unlinked_masks_of_graph_design_copies_move_with_an_instance() {
        use std::sync::Arc;
        use vectorcraft_doc::{NodeId, OpacityMask};

        let square = |id| Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
        for in_graph in [true, false] {
            let mut mask = OpacityMask::new(square(3), true);
            mask.linked = false;
            let mut copy = square(2);
            copy.extras_mut().mask = Some(Box::new(mask));
            copy.extras_mut().graph_design_art = true;
            let mut art = Node::group(NodeId(1), vec![Arc::new(copy)]);
            art.extras_mut().graph = in_graph.then(Box::default);
            pin_to_page(&mut art, Affine::translate((-40.0, 0.0)), Default::default());
            let mask = &art.children().unwrap()[0].extras().mask.as_ref().unwrap().art;
            let x = if in_graph { 0.0 } else { -40.0 };
            assert_eq!(mask.geometric_bounds(), Some(Rect::new(x, 0.0, x + 10.0, 10.0)), "in a graph {in_graph}");
        }
    }

    #[test]
    fn reuse_scans_shared_inline_definitions_once_per_depth() {
        let mut doc = Document::new(100.0, 100.0);
        for level in 0..MAX_SYMBOL_NEST {
            let next = (level + 1).to_string();
            let art = if level + 1 == MAX_SYMBOL_NEST {
                Node::path(
                    doc.alloc_id(),
                    shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)),
                    Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
                )
            } else {
                inline_refs(&[next.as_str(); 3])
            };
            doc.symbols.push(vectorcraft_doc::Symbol { name: level.to_string(), art: std::sync::Arc::new(art), dynamic: false });
        }
        let lookups = std::cell::Cell::new(0);
        let find = |name: &str| {
            lookups.set(lookups.get() + 1);
            doc.symbols.iter().find(|symbol| symbol.name == name)
        };
        let reuse = Reuse::of(&doc, &find, &inline_refs(&["0", "0", "missing", "missing"]));
        assert!(reuse.allows(Affine::scale(2.0)), "shallow shared art remains reusable");
        assert!(lookups.get() <= doc.symbols.len() + 1, "shared and missing definitions need only one lookup per depth");

        doc.symbols.push(vectorcraft_doc::Symbol { name: "deep".into(), art: std::sync::Arc::new(inline_refs(&["0"])), dynamic: false });
        let reuse = Reuse::of(&doc, &|name| doc.symbols.iter().find(|symbol| symbol.name == name), &inline_refs(&["0", "deep"]));
        assert!(!reuse.allows(Affine::IDENTITY), "a shallow visit must not hide a deeper branch that exceeds the limit");
    }

    #[test]
    fn inline_graphics_keep_nested_ordinary_symbol_scaling_restrictions() {
        use vectorcraft_doc::{Symbol, SymbolNineSlice};

        let mut doc = Document::new(100.0, 100.0);
        let panel = Node::path(
            doc.alloc_id(),
            shapes::rectangle(Rect::new(0.0, 0.0, 30.0, 30.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        let holder = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Panel".into(), xf: Affine::IDENTITY });
        let mut stroked = panel.clone();
        stroked.id = doc.alloc_id();
        stroked.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0).into();
        for (name, art) in [("Panel", panel), ("Holder", holder), ("Stroke", stroked)] {
            doc.symbols.push(Symbol { name: name.into(), art: std::sync::Arc::new(art), dynamic: false });
        }
        doc.set_symbol_nine_slice("Panel", Some(SymbolNineSlice::default()));
        let find = |name: &str| doc.symbols.iter().find(|symbol| symbol.name == name);
        let scale = Affine::scale(2.0);
        let direct = inline_refs(&["Panel", "Stroke"]);
        assert!(Reuse::of(&doc, &find, &direct).allows(scale));
        let nested = inline_refs(&["Holder"]);
        let reuse = Reuse::of(&doc, &find, &nested);
        assert!(reuse.allows(Affine::IDENTITY));
        assert!(!reuse.allows(scale), "scaling must preserve the fixed corners of the nested ordinary symbol");
    }

    #[test]
    fn glyph_stroke_requests_fallback_when_scaled_width_overflows() {
        let path = shapes::rectangle(Rect::new(0.0, 0.0, 0.5, 0.5));
        let stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 2.0);
        assert!(glyph_stroke_plan(&path, FillRule::NonZero, &stroke, f64::MAX).is_none());
    }

    fn export_paths(paths: [(PathData, Appearance); 2]) -> Result<(String, usize), String> {
        let mut doc = Document::new(200., 200.);
        let layer = Some(doc.layers[0].id);
        for (path, appearance) in paths {
            let node = Node::path(doc.alloc_id(), path, appearance);
            doc.insert(layer, usize::MAX, node).map_err(|error| error.to_string())?;
        }
        ART_PATH_FORMATS.with(|count| count.set(0));
        let svg = crate::export(&doc, &crate::ExportOptions::default());
        Ok((svg, ART_PATH_FORMATS.with(std::cell::Cell::get)))
    }

    #[test]
    fn basic_shape_elements_do_not_format_unused_path_data() -> Result<(), String> {
        let fill = Appearance::default_art();
        let (svg, formats) = export_paths([
            (shapes::rectangle(Rect::new(10., 10., 80., 50.)), fill.clone()),
            (shapes::ellipse(Rect::new(100., 10., 180., 60.)), fill),
        ])?;
        assert!(svg.contains("<rect ") && svg.contains("<ellipse ") && !svg.contains("<path "));
        assert_eq!(formats, 0, "Neither primitive uses path data");
        Ok(())
    }

    #[test]
    fn generic_paths_and_masks_still_format_their_path_data() -> Result<(), String> {
        let mut curve = shapes::ellipse(Rect::new(10., 10., 80., 50.));
        curve.subpaths[0].anchors[0].h_out.y += 5.;
        let mut outline = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.);
        outline.stroke_mut().ok_or("Missing stroke")?.align = StrokeAlign::Outside;
        let (svg, formats) = export_paths([(curve, Appearance::default_art()), (shapes::rectangle(Rect::new(100., 10., 180., 60.)), outline)])?;
        assert!(svg.contains("<path ") && svg.contains("<mask "));
        assert!(svg.contains("M100 10 L180 10 L180 60 L100 60 Z"), "The mask needs the rectangle's full path");
        assert_eq!(formats, 2);
        Ok(())
    }
}

/// Tests for the limit on the text that copies of symbol art add to one file.
#[cfg(test)]
mod symbol_copy_tests {
    use super::*;
    use craft_geom::shapes;
    use vectorcraft_color::Color;
    use vectorcraft_doc::{Appearance, Dash, NodeId, Symbol};

    fn square(doc: &mut Document) -> Node {
        let ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), ap)
    }

    fn placed(id: NodeId, symbol: &str, xf: Affine) -> Node {
        Node::new(id, NodeKind::SymbolInstance { symbol: symbol.into(), xf })
    }

    fn add_symbol(doc: &mut Document, name: &str, art: Node) {
        doc.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
    }

    /// A document with an instance of the last of the symbols "S0", a stroked square, and "S1" to
    /// "S`levels`", whose art is four instances of the symbol before it, made by `member` from
    /// the level, the member's number and an instance where the symbol has it.
    fn nested(levels: usize, member: impl Fn(usize, usize, &mut Node)) -> Document {
        let mut doc = Document::new(300.0, 200.0);
        let art = square(&mut doc);
        add_symbol(&mut doc, "S0", art);
        for level in 1..=levels {
            let mut members = vec![];
            for i in 0..4 {
                let mut n = placed(doc.alloc_id(), &format!("S{}", level - 1), Affine::IDENTITY);
                member(level, i, &mut n);
                members.push(Arc::new(n));
            }
            let art = Node::group(doc.alloc_id(), members);
            add_symbol(&mut doc, &format!("S{level}"), art);
        }
        add_instance(&mut doc, &format!("S{levels}"), Affine::IDENTITY);
        doc
    }

    fn add_instance(doc: &mut Document, symbol: &str, xf: Affine) {
        let n = placed(doc.alloc_id(), symbol, xf);
        doc.insert(Some(doc.layers[0].id), usize::MAX, n).unwrap();
    }

    /// The SVG of `doc` with at most `limit` bytes of copied symbol art, and whether it warns that
    /// some was left out.
    fn export_within(limit: usize, doc: &Document) -> (String, bool) {
        let (out, warned) = export_images_within(limit, doc, crate::ImageMode::Embed);
        (out.svg, warned)
    }

    /// [`export_within`] with its images written as `images` says.
    fn export_images_within(limit: usize, doc: &Document, images: crate::ImageMode) -> (crate::Output, bool) {
        export_options_within(limit, doc, &crate::ExportOptions { images, ..Default::default() })
    }

    /// [`export_within`] with the export options `opts`.
    fn export_options_within(limit: usize, doc: &Document, opts: &crate::ExportOptions) -> (crate::Output, bool) {
        let whole = SYMBOL_TEXT_LIMIT.replace(limit);
        let out = crate::export_full(doc, opts, None);
        SYMBOL_TEXT_LIMIT.set(whole);
        let warned = out.warnings.iter().any(|w| w == SYMBOL_TEXT);
        (out, warned)
    }

    /// Scaled instances of stroked art can't share a definition, so five levels of four write the
    /// innermost square 4^5 times. With a small limit the file holds the copies that fit and a
    /// warning, and a later instance that shares a definition is still written.
    #[test]
    fn nested_copies_of_symbol_art_stop_at_the_limit() {
        let scale = |_, i: usize, n: &mut Node| {
            if let NodeKind::SymbolInstance { xf, .. } = &mut n.kind {
                *xf = Affine::translate((i as f64 * 3.0, 0.0)) * Affine::scale(1.1);
            }
        };
        let mut doc = nested(5, scale);
        add_instance(&mut doc, "S0", Affine::translate((200.0, 100.0)));
        let (svg, warned) = export_within(MAX_SYMBOL_TEXT, &doc);
        assert_eq!(svg.matches("<rect").count(), 1024 + 1);
        assert_eq!((svg.matches("<symbol ").count(), svg.matches("<use ").count()), (2, 2));
        assert!(!warned);

        let limit = 20_000;
        assert!(svg.len() > 2 * limit);
        let (svg, warned) = export_within(limit, &doc);
        assert!(warned);
        assert!(svg.len() < 2 * limit, "{}", svg.len());
        let squares = svg.matches("<rect").count();
        assert!(squares > 2 && squares < 1024, "{squares}");
        assert_eq!((svg.matches("<symbol ").count(), svg.matches("<use ").count()), (2, 2));
    }

    /// Three levels of four instances that scale their art's strokes by different primes, so the
    /// innermost square is drawn at 4^3 scales.
    fn nested_scales() -> Document {
        const SCALES: [[f64; 4]; 3] = [[2.0, 3.0, 5.0, 7.0], [11.0, 13.0, 17.0, 19.0], [23.0, 29.0, 31.0, 37.0]];
        nested(3, |level, i, n| n.scale_art_strokes(SCALES[level - 1][i]))
    }

    /// Instances that scale their art's strokes share a definition for each scale, and nested ones
    /// multiply their scales, so the innermost square is defined 4^3 times. Those definitions stop
    /// at the same limit.
    #[test]
    fn nested_definitions_of_scaled_strokes_stop_at_the_limit() {
        let doc = nested_scales();
        let (svg, warned) = export_within(MAX_SYMBOL_TEXT, &doc);
        assert_eq!(svg.matches("<rect").count(), 64);
        assert_eq!(svg.matches("<symbol ").count(), 1 + 4 + 16 + 64);
        assert!(!warned);

        let (svg, warned) = export_within(2_000, &doc);
        assert!(warned);
        let (squares, symbols) = (svg.matches("<rect").count(), svg.matches("<symbol ").count());
        assert!((1..64).contains(&squares) && symbols < 85, "{squares} squares, {symbols} symbols");
    }

    /// CSS classes and style entities hold the declarations of the copies outside their elements,
    /// and each scale of a stroke has its own. With a long dash list the declarations reach a limit
    /// that the elements stay well under.
    #[test]
    fn style_declarations_of_symbol_copies_count_toward_the_limit() {
        let mut doc = nested_scales();
        for item in &mut Arc::make_mut(&mut doc.symbols[0].art).appearance.items {
            if let AppearanceItem::Stroke(s) = item {
                s.dash = Some(Dash { pattern: [1.0, 2.0].repeat(500), ..Default::default() });
            }
        }
        // The length of each dash list in the file.
        let dashes = |svg: &str| -> Vec<usize> {
            svg.split("stroke-dasharray:").skip(1).map(|rest| rest.find([';', '"', '}']).unwrap_or(rest.len())).collect()
        };
        let limit = 100_000;
        for styling in [crate::Styling::InternalCss, crate::Styling::StyleEntities] {
            let opts = crate::ExportOptions { styling, ..Default::default() };
            let (whole, warned) = export_options_within(MAX_SYMBOL_TEXT, &doc, &opts);
            let lists = dashes(&whole.svg);
            assert_eq!((lists.len(), warned), (64, false), "{styling:?}");
            let listed: usize = lists.iter().sum();
            assert!(listed > 2 * limit && whole.svg.len() - listed < limit / 2, "{styling:?}: {listed} of {}", whole.svg.len());

            let (out, warned) = export_options_within(limit, &doc, &opts);
            assert!(warned, "{styling:?}");
            let kept = dashes(&out.svg).len();
            assert!((1..64).contains(&kept) && out.svg.len() < 2 * limit, "{styling:?}: {kept} lists, {} bytes", out.svg.len());
        }
    }

    /// Hidden objects write nothing, but copying them takes time: they count toward the limit. Of
    /// four instances whose art holds 3,000 hidden squares, the first is written and reaches a
    /// limit of 3,000 bytes.
    #[test]
    fn hidden_objects_in_symbol_art_count_toward_the_limit() {
        let mut doc = Document::new(300.0, 200.0);
        let shown = square(&mut doc);
        let mut hidden = square(&mut doc);
        hidden.visible = false;
        let hidden = Arc::new(hidden);
        let mut members = vec![hidden; 3_000];
        members.push(Arc::new(shown));
        let art = Node::group(doc.alloc_id(), members);
        add_symbol(&mut doc, "Mark", art);
        for i in 0..4 {
            add_instance(&mut doc, "Mark", Affine::translate((f64::from(i) * 30.0, 0.0)) * Affine::scale(2.0));
        }
        let (svg, warned) = export_within(MAX_SYMBOL_TEXT, &doc);
        assert_eq!((svg.matches("<rect").count(), warned), (4, false));
        let (svg, warned) = export_within(3_000, &doc);
        assert_eq!((svg.matches("<rect").count(), warned), (1, true));
    }

    /// A contour gradient is drawn as pixels at each instance's own size: those images count toward
    /// the limit, in the file or next to it. The first of four instances reaches a limit that the
    /// text of all four stays under.
    #[test]
    fn images_made_for_symbol_copies_count_toward_the_limit() {
        use vectorcraft_color::{ContourDirection, ContourGradient, Gradient, GradientKind, GradientPaint, GradientStop};

        let mut doc = Document::new(1000.0, 300.0);
        doc.raster_effects_ppi = 300.0;
        let gradient = Gradient::new(GradientKind::Contour, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)]);
        let contour = Some(ContourGradient { direction: ContourDirection::Inward, distance: 50.0 });
        let paint = Paint::Gradient(Box::new(GradientPaint { contour, ..GradientPaint::new(gradient) }));
        let art = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(paint, Paint::None, 0.0));
        add_symbol(&mut doc, "Mark", art);
        for i in 0..4 {
            add_instance(&mut doc, "Mark", Affine::translate((f64::from(i) * 240.0, 0.0)) * Affine::scale(20.0 + f64::from(i)));
        }
        let limit = 1_500;
        let hrefs =
            |svg: &str| -> Vec<usize> { svg.split("href=\"data:").skip(1).map(|rest| rest.split('"').next().unwrap_or_default().len()).collect() };
        let (whole, warned) = export_images_within(MAX_SYMBOL_TEXT, &doc, crate::ImageMode::Embed);
        let images = hrefs(&whole.svg);
        assert_eq!((images.len(), warned), (4, false));
        assert!(images[0] > limit, "one image is past the limit: {images:?}");
        let (out, warned) = export_images_within(limit, &doc, crate::ImageMode::Embed);
        assert_eq!((hrefs(&out.svg).len(), warned), (1, true));

        let (whole, warned) = export_images_within(MAX_SYMBOL_TEXT, &doc, crate::ImageMode::Link);
        assert_eq!((whole.linked.len(), warned), (4, false));
        assert!(whole.linked[0].bytes.len() > limit, "one file is past the limit");
        let (out, warned) = export_images_within(limit, &doc, crate::ImageMode::Link);
        assert_eq!((out.linked.len(), warned), (1, true));
    }

    /// A `size` × `size` pixel PNG in shades of gray that compress badly.
    fn gray_noise(size: u32) -> vectorcraft_doc::ImageBlob {
        let mut seed = 1_u32;
        let image = image::GrayImage::from_fn(size, size, |_, _| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            image::Luma([(seed >> 24) as u8])
        });
        // Through the image crate, so a gray image stays gray (colorizing reads gray images only).
        let mut png = vec![];
        image::DynamicImage::ImageLuma8(image).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        vectorcraft_doc::ImageBlob::png(png)
    }

    fn image_object(key: &str, size: u32) -> vectorcraft_doc::ImageObject {
        let placement = Default::default();
        vectorcraft_doc::ImageObject { key: key.into(), width: size, height: size, xf: Affine::IDENTITY, link: None, placement, pixels: None }
    }

    /// SVG Tiny has no symbols and holds a colorized image in its color, so each color in copied art
    /// is an image of its own. The first of four reaches a limit that the text of all four stays
    /// under, in the file or next to it.
    #[test]
    fn colorized_images_in_symbol_copies_count_toward_the_limit() {
        let mut doc = Document::new(300.0, 200.0);
        doc.images.insert("noise".into(), gray_noise(64));
        for i in 0..4_u8 {
            let mut art = Node::new(doc.alloc_id(), NodeKind::Image(Box::new(image_object("noise", 64))));
            art.extras_mut().colorize = Some(Box::new(Paint::solid(Color::rgb8(60 * i, 0, 200))));
            let name = format!("Mark {i}");
            add_symbol(&mut doc, &name, art);
            add_instance(&mut doc, &name, Affine::translate((f64::from(i) * 70.0, 0.0)));
        }
        let limit = 3_000;
        for images in [crate::ImageMode::Embed, crate::ImageMode::Link] {
            let opts = crate::ExportOptions { profile: crate::Profile::Tiny12, images, ..Default::default() };
            let drawn = |out: &crate::Output| out.svg.matches("<image").count();
            let (whole, warned) = export_options_within(MAX_SYMBOL_TEXT, &doc, &opts);
            assert_eq!((drawn(&whole), warned), (4, false), "{images:?}");
            if images == crate::ImageMode::Link {
                assert!(whole.svg.len() < limit, "the text stays under the limit: {}", whole.svg.len());
                assert_eq!(whole.linked.len(), 4);
                assert!(whole.linked[0].bytes.len() > limit, "one file is past the limit");
            }
            let (out, warned) = export_options_within(limit, &doc, &opts);
            assert_eq!((drawn(&out), warned), (1, true), "{images:?}");
        }
    }

    /// A symbol that holds the pieces of a bent image has a definition for each size on the page.
    /// The first of four sizes reaches the limit. The others share the definition at the symbol's own
    /// size, so no instance is left out.
    #[test]
    fn definitions_of_bent_images_for_a_size_of_their_own_stop_at_the_limit() {
        let mut doc = Document::new(300.0, 200.0);
        doc.images.insert("noise".into(), gray_noise(8));
        let im = image_object("noise", 8);
        let photo = Node::new(doc.alloc_id(), NodeKind::Image(Box::new(im.clone())));
        let art = vectorcraft_doc::live::mesh_warp_image(&photo, &im, &|p| p, 4, false, false);
        add_symbol(&mut doc, "Mark", art);
        for i in 0..4 {
            add_instance(&mut doc, "Mark", Affine::translate((f64::from(i) * 60.0, 0.0)) * Affine::scale(2.0 + f64::from(i)));
        }
        add_instance(&mut doc, "Mark", Affine::translate((0.0, 100.0)));
        let drawn = |svg: &str| (svg.matches("<symbol ").count(), svg.matches("xlink:href=\"#Mark").count());
        let opts = crate::ExportOptions::default();
        for (limit, symbols) in [(MAX_SYMBOL_TEXT, 5), (1, 2)] {
            let (out, warned) = export_options_within(limit, &doc, &opts);
            assert_eq!((drawn(&out.svg), warned), ((symbols, 5), false), "{limit}: {}", out.svg);
            let shared = out.warnings.iter().any(|w| w.contains("share a definition at another size"));
            assert_eq!(shared, symbols < 5, "{limit}: {:?}", out.warnings);
        }
    }

    /// Instances that scale the strokes of the art have definitions of their own, also at the
    /// symbol's own size. Past the limit they share the one the first of them wrote, and the export
    /// warns of faint lines. One with another stroke scale has none and is left out.
    #[test]
    fn bent_images_with_scaled_strokes_share_a_definition_past_the_limit() {
        let mut doc = Document::new(300.0, 200.0);
        doc.images.insert("noise".into(), gray_noise(8));
        let im = image_object("noise", 8);
        let photo = Node::new(doc.alloc_id(), NodeKind::Image(Box::new(im.clone())));
        let art = vectorcraft_doc::live::mesh_warp_image(&photo, &im, &|p| p, 4, false, false);
        add_symbol(&mut doc, "Mark", art);
        for (x, size, strokes) in [(0.0, 2.0, 2.0), (60.0, 3.0, 2.0), (120.0, 1.0, 2.0), (180.0, 2.0, 3.0)] {
            let mut n = placed(doc.alloc_id(), "Mark", Affine::translate((x, 0.0)) * Affine::scale(size));
            n.scale_art_strokes(strokes);
            doc.insert(Some(doc.layers[0].id), usize::MAX, n).unwrap();
        }
        let drawn = |svg: &str| (svg.matches("<symbol ").count(), svg.matches("xlink:href=\"#Mark").count());
        let opts = crate::ExportOptions::default();
        for (limit, expected) in [(MAX_SYMBOL_TEXT, (4, 4)), (1, (1, 3))] {
            let (out, warned) = export_options_within(limit, &doc, &opts);
            assert_eq!((drawn(&out.svg), warned), (expected, limit == 1), "{limit}: {}", out.svg);
            let shared = out.warnings.iter().any(|w| w.contains("share a definition at another size"));
            assert_eq!(shared, limit == 1, "{limit}: {:?}", out.warnings);
        }
    }

    /// A knockout shape uses the definitions its element was written with, so they count once: here
    /// one with nearly all the text of a copy. A limit of one and a half times that definition holds
    /// a copy in a knockout group and one after it.
    #[test]
    fn a_definition_in_a_copy_counts_once_with_a_knockout_shape() {
        let mut doc = Document::new(300.0, 200.0);
        let mut squares = vec![];
        for _ in 0..60 {
            squares.push(Arc::new(square(&mut doc)));
        }
        let art = Node::group(doc.alloc_id(), squares);
        add_symbol(&mut doc, "Big", art);
        // At twice its size, the stroked parent can't share a definition, while the art in it is
        // back at its own size.
        let members = vec![Arc::new(square(&mut doc)), Arc::new(placed(doc.alloc_id(), "Big", Affine::scale(0.5)))];
        let art = Node::group(doc.alloc_id(), members);
        add_symbol(&mut doc, "Parent", art);
        let below = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
        let below = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), below);
        let top = placed(doc.alloc_id(), "Parent", Affine::translate((10.0, 10.0)) * Affine::scale(2.0));
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(below), Arc::new(top)]);
        group.knockout = vectorcraft_doc::Knockout::On;
        doc.insert(Some(doc.layers[0].id), usize::MAX, group).unwrap();
        add_instance(&mut doc, "Parent", Affine::translate((200.0, 100.0)) * Affine::scale(2.0));

        let (svg, warned) = export_within(MAX_SYMBOL_TEXT, &doc);
        // The definition, used by the element, its shape and the copy after the group.
        assert_eq!((svg.matches("<symbol ").count(), svg.matches("xlink:href=\"#Big\"").count(), warned), (1, 3, false), "{svg}");
        let from = svg.find("<symbol ").expect("a definition");
        let definition = svg[from..].find("</symbol>").expect("its end");
        assert!(definition > 3_000, "{definition}");
        assert!(!export_within(definition * 3 / 2, &doc).1);
        assert!(export_within(definition, &doc).1);
    }

    /// The objects of a copy nested in another add to the text of the outer one: here 3,000 hidden
    /// squares and the text of 40 squares, which together reach a limit that neither reaches.
    #[test]
    fn objects_of_a_nested_copy_add_to_the_text_around_it() {
        let mut doc = Document::new(300.0, 200.0);
        let shown = square(&mut doc);
        let mut hidden = square(&mut doc);
        hidden.visible = false;
        let hidden = Arc::new(hidden);
        let mut members = vec![hidden; 3_000];
        members.push(Arc::new(shown));
        let art = Node::group(doc.alloc_id(), members);
        add_symbol(&mut doc, "Child", art);
        let mut members = vec![Arc::new(placed(doc.alloc_id(), "Child", Affine::scale(2.0)))];
        for _ in 0..40 {
            members.push(Arc::new(square(&mut doc)));
        }
        let art = Node::group(doc.alloc_id(), members);
        add_symbol(&mut doc, "Parent", art);
        add_instance(&mut doc, "Parent", Affine::scale(2.0));
        let alone = export_within(MAX_SYMBOL_TEXT, &doc).0;
        assert_eq!(alone.matches("<rect").count(), 41);
        let mark = square(&mut doc);
        add_symbol(&mut doc, "Mark", mark);
        add_instance(&mut doc, "Mark", Affine::translate((200.0, 100.0)) * Affine::scale(2.0));
        let (svg, warned) = export_within(3_000 + alone.len() / 2, &doc);
        assert_eq!((svg.matches("<rect").count(), warned), (41, true), "{}", alone.len());
    }

    /// An instance written in a knockout group is written in its knockout shape too, also when it
    /// reached the limit itself. One left out of the group is left out of both. Two instances that
    /// are the group's own elements and two in one translucent group behave the same.
    #[test]
    fn a_knockout_shape_holds_the_copies_its_element_holds() {
        for grouped in [false, true] {
            let mut doc = Document::new(300.0, 200.0);
            let art = square(&mut doc);
            add_symbol(&mut doc, "Mark", art);
            let below = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
            let below = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), below);
            let mut tops = vec![];
            for x in [10.0, 60.0] {
                tops.push(Arc::new(placed(doc.alloc_id(), "Mark", Affine::translate((x, 10.0)) * Affine::scale(2.0))));
            }
            if grouped {
                let mut top = Node::group(doc.alloc_id(), tops);
                (top.opacity, top.knockout) = (0.5, vectorcraft_doc::Knockout::Off);
                tops = vec![Arc::new(top)];
            }
            tops.insert(0, Arc::new(below));
            let mut group = Node::group(doc.alloc_id(), tops);
            group.knockout = vectorcraft_doc::Knockout::On;
            doc.insert(Some(doc.layers[0].id), usize::MAX, group).unwrap();
            let strokes = |svg: &str| svg.matches("stroke=\"").count();
            let (svg, warned) = export_within(MAX_SYMBOL_TEXT, &doc);
            assert_eq!((strokes(&svg), warned), (4, false), "grouped: {grouped}, {svg}");
            let (svg, warned) = export_within(1, &doc);
            assert_eq!((strokes(&svg), warned), (2, true), "grouped: {grouped}, {svg}");

            // The text of a shape counts: the first copy reaches a limit nearly twice as high as
            // without knockout.
            let enough = |doc: &Document| (1..5_000).find(|limit| !export_within(*limit, doc).1).expect("a limit that holds both copies");
            let knockout = enough(&doc);
            let id = doc.layers[0].children().expect("a layer has children")[0].id;
            doc.node_mut(id).expect("the group").knockout = vectorcraft_doc::Knockout::Off;
            let plain = enough(&doc);
            assert!(knockout * 2 > plain * 3, "grouped: {grouped}, {knockout} with knockout, {plain} without");
        }
    }

    /// In a live SVG filter, art with a clear contour gradient has a definition of its own, so the
    /// knockout shape of an instance there, which the filter doesn't run on, writes another. That
    /// one holds the same copies, whose text counts, and uses the masks of the first: those of its
    /// knockout group and its masked object aren't written again.
    #[test]
    fn a_definition_written_for_a_knockout_shape_holds_the_copies_of_the_first() {
        use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};

        let mut doc = Document::new(300.0, 200.0);
        let art = square(&mut doc);
        add_symbol(&mut doc, "Square", art);
        let knockout = |doc: &mut Document, top: Node| {
            let below = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
            let below = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), below);
            let mut group = Node::group(doc.alloc_id(), vec![Arc::new(below), Arc::new(top)]);
            group.knockout = vectorcraft_doc::Knockout::On;
            group
        };
        let clear = |at, color| GradientStop { opacity: 0.0, ..GradientStop::new(at, color) };
        let gradient = Gradient::new(GradientKind::Contour, vec![clear(0.0, Color::BLACK), clear(1.0, Color::WHITE)]);
        let paint = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
        let contour = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), Appearance::basic(paint, Paint::None, 0.0));
        let copy = |doc: &mut Document| placed(doc.alloc_id(), "Square", Affine::translate((10.0, 10.0)) * Affine::scale(2.0));
        let top = copy(&mut doc);
        let inner = knockout(&mut doc, top);
        let mask = OpacityMask::new(copy(&mut doc), true);
        let fill = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let masked = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)), fill).with_mask(Some(Box::new(mask)));
        let art = Node::group(doc.alloc_id(), vec![Arc::new(contour), Arc::new(inner), Arc::new(masked)]);
        add_symbol(&mut doc, "Mark", art);
        let mark = placed(doc.alloc_id(), "Mark", Affine::IDENTITY);
        let mut group = knockout(&mut doc, mark);
        let xml = r##"<filter id="f" filterUnits="objectBoundingBox" primitiveUnits="objectBoundingBox" x="0" y="0" width="1" height="1"><feFlood flood-color="#ff0000" x="0" y="0" width="1" height="1"/></filter>"##;
        let filter = vectorcraft_doc::Effect { id: "svg.filter".into(), params: serde_json::json!({ "xml": xml }), visible: true };
        group.appearance.effects.push(filter);
        let id = group.id;
        doc.insert(Some(doc.layers[0].id), usize::MAX, group).unwrap();
        // A copy after the group, which is left out unless the limit holds all of the group's.
        add_instance(&mut doc, "Square", Affine::translate((200.0, 100.0)) * Affine::scale(2.0));

        let drawn = |svg: &str| (svg.matches("<symbol ").count(), svg.matches("stroke=\"").count());
        let enough = |doc: &Document| (1..5_000).find(|limit| !export_within(*limit, doc).1).expect("a limit that holds every copy");
        // The first definition writes the square in its knockout group, in that group's shape and in
        // the mask, the second one only in its group.
        let (svg, warned) = export_within(MAX_SYMBOL_TEXT, &doc);
        assert_eq!((drawn(&svg), warned), ((2, 3 + 1 + 1), false), "{svg}");
        // The square in the group reaches the limit: the mask and the copy after it lose theirs.
        let (svg, warned) = export_within(1, &doc);
        assert_eq!((drawn(&svg), warned), ((2, 2 + 1), true), "{svg}");
        let filtered = enough(&doc);

        // Without the filter, the element and its shape share one definition.
        doc.node_mut(id).expect("the group").appearance.effects.clear();
        let (svg, warned) = export_within(MAX_SYMBOL_TEXT, &doc);
        assert_eq!((drawn(&svg), warned), ((1, 3 + 1), false), "{svg}");
        let shared = enough(&doc);
        assert!(filtered * 6 > shared * 7, "{filtered} with two definitions, {shared} with one");
    }

    /// A knockout shape uses the CSS class or style entity of its element, so the declarations count
    /// once while the elements that use them count twice.
    #[test]
    fn style_declarations_shared_with_a_knockout_shape_count_once() {
        let mut doc = Document::new(300.0, 200.0);
        let mut art = square(&mut doc);
        for item in &mut art.appearance.items {
            if let AppearanceItem::Stroke(s) = item {
                s.dash = Some(Dash { pattern: [1.0, 2.0].repeat(500), ..Default::default() });
            }
        }
        add_symbol(&mut doc, "Mark", art);
        let below = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
        let below = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), below);
        let top = placed(doc.alloc_id(), "Mark", Affine::translate((10.0, 10.0)) * Affine::scale(2.0));
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(below), Arc::new(top)]);
        group.knockout = vectorcraft_doc::Knockout::On;
        doc.insert(Some(doc.layers[0].id), usize::MAX, group).unwrap();
        // A copy after the group, which is left out once those of the group reach the limit.
        add_instance(&mut doc, "Mark", Affine::translate((200.0, 100.0)) * Affine::scale(2.0));

        // The dash list alone is this long.
        let list = "1 2 ".repeat(500).len() - 1;
        for styling in [crate::Styling::InternalCss, crate::Styling::StyleEntities] {
            let opts = crate::ExportOptions { styling, ..Default::default() };
            assert!(export_options_within(list, &doc, &opts).1, "{styling:?}");
            let (out, warned) = export_options_within(list * 3 / 2, &doc, &opts);
            assert!(!warned && out.svg.matches("stroke-dasharray:").count() == 1, "{styling:?}: {}", out.svg);
        }
    }

    /// The placed art of scaled instances of a symbol with 9-slice guides counts toward the same
    /// limit. The first of four reaches it and is the only one drawn.
    #[test]
    fn nine_slice_copies_stop_at_the_limit() {
        let mut doc = Document::new(300.0, 200.0);
        let art = square(&mut doc);
        let art = Node::group(doc.alloc_id(), vec![Arc::new(art)]);
        add_symbol(&mut doc, "Panel", art);
        doc.set_symbol_nine_slice("Panel", Some(vectorcraft_doc::SymbolNineSlice::default()));
        for i in 0..4 {
            add_instance(&mut doc, "Panel", Affine::translate((f64::from(i) * 30.0, 0.0)) * Affine::scale(2.0));
        }
        // The guides cut the square's edges, so it is written as a polygon.
        let drawn = |svg: &str| (svg.matches("<polygon ").count(), svg.matches("stroke=\"").count(), svg.matches("<symbol ").count());
        for (limit, copies) in [(MAX_SYMBOL_TEXT, 4), (1, 1)] {
            let (svg, warned) = export_within(limit, &doc);
            assert_eq!((drawn(&svg), warned), ((copies, copies, 0), copies < 4), "{limit}: {svg}");
        }
    }
}

/// Tests for stroke placement and fallback reporting.
#[cfg(test)]
mod stroke_placement_tests {
    use super::*;

    #[test]
    fn svg_reports_baked_fallbacks_in_emitted_compound_geometry() {
        check_compound_warnings(false, &[(true, false, true), (false, false, false), (true, true, false)]);
    }

    #[test]
    fn svg_reports_baked_fallbacks_in_compound_clips() {
        // A compound used as a clip takes every member's geometry, including hidden members.
        check_compound_warnings(true, &[(true, false, true), (false, false, true), (true, true, false)]);
    }

    fn check_compound_warnings(as_clip: bool, cases: &[(bool, bool, bool)]) {
        use std::sync::Arc;

        use craft_geom::shapes;
        use vectorcraft_doc::Appearance;

        for &(visible, empty, warns) in cases {
            let mut doc = Document::new(100.0, 100.0);
            let rect = shapes::rectangle(Rect::new(10.0, 10.0, 40.0, 40.0));
            let mut affected = Node::path(doc.alloc_id(), if empty { PathData::default() } else { rect.clone() }, Appearance::default());
            affected.visible = visible;
            affected.extras_mut().baked_stroke_lobes = true;
            let control = Node::path(doc.alloc_id(), rect.clone(), Appearance::default());
            let mut compound =
                Node::new(doc.alloc_id(), NodeKind::Compound { children: vec![Arc::new(affected), Arc::new(control)], rule: FillRule::NonZero });
            let art = if as_clip {
                let content = Node::path(doc.alloc_id(), rect, Appearance::default_art());
                Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(compound), Arc::new(content)], clip: true })
            } else {
                compound.appearance = Appearance::default_art().into();
                compound
            };
            doc.insert(Some(doc.layers[0].id), 0, art).unwrap();
            let (svg, warnings) = crate::export_with_report(&doc, &crate::ExportOptions::default());
            assert!(svg.contains("<path "), "compound geometry is written");
            assert_eq!(
                warnings.iter().filter(|w| *w == stroke::STROKE_OUTLINE_LOBES).count(),
                usize::from(warns),
                "clip={as_clip}, visible={visible}, empty={empty}"
            );
        }
    }

    #[test]
    fn nearly_flat_symbol_placement_keeps_the_native_stroke() {
        use std::sync::Arc;
        use vectorcraft_color::Color;
        use vectorcraft_doc::{Appearance, Symbol};
        use vectorcraft_effects::stroke::with_trim_inner_lobes;

        let mut doc = Document::new(400.0, 400.0);
        let arc = BezPath::from_svg("M30 0 C30 16.57 16.57 30 0 30 C-16.57 30 -30 16.57 -30 0 C-30 -16.57 -16.57 -30 0 -30").unwrap();
        let ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 150.0);
        let art = Node::path(doc.alloc_id(), PathData::from_bezpath(&arc), ap);
        doc.symbols.push(Symbol { dynamic: false, name: "Arc".into(), art: Arc::new(art) });
        let shift = Affine::translate((200.0, 200.0));
        let flat = shift * Affine::scale_non_uniform(1e-13, 1.0);
        let opts = crate::ExportOptions::default();
        for (xf, trim, native, fallback) in [(flat, true, true, true), (flat, false, true, false), (shift, true, false, false)] {
            let mut doc = doc.clone();
            let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Arc".into(), xf });
            doc.insert(Some(doc.layers[0].id), 0, instance).unwrap();
            let out = with_trim_inner_lobes(trim, || crate::export_full(&doc, &opts, None));
            assert_eq!(out.svg.contains("stroke-width=\"150\""), native);
            assert_eq!(out.warnings.iter().any(|w| w.contains("nearly flat")), fallback, "{:?}", out.warnings);
        }
    }

    #[test]
    fn stretched_inline_placed_documents_are_written_in_place() {
        use craft_geom::Point;
        use std::sync::Arc;
        use vectorcraft_doc::{Appearance, CharStyle, ImageBlob, InlineArt, LinkInfo, PlacedDocument, Symbol, TextObject, TextRun};

        fn load(_: &PlacedDocument, bytes: &[u8]) -> Option<(Document, Node, Rect)> {
            let mut doc = Document::new(300.0, 300.0);
            let arc = BezPath::from_svg(std::str::from_utf8(bytes).ok()?).ok()?;
            let ap = Appearance::basic(Paint::None, Paint::solid(vectorcraft_color::Color::BLACK), 150.0);
            let art = Node::path(doc.alloc_id(), PathData::from_bezpath(&arc), ap);
            Some((doc, art, Rect::new(0.0, 0.0, 300.0, 300.0)))
        }
        vectorcraft_doc::placed_document::set_loader(load);
        let mut doc = Document::new(600.0, 400.0);
        let key = "inline-placed-arc";
        doc.images.insert(
            key.into(),
            ImageBlob::new("application/json", b"M270 150 C270 216 216 270 150 270 C84 270 30 216 30 150 C30 84 84 30 150 30".to_vec()),
        );
        let placed = PlacedDocument {
            link: LinkInfo::new("synthetic.vectorcraft"),
            key: key.into(),
            bounding: false,
            page_box: Default::default(),
            width: 300.0,
            height: 300.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        let art = Node::new(doc.alloc_id(), NodeKind::PlacedDocument(Box::new(placed)));
        doc.symbols.push(Symbol { dynamic: false, name: "File".into(), art: Arc::new(art) });
        let style = CharStyle { size: 300.0, ..Default::default() };
        let mut t = TextObject::point(Point::ZERO, "", style.clone());
        t.runs = vec![TextRun::inline(InlineArt::new("File"), style)];
        let text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
        doc.symbols.push(Symbol { dynamic: false, name: "Label".into(), art: Arc::new(text) });

        let svg_at = |xf, trim| {
            let mut doc = doc.clone();
            let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Label".into(), xf });
            doc.insert(Some(doc.layers[0].id), 0, instance).unwrap();
            let opts = crate::ExportOptions { outline_text: true, ..Default::default() };
            stroke::with_trim_inner_lobes(trim, || crate::export(&doc, &opts))
        };
        let shift = Affine::translate((180.0, 220.0));
        let stretch = shift * Affine::scale_non_uniform(1.0, 0.125);
        let off = svg_at(stretch, false);
        assert!(off.contains("xlink:href=\"#Label\"") && off.contains("stroke-width="), "{off}");
        let on = svg_at(stretch, true);
        assert!(!on.contains("xlink:href=\"#Label\"") && !on.contains("stroke-width="), "{on}");
        assert!(on.contains("<path "), "{on}");
        assert!(svg_at(shift, true).contains("xlink:href=\"#Label\""));
    }

    /// Repeated inline references visit each symbol's art once per placement mode.
    #[test]
    fn nested_stroke_scan_visits_shared_inline_art_once() {
        use craft_geom::Point;
        use std::sync::Arc;
        use vectorcraft_doc::{CharStyle, InlineArt, NodeId, Symbol, TextObject, TextRun};

        let depth = 6;
        let symbols: Vec<_> = (0..=depth)
            .map(|i| {
                let style = CharStyle::default();
                let mut text = TextObject::point(Point::ZERO, "", style.clone());
                if i < depth {
                    text.runs = vec![TextRun::inline(InlineArt::new(format!("Symbol {}", i + 1)), style); 4];
                }
                let art = Arc::new(Node::new(NodeId(i as u64 + 1), NodeKind::Text(Box::new(text))));
                Symbol { name: format!("Symbol {i}"), art, dynamic: false }
            })
            .collect();
        let find = |name: &str| symbols.iter().find(|s| s.name == name);
        stroke::with_trim_inner_lobes(true, || {
            NESTED_STROKE_VISITS.set(0);
            let nested = nested_strokes(&Document::new(100.0, 100.0), &find, &symbols[0].art);
            assert!(!nested.ordinary && !nested.inline);
            assert_eq!(NESTED_STROKE_VISITS.get(), symbols.len());
        });
    }
}
