//! Long filled paths and clipping paths, written in parts.
//!
//! Some PDF renderers rasterize a path within a fixed number of pixels along its outline (2^22),
//! and drop the end of a path that crosses more: a filled path that long, and the art under such a
//! clipping path, then loses whole areas, at high resolutions only. A path that long is drawn in parts
//! instead, each within a rectangle of its own:
//!
//! - A path filled with an opaque paint is filled once for each part.
//! - An opaque image in a clipping path is drawn once for each part of the path. An image in two
//!   clipping paths, one inside the other, is drawn once for each part of both. In a file without
//!   transparency and in a PDF knockout group, so is other opaque art.
//! - Other fills, and other art in a clipping path, would show where neighboring parts overlap. They are
//!   drawn once, through a soft mask that the parts are filled in.
//!
//! [`super::long_stroke`] does the same for strokes.

use std::cell::OnceCell;
use std::sync::Arc;

use kurbo::{ParamCurve, PathSeg, Point};

use super::entry::MAX_PDF14_REAL;
use super::exporter::{alpha_mask, ctm, rule, to_path, white};
use super::long_stroke::may_be_long;
use super::nodes::{has_area, opaque_paint, rounded_out};
use super::{
    Affine, AppearanceItem, BezPath, BlendMode, Exporter, Fill, FillRule, Node, NodeKind, NormalizedF32, Path, PathEl, Rect, Shape, StrokeAlign,
    Surface, TextObject, krilla,
};

/// The longest outline of one part, in points across and down the page: 2400 dpi crosses less than
/// 2^22 pixels along it.
const MAX_OUTLINE: f64 = 125_000.0;

/// How far the rectangles of neighboring parts reach over the line between them, in points. From
/// 18 dpi up, every pixel along that line is then whole in one of them, and no paper shows there. A
/// renderer that antialiases paints the edges of the path again in each rectangle, which makes them
/// a fraction of a pixel heavier where rectangles overlap: the reach is no larger than that needs.
const OVERLAP: f64 = 2.0;

/// The most parts a path is written in, which bounds the time and memory they take. A path that needs
/// more is written whole.
pub(super) const MAX_PARTS: usize = 128;

/// The most objects drawn again for the parts of a clipping path, over all of its parts and those of the
/// clipping paths in the art. Art that needs more stays in the whole path.
const MAX_REPEATED: usize = 1 << 14;

/// The lengths [`split`] works to, in the space of the path.
#[derive(Clone, Copy)]
pub(super) struct Limits {
    pub(super) outline: f64,
    pub(super) overlap: f64,
}

impl Limits {
    /// The lengths for a path that `to_page` places on the page: no outline within them is longer than
    /// [`MAX_OUTLINE`] there, and no overlap across a vertical or horizontal line of the path's own
    /// space is narrower than [`OVERLAP`]. `None` for a transform that draws nothing.
    pub(super) fn on_page(to_page: Affine) -> Option<Self> {
        let [a, b, c, d, _, _] = to_page.as_coeffs();
        let longest = (a.abs() + b.abs()).max(c.abs() + d.abs());
        let limits = Self { outline: MAX_OUTLINE / longest, overlap: OVERLAP * a.hypot(b).max(c.hypot(d)) / to_page.determinant().abs() };
        (limits.outline > 0.0 && limits.outline.is_finite() && limits.overlap.is_finite()).then_some(limits)
    }

    /// Whether an overlap can be lost somewhere in `area`: paths are written as `f32`, which rounds it away
    /// far from the origin.
    pub(super) fn loses_overlap(self, area: Rect) -> bool {
        let farthest = [area.x0, area.x1, area.y0, area.y1].iter().fold(0.0_f64, |far, v| far.max(v.abs()));
        farthest * f64::from(f32::EPSILON) * 4.0 > self.overlap
    }

    /// Whether the outline of `path`, with its contours closed, may be longer than one part.
    fn may_be_passed_by(self, path: &BezPath) -> bool {
        // The line that closes a contour is no longer than the rest of it.
        2.0 * path.segments().map(|g| outline(&g)).sum::<f64>() > self.outline
    }
}

/// Closed contours, each a run of joined segments that ends where it starts.
type Contours = Vec<Vec<PathSeg>>;

/// A part of clipping paths inside one another: inside `area`, each of `paths` covers what that whole
/// path covers.
struct Part {
    area: Rect,
    paths: Vec<BezPath>,
}

/// A [`Part`] as it is written on a surface: its rectangle and its paths.
struct WrittenPart {
    bounds: Rect,
    area: Path,
    paths: Vec<Path>,
}

/// Fills `parts`, each of one path, with the current fill of `s`.
fn draw_parts(s: &mut Surface, parts: &[WrittenPart]) {
    for part in parts {
        s.push_clip_path(&part.area, &krilla::paint::FillRule::NonZero);
        for path in &part.paths {
            s.draw_path(path);
        }
        s.pop();
    }
}

/// A line across the page that parts are cut along, and the side of it to cut off.
#[derive(Clone, Copy)]
struct Cut {
    /// Whether the line is at an x coordinate.
    x: bool,
    at: f64,
    /// Whether what is past `at` is cut off, else what is before it.
    past: bool,
}

impl Cut {
    /// Whether `p` is on the line or on the side cut off.
    fn takes(self, p: Point) -> bool {
        let v = if self.x { p.x } else { p.y };
        if self.past { v >= self.at } else { v <= self.at }
    }
}

