//! Raster (painted) effects: descriptions for the renderer.

use std::borrow::Cow;
use std::marker::PhantomData;
use std::sync::Arc;

use serde_json::{Map, Value, json};
use vectorcraft_doc::appearance::{MAX_RASTERIZE, effects_paint_without_input};
use vectorcraft_doc::color::{BlendMode, Color};
use vectorcraft_doc::random_transform::RASTER_BEFORE;
use vectorcraft_doc::rastersettings::MAX_ADD_AROUND;
use vectorcraft_doc::symbol_overrides::shared_art_in_images;
use vectorcraft_doc::{AppearanceItem, Document, Effect, ImageMarks, Node, NodeId, NodeKind, RasterColorModel, StrokeLayer};

use craft_geom::{Affine, BezPath, FillRule, PathData, Point, Rect, Shape, Vec2};

use crate::drawn::BrushArt;
use crate::geometry::{Budget, Carry};
use crate::merged_params;
use crate::pixel::{self, PixelFx, PixelSpace};
use crate::util::{flag, num, text};

pub use vectorcraft_doc::appearance::RASTERIZE;

/// The largest Gaussian Blur radius drawn, in points; a larger stored radius is drawn as this one.
pub const GAUSSIAN_BLUR_MAX_RADIUS: f64 = 1000.0;

/// The farthest a Drop Shadow is moved along each axis, in points; a larger stored offset is drawn as this one.
pub const SHADOW_MAX_OFFSET: f64 = 1e4;

/// The pixels effects run on, in document units (a point each by default).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PixelGrid {
    /// The size of a pixel of the raster.
    pub px: f64,
    /// The height of a line of the document's raster grid ([`PixelSpace::line`]).
    pub line: f64,
}

impl Default for PixelGrid {
    fn default() -> Self {
        Self { px: 1.0, line: 1.0 }
    }
}

impl PixelGrid {
    /// The largest pixels that what the effects `after` run on is drawn in: a Rasterize draws it in
    /// its image's.
    pub fn before(self, after: &[RasterFx]) -> Self {
        let cells = after.iter().filter_map(|fx| if let RasterFx::Rasterize(r) = fx { Some(r.cell(self.line)) } else { None });
        Self { px: cells.fold(self.px, f64::max), ..self }
    }
}

/// A painted effect, in document units. `blur` is Illustrator's blur distance; the renderer uses
/// a Gaussian with σ = blur / 2 (so the visible spread is about 1.5 × blur).
#[derive(Clone, Debug, PartialEq)]
pub enum RasterFx {
    DropShadow {
        mode: BlendMode,
        opacity: f32,
        dx: f64,
        dy: f64,
        blur: f64,
        color: Color,
        /// Darkness (0..1): the shadow is the object's own colors with this share of black added
        /// instead of `color`; `None` when it is `color`.
        darkness: Option<f32>,
    },
    /// Blurs the art's solid silhouette grown by a quarter of a pixel of the document's raster grid,
    /// as the glows AI files export measure.
    OuterGlow {
        mode: BlendMode,
        opacity: f32,
        blur: f64,
        color: Color,
    },
    InnerGlow {
        mode: BlendMode,
        opacity: f32,
        blur: f64,
        color: Color,
        center: bool,
    },
    /// Soften the object's edges inward over `radius`. Content without an outline is only blurred.
    Feather {
        radius: f64,
        /// Fade the art as `.ai` files draw it, by its depth and a blur of its outline, and keep it
        /// sharp ([`pixel::wide_feather_fade`]). Without it the art is blurred and fades by its depth.
        wide: bool,
    },
    /// Blur the whole object (σ = radius / 2): its colours mixed as they are, or in linear light
    /// (`linear`, as an SVG filter asks with `color-interpolation-filters="linearRGB"`).
    GaussianBlur {
        radius: f64,
        linear: bool,
    },
    /// A Photoshop-style filter over the object's pixels (Radial Blur, Unsharp Mask…).
    Pixel(PixelFx),
    /// Effect › Rasterize: the object drawn as an image of square pixels.
    Rasterize(Rasterize),
}

impl RasterFx {
    /// Painted below the object (shadows, outer glows)?
    pub fn is_below(&self) -> bool {
        matches!(self, RasterFx::DropShadow { .. } | RasterFx::OuterGlow { .. })
    }
    /// The blend mode it paints with (shadows and glows).
    pub fn mode(&self) -> Option<BlendMode> {
        match self {
            RasterFx::DropShadow { mode, .. } | RasterFx::OuterGlow { mode, .. } | RasterFx::InnerGlow { mode, .. } => Some(*mode),
            _ => None,
        }
    }
    /// How far this effect reaches beyond `bounds`, what it paints around (Radial Blur reaches
    /// further around larger objects).
    pub fn outset(&self, bounds: Rect) -> f64 {
        match self {
            RasterFx::DropShadow { dx, dy, blur, .. } => dx.abs().max(dy.abs()) + 1.5 * blur,
            RasterFx::OuterGlow { blur, .. } => 1.5 * blur,
            RasterFx::InnerGlow { .. } | RasterFx::Feather { .. } => 0.0,
            RasterFx::GaussianBlur { radius, .. } => 1.5 * radius,
            RasterFx::Pixel(p) => p.outset(bounds),
            RasterFx::Rasterize(r) => r.outset(),
        }
    }
    /// How far (document units) this effect carries the colors of what covers `bounds`, past it or
    /// within it ([`PixelFx::carries`]).
    pub fn carries(&self, bounds: Rect) -> f64 {
        match self {
            RasterFx::Pixel(p) => p.carries(bounds),
            fx => fx.outset(bounds),
        }
    }
    /// How many pixels more this effect looks across, whatever their size
    /// ([`PixelFx::pixels_around`]).
    pub fn pixels_around(&self) -> f64 {
        match self {
            RasterFx::Pixel(p) => p.pixels_around(),
            _ => 0.0,
        }
    }
    /// How far (document units, along each axis of the raster) an effect looks that blurs what it reads
    /// or takes something else from the pixels beside each pixel, with lines of the raster grid `line`
    /// apart. In a raster with wider pixels it reads farther ([`Self::narrow_step_extra`]). `None` for
    /// the effects that decide each pixel by itself, for those that read anywhere in the object, and
    /// for those whose [`PixelFx::reach`] and [`Self::pixels_around`] hold all they read in pixels of
    /// any size.
    pub fn neighbor_reach(&self, line: f64) -> Option<f64> {
        let reach = match self {
            // An Inner Glow at zero opacity is not drawn.
            RasterFx::InnerGlow { opacity, .. } if *opacity <= 0.0 => return None,
            // A blur's three boxes reach three σ together.
            RasterFx::Feather { radius, wide: true } => 3.0 * pixel::WIDE_FEATHER_BLUR * radius,
            RasterFx::DropShadow { blur, .. }
            | RasterFx::OuterGlow { blur, .. }
            | RasterFx::InnerGlow { blur, .. }
            | RasterFx::Feather { radius: blur, .. }
            | RasterFx::GaussianBlur { radius: blur, .. } => 1.5 * blur,
            RasterFx::Pixel(
                PixelFx::AccentedEdges { .. }
                | PixelFx::AngledStrokes { .. }
                | PixelFx::Crosshatch { .. }
                | PixelFx::Spatter { .. }
                | PixelFx::SprayedStrokes { .. }
                | PixelFx::GlowingEdges { .. }
                | PixelFx::Glass { .. }
                | PixelFx::OceanRipple { .. }
                | PixelFx::Patchwork { .. },
            ) => return None,
            RasterFx::Pixel(p) => p.reach(line)?,
            RasterFx::Rasterize(_) => return None,
        };
        (reach > 0.0).then_some(reach)
    }
    /// How far (document units) each step of an effect with a [`Self::neighbor_reach`] looks, one
    /// after another ([`PixelFx::steps`]): that reach alone when there is one step. In a raster with
    /// wider pixels each step reads its adjacent pixel instead.
    pub fn neighbor_steps(&self, line: f64) -> Vec<f64> {
        let Some(reach) = self.neighbor_reach(line) else { return vec![] };
        let steps = if let RasterFx::Pixel(p) = self { p.steps() } else { vec![] };
        if steps.is_empty() { vec![reach] } else { steps }
    }
    /// How far beyond [`Self::neighbor_reach`] the effect reads on `grid`, in document units: from
    /// each of its [`Self::neighbor_steps`] to the adjacent pixel. Returns zero when the effect has no
    /// such steps or each step already includes the adjacent pixel.
    pub fn narrow_step_extra(&self, grid: PixelGrid) -> f64 {
        self.neighbor_steps(grid.line).iter().map(|step| (grid.px - step).max(0.0)).sum()
    }
    /// [`Self::carries`] on `grid`, plus any extra reach from the narrow steps of an effect that carries
    /// colors. For effects that look across a fixed number of pixels, also adds those pixels and one
    /// more for partial coverage at the art's edge.
    pub fn carries_on(&self, bounds: Rect, grid: PixelGrid) -> f64 {
        let (carries, pixels) = (self.carries(bounds), self.pixels_around());
        let narrow = if carries > 0.0 { self.narrow_step_extra(grid) } else { 0.0 };
        carries + narrow + if pixels > 0.0 { (pixels + 1.0) * grid.px } else { 0.0 }
    }
    /// How far (document units) from what it paints this effect reads on `grid`: as far as it
    /// carries colors ([`Self::carries_on`]), or farther when it reads content whose colors it does
    /// not carry, as Feather and Inner Glow do.
    pub fn reads_on(&self, bounds: Rect, grid: PixelGrid) -> f64 {
        let around = |reach: f64| reach + self.narrow_step_extra(grid) + self.pixels_around() * grid.px;
        // A growth by part of a pixel blends in the whole pixel past it (`pixel::dilate_plane`).
        let growth = self.silhouette_growth(grid.line);
        let grown = if growth > 0.0 && grid.px > 0.0 { (growth / grid.px).ceil() * grid.px } else { growth };
        self.carries_on(bounds, grid).max(self.neighbor_reach(grid.line).map_or(0.0, around)) + grown
    }
    /// How far (document units) this effect grows the silhouette of the art before it blurs it, with
    /// lines of the raster grid `line` apart: a quarter of a grid pixel for Outer Glow.
    pub fn silhouette_growth(&self, line: f64) -> f64 {
        if matches!(self, RasterFx::OuterGlow { .. }) { 0.25 * line } else { 0.0 }
    }
    /// This effect with a Rasterize that takes the document's resolution at `ppi` ([`Rasterize::at_document_ppi`]).
    pub fn at_document_ppi(&self, ppi: f64) -> RasterFx {
        match self {
            RasterFx::Rasterize(r) => RasterFx::Rasterize(r.at_document_ppi(ppi)),
            fx => fx.clone(),
        }
    }
    /// What this effect paints over when what it paints around covers `bounds`: Rasterize's image
    /// ([`Rasterize::image`], `line` the document's raster grid), `bounds` grown by
    /// [`Self::outset`] for the others.
    pub fn spread(&self, bounds: Rect, line: f64) -> Rect {
        match self {
            RasterFx::Rasterize(r) => r.image(bounds, line),
            fx => {
                let o = fx.outset(bounds) + fx.silhouette_growth(line);
                bounds.inflate(o, o)
            }
        }
    }
}

/// Effect › Rasterize's options, read from its parameters. The image covers the object's bounds
/// (as far as the effects before it spread the object) and `add_around` points around them, in
/// pixels `72 / ppi` points wide whose first one starts at that area's top-left corner, as Object
/// › Rasterize makes its image.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rasterize {
    /// Pixels per inch (1 to 2400); `None` takes Document Raster Effects Settings › Resolution.
    pub ppi: Option<f64>,
    /// The image's color model.
    pub color_model: RasterColorModel,
    /// A white background: the image is opaque. Otherwise it keeps its transparency.
    pub white: bool,
    /// Smooth edges (Art Optimized or Type Optimized). Off, each pixel takes the art at its center.
    pub anti_alias: bool,
    /// Type Optimized: smooth edges with type fitted to the pixels.
    pub hinted: bool,
    /// The image is clipped to the art's outline.
    pub clipping_mask: bool,
    /// Room around the art, in points (0 to [`MAX_ADD_AROUND`]).
    pub add_around: f64,
}

impl Rasterize {
    /// The options in the effect's parameters `p` (defaults merged in).
    fn parse(p: &Value) -> Self {
        let ppi = (!flag(p, "useDocumentResolution", true)).then(|| num(p, "resolution", 72.0).clamp(1.0, 2400.0));
        let color_model = match text(p, "colorModel", "document").to_ascii_lowercase().as_str() {
            "grayscale" | "gray" => RasterColorModel::Grayscale,
            "bitmap" => RasterColorModel::Bitmap,
            _ => RasterColorModel::Document,
        };
        Self {
            ppi,
            color_model,
            white: text(p, "background", "transparent").eq_ignore_ascii_case("white"),
            anti_alias: !text(p, "antiAlias", "art").eq_ignore_ascii_case("none"),
            hinted: text(p, "antiAlias", "art").eq_ignore_ascii_case("type"),
            clipping_mask: flag(p, "clippingMask", false),
            add_around: num(p, "addAround", 0.0).clamp(0.0, MAX_ADD_AROUND),
        }
    }

    /// The width of a pixel of the image in document units: 72 / `ppi`, or `line` (72 / the
    /// document's raster effects resolution) when it takes the document's.
    pub fn cell(&self, line: f64) -> f64 {
        self.ppi.map_or(line, |ppi| 72.0 / ppi)
    }

    /// Whether [`Self::apply`] gives the raster pixels along the image's edges the share of them that it
    /// covers when the art was drawn with hard edges. In a turned view, and where the image's pixels are
    /// left as drawn, such a pixel is painted in full or not at all.
    pub fn softens_edges(&self, space: &PixelSpace) -> bool {
        let straight = matches!(space.to_doc.as_coeffs(), [_, b, c, _, _, _] if b == 0.0 && c == 0.0);
        let wide = self.cell(space.line) / space.px;
        straight && (self.white || wide > 1.0 || (wide == 1.0 && self.color_model == RasterColorModel::Bitmap))
    }

    /// These options at `ppi` when they take the document's resolution.
    pub fn at_document_ppi(self, ppi: f64) -> Self {
        Self { ppi: self.ppi.or(Some(ppi)), ..self }
    }

    /// How far beyond the object's bounds the image reaches: the room around it and, at a known
    /// resolution, one pixel more for the last column and row, which are whole pixels.
    pub fn outset(&self) -> f64 {
        self.add_around + self.ppi.map_or(0.0, |ppi| 72.0 / ppi)
    }

    /// How far (document units) from a pixel the content that decides it lies: across its pixel
    /// of the image (72 points when the resolution is the document's, not known here).
    pub fn reach(&self) -> f64 {
        self.cell(72.0) * std::f64::consts::SQRT_2
    }

