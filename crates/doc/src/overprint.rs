//! Overprinting: each fill and stroke (and each character's fill and stroke) can print its inks
//! over the inks below instead of knocking them out ([`crate::FillLayer::overprint`]).
//! Edit → Edit Colors → Overprint Black sets it on black fills and strokes ([`OverprintBlack`]).

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::ControlFlow;
use std::sync::Arc;

use vectorcraft_color::{BlendMode, Color, GradientKind, GradientStop, Paint};

use crate::{AppearanceItem, Document, ImageBlob, Node, NodeId, NodeKind, StrokeLayer};

/// `Document.unknown` key of files from before per-fill/stroke overprint: the ids of objects
/// marked Overprint Black ([`Document::migrate_overprint_black`]).
pub const LEGACY_OVERPRINT_KEY: &str = "overprintBlack";

/// The most objects of symbol art that [`Document::used_placements`] looks at as instances repaint it. Instances in one
/// another multiply the looks of an art; past this it is looked at as its symbol has it.
const MAX_CHANGED_OBJECTS: usize = 100_000;

/// Black ink of at least `min_k` (0..1): CMYK with that much K and, unless `rich`, no cyan,
/// magenta or yellow; or a grey that dark. RGB and Lab colours are never black ink.
pub fn is_black_ink(c: &Color, min_k: f32, rich: bool) -> bool {
    const E: f32 = 0.005;
    match *c {
        Color::Cmyk { c, m, y, k } => k >= min_k - E && (rich || (c <= E && m <= E && y <= E)),
        Color::Gray { k } => k >= min_k - E,
        Color::Rgb { .. } | Color::Lab { .. } => false,
    }
}

/// Edit → Edit Colors → Overprint Black: which fills and strokes count as black, and whether
/// they start or stop overprinting.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverprintBlack {
    /// Remove overprinting instead of adding it.
    pub remove: bool,
    /// Minimum black ink, 0..1.
    pub min_k: f32,
    pub fill: bool,
    pub stroke: bool,
    /// Include Blacks with CMY: rich blacks count too.
    pub rich: bool,
    /// Include Spot Blacks: colours linked to a spot swatch count too.
    pub spot: bool,
}

impl Default for OverprintBlack {
    fn default() -> Self {
        Self { remove: false, min_k: 1.0, fill: true, stroke: true, rich: false, spot: false }
    }
}

impl OverprintBlack {
    /// Whether `p` is black: a solid color (linked to one of the spot swatches `spots` only with
    /// [`Self::spot`]), a gradient whose every stop is, or a freeform gradient with color points
    /// whose every point is (it draws from its points, not its stops).
    fn black(&self, p: &Paint, spots: &[String]) -> bool {
        let ink = |color: &Color, swatch: &Option<String>| {
            (self.spot || !swatch.as_ref().is_some_and(|s| spots.contains(s))) && is_black_ink(color, self.min_k, self.rich)
        };
        match p {
            Paint::Solid { color, swatch, .. } => ink(color, swatch),
            // Only a freeform gradient draws its points; another kind draws its stops whatever it holds.
            Paint::Gradient(g) => match g.freeform.as_ref().filter(|f| g.gradient.kind == GradientKind::Freeform && !f.points.is_empty()) {
                Some(f) => f.points.iter().all(|pt| is_black_ink(&pt.color, self.min_k, self.rich)),
                // Without points of its own a freeform gradient places them from its stops.
                None => !g.gradient.stops.is_empty() && g.gradient.stops.iter().all(|s| ink(&s.color, &s.swatch)),
            },
            _ => false,
        }
    }

    /// Whether [`Self::fill`] or [`Self::stroke`] covers `it` and its paint is [`Self::black`]. A
    /// piece of a gradient mesh that mixes one of the spot swatches `spots`
    /// ([`crate::FillLayer::mesh_inks`]) counts as linked to it.
    fn black_item(&self, it: &crate::AppearanceItem, spots: &[String]) -> bool {
        let linked = |n: &str| spots.iter().any(|s| s == n);
        let mixes_spot = |f: &crate::FillLayer| f.mesh_inks.as_ref().is_some_and(|m| m.of(&f.paint).is_some() && m.links(linked));
        (if it.is_fill() { self.fill } else { self.stroke })
            && self.black(it.paint(), spots)
            && (self.spot || !matches!(it, crate::AppearanceItem::Fill(f) if mixes_spot(f)))
    }

    /// Set (or clear) the overprint of `n`'s own black fills and strokes, its characters' and,
    /// for a colorized image, its color's.
    /// `spots`: the document's spot swatch names ([`Document::spot_names`]). Returns whether
    /// anything changed.
    pub fn apply(&self, n: &mut Node, spots: &[String]) -> bool {
        let on = !self.remove;
        let mut changed = false;
        let mut set = |flag: &mut bool| {
            changed |= *flag != on;
            *flag = on;
        };
        for it in &mut n.appearance.items {
            if self.black_item(it, spots) {
                set(it.overprint_mut());
            }
        }
        if let NodeKind::Text(t) = &mut n.kind {
            for r in &mut t.runs {
                if self.fill && self.black(&r.style.fill, spots) {
                    set(&mut r.style.overprint_fill);
                }
                if self.stroke && self.black(&r.style.stroke, spots) {
                    set(&mut r.style.overprint_stroke);
                }
            }
        }
        if self.colorize_black(n, spots) {
            set(&mut n.extras_mut().colorize_overprint);
        }
        changed
    }

    /// Whether `n` is an image colorized with a black color that [`Self::fill`] covers: the color
    /// of a gray or 1-bit image is its fill ([`crate::NodeExtras::colorize`]).
    fn colorize_black(&self, n: &Node, spots: &[String]) -> bool {
        self.fill && matches!(n.kind, NodeKind::Image(_)) && n.extras().colorize.as_deref().is_some_and(|p| self.black(p, spots))
    }

    /// [`Self::apply`] to every node of `a`'s subtree, copying only the nodes on the way to those
    /// that change. Returns whether anything changed.
    pub fn apply_deep(&self, a: &mut Arc<Node>, spots: &[String]) -> bool {
        match self.marked(a, spots) {
            Some(n) => {
                *a = n;
                true
            }
            None => false,
        }
    }

    /// `n`'s subtree with [`Self::apply`] done to each node, when that changes anything (`None`
    /// otherwise). Each node is visited once, and only the nodes on the way to a change are copied.
    fn marked(&self, n: &Arc<Node>, spots: &[String]) -> Option<Arc<Node>> {
        let members: Vec<(usize, Arc<Node>)> =
            n.children().into_iter().flatten().enumerate().filter_map(|(i, c)| Some((i, self.marked(c, spots)?))).collect();
        if members.is_empty() && !self.changes(n, spots) {
            return None;
        }
        let mut copy = Arc::clone(n);
        let m = Arc::make_mut(&mut copy);
        self.apply(m, spots);
        if let Some(children) = m.children_mut() {
            for (i, c) in members {
                if let Some(slot) = children.get_mut(i) {
                    *slot = c;
                }
            }
        }
        Some(copy)
    }

    /// Whether [`Self::apply`] changes a fill, stroke or character of `n` itself.
    fn changes(&self, n: &Node, spots: &[String]) -> bool {
        let on = !self.remove;
        let item = |it: &crate::AppearanceItem| it.overprint() != on && self.black_item(it, spots);
        let run = |r: &crate::TextRun| {
            (self.fill && r.style.overprint_fill != on && self.black(&r.style.fill, spots))
                || (self.stroke && r.style.overprint_stroke != on && self.black(&r.style.stroke, spots))
        };
        n.appearance.items.iter().any(item)
            || matches!(&n.kind, NodeKind::Text(t) if t.runs.iter().any(run))
            || (n.extras().colorize_overprint != on && self.colorize_black(n, spots))
    }
}

impl Node {
    /// Whether any fill or stroke of this subtree overprints (characters' aside).
    pub fn has_overprint(&self) -> bool {
        self.appearance.items.iter().any(|i| i.overprint())
            || matches!(&self.kind, NodeKind::Text(t) if t.type_path_appearance().is_some_and(|a| a.items.iter().any(|i| i.overprint())))
            || self.colorize_overprints()
            || self.children().is_some_and(|c| c.iter().any(|c| c.has_overprint()))
    }

    /// Whether this is an image colorized with a color ([`crate::NodeExtras::colorize`]) that
    /// overprints ([`crate::NodeExtras::colorize_overprint`]).
    pub fn colorize_overprints(&self) -> bool {
        let e = self.extras();
        matches!(self.kind, NodeKind::Image(_)) && e.colorize_overprint && e.colorize.as_deref().is_some_and(|p| !p.is_none())
    }

    /// Whether this is an image colorized with a color ([`crate::NodeExtras::colorize`]) that is
    /// opaque ([`crate::NodeExtras::colorize_opaque`]): its white pixels knock out instead of
    /// being clear.
    pub fn colorize_opaque(&self) -> bool {
        let e = self.extras();
        matches!(self.kind, NodeKind::Image(_)) && e.colorize_opaque && e.colorize.as_deref().is_some_and(|p| !p.is_none())
    }

    /// Whether this opaque colorized image ([`Self::colorize_opaque`]) that overprints
    /// ([`Self::colorize_overprints`]) draws its white pixels clear on the canvas while Overprint
    /// Preview is off ([`crate::NodeExtras::colorize_clear_on_screen`]).
    pub fn colorize_clear_on_screen(&self) -> bool {
        self.extras().colorize_clear_on_screen && self.colorize_opaque() && self.colorize_overprints()
    }
}

/// Whether fill or stroke row `i` of an image draws: it is visible, has a paint and an opacity
/// above 0 (a stroke a width too) and a visible Convert to Shape or Outline Object, which gives a
/// row on an image a shape of its own ([`crate::Effect::gives_image_shape`]).
pub fn image_row_draws(i: &crate::AppearanceItem) -> bool {
    let width = match i {
        crate::AppearanceItem::Stroke(s) => s.width > 0.0,
        crate::AppearanceItem::Fill(_) => true,
    };
    i.visible() && i.opacity() > 0.0 && !i.paint().is_none() && width && i.effects().iter().any(crate::Effect::gives_image_shape)
}

/// Whether paint `paint` of blend mode `blend` darkens when `overprint` asks it to: with the
/// Normal blend, and not a white that `discard_white` knocks out ([`DiscardWhite::discards`]).
fn darkens(overprint: bool, blend: BlendMode, paint: &Paint, discard_white: &DiscardWhite) -> bool {
    overprint && blend == BlendMode::Normal && !discard_white.discards(paint)
}

/// [`darkens`] for stroke `l` of `n`. One in such a white darkens too when the marks of its brush decide (`by_marks`):
/// they are not in the color of the stroke, and each of their paints overprints or knocks out by itself.
fn stroke_darkens(n: &Node, l: &crate::StrokeLayer, discard_white: &DiscardWhite, by_marks: &impl Fn(&Node, &crate::StrokeLayer) -> bool) -> bool {
    l.overprint && l.blend == BlendMode::Normal && (!discard_white.discards(&l.paint) || (l.brush.is_some() && by_marks(n, l)))
}

/// Whether a file that keeps overprints marks an overprinting fill or stroke of blend mode `mode`, or the
/// overprinting color of an image in it. The canvas draws one in another mode than Normal in that mode
/// only. Spot inks take some modes as Normal ([`BlendMode::on_spot_ink`]), and there the paint
/// still overprints them.
pub fn mode_overprints(mode: BlendMode) -> bool {
    mode.on_spot_ink() == BlendMode::Normal
}

/// The effects that only move or reshape what an object draws, keeping its own colors, besides
/// those whose ids start with `warp.`, `convertToShape.` or `addon.path.` ([`reshapes_only`]).
const RESHAPING_EFFECTS: [&str; 12] = [
    "distort.freeDistort",
    "distort.puckerBloat",
    "distort.roughen",
    "distort.transform",
    "distort.tweak",
    "distort.twist",
    "distort.zigZag",
    "path.offsetPath",
    "path.outlineObject",
    "path.outlineStroke",
    "stylize.roundCorners",
    "stylize.scribble",
];

/// Whether effect `id` only moves or reshapes what an object draws ([`RESHAPING_EFFECTS`]).
/// Any other effect (a shadow, a glow, a raster effect, a color adjustment, a plug-in effect)
/// paints colors of its own.
pub fn reshapes_only(id: &str) -> bool {
    ["warp.", "convertToShape.", "addon.path."].iter().any(|p| id.starts_with(p))
        || RESHAPING_EFFECTS.contains(&id)
        || crate::open_fills::is_part_effect(id)
}