impl Exporter<'_> {
    /// Fills `bp` (`path`) with `fill`, in parts when it is longer than some renderers draw on `page`
    /// ([`Self::written_parts`]). `opaque`: the paint is opaque everywhere. A fill that shows what is
    /// below it is painted once, through a mask of the parts, or whole where there can be no mask
    /// ([`Self::masks_parts`]).
    pub(super) fn fill_path(&mut self, s: &mut Surface, (bp, path): (&BezPath, &Path), fill: Fill, opaque: bool, page: Rect) {
        let over = self.covers(s, opaque, fill.opacity);
        let parts = if over || self.masks_parts(s) { self.written_parts(s, &[bp], page, page) } else { None };
        s.set_stroke(None);
        match parts {
            None => {
                s.set_fill(Some(fill));
                s.draw_path(path);
            }
            Some(parts) if over => {
                s.set_fill(Some(fill));
                draw_parts(s, &parts);
            }
            Some(parts) => {
                let mask = parts_mask(s, &parts, fill.rule);
                self.masked = true;
                self.fill_through(s, mask, fill, bp.control_box(), page);
            }
        }
    }

    /// Whether paint of `opacity`, whose colors are opaque when `opaque`, covers what is below it on `s`,
    /// so that painting an area twice shows the same as painting it once. In a file or on a page without
    /// transparency every paint does.
    pub(super) fn covers(&self, s: &Surface, opaque: bool, opacity: NormalizedF32) -> bool {
        (opaque || self.pdf13 || self.flattened) && opacity == NormalizedF32::ONE && !s.compositing().blends
    }

    /// Whether art can be drawn on `s` through a mask of parts: the file can hold soft masks, the flattener
    /// didn't leave the page without transparency (unless the art blends all the same, as overprinting
    /// characters on plates do), and the art is in no PDF knockout group, where it would knock out what the
    /// mask hides of it too.
    pub(super) fn masks_parts(&self, s: &Surface) -> bool {
        let compositing = s.compositing();
        !self.pdf13 && (!self.flattened || compositing.blends) && !compositing.knocks_out
    }

    /// Whether a path of `art`, or of a group in it, may be too long to write whole on `s` and needs a mask
    /// of its parts, where art can be drawn through one. A path that is painted part by part needs none
    /// ([`Self::splits`]).
    pub(super) fn may_need_parts_mask(&self, s: &Surface, art: &Node) -> bool {
        self.masks_parts(s) && Limits::on_page(Affine::scale(self.page_unit) * ctm(s)).is_some_and(|limits| self.holds_masked_path(art, limits))
    }

    /// Whether a visible path, compound path or type object of `art`, the outline of a stroke on it, or the
    /// clipping path of a clip group in it, may be longer than one part and needs a mask of its parts.
    fn holds_masked_path(&self, art: &Node, limits: Limits) -> bool {
        art.visible
            && match &art.kind {
                NodeKind::Path { path, .. } => self.masks_path(art, &path.to_bezpath(), limits),
                NodeKind::Compound { children, .. } => {
                    let mut outline = BezPath::new();
                    for path in children.iter().filter_map(|c| c.path_data()) {
                        outline.extend(path.to_bezpath());
                    }
                    self.masks_path(art, &outline, limits)
                }
                NodeKind::Text(t) => vectorcraft_effects::clip_outline(art).is_some_and(|(outline, _)| {
                    self.masks_path(art, &outline, limits) || (limits.may_be_passed_by(&outline) && !(paints_plainly(art) && self.splits_type(t)))
                }),
                _ => {
                    let clip = art.clipping_path().and_then(|c| vectorcraft_effects::clip_outline(c));
                    clip.is_some_and(|(outline, _)| limits.may_be_passed_by(&outline))
                        || art.children().into_iter().flatten().any(|c| self.holds_masked_path(c, limits))
                }
            }
    }

    /// Whether a fill or stroke of `n` along `path` may be longer than one part and needs a mask of its
    /// parts.
    fn masks_path(&self, n: &Node, path: &BezPath, limits: Limits) -> bool {
        let (long, plain) = (limits.may_be_passed_by(path), paints_plainly(n));
        n.appearance.items.iter().filter(|item| item.visible() && !item.paint().is_none()).any(|item| {
            let long = long || matches!(item, AppearanceItem::Stroke(st) if may_be_long(path, st, limits));
            long && !(plain && self.splits(item))
        })
    }

    /// Whether a long path is painted with `item` part by part in a PDF knockout group too: the paint
    /// covers itself where parts overlap ([`Self::covers_itself`]), without overprinting, and a stroke is
    /// drawn in no clipping path.
    fn splits(&self, item: &AppearanceItem) -> bool {
        let unclipped = match item {
            AppearanceItem::Fill(_) => true,
            AppearanceItem::Stroke(st) => st.align == StrokeAlign::Center && st.path_gradient().is_none(),
        };
        unclipped && !item.overprint() && self.covers_itself(item)
    }

    /// [`Self::splits`] for the characters of `t`, which have no strokes and no inline graphics then.
    fn splits_type(&self, t: &TextObject) -> bool {
        t.runs.iter().all(|r| {
            let c = &r.style;
            let opaque = c.fill_opacity >= 1.0 && opaque_paint(&c.fill) && !self.area_paint(&c.fill, true);
            opaque && !c.overprint_fill && !c.has_stroke() && r.inline.is_none()
        })
    }

    /// Whether `item` drawn over itself shows the same as drawn once: it is an opaque color or gradient,
    /// without effects, a blend mode or a brush.
    fn covers_itself(&self, item: &AppearanceItem) -> bool {
        let brushed = matches!(item, AppearanceItem::Stroke(st) if st.brush.is_some());
        let plain = item.opacity() >= 1.0 && item.effects().is_empty() && item.blend() == BlendMode::Normal && !brushed;
        plain && opaque_paint(item.paint()) && !self.area_paint(item.paint(), item.is_fill())
    }

    /// Paints `fill` through `mask`, over what `page` shows of `area`.
    pub(super) fn fill_through(&self, s: &mut Surface, mask: krilla::mask::Mask, fill: Fill, area: Rect, page: Rect) {
        let area = page.inflate(1.0, 1.0).intersect(area);
        s.push_mask(mask);
        if let Some(area) = to_path(s, &area.to_path(0.1)) {
            s.set_fill(Some(Fill { rule: krilla::paint::FillRule::NonZero, ..fill }));
            s.draw_path(&area);
        }
        s.pop();
    }

    /// Clips what is drawn next to `bp` (`path`, filled by `rule`): through a soft mask of its parts when
    /// it is longer than some renderers draw on `page`, where there can be one ([`Self::masks_parts`]).
    /// One [`Surface::pop`] ends it.
    pub(super) fn push_clip(&mut self, s: &mut Surface, (bp, path): (&BezPath, &Path), rule: krilla::paint::FillRule, page: Rect) {
        let parts = if self.masks_parts(s) { self.written_parts(s, &[bp], page, page) } else { None };
        match parts {
            Some(parts) => {
                let mask = parts_mask(s, &parts, rule);
                self.masked = true;
                s.push_mask(mask);
            }
            None => s.push_clip_path(path, &rule),
        }
    }

    /// Draws opaque art with `draw` in the clipping path `bp` (`path`, filled by `rule`): once, or once for
    /// each part of a path that is longer than some renderers draw on `page` ([`Self::written_parts`]).
    pub(super) fn draw_opaque_clipped(
        &self,
        s: &mut Surface,
        (bp, path): (&BezPath, &Path),
        rule: krilla::paint::FillRule,
        page: Rect,
        draw: impl Fn(&mut Surface),
    ) {
        let clipped = |s: &mut Surface, path: &Path| {
            s.push_clip_path(path, &rule);
            draw(s);
            s.pop();
        };
        let Some(parts) = self.written_parts(s, &[bp], page, page) else { return clipped(s, path) };
        for part in &parts {
            s.push_clip_path(&part.area, &krilla::paint::FillRule::NonZero);
            for path in &part.paths {
                clipped(s, path);
            }
            s.pop();
        }
    }

    /// `outlines`, which clip inside one another, in the parts that cover what `page` shows of them
    /// within `within`. `None` when each is short enough on `page` to write whole, or they can't be
    /// divided ([`parts`]) or written in parts.
    fn written_parts(&self, s: &Surface, outlines: &[&BezPath], page: Rect, within: Rect) -> Option<Vec<WrittenPart>> {
        let limits = Limits::on_page(Affine::scale(self.page_unit) * ctm(s))?;
        if !outlines.iter().any(|path| limits.may_be_passed_by(path)) {
            return None;
        }
        let on_page = page.inflate(1.0, 1.0);
        let shown = outlines.iter().fold(on_page.intersect(within), |shown, path| shown.intersect(path.control_box()));
        if limits.loses_overlap(shown) {
            return None;
        }
        let parts = parts(outlines, on_page, shown, limits)?;
        if parts.iter().any(|p| self.past_reals(s, p.area) || p.paths.iter().any(|path| self.past_reals(s, path.control_box()))) {
            return None;
        }
        let written = |p: &Part| {
            let paths: Option<Vec<Path>> = p.paths.iter().map(|path| to_path(s, path)).collect();
            Some(WrittenPart { bounds: p.area, area: to_path(s, &p.area.to_path(0.1))?, paths: paths? })
        };
        parts.iter().map(written).collect()
    }

    /// Whether the file holds a fraction of a point only up to [`MAX_PDF14_REAL`] from the origin, as
    /// PDF 1.3, PDF 1.4 and PDF/A files do.
    pub(super) fn limits_reals(&self) -> bool {
        !self.sixteen_bit || !self.calculators
    }

    /// Whether the file can't hold a fraction of a point somewhere in `b`, as where parts meet
    /// ([`Self::limits_reals`]).
    pub(super) fn past_reals(&self, s: &Surface, b: Rect) -> bool {
        let b = ctm(s).transform_rect_bbox(b);
        // A page counts up from its bottom, and a form down from its top.
        self.limits_reals() && [b.x0, b.x1, b.y0, b.y1, self.page_height - b.y0, self.page_height - b.y1].iter().any(|v| v.abs() > MAX_PDF14_REAL)
    }

    /// Draws the art `rest` of a clip group in the clipping path `clip` part by part. `false`, with
    /// nothing drawn, when the path is short enough on `page` to write whole, or can't be divided
    /// ([`Self::written_parts`]), or the art can't be painted over itself where parts overlap: only one
    /// opaque image is, and where there can be no soft mask ([`Self::masks_parts`]), other opaque art
    /// ([`Self::repeats`]). The art can be in one more clip group ([`inner_clip`]): each part is then in
    /// both clipping paths, so the gaps the inner one leaves stay open. Before the parts, `below` draws
    /// what the clipping path paints below the art, in no clip of this function.
    pub(super) fn clipped_in_parts(
        &mut self,
        s: &mut Surface,
        clip: &(BezPath, FillRule),
        rest: &[Arc<Node>],
        page: Rect,
        below: impl FnOnce(&mut Self, &mut Surface),
    ) -> bool {
        let Some(limits) = Limits::on_page(Affine::scale(self.page_unit) * ctm(s)) else { return false };
        let inner = inner_clip(rest, self.knockout);
        if inner.is_none() && !limits.may_be_passed_by(&clip.0) {
            return false;
        }
        let art = inner.map_or(rest, |(_, art)| art);
        let image = self.one_image(art);
        if image.is_none() && (self.masks_parts(s) || self.knockout) {
            return false;
        }
        let inner = match inner {
            Some((inner, _)) => match vectorcraft_effects::clip_outline(inner) {
                // One a file can't hold draws nothing.
                Some(outline) if to_path(s, &outline.0).is_some() => Some(outline),
                _ => return false,
            },
            None => None,
        };
        let clips: Vec<&(BezPath, FillRule)> = std::iter::once(clip).chain(&inner).collect();
        let outlines: Vec<&BezPath> = clips.iter().map(|c| &c.0).collect();
        let Some(parts) = self.written_parts(s, &outlines, page, image.unwrap_or(page)) else { return false };
        let objects: usize = art.iter().map(|n| n.count()).sum();
        // The path around this one, when it is in parts, counted this art once already.
        let (left, times) = self.repeats_left.map_or((MAX_REPEATED, parts.len()), |left| (left, parts.len().saturating_sub(1)));
        let Some(left) = left.checked_sub(objects.saturating_mul(times)) else { return false };
        // Read last: it can decode images.
        let opaque = if image.is_some() { self.is_opaque(art) } else { art.iter().all(|n| self.repeats(n)) };
        if !opaque {
            return false;
        }
        below(self, s);
        // The clipping paths in the art are divided again in each part, while there is some left.
        let outermost = self.repeats_left.replace(left).is_none();
        let paper = self.paper;
        // A hidden sublayer can be written in each part. Keep its box valid for all parts.
        let within = outlines.iter().fold(paper, |area, path| area.intersect(rounded_out(path.bounding_box())));
        if has_area(within) {
            self.paper = within;
        }
        if inner.is_some() {
            self.position_art_links(rest);
        }
        for part in parts {
            s.push_clip_path(&part.area, &krilla::paint::FillRule::NonZero);
            for (path, clip) in part.paths.iter().zip(&clips) {
                s.push_clip_path(path, &rule(clip.1));
            }
            // Several objects: those outside the part are left out of it.
            self.children(s, art, if image.is_some() { page } else { part.bounds });
            for _ in 0..=part.paths.len() {
                s.pop();
            }
        }
        self.paper = paper;
        if outermost {
            self.repeats_left = None;
        }
        true
    }

    /// Whether `n` drawn over itself shows the same as drawn once: it is made of paths filled and stroked
    /// with opaque colors and gradients and of opaque images, without effects, blend modes or brushes.
    fn repeats(&mut self, n: &Arc<Node>) -> bool {
        if !n.visible {
            return true;
        }
        if !drawn_as_is(n) {
            return false;
        }
        match &n.kind {
            NodeKind::Path { .. } | NodeKind::Compound { .. } => n.appearance.items.iter().all(|item| !item.visible() || self.covers_itself(item)),
            NodeKind::Group { children, .. } => !n.isolate && !n.knocks_out(self.knockout) && children.iter().all(|c| self.repeats(c)),
            NodeKind::Image(_) => {
                let one = std::slice::from_ref(n);
                self.one_image(one).is_some() && self.is_opaque(one)
            }
            _ => false,
        }
    }

    /// The bounds of `art` when it is one image that paints its pixels as they are.
    fn one_image(&self, art: &[Arc<Node>]) -> Option<Rect> {
        let [n] = art else { return None };
        // A piece of a distorted image may draw an image with a mask in place of its own.
        let plain = matches!(n.kind, NodeKind::Image(_))
            && drawn_as_is(n)
            && n.extras().colorize.is_none()
            && !n.is_distorted_image()
            && self.piece_image.is_none();
        if plain { n.geometric_bounds() } else { None }
    }

    /// Whether every pixel of the image `art` ([`Self::one_image`]) is opaque. Only an image with alpha
    /// is decoded. `false` when it can't be read.
    fn is_opaque(&mut self, art: &[Arc<Node>]) -> bool {
        let [n] = art else { return false };
        let NodeKind::Image(im) = &n.kind else { return false };
        let shown = self.doc.shown_image(n, im);
        let Some(blob) = self.doc.image_blob(&shown) else { return false };
        let kept = self.opaque_images.entry(Arc::as_ptr(&blob.bytes).addr());
        kept.or_insert_with(|| (blob.clone(), crate::images::is_alpha_free(&blob.bytes) || blob.is_opaque())).1
    }
}

