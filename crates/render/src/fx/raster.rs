use super::entries::{Drawn, Inputs, Made, raster_bytes};
use super::{Affine, Document, EdgeMode, Filter, FilterPrimitive, Frame, Ink, PixelFx, RasterFx, Rect, RenderContext, Vec2, effects, peniko};

pub(super) fn shadow_filter(dx: f64, dy: f64, blur: f64, color: peniko::Color) -> Filter {
    Filter::from_primitive(FilterPrimitive::DropShadowOnly {
        dx: dx as f32,
        dy: dy as f32,
        std_deviation: (blur / 2.0).max(0.0) as f32,
        color,
        edge_mode: EdgeMode::None,
    })
}

/// The layer filter of a drop shadow with Darkness: source paints are adjusted before blur.
pub(super) fn shade_filter(blur: f64) -> Filter {
    Filter::from_primitive(FilterPrimitive::GaussianBlur { std_deviation: (blur / 2.0).max(0.0) as f32, edge_mode: EdgeMode::None })
}

/// What a shadow or glow raster is made from ([`Made::pixels`]): the silhouette's alpha, or its
/// premultiplied RGBA when the shadow takes the object's own colors (Darkness).
pub(super) fn silhouette(pm: &vello_cpu::Pixmap, colored: bool) -> Vec<u8> {
    if colored { pm.data().iter().flat_map(|p| [p.r, p.g, p.b, p.a]).collect() } else { pm.data().iter().map(|p| p.a).collect() }
}

pub(super) fn pcolor(ink: Ink, c: &vectorcraft_doc::color::Color) -> peniko::Color {
    let [r, g, b] = ink.rgb(c);
    peniko::Color::new([r, g, b, 1.0])
}

/// Most pixels the raster of [`Renderer::pixel_content`] holds (a 4K screen's): larger content is
/// cropped to the view when its effects only look nearby, else rendered at a lower resolution.
pub(crate) const PIXEL_BUDGET: f64 = 8.4e6;

/// Most Rasterize effects of one stack that [`Renderer::raster_fx`] draws (the last ones): each
/// draws the content again inside the one after it.
pub(super) const MAX_RASTERIZE: usize = 16;

/// The columns and rows of the image Rasterize `r` makes over `rect` (whole pixels of the image,
/// `line` points wide at the document's raster effects resolution). `None` when the image would
/// hold more than [`PIXEL_BUDGET`] pixels or be wider or taller than [`crate::MAX_RASTER_SIDE`].
pub(super) fn image_size(r: &effects::Rasterize, rect: Rect, line: f64) -> Option<(u16, u16)> {
    let cell = r.cell(line);
    let (cols, rows) = ((rect.width() / cell).round(), (rect.height() / cell).round());
    let side = f64::from(crate::MAX_RASTER_SIDE);
    (cols >= 1.0 && rows >= 1.0 && cols <= side && rows <= side && cols * rows <= PIXEL_BUDGET).then_some((cols as u16, rows as u16))
}