    /// The image of art over `bounds`: `bounds` and the room around them, in whole pixels
    /// ([`Self::cell`] of `line`) from that area's top-left corner.
    pub fn image(&self, bounds: Rect, line: f64) -> Rect {
        let cell = self.cell(line);
        let area = bounds.inflate(self.add_around, self.add_around);
        let (cols, rows) = (Self::whole_pixels(area.width() / cell), Self::whole_pixels(area.height() / cell));
        Rect::new(area.x0, area.y0, area.x0 + cols * cell, area.y0 + rows * cell)
    }

    /// The document → the pixels of the image that covers `image` ([`Self::image`]).
    pub fn to_pixels(&self, image: Rect, line: f64) -> Affine {
        Affine::scale(1.0 / self.cell(line)) * Affine::translate(-image.origin().to_vec2())
    }

    /// The columns or rows of an image whose art is `pixels` wide or tall: the whole pixels that hold
    /// it, at least one. Less than a millionth of a pixel past the last one, as the rounding of
    /// measured bounds can leave, adds none.
    pub fn whole_pixels(pixels: f64) -> f64 {
        (pixels - 1e-6).ceil().max(1.0)
    }

    /// Give `pixels` (premultiplied RGBA8), the art drawn on the image's own grid, the background
    /// and then the color model, as Object › Rasterize does.
    pub fn finish(&self, pixels: &mut [u8]) {
        for p in pixels.as_chunks_mut::<4>().0 {
            if self.white {
                let under = 255 - p[3];
                *p = p.map(|c| c.saturating_add(under));
            }
        }
        self.color_model.convert_pixels(pixels, self.white);
    }

    /// Draw `image` into `data`, `w` × `h` premultiplied RGBA8 pixels lying in the document as
    /// `space` says: `image` is `cols` × `rows` premultiplied RGBA8 pixels covering `rect` in the
    /// document. In a view that isn't turned, each pixel of `data` takes the mean of the image over
    /// its area (transparent outside the image); otherwise the mean of the image at up to 8 × 8
    /// points across it. Does nothing when the sizes don't match.
    #[allow(clippy::too_many_arguments)]
    pub fn compose(&self, data: &mut [u8], w: usize, h: usize, space: &PixelSpace, image: &[u8], cols: usize, rows: usize, rect: Rect) {
        self.compose_part(data, w, h, 0, space, image, (cols, rows), (0, 0), (rect, cols, rows));
    }

    /// Draw into `data` rows `first_row`.. of the raster `space` describes, `w` × `h` premultiplied
    /// RGBA8 pixels, from one part of an image: `image` is `cols` × `rows` premultiplied RGBA8
    /// pixels at column `col0` and row `row0` of a `whole_cols` × `whole_rows` image covering
    /// `whole` in the document. Each point finds its image pixel in whole-image coordinates and
    /// a turned view takes as many points across a raster pixel as the whole image needs, so the
    /// rows match those of [`Self::compose`] of the whole image wherever they read only this part.
    /// Points outside the part are transparent. Does nothing when the sizes don't match, the part
    /// lies outside the image or the rows run past `usize::MAX`.
    #[allow(clippy::too_many_arguments)]
    pub fn compose_part(
        &self,
        data: &mut [u8],
        w: usize,
        h: usize,
        first_row: usize,
        space: &PixelSpace,
        image: &[u8],
        (cols, rows): (usize, usize),
        (col0, row0): (usize, usize),
        (whole, whole_cols, whole_rows): (Rect, usize, usize),
    ) {
        let (px, rest) = data.as_chunks_mut::<4>();
        let (src, src_rest) = image.as_chunks::<4>();
        let fits = |n: usize, w: usize, h: usize, rest: usize| w > 0 && h > 0 && rest == 0 && w.checked_mul(h) == Some(n);
        let inside = col0.checked_add(cols).is_some_and(|c| c <= whole_cols)
            && row0.checked_add(rows).is_some_and(|r| r <= whole_rows)
            && first_row.checked_add(h).is_some();
        if !(fits(px.len(), w, h, rest.len()) && fits(src.len(), cols, rows, src_rest.len()) && inside && whole.width() > 0.0 && whole.height() > 0.0)
        {
            return;
        }
        let (sx, sy) = (whole_cols as f64 / whole.width(), whole_rows as f64 / whole.height());
        // Document → whole-image pixels.
        let to_image = |p: Point| ((p.x - whole.x0) * sx, (p.y - whole.y0) * sy);
        let (c0, r0) = (col0 as f64, row0 as f64);
        let (c1, r1) = (c0 + cols as f64, r0 + rows as f64);
        let at = |i: f64, j: f64| {
            (i >= c0 && j >= r0 && i < c1 && j < r1).then(|| src.get((j - r0) as usize * cols + (i - c0) as usize).copied()).flatten()
        };
        let straight = matches!(space.to_doc.as_coeffs(), [_, b, c, _, _, _] if b == 0.0 && c == 0.0);
        // Points across a raster pixel in a turned view: about one an image pixel. A rect that
        // carries rounding from the image's grid takes the count of the exact rect.
        let n = (space.px * sx.max(sy) * (1.0 - 1e-9)).ceil().clamp(1.0, 8.0) as usize;
        for (k, p) in px.iter_mut().enumerate() {
            let (x, y) = ((k % w) as f64, (first_row + k / w) as f64);
            let mut acc = [0.0f64; 4];
            let weight = if straight {
                let (a, b) = (to_image(space.to_doc * Point::new(x, y)), to_image(space.to_doc * Point::new(x + 1.0, y + 1.0)));
                let (u0, u1, v0, v1) = (a.0.min(b.0), a.0.max(b.0), a.1.min(b.1), a.1.max(b.1));
                // Counted from the part's own corner: past 2^53, adding 1 to a whole-image column no
                // longer changes it.
                let (left, right, top, bottom) = (u0 - c0, u1 - c0, v0 - r0, v1 - r0);
                let within = |from: f64, to: f64, len: usize| from.floor().max(0.0) as usize..to.ceil().min(len as f64) as usize;
                for row in within(top, bottom, rows) {
                    let j = row as f64;
                    for col in within(left, right, cols) {
                        let i = col as f64;
                        let share = (right.min(i + 1.0) - left.max(i)).max(0.0) * (bottom.min(j + 1.0) - top.max(j)).max(0.0);
                        if let Some(q) = src.get(row * cols + col) {
                            for (s, v) in acc.iter_mut().zip(q) {
                                *s += share * f64::from(*v);
                            }
                        }
                    }
                }
                (u1 - u0) * (v1 - v0)
            } else {
                for t in 0..n * n {
                    let (fx, fy) = (((t % n) as f64 + 0.5) / n as f64, ((t / n) as f64 + 0.5) / n as f64);
                    let (i, j) = to_image(space.to_doc * Point::new(x + fx, y + fy));
                    if let Some(q) = at(i.floor(), j.floor()) {
                        for (s, v) in acc.iter_mut().zip(q) {
                            *s += f64::from(v);
                        }
                    }
                }
                (n * n) as f64
            };
            *p = if weight > 0.0 { acc.map(|s| (s / weight).round().clamp(0.0, 255.0) as u8) } else { [0; 4] };
        }
    }

    /// Turn `data`, `w` × `h` premultiplied RGBA8 pixels of the object lying in the document as
    /// `space` says, into its image over `bounds` (what the object covers after the effects before
    /// this one), when the image is too large to draw on its own grid. Each pixel of the image more
    /// than a raster pixel wide takes either the mean of its raster samples with anti-aliasing
    /// or the raster pixel at its center with hard edges. For an axis-aligned transparent Bitmap
    /// made from smooth-edged art, the mean includes partial samples at the image boundary and
    /// weights their contribution to the sample area by the overlap. Smaller pixels are left as
    /// drawn. Then the background and the color model apply as Object › Rasterize applies them
    /// (dark Bitmap art on nothing keeps its alpha in the raster pixels that are wider than the
    /// image's). What lies outside the image becomes transparent, and in a view that isn't turned
    /// the raster pixels along its edges keep the share of them it covers. Does nothing when the
    /// sizes don't match. The renderer draws the content with hard edges when it goes into
    /// Rasterize with anti-aliasing off and image pixels at least a raster pixel wide.
    /// `source_anti_alias` says whether the source was drawn with smooth edges.
    pub fn apply(&self, data: &mut [u8], w: usize, h: usize, space: &PixelSpace, bounds: Rect, source_anti_alias: bool) {
        self.apply_in_model(data, (w, h), space, bounds, source_anti_alias, self.color_model);
    }

    /// Resample coverage on the Bitmap grid while retaining the input alpha for the live cutoff.
    pub fn apply_bitmap_coverage(&self, data: &mut [u8], w: usize, h: usize, space: &PixelSpace, bounds: Rect, source_anti_alias: bool) {
        self.apply_in_model(data, (w, h), space, bounds, source_anti_alias, RasterColorModel::Document);
    }

    /// Sample the image on this Rasterize grid and convert the result to the requested color model.
    fn apply_in_model(
        &self,
        data: &mut [u8],
        (w, h): (usize, usize),
        space: &PixelSpace,
        bounds: Rect,
        source_anti_alias: bool,
        color_model: RasterColorModel,
    ) {
        let cell = self.cell(space.line);
        let (px, rest) = data.as_chunks_mut::<4>();
        if w == 0 || h == 0 || !rest.is_empty() || w.checked_mul(h) != Some(px.len()) || !(cell.is_finite() && cell > 0.0 && space.px > 0.0) {
            return;
        }
        let area = self.image(bounds, space.line);
        let (cols, rows) = ((area.width() / cell).round().max(1.0), (area.height() / cell).round().max(1.0));
        // The pixel of the image (column, row) that a raster pixel's center lies in.
        let pixel_at = |x: usize, y: usize| {
            let p = space.to_doc * Point::new(x as f64 + 0.5, y as f64 + 0.5);
            let (c, r) = (((p.x - area.x0) / cell).floor(), ((p.y - area.y0) / cell).floor());
            (c >= 0.0 && r >= 0.0 && c < cols && r < rows).then_some((c, r))
        };
        let wide = cell / space.px;
        // The image's pixels the raster covers: columns c0..c1, rows r0..r1.
        let seen = space.to_doc.transform_rect_bbox(Rect::new(0.0, 0.0, w as f64, h as f64));
        let (c0, c1) = (((seen.x0 - area.x0) / cell).floor().clamp(0.0, cols), ((seen.x1 - area.x0) / cell).ceil().clamp(0.0, cols));
        let (r0, r1) = (((seen.y0 - area.y0) / cell).floor().clamp(0.0, rows), ((seen.y1 - area.y0) / cell).ceil().clamp(0.0, rows));
        let span = (c1 - c0) as usize;
        let slot = |(c, r): (f64, f64)| ((r - r0) as usize).saturating_mul(span).saturating_add((c - c0) as usize);
        let to_raster = space.to_doc.inverse();
        // In a view that isn't turned, the raster pixels along the image's edges take the share of
        // them it covers; otherwise those whose center lies in it are in it.
        let straight = matches!(space.to_doc.as_coeffs(), [_, b, c, _, _, _] if b == 0.0 && c == 0.0);
        let image = to_raster.transform_rect_bbox(area);
        let cover =
            |x: f64, y: f64| (image.x1.min(x + 1.0) - image.x0.max(x)).clamp(0.0, 1.0) * (image.y1.min(y + 1.0) - image.y0.max(y)).clamp(0.0, 1.0);
        // Anti-aliased transparent Bitmap sums use image coverage as their sample weight.
        let undo_edges = source_anti_alias && self.anti_alias && straight && !self.white && self.color_model == RasterColorModel::Bitmap;
        // A whole sample weighs 255, so weights saturate no sooner than color sums.
        let weight_scale: u32 = if undo_edges { 255 } else { 1 };
        // Anti-aliased: the sums of each pixel's raster pixels (premultiplied) and their weight,
        // which saturate past 16 million raster pixels to an image pixel. They are kept for the
        // whole grid when it has no more pixels than the raster, else for the pixels the raster
        // reaches (a turned view of a narrow raster).
        let grid = span.saturating_mul((r1 - r0) as usize);
        let whole = grid <= px.len();
        let mut dense: Vec<[u32; 5]> = vec![];
        let mut sparse: std::collections::HashMap<usize, [u32; 5]> = std::collections::HashMap::new();
        if self.anti_alias && wide > 1.0 {
            if whole {
                dense = vec![[0; 5]; grid];
            }
            for (i, p) in px.iter().enumerate() {
                let (at, weight) = if undo_edges {
                    let share = cover((i % w) as f64, (i / w) as f64);
                    if share <= 0.0 {
                        continue;
                    }
                    // Include partial image edges even when their raster centers lie outside.
                    let q = space.to_doc * Point::new((i % w) as f64 + 0.5, (i / w) as f64 + 0.5);
                    let at = (((q.x - area.x0) / cell).floor().clamp(0.0, cols - 1.0), ((q.y - area.y0) / cell).floor().clamp(0.0, rows - 1.0));
                    (Some(at), (share * f64::from(weight_scale)).round() as u32)
                } else {
                    (pixel_at(i % w, i / w), 1)
                };
                let Some(k) = at.map(slot) else { continue };
                let s = if whole { dense.get_mut(k) } else { Some(sparse.entry(k).or_default()) };
                if let Some(s) = s {
                    for (acc, v) in s.iter_mut().zip(*p) {
                        *acc = acc.saturating_add(u32::from(v));
                    }
                    s[4] = s[4].saturating_add(weight);
                }
            }
        }
        let sum = |k: usize| if whole { dense.get(k) } else { sparse.get(&k) };
        // Not anti-aliased: the raster as drawn, to read each pixel's center from.
        let drawn = (!self.anti_alias && wide > 1.0).then(|| px.to_vec());
        for (i, p) in px.iter_mut().enumerate() {
            let (x, y) = (i % w, i / w);
            let (at, share) = if straight {
                // The image pixel nearest the raster pixel's center.
                let q = space.to_doc * Point::new(x as f64 + 0.5, y as f64 + 0.5);
                let at = (((q.x - area.x0) / cell).floor().clamp(0.0, cols - 1.0), ((q.y - area.y0) / cell).floor().clamp(0.0, rows - 1.0));
                (Some(at), cover(x as f64, y as f64))
            } else {
                (pixel_at(x, y), 1.0)
            };
            let Some(at) = at.filter(|_| share > 0.0) else {
                *p = [0; 4];
                continue;
            };
            // An image pixel's color, over the share of the raster pixel the image covers. (A raster
            // pixel left as drawn holds art the image covers whole.)
            let made = if let Some(s) = sum(slot(at)).filter(|s| s[4] > 0) {
                Some([0, 1, 2, 3].map(|k| ((u64::from(s[k]) * u64::from(weight_scale) + u64::from(s[4] / 2)) / u64::from(s[4])).min(255) as u8))
            } else {
                drawn.as_ref().map(|drawn| {
                    let center = to_raster * Point::new(area.x0 + (at.0 + 0.5) * cell, area.y0 + (at.1 + 0.5) * cell);
                    let (x, y) = (center.x.floor(), center.y.floor());
                    let inside = x >= 0.0 && y >= 0.0 && x < w as f64 && y < h as f64;
                    if inside { drawn.get(y as usize * w + x as usize).copied().unwrap_or_default() } else { [0; 4] }
                })
            };
            let shared = |v: [u8; 4]| if share < 1.0 { v.map(|c| (f64::from(c) * share).round() as u8) } else { v };
            if !self.white {
                *p = match made {
                    Some(v) => shared(color_model.convert_pixel(v, false, false)),
                    // Only anti-aliased art includes image-edge coverage before the Bitmap cutoff.
                    None if wide == 1.0 && share < 1.0 && self.color_model == RasterColorModel::Bitmap => {
                        let v = if source_anti_alias { p.map(|c| (f64::from(c) / share).round().min(255.0) as u8) } else { *p };
                        shared(color_model.convert_pixel(v, false, false))
                    }
                    // A raster pixel wider than the image's shows the share of it that is black.
                    None => color_model.convert_pixel(*p, false, wide < 1.0),
                };
                continue;
            }
            if let Some(v) = made {
                *p = shared(v);
            }
            // White goes under the art first, over the image's share of the pixel, then the color
            // model applies, as in Object › Rasterize.
            let under = ((255.0 * share).round() as u8).saturating_sub(p[3]);
            *p = color_model.convert_pixel(p.map(|c| c.saturating_add(under)), true, false);
        }
    }
}

