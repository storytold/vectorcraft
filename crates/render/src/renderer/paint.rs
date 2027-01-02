use super::{
    Affine, AppearanceItem, Arc, BezPath, BlendMode, Compose, FillRule, Frame, Ink, Mix, Node, Rect, RenderContext, Renderer, Shape, SliceEntry,
    Slices, StrokeAlign, StrokeEntry, StrokeLayer, TextGeom, blend_mode, drawable, effects, fill_rule, fx, kurbo, lru, owns_stroke, peniko,
    rects_overlap,
};
use crate::frame::{EffectStrokeKey, MovedKey, MovedSliceKey, StrokeKey};
use crate::thin::Outline;
use crate::{guard, paint};
use craft_geom::PathData;
use craft_pathops::{BoolOp, DEFAULT_PRECISION, try_boolean, try_unite_all};
use std::borrow::Cow;
use std::cell::OnceCell;

/// The outlines that clip a gradient running along or across a stroke.
enum GradientClip<'a> {
    Stroke { pieces: &'a effects::stroke::StrokePieces<'a>, width: f64, fine: bool },
    Aligned(&'a BezPath),
}

/// The fill or stroke to paint, with positive opacity normalized for a coverage draw.
pub(crate) fn coverage_item<'a>(f: &Frame, item: &'a AppearanceItem) -> std::borrow::Cow<'a, AppearanceItem> {
    let mut item = std::borrow::Cow::Borrowed(item);
    if f.opts.coverage_opacity && item.opacity() > 0.0 {
        vectorcraft_doc::coverage::normalize_item(item.to_mut());
    }
    item
}

impl Renderer {
    /// The object's opacity and blend as drawn, including coverage and knockout shape draws. Over
    /// transparency a blend mode shows as Normal, which draws the content once; editor marks still
    /// follow the mode.
    pub(crate) fn object_composite(&self, f: &Frame, n: &Node) -> (f32, vectorcraft_color::BlendMode) {
        let opacity = if self.is_shape(n) { 1.0 } else { n.opacity };
        let apart = self.apart_of == n as *const Node as usize && !f.follows_marks();
        let blend = if apart { vectorcraft_color::BlendMode::Normal } else { n.blend };
        if f.opts.coverage_opacity { vectorcraft_doc::coverage::composite(opacity, blend) } else { (opacity, blend) }
    }

    pub(crate) fn hairline(&mut self, ctx: &mut RenderContext, f: &Frame, bp: &BezPath, rgba: [u8; 4]) {
        ctx.set_transform(Affine::IDENTITY);
        let mut screen = bp.clone();
        screen.apply_affine(f.view);
        ctx.set_stroke(kurbo::Stroke::new(self.hairline));
        ctx.set_paint(f.editor_paint(rgba));
        self.count_painted(ctx, Affine::IDENTITY, &screen, false);
        ctx.stroke_path(&screen);
    }

    /// Fill effected geometry within the existing visible band when its valid device bounds
    /// extend far beyond the view. The caller has already set paint from the original geometry.
    pub(crate) fn fill_effect_path(&self, ctx: &mut RenderContext, f: &Frame, bp: &BezPath, rule: FillRule) {
        let control = bp.control_box();
        let path = if crate::node_checks::device_bounds(f.view.transform_rect_bbox(control)) && guard::needs_cut(control, f.view) {
            #[cfg(test)]
            SHAPES_CUT.with(|count| count.set(count.get() + 1));
            Cow::Owned(guard::clip_fill(bp, guard::band(f.visible, 0.0), cut_tolerance(f)))
        } else {
            Cow::Borrowed(bp)
        };
        self.fill_shown(ctx, f, path, Outline::Fill(rule));
    }

    /// Does frame `f` draw its thin shapes apart from the others? The larger frame of a supersampled render
    /// does: its edges are hard, and a shape thinner than a pixel could fall between two of them
    /// ([`crate::thin`]).
    pub(crate) fn shows_thin(&self, f: &Frame) -> bool {
        self.hairline > 1.0 && f.opts.anti_alias == crate::AntiAlias::None
    }

