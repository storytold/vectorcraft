use std::collections::HashSet;
use std::sync::OnceLock;

use vectorcraft_doc::{Node, NodeKind, TraceView};

use super::geometry::region_pixels;
use super::{Arc, NodeId, Rect, encode, proof};

/// Largest raster an export may ask [`Renderer::render_region`] for, per side. The CPU rasteriser
/// addresses at most `u16::MAX` pixels per side (and panics at that edge).
pub const MAX_RASTER_SIDE: u32 = 32_768;

/// Largest side of a render context the renderer makes. The CPU rasteriser keeps pixel positions
/// in `u16` and overflows near `u16::MAX` (its tile and bucket arithmetic rounds past it), so
/// contexts stay within the side raster exports are limited to.
pub(crate) const MAX_CONTEXT_SIDE: u32 = MAX_RASTER_SIDE;

/// Largest raster an export may ask for in total: 24576 × 32768 (3 GiB of RGBA pixels, within the
/// 4 GiB that TIFF and BMP address), or [`BASE_RASTER_PIXELS`] where the address space is 32-bit, as
/// on the web. The computer's memory can set a lower limit ([`raster_pixel_limit`]).
pub const MAX_RASTER_PIXELS: u64 = if cfg!(target_pointer_width = "64") { 3 << 28 } else { BASE_RASTER_PIXELS };

/// The total every computer may ask for, whatever its memory (16384², 1 GiB of RGBA pixels).
const BASE_RASTER_PIXELS: u64 = 1 << 28;

/// Estimated peak bytes per pixel of an export: the picture, the renderer's buffers and the encoder's
/// copies. Exports of 300 to 450 megapixels peaked at 13 to 19. The pictures of groups drawn offscreen,
/// such as those with an opacity mask, are not counted: each one as large as the page adds up to 4 bytes
/// per pixel until the context that holds it is rendered ([`crate::Renderer::render_queued`]).
pub(crate) const EXPORT_PEAK_BYTES: u64 = 20;

/// [`EXPORT_PEAK_BYTES`] of a PSD, which also holds its planes, inks and layers: exports of 300
/// megapixels peaked at 25 (RGB) and 36 (CMYK).
pub(crate) const PSD_PEAK_BYTES: u64 = 40;

/// The most pixels an export that peaks at `peak_bytes` per pixel may have on a computer with
/// `memory` bytes: what fits in three quarters of it, the rest left to the system and the open
/// documents, between [`BASE_RASTER_PIXELS`] and [`MAX_RASTER_PIXELS`]. The lower of the two where
/// the memory isn't known.
pub(crate) fn raster_pixel_limit(memory: Option<u64>, peak_bytes: u64) -> u64 {
    memory.map_or(BASE_RASTER_PIXELS, |m| (m / 4 * 3 / peak_bytes).clamp(BASE_RASTER_PIXELS, MAX_RASTER_PIXELS))
}

/// An error when `w` × `h` pixels exceed [`MAX_RASTER_SIDE`] or, for an export that peaks at
/// `peak_bytes` per pixel, what this computer's memory allows ([`raster_pixel_limit`]).
pub(crate) fn check_raster_size(w: u32, h: u32, peak_bytes: u64) -> Result<(), String> {
    check_raster_memory(w, h, peak_bytes, memory())
}

/// This computer's memory ([`crate::installed_memory`]), read once.
fn memory() -> Option<u64> {
    static MEMORY: OnceLock<Option<u64>> = OnceLock::new();
    *MEMORY.get_or_init(crate::installed_memory)
}

/// [`check_raster_size`] on a computer with `memory` bytes. The error names that computer's limit,
/// whether a side or the total is too large.
pub(crate) fn check_raster_memory(w: u32, h: u32, peak_bytes: u64, memory: Option<u64>) -> Result<(), String> {
    let limit = raster_pixel_limit(memory, peak_bytes);
    if w <= MAX_RASTER_SIDE && h <= MAX_RASTER_SIDE && u64::from(w) * u64::from(h) <= limit {
        return Ok(());
    }
    Err(format!(
        "the image would be {w} × {h} pixels; raster exports are limited to {MAX_RASTER_SIDE} pixels per side and {} megapixels: lower the scale or resolution",
        limit / 1_000_000
    ))
}

/// Largest image drawn in tiles ([`needs_tiles`]): a byte for each pixel of the 4 GiB that TIFF
/// addresses, or [`BASE_RASTER_PIXELS`] where the address space is 32-bit. The computer's memory can
/// set a lower limit ([`check_tiled_memory`]).
const MAX_TILED_PIXELS: u64 = if cfg!(target_pointer_width = "64") { u32::MAX as u64 } else { BASE_RASTER_PIXELS };