/// Parse a blend mode name (`"multiply"`, `"Screen"`, `"color-burn"`…).
pub fn blend_mode(s: &str) -> BlendMode {
    named_blend_mode(s).unwrap_or(BlendMode::Normal)
}

/// The blend mode `s` names as [`blend_mode`] reads it; `None` when it names none.
pub(crate) fn named_blend_mode(s: &str) -> Option<BlendMode> {
    let key: String = s.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
    BlendMode::ALL.iter().copied().find(|m| format!("{m:?}").to_ascii_lowercase() == key)
}

/// An effect's `color` parameter (`"#rrggbb"`, `[r, g, b]` 0..1 or a colour object).
pub fn color_param(p: &Value, default: Color) -> Color {
    match p.get("color") {
        Some(Value::String(s)) => Color::from_hex(s).unwrap_or(default),
        Some(Value::Array(a)) if a.len() >= 3 => {
            let f = |i: usize| a[i].as_f64().unwrap_or(0.0) as f32;
            Color::rgb(f(0), f(1), f(2))
        }
        Some(v @ Value::Object(_)) => serde_json::from_value(v.clone()).unwrap_or(default),
        _ => default,
    }
}

fn opacity(p: &Value) -> f32 {
    (num(p, "opacity", 75.0) / 100.0).clamp(0.0, 1.0) as f32
}

/// The blend mode raster effect `e` paints with (`None`: not a raster effect, or one without).
pub fn effect_mode(e: &Effect) -> Option<BlendMode> {
    raster_effects(std::slice::from_ref(e)).first().and_then(RasterFx::mode)
}

/// The raster effects of `n` and its painted fills and strokes below `row`.
/// Guides and clipping paths that paint nothing have no raster effects.
pub fn raster_fx_below(n: &Node, row: usize) -> Vec<RasterFx> {
    if matches!(n.kind, NodeKind::Path { guide: true, .. } | NodeKind::Path { clipping: true, .. }) {
        return vec![];
    }
    let rows = n.appearance.items.iter().take(row).filter(|i| crate::draws_effects(n, i)).map(AppearanceItem::effects);
    std::iter::once(&n.appearance.effects).chain(rows).flat_map(|e| raster_effects_of(e, n.id.0)).collect()
}

/// Whether all raster effects paint below their source, with no effect on a row at or above `over`.
pub fn below_only_from(n: &Node, over: usize) -> bool {
    let over = n.appearance.items.iter().skip(over).filter(|i| crate::draws_effects(n, i));
    raster_fx_below(n, n.appearance.items.len()).iter().all(RasterFx::is_below) && over.flat_map(|i| raster_effects(i.effects())).next().is_none()
}

/// The index of the first appearance row with art below it, ignoring the painted type frame.
pub fn over_art_without_frame(n: &Node) -> usize {
    let items = &n.appearance.items;
    let painted = items.iter().position(crate::draws).map_or(items.len(), |i| i + 1);
    if matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. } | NodeKind::Text(_)) {
        painted.min(n.appearance.contents_at())
    } else {
        painted
    }
}

/// The visible raster effects of `effects`, in stack order, each following the Transform effects
/// listed after it ([`followed`]). This is for lists whose Transform effects have been applied, and
/// for asking which effects there are: one listed before a Transform effect with Random on is read as
/// it is stored, as the share that effect moves by depends on the object ([`raster_effects_of`]).
pub fn raster_effects(effects: &[Effect]) -> Vec<RasterFx> {
    read_raster(&followed(effects, None))
}

/// [`raster_effects`] for `effects` of the object `seed` names (its id), or of a fill or stroke of
/// it: those listed before a Transform effect with Random on follow the move it makes of that object.
pub fn raster_effects_of(effects: &[Effect], seed: u64) -> Vec<RasterFx> {
    read_raster(&followed(effects, Some(seed)))
}

/// The visible raster effects of `effects` as they are stored, in stack order.
fn read_raster(effects: &[Effect]) -> Vec<RasterFx> {
    effects
        .iter()
        .filter(|e| e.visible)
        .filter_map(|e| {
            let p = merged_params(&e.id, &e.params);
            let blur = num(&p, "blur", 5.0).clamp(0.0, 1000.0);
            Some(match e.id.as_str() {
                "stylize.dropShadow" => RasterFx::DropShadow {
                    mode: blend_mode(text(&p, "mode", "multiply")),
                    opacity: opacity(&p),
                    dx: num(&p, "x", 7.0).clamp(-SHADOW_MAX_OFFSET, SHADOW_MAX_OFFSET),
                    dy: num(&p, "y", 7.0).clamp(-SHADOW_MAX_OFFSET, SHADOW_MAX_OFFSET),
                    blur,
                    color: color_param(&p, Color::BLACK),
                    darkness: text(&p, "shade", "color")
                        .eq_ignore_ascii_case("darkness")
                        .then(|| (num(&p, "darkness", 100.0) / 100.0).clamp(0.0, 1.0) as f32),
                },
                "stylize.outerGlow" => RasterFx::OuterGlow {
                    mode: blend_mode(text(&p, "mode", "screen")),
                    opacity: opacity(&p),
                    blur,
                    color: color_param(&p, Color::rgb(1.0, 1.0, 0.0)),
                },
                "stylize.innerGlow" => RasterFx::InnerGlow {
                    mode: blend_mode(text(&p, "mode", "screen")),
                    opacity: opacity(&p),
                    blur,
                    color: color_param(&p, Color::WHITE),
                    center: text(&p, "source", "edge").eq_ignore_ascii_case("center"),
                },
                "stylize.feather" => RasterFx::Feather { radius: num(&p, "radius", 5.0).clamp(0.0, 1000.0), wide: flag(&p, "wide", false) },
                "blur.gaussian" => {
                    RasterFx::GaussianBlur { radius: num(&p, "radius", 5.0).clamp(0.0, GAUSSIAN_BLUR_MAX_RADIUS), linear: flag(&p, "linear", false) }
                }
                RASTERIZE => RasterFx::Rasterize(Rasterize::parse(&p)),
                id => RasterFx::Pixel(pixel::parse(id, &p)?),
            })
        })
        .collect()
}

/// Has `n`, or a fill or stroke of it, a visible raster effect?
pub fn has_raster_effects(n: &Node) -> bool {
    let raster = |effects: &[Effect]| effects.iter().any(|e| e.visible && crate::is_raster(&e.id));
    raster(&n.appearance.effects) || n.appearance.items.iter().any(|i| i.visible() && raster(i.effects()))
}

/// Whether `effects`, those of an object whose art paints nothing, leave pixels: a Rasterize on
/// white or an SVG filter that can create pixels ([`effects_paint_without_input`]). The outline
/// of the object is taken to have an area.
pub fn paints_without_input(effects: &[Effect]) -> bool {
    paints_without_input_with(effects, true, true, can_create_pixels)
}

/// Do the effects of `item` itself, whether it is visible or not, leave pixels where its paint gives
/// none, as a Rasterize on white does? The outline of a stroke of no weight has no area for Create
/// Clipping Mask to clip to.
pub fn item_paints_without_input(item: &AppearanceItem) -> bool {
    let weightless = matches!(item, AppearanceItem::Stroke(s) if s.width <= 0.0);
    paints_without_input_with(item.effects(), !weightless, item.can_place_image(), can_create_pixels)
}

/// Do the opacity and blend mode of `item` act on its paint alone, under pixels that its effects
/// create and that stay as they are? They do under a Rasterize on white, whose background is opaque,
/// and on a stroke of no weight, which has no paint for them to act on, when its effects draw.
pub(crate) fn fades_only_paint(item: &AppearanceItem) -> bool {
    let weightless = matches!(item, AppearanceItem::Stroke(s) if s.width <= 0.0);
    let reads = |e: &Effect| (weightless || e.id == crate::RASTERIZE) && can_create_pixels(e);
    paints_without_input_with(item.effects(), !weightless, item.can_place_image(), reads)
}

/// [`effects_paint_without_input`] where a Transform effect places the image of the effects before it
/// as [`rasterize_stage`] and [`placed_image_end`] read the list: only Transform effects after the
/// last visible effect that is neither a raster effect nor a Transform effect do, and none without
/// `places` ([`AppearanceItem::can_place_image`]).
fn paints_without_input_with(effects: &[Effect], area: bool, places: bool, reads: impl Fn(&Effect) -> bool) -> bool {
    let start = effects.iter().rposition(|e| e.visible && !crate::is_raster(&e.id) && e.id != "distort.transform").map_or(0, |i| i + 1);
    let rest = effects[start..].as_ptr_range();
    effects_paint_without_input(effects, area, reads, |e| places && rest.contains(&std::ptr::from_ref(e)) && may_place_image(e))
}

/// Whether a Transform effect can place an image when the object's id is unknown. With Random on,
/// the movement depends on the object's share of each value.
fn may_place_image(e: &Effect) -> bool {
    let p = merged_params(&e.id, &e.params);
    flag(&p, "objects", true) && (flag(&p, "random", false) || transform_image_places(&p, 0).is_some())
}

/// An SVG filter can create pixels when it is readable and may draw without painted input.
fn can_create_pixels(e: &Effect) -> bool {
    e.id != crate::SVG_FILTER || crate::svg_filter::SvgFilterFx::parse(&merged_params(&e.id, &e.params)).is_some_and(|f| !f.needs_input())
}

/// Whether effect `e` can paint where the art it applies to draws nothing, as a white Rasterize background
/// and an SVG filter can ([`raster_effects_draw`]), and an installed plug-in that gives its result paints of
/// its own. An SVG filter that was deleted from the document and a missing plug-in paint nothing.
pub fn paints_without_art(e: &Effect) -> bool {
    use vectorcraft_plugins::effect::{paints_output, plugin_id};
    let paints = |fx: &RasterFx| matches!(fx, RasterFx::Rasterize(Rasterize { white: true, .. }) | RasterFx::Pixel(PixelFx::Svg(_)));
    e.visible && (plugin_id(&e.id).is_some_and(paints_output) || raster_effects(std::slice::from_ref(e)).iter().any(paints))
}

/// Do the raster effects of `n`, or of its fills and strokes, draw anything, so that a file without
/// them shows `n` changed? `drawn` says whether the art of `n` draws. Where the art they apply to
/// draws nothing, a fill or stroke at 0% opacity included, only a white Rasterize background and an
/// SVG filter that can create pixels draw. `brush_art` gives the art of a stroke's brush, which
/// draws under a gradient with only clear stops too, and may place no copy. It is asked only about
/// brushed strokes with raster effects. What is looked at comes off `left`, as in [`crate::art_draws`].
pub fn raster_effects_draw(doc: &Document, n: &Node, drawn: bool, left: &mut usize, brush_art: BrushArt<'_>) -> bool {
    let draw = |effects: &[Effect], drawn: bool| {
        if drawn {
            return effects.iter().any(|e| e.visible && crate::is_raster(&e.id));
        }
        paints_without_input(effects)
    };
    let mut item_draws = |i: &AppearanceItem| {
        // A symbol instance's art takes the effects of its fill and stroke above 0% opacity,
        // whatever their paint.
        if matches!(n.kind, NodeKind::SymbolInstance { .. }) {
            return i.opacity() > 0.0 && draw(i.effects(), drawn);
        }
        item_paints_without_input(i) || (drawn && draw(i.effects(), true) && crate::drawn::item_draws(doc, n, i, &mut *left, &mut *brush_art))
    };
    draw(&n.appearance.effects, drawn) || n.appearance.items.iter().any(|i| crate::draws_effects(n, i) && item_draws(i))
}

/// `effects` with each raster effect following the visible Transform effects listed after it
/// ([`follow_transform`]): effects apply in the order they are listed, so a Transform effect
/// transforms what the raster effects before it paint, whatever its Scale Strokes & Effects says.
/// A hidden raster effect follows too, so it draws the same when it is shown after the Transform
/// effect has been expanded. A raster effect that a Transform effect making copies follows stays as
/// it is, as does one after the last Transform effect. A Transform effect with Random on moves the
/// art of the object `seed` names by that object's shares, and the raster effects before it with
/// it; without a `seed` it leaves them as they are. Borrowed when nothing changes.
pub(crate) fn followed(effects: &[Effect], seed: Option<u64>) -> Cow<'_, [Effect]> {
    if !effects.iter().any(|e| e.visible && e.id == "distort.transform") {
        return Cow::Borrowed(effects);
    }
    let mut out: Option<Vec<Effect>> = None;
    // The linear part of the Transform effects after the effect at hand, the last one outermost;
    // `None` once one of them makes copies.
    let mut after = Some(Affine::IDENTITY);
    for (i, e) in effects.iter().enumerate().rev() {
        if e.id == "distort.transform" {
            after = after.and_then(|a| transform_step(e, seed).map(|s| a * s));
            continue;
        }
        let Some(a) = after.filter(|a| *a != Affine::IDENTITY && follows(&e.id)) else { continue };
        let list = out.get_or_insert_with(|| effects.to_vec());
        if let Some(e) = list.get_mut(i) {
            follow_transform(e, a, Affine::IDENTITY);
        }
    }
    out.map_or(Cow::Borrowed(effects), Cow::Owned)
}

/// `effects` without their geometry effects, each raster effect following the Transform effects
/// it loses ([`followed`]): what the object `seed` names, or a fill or stroke of it, keeps once its
/// geometry effects are applied to its art.
pub fn without_geometry(effects: &[Effect], seed: u64) -> Vec<Effect> {
    followed(effects, Some(seed)).iter().filter(|e| !crate::is_geometry(&e.id)).cloned().collect()
}

/// [`without_geometry`] for the art of the object `seed` names, when it is no group or layer: without
/// its visible Pathfinder effects either, which would combine the pieces of that art
/// ([`Effect::goes_on_art`]).
pub(crate) fn on_art(effects: &[Effect], seed: u64) -> Vec<Effect> {
    let mut kept = without_geometry(effects, seed);
    kept.retain(Effect::goes_on_art);
    kept
}