    /// `path` with its thin shapes a pixel thick under the transform `view` where frame `f` shows them
    /// ([`Self::shows_thin`]), and the rule that fills it.
    pub(crate) fn widened<'p>(&self, view: Affine, f: &Frame, path: Cow<'p, BezPath>, outline: Outline) -> (Cow<'p, BezPath>, FillRule) {
        if self.shows_thin(f) { crate::thin::shown(view, path, outline) } else { (path, outline.rule()) }
    }

    /// Fill `path` with the paint and the transform of `ctx`, its thin shapes with smooth edges where frame
    /// `f` shows them ([`Self::shows_thin`]).
    pub(crate) fn fill_shown(&self, ctx: &mut RenderContext, f: &Frame, path: Cow<'_, BezPath>, outline: Outline) {
        let view = self.shows_thin(f).then_some(*ctx.transform());
        crate::thin::fill(ctx, view, path, outline, |ctx, path| ctx.fill_path(path));
    }

    /// [`Self::fill_shown`], counting what is filled.
    fn fill_shown_counted(&mut self, ctx: &mut RenderContext, f: &Frame, path: Cow<'_, BezPath>, outline: Outline, made: bool) {
        let view = self.shows_thin(f).then_some(*ctx.transform());
        crate::thin::fill(ctx, view, path, outline, |ctx, path| self.fill_counted(ctx, path, made));
    }

    /// Fill `path` with the paint of `ctx` and count it, its thin shapes a pixel thick ([`Self::widened`]):
    /// shapes that meet leave no gap.
    fn fill_widened(&mut self, ctx: &mut RenderContext, f: &Frame, path: Cow<'_, BezPath>, rule: FillRule, made: bool) {
        let (path, rule) = self.widened(*ctx.transform(), f, path, Outline::Fill(rule));
        ctx.set_fill_rule(fill_rule(rule));
        self.fill_counted(ctx, &path, made);
    }

    /// Count `path` and open a layer clipped to it, which [`Self::pop_clipped_layer`] closes. Where frame `f` shows
    /// thin shapes ([`Self::shows_thin`]), the edges of the clip are smooth when it has one, or when all that it
    /// clips is a `thin_line` along its edge: hard edges would cut that to a whole pixel or to nothing.
    fn push_counted_clip(
        &mut self,
        ctx: &mut RenderContext,
        f: &Frame,
        path: &BezPath,
        outline: Outline,
        thin_line: bool,
        made: bool,
    ) -> crate::group::TakenClips {
        let view = *ctx.transform();
        let smooth = match (self.shows_thin(f), thin_line) {
            (false, _) => None,
            (true, true) => Some(crate::thin::finely(view, path)),
            (true, false) => crate::thin::smooth_clip(view, path, outline),
        };
        self.count_painted(ctx, view, path, made);
        let clip = Some((smooth.as_ref().unwrap_or(path), outline.rule()));
        crate::thin::with_smooth_edges(ctx, smooth.is_some(), |ctx| self.push_clipped_layer(ctx, clip, BlendMode::default(), 1.0))
    }

    /// The least width that frame `f` draws stroke `st` with under the transform `xf`. In a supersampled
    /// frame it is a small part of a pixel, so many fine lines side by side stay as light as they are.
    fn least_width(&self, st: &StrokeLayer, f: &Frame, xf: Affine) -> f64 {
        let px = if self.shows_thin(f) { f.px / self.hairline } else { f.px };
        min_display_width(st, px, xf)
    }

    /// Path `bp` in Outline view: its black hairline, over its area filled black when it is a
    /// glyph of live type ([`Self::outline_type`]). Both paths use the band without stroke reach
    /// when the shape extends far past the view.
    pub(crate) fn outline_shape(&mut self, ctx: &mut RenderContext, f: &Frame, bp: &BezPath, rule: FillRule) {
        let bands = guard::needs_cut(bp.control_box(), f.view).then(|| {
            #[cfg(test)]
            SHAPES_CUT.with(|c| c.set(c.get() + 1));
            let band = guard::band(f.visible, 0.0);
            CutBands { fill: band, stroke: band, tol: cut_tolerance(f) }
        });
        self.outline_paths(ctx, f, &ShapePaths::new(bp, bands), rule);
    }

    /// Draw the hairline along the stroke centerline, computing the fill path only when
    /// painting live type. The paths differ for a shape cut to the guard band.
    fn outline_paths(&mut self, ctx: &mut RenderContext, f: &Frame, p: &ShapePaths<'_>, rule: FillRule) {
        if self.outline_type {
            let mut screen = p.fill().clone();
            screen.apply_affine(f.view);
            ctx.set_transform(Affine::IDENTITY);
            ctx.set_paint(f.editor_paint([0, 0, 0, 255]));
            ctx.set_fill_rule(fill_rule(rule));
            ctx.fill_path(&screen);
        }
        self.hairline(ctx, f, p.line(), [0, 0, 0, 255]);
    }

    /// Draw the appearance or outline of shape `n` along `bp`. Widen a thin strip that lies beside another.
    pub(super) fn draw_shape(&mut self, ctx: &mut RenderContext, f: &Frame, n: &Node, bp: &BezPath, rule: FillRule) {
        let beside = self.beside_strip == Some(n.id);
        let control = self.control_box(n, bp);
        if !drawable(control, f.view, n) {
            // A finite solid fill can be cut in document space before rasterization. Other
            // paint and effects still require their full control bounds to be drawable.
            if f.doc.canvas.is_infinite()
                && !f.opts.outline
                && matches!(n.kind, vectorcraft_doc::NodeKind::Path { guide: false, .. } | vectorcraft_doc::NodeKind::Compound { .. })
                && crate::node_checks::opaque_knockout_fill(n)
                && [control.x0, control.y0, control.x1, control.y1].into_iter().all(f64::is_finite)
                && f.view.as_coeffs().into_iter().all(f64::is_finite)
                && let Some(fill) = n.appearance.items.iter().find_map(|item| match item {
                    AppearanceItem::Fill(fill) if fill.visible && !fill.paint.is_none() => Some(fill),
                    _ => None,
                })
            {
                let band = guard::band(f.visible, 0.0);
                let clipped = guard::clip_fill(bp, band, cut_tolerance(f));
                if clipped.elements().iter().all(|el| match *el {
                    kurbo::PathEl::MoveTo(p) | kurbo::PathEl::LineTo(p) => p.is_finite(),
                    kurbo::PathEl::ClosePath => true,
                    _ => false,
                }) && crate::node_checks::device_bounds(f.view.transform_rect_bbox(clipped.control_box()))
                {
                    ctx.set_transform(f.view);
                    if paint::set_fill_paint(ctx, &fill.paint, Rect::ZERO, f, self) {
                        self.fold_alpha(ctx, f.ink, &fill.paint);
                        let path = Cow::Owned(clipped);
                        if beside {
                            let (path, rule) = self.widened(f.view, f, path, Outline::Fill(rule));
                            ctx.set_fill_rule(fill_rule(rule));
                            ctx.fill_path(&path);
                        } else {
                            self.fill_shown(ctx, f, path, Outline::Fill(rule));
                        }
                    }
                }
            }
            return;
        }
        if fx::has_fx(n) {
            return self.draw_shape_fx(ctx, f, n, bp, rule);
        }
        // A shape reaching far past the view is cut to the guard band first, in f64: the part that
        // shows, to a fraction of a pixel ([`guard`]). Other shapes take the path below unchanged.
        if guard::needs_cut(control, f.view) {
            return self.draw_cut_shape(ctx, f, n, bp, (rule, beside));
        }
        if f.opts.outline {
            self.outline_paths(ctx, f, &ShapePaths::new(bp, None), rule);
            return;
        }
        self.draw_items(ctx, f, n, (rule, beside), ShapePaths::new(bp, None));
    }

    /// [`Self::draw_shape`] for a shape whose control points reach past [`guard::TRIGGER_PX`]: its
    /// fill path and expanded stroke outlines are cut to the fill band around the view. The
    /// stroke band adds stroke reach for cutting the centerline before expansion. Strokes that
    /// depend on the whole centerline expand it before clipping (see [`draws_cut_line`]).
    fn draw_cut_shape(&mut self, ctx: &mut RenderContext, f: &Frame, n: &Node, bp: &BezPath, (rule, beside): (FillRule, bool)) {
        #[cfg(test)]
        SHAPES_CUT.with(|c| c.set(c.get() + 1));
        let fill = guard::band(f.visible, 0.0);
        let stroke = if f.opts.outline { fill } else { guard::band(f.visible, stroke_reach(n, f)) };
        let bands = CutBands { fill, stroke, tol: cut_tolerance(f) };
        let paths = ShapePaths::new(bp, Some(bands));
        if f.opts.outline {
            self.outline_paths(ctx, f, &paths, rule);
            return;
        }
        self.draw_items(ctx, f, n, (rule, beside), paths);
    }

    /// Paint the fills and strokes of `n` over the paths of `p`. With `beside`, it is a thin strip beside
    /// another ([`Self::beside_strip`]).
    fn draw_items(&mut self, ctx: &mut RenderContext, f: &Frame, n: &Node, (rule, beside): (FillRule, bool), p: ShapePaths<'_>) {
        // Gradients and patterns use the whole path even when it was cut. Measure it once,
        // when a painted row first needs it; solid rows and skipped rows need no bounds.
        let bp = p.whole;
        let bounds = OnceCell::new();
        let paint_bounds = |paint: &vectorcraft_color::Paint| match paint {
            vectorcraft_color::Paint::Solid { .. } | vectorcraft_color::Paint::None => Rect::ZERO,
            _ => *bounds.get_or_init(|| bp.bounding_box()),
        };
        for item in &n.appearance.items {
            match coverage_item(f, item).as_ref() {
                AppearanceItem::Fill(fl) => {
                    if !fl.visible || fl.opacity <= 0.0 || fl.paint.is_none() {
                        continue;
                    }
                    self.paint_layer(ctx, f, &fl.paint, (fl.opacity, fl.blend), || paint_bounds(&fl.paint), &mut |r, ctx, f| {
                        ctx.set_transform(f.view);
                        if let vectorcraft_color::Paint::Gradient(g) = &fl.paint
                            && g.contour().is_some()
                        {
                            r.draw_contour(ctx, f, g, bp, rule, (true, false, beside));
                        } else if r.set_shape_fill_paint(ctx, f, &fl.paint, paint_bounds(&fl.paint), p.bands.is_none()) {
                            let path = Cow::Borrowed(p.fill());
                            if beside {
                                r.fill_widened(ctx, f, path, rule, false);
                            } else {
                                r.fill_shown_counted(ctx, f, path, Outline::Fill(rule), false);
                            }
                        }
                    });
                }
                AppearanceItem::Stroke(st) => {
                    if !st.visible || st.paint.is_none() || st.width <= 0.0 {
                        continue;
                    }
                    if st.brush.is_some() && self.draw_brush(ctx, f, n, bp, st, item) {
                        continue;
                    }
                    let bounds = paint_bounds(&st.paint);
                    match p.bands {
                        None => self.draw_stroke(ctx, f, Affine::IDENTITY, bp, rule, st, None, bounds),
                        // The cut line changes as the view pans, so no stroke cache keeps its outline.
                        Some(bands) if draws_cut_line(st) => {
                            let cur = self.cur.take();
                            let kept = self.band.replace((bands.fill, bands.tol));
                            self.draw_stroke(ctx, f, Affine::IDENTITY, p.line(), rule, st, None, bounds);
                            self.band = kept;
                            self.cur = cur;
                        }
                        // Dashes, width profiles, arrowheads and gradients along the path are laid
                        // out on the whole path; its outlines are cut instead.
                        Some(bands) => {
                            let kept = self.band.replace((bands.fill, bands.tol));
                            self.draw_stroke(ctx, f, Affine::IDENTITY, bp, rule, st, None, bounds);
                            self.band = kept;
                        }
                    }
                }
            }
        }
    }

    /// `path` clipped to the fill band while drawing a cut shape's stroke
    /// ([`Self::draw_cut_shape`]); `path` itself otherwise.
    fn banded<'p>(&self, path: &'p BezPath) -> std::borrow::Cow<'p, BezPath> {
        match self.band {
            Some((band, tol)) => std::borrow::Cow::Owned(guard::clip_fill(path, band, tol)),
            None => std::borrow::Cow::Borrowed(path),
        }
    }

    /// Fill and count the part of `path` in the band ([`Self::banded`]), as [`Self::fill_shown`].
    fn fill_banded(&mut self, ctx: &mut RenderContext, f: &Frame, path: &BezPath, outline: Outline, made: bool) {
        let path = self.banded(path);
        self.fill_shown_counted(ctx, f, path, outline, made);
    }

    /// Count a path in the space it is drawn in.
    pub(crate) fn fill_counted(&mut self, ctx: &mut RenderContext, path: &BezPath, made: bool) {
        self.count_painted(ctx, *ctx.transform(), path, made);
        ctx.fill_path(path);
    }

    /// The box of the control points of shape `bp` of `n`: kept with its path when `bp` is the
    /// path kept for `n`'s id ([`crate::kept_paths::KeptPath::control_box`]), else measured.
    fn control_box(&self, n: &Node, bp: &BezPath) -> Rect {
        if let Some(k) = self.kept.get(&n.id)
            && std::ptr::eq(Arc::as_ptr(&k.path), bp)
        {
            return k.control_box();
        }
        #[cfg(test)]
        CONTROL_BOXES_MEASURED.with(|c| c.set(c.get() + 1));
        bp.control_box()
    }

    /// Set the shape fill paint, folding object opacity into a regular display RGB fill directly.
    /// The opaque paint would be overwritten before the path is drawn.
    fn set_shape_fill_paint(&mut self, ctx: &mut RenderContext, f: &Frame, fill: &vectorcraft_color::Paint, bounds: Rect, uncut: bool) -> bool {
        if self.alpha < 1.0
            && uncut
            && matches!(f.ink, Ink::Display | Ink::RichBlack)
            && let vectorcraft_color::Paint::Solid { color: color @ vectorcraft_color::Color::Rgb { .. }, .. } = fill
        {
            ctx.set_paint(f.ink.color(color, self.alpha));
            return true;
        }
        if paint::set_fill_paint(ctx, fill, bounds, f, self) {
            self.fold_alpha(ctx, f.ink, fill);
            true
        } else {
            false
        }
    }

    /// Multiply the folded object opacity into a solid paint.
    pub(super) fn fold_alpha(&self, ctx: &mut RenderContext, ink: Ink, p: &vectorcraft_color::Paint) {
        if self.alpha < 1.0
            && let vectorcraft_color::Paint::Solid { color, .. } = p
        {
            ctx.set_paint(ink.color(color, self.alpha));
        }
    }

    /// Paint stroke `st` of the shape `bp` (in the space `xf` maps to the document; `bounds`: its
    /// geometric bounds there) with its alignment, dashes, profile, arrowheads, opacity and blend.
    /// `chars` is the glyph geometry kept in `texts` and the run that `st` is the character stroke
    /// of, when it is one.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw_stroke(
        &mut self,
        ctx: &mut RenderContext,
        f: &Frame,
        xf: Affine,
        bp: &BezPath,
        rule: FillRule,
        st: &StrokeLayer,
        chars: Option<(&Arc<TextGeom>, usize)>,
        bounds: Rect,
    ) {
        self.draw_stroke_with_geometry(ctx, f, xf, bp, rule, st, chars, bounds, None, false);
    }

    /// Draw a stroke on the geometry of a live effect. Reuse an immutable path's exact outline
    /// when available, or use the visible band when the effected path reaches far past the view.
    /// `made`: the stroke counts as made art.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw_effect_stroke(
        &mut self,
        ctx: &mut RenderContext,
        f: &Frame,
        bp: &BezPath,
        rule: FillRule,
        st: &StrokeLayer,
        bounds: Rect,
        geometry: Option<&Arc<BezPath>>,
        made: bool,
    ) {
        let contour = matches!(&st.paint, vectorcraft_color::Paint::Gradient(g) if g.contour().is_some());
        if contour || !guard::needs_cut(bp.control_box(), f.view) {
            self.draw_stroke_with_geometry(ctx, f, Affine::IDENTITY, bp, rule, st, None, bounds, geometry, made);
            return;
        }
        #[cfg(test)]
        SHAPES_CUT.with(|c| c.set(c.get() + 1));
        let tol = cut_tolerance(f);
        let kept = self.band.replace((guard::band(f.visible, 0.0), tol));
        if draws_cut_line(st) {
            let width = st.width.max(min_display_width(st, f.px, Affine::IDENTITY));
            let stroke_band = guard::band(f.visible, crop_reach(st, width * 2.0, 0.0, 0.0));
            let cut = guard::clip_stroke(bp, stroke_band, tol);
            let cur = self.cur.take();
            self.draw_stroke_with_geometry(ctx, f, Affine::IDENTITY, &cut, rule, st, None, bounds, None, made);
            self.cur = cur;
        } else {
            self.draw_stroke_with_geometry(ctx, f, Affine::IDENTITY, bp, rule, st, None, bounds, geometry, made);
        }
        self.band = kept;
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_stroke_with_geometry(
        &mut self,
        ctx: &mut RenderContext,
        f: &Frame,
        xf: Affine,
        bp: &BezPath,
        rule: FillRule,
        st: &StrokeLayer,
        chars: Option<(&Arc<TextGeom>, usize)>,
        bounds: Rect,
        geometry: Option<&Arc<BezPath>>,
        made: bool,
    ) {
        if f.probes_paint(&st.paint, st.blend) {
            return self.paint_probe(ctx, f, (st.opacity, st.blend), stroke_area(f, xf, bp, st), &mut |r, ctx, f| {
                let plain = (1.0, vectorcraft_color::BlendMode::Normal);
                r.draw_composited_stroke(ctx, f, xf, bp, rule, st, plain, chars, bounds, geometry, made);
            });
        }
        self.draw_composited_stroke(ctx, f, xf, bp, rule, st, (st.opacity, st.blend), chars, bounds, geometry, made);
    }

    /// Draw stroke `st` with `opacity` and `blend` in place of its own. `st` stays the document's
    /// stroke, so its kept outline is used ([`Self::cached_stroke`]). A contour gradient takes the
    /// stroke's own opacity and blend.
    #[allow(clippy::too_many_arguments)]
    fn draw_composited_stroke(
        &mut self,
        ctx: &mut RenderContext,
        f: &Frame,
        xf: Affine,
        bp: &BezPath,
        rule: FillRule,
        st: &StrokeLayer,
        (opacity, blend): (f32, vectorcraft_color::BlendMode),
        chars: Option<(&Arc<TextGeom>, usize)>,
        bounds: Rect,
        geometry: Option<&Arc<BezPath>>,
        made: bool,
    ) {
        // A stroke drawn without its dashes is a copy, not the document's stroke: its outline is
        // made here and not kept with the document's outlines.
        let drawn = f.stroke(st);
        let (st, chars) = match &drawn {
            std::borrow::Cow::Owned(solid) => (solid, None),
            std::borrow::Cow::Borrowed(st) => (*st, chars),
        };
        if self.draw_contour_stroke(ctx, f, (xf, bp, rule), st, (chars, bounds), made)
            || self.draw_thin_side(ctx, f, (xf, bp, rule), st, (opacity, blend), bounds, made)
        {
            return;
        }
        let pieces = effects::stroke::stroke_pieces(bp, st);
        // The line and its heads overlap: they take the opacity once, in one layer, instead of
        // each folding it into its paint.
        let folded = if pieces.heads.is_empty() { 1.0 } else { std::mem::replace(&mut self.alpha, 1.0) };
        let opacity = opacity * folded;
        let frame = f.paint_frame(&st.paint, blend);
        let f = &*frame;
        let closed = effects::stroke::is_closed(bp);
        let outside = st.align == StrokeAlign::Outside && closed;
        let layered = opacity < 1.0 || blend != vectorcraft_color::BlendMode::Normal || st.align == StrokeAlign::Outside;
        let layer = layered.then(|| {
            // A clip path that cuts the line and what erases its inside one by one leaves some of the line along its edge.
            let pixels = if outside { self.pixels_to_clip(ctx, f, || stroke_area(f, xf, bp, st)) } else { None };
            ctx.set_transform(Affine::IDENTITY);
            self.push_clipped_layer(ctx, pixels.as_ref().map(|pixels| (pixels, FillRule::NonZero)), blend_mode(blend), opacity)
        });
        ctx.set_transform(f.view * xf);
        // Keep hairlines visible when zoomed far out (at least ~1 device pixel). A width profile
        // multiplies the weight, so it is the profile's widest point that is kept visible: raising
        // the weight further would swell the whole stroke while the view zooms out (#995).
        let width = effects::stroke::aligned_width(st, closed).max(self.least_width(st, f, xf));
        let inside = st.align == StrokeAlign::Inside && closed;
        let taken = inside.then(|| {
            let clip = self.banded(bp);
            self.push_counted_clip(ctx, f, &clip, Outline::Fill(rule), self.thin_side(f, xf, st, width), made)
        });
        // One paint box for the line and the heads, so a gradient runs on into the heads.
        let paint_bounds = bounds.inflate(st.width / 2.0, st.width / 2.0);
        // A width profile's outline is fitted through samples, and fitted again differently when
        // it is outlined near the view only: its curves are drawn as they are.
        let fine = st.profile.is_none() && crate::stroke::fine(f.view * xf, f.px);
        if let Some(g) = st.path_gradient() {
            let clip = GradientClip::Stroke { pieces: &pieces, width, fine };
            self.fill_path_gradient(ctx, f, bp, rule, st, chars, clip, &g.gradient, made);
        } else {
            let line = match self
                .cached_stroke(f, chars, bp, &pieces.line, st, width, fine)
                .or_else(|| geometry.and_then(|path| self.effect_stroke_outline(path, &pieces.line, st, width, f.px * 0.25, fine)))
            {
                Some(o) => o,
                None => {
                    #[cfg(test)]
                    UNCACHED_DRAW_STROKES.with(|n| n.set(n.get() + 1));
                    Arc::new(uncached_outline(&pieces.line, st, width, f.px * 0.25, fine))
                }
            };
            // Miters, caps and heads can reach past the paint box: a paint drawn as pixels covers
            // them too.
            let reach = || {
                std::iter::once(&*line)
                    .chain(pieces.heads.iter().map(|h| &h.outline))
                    .filter(|o| !o.elements().is_empty())
                    .map(|o| o.bounding_box())
                    .fold(paint_bounds, |r, b| r.union(b))
            };
            if paint::set_stroke_paint(ctx, &st.paint, paint_bounds, reach, f, self) {
                self.fold_alpha(ctx, f.ink, &st.paint);
                self.fill_banded(ctx, f, &line, Outline::Stroke { half: shows_half(st, closed) }, made);
                for head in &pieces.heads {
                    self.fill_banded(ctx, f, &head.outline, Outline::Fill(FillRule::NonZero), made);
                }
            }
        }
        if let Some(taken) = taken {
            self.pop_clipped_layer(ctx, taken);
        }
        if outside {
            // Punch out the interior.
            ctx.set_blend_mode(BlendMode::new(Mix::Normal, Compose::DestOut));
            ctx.set_paint(peniko::Color::BLACK);
            if self.thin_side(f, xf, st, width) {
                // Hard edges would leave all or nothing of a side in a pixel.
                let fine = crate::thin::finely(*ctx.transform(), &self.banded(bp));
                ctx.set_fill_rule(fill_rule(rule));
                crate::thin::with_smooth_edges(ctx, true, |ctx| self.fill_counted(ctx, &fine, made));
            } else {
                self.fill_banded(ctx, f, bp, Outline::Fill(rule), made);
            }
            ctx.set_blend_mode(BlendMode::default());
        }
        if let Some(layer) = layer {
            self.pop_clipped_layer(ctx, layer);
        }
        if !pieces.heads.is_empty() {
            self.alpha = folded;
        }
    }

    /// Check whether even the widest side of stroke `st` at base width `width` is thin in frame `f`.
    fn thin_side(&self, f: &Frame, xf: Affine, st: &StrokeLayer, width: f64) -> bool {
        self.shows_thin(f)
            && width / 2.0 * st.profile.as_ref().map_or(1.0, widest_profile_side) * vectorcraft_doc::image_quad::max_stretch(f.view * xf)
                < crate::thin::LEAST
    }

    /// Draw a thin inside or outside stroke using the area on its side of the path.
    /// Return false when the stroke does not qualify or its area cannot be computed.
    #[allow(clippy::too_many_arguments)]
    fn draw_thin_side(
        &mut self,
        ctx: &mut RenderContext,
        f: &Frame,
        (xf, bp, rule): (Affine, &BezPath, FillRule),
        st: &StrokeLayer,
        (opacity, blend): (f32, vectorcraft_color::BlendMode),
        bounds: Rect,
        made: bool,
    ) -> bool {
        if st.align == StrokeAlign::Center || !effects::stroke::is_closed(bp) {
            return false;
        }
        let least = self.least_width(st, f, xf);
        if !self.thin_side(f, xf, st, effects::stroke::aligned_width(st, true).max(least)) {
            return false;
        }
        let wide = StrokeLayer { width: st.width.max(least / 2.0), ..st.clone() };
        let Some(region) = self.thin_side_region(f, (xf, bp, rule), &wide) else { return false };
        // A side lost by the cleanup of its area is drawn as other strokes are.
        if region.elements().is_empty() {
            return false;
        }
        let frame = f.paint_frame(&st.paint, blend);
        let f = &*frame;
        let layered = opacity < 1.0 || blend != vectorcraft_color::BlendMode::Normal;
        if layered {
            ctx.set_transform(Affine::IDENTITY);
            ctx.push_layer(None, Some(blend_mode(blend)), Some(opacity), None, None);
        }
        ctx.set_transform(f.view * xf);
        let paint_bounds = bounds.inflate(st.width / 2.0, st.width / 2.0);
        if let Some(g) = st.path_gradient() {
            self.fill_path_gradient(ctx, f, bp, rule, st, None, GradientClip::Aligned(&region), &g.gradient, made);
        } else if paint::set_stroke_paint(ctx, &st.paint, paint_bounds, || paint_bounds.union(region.bounding_box()), f, self) {
            self.fold_alpha(ctx, f.ink, &st.paint);
            self.fill_shown_counted(ctx, f, Cow::Borrowed(&region), Outline::Fill(FillRule::NonZero), made);
        }
        if layered {
            ctx.pop_layer();
        }
        true
    }

    /// Compute the visible side of an aligned stroke, using pixel coordinates for a cut shape.
    fn thin_side_region(&self, f: &Frame, (xf, bp, rule): (Affine, &BezPath, FillRule), wide: &StrokeLayer) -> Option<BezPath> {
        let view = f.view * xf;
        if self.band.is_none() {
            return effects::stroke::contour_region_placed(&PathData::from_bezpath(bp), rule, wide, view).ok().map(|region| region.to_bezpath());
        }
        let pieces = effects::stroke::stroke_pieces(bp, wide);
        let width = effects::stroke::aligned_width(wide, true);
        let fine = wide.profile.is_none() && crate::stroke::fine(view, f.px);
        let line = uncached_outline(&pieces.line, wide, width, f.px * 0.25, fine);
        let pixels = |path: &BezPath| PathData::from_bezpath(&(view * &*self.banded(path)));
        let line = pixels(&line);
        // A path can end closed and still have an arrowhead on an open subpath.
        let body = if pieces.heads.is_empty() {
            line
        } else {
            let parts: Vec<_> = std::iter::once(line).chain(pieces.heads.iter().map(|head| pixels(&head.outline))).collect();
            let refs: Vec<_> = parts.iter().map(|part| (part, FillRule::NonZero)).collect();
            try_unite_all(&refs).ok()?
        };
        let area = pixels(bp);
        let op = if wide.align == StrokeAlign::Inside { BoolOp::Intersect } else { BoolOp::Difference };
        let region = try_boolean(&body, FillRule::NonZero, &area, rule, op, DEFAULT_PRECISION).ok()?;
        let region = view.inverse() * region.to_bezpath();
        region.is_finite().then_some(region)
    }

    /// Keep the existing exact-tolerance outline of an ordinary stroke on a live-effect path.
    /// More involved strokes continue through their existing drawing paths.
    fn effect_stroke_outline(
        &mut self,
        geometry: &Arc<BezPath>,
        line: &BezPath,
        st: &StrokeLayer,
        width: f64,
        tolerance: f64,
        fine: bool,
    ) -> Option<Arc<BezPath>> {
        if !matches!(st.paint, vectorcraft_color::Paint::Solid { .. })
            || st.dash.is_some()
            || st.profile.is_some()
            || st.brush.is_some()
            || st.start_arrow.is_some()
            || st.end_arrow.is_some()
        {
            return None;
        }
        let key = EffectStrokeKey {
            geometry: Arc::as_ptr(geometry) as usize,
            width: width.to_bits(),
            tolerance: tolerance.to_bits(),
            cap: st.cap,
            join: st.join,
            miter: st.miter_limit.to_bits(),
            fine,
            trim: effects::stroke::trim_key(),
        };
        if let Some((_, outline)) = self.effect_strokes.get_if(&key, self.stamp, |(held, _)| std::ptr::eq(held.as_ptr(), Arc::as_ptr(geometry))) {
            return Some(outline.clone());
        }
        #[cfg(test)]
        UNCACHED_DRAW_STROKES.with(|n| n.set(n.get() + 1));
        let outline = Arc::new(uncached_outline(line, st, width, tolerance, fine));
        let entry = (Arc::downgrade(geometry), outline.clone());
        let bytes = lru::path_bytes(&outline) + std::mem::size_of_val(&key) + std::mem::size_of_val(&entry) + std::mem::size_of::<BezPath>();
        self.effect_strokes.insert(key, entry, bytes, self.stamp);
        Some(outline)
    }

    /// Draw a contour stroke, using its first stop when the contour outline fails.
    fn draw_contour_stroke(
        &mut self,
        ctx: &mut RenderContext,
        f: &Frame,
        (xf, bp, rule): (Affine, &BezPath, FillRule),
        st: &StrokeLayer,
        (chars, bounds): (Option<(&Arc<TextGeom>, usize)>, Rect),
        made: bool,
    ) -> bool {
        let vectorcraft_color::Paint::Gradient(g) = &st.paint else { return false };
        if g.contour().is_none() {
            return false;
        }
        let opacity = st.opacity * self.alpha;
        if opacity <= 0.0 || g.has_only_transparent_stops() {
            return true;
        }
        let Ok(region) = effects::stroke::contour_region(&craft_geom::PathData::from_bezpath(bp), rule, st, self.least_width(st, f, xf)) else {
            if let Some(stop) = g.gradient.stops.first() {
                let mut fallback = st.clone();
                fallback.paint = vectorcraft_color::Paint::Solid { color: stop.color, swatch: stop.swatch.clone(), tint: stop.tint };
                fallback.opacity *= stop.opacity;
                self.stats.add_contours(crate::contour::ContourCounts::FALLBACK);
                self.draw_stroke_with_geometry(ctx, f, xf, bp, rule, &fallback, chars, bounds, None, made);
            }
            return true;
        };
        let region = region.to_bezpath();
        let layered = opacity < 1.0 || st.blend != vectorcraft_color::BlendMode::Normal;
        if layered {
            ctx.set_transform(Affine::IDENTITY);
            ctx.push_layer(None, Some(blend_mode(st.blend)), Some(opacity), None, None);
        }
        ctx.set_transform(f.view * xf);
        self.draw_contour(ctx, f, g, &region, FillRule::NonZero, (false, made, false));
        if layered {
            ctx.pop_layer();
        }
        true
    }

    /// Paint the gradient `g` along or across stroke `st` of path `bp`, trimmed by `clip`.
    /// Cache slices of the current object and reuse them when it moves ([`Self::moved_slices`]).
    #[allow(clippy::too_many_arguments)]
    fn fill_path_gradient(
        &mut self,
        ctx: &mut RenderContext,
        f: &Frame,
        bp: &BezPath,
        rule: FillRule,
        st: &StrokeLayer,
        chars: Option<(&Arc<TextGeom>, usize)>,
        clip: GradientClip<'_>,
        g: &vectorcraft_color::Gradient,
        made: bool,
    ) {
        let level = (f.px * 0.25).log2().floor() as i32;
        // The cache keys include a hash of the mixed stops and of how they are cut, because the
        // frame and swatch kinds can change the colors of the slices.
        let mixed = f.spot_mixes(g);
        let in_inks = mixed.is_some() && f.ink.is_plane();
        // Runs written along the curves of Smooth midpoints keep the amounts of ink on a plane.
        let keeps_inks = f.ink.is_plane() && g.is_spread() && !g.painted_midpoints().is_straight() && g.has_ink_colors();
        let on_screen = matches!(f.ink.base(), Ink::Display | Ink::RichBlack) && f.opts.proof.is_none();
        let own = u64::from(keeps_inks) + 2 * u64::from(on_screen);
        let mixes = mixed.as_ref().map_or(own, |g| stops_key(g, in_inks).wrapping_add(own));
        let make = || -> Slices {
            #[cfg(test)]
            SLICES_MADE.with(|n| n.set(n.get() + 1));
            let tol = 2f64.powi(level);
            // Reach a pixel past the stroke, so its antialiased edge has colour under it.
            let slices = effects::stroke::gradient_slices(bp, rule, st, tol, f.px + tol, f.px);
            let run = mixed.as_ref().unwrap_or(g);
            let mut unrolled =
                if in_inks || keeps_inks { run.unrolled_within(vectorcraft_color::gradient::MAX_SPREAD_STOPS) } else { run.unrolled() };
            // On screen no slice needs its inks, so the curve between two swatches stays.
            if on_screen && unrolled.straightens(run) {
                unrolled = std::borrow::Cow::Owned(run.without_links().unrolled().into_owned());
            }
            Arc::new(
                slices
                    .into_iter()
                    .map(|s| {
                        let b = s.shape.bounding_box();
                        let paint = if in_inks { s.paint_in_inks(&unrolled) } else { s.paint(&unrolled) };
                        (s.shape, paint, b)
                    })
                    .collect(),
            )
        };
        let (slices, by) = match self.cur.clone().filter(|n| owns_stroke(n, st)) {
            Some(node) => {
                let key = (self.stroke_owner(Arc::as_ptr(&node) as usize), st as *const StrokeLayer as usize, level, mixes);
                match self.stroke_slices.get_mut(&key) {
                    Some(e) if Arc::ptr_eq(&e.node, &node) => {
                        e.stamp = self.stamp;
                        (e.slices.clone(), e.by)
                    }
                    _ => {
                        // Under its object's id, the stroke's place and the tolerance level, the key
                        // of the stroke's latest slices is kept, except for art made again in every
                        // frame.
                        let place = node.appearance.items.iter().position(|i| matches!(i, AppearanceItem::Stroke(s) if std::ptr::eq(s, st)));
                        let moved = place.filter(|_| !self.made_again).map(|place| (node.id.0, place, level, mixes));
                        let kept = moved.and_then(|mk| self.moved_slices(mk, &node, st, rule, bp));
                        let (made, slices, by, own) = match kept {
                            Some((made, slices, by)) => (made, slices, by, true),
                            None => {
                                let own = moved.is_some() && self.own_path(&node, bp);
                                (node.clone(), make(), kurbo::Vec2::ZERO, own)
                            }
                        };
                        self.stroke_slices.insert(key, SliceEntry { node, made, slices: slices.clone(), by, rule, own, stamp: self.stamp });
                        if let Some(mk) = moved {
                            self.moved_slices.insert(mk, key);
                        }
                        (slices, by)
                    }
                }
            }
            None => (make(), kurbo::Vec2::ZERO),
        };
        match clip {
            GradientClip::Aligned(region) => {
                self.fill_gradient_clip(ctx, f, (region, Outline::Fill(FillRule::NonZero)), (&slices, by), made);
            }
            GradientClip::Stroke { pieces, width, fine } => {
                let line = self
                    .cached_stroke(f, chars, bp, &pieces.line, st, width, fine)
                    .unwrap_or_else(|| Arc::new(uncached_outline(&pieces.line, st, width, f.px * 0.25, fine)));
                let stroke = Outline::Stroke { half: shows_half(st, effects::stroke::is_closed(bp)) };
                let heads = pieces.heads.iter().map(|h| (&h.outline, Outline::Fill(FillRule::NonZero)));
                for (clip, outline) in std::iter::once((&*line, stroke)).chain(heads) {
                    let clip = self.banded(clip);
                    self.fill_gradient_clip(ctx, f, (&clip, outline), (&slices, by), made);
                }
            }
        }
    }

    /// Paint overlapping gradient slices through one outline, replacing earlier slices where they meet.
    fn fill_gradient_clip(
        &mut self,
        ctx: &mut RenderContext,
        f: &Frame,
        (clip, outline): (&BezPath, Outline),
        (slices, by): (&Slices, kurbo::Vec2),
        made: bool,
    ) {
        let cb = clip.bounding_box();
        if clip.elements().is_empty() || !cb.is_finite() {
            return;
        }
        let taken = self.push_counted_clip(ctx, f, clip, outline, false, made);
        ctx.set_blend_mode(BlendMode::new(Mix::Normal, Compose::Copy));
        for (shape, paint, b) in slices.iter() {
            let b = *b + by;
            if !rects_overlap(b, cb) {
                continue;
            }
            if by == kurbo::Vec2::ZERO {
                if paint::set_paint(ctx, paint, b, f, self) {
                    self.fill_widened(ctx, f, self.banded(shape), FillRule::NonZero, made);
                }
            } else if paint::set_paint(ctx, &moved_paint(paint, by), b, f, self) {
                let mut shape = shape.clone();
                shape.apply_affine(Affine::translate(by));
                self.fill_widened(ctx, f, self.banded(&shape), FillRule::NonZero, made);
            }
        }
        ctx.set_blend_mode(BlendMode::default());
        self.pop_clipped_layer(ctx, taken);
    }

    /// The line part of a stroke (see [`effects::stroke::line_outline`]), cached across frames: a
    /// character stroke of run `chars.1` of kept glyph geometry `chars.0` in `char_strokes`, a
    /// stroke of `self.cur` in `strokes` (under [`Self::stroke_owner`] and the stroke layer). The
    /// tolerance (vello's 0.25 device px) is bucketed to powers of two, never coarser than needed,
    /// so zooming reuses outlines until the level changes. Other strokes aren't cached: for them
    /// this returns `None`. `line` is the line of `st` along `path` ([`effects::stroke::stroke_pieces`]).
    /// With `fine` ([`crate::stroke::fine`]) a wide stroke's long curves are drawn as lines
    /// ([`crate::stroke::wide`]); the keys keep the two kinds of outline apart.
    #[allow(clippy::too_many_arguments)]
    fn cached_stroke(
        &mut self,
        f: &Frame,
        chars: Option<(&Arc<TextGeom>, usize)>,
        path: &BezPath,
        line: &BezPath,
        st: &StrokeLayer,
        width: f64,
        fine: bool,
    ) -> Option<Arc<BezPath>> {
        let level = (f.px * 0.25).log2().floor() as i32;
        let tol = 2f64.powi(level);
        // The keys' last field: the tolerance level, and whether long curves are drawn as lines.
        let slot = level.saturating_mul(2).saturating_add(i32::from(fine));
        let refined = |outline: BezPath| if fine { crate::stroke::wide(outline, width, tol) } else { outline };
        let expand = || Arc::new(refined(crate::stroke::outline(line, st, width, tol)));
        if let Some((g, run)) = chars {
            let key = (self.stroke_owner(Arc::as_ptr(g) as usize), run, width.to_bits(), slot);
            if let Some((kept, outline)) = self.char_strokes.get(&key, self.stamp)
                && std::ptr::eq(kept.as_ptr(), Arc::as_ptr(g))
            {
                return Some(outline.clone());
            }
            let outline = expand();
            self.char_strokes.insert(key, (Arc::downgrade(g), outline.clone()), lru::path_bytes(&outline), self.stamp);
            return Some(outline);
        }
        let node = self.cur.clone().filter(|n| owns_stroke(n, st))?;
        let key = (self.stroke_owner(Arc::as_ptr(&node) as usize), st as *const StrokeLayer as usize, width.to_bits(), slot);
        let v = f.visible;
        let holds = |crop: Option<Rect>| crop.is_none_or(|r| r.x0 <= v.x0 && r.y0 <= v.y0 && r.x1 >= v.x1 && r.y1 >= v.y1);
        if let Some(e) = self.strokes.get_mut(&key)
            && Arc::ptr_eq(&e.node, &node)
            && holds(e.crop)
        {
            e.stamp = self.stamp;
            return Some(e.outline.clone());
        }
        // Under its object's id, the stroke's place and the outline's width and tolerance, the key
        // of the stroke's latest outline is kept, except for art made again in every frame.
        let place = node.appearance.items.iter().position(|i| matches!(i, AppearanceItem::Stroke(s) if std::ptr::eq(s, st)));
        let moved = place.filter(|_| !self.made_again).map(|place| (node.id.0, place, width.to_bits(), slot));
        let own = moved.is_some() && self.own_path(&node, path);
        if let Some(mk) = moved
            && let Some((outline, crop)) = self.moved_outline(mk, &node, st, line, v)
        {
            self.keep_stroke(key, StrokeEntry { node, outline: outline.clone(), stamp: self.stamp, crop, own }, moved);
            return Some(outline);
        }
        #[cfg(test)]
        STROKES_OUTLINED.with(|n| n.set(n.get() + 1));
        // A long stroke is outlined only in and around the view, with a margin of the view's
        // own size on each side. Width profiles keep their positions on the whole path.
        let region = v.inflate(v.width(), v.height());
        if crops()
            && line.elements().len() > CROP_ELEMENTS
            && st.dash.is_none()
            && width >= tol * 4.0
            && let Some(profile) = &st.profile
            && profile.points.iter().all(|(t, l, r)| t.is_finite() && l.is_finite() && r.is_finite())
        {
            let side = widest_profile_side(profile).max(1.0);
            let reach = crop_reach(st, width * side, f.px, tol);
            if let Some(outline) = effects::stroke::line_outline_profile_near(line, st, width, tol, region.inflate(reach, reach)) {
                let outline = Arc::new(outline);
                self.keep_stroke(key, StrokeEntry { node, outline: outline.clone(), stamp: self.stamp, crop: Some(region), own }, moved);
                return Some(outline);
            }
        }
        if crops()
            && line.elements().len() > CROP_ELEMENTS
            && st.dash.is_some()
            && st.profile.is_none()
            && let Some(outline) = crop_dashed(line, st, width, region, crop_reach(st, width, f.px, tol), tol)
        {
            let outline = Arc::new(refined(outline));
            self.keep_stroke(key, StrokeEntry { node, outline: outline.clone(), stamp: self.stamp, crop: Some(region), own }, moved);
            return Some(outline);
        }
        let cropped = (crops() && line.elements().len() > CROP_ELEMENTS && st.dash.is_none() && st.profile.is_none())
            .then(|| crop_line(line, region, crop_reach(st, width, f.px, tol), width))
            .flatten();
        let (outline, crop) = match cropped {
            Some(part) => (Arc::new(refined(crate::stroke::outline(&part, st, width, tol))), Some(region)),
            None => (expand(), None),
        };
        self.keep_stroke(key, StrokeEntry { node, outline: outline.clone(), stamp: self.stamp, crop, own }, moved);
        Some(outline)
    }

    /// Whether `path` is the path that `geom` keeps for `node` ([`Self::path_of`]), the path
    /// [`Node::stroke_path`] makes from its anchors.
    fn own_path(&self, node: &Arc<Node>, path: &BezPath) -> bool {
        self.geom
            .get(&(Arc::as_ptr(node) as usize))
            .is_some_and(|g| Arc::ptr_eq(&g.node, node) && g.path.as_deref().is_some_and(|p| std::ptr::eq(p, path)))
    }

    /// Keeps outline `e` in `strokes` under `key`, and lists `key` as the latest outline under
    /// `moved` ([`MovedKey`]).
    fn keep_stroke(&mut self, key: StrokeKey, e: StrokeEntry, moved: Option<MovedKey>) {
        self.strokes.insert(key, e);
        self.made_strokes += usize::from(self.made_again);
        if let Some(mk) = moved {
            self.moved_strokes.insert(mk, key);
        }
    }

    /// The outline of stroke `st` of `node` along `line`, made from the latest outline kept under
    /// `mk` ([`MovedKey`]) when that outline was made along a line of its object's own path, its
    /// object is `node` changed, its stroke differs from `st` in its paint at most, and its line is
    /// `line` moved (to within rounding): that outline moved by the same offset, with the region it
    /// was cropped to moved too. The anchors of the two objects are compared first
    /// ([`anchors_moved`]), and the earlier line is made again from its object and stroke only when
    /// they match. `None` when there is no such outline, or when its region does not hold the view
    /// `v`.
    fn moved_outline(&self, mk: MovedKey, node: &Node, st: &StrokeLayer, line: &BezPath, v: Rect) -> Option<(Arc<BezPath>, Option<Rect>)> {
        let e = self.strokes.get(self.moved_strokes.get(&mk)?)?;
        if !e.own || e.node.id != node.id {
            return None;
        }
        let Some(AppearanceItem::Stroke(old)) = e.node.appearance.items.get(mk.1) else {
            return None;
        };
        let unpainted = |s: &StrokeLayer| StrokeLayer { paint: vectorcraft_color::Paint::None, ..s.clone() };
        if !std::ptr::eq(old, st) && unpainted(old) != unpainted(st) {
            return None;
        }
        if !anchors_moved(&e.node, node) {
            return None;
        }
        let path = e.node.stroke_path()?;
        let by = offset_between(&effects::stroke::stroke_pieces(&path, old).line, line)?;
        let crop = e.crop.map(|r| r + by);
        if crop.is_some_and(|r| r.x0 > v.x0 || r.y0 > v.y0 || r.x1 < v.x1 || r.y1 < v.y1) {
            return None;
        }
        if by == kurbo::Vec2::ZERO {
            return Some((e.outline.clone(), crop));
        }
        let mut outline = (*e.outline).clone();
        outline.apply_affine(Affine::translate(by));
        Some((Arc::new(outline), crop))
    }

    /// The slices of stroke `st` of `node` along `bp` (filled with `rule`), made from the latest
    /// slices kept under `mk` ([`MovedSliceKey`]) when those were made along their object's own
    /// path, their object is `node` changed, its stroke there differs from `st` at most in where
    /// its gradient is placed, its fill rule is `rule`, and `bp` is its path moved (to within
    /// rounding): the node they were made from, those slices, and the offset from that node to
    /// `bp`, which the slices are drawn moved by. The anchors of the two objects are compared first
    /// ([`anchors_moved`]), and the earlier path is made again from its object only when they
    /// match. `None` when there are no such slices.
    fn moved_slices(
        &self,
        mk: MovedSliceKey,
        node: &Node,
        st: &StrokeLayer,
        rule: FillRule,
        bp: &BezPath,
    ) -> Option<(Arc<Node>, Slices, kurbo::Vec2)> {
        let e = self.stroke_slices.get(self.moved_slices.get(&mk)?)?;
        if !e.own || e.rule != rule || e.made.id != node.id {
            return None;
        }
        let Some(AppearanceItem::Stroke(old)) = e.made.appearance.items.get(mk.1) else {
            return None;
        };
        // The slices take only the gradient's stops and kind, not where it is placed, which a move
        // moves too.
        let unplaced = |s: &StrokeLayer| {
            let mut s = s.clone();
            if let vectorcraft_color::Paint::Gradient(g) = &mut s.paint {
                g.geom = None;
                g.angle = 0.0;
            }
            s
        };
        if !std::ptr::eq(old, st) && unplaced(old) != unplaced(st) {
            return None;
        }
        if !anchors_moved(&e.made, node) {
            return None;
        }
        let by = offset_between(&e.made.stroke_path()?, bp)?;
        Some((e.made.clone(), e.slices.clone(), by))
    }

    /// What the `strokes`, `char_strokes` and `stroke_slices` keys hold for a stroke owner at
    /// `address` (`self.cur` or kept glyph geometry): the address, or 0 while art made again in
    /// every frame is drawn ([`Self::made_again`]).
    fn stroke_owner(&self, address: usize) -> usize {
        if self.made_again { 0 } else { address }
    }
}

