use crate::import_scan::{MIXED_NESTED_IMAGE, Mark, UNRESOLVED_IMAGE_SPACE, Walked};
use craft::pdf::syntax::object::Dict;
use craft_image_codecs::ChannelLayout;
use vectorcraft_doc::stroke_geometry::stretched::STROKED_FILL;

use super::actual_text::Change;
use super::art_size::Placed;
use super::builder::objects_of_points;
use super::entry::{ALPHA_KEY, INTENT_KEY, INVISIBLE_TEXT_NOTE, MASK_APART_KEY, MAX_NESTED, OUTLINED_TEXT_NOTE, UNSORTED, WHITE_KEY};
use super::state::{
    Builder, Decoded, Frame, FrameKind, GlyphRun, blend, fill_rule, gray_png, line_width, mean_scale, opacity_in_range, resize_alpha, rgba_png,
    same_outline, samples_png, stroke_layer, stroke_outline,
};
use super::stretched::DrawnLine;
use super::{
    Affine, Appearance, AppearanceItem, Arc, BezPath, BlendMode, ClipPath, Device, FillLayer, Glyph, GlyphDrawMode, Image, ImageBlob, ImageData,
    MaskSpec, Node, NodeKind, PathData, PathDrawMode, Pattern, Shape, SoftMask, StrokeLayer, TextShow, background_paint, box_clip, extend_clip,
    is_rectangle, mesh_shading, tag_key,
};

/// How far a side of a clip to a page box can be from the box, in points: a file can round the two
/// differently.
pub(super) const BOX_ROUNDING: f64 = 1.0;

/// How far inside the artboard a clip that covers it can end, in points.
pub(super) const PAGE_ROUNDING: f64 = 0.01;

/// Does `path`, one convex polygon, cover the artboard `page`? A `.ai` page's clip to one of its boxes
/// is left out only when it does.
pub(super) fn covers_page(path: &BezPath, page: craft_geom::Rect) -> bool {
    page.area() > 0.0 && craft_geom::hit::polygon_covers_rect(path, page, PAGE_ROUNDING)
}

/// How far past the artboard a form's box bounds an `sh`, in points. A form with no extent of its
/// own has a ±32767 box, which stays far larger than the artboard when the form is scaled down.
const SHADING_REACH: f64 = 4096.0;

/// Told apart from a mask's white pixels: its gray ones, which a color colorizes.
const GRAY_STENCIL_KEY: u128 = 0x6a7_57e9c;

/// Are `a` and `b` one rectangle, each side within `tol`?
fn same_rect(a: craft_geom::Rect, b: craft_geom::Rect, tol: f64) -> bool {
    [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|d| d.abs() <= tol)
}

/// Keep the original painted outline when a nonuniform stroke is the only artwork of its path
/// that reaches the page. The path is in the stroke's own coordinate space, before the CTM.
fn off_page_stroke_outline(page: craft_geom::Rect, path: &BezPath, transform: Affine, props: &craft::pdf::interpret::StrokeProps) -> Option<BezPath> {
    let off_page = |b: craft_geom::Rect| b.x1 < page.x0 || b.x0 > page.x1 || b.y1 < page.y0 || b.y0 > page.y1;
    if page.area() <= 0.0 {
        return None;
    }
    if !off_page(transform.transform_rect_bbox(path.bounding_box())) {
        use kurbo::{Line, ParamCurve};

        let corners = [(page.x0, page.y0), (page.x1, page.y0), (page.x1, page.y1), (page.x0, page.y1)];
        let edges = [
            Line::new(corners[0], corners[1]),
            Line::new(corners[1], corners[2]),
            Line::new(corners[2], corners[3]),
            Line::new(corners[3], corners[0]),
        ];
        // Include all four page edges so a path touching the page stays editable.
        let touches = |point: kurbo::Point| !off_page(craft_geom::Rect::from_points(point, point));
        // A path can wrap around a corner of the page without crossing it. Check each
        // transformed segment, including curve intersections with the page boundary.
        if path.segments().map(|segment| transform * segment).any(|segment| {
            !off_page(craft_geom::path::segment_bounds(segment))
                && (touches(segment.start()) || touches(segment.end()) || edges.iter().any(|edge| !segment.intersect_line(*edge).is_empty()))
        }) {
            return None;
        }
    }
    let outline = stroke_outline(path, transform, props, false)?;
    (!off_page(outline.bounding_box())).then_some(outline)
}

/// Adds the stroke `st` along `path` to `fill`, the object filled with that path. The two are objects
/// drawn one after the other in the file, each with the blend mode that `fill` has, so (`rows`) the fill
/// and the stroke take it, and the stroke blends with the fill ([`Builder::blends_rows`]). Else the stroke
/// replaces the fill, and the object keeps the blend mode.
fn stroke_filled(fill: &mut Node, path: PathData, mut st: StrokeLayer, rows: bool) {
    // The stroke's outline: closing it changes the stroke, not the fill.
    if let Some(p) = fill.path_data_mut() {
        *p = path;
    }
    if rows {
        st.blend = std::mem::replace(&mut fill.blend, BlendMode::Normal);
        if let Some(f) = fill.appearance.fill_mut() {
            f.blend = st.blend;
        }
    }
    fill.appearance.items.push(AppearanceItem::Stroke(st));
}

/// The opacity (`ca` or `CA`) that the file gives `paint`.
fn written_opacity(paint: &craft::pdf::interpret::Paint<'_>) -> f32 {
    match paint {
        craft::pdf::interpret::Paint::Color(c) => c.opacity(),
        craft::pdf::interpret::Paint::Pattern(p) => match p.as_ref() {
            Pattern::Shading(s) => s.opacity,
            Pattern::Tiling(t) => t.opacity,
        },
    }
}

/// Can `st`, which replaces the fill of `fill` where they overlap, be a stroke of that object? In one
/// object the fill shows through a see-through stroke. The object takes the shared opacity if the two
/// values match within `1e-6`, as they are read or as the file gives them (`written`: the fill's and the
/// stroke's, [`written_opacity`]): a color's is read in 8 bits, and that of a pattern or a shading as it is
/// written. Zero matches only zero. An opaque stroke hides the fill, but over other art of a knockout group
/// (`inside`) the opacity of the fill alone would lessen what the object replaces. This is not asked where
/// `/AIS` makes the opacities part of the shape: the stroke then replaces as much of the fill as one object
/// draws.
fn takes_replacing_stroke(fill: &mut Node, st: &mut StrokeLayer, written: (f32, f32), inside: bool) -> bool {
    let Some(f) = fill.appearance.fill_mut() else { return false };
    let same = |a: f32, b: f32| (a - b).abs() <= 1e-6;
    let same_opacity =
        if f.opacity == 0.0 || st.opacity == 0.0 { f.opacity == st.opacity } else { same(f.opacity, st.opacity) || same(written.0, written.1) };
    if !same_opacity {
        return same(st.opacity, 1.0) && !inside;
    }
    let opacity = f.opacity;
    (f.opacity, st.opacity) = (1.0, 1.0);
    fill.opacity *= opacity;
    true
}