/// Make the raster effects of `effects`, all listed before Transform effect `t` of the object `seed`
/// names, follow `t` as [`followed`] makes them follow it, for art that applies its effects one at a
/// time. `false` when `t` leaves them as they are.
pub(crate) fn follow_one(effects: &mut [Effect], t: &Effect, seed: u64) -> bool {
    let Some(a) = transform_step(t, Some(seed)).filter(|a| *a != Affine::IDENTITY) else { return false };
    let mut changed = false;
    for e in effects.iter_mut().filter(|e| follows(&e.id)) {
        follow_transform(e, a, Affine::IDENTITY);
        changed = true;
    }
    changed
}

/// The linear part of the visible Transform effects of `owner`, the own effects of the object or
/// container `seed` names, in order: what they do to the raster effects of everything the object
/// paints (its fills and strokes, and a container's members and theirs), which those effects
/// transform with the rest of the art. `None` when they leave them as they are: no Transform effect
/// moves the art, or one of them makes copies ([`followed`]).
pub(crate) fn contents_step(owner: &[Effect], seed: u64) -> Option<Affine> {
    let a = owner
        .iter()
        .filter(|e| e.visible && e.id == "distort.transform")
        .try_fold(Affine::IDENTITY, |a, e| transform_step(e, Some(seed)).map(|s| s * a))?;
    (a != Affine::IDENTITY).then_some(a)
}

/// Make the raster effects of `effects`, the own effects of something inside an object (a fill's
/// or stroke's, or a member's), follow `a`, the linear part of the object's Transform effects
/// ([`contents_step`]), which apply after all of them. `seed` names the object whose Random shares
/// the Transform effects in `effects` take: a member's own id, and for a fill or stroke the id of
/// the object it is on. `outer` is what the Transform effects between them and `a` do to them (those
/// of the fill's or stroke's object and of the groups that hold it inside the object). A raster
/// effect that the Transform effects after it in `effects` move ([`followed`]) is set so that it
/// draws as those effects, then `outer` and then `a` transform it, whichever of them is applied
/// first. One that a Transform effect after it in `effects` holds back keeps its value through those
/// effects, so it is set to draw as `outer` and then `a` transform it. `false` when nothing changed.
pub(crate) fn follow_contents(effects: &mut [Effect], a: Affine, outer: Affine, seed: u64) -> bool {
    if a == Affine::IDENTITY || !effects.iter().any(|e| follows(&e.id) || has_stored(e)) {
        return false;
    }
    let mut changed = follow_stored(effects, |list| follow_contents(list, a, outer, seed));
    // The linear part of the Transform effects after the effect at hand, as `followed` reads it;
    // `None` once one of them holds the effect back, which they then leave as it is.
    let mut after = Some(Affine::IDENTITY);
    for e in effects.iter_mut().rev() {
        if e.id == "distort.transform" {
            after = after.and_then(|b| transform_step(e, Some(seed)).map(|s| b * s));
            continue;
        }
        if !follows(&e.id) {
            continue;
        }
        let b = outer * after.unwrap_or(Affine::IDENTITY);
        // The effect is still to be mapped by `b` when it is drawn, so it takes b⁻¹·a·b now:
        // drawn, it is a·b of what it was. A `b` that flattens the art takes `a` alone.
        let det = b.determinant();
        let c = if b == Affine::IDENTITY || !(det.is_finite() && det.abs() > 1e-12) { a } else { b.inverse() * a * b };
        if c.is_finite() {
            follow_transform(e, c, b);
            changed = true;
        }
    }
    changed
}

/// Make the raster effects of the fills and strokes of `n` follow the Transform effects of its own
/// effect list ([`contents_step`]), as they do while the object is drawn with them: for art that
/// applies those effects and keeps the fills and strokes. `false` when nothing changed.
pub fn follow_items(n: &mut Node) -> bool {
    let seed = n.id.0;
    let Some(a) = contents_step(&n.appearance.effects, seed) else { return false };
    follow_items_by(n, a, seed)
}

/// [`follow_items`] for `n` holding the fills and strokes of the object `seed` names whose own
/// effects are `owner` (the area of a compound shape, which carries none of the shape's effects).
pub(crate) fn follow_items_of(n: &mut Node, owner: &[Effect], seed: u64) -> bool {
    let Some(a) = contents_step(owner, seed) else { return false };
    follow_items_by(n, a, seed)
}

/// Make the raster effects of the fills and strokes of `n`, those of the object `seed` names, follow
/// `a` ([`follow_contents`]).
fn follow_items_by(n: &mut Node, a: Affine, seed: u64) -> bool {
    if !n.appearance.items.iter().any(|i| i.effects().iter().any(|e| follows(&e.id) || has_stored(e))) {
        return false;
    }
    let mut changed = false;
    for item in &mut n.appearance.items {
        changed |= follow_contents(item.effects_mut(), a, Affine::IDENTITY, seed);
    }
    changed
}

/// Make the raster effects of `items`, fills and strokes of the object `seed` names whose own
/// effects are `owner`, follow the Transform effects of `owner` ([`follow_contents`]): for art that
/// applies those effects to the object's path and draws each fill and stroke on it as a node of its
/// own.
pub(crate) fn follow_paints(items: &mut [AppearanceItem], owner: &[Effect], seed: u64) {
    let Some(a) = contents_step(owner, seed) else { return };
    for item in items {
        follow_contents(item.effects_mut(), a, Affine::IDENTITY, seed);
    }
}

/// `effects`, those of a fill or stroke of the object `seed` names whose own effects are `owner`,
/// with each raster effect following the Transform effects of `owner` as well ([`follow_contents`]):
/// the list to draw that fill's or stroke's raster effects from ([`raster_effects_of`], with the
/// same seed). Borrowed when nothing changes.
pub fn item_effects_in<'a>(owner: &[Effect], effects: &'a [Effect], seed: u64) -> Cow<'a, [Effect]> {
    let Some(a) = contents_step(owner, seed) else { return Cow::Borrowed(effects) };
    if !effects.iter().any(|e| follows(&e.id)) {
        return Cow::Borrowed(effects);
    }
    let mut out = effects.to_vec();
    if follow_contents(&mut out, a, Affine::IDENTITY, seed) { Cow::Owned(out) } else { Cow::Borrowed(effects) }
}

/// How many of the effects of `effects` that [`without_geometry`] keeps no longer follow the
/// Transform effects listed after `effects` ([`followed`]): those before the last visible Transform
/// effect among them that makes copies.
pub(crate) fn held_back(effects: &[Effect]) -> usize {
    let Some(last) = effects.iter().rposition(holds_back) else { return 0 };
    effects.get(..last).unwrap_or_default().iter().filter(|e| !crate::is_geometry(&e.id)).count()
}

/// Does `e` stop the raster effects listed before it from following the Transform effects after
/// it ([`followed`]): is it a visible Transform effect that makes copies?
pub(crate) fn holds_back(e: &Effect) -> bool {
    // Random changes how far each copy moves, not how many there are.
    transform_step(e, Some(0)).is_none()
}

/// What `e`, an effect of the object `seed` names, does to the raster effects listed before it
/// ([`followed`]): the linear part of its map when it is a visible Transform effect that moves the
/// art once (with Random on, the map of that object's shares), the identity when it is no Transform
/// effect, is hidden or has Transform Objects off (the art stays where it is), and `None` when it
/// makes copies, or when it has Random on and there is no `seed`.
pub(crate) fn transform_step(e: &Effect, seed: Option<u64>) -> Option<Affine> {
    if e.id != "distort.transform" || !e.visible {
        return Some(Affine::IDENTITY);
    }
    let p = merged_params(&e.id, &e.params);
    if !flag(&p, "objects", true) {
        return Some(Affine::IDENTITY);
    }
    if seed.is_none() && flag(&p, "random", false) {
        return None;
    }
    let (map, copies) = crate::distort::transform_map(Rect::ZERO, &p, seed.unwrap_or_default());
    (copies == 0).then(|| map.with_translation(Vec2::ZERO))
}

/// Most places the Transform effects after a Rasterize effect put its image in, the original's
/// included ([`rasterize_stage`]): as many as one Transform effect asks for at most. Transform
/// effects that each make copies multiply them (two of 1000 copies ask for a million), and each
/// place is drawn, and exported as an image object, on its own.
const MAX_IMAGE_PLACES: usize = 1001;

/// Most times the image of a Rasterize effect is drawn for the Transform and raster effects after
/// it: once in each of its places ([`MAX_IMAGE_PLACES`]) for the art, and once more for each raster
/// effect listed after a run of those Transform effects, which paints around all the places
/// ([`placed_image_end`]). A later run draws all of that again in each of its own places, also when
/// it moves the image a later Rasterize effect makes of it: what that image holds is measured and
/// outlined in each place. So no placed image is in more places than this, counted through the
/// placed images around it: past it, a later image is made of the copied art
/// ([`within_image_limits`]).
pub const MAX_IMAGE_DRAWS: usize = 4 * MAX_IMAGE_PLACES;

/// Most images that Transform effects place inside one another, each made by a Rasterize effect of
/// what the one before it places: each is measured and drawn within the next.
const MAX_IMAGE_DEPTH: usize = 8;

/// What a visible effect listed after a Rasterize effect does to its image ([`last_image_run`]).
enum ImageStep {
    /// A Transform effect that moves or copies the image, and how many places it makes of one.
    Move(usize),
    /// A raster effect, which paints around the image.
    Paint,
    /// A Rasterize effect, which makes one image of all it takes, and paints around it as the other
    /// raster effects do.
    Image,
    /// An effect that reshapes or replaces the art the image is made of.
    Other,
}

/// The last run of Transform effects that moves a Rasterize image ([`last_image_run`]).
struct ImageRun {
    /// The indices of its effects.
    at: Vec<usize>,
    /// The visible effects after it.
    tail: Vec<ImageStep>,
    /// The indices of earlier Transform effects whose images would pass the limits inside the image
    /// of this one: they move the art that a later image is made of ([`within_image_limits`]).
    art: Vec<usize>,
}

/// How often the images of the Rasterize effects are drawn for the effects after them.
struct ImageDraws {
    /// The places the Transform effects put the image of the last Rasterize effect before them in.
    places: usize,
    /// The draws of the innermost placed image for the runs of Transform effects, counted through
    /// all the placed images around it. Every other placed image is drawn less often.
    draws: usize,
    /// The raster effects after the last of those runs, Rasterize effects included.
    paints: usize,
    /// Whether a Transform effect puts an image anywhere.
    moved: bool,
    /// How many placed images are nested in the last one.
    depth: usize,
    /// Whether a Rasterize effect is listed after the last run.
    imaged: bool,
    /// Whether the last effect is one of a run.
    in_run: bool,
}

impl ImageDraws {
    fn new() -> Self {
        ImageDraws { places: 1, draws: 1, paints: 0, moved: false, depth: 0, imaged: false, in_run: false }
    }

    /// The draws of the innermost placed image, for the raster effects after the last run too.
    fn drawn(&self) -> usize {
        self.draws.saturating_mul(self.paints.saturating_add(1))
    }

    /// Whether these stay within [`MAX_IMAGE_PLACES`] and what `room` has left.
    fn fit(&self, room: &ImageRoom) -> bool {
        self.places <= MAX_IMAGE_PLACES && room.left_after(self.drawn(), self.depth).is_some()
    }

    /// The draws for the effects `steps`. Those from `end` on are listed after the last run.
    fn of(steps: &[(usize, ImageStep)], end: usize) -> Self {
        let mut draws = Self::new();
        for (i, (_, s)) in steps.iter().enumerate() {
            match s {
                ImageStep::Move(n) => draws.place(*n),
                ImageStep::Paint => draws.paint(),
                ImageStep::Image => draws.image(),
                // From an effect that reshapes the art on, the image is made of the reshaped art.
                ImageStep::Other if i < end => draws = Self::new(),
                ImageStep::Other => {}
            }
        }
        draws
    }

    /// A Transform effect that moves the art follows. The first one of a run moves what the effects
    /// before it draw: one image that a Rasterize effect made of the images placed before.
    fn enter_run(&mut self) {
        if !std::mem::replace(&mut self.in_run, true) && std::mem::take(&mut self.imaged) {
            self.depth += 1;
            self.places = 1;
        }
    }

    /// A Transform effect puts the image in `n` places for each of its own.
    fn place(&mut self, n: usize) {
        self.enter_run();
        // Each place draws all that the effects before the run draw.
        self.draws = self.drawn().saturating_mul(n);
        self.paints = 0;
        self.places = self.places.saturating_mul(n);
        self.moved = true;
    }

    /// A raster effect paints around the places of the image. Before any Transform effect it paints
    /// around the image itself, which draws no place again.
    fn paint(&mut self) {
        self.in_run = false;
        self.paints += usize::from(self.moved);
    }

    /// A Rasterize effect makes one image of the places of the image, and paints around them.
    fn image(&mut self) {
        self.paint();
        self.imaged = self.moved;
    }
}

/// The number of image placements made by a Transform effect that moves or copies the image.
pub(crate) fn transform_image_places(p: &Value, seed: u64) -> Option<usize> {
    let (map, copies) = crate::distort::transform_map(Rect::ZERO, p, seed);
    (copies > 0 || map != Affine::IDENTITY).then_some(copies + 1)
}

/// The visible effects of `effects`, those of the object `seed` names, after its first visible
/// Rasterize effect, without the Transform effects that leave the art where it is (Transform Objects
/// off, or no move and no copies). Those at `moves_art` ([`within_image_limits`]) move the art that a
/// later Rasterize effect makes its image of.
fn image_steps(effects: &[Effect], moves_art: &[usize], seed: u64) -> Option<Vec<(usize, ImageStep)>> {
    let first = effects.iter().position(|e| e.visible && e.id == RASTERIZE)?;
    let step = |i: usize, e: &Effect| {
        if e.id == RASTERIZE {
            return Some(ImageStep::Image);
        }
        if e.id != "distort.transform" {
            return Some(if crate::is_raster(&e.id) { ImageStep::Paint } else { ImageStep::Other });
        }
        let p = merged_params(&e.id, &e.params);
        if moves_art.binary_search(&i).is_ok() {
            return flag(&p, "objects", true).then_some(ImageStep::Other);
        }
        transform_image_places(&p, seed).map(ImageStep::Move)
    };
    Some(effects.iter().enumerate().skip(first + 1).filter(|(_, e)| e.visible).filter_map(|(i, e)| Some((i, step(i, e)?))).collect())
}

