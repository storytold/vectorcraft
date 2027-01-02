//! Transparency groups: groups with opacity or a blend mode, clip groups, opacity masks, the page
//! group. Most are vello layers, which are isolated (their content starts from transparency). A
//! non-isolated group whose content blends is drawn offscreen over a copy of its backdrop, so its
//! children blend with the art below it, then mixed back in (backdrop-copy compositing).

use std::sync::{Arc, OnceLock};

use craft_geom::kurbo::Shape as _;
use craft_geom::{Affine, BezPath, FillRule, Rect};
use vectorcraft_color::{BlendMode as Blend, Paint};
use vectorcraft_doc::{AppearanceItem, Knockout, Node, NodeKind, Shared, SymbolBoxes};
use vello_cpu::peniko::{self, BlendMode, Compose, Mix};
use vello_cpu::{Pixmap, RenderContext};

use crate::geometry::FillEdge;
use crate::{AntiAlias, Frame, RasterizeBand, Renderer, blend_mode, fill_rule};

/// How a group composites onto what is below it.
pub(crate) struct Composite<'a> {
    /// Clipping path (document space).
    pub clip: Option<(&'a BezPath, FillRule)>,
    pub blend: Blend,
    /// Whether this group can contain editor marks whose visibility is being probed.
    pub editor_marks: bool,
    pub opacity: f32,
    /// A value for each pixel (row-major) of the region `bounds` covers ([`area`]). A masked group is
    /// drawn offscreen over that region only.
    pub mask: Option<Mask>,
    /// The content starts from transparency instead of from the art below.
    pub isolated: bool,
    /// Blending inside reaches the group's backdrop ([`Node::blends_through`]).
    pub blends: bool,
    /// The blend mode, in place of `blend`, of a group that is drawn as a layer, where blending inside
    /// it does not reach its backdrop.
    pub layer_blend: Option<Blend>,
    /// Area the content covers (document space); `None` = anywhere.
    pub bounds: Option<Rect>,
}

impl Default for Composite<'_> {
    fn default() -> Self {
        Self {
            clip: None,
            editor_marks: false,
            blend: Blend::Normal,
            opacity: 1.0,
            mask: None,
            isolated: false,
            blends: false,
            layer_blend: None,
            bounds: None,
        }
    }
}

/// What a group's [`Composite::mask`] does to each pixel the group draws.
pub(crate) enum Mask {
    /// Opacity mask: scale the pixel by this coverage.
    Scale(Vec<u8>),
    /// Give the pixel this alpha where the group draws ([`with_alpha`]); `None` keeps its own. Only
    /// for a group with a blend mode of its own ([`Renderer::group_probe`]).
    Alpha { alpha: Vec<Option<u8>>, raise: bool },
}

/// Group content drawn into a context. A non-isolated blending group draws over a copy of the
/// backdrop, then draws alone for its shape. An open layer can draw again after a partial draw.
/// The callback must leave its captures usable for the next call.
pub(crate) type Content<'d> = dyn FnMut(&mut Renderer, &mut RenderContext, &Frame) + 'd;

/// A clip path pushed on a context.
#[derive(Clone)]
pub(crate) struct ClipPath {
    path: BezPath,
    rule: FillRule,
    transform: Affine,
    /// Whether the clip path covers all or nothing of every pixel, as it does in a frame without anti-aliasing.
    hard_edges: bool,
    /// The edge of `path`, measured when a layer first asks where it runs.
    edge: OnceLock<FillEdge>,
}

impl ClipPath {
    pub(crate) fn new(path: BezPath, rule: FillRule, transform: Affine, anti_alias: AntiAlias) -> Self {
        Self { path, rule, transform, hard_edges: anti_alias == AntiAlias::None, edge: OnceLock::new() }
    }

    /// Can an edge of the clip path lie in `pixels` of its context?
    fn edge_may_meet(&self, pixels: Rect) -> bool {
        let edge = self.edge.get_or_init(|| FillEdge::new(&self.path));
        edge.may_meet(&self.path, self.transform.inverse().transform_rect_bbox(pixels))
    }
}

/// The clip paths that [`Renderer::push_clipped_layer`] or [`Renderer::push_blur_layer`] takes off its context.
/// [`Renderer::pop_clipped_layer`] pushes them again.
#[must_use]
pub(crate) struct TakenClips(Vec<ClipPath>);

/// A pixel region of a context: origin and size.
#[derive(Clone, Copy)]
pub(crate) struct Region {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
}

/// Groups drawn twice ([`Renderer::group_offscreen`]: blending with their backdrop, and
/// [`Renderer::group_probe`]: alone in both probe values) that may be nested in each other before
/// deeper ones are drawn once: isolated, or in Normal mode in a probe.
const MAX_TWICE_DRAWN: u32 = 4;

/// Knockout elements drawn once per pass ([`Renderer::draw_knockout`]) that may be nested in each
/// other before deeper ones are drawn once in all ([`Renderer::knockout_once`]).
pub(crate) const MAX_KNOCKOUT_PASSES: u32 = 4;

impl Renderer {
    /// Draw a group's content with `draw` and composite it as `c` says. Blending content is drawn
    /// offscreen: over a copy of the backdrop when the group isn't isolated (possible only with
    /// no layer open around it, else it is drawn isolated), from transparency when it is (so
    /// non-isolated groups inside can copy their backdrop).
    pub(crate) fn group(&mut self, ctx: &mut RenderContext, f: &Frame, mut c: Composite, draw: &mut Content) {
        let frame = f.blended(c.blend);
        if f.editor_probe.is_some() && !f.neutral_editor_marks && c.editor_marks && c.blend != Blend::Normal {
            // Marks draw up to 1.5 hairlines wide, centered on their paths, which a supersampled
            // frame makes several pixels.
            let pad = self.hairline * f.px;
            c.bounds = c.bounds.map(|b| b.inflate(pad, pad));
            if c.mask.is_none()
                && self.twice_drawn < MAX_TWICE_DRAWN
                && let Some(r) = region(ctx, f, c.bounds)
                && self.offscreen_fits(ctx, r, PROBE_PIXMAPS)
            {
                return self.group_probe(ctx, &frame, c, r, draw);
            }
            // Past the limits the marks still show, over the group's own art in Normal mode.
            c.blend = Blend::Normal;
        }
        let outer = f;
        let f = &frame;
        if c.blends
            && !c.isolated
            && c.opacity >= 1.0
            && c.blend == Blend::Normal
            && c.mask.is_none()
            && let Some((path, rule)) = c.clip
        {
            // A plain clip clips each drawing instead of compositing a layer: blending inside
            // reaches the art below directly.
            ctx.set_transform(f.view);
            ctx.set_fill_rule(fill_rule(rule));
            ctx.push_clip_path(path);
            self.clip_paths.push(ClipPath::new(path.clone(), rule, f.view, f.opts.anti_alias));
            draw(self, ctx, f);
            self.clip_paths.pop();
            ctx.pop_clip_path();
            return;
        }
        if c.blends && (c.isolated || self.nested == 0) {
            let Some(r) = region(ctx, f, c.bounds) else { return };
            // Past the budget for offscreen pixels, the group is drawn as a layer (isolated).
            // A masked group is drawn offscreen whatever the budget: its mask scales its pixels.
            if c.mask.is_some() || self.offscreen_fits(ctx, r, group_pixmaps(c.isolated, c.blend)) {
                return self.group_offscreen(ctx, f, c, r, draw);
            }
            // A band's crop can change whether the group fits and blends with its backdrop.
            if matches!(self.rasterize_band, Some(RasterizeBand::Drawing)) && !self.rasterize_band_fixed_grid {
                self.rasterize_band = Some(RasterizeBand::WorkDenied);
            }
            self.stats.view_sized += 1;
        }
        if c.mask.is_some() {
            // Its backdrop out of reach (or not needed), a masked group starts from transparency.
            let Some(r) = region(ctx, f, c.bounds) else { return };
            return self.group_offscreen(ctx, f, Composite { isolated: true, ..c }, r, draw);
        }
        ctx.set_transform(f.view);
        let taken = self.push_clipped_layer(ctx, c.clip, blend_mode(c.layer_blend.unwrap_or(c.blend)), c.opacity);
        self.nested += 1;
        // The layer starts from transparency: no backdrop for the content.
        let backdrop = self.backdrop.take();
        let layer_frame = c.layer_blend.map_or(*f, |mode| outer.blended(mode));
        self.layer_content(ctx, &layer_frame, draw);
        self.backdrop = backdrop;
        self.nested -= 1;
        self.pop_clipped_layer(ctx, taken);
    }