/// Estimated peak bytes per pixel of an export drawn in tiles, which holds the file and not the
/// picture: a byte for a grey pixel stored as it is, and the room a compressed file takes as it
/// grows.
const TILED_PEAK_BYTES: u64 = 3;

/// Whether an image of `w` × `h` pixels is too large to draw in one piece on every computer. The
/// computer's memory is left out of it, so that a file is the same whichever computer writes it.
pub(crate) fn needs_tiles(w: u32, h: u32) -> bool {
    w > MAX_RASTER_SIDE || h > MAX_RASTER_SIDE || u64::from(w) * u64::from(h) > BASE_RASTER_PIXELS
}

/// An error when an image of `w` × `h` pixels drawn in tiles is larger than this computer's memory
/// allows beside `held` bytes of other files of the same export.
pub(crate) fn check_tiled_size(w: u32, h: u32, held: u64) -> Result<(), String> {
    check_tiled_memory(w, h, held, memory())
}

/// [`check_tiled_size`] on a computer with `memory` bytes: as [`raster_pixel_limit`], three quarters
/// of it may be used, [`BASE_RASTER_PIXELS`] are always allowed for an image on its own, and no more
/// than those where the memory isn't known. An image that would fit without the other files says so.
pub(crate) fn check_tiled_memory(w: u32, h: u32, held: u64, memory: Option<u64>) -> Result<(), String> {
    let limit = |held: u64| {
        let least = if held == 0 { BASE_RASTER_PIXELS } else { 0 };
        memory.map_or(BASE_RASTER_PIXELS, |m| ((m / 4 * 3).saturating_sub(held) / TILED_PEAK_BYTES).clamp(least, MAX_TILED_PIXELS))
    };
    let pixels = u64::from(w) * u64::from(h);
    if pixels <= limit(held) {
        return Ok(());
    }
    if pixels <= limit(0) {
        return Err(format!(
            "the images would not fit in this computer's memory together (one is {w} × {h} pixels): export fewer artboards at a time, or lower the scale or resolution"
        ));
    }
    let limit = limit(0);
    Err(format!(
        "the image would be {w} × {h} pixels; grayscale TIFF exports are limited to {} megapixels: lower the scale or resolution",
        limit / 1_000_000
    ))
}

/// Pixel size of `region` rendered at `scale` (as [`Renderer::render_region`] rounds it), or an error
/// when it exceeds [`MAX_RASTER_SIDE`], [`MAX_RASTER_PIXELS`] or what this computer's memory allows.
/// Raster exports check this first, because the renderer can only clamp (wrong picture) or fail
/// (abort) at those sizes.
pub fn raster_size(region: Rect, scale: f64) -> Result<(u32, u32), String> {
    if !(scale.is_finite() && scale > 0.0) {
        return Err(format!("invalid scale {scale}"));
    }
    let (w, h) = region_pixels(region, scale);
    check_raster_size(w, h, EXPORT_PEAK_BYTES)?;
    Ok((w, h))
}