/// Whether `n` is an image with no pixels of its own and a colorize paint.
pub fn is_colorized_image(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Image(ref im) if im.pixels.is_none()) && n.extras().colorize.is_some()
}

/// The key of the pixels colorized image `n` shows in `images`: its color mask's when the mask
/// was made for it and is there ([`Document::shown_image`]), else its own. `None` for any other
/// node.
pub fn colorized_shown_key(n: &Node, images: &BTreeMap<String, ImageBlob>) -> Option<String> {
    match &n.kind {
        NodeKind::Image(im) if is_colorized_image(n) => {
            let mask = Document::color_mask_of(n).filter(|m| m.made_for(im) && images.contains_key(&m.key));
            Some(mask.map_or(&im.key, |m| &m.key).clone())
        }
        _ => None,
    }
}

/// Whether colorized image `n` shows pixels in `images` that don't take its colorize paint
/// ([`ImageBlob::takes_colorize`]), so it is drawn and separated as those pixels and not as its
/// color.
pub fn refuses_colorize(n: &Node, images: &BTreeMap<String, ImageBlob>) -> bool {
    colorized_shown_key(n, images).and_then(|key| images.get(&key)).is_some_and(|b| !b.takes_colorize())
}

/// Whether colorized image `n` is drawn overprinting as a whole: its color overprints
/// ([`Node::colorize_overprints`]) with the Normal blend and is not a white `discard_white` knocks out,
/// the pixels it shows in `images` take its color ([`refuses_colorize`]), each of its own visible
/// effects only reshapes it ([`reshapes_only`]), and each row that draws ([`image_row_draws`])
/// overprints that way too. A colorized image's color is not a fill row, so the whole node
/// overprints or none of it does.
pub fn image_overprints_whole(n: &Node, discard_white: &DiscardWhite, images: &BTreeMap<String, ImageBlob>) -> bool {
    let paints_past = n.appearance.effects.iter().any(|e| e.visible && !reshapes_only(&e.id));
    n.colorize_overprints()
        && n.extras().colorize.as_deref().is_some_and(|p| darkens(true, n.blend, p, discard_white))
        && !paints_past
        && image_rows_overprint(n, discard_white)
        && !refuses_colorize(n, images)
}

/// Whether each fill and stroke row of image `n` that draws ([`image_row_draws`]) overprints with
/// the Normal blend and is not a white `discard_white` knocks out. One that knocks out keeps the
/// whole image from overprinting ([`image_overprints_whole`]), also after the rows become paths of
/// their own.
pub fn image_rows_overprint(n: &Node, discard_white: &DiscardWhite) -> bool {
    let row = |i: &crate::AppearanceItem| match i {
        crate::AppearanceItem::Fill(l) => darkens(l.overprint, l.blend, &l.paint, discard_white),
        crate::AppearanceItem::Stroke(l) => darkens(l.overprint, l.blend, &l.paint, discard_white),
    };
    n.appearance.items.iter().filter(|i| image_row_draws(i)).all(row)
}

/// Draw the overprinting fills and strokes of `a`'s subtree with Darken (those with a blend
/// mode of their own keep it), copying only the nodes on the way to them: on screen and on a
/// printed plate this approximates their inks printing over the inks below. Darken keeps the
/// stronger ink of each plate (and each additive channel), so a colour overprinting itself stays
/// that colour, where Multiply would darken it. White fills and strokes that `discard_white`
/// (Document Setup → Discard White Overprint) knocks out do so instead. `by_marks` tells for an
/// object and such a stroke of it with a brush whether the marks of the brush decide: the stroke
/// then darkens too, and the whites in those marks knock out as they are drawn. A colorized image
/// darkens as a whole ([`image_overprints_whole`], with the document's `images`). The fills and
/// strokes it changes are marked ([`crate::FillLayer::darkened`]).
pub fn darken_overprints(
    a: &mut Arc<Node>,
    discard_white: &DiscardWhite,
    images: &BTreeMap<String, ImageBlob>,
    by_marks: &impl Fn(&Node, &crate::StrokeLayer) -> bool,
) {
    darken_where(a, discard_white, images, &|_| true, (&|_| false, by_marks));
}

/// Apply [`darken_overprints`] while leaving deferred strokes' blends for the drawing stage. The
/// strokes with a known brush are among them, so the paint of each other stroke decides.
pub fn darken_overprints_except(
    a: &mut Arc<Node>,
    discard_white: &DiscardWhite,
    images: &BTreeMap<String, ImageBlob>,
    defer_stroke: &impl Fn(&crate::StrokeLayer) -> bool,
) {
    darken_where(a, discard_white, images, &|_| true, (defer_stroke, &|_, _| false));
}

/// On the plate of one ink, prepared for PostScript, draw the overprinting art that can leave the
/// ink below it as it is in one part and print in another as the PostScript writer prints it:
/// gradients that are paper white somewhere are clear there and replace the ink below them
/// elsewhere ([`clear_paper`]), and patterns and colorized images draw with Darken. Another paint that overprints
/// there has some of the ink everywhere, which replaces the ink below it, so it stays as it is, and
/// so do the strokes for which `defer_stroke` is true. Characters darken as they are drawn when
/// they overprint, so only those painted with a pattern keep overprinting.
pub fn darken_uneven_overprints(a: &mut Arc<Node>, images: &BTreeMap<String, ImageBlob>, defer_stroke: &impl Fn(&crate::StrokeLayer) -> bool) {
    darken_where(a, &DiscardWhite::new(false), images, &|p| matches!(p, Paint::Pattern { .. }), (defer_stroke, &|_, _| false));
    clear_paper_overprints(a, defer_stroke);
}

/// Clear the paper white parts of the overprinting fills and strokes of `a`'s subtree
/// ([`clear_paper`]), but for those with a blend mode of their own and the strokes `defer_stroke`
/// accepts, and stop its characters overprinting, but for those painted with a pattern.
fn clear_paper_overprints(a: &mut Arc<Node>, defer_stroke: &impl Fn(&crate::StrokeLayer) -> bool) {
    if !overprints_anywhere(a, false, true) {
        return;
    }
    let n = Arc::make_mut(a);
    let frame = match &mut n.kind {
        NodeKind::Text(t) => {
            for style in t.runs.iter_mut().map(|r| &mut r.style) {
                // Those painted with a pattern darken as they are drawn.
                if style.overprint_fill && !matches!(style.fill, Paint::Pattern { .. }) {
                    style.overprint_fill = false;
                    clear_paper(&mut style.fill);
                }
                if style.overprint_stroke && !matches!(style.stroke, Paint::Pattern { .. }) {
                    style.overprint_stroke = false;
                    clear_paper(&mut style.stroke);
                }
            }
            t.type_path_paint.as_deref_mut()
        }
        _ => None,
    };
    for it in n.appearance.items.iter_mut().chain(frame.into_iter().flat_map(|appearance| &mut appearance.items)) {
        let deferred = matches!(&*it, crate::AppearanceItem::Stroke(l) if defer_stroke(l));
        if it.overprint() && it.blend() == BlendMode::Normal && !deferred {
            clear_paper(it.paint_mut());
        }
    }
    for c in n.children_mut().into_iter().flatten() {
        clear_paper_overprints(c, defer_stroke);
    }
}

/// How much of a gradient [`clear_paper`] clears next to an end that is paper white: one step of the
/// 1024 levels the renderer samples a gradient of several stops at, so that the padding past the
/// end takes the clear stop. A stretch shorter than two steps keeps its half next to the ink.
const CLEAR_END: f32 = 1.0 / 1024.0;

/// Make gradient `p` of a plate clear between adjacent paper white stops and past a paper white
/// end stop. For Pad with a paper white stop, omit stops outside the first and last stretches of
/// positive length, if any, so each end pads with the color of the nearest stretch. For a freeform
/// gradient, clear the cells whose mixed color and opacity round to no ink. A contour gradient is
/// written as cells too, so a stop of it is paper white when its color rounds to no ink.
fn clear_paper(p: &mut Paint) {
    use vectorcraft_color::freeform::is_paper;
    let Paint::Gradient(g) = p else { return };
    if g.gradient.kind == GradientKind::Freeform {
        let clears = match g.freeform.as_ref().filter(|f| !f.points.is_empty()) {
            Some(f) => f.points.iter().any(|pt| is_paper(&pt.color, pt.opacity)),
            None => g.gradient.stops.iter().any(|s| is_paper(&s.color, s.opacity)),
        };
        if clears {
            g.freeform.get_or_insert_with(Default::default).clears_paper = true;
        }
        return;
    }
    let contour = g.gradient.kind == GradientKind::Contour;
    let paper = |color: &Color| if contour { is_paper(color, 1.0) } else { is_white(&Paint::solid(*color)) };
    // Repeat and Reflect start another run at an end, so an end stop there has nothing past it.
    let spread = g.gradient.is_spread();
    let mut stops = g.gradient.stops.as_slice();
    if !spread && stops.iter().any(|s| paper(&s.color)) {
        let positive = |pair: &[GradientStop]| pair[0].offset < pair[1].offset;
        if let (Some(first), Some(last)) = (stops.windows(2).position(positive), stops.windows(2).rposition(positive)) {
            stops = &stops[first..last + 2];
        }
    }
    let count = stops.len();
    let clear = |s: &GradientStop| GradientStop { opacity: 0.0, ..s.clone() };
    let mut out: Vec<GradientStop> = Vec::with_capacity(count + 4);
    let mut at = 0;
    for run in stops.chunk_by(|a, b| paper(&a.color) == paper(&b.color)) {
        let (starts, ends) = (at == 0, at + run.len() == count);
        at += run.len();
        let (Some(first), Some(last)) = (run.first(), run.last()) else { continue };
        let padding = (starts && (!spread || first.offset > 0.0)) || (ends && (!spread || last.offset < 1.0));
        if !paper(&first.color) || (run.len() == 1 && !padding) {
            out.extend_from_slice(run);
            continue;
        }
        // The stretches to the inked stops around it keep their own ends, opaque.
        if let Some(before) = out.last().map(|s| s.offset) {
            let mut edge = first.clone();
            if ends {
                edge.offset = edge.offset.min((1.0 - CLEAR_END).max(before.midpoint(edge.offset)));
            }
            let clear = clear(&edge);
            out.extend([edge, clear]);
        }
        out.extend(run.iter().map(clear));
        if let Some(after) = stops.get(at).map(|s| s.offset) {
            let mut edge = last.clone();
            if starts {
                edge.offset = edge.offset.max(CLEAR_END.min(edge.offset.midpoint(after)));
            }
            out.extend([clear(&edge), edge]);
        }
    }
    g.gradient.stops = out;
}

/// Darken the overprinting images of `a`'s subtree, and its overprinting fills and strokes whose
/// paint `darkened` accepts, but for the strokes `defer_stroke` accepts. `by_marks` is as in
/// [`darken_overprints`].
fn darken_where(
    a: &mut Arc<Node>,
    discard_white: &DiscardWhite,
    images: &BTreeMap<String, ImageBlob>,
    darkened: &impl Fn(&Paint) -> bool,
    (defer_stroke, by_marks): (&impl Fn(&crate::StrokeLayer) -> bool, &impl Fn(&Node, &crate::StrokeLayer) -> bool),
) {
    if !a.has_overprint() {
        return;
    }
    let whole = image_overprints_whole(a, discard_white, images);
    let frame = match &a.kind {
        NodeKind::Text(text) => text.type_path_paint.as_deref(),
        _ => None,
    };
    let rows = a.appearance.items.iter().chain(frame.into_iter().flat_map(|appearance| &appearance.items));
    // Check brush marks against the object before changing its appearance.
    let darken: Vec<_> = rows
        .map(|it| {
            darkened(it.paint())
                && match it {
                    crate::AppearanceItem::Fill(l) => darkens(l.overprint, l.blend, &l.paint, discard_white),
                    crate::AppearanceItem::Stroke(l) => stroke_darkens(a, l, discard_white, by_marks) && !defer_stroke(l),
                }
        })
        .collect();
    let n = Arc::make_mut(a);
    let frame = match &mut n.kind {
        NodeKind::Text(text) => text.type_path_paint.as_deref_mut(),
        _ => None,
    };
    let rows = n.appearance.items.iter_mut().chain(frame.into_iter().flat_map(|appearance| &mut appearance.items));
    for (it, _) in rows.zip(darken).filter(|(_, darken)| *darken) {
        match it {
            crate::AppearanceItem::Fill(l) => (l.blend, l.darkened) = (BlendMode::Darken, true),
            crate::AppearanceItem::Stroke(l) => (l.blend, l.darkened) = (BlendMode::Darken, true),
        }
    }
    if whole {
        n.blend = BlendMode::Darken;
    }
    for c in n.children_mut().into_iter().flatten() {
        darken_where(c, discard_white, images, darkened, (defer_stroke, by_marks));
    }
}