/// The stops of `g`, cut into slices as inks (`in_inks`) or in display colors, as a cache key.
fn stops_key(g: &vectorcraft_color::Gradient, in_inks: bool) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (in_inks, g.painted_midpoints()).hash(&mut h);
    for s in &g.stops {
        (s.offset.to_bits(), s.opacity.to_bits(), s.midpoint.to_bits(), s.color.key()).hash(&mut h);
    }
    h.finish()
}

/// The stroke lines with more path elements than this are outlined in and around the view only
/// ([`crop_line`]).
pub(crate) const CROP_ELEMENTS: usize = 1024;

/// The target flattening tolerance for guard-band clipping, in device pixels along the view's greatest stretch.
const CUT_TOLERANCE: f64 = 0.05;

/// The clipping tolerance in document units, based on the view's largest stretch.
pub(super) fn cut_tolerance(f: &Frame) -> f64 {
    view_cut_tolerance(f.view).unwrap_or(f.px * CUT_TOLERANCE)
}

/// The clipping tolerance in the units that `view` draws, `None` for a view without a finite stretch.
pub(crate) fn view_cut_tolerance(view: Affine) -> Option<f64> {
    let [a, b, c, d, _, _] = view.as_coeffs();
    // The largest singular value of the linear part.
    let stretch = ((a + d).hypot(b - c) + (a - d).hypot(b + c)) * 0.5;
    (stretch.is_finite() && stretch > 0.0).then_some(CUT_TOLERANCE / stretch)
}

