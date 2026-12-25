use crate::import_scan::{ImageScope, Walked};
use craft_image_codecs::ChannelLayout;

use super::entry::{INTENT_KEY, INVISIBLE_TEXT_NOTE, MAX_NESTED, OUTLINED_TEXT_NOTE, UNSORTED, WHITE_KEY};
use super::state::{
    Builder, Decoded, Frame, FrameKind, GlyphRun, blend, fill_rule, gray_png, line_width, mean_scale, resize_alpha, rgba_png, same_outline,
    same_stroke, samples_png, stroke_layer, stroke_outline,
};
use super::{
    Affine, Appearance, AppearanceItem, Arc, BezPath, BlendMode, ClipPath, Device, FillLayer, Glyph, GlyphDrawMode, Image, ImageBlob, ImageData,
    Node, NodeKind, PathData, PathDrawMode, Pattern, Shape, SoftMask, background_paint, box_clip, extend_clip, is_rectangle, mesh_shading, tag_key,
};

/// How far a side of a clip to a page box can be from the box, in points: a file can round the two
/// differently.
const BOX_ROUNDING: f64 = 1.0;

/// How far past the artboard a form's box bounds an `sh`, in points. A form with no extent of its
/// own has a ±32767 box, which stays far larger than the artboard when the form is scaled down.
const SHADING_REACH: f64 = 4096.0;

/// Told apart from a mask's white pixels: its gray ones, which a color colorizes.
const GRAY_STENCIL_KEY: u128 = 0x6a7_57e9c;

/// Are `a` and `b` one rectangle, each side within `tol`?
fn same_rect(a: craft_geom::Rect, b: craft_geom::Rect, tol: f64) -> bool {
    [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|d| d.abs() <= tol)
}