/// A mask of `parts`, each of one path filled by `rule`.
fn parts_mask(s: &mut Surface, parts: &[WrittenPart], rule: krilla::paint::FillRule) -> krilla::mask::Mask {
    alpha_mask(s, |ms| {
        ms.set_stroke(None);
        ms.set_fill(Some(Fill { paint: white(), opacity: NormalizedF32::ONE, rule }));
        draw_parts(ms, parts);
    })
}

/// Whether the fills and strokes of `n` are painted without effects or a blend mode of the object.
fn paints_plainly(n: &Node) -> bool {
    n.blend == BlendMode::Normal && n.appearance.effects.is_empty()
}

/// Whether the fills of `n` paint nothing outside its outline: it is a path or a compound path, and none of its
/// fills has an effect or a contour gradient that goes around the outline. Type can have underlines and pictures
/// there.
pub(super) fn fills_its_outline(n: &Node) -> bool {
    let inside = |item: &AppearanceItem| !item.visible() || (item.effects().is_empty() && item.paint().contour_outset() == 0.0);
    matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) && n.appearance.effects.is_empty() && n.appearance.items.iter().all(inside)
}

/// Whether `n` is drawn, with nothing that changes how what it holds or paints is drawn.
fn drawn_as_is(n: &Node) -> bool {
    n.visible && n.opacity >= 1.0 && n.blend == BlendMode::Normal && n.appearance.effects.is_empty() && n.extras().mask.is_none()
}