impl Builder<'_> {
    /// The part on the page of a stroke whose weight is uneven and whose path (`bp` in document space)
    /// is outside the page.
    fn uneven_off_page_stroke(&self, path: &BezPath, bp: &BezPath, transform: Affine, draw_mode: &PathDrawMode) -> Option<BezPath> {
        let PathDrawMode::Stroke(props) = draw_mode else { return None };
        if !self.has_uneven_weight(bp, transform, props) {
            return None;
        }
        off_page_stroke_outline(self.page, path, transform, props)
    }

    /// Does `sh` fill `area` with the shading drawn now, which the page's walk counts as `drawn`?
    /// In a nested reading, which the walk doesn't follow, that isn't known: taken as so.
    fn fills_by_sh(&self, area: craft_geom::Rect, drawn: Option<Walked>) -> bool {
        let Some(Walked::Path(i)) = drawn else { return true };
        if self.scan.shadings_placed {
            return self.scan.shadings.binary_search(&i).is_ok();
        }
        !self.scan.shadings.is_empty() && [self.view, self.clipped_view()].iter().any(|fill| same_rect(area, *fill, 0.1))
    }

    /// The interpreter reaches `mark`, which the page's walk noted with the group its art belongs to.
    /// The walk also notes the forms and images that the interpreter can't read, so those are passed
    /// over.
    fn begin_marked(&mut self, mark: Mark) {
        let unread = |(noted, _): &&(Mark, Option<usize>)| matches!(noted, Mark::XObject(_)) && *noted != mark;
        self.tag_at += self.scan.tags.get(self.tag_at..).map_or(0, |rest| rest.iter().take_while(unread).count());
        let at = self.tag_at;
        self.tag_at += 1;
        let group = match self.scan.tags.get(at) {
            Some((noted, g)) if self.aligned && *noted == mark => *g,
            _ => {
                if self.route && self.aligned {
                    self.aligned = false;
                    self.warn(if self.unsure { super::note_kind::UNSORTED_ART_HIDDEN } else { super::note_kind::UNSORTED_ART_SHOWN });
                }
                self.unsure.then_some(UNSORTED)
            }
        }
        .filter(|_| self.route);
        // Only a layer's marked content ends the runs gathered so far: other tags (a span with its
        // actual text, an artifact) leave a line of type whole.
        if group.is_some() {
            self.flush();
        }
        self.claim_frame(group);
        let current = group.or_else(|| self.current_group());
        self.marked.push((group, current));
        // A tagged file marks some layers' forms as artifacts inside the optional content.
        self.layer_begins |= self.aligned && self.scan.layer_forms.contains(&at);
    }

    /// Charges the points of `bp`: returns what they took, and what they still have to take
    /// ([`Self::charge`]) if the path becomes an object of its own. `None` if the path is empty or the charge
    /// is refused, which clears the previous fill. Only a stroke that can merge with the preceding fill, which
    /// counted the points, is charged later: until then the cell of its pattern has the room. One in a
    /// see-through pattern never merges.
    fn charge_drawing(&mut self, bp: &BezPath, paint: &craft::pdf::interpret::Paint<'_>, draw_mode: &PathDrawMode) -> Option<(usize, usize)> {
        if bp.elements().is_empty() {
            return None;
        }
        let see_through = matches!(paint, craft::pdf::interpret::Paint::Pattern(p) if matches!(p.as_ref(), Pattern::Tiling(t) if t.opacity < 0.999));
        let of_fill = matches!(draw_mode, PathDrawMode::Stroke(_))
            && !see_through
            && !self.masks_stroke_apart()
            && self.last_fill.as_ref().is_some_and(|(_, outline, ..)| same_outline(outline, bp));
        let objects = objects_of_points(bp.elements().len());
        if of_fill {
            return Some((0, objects));
        }
        if !self.charge(objects) {
            self.last_fill = None;
            return None;
        }
        Some((objects, 0))
    }

    /// The object just filled with the path `bp` itself, unstroked, in the same optional content group and
    /// under the same mask and blend mode, which a stroke along `bp` belongs to, and the opacity that
    /// the file fills it with. The fill is forgotten.
    fn take_filled(&mut self, bp: &BezPath) -> Option<(&mut Node, f32)> {
        let current = self.current_group();
        let (id, outline, _, written) = self.last_fill.take().filter(|(_, _, group, _)| *group == current)?;
        let blend = self.blend;
        let last = match self.mask {
            Some(_) => self.masked.art.last_mut(),
            None => self.stack.last_mut().and_then(|f| f.children.last_mut()),
        }?;
        // Opacity, isolation or a mask of its own came from a transparency group the fill was drawn in
        // and the stroke wasn't.
        let same = last.id == id
            && last.blend == blend
            && !last.isolate
            && last.opacity == 1.0
            && last.extras().mask.is_none()
            && last.appearance.stroke().is_none()
            && same_outline(&outline, bp);
        same.then(move || (Arc::make_mut(last), written))
    }

    /// Is what is drawn now an element of a knockout group that is in another one, or that holds art before
    /// the object drawn last?
    fn draws_over_elements(&self) -> bool {
        if self.open_groups.draws_elements_inside() {
            return true;
        }
        if !self.open_groups.draws_elements() {
            return false;
        }
        let mut held = self.masked.art.len();
        for frame in self.stack.iter().rev() {
            held = held.saturating_add(frame.children.len());
            if held > 1 || matches!(frame.kind, FrameKind::Group { .. }) {
                break;
            }
        }
        held > 1
    }

    /// The area the clips open now, the boxes of forms among them, leave of what the interpreter
    /// draws.
    fn clipped_view(&self) -> craft_geom::Rect {
        self.clips.last().map_or(self.view, |(area, _)| *area)
    }

    /// The innermost clip ends.
    fn close_clip(&mut self) {
        let to_box = self.clips.pop().is_some_and(|(_, to_box)| to_box);
        // Text waiting since the inner clip of a pair ended is art of the outer one, which then holds
        // no unpainted path.
        if !to_box || self.clip_pair.ended_empty() {
            self.flush();
        }
        if !to_box && matches!(self.stack.last(), Some(Frame { kind: FrameKind::Repeated(_), .. })) {
            // The inner clip of a pair: the outer one closes next.
            self.pop_frame();
            return;
        }
        let unpainted = self.clip_pair.closes(self.frame_len());
        if !to_box {
            self.pop_frame();
        }
        if let Some((path, rule)) = unpainted {
            let path = PathData::from_bezpath(&path);
            let id = self.id();
            self.push_path(Node::new(id, NodeKind::Path { path, rule, live: None, clipping: false, guide: false }));
        }
    }

    /// Make `change`, which waited with the glyphs of a span drawn before it, now that they are placed.
    pub(super) fn change(&mut self, change: Change) {
        match change {
            Change::Blend(blend) => self.use_blend(blend),
            Change::Mask(mask) => self.use_mask(mask),
            Change::Clip { clip, .. } => self.push_clip_path(&clip),
            Change::EndClip => self.pop_clip_path(),
            Change::Group { opacity, mask, blend } => self.open_group(opacity, mask, blend),
            Change::EndGroup => self.pop_transparency_group(),
            Change::Ask => self.open_groups.ask(),
            Change::Knockout => self.set_knockout(),
            Change::Isolated => self.set_isolated(),
            Change::AlphaIsShape(alpha_is_shape) => self.use_alpha_is_shape(alpha_is_shape),
        }
    }

    /// What is drawn next has its constant alpha and its soft mask in its shape, or in its opacity. Only what
    /// is drawn in a knockout group tells the two apart, so only there does it part the art.
    fn use_alpha_is_shape(&mut self, alpha_is_shape: bool) {
        if self.open_groups.in_knockout() {
            self.flush();
            self.last_fill = None;
        }
        self.alpha_is_shape = alpha_is_shape;
    }

    /// What is drawn next has blend mode `blend`.
    fn use_blend(&mut self, blend: BlendMode) {
        self.flush_text();
        self.blend = blend;
    }

    /// What is drawn next goes through the soft mask `mask`, or none.
    fn use_mask(&mut self, mask: Option<Arc<MaskSpec>>) {
        self.flush();
        self.mask = mask;
    }

    /// A transparency group begins, drawn with `opacity` and `blend` through `mask`.
    fn open_group(&mut self, opacity: f32, mask: Option<Arc<MaskSpec>>, blend: BlendMode) {
        self.flush();
        self.open_groups.push();
        let (constant, masked) = match mask.as_deref() {
            Some(MaskSpec::Opacity(a)) => (*a, false),
            mask => (1.0, mask.is_some()),
        };
        if masked || blend != BlendMode::Normal || opacity * constant < 0.999 {
            self.open_groups.set_whole();
        }
        let mut frame = Frame::new(FrameKind::Group { opacity, blend, mask, isolate: false, knockout: false });
        frame.alpha_is_shape = self.alpha_is_shape;
        self.stack.push(frame);
        // Blend mode applies to the group as a whole, not to its children.
        self.blend = BlendMode::Normal;
    }

    /// Does a clip to `path` contain the whole page? Only a polygon that really covers it counts: a
    /// diamond touching the page edges has the page as its bounding box but cuts its corners away
    /// (#1542).
    fn covers_page(&self, path: &BezPath) -> bool {
        path.elements().len() <= 6 && covers_page(path, self.page)
    }

    /// `sh` fills the area the clips leave of what the interpreter draws. On a `.ai` page that is
    /// far wider than the artboard ([`Builder::place_page`]): the area `path` of an `sh`, its open
    /// sides moved to the artboard's. A side is open when nothing bounds it but a form's box past
    /// [`SHADING_REACH`]. `drawn` is its place in the page's walk. `None` for the fill of another
    /// path, and when nothing moves.
    fn shading_area(&self, path: &BezPath, drawn: Option<Walked>) -> Option<BezPath> {
        let (page, b) = (self.page, path.bounding_box());
        if self.page_boxes.is_empty() || page.area() <= 0.0 || !is_rectangle(path) || !self.fills_by_sh(b, drawn) {
            return None;
        }
        // The interpreter's area doesn't stop at the box of the form that draws the `sh`.
        let boxed = b.intersect(self.clipped_view());
        let left = if drawn.is_some() && boxed.area() > 0.0 { boxed } else { b };
        // One axis: the area's sides, before a form's box bounds them and after, the view's and the
        // artboard's. A path clips the interpreter's area, so its far side isn't open. In a clip
        // wholly past the artboard, an open side is an artboard's size from the side the clip gives.
        let sides = |drawn: (f64, f64), at: (f64, f64), view: (f64, f64), page: (f64, f64)| {
            let wide = at.1 - at.0 > SHADING_REACH;
            let low = wide && (drawn.0 - view.0).abs() <= 1.0 && at.0 < page.0 - SHADING_REACH;
            let high = wide && (drawn.1 - view.1).abs() <= 1.0 && at.1 > page.1 + SHADING_REACH;
            let (open, size) = ((low, high), page.1 - page.0);
            match open {
                (false, false) => at,
                (true, true) => page,
                (true, false) => (if at.1 > page.0 { page.0 } else { at.1 - size }, at.1),
                (false, true) => (at.0, if at.0 < page.1 { page.1 } else { at.0 + size }),
            }
        };
        let view = self.view;
        let (x0, x1) = sides((b.x0, b.x1), (left.x0, left.x1), (view.x0, view.x1), (page.x0, page.x1));
        let (y0, y1) = sides((b.y0, b.y1), (left.y0, left.y1), (view.y0, view.y1), (page.y0, page.y1));
        let mut area = craft_geom::Rect::new(x0, y0, x1, y1);
        // Each artboard inside one clip draws the `sh` again: each takes its own part.
        if self.shared_pages && drawn.is_some() && area.intersect(page).area() > 0.0 {
            area = area.intersect(page);
        }
        (area != b).then(|| area.to_path(0.1))
    }

    /// The box of the shading `sp` as a clip path, where it cuts what `draw_mode` paints with it along
    /// `path`, which is `bp` in document space.
    fn shading_box(
        &self,
        sp: &craft::pdf::interpret::pattern::ShadingPattern,
        path: &BezPath,
        bp: &BezPath,
        transform: Affine,
        draw_mode: &PathDrawMode,
    ) -> Option<BezPath> {
        sp.shading.clip_path.as_ref()?;
        let outline = match draw_mode {
            PathDrawMode::Fill(_) => None,
            // It can open at its average width, in places wider than the file draws it.
            PathDrawMode::Stroke(p) if self.has_uneven_weight(bp, transform, p) => return sp.shading.clip_path.clone(),
            PathDrawMode::Stroke(p) => stroke_outline(path, transform, p, true),
        };
        box_clip(sp, outline.as_ref().unwrap_or(bp).bounding_box())
    }

    /// The area an `sh` fills isn't a shape of the file's: it stops at the shading's box instead of being
    /// clipped to it. The part of the area `bp` in `boxed`, which is taken; empty when they don't meet.
    /// `None` for other art, whose box stays.
    fn area_in_box(
        &self,
        sp: &craft::pdf::interpret::pattern::ShadingPattern,
        boxed: &mut Option<BezPath>,
        bp: &BezPath,
        draw_mode: &PathDrawMode,
        drawn: Option<Walked>,
    ) -> Option<BezPath> {
        let clip = boxed.take_if(|clip| {
            matches!(draw_mode, PathDrawMode::Fill(_))
                && sp.shading.background.is_none()
                && is_rectangle(clip)
                && is_rectangle(bp)
                && self.fills_by_sh(bp.bounding_box(), drawn)
        })?;
        let area = bp.bounding_box().intersect(clip.bounding_box());
        Some(if area.area() > 0.0 { area.to_path(0.1) } else { BezPath::new() })
    }

    /// A box round what `draw_mode` paints along `bp`: a fill, the area `outline` in place of a line, or a line
    /// of the weight and dash scale `scales` ([`stroke_layer`]), with the spikes of its miter joins.
    fn painted_area(&self, bp: &BezPath, draw_mode: &PathDrawMode, scales: (f64, f64), outline: Option<&BezPath>) -> craft_geom::Rect {
        let b = outline.unwrap_or(bp).bounding_box();
        let (PathDrawMode::Stroke(p), None) = (draw_mode, outline) else { return b };
        let width = line_width(p, scales.0);
        let area = b.inflate(width, width);
        if p.line_join != kurbo::Join::Miter {
            return area;
        }
        let line = stroke_layer(super::Paint::solid(super::Color::BLACK), 1.0, p, scales, self.strokes_in_range);
        let look = Appearance { items: vec![AppearanceItem::Stroke(line)], ..Default::default() };
        area.union(look.stroked_bounds(b, || bp.clone()))
    }

    /// The paint of the background of `sp`, which `draw_mode` paints with at `drawn` in the page's walk.
    /// Only for one that shows: its inks then count as used in the document.
    fn shading_background(
        &mut self,
        sp: &craft::pdf::interpret::pattern::ShadingPattern,
        draw_mode: &PathDrawMode,
        drawn: Option<Walked>,
    ) -> Option<super::Paint> {
        let inks = drawn.and_then(|w| self.scan.ink(w, matches!(draw_mode, PathDrawMode::Stroke(_)), true));
        background_paint(sp, &mut self.colors, inks)
    }

    /// Add the `meshes` of a mesh shading that fill `region`, the area `draw_mode` paints, over its
    /// `background` and in its box `boxed` ([`Self::push_shaded`]).
    /// Charges the points of `region`, so those of the path itself must be free again.
    fn push_meshes(
        &mut self,
        meshes: Vec<vectorcraft_doc::live::GradientMesh>,
        region: &BezPath,
        draw_mode: &PathDrawMode,
        opacity: f32,
        boxed: Option<&BezPath>,
        background: Option<FillLayer>,
    ) {
        if meshes.is_empty() && background.is_none() {
            return;
        }
        let stroke = matches!(draw_mode, PathDrawMode::Stroke(_));
        let points = objects_of_points(region.elements().len());
        if !self.charge(points) {
            return;
        }
        let under = background.map(|fill| {
            let look = Appearance { items: vec![AppearanceItem::Fill(fill)], ..Default::default() };
            let mut n = Node::path(self.id(), PathData::from_bezpath(region), look);
            if let (NodeKind::Path { rule: r, .. }, PathDrawMode::Fill(rule)) = (&mut n.kind, draw_mode) {
                *r = fill_rule(*rule);
            }
            (n, opacity)
        });
        let opacity = if under.is_some() { 1.0 } else { opacity };
        let art = self.mesh_art(meshes, region, opacity, stroke);
        self.push_shaded(art, None, boxed, under, points);
    }

    /// Warns when the image `raster` (`key`), which names its color space and is drawn in a cell, a soft mask or
    /// a glyph, loses the inks that it mixes there.
    fn warn_nested_raster(&mut self, raster: &craft::pdf::interpret::RasterImage<'_>, key: u128) {
        let known = self.scan.nested_image_warning(self.image_scope, key);
        if let Some(warning) = known.or_else(|| self.missed_raster_warning(raster)) {
            self.warn(warning);
        }
    }

    /// The warning of [`Self::warn_nested_raster`] for an image that the page's walk left out at one of its
    /// limits. The interpreter knows the space of an inline image. That of another image stays unresolved.
    fn missed_raster_warning(&self, raster: &craft::pdf::interpret::RasterImage<'_>) -> Option<&'static str> {
        if !self.scan.missed_nested_image(self.image_scope) {
            return None;
        }
        if raster.stream().dict().obj_id().is_some() {
            return Some(UNRESOLVED_IMAGE_SPACE);
        }
        // An image is not read for a warning that is given already.
        if self.warnings.iter().any(|note| note == MIXED_NESTED_IMAGE) {
            return None;
        }
        match crate::import_image::inline_mixed_inks(raster) {
            Some(mixed) => mixed.then_some(MIXED_NESTED_IMAGE),
            None => Some(UNRESOLVED_IMAGE_SPACE),
        }
    }

    /// Does the image `r`, drawn now (`transform`), keep the mask it has as an opacity mask, whatever its color
    /// space? It keeps a mask finer than itself and one of another resolution with hard pixels
    /// ([`Self::mask_is_hard`]), each at the mask's own resolution. It also keeps a mask with hard pixels where
    /// its own are smooth, or the other way round. In a knockout group it keeps every soft mask: that can be an
    /// opacity (ISO 32000-1, 11.6.4.3), which does not lessen what the image knocks out, and an alpha in its
    /// pixels does. One that is a shape stays apart too, at its own resolution ([`Self::placed_image_mask`]).
    fn keeps_mask_apart(&mut self, r: &craft::pdf::interpret::RasterImage<'_>, transform: Affine) -> bool {
        use crate::import_image::{has_explicit_mask, has_mask, mask_sampling};

        let st = r.stream();
        let (image_is_hard, mask_is_hard) = (self.raster_is_hard(r, transform), self.mask_is_hard(r, transform));
        let (width, height) = (r.width(), r.height());
        mask_sampling(st).is_some_and(|(_, (w, h))| w > width || h > height || (mask_is_hard && (w, h) != (width, height)))
            || mask_is_hard != image_is_hard
            || (self.open_groups.in_knockout() && has_mask(st) && !has_explicit_mask(st))
    }

    /// Draws the image `r` from its decoded samples: RGB, or RGBA when the image has an alpha channel or is
    /// drawn white. A DeviceGray image keeps one gray channel (with its alpha), so it stays a grayscale
    /// image: the interpreter gives 8-bit samples with the default or inverted Decode array as gray, and
    /// other depths and Decode arrays as RGB, kept as RGB when a transfer function tints the grays. With
    /// `apart` the alpha is an opacity mask and not in the samples ([`Self::keeps_mask_apart`]). `key`
    /// is the image's cache key, and `varies` says that the samples differ between drawings with that key.
    fn draw_decoded(&mut self, r: &craft::pdf::interpret::RasterImage<'_>, key: u128, varies: bool, apart: bool, transform: Affine) {
        let white = self.white_images;
        let gray_space = !white && crate::import_image::device_gray(r.stream());
        let mut decoded: Option<(Decoded, ChannelLayout)> = None;
        let mut soft_mask = None;
        r.with_rgba(
            |img, mut alpha| {
                if apart {
                    soft_mask = alpha.take();
                }
                let (w, h, sf) = (img.width(), img.height(), img.scale_factors());
                let (data, gray) = match img {
                    ImageData::Luma(d) => (d.data, true),
                    ImageData::Rgb(d) => match gray_space.then(|| crate::import_image::neutral_levels(&d.data)).flatten() {
                        Some(levels) => (levels, true),
                        None => (d.data, false),
                    },
                };
                let px = match alpha {
                    _ if white => {
                        let a = alpha.map(|a| resize_alpha(&a, w, h)).unwrap_or_else(|| vec![255; w as usize * h as usize]);
                        (a.into_iter().flat_map(|a| [255, 255, 255, a]).collect(), ChannelLayout::Rgba)
                    }
                    // An opaque image's samples are encoded as they are.
                    None => (data, if gray { ChannelLayout::Gray } else { ChannelLayout::Rgb }),
                    Some(a) => {
                        let a = resize_alpha(&a, w, h);
                        if gray {
                            (data.iter().zip(a).flat_map(|(g, a)| [*g, a]).collect(), ChannelLayout::GrayA)
                        } else {
                            (data.as_chunks::<3>().0.iter().zip(a).flat_map(|(c, a)| [c[0], c[1], c[2], a]).collect(), ChannelLayout::Rgba)
                        }
                    }
                };
                decoded = Some(((px.0, w, h, sf), px.1));
            },
            None,
        );
        let Some(((px, w, h, sf), layout)) = decoded else {
            self.warn(super::note_kind::IMAGE_SKIPPED);
            return;
        };
        let key = if varies {
            let soft_mask = soft_mask.as_ref().map(|a| (&a.data, a.width, a.height));
            crate::import_scan::hash128(&(key, &px, soft_mask, w, h, sf.0.to_bits(), sf.1.to_bits(), layout))
        } else {
            key
        };
        let mut mask = None;
        if apart {
            if self.keep_alpha(key ^ ALPHA_KEY, soft_mask).is_err() {
                return;
            }
            mask = self.placed_image_mask(key ^ ALPHA_KEY, r, transform);
        }
        self.raster_scales.insert(key, sf);
        let xf = transform * Affine::scale_non_uniform(sf.0 as f64, sf.1 as f64);
        let hard = self.raster_is_hard(r, xf);
        let make = || samples_png(px, w, h, layout).map(|png| (ImageBlob::new("image/png", png), w, h));
        self.add_image_masked(key, make, Placed { xf, hard }, mask, None, false);
    }
}