    /// [`Self::group`] of the art that a clipping path clips. With `knockout`, the art is the
    /// elements of a knockout group, and with `over_frame` they lie over the frame the clipping path
    /// has painted. The clip cuts their finished drawing once, so no element shows through from under
    /// another at the edge of the clip. Elements that blend with the frame or with the backdrop of
    /// their group are drawn offscreen inside the bounds of the clip, over a copy of what `ctx` holds
    /// there, so they replace each other and blend with what is below them. With neither below them,
    /// or with a layer open around them, which can't be copied, they are drawn in a layer of their
    /// own, which also keeps their knockout shapes from erasing the frame.
    ///
    /// This drawing happens regardless of the budget. Its pixels, like those of
    /// [`Self::knockout_over`], aren't charged to the groups in the art. The clip's own group is
    /// drawn offscreen and charged for a region that contains the clip's region, so this drawing
    /// adds at most two pixmaps of the clip's region for each such charged group.
    pub(crate) fn clipped_group(
        &mut self,
        ctx: &mut RenderContext,
        f: &Frame,
        c: Composite,
        (knockout, over_frame): (bool, bool),
        draw: &mut Content,
    ) {
        if !knockout || !c.blends {
            return self.group(ctx, f, c, draw);
        }
        if self.nested > 0 || !over_frame && self.backdrop.is_none() {
            return self.group(ctx, f, Composite { blends: false, ..c }, draw);
        }
        let Some(r) = region(ctx, f, c.bounds) else { return };
        let offscreen_live = self.offscreen_live;
        self.group_offscreen(ctx, f, c, r, &mut |s, cx, fr| {
            let charged = s.offscreen_live;
            s.offscreen_live = offscreen_live;
            draw(s, cx, fr);
            s.offscreen_live = charged;
        });
    }

    /// Draw a fill with paint `paint` over `area` (document space) with `draw`, and composite it
    /// with `opacity` and `blend`.
    pub(crate) fn paint_layer(
        &mut self,
        ctx: &mut RenderContext,
        f: &Frame,
        paint: &Paint,
        (opacity, blend): (f32, Blend),
        area: impl FnOnce() -> Rect,
        draw: &mut Content,
    ) {
        if f.probes_paint(paint, blend) {
            return self.paint_probe(ctx, f, (opacity, blend), area(), draw);
        }
        let layered = opacity < 1.0 || blend != Blend::Normal;
        if layered {
            ctx.set_transform(Affine::IDENTITY);
            ctx.push_layer(None, Some(blend_mode(blend)), Some(opacity), None, None);
        }
        draw(self, ctx, &f.paint_frame(paint, blend));
        if layered {
            ctx.pop_layer();
        }
    }

    /// Draw a fill or stroke whose pattern can hold editor marks ([`Frame::probes_paint`]) in an
    /// editor visibility probe, as a group with those marks ([`Self::group_probe`]). `draw` paints
    /// it over `area` (document space) at full opacity in Normal mode.
    pub(crate) fn paint_probe(&mut self, ctx: &mut RenderContext, f: &Frame, (opacity, blend): (f32, Blend), area: Rect, draw: &mut Content) {
        let c = Composite { blend, editor_marks: true, opacity, isolated: true, bounds: Some(area), ..Default::default() };
        self.group(ctx, f, c, draw);
    }

    /// Whether an offscreen drawing over region `r` that keeps `pixmaps` pixmaps of it alive keeps
    /// the offscreen pixels alive within what the frame `ctx` allows (the frame's own context when
    /// none is alive).
    fn offscreen_fits(&self, ctx: &RenderContext, r: Region, pixmaps: u64) -> bool {
        let budget = if self.offscreen_live == 0 { self.offscreen_allowance(ctx) } else { self.offscreen_budget };
        self.offscreen_live.saturating_add(self.offscreen_cost(r, pixmaps)) <= budget
    }

    /// The pixels in `pixmaps` pixmaps of region `r`. In a picture drawn in tiles every group counts
    /// as a whole tile, however little of it the tile shows.
    fn offscreen_cost(&self, r: Region, pixmaps: u64) -> u64 {
        pixmaps * self.tile_side.map_or(u64::from(r.w) * u64::from(r.h), |side| u64::from(side) * u64::from(side))
    }

    /// The offscreen pixels groups may keep alive in the frame `ctx`: [`OFFSCREEN_FRAMES`] times
    /// its own, or [`OFFSCREEN_TILES`] times a tile's in a picture drawn in tiles, so that its
    /// groups draw alike in every tile.
    fn offscreen_allowance(&self, ctx: &RenderContext) -> u64 {
        match self.tile_side {
            Some(side) => OFFSCREEN_TILES * u64::from(side) * u64::from(side),
            None => OFFSCREEN_FRAMES * u64::from(ctx.width()) * u64::from(ctx.height()),
        }
    }

    /// Charge the pixels kept alive by an offscreen drawing over `r` (`pixmaps` pixmaps of it) and
    /// return their number.
    fn begin_offscreen(&mut self, ctx: &RenderContext, r: Region, pixmaps: u64) -> u64 {
        if self.offscreen_live == 0 {
            self.offscreen_budget = self.offscreen_allowance(ctx);
        }
        let cost = self.offscreen_cost(r, pixmaps);
        self.offscreen_live = self.offscreen_live.saturating_add(cost);
        cost
    }