/// The clipping object and the art of `art` when it is one clip group that only clips. The image that
/// Flatten Transparency makes of art with gaps in it is in such a group, around the pixels the art
/// paints, inside the clipping path of its regions. A group that is written as a transparency group,
/// isolated or knocking out what it holds (as `knockout` says for the group around it), does more.
/// So does one whose clipping object lies between the objects of its art.
fn inner_clip(art: &[Arc<Node>], knockout: bool) -> Option<(&Node, &[Arc<Node>])> {
    let [n] = art else { return None };
    let NodeKind::Group { children, clip: true } = &n.kind else { return None };
    let (below, from) = children.split_at_checked(n.clipping_path_index()?)?;
    let (clip, above) = from.split_first()?;
    let art = match (below, above) {
        ([], art) | (art, []) => art,
        _ => return None,
    };
    let paint = clip.clip_paint();
    let paints = paint.background.is_some() || paint.fill.is_some() || paint.stroke.is_some();
    (drawn_as_is(n) && !n.isolate && !n.knocks_out(knockout) && !paints).then_some((&**clip, art))
}

/// How far `seg` goes across and down, along its control points: at least as far as the curve does.
pub(super) fn outline(seg: &PathSeg) -> f64 {
    let c = seg.to_cubic();
    [(c.p0, c.p1), (c.p1, c.p2), (c.p2, c.p3)].iter().map(|(a, b)| (b.x - a.x).abs() + (b.y - a.y).abs()).sum()
}

/// The path along `segs`, which are joined, in one subpath. [`BezPath::from_path_segments`] starts a new
/// one after a piece of a segment whose end is a rounding error away from the start of the next segment.
pub(super) fn subpath(segs: impl IntoIterator<Item = PathSeg>) -> BezPath {
    let mut path = BezPath::new();
    for seg in segs {
        if path.elements().is_empty() {
            path.move_to(seg.start());
        }
        path.push(seg.as_path_el());
    }
    path
}

/// The [`outline`] of all of `contours`.
fn total(contours: &Contours) -> f64 {
    contours.iter().flatten().map(outline).sum()
}

/// The contours of `path`, each closed as a clipping path closes it.
fn contours(path: &BezPath) -> Contours {
    let mut out: Contours = vec![];
    let mut contour: Vec<PathSeg> = vec![];
    let mut finish = |contour: &mut Vec<PathSeg>| {
        if let (Some(first), Some(last)) = (contour.first(), contour.last()) {
            let (start, end) = (first.start(), last.end());
            if start != end {
                contour.push(PathSeg::Line(kurbo::Line::new(end, start)));
            }
            out.push(std::mem::take(contour));
        }
    };
    let mut at = Point::ZERO;
    let mut start = Point::ZERO;
    for el in path.elements() {
        let seg = match *el {
            PathEl::MoveTo(p) => {
                finish(&mut contour);
                (at, start) = (p, p);
                continue;
            }
            PathEl::ClosePath => {
                finish(&mut contour);
                at = start;
                continue;
            }
            PathEl::LineTo(p) => PathSeg::Line(kurbo::Line::new(at, p)),
            PathEl::QuadTo(a, p) => PathSeg::Quad(kurbo::QuadBez::new(at, a, p)),
            PathEl::CurveTo(a, b, p) => PathSeg::Cubic(kurbo::CubicBez::new(at, a, b, p)),
        };
        at = seg.end();
        contour.push(seg);
    }
    finish(&mut contour);
    out
}

/// A clipping path around what is drawn.
#[derive(Clone)]
pub(super) struct ArtClip {
    outline: Arc<(BezPath, FillRule)>,
    /// Its space → the space of the page (or of the form or pattern cell being written).
    placed: Affine,
    /// Its outline with every contour closed, made when it is first needed.
    closed: OnceCell<BezPath>,
}

impl ArtClip {
    pub(super) fn new(outline: Arc<(BezPath, FillRule)>, placed: Affine) -> Self {
        Self { outline, placed, closed: OnceCell::new() }
    }

    pub(super) fn outline(&self) -> &BezPath {
        &self.outline.0
    }

    /// Keep the boxes of `parts`, in the space that `to_page` places as [`Self::placed`] does this one,
    /// that the clipping path fills some of. A box turned in the space of the path counts as the box
    /// round it there, and one that `to_page` may place beside where it is
    /// ([`super::nodes::placed_off`]) as the box of all those places.
    pub(super) fn retain_filled(&self, parts: &mut Vec<Rect>, to_page: Affine) {
        if self.placed.determinant().abs() > 0.0 {
            let to_clip = self.placed.inverse();
            let off = super::nodes::placed_off(to_page);
            let closed = self.closed.get_or_init(|| closed(&self.outline.0));
            parts.retain(|part| {
                let area = if off > 0.0 {
                    to_clip.transform_rect_bbox(to_page.transform_rect_bbox(*part).inflate(off, off))
                } else {
                    (to_clip * to_page).transform_rect_bbox(*part)
                };
                fills_some_of(closed, self.outline.1, area)
            });
        }
    }