/// A solid paint of paper white (no ink in any colour model).
pub fn is_white(p: &Paint) -> bool {
    let Paint::Solid { color, .. } = p else { return false };
    match *color {
        Color::Rgb { r, g, b } => r.min(g).min(b) >= 1.0,
        Color::Cmyk { c, m, y, k } => c.max(m).max(y).max(k) <= 0.0,
        Color::Gray { k } => k <= 0.0,
        Color::Lab { l, a, b } => l >= 100.0 && a == 0.0 && b == 0.0,
    }
}

/// Whether `p` is paper white: white ([`is_white`]) and not a tint above 0% of one of the spot
/// inks `spots` ([`Document::spot_ink_names`]). The white of a spot swatch (an opaque white ink,
/// for example) is an ink of its own; a 0% tint puts no ink down.
pub fn is_paper_white(p: &Paint, spots: &BTreeSet<String>) -> bool {
    is_white(p) && !matches!(p, Paint::Solid { swatch: Some(name), tint, .. } if *tint > 0.0 && spots.contains(name))
}

/// Discard White Overprint (Document Setup) as output applies it: whether it is on, and the spot
/// inks a white tint of which still overprints ([`Document::spot_ink_names`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DiscardWhite {
    on: bool,
    spot_inks: BTreeSet<String>,
}

impl DiscardWhite {
    /// The document's setting and spot inks.
    pub fn of(doc: &Document) -> Self {
        Self::printing(doc, |_| true)
    }

    /// The document's setting when only the spot inks for which `spot` is true print as spot
    /// inks: a white of another one (converted to process inks) is paper white.
    pub fn printing(doc: &Document, spot: impl Fn(&str) -> bool) -> Self {
        Self { on: doc.setup.discard_white_overprint, spot_inks: doc.spot_ink_names().into_iter().filter(|n| spot(n)).collect() }
    }

    /// The setting `on`, that of the document which shows or prints placed file `file`, with the file's
    /// spot inks.
    pub fn in_file(on: bool, file: &Document) -> Self {
        Self { on, ..Self::of(file) }
    }

    /// The setting `on`, with no spot inks.
    pub fn new(on: bool) -> Self {
        Self { on, spot_inks: BTreeSet::new() }
    }

    /// Whether `p` loses its overprint: the setting is on and `p` is paper white
    /// ([`Self::paper_white`]), not a tint above 0% of a spot ink, which prints as that ink.
    pub fn discards(&self, p: &Paint) -> bool {
        self.on && self.paper_white(p)
    }

    /// Whether `p` is paper white with these spot inks ([`is_paper_white`]), whether the setting
    /// is on or off: an overprinting paper white puts no ink down.
    pub fn paper_white(&self, p: &Paint) -> bool {
        is_paper_white(p, &self.spot_inks)
    }
}

impl Document {
    /// The names of the spot swatches that a color linked by name prints as: a name whose first
    /// swatch ([`Document::swatch`]) is not a solid spot color is left out.
    pub fn spot_ink_names(&self) -> BTreeSet<String> {
        let mut seen = BTreeSet::new();
        self.swatches_iter().filter(|s| seen.insert(s.name.as_str()) && s.spot && s.paint.color().is_some()).map(|s| s.name.clone()).collect()
    }

    /// The names of the spot swatches.
    pub fn spot_names(&self) -> Vec<String> {
        self.swatches_iter().filter(|s| s.spot).map(|s| s.name.clone()).collect()
    }

    /// Whether any fill, stroke, character or image color of the layers, and of the symbols and
    /// patterns their art uses, is set to overprint, whether or not it is drawn. The art of placed
    /// documents counts once it is read ([`Document::with_placed_art`]); that of brushes and
    /// opacity masks isn't looked at.
    pub fn has_overprint(&self) -> bool {
        self.any_used_art(false, |_, _, _| vec![], |n| has_own_overprint_flags(n, true, true, false))
    }

    /// As [`Self::has_overprint`], for what a file that keeps overprints marks. It leaves out the fills,
    /// strokes and image colors that only blend ([`mode_overprints`]) or paint nothing, and the whites that
    /// Discard White Overprint knocks out ([`DiscardWhite::discards`]). It looks at the art of the brushes
    /// that strokes draw with too. Hidden art counts only where drawing can use it. `brush_art` gives the tiles that a
    /// stroke draws with its brush, from the file placed under the first argument, if any, with any
    /// omitted symbol instances and pattern paints removed. A tile in colors of the stroke is an owned
    /// copy, and `brush_art` gives each such copy once.
    pub fn has_marked_overprint<'a>(&'a self, brush_art: impl Fn(Option<&str>, &Node, &StrokeLayer) -> Vec<Cow<'a, Node>>) -> bool {
        let white = DiscardWhite::of(self);
        self.any_used_art(true, brush_art, |n| marks_overprint(n, &white))
    }

    /// Whether `test` holds for the art of a layer, or of a symbol, pattern, placed file or brush (in
    /// `brush_art`) it uses.
    fn any_used_art<'a>(
        &'a self,
        visible_only: bool,
        brush_art: impl Fn(Option<&str>, &Node, &StrokeLayer) -> Vec<Cow<'a, Node>>,
        test: impl Fn(&Node) -> bool,
    ) -> bool {
        let mut found = false;
        let stop = |art: &Node| {
            found = test(art);
            found
        };
        self.used_placements(visible_only, brush_art, stop);
        found
    }

    /// Calls `stop` with the art of the layers, of the symbols and patterns it uses and of the files
    /// placed in it, one node at a time until it returns true. Gives the keys of the placed files found.
    ///
    /// `brush_art` gives the art that a stroke of an object draws with its brush, with names as this
    /// document has them, to look at too: the first argument is the key of the placed file whose brush
    /// it is, if any. Borrowed art is looked at once, and owned art each time it is given. With
    /// `visible_only`, hidden objects and what only they use are left out, except where the steps of a blend
    /// can show them, and so are the patterns of hidden fills and strokes, and the members of a compound
    /// path, which paints them with its own fills and strokes. The art of a symbol is then given as each
    /// instance paints it, once for the same changes, up to [`MAX_CHANGED_OBJECTS`].
    pub(crate) fn used_placements<'a>(
        &'a self,
        visible_only: bool,
        brush_art: impl Fn(Option<&str>, &Node, &StrokeLayer) -> Vec<Cow<'a, Node>>,
        mut stop: impl FnMut(&Node) -> bool,
    ) -> BTreeSet<String> {
        let mut waiting: Vec<_> = self.layers.iter().map(|l| PendingArt::new(l)).collect();
        // Brush art is known by its address: strokes can draw with other tiles of one brush.
        let (mut used, mut read, mut tiles) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::<*const Node>::new());
        // Each symbol is counted once, however many instances repaint it.
        let (mut changed_left, mut sizes) = (MAX_CHANGED_OBJECTS, BTreeMap::new());
        while let Some(PendingArt { art, prefix, file, force, strips_brushes }) = waiting.pop() {
            if visible_only && !force && !art.visible {
                continue;
            }
            let result = walk_used_art(&art, visible_only, false, &mut |n| {
                if stop(n) {
                    return ControlFlow::Break(());
                }
                if let NodeKind::PlacedDocument(p) = &n.kind {
                    let key = format!("{prefix}{}", p.key);
                    if let Some((art, prefix)) = self.mounted_art(&key).filter(|_| read.insert(key.clone())) {
                        let file = (!prefix.is_empty()).then_some(key);
                        waiting.push(PendingArt { prefix, file, ..PendingArt::new(art) });
                    }
                }
                let (runs, type_path) = match &n.kind {
                    NodeKind::Text(t) => (t.runs.as_slice(), t.type_path_appearance()),
                    _ => (&[][..], None),
                };
                let rows = n.appearance.items.iter().chain(type_path.into_iter().flat_map(|a| &a.items));
                for stroke in rows.filter(|_| !strips_brushes).filter_map(brushed_stroke) {
                    let owner = stroke.brush_placement.as_deref().or(file.as_deref());
                    let unseen = brush_art(owner, n, stroke).into_iter().filter(|art| match art {
                        Cow::Borrowed(art) => tiles.insert(std::ptr::from_ref(*art)),
                        Cow::Owned(_) => true,
                    });
                    waiting.extend(unseen.map(|art| PendingArt {
                        art,
                        prefix: String::new(),
                        file: None,
                        force: false,
                        strips_brushes: visible_only,
                    }));
                }
                let inline = runs.iter().filter_map(|r| r.inline.as_ref()).map(|a| (false, a.symbol.as_str()));
                let overrides = crate::swatches::override_paints(n).filter_map(crate::depth::pattern_used);
                let changes = if visible_only { instance_changes(n) } else { None };
                for (pattern, name) in crate::depth::uses_of_rows(n, visible_only).chain(inline).chain(overrides) {
                    let name = format!("{prefix}{name}");
                    if pattern {
                        let def = self.pattern(&name).filter(|_| used.insert((pattern, name.clone(), None)));
                        waiting.extend(def.into_iter().flat_map(|p| &p.art).map(|a| PendingArt::new(a)));
                    } else {
                        let Some(def) = self.symbol(&name) else { continue };
                        let size = changes.as_ref().map(|_| *sizes.entry(std::ptr::from_ref(def)).or_insert_with(|| def.art.count().max(1)));
                        let size = size.filter(|size| *size <= changed_left);
                        if !used.insert((pattern, name, changes.clone().filter(|_| size.is_some()))) {
                            continue;
                        }
                        // A symbol instance draws its definition's root even when that root is hidden.
                        let mut pending = PendingArt { force: true, ..PendingArt::new(&def.art) };
                        if let Some(size) = size {
                            changed_left -= size;
                            pending.art = Cow::Owned(changed_art(&def.art, n, &prefix));
                        }
                        waiting.push(pending);
                    }
                }
                ControlFlow::Continue(())
            });
            if result.is_break() {
                break;
            }
        }
        read
    }

    /// Files from before per-fill/stroke overprint listed the objects marked Overprint Black
    /// under [`LEGACY_OVERPRINT_KEY`]: their 100% black fills and strokes overprint now.
    pub fn migrate_overprint_black(&mut self) {
        let Some(list) = self.unknown.remove(LEGACY_OVERPRINT_KEY) else { return };
        let ids: Vec<NodeId> = list.as_array().into_iter().flatten().filter_map(|v| v.as_u64()).map(NodeId).collect();
        // The old list marked spot-linked blacks too (so the spot names don't matter).
        let op = OverprintBlack { spot: true, ..Default::default() };
        // One walk of the tree finds them all (a missing id costs a walk each, and a list can repeat it).
        let paths = self.index_paths(ids);
        for path in paths.values() {
            if let Some(n) = self.node_mut_at(path) {
                op.apply(n, &[]);
            }
        }
    }
}

/// Art that [`Document::used_placements`] has yet to look at.
struct PendingArt<'a> {
    art: Cow<'a, Node>,
    /// What comes before the names the art uses in this document: the art of a placed document has the
    /// names its own file gives them, unless this document replaced it.
    prefix: String,
    /// The key of the placed file whose names the art has.
    file: Option<String>,
    /// Whether the art is drawn when its root is hidden.
    force: bool,
    /// Whether its own strokes draw without the brushes they name, as in the tile of a brush. Resources
    /// that it names draw with theirs.
    strips_brushes: bool,
}

impl<'a> PendingArt<'a> {
    fn new(art: &'a Node) -> Self {
        Self { art: Cow::Borrowed(art), prefix: String::new(), file: None, force: false, strips_brushes: false }
    }
}

/// What tells the art of symbol instance `n` apart from that of other instances of the symbol: its own changes to the
/// parts, its stain and its Repeater color. `None` for an instance that shows the art as the symbol has it, and for other
/// objects.
fn instance_changes(n: &Node) -> Option<String> {
    let NodeKind::SymbolInstance { .. } = n.kind else { return None };
    let extras = n.extras();
    let stain = crate::symbol_overrides::stain(n).and_then(|(_, amount)| Some((&n.appearance.fill()?.paint, amount)));
    let changed = !extras.symbol_overrides.is_empty() || stain.is_some() || extras.repeater_color.is_some();
    changed.then(|| format!("{:?}", (&extras.symbol_overrides, stain, &extras.repeater_color)))
}