    /// Recover mark coverage in an editor visibility probe, then composite the art in the
    /// group's blend mode and the marks in Normal mode. Set the art's coverage so their
    /// shared coverage attenuates the backdrop only once. Keeps at most [`PROBE_PIXMAPS`] pixmaps
    /// of `r` alive, except where the art also blends with the backdrop and the budget has room.
    fn group_probe(&mut self, ctx: &mut RenderContext, f: &Frame, c: Composite, r: Region, draw: &mut Content) {
        let Some(value) = f.editor_probe else { return };
        let (clip, opacity) = (c.clip, c.opacity);
        let before = self.draw_work();
        let art = Frame { neutral_editor_marks: true, ..*f };
        let probes = self.probe_marks(ctx, f, r, &before, draw);
        self.set_draw_work(&before);
        let isolated_art = c.isolated || !c.blends;
        if !isolated_art && probes.is_none() {
            return self.group(ctx, &art, Composite { editor_marks: false, mask: None, ..c }, draw);
        }
        // The coverages of the marks and the content hold a byte a pixel each and the art's two: one
        // pixmap in all.
        let coverage_cost = if probes.is_some() { self.begin_offscreen(ctx, r, 1) } else { 0 };
        let (marks, alpha) = probes
            .map(|(marks, alone)| {
                // The marks go over the art, so the art needs this alpha for both to cover `a`. It is
                // more than the art's own where translucent art lies over a mark. Where no mark shows,
                // the art keeps its own: `a` can hold what a mark casts, such as a shadow.
                let alpha = |(&m, a): (&u8, u8)| {
                    let keep = 1.0 - opacity * (f32::from(m) / 255.0);
                    let shared = || if keep > 0.0 { (f32::from(a.saturating_sub(m)) / keep).round() as u8 } else { 0 };
                    (m > 0).then(shared)
                };
                let alpha: Vec<Option<u8>> = marks.iter().zip(alone).map(alpha).collect();
                (marks, alpha)
            })
            .unzip();
        // These modes invert the marks below the art, which cancels the group's own marks in the
        // difference of the two drawings: more art would hide more of them.
        let raise = !matches!(c.blend, Blend::Difference | Blend::Exclusion);
        if isolated_art {
            let art_cost = self.begin_offscreen(ctx, r, 1);
            let extra_pass = u32::from(marks.is_some());
            self.twice_drawn += extra_pass;
            let mut content = self.offscreen(r, &frame_over(&art, r), None, draw);
            self.twice_drawn -= extra_pass;
            if let Some(alpha) = &alpha {
                content = with_alpha(content, alpha, raise);
            }
            ctx.set_transform(f.view);
            let taken = self.push_clipped_layer(ctx, clip, blend_mode(c.blend), opacity);
            self.draw_picture(ctx, Arc::new(content), (f64::from(r.x), f64::from(r.y)));
            self.pop_clipped_layer(ctx, taken);
            self.offscreen_live = self.offscreen_live.saturating_sub(art_cost);
        } else {
            let isolated = !self.offscreen_fits(ctx, r, group_pixmaps(false, c.blend));
            self.group(ctx, &art, Composite { editor_marks: false, mask: alpha.map(|alpha| Mask::Alpha { alpha, raise }), isolated, ..c }, draw);
        }
        let Some(marks) = marks else { return };
        let [red, green, blue, _] = f.ink.fixed8([value, value, value, 255]);
        let mut painted = blank_pixmap(r.w, r.h);
        for (p, cover) in painted.data_mut().iter_mut().zip(marks) {
            let scale = |v: u8| ((u32::from(v) * u32::from(cover) + 127) / 255) as u8;
            (p.r, p.g, p.b, p.a) = (scale(red), scale(green), scale(blue), cover);
        }
        ctx.set_transform(f.view);
        let taken = self.push_clipped_layer(ctx, clip, blend_mode(Blend::Normal), opacity);
        self.draw_picture(ctx, Arc::new(painted), (f64::from(r.x), f64::from(r.y)));
        self.pop_clipped_layer(ctx, taken);
        self.offscreen_live = self.offscreen_live.saturating_sub(coverage_cost);
    }

    /// Draw both probe values to recover the coverage of visible marks and the content's alpha,
    /// for each pixel of `r` (row-major); `None` when no mark shows.
    fn probe_marks(
        &mut self,
        ctx: &RenderContext,
        f: &Frame,
        r: Region,
        before: &crate::fx::DrawWork,
        draw: &mut Content,
    ) -> Option<(Vec<u8>, Vec<u8>)> {
        // Both drawings are charged alike, so the groups in them fit the budget alike.
        let cost = self.begin_offscreen(ctx, r, PROBE_PIXMAPS);
        let sub = frame_over(f, r);
        let [dark, light] = [0, 255].map(|value| {
            // Both start with the same allowances as the art pass, so they draw the same objects.
            self.set_draw_work(before);
            self.twice_drawn += 1;
            self.offscreen(r, &Frame { editor_probe: Some(value), ..sub }, None, draw)
        });
        // The first drawing's pixels hold both coverages (marks in red, content in green) until the
        // other drawing is dropped, so no buffer is alive besides the two pixmaps charged.
        let mut coverage = dark;
        let mut any = false;
        for (d, l) in coverage.data_mut().iter_mut().zip(light.data()) {
            let mark = d.r.abs_diff(l.r).max(d.g.abs_diff(l.g)).max(d.b.abs_diff(l.b));
            any |= mark > 0;
            (d.r, d.g) = (mark, l.a);
        }
        drop(light);
        self.offscreen_live = self.offscreen_live.saturating_sub(cost);
        any.then(|| (coverage.data().iter().map(|p| p.r).collect(), coverage.data().iter().map(|p| p.g).collect()))
    }

    fn group_offscreen(&mut self, ctx: &mut RenderContext, f: &Frame, c: Composite, r: Region, draw: &mut Content) {
        if f.reject_patch() {
            return;
        }
        let Composite { clip, blend, opacity, mask, isolated, .. } = c;
        // A group that blends with its backdrop is drawn twice (over the backdrop, and alone for
        // its coverage), and so is everything in it, so such groups nested in each other cost 2ⁿ.
        // Past [`MAX_TWICE_DRAWN`] of them, a deeper one is drawn as an isolated group.
        let twice = !isolated && blend != Blend::Normal;
        let isolated = isolated || twice && self.twice_drawn >= MAX_TWICE_DRAWN;
        let twice = twice && !isolated;
        let cost = self.begin_offscreen(ctx, r, group_pixmaps(isolated, blend));
        let sub = frame_over(f, r);
        let backdrop = (!isolated).then(|| self.flatten(ctx, r));
        self.twice_drawn += u32::from(twice);
        let made = self.made_art();
        let content = self.offscreen(r, &sub, backdrop.clone(), draw);
        let at = (r.x as f64, r.y as f64);
        let push = |s: &mut Self, ctx: &mut RenderContext, mode: BlendMode| {
            ctx.set_transform(f.view);
            s.push_clipped_layer(ctx, clip, mode, opacity)
        };
        // The mask scales what the group draws, as a layer mask does.
        let masked = |pm: Pixmap| match &mask {
            Some(Mask::Scale(m)) => apply_mask(pm, m),
            Some(Mask::Alpha { alpha, raise }) => with_alpha(pm, alpha, *raise),
            None => pm,
        };
        match backdrop {
            // The backdrop under the content, mixed with it by opacity, mask and clip: take that
            // share of the backdrop out, then add the same share of the content.
            Some(b) if blend == Blend::Normal => {
                drop(b);
                let taken = push(self, ctx, BlendMode::new(Mix::Normal, Compose::DestOut));
                if mask.is_some() {
                    let mut black = Pixmap::new(r.w, r.h);
                    black.data_mut().iter_mut().for_each(|p| p.a = 255);
                    self.draw_picture(ctx, Arc::new(masked(black)), at);
                } else {
                    ctx.set_transform(Affine::IDENTITY);
                    ctx.set_paint(peniko::Color::BLACK);
                    ctx.fill_rect(&Rect::new(at.0, at.1, at.0 + r.w as f64, at.1 + r.h as f64));
                }
                self.pop_clipped_layer(ctx, taken);
                // The clip cuts the content before it is added. A layer that has both a clip and this mode
                // adds the whole content, which ends at full alpha, and mixes that sum with what was
                // there by the clip's coverage: too little alpha is left at the clip's edges.
                ctx.set_transform(Affine::IDENTITY);
                ctx.push_layer(None, Some(BlendMode::new(Mix::Normal, Compose::Plus)), None, None, None);
                let taken = push(self, ctx, BlendMode::new(Mix::Normal, Compose::SrcOver));
                self.draw_picture(ctx, Arc::new(masked(content)), at);
                self.pop_clipped_layer(ctx, taken);
                ctx.pop_layer();
            }
            // A blend mode applies to the group as an object of its own: take the backdrop's share
            // out of the content (it needs the content's own coverage), then blend the rest.
            Some(b) => {
                let alone = self.drawing_again(made, |s| s.offscreen(r, &sub, None, draw));
                let taken = push(self, ctx, blend_mode(blend));
                self.draw_picture(ctx, Arc::new(masked(remove_backdrop(content, &alone, &b))), at);
                self.pop_clipped_layer(ctx, taken);
            }
            None => {
                let taken = push(self, ctx, blend_mode(blend));
                self.draw_picture(ctx, Arc::new(masked(content)), at);
                self.pop_clipped_layer(ctx, taken);
            }
        }
        self.twice_drawn -= u32::from(twice);
        self.offscreen_live = self.offscreen_live.saturating_sub(cost);
    }