    /// Whether the clipping path may fill some of `b`, wherever the numbers of the file put its outline
    /// and the art in `b`, which they can move by `moved` ([`super::nodes::moved_by_rounding`]).
    /// `to_page` is as in [`Self::retain_filled`].
    pub(super) fn may_show(&self, b: Rect, moved: f64, to_page: Affine) -> bool {
        let off = super::nodes::moved_by_rounding(self.outline().control_box()) + moved;
        let mut parts = vec![b.inflate(off, off)];
        self.retain_filled(&mut parts, to_page);
        !parts.is_empty()
    }
}

/// `path` with every contour closed, as a clipping path closes it.
fn closed(path: &BezPath) -> BezPath {
    BezPath::from_path_segments(contours(path).into_iter().flatten())
}

/// Whether `path`, whose contours are [`closed`], fills some of the inside of `area` by `rule`: its
/// outline enters `area`, or goes around it.
fn fills_some_of(path: &BezPath, rule: FillRule, area: Rect) -> bool {
    if path.segments().any(|seg| enters(seg, area)) {
        return true;
    }
    let winding = path.winding(area.center());
    match rule {
        FillRule::NonZero => winding != 0,
        FillRule::EvenOdd => winding % 2 != 0,
    }
}

/// Whether `seg` has points inside `area`, found by halving it. One that comes so close to `area` that
/// hundreds of pieces don't tell counts as entering it.
fn enters(seg: PathSeg, area: Rect) -> bool {
    /// Halving a line as long as a file can hold down to a millionth of a point takes about 50 steps.
    const MAX_HALVES: usize = 512;
    let inside = |p: Point| p.x > area.x0 && p.x < area.x1 && p.y > area.y0 && p.y < area.y1;
    let near = |seg: &PathSeg| {
        let b = Shape::bounding_box(seg);
        b.x0 < area.x1 && b.x1 > area.x0 && b.y0 < area.y1 && b.y1 > area.y0
    };
    if !near(&seg) {
        return false;
    }
    let mut left = vec![seg];
    for _ in 0..MAX_HALVES {
        let Some(seg) = left.pop() else { return false };
        if inside(seg.start()) || inside(seg.end()) {
            return true;
        }
        let (a, b) = seg.subdivide();
        left.extend([a, b].into_iter().filter(near));
    }
    !left.is_empty()
}

/// `paths`, which clip inside one another, in parts where the outline of each is within `limits`, whose
/// areas together hold all of them that is in `shown`, which is on `page`. Parts that hold nothing of
/// one of them are left out. `None` when each is short enough on all of `page` to be written whole,
/// and when [`split`] stops.
fn parts(paths: &[&BezPath], page: Rect, shown: Rect, limits: Limits) -> Option<Vec<Part>> {
    let paths: Vec<Contours> = paths.iter().map(|path| contours(path)).collect();
    let paths = around(paths, page, limits);
    if paths.iter().all(|contours| total(contours) <= limits.outline) {
        return None;
    }
    let mut out = vec![];
    split(around(paths, shown, limits), shown, limits, &mut out)?;
    Some(out)
}

/// The contours of each of `paths` without what is more than an overlap outside `area`.
fn around(mut paths: Vec<Contours>, area: Rect, limits: Limits) -> Vec<Contours> {
    let area = area.inflate(limits.overlap, limits.overlap);
    for (x, at, past) in [(true, area.x0, false), (true, area.x1, true), (false, area.y0, false), (false, area.y1, true)] {
        paths = without(&paths, Cut { x, at, past }, limits);
    }
    paths
}

/// The contours of each of `paths` without what `cut` takes ([`trimmed`]).
fn without(paths: &[Contours], cut: Cut, limits: Limits) -> Vec<Contours> {
    paths.iter().map(|contours| contours.iter().filter_map(|c| trimmed(c, cut, limits.overlap)).collect()).collect()
}

/// Adds the contours of each of `paths`, which are within `area`, to `out`: as one part when the
/// outlines of each path and of the rectangle around it are short enough, else as the parts of each
/// half of `area`. `None`, which stops it, when an area only a few overlaps wide holds an outline
/// that is too long, there are more than [`MAX_PARTS`], or the operation is cancelled.
fn split(paths: Vec<Contours>, area: Rect, limits: Limits, out: &mut Vec<Part>) -> Option<()> {
    if paths.iter().any(Vec::is_empty) {
        return Some(());
    }
    if out.len() == MAX_PARTS || vectorcraft_doc::cancel::is_cancelled() {
        return None;
    }
    let around = area.inflate(limits.overlap, limits.overlap);
    // The rectangle of a part is a clipping path too.
    if 2.0 * (around.width() + around.height()) <= limits.outline && paths.iter().all(|contours| total(contours) <= limits.outline) {
        let joined = |contours: Contours| {
            let mut path = BezPath::new();
            for contour in contours {
                path.extend(subpath(contour));
                path.close_path();
            }
            path
        };
        out.push(Part { area: around, paths: paths.into_iter().map(joined).collect() });
        return Some(());
    }
    if area.width().max(area.height()) <= 4.0 * limits.overlap {
        return None;
    }
    let x = area.width() >= area.height();
    let c = area.center();
    let (first, second, at) = if x {
        (Rect::new(area.x0, area.y0, c.x, area.y1), Rect::new(c.x, area.y0, area.x1, area.y1), c.x)
    } else {
        (Rect::new(area.x0, area.y0, area.x1, c.y), Rect::new(area.x0, c.y, area.x1, area.y1), c.y)
    };
    let before = without(&paths, Cut { x, at: at + limits.overlap, past: true }, limits);
    let after = without(&paths, Cut { x, at: at - limits.overlap, past: false }, limits);
    drop(paths);
    split(before, first, limits, out)?;
    split(after, second, limits, out)
}