/// Symbol art `art` as instance `n` shows it ([`crate::symbol_overrides::instance_art`]). The patterns that the instance
/// gives it get `prefix` before their names, as the art around the instance is named.
fn changed_art(art: &Node, n: &Node, prefix: &str) -> Node {
    if prefix.is_empty() {
        return crate::symbol_overrides::instance_art(art, n);
    }
    let mut n = n.clone();
    for paint in n.extras_mut().symbol_overrides.iter_mut().flat_map(|o| [&mut o.fill, &mut o.stroke]).flatten() {
        if let Paint::Pattern { pattern, .. } = paint {
            pattern.insert_str(0, prefix);
        }
    }
    crate::symbol_overrides::instance_art(art, &n)
}

/// The stroke of `row`, when it is shown, has a width and names a brush.
fn brushed_stroke(row: &crate::AppearanceItem) -> Option<&StrokeLayer> {
    match row {
        crate::AppearanceItem::Stroke(stroke) if stroke.visible && stroke.width > 0.0 && stroke.brush.is_some() => Some(stroke),
        _ => None,
    }
}

/// Visits a root and its descendants, following hidden blend keys when they can supply drawn steps. With
/// `visible_only`, the members of a compound path are not visited: their own fills and strokes don't paint.
fn walk_used_art<'a>(n: &'a Node, visible_only: bool, in_blend: bool, visit: &mut impl FnMut(&'a Node) -> ControlFlow<()>) -> ControlFlow<()> {
    visit(n)?;
    if visible_only && matches!(n.kind, NodeKind::Compound { .. }) {
        return ControlFlow::Continue(());
    }
    let in_blend = visible_only && crate::live::shows_hidden_members(n, in_blend);
    for child in n.children().into_iter().flatten().filter(|c| !visible_only || c.visible || in_blend) {
        walk_used_art(child, visible_only, in_blend, visit)?;
    }
    ControlFlow::Continue(())
}

/// Whether any fill, stroke, character or image color within `n`'s subtree is set to overprint.
pub fn any_overprints(n: &Node) -> bool {
    overprints_anywhere(n, true, true)
}

/// Whether any requested kind of paint overprints within `n`'s subtree.
fn overprints_anywhere(n: &Node, images: bool, characters: bool) -> bool {
    has_overprint_flags(n, images, characters, false)
}

fn has_overprint_flags(n: &Node, images: bool, characters: bool, stored_type_paths: bool) -> bool {
    has_own_overprint_flags(n, images, characters, stored_type_paths)
        || n.children().is_some_and(|c| c.iter().any(|c| has_overprint_flags(c, images, characters, stored_type_paths)))
}

fn has_own_overprint_flags(n: &Node, images: bool, characters: bool, stored_type_paths: bool) -> bool {
    n.appearance.items.iter().any(|i| i.overprint())
        || (images && n.extras().colorize_overprint)
        || matches!(&n.kind, NodeKind::Text(t) if {
            let appearance = if stored_type_paths { t.type_path_paint.as_deref() } else { t.type_path_appearance() };
            appearance.is_some_and(|a| a.items.iter().any(|i| i.overprint()))
                || (characters && t.runs.iter().any(|r| r.style.overprint_fill || r.style.overprint_stroke))
        })
}

/// Whether a file that keeps overprints marks any paint of `n` itself ([`mode_overprints`]). Characters
/// have no blend mode of their own. A paint of None, a fill or stroke at 0%, a stroke without a width and a
/// white that `white` discards are not marked, nor is the paper white of an image, which puts no ink down.
fn marks_overprint(n: &Node, white: &DiscardWhite) -> bool {
    let paints = |p: &Paint| !p.is_none() && !white.discards(p);
    let row = |i: &crate::AppearanceItem| {
        let drawn = !matches!(i, crate::AppearanceItem::Stroke(s) if s.width <= 0.0);
        drawn && i.visible() && i.opacity() > 0.0 && i.overprint() && mode_overprints(i.blend()) && paints(i.paint())
    };
    let image = || n.extras().colorize.as_deref().is_some_and(|p| !white.paper_white(p));
    n.appearance.items.iter().any(row)
        || (n.colorize_overprints() && mode_overprints(n.blend) && image())
        || matches!(&n.kind, NodeKind::Text(t) if t.type_path_appearance().is_some_and(|a| a.items.iter().any(row))
            || t.runs.iter().map(|r| &r.style).any(|c| (c.overprint_fill && paints(&c.fill))
                || (c.overprint_stroke && c.has_stroke() && paints(&c.stroke))))
}

/// Whether `n`, a member of a knockout group or page that is not its clipping path, knocks out the
/// members below it as one element, by the shape of what it paints. Not a group whose members do
/// so themselves ([`Node::passes_knockout_through`]), a template layer, a guide or a piece of a
/// mesh-warped image, which knocks out its outline. A layer that does not print knocks out only with
/// `non_printing`, for output that draws such layers too.
pub fn knocks_out_as_painted(n: &Node, non_printing: bool) -> bool {
    let paints = match n.kind {
        NodeKind::RulerGuide { .. } | NodeKind::Path { guide: true, .. } => false,
        NodeKind::Layer { template, printable, .. } => (printable || non_printing) && !template,
        _ => true,
    };
    n.visible && paints && !n.passes_knockout_through() && n.knockout_outline().is_none()
}

/// The knockout shape of element `whole` of a knockout group, as a group that knocks out what is
/// below it and paints nothing: it is isolated and at 0% opacity ([`only_knocks_out`]). `whole` in it
/// knocks out instead of overprinting, at full opacity without its opacity mask unless these define
/// its shape ([`Node::knockout_shape`]). `drawn` is `whole` without the paint left out: what the paint
/// it still has knocks out is not in the shape ([`leave_out_paint_of`]).
pub fn knockout_shape_of(whole: &Arc<Node>, drawn: &Node) -> Node {
    let mut shape = whole.clone();
    leave_out_paint_of(&mut shape, drawn);
    clear_overprints(&mut shape);
    let n = Arc::make_mut(&mut shape);
    n.blend = BlendMode::Normal;
    if !n.knockout_shape {
        n.opacity = 1.0;
        if n.extras().mask.is_some() {
            n.extras_mut().mask = None;
        }
    }
    let mut group = Node::group(whole.id, vec![shape]);
    (group.opacity, group.isolate) = (0.0, true);
    group
}

/// Take the paint of `drawn` off `shape`, the same object with more paint: a translucent fill that is
/// in both would knock out what is below it twice. Art made from the whole object keeps its paint: an
/// object with visible effects that draw from its paint ([`draws_from_paints`]), a brushed stroke, a
/// pattern paint, a symbol instance, a live blend or a repeat. Strokes that an effect follows
/// ([`follows_strokes`]) are hidden instead, and those of characters stay.
pub fn leave_out_paint_of(shape: &mut Arc<Node>, drawn: &Node) {
    leave_out_paint_in(shape, drawn, false, false);
}

/// Whether one of `effects` draws from the paints of the art, as a shadow or a blur does, and not only
/// moves or reshapes it ([`reshapes_only`]). Convert to Shape does too with its option `onArt`: the size of its
/// shape is that of the area that is painted.
pub fn draws_from_paints(effects: &[crate::Effect]) -> bool {
    let on_art = |e: &crate::Effect| crate::random_transform::flag(&e.params, crate::appearance::ON_ART, false);
    let sized_by_paint = |e: &crate::Effect| e.id.starts_with("convertToShape.") && on_art(e);
    effects.iter().any(|e| e.visible && (!reshapes_only(&e.id) || sized_by_paint(e)))
}

/// Whether the shape of what `look` draws depends on which of its strokes have paint: with an effect that
/// measures them (`strokeBounds`), or an Outline Stroke effect on the object or on a visible fill, which
/// outlines the object's own stroke.
pub fn follows_strokes(look: &crate::Appearance) -> bool {
    let outlines = |e: &crate::Effect| e.visible && e.id == "path.outlineStroke";
    let measures = |e: &crate::Effect| e.visible && crate::random_transform::flag(&e.params, "strokeBounds", false);
    look.effects.iter().any(|e| outlines(e) || measures(e))
        || look.items.iter().any(|item| item.is_fill() && item.visible() && item.effects().iter().any(outlines))
}

/// Draw a fill or stroke no more. It loses its paint, except a stroke that an effect follows
/// ([`follows_strokes`]): that one is hidden and still measured.
pub fn leave_out_item(item: &mut AppearanceItem, followed: bool) {
    match item {
        AppearanceItem::Stroke(s) if followed => {
            s.measure_in_clip_fill |= s.visible;
            s.visible = false;
        }
        _ => *item.paint_mut() = Paint::None,
    }
}

/// [`leave_out_paint_of`], in a group or layer that visible effects reshape when `reshaped`: they measure
/// its visible members, so an image there gets an opacity of 0% instead of being hidden. With
/// `strokes_followed`, one of those effects follows the strokes.
fn leave_out_paint_in(shape: &mut Arc<Node>, drawn: &Node, reshaped: bool, strokes_followed: bool) {
    let plain = match &shape.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Text(_) | NodeKind::Image(_) | NodeKind::Layer { .. } => true,
        NodeKind::Group { .. } => !shape.is_compound_shape() && shape.extras().shaper.is_none(),
        _ => false,
    };
    if !plain || draws_from_paints(&shape.appearance.effects) || shape.id != drawn.id {
        return;
    }
    let strokes_followed = strokes_followed || follows_strokes(&shape.appearance);
    let same = |whole: &Paint, left: &Paint| whole == left && !matches!(whole, Paint::Pattern { .. });
    let n = Arc::make_mut(shape);
    if matches!(n.kind, NodeKind::Image(_)) {
        // Its rows can give its pixels their color, so they stay together.
        if drawn.visible && n.appearance == drawn.appearance {
            if reshaped {
                n.opacity = 0.0;
            } else {
                n.visible = false;
            }
        }
        return;
    }
    let rows = |items: &mut Vec<AppearanceItem>, left: &[AppearanceItem], followed: bool| {
        for (it, left) in items.iter_mut().zip(left) {
            let made = draws_from_paints(it.effects()) || matches!(it, AppearanceItem::Stroke(s) if s.brush.is_some());
            if !made && it.visible() == left.visible() && same(it.paint(), left.paint()) {
                leave_out_item(it, followed);
            }
        }
    };
    rows(&mut n.appearance.items, &drawn.appearance.items, strokes_followed);
    if let (NodeKind::Text(t), NodeKind::Text(left)) = (&mut n.kind, &drawn.kind) {
        if let (Some(path), Some(left)) = (t.type_path_paint.as_deref_mut(), left.type_path_paint.as_deref())
            && !draws_from_paints(&path.effects)
        {
            let followed = strokes_followed || follows_strokes(path);
            rows(&mut path.items, &left.items, followed);
        }
        for (style, left) in t.runs.iter_mut().zip(&left.runs).map(|(r, left)| (&mut r.style, &left.style)) {
            if same(&style.fill, &left.fill) {
                style.fill = Paint::None;
            }
            if !strokes_followed && same(&style.stroke, &left.stroke) {
                style.stroke = Paint::None;
            }
        }
    }
    if matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) {
        let reshaped = reshaped || n.appearance.effects.iter().any(|e| e.visible);
        for (c, left) in n.children_mut().into_iter().flatten().zip(drawn.children().into_iter().flatten()) {
            leave_out_paint_in(c, left, reshaped, strokes_followed);
        }
    }
}

/// Whether `n` is a group that paints nothing and only knocks out, as [`knockout_shape_of`] makes.
pub fn only_knocks_out(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Group { clip: false, .. }) && n.isolate && n.opacity <= 0.0
}

/// Element `n` of a knockout group above `shape` ([`knockout_shape_of`]), for an element that is
/// drawn without some of its paint: that paint then knocks out the members below `n`, and the
/// backdrop of the knockout group shows there. The two are in a plain group, a layer for a layer, whose
/// members are elements of the knockout group themselves. It has the id of `n`.
pub fn over_knockout_shape(n: Arc<Node>, shape: Arc<Node>) -> Node {
    let id = n.id;
    let color = match n.kind {
        NodeKind::Layer { color, .. } => Some(color),
        _ => None,
    };
    let members = vec![shape, n];
    let Some(color) = color else { return Node::group(id, members) };
    let mut layer = Node::layer(id, "", color);
    layer.name = None;
    if let Some(children) = layer.children_mut() {
        *children = members;
    }
    layer
}