/// Rendering options.
#[derive(Clone, Debug, PartialEq)]
pub struct RenderOptions {
    /// Outline (wireframe) view: 1 px black paths, no paint.
    pub outline: bool,
    /// Pasteboard color behind everything (straight-alpha RGBA8); `None` = transparent.
    pub background: Option<[u8; 4]>,
    /// Draw artboards as white rectangles (screen view). Export sets this to false.
    pub artboards: bool,
    /// Objects not to draw (e.g. the layers and fold lines the Fold Preview's print leaves out).
    pub hidden: HashSet<NodeId>,
    /// Draw the layers as their Layer Options show them on screen: Preview off in outline, Dim
    /// Images fading their images (a template layer's too), a template in Preview in Outline view.
    pub dim_templates: bool,
    /// Soft proof / separations preview (see [`proof`]).
    pub proof: Option<proof::ProofSetup>,
    /// Show the actual ink color when one plate is visible in Separations Preview.
    pub color_single_plate: bool,
    /// Overprint Preview (see [`proof`] for what overprints).
    pub overprint_preview: bool,
    /// Trim View: clip the artwork to the artboards (nothing on the pasteboard is drawn).
    pub trim: bool,
    /// Leave template layers and guides out (exports and thumbnails: they're aids to drawing, not
    /// artwork).
    pub skip_templates: bool,
    /// View › Hide Template: template layers left out of the screen view (guides stay).
    pub hide_templates: bool,
    /// View › Hide Guides: paths made into guides left out of the screen view. Exports use
    /// `skip_templates`, which independently leaves both templates and guides out.
    pub hide_guides: bool,
    /// Pattern editing mode's tile edge and swatch bounds colour (Object → Pattern → Tile Edge
    /// Color), RGB.
    pub tile_edge: [u8; 3],
    /// Colour and style of the paths made into guides (Preferences › Guides & Grid, as the ruler
    /// guides the UI draws): RGB, and whether they are dotted.
    pub guide: ([u8; 3], bool),
    /// View Opacity Mask (Alt-click the mask thumbnail): instead of the artwork, show this object's
    /// opacity mask alone as its coverage in greyscale (white = opaque, black = transparent).
    pub mask_view: Option<NodeId>,
    /// Screen view: highlight substituted fonts and glyphs, as Preferences › Type and Document
    /// Setup ask.
    pub highlight_substitutions: bool,
    /// Screen view: Preferences › Type › Highlight Substituted Fonts. Pink behind text drawn in a
    /// substitute for a missing font, in every document (on by default).
    pub highlight_substituted_fonts: bool,
    /// Screen view: Preferences › Type › Highlight Alternate Glyphs. Pink behind glyphs OpenType
    /// features substituted (ligatures, contextual forms), not Document Setup's missing-glyph
    /// highlights.
    pub highlight_alternate_glyphs: bool,
    /// Edge smoothing (raster export option).
    pub anti_alias: AntiAlias,
    /// Screen view: placed documents draw from cached bitmaps made in the background (see
    /// [`placed_document`]); off, they draw exactly, read when needed.
    pub progressive_placed: bool,
    /// Screen view: Image Trace objects draw as their View asks (outlines, the source image…);
    /// off, they draw their tracing result, as exports and printing do.
    pub trace_views: bool,
    /// Screen view with `trace_views` on: the Image Trace objects drawn with the Source Image view
    /// for this render only, whatever View they have (the Image Trace panel's eye button, while it
    /// is held down).
    pub trace_source: Option<Arc<Vec<NodeId>>>,
    /// Images are sampled smoothly when scaled or rotated; off, each pixel takes its nearest image
    /// pixel (Pixel Preview with File Handling › Display Bitmaps as Anti-aliased Images off).
    pub smooth_images: bool,
    /// Screen view: with `smooth_images` off, only images drawn at their size or larger keep hard
    /// pixels. Images drawn smaller and the tiles of patterns are sampled smoothly.
    pub smooth_shrunk_images: bool,
    /// A black-and-white colorized image (a 1-bit image mask) drawn magnified from its full pixels
    /// keeps them hard, as a RIP prints it, whatever `smooth_images`; off, it is drawn as other
    /// images are, and so is an image marked [`vectorcraft_doc::NodeExtras::pixelated`]. Images
    /// stacked on one pixel grid follow their stack's rule either way.
    /// Import comparison can pair an editable mask with a flattened image, or a pixelated image
    /// of the page with the layers' image, which isn't marked; it turns this off to sample both
    /// representations consistently.
    pub hard_image_masks: bool,
    /// Screen view in isolation mode: the isolated group, layer or single object. Everything around
    /// it draws dimmed ([`Self::isolation_dim`]), except while an opacity mask is edited.
    pub isolated: Option<NodeId>,
    /// Opacity (`0.0..=1.0`) for artwork outside the isolated container when [`Self::isolated`] is
    /// `Some`. Defaults to [`ISOLATION_DIM`] (`0.5`). Applies in both Preview and Outline modes.
    pub isolation_dim: f32,
    /// Screen view with [`Self::isolated`]: the art that clipping paths hide of the isolated object
    /// draws dimmed ([`Self::isolation_dim`]) over the page.
    pub clipped_art_in_isolation: bool,
    /// Outline the clipping paths when [`Self::clipped_art_in_isolation`] shows the art they hide.
    pub clipped_art_outlines: bool,
    /// Composite in floating point (exports): translucent art over opaque art comes out exactly
    /// opaque, where 8-bit compositing leaves alpha 254 on some anti-aliased edges (#787). Off,
    /// the faster 8-bit pipeline (the canvas).
    pub precise: bool,
    /// Exports: Art Optimized edges are supersampled ([`supersample_factor`]): the art is drawn
    /// with hard edges at several times the size and averaged down, so shapes that meet edge to
    /// edge leave no seam of the background between them (#983). Paths and strokes thinner than a
    /// pixel of the larger drawing are drawn a pixel thick there, so none is lost. Off, edges are
    /// smoothed shape by shape (the canvas).
    pub supersample: bool,
    /// With [`Self::supersample`]: the art is drawn as finely as its images need, as a frame drawn
    /// by ink planes is, also when this one isn't. Parts of one picture that are drawn apart and
    /// then combined (a spot ink's plate, drawn in RGB, and the process colors of a CMYK document)
    /// then sample the same art.
    pub fine_images: bool,
    /// With [`Self::supersample`]: draw `k` times wider and taller, when that fits, instead of
    /// choosing a factor. An export drawn in parts that make one picture (a PSD's merged image and
    /// its layers) gives every part the factor of the whole.
    pub supersample_by: Option<u32>,
    /// Screen views: an image drawn at half its size or smaller samples a copy shrunk by halves
    /// (box-filtered from the full image, kept with the decoded images), so the full image needn't
    /// stay in memory or be sampled. Off, images always sample their full pixels (exports).
    pub image_mips: bool,
    /// Screen views: an image whose pixels can't be decoded draws as a light gray box crossed
    /// from corner to corner. Off, it draws nothing (exports, which report it instead).
    pub mark_undecoded_images: bool,
    /// Screen views that must render quickly (the canvas's low-resolution fill): an image object
    /// draws from pixels the shared store already holds for it: the mip
    /// [`RenderOptions::image_mips`] would draw if the store holds it, else the nearest finer one,
    /// else the nearest coarser one. An image object the store holds no pixels of draws as a
    /// light gray box, not crossed, unless the store notes it as undecodable: then it draws as it
    /// does with this option off ([`RenderOptions::mark_undecoded_images`]). No image object is decoded and
    /// no mip of one is made. Off, image objects are decoded as they are drawn.
    pub kept_images_only: bool,
    /// Screen views while an interaction is in progress (a drag, a dialog's preview): an object
    /// whose content only moved since an earlier frame draws its cached drop shadows, outer glows
    /// and filtered content from the rasters made then, at the nearest whole pixel, without
    /// running the effects again (see `fx`). Off, no raster made that way, or made over one, is
    /// drawn: the effects run again.
    pub interacting: bool,
    /// Screen views during a tool's drag on the canvas: the renderer draws filtered content within
    /// `fx::DRAG_PIXEL_BUDGET` pixels, at a lower resolution where it would need more, unless it
    /// can draw the content from a raster kept from an earlier frame. With [`Renderer::threads`]
    /// above 0 it does the same for drop shadows, outer glows and inner glows. No raster made that
    /// way is kept (see `fx`). Off, they render as in a still frame.
    pub dragging: bool,
    /// Screen views while a 3D and Materials panel control is dragged: 3D effects in Render
    /// Settings › Rendered draw their image at Low quality (one sample a pixel and draft shadow
    /// maps). Off, each draws at the quality it holds, as exports and printing do.
    pub three_d_draft: bool,
    /// Appearance of Black's Rich Black: pure CMYK black (black ink alone at 100%) shows as RGB
    /// black. Off, it shows through the CMYK profile, a dark grey, as other colours do.
    pub rich_black: bool,
    /// Dashed strokes draw as solid lines, without their dashes (the Navigator's Draw Dashed Lines
    /// as Solid Lines). Off, they draw their dashes.
    pub solid_dashes: bool,
    /// Raster effect images of one object that [`crate::casts_alone`] accepts: only the drop shadows
    /// and outer glows it paints below all its art draw (its own, and those of its lowest fill or
    /// stroke that draws), and the art does not. Off, everything draws.
    pub shadows_only: bool,
    /// Exports, printing and the images of raster effects: an Effect › Rasterize image of more than
    /// 8.4 million pixels, up to 64 million and at most 32,768 pixels wide, is drawn on its own grid
    /// in bands, except while interacting or dragging. Each row of the output raster must read at
    /// most 8.4 million image pixels. Up to 32 bands draw at most 128 million pixels in total,
    /// with each band at most 32,768 pixels on a side. Each drawing of the export has its own symbol
    /// and image-stack allowances, as does each pattern tile. The bands of a drawing or ink plane
    /// share an allowance of 256 million pixels, those in its pattern tiles included. Both ink passes
    /// of a transparent Bitmap are charged to it, each starting with the same pixels left, so the last
    /// such Bitmap can go past it. The live and coverage draws of a transparent Bitmap
    /// ([`Self::coverage_opacity`]) are charged alike, and the work of the transparent Bitmaps inside it
    /// that only the coverage draw repeats is charged after both. When this is off, past a limit, or
    /// when a band meets an incomplete opacity mask or is denied work, the image uses the drawing's
    /// resolution and the allowances it had before its bands. A completed banded image charges the
    /// drawing for one draw. Repeated and discarded bands can spend one extra allowance of each kind
    /// per drawing or tile. Once either is spent, later large images use that drawing's resolution.
    /// Skipped or discarded eligible bands increment [`crate::rasterize_band_fallbacks`] so the
    /// export can warn when the image uses the drawing's resolution.
    /// A larger Rasterize inside one drawn in bands is made from the art drawn at the band's resolution.
    pub rasterize_bands: bool,
    /// Draw positive object and paint opacity at full strength with Normal blending.
    /// Opacity masks keep their luminance, and transparent Bitmaps keep their live cutoff.
    pub coverage_opacity: bool,
    /// Draw the art as it is, and plan its Rasterize bands as [`Self::coverage_opacity`] does, so that
    /// both draws make the same images in bands when they near the allowance of band pixels. A
    /// pattern tile painted both inside and outside a transparent Bitmap is drawn and charged for each,
    /// and a transparent Bitmap that uses the drawing's resolution draws and charges its art twice.
    pub coverage_bands: bool,
    /// The most art that live objects and effects make that a frame draws, in path elements and with
    /// 16 for each object. The frame leaves out such art past it, and counts what it left out
    /// ([`crate::made_art_left_out`]). The object that reaches the limit is drawn whole, and
    /// so are the pieces of a mesh-warped image that are drawn as one; pieces with a blend mode or
    /// opacity of their own are left out one by one. Each pattern tile has a limit of its own, and one
    /// kept from an earlier frame counts nothing. `None` draws all of the art.
    pub made_art: Option<u64>,
}