/// Does an ordinary PDF stroke stretch differently along its axes? Hairlines have device width.
fn nonuniform_stroke(transform: Affine, props: &craft::pdf::interpret::StrokeProps) -> bool {
    let [a, b, c, d, ..] = transform.as_coeffs();
    props.line_width > 0.0 && a.hypot(c).max(b.hypot(d)) > mean_scale(transform) * (1.0 + 1e-9)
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

impl Builder<'_> {
    /// Does `sh` fill `area` with the shading drawn now, which the page's walk counts as `drawn`?
    /// In a nested reading, which the walk doesn't follow, that isn't known: taken as so.
    fn fills_by_sh(&self, area: craft_geom::Rect, drawn: Option<Walked>) -> bool {
        let Some(Walked::Path(i)) = drawn else { return true };
        if self.scan.shadings_placed {
            return self.scan.shadings.binary_search(&i).is_ok();
        }
        !self.scan.shadings.is_empty() && [self.view, self.clipped_view()].iter().any(|fill| same_rect(area, *fill, 0.1))
    }

    /// The area the clips open now, the boxes of forms among them, leave of what the interpreter
    /// draws.
    fn clipped_view(&self) -> craft_geom::Rect {
        self.clips.last().map_or(self.view, |(area, _)| *area)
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

    fn warn_nested_raster(&mut self, raster: &craft::pdf::interpret::RasterImage<'_>, key: u128) {
        if let Some(warning) = self.scan.nested_image_warning(self.image_scope, key) {
            self.warn(warning);
        } else {
            let warning = "mixed DeviceN images with unsupported graphics state use their alternate appearance";
            if !self.warnings.iter().any(|note| note == warning) && crate::import_image::draws_mixed_inks(raster) {
                self.warn(warning);
            }
        }
    }
}

impl<'a> Device<'a> for Builder<'_> {
    fn set_soft_mask(&mut self, mask: Option<SoftMask<'a>>) {
        let spec = mask.map(|m| self.soft_mask(&m));
        let same = match (&spec, &self.mask) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.flush();
            self.mask = spec;
        }
    }

    fn set_blend_mode(&mut self, blend_mode: craft::pdf::interpret::BlendMode) {
        let b = blend(blend_mode);
        if b != self.blend {
            self.flush_glyphs();
            self.flush_text();
            self.blend = b;
        }
    }

    fn set_overprint(&mut self, fill: bool, _stroke: bool, mode: u8) {
        self.fill_overprint = (fill, mode);
    }

    fn draw_path(&mut self, path: &BezPath, transform: Affine, paint: &craft::pdf::interpret::Paint<'a>, draw_mode: &PathDrawMode) {
        self.flush_glyphs();
        self.flush_type3();
        let walked = self.walked(false);
        // Check the actual stroke before trying to join it to a preceding text fill. That
        // optimization keeps an average-width editable stroke, which may lose the visible part
        // of a nonuniform stroke whose path is outside the artboard.
        let visible_off_page = match draw_mode {
            PathDrawMode::Stroke(props) if nonuniform_stroke(transform, props) => off_page_stroke_outline(self.page, path, transform, props),
            _ => None,
        };
        if visible_off_page.is_none() && self.hold_glyph_stroke(path, transform, paint, draw_mode, walked) {
            return;
        }
        self.flush_text();
        let overprint = self.path_overprint();
        let mut bp = path.clone();
        bp.apply_affine(transform);
        if bp.elements().is_empty() {
            return;
        }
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
        let mut boxed = shading.filter(|sp| sp.shading.clip_path.is_some()).and_then(|sp| {
            let painted = match draw_mode {
                PathDrawMode::Fill(_) => None,
                // It opens at its average width, in places wider than the file draws it.
                PathDrawMode::Stroke(p) if nonuniform_stroke(transform, p) => return sp.shading.clip_path.clone(),
                PathDrawMode::Stroke(p) => stroke_outline(path, transform, p, true),
            };
            box_clip(sp, painted.as_ref().unwrap_or(&bp).bounding_box())
        });
        // The area an `sh` fills isn't a shape of the file's: it stops at the box.
        if let Some(sp) = shading
            && let Some(clip) = boxed.take_if(|clip| {
                matches!(draw_mode, PathDrawMode::Fill(_))
                    && sp.shading.background.is_none()
                    && is_rectangle(clip)
                    && is_rectangle(&bp)
                    && self.fills_by_sh(bp.bounding_box(), walked)
            })
        {
            let area = bp.bounding_box().intersect(clip.bounding_box());
            if area.area() <= 0.0 {
                return;
            }
            bp = area.to_path(0.1);
        }
        let background = shading.and_then(|sp| {
            let inks = walked.and_then(|w| self.scan.ink(w, matches!(draw_mode, PathDrawMode::Stroke(_)), true));
            background_paint(sp, &mut self.colors, inks)
        });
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
                    let under = background.map(|paint| {
                        let mut f = FillLayer::new(paint);
                        f.overprint = overprint;
                        let look = Appearance { items: vec![AppearanceItem::Fill(f)], ..Default::default() };
                        let mut n = Node::path(self.id(), PathData::from_bezpath(&region), look);
                        if let (NodeKind::Path { rule: r, .. }, PathDrawMode::Fill(rule)) = (&mut n.kind, draw_mode) {
                            *r = fill_rule(*rule);
                        }
                        (n, sp.opacity)
                    });
                    let opacity = if under.is_some() { 1.0 } else { sp.opacity };
                    let art = self.mesh_art(meshes, &region, opacity, stroke.is_some());
                    return self.push_shaded(art, None, boxed.as_ref(), under);
                }
            }
        }
        let pd = PathData::from_bezpath(&bp);
        let stroke = matches!(draw_mode, PathDrawMode::Stroke(_));
        let (paint, opacity) = self.paint(paint, stroke, walked);
        // A gradient that doesn't extend past its ends paints only between them.
        let width = match draw_mode {
            PathDrawMode::Stroke(p) => line_width(p, mean_scale(transform)),
            PathDrawMode::Fill(_) => 0.0,
        };
        let band = shading.and_then(|sp| extend_clip(sp, bp.bounding_box().inflate(width, width)));
        // A gradient that extends past both ends hides its background.
        let background = background.filter(|_| band.is_some());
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
                self.last_fill = Some((n.id, bp));
                let under = under(self, &n);
                self.push_shaded(Some(n), band.as_ref(), boxed.as_ref(), under);
            }
            PathDrawMode::Stroke(props) => {
                // Preserve a visible strip even if the average-width editable stroke would miss it.
                if band.is_none()
                    && let Some(outline) = visible_off_page
                {
                    self.last_fill = None;
                    let mut fill = FillLayer::new(paint);
                    (fill.opacity, fill.overprint) = (opacity, overprint);
                    let art = Node::path(
                        self.id(),
                        PathData::from_bezpath(&outline),
                        Appearance { items: vec![AppearanceItem::Fill(fill)], ..Default::default() },
                    );
                    self.push_shaded(Some(art), None, boxed.as_ref(), None);
                    return;
                }
                let mut st = stroke_layer(paint, opacity, props, mean_scale(transform));
                st.overprint = overprint;
                // Fill-then-stroke of the same path (the `B` operator, or a fill and then a stroke
                // of the same outline) becomes one object: a path with a fill and a live stroke.
                let blend = self.blend;
                let fill = self.last_fill.take();
                let last = match self.mask {
                    Some(_) => self.masked.last_mut(),
                    None => self.stack.last_mut().and_then(|f| f.children.last_mut()),
                };
                if band.is_none()
                    && boxed.is_none()
                    && let Some(last) = last
                    && let Some((id, outline)) = fill
                    && last.id == id
                    && last.blend == blend
                    // Opacity or a mask of its own came from a transparency group the fill was
                    // drawn in and this stroke wasn't.
                    && last.opacity == 1.0
                    && last.extras().mask.is_none()
                    && last.appearance.stroke().is_none()
                    && same_outline(&outline, &bp)
                {
                    let last = Arc::make_mut(last);
                    // The stroke's outline: closing it changes the stroke, not the fill.
                    if let Some(p) = last.path_data_mut() {
                        *p = pd;
                    }
                    last.appearance.items.push(AppearanceItem::Stroke(st));
                    return;
                }
                let n = Node::path(self.id(), pd, Appearance { items: vec![AppearanceItem::Stroke(st)], ..Default::default() });
                let under = under(self, &n);
                self.push_shaded(Some(n), band.as_ref(), boxed.as_ref(), under);
            }
        }
    }

    fn push_clip_path(&mut self, clip_path: &ClipPath) {
        let path = &clip_path.path;
        // Clips that contain the whole page do nothing visible; don't create groups for them. Only
        // a polygon that really covers it counts: a diamond touching the page edges has the page
        // as its bounding box but cuts its corners away (#1542). In a `.ai`, whose art past the
        // artboard opens, only a clip to a box of the page does nothing: another one is kept
        // where it cuts art (#14127).
        let covers = path.elements().len() <= 6 && self.page.area() > 0.0 && craft_geom::hit::polygon_covers_rect(path, self.page, 0.01);
        let to_box = covers && is_rectangle(path) && self.page_boxes.iter().any(|b| same_rect(*b, path.bounding_box(), BOX_ROUNDING));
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
        let kind = if !covers {
            FrameKind::Clip(Box::new(self.clip_node(path, rule)))
        } else if self.page_boxes.is_empty() {
            FrameKind::Skip
        } else {
            FrameKind::Covering(Box::new((path.clone(), rule)))
        };
        self.stack.push(Frame::new(kind));
        self.clip_pair.opened(path, rule, 0);
    }

    fn push_transparency_group(&mut self, opacity: f32, mask: Option<SoftMask<'a>>, blend_mode: craft::pdf::interpret::BlendMode) {
        self.flush();
        let mask = mask.map(|m| self.soft_mask(&m));
        self.stack.push(Frame::new(FrameKind::Group { opacity, blend: blend(blend_mode), mask, isolate: false, knockout: false }));
        // Blend mode applies to the group as a whole, not to its children.
        self.blend = BlendMode::Normal;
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
                    Glyph::Type3(t3) => self.type_type3_glyph(t3, transform * glyph_transform, transform, None, None, false),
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
                let scale = mean_scale(transform);
                let overprint = self.glyph_overprint(stroke.is_some());
                if self.type_glyph(o, transform * glyph_transform, transform, Some(paint), stroke.as_ref(), overprint) {
                    return;
                }
                // A line kept as outlines leaves them open: this glyph joins them.
                self.end_text();
                let mut bp = o.outline();
                bp.apply_affine(transform * glyph_transform);
                let (paint, opacity) = self.paint(paint, stroke.is_some(), self.walked(true));
                let same = self.glyphs.as_ref().is_some_and(|r| {
                    r.paint == paint
                        && r.opacity == opacity
                        && r.overprint == overprint
                        && same_stroke(r.stroke.as_ref(), stroke.as_ref())
                        && (r.scale - scale).abs() < 1e-9
                });
                if !same {
                    self.flush_glyphs();
                    self.glyphs = Some(GlyphRun { path: BezPath::new(), paint, opacity, stroke, scale, overprint });
                }
                if let Some(r) = &mut self.glyphs {
                    r.path.extend(bp.iter());
                }
                self.warn(OUTLINED_TEXT_NOTE);
            }
            Glyph::Type3(t3) => {
                if self.nested >= MAX_NESTED {
                    return;
                }
                let overprint = self.glyph_overprint(stroke.is_some());
                // Draw the glyph's artwork below when empty ActualText suppresses live text.
                if self.type_type3_glyph(t3, transform * glyph_transform, transform, Some(paint), stroke.as_ref(), overprint) {
                    return;
                }
                self.flush_glyphs();
                self.flush_text();
                let cache_key = craft::pdf::interpret::CacheKey::cache_key(t3.as_ref());
                let scope = Some(ImageScope::Type3(cache_key));
                let art = self.nested(self.page, self.blend, scope, |b| {
                    t3.interpret(b, transform, glyph_transform, paint);
                });
                if let Some(nodes) = art {
                    self.push_type3_nodes(nodes);
                }
            }
        }
    }

    fn draw_image(&mut self, image: Image<'a, '_>, transform: Affine) {
        self.flush_glyphs();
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
                    self.warn("an image has an unresolved or conflicting resource color space; its inks could not be preserved");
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
                // Drawn before: the image is there already, so its pixels aren't converted again.
                if !transfer
                    && !ambiguous
                    && let Some(sf) = self.raster_scales.get(&key).copied().filter(|_| self.image_keys.contains_key(&key))
                {
                    let xf = transform * Affine::scale_non_uniform(sf.0 as f64, sf.1 as f64);
                    self.add_image(key, || None, xf);
                    return;
                }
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
                    let Ok(mask) = (if crate::import_image::has_mask(st) { self.alpha_mask(key, &r, w, h, transform) } else { Ok(None) }) else {
                        return;
                    };
                    self.cmyk_keys.insert(key);
                    return self.add_image_masked(key, || cmyk.map(|blob| (blob, w, h)), transform, mask, None, false);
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
                        let Ok(mask) = (if crate::import_image::has_mask(st) { self.alpha_mask(key, &r, w, h, transform) } else { Ok(None) }) else {
                            self.separation_paints.remove(&key);
                            return;
                        };
                        let make = || gray.and_then(|g| gray_png(g, w, h)).map(|png| (ImageBlob::new("image/png", png), w, h));
                        return self.add_image_masked(key ^ 0x5e9_a7e5, make, transform, mask, Some(paint), true);
                    }
                }
                // A gray or RGB JPEG is kept as it is (an ICC-based one carrying its profile), so
                // it is saved as JPEG again. Its mask becomes an opacity mask, as a CMYK image's does.
                let retain_jpeg = !white && !transfer && default_space.is_none();
                let known = retain_jpeg && self.jpeg_keys.contains(&key);
                let jpeg = if known || !retain_jpeg { None } else { crate::import_image::plain_jpeg(st) };
                if known || jpeg.is_some() {
                    let Ok(mask) = (if crate::import_image::has_mask(st) { self.alpha_mask(key, &r, w, h, transform) } else { Ok(None) }) else {
                        return;
                    };
                    self.jpeg_keys.insert(key);
                    return self.add_image_masked(key, || jpeg.map(|blob| (blob, w, h)), transform, mask, None, false);
                }
                // RGB samples, or RGBA when the image has an alpha channel or is drawn white. A
                // DeviceGray image keeps one gray channel (with its alpha), so it stays a grayscale
                // image: the interpreter gives 8-bit samples with the default or inverted Decode
                // array as gray, and other depths and Decode arrays as RGB, kept as RGB when a
                // transfer function tints the grays.
                let gray_space = !white && crate::import_image::device_gray(st);
                let mut decoded: Option<(Decoded, ChannelLayout)> = None;
                r.with_rgba(
                    |img, alpha| {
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
                                let a = alpha.map(|a| resize_alpha(&a, w, h)).unwrap_or_else(|| vec![255; (w * h) as usize]);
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
                    self.warn("an image could not be decoded and was skipped");
                    return;
                };
                let key =
                    if transfer || ambiguous { crate::import_scan::hash128(&(key, &px, w, h, sf.0.to_bits(), sf.1.to_bits(), layout)) } else { key };
                self.raster_scales.insert(key, sf);
                let xf = transform * Affine::scale_non_uniform(sf.0 as f64, sf.1 as f64);
                self.add_image(key, || samples_png(px, w, h, layout).map(|png| (ImageBlob::new("image/png", png), w, h)), xf);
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
                // counts, its pixels are white; a gradient's own area counts there too.
                let mut decoded: Option<Decoded> = None;
                let mut colorize = None;
                s.with_stencil(
                    |luma, paint| {
                        let px = match paint {
                            craft::pdf::interpret::Paint::Color(_) if !white => {
                                // The walk doesn't count images: the ink is found by its color space.
                                colorize = Some(self.paint(paint, false, None).0);
                                luma.data.iter().map(|a| u8::MAX - a).collect()
                            }
                            // A swatch keeps its colors in an alpha soft mask, which would weigh them.
                            craft::pdf::interpret::Paint::Pattern(p) if !white || matches!(p.as_ref(), Pattern::Shading(_)) => {
                                let gray: Vec<u8> = luma.data.iter().map(|a| u8::MAX - a).collect();
                                let xf = transform * Affine::scale_non_uniform(luma.scale_factors.0 as f64, luma.scale_factors.1 as f64);
                                let area = xf * craft_geom::Rect::new(0.0, 0.0, luma.width as f64, luma.height as f64).to_path(0.1);
                                // The key of the same mask painted in a color, whose pixels these are.
                                let key = image_key ^ crate::import_scan::hash128(&gray) ^ GRAY_STENCIL_KEY;
                                return self.fill_stencil(key, (gray, luma.width, luma.height), paint, &area, xf);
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
                let xf = transform * Affine::scale_non_uniform(sf.0 as f64, sf.1 as f64);
                match colorize {
                    // Its own key: its pixels are the gray ones, whatever color paints it.
                    Some(paint) => self.add_image_masked(
                        key ^ GRAY_STENCIL_KEY,
                        || gray_png(px, w, h).map(|png| (ImageBlob::new("image/png", png), w, h)),
                        xf,
                        None,
                        Some(paint),
                        false,
                    ),
                    None => self.add_image(key ^ 0x5_7e9c, || rgba_png(px, w, h).map(|png| (ImageBlob::new("image/png", png), w, h)), xf),
                }
            }
        }
    }

    fn pop_clip_path(&mut self) {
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
            self.push_node(Node::new(id, NodeKind::Path { path, rule, live: None, clipping: false, guide: false }));
        }
    }

    // The interpreter tells the flags of a form's group right after pushing it. (It draws a group
    // that adds nothing straight onto its parent, without pushing it.)
    fn set_knockout(&mut self) {
        if let Some(Frame { kind: FrameKind::Group { knockout, .. }, .. }) = self.stack.last_mut() {
            *knockout = true;
        }
    }

    fn set_isolated(&mut self) {
        if let Some(Frame { kind: FrameKind::Group { isolate, .. }, .. }) = self.stack.last_mut() {
            *isolate = true;
        }
    }

    fn pop_transparency_group(&mut self) {
        self.flush();
        self.pop_frame();
    }

    fn begin_marked_content(&mut self, tag: &[u8], _mcid: Option<i32>) {
        if self.nested > 0 {
            return;
        }
        self.actual.begin();
        let at = self.tag_at;
        self.tag_at += 1;
        let group = match self.scan.tags.get(at) {
            Some((t, g)) if self.aligned && *t == tag_key(tag) => *g,
            _ => {
                if self.route && self.aligned {
                    self.aligned = false;
                    let went = if self.unsure { "a hidden, non-printing layer of its page" } else { "its page's layer" };
                    self.warn(&format!("some art couldn't be told apart by layer and went to {went}"));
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
    }

    fn end_marked_content(&mut self) {
        if self.nested > 0 {
            return;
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

    fn actual_text(&mut self, text: &[u8]) {
        let active = self.actual.active();
        if self.nested == 0 && self.text_as == crate::TextAs::Text && !self.actual.set(text) {
            self.warn("ActualText beyond the import size or nesting limit was left to glyph mappings");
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