impl<'a> Device<'a> for Builder<'_> {
    fn set_soft_mask(&mut self, mask: Option<SoftMask<'a>>) {
        let spec = mask.map(|m| self.soft_mask(&m));
        let same = match (&spec, self.next_mask()) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if !same && !self.waits(0, || Change::Mask(spec.clone())) {
            self.use_mask(spec);
        }
    }

    fn set_blend_mode(&mut self, blend_mode: craft::pdf::interpret::BlendMode) {
        let b = blend(blend_mode);
        if b != self.next_blend() && !self.waits(0, || Change::Blend(b)) {
            self.use_blend(b);
        }
    }

    fn set_alpha_is_shape(&mut self, alpha_is_shape: bool) {
        if alpha_is_shape != self.next_alpha_is_shape() && !self.waits(0, || Change::AlphaIsShape(alpha_is_shape)) {
            self.use_alpha_is_shape(alpha_is_shape);
        }
    }

    fn set_overprint(&mut self, fill: bool, _stroke: bool, mode: u8) {
        self.fill_overprint = (fill, mode);
    }

    fn begin_text_object(&mut self) {
        self.shown.next_object();
    }

    fn end_text_object(&mut self) {
        self.shown.next_object();
    }

    fn begin_text_show(&mut self, show: TextShow) {
        self.shown.begin(show);
    }

    fn end_text_show(&mut self) {
        self.shown.open.pop();
    }

    fn draw_path(&mut self, path: &BezPath, transform: Affine, paint: &craft::pdf::interpret::Paint<'a>, draw_mode: &PathDrawMode) {
        self.settle_strokes();
        self.flush_type3();
        let walked = self.walked(false);
        let mut bp = path.clone();
        bp.apply_affine(transform);
        // Check the actual stroke before trying to join it to a preceding text fill. That
        // optimization keeps an average-width editable stroke, which may lose the visible part
        // of a nonuniform stroke whose path is outside the artboard.
        let visible_off_page = self.uneven_off_page_stroke(path, &bp, transform, draw_mode);
        if visible_off_page.is_none() && self.hold_glyph_stroke(path, transform, paint, draw_mode, walked) {
            self.actual.end_pass();
            return;
        }
        self.flush_text();
        let overprint = self.path_overprint();
        // The type before the path has its objects by now, and the path has taken its turn in the walk.
        let Some((charged, due)) = self.charge_drawing(&bp, paint, draw_mode) else { return };
        let shading = match paint {
            craft::pdf::interpret::Paint::Pattern(p) => match p.as_ref() {
                Pattern::Shading(sp) => Some(sp),
                Pattern::Tiling(_) => None,
            },
            craft::pdf::interpret::Paint::Color(_) => None,
        };
        if shading.is_some()
            && matches!(draw_mode, PathDrawMode::Fill(_))
            && let Some(area) = self.shading_area(&bp, walked)
        {
            bp = area;
        }
        // The shading's box clips it, and its background too.
        let mut boxed = shading.and_then(|sp| self.shading_box(sp, path, &bp, transform, draw_mode));
        if let Some(area) = shading.and_then(|sp| self.area_in_box(sp, &mut boxed, &bp, draw_mode, walked)) {
            if area.elements().is_empty() {
                return;
            }
            bp = area;
        }
        // Patch and triangle meshes are gradient meshes; a stroke's, clipped to the stroke's outline
        // (as Illustrator writes a freeform gradient on a stroke).
        if let Some(sp) = shading {
            let stroke = match draw_mode {
                PathDrawMode::Stroke(p) => Some(p),
                PathDrawMode::Fill(_) => None,
            };
            if let Some(meshes) = mesh_shading(sp, &mut self.colors, walked.and_then(|w| self.scan.ink(w, stroke.is_some(), true))) {
                let region = match stroke {
                    None => Some(bp.clone()),
                    Some(p) => stroke_outline(path, transform, p, true),
                };
                if let Some(region) = region {
                    self.give_back(charged);
                    let background = self.shading_background(sp, draw_mode, walked).map(|paint| {
                        let mut fill = FillLayer::new(paint);
                        fill.overprint = overprint;
                        fill
                    });
                    return self.push_meshes(meshes, &region, draw_mode, opacity_in_range(sp.opacity), boxed.as_ref(), background);
                }
            }
        }
        let pd = PathData::from_bezpath(&bp);
        let stroke = matches!(draw_mode, PathDrawMode::Stroke(_));
        let tiled = matches!(paint, craft::pdf::interpret::Paint::Pattern(p) if matches!(p.as_ref(), Pattern::Tiling(_)));
        let written = written_opacity(paint);
        let (paint, opacity, cell_blend) = self.path_paint(paint, stroke, walked);
        // A stroke in a see-through or blending tiling pattern blends with the fill of its path or replaces
        // it, so the two stay apart. A cell that only shows what is below it does so on the fill of one
        // object too, but in a knockout group it replaces the fill. A soft mask applies to the two one after
        // the other.
        let in_knockout = self.open_groups.draws_elements();
        let shows = |cell: &String| self.cell_blends.contains_key(cell) || (in_knockout && !self.opaque_cells.contains(cell));
        let tiled_apart = tiled
            && (opacity < 0.999 || cell_blend != BlendMode::Normal || matches!(&paint, super::Paint::Pattern { pattern, .. } if shows(pattern)));
        let masked_apart = !tiled_apart && self.masks_stroke_apart();
        // With alpha as shape, a stroke in a knockout group replaces only as much of the fill as its opacity
        // and its soft mask let through. In one object the fill shows through the opacity of the stroke, but
        // the mask is on both together.
        let shape = in_knockout && self.alpha_is_shape;
        let apart = tiled_apart || masked_apart || (shape && self.mask.is_some());
        let rows = self.blends_rows();
        // How large the stroke is, or the area it paints instead.
        let mean = mean_scale(transform);
        let (scales, mut outline) = match draw_mode {
            PathDrawMode::Stroke(p) => match self.draw_line(&bp, transform, p) {
                DrawnLine::Stroke(scales) => (scales, None),
                DrawnLine::Outline(outline) => ((mean, mean), Some(outline)),
                DrawnLine::Nothing => {
                    self.last_fill = None;
                    let mut st = stroke_layer(paint, opacity, p, (mean, mean), self.strokes_in_range);
                    st.overprint = overprint;
                    return self.push_unpainted_line(bp, st, cell_blend, (charged, due));
                }
            },
            PathDrawMode::Fill(_) => ((mean, mean), None),
        };
        // A gradient that doesn't extend past its ends paints only between them.
        let band = shading.and_then(|sp| extend_clip(sp, self.painted_area(&bp, draw_mode, scales, outline.as_ref())));
        // Preserve a visible strip even if the average-width editable stroke would miss it.
        let strip = visible_off_page.is_some();
        if band.is_none() && outline.is_none() {
            outline = visible_off_page;
        }
        // A gradient that covers all of the area hides its background.
        let background = shading.filter(|_| band.is_some()).and_then(|sp| self.shading_background(sp, draw_mode, walked));
        let (opacity, both) = if background.is_some() { (1.0, opacity) } else { (opacity, 1.0) };
        // The same shape painted with the background.
        let under = |b: &mut Self, n: &Node| {
            background.map(|paint| {
                let mut under = Node { id: b.id(), ..n.clone() };
                if let Some(item) = under.appearance.items.first_mut() {
                    *item.paint_mut() = paint;
                }
                (under, both)
            })
        };
        match draw_mode {
            PathDrawMode::Fill(rule) => {
                let mut f = FillLayer::new(paint);
                (f.opacity, f.overprint) = (opacity, overprint);
                let mut n = Node::path(self.id(), pd, Appearance { items: vec![AppearanceItem::Fill(f)], ..Default::default() });
                if let NodeKind::Path { rule: r, .. } = &mut n.kind {
                    *r = fill_rule(*rule);
                }
                n.blend = cell_blend;
                self.last_fill = (cell_blend == BlendMode::Normal).then(|| (n.id, bp, self.current_group(), written));
                let under = under(self, &n);
                self.push_shaded(Some(n), band.as_ref(), boxed.as_ref(), under, charged + due);
            }
            PathDrawMode::Stroke(props) => {
                let mut st = stroke_layer(paint, opacity, props, scales, self.strokes_in_range);
                st.overprint = overprint;
                let inside = self.draws_over_elements();
                if outline.is_some() && !self.charge(due) {
                    self.last_fill = None;
                    return;
                }
                // The fill just drawn that this strokes the outline of.
                let filled = self.take_filled(&bp).filter(|_| band.is_none() && boxed.is_none());
                if let Some(outline) = outline {
                    if let Some((fill, _)) = filled {
                        fill.name = Some(STROKED_FILL.into());
                    }
                    // The type's stroke of the mean weight would not reach the page as the strip does.
                    let along = (!strip).then_some(bp);
                    let mut n = self.line_outline(&outline, along, st);
                    n.blend = cell_blend;
                    let under = under(self, &n);
                    self.push_shaded(Some(n), band.as_ref(), boxed.as_ref(), under, charged + due);
                    return;
                }
                // Fill-then-stroke of the same path (the `B` operator, or a fill and then a stroke
                // of the same outline) becomes one object: a path with a fill and a live stroke. In a
                // knockout group, which `B` is (ISO 32000-1, 11.7.4.4), the stroke replaces the fill, and
                // one that cannot in one object stays an object of its own.
                let on_fill = filled.is_some();
                if let Some((last, fill_written)) = filled.filter(|_| !apart)
                    && (!in_knockout || shape || takes_replacing_stroke(last, &mut st, (fill_written, written), inside))
                {
                    stroke_filled(last, pd, st, rows);
                    // The two are one path, which the fill counted.
                    self.give_back(charged);
                    self.warn_shared_mask();
                    return;
                }
                if !self.charge(due) {
                    return;
                }
                if on_fill && masked_apart {
                    self.count_split_stroke();
                }
                let mut n = Node::path(self.id(), pd, Appearance { items: vec![AppearanceItem::Stroke(st)], ..Default::default() });
                n.blend = cell_blend;
                let under = under(self, &n);
                self.push_shaded(Some(n), band.as_ref(), boxed.as_ref(), under, charged + due);
            }
        }
    }

    fn push_clip_path(&mut self, clip_path: &ClipPath) {
        let path = &clip_path.path;
        // Clips that contain the whole page do nothing visible; don't create groups for them. In a
        // `.ai`, whose art past the artboard opens, only a clip to a box of the page does nothing:
        // another one is kept where it cuts art (#14127).
        let covers = self.covers_page(path);
        let to_box = covers && is_rectangle(path) && self.page_boxes.iter().any(|b| same_rect(*b, path.bounding_box(), BOX_ROUNDING));
        if self.waits(std::mem::size_of_val(path.elements()), || Change::Clip { clip: clip_path.clone(), to_box }) {
            return;
        }
        if self.open_groups.begins_layerless() {
            let clips = self.clips.len();
            self.open_groups.layerless.push(clips);
            self.push_transparency_group(1.0, None, craft::pdf::interpret::BlendMode::Normal);
        }
        // The box of a layer that this app wrote ends at the page, where the art in it can go on: it
        // cuts none of that art.
        if self.nested == 0 && std::mem::take(&mut self.layer_begins) {
            self.flush();
            self.clips.push((self.clipped_view(), false));
            self.stack.push(Frame::new(FrameKind::Skip));
            self.clip_pair = Default::default();
            return;
        }
        let area = self.clipped_view().intersect(path.bounding_box());
        let around = self.frame_len();
        let rule = fill_rule(clip_path.fill);
        if self.clip_pair.opens(path, rule, around) {
            self.flush();
            // Unless text waited to be drawn between the two clips.
            if self.frame_len() == around {
                self.clips.push((area, false));
                self.stack.push(Frame::new(FrameKind::Repeated(Box::new((path.clone(), rule)))));
                return;
            }
        }
        self.clips.push((area, to_box));
        if to_box {
            self.clip_pair.opened(path, rule, around);
            return;
        }
        self.flush();
        let frame = if !covers {
            self.clip_frame(path, rule)
        } else if self.page_boxes.is_empty() {
            Frame::new(FrameKind::Skip)
        } else {
            Frame::new(FrameKind::Covering(Box::new((path.clone(), rule))))
        };
        self.stack.push(frame);
        self.clip_pair.opened(path, rule, 0);
    }

    fn push_transparency_group(&mut self, opacity: f32, mask: Option<SoftMask<'a>>, blend_mode: craft::pdf::interpret::BlendMode) {
        if self.actual.waiting_len() == 0 {
            self.flush();
        }
        let mask = mask.map(|m| self.soft_mask(&m));
        let (opacity, blend) = (opacity_in_range(opacity), blend(blend_mode));
        if !self.waits(0, || Change::Group { opacity, mask: mask.clone(), blend }) {
            self.open_group(opacity, mask, blend);
        }
    }

    fn draw_glyph(
        &mut self,
        glyph: &Glyph<'a>,
        transform: Affine,
        glyph_transform: Affine,
        paint: &craft::pdf::interpret::Paint<'a>,
        draw_mode: &GlyphDrawMode,
    ) {
        // Clipping text paints nothing; its outlines arrive separately as a clip path.
        if matches!(draw_mode, GlyphDrawMode::Clip) {
            return;
        }
        let stroke = match draw_mode {
            // Invisible text (a scanned page's recognized text, over the scan) draws nothing but
            // is still text: type with neither fill nor stroke, so it stays searchable.
            GlyphDrawMode::Invisible => {
                let typed = match glyph {
                    Glyph::Outline(o) => self.type_glyph(o, transform * glyph_transform, transform, None, None, false),
                    Glyph::Type3(t3) => self.type_type3_glyph(t3, [transform, glyph_transform], None, None, false),
                };
                if !typed {
                    self.warn(INVISIBLE_TEXT_NOTE);
                }
                return;
            }
            GlyphDrawMode::Fill | GlyphDrawMode::Clip => None,
            GlyphDrawMode::Stroke(p) => Some(p.clone()),
        };
        match glyph {
            Glyph::Outline(o) => {
                self.flush_type3();
                let overprint = self.glyph_overprint(stroke.is_some());
                if self.type_glyph(o, transform * glyph_transform, transform, Some(paint), stroke.as_ref(), overprint) {
                    return;
                }
                // A line kept as outlines leaves them open: this glyph can join them.
                self.end_text();
                let mut path = o.outline();
                path.apply_affine(transform * glyph_transform);
                let (paint, opacity) = self.paint(paint, stroke.is_some(), self.walked(true));
                self.outline_glyph(GlyphRun { path, paint, opacity, stroke, ctm: transform, overprint, text: self.glyph_text() });
                self.warn(OUTLINED_TEXT_NOTE);
            }
            Glyph::Type3(t3) => {
                if self.nested >= MAX_NESTED {
                    return;
                }
                let overprint = self.glyph_overprint(stroke.is_some());
                // Draw the glyph's artwork below when empty ActualText suppresses live text.
                let transforms = [transform, glyph_transform];
                if self.type_type3_glyph(t3, transforms, Some(paint), stroke.as_ref(), overprint) {
                    return;
                }
                self.flush_text();
                if let Some(nodes) = self.type3_art(t3, transforms, paint) {
                    self.push_type3_nodes(nodes);
                }
            }
        }
    }

    fn draw_image(&mut self, image: Image<'a, '_>, transform: Affine) {
        self.flush_type3();
        self.flush_text();
        match image {
            Image::Raster(r) => {
                let white = self.white_images;
                // A DeviceCMYK image takes the output intent's profile only where no DefaultCMYK
                // replaces DeviceCMYK, so it is cached apart from the same image drawn where one does.
                let intent = !white && self.intent_cmyk.is_some() && self.scan.cmyk_defaults.get(&r.stream().dict().obj_id()) == Some(&false);
                // Inside an alpha mask the same image is read again, white (its own cache key).
                let st = r.stream();
                // An inline image (no object of its own) is keyed by its samples too: the
                // interpreter keys an image by its dictionary, the same for inline images of one
                // size and encoding (#9247).
                let inline = if st.dict().obj_id().is_none() { crate::import_scan::hash128(&*st.raw_data()) } else { 0 };
                let image_key = crate::import_scan::image_key(st);
                let default_space = r.default_color_space().map(|(_, key)| key);
                let transfer = self.scan.has_transfer_images || self.nested > 0;
                let key = image_key ^ inline ^ if white { WHITE_KEY } else { 0 } ^ if intent { INTENT_KEY } else { 0 };
                let key = default_space.map_or(key, |default| crate::import_scan::hash128(&(key, default)));
                let original = st
                    .dict()
                    .get::<craft::pdf::syntax::object::Object<'_>>(b"ColorSpace")
                    .or_else(|| st.dict().get::<craft::pdf::syntax::object::Object<'_>>(b"CS"));
                // Nested interpretations can reuse a page image with different resources.
                let resolved = self.scan.image_spaces.get(&image_key).filter(|_| self.nested == 0);
                let resolved_space = resolved.and_then(Option::as_ref).cloned();
                let cs = resolved_space.as_ref().or(original.as_ref());
                // Named spaces can differ between resource scopes. Ambiguous scopes are decoded
                // by the interpreter, which has the current resources. An absent scan entry
                // (as in nested readings) keeps the dictionary space and normal cache handling.
                let ambiguous = matches!(resolved, Some(None));
                let key = resolved_space
                    .as_ref()
                    .map_or(key, |space| crate::import_scan::hash128(&(key, craft::pdf::interpret::CacheKey::cache_key(space))));
                let nested_resource = self.nested > 0 && crate::import_image::resource_name(st).is_some();
                if ambiguous && !white {
                    self.warn(UNRESOLVED_IMAGE_SPACE);
                } else if nested_resource && !white {
                    self.warn_nested_raster(&r, image_key);
                }
                let indexed = crate::import_image::is_indexed(cs);
                // A Matte soft mask declares preblended image colors, including palette entries.
                // Keep both colors and alpha on the decoded path instead of retaining those inks.
                let preserve = !ambiguous && !crate::import_image::has_matte(st) && !(indexed && transfer);
                let (w, h) = (r.width(), r.height());
                // Decide native mixed inks per placement before reusing an RGB fallback from
                // a drawing whose graphics state could not keep its plates.
                if !white && self.objects_left > 0 && self.draw_mixed_raster(key, &r, transform, cs) {
                    return;
                }
                // Its decoded pixels, without a mask that is kept apart, have a key of their own.
                let apart = self.keeps_mask_apart(&r, transform);
                let raster_key = key ^ if apart { MASK_APART_KEY } else { 0 };
                // Drawn before: the image is there already, so its pixels aren't converted again.
                if !transfer
                    && !ambiguous
                    && let Some(sf) = self.raster_scales.get(&raster_key).copied().filter(|_| self.image_keys.contains_key(&raster_key))
                {
                    let mask = if apart { self.placed_image_mask(raster_key ^ ALPHA_KEY, &r, transform) } else { None };
                    let xf = transform * Affine::scale_non_uniform(sf.0 as f64, sf.1 as f64);
                    let hard = self.raster_is_hard(&r, xf);
                    self.add_image_masked(raster_key, || None, Placed { xf, hard }, mask, None, false);
                    return;
                }
                let placed = Placed { xf: transform, hard: self.raster_is_hard(&r, transform) };
                // CMYK images keep their samples (read once per image).
                let known = !white && preserve && self.cmyk_keys.contains(&key);
                let cmyk = if known || white || !preserve {
                    None
                } else {
                    let intent = self.intent_cmyk.as_deref().filter(|_| intent);
                    crate::import_image::cmyk(st, cs, w, h, intent).unwrap_or_else(|why| {
                        self.warn(why);
                        None
                    })
                };
                if known || cmyk.is_some() {
                    // Its mask (read by the interpreter, whatever its kind) becomes an opacity
                    // mask, so the inks stay as they are.
                    let Ok(mask) = (if crate::import_image::has_mask(st) { self.alpha_mask(key, &r, transform) } else { Ok(None) }) else {
                        return;
                    };
                    self.cmyk_keys.insert(key);
                    return self.add_image_masked(key, || cmyk.map(|blob| (blob, w, h)), placed, mask, None, false);
                }
                // An image of one ink keeps it: its tints as a grayscale image that the ink at
                // 100 % colorizes. Unlike a mask painted in the ink, it is opaque: a pixel of tint 0
                // paints paper white over what is below (ISO 32000-1 §8.9). Its mask becomes an
                // opacity mask, as a CMYK image's does. Read once per image: the decision is kept,
                // so one that opens in RGB stays RGB, and the gray pixels have their own key.
                if !white && preserve {
                    let found = match self.separation_paints.get(&key) {
                        Some(paint) => paint.clone().map(|p| (p, None)),
                        None => {
                            let read = self.separation_image(st, cs, w, h);
                            self.separation_paints.insert(key, read.as_ref().map(|(p, _)| p.clone()));
                            read.map(|(p, gray)| (p, Some(gray)))
                        }
                    };
                    if let Some((paint, gray)) = found {
                        let Ok(mask) = (if crate::import_image::has_mask(st) { self.alpha_mask(key, &r, transform) } else { Ok(None) }) else {
                            self.separation_paints.remove(&key);
                            return;
                        };
                        let make = || gray.and_then(|g| gray_png(g, w, h)).map(|png| (ImageBlob::new("image/png", png), w, h));
                        return self.add_image_masked(key ^ 0x5e9_a7e5, make, placed, mask, Some(paint), true);
                    }
                }
                // A gray or RGB JPEG is kept as it is (an ICC-based one carrying its profile), so
                // it is saved as JPEG again. Its mask becomes an opacity mask, as a CMYK image's does.
                let retain_jpeg = !white && !transfer && default_space.is_none();
                let known = retain_jpeg && self.jpeg_keys.contains(&key);
                let jpeg = if known || !retain_jpeg { None } else { crate::import_image::plain_jpeg(st) };
                if known || jpeg.is_some() {
                    let Ok(mask) = (if crate::import_image::has_mask(st) { self.alpha_mask(key, &r, transform) } else { Ok(None) }) else {
                        return;
                    };
                    self.jpeg_keys.insert(key);
                    return self.add_image_masked(key, || jpeg.map(|blob| (blob, w, h)), placed, mask, None, false);
                }
                self.draw_decoded(&r, raster_key, transfer || ambiguous, apart, transform);
            }
            Image::Stencil(s) => {
                let white = self.white_images;
                let image_key = craft::pdf::interpret::CacheKey::cache_key(&s);
                let key = image_key ^ if white { WHITE_KEY } else { 0 };
                // A mask painted in a solid color comes in as a grayscale image of what it paints
                // (black, the rest white) colorized by that color, as the `.ai` reader opens an
                // image mask: Fill and Recolor Artwork reach the color, a spot color keeps its ink,
                // and the mask drawn again in another color keeps that color. Painted with a
                // gradient or a pattern, it is that paint seen through the mask
                // ([`Builder::fill_stencil`]). Inside an alpha soft mask, where only what it covers
                // counts, its pixels are white; the area of a gradient or pattern counts there too.
                let mut decoded: Option<Decoded> = None;
                let mut colorize = None;
                let mut hard = false;
                s.with_stencil(
                    |luma, paint| {
                        let xf = transform * Affine::scale_non_uniform(luma.scale_factors.0 as f64, luma.scale_factors.1 as f64);
                        hard = self.hard_pixels(luma.interpolate, xf);
                        let px = match paint {
                            craft::pdf::interpret::Paint::Color(_) if !white => {
                                // The walk doesn't count images: the ink is found by its color space.
                                colorize = Some(self.paint(paint, false, None).0);
                                luma.data.iter().map(|a| u8::MAX - a).collect()
                            }
                            craft::pdf::interpret::Paint::Pattern(_) => {
                                let gray: Vec<u8> = luma.data.iter().map(|a| u8::MAX - a).collect();
                                let area = xf * craft_geom::Rect::new(0.0, 0.0, luma.width as f64, luma.height as f64).to_path(0.1);
                                // The key of the same mask painted in a color, whose pixels these are.
                                let key = image_key ^ crate::import_scan::hash128(&gray) ^ GRAY_STENCIL_KEY;
                                return self.fill_stencil(key, (gray, luma.width, luma.height), paint, &area, Placed { xf, hard });
                            }
                            _ => luma.data.iter().flat_map(|a| [u8::MAX, u8::MAX, u8::MAX, *a]).collect(),
                        };
                        decoded = Some((px, luma.width, luma.height, luma.scale_factors));
                    },
                    None,
                );
                let Some((px, w, h, sf)) = decoded else { return };
                // Keyed by its pixels too, as an inline raster image is by its samples: a stencil
                // doesn't show its stream, and inline ones of one size share a dictionary (#9247).
                let key = key ^ crate::import_scan::hash128(&px);
                let placed = Placed { xf: transform * Affine::scale_non_uniform(sf.0 as f64, sf.1 as f64), hard };
                match colorize {
                    // Its own key: its pixels are the gray ones, whatever color paints it.
                    Some(paint) => self.add_image_masked(
                        key ^ GRAY_STENCIL_KEY,
                        || gray_png(px, w, h).map(|png| (ImageBlob::new("image/png", png), w, h)),
                        placed,
                        None,
                        Some(paint),
                        false,
                    ),
                    None => self.add_image(key ^ 0x5_7e9c, || rgba_png(px, w, h).map(|png| (ImageBlob::new("image/png", png), w, h)), placed),
                }
            }
        }
    }

    fn pop_clip_path(&mut self) {
        if self.waits(0, || Change::EndClip) {
            return;
        }
        self.close_clip();
        if self.open_groups.layerless.last() == Some(&self.clips.len()) {
            self.open_groups.layerless.pop();
            self.pop_transparency_group();
        }
    }

    // The interpreter draws a group that adds nothing to the page straight onto its parent, without
    // pushing it. In a knockout group it is one element all the same, so it gets a frame of its own.
    fn knockout_erase_wanted(&mut self) -> bool {
        if !self.waits(0, || Change::Ask) {
            self.open_groups.ask();
        }
        false
    }

    // The interpreter tells the flags of a form's group right after pushing it.
    fn set_knockout(&mut self) {
        if self.waits(0, || Change::Knockout) {
            return;
        }
        if let Some(Frame { kind: FrameKind::Group { knockout, .. }, .. }) = self.stack.last_mut() {
            *knockout = true;
            self.open_groups.set_knockout();
        }
    }

    fn set_isolated(&mut self) {
        if self.waits(0, || Change::Isolated) {
            return;
        }
        if let Some(Frame { kind: FrameKind::Group { isolate, .. }, .. }) = self.stack.last_mut() {
            *isolate = true;
        }
    }

    fn pop_transparency_group(&mut self) {
        if self.waits(0, || Change::EndGroup) {
            return;
        }
        self.flush();
        self.pop_frame();
    }

    fn push_fill_stroke_group(&mut self, mask: Option<SoftMask<'a>>, blend_mode: craft::pdf::interpret::BlendMode) {
        self.fill_stroke_blends.push(self.next_blend());
        self.push_transparency_group(1.0, mask, blend_mode);
        self.set_knockout();
    }

    /// The interpreter sets no blend mode for what an uncolored Type 3 glyph draws next, so the one from before the
    /// group comes back here.
    fn pop_fill_stroke_group(&mut self) {
        self.pop_transparency_group();
        if let Some(blend) = self.fill_stroke_blends.pop()
            && blend != self.next_blend()
            && !self.waits(0, || Change::Blend(blend))
        {
            self.use_blend(blend);
        }
    }

    fn begin_marked_content(&mut self, tag: &[u8], _mcid: Option<i32>) {
        if self.nested > 0 {
            return;
        }
        self.actual.begin();
        self.begin_marked(Mark::Tag(tag_key(tag)));
    }

    fn end_marked_content(&mut self) {
        if self.nested > 0 {
            return;
        }
        // The layer's form was not drawn.
        self.layer_begins = false;
        // The span's glyphs are all known: its replacement goes to the lines and styles they cover.
        if self.actual.ending() {
            self.actual.keep_hyphen();
            self.place_span();
        }
        // A span whose replacement names characters its glyphs in a kept font didn't draw: the
        // kept font would draw them, so the line comes in as outlines (#13142).
        if self.actual.ends_undrawn()
            && let Some(line) = &mut self.text
        {
            line.file_conflict = true;
        }
        // The runs gathered within a layer's sequence are its art: finish them before it ends.
        if self.marked.last().is_some_and(|(group, _)| group.is_some()) {
            self.flush();
        }
        self.marked.pop();
        // A span's glyphs are stroked within it: a stroke after it goes over none of them.
        if self.actual.end() {
            self.end_fills();
        }
    }

    fn begin_xobject_optional_content(&mut self, xobject: &Dict<'_>) {
        if self.nested > 0 {
            return;
        }
        self.begin_marked(Mark::xobject(xobject));
    }

    fn end_xobject_optional_content(&mut self) {
        if self.nested > 0 {
            return;
        }
        // The interpreter has ended the sequences its content leaves open. Its art is finished here.
        if self.marked.last().is_some_and(|(group, _)| group.is_some()) {
            self.flush();
        }
        self.marked.pop();
    }

    fn actual_text(&mut self, text: &[u8]) {
        let active = self.actual.active();
        if self.nested == 0 && self.text_as == crate::TextAs::Text && !self.actual.set(text) {
            self.warn(super::note_kind::ACTUAL_TEXT_LIMIT);
        }
        // Nor does a stroke in a span go over a glyph filled before it.
        if !active && self.actual.active() {
            self.end_fills();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Affine, Arc, Builder};
    use crate::import::{Colors, Context, InterpreterCache, InterpreterSettings, Scan};
    use crate::tests::jpegimages::{jpeg, pdf_with_content, pdf_with_placements, stream};

    #[test]
    fn nested_jpeg_color_state_is_decoded_without_the_page_scan() {
        let profile = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::WIDE_GAMUT_RGB).unwrap().to_vec();
        let source = pdf_with_content(
            &[("/Width 2 /Height 2 /ColorSpace [/ICCBased 6 0 R]".to_string(), jpeg(2, 2, 3))],
            &[stream("/N 3", &profile)],
            "q /Invert gs 50 0 0 50 10 10 cm /Im0 Do Q q 50 0 0 50 70 10 cm /Im0 Do Q",
            "/ExtGState << /Invert << /TR2 << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >> >> >>",
            "",
        );
        let pdf = craft::pdf::syntax::Pdf::new(Arc::new(source)).unwrap();
        let mut builder = Builder::new(1, Colors::new(&pdf, vec![]), crate::TextAs::default(), false);
        let cache = InterpreterCache::new();
        let page = kurbo::Rect::new(0.0, 0.0, 300.0, 100.0);
        let mut context = Context::new(Affine::IDENTITY, page, &cache, pdf.xref(), InterpreterSettings::default());
        builder.begin_page(Scan::default());
        let art = builder
            .nested(page, super::BlendMode::Normal, None, |b| {
                craft::pdf::interpret_page(&pdf.pages()[0], &mut context, b).unwrap();
            })
            .unwrap();
        let mut images = Vec::new();
        for node in &art {
            node.walk(&mut |n| {
                if let super::NodeKind::Image(im) = &n.kind {
                    images.push(builder.images[&im.key].mime.as_str());
                }
            });
        }
        assert_eq!(images.len(), 2);
        assert!(images.iter().all(|mime| *mime == "image/png"));
    }

    #[test]
    fn a_jpeg_whose_mask_decode_is_refused_is_not_placed_or_cached() {
        let source = pdf_with_placements(
            &[("/Width 2 /Height 2 /ColorSpace /DeviceRGB /SMask 6 0 R".to_string(), jpeg(2, 2, 3))],
            &[stream(
                "/Type /XObject /Subtype /Image /Width 4294967295 /Height 4294967295 /ColorSpace /DeviceGray /BitsPerComponent 1 /Filter /JBIG2Decode",
                &[],
            )],
            2,
        );
        let pdf = craft::pdf::syntax::Pdf::new(Arc::new(source)).unwrap();
        let mut builder = Builder::new(1, Colors::new(&pdf, vec![]), crate::TextAs::default(), false);
        let cache = InterpreterCache::new();
        let mut context =
            Context::new(Affine::IDENTITY, kurbo::Rect::new(0.0, 0.0, 300.0, 100.0), &cache, pdf.xref(), InterpreterSettings::default());
        builder.begin_page(Scan::default());
        craft::pdf::interpret_page(&pdf.pages()[0], &mut context, &mut builder).unwrap();
        let parts = builder.end_page();
        assert!(parts.iter().all(|(_, nodes)| nodes.is_empty()), "the picture whose mask failed must be skipped");
        assert!(builder.images.is_empty(), "a failed mask must not cache an opaque JPEG");
        assert!(builder.opaque.is_empty());
    }
}