    /// Render what `ctx` holds so far, and start it again from that picture (so later drawing sees
    /// it unchanged). Returns the pixels of `r`.
    pub(crate) fn flatten(&mut self, ctx: &mut RenderContext, r: Region) -> Arc<Pixmap> {
        #[cfg(test)]
        BACKDROPS_COPIED.with(|n| n.set(n.get() + 1));
        let settings = self.context_raster();
        let all = self.finish(ctx, settings);
        ctx.reset();
        self.queued = Default::default();
        let crop = if (r.x, r.y, r.w, r.h) == (0, 0, all.width(), all.height()) { None } else { Some(Arc::new(cropped(&all, r))) };
        let all = Arc::new(all);
        // With 8-bit compositing, rendering over the picture gives the pixels that drawing it back
        // as an image gives: the context starts again empty, and `finish` renders what it draws
        // next over the picture. With floating-point compositing the picture is drawn back.
        if settings.render_mode == vello_cpu::RenderMode::OptimizeSpeed {
            self.picture = Some(all.clone());
        } else {
            draw_pixmap(ctx, all.clone(), (0.0, 0.0));
        }
        self.push_clip_paths(ctx);
        crop.unwrap_or(all)
    }

    /// Push the clip paths of the drawing point on `ctx`, which has none.
    pub(crate) fn push_clip_paths(&self, ctx: &mut RenderContext) {
        push_clips(ctx, &self.clip_paths);
    }

    /// Take the clip paths of the drawing point from number `first` on off `ctx`.
    fn take_clips_from(&mut self, ctx: &mut RenderContext, first: usize) -> TakenClips {
        let taken = self.clip_paths.split_off(first);
        for _ in &taken {
            ctx.pop_clip_path();
        }
        TakenClips(taken)
    }

    /// Open a layer composited with `mode` and `opacity` that shows its content inside `clip`, a path in the space of
    /// `ctx`'s transform, or everywhere without one. [`Self::pop_clipped_layer`] closes it.
    ///
    /// The clip paths of the drawing point cut the layer's own clip, and they cut each object drawn in the layer as
    /// well. The first one that may cover a part of a pixel of `clip` on `ctx` and those pushed after it are taken off
    /// `ctx` for the content, so that what the layer shows fades once along that edge. The clip paths below it stay on
    /// `ctx`: each shows all or nothing of a pixel there, so cutting twice gives what cutting once gives. A clip path
    /// with hard edges does so everywhere. In a filter layer the pixels of `clip` beside `ctx` count as well.
    pub(crate) fn push_clipped_layer(
        &mut self,
        ctx: &mut RenderContext,
        clip: Option<(&BezPath, FillRule)>,
        mode: BlendMode,
        opacity: f32,
    ) -> TakenClips {
        if let Some((_, rule)) = clip {
            ctx.set_fill_rule(fill_rule(rule));
        }
        ctx.push_layer(clip.map(|(path, _)| path), Some(mode), Some(opacity), None, None);
        if let Some((path, _)) = clip
            && !self.clip_paths.is_empty()
        {
            let mut area = ctx.transform().transform_rect_bbox(path.control_box());
            // A filter layer can read pixels outside the context.
            if !self.held.filter_layer {
                area = area.intersect(Rect::new(0.0, 0.0, f64::from(ctx.width()), f64::from(ctx.height())));
            }
            // A layer whose clip has no area there shows nothing.
            if !area.is_zero_area()
                && let Some(first) = self.first_clip_near(area, |clip| !clip.hard_edges)
            {
                return self.take_clips_from(ctx, first);
            }
        }
        TakenClips(vec![])
    }

    /// Open a layer composited with `mode` and `opacity` for a filter layer that reads and paints pixels in `area` (in
    /// pixels of `ctx`), when a clip path of the drawing point may have an edge there. [`Self::pop_clipped_layer`]
    /// closes it. `None` when no clip path has one and when `area` is not finite: no layer is open then.
    ///
    /// A clip path cuts the source of a filter layer and leaves the filtered result whole. The clip paths cut the layer
    /// that this function opens instead. The first one that may have an edge in `area` and those pushed after it are off
    /// `ctx` for its content, also when the edge is hard or lies beside `ctx`, because the filter reads pixels there.
    pub(crate) fn push_blur_layer(&mut self, ctx: &mut RenderContext, area: Rect, mode: BlendMode, opacity: f32) -> Option<TakenClips> {
        let first = self.first_clip_near(area, |_| true)?;
        let pixels = pixels_around(area)?;
        ctx.set_transform(Affine::IDENTITY);
        ctx.set_fill_rule(fill_rule(FillRule::NonZero));
        ctx.push_layer(Some(&pixels), Some(mode), Some(opacity), None, None);
        Some(self.take_clips_from(ctx, first))
    }

    /// Return the index of the first clip path of the drawing point that may have an edge in a pixel that `area` (in
    /// pixels) touches. Clip paths for which `counts` is false are passed over.
    fn first_clip_near(&self, area: Rect, counts: impl Fn(&ClipPath) -> bool) -> Option<usize> {
        let pixels = area.inflate(1.0, 1.0);
        self.clip_paths.iter().position(|clip| counts(clip) && clip.edge_may_meet(pixels))
    }

    /// Close the layer that [`Self::push_clipped_layer`] or [`Self::push_blur_layer`] opened and push the clip paths it
    /// took again. `ctx` keeps its transform and its fill rule. A context drops the strips of a clip path when the path
    /// is taken off, so each path is prepared again from its whole outline, as for a fill.
    pub(crate) fn pop_clipped_layer(&mut self, ctx: &mut RenderContext, mut taken: TakenClips) {
        ctx.pop_layer();
        if taken.0.is_empty() {
            return;
        }
        let (transform, rule) = (*ctx.transform(), *ctx.fill_rule());
        #[cfg(test)]
        CLIPS_PUSHED_AGAIN.set(CLIPS_PUSHED_AGAIN.get() + taken.0.len());
        push_clips(ctx, &taken.0);
        self.clip_paths.append(&mut taken.0);
        ctx.set_transform(transform);
        ctx.set_fill_rule(rule);
    }

    /// Render what `ctx` holds into a pixmap of its size: over the picture [`Self::flatten`]
    /// started it again from, if any, else over transparency.
    pub(crate) fn finish(&mut self, ctx: &mut RenderContext, settings: vello_cpu::RasterizerSettings) -> Pixmap {
        ctx.flush();
        let Some(below) = self.picture.take() else {
            let mut pm = blank_pixmap(ctx.width(), ctx.height());
            ctx.render_with(&mut pm, &mut self.resources, settings);
            #[cfg(test)]
            FINISHED.with(|p| p.set(pm.data().as_ptr() as usize));
            return pm;
        };
        let mut pm = Arc::unwrap_or_clone(below);
        let over = vello_cpu::RasterizerSettings { composite_mode: vello_cpu::CompositeMode::SrcOver, ..settings };
        ctx.render_with(&mut pm, &mut self.resources, over);
        #[cfg(test)]
        FINISHED.with(|p| p.set(pm.data().as_ptr() as usize));
        pm
    }

    /// `draw` rendered into a new context of region `r` (frame `sub`), over `backdrop` if any.
    fn offscreen(&mut self, r: Region, sub: &Frame, backdrop: Option<Arc<Pixmap>>, draw: &mut Content) -> Pixmap {
        let mut ctx = sub.offscreen_context(r.w, r.h);
        if let Some(b) = &backdrop {
            draw_pixmap(&mut ctx, b.clone(), (0.0, 0.0));
        }
        let outer = (
            std::mem::replace(&mut self.nested, 0),
            std::mem::replace(&mut self.backdrop, backdrop),
            std::mem::take(&mut self.clip_paths),
            self.picture.take(),
            std::mem::take(&mut self.queued),
            std::mem::take(&mut self.held),
        );
        draw(self, &mut ctx, sub);
        let pm = self.finish(&mut ctx, self.raster);
        (self.nested, self.backdrop, self.clip_paths, self.picture, self.queued, self.held) = outer;
        pm
    }

    /// Run `draw`, which draws on pixels of its own rather than those of a supersampled frame: a hairline is
    /// one of them wide, and thin shapes stay as they are ([`Self::shows_thin`]).
    pub(crate) fn on_own_pixels<T>(&mut self, draw: impl FnOnce(&mut Self) -> T) -> T {
        let hairline = std::mem::replace(&mut self.hairline, 1.0);
        let result = draw(self);
        self.hairline = hairline;
        result
    }