/// `contour` with every run of segments that `cut` takes replaced by a straight line, which stays on
/// the side cut off: what the contour covers on the other side is unchanged. Segments across the
/// line are divided until they are shorter than `step`. A contour that starts on the side cut off ends
/// there too: the runs at both ends of it are one. `None` when `cut` takes all of it.
fn trimmed(contour: &[PathSeg], cut: Cut, step: f64) -> Option<Vec<PathSeg>> {
    let mut out: Vec<PathSeg> = vec![];
    // The run that `contour` starts with.
    let mut first: Option<(Point, Point)> = None;
    // Where the run of segments cut off starts and ends.
    let mut run: Option<(Point, Point)> = None;
    let mut pending: Vec<PathSeg> = vec![];
    for seg in contour {
        pending.push(*seg);
        while let Some(seg) = pending.pop() {
            let c = seg.to_cubic();
            let taken = [c.p0, c.p1, c.p2, c.p3].map(|p| cut.takes(p));
            if taken == [true; 4] {
                run = Some((run.map_or(seg.start(), |(from, _)| from), seg.end()));
                continue;
            }
            if taken != [false; 4] && outline(&seg) > step {
                let (a, b) = seg.subdivide();
                pending.extend([b, a]);
                continue;
            }
            if out.is_empty() {
                first = run.take();
            } else if let Some((from, to)) = run.take() {
                out.push(PathSeg::Line(kurbo::Line::new(from, to)));
            }
            out.push(seg);
        }
    }
    if out.is_empty() {
        return None;
    }
    let ends = match (run, first) {
        (Some((from, _)), Some((_, to))) => Some((from, to)),
        (run, first) => run.or(first),
    };
    if let Some((from, to)) = ends {
        out.push(PathSeg::Line(kurbo::Line::new(from, to)));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use vectorcraft_color::{Color, ContourDirection, ContourGradient, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
    use vectorcraft_doc::{CharStyle, Document, Effect, FillLayer, StrokeLayer, TextRun};

    use super::*;

    /// A fill or stroke that shows more than itself where parts overlap is not painted part by part in a PDF
    /// knockout group.
    #[test]
    fn only_a_plain_fill_or_stroke_is_painted_part_by_part_in_a_knockout_group() {
        let (doc, settings) = (Document::new(100.0, 100.0), crate::PdfSettings::default());
        let ex = Exporter::new(&doc, &settings);
        let effects = || vec![Effect { id: "path.offsetPath".into(), params: serde_json::json!({}), visible: true }];
        let changes: [fn(&mut FillLayer); _] = [|_| {}, |f| f.overprint = true, |f| f.opacity = 0.5, |f| f.blend = BlendMode::Multiply];
        let fills = changes.map(|change| {
            let mut fill = FillLayer::new(Paint::solid(Color::BLACK));
            change(&mut fill);
            ex.splits(&AppearanceItem::Fill(fill))
        });
        assert_eq!(fills, [true, false, false, false], "plain, overprint, opacity, blend mode");
        let changed = AppearanceItem::Fill(FillLayer { effects: effects(), ..FillLayer::new(Paint::solid(Color::BLACK)) });
        assert!(!ex.splits(&changed), "a fill with an effect");
        let stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
        let strokes = [stroke.clone(), StrokeLayer { align: StrokeAlign::Inside, ..stroke.clone() }, StrokeLayer { effects: effects(), ..stroke }];
        assert_eq!(strokes.map(|st| ex.splits(&AppearanceItem::Stroke(st))), [true, false, false], "plain, inside its path, an effect");
    }

    /// Only the plain fills of a path are known to paint nothing outside it.
    #[test]
    fn a_fill_with_an_effect_or_an_outward_contour_gradient_can_paint_outside_its_outline() {
        let filled = |change: &dyn Fn(&mut FillLayer)| {
            let mut fill = FillLayer::new(Paint::solid(Color::BLACK));
            change(&mut fill);
            let look = vectorcraft_doc::Appearance { items: vec![AppearanceItem::Fill(fill)], ..Default::default() };
            Node::path(vectorcraft_doc::NodeId(1), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look)
        };
        let effect = || Effect { id: "stylize.dropShadow".into(), params: serde_json::json!({}), visible: true };
        let contour = |direction| {
            let mut paint = GradientPaint::new(Gradient::new(GradientKind::Contour, vec![GradientStop::new(0.0, Color::BLACK)]));
            paint.contour = Some(ContourGradient { direction, ..ContourGradient::default() });
            Paint::Gradient(Box::new(paint))
        };
        let with_effect = |f: &mut FillLayer| f.effects.push(effect());
        let mut shadowed = filled(&|_| {});
        shadowed.appearance.effects.push(effect());
        let type_object = NodeKind::Text(Box::new(TextObject::point(Point::ZERO, "A", CharStyle::default())));
        for (what, node, inside) in [
            ("a color", filled(&|_| {}), true),
            ("an inward contour gradient", filled(&|f| f.paint = contour(ContourDirection::Inward)), true),
            ("an outward contour gradient", filled(&|f| f.paint = contour(ContourDirection::Outward)), false),
            ("an effect on the fill", filled(&with_effect), false),
            (
                "an effect on a hidden fill",
                filled(&|f| {
                    with_effect(f);
                    f.visible = false;
                }),
                true,
            ),
            ("an effect on the path", shadowed, false),
            ("type", Node::new(vectorcraft_doc::NodeId(1), type_object), false),
        ] {
            assert_eq!(fills_its_outline(&node), inside, "{what}");
        }
    }

    /// So are characters only when all of them have an opaque fill alone.
    #[test]
    fn only_type_with_plain_fills_is_painted_part_by_part_in_a_knockout_group() {
        let (doc, settings) = (Document::new(100.0, 100.0), crate::PdfSettings::default());
        let ex = Exporter::new(&doc, &settings);
        let plain = CharStyle { fill: Paint::solid(Color::BLACK), ..Default::default() };
        let overprints = CharStyle { overprint_fill: true, ..plain.clone() };
        let stroked = CharStyle { stroke: Paint::solid(Color::BLACK), stroke_width: 1.0, ..plain.clone() };
        let splits = [plain.clone(), overprints, stroked].map(|style| {
            let mut text = TextObject::point(Point::ZERO, "Plain", plain.clone());
            text.runs.push(TextRun { text: "Last".into(), style, inline: None });
            ex.splits_type(&text)
        });
        assert_eq!(splits, [true, false, false], "the last run is plain, overprints or has a stroke");
    }

    /// The parts of one path.
    fn parts(path: &BezPath, shown: Rect, limits: Limits) -> Option<Vec<Part>> {
        super::parts(&[path], shown, shown, limits)
    }

    /// The part-by-part winding of the first path at `p`: `None` where no part's area holds `p`, or
    /// where two that do disagree.
    fn winding(parts: &[Part], p: Point) -> Option<i32> {
        winding_of(parts, 0, p)
    }

    /// [`winding`] of path `i`.
    fn winding_of(parts: &[Part], i: usize, p: Point) -> Option<i32> {
        let mut seen = parts.iter().filter(|part| part.area.contains(p)).map(|part| part.paths[i].winding(p));
        let first = seen.next()?;
        seen.all(|w| w == first).then_some(first)
    }

    /// An area counts as filled where the outline enters it or goes around it by the fill rule, not where
    /// it only touches it. An open contour is closed as a clipping path closes it.
    #[test]
    fn a_path_fills_some_of_the_areas_its_outline_enters_or_surrounds() {
        let at = |x: f64, y: f64| Rect::new(x, y, x + 20.0, y + 20.0);
        let triangle = "M0 0L100 0L0 100";
        let ring = "M0 0L100 0L100 100L0 100Z M20 20L80 20L80 80L20 80Z";
        let round = "M0 0C133 0 133 100 0 100Z";
        for (path, area, nonzero, even_odd) in [
            (triangle, at(10.0, 10.0), true, true),
            (triangle, at(40.0, 40.0), true, true),
            (triangle, at(70.0, 70.0), false, false),
            (triangle, at(-20.0, 10.0), false, false),
            (triangle, Rect::new(-10.0, -10.0, 110.0, 110.0), true, true),
            (ring, at(40.0, 40.0), true, false),
            (ring, at(10.0, 40.0), true, true),
            (round, at(75.0, 40.0), true, true),
            (round, at(90.0, 0.0), false, false),
        ] {
            let outline = closed(&BezPath::from_svg(path).unwrap());
            assert_eq!(fills_some_of(&outline, FillRule::NonZero, area), nonzero, "{path} in {area}");
            assert_eq!(fills_some_of(&outline, FillRule::EvenOdd, area), even_odd, "{path} in {area} by even-odd");
        }
    }

    /// Art beside the outline of a clipping path may show when the numbers of the file can move the outline
    /// that far.
    #[test]
    fn a_clipping_path_with_far_points_may_show_art_beside_it() {
        let shows = |path: &str, area| {
            let outline = Arc::new((BezPath::from_svg(path).unwrap(), FillRule::NonZero));
            let moved = super::super::nodes::moved_by_rounding(area);
            ArtClip::new(outline, Affine::IDENTITY).may_show(area, moved, Affine::IDENTITY)
        };
        let area = Rect::new(101.0, 10.0, 120.0, 20.0);
        assert!(!shows("M0 0L100 0L100 100L0 100Z", area));
        assert!(shows("M-100000001 0L100 0L100 100L-100000001 100Z", area));
        assert!(!shows("M-100000001 0L100 0L100 100L-100000001 100Z", area + kurbo::Vec2::new(1000.0, 0.0)));
        // Numbers near 9000 are about 0.001 apart in the file.
        let near = Rect::new(9000.0012, 10.0, 9020.0, 20.0);
        assert!(shows("M8000 0L9000.0011 0L9000.0011 100L8000 100Z", near));
        assert!(!shows("M8000 0L9000 0L9000 100L8000 100Z", near + kurbo::Vec2::new(0.1, 0.0)));
    }

    /// `n` × `n` small rings (a circle with a square hole), 10 apart, inside a large ring.
    fn rings(n: u32) -> BezPath {
        let size = f64::from(n) * 10.0;
        let mut path = Rect::new(-20.0, -20.0, size + 20.0, size + 20.0).to_path(0.1);
        path.extend(Rect::new(-10.0, -10.0, size + 10.0, size + 10.0).to_path(0.1).reverse_subpaths());
        for i in 0..n * n {
            let c = Point::new(f64::from(i % n) * 10.0 + 5.0, f64::from(i / n) * 10.0 + 5.0);
            path.extend(kurbo::Circle::new(c, 4.0).to_path(0.01));
            path.extend(Rect::from_center_size(c, (3.0, 3.0)).to_path(0.1).reverse_subpaths());
        }
        path
    }

    #[test]
    fn parts_cover_what_the_whole_path_covers() {
        let path = rings(12);
        let limits = Limits { outline: 1500.0, overlap: 1.0 };
        let parts = parts(&path, path.control_box(), limits).unwrap();
        assert!(parts.len() > 4, "{} parts", parts.len());
        for part in &parts {
            let length: f64 = part.paths[0].segments().map(|g| outline(&g)).sum();
            assert!(length <= limits.outline, "a part's outline is {length} long");
        }
        for i in 0..200 {
            for j in 0..200 {
                let p = Point::new(f64::from(i) * 0.8 - 19.63, f64::from(j) * 0.8 - 19.57);
                assert_eq!(winding(&parts, p), Some(path.winding(p)), "at {p:?}");
            }
        }
    }

    /// Clipping paths inside one another are divided along the same lines, whichever of them is long.
    #[test]
    fn paths_inside_one_another_share_their_parts() {
        let limits = Limits { outline: 1500.0, overlap: 1.0 };
        let long = rings(12);
        // The left half of the rings, which leaves nothing of the right half to draw.
        let short = Rect::new(-20.0, -20.0, 60.3, 140.0).to_path(0.1);
        assert!(parts(&short, long.control_box(), limits).is_none());
        for paths in [[&long, &short], [&short, &long]] {
            let parts = super::parts(&paths, long.control_box(), long.control_box(), limits).unwrap();
            assert!(parts.len() > 4, "{} parts", parts.len());
            for path in parts.iter().flat_map(|part| &part.paths) {
                let length: f64 = path.segments().map(|g| outline(&g)).sum();
                assert!(length <= limits.outline, "a part's outline is {length} long");
            }
            for i in 0..100 {
                for j in 0..200 {
                    let p = Point::new(f64::from(i) * 0.79 - 19.63, f64::from(j) * 0.8 - 19.57);
                    assert_eq!([0, 1].map(|k| winding_of(&parts, k, p)), paths.map(|path| Some(path.winding(p))), "at {p:?}");
                }
            }
            assert!(parts.iter().all(|part| part.area.x0 < 61.3), "a part holds nothing of the short path");
        }
    }

    #[test]
    fn a_contour_across_the_page_is_cut_where_parts_meet() {
        // A comb: one contour whose teeth go down the whole height, open where it ends.
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        for i in 0..40 {
            let x = f64::from(i) * 4.0;
            path.line_to((x, 200.0));
            path.line_to((x + 2.0, 200.0));
            path.line_to((x + 2.0, 10.0));
            path.line_to((x + 4.0, 10.0));
        }
        path.line_to((160.0, 0.0));
        let limits = Limits { outline: 2500.0, overlap: 1.0 };
        let parts = parts(&path, path.control_box(), limits).unwrap();
        assert!(parts.len() > 4, "{} parts", parts.len());
        assert!(parts.iter().all(|p| p.paths[0].segments().map(|g| outline(&g)).sum::<f64>() <= limits.outline));
        path.close_path();
        for i in 0..160 {
            for j in 0..50 {
                let p = Point::new(f64::from(i) + 0.37, f64::from(j) * 4.0 + 0.83);
                assert_eq!(winding(&parts, p), Some(path.winding(p)), "at {p:?}");
            }
        }
    }

    /// The end of a piece of a line from 64.1 to 480.7 is a rounding error away from 480.7, where the next
    /// line starts.
    #[test]
    fn a_contour_cut_at_fractions_of_a_point_stays_one_subpath() {
        let mut path = BezPath::new();
        path.move_to((0.0, 64.1));
        for i in 1..40 {
            path.line_to((f64::from(i) * 4.0, if i % 2 == 0 { 64.1 } else { 480.7 }));
        }
        path.close_path();
        let parts = parts(&path, path.control_box(), Limits { outline: 5000.0, overlap: 1.0 }).unwrap();
        assert!(parts.len() > 2, "{} parts", parts.len());
        for part in &parts {
            let starts = part.paths[0].elements().iter().filter(|el| matches!(el, PathEl::MoveTo(_))).count();
            assert_eq!(starts, 1, "subpaths of the part at {:?}", part.area);
        }
    }

    #[test]
    fn neighboring_parts_overlap() {
        let limits = Limits { outline: 1500.0, overlap: 1.0 };
        let path = rings(12);
        let parts = parts(&path, path.control_box(), limits).unwrap();
        // A pixel up to twice the reach across is whole in one part, wherever it is.
        let reach = 0.99 * limits.overlap;
        for i in 0..160 {
            for j in 0..160 {
                let pixel = Rect::from_center_size((f64::from(i) - 19.5, f64::from(j) - 19.5), (2.0 * reach, 2.0 * reach));
                assert!(parts.iter().any(|part| part.area.contains_rect(pixel)), "{pixel:?} is divided");
            }
        }
    }

    #[test]
    fn a_path_that_needs_too_many_parts_or_a_canceled_export_has_none() {
        let count = |n: u32| {
            let path = rings(n);
            parts(&path, path.control_box(), Limits { outline: 1500.0, overlap: 1.0 }).map(|parts| parts.len())
        };
        // Each ring is over 40 long: 100 × 100 of them need over 250 parts.
        assert!(count(12).is_some_and(|parts| parts <= MAX_PARTS) && count(100).is_none());
        let token = vectorcraft_doc::cancel::CancelToken::new();
        token.cancel();
        assert_eq!(vectorcraft_doc::cancel::scope(&token, None, || count(12)), None);
    }

    #[test]
    fn the_limits_follow_the_placement_of_the_path() {
        let [whole, half] = [1.0, 0.5].map(|scale| Limits::on_page(Affine::scale(scale)).unwrap());
        assert_eq!((half.outline, half.overlap), (2.0 * whole.outline, 2.0 * whole.overlap));
        // Stretched, the path is as long as its longer direction, and overlaps enough in the other.
        for stretch in [Affine::scale_non_uniform(4.0, 0.25), Affine::scale_non_uniform(0.25, 4.0)] {
            let stretched = Limits::on_page(stretch).unwrap();
            assert_eq!((stretched.outline, stretched.overlap), (whole.outline / 4.0, whole.overlap * 4.0));
        }
        for nothing in [Affine::scale(0.0), Affine::scale_non_uniform(1.0, 0.0), Affine::scale(f64::NAN), Affine::scale(f64::INFINITY)] {
            assert!(Limits::on_page(nothing).is_none(), "{nothing:?}");
        }
    }

    #[test]
    fn the_line_that_closes_a_contour_counts() {
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        path.line_to((30.0, 0.0));
        path.line_to((60.0, 0.0));
        let in_parts = |outline: f64| {
            let limits = Limits { outline, overlap: 1.0 };
            limits.may_be_passed_by(&path) && parts(&path, path.control_box(), limits).is_some()
        };
        assert!(in_parts(100.0) && !in_parts(130.0));
    }

    #[test]
    fn only_what_is_shown_of_a_path_counts() {
        let limits = Limits { outline: 1500.0, overlap: 1.0 };
        // A rectangle far larger than what it shows is written whole.
        let large = Rect::new(-1e6, -1e6, 1e6, 1e6).to_path(0.1);
        assert!(limits.may_be_passed_by(&large));
        assert!(parts(&large, Rect::new(0.0, 0.0, 100.0, 100.0), limits).is_none());
        // Half of the rings: the parts cover that half as the whole path does.
        let path = rings(12);
        let shown = Rect::new(30.0, 30.0, 140.0, 140.0);
        let parts = parts(&path, shown, limits).unwrap();
        for i in 0..100 {
            for j in 0..100 {
                let p = Point::new(f64::from(i) * 1.1 + 30.17, f64::from(j) * 1.1 + 30.23);
                assert_eq!(winding(&parts, p), Some(path.winding(p)), "at {p:?}");
            }
        }
    }

    /// Art far wider than its path is long is divided until the rectangles are short too.
    #[test]
    fn the_rectangle_of_a_part_is_as_short_as_its_path() {
        let limits = Limits { outline: 1500.0, overlap: 1.0 };
        // Two squares on each end of a wide area, 1,600 long together.
        let mut path = BezPath::new();
        for x in [0.0, 200.0, 4700.0, 4900.0] {
            path.extend(Rect::new(x, 0.0, x + 100.0, 100.0).to_path(0.1));
        }
        let parts = parts(&path, path.control_box(), limits).unwrap();
        assert!(!parts.is_empty());
        for part in &parts {
            let length = part.area.perimeter(0.1);
            assert!(length <= limits.outline, "a part's rectangle is {length} long");
        }
        for x in [50.0, 250.0, 4750.0, 4950.0] {
            assert_eq!(winding(&parts, Point::new(x, 50.0)), Some(path.winding(Point::new(x, 50.0))), "at {x}");
        }
    }

    /// A path that is long only on the rest of the page is one part, of what is around the art.
    #[test]
    fn a_path_that_is_long_beside_the_art_is_one_short_part() {
        let limits = Limits { outline: 1500.0, overlap: 1.0 };
        let path = rings(12);
        let shown = Rect::new(31.0, 31.0, 59.0, 59.0);
        assert!(parts(&path, shown, limits).is_none(), "the path is short there");
        let parts = super::parts(&[&path], path.control_box(), shown, limits).unwrap();
        assert_eq!(parts.len(), 1);
        let length: f64 = parts[0].paths[0].segments().map(|g| outline(&g)).sum();
        assert!(length <= limits.outline, "the part's outline is {length} long");
        for i in 0..35 {
            for j in 0..35 {
                let p = Point::new(f64::from(i) * 0.8 + 31.17, f64::from(j) * 0.8 + 31.23);
                assert_eq!(winding(&parts, p), Some(path.winding(p)), "at {p:?}");
            }
        }
    }

    #[test]
    fn a_path_too_dense_to_divide_has_no_parts() {
        // A hundred squares on one spot are longer than a part may be, wherever they are cut.
        let mut path = BezPath::new();
        for _ in 0..100 {
            path.extend(Rect::new(0.0, 0.0, 30.0, 30.0).to_path(0.1));
        }
        assert!(parts(&path, path.control_box(), Limits { outline: 50.0, overlap: 1.0 }).is_none());
    }
}