impl RenderOptions {
    /// The options of a preview that stands for what the canvas shows, such as a thumbnail in a panel: the defaults,
    /// with pure CMYK black as the canvas shows it ([`crate::rich_black_on_screen`]). A picture kept between frames has
    /// that setting in its key, and a job that draws one later gets the options made when it was asked for.
    pub fn for_preview() -> Self {
        Self { rich_black: crate::rich_black_on_screen(), ..Self::default() }
    }

    /// The options of [`crate::Renderer::render_region`] for such a preview ([`Self::for_preview`]), transparent or on
    /// white.
    pub fn for_region_preview(white: bool) -> Self {
        Self { rich_black: crate::rich_black_on_screen(), ..crate::renderer::region_options(white) }
    }

    /// The options that decide how images are sampled, for the keys of pixels kept between frames.
    pub(crate) fn image_smoothing(&self) -> (bool, bool) {
        (self.smooth_images, self.smooth_shrunk_images)
    }

    /// Whether an image drawn with `m` (image pixels → device pixels) is sampled smoothly.
    pub(crate) fn smooths_image(&self, m: craft_geom::Affine) -> bool {
        self.smooth_images || (self.smooth_shrunk_images && !crate::images::magnified(m))
    }

    /// The Image Trace view this render uses for a group.
    pub fn trace_view(&self, n: &Node) -> TraceView {
        if !self.trace_views || self.outline || !matches!(n.kind, NodeKind::Group { clip: false, .. }) {
            return TraceView::Result;
        }
        match &self.trace_source {
            Some(ids) if n.extras().trace.is_some() && ids.contains(&n.id) => TraceView::Source,
            _ => n.trace_view(),
        }
    }