/// The fill and stroke guard bands and their shared flattening tolerance in document units.
#[derive(Clone, Copy)]
struct CutBands {
    fill: Rect,
    stroke: Rect,
    tol: f64,
}

/// The paths used to paint a shape in regular and Outline views.
struct ShapePaths<'p> {
    /// The shape's whole path: its paint bounds, brushes and the strokes laid out along it.
    whole: &'p BezPath,
    /// The fill path cut to the band without stroke reach, computed on first use.
    fill: OnceCell<BezPath>,
    /// The stroke centerline cut to the band with stroke reach, computed on first use.
    line: OnceCell<BezPath>,
    /// The guard bands and their tolerance, for a shape cut to them.
    bands: Option<CutBands>,
}

impl<'p> ShapePaths<'p> {
    fn new(whole: &'p BezPath, bands: Option<CutBands>) -> Self {
        Self { whole, fill: OnceCell::new(), line: OnceCell::new(), bands }
    }

    fn fill(&self) -> &BezPath {
        match self.bands {
            Some(bands) => self.fill.get_or_init(|| guard::clip_fill(self.whole, bands.fill, bands.tol)),
            None => self.whole,
        }
    }

    fn line(&self) -> &BezPath {
        match self.bands {
            Some(bands) => self.line.get_or_init(|| guard::clip_stroke(self.whole, bands.stroke, bands.tol)),
            None => self.whole,
        }
    }
}