/// The last run of Transform effects of `effects`, those of the object `seed` names, that moves the
/// image of the Rasterize effects before it instead of the art they are made from: the indices of
/// those Transform effects, which no other visible effect is listed between, and the visible effects
/// after them. Those at `moves_art` move the art ([`image_steps`]). Past what `room` has left, the
/// first runs move the art too, and as many of the last ones as fit keep their images. `None` when
/// there is no such run, and when the last one takes more places or draws on its own than
/// [`ImageDraws::fit`] allows.
fn last_image_run(effects: &[Effect], moves_art: &[usize], seed: u64, room: &ImageRoom) -> Option<ImageRun> {
    let mut steps = image_steps(effects, moves_art, seed)?;
    let is_run = |s: &ImageStep| matches!(s, ImageStep::Move(_));
    let end = 1 + steps.iter().rposition(|(_, s)| is_run(s))?;
    let start = steps[..end].iter().rposition(|(_, s)| !is_run(s)).map_or(0, |before| before + 1);
    let mut art = vec![];
    if !ImageDraws::of(&steps, end).fit(room) {
        // The images that hold what earlier runs place, the last one first: each is made by the first
        // Rasterize effect after a run. The earliest one within the limits with the images after it
        // is made without images placed in it.
        let mut placed = false;
        let mut images = vec![];
        for (i, (_, s)) in steps[..start].iter().enumerate() {
            placed |= is_run(s);
            if matches!(s, ImageStep::Image) && std::mem::take(&mut placed) {
                images.push(i);
            }
        }
        let fits = |image: &usize| ImageDraws::of(&steps[*image..], end - image).fit(room);
        let image = images.into_iter().rev().take(MAX_IMAGE_DEPTH + 1).take_while(fits).last()?;
        art = steps[..image].iter().filter(|(_, s)| is_run(s)).map(|(i, _)| *i).collect();
    }
    let tail = steps.split_off(end).into_iter().map(|(_, s)| s).collect();
    let at = steps.split_off(start).into_iter().map(|(i, _)| i).collect();
    Some(ImageRun { at, tail, art })
}

/// The Transform effects of `effects`, those of the object `seed` names, that move the art a later
/// image is made of, for the image that their last run of Transform effects moves
/// ([`last_image_run`]): those at `moves_art`, and past what `room` has left for the images placed in
/// it those before the first image within the limits. Their indices, in order.
fn within_image_limits(effects: &[Effect], moves_art: &[usize], seed: u64, room: &ImageRoom) -> Vec<usize> {
    let mut all = last_image_run(effects, moves_art, seed, room).map(|run| run.art).unwrap_or_default();
    all.extend_from_slice(moves_art);
    all.sort_unstable();
    all
}

/// The index of the first Transform effect of `effects`, those of a fill or stroke of the object `seed`
/// names, that moves or copies the image of a Rasterize effect before it ([`image_steps`]). One before
/// an effect that reshapes the art moves the art instead.
pub(crate) fn first_image_move(effects: &[Effect], seed: u64) -> Option<usize> {
    let steps = image_steps(effects, &[], seed)?;
    let reshaped = steps.iter().rposition(|(_, step)| matches!(step, ImageStep::Other)).map_or(0, |last| last + 1);
    steps[reshaped..].iter().find_map(|(i, step)| matches!(step, ImageStep::Move(_)).then_some(*i))
}

/// Is `e` a visible Transform effect, which can move the image of a Rasterize effect before it?
pub(crate) fn moves_image(e: &Effect) -> bool {
    e.visible && e.id == "distort.transform"
}

/// The Transform effects of `n` that move the art a later image is made of ([`within_image_limits`]):
/// none but in the art made to place images ([`ImageMarks::moves_art`]). A document cannot name any.
pub(crate) fn moves_art(n: &Node) -> &[usize] {
    match &n.extras().image_marks {
        Some(marks) => &marks.moves_art,
        None => &[],
    }
}

/// The marks of `n` ([`ImageMarks`]) with the Transform effects of its own list that place no image
/// within the limits ([`within_image_limits`]), those with the images around a symbol instance or
/// inline graphic whose art `n` is in included ([`ImageRoom::in_symbols`]). [`staged`] and
/// [`crate::placed_image_group`] count on from its draws.
pub(crate) fn image_marks_within(n: &Node) -> ImageMarks {
    let mut marks = n.extras().image_marks.as_deref().cloned().unwrap_or_default();
    marks.moves_art = within_image_limits(&n.appearance.effects, &marks.moves_art, n.id.0, &ImageRoom::in_symbols(n));
    marks
}

/// The blend mode that the pixels of `n`'s own raster effects are drawn with ([`ImageMarks::blend`]):
/// Normal but in the art made to place the image of a fill or stroke ([`crate::item_image_group`]).
pub fn pixels_blend(n: &Node) -> BlendMode {
    n.extras().image_marks.as_ref().map_or(BlendMode::Normal, |marks| marks.blend)
}

/// Draw the image that the effects of `n` make with the blend mode `blend` of the fill or stroke that
/// `n` is: as the mode of `n`, or as that of its pixels alone ([`pixels_blend`]) when shadows or glows
/// with modes of their own draw beside the image. An effect that changes pixels takes the shadows and
/// glows listed before it into its pixels, also those before the last Transform effect that places
/// the image ([`placed_image_end`]).
pub(crate) fn blend_image(n: &mut Node, blend: BlendMode) {
    if blend == BlendMode::Normal {
        return;
    }
    let effects = &n.appearance.effects;
    let fx = placed_image_end(n)
        .map(|end| raster_effects(&effects[end..]))
        .filter(|tail| tail.iter().any(changes_pixels))
        .unwrap_or_else(|| raster_effects(effects));
    let beside = crate::beside_pixels(&fx).iter().any(paints_with_mode);
    if beside {
        n.extras_mut().image_marks.get_or_insert_default().blend = blend;
    } else {
        n.blend = blend;
    }
}

/// Does `fx` paint a shadow or glow that shows, which has a blend mode of its own?
pub fn paints_with_mode(fx: &RasterFx) -> bool {
    match fx {
        RasterFx::DropShadow { opacity, .. } | RasterFx::OuterGlow { opacity, .. } | RasterFx::InnerGlow { opacity, .. } => *opacity > 0.0,
        _ => false,
    }
}

/// Does `fx` draw the content as pixels instead of letting it draw directly?
pub fn changes_pixels(fx: &RasterFx) -> bool {
    match fx {
        RasterFx::Feather { radius, .. } | RasterFx::GaussianBlur { radius, .. } => *radius > 0.0,
        RasterFx::Pixel(_) | RasterFx::Rasterize(_) => true,
        _ => false,
    }
}

/// What is left of [`MAX_IMAGE_DRAWS`] and [`MAX_IMAGE_DEPTH`] for the images that an object, or its
/// fills and strokes, place.
pub(crate) struct ImageRoom {
    /// The draws left, those of the images around the object and of its own raster effects counted.
    draws: usize,
    /// How often each place of an image is drawn for those.
    each: usize,
    /// The images around the object.
    images: usize,
}

impl ImageRoom {
    /// The room for a list of effects that no other image is around.
    const WHOLE: Self = Self { draws: MAX_IMAGE_DRAWS, each: 1, images: 0 };

    /// Room for `n`'s own images, including placements around the art that contains it.
    /// Placements from `n`'s own list already count together.
    fn in_symbols(n: &Node) -> Self {
        match n.extras().image_marks.as_deref().filter(|marks| marks.symbol_images > 0) {
            Some(marks) => Self { draws: MAX_IMAGE_DRAWS, each: marks.draws.max(1), images: marks.symbol_images },
            None => Self::WHOLE,
        }
    }

    /// The room for `n`, whose fills and strokes `paints` raster effects are drawn around. The marks on
    /// `n` ([`ImageMarks`]) count the images around it.
    pub(crate) fn of(n: &Node, paints: usize) -> Self {
        let (draws, images) = n.extras().image_marks.as_ref().map_or((1, 0), |marks| (marks.draws.max(1), marks.images));
        Self { draws: MAX_IMAGE_DRAWS, each: draws.saturating_mul(paints.saturating_add(1)), images }
    }

    /// The draws left after images that draw the innermost one `draws` times, with `inside` images nested
    /// in the last one. `None` when they do not fit.
    fn left_after(&self, draws: usize, inside: usize) -> Option<usize> {
        self.draws.checked_sub(draws.saturating_mul(self.each)).filter(|_| self.images.saturating_add(inside) <= MAX_IMAGE_DEPTH)
    }

    /// The Transform effects of `effects`, those of the object `seed` names, that move the art a later
    /// image is made of when the images placed in this room are as many of the last ones as fit:
    /// those at `moves_art` are among them ([`within_image_limits`]).
    pub(crate) fn moves_art(&self, effects: &[Effect], moves_art: &[usize], seed: u64) -> Vec<usize> {
        within_image_limits(effects, moves_art, seed, self)
    }

    /// Take the room for the images that the effects of `image` place. `false`, with nothing taken, when
    /// they place none or do not fit.
    pub(crate) fn take(&mut self, image: &Node) -> bool {
        let Some((draws, inside)) = image_draws(&image.appearance.effects, moves_art(image), image.id.0) else { return false };
        let Some(left) = self.left_after(draws, inside) else { return false };
        self.draws = left;
        true
    }
}

/// How often the innermost image that the Transform effects of `effects`, those of the object `seed`
/// names, place is drawn ([`ImageDraws::drawn`]), and how many placed images are nested in the last
/// one. Those at `moves_art` move the art ([`within_image_limits`]). `None` when they place none
/// ([`rasterize_stage`], [`placed_image_end`]).
pub(crate) fn image_draws(effects: &[Effect], moves_art: &[usize], seed: u64) -> Option<(usize, usize)> {
    let run = last_image_run(effects, moves_art, seed, &ImageRoom::WHOLE)?;
    if !run.tail.iter().all(|s| matches!(s, ImageStep::Paint | ImageStep::Image)) {
        return None;
    }
    let steps = image_steps(effects, &within_image_limits(effects, moves_art, seed, &ImageRoom::WHOLE), seed)?;
    let draws = ImageDraws::of(&steps, steps.len());
    Some((draws.drawn(), draws.depth))
}

/// Gives the visible Rasterize effects of `effects` pixels `k` times as large. One that takes the
/// document's resolution, `ppi`, gets a resolution of its own. Returns `None` if the new resolution
/// or the room scaled by the placement falls outside the Rasterize options' ranges.
pub(crate) fn scale_pixels(effects: &mut [Effect], k: f64, ppi: f64) -> Option<()> {
    const ROUNDING: f64 = 1e-9;
    if (k - 1.0).abs() <= ROUNDING {
        return Some(());
    }
    for e in effects.iter_mut().filter(|e| e.visible && e.id == RASTERIZE) {
        let params = merged_params(&e.id, &e.params);
        let image = Rasterize::parse(&params);
        let resolution = image.ppi.unwrap_or(ppi) / k;
        if !(1.0 - ROUNDING..=2400.0 * (1.0 + ROUNDING)).contains(&resolution)
            || !(0.0..=MAX_ADD_AROUND * (1.0 + ROUNDING)).contains(&(image.add_around * k))
        {
            return None;
        }
        if !e.params.is_object() {
            e.params = Value::Object(Map::new());
        }
        e.params["useDocumentResolution"] = json!(false);
        e.params["resolution"] = json!(resolution);
        // Placement scales the room the image draws.
        if num(&params, "addAround", 0.0) != image.add_around {
            e.params["addAround"] = json!(image.add_around);
        }
    }
    Some(())
}

/// The Transform effects in `n`'s own list that move the image of its Rasterize effect instead of the
/// art it is made from: the indices of the visible Transform effects at the end of the list that
/// move or copy the art, when a visible Rasterize effect is listed before them and the Transform
/// effects after the last Rasterize effect before them together ask for no more than
/// [`MAX_IMAGE_PLACES`]. One with Random on takes the shares of `n`. Effects
/// apply in the order they are listed, so the image is made of the art before those Transform
/// effects and moves with them, its pixel grid and room around the art included, with what the
/// raster effects between the two paint; each copy, and each copy of a copy, carries the same image
/// ([`stage_maps`]). `None` when there is no such Transform effect, when another visible effect is
/// listed after them ([`placed_image_end`]), when their copies pass that limit, or when `n` is in the
/// art of a symbol instance or inline graphic that images are placed of and even its last image does
/// not fit in the limits with those images.
pub fn rasterize_stage(n: &Node) -> Option<Vec<usize>> {
    let run = last_run_of(n)?;
    run.tail.is_empty().then_some(run.at)
}

/// The last run of Transform effects of `n` that moves an image ([`last_image_run`]), within the limits
/// with the images around the symbol instances and inline graphics whose art `n` is in
/// ([`ImageRoom::in_symbols`]).
fn last_run_of(n: &Node) -> Option<ImageRun> {
    last_image_run(&n.appearance.effects, moves_art(n), n.id.0, &ImageRoom::in_symbols(n))
}

/// Where the effects of `n` split when raster effects are listed after the Transform effects that move
/// the image of a Rasterize effect ([`rasterize_stage`]): the index after the last of those Transform
/// effects. The effects before it place the image, and the raster effects from it on paint around
/// what they place ([`crate::placed_image_group`]). `None` when no raster effect is listed after
/// them, and past [`MAX_IMAGE_DRAWS`], the images around a symbol instance or inline graphic whose art
/// `n` is in counted. Also `None` when any other effect is: a geometry effect
/// listed there reshapes the art, not its pixels, so the image is made of the reshaped art, as when
/// no Transform effect is listed between the Rasterize effect and that one.
pub(crate) fn placed_image_end(n: &Node) -> Option<usize> {
    let ImageRun { at, tail, .. } = last_run_of(n)?;
    let paints = !tail.is_empty() && tail.iter().all(|s| matches!(s, ImageStep::Paint | ImageStep::Image));
    paints.then(|| at.last().map(|i| i + 1)).flatten()
}

/// `fx` without the Rasterize effects before the last [`MAX_RASTERIZE`].
pub fn drawn_rasterize(fx: &[RasterFx]) -> Cow<'_, [RasterFx]> {
    let is_rasterize = |fx: &RasterFx| matches!(fx, RasterFx::Rasterize(_));
    let count = fx.iter().filter(|fx| is_rasterize(fx)).count();
    if count <= MAX_RASTERIZE {
        return Cow::Borrowed(fx);
    }
    let mut left_out = count - MAX_RASTERIZE;
    Cow::Owned(
        fx.iter()
            .filter(|fx| {
                let out = left_out > 0 && is_rasterize(fx);
                left_out -= usize::from(out);
                !out
            })
            .cloned()
            .collect(),
    )
}

/// The box of the image that the last Rasterize effect of `effects` on white, without Create
/// Clipping Mask, makes of art with the bounds `bounds`, as a path with its fill rule: Feather,
/// Inner Glow and Rasterize with Create Clipping Mask after it clip to that box, whatever other
/// raster effects are listed in between. `None` when `effects`, those of the object `seed` names,
/// hold no such Rasterize effect that is drawn ([`drawn_rasterize`]). `ppi` is the document's raster
/// effects resolution.
pub fn white_image_outline(effects: &[Effect], bounds: Option<Rect>, ppi: f64, seed: u64) -> Option<(BezPath, FillRule)> {
    let (mut area, mut outline) = (bounds, None);
    for fx in drawn_rasterize(&raster_effects_of(effects, seed)).iter() {
        area = area.map(|b| fx.at_document_ppi(ppi).spread(b, 72.0 / ppi));
        if matches!(fx, RasterFx::Rasterize(Rasterize { white: true, clipping_mask: false, .. })) {
            outline = area.map(|b| (craft_geom::shapes::rectangle(b).to_bezpath(), FillRule::NonZero));
        }
    }
    outline
}