    /// The Outline state inside a layer, including its Layer Options.
    pub fn layer_outline(&self, n: &Node) -> bool {
        crate::placed_document::LayerMode { options: self.dim_templates && !self.skip_templates, outline: self.outline, images: false }
            .inside(n)
            .map_or(self.outline, |mode| mode.outline)
    }

    /// The source image the trace view draws, including a hidden source.
    pub fn trace_view_source<'a>(&self, n: &'a Node) -> Option<&'a Arc<Node>> {
        let view = self.trace_view(n);
        if !view.shows_source() {
            return None;
        }
        let source = n.children()?.first()?;
        let NodeKind::Image(im) = &source.kind else { return None };
        if view == TraceView::Split {
            let at = f64::from(im.width) * n.trace_split();
            let det = im.xf.determinant();
            if at <= 0.0 || im.height == 0 || !det.is_finite() || det.abs() < 1e-12 {
                return None;
            }
        }
        Some(source)
    }

    /// The image transform and the image-space rectangle left of the divider in a Split view.
    pub fn trace_split_source(&self, n: &Node) -> Option<(craft_geom::Affine, Rect)> {
        if self.trace_view(n) != TraceView::Split {
            return None;
        }
        let NodeKind::Image(im) = &self.trace_view_source(n)?.kind else { return None };
        let left = Rect::new(0.0, 0.0, f64::from(im.width) * n.trace_split(), f64::from(im.height));
        Some((im.xf, left))
    }

    /// Whether Rasterize bands are planned as for a coverage draw.
    pub(crate) fn plans_coverage(&self) -> bool {
        self.coverage_opacity || self.coverage_bands
    }
}

/// The opacity of the art around an isolated group or layer.
pub const ISOLATION_DIM: f32 = 0.5;