#[cfg(test)]
thread_local! {
    /// How many times a Rasterize has drawn the content before it on this thread.
    pub(crate) static RASTERIZED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Document Raster Effects Settings › Resolution of `doc`, in ppi (1 to 2400; 72 when it isn't a
/// number).
pub(super) fn doc_raster_ppi(doc: &Document) -> f64 {
    doc.raster_ppi()
}

/// The effects [`Renderer::pixel_content`] runs on the content's pixels (those changing the
/// content itself), in stack order.
pub(super) fn content_changing(fx: &&RasterFx) -> bool {
    matches!(fx, RasterFx::Feather { .. } | RasterFx::GaussianBlur { .. } | RasterFx::Pixel(_) | RasterFx::Rasterize(_))
}

/// Whether `fx` places cells, rows, dots, strokes or texture samples on a document or image grid
/// that must be filtered again after a pan by part of a pixel. Smooth noise and filters of each
/// raster pixel's neighborhood do not require that grid.
pub(super) fn grid_dependent(fx: &&RasterFx) -> bool {
    matches!(
        fx,
        RasterFx::Rasterize(_)
            | RasterFx::Pixel(
                PixelFx::ColoredPencil { .. }
                    | PixelFx::Fresco { .. }
                    | PixelFx::SmudgeStick { .. }
                    | PixelFx::PaintDaubs { .. }
                    | PixelFx::PaletteKnife { .. }
                    | PixelFx::Underpainting { .. }
                    | PixelFx::RoughPastels { .. }
                    | PixelFx::AngledStrokes { .. }
                    | PixelFx::Crosshatch { .. }
                    | PixelFx::DarkStrokes { .. }
                    | PixelFx::InkOutlines { .. }
                    | PixelFx::SprayedStrokes { .. }
                    | PixelFx::SumiE { .. }
                    | PixelFx::DiffuseGlow { .. }
                    | PixelFx::Glass { .. }
                    | PixelFx::ConteCrayon { .. }
                    | PixelFx::GraphicPen { .. }
                    | PixelFx::HalftonePattern { .. }
                    | PixelFx::Charcoal { .. }
                    | PixelFx::Reticulation { .. }
                    | PixelFx::ColorHalftone { .. }
                    | PixelFx::Crystallize { .. }
                    | PixelFx::Mezzotint { .. }
                    | PixelFx::Pointillize { .. }
                    | PixelFx::Craquelure { .. }
                    | PixelFx::Grain { .. }
                    | PixelFx::MosaicTiles { .. }
                    | PixelFx::Patchwork { .. }
                    | PixelFx::StainedGlass { .. }
                    | PixelFx::Texturizer { .. }
                    | PixelFx::DeInterlace { .. }
                    | PixelFx::Svg(_)
            )
    )
}

/// Whether the effect with id `id` can give a [`RasterFx`] that [`grid_dependent`] names: false
/// for the listed ids, for plug-in ids and for built-in effects that are not raster effects, and
/// true for every other id, unknown ids included. It does not check visibility; plug-in output is
/// checked with [`super::entries::Reads::plugins`].
pub(super) fn grid_dependent_id(id: &str) -> bool {
    match id {
        "stylize.dropShadow"
        | "stylize.innerGlow"
        | "stylize.outerGlow"
        | "stylize.feather"
        | "blur.gaussian"
        | "artistic.cutout"
        | "artistic.dryBrush"
        | "artistic.filmGrain"
        | "artistic.neonGlow"
        | "artistic.plasticWrap"
        | "artistic.posterEdges"
        | "artistic.sponge"
        | "artistic.watercolor"
        | "blur.radial"
        | "blur.smart"
        | "brushStrokes.accentedEdges"
        | "brushStrokes.spatter"
        | "distort.oceanRipple"
        | "sharpen.unsharpMask"
        | "sketch.basRelief"
        | "sketch.chalkCharcoal"
        | "sketch.chrome"
        | "sketch.notePaper"
        | "sketch.photocopy"
        | "sketch.plaster"
        | "sketch.stamp"
        | "sketch.tornEdges"
        | "sketch.waterPaper"
        | "stylize.glowingEdges"
        | "video.ntscColors" => false,
        _ => !id.starts_with("plugin.") && (effects::is_raster(id) || effects::built_in_effect(id).is_none()),
    }
}

/// Whether a non-raster effect lays out halftone cells or hatch rows in document space.
/// These vector marks require fresh filtering after a pan by part of a pixel.
pub(super) fn vector_grid_dependent_id(id: &str) -> bool {
    matches!(id, effects::addons::halftone::HALFTONE | "stylize.scribble")
}

/// Is the content drawn with hard edges for `chain` into a raster of pixels `px` wide (document
/// units): does it go first through a Rasterize with anti-aliasing off whose pixels are no
/// smaller? (Smaller ones show as the share of each raster pixel they cover, as smooth edges do.)
pub(super) fn hard_edged(chain: &[&RasterFx], px: f64) -> bool {
    matches!(chain.first(), Some(RasterFx::Rasterize(r)) if !r.anti_alias && r.cell(72.0) >= px)
}

/// Whether resampling after a fractional pan can soften hard edges in the input or filtered output.
/// An Outer Glow is hard when its blur sigma at pixel size `px` is below 0.2 raster pixels.
/// Glowing Edges counts as hard at every pixel size.
pub(super) fn hard_after_pan(chain: &[&RasterFx], px: f64) -> bool {
    hard_edged(chain, px) || chain.iter().any(|fx| hard_output(fx, Some(px)))
}

/// Whether `fx` produces flat colors, quantized bands, binary masks or thresholded ink with crisp
/// boundaries. Smart Blur keeps or writes crisp edges in every mode. Watercolor uses Smart Blur
/// to simplify detail while preserving crisp edges.
/// Unsharp Mask skips differences below a positive threshold, creating a jump in the sharpening.
/// Photocopy's narrow tonal ramp and Stamp's one-pixel ramp count as hard boundaries.
/// An Outer Glow keeps its solid silhouette's hard boundary when its blur sigma is below the
/// 0.2 raster pixel cutoff of [`effects::pixel::blur_plane`]. With no pixel size, every Outer Glow
/// counts as hard because its raster scale is unknown. Glowing Edges draws a thin outline whose
/// position depends on the sampling phase, so it counts as hard.
/// The content scan calls this without a pixel size for descendants, appearance items,
/// opacity-mask art and root effects carried by Transform copies. The root's outer effects use
/// the raster chain's pixel size.
fn hard_output(fx: &RasterFx, px: Option<f64>) -> bool {
    match fx {
        RasterFx::OuterGlow { blur, .. } => px.is_none_or(|px| blur / 2.0 / px < 0.2),
        RasterFx::Pixel(
            PixelFx::Cutout { .. }
            | PixelFx::GlowingEdges { .. }
            | PixelFx::PosterEdges { .. }
            | PixelFx::Photocopy { .. }
            | PixelFx::Stamp { .. }
            | PixelFx::SmartBlur { .. }
            | PixelFx::Watercolor { .. },
        ) => true,
        RasterFx::Pixel(PixelFx::UnsharpMask { threshold, .. }) => *threshold > 0.0,
        RasterFx::Pixel(PixelFx::TornEdges { contrast, .. }) => contrast.clamp(0.0, 20.0) >= 18.0,
        _ => false,
    }
}

/// Whether the effect `e` gives an output [`hard_output`] names. Only the listed effects are built
/// to check their merged parameters; none reads a texture. Every visible Glowing Edges counts as
/// hard. Every visible Outer Glow counts as hard because the raster scale of descendants and
/// appearance items is unknown.
pub(super) fn hard_after_pan_effect(e: &vectorcraft_doc::Effect) -> bool {
    matches!(
        e.id.as_str(),
        "stylize.outerGlow"
            | "stylize.glowingEdges"
            | "artistic.cutout"
            | "artistic.posterEdges"
            | "artistic.watercolor"
            | "blur.smart"
            | "sharpen.unsharpMask"
            | "sketch.photocopy"
            | "sketch.stamp"
            | "sketch.tornEdges"
    ) && effects::raster_effects(std::slice::from_ref(e)).iter().any(|fx| hard_output(fx, None))
}

/// How far (document units) from a pixel the content deciding it after `fx` lies, with the
/// document's raster grid lines `line` apart; `None` when anywhere in the object.
pub(super) fn looks_around(fx: &RasterFx, line: f64) -> Option<f64> {
    match fx {
        RasterFx::Feather { radius } | RasterFx::GaussianBlur { radius, .. } => Some(1.5 * radius),
        RasterFx::Pixel(p) => p.reach(line),
        RasterFx::Rasterize(r) => Some(r.reach()),
        _ => Some(0.0),
    }
}

/// The content of an object with Photoshop-style effects as filtered pixels, drawn at
/// (`anchor`'s view position + `rel`) scaled by 1 / `k` (see [`Renderer::pixel_content`]).
pub(crate) struct PixelEntry {
    pub(super) node: Drawn,
    pub(super) linear: [u64; 4],
    pub(super) anchor: vectorcraft_geom::Point,
    pub(super) rel: (f64, f64),
    pub(super) k: f64,
    pub(crate) image: std::sync::Arc<vello_cpu::Pixmap>,
    /// For a raster of the content's whole reach at full size, or at a lower resolution with its
    /// pans kept in [`Self::pan`], `None`: it draws after a pan too. For one cropped to the view,
    /// or another raster made at a lower resolution (of an image kept for one placement, or kept
    /// by a drag), the view and the rect it was made for: it draws only there, so dragging other
    /// art over the object keeps it (a wide blur, or any blur zoomed in, reaches past the pixel
    /// budget).
    pub(super) view: Option<ViewCrop>,
    /// For a raster a drag's frame kept of content cropped to the view, the device pixels (against
    /// the anchor's view position) whose pixels the effects decided with all they look at: the
    /// drag's later frames move the raster with its object while what they show of it lies within
    /// ([`Renderer::move_pixel_content`]). `None` for other rasters.
    pub(super) valid: Option<Rect>,
    /// For a raster of the content's whole reach made at a lower resolution than the view's, the
    /// pans of the view and output it was made through, and the output's linear coefficients. While
    /// the output's linear coefficients stay the same, it draws on whole pixels when both grids pan
    /// by whole pixels ([`panned_exactly_whole`]), its rounded origin matches a fresh render's
    /// floored origin, its scale is bit-identical to a fresh render's, and its size matches a fresh
    /// render's. After other pans it draws resampled at the pan's offset when the frame is a
    /// top-level screen view (`exact_pans` off, `image_mips` on, `precise` and `skip_templates`
    /// off), the output moved with the view ([`panned_together`]), the content is drawn with smooth
    /// edges, no effect depends on a document or image grid ([`grid_dependent`]), renders an image
    /// or gives hard boundaries ([`hard_after_pan`]), including effects on descendants, appearance
    /// items and opacity-mask art, and it has no plug-in effects and reads
    /// no type, images, placed documents, symbols, patterns or brush art. Type is drawn on the
    /// output's pixels, and images can take their nearest pixels. `None` for other rasters.
    pub(super) pan: Option<(Vec2, Vec2, [u64; 4])>,
    /// For such a raster, its pixels resampled to the device pixels of the last frame that drew it,
    /// the view, sampling phase and rect they were made for, and their top-left against the
    /// anchor's view position: a frame they serve copies them ([`Renderer::draw_kept`]). Copies
    /// that alone exceed the cache budget are not made. When the cache exceeds its budget,
    /// [`Renderer::trim_fx_rasters`] goes through the frames least recently drawn first, and
    /// replaces a frame's whole rasters with their view copies before it evicts that frame's
    /// entries.
    pub(super) shown: Option<(ViewCrop, std::sync::Arc<vello_cpu::Pixmap>, (f64, f64))>,
    pub(super) made: Made,
    /// What the content read when the raster was made, with the channels the effects ran on and,
    /// under De-Interlace, the raster resolution.
    pub(super) inputs: Inputs,
    /// Made for the object before it moved ([`Renderer::move_pixel_content`]), or made over
    /// rasters made before their objects moved: only a frame rendered while interacting draws
    /// it.
    pub(super) moved: bool,
    /// How many images in the content failed to decode while the raster was made
    /// ([`crate::paint::decode_failures`]): each frame that draws the raster counts them
    /// again ([`crate::paint::add_decode_failures`]).
    pub(super) failed: u64,
    /// Whether an image in the content failed to draw while the raster was made: each frame that
    /// draws the raster inside opacity-mask art notes it again.
    pub(crate) image_left_out: bool,
    pub(crate) stamp: u64,
}

impl PixelEntry {
    /// The bytes it holds, for [`FX_RASTER_BUDGET`].
    pub(crate) fn bytes(&self) -> usize {
        raster_bytes(&self.image) + self.shown.as_ref().map_or(0, |(_, copy, _)| raster_bytes(copy)) + self.made.bytes()
    }

    /// For a raster of the whole content at a lower resolution, whether it draws in frame `f`,
    /// whose own raster of the content would be made at scale `k`, `w` × `h` pixels, with its
    /// top-left at (`x0`, `y0`) device pixels, and drawn with smooth edges when `smooth`, under the
    /// rules of [`Self::pan`]. Fractional pans require no effect in the current chain (`grid`) or
    /// on the content's objects, appearance items or opacity-mask art
    /// ([`super::entries::Reads::grid`]) to depend on a document or image grid, and require no
    /// hard boundaries or plug-in effects, whose output can carry grid-dependent effects. All
    /// offscreen input frames refuse fractional reuse throughout their descendants. The frame's
    /// own raster must also require a lower resolution.
    pub(super) fn draws_after_pan(&self, f: &Frame, k: f64, (w, h): (f64, f64), (x0, y0): (f64, f64), smooth: bool, grid: bool) -> bool {
        let (view, output) = (f.view, f.output);
        let Some((pan, output_pan, output_linear)) = self.pan else { return false };
        if output_linear != linear_key(output) {
            return false;
        }
        if !on_grid(pan, output_pan, view, output) {
            // A screen view resamples the raster at the pan's offset when the output moved with the
            // view and a fresh raster still requires a lower resolution. Region output, previews
            // and offscreen input require exact pans. Hard edges, type, images taking their nearest
            // pixels and grid-dependent effects depend on the grid a fresh render draws on.
            let reads = self.inputs.reads;
            return k < 1.0
                && f.opts.image_mips
                && !f.opts.precise
                && !f.opts.skip_templates
                && !f.exact_pans
                && smooth
                && !grid
                && !reads.text
                && !reads.grid
                && !reads.plugins
                && !reads.images
                && panned_together(pan, output_pan, view, output);
        }
        let p = view * self.anchor;
        self.k.to_bits() == k.to_bits()
            && f64::from(self.image.width()) == w
            && f64::from(self.image.height()) == h
            && (p.x + self.rel.0).round() == x0
            && (p.y + self.rel.1).round() == y0
    }

    /// The device position of its top-left in a frame through `view` onto `output` that draws
    /// it: on the nearest whole pixel, except for a raster of the whole content at a lower
    /// resolution after a pan by part of a pixel ([`on_grid`]).
    pub(super) fn top_left(&self, view: Affine, output: Affine) -> (f64, f64) {
        let p = view * self.anchor;
        let (x, y) = (p.x + self.rel.0, p.y + self.rel.1);
        if self.pan.is_none_or(|(pan, output_pan, _)| on_grid(pan, output_pan, view, output)) { (x.round(), y.round()) } else { (x, y) }
    }
}

/// Have `view` and `output` both panned by whole device pixels from a view whose pan was `pan` and
/// an output whose pan was `output_pan` ([`panned_exactly_whole`])?
fn on_grid(pan: Vec2, output_pan: Vec2, view: Affine, output: Affine) -> bool {
    panned_exactly_whole(pan, view) && panned_exactly_whole(output_pan, output)
}

/// Is `view` panned by whole device pixels from a view whose pan was `pan`?
pub(super) fn panned_whole(pan: Vec2, view: Affine) -> bool {
    let d = view.translation() - pan;
    (d - Vec2::new(d.x.round(), d.y.round())).hypot() < 1e-6
}

/// Is `view` panned by whole device pixels from `pan`, allowing floating-point rounding
/// with a tolerance between 1e-9 and 1e-6 device pixels per axis and a combined error
/// below 1e-6 device pixels, as required by [`panned_whole`]?
pub(super) fn panned_exactly_whole(pan: Vec2, view: Affine) -> bool {
    let at = view.translation();
    let whole = |a: f64, b: f64| {
        let d = b - a;
        (d - d.round()).abs() <= (f64::EPSILON * 64.0 * (a.abs() + b.abs())).clamp(1e-9, 1e-6)
    };
    panned_whole(pan, view) && whole(pan.x, at.x) && whole(pan.y, at.y)
}

/// Have `view` and `output` moved by the same document offset from a view whose pan was `pan`
/// and an output whose pan was `output_pan`, each with the zoom and rotation it has now?
fn panned_together(pan: Vec2, output_pan: Vec2, view: Affine, output: Affine) -> bool {
    let then = output.with_translation(output_pan) * view.with_translation(pan).inverse();
    let now = output * view.inverse();
    (then.translation() - now.translation()).hypot() < 1e-6
}

/// The four linear coefficients of `view` (zoom and rotation, not the pan), as cache keys.
pub(crate) fn linear_key(view: Affine) -> [u64; 4] {
    let c = view.as_coeffs();
    [c[0].to_bits(), c[1].to_bits(), c[2].to_bits(), c[3].to_bits()]
}

/// The pan of the view a raster was cropped for, or made at a lower resolution than the view's, and
/// the device-pixel rect it was made for in that view: the frame's, or around it the margin of
/// [`pan_margin`] ([`PixelEntry::view`], [`ShadowEntry::view`]). Resampled view copies also record
/// the subpixel phase of the source placement.
#[derive(Clone, Copy, Debug)]
pub(super) struct ViewCrop {
    pan: Vec2,
    screen: Rect,
    phase: Option<(f64, f64)>,
}

impl ViewCrop {
    pub(super) fn of(view: Affine, screen: Rect) -> Self {
        Self { pan: view.translation(), screen, phase: None }
    }

    /// The view crop of a copy sampled with its source placed at `at` device pixels.
    pub(super) fn sampled(view: Affine, screen: Rect, at: (f64, f64)) -> Self {
        Self { phase: Some((at.0.rem_euclid(1.0), at.1.rem_euclid(1.0))), ..Self::of(view, screen) }
    }

    /// Whether the crop serves this frame and its source has the same subpixel placement.
    pub(super) fn serves_sampled(&self, view: Affine, screen: Rect, at: (f64, f64)) -> bool {
        self.serves(view, screen) && self.phase == Some((at.0.rem_euclid(1.0), at.1.rem_euclid(1.0)))
    }

    /// Whether an exact-pan frame can draw this crop: an unsampled crop or a copy sampled with
    /// its source on whole pixels, including copies kept alone after trimming.
    pub(super) fn allows_exact_pans(&self) -> bool {
        self.phase.is_none_or(|phase| phase == (0.0, 0.0))
    }

    /// Does the raster draw in a frame through `view` (of the same zoom and rotation) onto
    /// `screen`? When the view is panned by whole pixels and the frame's rect, panned back, lies
    /// within the one the raster was made for: the same pixels in the same places, as when a frame
    /// is drawn again only in a part of it. Resampled copies require an exact whole-pixel delta
    /// so the rounding tolerance cannot move their sampling phase after cache trimming.
    pub(super) fn serves(&self, view: Affine, screen: Rect) -> bool {
        let d = view.translation() - self.pan;
        let whole = Vec2::new(d.x.round(), d.y.round());
        let s = screen - whole;
        (self.phase.is_none() || d == whole)
            && panned_whole(self.pan, view)
            && s.x0 >= self.screen.x0
            && s.y0 >= self.screen.y0
            && s.x1 <= self.screen.x1
            && s.y1 <= self.screen.y1
    }

    /// The rect the raster was made for, in the device pixels of a frame through `view` that it
    /// serves ([`Self::serves`]).
    pub(super) fn served(&self, view: Affine) -> Rect {
        let d = view.translation() - self.pan;
        self.screen + Vec2::new(d.x.round(), d.y.round())
    }
}

/// How far (device pixels, on each side) past a `w` × `h` view a raster cropped to it, and `m`
/// pixels around that, is made when it is made again at the same zoom and rotation, so that later
/// pans of up to that many pixels draw it: the most that keeps the raster within `budget` pixels and
/// `side` pixels a side, with two pixels to spare for rounding, and at most half the view's longer
/// side. 0 when the view and the `m` pixels around it alone leave no room.
pub(super) fn pan_margin((w, h): (f64, f64), m: f64, budget: f64, side: f64) -> f64 {
    let (a, b) = (w + 2.0 * m, h + 2.0 * m);
    // The largest `e` with (a + 2e) × (b + 2e) within the budget, less two pixels for the rounding
    // of the raster's edges to whole pixels.
    let e = (((a - b).powi(2) + 4.0 * budget).sqrt() - (a + b)) / 4.0 - 2.0;
    // (Also for a view or spread that isn't a number.)
    if !e.is_finite() {
        return 0.0;
    }
    e.min((side - a.max(b)) / 2.0 - 2.0).min(w.max(h) / 2.0).floor().max(0.0)
}

/// Most pixels a raster of [`Renderer::pixel_content`] or [`Renderer::with_filters`] holds while
/// [`crate::RenderOptions::dragging`] (a 1000 × 1000 raster's), when the frame does not draw a raster
/// kept from an earlier frame instead (#2558).
pub(super) const DRAG_PIXEL_BUDGET: f64 = 1.0e6;

/// The scale (raster pixels a device pixel) for content of `rw` × `rh` device pixels that would
/// render at scale `k`, when a drag lowers it to stay within [`DRAG_PIXEL_BUDGET`]; `None` when it
/// does not (`dragging` off, or content within the budget at `k`).
pub(super) fn drag_scale(dragging: bool, (rw, rh): (f64, f64), k: f64) -> Option<f64> {
    let d = (DRAG_PIXEL_BUDGET / (rw * rh)).sqrt();
    (dragging && d < k).then_some(d)
}

/// The raster a shadow or glow blurred by `blur` device pixels is filtered in, for content
/// reaching `reach` (device pixels) in a view of `screen` pixels: (left, top, width, height,
/// scale). It covers what of the reach can show in the view, the blur's spread around it
/// included, at `scale` raster pixels a device pixel: 1, or less to stay within
/// [`PIXEL_BUDGET`]. At a high zoom the spread of a wide blur is tens of thousands of pixels a
/// side, whatever the size of the view (#1706). `None`: nothing to draw.
pub(super) fn filter_region(reach: Rect, screen: (u16, u16), blur: f64) -> Option<(f64, f64, u16, u16, f64)> {
    filter_region_within(reach, screen, blur, PIXEL_BUDGET)
}

/// The region [`filter_region`] returns, within `budget` pixels instead of [`PIXEL_BUDGET`].
pub(super) fn filter_region_within(reach: Rect, screen: (u16, u16), blur: f64, budget: f64) -> Option<(f64, f64, u16, u16, f64)> {
    // 3σ of the Gaussian (σ = blur / 2) in pixels, plus a pixel of antialiasing.
    let spread = blur.max(0.0) * 1.5 + 2.0;
    let screen = Rect::new(0.0, 0.0, f64::from(screen.0), f64::from(screen.1)).inflate(spread, spread);
    let r = reach.inflate(spread, spread).intersect(screen);
    let (x0, y0) = (r.x0.floor(), r.y0.floor());
    let (rw, rh) = (r.x1.ceil() - x0, r.y1.ceil() - y0);
    // (Also false for a reach or a blur that isn't a number.)
    if !(rw >= 1.0 && rh >= 1.0 && rw.is_finite() && rh.is_finite()) {
        return None;
    }
    let side = f64::from(u16::MAX);
    let k = (budget / (rw * rh)).sqrt().min(side / rw).min(side / rh).min(1.0);
    let (w, h) = ((rw * k).floor().clamp(1.0, side), (rh * k).floor().clamp(1.0, side));
    Some((x0, y0, w as u16, h as u16, k))
}

/// Draw `image` with its top-left at (`x`, `y`) device pixels, `1 / k` device pixels a pixel.
pub(super) fn draw_scaled(ctx: &mut RenderContext, image: std::sync::Arc<vello_cpu::Pixmap>, (x, y): (f64, f64), k: f64) {
    let (w, h) = (image.width() as f64, image.height() as f64);
    ctx.set_transform(Affine::translate((x, y)) * Affine::scale(1.0 / k));
    // On whole pixels at full size the cheapest sampler is exact.
    let quality = if k < 1.0 { peniko::ImageQuality::Medium } else { peniko::ImageQuality::Low };
    let sampler = peniko::ImageSampler { quality, ..Default::default() };
    // The raster maps 1:1 onto the rect: a paint transform left by an earlier fill (a pattern,
    // radial or freeform gradient) would resample it (#1536).
    ctx.reset_paint_transform();
    ctx.set_paint(vello_cpu::Image { image: vello_cpu::ImageSource::Pixmap(image), sampler });
    ctx.fill_rect(&Rect::new(0.0, 0.0, w, h));
    ctx.set_transform(Affine::IDENTITY);
}

/// Draw `image` with its pixels placed by `xf` (pixels to device pixels). On whole pixels at full
/// size it is drawn as [`draw_scaled`] draws it.
pub(super) fn draw_placed(ctx: &mut RenderContext, image: std::sync::Arc<vello_cpu::Pixmap>, xf: Affine) {
    let [a, b, c, d, e, f] = xf.as_coeffs();
    let near = |v: f64, to: f64| (v - to).abs() < 1e-6;
    if near(a, 1.0) && near(b, 0.0) && near(c, 0.0) && near(d, 1.0) && near(e, e.round()) && near(f, f.round()) {
        return draw_scaled(ctx, image, (e.round(), f.round()), 1.0);
    }
    let (w, h) = (image.width() as f64, image.height() as f64);
    ctx.set_transform(xf);
    let sampler = peniko::ImageSampler { quality: peniko::ImageQuality::Medium, ..Default::default() };
    ctx.reset_paint_transform();
    ctx.set_paint(vello_cpu::Image { image: vello_cpu::ImageSource::Pixmap(image), sampler });
    ctx.fill_rect(&Rect::new(0.0, 0.0, w, h));
    ctx.set_transform(Affine::IDENTITY);
}