/// `outline` in each place `maps` put it ([`stage_maps`]), without those that flatten it, as one
/// path with its fill rule. Places whose boxes do not overlap keep the contours and the rule of
/// `outline`. Places that overlap cover, under the nonzero rule, all that any of them covers: each
/// is the area of `outline` with its contours one way round ([`one_way_outline`]), so that they do
/// not cancel out. The path holds the places that [`outline_in_places`] does.
pub fn placed_outline(outline: &(BezPath, FillRule), maps: &[Affine]) -> (BezPath, FillRule) {
    OutlinePlacements::default().place(outline, maps)
}

/// The placement budget shared by the parts of one outline.
#[derive(Default)]
pub struct OutlinePlacements {
    spent: Option<Budget>,
}

impl OutlinePlacements {
    /// Places this part's outlines within the remaining budget.
    pub fn place(&mut self, (outline, rule): &(BezPath, FillRule), maps: &[Affine]) -> (BezPath, FillRule) {
        let held = held_places(outline, maps, &mut self.spent);
        match boxes_overlap(outline.bounding_box(), &held).then(|| one_way_outline(outline, *rule, held.len())).flatten() {
            Some(area) => (in_places(&area, &held), FillRule::NonZero),
            None => (in_places(outline, &held), *rule),
        }
    }
}

/// The outline, with its fill rule, of the images and paths of several fills and strokes in `group`
/// ([`crate::placed_image_group`]) as one area. `outline` gives that of each of them: the image it
/// places, else its art. `None` when none has an outline.
pub fn members_outline(group: &Node, outline: &dyn Fn(&Node) -> Option<(BezPath, FillRule)>) -> Option<(BezPath, FillRule)> {
    let shape = |c: &Arc<Node>| {
        let (path, of) = outline(c)?;
        let mut n = Node::path(c.id, PathData::from_bezpath(&path), vectorcraft_doc::Appearance::default());
        if let NodeKind::Path { rule, .. } = &mut n.kind {
            *rule = of;
        }
        Some(Arc::new(n))
    };
    crate::geometric_clip_outline(&Node::group(group.id, group.children()?.iter().filter_map(shape).collect()))
}

/// The places of `maps`, the top one, their last, first, that the outline of an image holds: those
/// that do not flatten it, until `outline` in all of them would pass the anchors or the lines that
/// geometry effects may make of a path ([`Budget::EFFECTS`]). A place left out fails an evaluation
/// that requires whole effects ([`crate::try_whole_effects`]).
fn held_places(outline: &BezPath, maps: &[Affine], spent: &mut Option<Budget>) -> Vec<Affine> {
    let mut held = vec![];
    for map in maps.iter().rev() {
        let det = map.determinant();
        if !det.is_finite() || det.abs() <= 1e-12 {
            continue;
        }
        let cost = Budget::of(&PathData::from_bezpath(&(*map * outline.clone())));
        let total = spent.map_or(cost, |used| used.plus(cost));
        if spent.is_some() && !Budget::EFFECTS.fits(total) {
            crate::note_incomplete_effect();
            break;
        }
        *spent = Some(total);
        held.push(*map);
    }
    held
}

/// Do the boxes around `bounds` in two of `places` share an area?
fn boxes_overlap(bounds: Rect, places: &[Affine]) -> bool {
    let mut boxes: Vec<Rect> = places.iter().map(|m| m.transform_rect_bbox(bounds)).collect();
    boxes.sort_by(|a, b| a.x0.total_cmp(&b.x0));
    boxes.iter().enumerate().any(|(i, a)| boxes.iter().skip(i + 1).take_while(|b| b.x0 < a.x1).any(|b| a.y0 < b.y1 && b.y0 < a.y1))
}

/// `outline` in each of `places` as one path, a reflected place turned back to run the way the
/// others do.
fn in_places(outline: &BezPath, places: &[Affine]) -> BezPath {
    let mut out = BezPath::new();
    for map in places {
        let place = *map * outline.clone();
        out.extend(if map.determinant() < 0.0 { place.reverse_subpaths() } else { place });
    }
    out
}

/// The places of an image that `inner` places inside another one, in each place `maps` put that
/// one, in the order they paint.
pub fn nested_places(maps: &[Affine], inner: &[Affine]) -> Vec<Affine> {
    maps.iter().flat_map(|m| inner.iter().map(move |x| *m * *x)).collect()
}

/// The contours of `outline` itself in the places that [`placed_outline`] holds, as one path: what a
/// highlight draws and what bounds are measured on. Places that overlap can cancel out in it.
pub fn outline_in_places(outline: &BezPath, maps: &[Affine]) -> BezPath {
    in_places(outline, &held_places(outline, maps, &mut None))
}

/// Placement parts spend from the same remaining budget.
#[cfg(test)]
#[test]
fn placement_parts_share_the_outline_budget() {
    let square = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 4.0, 4.0));
    let outline = (square.to_bezpath(), FillRule::NonZero);
    let mut placements = OutlinePlacements { spent: Some(Budget::EFFECTS.minus(Budget::of(&square))) };
    let maps = [Affine::IDENTITY];
    assert_eq!(placements.place(&outline, &maps), outline);
    assert!(placements.place(&outline, &maps).0.elements().is_empty());
}

/// The precision of the area [`one_way_outline`] resolves, in points: contours thinner than it are
/// left out.
const OUTLINE_PRECISION: f64 = 1e-4;

/// What a subpath counts for at most in [`MAX_SUBPATH_PAIRS`]: `craft_pathops` refuses a path whose
/// segments overlap in more than half as many pairs.
const MAX_SWEEP_PAIRS: usize = 1 << 23;

/// The most pairs of anchors in the subpaths that [`one_way_outline`] resolves one by one, each
/// subpath counting as the square of its anchors.
const MAX_SUBPATH_PAIRS: usize = 4 * MAX_SWEEP_PAIRS;

/// The area `outline` fills by `rule`, for the nonzero rule: no point winds the negative way, so
/// copies of it that overlap never cancel out. When the whole is too complex to resolve or the
/// result can't be verified, as when `outline` winds more than eight times around a point, or when
/// `places` of the area would pass [`Budget::EFFECTS`] and one costs over an eighth and 64 anchors
/// or lines more than `outline`, it is covered by its subpaths instead, holes filled in: each the
/// verified area it winds around, or else its box. That covers all of the art, never less, and
/// fails an evaluation that requires whole effects ([`crate::try_whole_effects`]). `None` when
/// `outline` fills no area.
fn one_way_outline(outline: &BezPath, rule: FillRule, places: usize) -> Option<BezPath> {
    let art = PathData::from_bezpath(outline);
    let cost = Budget::of(&art);
    let share = Budget { anchors: Budget::EFFECTS.anchors / places.max(1), lines: Budget::EFFECTS.lines / places.max(1) };
    let slack = Budget { anchors: cost.anchors / 8 + 64, lines: cost.lines / 8 + 64 };
    let most = share.at_least(cost.plus(slack));
    // A union with nothing, which is an error unless the windings that the sweep gives the art add up.
    let nothing = PathData::default();
    let resolve = |path: &PathData, rule| {
        craft_pathops::try_boolean_checked(path, rule, &nothing, FillRule::NonZero, craft_pathops::BoolOp::Union, OUTLINE_PRECISION).ok()
    };
    let turned = |mut area: PathData| {
        if area.subpaths.iter().map(|sp| sp.signed_area()).sum::<f64>() < 0.0 {
            area.reverse();
        }
        area
    };
    let area = resolve(&art, rule).filter(|area| most.fits(Budget::of(area))).map(turned).unwrap_or_else(|| {
        crate::note_incomplete_effect();
        // What the areas of the subpaths may cost beyond the subpaths themselves.
        let mut spare = most.minus(cost);
        let mut pairs = MAX_SUBPATH_PAIRS;
        let mut cover = PathData::default();
        for sp in art.subpaths {
            let compared = sp.anchors.len().saturating_mul(sp.anchors.len()).min(MAX_SWEEP_PAIRS);
            let one = PathData::single(sp);
            let own = Budget::of(&one);
            let mut area = None;
            if compared <= pairs {
                pairs -= compared;
                area = resolve(&one, FillRule::NonZero).filter(|area| own.plus(spare).fits(Budget::of(area)));
            }
            let Some(area) = area.or_else(|| one.bounds().filter(|b| b.is_finite()).map(craft_geom::shapes::rectangle)) else { continue };
            spare = spare.minus(Budget::of(&area).minus(own));
            cover.subpaths.extend(turned(area).subpaths);
        }
        cover
    });
    (!area.is_empty()).then(|| area.to_bezpath())
}

/// `n` with its Transform effects at `at` hidden ([`rasterize_stage`]): what the image of the
/// Rasterize effect before them is made from. Its marks ([`ImageMarks`]) count how often that image and
/// those around it are drawn, and name the Transform effects that place no image in it
/// ([`within_image_limits`]). With no `at`, nothing is hidden and no draws are added.
pub fn staged(n: &Node, at: &[usize]) -> Node {
    let places_of = |e: &Effect| crate::distort::transform_map(Rect::ZERO, &merged_params(&e.id, &e.params), n.id.0).1.saturating_add(1);
    let places = at.iter().filter_map(|&i| n.appearance.effects.get(i)).map(places_of).fold(1, usize::saturating_mul);
    let mut marks = image_marks_within(n);
    marks.draws = marks.draws.saturating_mul(places);
    marks.images = marks.images.saturating_add(usize::from(!at.is_empty()));
    let mut stage = n.clone();
    hide(&mut stage.appearance.effects, at);
    if !at.is_empty()
        && crate::reshape::images_as_whole(n)
        && let Some(children) = n.children()
    {
        // Members already count any enclosing placements. Add this one.
        stage.extras_mut().image_marks = Some(Box::new(ImageMarks { draws: places, images: 1, ..Default::default() }));
        let children = children.iter().map(|c| shared_art_in_images(c, &stage).map_or_else(|| Arc::clone(c), Arc::new)).collect();
        if let Some(slot) = stage.children_mut() {
            *slot = children;
        }
    }
    stage.extras_mut().image_marks = Some(Box::new(marks));
    stage
}

/// Hide the effects of `effects` at `at`.
fn hide(effects: &mut [Effect], at: &[usize]) {
    for &i in at {
        if let Some(e) = effects.get_mut(i) {
            e.visible = false;
        }
    }
}

/// The maps the Transform effects of `n` at `at` ([`rasterize_stage`]) place the Rasterize image by.
/// `geometry` gives what a list of effects makes of the path of `n`, and the [`Carry`] of that pass.
/// Each effect's map is about its reference point on the bounds of the geometry it takes
/// ([`StagedArt::bounds`]), with the room the raster effects before it add
/// ([`geometry_params`]), with Random on by the shares of `n`, the last one outermost. A
/// Transform effect with copies places the image once more for each copy, copy `k` through its map
/// `k` times, and one after another with copies repeats every place the earlier one made. The maps
/// come in the order the images paint, the lowest first: the last copy lowest and the original on
/// top, as copied objects stack. The copies stop before one reaches too far from the origin
/// ([`crate::distort::within_reach`]), as in the geometry pass, and fewer copies than an effect asks
/// for fail an evaluation that requires whole effects ([`crate::try_whole_effects`]). `None` when
/// the geometry before those Transform effects is empty or a map is not a number.
pub fn stage_maps(n: &Node, at: &[usize], geometry: &dyn Fn(&[Effect]) -> (PathData, Carry)) -> Option<Vec<Affine>> {
    stage_maps_with(n, at, geometry, &mut |_, _| Some(()))
}

/// [`stage_maps`], or `None` when it would give more than `most` maps. No copy after the first one past
/// `most` is made to find that out, and no map of the Transform effect that makes it.
pub(crate) fn stage_maps_within(n: &Node, at: &[usize], geometry: &dyn Fn(&[Effect]) -> (PathData, Carry), most: usize) -> Option<Vec<Affine>> {
    stage_maps_within_reporting(n, at, geometry, most, crate::note_incomplete_effect)
}

/// Like [`stage_maps_within`], with a separate report for copies omitted from the returned maps.
pub(crate) fn stage_maps_within_reporting(
    n: &Node,
    at: &[usize],
    geometry: &dyn Fn(&[Effect]) -> (PathData, Carry),
    most: usize,
    omitted: impl FnMut(),
) -> Option<Vec<Affine>> {
    let moves_art = image_marks_within(n).moves_art;
    let (maps, _) = placed_art((&n.appearance.effects, &moves_art), at, geometry, n.id.0, (most, &mut |_, _| Some(())), omitted)?;
    lowest_first(maps)
}

/// What [`placed_art`] calls for each Transform effect: with its merged params, which the call can change
/// before the effect applies, and the map they give for the next copy or the move. `None` stops there.
type EachStep<'a> = &'a mut dyn FnMut(&mut Value, Affine) -> Option<()>;

/// [`stage_maps`] that calls `each` for each of the Transform effects, in order.
pub(crate) fn stage_maps_with(n: &Node, at: &[usize], geometry: &dyn Fn(&[Effect]) -> (PathData, Carry), each: EachStep<'_>) -> Option<Vec<Affine>> {
    let moves_art = image_marks_within(n).moves_art;
    let (maps, _) = placed_art((&n.appearance.effects, &moves_art), at, geometry, n.id.0, (usize::MAX, each), crate::note_incomplete_effect)?;
    lowest_first(maps)
}

/// `maps` of [`placed_art`] in paint order (lowest first), or `None` when one is not a number.
fn lowest_first(maps: Vec<Affine>) -> Option<Vec<Affine>> {
    maps.iter().all(|m| m.is_finite()).then_some(maps)
}