/// How edges are rasterized (raster export option).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AntiAlias {
    /// Hard edges: a pixel is painted when a path, text or image covers at least half of it.
    /// Raster effects (blur, shadows, glows) and pattern tiles stay smooth.
    None,
    /// Smooth edges everywhere.
    #[default]
    Art,
    /// Smooth edges with type snapped to the pixel grid (see `TextLayout::snap_to_pixels`):
    /// crisper small text.
    Type,
}

impl AntiAlias {
    pub const ALL: [Self; 3] = [Self::None, Self::Art, Self::Type];

    /// The id used in command params (`none`, `art`, `type`).
    pub fn id(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Art => "art",
            Self::Type => "type",
        }
    }

    /// The mode an id names (any case).
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.id().eq_ignore_ascii_case(id))
    }

    /// The name shown in options dialogs.
    pub fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Art => "Art Optimized",
            Self::Type => "Type Optimized",
        }
    }

    /// vello's aliasing threshold: paint a pixel only above half coverage when edges are hard.
    pub(crate) fn threshold(self) -> Option<u8> {
        (self == Self::None).then_some(127)
    }
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            outline: false,
            background: None,
            artboards: false,
            hidden: HashSet::new(),
            dim_templates: true,
            proof: None,
            color_single_plate: false,
            overprint_preview: false,
            trim: false,
            skip_templates: false,
            hide_templates: false,
            hide_guides: false,
            tile_edge: vectorcraft_doc::LAYER_COLORS[0].1,
            guide: ([0x4a, 0xd8, 0xff], false),
            mask_view: None,
            highlight_substitutions: false,
            highlight_substituted_fonts: true,
            highlight_alternate_glyphs: false,
            anti_alias: AntiAlias::Art,
            progressive_placed: false,
            trace_views: false,
            trace_source: None,
            smooth_images: true,
            smooth_shrunk_images: false,
            hard_image_masks: true,
            isolated: None,
            clipped_art_in_isolation: false,
            clipped_art_outlines: false,
            isolation_dim: ISOLATION_DIM,
            precise: false,
            supersample: false,
            fine_images: false,
            supersample_by: None,
            image_mips: false,
            mark_undecoded_images: false,
            kept_images_only: false,
            interacting: false,
            dragging: false,
            three_d_draft: false,
            rich_black: false,
            solid_dashes: false,
            shadows_only: false,
            rasterize_bands: false,
            coverage_opacity: false,
            coverage_bands: false,
            made_art: None,
        }
    }
}

/// The most pixels a supersampled render draws (the frame and its compositing buffers hold a few
/// times this many bytes).
pub(crate) const MAX_SUPERSAMPLED_PIXELS: u64 = 40_000_000;

/// How many times wider and taller a `w`×`h` render is drawn when supersampled: 4, or less where
/// that would pass [`MAX_SUPERSAMPLED_PIXELS`] or the renderer's 65,535-pixel side; `None` when not
/// even twice fits (the edges are then smoothed shape by shape).
pub fn supersample_factor(w: u32, h: u32) -> Option<u32> {
    (2..=4u32).rev().find(|k| supersample_fits(w, h, *k))
}

/// The most times wider and taller a frame drawn by ink planes is drawn to resolve fine images
/// ([`ink_supersample_factor`]).
pub(crate) const MAX_INK_SUPERSAMPLE: u32 = 16;

/// [`supersample_factor`] for a frame drawn by ink planes, whose finest image pixel in view is
/// `finest` output pixels wide (`None`: no image in view). The inks of a pixel are shown on screen
/// as one mix, so inks that share a pixel side by side come out lighter than they print (#10546):
/// the frame is drawn large enough that each image pixel covers a pixel of it, as far as
/// [`MAX_INK_SUPERSAMPLE`] and the same pixel budget allow (past them, as large as they allow),
/// and never smaller than [`supersample_factor`].
pub(crate) fn ink_supersample_factor(w: u32, h: u32, finest: Option<f64>) -> Option<u32> {
    let base = supersample_factor(w, h)?;
    let want = match finest {
        Some(px) if px.is_finite() && px > 0.0 => (1.0 / px - 1e-6).ceil().clamp(f64::from(base), f64::from(MAX_INK_SUPERSAMPLE)) as u32,
        _ => base,
    };
    (base..=want).rev().find(|k| supersample_fits(w, h, *k))
}

pub(crate) fn supersample_fits(w: u32, h: u32, k: u32) -> bool {
    let (sw, sh) = (u64::from(w) * u64::from(k), u64::from(h) * u64::from(k));
    sw <= u64::from(MAX_CONTEXT_SIDE) && sh <= u64::from(MAX_CONTEXT_SIDE) && sw * sh <= MAX_SUPERSAMPLED_PIXELS
}

