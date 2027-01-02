use super::convert::{CLIP_NOT_CUT, aff, bezpath, blend, clip_shapes, drawn_ellipse, gradient_stops, made_up, rule, uncut, unique_name, without_ids};
use super::filter_budget::{Count, Outcomes, Past};
use super::layers::{Background, filter_names};
use super::note_kind::APPROXIMATED_FILTER;
use super::prepass::{Label, UNCLIPPED, link};
use super::{
    Affine, Appearance, AppearanceItem, Arc, BlendMode, Color, Dash, FillLayer, FillRule, Gradient, GradientGeom, GradientKind, GradientPaint,
    ImageBlob, ImageObject, Importer, Knockout, LineCap, LineJoin, Node, NodeId, NodeKind, Paint, PathData, PatternDef, Point, Rect, Reuse,
    StrokeLayer, Vec2, fnv1a, fx, shapes, text, uneven_stroke, vector_effect,
};
use crate::export::KnockoutMark;
use crate::{SvgError, chunks};
use craft_svg::tree::usvg;
use kurbo::BezPath;
use std::collections::{HashMap, HashSet};
use vectorcraft_color::GradientSpread;
use vectorcraft_doc::SymbolBoxes;
use vectorcraft_effects::svg_filter::MAX_OUTSET;

/// How many clip paths deep (`<clipPath clip-path>`) an object's clip is read.
const MAX_CLIP_NEST: usize = 16;

/// How many filters before the last one of an object cut what they paint at their regions. Each cut nests
/// the art two groups deeper, and a document holds [`vectorcraft_doc::MAX_DEPTH`] levels.
const MAX_STEP_CUTS: usize = 4;

/// The warning for images whose pixels can't be read ([`Importer::with_pixels_checked`]).
const UNREADABLE_PIXELS: &str = "images can't be shown: their pixels can't be read, and the files may be damaged";

/// The warning for images that the renderer draws at no size ([`Importer::past_decode_limit`]).
const TOO_LARGE_TO_DRAW: &str = "images can't be shown: they are too large to draw";

/// Points per inch.
pub(crate) const PT_PER_IN: f64 = 72.0;

/// CSS pixels per inch.
pub(super) const CSS_PX_PER_IN: f64 = 96.0;

/// A `<symbol>` made a symbol: its name, its art with no object ids (what each `<use>` has to show
/// to be an instance of it), the instance transforms the art can stand for and whether the filters of its
/// objects fitted ([`super::filter_budget`]).
pub(super) struct SymbolMade {
    name: String,
    art: Node,
    reuse: Reuse,
    filters: Outcomes,
}

/// The image key of a linked image of the file at `path` that shows `bytes` (the file's pixels or
/// a placeholder): the key of the bytes and the path's. Images of other files that show the same
/// pixels have keys of their own, and reading one file's pixels in changes that file's images only.
fn linked_key(bytes: &[u8], path: &str) -> String {
    format!("img-{:016x}-{}", fnv1a(bytes), vectorcraft_doc::links::hash_bytes(path.as_bytes()))
}

/// The bytes and MIME type of the raster image usvg got as `kind`; `None` for an SVG.
pub(super) fn raster(kind: &usvg::ImageKind) -> Option<(&Arc<Vec<u8>>, &'static str)> {
    match kind {
        usvg::ImageKind::JPEG(d) => Some((d, "image/jpeg")),
        usvg::ImageKind::PNG(d) => Some((d, "image/png")),
        usvg::ImageKind::GIF(d) => Some((d, "image/gif")),
        usvg::ImageKind::WEBP(d) => Some((d, "image/webp")),
        usvg::ImageKind::SVG(_) => None,
    }
}

/// The raster dimensions in the header, or the rounded dimensions from usvg.
fn image_pixel_size(bytes: &[u8], image: &usvg::Image) -> (u32, u32) {
    if let Some(size) = vectorcraft_doc::header_size(bytes) {
        return size;
    }
    let size = image.size();
    (size.width().round().max(1.0) as u32, size.height().round().max(1.0) as u32)
}

/// What a warning about the filter of group `g`, called `label`, names. usvg wraps a filtered element
/// in a group of its own: the element is named then.
fn filtered_label(g: &usvg::Group, label: &str) -> String {
    match g.children() {
        [usvg::Node::Group(_)] | [] => label.to_string(),
        [one] if made_up(g.id()) || g.id().is_empty() => {
            if one.id().is_empty() || made_up(one.id()) {
                "an object".to_string()
            } else {
                format!("'{}'", one.id())
            }
        }
        _ => label.to_string(),
    }
}

/// Does making the paints of `n` white ([`vectorcraft_doc::node::whiten`]) make all it draws white?
/// Images, patterns, symbols, type (it may have color glyphs) and effects other than shadows and
/// glows can keep their colors, so art with any effect counts as one that does. Some blend modes
/// make white art dark.
fn can_whiten(n: &Node) -> bool {
    let kind = match &n.kind {
        NodeKind::Group { children, .. } => children.iter().all(|c| can_whiten(c)),
        NodeKind::Path { .. } | NodeKind::Compound { .. } => true,
        _ => false,
    };
    kind && n.blend == BlendMode::Normal
        && n.appearance.effects.is_empty()
        && n.appearance.items.iter().all(|i| !matches!(i.paint(), Paint::Pattern { .. }))
}

/// Does an object in group `n`, or in the art of the symbol that `n` shows, have effects of its own? They can paint
/// past its visual box. The search stops at clip groups, which cut off what the objects in them paint.
fn holds_effects(n: &Node, symbols: &SymbolBoxes) -> bool {
    match &n.kind {
        NodeKind::Group { children, clip: false } => children.iter().any(|c| !c.appearance.effects.is_empty() || holds_effects(c, symbols)),
        NodeKind::SymbolInstance { symbol, .. } => symbols.has_effects(symbol),
        _ => false,
    }
}

/// Is `cp` one of the file's clip paths, rather than one that usvg made to cut art off at a viewport or at
/// the edges of an image? Their ids don't tell: usvg names copies of the file's clip paths like its own. It
/// measures only the file's. One of those without a size leaves nothing of the art it clips.
fn is_of_file(cp: &usvg::ClipPath) -> bool {
    let bounds = cp.root().bounding_box();
    bounds.width() > 0.0 || bounds.height() > 0.0
}

/// The region of a filter or a mask, in its user space.
pub(super) fn region_rect(region: usvg::NonZeroRect) -> Rect {
    Rect::new(region.left() as f64, region.top() as f64, region.right() as f64, region.bottom() as f64)
}

/// Does `painted` lie inside `region` (in the user space `ts` maps to the document)? True where `ts`
/// flattens the region.
fn fits_region(painted: Rect, region: usvg::NonZeroRect, ts: Affine) -> bool {
    let r = region_rect(region);
    let det = ts.determinant();
    if !det.is_finite() || det.abs() < 1e-12 {
        return true;
    }
    let to_user = ts.inverse();
    let eps = 1e-6 * (1.0 + r.width().max(r.height()));
    [(painted.x0, painted.y0), (painted.x1, painted.y0), (painted.x1, painted.y1), (painted.x0, painted.y1)].into_iter().all(|(x, y)| {
        let p = to_user * Point::new(x, y);
        p.x >= r.x0 - eps && p.x <= r.x1 + eps && p.y >= r.y0 - eps && p.y <= r.y1 + eps
    })
}

/// Does a filter of group `g`, whose user space `ts` maps to the document, move a copy of the art to where its
/// region shows it and an SVG Filters effect doesn't: more than [`MAX_OUTSET`] points past the art?
fn moves_past_reach(g: &usvg::Group, ts: Affine) -> bool {
    let b = g.stroke_bounding_box();
    let mut object = Rect::new(b.left().into(), b.top().into(), b.right().into(), b.bottom().into());
    for f in g.filters() {
        let Some(shown) = copies_shown(f, object) else { return false };
        let (from, to) = (ts.transform_rect_bbox(object), ts.transform_rect_bbox(shown));
        if [from.x0 - to.x0, from.y0 - to.y0, to.x1 - from.x1, to.y1 - from.y1].into_iter().any(|reach| reach > MAX_OUTSET) {
            return true;
        }
        object = shown;
    }
    false
}

/// Is the result of a primitive of kind `kind` clear, as its alpha is never above 0? `clear` tells it of an input.
fn clears(kind: &usvg::filter::Kind, clear: impl Fn(&usvg::filter::Input) -> bool) -> bool {
    use usvg::filter::{ColorMatrixKind, CompositeOperator, Kind, TransferFunction};
    // The most that values from 0 to 1 add up to, each times its factor, with `added`.
    let most = |factors: &[f32], added: f32| factors.iter().map(|f| f.max(0.0)).sum::<f32>() + added;
    match kind {
        Kind::ColorMatrix(c) => {
            let ColorMatrixKind::Matrix(m) = c.kind() else { return false };
            matches!(m.get(15..20), Some([factors @ .., added]) if most(factors, *added) <= 0.0)
        }
        Kind::ComponentTransfer(c) => match c.func_a() {
            TransferFunction::Identity => clear(c.input()),
            TransferFunction::Table(values) | TransferFunction::Discrete(values) => !values.is_empty() && values.iter().all(|v| *v <= 0.0),
            TransferFunction::Linear { slope, intercept } => most(&[*slope], *intercept) <= 0.0,
            // An alpha of 1 gives `amplitude + offset`. One of 0 gives `offset`, or no bound with an exponent below 0.
            TransferFunction::Gamma { amplitude, exponent, offset } => {
                amplitude + offset <= 0.0 && if *exponent > 0.0 { *offset <= 0.0 } else { *amplitude <= 0.0 }
            }
        },
        Kind::Composite(c) => match c.operator() {
            CompositeOperator::In => clear(c.input1()) || clear(c.input2()),
            CompositeOperator::Out => clear(c.input1()),
            CompositeOperator::Atop => clear(c.input2()),
            CompositeOperator::Over | CompositeOperator::Xor => clear(c.input1()) && clear(c.input2()),
            CompositeOperator::Arithmetic { k1, k2, k3, k4 } => most(&[k1, k2, k3], k4) <= 0.0,
        },
        Kind::Blend(b) => clear(b.input1()) && clear(b.input2()),
        Kind::Merge(m) => m.inputs().iter().all(clear),
        Kind::Flood(f) => f.opacity().get() == 0.0,
        Kind::Offset(o) => clear(o.input()),
        Kind::DropShadow(d) => clear(d.input()),
        Kind::GaussianBlur(b) => clear(b.input()),
        Kind::Morphology(m) => clear(m.input()),
        Kind::Tile(t) => clear(t.input()),
        _ => false,
    }
}

/// The box around the copies of `art` that an `feTile` paints in `area` when it repeats `cell`, the part of its input
/// that `art` is in. `None` when `area` shows none.
fn tiled(art: Rect, cell: Rect, area: Rect) -> Option<Rect> {
    if !art.overlaps(cell) {
        return None;
    }
    let art = art.intersect(cell);
    // From where to where the copies go along one axis, `step` apart.
    let span = |from: f64, to: f64, step: f64, start: f64, end: f64| {
        // usvg holds the sides in single precision. A copy that only touches the area isn't in it.
        let slack = (1e-6 * (1.0 + step + start.abs() + end.abs())).min(step / 4.0);
        if step <= 0.0 {
            return None;
        }
        let first = ((start + slack - to) / step).floor() + 1.0;
        let last = ((end - slack - from) / step).ceil() - 1.0;
        (first <= last).then(|| ((from + first * step).max(start), (to + last * step).min(end)))
    };
    let (x0, x1) = span(art.x0, art.x1, cell.width(), area.x0, area.x1)?;
    let (y0, y1) = span(art.y0, art.y1, cell.height(), area.y0, area.y1)?;
    Some(Rect::new(x0, y0, x1, y1))
}

/// The box around the copies of `object` in the result of filter `f`, in its user space, as its primitives move,
/// repeat and cut them. Blurs and other spreads of a copy, and paint that doesn't come from the object, don't count.
/// `None` when the result has no copy.
fn copies_shown(f: &usvg::filter::Filter, object: Rect) -> Option<Rect> {
    use usvg::filter::{CompositeOperator, Input, Kind};
    let region = region_rect(f.rect());
    let both = |a: Option<Rect>, b: Option<Rect>| a.zip(b).map(|(a, b)| a.union(b)).or(a).or(b);
    // The copies in each result, the area it is cut to and whether it is known to be clear.
    let mut results: HashMap<&str, (Option<Rect>, Rect, bool)> = HashMap::new();
    let mut last = Some(object);
    for p in f.primitives() {
        let side = region.intersect(region_rect(p.rect()));
        let cut = |b: Rect| b.overlaps(side).then(|| b.intersect(side));
        let read = |input: &Input| match input {
            Input::Reference(name) => results.get(name.as_str()).and_then(|(copies, ..)| *copies),
            _ => Some(object),
        };
        let area = |input: &Input| match input {
            Input::Reference(name) => results.get(name.as_str()).map_or(region, |(_, area, _)| *area),
            _ => region,
        };
        let clear = clears(p.kind(), |input| matches!(input, Input::Reference(name) if results.get(name.as_str()).is_some_and(|(.., clear)| *clear)));
        let moved = |input: &Input, dx: f32, dy: f32| read(input).and_then(|b| cut(b + Vec2::new(dx.into(), dy.into())));
        let made = match p.kind() {
            _ if clear => None,
            Kind::Offset(o) => moved(o.input(), o.dx(), o.dy()),
            Kind::DropShadow(d) if d.opacity().get() == 0.0 => read(d.input()),
            Kind::DropShadow(d) => both(read(d.input()), moved(d.input(), d.dx(), d.dy())),
            Kind::Composite(c) => match (read(c.input1()), read(c.input2())) {
                (Some(a), Some(b)) if c.operator() == CompositeOperator::In => a.overlaps(b).then(|| a.intersect(b)),
                (a, b) => both(a, b),
            },
            Kind::Blend(b) => both(read(b.input1()), read(b.input2())),
            Kind::DisplacementMap(d) => read(d.input1()),
            Kind::Merge(m) => m.inputs().iter().map(read).fold(None, both),
            Kind::ColorMatrix(c) => read(c.input()),
            Kind::ComponentTransfer(c) => read(c.input()),
            Kind::ConvolveMatrix(c) => read(c.input()),
            Kind::DiffuseLighting(l) => read(l.input()),
            Kind::SpecularLighting(l) => read(l.input()),
            Kind::GaussianBlur(b) => read(b.input()),
            Kind::Morphology(m) => read(m.input()),
            Kind::Tile(t) => read(t.input()).and_then(|art| tiled(art, area(t.input()), side)),
            Kind::Flood(_) | Kind::Image(_) | Kind::Turbulence(_) => None,
        };
        last = made.and_then(cut);
        // The renderer gives an offset of another result the area of that one, which an `feTile` then repeats.
        let held = match p.kind() {
            Kind::Offset(o) if matches!(o.input(), Input::Reference(_)) => area(o.input()),
            _ => side,
        };
        results.insert(p.result(), (last, held, clear));
    }
    last
}

/// Bounds for a check against a clip path or the region of a filter or mask. With `include_descendants`, the paint
/// of the objects in a group, or in the art of a symbol that `n` shows, grows by the reach of their own effects
/// before the effects of `n` apply to it.
fn region_painted_bounds(n: &Node, symbols: &SymbolBoxes, glow_grow: f64, include_descendants: bool) -> Option<Rect> {
    let bounds = match &n.kind {
        NodeKind::Group { clip: false, .. } if include_descendants => {
            let members = n.editing_children().iter().map(|c| (c.as_ref(), region_painted_bounds(c, symbols, glow_grow, true)));
            n.visual_of_measured_members(members, Some(symbols))
        }
        NodeKind::SymbolInstance { symbol, xf } if include_descendants && symbols.has_effects(symbol) => {
            let paint = || symbols.measure_art(symbol, |art| region_painted_bounds(art, symbols, glow_grow, true)).flatten();
            let painted = symbols.kept("SVG paint", symbol, paint).map(|art| xf.transform_rect_bbox(art));
            n.visual_bounds_with(symbols).map(|b| painted.map_or(b, |painted| b.union(painted)))
        }
        _ => n.visual_bounds_with(symbols),
    }?;
    Some(effects_painted_bounds(&n.appearance.effects, bounds, glow_grow))
}

/// What `effects` paint, in order, over art that paints inside `bounds`.
fn effects_painted_bounds(effects: &[vectorcraft_doc::Effect], bounds: Rect, glow_grow: f64) -> Rect {
    use vectorcraft_effects::RasterFx;
    // As for export filter regions, an Outer Glow grows by a quarter of a raster pixel first.
    let pad = |effect: &RasterFx, bounds| effect.outset(bounds) + if matches!(effect, RasterFx::OuterGlow { .. }) { glow_grow } else { 0.0 };
    vectorcraft_effects::raster_effects(effects).iter().fold(bounds, |painted, effect| match effect {
        RasterFx::DropShadow { opacity, .. } | RasterFx::OuterGlow { opacity, .. } if *opacity == 0.0 => painted,
        RasterFx::DropShadow { dx, dy, blur, .. } => {
            let reach = 1.5 * blur;
            painted.union((painted + Vec2::new(*dx, *dy)).inflate(reach, reach))
        }
        _ => {
            let reach = pad(effect, painted);
            painted.inflate(reach, reach)
        }
    })
}