/// Does stroke `st` look the same drawn along a shape cut to the guard band as along the whole
/// shape, near the view? Not when it is laid out along the whole path: dashes, a width profile,
/// arrowheads at its ends, a gradient along or across it, or a contour gradient; nor when it is
/// aligned inside or outside, which depends on whether the whole path is closed.
fn draws_cut_line(st: &StrokeLayer) -> bool {
    let contour = matches!(&st.paint, vectorcraft_color::Paint::Gradient(g) if g.contour().is_some());
    st.align == StrokeAlign::Center
        && st.dash.is_none()
        && st.profile.is_none()
        && st.start_arrow.is_none()
        && st.end_arrow.is_none()
        && st.path_gradient().is_none()
        && !contour
}

/// Guard-band allowance for the visible strokes of `n`, in document units. Use the larger of
/// the stored width and the frame's minimum display width, then double it to account for stroke
/// alignment and allow for joins and caps ([`crop_reach`]).
fn stroke_reach(n: &Node, f: &Frame) -> f64 {
    n.appearance
        .items
        .iter()
        .filter_map(|i| match i {
            AppearanceItem::Stroke(st) if st.visible && !st.paint.is_none() && st.width > 0.0 => {
                let width = st.width.max(min_display_width(st, f.px, Affine::IDENTITY));
                Some(crop_reach(st, width * 2.0, 0.0, 0.0))
            }
            _ => None,
        })
        .fold(0.0, f64::max)
}