    /// Run `draw` inside layers (or into another context) it opens itself: groups drawn there can't
    /// copy their backdrop, and see none.
    pub(crate) fn inside_layer<T>(&mut self, draw: impl FnOnce(&mut Self) -> T) -> T {
        self.nested += 1;
        let backdrop = self.backdrop.take();
        let out = draw(self);
        self.backdrop = backdrop;
        self.nested -= 1;
        out
    }

    /// Whether blending inside `n`, or in the art it shows by name in the document of `symbols`,
    /// reaches its backdrop ([`Node::blends_through_in`], cached by [`Self::blends_of`]).
    pub(crate) fn blends_through(&mut self, symbols: &SymbolBoxes, n: &Node) -> bool {
        self.brush_art_darkens(n) || n.blends_through_with(&mut |c| self.blends_of(symbols, c).0) || symbols.shown_art_blends(n)
    }

    /// Whether `n` holds art of a brush on an overprinting stroke ([`Self::brush_overprints`]) that darkens what is
    /// below it and that [`Node::blends_through_with`] doesn't count: type without a blend mode for the object, whose
    /// characters darken one by one, and fills and strokes that a group has of its own
    /// ([`vectorcraft_brush::darken_overprinting_art`]).
    fn brush_art_darkens(&self, n: &Node) -> bool {
        fn darkens(n: &Node) -> bool {
            match &n.kind {
                NodeKind::Text(_) => n.blend == Blend::Normal,
                NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
                    n.appearance.items.iter().any(|i| i.visible() && !i.paint().is_none() && i.blend() != Blend::Normal)
                        || children.iter().any(|c| c.visible && !c.isolate && darkens(c))
                }
                _ => false,
            }
        }
        self.brush_overprints && darkens(n)
    }

    /// [`Self::blends_through`] of `a`, kept between frames when `a` shows art by name.
    pub(crate) fn object_blends(&mut self, symbols: &SymbolBoxes, a: &Arc<Node>) -> bool {
        if a.shows_named_art() { self.brush_art_darkens(a) || self.blends_of(symbols, a).0 } else { self.blends_through(symbols, a) }
    }

    /// [`Self::blends_through`] of the group `children` make up.
    pub(crate) fn children_blend(&mut self, symbols: &SymbolBoxes, children: &[Arc<Node>]) -> bool {
        Node::children_blend(children, &mut |c| self.brush_art_darkens(c) || self.blends_of(symbols, c).0)
    }

    /// Whether an object inside knockout element `c` is a group of its own (by its opacity, blend
    /// mode, opacity mask or knockout setting) whose content blends with what is below it in `c`.
    /// Not when `c` is isolated or has an opacity mask, which draws its content offscreen anyway. The
    /// elements of a knockout group don't blend with each other, so in one only the frame that a
    /// clipping path paints behind them counts ([`Self::clipped_group`]).
    fn copies_inside(&mut self, f: &Frame, c: &Node) -> bool {
        let masked = c.extras().mask.as_deref().is_some_and(|m| !m.disabled);
        if masked || c.isolate {
            return false;
        }
        if c.knocks_out(self.knockout) { self.blends_over_frame(f, c) } else { self.member_copies(f.symbols, c) }
    }

    /// [`Self::copies_inside`] for the members of `n`, at any depth. Art shown by name (a symbol's, a
    /// placed document's or a brush's) counts as if it held such a group when anything in it blends:
    /// `c` is then drawn offscreen, which draws the same picture without one.
    fn member_copies(&mut self, symbols: &SymbolBoxes, n: &Node) -> bool {
        let Some(members) = n.children().filter(|_| !matches!(n.kind, NodeKind::Compound { .. })) else {
            return symbols.shown_art_blends(n);
        };
        // The brush art of its own strokes.
        if symbols.shown_art_blends(n) {
            return true;
        }
        members.iter().any(|m| {
            m.visible
                && !m.isolate
                && (self.brush_art_darkens(m) || self.blends_of(symbols, m).0)
                && (m.opacity < 1.0
                    || m.blend != Blend::Normal
                    || m.knockout == Knockout::On
                    || m.extras().mask.as_deref().is_some_and(|mask| !mask.disabled)
                    || self.member_copies(symbols, m))
        })
    }

    /// Drop the answers of [`Self::blends_of`] unused for a few frames, however few they are: each
    /// keeps its object alive. Called once a frame, never for each new answer: a frame can ask
    /// about thousands of new containers (the copies of a Repeater that moved), and walking the
    /// kept answers for each of them takes time that grows with the square of their number.
    pub(crate) fn sweep_blends(&mut self) {
        #[cfg(test)]
        {
            self.blends_swept += self.blends.len();
        }
        let g = self.stamp;
        self.blends.retain(|_, e| g - e.2 <= 3);
    }

    /// [`Node::blends_through_in`] of `a`, and whether the answer depends on art shown by name. Kept
    /// for a container and for an object that shows such art ([`Self::sweep_blends`]): an answer that
    /// depends on the art until the symbols, the brushes, the files read or the overprints that count
    /// change.
    fn blends_of(&mut self, symbols: &SymbolBoxes, a: &Arc<Node>) -> (bool, bool) {
        let mut shows = a.shows_named_art();
        if !shows && !a.is_container() {
            return (a.blends_through(), false);
        }
        let doc = symbols.document();
        let reads = vectorcraft_doc::placed_document::reads_revision();
        let key = Arc::as_ptr(a) as usize;
        let kept = self.blends.get(&key).filter(|e| Arc::ptr_eq(&e.0, a)).map(|e| (e.1, e.3.clone()));
        if let Some((blends, inputs)) = kept
            && inputs.as_ref().is_none_or(|(art, brushes, at, overprints)| {
                (*at, *overprints) == (reads, symbols.darkened_overprints())
                    && std::ptr::eq(brushes.as_ptr(), &*doc.unknown)
                    && art.same_symbols_and_images(&self.doc_inputs(doc))
            })
        {
            if let Some(e) = self.blends.get_mut(&key) {
                e.2 = self.stamp;
            }
            return (blends, inputs.is_some());
        }
        let blends = a.blends_through_with(&mut |c| {
            let (blends, c_shows) = self.blends_of(symbols, c);
            shows |= c_shows;
            blends
        }) || symbols.shown_art_blends(a);
        let inputs = shows.then(|| (self.doc_inputs(doc), Shared::downgrade(&doc.unknown), reads, symbols.darkened_overprints()));
        self.blends.insert(key, (a.clone(), blends, self.stamp, inputs));
        (blends, shows)
    }

    /// Return a pixel-aligned cover for a layer that draws only the art inside `path`.
    /// Return no cover when the path is off the context.
    /// The caller makes sure that no clip path on `ctx` covers a part of a pixel that shows of the layer: it would
    /// fade the art twice there.
    /// An open filter layer uses a padded source viewport, so a cover clamped to the scene would cut its source.
    pub(crate) fn pixels_over(&self, ctx: &RenderContext, f: &Frame, path: &BezPath) -> Option<BezPath> {
        #[cfg(test)]
        if WHOLE_LAYERS.get() {
            return None;
        }
        if self.held.filter_layer {
            return None;
        }
        pixels_of(ctx, f, path.bounding_box())
    }

    /// The pixels that `area` (document space) covers, as the clip of a layer ([`Self::push_clipped_layer`]) whose
    /// drawings erase parts of each other: the clip paths of the drawing point then cut what the layer shows, once.
    /// In an open filter layer these are also pixels beside the context, because the filter reads them. `None` without
    /// clip paths, when `area` is off the context, and in a filter layer when `area` is not finite.
    pub(crate) fn pixels_to_clip(&self, ctx: &RenderContext, f: &Frame, area: impl FnOnce() -> Rect) -> Option<BezPath> {
        if self.clip_paths.is_empty() {
            return None;
        }
        if self.held.filter_layer {
            return pixels_around(f.view.transform_rect_bbox(area()).inflate(2.0, 2.0));
        }
        pixels_of(ctx, f, area())
    }

    /// Draw knockout element `c` in a layer composited with `compose`: as its knockout shape
    /// (`DestOut` erases what the elements below drew there, `SrcOver` draws the shape), or as
    /// itself (`Plus` adds it).
    pub(crate) fn knockout_pass(&mut self, ctx: &mut RenderContext, f: &Frame, c: &Arc<Node>, compose: Compose) {
        // A clip path of the drawing point can have an edge in the pixels of `c`.
        let cover = if self.clip_paths.is_empty() { self.piece_cover(ctx, f, c) } else { None };
        self.knockout_pass_in(ctx, f, c, compose, cover.as_ref());
    }

    /// The cover ([`Self::pixels_over`]) of the layers of `c`, a piece of a warped image that paints nothing outside
    /// its outline. A warped image has thousands of them. `None` for other elements. The caller makes sure of what
    /// [`Self::pixels_over`] says about clip paths.
    pub(crate) fn piece_cover(&mut self, ctx: &RenderContext, f: &Frame, c: &Arc<Node>) -> Option<BezPath> {
        let outline = c.knockout_outline().filter(|o| crate::live::painted_straight(c) && paints_inside(o));
        outline.and_then(|o| self.clip_of(f.doc, o)).and_then(|area| self.pixels_over(ctx, f, &area.0))
    }

    /// [`Self::knockout_pass`] in a layer over the pixels in `cover`, or over the whole context without it.
    pub(crate) fn knockout_pass_in(&mut self, ctx: &mut RenderContext, f: &Frame, c: &Arc<Node>, compose: Compose, cover: Option<&BezPath>) {
        push_piece_layer(ctx, cover, compose);
        self.nested += 1;
        let shape = compose != Compose::Plus && !c.knockout_shape;
        // A piece of a mesh-warped image knocks out its whole triangle, where its neighbors
        // overlap it, at full coverage whatever the image's own alpha there. One whose opacity and
        // mask define its knockout shape is erased as it is painted.
        // The pass that adds a piece counts it as made art, or as left out; one left out erases nothing.
        if shape && let Some(outline) = c.knocked_out_outline() {
            if !self.leaves_out_made(f, c)
                && let Some(region) = self.clip_of(f.doc, outline)
            {
                ctx.set_transform(f.view);
                ctx.set_paint(f.ink.fixed([255, 255, 255, 255]));
                ctx.set_fill_rule(fill_rule(region.1));
                ctx.fill_path(&region.0);
            }
        } else {
            self.layer_content(ctx, f, &mut |s, cx, fr| {
                s.shape_of = if shape { Arc::as_ptr(c) as usize } else { 0 };
                s.draw_arc(cx, fr, c);
                s.shape_of = 0;
            });
        }
        self.nested -= 1;
        ctx.pop_layer();
    }

    /// Add knockout element `c` of a non-isolated knockout group drawn over a copy of its backdrop
    /// (`backdrop`, in `ctx`'s pixels), once its `DestOut` pass has erased what the elements below
    /// it drew: `c` composited with the backdrop at a shape of 1, times its knockout shape
    /// (ISO 32000-1 §11.4.6). That is `c` drawn over the backdrop, less (1 − shape) × backdrop.
    /// `c` over the backdrop and its shape are drawn offscreen over `c`'s bounds. Over the backdrop
    /// no layer is open around `c`, so a group at any depth in it whose content blends copies its
    /// backdrop as it does outside a knockout group ([`Self::group`]).
    fn knockout_over(&mut self, ctx: &mut RenderContext, f: &Frame, c: &Arc<Node>, backdrop: &Arc<Pixmap>) {
        let bounds = self.offscreen_bounds_of(f, c);
        if f.patch_rejected() {
            return;
        }
        let Some(r) = region(ctx, f, bounds) else { return };
        let view = Affine::translate((-(r.x as f64), -(r.y as f64))) * f.view;
        let visible = view.inverse().transform_rect_bbox(Rect::new(0.0, 0.0, r.w as f64, r.h as f64));
        let sub = Frame { mt: false, exact_pans: true, view, visible, ..*f };
        let whole = (r.x, r.y, r.w, r.h) == (0, 0, backdrop.width(), backdrop.height());
        let below = if whole { backdrop.clone() } else { Arc::new(cropped(backdrop, r)) };
        let made = self.made_art();
        let over = self.offscreen(r, &sub, Some(below.clone()), &mut |s, cx, fr| s.draw_arc(cx, fr, c));
        let shape = self.drawing_again(made, |s| s.offscreen(r, &sub, None, &mut |s, cx, fr| s.knockout_pass(cx, fr, c, Compose::SrcOver)));
        ctx.set_transform(Affine::IDENTITY);
        ctx.push_layer(None, Some(BlendMode::new(Mix::Normal, Compose::Plus)), None, None, None);
        self.draw_picture(ctx, Arc::new(inside_shape(over, &shape, &below)), (r.x as f64, r.y as f64));
        ctx.pop_layer();
    }

    /// Add knockout element `c` of a knockout group without a backdrop, once its `DestOut` pass has
    /// erased what the elements below it drew. In a layer ([`Self::knockout_pass`]) the groups in
    /// `c` could not copy what is below them in `c`, so `c` is drawn offscreen over its bounds. Like
    /// those of [`Self::knockout_over`], its pixels aren't charged: at most
    /// [`MAX_KNOCKOUT_PASSES`] such drawings are nested in each other.
    fn knockout_apart(&mut self, ctx: &mut RenderContext, f: &Frame, c: &Arc<Node>) {
        let bounds = self.offscreen_bounds_of(f, c);
        if f.patch_rejected() {
            return;
        }
        let Some((r, sub)) = area(ctx, f, bounds) else { return };
        let own = self.offscreen(r, &sub, None, &mut |s, cx, fr| s.draw_apart(cx, fr, c));
        ctx.set_transform(Affine::IDENTITY);
        ctx.push_layer(None, Some(BlendMode::new(Mix::Normal, Compose::Plus)), None, None, None);
        self.draw_picture(ctx, Arc::new(own), (r.x as f64, r.y as f64));
        ctx.pop_layer();
    }

    /// Draw knockout element `c` into an empty context with no layer around it.
    fn draw_apart(&mut self, ctx: &mut RenderContext, f: &Frame, c: &Arc<Node>) {
        let outer = std::mem::replace(&mut self.apart_of, Arc::as_ptr(c) as usize);
        self.draw_arc(ctx, f, c);
        self.apart_of = outer;
    }

    /// Add knockout element `c` over `backdrop`, once its `DestOut` pass has erased what the elements
    /// below it drew: [`Self::knockout_over`], or without a backdrop [`Self::knockout_apart`] when a
    /// group in `c` copies its backdrop and [`Self::knockout_pass`] when none does.
    pub(crate) fn knockout_add(&mut self, ctx: &mut RenderContext, f: &Frame, c: &Arc<Node>, backdrop: Option<&Arc<Pixmap>>) {
        match backdrop {
            Some(b) => self.knockout_over(ctx, f, c, b),
            None if !f.opts.outline && self.copies_inside(f, c) => self.knockout_apart(ctx, f, c),
            None => self.knockout_pass(ctx, f, c, Compose::Plus),
        }
    }

    /// Draw knockout element `c` as [`Self::knockout_pass`] and [`Self::knockout_add`] do
    /// together, drawing its content once. Each of those draws the content again, and so everything
    /// in it, so knockout groups nested in each other cost 2ⁿ or more.
    ///
    /// Without a `backdrop`, an element that shows as its knockout shape replaces what is below it
    /// by that shape's alpha, which is source-over. For the others, and where a group in `c` copies
    /// its backdrop, the shape is drawn offscreen, and the element is that picture at its own
    /// opacity, mask and blend mode. What blends inside `c`, masked or not (a fill, a stroke, an
    /// effect, the art of a symbol, a member of a group), blends with the art of `c` alone and
    /// doesn't reach `backdrop`: that takes a second drawing of `c`, over `backdrop`, because the
    /// knockout shape can't be read from a picture drawn over an opaque backdrop.
    #[inline(never)]
    pub(crate) fn knockout_once(&mut self, ctx: &mut RenderContext, f: &Frame, c: &Arc<Node>, backdrop: Option<&Arc<Pixmap>>) {
        let (opacity, blend) = if self.outline_for(f, c) { (1.0, Blend::Normal) } else { self.object_composite(f, c) };
        let mask = c.extras().mask.as_deref().filter(|m| !m.disabled && !f.opts.outline);
        // Editor visibility probes composite elements that can hold editor marks in Normal mode.
        let blend = if f.editor_probe.is_some() && !f.neutral_editor_marks && crate::proof::raster_can_hold_editor_marks(f, c) {
            Blend::Normal
        } else {
            blend
        };
        let as_shape = c.knockout_shape || opacity >= 1.0 && mask.is_none();
        let copies = !f.opts.outline && self.copies_inside(f, c);
        if as_shape && backdrop.is_none() && !copies {
            return self.knockout_pass(ctx, f, c, Compose::SrcOver);
        }
        let bounds = self.offscreen_bounds_of(f, c);
        if f.patch_rejected() {
            return;
        }
        let Some((r, sub)) = area(ctx, f, bounds) else { return };
        let cost = self.begin_offscreen(ctx, r, if backdrop.is_none() { 1 } else { 3 });
        let shape = Arc::new(self.offscreen(r, &sub, None, &mut |s, cx, fr| {
            if !copies && (as_shape || mask.is_none()) {
                return s.knockout_pass(cx, fr, c, Compose::SrcOver);
            }
            // With no layer around the content of `c`, groups in it can copy their backdrop.
            s.shape_of = if c.knockout_shape { 0 } else { Arc::as_ptr(c) as usize };
            s.draw_apart(cx, fr, c);
            s.shape_of = 0;
        }));
        // `c` itself, still to be composited with `opacity` and its blend mode; `None` draws nothing.
        let (own, opacity) = match mask {
            _ if as_shape => (Some(shape.clone()), 1.0),
            _ if opacity <= 0.0 => (None, 0.0),
            None => (Some(shape.clone()), opacity),
            Some(m) => (self.object_mask_values(&sub, m, r.w, r.h).map(|v| Arc::new(apply_mask(Pixmap::clone(&shape), &v))), opacity),
        };
        let layer = |s: &mut Self, ctx: &mut RenderContext, mode: BlendMode, opacity: f32, pm: Arc<Pixmap>, at: (f64, f64)| {
            ctx.set_transform(Affine::IDENTITY);
            ctx.push_layer(None, Some(mode), Some(opacity), None, None);
            s.draw_picture(ctx, pm, at);
            ctx.pop_layer();
        };
        let at = (r.x as f64, r.y as f64);
        layer(self, ctx, BlendMode::new(Mix::Normal, Compose::DestOut), 1.0, shape.clone(), at);
        let plus = BlendMode::new(Mix::Normal, Compose::Plus);
        match (backdrop, own) {
            (Some(b), own) => {
                let whole = (r.x, r.y, r.w, r.h) == (0, 0, b.width(), b.height());
                let below = if whole { b.clone() } else { Arc::new(cropped(b, r)) };
                let over = self.offscreen(r, &sub, Some(below.clone()), &mut |s, cx, _| {
                    if let Some(own) = &own {
                        layer(s, cx, blend_mode(blend), opacity, own.clone(), (0.0, 0.0));
                    }
                });
                layer(self, ctx, plus, 1.0, Arc::new(inside_shape(over, &shape, &below)), at);
            }
            (None, Some(own)) => layer(self, ctx, plus, opacity, own, at),
            (None, None) => {}
        }
        self.offscreen_live = self.offscreen_live.saturating_sub(cost);
    }
}