/// Average each `k`×`k` block of `src` (pixels of 4 premultiplied bytes in rows `w` wide) into one
/// pixel of `out`, whose rows are `w` / `k` pixels wide.
pub(crate) fn downsample(src: &[u8], w: usize, k: usize, out: &mut [u8]) {
    let ow = w / k.max(1);
    let n = (k * k).max(1) as u32;
    for (o, px) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (ox, oy) = (o % ow.max(1), o / ow.max(1));
        let mut acc = [0u32; 4];
        for y in oy * k..(oy + 1) * k {
            let row = y * w + ox * k;
            for p in src.get(row * 4..(row + k) * 4).unwrap_or_default().as_chunks::<4>().0 {
                for (a, v) in acc.iter_mut().zip(p) {
                    *a += u32::from(*v);
                }
            }
        }
        for (d, a) in px.iter_mut().zip(acc) {
            *d = ((a + n / 2) / n).min(255) as u8;
        }
    }
}

/// For each of `to` pixels spread over `from` (both above 0), the `from` pixels under it and the
/// share of it each covers (summing to 1).
fn area_spans(from: usize, to: usize) -> Vec<Vec<(usize, f64)>> {
    let step = from as f64 / to as f64;
    (0..to)
        .map(|i| {
            let (start, end) = ((i * from) as f64 / to as f64, ((i + 1) * from) as f64 / to as f64);
            let first = start.floor() as usize;
            let last = (end.ceil() as usize).max(first + 1).min(from);
            (first..last)
                .filter_map(|j| {
                    let cover = end.min((j + 1) as f64) - start.max(j as f64);
                    (cover > 0.0).then_some((j, cover / step))
                })
                .collect()
        })
        .collect()
}

/// A rendered image (premultiplied RGBA8, row-major). Its pixels are bytes, or, from
/// [`crate::Renderer::render_words`], words of four bytes that hold each pixel's bytes in memory
/// in the same order: a buffer aligned to four bytes, which a 4-byte pixel type can take over
/// without a copy.
pub struct Rendered<P = Vec<u8>> {
    pub width: u32,
    pub height: u32,
    pub pixels: P,
}

/// A premultiplied pixel with its alpha divided out. A clear pixel stays as it is.
pub(crate) fn straight(mut px: [u8; 4]) -> [u8; 4] {
    let a = px[3] as u32;
    if a != 0 && a != 255 {
        for c in &mut px[..3] {
            *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
        }
    }
    px
}