/// The element that `n` holds above its knockout shape when [`over_knockout_shape`] made it, else `n`.
pub fn over_its_knockout_shape(n: &Arc<Node>) -> &Arc<Node> {
    match n.children().map(Vec::as_slice) {
        Some([shape, element]) if element.id == n.id && only_knocks_out(shape) => element,
        _ => n,
    }
}

/// Stop every fill and stroke of `a`'s subtree overprinting (characters' too), copying only the
/// nodes on the way to them.
pub fn clear_overprints(a: &mut Arc<Node>) {
    clear(a, true, true);
}

/// [`clear_overprints`] for fills, strokes and characters only: the colors of images keep their
/// overprint ([`crate::NodeExtras::colorize_overprint`]).
pub fn clear_paint_overprints(a: &mut Arc<Node>) {
    clear(a, false, true);
}

/// Clear flags already simulated on appearance rows and images. Characters are simulated by the text renderer.
pub fn clear_appearance_overprints(a: &mut Arc<Node>) {
    clear(a, true, false);
}

fn clear(a: &mut Arc<Node>, images: bool, characters: bool) {
    if !has_overprint_flags(a, images, characters, true) {
        return;
    }
    let n = Arc::make_mut(a);
    let frame = match &mut n.kind {
        NodeKind::Text(t) => t.type_path_paint.as_deref_mut(),
        _ => None,
    };
    for it in n.appearance.items.iter_mut().chain(frame.into_iter().flat_map(|a| &mut a.items)) {
        *it.overprint_mut() = false;
    }
    if characters && let NodeKind::Text(t) = &mut n.kind {
        for r in &mut t.runs {
            (r.style.overprint_fill, r.style.overprint_stroke) = (false, false);
        }
    }
    // Also the flag an image keeps after its color is removed.
    if images && n.extras().colorize_overprint {
        n.extras_mut().colorize_overprint = false;
    }
    for c in n.children_mut().into_iter().flatten() {
        clear(c, images, characters);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Appearance, CharStyle, TextObject};
    use craft_geom::Point;

    fn cmyk(c: f32, m: f32, y: f32, k: f32) -> Paint {
        Paint::solid(Color::cmyk(c, m, y, k))
    }

    #[test]
    fn black_ink_rules() {
        assert!(is_black_ink(&Color::cmyk(0.0, 0.0, 0.0, 1.0), 1.0, false));
        assert!(!is_black_ink(&Color::cmyk(0.6, 0.4, 0.4, 1.0), 1.0, false), "rich black needs `rich`");
        assert!(is_black_ink(&Color::cmyk(0.6, 0.4, 0.4, 1.0), 1.0, true));
        assert!(is_black_ink(&Color::cmyk(0.0, 0.0, 0.0, 0.8), 0.75, false) && !is_black_ink(&Color::cmyk(0.0, 0.0, 0.0, 0.8), 0.9, false));
        assert!(is_black_ink(&Color::gray(1.0), 1.0, false));
        assert!(!is_black_ink(&Color::rgb(0.0, 0.0, 0.0), 1.0, true), "RGB black is not ink");
    }

    /// A pattern that only a hidden fill uses, of an object or of a type path, prints nothing. Neither does
    /// one in the type path paint that point type stores, which has no type path.
    #[test]
    fn the_pattern_of_a_hidden_fill_marks_no_overprint() {
        let tile = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        let mut dot = Node::path(NodeId(0), tile.clone(), Appearance::basic(cmyk(0.0, 0.0, 0.0, 1.0), Paint::None, 0.0));
        dot.appearance.fill_mut().unwrap().overprint = true;
        let pattern = crate::PatternDef::new("Dots", vec![std::sync::Arc::new(dot)]);
        for visible in [true, false] {
            let mut look = Appearance::basic(Paint::Pattern { pattern: "Dots".into(), xf: craft_geom::Affine::IDENTITY }, Paint::None, 0.0);
            look.fill_mut().unwrap().visible = visible;
            let mut point_type = TextObject::point(Point::ZERO, "Type", CharStyle::default());
            point_type.type_path_paint = Some(Box::new(look.clone()));
            let area_type = TextObject { kind: crate::TextKind::Area { frame: tile.clone() }, ..point_type.clone() };
            assert_eq!([&area_type, &point_type].map(|t| t.type_path_appearance().is_some()), [true, false], "only area type draws a type path");
            let typed = |t: TextObject| Node::new(NodeId(0), NodeKind::Text(Box::new(t)));
            for (what, art, marked) in [
                ("a path", Node::path(NodeId(0), tile.clone(), look), visible),
                ("a type path", typed(area_type), visible),
                ("point type", typed(point_type), false),
            ] {
                let mut d = Document::new(100.0, 100.0);
                d.patterns.push(pattern.clone());
                let n = Node { id: d.alloc_id(), ..art };
                d.insert(d.default_layer(), 0, n).unwrap();
                assert_eq!(d.has_marked_overprint(|_, _, _| vec![]), marked, "{what}, visible {visible}");
            }
        }
    }

    /// Two stained instances of a symbol in each of 20 symbols in one another would give the innermost art a million looks.
    #[test]
    fn repainted_symbols_in_one_another_are_looked_at_up_to_a_limit() {
        let stained = |symbol: String, paint: Paint| {
            let mut n = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol, xf: craft_geom::Affine::IDENTITY });
            n.appearance.set_fill(paint);
            n.appearance.fill_mut().unwrap().opacity = 0.5;
            n
        };
        let mut d = Document::new(100.0, 100.0);
        let leaf = Node::path(NodeId(0), Default::default(), Appearance::basic(cmyk(0.0, 0.0, 0.0, 0.0), Paint::None, 0.0));
        d.symbols.push(crate::Symbol { dynamic: false, name: "0".into(), art: std::sync::Arc::new(leaf) });
        for level in 1..=20 {
            let inner = format!("{}", level - 1);
            let pair = [cmyk(1.0, 0.0, 0.0, 0.0), cmyk(0.0, 1.0, 0.0, 0.0)].map(|paint| std::sync::Arc::new(stained(inner.clone(), paint)));
            let art = Node::group(NodeId(0), pair.to_vec());
            d.symbols.push(crate::Symbol { dynamic: false, name: format!("{level}"), art: std::sync::Arc::new(art) });
        }
        let mut top = stained("20".into(), cmyk(0.0, 0.0, 1.0, 0.0));
        top.id = d.alloc_id();
        d.insert(d.default_layer(), 0, top).unwrap();
        let mut looked = 0;
        d.used_placements(
            true,
            |_, _, _| vec![],
            |_| {
                looked += 1;
                false
            },
        );
        // The symbols' own art and one symbol past the limit are looked at too.
        assert!((MAX_CHANGED_OBJECTS / 2..MAX_CHANGED_OBJECTS + 100).contains(&looked), "{looked}");
    }

    #[test]
    fn apply_covers_items_runs_gradients_and_spots() {
        let k = cmyk(0.0, 0.0, 0.0, 1.0);
        let mut n = Node::path(NodeId(1), Default::default(), Appearance::basic(k.clone(), k.clone(), 1.0));
        let op = OverprintBlack { fill: false, ..Default::default() };
        assert!(op.apply(&mut n, &[]));
        assert!(!n.appearance.fill().unwrap().overprint && n.appearance.stroke().unwrap().overprint, "fill: false marks strokes only");
        assert!(!op.apply(&mut n, &[]), "nothing left to change");
        assert!(OverprintBlack { remove: true, ..Default::default() }.apply(&mut n, &[]));
        assert!(!n.has_overprint());

        // Gradients count when every stop is black.
        let mut g = vectorcraft_color::GradientPaint::new(Default::default());
        for s in &mut g.gradient.stops {
            s.color = Color::cmyk(0.0, 0.0, 0.0, 1.0);
        }
        n.appearance.set_fill(Paint::Gradient(Box::new(g.clone())));
        assert!(OverprintBlack::default().apply(&mut n, &[]) && n.appearance.fill().unwrap().overprint);
        g.gradient.stops[0].color = Color::cmyk(0.0, 0.0, 0.0, 0.0);
        let fill = n.appearance.fill_mut().unwrap();
        fill.paint = Paint::Gradient(Box::new(g));
        fill.overprint = false;
        assert!(!OverprintBlack::default().apply(&mut n, &[]), "the stroke was marked already");
        assert!(!n.appearance.fill().unwrap().overprint, "a gradient with a white stop is not black");

        // Spot-linked blacks only with `spot`; type runs too.
        let spot = Paint::Solid { color: Color::cmyk(0.0, 0.0, 0.0, 1.0), swatch: Some("Ink".into()), tint: 1.0 };
        let style = CharStyle { fill: spot, stroke: k, stroke_width: 1.0, ..CharStyle::default() };
        let mut t = Node::new(NodeId(2), NodeKind::Text(Box::new(TextObject::point(Point::ZERO, "Hi", style))));
        OverprintBlack::default().apply(&mut t, &["Ink".to_string()]);
        let NodeKind::Text(tx) = &t.kind else { panic!("type") };
        assert!(!tx.runs[0].style.overprint_fill && tx.runs[0].style.overprint_stroke);
        OverprintBlack { spot: true, ..Default::default() }.apply(&mut t, &["Ink".to_string()]);
        let NodeKind::Text(tx) = &t.kind else { panic!("type") };
        assert!(tx.runs[0].style.overprint_fill);
    }

    #[test]
    fn a_freeform_gradient_is_black_when_every_point_is() {
        use vectorcraft_color::freeform::{Freeform, FreeformPoint};
        let k = Color::cmyk(0.0, 0.0, 0.0, 1.0);
        let mut g = vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient { kind: GradientKind::Freeform, ..Default::default() });
        for s in &mut g.gradient.stops {
            s.color = k;
        }
        let points = vec![FreeformPoint::new(Point::ZERO, k), FreeformPoint::new(Point::new(10.0, 0.0), Color::cmyk(1.0, 0.0, 0.0, 0.0))];
        g.freeform = Some(Freeform { points, ..Default::default() });
        let fill = |g: &vectorcraft_color::GradientPaint| Appearance::basic(Paint::Gradient(Box::new(g.clone())), Paint::None, 0.0);
        let mut n = Node::path(NodeId(1), Default::default(), fill(&g));
        assert!(!OverprintBlack::default().apply(&mut n, &[]), "a cyan point is drawn, whatever the stops");
        // Another kind of gradient draws its black stops, not the points it still holds.
        let mut linear = g.clone();
        linear.gradient.kind = GradientKind::Linear;
        let mut n = Node::path(NodeId(1), Default::default(), fill(&linear));
        assert!(OverprintBlack::default().apply(&mut n, &[]), "a linear gradient is judged by its stops");
        if let Some(f) = &mut g.freeform {
            f.points[1].color = Color::gray(1.0);
        }
        let mut n = Node::path(NodeId(1), Default::default(), fill(&g));
        assert!(OverprintBlack::default().apply(&mut n, &[]), "every point black");
        g.freeform = Some(Freeform::default());
        let mut n = Node::path(NodeId(1), Default::default(), fill(&g));
        assert!(OverprintBlack::default().apply(&mut n, &[]), "no points: placed from the black stops");
    }

    #[test]
    fn a_gradient_with_a_spot_linked_stop_is_black_only_with_spot() {
        let mut g = vectorcraft_color::GradientPaint::new(Default::default());
        for s in &mut g.gradient.stops {
            s.color = Color::cmyk(0.0, 0.0, 0.0, 1.0);
        }
        g.gradient.stops[0].swatch = Some("Ink".into());
        let k = Paint::Gradient(Box::new(g));
        let mut n = Node::path(NodeId(1), Default::default(), Appearance::basic(k, Paint::None, 0.0));
        let spots = ["Ink".to_string()];
        assert!(!OverprintBlack::default().apply(&mut n, &spots), "a stop linked to a spot swatch is not process black");
        assert!(OverprintBlack { spot: true, ..Default::default() }.apply(&mut n, &spots), "Include Spot Blacks takes it");
    }

    #[test]
    fn a_white_spot_ink_overprints_under_discard_white() {
        let mut d = Document::new(100.0, 100.0);
        let white = Color::cmyk(0.0, 0.0, 0.0, 0.0);
        d.swatches.push(vectorcraft_color::Swatch { name: "Opaque White".into(), paint: Paint::solid(white), global: true, spot: true });
        d.swatches.push(vectorcraft_color::Swatch { name: "Process White".into(), paint: Paint::solid(white), global: true, spot: false });
        let spot = Paint::Solid { color: white, swatch: Some("Opaque White".into()), tint: 1.0 };
        let process = Paint::Solid { color: white, swatch: Some("Process White".into()), tint: 1.0 };
        let paper = Paint::solid(white);
        assert!(d.setup.discard_white_overprint, "on by default");
        d.swatches.push(vectorcraft_color::Swatch {
            name: "Red Ink".into(),
            paint: Paint::solid(Color::cmyk(0.0, 1.0, 1.0, 0.0)),
            global: true,
            spot: true,
        });
        // A 0% tint of a spot ink resolves to white and puts no ink down.
        let no_red = Paint::Solid { color: white, swatch: Some("Red Ink".into()), tint: 0.0 };
        let no_white = Paint::Solid { color: white, swatch: Some("Opaque White".into()), tint: 0.0 };
        let half_white = Paint::Solid { color: white, swatch: Some("Opaque White".into()), tint: 0.5 };
        let discard = DiscardWhite::of(&d);
        assert!(discard.discards(&paper), "paper white knocks out");
        assert!(discard.discards(&process), "so does a global process white");
        assert!(!discard.discards(&spot) && !discard.discards(&half_white), "a white spot ink is an ink");
        assert!(discard.discards(&no_red) && discard.discards(&no_white), "a 0% tint of a spot ink is paper white");
        assert!(!is_paper_white(&spot, &d.spot_ink_names()) && is_paper_white(&paper, &d.spot_ink_names()));
        let converted = DiscardWhite::printing(&d, |n| n != "Opaque White");
        assert!(converted.discards(&spot), "a white spot ink printed as process inks is paper white");
        // A spot swatch after a process one of the same name: a link finds the process one.
        d.swatches.push(vectorcraft_color::Swatch { name: "Process White".into(), paint: Paint::solid(white), global: true, spot: true });
        assert!(DiscardWhite::of(&d).discards(&process), "the first swatch of the name decides");
        // A spot swatch without a solid color prints a linked solid as its own process color.
        d.swatches.push(vectorcraft_color::Swatch { name: "Empty".into(), paint: Paint::None, global: true, spot: true });
        let empty = Paint::Solid { color: white, swatch: Some("Empty".into()), tint: 1.0 };
        assert!(DiscardWhite::of(&d).discards(&empty), "so it is paper white");
        d.setup.discard_white_overprint = false;
        assert!(!DiscardWhite::of(&d).discards(&paper), "off: white overprints too");

        // The previews and plates darken the spot ink and leave paper white knocking out.
        let blend = |fill: Paint| {
            let mut n = Node::path(NodeId(1), Default::default(), Appearance::basic(fill, Paint::None, 0.0));
            if let Some(f) = n.appearance.fill_mut() {
                f.overprint = true;
            }
            let mut a = Arc::new(n);
            darken_overprints(&mut a, &discard, &BTreeMap::new(), &|_, _| false);
            a.appearance.fill().map(|f| f.blend)
        };
        assert_eq!(blend(spot), Some(BlendMode::Darken));
        assert_eq!(blend(paper), Some(BlendMode::Normal));
    }

    /// A fill and a stroke that overprinting darkens knock out with Normal; ones that have a blend
    /// mode of their own keep it.
    #[test]
    fn darkened_fills_and_strokes_knock_out_with_their_own_blend() {
        let ink = cmyk(1.0, 0.0, 0.0, 0.0);
        for (own, drawn) in [(BlendMode::Normal, BlendMode::Darken), (BlendMode::Darken, BlendMode::Darken), (BlendMode::Screen, BlendMode::Screen)] {
            let mut n = Node::path(NodeId(1), Default::default(), Appearance::basic(ink.clone(), ink.clone(), 2.0));
            for item in &mut n.appearance.items {
                match item {
                    crate::AppearanceItem::Fill(f) => (f.overprint, f.blend) = (true, own),
                    crate::AppearanceItem::Stroke(s) => (s.overprint, s.blend) = (true, own),
                }
            }
            let mut a = Arc::new(n);
            darken_overprints(&mut a, &DiscardWhite::new(false), &BTreeMap::new(), &|_, _| false);
            let blends: Vec<_> = a.appearance.items.iter().map(|i| (i.blend(), i.knockout_blend())).collect();
            assert_eq!(blends, [(drawn, own); 2]);
        }
    }

    /// Discard White Overprint leaves a white stroke knocking out, but for one where the marks of its brush
    /// decide. That one keeps knocking out where it does not overprint and keeps a blend mode of its own, and
    /// a white fill knocks out next to it.
    #[test]
    fn a_white_stroke_darkens_with_discard_white_on_where_the_marks_of_its_brush_decide() {
        let white = cmyk(0.0, 0.0, 0.0, 0.0);
        let drawn = |brush: Option<&str>, overprint: bool, own: BlendMode| {
            let mut n = Node::path(NodeId(1), Default::default(), Appearance::basic(white.clone(), white.clone(), 2.0));
            for item in &mut n.appearance.items {
                match item {
                    crate::AppearanceItem::Fill(f) => f.overprint = true,
                    crate::AppearanceItem::Stroke(s) => (s.brush, s.overprint, s.blend) = (brush.map(Into::into), overprint, own),
                }
            }
            let mut a = Arc::new(n);
            darken_overprints(&mut a, &DiscardWhite::new(true), &BTreeMap::new(), &|_, s| s.brush.as_deref() == Some("Marks"));
            assert_eq!(a.appearance.fill().map(|f| (f.blend, f.darkened)), Some((BlendMode::Normal, false)));
            a.appearance.stroke().map(|s| (s.blend, s.darkened))
        };
        assert_eq!(drawn(Some("Marks"), true, BlendMode::Normal), Some((BlendMode::Darken, true)));
        assert_eq!(drawn(Some("Pen"), true, BlendMode::Normal), Some((BlendMode::Normal, false)));
        assert_eq!(drawn(None, true, BlendMode::Normal), Some((BlendMode::Normal, false)));
        assert_eq!(drawn(Some("Marks"), false, BlendMode::Normal), Some((BlendMode::Normal, false)));
        assert_eq!(drawn(Some("Marks"), true, BlendMode::Screen), Some((BlendMode::Screen, false)));
    }

    #[test]
    fn apply_deep_copies_only_the_nodes_that_change() {
        let k = cmyk(0.0, 0.0, 0.0, 1.0);
        let black = Arc::new(Node::path(NodeId(2), Default::default(), Appearance::basic(k, Paint::None, 0.0)));
        let cyan = Arc::new(Node::path(NodeId(3), Default::default(), Appearance::basic(cmyk(1.0, 0.0, 0.0, 0.0), Paint::None, 0.0)));
        let mut group = Arc::new(Node::group(NodeId(1), vec![black.clone(), cyan.clone()]));
        let before = group.clone();
        assert!(OverprintBlack::default().apply_deep(&mut group, &[]));
        let members = group.children().unwrap();
        assert!(members[0].appearance.fill().unwrap().overprint && !black.has_overprint(), "the copy is marked, not the original");
        assert!(Arc::ptr_eq(&members[1], &cyan), "the cyan member is shared, not copied");
        assert!(!before.has_overprint());
        let marked = group.clone();
        assert!(!OverprintBlack::default().apply_deep(&mut group, &[]), "nothing left to change");
        assert!(Arc::ptr_eq(&group, &marked), "and nothing is copied");
    }

    /// A gray image colorized with `color`, its color overprinting, with the fill row `fill`.
    fn colorized(color: Paint, fill: Paint) -> Node {
        let im = crate::ImageObject {
            key: "pic".into(),
            width: 1,
            height: 1,
            xf: craft_geom::Affine::IDENTITY,
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let mut n = Node::new(NodeId(1), NodeKind::Image(Box::new(im)));
        n.appearance = Appearance::basic(fill, Paint::None, 0.0).into();
        n.extras_mut().colorize = Some(Box::new(color));
        n.extras_mut().colorize_overprint = true;
        n
    }

    #[test]
    fn a_white_colorized_image_knocks_out_under_discard_white() {
        let image = |color: Paint, discard_white: bool| {
            let mut a = Arc::new(colorized(color, Paint::None));
            darken_overprints(&mut a, &DiscardWhite::new(discard_white), &BTreeMap::new(), &|_, _| false);
            a.blend
        };
        let white = Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.0));
        assert_eq!(image(white.clone(), true), BlendMode::Normal, "white knocks out, as a white fill does");
        assert_eq!(image(white, false), BlendMode::Darken);
        assert_eq!(image(cmyk(0.0, 0.0, 0.0, 1.0), true), BlendMode::Darken);
    }

    /// A tint above 0% of a spot ink whose color is white keeps overprinting with Discard White
    /// Overprint, as an image's color and as a fill; a 0% tint, a process white and a swatch that
    /// is not spot knock out.
    #[test]
    fn a_white_spot_ink_keeps_overprinting_under_discard_white() {
        let mut doc = Document::new(100.0, 100.0);
        let white = Color::cmyk(0.0, 0.0, 0.0, 0.0);
        doc.swatches.push(crate::Swatch { name: "White Ink".into(), paint: Paint::solid(white), global: true, spot: true });
        doc.swatches.push(crate::Swatch { name: "Paper".into(), paint: Paint::solid(white), global: true, spot: false });
        doc.setup.discard_white_overprint = true;
        let discard = DiscardWhite::of(&doc);
        let linked = |name: &str, tint: f32| Paint::Solid { color: white, swatch: Some(name.into()), tint };
        let blend = |color: Paint, fill: Paint| {
            let mut n = colorized(color, Paint::None);
            if let Some(f) = n.appearance.fill_mut() {
                f.paint = fill;
                f.overprint = true;
            }
            let mut a = Arc::new(n);
            darken_overprints(&mut a, &discard, &BTreeMap::new(), &|_, _| false);
            (a.blend, a.appearance.fill().map(|f| f.blend))
        };
        let spot = linked("White Ink", 0.5);
        assert_eq!(blend(spot.clone(), spot.clone()), (BlendMode::Darken, Some(BlendMode::Darken)));
        assert!(!discard.paper_white(&spot) && !discard.discards(&spot));
        for knocks_out in [linked("White Ink", 0.0), linked("Paper", 1.0), Paint::solid(white)] {
            assert!(discard.discards(&knocks_out), "{knocks_out:?}");
            assert_eq!(blend(knocks_out.clone(), knocks_out.clone()).0, BlendMode::Normal, "{knocks_out:?}");
        }
        assert!(!DiscardWhite::new(false).discards(&Paint::solid(white)));
    }

    #[test]
    fn a_colorized_image_showing_pixels_that_refuse_its_color_keeps_knocking_out() {
        let blend = |images: &BTreeMap<String, ImageBlob>| {
            let mut a = Arc::new(colorized(cmyk(0.0, 0.0, 0.0, 1.0), Paint::None));
            darken_overprints(&mut a, &DiscardWhite::new(false), images, &|_, _| false);
            a.blend
        };
        let bytes = crate::links::missing_placeholder().unwrap();
        let preview = Arc::new(bytes.clone());
        let shown = ImageBlob { mime: "image/png".into(), bytes: preview.clone(), proxy: Some(preview), file_font: Default::default() };
        assert!(!shown.takes_colorize());
        assert_eq!(blend(&BTreeMap::from([("pic".to_string(), shown)])), BlendMode::Normal, "a full-color preview is drawn as it is");
        let own = ImageBlob::new("image/png", bytes);
        assert_eq!(blend(&BTreeMap::from([("pic".to_string(), own)])), BlendMode::Darken, "the image's own pixels take the color");
    }

    #[test]
    fn a_colorized_image_darkens_unless_its_rows_draw_an_effect() {
        let blend = |effect: Option<(&str, bool)>, overprint: bool| {
            let mut n = colorized(cmyk(0.0, 0.0, 0.0, 1.0), cmyk(1.0, 0.0, 0.0, 0.0));
            if let Some(f) = n.appearance.fill_mut() {
                f.overprint = overprint;
                if let Some((id, visible)) = effect {
                    f.effects.push(crate::Effect { id: id.into(), params: serde_json::json!({}), visible });
                }
            }
            let mut a = Arc::new(n);
            darken_overprints(&mut a, &DiscardWhite::new(false), &BTreeMap::new(), &|_, _| false);
            a.blend
        };
        let shape = "convertToShape.rectangle";
        assert_eq!(blend(None, false), BlendMode::Darken, "a row with no effect paints nothing on an image");
        assert_eq!(blend(Some((shape, false)), false), BlendMode::Darken, "nor one whose effect is hidden");
        assert_eq!(blend(Some(("path.offsetPath", true)), false), BlendMode::Darken, "nor one whose effect gives it no shape");
        assert_eq!(blend(Some((shape, true)), false), BlendMode::Normal, "a knocking-out row drawn by its effect keeps knocking out");
        assert_eq!(blend(Some(("path.outlineObject", true)), false), BlendMode::Normal, "Outline Object gives a row a shape too");
        assert_eq!(blend(Some((shape, true)), true), BlendMode::Darken, "with an overprinting row the whole image overprints");
    }

    #[test]
    fn a_colorized_image_darkens_past_a_row_with_no_opacity() {
        let blend = |stroke: bool, opacity: f32| {
            let mut n = colorized(cmyk(0.0, 0.0, 0.0, 1.0), Paint::None);
            let effect = crate::Effect { id: "convertToShape.rectangle".into(), params: serde_json::json!({}), visible: true };
            if stroke {
                if let Some(s) = n.appearance.stroke_mut() {
                    s.paint = cmyk(1.0, 0.0, 0.0, 0.0);
                    s.width = 1.0;
                    s.opacity = opacity;
                    s.effects.push(effect);
                }
            } else if let Some(f) = n.appearance.fill_mut() {
                f.paint = cmyk(1.0, 0.0, 0.0, 0.0);
                f.opacity = opacity;
                f.effects.push(effect);
            }
            let mut a = Arc::new(n);
            darken_overprints(&mut a, &DiscardWhite::new(false), &BTreeMap::new(), &|_, _| false);
            a.blend
        };
        assert_eq!(blend(false, 0.0), BlendMode::Darken, "a fill with no opacity paints nothing");
        assert_eq!(blend(true, 0.0), BlendMode::Darken, "nor a stroke with no opacity");
        assert_eq!(blend(false, 0.5), BlendMode::Normal, "a fill with some opacity still knocks out");
        assert_eq!(blend(true, 0.5), BlendMode::Normal, "and so does a stroke");
    }

    #[test]
    fn a_colorized_image_with_a_node_effect_keeps_knocking_out() {
        let blend = |id: &str, visible: bool| {
            let mut n = colorized(cmyk(0.0, 0.0, 0.0, 1.0), Paint::None);
            n.appearance.effects.push(crate::Effect { id: id.into(), params: serde_json::json!({}), visible });
            let mut a = Arc::new(n);
            darken_overprints(&mut a, &DiscardWhite::new(false), &BTreeMap::new(), &|_, _| false);
            a.blend
        };
        assert_eq!(blend("stylize.dropShadow", true), BlendMode::Normal, "a drop shadow is not darkened with the image");
        assert_eq!(blend("stylize.outerGlow", true), BlendMode::Normal, "nor an outer glow");
        assert_eq!(blend("stylize.innerGlow", true), BlendMode::Normal, "nor an inner glow");
        assert_eq!(blend("artistic.neonGlow", true), BlendMode::Normal, "nor a raster effect");
        assert_eq!(blend("stylize.dropShadow", false), BlendMode::Darken, "a hidden effect draws nothing");
        assert_eq!(blend("distort.roughen", true), BlendMode::Darken, "a geometry effect reshapes the image itself");
        assert_eq!(blend("warp.arc", true), BlendMode::Darken, "so does a warp");
    }

    #[test]
    fn overprint_black_takes_a_black_colorized_image() {
        let off = |mut n: Node| {
            n.extras_mut().colorize_overprint = false;
            Arc::new(n)
        };
        let mut a = off(colorized(cmyk(0.0, 0.0, 0.0, 1.0), Paint::None));
        assert!(!OverprintBlack { fill: false, ..Default::default() }.apply_deep(&mut a, &[]), "the color is the image's fill");
        assert!(OverprintBlack::default().apply_deep(&mut a, &[]) && a.colorize_overprints());
        assert!(!OverprintBlack::default().apply_deep(&mut a, &[]), "nothing left to change");
        assert!(OverprintBlack { remove: true, ..Default::default() }.apply_deep(&mut a, &[]) && !a.colorize_overprints());
        let mut cyan = off(colorized(cmyk(1.0, 0.0, 0.0, 0.0), Paint::None));
        assert!(!OverprintBlack::default().apply_deep(&mut cyan, &[]), "a cyan image is not black");
    }

    #[test]
    fn clearing_overprints_clears_the_flag_of_an_image_without_a_color() {
        let mut n = colorized(cmyk(0.0, 0.0, 0.0, 1.0), Paint::None);
        n.extras_mut().colorize = None;
        let mut a = Arc::new(n);
        clear_overprints(&mut a);
        Arc::make_mut(&mut a).extras_mut().colorize = Some(Box::new(cmyk(0.0, 0.0, 0.0, 1.0)));
        assert!(!a.colorize_overprints(), "a color given later knocks out");
    }

    #[test]
    fn clearing_overprints_clears_the_paint_of_a_type_path() {
        let mut text = TextObject::point(Point::ZERO, "Hi", CharStyle::default());
        let mut frame = Appearance::basic(cmyk(0.0, 0.0, 0.0, 1.0), Paint::None, 0.0);
        frame.fill_mut().unwrap().overprint = true;
        text.type_path_paint = Some(Box::new(frame));
        let mut a = Arc::new(Node::new(NodeId(1), NodeKind::Text(Box::new(text))));
        clear_overprints(&mut a);
        let NodeKind::Text(text) = &a.kind else { panic!("text") };
        assert!(!text.type_path_paint.as_deref().unwrap().fill().unwrap().overprint);
    }

    /// The fills of a path and of type that overprint with `paint`, as [`darken_uneven_overprints`]
    /// leaves them. Neither blends with the ink below it any more.
    fn on_a_plate(paint: Paint) -> [Paint; 2] {
        let mut n = Node::path(NodeId(1), Default::default(), Appearance::basic(paint.clone(), Paint::None, 0.0));
        n.appearance.fill_mut().unwrap().overprint = true;
        let style = CharStyle { fill: paint, overprint_fill: true, ..Default::default() };
        let text = Node::new(NodeId(2), NodeKind::Text(Box::new(TextObject::point(Point::ZERO, "Hi", style))));
        let mut a = Arc::new(Node::group(NodeId(3), vec![Arc::new(n), Arc::new(text)]));
        darken_uneven_overprints(&mut a, &BTreeMap::new(), &|_| false);
        let [path, text] = a.children().unwrap().as_slice() else { panic!("a path and type") };
        let fill = path.appearance.fill().unwrap();
        assert_eq!(fill.blend, BlendMode::Normal);
        let NodeKind::Text(text) = &text.kind else { panic!("type") };
        assert!(!text.runs[0].style.overprint_fill);
        [fill.paint.clone(), text.runs[0].style.fill.clone()]
    }

    #[test]
    fn overprinting_gradients_are_clear_only_where_a_postscript_plate_has_paper() {
        let pad = vectorcraft_color::GradientSpread::Pad;
        let reflect = vectorcraft_color::GradientSpread::Reflect;
        // Stops (offset, ink), and places along the gradient with whether it prints there.
        type Case<'a> = (vectorcraft_color::GradientSpread, &'a [(f32, f32)], &'a [(f32, bool)]);
        let cases: &[Case] = &[
            (pad, &[(0.0, 0.2), (1.0, 0.6)], &[(-1.0, true), (0.5, true), (2.0, true)]),
            (pad, &[(0.0, 0.0), (1.0, 0.6)], &[(-1.0, false), (0.1, true), (2.0, true)]),
            (pad, &[(0.0, 0.6), (1.0, 0.0)], &[(-1.0, true), (0.9, true), (2.0, false)]),
            (pad, &[(0.0, 0.0), (0.0, 0.2), (1.0, 0.6)], &[(-1.0, true), (0.0, true)]),
            (pad, &[(0.0, 0.6), (1.0, 0.2), (1.0, 0.0)], &[(1.0, true), (2.0, true)]),
            (pad, &[(0.0, 0.6), (0.4, 0.0), (0.7, 0.0), (1.0, 0.6)], &[(0.3, true), (0.5, false), (0.8, true)]),
            // A ramp shorter than what is cleared next to its white end still prints.
            (pad, &[(0.0, 0.0), (0.0008, 0.6), (1.0, 0.6)], &[(-1.0, false), (0.0006, true), (1.0, true)]),
            // A lone paper white stop between two others is a place, not a stretch.
            (pad, &[(0.0, 0.6), (0.5, 0.0), (1.0, 0.6)], &[(0.4, true), (0.5, true), (0.6, true)]),
            (reflect, &[(0.0, 0.0), (1.0, 0.6)], &[(0.0, true), (0.5, true)]),
        ];
        for &(spread, inks, places) in cases {
            let mut g = vectorcraft_color::GradientPaint::new(Default::default());
            g.gradient.spread = spread;
            g.gradient.stops = inks.iter().map(|&(at, k)| GradientStop::new(at, Color::Gray { k })).collect();
            for paint in on_a_plate(Paint::Gradient(Box::new(g.clone()))) {
                let Paint::Gradient(plate) = &paint else { panic!("a gradient") };
                for &(at, prints) in places {
                    assert_eq!(plate.gradient.sample(at).1, if prints { 1.0 } else { 0.0 }, "{inks:?} at {at}");
                }
            }
        }
    }

    #[test]
    fn a_contour_gradient_too_faint_to_print_is_clear_on_a_postscript_plate() {
        // 0.1% ink rounds to none in the cells of a contour gradient, not in the ramp of a linear one.
        for (kind, prints) in [(GradientKind::Contour, 0.0), (GradientKind::Linear, 1.0)] {
            let mut g = vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient { kind, ..Default::default() });
            g.gradient.stops = [(0.0, 0.001), (0.5, 0.001), (1.0, 0.6)].map(|(at, k)| GradientStop::new(at, Color::Gray { k })).to_vec();
            for paint in on_a_plate(Paint::Gradient(Box::new(g.clone()))) {
                let Paint::Gradient(plate) = &paint else { panic!("a gradient") };
                assert_eq!([0.2, 0.8].map(|at| plate.gradient.sample(at).1), [prints, 1.0], "{kind:?}");
            }
        }
    }

    #[test]
    fn an_overprinting_freeform_gradient_clears_the_paper_of_a_postscript_plate() {
        // A tint of 0.1%, including 20% ink at 0.5% opacity, rounds to no ink, and so does the one
        // level that 0.58% ink rounds to at 48% opacity.
        let cases = [(0.0, 1.0, true), (0.001, 1.0, true), (0.2, 1.0, false), (0.2, 0.005, true), (0.0058, 0.48, true)];
        for (faint, opacity, clears) in cases {
            let point = |x: f64, k, opacity| vectorcraft_color::FreeformPoint {
                opacity,
                ..vectorcraft_color::FreeformPoint::new(Point::new(x, 0.0), Color::Gray { k })
            };
            let mut g = vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient { kind: GradientKind::Freeform, ..Default::default() });
            g.freeform = Some(vectorcraft_color::Freeform { points: vec![point(0.0, faint, opacity), point(10.0, 0.6, 1.0)], ..Default::default() });
            for paint in on_a_plate(Paint::Gradient(Box::new(g))) {
                assert!(matches!(&paint, Paint::Gradient(g) if g.clears_paper() == clears), "{faint} at opacity {opacity}");
                assert_eq!(crate::coverage::paint_shows_below(&paint), clears || opacity < 1.0, "{faint} at opacity {opacity}");
            }
        }
    }

    #[test]
    fn clearing_overprints_clears_type_path_rows() {
        let black = Paint::solid(Color::BLACK);
        let mut path = Appearance::basic(black.clone(), black, 1.0);
        for row in &mut path.items {
            *row.overprint_mut() = true;
        }
        let mut text = TextObject::point(Point::ZERO, "Hi", CharStyle::default());
        text.kind = crate::TextKind::Area { frame: craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 100.0, 50.0)) };
        text.type_path_paint = Some(Box::new(path));
        let node = Arc::new(Node::new(NodeId(1), NodeKind::Text(Box::new(text))));
        for (images, characters) in [(false, false), (false, true), (true, false), (true, true)] {
            let mut copy = Arc::clone(&node);
            assert!(overprints_anywhere(&copy, images, characters));
            clear(&mut copy, images, characters);
            assert!(!copy.has_overprint());
        }

        let mut point = node;
        let NodeKind::Text(text) = &mut Arc::make_mut(&mut point).kind else { panic!("text") };
        text.kind = crate::TextKind::Point;
        assert!(!overprints_anywhere(&point, true, true));
        clear_overprints(&mut point);
        let NodeKind::Text(text) = &point.kind else { panic!("text") };
        assert!(text.type_path_paint.as_ref().unwrap().items.iter().all(|row| !row.overprint()));
    }

    #[test]
    fn legacy_overprint_black_list_migrates() {
        let mut d = Document::new(100.0, 100.0);
        let layer = d.default_layer().unwrap();
        let k = cmyk(0.0, 0.0, 0.0, 1.0);
        let a = d.alloc_id();
        d.insert(Some(layer), usize::MAX, Node::path(a, Default::default(), Appearance::basic(k.clone(), cmyk(1.0, 0.0, 0.0, 0.0), 1.0))).unwrap();
        let b = d.alloc_id();
        d.insert(Some(layer), usize::MAX, Node::path(b, Default::default(), Appearance::basic(k, Paint::None, 1.0))).unwrap();
        d.unknown.insert(LEGACY_OVERPRINT_KEY.into(), serde_json::json!([a.0]));
        d.migrate_overprint_black();
        assert!(!d.unknown.contains_key(LEGACY_OVERPRINT_KEY));
        let na = d.node(a).unwrap();
        assert!(na.appearance.fill().unwrap().overprint && !na.appearance.stroke().unwrap().overprint, "the black fill, not the cyan stroke");
        assert!(!d.node(b).unwrap().has_overprint(), "objects not listed keep knocking out");
    }

    #[test]
    fn an_element_over_its_knockout_shape_stays_an_element_of_the_group() {
        let yellow = || {
            let mut n = Node::path(NodeId(5), Default::default(), Appearance::basic(cmyk(0.0, 0.0, 1.0, 0.0), Paint::None, 1.0));
            n.appearance.fill_mut().unwrap().overprint = true;
            (n.opacity, n.blend) = (0.5, BlendMode::Multiply);
            n
        };
        let mut layer = Node::layer(NodeId(6), "Top", crate::LayerColor::Preset(0));
        layer.blend = BlendMode::Multiply;
        layer.children_mut().unwrap().push(Arc::new(yellow()));
        for element in [Arc::new(yellow()), Arc::new(layer)] {
            let mut left = element.clone();
            let n = match element.kind {
                NodeKind::Layer { .. } => Arc::make_mut(&mut Arc::make_mut(&mut left).children_mut().unwrap()[0]),
                _ => Arc::make_mut(&mut left),
            };
            *n.appearance.items[0].paint_mut() = Paint::None;
            let shape = Arc::new(knockout_shape_of(&element, &left));
            assert!(only_knocks_out(&shape));
            let drawn = &shape.children().unwrap()[0];
            assert_eq!((drawn.opacity, drawn.blend, any_overprints(drawn)), (1.0, BlendMode::Normal, false));
            let around = Arc::new(over_knockout_shape(element.clone(), shape.clone()));
            assert_eq!(matches!(around.kind, NodeKind::Layer { .. }), matches!(element.kind, NodeKind::Layer { .. }));
            let elements = Node::knockout_elements(std::slice::from_ref(&around));
            assert_eq!(elements.len(), 2);
            assert!(Arc::ptr_eq(elements[0], &shape) && Arc::ptr_eq(elements[1], &element));
            assert!(Arc::ptr_eq(over_its_knockout_shape(&around), &element) && Arc::ptr_eq(over_its_knockout_shape(&element), &element));
        }
        // An opacity that defines the shape stays.
        let left = Node::path(NodeId(5), Default::default(), Appearance::basic(Paint::None, Paint::None, 1.0));
        let shape = knockout_shape_of(&Arc::new(Node { knockout_shape: true, ..yellow() }), &left);
        assert_eq!(shape.children().unwrap()[0].opacity, 0.5);
    }

    /// A shape keeps the paint left out and the paint a visible effect needs: one that draws from it, or that
    /// follows the strokes. An effect that only moves or reshapes the object needs none.
    #[test]
    fn a_knockout_shape_holds_only_the_paint_left_out() {
        let (black, yellow) = (cmyk(0.0, 0.0, 0.0, 0.5), cmyk(0.0, 0.0, 1.0, 0.0));
        let both = Node::path(NodeId(5), Default::default(), Appearance::basic(black.clone(), yellow.clone(), 4.0));
        let mut left = both.clone();
        left.appearance.stroke_mut().unwrap().paint = Paint::None;
        let paints = |whole: &Node, left: &Node| {
            let shape = knockout_shape_of(&Arc::new(whole.clone()), left);
            let look = &shape.children().unwrap()[0].appearance;
            let stroke = look.stroke().unwrap();
            // A stroke that is only measured is hidden.
            assert_eq!(stroke.visible, !stroke.measure_in_clip_fill);
            ([look.fill().unwrap().paint.clone(), stroke.paint.clone()], !stroke.visible)
        };
        assert_eq!(paints(&both, &left), ([Paint::None, yellow.clone()], false));
        let mut without_fill = both.clone();
        without_fill.appearance.fill_mut().unwrap().paint = Paint::None;
        assert_eq!(paints(&both, &without_fill), ([black.clone(), Paint::None], false));
        // Whether an effect on the object needs the fill and the stroke, and whether one on the fill does.
        let (no, yes) = (serde_json::json!(false), serde_json::json!(true));
        let number = serde_json::json!(1);
        let cases = [
            ("dropShadow", &no, false, [false, false], [false, false]),
            ("dropShadow", &no, true, [true, true], [true, false]),
            ("distort.transform", &no, true, [false, false], [false, false]),
            ("distort.twist", &no, true, [false, false], [false, false]),
            ("distort.twist", &yes, true, [false, true], [false, false]),
            ("distort.twist", &number, true, [false, true], [false, false]),
            ("path.outlineStroke", &no, true, [false, true], [false, true]),
        ];
        for (id, measures_strokes, visible, on_object, on_fill) in cases {
            let effect = crate::Effect { id: id.into(), params: serde_json::json!({"strokeBounds": measures_strokes}), visible };
            for (to_fill, [needs_fill, needs_stroke]) in [(false, on_object), (true, on_fill)] {
                let [whole, no_stroke, no_fill] = [&both, &left, &without_fill].map(|n| {
                    let mut n = n.clone();
                    let effects = if to_fill { &mut n.appearance.fill_mut().unwrap().effects } else { &mut n.appearance.effects };
                    effects.push(effect.clone());
                    n
                });
                let what = format!("{id}, strokeBounds {measures_strokes}, visible {visible}, on the fill {to_fill}");
                let fill = if needs_fill { black.clone() } else { Paint::None };
                assert_eq!(paints(&whole, &no_stroke), ([fill, yellow.clone()], false), "{what}");
                // A shadow keeps the stroke. An effect that follows it only measures it.
                let measured = needs_stroke && id != "dropShadow";
                let stroke = if needs_stroke { yellow.clone() } else { Paint::None };
                assert_eq!(paints(&whole, &no_fill), ([black.clone(), stroke], measured), "{what}");
                if measured {
                    // The object that is drawn can have lost the stroke in the same way.
                    let mut hidden = whole.clone();
                    leave_out_item(hidden.appearance.items.iter_mut().find(|i| !i.is_fill()).unwrap(), true);
                    assert_eq!(paints(&whole, &hidden), ([Paint::None, yellow.clone()], false), "{what}");
                }
            }
        }
        // Convert to Shape sizes its shape by the area that is painted, with its option.
        for (on_art, needs) in [(false, false), (true, true)] {
            let params = serde_json::json!({"onArt": on_art});
            let effect = crate::Effect { id: "convertToShape.rectangle".into(), params, visible: true };
            let [whole, part] = [&both, &without_fill].map(|n| {
                let mut n = n.clone();
                n.appearance.effects.push(effect.clone());
                n
            });
            let stroke = if needs { yellow.clone() } else { Paint::None };
            assert_eq!(paints(&whole, &part), ([black.clone(), stroke], false), "onArt {on_art}");
        }
        // An Outline Stroke on a fill that is hidden makes nothing, so the fill needs no stroke.
        let outline = crate::Effect { id: "path.outlineStroke".into(), params: serde_json::json!({}), visible: true };
        let [whole, part] = [&both, &without_fill].map(|n| {
            let mut n = n.clone();
            let mut hidden = n.appearance.fill().unwrap().clone();
            hidden.effects.push(outline.clone());
            hidden.visible = false;
            n.appearance.items.push(AppearanceItem::Fill(hidden));
            n
        });
        let shape = knockout_shape_of(&Arc::new(whole), &part);
        let look = &shape.children().unwrap()[0].appearance;
        let strokes: Vec<&Paint> = look.items.iter().filter(|i| !i.is_fill()).map(|i| i.paint()).collect();
        assert_eq!(strokes, [&Paint::None]);
        // An effect on a group measures the strokes of its members.
        let twist = crate::Effect { id: "distort.twist".into(), params: serde_json::json!({"strokeBounds": true}), visible: true };
        let [whole, part] = [&both, &without_fill].map(|n| {
            let mut group = Node::group(NodeId(6), vec![Arc::new(n.clone())]);
            group.appearance.effects.push(twist.clone());
            group
        });
        let shape = knockout_shape_of(&Arc::new(whole), &part);
        let member = &shape.children().unwrap()[0].children().unwrap()[0].appearance;
        assert_eq!([&member.fill().unwrap().paint, &member.stroke().unwrap().paint], [&black, &yellow]);
        assert!(!member.stroke().unwrap().visible && member.stroke().unwrap().measure_in_clip_fill);
    }

    /// An image that a group still draws leaves the knockout shape of the group. In a group that an effect
    /// reshapes it keeps its place there, which the effect measures.
    #[test]
    fn an_image_in_a_reshaped_group_keeps_its_place_in_the_knockout_shape() {
        let image = crate::ImageObject {
            key: "photo".into(),
            width: 1,
            height: 1,
            xf: craft_geom::Affine::scale(100.0),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let photo = Node::new(NodeId(6), NodeKind::Image(Box::new(image)));
        for reshaped in [false, true] {
            let look = Appearance::basic(cmyk(0.0, 0.0, 1.0, 0.0), Paint::None, 0.0);
            let square = Node::path(NodeId(5), craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0)), look);
            let mut whole = Node::group(NodeId(7), vec![Arc::new(square), Arc::new(photo.clone())]);
            if reshaped {
                whole.appearance.effects.push(crate::Effect { id: "distort.twist".into(), params: serde_json::json!({"angle": 30}), visible: true });
            }
            let mut drawn = whole.clone();
            *Arc::make_mut(&mut drawn.children_mut().unwrap()[0]).appearance.items[0].paint_mut() = Paint::None;
            let shape = knockout_shape_of(&Arc::new(whole), &drawn);
            let left = &shape.children().unwrap()[0].children().unwrap()[1];
            assert_eq!((left.visible, left.opacity), if reshaped { (true, 0.0) } else { (false, 1.0) }, "reshaped {reshaped}");
        }
    }

    /// An opacity mask stays only when it defines the knockout shape.
    #[test]
    fn an_opacity_mask_stays_when_it_defines_the_knockout_shape() {
        let mut whole = Node::path(NodeId(5), Default::default(), Appearance::basic(cmyk(0.0, 0.0, 1.0, 0.0), Paint::None, 1.0));
        let drawn = Node::path(whole.id, Default::default(), Appearance::default());
        let mask = crate::OpacityMask::new(Node::path(NodeId(6), Default::default(), Appearance::default()), true);
        whole.extras_mut().mask = Some(Box::new(mask.clone()));
        for knockout_shape in [false, true] {
            whole.knockout_shape = knockout_shape;
            let shape = knockout_shape_of(&Arc::new(whole.clone()), &drawn);
            assert_eq!(shape.children().unwrap()[0].extras().mask.as_deref(), knockout_shape.then_some(&mask));
        }
    }

    #[test]
    fn overprint_round_trips_and_old_layers_load() {
        let mut f = crate::FillLayer::new(Paint::None);
        assert!(!serde_json::to_string(&f).unwrap().contains("overprint"), "off is not written");
        f.overprint = true;
        let back: crate::FillLayer = serde_json::from_str(&serde_json::to_string(&f).unwrap()).unwrap();
        assert!(back.overprint);
        let old: crate::StrokeLayer = serde_json::from_str(r#"{"paint":{"type":"none"},"width":2.0}"#).unwrap();
        assert!(!old.overprint);
        let st = CharStyle { overprint_stroke: true, ..CharStyle::default() };
        let back: CharStyle = serde_json::from_str(&serde_json::to_string(&st).unwrap()).unwrap();
        assert!(back.overprint_stroke && !back.overprint_fill);
    }
}