/// Draw `pm` with its top-left corner at pixel `at` (whole pixels: copied exactly).
pub(crate) fn draw_pixmap(ctx: &mut RenderContext, pm: Arc<Pixmap>, at: (f64, f64)) {
    let (w, h) = (pm.width() as f64, pm.height() as f64);
    #[cfg(test)]
    PIXELS_DRAWN.with(|n| n.set(n.get() + u64::from(pm.width()) * u64::from(pm.height())));
    ctx.set_transform(Affine::translate(at));
    // The pixmap maps 1:1 onto the rect: a paint transform left by an earlier fill (a pattern,
    // radial or freeform gradient) would resample it (#2426).
    ctx.reset_paint_transform();
    ctx.set_paint(vello_cpu::Image { image: vello_cpu::ImageSource::Pixmap(pm), sampler: peniko::ImageSampler::default() });
    ctx.fill_rect(&Rect::new(0.0, 0.0, w, h));
    ctx.set_transform(Affine::IDENTITY);
}

/// A transparent `w`×`h` pixmap in zeroed memory, which the allocator can hand out without
/// writing every byte as [`Pixmap::new`] does.
pub(crate) fn blank_pixmap(w: u16, h: u16) -> Pixmap {
    Pixmap::from_parts(bytemuck::zeroed_vec(usize::from(w) * usize::from(h)), w, h)
}