#[cfg(test)]
thread_local! {
    /// How many maps [`placed_art`] made for copies.
    pub(crate) static COPY_MAPS_MADE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The geometry a Transform effect that moves a Rasterize image takes, to measure its reference
/// point on: `path` in each of `places`. The copies are in `path`, with one place, while they hold
/// no more anchors than a Transform effect copies ([`crate::distort::MAX_COPY_ANCHORS`]). Past that
/// they are places of `path`: a place is a map, so it costs the same for any number of anchors.
/// `carry` lists the Transform effects that the geometry pass left out before any place was made.
struct StagedArt {
    path: PathData,
    places: Vec<Affine>,
    carry: Carry,
}

impl StagedArt {
    /// What `effects` make of the path that `geometry` applies effects to, that of the object `seed`
    /// names. The Transform effects that move an earlier image inside the one being placed copy its
    /// places ([`placed_art`]); those at `moves_art` move the art ([`within_image_limits`]).
    fn of((effects, moves_art): (&[Effect], &[usize]), geometry: &dyn Fn(&[Effect]) -> (PathData, Carry), seed: u64) -> Option<Self> {
        let paints = |s: &ImageStep| matches!(s, ImageStep::Paint | ImageStep::Image);
        let inner = last_image_run(effects, moves_art, seed, &ImageRoom::WHOLE).filter(|run| run.tail.iter().all(paints));
        match inner {
            Some(run) => placed_art((effects, moves_art), &run.at, geometry, seed, (usize::MAX, &mut |_, _| Some(())), crate::note_incomplete_effect)
                .map(|(_, art)| art),
            None => {
                let (path, carry) = geometry(effects);
                Some(StagedArt { path, places: vec![Affine::IDENTITY], carry })
            }
        }
    }

    /// The bounds of the art: the box of the path with the copies in it, and past the limit on
    /// anchors the boxes that the places take the box of the path to.
    fn bounds(&self) -> Option<Rect> {
        let b = self.path.bounds()?;
        self.places.iter().map(|x| x.transform_rect_bbox(b)).reduce(|a, r| a.union(r))
    }

    /// [`Self::bounds`] of the art and its places moved by `m`, an invertible map.
    fn bounds_moved(&self, m: Affine) -> Option<Rect> {
        let b = self.path.transformed(m).bounds()?;
        match &self.places[..] {
            [_] => Some(b),
            places => {
                let back = m.inverse();
                places.iter().map(|x| (m * *x * back).transform_rect_bbox(b)).reduce(|a, r| a.union(r))
            }
        }
    }

    /// Move the art by `m`.
    fn transform(&mut self, m: Affine) {
        match &mut self.places[..] {
            [_] => self.path = self.path.transformed(m),
            places => places.iter_mut().for_each(|x| *x = m * *x),
        }
    }

    /// Copy the art `copies` times, copy `k` through `m` `k` times, as the Transform effect with
    /// params `p` does for art of the object `seed` names with the bounds `b`. The number of copies
    /// made.
    fn copy(&mut self, p: &Value, b: Rect, (m, copies): (Affine, usize), seed: u64) -> usize {
        let anchors = self.path.anchor_count();
        if self.places.len() == 1 && anchors.saturating_mul(copies.saturating_add(1)) <= crate::distort::MAX_COPY_ANCHORS {
            self.path = crate::distort::transform(&self.path, b, p, seed);
            return (self.path.anchor_count() / anchors.max(1)).saturating_sub(1);
        }
        let Some(one) = self.path.bounds() else { return 0 };
        let placed = self.places.clone();
        let mut xf = Affine::IDENTITY;
        for made in 0..copies {
            xf = m * xf;
            if !placed.iter().all(|x| crate::distort::within_reach((xf * *x).transform_rect_bbox(one))) {
                return made;
            }
            self.places.extend(placed.iter().map(|x| xf * *x));
        }
        copies
    }
}

/// The maps of [`stage_maps`] in paint order (lowest first, topmost last), and the art with those
/// Transform effects applied. The Transform effects of `effects` at `moves_art` move the art
/// ([`within_image_limits`]). `None` past `most` maps ([`stage_maps_within`]). `each` is called for
/// each of the Transform effects at `at`. `omitted` reports copies left out of these maps.
fn placed_art(
    (effects, moves_art): (&[Effect], &[usize]),
    at: &[usize],
    geometry: &dyn Fn(&[Effect]) -> (PathData, Carry),
    seed: u64,
    (most, each): (usize, EachStep<'_>),
    mut omitted: impl FnMut(),
) -> Option<(Vec<Affine>, StagedArt)> {
    if most == 0 {
        return None;
    }
    let mut stage = effects.to_vec();
    hide(&mut stage, at);
    let mut art = StagedArt::of((&stage, &within_image_limits(effects, moves_art, seed, &ImageRoom::WHOLE)), geometry, seed)?;
    let mut b = art.bounds()?;
    // The raster effects before a Transform effect that was left out stay as the art does.
    let mut ran = Cow::Borrowed(effects);
    if art.carry.skipped() {
        art.carry.hide_skipped(ran.to_mut());
    }
    let mut maps = vec![Affine::IDENTITY];
    for &i in at {
        let e = ran.get(i)?;
        let mut p = geometry_params(&ran, e, None, seed);
        crate::distort::pin_reference(&e.id, &mut p, seed, |back| art.bounds_moved(back));
        let (step, _) = crate::distort::transform_map(b, &p, seed);
        each(&mut p, step)?;
        let (m, copies) = crate::distort::transform_map(b, &p, seed);
        if copies == 0 {
            maps.iter_mut().for_each(|x| *x = m * *x);
            art.transform(m);
        } else {
            // The fewest copies that pass `most`: the reach of the copies can still stop them before that.
            let past = most / maps.len();
            if copies >= past {
                p["copies"] = json!(past);
            }
            let made = art.copy(&p, b, (m, copies.min(past)), seed);
            if made >= past {
                return None;
            }
            if made < copies && !vectorcraft_doc::live::copies_left_out() {
                omitted();
            }
            let copies_above = crate::distort::TransformOptions::of(&p).copies_above;
            let placed = maps.clone();
            let mut xf = Affine::IDENTITY;
            if copies_above {
                for _ in 0..made {
                    xf = m * xf;
                    maps.extend(placed.iter().map(|x| xf * *x));
                    #[cfg(test)]
                    COPY_MAPS_MADE.set(COPY_MAPS_MADE.get() + placed.len());
                }
            } else {
                let mut below = Vec::with_capacity(made);
                for _ in 0..made {
                    xf = m * xf;
                    below.push(xf);
                    #[cfg(test)]
                    COPY_MAPS_MADE.set(COPY_MAPS_MADE.get() + placed.len());
                }
                let mut ordered = Vec::with_capacity((made + 1) * placed.len());
                for xf in below.into_iter().rev() {
                    ordered.extend(placed.iter().map(|x| xf * *x));
                }
                ordered.extend(placed);
                maps = ordered;
            }
        }
        b = art.bounds().unwrap_or(b);
    }
    Some((maps, art))
}

/// Does raster effect `id` follow the Transform effects listed after it ([`followed`])? An SVG
/// filter does not, and neither does Rasterize, whose image keeps its own pixel grid and room
/// around the art: the image moves with those Transform effects instead ([`rasterize_stage`]).
pub(crate) fn follows(id: &str) -> bool {
    crate::is_raster(id) && id != crate::SVG_FILTER && id != RASTERIZE
}

/// Does each copy that an object's or a group's own Transform effect makes carry raster effect `id`
/// when it is listed before that effect? It carries the ones that follow a Transform effect
/// ([`follows`]) and an SVG filter, whose user space each copy maps with it
/// ([`crate::svg_filter::map_user_space`]).
pub(crate) fn carried(id: &str) -> bool {
    follows(id) || id == crate::SVG_FILTER
}

/// Is `e` a visible raster effect that each copy carries ([`carried`]) and that paints? An SVG filter
/// without a filter to draw ([`crate::svg_filter::draws`]) paints nothing.
pub(crate) fn paints_on_copies(e: &Effect) -> bool {
    e.visible && (follows(&e.id) || (e.id == crate::SVG_FILTER && crate::svg_filter::draws(&e.params)))
}

/// Is `e` a visible effect that each copy carries: a raster effect ([`carried`]) or Crop Marks?
pub(crate) fn on_copies(e: &Effect) -> bool {
    (e.visible && carried(&e.id)) || crate::marks::draws_marks(e)
}

/// Do the copies that a Transform effect makes carry the raster effects and Crop Marks among
/// `before`, the effects listed before it, and with `rows` the raster effects of the object's fills
/// and strokes? They do when every visible effect in `before` is a geometry effect, a color
/// adjustment, which recolors all the copies, or one that copies carry ([`on_copies`]), and there is
/// one that paints: a raster effect ([`paints_on_copies`]) or Crop Marks in `before` or, with `rows`,
/// a raster effect on a fill or stroke.
pub(crate) fn carried_by_copies<'a>(before: impl Iterator<Item = &'a Effect> + Clone, rows: bool) -> bool {
    before.clone().all(|e| !e.visible || crate::is_geometry(&e.id) || crate::is_adjustment(&e.id) || on_copies(e))
        && (rows || before.clone().any(|e| paints_on_copies(e) || crate::marks::draws_marks(e)))
}

/// Read a stored [`RASTER_BEFORE`]: a list of raster effects ([`follows`]) and Transform effects, none
/// of which stores a list of its own. It is stored on a Transform effect whose list lost those raster
/// effects ([`pin_transforms`]); without it the effects still listed before the Transform effect are
/// measured. Loaded texture images are left out, as [`without_stored`] does.
fn read_stored(value: &Value) -> Option<Vec<Effect>> {
    let list: Vec<Effect> = serde_json::from_value(value.clone()).ok()?;
    let fits = |e: &Effect| (follows(&e.id) || e.id == "distort.transform") && e.params.get(RASTER_BEFORE).is_none();
    list.iter().all(fits).then(|| list.iter().map(without_stored).collect())
}

/// Does a visible Transform effect that `e` stores ([`RASTER_BEFORE`]) have Random on? The reference
/// point of `e` then depends on the shares that the object takes.
pub(crate) fn stores_random(e: &Effect) -> bool {
    stored_before(e).is_some_and(|before| before.iter().any(crate::is_id_seeded))
}

/// Is `value` a [`RASTER_BEFORE`] that evaluation reads? Command validation uses the same rule for
/// saved effect parameters.
pub fn valid_stored_raster_effects(value: &Value) -> bool {
    read_stored(value).is_some()
}

/// The effects stored on `e` ([`RASTER_BEFORE`]).
fn stored_before(e: &Effect) -> Option<Vec<Effect>> {
    if e.id == "distort.transform" { e.params.get(RASTER_BEFORE).and_then(read_stored) } else { None }
}

/// Does `e` store effects that were listed before it ([`RASTER_BEFORE`])?
pub(crate) fn has_stored(e: &Effect) -> bool {
    e.id == "distort.transform" && e.params.get(RASTER_BEFORE).is_some()
}

/// Store `before` on `e` ([`RASTER_BEFORE`]).
fn store_before(e: &mut Effect, before: &[Effect]) {
    if !e.params.is_object() {
        e.params = Value::Object(Map::new());
    }
    e.params[RASTER_BEFORE] = json!(before);
}

/// `e` without the effects it stores ([`RASTER_BEFORE`]) and without the image of its loaded
/// texture, which does not change how far it paints and is slow to decode.
fn without_stored(e: &Effect) -> Effect {
    let strip = |(k, v): (&String, &Value)| (k != RASTER_BEFORE && k != pixel::TEXTURE_IMAGE).then(|| (k.clone(), v.clone()));
    let params = match &e.params {
        Value::Object(p) => Value::Object(p.iter().filter_map(strip).collect()),
        p => p.clone(),
    };
    Effect { id: e.id.clone(), params, visible: e.visible }
}

/// The effects of `before`, listed before a Transform effect, that the effect's reference point
/// depends on: its visible raster effects and Transform effects. `None` when they add no room
/// ([`room`]).
fn counted_before(before: &[Effect]) -> Option<Vec<Effect>> {
    if !before.iter().any(|e| e.visible && follows(&e.id)) {
        return None;
    }
    let counts = |e: &&Effect| e.visible && (follows(&e.id) || e.id == "distort.transform");
    let counted: Vec<Effect> = before.iter().filter(counts).map(without_stored).collect();
    (room(&counted, None, Affine::IDENTITY) != Rect::ZERO).then_some(counted)
}

/// How far the visible raster effects of `before`, the effects listed before a Transform effect in
/// the same list, paint past the art, as Use Preview Bounds measures them: the box they paint round
/// a point at the origin. Each paints around, or spreads, what the ones before it paint. Each follows the Transform effects between it and the end of the
/// list, one with Random on by the shares of the object `seed` names; before one that makes copies,
/// and before a random one without a `seed`, it counts at its own distances ([`followed`]). Only
/// effects that [`follows`] accepts count, and Radial Blur does not: its reach depends on the size
/// of the art. What they paint is then moved by `back` as a Transform effect after them would move
/// it ([`follow_transform`]).
fn room(before: &[Effect], seed: Option<u64>, back: Affine) -> Rect {
    let mut before = followed(before, seed);
    if back != Affine::IDENTITY {
        before.to_mut().iter_mut().for_each(|e| follow_transform(e, back, Affine::IDENTITY));
    }
    let paint = |around: Rect, o: Vec2, blur: f64| around.union((around + o).inflate(blur.max(0.0), blur.max(0.0)));
    read_raster(&before).into_iter().fold(Rect::ZERO, |around, fx| match fx {
        RasterFx::DropShadow { dx, dy, blur, opacity, .. } if opacity > 0.0 => paint(around, Vec2::new(dx, dy), blur),
        RasterFx::OuterGlow { blur, opacity, .. } if opacity > 0.0 => paint(around, Vec2::ZERO, blur),
        RasterFx::GaussianBlur { radius, .. } => paint(around, Vec2::ZERO, radius),
        RasterFx::Pixel(PixelFx::Svg(_) | PixelFx::RadialBlur { .. }) => around,
        RasterFx::Pixel(px) => paint(around, Vec2::ZERO, px.outset(Rect::ZERO)),
        _ => around,
    })
}

/// `b`, the bounds of the art a Transform effect with params `p` takes, with the [`room`] that the
/// effects in its [`RASTER_BEFORE`] add on the object `seed` names: the box its reference point lies
/// on. For bounds of the art moved by `back`, the room is that of the effects moved by it too.
pub(crate) fn reference_box(b: Rect, p: &Value, seed: u64, back: Affine) -> Rect {
    match p.get(RASTER_BEFORE).and_then(read_stored).map(|before| room(&before, Some(seed), back)) {
        Some(r) => Rect::new(b.x0 + r.x0, b.y0 + r.y0, b.x1 + r.x1, b.y1 + r.y1),
        None => b,
    }
}

/// The merged params of geometry effect `e` of `effects`. A Transform effect also gets its
/// [`RASTER_BEFORE`] from the effects listed before it ([`counted_before`]), unless it stores one
/// already. For the effects of a fill or stroke, `owner` is what the object's own Transform effects,
/// applied before them, do to its raster effects ([`contents_step`]): the room follows them as the
/// raster effects do ([`follow_contents`], with the same `seed`).
pub(crate) fn geometry_params(effects: &[Effect], e: &Effect, owner: Option<Affine>, seed: u64) -> Value {
    let at = if e.id == "distort.transform" { effects.iter().position(|x| std::ptr::eq(x, e)) } else { None };
    let mut list = Cow::Borrowed(effects);
    if at.is_some()
        && let Some(a) = owner
    {
        follow_contents(list.to_mut(), a, Affine::IDENTITY, seed);
    }
    let e = at.and_then(|at| list.get(at)).unwrap_or(e);
    let mut p = merged_params(&e.id, &e.params);
    if let Some(at) = at
        && p.get(RASTER_BEFORE).is_none()
        && let Some(before) = list.get(..at).and_then(counted_before)
        && let Value::Object(p) = &mut p
    {
        p.insert(RASTER_BEFORE.into(), json!(before));
    }
    p
}

/// Hide the Transform effect at `i` of `effects`, which moves the art once and which the geometry
/// pass left out (its result past the budget): the raster effects before it do not follow it
/// ([`followed`]), nor do those stored on the Transform effects after it ([`leave_out_of_stored`]).
pub(crate) fn leave_out(effects: &mut [Effect], i: usize) {
    leave_out_of_stored(effects, i);
    if let Some(e) = effects.get_mut(i).filter(|e| e.id == "distort.transform") {
        e.visible = false;
    }
}

/// Hide the Transform effect at `i` of `effects`, which moves the art once and was left out, in the
/// lists that the Transform effects after it store ([`RASTER_BEFORE`]). A stored list ends with the
/// visible Transform effects listed before the one that stores it, so its place from the end tells
/// it; when the list changed since, the last one stored that does the same to the art is taken.
pub(crate) fn leave_out_of_stored(effects: &mut [Effect], i: usize) {
    let transforms = |e: &Effect| e.visible && e.id == "distort.transform";
    // One seed for both sides of the comparison: the same Random settings then give the same shares.
    let step_of = |e: &Effect| transform_step(e, Some(0));
    let Some(step) = effects.get(i).filter(|e| transforms(e)).and_then(step_of) else { return };
    // The visible Transform effects between it and the effect at hand.
    let mut between = 0;
    for e in effects.iter_mut().skip(i + 1) {
        if let Some(mut stored) = stored_before(e) {
            let same = |s: &Effect| step_of(s) == Some(step);
            let mut at: Vec<usize> = (0..stored.len()).rev().filter(|&k| stored.get(k).is_some_and(transforms)).collect();
            if let Some(k) = at.get(between).copied() {
                at.insert(0, k);
            }
            if let Some(k) = at.into_iter().find(|&k| stored.get(k).is_some_and(same))
                && let Some(left) = stored.get_mut(k)
            {
                left.visible = false;
                store_before(e, &stored);
            }
        }
        between += usize::from(transforms(e));
    }
}

/// Store on each Transform effect of `n`, its own and those of its fills and strokes, the raster
/// effects listed before it ([`RASTER_BEFORE`]), so that it keeps its reference point when they are
/// then taken out of the list. A Transform effect that stores some already keeps them. Those stored
/// on a fill's or stroke's Transform effect follow the object's own Transform effects when they
/// apply, as they would in the list ([`follow_contents`]).
pub fn pin_transforms(n: &mut Node) {
    let transforms = |fx: &[Effect]| fx.iter().any(|e| e.id == "distort.transform") && fx.iter().any(|e| e.visible && follows(&e.id));
    if !transforms(&n.appearance.effects) && !n.appearance.items.iter().any(|i| transforms(i.effects())) {
        return;
    }
    pin_list(&mut n.appearance.effects);
    for item in &mut n.appearance.items {
        pin_list(item.effects_mut());
    }
}

/// [`pin_transforms`] for one effect list.
pub(crate) fn pin_list(effects: &mut [Effect]) {
    for at in 0..effects.len() {
        let Some((before, [e, ..])) = effects.split_at_mut_checked(at) else { return };
        if e.id != "distort.transform" || has_stored(e) {
            continue;
        }
        if let Some(before) = counted_before(before) {
            store_before(e, &before);
        }
    }
}

/// The effects of `effects`, those of the object `seed` names, from `end` ([`placed_image_end`])
/// on. Each Transform effect among them stores the raster effects listed before it ([`pin_list`]) as
/// they are on the art in the image, before the Transform effects that place the image: it applies to
/// that art. They stay as they are when the image has several places or is flattened. Those at
/// `moves_art` move the art ([`within_image_limits`]).
pub(crate) fn pinned_in_image(effects: &[Effect], moves_art: &[usize], end: usize, seed: u64) -> Vec<Effect> {
    let mut later = effects.to_vec();
    pin_list(&mut later);
    later.drain(..end.min(effects.len()));
    let run = last_image_run(effects, moves_art, seed, &ImageRoom::WHOLE).map(|run| run.at).unwrap_or_default();
    let run: Vec<Effect> = run.into_iter().filter_map(|i| effects.get(i).cloned()).collect();
    if let Some(a) = contents_step(&run, seed)
        && a.determinant().abs() > 1e-12
    {
        follow_stored(&mut later, |list| follow_contents(list, a.inverse(), Affine::IDENTITY, seed));
    }
    later
}

/// `follow` ([`follow_contents`], [`crate::placed::follow_effects`]) for the raster effects stored
/// on the Transform effects of `effects` ([`RASTER_BEFORE`]): each list follows as it would if it
/// were still listed there. `follow` tells whether it changed the list it was given.
pub(crate) fn follow_stored(effects: &mut [Effect], follow: impl Fn(&mut [Effect]) -> bool) -> bool {
    let mut changed = false;
    for at in 0..effects.len() {
        let Some(mut list) = effects.get(at).and_then(stored_before) else { continue };
        let stored = list.len();
        list.extend(effects.iter().skip(at).map(without_stored));
        if follow(&mut list)
            && let Some(e) = effects.get_mut(at)
        {
            list.truncate(stored);
            store_before(e, &list);
            changed = true;
        }
    }
    changed
}

/// `f` applied to `e`, whose stored [`RASTER_BEFORE`] keeps its value.
pub(crate) fn keeping_stored(e: &mut Effect, f: impl FnOnce(&mut Effect)) {
    let stored = stored_before(e);
    f(e);
    if let Some(stored) = stored {
        store_before(e, &stored);
    }
}

/// Scale the effects stored on `e` ([`RASTER_BEFORE`]) by `s`, as [`crate::scale_effect`] scales
/// those in the list.
pub(crate) fn scale_stored(e: &mut Effect, s: f64) {
    if let Some(mut stored) = stored_before(e) {
        stored.iter_mut().for_each(|e| crate::scale_effect(e, s));
        store_before(e, &stored);
    }
}

thread_local! {
    /// The linear part of the Transform effects of the groups, layers and live objects whose members
    /// are being evaluated ([`LaterGroups`]), which those apply to the members' raster effects once
    /// the members are evaluated: the members' light and stroke directions are rounded for them as
    /// well ([`follow_transform`]).
    static LATER_GROUPS: std::cell::Cell<Affine> = const { std::cell::Cell::new(Affine::IDENTITY) };
    /// The Offset Path and Outline Stroke effects of those groups, layers and live objects
    /// ([`LaterGroups::offsets`], [`LaterGroups::joined`]).
    static LATER_OFFSET: std::cell::Cell<LaterOffset> = const { std::cell::Cell::new(LaterOffset { offsets: false, outlined: false }) };
    /// Whether the effects around the object being expanded take its copies together.
    static JOINED_COPIES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// What the effects that run later, on groups, layers and live objects around a path, do to its outline.
#[derive(Clone, Copy, Default)]
struct LaterOffset {
    /// Whether an Offset Path effect is among them.
    offsets: bool,
    /// Whether an Outline Stroke effect runs before the first Offset Path effect, or without one.
    outlined: bool,
}

impl LaterOffset {
    /// These effects with `effects`, which run before them.
    fn after(self, effects: &[Effect]) -> Self {
        let first = effects.iter().find(|e| crate::reshape::makes_outline(e) || crate::offset::offsets([*e]));
        Self { offsets: self.offsets || crate::offset::offsets(effects), outlined: first.map_or(self.outlined, |e| e.id == "path.outlineStroke") }
    }
}

/// The Transform effects of a group, layer or live object whose members are being evaluated before
/// its own effects are applied to them, added to [`LATER_GROUPS`] until it is dropped. An Offset Path
/// effect among those effects ([`LATER_OFFSET`]), an Outline Stroke effect
/// ([`crate::reshape::OutlinedMembers`]) and effects that reshape the art of symbol instances
/// ([`crate::reshape::ReshapedInstances`]) count until then too.
pub(crate) struct LaterGroups {
    was: Affine,
    offset: LaterOffset,
    _outlined: crate::reshape::OutlinedMembers,
    _instances: crate::reshape::ReshapedInstances,
}

impl LaterGroups {
    /// Add the Transform effects of `owner`, such an object ([`contents_step`]), to those the
    /// members will still go through.
    pub(crate) fn enter(owner: &Node) -> Self {
        let effects = &owner.appearance.effects;
        Self::enter_outlined(effects, owner.id.0, effects, crate::reshape::OutlinedMembers::enter_node(owner))
    }

    /// [`Self::enter`] for `effects`, applied to the art of the object `seed` names.
    pub(crate) fn enter_effects(effects: &[Effect], seed: u64) -> Self {
        Self::enter_outlined(effects, seed, effects, crate::reshape::OutlinedMembers::enter(effects))
    }

    /// [`Self::enter_effects`], with the art of symbol instances reshaped as `reshaping` does
    /// ([`crate::reshape::ReshapedInstances`]).
    fn enter_outlined(effects: &[Effect], seed: u64, reshaping: &[Effect], outlined: crate::reshape::OutlinedMembers) -> Self {
        let (was, offset) = (LATER_GROUPS.with(|l| l.get()), LATER_OFFSET.with(|l| l.get()));
        LATER_OFFSET.with(|l| l.set(offset.after(effects)));
        if let Some(step) = contents_step(effects, seed) {
            LATER_GROUPS.with(|l| l.set(was * step));
        }
        LaterGroups { was, offset, _outlined: outlined, _instances: crate::reshape::ReshapedInstances::enter(reshaping) }
    }

    /// [`Self::enter_effects`] for `fx`, visible effects picked from that object's list, in order. They run
    /// on members that are drawn already, so the symbol instances still in those stay as they are.
    pub(crate) fn enter_listed(fx: &[&Effect], seed: u64) -> Self {
        let counted = |e: &&Effect| matches!(&*e.id, "distort.transform" | "path.offsetPath" | "path.outlineStroke");
        let counted: Vec<Effect> = fx.iter().copied().filter(counted).cloned().collect();
        Self::enter_outlined(&counted, seed, &[], crate::reshape::OutlinedMembers::enter(&counted))
    }

    /// Whether an Offset Path of one of those objects still offsets the members being evaluated.
    pub(crate) fn offsets() -> bool {
        LATER_OFFSET.with(|l| l.get()).offsets
    }

    /// Do those objects take the copies on a path with `stroke`, which `rule` fills, as one area
    /// ([`crate::geometry::joins_area`])?
    pub(crate) fn joined(stroke: Option<&StrokeLayer>, rule: craft_geom::FillRule) -> Option<bool> {
        let later = LATER_OFFSET.with(|l| l.get());
        if later.outlined && crate::geometry::outlines_each(stroke, rule) { Some(false) } else { later.offsets.then_some(true) }
    }
}

impl Drop for LaterGroups {
    fn drop(&mut self) {
        LATER_GROUPS.with(|l| l.set(self.was));
        LATER_OFFSET.with(|l| l.set(self.offset));
    }
}

/// Until it is dropped, the copies that a Transform effect makes of a path expanded on this thread stay on
/// one path when something around the path takes them together.
#[must_use = "it counts only while it is held"]
pub struct JoinedCopies {
    was: bool,
    offset: LaterOffset,
    _thread: PhantomData<*const ()>,
}

impl JoinedCopies {
    /// Keep the copies of `id` in `doc` on one path when a group or layer around it takes them together: with an
    /// effect that reshapes them so ([`crate::geometry::joins_copies`]), with a fill or stroke that does
    /// ([`crate::reshape::row_geometry_takes_copies`]), or as a compound shape or with a Pathfinder or Vector Bevel
    /// effect, to which each path is a shape. An Offset Path around it counts for the copies as it does on the
    /// canvas ([`LATER_OFFSET`]).
    pub fn under_ancestors_of(doc: &Document, id: NodeId) -> Self {
        let ancestry = doc.ancestry(id).unwrap_or_default();
        // From the outermost ancestor to the innermost one, whose effects run first.
        let around = ancestry.iter().copied().filter(|&a| a != id).filter_map(|a| doc.node(a));
        let takes_shapes = |n: &Node| crate::has_pathfinder(n) || crate::has_vector_bevel(n);
        let reshapes = |n: &Node| crate::geometry::joins_copies(&n.appearance.effects) || crate::reshape::row_geometry_takes_copies(n);
        let joins = around.clone().any(|n| takes_shapes(n) || reshapes(n));
        let was = JOINED_COPIES.get();
        let offset = LATER_OFFSET.get();
        JOINED_COPIES.set(was || joins);
        LATER_OFFSET.set(around.fold(offset, |later, n| later.after(&n.appearance.effects)));
        Self { was, offset, _thread: PhantomData }
    }

    /// Leave copies as they are without another of these around them, for art of its own such as a pattern tile
    /// or a mask.
    pub fn separate() -> Self {
        Self { was: JOINED_COPIES.replace(false), offset: LATER_OFFSET.take(), _thread: PhantomData }
    }

    /// Do the copies of a path stay on one path for what is around it?
    pub(crate) fn on() -> bool {
        JOINED_COPIES.get()
    }
}

impl Drop for JoinedCopies {
    fn drop(&mut self) {
        JOINED_COPIES.set(self.was);
        LATER_OFFSET.set(self.offset);
    }
}

/// Make raster effect `e` follow `a`, the linear part of a Transform effect listed after it, as
/// that effect transforms what `e` paints: its distances and raster sizes scale by `a`'s mean
/// scale ([`crate::scale_effect`]), a Drop Shadow's offset turns, reflects and scales with `a`,
/// and a pixel filter's light direction, stroke direction, screen angles or pattern axes turn and
/// reflect with it ([`pixel::turned_directions`]; `later` is the map `e` still goes through when it is drawn,
/// before the Transform effects of the groups around it in [`LATER_GROUPS`]). Effects that
/// [`follows`] leaves out stay as they are.
pub(crate) fn follow_transform(e: &mut Effect, a: Affine, later: Affine) {
    if !follows(&e.id) {
        return;
    }
    let offset = (e.id == "stylize.dropShadow").then(|| {
        let p = merged_params(&e.id, &e.params);
        a * Point::new(num(&p, "x", 7.0), num(&p, "y", 7.0))
    });
    let turned = pixel::turned_directions(&e.id, &e.params, a, LATER_GROUPS.with(|l| l.get()) * later);
    if let Some(k) = vectorcraft_doc::Scaling::factor(a) {
        crate::scale_effect(e, k);
    }
    let mut set = |key: &str, value: Value| {
        if !e.params.is_object() {
            e.params = Value::Object(Map::new());
        }
        e.params[key] = value;
    };
    if let Some(o) = offset.filter(|o| o.x.is_finite() && o.y.is_finite()) {
        set("x", json!(o.x));
        set("y", json!(o.y));
    }
    for (key, value) in turned {
        set(key, value);
    }
}

/// How far the visible raster effects of `effects`, a list of the object `seed` names
/// ([`raster_effects_of`]), paint beyond `bounds`, the (effected) geometry's, in document units.
/// Each effect reaches past what the earlier effects paint. A shadow or glow at zero opacity counts
/// toward the largest reach. Later effects still use the earlier paint. Geometry effects are
/// accounted for by evaluating them.
pub fn outset(effects: &[Effect], bounds: Rect, seed: u64) -> f64 {
    let (_, largest) = raster_effects_of(effects, seed).iter().fold((0.0, 0.0_f64), |(painted, largest), fx| {
        let reach = painted + fx.outset(bounds.inflate(painted, painted));
        let painted = if fx.mode().is_some() && !paints_with_mode(fx) { painted } else { reach };
        (painted, largest.max(reach))
    });
    largest
}