impl Importer {
    pub(super) fn warn(&mut self, s: String) {
        if !self.warnings.contains(&s) {
            self.warnings.push(s);
        }
    }

    /// Warn of what the images and the files of the SVG leave out, and of its `unread` colors.
    pub(super) fn note_files(&mut self, unread: super::colors::Unread) {
        if self.files.nested_text() {
            self.warn("text inside an SVG image isn't imported".into());
        }
        for note in self.files.left_out().into_iter().chain(self.files.unread_colors(unread)) {
            self.warn(note);
        }
    }

    /// The one node of `art` when it only wraps art: an id-less group that leaves it as it is (but
    /// for a transform) and isn't a text.
    pub(super) fn wrapper<'g>(&self, art: &'g [usvg::Node]) -> Option<&'g usvg::Group> {
        match art {
            [usvg::Node::Group(w)] if w.id().is_empty() && self.is_plain(w) && self.text_slot(w).is_none() => Some(w),
            _ => None,
        }
    }

    /// The layers in the groups that only wrap `art` ([`Self::wrapper`]), by `are_layers`, with the
    /// transform on them: `base` and that of each group. `art` and `base` when there are none, or
    /// when one of the groups keeps its art from blending with the `background` below it: layers
    /// can't be isolated together, so that group stays.
    pub(super) fn unwrapped<'g>(
        &mut self,
        art: &'g [usvg::Node],
        base: Affine,
        background: Option<Background>,
        are_layers: impl Fn(&Self, &[usvg::Node]) -> bool,
    ) -> (&'g [usvg::Node], Affine) {
        let (mut inner, mut ts) = (art, base);
        while !are_layers(self, inner) {
            let Some(g) = self.wrapper(inner) else { return (art, base) };
            if background.is_some_and(|b| !b.root.is_some_and(|root| std::ptr::eq(root, g))) && self.limits_blending(g) {
                return (art, base);
            }
            ts *= aff(g.transform());
            inner = g.children();
        }
        (inner, ts)
    }

    /// The mark our export left on `g` ([`crate::export::KNOCKOUT`]): by its id, or in a symbol by
    /// that of the mask that stands for it ([`super::prepass::prepass`]).
    fn knockout_mark(&self, g: &usvg::Group) -> Option<KnockoutMark> {
        self.knockouts.get(g.id()).or_else(|| self.knockouts.get(self.mask(g)?.id())).copied()
    }

    /// Whether `g` is a knockout group our export marked.
    pub(super) fn knocks_out(&self, g: &usvg::Group) -> bool {
        matches!(self.knockout_mark(g), Some(KnockoutMark::Group { .. }))
    }

    /// Whether our export marked `g` as a neutral group whose members are elements of the knockout
    /// group around it.
    fn passes_knockout_through(&self, g: &usvg::Group) -> bool {
        self.knockout_mark(g) == Some(KnockoutMark::Neutral)
    }

    /// Whether the members of `g` are elements of a knockout group: `g` itself, or the one around it.
    fn holds_elements(&self, g: &usvg::Group) -> bool {
        self.knocks_out(g) || self.passes_knockout_through(g)
    }

    /// Whether `g`, which has no name, stays a group around its one object: with `data-*` or event
    /// attributes of its own, as a knockout group or one that its members knock out through, or when it
    /// is hidden and so is the object (`holds_hidden`), each by itself. An `<a>` is no group: export
    /// hides it with the object it is around, which takes its link.
    fn stays_a_group(&self, g: &usvg::Group, holds_hidden: bool) -> bool {
        let id = g.id();
        let both_hidden = holds_hidden && self.hidden.contains(id) && !self.links.contains_key(id);
        self.data.contains_key(id) || self.events.contains_key(id) || self.holds_elements(g) || both_hidden
    }

    /// The own setting to isolate blending that our export recorded on `g`, a part of a knockout
    /// group, which export can isolate in the file without that setting.
    fn marked_isolation(&self, g: &usvg::Group) -> Option<bool> {
        match self.knockout_mark(g)? {
            KnockoutMark::Group { isolate } => Some(isolate),
            KnockoutMark::Clip | KnockoutMark::Neutral => Some(false),
            KnockoutMark::Element => None,
        }
    }

    /// Whether `g` is set to isolate blending: by its `isolation` property, unless export wrote that
    /// only because the group knocks out ([`Self::marked_isolation`]).
    pub(super) fn is_set_to_isolate(&self, g: &usvg::Group) -> bool {
        self.marked_isolation(g).unwrap_or_else(|| g.isolate())
    }

    /// The opacity mask of `g` ([`Self::opacity_mask`]), unless its mask only stands for a mark.
    fn mask_of(&mut self, g: &usvg::Group, ts: Affine, label: &str) -> Option<Box<vectorcraft_doc::OpacityMask>> {
        let mask = self.mask(g).filter(|m| !self.knockouts.contains_key(m.id()))?;
        self.opacity_mask(mask, ts, label)
    }

    /// The knockout setting of the container that holds what [`Self::children`] makes of `g`.
    pub(super) fn knockout_of(&self, g: &usvg::Group) -> Knockout {
        if self.knocks_out(g) { Knockout::On } else { Knockout::Neutral }
    }

    /// Whether export wrote `g` only to draw the elements in it as a knockout group does: through a
    /// mask marked `knockout` ([`crate::export::MASK_FLAGS`]), or isolated from those below.
    fn wraps_elements(&self, g: &usvg::Group) -> bool {
        self.knockout_mark(g) == Some(KnockoutMark::Element) || self.mask(g).and_then(|m| self.mask_flags.get(m.id())).is_some_and(|f| f.knockout)
    }

    /// The children of `g`, in order. In a knockout group ([`Self::holds_elements`]), those of the
    /// groups around its elements ([`Self::wraps_elements`]) take their place, each with the blend
    /// mode that its group has instead of it (Normal for none): such a group holds one element.
    /// A layer with a synthetic empty clip has no members to convert.
    fn members<'g>(&self, g: &'g usvg::Group) -> Vec<(&'g usvg::Node, BlendMode)> {
        if g.clip_path().is_some_and(|cp| self.is_empty_layer_clip(cp)) {
            return vec![];
        }
        if !self.holds_elements(g) {
            return g.children().iter().map(|c| (c, BlendMode::Normal)).collect();
        }
        let mut out = vec![];
        let mut open: Vec<(&usvg::Node, BlendMode)> = g.children().iter().rev().map(|c| (c, BlendMode::Normal)).collect();
        while let Some((n, outer)) = open.pop() {
            match n {
                usvg::Node::Group(w) if self.wraps_elements(w) => {
                    let own = blend(w.blend_mode());
                    let mode = if own == BlendMode::Normal { outer } else { own };
                    open.extend(w.children().iter().rev().map(|c| (c, mode)));
                }
                _ => out.push((n, outer)),
            }
        }
        out
    }

    /// The objects the children of `g` make ([`Self::members`]). When `g` is a knockout group
    /// ([`Self::knocks_out`]), the caller gives the container it puts them in the group's setting
    /// ([`Self::knockout_of`]).
    pub(super) fn children(&mut self, g: &usvg::Group, acc: Affine) -> Vec<Arc<Node>> {
        if self.error.is_some() {
            return vec![];
        }
        let holds_elements = self.holds_elements(g);
        let mut out = Vec::new();
        for (c, mode) in self.members(g) {
            if self.error.is_some() {
                break;
            }
            let is_element = holds_elements && !matches!(c, usvg::Node::Group(c) if self.passes_knockout_through(c));
            if let Some(mut node) = self.node(c, acc) {
                if mode != BlendMode::Normal {
                    // A group with one member came as that member, which keeps a blend mode of its own.
                    if node.blend != BlendMode::Normal {
                        let Some(group) = self.named("", NodeKind::Group { children: vec![Arc::new(node)], clip: false }) else { break };
                        node = group;
                    }
                    node.blend = mode;
                }
                // A neutral group would knock out too, and a plain one pass its members through as
                // elements: each child of `g` is one element, its members drawn as the file does, but for
                // one marked to pass them through.
                if is_element && matches!(node.kind, NodeKind::Group { .. }) && node.knockout == Knockout::Neutral {
                    node.knockout = Knockout::Off;
                }
                out.push(Arc::new(node));
            }
        }
        out
    }

    /// The object usvg node `n` makes under transform `acc`, with what the file kept on its element
    /// (data, event and other applications' attributes); `None` for what imports as nothing.
    pub(super) fn node(&mut self, n: &usvg::Node, acc: Affine) -> Option<Node> {
        if self.error.is_some() {
            return None;
        }
        let mut out = match n {
            usvg::Node::Group(g) => self.group(g, acc),
            usvg::Node::Path(p) => self.path(p, acc),
            usvg::Node::Image(i) => self.image(i, acc),
            // Only present when usvg had fonts; text is read from the XML instead.
            usvg::Node::Text(_) => None,
        }?;
        if self.hidden.contains(n.id()) {
            out.visible = false;
        }
        self.keep_data(n.id(), &mut out);
        self.keep_events(n.id(), &mut out);
        self.keep_foreign(n.id(), &mut out);
        Some(out)
    }

    /// Give `n` the `data-*` attributes and classes of element `id`, unless it has data already (what an
    /// inner element made of it keeps).
    pub(super) fn keep_data(&self, id: &str, n: &mut Node) {
        let Some((data, classes)) = self.data.get(id) else { return };
        if n.extras().attrs.as_ref().is_none_or(|a| a.data.is_empty()) {
            n.edit_attrs(|a| a.data = data.clone());
        }
        if n.extras().attrs.as_ref().is_none_or(|a| a.classes.is_empty()) {
            n.edit_attrs(|a| a.classes = classes.clone());
        }
    }

    /// Give `n` the event attributes of element `id`, unless it has events already (what an inner
    /// element made of it keeps).
    pub(super) fn keep_events(&self, id: &str, n: &mut Node) {
        if let Some(events) = self.events.get(id).filter(|_| n.extras().attrs.as_ref().is_none_or(|a| a.events.is_empty())) {
            n.edit_attrs(|a| a.events = events.clone());
        }
    }

    /// Give `n` the attributes of element `id` in other applications' namespaces, unless it has
    /// some already (what an inner element made of it keeps).
    pub(super) fn keep_foreign(&self, id: &str, n: &mut Node) {
        if let Some(kept) = self.foreign.get(id).filter(|_| n.extras().attrs.as_ref().is_none_or(|a| a.foreign.is_empty())) {
            n.edit_attrs(|a| a.foreign = kept.clone());
        }
    }

    /// A gradient of `kind` with the stops of `g`, midpoints restored. One that asks to be mixed in
    /// linear light is mixed between all the stops it has, so its midpoints stay stops.
    fn gradient(&self, kind: GradientKind, g: &usvg::BaseGradient) -> Gradient {
        let linear = self.gradients.is_linear(g);
        let marks = self.gradients.midpoints(g).filter(|_| !linear);
        let (stops, midpoints) = gradient_stops(g, marks);
        let stops = if linear { super::linear_rgb::bake(stops) } else { stops };
        Gradient { midpoints, ..Gradient::new(kind, stops) }
    }

    /// The object name for an element id: its label (see [`labels`]), else the id itself.
    pub(super) fn name_of<'a>(&'a self, id: &'a str) -> &'a str {
        self.labels.get(id).map_or(id, |label| label.name.as_str())
    }

    /// Store custom IDs independently of the Layers name. IDs generated from that name
    /// should continue to follow renames.
    pub(super) fn keep_imported_id(id: &str, label: Option<&Label>, node: &mut Node) {
        let Some(label) = label.filter(|label| label.explicit_id || label.from_data_name) else { return };
        if made_up(id) || !crate::source::valid_id(id) {
            return;
        }
        let base = crate::export::sanitize_id(&label.name);
        // Unique export IDs prepend `u`, ten lowercase hex digits and a hyphen.
        let matches_name = |candidate: &str| {
            candidate == base
                || candidate.strip_prefix('u').and_then(|rest| rest.split_once('-')).is_some_and(|(hex, name)| {
                    name == base && hex.len() == 10 && hex.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                })
        };
        let generated = matches_name(id) || (label.has_unsuffixed_id && id.rsplit_once('-').is_some_and(|(stem, _)| matches_name(stem)));
        if label.explicit_id || !generated {
            node.edit_attrs(|attrs| attrs.svg_id = Some(id.to_owned()));
        }
    }

    /// The clip path of `g`, unless it only marks the group ([`UNCLIPPED`], [`Self::marks_link`]).
    pub(super) fn clip<'g>(&self, g: &'g usvg::Group) -> Option<&'g usvg::ClipPath> {
        g.clip_path().filter(|cp| self.clips(cp))
    }

    fn clips(&self, cp: &usvg::ClipPath) -> bool {
        cp.id() != UNCLIPPED && !self.marks_link(cp.id())
    }

    fn is_empty_layer_clip(&self, cp: &usvg::ClipPath) -> bool {
        self.empty_layer_clip.as_deref() == Some(cp.id())
    }

    /// The mask of `g`, unless it only marks a link.
    fn mask<'g>(&self, g: &'g usvg::Group) -> Option<&'g usvg::Mask> {
        g.mask().filter(|m| !self.marks_link(m.id()))
    }

    /// Does group `g` leave its art as it is, but for a clip path?
    pub(super) fn only_clips(&self, g: &usvg::Group) -> bool {
        self.mask(g).is_none() && g.filters().is_empty() && g.opacity().get() >= 1.0 && g.blend_mode() == usvg::BlendMode::Normal
    }

    /// The group that supplies a top-level layer's identity. An unnamed effect wrapper can
    /// supply the appearance of a marked layer when it folds into that layer.
    pub(super) fn reads_as_layer<'g>(&self, g: &'g usvg::Group) -> Option<&'g usvg::Group> {
        if self.sublayers.contains(g.id()) && g.filters().is_empty() || !g.id().is_empty() && !made_up(g.id()) && self.only_clips(g) {
            return Some(g);
        }
        self.wrapped_top_layer(g)
    }

    /// The marked layer inside a chain of single-child wrappers.
    fn wrapped_top_layer<'g>(&self, g: &'g usvg::Group) -> Option<&'g usvg::Group> {
        let mut inner = g;
        let (mut filtered, mut masked) = (false, false);
        while !self.sublayers.contains(inner.id()) {
            let child = self.only_group(inner)?;
            if !self.layer_wrapper(inner) {
                return None;
            }
            if self.mask(inner).is_some() {
                if masked || filtered || !self.mask_layer_wrapper(inner) {
                    return None;
                }
                masked = true;
            }
            filtered |= !inner.filters().is_empty();
            if (filtered && child.opacity().get() != 1.0) || child.blend_mode() != usvg::BlendMode::Normal {
                return None;
            }
            inner = child;
        }
        ((filtered || masked) && self.mask(inner).is_none() && inner.filters().is_empty()).then_some(inner)
    }

    /// Keep marked layers that saved guides name by number. Top-level layer conversion keeps empty layers itself.
    pub(super) fn reserve_guide_marks(&mut self, marks: HashSet<&str>) {
        self.guide_layers.extend(
            self.guide_marks.iter().filter(|(id, mark)| self.sublayers.contains(*id) && marks.contains(mark.as_str())).map(|(id, _)| id.clone()),
        );
    }

    /// Note `node`, made of element `id`, for the guides that name the element by its number. The last
    /// one noted counts: a top-level layer is noted after the group in it that holds the element.
    pub(super) fn note_guide_layer(&mut self, id: &str, node: NodeId) {
        if let Some(mark) = self.guide_marks.get(id) {
            self.marked_layers.insert(mark.clone(), node);
        }
    }

    /// An unnamed group with no clip, link or metadata of its own.
    fn layer_wrapper(&self, g: &usvg::Group) -> bool {
        let id = g.id();
        (id.is_empty() || made_up(id))
            && !self.sublayers.contains(id)
            && self.clip(g).is_none()
            && self.url_of(g).is_none()
            && !self.uses.contains_key(id)
            && !self.hidden.contains(id)
            && self.text_slot(g).is_none()
            && !self.foreign.contains_key(id)
            && !self.stays_a_group(g, false)
            && self.knockout_mark(g).is_none()
            && !self.wraps_elements(g)
    }

    /// A wrapper that applies an opacity mask, a blend mode and a transform. A blend-through
    /// marker uses a synthetic clip path that [`Self::clip`] ignores.
    fn mask_layer_wrapper(&self, g: &usvg::Group) -> bool {
        self.layer_wrapper(g)
            && self.mask(g).is_some()
            && g.filters().is_empty()
            && g.opacity().get() == 1.0
            && !self.is_set_to_isolate(g)
            && self.only_group(g).is_some()
    }

    /// The group in `g`, when `g` holds nothing else but paths that import leaves out. Export writes
    /// such a path beside a masked object to widen its box.
    fn only_group<'g>(&self, g: &'g usvg::Group) -> Option<&'g usvg::Group> {
        let mut kept = g.children().iter().filter(|c| !matches!(c, usvg::Node::Path(p) if self.leaves_out(p)));
        match (kept.next(), kept.next()) {
            (Some(usvg::Node::Group(only)), None) => Some(only),
            _ => None,
        }
    }

    /// Whether import makes no object of path `p`. usvg calls a path without fill and stroke
    /// invisible. Files use such paths as frames and guides, so only the ones our export marked are
    /// objects.
    fn leaves_out(&self, p: &usvg::Path) -> bool {
        !p.is_visible() && !(p.fill().is_none() && p.stroke().is_none() && self.unpainted.contains(p.id()))
    }

    /// Does the clip path or mask with this id only mark the `<a>` it is on ([`super::prepass::prepass`])?
    fn marks_link(&self, id: &str) -> bool {
        made_up(id) && self.links.contains_key(id)
    }

    /// The URL group `g`, an `<a>`, links to: by its id, or by that of its mark where a `<use>` shows it.
    fn url_of(&self, g: &usvg::Group) -> Option<&String> {
        let marks = [g.clip_path().map(|cp| cp.id()), g.mask().map(|m| m.id())];
        self.links.get(g.id()).or_else(|| marks.into_iter().flatten().filter(|id| made_up(id)).find_map(|id| self.links.get(id)))
    }

    /// Does group `g` leave its art as it is, but for a transform, and link nowhere?
    fn is_plain(&self, g: &usvg::Group) -> bool {
        self.clip(g).is_none() && self.only_clips(g) && self.url_of(g).is_none()
    }

    /// Does SVG isolate group `g` for another reason than its `isolation` property
    /// (<https://www.w3.org/TR/compositing-1/#isolation>)? A transform doesn't, nor does the clip path
    /// usvg makes for the viewport of an `<svg>`, `<symbol>` or `<marker>` ([`is_of_file`]). A part of a
    /// knockout group says itself whether it is isolated ([`Self::marked_isolation`]).
    fn isolates(&self, g: &usvg::Group) -> bool {
        if let Some(isolate) = self.marked_isolation(g) {
            return isolate;
        }
        let is_marked = g.clip_path().is_some_and(|cp| self.mixing.contains(cp.id()));
        !is_marked && (!self.only_clips(g) || self.clip(g).is_some_and(is_of_file))
    }

    /// Does something in `g` blend with the art below `g`, unless `g` is isolated?
    fn blends(&mut self, g: &usvg::Group) -> bool {
        let at = g as *const usvg::Group as usize;
        if let Some(found) = self.blending.get(&at) {
            return *found;
        }
        let found = g.children().iter().any(|c| match c {
            usvg::Node::Group(c) => c.blend_mode() != usvg::BlendMode::Normal || !self.is_set_to_isolate(c) && !self.isolates(c) && self.blends(c),
            _ => false,
        });
        self.blending.insert(at, found);
        found
    }

    /// Is `g` what keeps something in it from blending with the art below `g`?
    pub(super) fn limits_blending(&mut self, g: &usvg::Group) -> bool {
        (self.is_set_to_isolate(g) || self.isolates(g)) && self.blends(g)
    }

    /// A marked group exposed by folding unnamed single-child wrappers, with the resulting blend
    /// mode, opacity, visibility and whether it has a mask.
    fn exposed_sublayer<'g>(&self, g: &'g usvg::Group, names: &HashSet<&str>) -> Option<(&'g usvg::Group, usvg::BlendMode, f32, bool, bool)> {
        let is_hidden = self.hidden.contains(g.id());
        let at = g as *const usvg::Group as usize;
        if self.filter_wrappers.contains(&at) {
            return None;
        }
        if self.sublayers.contains(g.id()) {
            return Some((g, g.blend_mode(), g.opacity().get(), is_hidden, self.mask(g).is_some()));
        }
        if !(g.id().is_empty() || made_up(g.id())) || self.clip(g).is_some() || self.text_slot(g).is_some() {
            return None;
        }
        // Conversion removes empty branches before testing for a single child. Only
        // reserved destinations and pending guide names can keep empty marked groups.
        let mut children = g.children().iter().filter(|c| !self.discarded_guide_sibling(c, names));
        let Some(usvg::Node::Group(child)) = children.next() else { return None };
        if children.next().is_some() {
            return None;
        }
        let (layer, child_blend, child_opacity, holds_hidden, child_masked) = self.exposed_sublayer(child, names)?;
        let masked = self.mask(g).is_some();
        if masked && (!self.mask_layer_wrapper(g) || child_masked || child_blend != usvg::BlendMode::Normal) {
            return None;
        }
        if self.stays_a_group(g, holds_hidden)
            || child_blend != usvg::BlendMode::Normal && (g.blend_mode() != usvg::BlendMode::Normal || self.is_set_to_isolate(g) || self.isolates(g))
            || !g.filters().is_empty() && (child_blend != usvg::BlendMode::Normal || child_masked)
            || child_opacity != 1.0 && self.imported_filters.contains(&at)
        {
            return None;
        }
        let blend = if g.blend_mode() == usvg::BlendMode::Normal { child_blend } else { g.blend_mode() };
        Some((layer, blend, child_opacity * g.opacity().get(), is_hidden || holds_hidden, masked || child_masked))
    }

    /// Empty groups disappear unless reserved or still needed by a guide. Clipping
    /// groups and text placeholders have their own conversion paths, so keep those here.
    fn discarded_guide_sibling(&self, n: &usvg::Node, names: &HashSet<&str>) -> bool {
        match n {
            usvg::Node::Group(g) => {
                !self.guide_layers.contains(g.id())
                    && !(self.sublayers.contains(g.id()) && names.contains(self.name_of(g.id())))
                    && self.clip(g).is_none()
                    && self.text_slot(g).is_none()
                    && g.children().iter().all(|c| self.discarded_guide_sibling(c, names))
            }
            usvg::Node::Text(_) => true,
            usvg::Node::Path(p) => self.leaves_out(p),
            usvg::Node::Image(_) => false,
        }
    }

    /// Only direct marked children after wrapper folding become sublayers.
    pub(super) fn retain_guide_layers(&mut self, parent: &usvg::Group, names: &mut HashSet<&str>, depth: usize, max_depth: usize) {
        if depth >= max_depth {
            return;
        }
        for (child, _) in self.members(parent) {
            let usvg::Node::Group(g) = child else { continue };
            let Some((g, ..)) = self.exposed_sublayer(g, names) else { continue };
            // A container at the depth cap is replaced by its children when nonempty.
            let survives = depth + 1 < max_depth || g.children().iter().all(|c| self.discarded_guide_sibling(c, names));
            if survives && names.remove(self.name_of(g.id())) {
                self.guide_layers.insert(g.id().to_string());
            }
            self.retain_guide_layers(g, names, depth + 1, max_depth);
        }
    }

    /// Observe imported filters and the wrappers they keep before reserving empty destinations.
    /// Use the same conversion and bounds checks as the final pass, including effects and transforms.
    pub(super) fn discover_filter_wrappers(
        &mut self,
        art: &[usvg::Node],
        base: Affine,
        names: &HashSet<&str>,
        is_layer: impl Fn(&Self, &usvg::Node) -> bool,
    ) -> Result<(), SvgError> {
        fn needed(im: &Importer, art: &[usvg::Node], names: &HashSet<&str>, filtered: bool) -> bool {
            art.iter().any(|c| {
                let usvg::Node::Group(g) = c else { return false };
                let filtered = filtered || !g.filters().is_empty();
                filtered && im.sublayers.contains(g.id()) && names.contains(im.name_of(g.id())) || needed(im, g.children(), names, filtered)
            })
        }
        // Unrelated filters do not affect destination selection and need no extra conversion.
        if names.is_empty() || self.filter_sources.is_empty() || !needed(self, art, names, false) {
            return Ok(());
        }
        self.observe_filters(|im| {
            for c in art {
                if let usvg::Node::Group(g) = c
                    && is_layer(im, c)
                    && im.reads_as_layer(g).is_some_and(|layer| std::ptr::eq(layer, &**g))
                {
                    drop(im.children(g, base * aff(g.transform())));
                } else {
                    drop(im.node(c, base));
                }
            }
        })
    }

    /// Convert art to observe filter wrappers without retaining the converted objects.
    fn observe_filters(&mut self, convert: impl FnOnce(&mut Self)) -> Result<(), SvgError> {
        let doc = self.doc.clone();
        let warnings = self.warnings.len();
        let converted_nodes = self.converted_nodes;
        // The real import reads the pixels ([`Self::read_blob`]).
        self.discovering = true;
        let filter_budget = self.filter_budget.start_over();
        convert(self);
        // Only the filter observations survive this pass. Restore allocation, assets and naming
        // so the real import charges each object once and retains its original finding order.
        self.doc = doc;
        self.warnings.truncate(warnings);
        self.uneven = uneven_stroke::Uneven::default();
        self.converted_nodes = converted_nodes;
        self.discovering = false;
        self.filter_budget.go_back_to(filter_budget);
        self.patterns.clear();
        self.symbols.clear();
        self.symbol_names.clear();
        self.symbol_suffixes.clear();
        self.pattern_names.clear();
        self.pattern_suffixes.clear();
        self.image_keys.clear();
        self.hidden_images.clear();
        self.sublayer_groups.clear();
        self.marked_layers.clear();
        self.found.clear();
        self.nested_svg_images = 0;
        match self.error.take() {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }

    /// Allocate a fresh node id within [`Importer::max_nodes`].
    pub(super) fn alloc_id(&mut self) -> Option<NodeId> {
        if self.error.is_some() {
            return None;
        }
        if self.converted_nodes >= self.max_nodes {
            self.error = Some(SvgError::TooLarge(self.max_nodes));
            return None;
        }
        self.converted_nodes += 1;
        Some(self.doc.alloc_id())
    }

    /// A new object named after element `id` (unless it has none or a made-up one), noted as
    /// found when [`Importer::wanted`] lists `id`.
    fn named(&mut self, id: &str, kind: NodeKind) -> Option<Node> {
        let nid = self.alloc_id()?;
        let mut n = Node::new(nid, kind);
        if !id.is_empty() && !made_up(id) {
            n.name = Some(self.name_of(id).to_string());
            Self::keep_imported_id(id, self.labels.get(id), &mut n);
            if self.wanted.contains(id) {
                self.found.entry(id.to_string()).or_insert(nid);
            }
        }
        Some(n)
    }

    fn group(&mut self, g: &usvg::Group, acc: Affine) -> Option<Node> {
        if self.error.is_some() {
            return None;
        }
        let url = self.url_of(g).cloned();
        let mut n = match self.instance(g, acc) {
            Some(n) => n,
            None => {
                let n = self.group_node(g, acc, false)?;
                self.filter_regions(g, acc * aff(g.transform()), n)?
            }
        };
        if let Some(url) = url {
            link(&mut n, &url);
        }
        Some(n)
    }

    /// The group of a `<use>` of a `<symbol>` → an instance of the symbol made from it (on its
    /// first `<use>`). `None` when the group has to be plain art: it shows the symbol differently
    /// (properties inherited from the `<use>`), or the canvas would paint the instance differently
    /// under its transform (see [`Reuse`]), or its viewport cuts the art, or it filters.
    fn instance(&mut self, g: &usvg::Group, acc: Affine) -> Option<Node> {
        let sym = self.uses.get(g.id())?.clone();
        if !g.filters().is_empty() {
            return None;
        }
        // usvg puts the art in a group moved by the `<use>`'s position and the symbol's viewBox.
        let ts = acc * aff(g.transform());
        let (mut xf, mut inner) = (ts, g);
        while let [usvg::Node::Group(s)] = inner.children()
            && s.id().is_empty()
            && self.is_plain(s)
            && self.text_slot(s).is_none()
            && !self.limits_blending(s)
        {
            xf *= aff(s.transform());
            inner = s;
        }
        let kept = self.uneven.kept();
        let n = self.instance_of(&sym, g, inner, ts, xf);
        if n.is_none() {
            self.uneven.forget_after(kept);
        }
        n
    }

    /// [`Self::instance`] of the symbol `sym` for the `<use>` group `g`, mapped by `ts`: `inner` holds
    /// the symbol's art, placed by `xf`.
    fn instance_of(&mut self, sym: &str, g: &usvg::Group, inner: &usvg::Group, ts: Affine, xf: Affine) -> Option<Node> {
        let outer = self.uneven.enter_symbol(xf);
        let count = self.symbols.get(sym).map_or_else(|| Count::Noted(vec![]), |made| Count::compared(&made.filters));
        let (mut kids, count) = self.shared_children(inner, Affine::IDENTITY, count);
        self.uneven.leave(outer);
        let art = match kids.len() {
            0 => return None,
            1 => Arc::unwrap_or_clone(kids.pop()?),
            _ => self.named("", NodeKind::Group { children: kids, clip: false })?,
        };
        // usvg clips a `<use>` of a symbol to its viewport: that only counts when it cuts what the art paints.
        let whole = self.clip(g).is_none_or(|cp| {
            let painted = region_painted_bounds(&art, &self.doc.symbol_boxes(), self.glow_grow(), true);
            painted.is_some_and(|b| uncut(cp, ts, b, xf, &|p, m| self.clip_text(p, m), &|cp| self.clips(cp)))
        });
        let name = match self.symbols.get(sym) {
            Some(made) if whole && made.art == without_ids(&art) && made.reuse.allows(xf) => made.name.clone(),
            Some(_) => return None,
            None => {
                let base = self.name_of(sym).to_string();
                let names = &self.symbol_names;
                let name = unique_name(&base, &mut self.symbol_suffixes, |n| names.contains_key(n));
                let doc = &self.doc;
                let find = |n: &str| names.get(n).and_then(|&i| doc.symbols.get(i)).filter(|s| s.name == n);
                let reuse = Reuse::of(doc, &find, &art);
                self.symbol_names.insert(name.clone(), self.doc.symbols.len());
                let made = SymbolMade { name: name.clone(), art: without_ids(&art), reuse, filters: count.outcomes() };
                self.doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: name.clone(), art: Arc::new(art) });
                self.symbols.insert(sym.to_string(), made);
                if !whole || !reuse.allows(xf) {
                    return None;
                }
                name
            }
        };
        let label = if made_up(g.id()) { "a symbol instance".to_string() } else { format!("'{}'", g.id()) };
        let mask = self.mask(g).and_then(|m| self.opacity_mask(m, ts, &label));
        let mut n = self.named(g.id(), NodeKind::SymbolInstance { symbol: name, xf })?;
        n.opacity = g.opacity().get();
        n.blend = blend(g.blend_mode());
        n.isolate = g.isolate() || self.limits_blending(g);
        n.extras_mut().mask = mask;
        Some(n)
    }

    /// The text a placeholder group stands for (see [`text`]) and the index of its main path.
    pub(super) fn text_slot(&self, g: &usvg::Group) -> Option<(usize, usize)> {
        g.children().iter().enumerate().find_map(|(k, c)| match c {
            usvg::Node::Path(p) => self.slots.find(p).map(|i| (i, k)),
            _ => None,
        })
    }

    /// A text placeholder group → its text object (nothing when the text is hidden).
    fn text(&mut self, g: &usvg::Group, ts: Affine) -> Option<Vec<Arc<Node>>> {
        let (i, main) = self.text_slot(g)?;
        let kids = g.children();
        if !matches!(kids.get(main), Some(usvg::Node::Path(p)) if p.is_visible()) {
            return Some(vec![]);
        }
        let text::PendingText { name, obj, servers, rest, paints, non_scaling, under, .. } = self.slots.texts.get(i)?.clone();
        // These paths resolve paint servers in text space. Author path rules can match them,
        // so use their paint (including gradient stops) and take opacity only from the text and from a
        // color the server resolves to. The rules set the opacity of the opaque main path too.
        let path_fill = |k: usize| match kids.get(k) {
            Some(usvg::Node::Path(p)) => p.fill(),
            _ => None,
        };
        let ruled = path_fill(main).map_or(1.0, |f| f.opacity().get());
        let slot_paint = |im: &mut Self, k: usize, m: Affine| {
            let Some(f) = path_fill(main + 1 + k) else { return (Paint::None, 1.0) };
            let alpha = if ruled > 0.0 { (f.opacity().get() / ruled).min(1.0) } else { 1.0 };
            (im.paint(f.paint(), m), alpha)
        };
        // A text split into several objects becomes a group of them, named after the element.
        let whole = rest.is_empty();
        let mut skewed = false;
        let mut off = 0.0f64;
        let mut nodes = Vec::with_capacity(rest.len() + 1);
        for (mut obj, servers) in std::iter::once((obj, servers)).chain(rest) {
            // The scale the type draws at becomes its size (last, below): text space grows by `grow`.
            let xf = ts * obj.xf;
            let grow = text::size_scale(&obj, xf);
            // usvg resolved the `url(#…)` paints (the paths after the main one) in the element's user
            // space; runs paint in text space.
            let to_text = Affine::scale(grow) * obj.xf.inverse();
            let resolved: Vec<(Paint, f32)> = (0..paints).map(|k| slot_paint(self, k, to_text)).collect();
            let server = |k: usize| resolved.get(k).cloned().unwrap_or((Paint::None, 1.0));
            for (run, (fill, stroke)) in obj.runs.iter_mut().zip(servers) {
                if let Some(k) = fill {
                    let (paint, alpha) = server(k);
                    run.style.fill = paint;
                    run.style.fill_opacity *= alpha;
                }
                if let Some(k) = stroke {
                    let (paint, alpha) = server(k);
                    run.style.stroke = paint;
                    run.style.stroke_opacity *= alpha;
                }
            }
            obj.xf = xf;
            skewed |= non_scaling && !vector_effect::unscale_text(&mut obj, self.screen);
            // A stroke under the characters is the object's own: it paints in the document.
            let under = under.clone().map(|(mut sl, k)| {
                if let Some(k) = k {
                    let (paint, alpha) = slot_paint(self, k, ts);
                    sl.paint = paint;
                    sl.opacity *= alpha;
                }
                let mut ap = Appearance { items: vec![AppearanceItem::Stroke(sl)], ..Default::default() };
                if !non_scaling && let Some(st) = ap.stroke() {
                    off = off.max(uneven_stroke::off_by(obj.xf, st.width, 0.0));
                }
                ap.scale_strokes(if non_scaling { self.screen } else { obj.xf.determinant().abs().sqrt() });
                ap.keep_strokes_in_range();
                ap.set_contents_at(1);
                ap
            });
            text::fold_scale(&mut obj, grow);
            let mut n = self.named(if whole { &name } else { "" }, NodeKind::Text(Box::new(obj)))?;
            if let Some(ap) = under {
                n.appearance = ap.into();
            }
            nodes.push(Arc::new(n));
        }
        self.note_uneven(off, &name);
        if skewed {
            let label = if name.is_empty() || made_up(&name) { "a text".to_string() } else { format!("text '{name}'") };
            self.warn(format!("non-scaling stroke on {label} approximated: the text is stretched or skewed"));
        }
        if whole {
            return Some(nodes);
        }
        Some(vec![Arc::new(self.named(&name, NodeKind::Group { children: nodes, clip: false })?)])
    }

    /// The object of group `g`; `image`: it is all an SVG image shows, which is isolated.
    fn group_node(&mut self, g: &usvg::Group, acc: Affine, image: bool) -> Option<Node> {
        let limits = if image { self.blends(g) } else { self.limits_blending(g) };
        let ts = acc * aff(g.transform());
        // A text placeholder becomes its text, named after the element (the group stays unnamed).
        let text = self.text(g, ts);
        if text.as_ref().is_some_and(Vec::is_empty) {
            return None;
        }
        let is_text = text.is_some();
        // Made-up ids aren't names.
        let id = if is_text || made_up(g.id()) { "" } else { g.id() };
        let label = match (&text, id) {
            (Some(t), _) => t.first().and_then(|n| n.name.as_deref()).map_or_else(|| "a text".to_string(), |n| format!("text '{n}'")),
            (None, "") => "a group".to_string(),
            (None, id) => format!("'{id}'"),
        };
        let mask = self.mask_of(g, ts, &label);
        // In a mask, a filter that only makes its art white is left out, the art white instead: the
        // filter would run each time the mask is drawn (#14052). Not in the art of a symbol or a
        // pattern the mask shows ([`Self::shared_children`]).
        let (white, ready) = match g.filters() {
            [f] if self.in_mask.is_some() && !is_text && fx::whitens(f) => {
                self.white_children(g, f, ts).map(|(white, children)| (white, Some(children)))?
            }
            _ => (false, None),
        };
        let steps = if white { vec![] } else { self.filter_effects(g, ts, &label) };
        // An empty candidate disappears in this pass. Record the filter before that so guide
        // discovery can tell whether the wrapper would fold if the child were reserved.
        if self.discovering && id.is_empty() && !is_text && steps.iter().any(Option::is_some) {
            self.imported_filters.insert(g as *const usvg::Group as usize);
        }
        let children = match text.or(ready) {
            Some(c) => c,
            None => self.children(g, ts),
        };
        let (mut children, effects) = self.filter_steps(g, ts, &label, children, steps)?;
        let mut n = if let Some(cp) = self.clip(g) {
            // SVG filters before it clips: the effects go on the art inside the clip.
            if !effects.is_empty() {
                let mut inner = self.named("", NodeKind::Group { children, clip: false })?;
                inner.appearance.effects = effects;
                children = vec![Arc::new(inner)];
            }
            // A clip path with no shape shows nothing: only a reserved layer stays, empty.
            let children = self.clipped(cp, ts, children, &label).or_else(|| self.guide_layers.contains(g.id()).then(Vec::new))?;
            let clip = !children.is_empty();
            self.named(id, NodeKind::Group { children, clip })?
        } else {
            if children.is_empty() && !self.guide_layers.contains(g.id()) {
                return None;
            }
            let filter_stays = !effects.is_empty() && children.len() == 1 && self.effects_stay_around(g, &effects, &children[0]);
            if let [child] = children.as_slice()
                && !filter_stays
                && self.folds_group(g, child, is_text, mask.is_some(), !effects.is_empty(), limits)
                && let Some(only) = children.pop()
            {
                return Some(self.fold_group(g, only, mask, effects, limits));
            }
            if self.discovering && filter_stays && id.is_empty() && !is_text && !self.sublayers.contains(g.id()) {
                self.filter_wrappers.insert(g as *const usvg::Group as usize);
            }
            let mut n = self.named(id, NodeKind::Group { children, clip: false })?;
            n.appearance.effects = effects;
            n
        };
        n.opacity = g.opacity().get();
        n.blend = blend(g.blend_mode());
        n.isolate = self.is_set_to_isolate(g) || limits;
        n.extras_mut().mask = mask;
        n.knockout = self.knockout_of(g);
        if !is_text && self.sublayers.contains(g.id()) {
            self.sublayer_groups.insert(n.id);
            self.note_guide_layer(g.id(), n.id);
        }
        Some(n)
    }

    /// Whether `effects`, made of the filters of `g`, look different as the last effects of `only`, the one
    /// object in `g`: it fades before them, or they start at its outline and it has a shadow, glow, blur or
    /// Feather, which effects listed after it follow.
    fn effects_stay_around(&self, g: &usvg::Group, effects: &[vectorcraft_doc::Effect], only: &Node) -> bool {
        let from_outline = || effects.iter().all(|e| e.id != "svg.filter") && self.filter_metadata.start_at_outline(g);
        let reshaped = || vectorcraft_effects::paints_silhouette(false, &vectorcraft_effects::raster_effects(&only.appearance.effects));
        only.opacity != 1.0 || from_outline() && reshaped()
    }

    /// Whether group `g` only wraps its one member `child` (usvg adds such groups for opacity or a
    /// transform on a shape), so that `child` can take the opacity, blend mode and effects of `g`, those
    /// that do not have to stay around it ([`Self::effects_stay_around`]). Not
    /// when the object blends or masks before the effects, or `g` limits what it blends with.
    /// A text takes its own mask too, and a marked layer the mask around it. A marked layer is never
    /// such a wrapper itself.
    fn folds_group(&self, g: &usvg::Group, child: &Node, is_text: bool, masked: bool, filtered: bool, limits: bool) -> bool {
        let can_take_mask = || {
            child.blend == BlendMode::Normal
                && child.extras().mask.is_none()
                && self.sublayer_groups.contains(&child.id)
                && self.mask_layer_wrapper(g)
        };
        (is_text
            || (g.id().is_empty() || made_up(g.id()))
                && !self.sublayers.contains(g.id())
                && !self.stays_a_group(g, !child.visible)
                && (!masked || can_take_mask()))
            && (g.blend_mode() == usvg::BlendMode::Normal && !limits || child.blend == BlendMode::Normal)
            && (!filtered || child.blend == BlendMode::Normal && child.extras().mask.is_none())
    }

    /// Apply the wrapper's appearance to its only object.
    fn fold_group(
        &self,
        g: &usvg::Group,
        only: Arc<Node>,
        mask: Option<Box<vectorcraft_doc::OpacityMask>>,
        effects: Vec<vectorcraft_doc::Effect>,
        limits: bool,
    ) -> Node {
        let mut c = Arc::unwrap_or_clone(only);
        c.opacity *= g.opacity().get();
        if g.blend_mode() != usvg::BlendMode::Normal {
            c.blend = blend(g.blend_mode());
        }
        c.isolate |= self.is_set_to_isolate(g) || limits;
        if mask.is_some() {
            c.extras_mut().mask = mask;
        }
        // Even adding nothing would end the sharing of a compound path's appearance.
        if !effects.is_empty() {
            c.appearance.effects.extend(effects);
        }
        c
    }

    /// The effects the filters of group `g`, called `label`, become, `ts` mapping its user space to the
    /// document. Blurs, shadows and glows become live effects (see [`fx`]); other filters, and blurs
    /// that differ by direction in the document, become Effect › SVG Filters effects that keep their
    /// XML, as do the `<filter>` elements in a list with one of those. A filter that those can't keep, and a shadow or glow in an alpha mask, becomes the nearest
    /// live effect, or none, with a warning. Empty when the filters are left out.
    fn filter_effects(&mut self, g: &usvg::Group, ts: Affine, label: &str) -> fx::Steps {
        let filters = g.filters();
        if filters.is_empty() {
            return vec![];
        }
        let art = fx::Art::of(g);
        if let Some(effects) = fx::exact_effects(filters, ts, &self.filter_metadata, art) {
            return effects;
        }
        let alpha_mask = self.in_mask == Some(usvg::MaskType::Alpha);
        let take = |held| self.filter_budget.take(held);
        let imported = match fx::fallback_effects(filters, ts, &self.filter_metadata, &self.filter_sources, art, alpha_mask, take) {
            Ok(imported) => imported,
            Err(_) if self.filter_budget.is_comparing() => return vec![],
            Err(past) => {
                self.warn(past.warning());
                if past != Past::Files {
                    return vec![];
                }
                None
            }
        };
        let Some((effects, live)) = imported else {
            self.warn(format!("filter {} on {} isn't supported; drawn without it", filter_names(filters), filtered_label(g, label)));
            return vec![];
        };
        if live {
            self.warn(format!("filter {} on {} {APPROXIMATED_FILTER}", filter_names(filters), filtered_label(g, label)));
        } else {
            self.keep_filter_images(filters);
            if moves_past_reach(g, ts) {
                self.warn(format!("filter {} on {} {APPROXIMATED_FILTER}", filter_names(filters), filtered_label(g, label)));
            }
        }
        effects
    }

    /// Keeps each raster image that `filters` hold, to have its pixels checked once the art is imported
    /// ([`Self::check_hidden_images`]).
    fn keep_filter_images(&mut self, filters: &[Arc<usvg::filter::Filter>]) {
        for image in fx::images(filters) {
            let kind = image.kind();
            let Some((bytes, mime)) = raster(kind).filter(|_| !self.files.converted(kind)) else { continue };
            let key = self.image_key(bytes, bytes, None);
            let blob = || ImageBlob { mime: mime.into(), bytes: bytes.clone(), proxy: None, file_font: Default::default() };
            self.hidden_images.entry(key).or_insert_with(|| (blob(), image_pixel_size(bytes, image)));
        }
    }

    /// The children of group `g`, whose filter `f` only makes art white. True with them white and cut
    /// to the filter's region; false with them as they are, when their colors aren't all in their
    /// paints ([`can_whiten`]).
    fn white_children(&mut self, g: &usvg::Group, f: &usvg::filter::Filter, ts: Affine) -> Option<(bool, Vec<Arc<Node>>)> {
        let mut children = self.children(g, ts);
        if children.is_empty() || !children.iter().all(|c| can_whiten(c)) {
            return Some((false, children));
        }
        children.iter_mut().for_each(|c| vectorcraft_doc::node::whiten(Arc::make_mut(c)));
        let art = match children.len() {
            1 => Arc::unwrap_or_clone(children.pop()?),
            _ => self.named("", NodeKind::Group { children, clip: false })?,
        };
        Some((true, vec![Arc::new(self.region_clipped(art, f.rect(), ts)?)]))
    }

    /// The children of `g` as the art of a symbol or a pattern: art outside the mask may show it
    /// too, so it isn't made for the mask. What the filters of its objects hold is counted by `count`,
    /// given back with what it noted. Art made only to be compared with a symbol's doesn't count with the
    /// document's; the art of a new symbol or pattern does, also while other art is compared.
    fn shared_children(&mut self, g: &usvg::Group, acc: Affine, count: Count) -> (Vec<Arc<Node>>, Count) {
        let in_mask = std::mem::take(&mut self.in_mask);
        let outer = self.filter_budget.replace_count(count);
        let children = self.children(g, acc);
        let count = self.filter_budget.replace_count(outer);
        self.in_mask = in_mask;
        (children, count)
    }

    /// Did the filters of group `g`, whose user space `ts` maps to the document, become live effects?
    fn filters_live(&self, g: &usvg::Group, ts: Affine) -> bool {
        let alpha_mask = self.in_mask == Some(usvg::MaskType::Alpha);
        !g.filters().is_empty() && fx::live(g.filters(), ts, &self.filter_metadata, &self.filter_sources, fx::Art::of(g), alpha_mask)
    }

    /// The art of group `g` (whose user space `ts` maps to the document) and the effects still to go on it,
    /// from its `children` and the effects its filters became. Each filter runs on what the region of the one
    /// before it leaves, so where live effects paint outside a region, they go on a group of the
    /// art in a clip group. [`Self::filter_regions`] cuts to the last region. An Inner Glow on a clip group follows
    /// the outline of the art in it, so after an effect that painted a silhouette of its own there the glow becomes
    /// an SVG Filters effect. A glow that can't, and the regions past [`MAX_STEP_CUTS`], which cut nothing, give a
    /// warning that names the art by `label`. `None` only past the object limit.
    fn filter_steps(
        &mut self,
        g: &usvg::Group,
        ts: Affine,
        label: &str,
        children: Vec<Arc<Node>>,
        steps: fx::Steps,
    ) -> Option<(Vec<Arc<Node>>, Vec<vectorcraft_doc::Effect>)> {
        let filters = g.filters();
        if filters.len() < 2 || children.is_empty() || !self.filters_live(g, ts) {
            return Some((children, steps.into_iter().flatten().collect()));
        }
        let glow_grow = self.glow_grow();
        let mut art = Node::new(NodeId(0), NodeKind::Group { children, clip: false });
        let mut painted = region_painted_bounds(&art, &self.doc.symbol_boxes(), glow_grow, true);
        let mut cuts = 0;
        // Whether an effect in the clip group painted a silhouette of its own.
        let mut reshaped = false;
        let mut approximated = false;
        let paints = |n: &Node| vectorcraft_effects::paints_silhouette(false, &vectorcraft_effects::raster_effects(&n.appearance.effects));
        for (at, (step, f)) in steps.into_iter().zip(filters).enumerate() {
            if let Some(mut effect) = step {
                painted = painted.map(|b| effects_painted_bounds(std::slice::from_ref(&effect), b, glow_grow));
                if reshaped && effect.id == "stylize.innerGlow" && !paints(&art) {
                    // The art of an alpha mask is made white, which the colors in a kept filter can't be.
                    let can_keep = self.in_mask != Some(usvg::MaskType::Alpha);
                    let take = |held| self.filter_budget.take(held);
                    let keep = || fx::kept_later(f, ts, &self.filter_metadata, &self.filter_sources, fx::Art::of(g), take);
                    match can_keep.then(keep).flatten() {
                        Some(kept) => effect = kept,
                        None => approximated = true,
                    }
                }
                art.appearance.effects.push(effect);
            }
            let last = at + 1 == filters.len();
            if last || fx::is_function(f, &self.filter_sources, fx::object_box(g)) || painted.is_none_or(|b| fits_region(b, f.rect(), ts)) {
                continue;
            }
            cuts += 1;
            if cuts > MAX_STEP_CUTS {
                continue;
            }
            art.id = self.alloc_id()?;
            reshaped |= paints(&art);
            let cut = Arc::new(self.cut_to_region(art, f.rect(), ts)?);
            art = Node::new(NodeId(0), NodeKind::Group { children: vec![cut], clip: false });
            // The clip group can measure as the whole region, including empty space.
            painted = painted
                .zip(region_painted_bounds(&art, &self.doc.symbol_boxes(), glow_grow, true))
                .and_then(|(before, after)| before.overlaps(after).then(|| before.intersect(after)));
            self.filter_wrappers.insert(g as *const usvg::Group as usize);
        }
        if approximated || cuts > MAX_STEP_CUTS {
            self.warn(format!("filter {} on {} {APPROXIMATED_FILTER}", filter_names(filters), filtered_label(g, label)));
        }
        let effects = std::mem::take(&mut art.appearance.effects);
        let NodeKind::Group { children, .. } = art.kind else { return None };
        Some((children, effects))
    }

    /// How far the silhouette of an Outer Glow grows: a quarter of a raster pixel.
    fn glow_grow(&self) -> f64 {
        18.0 / self.doc.raster_ppi()
    }

    /// `n`, made of group `g` (whose user space `ts` maps to the document), clipped to the region
    /// of the last of the filters it imported as effects: SVG 1.1 §15.5
    /// (<https://www.w3.org/TR/SVG11/filters.html#FilterEffectsRegion>) cuts a filter's result at
    /// its region. [`Self::filter_steps`] cuts to those of the others. A filter that didn't import (drawn
    /// without it) clips nothing, and neither does a CSS function ([`fx::is_function`]).
    fn filter_regions(&mut self, g: &usvg::Group, ts: Affine, n: Node) -> Option<Node> {
        let object = fx::object_box(g);
        let Some(last) = g.filters().last().filter(|f| !fx::is_function(f, &self.filter_sources, object) && self.filters_live(g, ts)) else {
            return Some(n);
        };
        let id = n.id;
        let n = self.region_clipped(n, last.rect(), ts)?;
        if n.id != id {
            self.filter_wrappers.insert(g as *const usvg::Group as usize);
        }
        Some(n)
    }

    /// `n` in a clip group cut to `region` (a filter's or mask's, in the user space `ts` maps to
    /// the document), unless all it paints (its visual bounds, grown by the reach of its effects)
    /// lies inside the region. `None` only past the object limit.
    fn region_clipped(&mut self, n: Node, region: usvg::NonZeroRect, ts: Affine) -> Option<Node> {
        let painted = {
            let symbols = self.doc.symbol_boxes();
            region_painted_bounds(&n, &symbols, self.glow_grow(), holds_effects(&n, &symbols))
        };
        if painted.is_none_or(|b| fits_region(b, region, ts)) {
            return Some(n);
        }
        self.cut_to_region(n, region, ts)
    }

    /// `n` in a clip group cut to `region`, in the user space `ts` maps to the document. `None` only past
    /// the object limit.
    fn cut_to_region(&mut self, n: Node, region: usvg::NonZeroRect, ts: Affine) -> Option<Node> {
        let path = shapes::rectangle(region_rect(region)).transformed(ts);
        let clip = self.named("", NodeKind::Path { path, rule: FillRule::NonZero, live: None, clipping: true, guide: false })?;
        self.named("", NodeKind::Group { children: vec![Arc::new(clip), Arc::new(n)], clip: true })
    }

    /// `<mask>` → opacity mask. An alpha mask's art comes in white with its opacity kept, so its
    /// luminance is its alpha, shadows and glows included (images in it keep their colours, with a
    /// warning). A mask our export wrote gets its options back ([`mask_flags`]) and its art without what stands for them: the inverting
    /// filter group, the backdrop rectangle and the isolated group over it.
    fn opacity_mask(&mut self, m: &usvg::Mask, ts: Affine, label: &str) -> Option<Box<vectorcraft_doc::OpacityMask>> {
        if m.mask().is_some() {
            self.warn(format!("nested mask on {label} ignored"));
        }
        let (clip, invert, isolated) = self.mask_flags.get(m.id()).map_or((true, false, false), |f| (f.clip, f.invert, f.isolated));
        let user = ts;
        let (mut nodes, mut ts) = (m.root().children(), ts);
        if invert
            && let [usvg::Node::Group(g)] = nodes
            && !g.filters().is_empty()
        {
            (nodes, ts) = (g.children(), ts * aff(g.transform()));
        }
        if (!clip || invert)
            && let [usvg::Node::Path(_), rest @ ..] = nodes
        {
            nodes = rest;
            // A group that another app named or gave a look or attributes of its own stays. One whose
            // attributes import keeps ([`Self::node`]) has a made-up id.
            if isolated
                && let [usvg::Node::Group(g)] = nodes
                && g.isolate()
                && self.is_plain(g)
                && g.id().is_empty()
            {
                (nodes, ts) = (g.children(), ts * aff(g.transform()));
            }
        }
        let outer = self.in_mask.replace(m.kind());
        let mut children: Vec<Arc<Node>> = nodes.iter().filter_map(|c| self.node(c, ts)).map(Arc::new).collect();
        self.in_mask = outer;
        if m.kind() == usvg::MaskType::Alpha {
            children.iter_mut().for_each(|c| vectorcraft_doc::node::whiten(Arc::make_mut(c)));
            let mut image = false;
            children.iter().for_each(|c| c.walk(&mut |n| image |= matches!(n.kind, NodeKind::Image(_))));
            if image {
                self.warn(format!("image in the alpha mask on {label} counts by its luminance"));
            }
        }
        // Mask art that is all hidden draws nothing: that is an empty mask, not no mask (black all
        // over when clipped, white when not, inverted when the mask is).
        let art = match children.len() {
            1 => Arc::unwrap_or_clone(children.pop()?),
            _ => self.named("", NodeKind::Group { children, clip: false })?,
        };
        // SVG 1.1 §14.4 (https://www.w3.org/TR/SVG11/masking.html#MaskElement): the mask's art
        // counts only inside its region.
        let art = self.region_clipped(art, m.rect(), user)?;
        let mut mask = vectorcraft_doc::OpacityMask::new(art, clip);
        mask.invert = invert;
        Some(Box::new(mask))
    }

    /// `children` clipped by `cp` (on an element whose user space `ts` maps to the document): the
    /// children of a clip group or clipping layer, its clipping path first. A clip path clipped in
    /// turn (`<clipPath clip-path>`) nests one clip group in another, so the clips intersect.
    /// `None` when the clip path has no shape (nothing shows).
    pub(super) fn clipped(&mut self, cp: &usvg::ClipPath, ts: Affine, mut children: Vec<Arc<Node>>, label: &str) -> Option<Vec<Arc<Node>>> {
        if self.is_empty_layer_clip(cp) {
            return None;
        }
        let mut clips = vec![self.clip_node(cp, ts)?];
        let mut next = cp.clip_path();
        while let Some(c) = next {
            if clips.len() > MAX_CLIP_NEST {
                self.warn(format!("clip paths nested more than {MAX_CLIP_NEST} deep on {label}: the deeper ones are ignored"));
                break;
            }
            clips.push(self.clip_node(c, ts)?);
            next = c.clip_path();
        }
        let outer = clips.pop()?;
        for clip in clips {
            let mut ch = vec![Arc::new(clip)];
            ch.extend(children);
            children = vec![Arc::new(self.named("", NodeKind::Group { children: ch, clip: true })?)];
        }
        let mut ch = vec![Arc::new(outer)];
        ch.extend(children);
        Some(ch)
    }

    /// Put `art` in layer `l` at `index` (at most its end) unclipped: a clipping mask on the layer
    /// becomes a clip group in it, holding the art it clipped. So does the isolation of a layer whose art
    /// blends, when `art` blends too (with the layers below) or goes under it. The layer's ruler guides stay last,
    /// outside the group.
    pub(super) fn add_unclipped(&mut self, l: &mut Node, index: usize, art: Vec<Arc<Node>>) {
        if art.is_empty() {
            return;
        }
        let isolate = std::mem::take(&mut l.isolate);
        let (own_blends, art_blends) = if isolate {
            let symbols = self.doc.symbol_boxes();
            let blends = |art: &[Arc<Node>]| Node::children_blend(art, &mut |n| n.blends_through_in(&symbols));
            (l.children().is_some_and(|own| blends(own)), blends(&art))
        } else {
            (false, false)
        };
        // With nothing that blends in the layer, its isolation changes nothing. Under the layer's own
        // art, `art` would be what that blends with.
        let apart = own_blends && (index == 0 || art_blends);
        if let NodeKind::Layer { children, clip, .. } = &mut l.kind
            && (*clip || apart)
        {
            let clip = std::mem::take(clip);
            let mut own = std::mem::take(children);
            let guides = own.split_off(Node::guide_run_start(&own));
            if let Some(mut group) = self.named("", NodeKind::Group { children: own, clip }) {
                group.isolate = isolate;
                children.push(Arc::new(group));
            }
            children.extend(guides);
        } else {
            l.isolate = isolate && !art_blends;
        }
        if let Some(ch) = l.children_mut() {
            let i = index.min(Node::guide_run_start(ch));
            ch.splice(i..i, art);
        }
    }

    fn clip_node(&mut self, cp: &usvg::ClipPath, ts: Affine) -> Option<Node> {
        if let Some(n) = self.clip_type(cp, ts) {
            return Some(n);
        }
        let (mut shapes, cut) = clip_shapes(cp, ts, &|p, m| self.clip_text(p, m), &|cp| self.clips(cp));
        if !cut {
            self.warn(CLIP_NOT_CUT.into());
        }
        let id = cp.id().to_string();
        if shapes.len() == 1 {
            let (bp, r) = shapes.pop()?;
            let kind = self.clip_shape(&bp, r, true)?;
            return self.named(&id, kind);
        }
        // SVG 1.1 §14.3.5: the clip is the union of the children's silhouettes, each under its own
        // clip-rule, so they don't cancel or share one rule: a group of them, which clips to that
        // union (`Node::clip_shapes`).
        let mut children = Vec::with_capacity(shapes.len());
        for (bp, r) in &shapes {
            let kind = self.clip_shape(bp, *r, false)?;
            children.push(Arc::new(Node::new(self.alloc_id()?, kind)));
        }
        if children.is_empty() {
            return None;
        }
        self.named(&id, NodeKind::Group { children, clip: false })
    }

    /// The glyph outlines, in the document, of the text a clip placeholder path `p` stands for (see
    /// [`text`]), whose user space `m` maps to the document; nothing when the text is hidden. `None`
    /// when `p` isn't a placeholder: in a clip path only its id tells (usvg paints clip path content
    /// black).
    fn clip_text(&self, p: &usvg::Path, m: Affine) -> Option<Vec<(BezPath, FillRule)>> {
        if p.id().is_empty() {
            return None;
        }
        let i = self.slots.find(p)?;
        let t = self.slots.texts.get(i)?;
        if !p.is_visible() {
            return Some(vec![]);
        }
        let mut bp = BezPath::clone(&*self.slots.outlines(i)?);
        bp.apply_affine(m * self.slots.inner(p) * t.obj.xf);
        let r = p.fill().map(|f| rule(f.rule())).unwrap_or_default();
        Some(if bp.elements().is_empty() { vec![] } else { vec![(bp, r)] })
    }

    /// Clip path `cp` (on an element whose user space `ts` maps to the document) as live type, when
    /// all it holds is one visible text that clips by the non-zero rule and has no clip path of its
    /// own: the text object with no fill or stroke, the same structure Make Clipping Mask produces
    /// for type.
    fn clip_type(&mut self, cp: &usvg::ClipPath, ts: Affine) -> Option<Node> {
        let mut m = ts * aff(cp.transform());
        let mut kids = cp.root().children();
        while let [usvg::Node::Group(g)] = kids
            && self.clip(g).is_none()
        {
            m *= aff(g.transform());
            kids = g.children();
        }
        let [usvg::Node::Path(p)] = kids else { return None };
        if p.id().is_empty() || !p.is_visible() || p.fill().is_some_and(|f| f.rule() == usvg::FillRule::EvenOdd) {
            return None;
        }
        // A text split into several objects clips by its outlines.
        let mut obj = self.slots.texts.get(self.slots.find(p)?).filter(|t| t.rest.is_empty())?.obj.clone();
        obj.xf = m * self.slots.inner(p) * obj.xf;
        let grow = text::size_scale(&obj, obj.xf);
        for run in &mut obj.runs {
            run.style.fill = Paint::None;
            run.style.stroke = Paint::None;
        }
        text::fold_scale(&mut obj, grow);
        self.named(cp.id(), NodeKind::Text(Box::new(obj)))
    }

    /// One clip path child: a path, or a compound path of its subpaths when it has several.
    fn clip_shape(&mut self, bp: &BezPath, r: FillRule, clipping: bool) -> Option<NodeKind> {
        let subs = PathData::from_bezpath(bp).subpaths;
        if subs.len() == 1 {
            return Some(NodeKind::Path { path: PathData::new(subs), rule: r, live: None, clipping, guide: false });
        }
        let mut children = Vec::with_capacity(subs.len());
        for sp in subs {
            let nid = self.alloc_id()?;
            children
                .push(Arc::new(Node::new(nid, NodeKind::Path { path: PathData::single(sp), rule: r, live: None, clipping: false, guide: false })));
        }
        Some(NodeKind::Compound { children, rule: r })
    }

    /// A usvg paint mapped by `m`.
    fn paint(&mut self, p: &usvg::Paint, m: Affine) -> Paint {
        let (kind, base, mut geom) = match p {
            usvg::Paint::Color(c) => return Paint::solid(Color::rgb8(c.red, c.green, c.blue)),
            usvg::Paint::Pattern(pt) => return self.pattern(pt, m),
            usvg::Paint::LinearGradient(lg) => {
                let geom = GradientGeom {
                    start: Point::new(lg.x1() as f64, lg.y1() as f64),
                    end: Point::new(lg.x2() as f64, lg.y2() as f64),
                    aspect: 1.0,
                    focal: None,
                };
                let base: &usvg::BaseGradient = lg;
                (GradientKind::Linear, base, geom)
            }
            usvg::Paint::RadialGradient(rg) => {
                if rg.fr().get() > 1e-4 {
                    self.warn(format!("gradient '{}': focal radius ignored", rg.id()));
                }
                let c = Point::new(rg.cx() as f64, rg.cy() as f64);
                let mut geom = GradientGeom { start: c, end: c + Vec2::new(rg.r().get() as f64, 0.0), aspect: 1.0, focal: None };
                // A focal point outside the circle is pulled inside it.
                geom.set_focal(Some(Point::new(rg.fx() as f64, rg.fy() as f64)));
                let base: &usvg::BaseGradient = rg;
                (GradientKind::Radial, base, geom)
            }
        };
        geom.transform(m * aff(base.transform()), kind);
        let mut gradient = self.gradient(kind, base);
        // `spreadMethod` is the gradient's spread; its stops run once along the vector.
        gradient.spread = match base.spread_method() {
            usvg::SpreadMethod::Pad => GradientSpread::Pad,
            usvg::SpreadMethod::Reflect => GradientSpread::Reflect,
            usvg::SpreadMethod::Repeat => GradientSpread::Repeat,
        };
        Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), angle: geom.angle_deg(), ..GradientPaint::new(gradient) }))
    }

    /// `<pattern>` → a pattern swatch painted with the pattern's tile placement. The swatch art is
    /// the pattern content clipped to the tile, as SVG draws it.
    fn pattern(&mut self, pt: &Arc<usvg::Pattern>, m: Affine) -> Paint {
        let r = pt.rect();
        let xf = m * aff(pt.transform()) * Affine::translate((r.x() as f64, r.y() as f64));
        let key = Arc::as_ptr(pt) as usize;
        self.uneven.place_pattern(key, xf);
        if let Some(made) = self.patterns.get(&key) {
            return made.clone().map_or(Paint::None, |pattern| Paint::Pattern { pattern, xf });
        }
        let tile = Rect::new(0.0, 0.0, r.width() as f64, r.height() as f64);
        let outer = self.uneven.enter_pattern(key);
        let (content, _) = self.shared_children(pt.root(), aff(pt.root().transform()), Count::Document);
        self.uneven.leave(outer);
        if content.is_empty() {
            self.patterns.insert(key, None);
            return Paint::None;
        }
        let clip =
            self.named("", NodeKind::Path { path: shapes::rectangle(tile), rule: FillRule::NonZero, live: None, clipping: true, guide: false });
        let Some(clip) = clip else { return Paint::None };
        let mut children = vec![Arc::new(clip)];
        children.extend(content);
        let art = self.named("", NodeKind::Group { children, clip: true });
        let Some(art) = art else { return Paint::None };
        // A pattern of another file is under an id made up for it, with its own as its label.
        let id = if made_up(pt.id()) { self.name_of(pt.id()) } else { pt.id() };
        let base = if id.is_empty() || made_up(id) { "Pattern" } else { id }.to_string();
        let names = &self.pattern_names;
        let name = unique_name(&base, &mut self.pattern_suffixes, |n| names.contains(n));
        self.pattern_names.insert(name.clone());
        let mut def = PatternDef::new(&name, vec![Arc::new(art)]);
        def.tile = tile;
        self.doc.patterns.push(def);
        self.patterns.insert(key, Some(name.clone()));
        Paint::Pattern { pattern: name, xf }
    }

    /// Keep a stroke that its mean width puts `off` from where SVG draws it ([`uneven_stroke`]), of the
    /// object with element id `id`.
    fn note_uneven(&mut self, off: f64, id: &str) {
        let name = Some(id).filter(|id| !id.is_empty() && !made_up(id)).map(|id| self.name_of(id).to_string());
        self.uneven.note(off, name);
    }

    /// The fill and stroke of `p` mapped by `m`.
    fn appearance(&mut self, p: &usvg::Path, m: Affine) -> (Appearance, FillRule) {
        let mut fill = None;
        let mut r = FillRule::NonZero;
        if let Some(f) = p.fill() {
            let paint = self.paint(f.paint(), m);
            let mut fl = FillLayer::new(paint);
            fl.opacity = f.opacity().get();
            r = rule(f.rule());
            fill = Some(AppearanceItem::Fill(fl));
        }
        let mut stroke = None;
        if let Some(s) = p.stroke() {
            // A non-scaling stroke is as wide on screen whatever `m` does: the path takes `m`, so a
            // stroke of that width in the document is exact.
            let scale = if self.non_scaling.contains(p.id()) {
                self.screen
            } else {
                // One that asked not to scale has a warning of its own ([`vector_effect::find`]). Rounding
                // alone makes no scale uneven.
                if !self.non_scaling_lost.contains(p.id()) && uneven_stroke::off_by(m, 2.0, 0.0) > 1e-6 * uneven_stroke::mean(m) {
                    let dash = if s.dasharray().is_some() { uneven_stroke::longest_dash(s, &bezpath(p.data(), Affine::IDENTITY), m) } else { 0.0 };
                    self.note_uneven(uneven_stroke::off_by(m, s.width().get().into(), dash), p.id());
                }
                m.determinant().abs().sqrt()
            };
            let paint = self.paint(s.paint(), m);
            let mut sl = StrokeLayer::new(paint, s.width().get() as f64 * scale);
            sl.opacity = s.opacity().get();
            sl.cap = match s.linecap() {
                usvg::LineCap::Butt => LineCap::Butt,
                usvg::LineCap::Round => LineCap::Round,
                usvg::LineCap::Square => LineCap::Square,
            };
            sl.join = match s.linejoin() {
                usvg::LineJoin::Miter | usvg::LineJoin::MiterClip => LineJoin::Miter,
                usvg::LineJoin::Round => LineJoin::Round,
                usvg::LineJoin::Bevel => LineJoin::Bevel,
            };
            sl.miter_limit = s.miterlimit().get() as f64;
            if let Some(d) = s.dasharray() {
                sl.dash = Some(Dash {
                    pattern: d.iter().map(|v| *v as f64 * scale).collect(),
                    offset: s.dashoffset() as f64 * scale,
                    align_corners: false,
                });
            }
            sl.keep_in_range();
            stroke = Some(AppearanceItem::Stroke(sl));
        }
        let items = match p.paint_order() {
            usvg::PaintOrder::FillAndStroke => [fill, stroke],
            usvg::PaintOrder::StrokeAndFill => [stroke, fill],
        };
        (Appearance { items: items.into_iter().flatten().collect(), ..Default::default() }, r)
    }

    /// The object path `p` makes under transform `acc`; `None` for one that isn't shown.
    pub(super) fn path(&mut self, p: &usvg::Path, acc: Affine) -> Option<Node> {
        if self.leaves_out(p) {
            return None;
        }
        let ellipse = if self.ellipses.contains(p.id()) { drawn_ellipse(p.data()) } else { None };
        let path = ellipse.map_or_else(|| PathData::from_bezpath(&bezpath(p.data(), acc)), |e| e.transformed(acc));
        if path.is_empty() {
            return None;
        }
        let (appearance, r) = self.appearance(p, acc);
        // Shared, so a compound path's subpaths don't each copy a gradient's stops.
        let appearance: vectorcraft_doc::Shared<Appearance> = appearance.into();
        let mut n = if path.subpaths.len() > 1 {
            // Multi-subpath SVG paths are compound paths (as in Illustrator).
            let mut children = Vec::with_capacity(path.subpaths.len());
            for sp in path.subpaths {
                let id = self.alloc_id()?;
                let mut c = Node::new(id, NodeKind::Path { path: PathData::single(sp), rule: r, live: None, clipping: false, guide: false });
                c.appearance = appearance.clone();
                children.push(Arc::new(c));
            }
            self.named(p.id(), NodeKind::Compound { children, rule: r })?
        } else {
            self.named(p.id(), NodeKind::Path { path, rule: r, live: None, clipping: false, guide: false })?
        };
        n.appearance = appearance;
        Some(n)
    }

    fn image(&mut self, i: &usvg::Image, acc: Affine) -> Option<Node> {
        let visible = i.is_visible();
        let (bytes, mime) = match i.kind() {
            usvg::ImageKind::SVG(_) if !visible => return None,
            usvg::ImageKind::SVG(tree) => return self.svg_image(tree, acc),
            kind => raster(kind)?,
        };
        let source = bytes;
        let pixel_size = || image_pixel_size(source, i);
        // A turned CMYK image is stored as the CMYK TIFF of its inks, the size of the PNG usvg got.
        let cmyk = self.files.stored(i.kind());
        let (bytes, mime) = match &cmyk {
            Some(tiff) => (tiff, "image/tiff"),
            None => (bytes, mime),
        };
        // A linked file keeps a preview; a placeholder is all a missing one has (its preview).
        let linked = self.files.linked(i.kind());
        let missing = linked.is_some_and(|l| l.missing);
        let link = linked.map(|l| l.link.clone());
        let key = self.image_key(source, bytes, link.as_ref().map(|l| l.path.as_str()));
        let stored = self.doc.images.contains_key(&key);
        if !visible {
            if !stored && !missing && !self.files.converted(i.kind()) {
                let blob = || ImageBlob { mime: mime.into(), bytes: bytes.clone(), proxy: None, file_font: Default::default() };
                self.hidden_images.entry(key).or_insert_with(|| (blob(), pixel_size()));
            }
            return None;
        }
        let (pw, ph) = pixel_size();
        if !stored {
            let blob = ImageBlob { mime: mime.into(), bytes: bytes.clone(), proxy: missing.then(|| bytes.clone()), file_font: Default::default() };
            let blob = if missing { blob } else { self.read_blob(blob, self.files.converted(i.kind()), link.is_some(), (pw, ph)) };
            self.doc.images.insert(key.clone(), blob);
        }
        let size = i.size();
        let xf = acc * Affine::scale_non_uniform(size.width() as f64 / pw as f64, size.height() as f64 / ph as f64);
        let mut node = self.named(
            i.id(),
            NodeKind::Image(Box::new(ImageObject { key, width: pw, height: ph, xf, link, placement: Default::default(), pixels: None })),
        )?;

        // `pixelated` is the Pixelated setting, and so are `crisp-edges` and `optimizeSpeed`, which
        // SVG export writes for a 1-bit image mask and the SVG renderer draws with nearest
        // sampling too.
        if matches!(i.rendering_mode(), usvg::ImageRendering::Pixelated | usvg::ImageRendering::CrispEdges | usvg::ImageRendering::OptimizeSpeed) {
            node.extras_mut().pixelated = true;
        }

        Some(node)
    }

    /// Checks the pixels of the hidden images and of those filters hold that no visible image shows,
    /// within what the visible images left of the budget, and warns if they can't be read or are too
    /// large to draw. Called once the art is imported.
    pub(super) fn check_hidden_images(&mut self) {
        if self.error.is_some() {
            return;
        }
        // Once there is a warning about pixels, reading more of them gives nothing new.
        let mut unreadable = self.warnings.iter().any(|w| w == UNREADABLE_PIXELS);
        for (key, (blob, size)) in std::mem::take(&mut self.hidden_images) {
            if self.doc.images.contains_key(&key) {
                continue;
            }
            if unreadable {
                self.past_decode_limit(&blob, size);
                continue;
            }
            let warnings = self.warnings.len();
            self.with_pixels_checked(blob, false, size);
            unreadable = self.warnings.iter().skip(warnings).any(|w| w == UNREADABLE_PIXELS);
        }
    }

    /// Whether `blob`, an image of `width` × `height` pixels, is too large to decode, told from its
    /// header. The renderer draws most such images at a reduced size
    /// ([`vectorcraft_render::reduced_size`]); warns about one that it does not draw.
    fn past_decode_limit(&mut self, blob: &ImageBlob, (width, height): (u32, u32)) -> bool {
        let pixels = u64::from(width) * u64::from(height);
        // A pixel takes at most 16 bytes decoded, so the header of a smaller image isn't read again.
        if pixels.saturating_mul(16) <= vectorcraft_doc::MAX_RASTER_ALLOC || !blob.exceeds_decode_limit() {
            return false;
        }
        if vectorcraft_render::reduced_size(&blob.bytes).is_none() {
            self.warn(TOO_LARGE_TO_DRAW.into());
        }
        true
    }

    /// Reads the pixels of `blob`: to check them, unless the import converted them already, and to
    /// make the preview of a linked image. The pass that looks for filter wrappers reads none
    /// ([`Self::discover_filter_wrappers`]).
    fn read_blob(&mut self, blob: ImageBlob, converted: bool, linked: bool, size: (u32, u32)) -> ImageBlob {
        if self.discovering {
            return blob;
        }
        if !converted {
            return self.with_pixels_checked(blob, linked, size);
        }
        if !linked {
            return blob;
        }
        #[cfg(test)]
        tests::PREVIEWS.set(tests::PREVIEWS.get() + 1);
        blob.with_proxy()
    }

    /// Checks the pixels and warns if they can't be read. Past the cumulative RGBA budget,
    /// only linked images that need a preview are checked. An image too large to decode is neither
    /// checked nor counted ([`Self::past_decode_limit`]).
    fn with_pixels_checked(&mut self, blob: ImageBlob, preview: bool, (width, height): (u32, u32)) -> ImageBlob {
        if self.past_decode_limit(&blob, (width, height)) {
            return blob;
        }
        let pixels = u64::from(width) * u64::from(height);
        let checked = self.checked.saturating_add(pixels.saturating_mul(4));
        let counted = checked <= vectorcraft_doc::MAX_RASTER_ALLOC;
        if !counted && (!preview || width.max(height) <= vectorcraft_doc::links::PROXY_SIZE) {
            return blob;
        }
        if counted {
            self.checked = checked;
        }
        #[cfg(test)]
        tests::PIXEL_CHECKS.set(tests::PIXEL_CHECKS.get() + 1);
        if let Some(read) = blob.clone().checked_with_proxy(preview) {
            return read;
        }
        self.warn(UNREADABLE_PIXELS.into());
        blob
    }

    /// The image key of the raster image usvg got as `source`, stored as `bytes` (the CMYK TIFF
    /// that replaces a turned CMYK image, else `source`), linked to `path` when it is linked. The
    /// bytes are hashed for the first image that shows `source`; the images after it that show
    /// the same bytes get the key kept for it.
    fn image_key(&mut self, source: &Arc<Vec<u8>>, bytes: &[u8], path: Option<&str>) -> String {
        let at = Arc::as_ptr(source) as usize;
        #[cfg(test)]
        let kept = !tests::UNKEPT.get();
        #[cfg(not(test))]
        let kept = true;
        if kept && let Some((_, key)) = self.image_keys.get(&at) {
            return key.clone();
        }
        #[cfg(test)]
        tests::IMAGE_HASHES.set(tests::IMAGE_HASHES.get() + 1);
        let key = match path {
            Some(path) => linked_key(bytes, path),
            None => format!("img-{:016x}", fnv1a(bytes)),
        };
        self.image_keys.insert(at, (source.clone(), key.clone()));
        key
    }

    /// An SVG shown as an image (a data URL or a linked file) → its art, `acc` mapping its size.
    /// Its ids are its own: they mean nothing in the SVG around it.
    fn svg_image(&mut self, tree: &usvg::Tree, acc: Affine) -> Option<Node> {
        if self.error.is_some() {
            return None;
        }
        let most = chunks::count(crate::MAX_NESTED_SVG_IMAGES);
        if self.nested_svg_images >= most {
            self.error = Some(SvgError::TooManyImages(most));
            return None;
        }
        self.nested_svg_images += 1;
        let outer = (
            std::mem::take(&mut self.links),
            std::mem::take(&mut self.hidden),
            std::mem::take(&mut self.uses),
            std::mem::take(&mut self.labels),
            std::mem::take(&mut self.non_scaling),
            std::mem::take(&mut self.non_scaling_lost),
            std::mem::take(&mut self.data),
            std::mem::take(&mut self.events),
            std::mem::take(&mut self.foreign),
            std::mem::take(&mut self.ellipses),
            std::mem::take(&mut self.unpainted),
            std::mem::take(&mut self.mixing),
            std::mem::take(&mut self.gradients),
            std::mem::take(&mut self.filter_metadata),
            std::mem::take(&mut self.filter_sources),
            std::mem::take(&mut self.mask_flags),
            std::mem::take(&mut self.knockouts),
            std::mem::take(&mut self.empty_layer_clip),
            std::mem::take(&mut self.sublayers),
            std::mem::take(&mut self.guide_layers),
            std::mem::take(&mut self.guide_marks),
            std::mem::take(&mut self.wanted),
        );
        super::files::Groups { mixing: self.mixing, gradients: self.gradients, filters: self.filter_metadata, filter_sources: self.filter_sources } =
            self.files.groups(tree);
        let art = self.group_node(tree.root(), acc, true);
        (
            self.links,
            self.hidden,
            self.uses,
            self.labels,
            self.non_scaling,
            self.non_scaling_lost,
            self.data,
            self.events,
            self.foreign,
            self.ellipses,
            self.unpainted,
            self.mixing,
            self.gradients,
            self.filter_metadata,
            self.filter_sources,
            self.mask_flags,
            self.knockouts,
            self.empty_layer_clip,
            self.sublayers,
            self.guide_layers,
            self.guide_marks,
            self.wanted,
        ) = outer;
        art
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::files::Files;
    use crate::import::filter_budget::MAX_KEPT_XML;
    use crate::import::text::TextSlots;
    use std::collections::{BTreeMap, HashMap, HashSet};
    use vectorcraft_doc::Document;

    /// An importer that has imported nothing yet.
    fn importer() -> Importer {
        Importer {
            doc: Document::new(100.0, 100.0),
            warnings: vec![],
            mask_flags: HashMap::new(),
            links: HashMap::new(),
            slots: TextSlots::default(),
            patterns: HashMap::new(),
            gradients: Arc::default(),
            labels: HashMap::new(),
            hidden: HashSet::new(),
            uses: HashMap::new(),
            symbols: HashMap::new(),
            symbol_names: HashMap::new(),
            symbol_suffixes: HashMap::new(),
            pattern_names: HashSet::new(),
            pattern_suffixes: HashMap::new(),
            filter_metadata: Arc::default(),
            filter_sources: HashMap::new(),
            filter_budget: Default::default(),
            files: Files::default(),
            image_keys: HashMap::new(),
            hidden_images: BTreeMap::new(),
            non_scaling: HashSet::new(),
            non_scaling_lost: HashSet::new(),
            uneven: super::uneven_stroke::Uneven::default(),
            data: HashMap::new(),
            events: HashMap::new(),
            foreign: HashMap::new(),
            sublayers: HashSet::new(),
            empty_layer_clip: None,
            sublayer_groups: HashSet::new(),
            guide_layers: HashSet::new(),
            guide_marks: HashMap::new(),
            marked_layers: HashMap::new(),
            filter_wrappers: HashSet::new(),
            imported_filters: HashSet::new(),
            knockouts: HashMap::new(),
            ellipses: HashSet::new(),
            mixing: HashSet::new(),
            unpainted: HashSet::new(),
            blending: HashMap::new(),
            screen: 1.0,
            converted_nodes: 0,
            max_nodes: 1000,
            error: None,
            nested_svg_images: 0,
            checked: 0,
            discovering: false,
            in_mask: None,
            wanted: HashSet::new(),
            found: HashMap::new(),
        }
    }

    /// Images whose pixels can't be read give the warning, and count as RGBA, while they fit
    /// `MAX_RASTER_ALLOC` together. Past it only a linked image that needs a preview is read, and
    /// it isn't counted. The image itself stays as it is.
    #[test]
    fn pixels_are_checked_within_one_allowance_for_all_images() {
        use vectorcraft_doc::{MAX_RASTER_ALLOC, links::PROXY_SIZE};
        const DAMAGED: &str = "images can't be shown: their pixels can't be read, and the files may be damaged";
        // The size of the image, is it linked?, the bytes counted before it and after it, and is
        // there a warning?
        for (what, (w, h), linked, before, after, warned) in [
            ("embedded, the first", (3, 2), false, 0, 24, true),
            ("embedded, the last that fits", (3, 2), false, MAX_RASTER_ALLOC - 24, MAX_RASTER_ALLOC, true),
            ("embedded, a byte too many", (3, 2), false, MAX_RASTER_ALLOC - 23, MAX_RASTER_ALLOC - 23, false),
            ("embedded, large", (PROXY_SIZE + 1, 1), false, MAX_RASTER_ALLOC, MAX_RASTER_ALLOC, false),
            ("linked, the first", (3, 2), true, 0, 24, true),
            ("linked, too small for a preview", (PROXY_SIZE, 1), true, MAX_RASTER_ALLOC, MAX_RASTER_ALLOC, false),
            ("linked, wide", (PROXY_SIZE + 1, 1), true, MAX_RASTER_ALLOC, MAX_RASTER_ALLOC, true),
            ("linked, tall", (1, PROXY_SIZE + 1), true, MAX_RASTER_ALLOC, MAX_RASTER_ALLOC, true),
        ] {
            let mut im = importer();
            im.checked = before;
            // The signature and the header of a PNG file, without its pixels.
            let header = png(w, h, 1)[..33].to_vec();
            let blob = im.with_pixels_checked(ImageBlob::new("image/png", header.clone()), linked, (w, h));
            assert_eq!(im.warnings, vec![DAMAGED; usize::from(warned)], "{what}");
            assert_eq!(im.checked, after, "{what}");
            assert_eq!(*blob.bytes, header, "{what}");
            assert!(blob.proxy.is_none(), "{what}");
        }
    }

    /// An image whose samples are too large to decode uses up none of the allowance, though its
    /// pixels fit it as RGBA: a small damaged image after it is still checked. One that the renderer
    /// reads a row at a time gives no warning, and one that it can't draw does, once.
    #[test]
    fn an_image_too_large_to_decode_is_not_counted_as_checked() {
        use vectorcraft_doc::MAX_RASTER_ALLOC;
        // The header of a PNG of 16-bit RGBA, which takes 8 bytes a pixel decoded and 4 as RGBA.
        let (w, h) = (16_384_u32, u32::try_from(MAX_RASTER_ALLOC / 4 / 16_384).unwrap());
        let mut deep = png(1, 1, 1)[..33].to_vec();
        deep[16..20].copy_from_slice(&w.to_be_bytes());
        deep[20..24].copy_from_slice(&h.to_be_bytes());
        deep[24..26].copy_from_slice(&[16, 6]);
        // An empty chunk of pixels: the renderer reads the rows of a PNG that isn't interlaced.
        deep.extend(*b"\0\0\0\0IDAT\0\0\0\0");
        let mut interlaced = deep.clone();
        interlaced[28] = 1;
        for (bytes, warnings) in [(deep, vec![]), (interlaced, vec![TOO_LARGE_TO_DRAW])] {
            let image = ImageBlob::new("image/png", bytes);
            assert!(image.exceeds_decode_limit());
            for linked in [false, true] {
                let mut im = importer();
                for _ in 0..2 {
                    let kept = im.with_pixels_checked(image.clone(), linked, (w, h));
                    assert_eq!((kept.bytes, im.checked), (image.bytes.clone(), 0), "linked {linked}");
                    assert_eq!(im.warnings, warnings, "linked {linked}");
                }
                im.with_pixels_checked(ImageBlob::new("image/png", png(3, 2, 1)[..33].to_vec()), linked, (3, 2));
                assert_eq!((im.warnings.last().map(String::as_str), im.checked), (Some(UNREADABLE_PIXELS), 24), "linked {linked}");
            }
            // The other images take the whole allowance, and one of them is damaged.
            let mut im = importer();
            im.checked = MAX_RASTER_ALLOC;
            im.warnings.push(UNREADABLE_PIXELS.into());
            im.hidden_images.insert("a".into(), (image, (w, h)));
            im.check_hidden_images();
            assert_eq!(im.warnings[1..], warnings, "hidden");
        }
    }

    /// Hidden images are checked once each, after the visible ones, which take the allowance first. One
    /// that a visible image shows too is not checked again.
    #[test]
    fn hidden_images_are_checked_after_the_visible_ones() {
        let (hidden, shown) = (data_url("image/png", &png(3, 3, 1)), data_url("image/png", &png(3, 3, 2)));
        let hide = |href: &str| format!(r#"<image href="{href}" width="9" height="9" visibility="hidden"/>"#);
        let show = format!(r#"<image href="{shown}" width="9" height="9"/>"#);
        let opts = crate::ImportOptions::default();
        for (what, body, checks) in [
            ("hidden twice", format!("{0}{0}{show}", hide(&hidden)), 2),
            ("hidden, then shown", format!("{}{show}", hide(&shown)), 1),
            ("shown, then hidden", format!("{show}{}", hide(&shown)), 1),
        ] {
            let (doc, warnings, checked) = import_counting_pixel_checks(&svg_of(&body), &opts);
            assert!(warnings.is_empty(), "{what}: {warnings:?}");
            assert_eq!((doc.images.len(), checked), (1, checks), "{what}");
        }

        let cut = |w: u32| ImageBlob::new("image/png", png(w, 1, 1)[..33].to_vec());
        for (left, warned) in [(7, 0), (8, 1)] {
            let mut im = importer();
            im.checked = vectorcraft_doc::MAX_RASTER_ALLOC - left;
            im.hidden_images.insert("a".into(), (cut(2), (2, 1)));
            im.check_hidden_images();
            assert_eq!(im.warnings.len(), warned, "{left} bytes left");
        }
    }

    #[test]
    fn svg_image_cap_sets_too_many_images_error() {
        let mut im = importer();
        im.nested_svg_images = crate::MAX_NESTED_SVG_IMAGES;
        let tree = usvg::Tree::from_str(r#"<svg xmlns="http://www.w3.org/2000/svg"/>"#, &usvg::Options::default()).unwrap();
        let res = im.svg_image(&tree, Affine::IDENTITY);
        assert!(res.is_none());
        assert!(matches!(im.error, Some(SvgError::TooManyImages(crate::MAX_NESTED_SVG_IMAGES))));
        assert_eq!(im.error.take().unwrap().to_string(), "the SVG expands to more than 256 nested SVG images");
        #[cfg(not(target_family = "wasm"))]
        {
            crate::chunks::with_at_least(2, || crate::chunks::reading("<svg/>", || im.svg_image(&tree, Affine::IDENTITY)));
            assert!(im.error.is_none(), "{:?}", im.error);
            assert_eq!(im.nested_svg_images, crate::MAX_NESTED_SVG_IMAGES + 1);
        }
    }

    /// A pattern gets its name from the names kept for the patterns made so far. The document's list
    /// is emptied after each one here, so a search of that list finds none of them.
    #[test]
    fn a_pattern_is_named_without_a_search_of_the_patterns_made() {
        let svg = svg_of(
            r##"<pattern id="p" width="4" height="4" patternUnits="userSpaceOnUse"><rect width="2" height="2"/></pattern>
            <rect width="9" height="9" fill="url(#p)"/>"##,
        );
        // Each tree has a pattern of its own with the id "p".
        let trees: [usvg::Tree; 3] = std::array::from_fn(|_| usvg::Tree::from_str(&svg, &usvg::Options::default()).unwrap());
        let mut im = importer();
        let names = trees.each_ref().map(|tree| {
            let Paint::Pattern { pattern, .. } = im.pattern(&tree.patterns()[0], Affine::IDENTITY) else { panic!("not a pattern") };
            assert_eq!(im.doc.patterns.pop().map(|p| p.name), Some(pattern.clone()));
            pattern
        });
        assert_eq!(names, ["p", "p 2", "p 3"]);
    }

    thread_local! {
        /// How many times this thread's imports hashed an image's bytes for its key.
        pub(super) static IMAGE_HASHES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        /// How many pixel checks this thread performs.
        pub(super) static PIXEL_CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        /// How many previews this thread makes of linked images that were converted.
        pub(super) static PREVIEWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        /// When set, this thread's imports hash the bytes of every image for its key, without
        /// the keys kept for earlier images.
        pub(super) static UNKEPT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    /// `svg` imported on this thread with `opts`, with image keys kept or not, and how many times
    /// image bytes were hashed for keys.
    fn import_counting(svg: &str, opts: &crate::ImportOptions, kept: bool) -> (Document, Vec<String>, usize) {
        UNKEPT.set(!kept);
        IMAGE_HASHES.set(0);
        let imported = crate::import::import(svg, opts, crate::MAX_NODES);
        UNKEPT.set(false);
        let (doc, warnings) = imported.unwrap();
        (doc, warnings, IMAGE_HASHES.get())
    }

    /// The image objects of `doc` in paint order.
    fn image_objects(doc: &Document) -> Vec<ImageObject> {
        let mut out = vec![];
        doc.walk(|n| {
            if let NodeKind::Image(im) = &n.kind {
                out.push((**im).clone());
            }
        });
        out
    }

    fn svg_of(body: &str) -> String {
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="200" height="200">{body}</svg>"#)
    }

    /// A marked custom filter folds onto a shadowed path after its shadow.
    #[test]
    fn a_marked_custom_filter_folds_onto_shadowed_art() {
        let svg = svg_of(
            r##"<defs>
              <filter id="shadow" x="-0.5" y="-0.5" width="2" height="2" color-interpolation-filters="sRGB"><feDropShadow dx="4" dy="5" stdDeviation="2"/></filter>
              <filter id="blur" data-vc-from-outline="true" color-interpolation-filters="sRGB"><feGaussianBlur stdDeviation="2 3"/></filter>
            </defs>
            <g filter="url(#blur)"><rect x="50" y="50" width="60" height="40" filter="url(#shadow)"/></g>"##,
        );
        let (doc, warnings) = crate::import_with_report(&svg).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        let mut filtered = vec![];
        doc.walk(|n| {
            if !n.appearance.effects.is_empty() {
                let ids = n.appearance.effects.iter().map(|e| e.id.as_str()).collect::<Vec<_>>();
                filtered.push((matches!(n.kind, NodeKind::Path { .. }), ids));
            }
        });
        assert_eq!(filtered, [(true, vec!["stylize.dropShadow", "svg.filter"])]);
    }

    /// A `w` × `h` PNG of pixels made from `seed`.
    fn png(w: u32, h: u32, seed: u32) -> Vec<u8> {
        let mut state = seed.wrapping_mul(2_654_435_761).wrapping_add(1);
        let img = image::RgbaImage::from_fn(w, h, |_, _| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let [r, g, b, _] = state.to_le_bytes();
            image::Rgba([r, g, b, 255])
        });
        let mut out = vec![];
        img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        out
    }

    fn data_url(mime: &str, bytes: &[u8]) -> String {
        format!("data:{mime};base64,{}", crate::base64_encode(bytes))
    }

    /// `svg` imported with `opts`, and how many images had their pixels read to check them.
    fn import_counting_pixel_checks(svg: &str, opts: &crate::ImportOptions) -> (Document, Vec<String>, usize) {
        PIXEL_CHECKS.set(0);
        let (doc, warnings) = crate::import::import(svg, opts, crate::MAX_NODES).unwrap();
        (doc, warnings, PIXEL_CHECKS.get())
    }

    /// A filter that links to a file is copied once for each effect that keeps it, and isn't copied for
    /// an object whose filters would hold more than the files of all objects may take.
    #[test]
    fn a_filter_is_copied_only_into_the_effects_that_keep_it() {
        let dir = std::env::temp_dir().join(format!("vectorcraft-svg-filter-copies-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let picture = png(90, 90, 1);
        std::fs::write(dir.join("a.png"), &picture).unwrap();
        let folder = dir.to_string_lossy();
        let read = |path: &str| Some((std::fs::read(path).ok()?, vectorcraft_doc::LinkInfo::new(path)));
        let opts = crate::ImportOptions { folder: Some(&folder), file: None, read: Some(&read) };
        let past = (64 << 20) / data_url("image/png", &picture).len() + 1;
        let filter = r#"<filter id="f"><feImage href="a.png"/><feComposite in2="SourceGraphic" operator="in"/></filter>"#;
        let found = [1, 3, past].map(|uses| {
            let body = format!(r#"{filter}<rect width="50" height="50" filter="{}"/>"#, "url(#f) ".repeat(uses));
            fx::COPIED.set(0);
            let (doc, _) = crate::import::import(&svg_of(&body), &opts, crate::MAX_NODES).unwrap();
            let mut effects = 0;
            doc.walk(|n| effects += n.appearance.effects.len());
            (effects, fx::COPIED.get())
        });
        let body = format!(r#"{filter}<rect width="50" height="50" filter="blur(1px) url(#f)"/>"#);
        fx::COPIED.set(0);
        let (doc, warnings) = crate::import::import(&svg_of(&body), &opts, crate::MAX_NODES).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(found, [(1, 1), (3, 3), (0, 0)]);
        doc.walk(|n| assert!(n.appearance.effects.is_empty()));
        assert_eq!(fx::COPIED.get(), 0);
        assert!(matches!(warnings.as_slice(), [w] if w.contains("isn't supported")), "{warnings:?}");
    }

    /// The XML of the filters in the objects' effects has a limit too when no filter links to a file. An
    /// object past it comes in without its filters, none of them copied, and with one warning. The object
    /// after it keeps its filter.
    #[test]
    fn the_xml_of_the_filters_objects_keep_has_a_limit() {
        let long = "x".repeat(65_000);
        let filter = format!(r#"<filter id="f"><!--{long}--><feTurbulence baseFrequency="0.05"/></filter>"#);
        let past = MAX_KEPT_XML / long.len() + 1;
        let rect = |uses: usize| format!(r#"<rect width="50" height="50" filter="{}"/>"#, "url(#f) ".repeat(uses));
        fx::COPIED.set(0);
        let svg = svg_of(&format!("{filter}{}{}", rect(past), rect(1)));
        let (doc, warnings) = crate::import::import(&svg, &Default::default(), crate::MAX_NODES).unwrap();
        let (mut rects, mut effects) = (0, 0);
        doc.walk(|n| {
            rects += usize::from(n.path_data().is_some());
            effects += n.appearance.effects.len();
        });
        assert_eq!((rects, effects, fx::COPIED.get()), (2, 1, 1));
        assert_eq!(warnings, [Past::Xml.warning()]);
        assert!(crate::import::is_loss(&warnings[0]));
    }

    /// A TIFF, embedded or linked, is stored as a PNG made from its pixels, which aren't read again
    /// to check them; the linked one has its preview. A PNG is checked.
    #[test]
    fn converted_images_skip_pixel_checks_and_linked_images_keep_previews() {
        let width = vectorcraft_doc::links::PROXY_SIZE + 1;
        let rgb = image::RgbImage::from_pixel(width, 2, image::Rgb([12, 34, 56]));
        let mut tiff = Vec::new();
        rgb.write_to(&mut std::io::Cursor::new(&mut tiff), image::ImageFormat::Tiff).unwrap();
        let read = |path: &str| path.ends_with("a.tiff").then(|| (tiff.clone(), vectorcraft_doc::LinkInfo::new(path)));
        let opts = crate::ImportOptions { folder: Some("/f"), file: None, read: Some(&read) };
        let cases = [(data_url("image/tiff", &tiff), 0, false), ("a.tiff".into(), 0, true), (data_url("image/png", &png(3, 2, 1)), 1, false)];
        for (href, checks, linked) in cases {
            let svg = svg_of(&format!(r#"<image href="{href}" width="100" height="100"/>"#));
            let (doc, warnings, actual) = import_counting_pixel_checks(&svg, &opts);
            assert!(warnings.is_empty(), "{warnings:?}");
            assert_eq!(actual, checks, "linked: {linked}");
            let objects = image_objects(&doc);
            assert_eq!(objects.len(), 1);
            let object = &objects[0];
            let blob = &doc.images[&object.key];
            assert_eq!(blob.mime, "image/png");
            assert_eq!(object.link.is_some(), linked);
            assert_eq!(blob.proxy.is_some(), linked);
        }
    }

    /// An SVG of the image `href` in a guide's layer in a filtered group, which the import goes through twice.
    fn in_filtered_guide_layer(href: &str) -> String {
        art_in_filtered_guide_layer(&format!(r#"<image href="{href}" width="20" height="20"/>"#))
    }

    /// An SVG of `art` in the layer [`in_filtered_guide_layer`] has.
    fn art_in_filtered_guide_layer(art: &str) -> String {
        svg_of(&format!(
            r#"<defs><filter id="Blur" filterUnits="userSpaceOnUse" x="0" y="0" width="100" height="100">
  <feGaussianBlur stdDeviation="2"/>
</filter></defs>
<metadata><vc:settings xmlns:vc="urn:vectorcraft:editing">
  <vc:guide orientation="vertical" position="12" layer="Destination"/>
</vc:settings></metadata>
<g id="Parent"><g filter="url(#Blur)"><g id="Destination" data-vc-layer="sublayer">
  {art}
</g></g></g>"#
        ))
    }

    /// A pattern converted twice there keeps its id as its name, without a number.
    #[test]
    fn filter_clip_discovery_takes_no_pattern_names() {
        let svg = art_in_filtered_guide_layer(
            r##"<pattern id="p" width="4" height="4" patternUnits="userSpaceOnUse"><rect width="2" height="2"/></pattern>
            <rect width="20" height="20" fill="url(#p)"/>"##,
        );
        let (doc, _) = crate::import::import(&svg, &Default::default(), crate::MAX_NODES).unwrap();
        let mut fills = vec![];
        doc.walk(|n| {
            if let Paint::Pattern { pattern, .. } = n.appearance.fill_paint() {
                fills.push(pattern);
            }
        });
        assert_eq!(fills, ["p"]);
        assert_eq!(doc.patterns.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["p"]);
    }

    /// An image converted twice, as a guide's layer in a filtered group is, has its pixels checked
    /// once.
    #[test]
    fn filter_clip_discovery_skips_embedded_image_pixel_checks() {
        let svg = in_filtered_guide_layer(&data_url("image/png", &png(3, 2, 1)[..33]));
        let (_, warnings, checks) = import_counting_pixel_checks(&svg, &Default::default());
        assert_eq!(checks, 1);
        let damaged = "images can't be shown: their pixels can't be read, and the files may be damaged";
        assert_eq!(warnings.iter().filter(|w| w.as_str() == damaged).count(), 1, "{warnings:?}");
    }

    /// A linked image large enough for a preview has its pixels read once there too, whether they are
    /// checked (a PNG) or were converted (a TIFF), and keeps its preview.
    #[test]
    fn filter_clip_discovery_reads_no_linked_previews() {
        let width = vectorcraft_doc::links::PROXY_SIZE + 1;
        let mut tiff = Vec::new();
        image::RgbImage::new(width, 2).write_to(&mut std::io::Cursor::new(&mut tiff), image::ImageFormat::Tiff).unwrap();
        for (file, bytes, reads) in [("a.png", png(width, 2, 1), (1, 0)), ("a.tiff", tiff, (0, 1))] {
            let read = |path: &str| path.ends_with(file).then(|| (bytes.clone(), vectorcraft_doc::LinkInfo::new(path)));
            let opts = crate::ImportOptions { folder: Some("/f"), file: None, read: Some(&read) };
            PREVIEWS.set(0);
            let (doc, _, checks) = import_counting_pixel_checks(&in_filtered_guide_layer(file), &opts);
            assert_eq!((checks, PREVIEWS.get()), reads, "{file}");
            let objects = image_objects(&doc);
            assert_eq!(objects.len(), 1, "{file}");
            assert!(doc.images[&objects[0].key].proxy.is_some(), "{file}");
        }
    }

    /// A damaged image that a filter used many times holds has its pixels checked once, also when an
    /// `<image>` before or after the filtered art shows it.
    #[test]
    fn images_in_filters_are_checked_once() {
        let href = data_url("image/png", &png(3, 2, 1)[..33]);
        let filter = format!(r#"<filter id="f"><feImage href="{href}"/><feComposite in2="SourceGraphic" operator="in"/></filter>"#);
        let filtered = r#"<rect width="20" height="20" filter="url(#f)"/>"#.repeat(3);
        let image = format!(r#"<image href="{href}" width="20" height="20"/>"#);
        for body in [filtered.clone(), format!("{image}{filtered}"), format!("{filtered}{image}")] {
            let (_, warnings, checks) = import_counting_pixel_checks(&svg_of(&format!("{filter}{body}")), &Default::default());
            assert_eq!(checks, 1, "{body}");
            assert_eq!(warnings, ["images can't be shown: their pixels can't be read, and the files may be damaged"], "{body}");
        }
    }

    /// The images filters hold are checked after those shown in the art, within what those leave of
    /// the bytes that checked images may take.
    #[test]
    fn a_later_image_gets_checked_before_a_filter_image() {
        let held = data_url("image/png", &png(3, 2, 1)[..33]);
        let filter = format!(r#"<filter id="f"><feImage href="{held}"/><feComposite in2="SourceGraphic" operator="in"/></filter>"#);
        let svg = svg_of(&format!(r#"{filter}<rect width="20" height="20" filter="url(#f)"/>"#));
        let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).unwrap();
        let [usvg::Node::Group(g)] = tree.root().children() else { panic!("one filtered group") };
        // Each image takes 24 bytes.
        for (left, checks, warnings) in [(24, 1, vec![]), (48, 2, vec![UNREADABLE_PIXELS])] {
            let mut im = importer();
            im.checked = vectorcraft_doc::MAX_RASTER_ALLOC - left;
            PIXEL_CHECKS.set(0);
            im.keep_filter_images(g.filters());
            assert_eq!((im.hidden_images.len(), PIXEL_CHECKS.get()), (1, 0));
            im.with_pixels_checked(ImageBlob::new("image/png", png(2, 3, 1)), false, (2, 3));
            im.check_hidden_images();
            assert_eq!(PIXEL_CHECKS.get(), checks, "{left} bytes left");
            assert_eq!(im.warnings, warnings, "{left} bytes left");
        }
    }

    /// A little-endian, uncompressed 1 × 1 CMYK TIFF of the inks `cmyk`.
    fn cmyk_tiff(cmyk: [u8; 4]) -> Vec<u8> {
        let entry = |tag: u16, kind: u16, count: u32, value: u32| {
            [&tag.to_le_bytes()[..], &kind.to_le_bytes(), &count.to_le_bytes(), &value.to_le_bytes()].concat()
        };
        let entries = 11u16;
        let bits_at = 8 + 2 + u32::from(entries) * 12 + 4;
        let data_at = bits_at + 8;
        let mut out = [b"II".as_slice(), &[0x2a, 0], &8u32.to_le_bytes(), &entries.to_le_bytes()].concat();
        for e in [
            entry(256, 4, 1, 1),
            entry(257, 4, 1, 1),
            entry(258, 3, 4, bits_at),
            entry(259, 3, 1, 1),
            entry(262, 3, 1, 5),
            entry(273, 4, 1, data_at),
            entry(274, 3, 1, 1),
            entry(277, 3, 1, 4),
            entry(278, 4, 1, 1),
            entry(279, 4, 1, 4),
            entry(284, 3, 1, 1),
        ] {
            out.extend(e);
        }
        out.extend(0u32.to_le_bytes());
        for _ in 0..4 {
            out.extend(8u16.to_le_bytes());
        }
        assert_eq!(out.len(), data_at as usize);
        out.extend(cmyk);
        out
    }

    /// `svg` imported with `opts` hashes image bytes `hashes` times for keys, and once for each
    /// image without kept keys; both imports give the same document and warnings.
    fn same_as_hashing_every_image(svg: &str, opts: &crate::ImportOptions, hashes: usize) -> (Document, Vec<String>) {
        let (doc, warnings, n) = import_counting(svg, opts, true);
        let (every, every_warnings, every_n) = import_counting(svg, opts, false);
        assert_eq!(every_n, image_objects(&every).len(), "without kept keys, each image is hashed");
        assert_eq!(n, hashes, "image bytes hashed for keys");
        assert_eq!(warnings, every_warnings);
        assert_eq!(image_objects(&doc), image_objects(&every), "the same image objects");
        assert_eq!(doc.images, every.images, "the same stored images");
        assert!(doc == every, "the same document");
        (doc, warnings)
    }

    /// Every `<use>` of one image, and every `<image>` with the same data URL, shows bytes usvg
    /// got once: they are hashed once, and every image has the key of the image's bytes.
    #[test]
    fn an_image_shown_many_times_is_hashed_once() {
        let png = png(3, 2, 1);
        let href = data_url("image/png", &png);
        let uses: String = (0..6).map(|i| format!(r##"<use href="#p" x="{}"/>"##, i * 10)).collect();
        let inline: String = (0..6).map(|i| format!(r#"<image href="{href}" x="{}" width="3" height="2"/>"#, i * 10)).collect();
        for body in [format!(r#"<defs><image id="p" href="{href}" width="3" height="2"/></defs>{uses}"#), inline] {
            let (doc, warnings) = same_as_hashing_every_image(&svg_of(&body), &crate::ImportOptions::default(), 1);
            assert!(warnings.is_empty(), "{warnings:?}");
            let objects = image_objects(&doc);
            assert_eq!(objects.len(), 6);
            let key = format!("img-{:016x}", fnv1a(&png));
            assert!(objects.iter().all(|o| o.key == key && o.link.is_none() && (o.width, o.height) == (3, 2)), "{objects:?}");
            assert_eq!(doc.images.keys().collect::<Vec<_>>(), [&key]);
            assert_eq!((doc.images[&key].mime.as_str(), &**doc.images[&key].bytes, doc.images[&key].proxy.is_none()), ("image/png", &png[..], true));
        }
    }

    /// One image is hashed once; two images of different bytes twice, with keys of their own; two
    /// data URLs written differently that hold the same bytes are hashed once each, and share the
    /// key and the stored image of those bytes.
    #[test]
    fn each_buffer_of_image_bytes_is_hashed_once() {
        let (a, b) = (png(2, 2, 1), png(2, 2, 2));
        let image = |href: &str| format!(r#"<image href="{href}" width="2" height="2"/>"#);
        let opts = crate::ImportOptions::default();
        let (doc, _) = same_as_hashing_every_image(&svg_of(&image(&data_url("image/png", &a))), &opts, 1);
        assert_eq!(image_objects(&doc)[0].key, format!("img-{:016x}", fnv1a(&a)));
        let two = [image(&data_url("image/png", &a)), image(&data_url("image/png", &b)), image(&data_url("image/png", &a))].concat();
        let (doc, _) = same_as_hashing_every_image(&svg_of(&two), &opts, 2);
        let keys: Vec<String> = image_objects(&doc).into_iter().map(|o| o.key).collect();
        assert_eq!(keys, [format!("img-{:016x}", fnv1a(&a)), format!("img-{:016x}", fnv1a(&b)), format!("img-{:016x}", fnv1a(&a))]);
        assert_eq!(doc.images.len(), 2);
        let spelled = [image(&data_url("image/png", &a)), image(&data_url("image/png;x=y", &a))].concat();
        let (doc, _) = same_as_hashing_every_image(&svg_of(&spelled), &opts, 2);
        let keys: Vec<String> = image_objects(&doc).into_iter().map(|o| o.key).collect();
        assert_eq!(keys, [format!("img-{:016x}", fnv1a(&a)), format!("img-{:016x}", fnv1a(&a))]);
        assert_eq!(doc.images.len(), 1);
    }

    /// Every image of one linked file, or of one missing file, is hashed once: the file is read
    /// once, and every image has the key of its bytes and its path, with its link.
    #[test]
    fn a_linked_or_missing_file_shown_many_times_is_hashed_once() {
        let png = png(4, 2, 3);
        let reads = std::sync::atomic::AtomicUsize::new(0);
        let read = |path: &str| {
            reads.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            path.ends_with("a.png").then(|| (png.clone(), vectorcraft_doc::LinkInfo::new(path)))
        };
        let opts = crate::ImportOptions { folder: Some("/f"), file: None, read: Some(&read) };
        for (name, missing) in [("a.png", false), ("gone.png", true)] {
            let body: String = (0..5).map(|i| format!(r#"<image href="{name}" x="{}" width="4" height="2"/>"#, i * 10)).collect();
            reads.store(0, std::sync::atomic::Ordering::Relaxed);
            let (doc, warnings) = same_as_hashing_every_image(&svg_of(&body), &opts, 1);
            assert_eq!(reads.load(std::sync::atomic::Ordering::Relaxed), 2, "{name}: one read for each of the two imports");
            assert_eq!(warnings.iter().any(|w| w.contains(name)), missing, "{name}: {warnings:?}");
            let objects = image_objects(&doc);
            assert_eq!(objects.len(), 5);
            let path = objects[0].link.as_ref().expect("linked").path.clone();
            assert!(path.ends_with(name), "{path}");
            let stored = doc.images[&objects[0].key].clone();
            assert_eq!(objects[0].key, linked_key(&stored.bytes, &path), "{name}");
            assert!(objects.iter().all(|o| o.key == objects[0].key && o.link.as_ref().is_some_and(|l| l.path == path)), "{name}");
            assert_eq!(doc.images.len(), 1);
            assert_eq!(*stored.bytes == png, !missing, "{name}: the file's bytes, or a placeholder");
            assert_eq!(stored.is_proxy(), missing, "{name}");
        }
    }

    /// A CMYK TIFF shown many times is stored as a CMYK TIFF and hashed once, its key that of the
    /// stored TIFF.
    #[test]
    fn a_cmyk_image_shown_many_times_is_hashed_once() {
        let tif = cmyk_tiff([255, 0, 0, 0]);
        let href = data_url("image/tiff", &tif);
        let uses: String = (0..4).map(|i| format!(r##"<use href="#p" x="{}"/>"##, i * 10)).collect();
        let body = format!(r#"<defs><image id="p" href="{href}" width="10" height="10"/></defs>{uses}"#);
        let (doc, _) = same_as_hashing_every_image(&svg_of(&body), &crate::ImportOptions::default(), 1);
        let objects = image_objects(&doc);
        assert_eq!(objects.len(), 4);
        let blob = &doc.images[&objects[0].key];
        assert_eq!(blob.mime, "image/tiff");
        assert!(blob.cmyk().is_some(), "stored with its inks");
        assert_eq!(objects[0].key, format!("img-{:016x}", fnv1a(&blob.bytes)));
        assert!(objects.iter().all(|o| o.key == objects[0].key));
    }

    /// A CMYK TIFF without the memory for its inks is left out, not shown as RGB without them.
    #[test]
    fn a_cmyk_image_without_the_memory_for_its_inks_is_left_out() {
        let href = data_url("image/tiff", &cmyk_tiff([255, 0, 0, 0]));
        let svg = svg_of(&format!(r#"<image href="{href}" width="10" height="10"/><rect width="5" height="5"/>"#));
        let read = |room| {
            let (doc, warnings) =
                vectorcraft_doc::cmyk::with_image_room(room, || crate::import::import(&svg, &crate::ImportOptions::default(), crate::MAX_NODES))
                    .unwrap();
            let kept = image_objects(&doc).iter().map(|o| doc.images[&o.key].is_cmyk()).collect::<Vec<_>>();
            let noted = warnings.iter().any(|w| w == "images were left out: they are too large for the available memory");
            (kept, noted, doc.node_count())
        };
        let (left_out, noted, nodes) = read(3);
        assert!(left_out.is_empty(), "{left_out:?}");
        assert!(noted, "with a warning");
        assert!(nodes >= 2, "the rectangle after it is read");
        let (kept, noted, _) = read(usize::MAX);
        assert_eq!(kept, [true], "with the memory, it keeps its inks");
        assert!(!noted, "and nothing is left out");
    }

    /// Without the memory for its pixels, a CMYK or a fax TIFF an SVG holds is left out, and one
    /// it links to is a placeholder whose warning says it is too large, not that VectorCraft
    /// doesn't read it. A damaged fax TIFF isn't called too large.
    #[test]
    fn a_tiff_without_the_memory_for_its_pixels_is_called_too_large_linked_or_not() {
        const LEFT_OUT: &str = "images were left out: they are too large for the available memory";
        const UNREADABLE: &str = "images were left out: their data URLs are damaged, or hold no image VectorCraft reads";
        const TOO_LARGE: &str = "linked image 'a.tif' is too large for the available memory: a placeholder keeps its place until it is relinked";
        const NOT_READ: &str = "linked image 'a.tif' is not an image VectorCraft reads: a placeholder keeps its place until it is relinked";
        // For each image imported, is it a placeholder?; and the warnings about images not shown.
        let import = |file: &[u8], linked: bool, room: usize| {
            let href = if linked { "a.tif".to_string() } else { data_url("image/tiff", file) };
            let svg = svg_of(&format!(r#"<image href="{href}" width="10" height="10"/><rect width="5" height="5"/>"#));
            let read = |path: &str| path.ends_with("a.tif").then(|| (file.to_vec(), vectorcraft_doc::LinkInfo::new(path)));
            let opts = crate::ImportOptions { folder: Some("/f"), file: None, read: Some(&read) };
            let (doc, mut warnings) = vectorcraft_doc::cmyk::with_image_room(room, || crate::import::import(&svg, &opts, crate::MAX_NODES)).unwrap();
            warnings.retain(|w| w.contains("left out") || w.contains("placeholder"));
            (image_objects(&doc).iter().map(|o| doc.images[&o.key].is_proxy()).collect::<Vec<_>>(), warnings)
        };
        let rows = [vec![true, false], vec![false, true]];
        let fax = vectorcraft_testkit::tiff::group3(&vectorcraft_testkit::tiff::Group3 {
            rows: &rows,
            compression: 2,
            t4_options: 0,
            photometric: 0,
            fill_order: 1,
            rows_per_strip: 2,
            tile: None,
            rtc: false,
        });
        // The bytes of the largest buffer: 4 inks of one pixel, and the RGBA of 2 × 2 pixels.
        for (what, file, need) in [("CMYK", cmyk_tiff([255, 0, 0, 0]), 4), ("fax", fax.clone(), 16)] {
            assert_eq!(import(&file, false, need - 1), (vec![], vec![LEFT_OUT.to_string()]), "{what}: held");
            assert_eq!(import(&file, true, need - 1), (vec![true], vec![TOO_LARGE.to_string()]), "{what}: linked");
            for linked in [false, true] {
                assert_eq!(import(&file, linked, usize::MAX), (vec![false], vec![]), "{what}: read with the memory, linked: {linked}");
            }
        }
        // StripByteCounts is the ninth entry, its value at offset 114: the strip has no data.
        let mut damaged = fax;
        assert_eq!(damaged[106..108], 279u16.to_le_bytes(), "StripByteCounts");
        damaged[114..118].fill(0);
        assert_eq!(import(&damaged, false, usize::MAX), (vec![], vec![UNREADABLE.to_string()]), "damaged: held");
        assert_eq!(import(&damaged, true, usize::MAX), (vec![true], vec![NOT_READ.to_string()]), "damaged: linked");
    }

    /// This thread's CPU time in seconds where the system reports it, else the time since a first
    /// call.
    fn cpu_seconds() -> f64 {
        static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        let schedstat = std::fs::read_to_string("/proc/thread-self/schedstat").ok();
        match schedstat.as_deref().and_then(|s| s.split_whitespace().next()?.parse::<f64>().ok()) {
            Some(ns) => ns / 1e9,
            None => START.get_or_init(std::time::Instant::now).elapsed().as_secs_f64(),
        }
    }

    /// The import's time for one PNG data URL shown by many `<use>` elements, hashing every image
    /// and keeping keys alternating in one process: `cargo test --release -p vectorcraft-svg --lib
    /// importer::tests::image_key_timing -- --ignored --nocapture`.
    #[test]
    #[ignore = "timing, run by hand"]
    fn image_key_timing() {
        for (side, uses) in [(512, 100), (1024, 500)] {
            let png = png(side, side, 7);
            let refs: String = (0..uses).map(|i| format!(r##"<use href="#p" transform="translate({} {})"/>"##, i % 20, i / 20)).collect();
            let svg = svg_of(&format!(r#"<defs><image id="p" href="{}" width="10" height="10"/></defs>{refs}"#, data_url("image/png", &png)));
            let run = |kept: bool| {
                let t = cpu_seconds();
                let (doc, _, _) = import_counting(&svg, &crate::ImportOptions::default(), kept);
                let spent = cpu_seconds() - t;
                assert_eq!(image_objects(&doc).len(), uses);
                spent
            };
            run(false);
            run(true);
            let (mut every, mut kept) = (vec![], vec![]);
            for round in 0..7 {
                if round % 2 == 0 {
                    every.push(run(false));
                    kept.push(run(true));
                } else {
                    kept.push(run(true));
                    every.push(run(false));
                }
            }
            let median = |v: &mut Vec<f64>| {
                v.sort_by(f64::total_cmp);
                v[v.len() / 2]
            };
            let ms = |v: &[f64]| v.iter().map(|s| format!("{:.1}", s * 1e3)).collect::<Vec<_>>().join(" ");
            println!("{uses} uses of a {} byte PNG: every image {} ms, kept {} ms", png.len(), ms(&every), ms(&kept));
            println!("{uses} uses: median every image {:.1} ms, kept {:.1} ms", median(&mut every) * 1e3, median(&mut kept) * 1e3);
        }
    }
}