/// `pm`'s premultiplied RGBA pixels as bytes, in the buffer `pm` held.
pub(crate) fn into_bytes(pm: Pixmap) -> Vec<u8> {
    bytes_of(pm.take())
}

/// `pixels` as bytes: the same allocation when `T` is aligned like a byte, else a copy.
pub(crate) fn bytes_of<T: bytemuck::Pod>(pixels: Vec<T>) -> Vec<u8> {
    bytemuck::allocation::try_cast_vec(pixels).unwrap_or_else(|(_, v)| bytemuck::cast_slice(&v).to_vec())
}

#[cfg(test)]
thread_local! {
    /// The pixels [`draw_pixmap`] has drawn on this thread.
    pub(crate) static PIXELS_DRAWN: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// The backdrops [`Renderer::flatten`] has copied on this thread.
    pub(crate) static BACKDROPS_COPIED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The address of the pixel buffer [`Renderer::finish`] last returned on this thread.
    pub(crate) static FINISHED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The addresses of the pixmap the last Effect › Rasterize image on this thread was rendered
    /// into and of the bytes it was returned in.
    pub(crate) static RASTERIZE_BUFFERS: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) };
}

/// The offscreen pixels that groups drawn offscreen may keep alive at once, in frames: deeper
/// nested blending groups are drawn as layers instead (#3581).
const OFFSCREEN_FRAMES: u64 = 4;

/// [`OFFSCREEN_FRAMES`] in tiles, for a picture drawn in tiles. A group that is a small part of
/// the picture can fill a tile, so more of them fit: ten nested ones that aren't isolated, or
/// sixteen in Normal mode ([`group_pixmaps`]).
const OFFSCREEN_TILES: u64 = 32;

/// The pixmaps of its region that [`Renderer::group_probe`] keeps alive: the content drawn with both
/// probe values, then its art and the coverages found from them.
const PROBE_PIXMAPS: u64 = 2;

/// The pixmaps of its region that a group composited with `blend` keeps alive when it is drawn
/// offscreen ([`Renderer::group_offscreen`]): its content, when it isn't isolated the backdrop copy,
/// and when it also blends as an object of its own the content drawn alone.
fn group_pixmaps(isolated: bool, blend: Blend) -> u64 {
    match (isolated, blend) {
        (true, _) => 1,
        (false, Blend::Normal) => 2,
        (false, _) => 3,
    }
}

/// Push `clips` on `ctx` in their order.
fn push_clips(ctx: &mut RenderContext, clips: &[ClipPath]) {
    for clip in clips {
        ctx.set_transform(clip.transform);
        ctx.set_fill_rule(fill_rule(clip.rule));
        ctx.push_clip_path(&clip.path);
    }
}