#[cfg(test)]
thread_local! {
    /// Whether long strokes are outlined near the view only on this thread ([`crop_line`]).
    pub(crate) static CROP_STROKES: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    /// How many stroke outlines of nodes [`Renderer::cached_stroke`] has made on this thread.
    pub(crate) static STROKES_OUTLINED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many stroke outlines the draw path made without using a kept outline.
    pub(crate) static UNCACHED_DRAW_STROKES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many sets of gradient stroke slices [`Renderer::fill_path_gradient`] has made on this
    /// thread.
    pub(crate) static SLICES_MADE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many shapes' control boxes [`Renderer::draw_shape`] has measured from their path on this
    /// thread.
    pub(crate) static CONTROL_BOXES_MEASURED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many shapes [`Renderer::draw_cut_shape`] and [`Renderer::outline_shape`] have cut to
    /// the guard band on this thread.
    pub(crate) static SHAPES_CUT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Paint `p` of a slice ([`Slices`]) moved by `by`: a gradient's start, end and focal point moved.
fn moved_paint(p: &vectorcraft_color::Paint, by: kurbo::Vec2) -> vectorcraft_color::Paint {
    let mut p = p.clone();
    if let vectorcraft_color::Paint::Gradient(g) = &mut p
        && let Some(geom) = &mut g.geom
    {
        geom.start += by;
        geom.end += by;
        if let Some(focal) = &mut geom.focal {
            *focal += by;
        }
    }
    p
}

/// The offset that moves path `was` onto path `now`, when `now` is `was` moved (each point within
/// the rounding that [`Offset::holds`] allows). `None` otherwise, and for an empty path.
pub(crate) fn offset_between(was: &BezPath, now: &BezPath) -> Option<kurbo::Vec2> {
    if !matches!(was.elements().first(), Some(kurbo::PathEl::MoveTo(_))) {
        return None;
    }
    let mut offset = Offset::new();
    (path_pairs(was, now, |a, b| offset.takes(a, b)) && path_pairs(was, now, |a, b| offset.holds(a, b))).then(|| offset.by())
}

/// Whether `was` and `now` have the same elements, and `f` holds for each pair of their points.
/// Stops at the first pair for which `f` does not hold.
fn path_pairs(was: &BezPath, now: &BezPath, mut f: impl FnMut(kurbo::Point, kurbo::Point) -> bool) -> bool {
    use kurbo::PathEl;
    let (was, now) = (was.elements(), now.elements());
    was.len() == now.len()
        && was.iter().zip(now).all(|pair| match pair {
            (PathEl::MoveTo(a), PathEl::MoveTo(b)) | (PathEl::LineTo(a), PathEl::LineTo(b)) => f(*a, *b),
            (PathEl::QuadTo(a0, a1), PathEl::QuadTo(b0, b1)) => f(*a0, *b0) && f(*a1, *b1),
            (PathEl::CurveTo(a0, a1, a2), PathEl::CurveTo(b0, b1, b2)) => f(*a0, *b0) && f(*a1, *b1) && f(*a2, *b2),
            (PathEl::ClosePath, PathEl::ClosePath) => true,
            _ => false,
        })
}

/// One offset between pairs of points. Pairs are read once with [`Offset::takes`], which measures
/// the offset on each axis at the pair with the smallest coordinates on that axis, and once more
/// with [`Offset::holds`], which checks every pair against that offset.
struct Offset {
    by: [f64; 2],
    size: [f64; 2],
}

impl Offset {
    fn new() -> Self {
        Self { by: [0.0; 2], size: [f64::INFINITY; 2] }
    }

    /// Whether `b` is `a` moved by the offset measured so far, on each axis within 3 units in the
    /// last place of the larger of the pair's coordinates and those of the pair the offset was
    /// measured at. A pair with smaller coordinates than any before it on an axis then measures the
    /// offset on that axis.
    fn takes(&mut self, a: kurbo::Point, b: kurbo::Point) -> bool {
        [(a.x, b.x), (a.y, b.y)].into_iter().zip(self.by.iter_mut().zip(&mut self.size)).all(|((a, b), (by, size))| {
            let at = a.abs().max(b.abs());
            if at.is_nan() || at >= *size {
                return (b - a - *by).abs() <= 3.0 * ulp(at);
            }
            let near = size.is_infinite() || (b - a - *by).abs() <= 3.0 * ulp(*size);
            (*by, *size) = (b - a, at);
            near && by.is_finite()
        })
    }

    /// Whether `b` is `a` moved by the offset, on each axis within 3 units in the last place of the
    /// larger of the pair's coordinates: the most that rounding `b`, the pair the offset was measured
    /// at (whose coordinates are no larger), and the two offsets can make together.
    fn holds(&self, a: kurbo::Point, b: kurbo::Point) -> bool {
        let near = |a: f64, b: f64, by: f64| (b - a - by).abs() <= 3.0 * ulp(a.abs().max(b.abs()));
        near(a.x, b.x, self.by[0]) && near(a.y, b.y, self.by[1])
    }

    fn by(&self) -> kurbo::Vec2 {
        kurbo::Vec2::new(self.by[0], self.by[1])
    }
}

/// The distance from `x`, which is 0 or more, to the next larger `f64`.
fn ulp(x: f64) -> f64 {
    f64::from_bits(x.to_bits() + 1) - x
}

/// Whether the anchors and handles of path `now` are those of path `was` moved by one offset,
/// measured as [`offset_between`] measures it, with the same subpaths, anchor counts and closed
/// subpaths. It reads the anchors without making either path ([`Node::stroke_path`]), and stops at
/// the first anchor that differs. `false` for objects other than paths.
pub(crate) fn anchors_moved(was: &Node, now: &Node) -> bool {
    let (vectorcraft_doc::NodeKind::Path { path: was, .. }, vectorcraft_doc::NodeKind::Path { path: now, .. }) = (&was.kind, &now.kind) else {
        return false;
    };
    let mut offset = Offset::new();
    anchor_pairs(was, now, |a, b| offset.takes(a, b)) && anchor_pairs(was, now, |a, b| offset.holds(a, b))
}

/// Whether `was` and `now` have the same subpaths, anchor counts and closed subpaths, and `f` holds
/// for each pair of their anchors and handles. Stops at the first pair for which `f` does not hold.
fn anchor_pairs(was: &craft_geom::PathData, now: &craft_geom::PathData, mut f: impl FnMut(kurbo::Point, kurbo::Point) -> bool) -> bool {
    was.subpaths.len() == now.subpaths.len()
        && was.subpaths.iter().zip(&now.subpaths).all(|(a, b)| {
            a.closed == b.closed
                && a.anchors.len() == b.anchors.len()
                && a.anchors.iter().zip(&b.anchors).all(|(a, b)| f(a.p, b.p) && f(a.h_in, b.h_in) && f(a.h_out, b.h_out))
        })
}

fn crops() -> bool {
    #[cfg(test)]
    return CROP_STROKES.with(std::cell::Cell::get);
    #[cfg(not(test))]
    true
}

/// Is stroke `st` of a path drawn on both sides of it and then cut to one? `closed`: the path ends closed.
fn shows_half(st: &StrokeLayer, closed: bool) -> bool {
    closed && matches!(st.align, StrokeAlign::Inside | StrokeAlign::Outside)
}

/// Keep the widest part of a stroke visible at small scales, including width profiles.
pub(crate) fn min_display_width(st: &StrokeLayer, px: f64, xf: Affine) -> f64 {
    let widest = st.profile.as_ref().map_or(1.0, |p| p.widest().max(1e-3));
    px * 0.5 / xf.determinant().abs().sqrt().max(1e-9) / widest
}

/// Return the largest multiplier on either side of a profile, or one for an empty profile.
fn widest_profile_side(profile: &vectorcraft_doc::WidthProfile) -> f64 {
    profile.points.iter().flat_map(|&(_, l, r)| [l, r]).reduce(f64::max).unwrap_or(1.0).max(0.0)
}

/// How far stroke `st` can paint from its path at the width it draws with ([`min_display_width`]).
pub(crate) fn stroke_probe_reach(st: &StrokeLayer, px: f64, xf: Affine) -> f64 {
    StrokeLayer { width: st.width.max(min_display_width(st, px, xf)), ..st.clone() }.reach()
}

/// The area (document space) that stroke `st` can paint on the path `bp`, which `xf` places.
fn stroke_area(f: &Frame, xf: Affine, bp: &BezPath, st: &StrokeLayer) -> Rect {
    let reach = stroke_probe_reach(st, f.px, xf);
    xf.transform_rect_bbox(bp.bounding_box().inflate(reach, reach))
}

/// The outline of the line `line` of stroke `st` at `width` and tolerance `tol`, for a stroke that
/// [`Renderer::cached_stroke`] does not keep; with `fine`, its long curves drawn as lines
/// ([`crate::stroke::wide`]).
pub(crate) fn uncached_outline(line: &BezPath, st: &StrokeLayer, width: f64, tol: f64, fine: bool) -> BezPath {
    let outline = crate::stroke::outline(line, st, width, tol);
    if fine { crate::stroke::wide(outline, width, tol) } else { outline }
}

/// How far stroke `st` at `width` can paint from its path, at a join or a cap, with two output
/// pixels (`px`) and the outline's tolerance `tol` added.
pub(crate) fn crop_reach(st: &StrokeLayer, width: f64, px: f64, tol: f64) -> f64 {
    let corner = if st.join == vectorcraft_doc::LineJoin::Miter { st.miter_limit.max(std::f64::consts::SQRT_2) } else { std::f64::consts::SQRT_2 };
    width / 2.0 * corner + 2.0 * px + tol
}

/// Whether the box of segment `s`'s control points meets `near`. A coordinate that is not a number
/// counts as near.
fn is_near(s: &kurbo::PathSeg, near: Rect) -> bool {
    use kurbo::PathSeg;
    let pts: &[kurbo::Point] = match s {
        PathSeg::Line(l) => &[l.p0, l.p1],
        PathSeg::Quad(q) => &[q.p0, q.p1, q.p2],
        PathSeg::Cubic(c) => &[c.p0, c.p1, c.p2, c.p3],
    };
    !(pts.iter().all(|p| p.x < near.x0)
        || pts.iter().all(|p| p.x > near.x1)
        || pts.iter().all(|p| p.y < near.y0)
        || pts.iter().all(|p| p.y > near.y1))
}

/// The outline of the line `line` of dashed stroke `st` (without a width profile) at `width`,
/// flattened to `tol`, made from the segments within `reach` of `region` only, for drawing in
/// `region`. The dashes and dots on those segments sit where the whole line puts them
/// ([`effects::stroke::dash_kept`]); a pattern that draws the stroke solid is outlined as a solid
/// line along [`crop_line`]. `None` when every segment is kept.
fn crop_dashed(line: &BezPath, st: &StrokeLayer, width: f64, region: Rect, reach: f64, tol: f64) -> Option<BezPath> {
    let near = region.inflate(reach, reach);
    if kurbo::segments(line.elements().iter().copied()).all(|s| is_near(&s, near)) {
        return None;
    }
    if let Some(outline) = effects::stroke::dashed_line_outline_kept(line, st, width, tol, &|s| is_near(s, near)) {
        return Some(outline);
    }
    let solid = StrokeLayer { dash: None, ..st.clone() };
    crop_line(line, region, reach, width).map(|part| effects::stroke::line_outline(&part, &solid, width, tol))
}

/// The stroke line `line` without the segments whose control points' box lies more than `reach`
/// from `region`, for outlining a stroke of `width` that is drawn only in `region`. A subpath that
/// loses some of its segments is replaced by its runs of kept segments, each an open subpath; a
/// closed one is walked from a removed segment, so that a run passes through the point where it
/// starts and ends. A closed subpath that a stroke of `width` can cross over (`width` at least the
/// smaller side of its bounds) keeps all its segments, and so does a subpath with no segments.
/// `None` when every segment is kept.
pub(crate) fn crop_line(line: &BezPath, region: Rect, reach: f64, width: f64) -> Option<BezPath> {
    use kurbo::{PathEl, PathSeg};
    let near = region.inflate(reach, reach);
    let keep = |s: &PathSeg| is_near(s, near);
    let els = line.elements();
    let mut starts: Vec<usize> = els.iter().enumerate().filter(|(_, e)| matches!(e, PathEl::MoveTo(_))).map(|(i, _)| i).collect();
    if starts.first() != Some(&0) {
        starts.insert(0, 0);
    }
    let mut out = BezPath::new();
    let mut cut = false;
    for (k, &start) in starts.iter().enumerate() {
        let Some(sub) = els.get(start..starts.get(k + 1).copied().unwrap_or(els.len())) else { continue };
        let segs = || kurbo::segments(sub.iter().copied());
        let (total, kept) = segs().fold((0, 0), |(t, n), s| (t + 1, n + usize::from(keep(&s))));
        let closed = sub.iter().any(|e| matches!(e, PathEl::ClosePath));
        let crosses = || {
            let b = BezPath::from_vec(sub.to_vec()).bounding_box();
            width >= b.width().min(b.height())
        };
        if kept == total || closed && crosses() {
            out.extend(sub.iter().copied());
            continue;
        }
        cut = true;
        let first = if closed { segs().position(|s| !keep(&s)).map_or(0, |i| i + 1) } else { 0 };
        let mut open = false;
        for s in segs().skip(first).chain(segs().take(first)) {
            if !keep(&s) {
                open = false;
                continue;
            }
            if !open {
                out.move_to(match s {
                    PathSeg::Line(l) => l.p0,
                    PathSeg::Quad(q) => q.p0,
                    PathSeg::Cubic(c) => c.p0,
                });
                open = true;
            }
            match s {
                PathSeg::Line(l) => out.line_to(l.p1),
                PathSeg::Quad(q) => out.quad_to(q.p1, q.p2),
                PathSeg::Cubic(c) => out.curve_to(c.p1, c.p2, c.p3),
            }
        }
    }
    cut.then_some(out)
}

#[cfg(test)]
mod effect_stroke_tests {
    use super::*;
    use craft_geom::{Point, shapes};
    use serde_json::json;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Document, Effect};

    /// A thin stroke's reach covers the miter of the width it draws with.
    #[test]
    fn stroke_probe_reach_covers_the_widened_miter() {
        let st = StrokeLayer {
            join: vectorcraft_doc::LineJoin::Miter,
            miter_limit: 10.0,
            align: StrokeAlign::Outside,
            ..StrokeLayer::new(Paint::None, 0.01)
        };
        let width = min_display_width(&st, 2.0, Affine::IDENTITY);
        assert!(stroke_probe_reach(&st, 2.0, Affine::IDENTITY) >= width * st.miter_limit);
    }

    #[test]
    fn roughened_stroke_keeps_its_outline_in_warm_frames() {
        let mut doc = Document::new(200.0, 200.0);
        let id = doc.alloc_id();
        let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0);
        appearance.effects.push(Effect { id: "distort.roughen".into(), params: json!({"size": 5, "relative": true}), visible: true });
        let node = Node::path(id, shapes::star(Point::new(100.0, 100.0), 40.0, 20.0, 5, 0.0), appearance);
        doc.insert(Some(doc.layers[0].id), 0, node).unwrap();

        let opts = crate::RenderOptions::default();
        let before = UNCACHED_DRAW_STROKES.with(std::cell::Cell::get);
        let mut renderer = Renderer::new();
        let view = Affine::scale(1.6);
        let first = renderer.render(&doc, 320, 320, view, &opts);
        assert!(first.pixels.as_chunks::<4>().0.iter().any(|rgba| rgba[3] != 0), "the stroke is painted");
        let after_first = UNCACHED_DRAW_STROKES.with(std::cell::Cell::get);
        assert!(after_first > before, "cold render outlines the effected path");
        let second = renderer.render(&doc, 320, 320, view, &opts);
        assert_eq!(second.pixels, first.pixels);
        assert_eq!(UNCACHED_DRAW_STROKES.with(std::cell::Cell::get), after_first, "unchanged effected stroke is not outlined again");
        assert_eq!(renderer.effect_strokes.len(), 1);

        let mut uncached = Renderer::new();
        uncached.effect_strokes = crate::lru::FrameCache::new(0, 0);
        assert_eq!(uncached.render(&doc, 320, 320, view, &opts).pixels, first.pixels, "cold exact outline is unchanged");
        assert!(uncached.effect_strokes.is_empty());
        let panned = Affine::translate((12.0, 5.0)) * view;
        let before_pan = UNCACHED_DRAW_STROKES.with(std::cell::Cell::get);
        let pan_pixels = renderer.render(&doc, 320, 320, panned, &opts).pixels;
        assert_eq!(UNCACHED_DRAW_STROKES.with(std::cell::Cell::get), before_pan, "panning reuses the exact stroke outline");
        assert_eq!(pan_pixels, uncached.render(&doc, 320, 320, panned, &opts).pixels);

        let zoomed = Affine::scale(1.9);
        let zoom_pixels = renderer.render(&doc, 320, 320, zoomed, &opts).pixels;
        assert_eq!(zoom_pixels, uncached.render(&doc, 320, 320, zoomed, &opts).pixels, "new scale keeps exact tolerance");
        doc.node_mut(id).unwrap().appearance.stroke_mut().unwrap().width = 6.0;
        doc.node_mut(id).unwrap().appearance.effects[0].params = json!({"size": 10, "relative": true});
        let edited = renderer.render(&doc, 320, 320, view, &opts);
        assert_ne!(edited.pixels, first.pixels);
        assert_eq!(edited.pixels, uncached.render(&doc, 320, 320, view, &opts).pixels, "edits replace old outlines");
        effects::stroke::with_trim_inner_lobes(true, || {
            assert_eq!(renderer.render(&doc, 320, 320, view, &opts).pixels, uncached.render(&doc, 320, 320, view, &opts).pixels);
        });
        // Restore the unscoped trim setting before checking eviction: changing it clears the cache.
        renderer.render(&doc, 320, 320, view, &opts);
        assert!(!renderer.effect_strokes.is_empty());
        assert!(renderer.effect_strokes.bytes() <= lru::EFFECT_STROKE_BUDGET);
        let empty = Document::new(200.0, 200.0);
        for _ in 0..5 {
            renderer.render(&empty, 320, 320, view, &opts);
        }
        assert!(renderer.effect_strokes.is_empty(), "unused outlines are swept");
    }
}