impl Rendered {
    /// Un-premultiplied RGBA8 copy.
    pub fn to_straight(&self) -> Vec<u8> {
        let mut out = self.pixels.clone();
        for px in out.as_chunks_mut::<4>().0 {
            *px = straight(*px);
        }
        out
    }
    /// This image at `width`×`height` pixels: each new pixel is the average of the area of this one
    /// under it, the pixels at its edges weighted by how much of them it covers. Colors are averaged
    /// premultiplied, so transparent pixels add no color. At the same size it is a copy. An error
    /// when a side is 0 or the pixel buffer doesn't match the image size.
    pub fn area_resized(&self, width: u32, height: u32) -> Result<Rendered, String> {
        let (sw, sh) = (self.width as usize, self.height as usize);
        if sw.checked_mul(sh).and_then(|n| n.checked_mul(4)) != Some(self.pixels.len()) {
            return Err("the pixel buffer doesn't match the image size".into());
        }
        if sw == 0 || sh == 0 || width == 0 || height == 0 {
            return Err(format!("a {sw} × {sh} image can't be resized to {width} × {height} pixels"));
        }
        if (width, height) == (self.width, self.height) {
            return Ok(Rendered { width, height, pixels: self.pixels.clone() });
        }
        let (dw, dh) = (width as usize, height as usize);
        let len = dw.checked_mul(dh).and_then(|n| n.checked_mul(4)).ok_or_else(|| format!("a {width} × {height} image is too large"))?;
        let mut pixels = Vec::new();
        pixels.try_reserve_exact(len).map_err(|e| format!("a {width} × {height} image: {e}"))?;
        let (cols, rows) = (area_spans(sw, dw), area_spans(sh, dh));
        let src: Vec<&[[u8; 4]]> = self.pixels.as_chunks::<4>().0.chunks_exact(sw).collect();
        let mut acc = vec![[0f64; 4]; dw];
        for row in &rows {
            acc.fill([0.0; 4]);
            for &(y, wy) in row {
                let Some(line) = src.get(y) else { continue };
                for (a, col) in acc.iter_mut().zip(&cols) {
                    for &(x, wx) in col {
                        if let Some(px) = line.get(x) {
                            let w = wy * wx;
                            for (s, v) in a.iter_mut().zip(px) {
                                *s += w * f64::from(*v);
                            }
                        }
                    }
                }
            }
            for a in &acc {
                pixels.extend(a.map(|v| v.round().clamp(0.0, 255.0) as u8));
            }
        }
        Ok(Rendered { width, height, pixels })
    }
    /// Encode as PNG without metadata (thumbnails, screenshots, embedded rasters; exports use
    /// [`encode`]).
    pub fn to_png(&self) -> Result<Vec<u8>, String> {
        self.to_png_with(craft_image_codecs::PngCompression::Default)
    }
    /// [`Self::to_png`] with the zlib effort `compression`.
    pub fn to_png_with(&self, compression: craft_image_codecs::PngCompression) -> Result<Vec<u8>, String> {
        let img = craft_image_codecs::Image::from_raw(
            self.width,
            self.height,
            craft_image_codecs::ChannelLayout::Rgba,
            craft_image_codecs::SampleType::U8,
            self.to_straight(),
        )
        .map_err(|e| format!("PNG encoding failed: {e}"))?;
        let options = craft_image_codecs::EncodeOptions { png_compression: compression, ..Default::default() };
        craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &options).map_err(|e| format!("PNG encoding failed: {e}"))
    }
    /// Each pixel's grey level and alpha: the Rec. 709 luma of its straight colour, with `bilevel`
    /// black below 128 and white from there up. A clear pixel is white: no ink where a fill
    /// colour colorizes the image.
    fn gray_alpha(&self, bilevel: bool) -> Vec<u8> {
        let straight = self.to_straight();
        let px = straight.as_chunks::<4>().0;
        px.iter()
            .flat_map(|&[r, g, b, a]| {
                let y = (0.2126 * f32::from(r) + 0.7152 * f32::from(g) + 0.0722 * f32::from(b)).round().clamp(0.0, 255.0) as u8;
                let y = if a == 0 || (bilevel && y >= 128) {
                    255
                } else if bilevel {
                    0
                } else {
                    y
                };
                [y, a]
            })
            .collect()
    }
    /// Encode as a greyscale PNG without metadata (Object › Rasterize's Grayscale colour model):
    /// grey levels ([`Self::gray_alpha`]), with alpha only when some pixel isn't opaque.
    pub fn to_gray_png(&self) -> Result<Vec<u8>, String> {
        encode::png::encode_gray(&self.gray_alpha(false), self.width, self.height, &encode::png::PngOptions::default())
    }
    /// Encode in black and white (Object › Rasterize's Bitmap colour model): a 1-bit TIFF at `ppi`
    /// when every pixel is opaque, else a grey PNG with alpha of only black and white (one-bit grey
    /// with alpha is no format readers take). Returns the media type and the file.
    pub fn to_bilevel(&self, ppi: f64) -> Result<(&'static str, Vec<u8>), String> {
        let gray_alpha = self.gray_alpha(true);
        let px = gray_alpha.as_chunks::<2>().0;
        if !px.iter().all(|p| p[1] == 255) {
            return Ok(("image/png", encode::png::encode_gray(&gray_alpha, self.width, self.height, &encode::png::PngOptions::default())?));
        }
        // WhiteIsZero: a set bit is black. Each row starts on a byte.
        let mut bits = Vec::with_capacity(px.len() / 8 + self.height as usize);
        for row in px.chunks(self.width.max(1) as usize) {
            bits.extend(row.chunks(8).map(|byte| byte.iter().enumerate().fold(0u8, |b, (i, p)| b | u8::from(p[0] == 0) << (7 - i))));
        }
        let image = encode::tiff::Image {
            width: self.width,
            height: self.height,
            data: &bits,
            photometric: encode::tiff::Photometric::WhiteIsZero,
            samples: 1,
            bits: 1,
            alpha: false,
        };
        let layout = encode::tiff::Layout {
            byte_order: encode::tiff::ByteOrder::Little,
            compression: encode::tiff::Compression::PackBits,
            ppi,
            icc: None,
            xmp: None,
        };
        Ok(("image/tiff", encode::tiff::write(&image, &layout)?))
    }
    /// Encode as JPEG (flattened on white) at `quality` 1..=100.
    pub fn to_jpeg(&self, quality: u8) -> Result<Vec<u8>, String> {
        encode::jpeg(self, quality, None)
    }
    /// Encode as lossless WebP.
    pub fn to_webp(&self) -> Result<Vec<u8>, String> {
        encode::webp(self, None, false, None)
    }
    /// Straight-alpha RGBA at (x, y).
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * self.width + x) * 4) as usize;
        let p = &self.pixels[i..i + 4];
        let a = p[3] as u32;
        if a == 0 {
            return [0, 0, 0, 0];
        }
        let un = |c: u8| ((c as u32 * 255 + a / 2) / a).min(255) as u8;
        [un(p[0]), un(p[1]), un(p[2]), p[3]]
    }
}