/// The pixel region of `ctx` that `bounds` (document space) covers, with a margin for
/// antialiasing; `None` when it is off the context.
fn region(ctx: &RenderContext, f: &Frame, bounds: Option<Rect>) -> Option<Region> {
    let full = Rect::new(0.0, 0.0, ctx.width() as f64, ctx.height() as f64);
    let r = match bounds {
        Some(b) => f.view.transform_rect_bbox(b).inflate(2.0, 2.0).intersect(full),
        None => full,
    };
    let (x0, y0, x1, y1) = (r.x0.floor().max(0.0), r.y0.floor().max(0.0), r.x1.ceil().min(full.x1), r.y1.ceil().min(full.y1));
    (x1 > x0 && y1 > y0).then_some(Region { x: x0 as u16, y: y0 as u16, w: (x1 - x0) as u16, h: (y1 - y0) as u16 })
}

/// The outline of the pixels of `ctx` that `bounds` (document space) covers ([`region`]).
fn pixels_of(ctx: &RenderContext, f: &Frame, bounds: Rect) -> Option<BezPath> {
    let r = region(ctx, f, Some(bounds))?;
    let (x, y) = (f64::from(r.x), f64::from(r.y));
    Some(Rect::new(x, y, x + f64::from(r.w), y + f64::from(r.h)).to_path(0.1))
}

/// The outline of the pixels that `area` (in pixels) touches, also those beside a context. `None` when `area` is not
/// finite.
fn pixels_around(area: Rect) -> Option<BezPath> {
    area.is_finite().then(|| area.expand().to_path(0.1))
}

/// Does the outline `o` of a mesh-warped image's piece paint nothing outside its area: is it a path
/// without a stroke and without an effect?
fn paints_inside(o: &Node) -> bool {
    let inside = |i: &AppearanceItem| match i {
        AppearanceItem::Fill(fill) => fill.effects.is_empty(),
        AppearanceItem::Stroke(stroke) => !stroke.visible || matches!(stroke.paint, Paint::None),
    };
    matches!(o.kind, NodeKind::Path { .. }) && o.appearance.effects.is_empty() && o.appearance.items.iter().all(inside)
}

#[cfg(test)]
thread_local! {
    /// The pixels each layer that [`push_piece_layer`] opened on this thread covers.
    pub(crate) static PIECE_LAYERS: std::cell::RefCell<Vec<f64>> = const { std::cell::RefCell::new(vec![]) };
    /// Whether [`Renderer::pixels_over`] gives no cover on this thread, so every piece's layer is whole.
    pub(crate) static WHOLE_LAYERS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The number of clip paths that [`Renderer::pop_clipped_layer`] pushed again on this thread.
    pub(crate) static CLIPS_PUSHED_AGAIN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Open a layer composited with `compose` over the pixels in `cover` ([`Renderer::pixels_over`]), or over
/// the whole context without it.
pub(crate) fn push_piece_layer(ctx: &mut RenderContext, cover: Option<&BezPath>, compose: Compose) {
    #[cfg(test)]
    PIECE_LAYERS.with_borrow_mut(|areas| {
        areas.push(cover.map_or(f64::from(ctx.width()) * f64::from(ctx.height()), |path| path.bounding_box().area()));
    });
    ctx.set_transform(Affine::IDENTITY);
    ctx.set_fill_rule(fill_rule(FillRule::NonZero));
    ctx.push_layer(cover, Some(BlendMode::new(Mix::Normal, compose)), None, None, None);
}

/// The pixel region of `ctx` that `bounds` covers ([`region`]), and the frame that draws into a
/// context of that region's size.
pub(crate) fn area<'a>(ctx: &RenderContext, f: &Frame<'a>, bounds: Option<Rect>) -> Option<(Region, Frame<'a>)> {
    let r = region(ctx, f, bounds)?;
    Some((r, frame_over(f, r)))
}

/// Frame `f` drawing into a context of region `r`'s size (on the calling thread).
fn frame_over<'a>(f: &Frame<'a>, r: Region) -> Frame<'a> {
    let view = Affine::translate((-(r.x as f64), -(r.y as f64))) * f.view;
    let visible = view.inverse().transform_rect_bbox(Rect::new(0.0, 0.0, r.w as f64, r.h as f64));
    Frame { mt: false, exact_pans: true, view, visible, ..*f }
}

/// `pm` (premultiplied) with each pixel scaled by its coverage in `mask` (row-major, `pm`'s size).
fn apply_mask(mut pm: Pixmap, mask: &[u8]) -> Pixmap {
    let scale = |v: u8, m: u8| ((v as u32 * m as u32 + 127) / 255) as u8;
    for (p, &m) in pm.data_mut().iter_mut().zip(mask) {
        (p.r, p.g, p.b, p.a) = (scale(p.r, m), scale(p.g, m), scale(p.b, m), scale(p.a, m));
    }
    pm
}

/// `pm` (premultiplied) with the alpha of each pixel that isn't transparent set to its value in
/// `alpha` (row-major, `pm`'s size) when it has one, in the pixel's own color. Without `raise`, a
/// pixel keeps its own alpha when that is less.
fn with_alpha(mut pm: Pixmap, alpha: &[Option<u8>], raise: bool) -> Pixmap {
    for (p, alpha) in pm.data_mut().iter_mut().zip(alpha) {
        let Some(alpha) = alpha.filter(|&alpha| p.a > 0 && (raise || alpha < p.a)) else { continue };
        let (from, to) = (u32::from(p.a), u32::from(alpha));
        let scale = |v: u8| ((u32::from(v) * to + from / 2) / from).min(to) as u8;
        (p.r, p.g, p.b, p.a) = (scale(p.r), scale(p.g), scale(p.b), alpha);
    }
    pm
}

/// The pixels of region `r` of `pm`.
fn cropped(pm: &Pixmap, r: Region) -> Pixmap {
    let mut out = Pixmap::new(r.w, r.h);
    let (src_w, w) = (pm.width() as usize, r.w as usize);
    for row in 0..r.h as usize {
        let from = (r.y as usize + row) * src_w + r.x as usize;
        out.data_mut()[row * w..(row + 1) * w].copy_from_slice(&pm.data()[from..from + w]);
    }
    out
}

/// The group's own colour from `content` (the group drawn over `backdrop`) and `alone` (drawn
/// over transparency, for its coverage): content = group + (1 − group alpha) × backdrop, all
/// premultiplied.
fn remove_backdrop(mut content: Pixmap, alone: &Pixmap, backdrop: &Pixmap) -> Pixmap {
    for ((c, a), b) in content.data_mut().iter_mut().zip(alone.data()).zip(backdrop.data()) {
        let keep = 255 - a.a as u32;
        let sub = |v: u8, bv: u8| (v as u32).saturating_sub((keep * bv as u32 + 127) / 255).min(a.a as u32) as u8;
        (c.r, c.g, c.b, c.a) = (sub(c.r, b.r), sub(c.g, b.g), sub(c.b, b.b), a.a);
    }
    content
}

/// What a knockout element adds once its knockout shape has erased what was below it: `over` (the
/// element drawn over `backdrop`) less (1 − shape alpha) × `backdrop`, with `shape` the knockout
/// shape, all premultiplied. Each color is kept within the alpha left.
fn inside_shape(mut over: Pixmap, shape: &Pixmap, backdrop: &Pixmap) -> Pixmap {
    for ((o, s), b) in over.data_mut().iter_mut().zip(shape.data()).zip(backdrop.data()) {
        let outside = 255 - s.a as u32;
        let sub = |v: u8, bv: u8| (v as u32).saturating_sub((outside * bv as u32 + 127) / 255);
        let a = sub(o.a, b.a);
        (o.r, o.g, o.b, o.a) = (sub(o.r, b.r).min(a) as u8, sub(o.g, b.g).min(a) as u8, sub(o.b, b.b).min(a) as u8, a as u8);
    }
    over
}
