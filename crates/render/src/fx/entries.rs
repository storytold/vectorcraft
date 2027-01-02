use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::sync::OnceLock;

use vectorcraft_doc::SymbolBoxes;

use super::raster::{BandPixels, BandRasterRequest, ViewCrop};
use super::renderer::{PlacedOutline, SymbolRepeats};
use super::work::{ImageCharge, RasterCharge, RasterWork, ShortShadow};
use super::{
    Affine, AppearanceItem, Arc, BezPath, Channels, Cms, DefaultHasher, Document, FillRule, Hash, Hasher, Node, NodeId, NodeKind, PathEl, Point,
    RasterFx, Rect, Size, Weak, effects,
};
use crate::node_checks::ThreeDDefinitions;
use crate::pattern::Nesting;

/// The view and edge smoothing that type is drawn with, which decide the pixels it is put on.
pub(super) type LettersGrid = (Affine, crate::AntiAlias);

/// The art of an object whose live type can be drawn on whole pixels.
#[derive(Clone, Copy)]
pub(super) struct Letters<'a> {
    pub(super) art: &'a Arc<Node>,
    /// The grid on which the first Rasterize before these effects in a split stack draws the art
    /// ([`Renderer::letters_grid`]). `None` when no Rasterize comes before them.
    pub(super) grid: Option<LettersGrid>,
    /// The grid that the last raster of the content drew the art on, when there is one. It counts
    /// instead of `grid`: a Rasterize image over its limits can fall back to the frame's resolution.
    pub(super) seen: &'a Cell<Option<LettersGrid>>,
}

/// What [`Renderer::raster_fx`] paints effects around.
pub(super) struct Content<'a> {
    /// The object the effects belong to (cached shadows are checked against it).
    pub(super) node: &'a Node,
    /// The `Arc` holding `node`, when known: cached rasters keep it and match it by identity.
    pub(super) owner: Option<&'a Arc<Node>>,
    /// How the shadows and glows of the object charge the symbols they draw again. `None` when there
    /// are no shadows or glows to charge.
    pub(super) instance: Option<SymbolRepeats>,
    /// First shadow-cache slot of these effects (`None`: don't cache).
    pub(super) cache: Option<usize>,
    /// Document-space bounds of the painted content.
    pub(super) reach: Rect,
    /// `reach` before the effects of an earlier part of a split stack spread it: the bounds Radial
    /// Blur's Blur Center is placed in, so the center stays put wherever the stack splits.
    pub(super) object: Rect,
    /// Measures the box of what the object paints before these effects, without the room in `object`
    /// that nothing paints ([`effects::PixelSpace::painted`]). `None` stands for `object`.
    pub(super) painted: &'a dyn Fn() -> Option<Rect>,
    /// Its silhouette: Feather and Inner Glow clip to it (without one, Feather only blurs and
    /// Inner Glow is skipped).
    pub(super) outline: Option<(&'a BezPath, FillRule)>,
    /// The art that `outline` is the silhouette of. Where that art's type is drawn on whole pixels,
    /// the effects clip to those glyphs ([`Renderer::letters_outline`]).
    pub(super) letters: Option<Letters<'a>>,
    /// Whether the content can leave parts of `outline` clear: Feather and Inner Glow then follow
    /// the pixels it draws there.
    pub(super) loose: bool,
    /// What Rasterize makes its image over and De-Interlace ends its picture at: the object's
    /// [`drawn_bounds`] as far as the effects before it spread them (`None`: `reach`).
    pub(super) bounds: Option<Rect>,
    /// Where the image of the Rasterize first in these effects is kept for the effects after a
    /// split ([`Renderer::raster_fx`]), which draw this content more than once.
    pub(super) kept: Option<&'a Kept>,
    /// The image of the part of a split stack before these effects, which drawing this content
    /// draws: a raster of the content can hold its charge ([`super::work`]).
    pub(super) split: Option<&'a Kept>,
    /// The blend mode that the pixels effects make of this content are drawn with: that of the fill
    /// or stroke it is.
    pub(super) blend: vectorcraft_doc::color::BlendMode,
    /// How a split of the effect stack leaves this content.
    pub(super) part: StackPart,
}

/// The part of a split effect stack that a [`Content`] belongs to ([`Renderer::raster_fx`]).
#[derive(Clone, Copy, Default)]
pub(super) struct StackPart {
    /// Whether the content's silhouette is what the effects before the split painted
    /// ([`effects::paints_silhouette`]): Feather and Inner Glow then follow the alpha of its pixels.
    pub(super) painted: bool,
    /// Whether the content is drawn from an image that covers only what this frame needs, so no
    /// raster made of it is kept for another frame.
    pub(super) cropped: bool,
    /// How many splits between drawing passes the content lies inside.
    pub(super) splits: usize,
    /// How many effects of the stack come before this part.
    pub(super) start: usize,
}

impl Content<'_> {
    /// The grid that the last raster of the content drew its type on ([`Letters::seen`]).
    pub(super) fn seen_letters_grid(&self) -> Option<LettersGrid> {
        self.letters.and_then(|letters| letters.seen.get())
    }

    /// Set [`Letters::seen`] to `drawn`.
    pub(super) fn set_seen_letters_grid(&self, drawn: Option<LettersGrid>) {
        if let Some(letters) = self.letters {
            letters.seen.set(drawn);
        }
    }
}

/// The image of the last Rasterize before a split in an effect stack ([`Renderer::raster_fx`]), or
/// what the drawing passes before a split paint. It is made the first time the effects after the
/// split draw the content and drawn from here the other times, so the content before the split is
/// drawn once.
pub(crate) struct Kept {
    /// Where the effects after the split take the content from
    /// ([`super::raster::carried_window`]).
    pub(super) window: Rect,
    /// The view, pixel size and [`crate::Frame::coarser`] of the split's frame, when the image is over
    /// [`Renderer::rasterize_image`]'s limits or holds drawing passes: the content is then drawn in that
    /// frame.
    pub(super) frame: Option<(Affine, f64, f64)>,
    /// In a picture drawn in tiles, the pixels of the longer side of a whole tile's window in
    /// [`Self::frame`]: the image is drawn at one scale in all the tiles.
    pub(super) tile_side: Option<u32>,
    /// How many effects from the start of the stack the image holds when it is kept for the shadows
    /// and glows of a later drawing pass, which tells it apart from the object's other images. 0 for
    /// the image of a Rasterize.
    pub(super) effects: usize,
    /// The kept pixels of each [`KeptMode`].
    images: [std::cell::RefCell<Option<KeptImage>>; 3],
    /// The symbols that making each of them charged.
    works: [std::cell::Cell<RasterWork>; 3],
    /// The band pixels that making each of them charged.
    bands: [std::cell::RefCell<KeptBands>; 3],
    /// The charge of each of them in this draw, once it is made or a reused raster that holds it
    /// has charged it.
    charges: [std::cell::Cell<Option<ImageCharge>>; 3],
    /// The frame's counts of made art once each of them was drawn.
    made: [std::cell::Cell<crate::made_art::MadeArt>; 3],
    /// Whether each of them was drawn from rasters that a drag moved, so what holds it is drawn
    /// again once nothing moves.
    moved: [std::cell::Cell<bool>; 3],
    /// Kept for the placements of a path's Rasterize image that the Transform effects after it
    /// copy ([`Renderer::draw_staged`]): it holds only the image on its own grid
    /// ([`KeptImage::Grid`]), and each placement keeps its own raster across frames.
    pub(super) shared: bool,
}

/// The draws that share a [`Kept`] image: one frame can draw the same content in more than one mode,
/// as Feather and Inner Glow draw brush art at full opacity too.
#[derive(Clone, Copy)]
pub(super) enum KeptMode {
    Live,
    /// Live opacity, with Rasterize bands planned for coverage ([`crate::RenderOptions::coverage_bands`]).
    CoverageBands,
    /// Full opacity ([`crate::RenderOptions::coverage_opacity`]).
    Coverage,
}

impl KeptMode {
    pub(super) const ALL: [Self; 3] = [Self::Live, Self::CoverageBands, Self::Coverage];

    pub(super) fn of(opts: &crate::RenderOptions) -> Self {
        match opts {
            o if o.coverage_opacity => Self::Coverage,
            o if o.coverage_bands => Self::CoverageBands,
            _ => Self::Live,
        }
    }
}

/// The Rasterize images that the places of a path's image hold ([`Renderer::draw_staged`]), kept
/// while all those places are drawn: one for each ink, set of plates and Bitmap pass that draws them
/// (a shadow with Darkness draws them darkened).
#[derive(Clone, Default)]
pub(crate) struct PlacedImages(std::rc::Rc<std::cell::RefCell<Vec<PlacedImage>>>);

/// The colors an image is drawn in: the frame's ink, whether it draws plates, and whether it is in
/// the ink pass of a Bitmap.
type ImageColors = (super::Ink, bool, bool);

/// The image drawn in some colors, and the images placed in it.
type PlacedImage = (ImageColors, std::rc::Rc<Kept>, PlacedImages);

impl PlacedImages {
    /// The image drawn in `colors` and the images placed in it: those of the places drawn before.
    pub(super) fn drawn_in(&self, colors: ImageColors) -> (std::rc::Rc<Kept>, Self) {
        let mut images = self.0.borrow_mut();
        if let Some((_, image, inner)) = images.iter().find(|(c, ..)| *c == colors) {
            return (image.clone(), inner.clone());
        }
        let (image, inner) = (std::rc::Rc::new(Kept::for_placements()), Self::default());
        images.push((colors, image.clone(), inner.clone()));
        (image, inner)
    }

    /// Let go of the image drawn in `colors` when it charges symbols or band pixels: a raster kept
    /// across frames has the charges of the images it made itself, so a raster of another place
    /// makes its own. An image drawn `in_band` goes too: when the band is discarded, the image can
    /// lack art that the drawing in its place needs.
    pub(super) fn drop_unshared(&self, colors: ImageColors, in_band: bool) {
        self.0.borrow_mut().retain(|(c, image, _)| *c != colors || (!in_band && image.is_free()));
    }
}

/// What [`effects::placed_image_group`] `group` paints around, measured once while the group and the
/// document's raster effects resolution stay the same.
pub(crate) struct PlacedReach {
    pub(crate) group: Arc<Node>,
    /// The resolution and the brushes it was measured with.
    pub(super) at: (u64, u64),
    /// Whether it holds nothing outside its own nodes. Brush art can show symbols, so a group with
    /// a brush is measured again in each frame.
    pub(super) own: bool,
    /// Its bounds with the effects of its member, brush art included.
    pub(super) reach: Option<Rect>,
    /// Its [`super::bounds::drawn_bounds`].
    pub(super) bounds: Option<Rect>,
    pub(crate) stamp: u64,
}

/// What the places of a path's Rasterize image share while [`Renderer::draw_staged`] draws them: what
/// is made of its stage, the node the image is made from, the same way in each place. One draw of
/// the places makes it and lets go of it. When the places are drawn inside those of another image,
/// the draw of the outermost places does that for the stages kept across frames
/// ([`Self::inside`]). The caches of such a stage hold its geometry and its group.
pub(crate) struct StagePlaces {
    pub(super) stage: Arc<Node>,
    /// Whether the stage is kept across frames.
    pub(super) kept: bool,
    /// The painted bounds of the stage, where its geometry does not keep them.
    pub(super) painted: OnceCell<Option<Rect>>,
    /// The geometry of the stage.
    pub(super) geom: RefCell<Option<FxGeom>>,
    /// Its [`effects::placed_image_group`], if it has one.
    pub(super) group: OnceCell<Option<Arc<Node>>>,
    /// The art of that group.
    pub(super) art: RefCell<Option<(Arc<Node>, crate::frame::FxArtWarnings)>>,
    /// What the group paints around.
    pub(super) reach: RefCell<Option<PlacedReach>>,
    /// The outline of the images in the group, and whether a trimmed stroke fell back to keeping its
    /// lobes in it.
    pub(super) outline: OnceCell<(PlacedOutline, bool)>,
    /// The outline of the stage's plain stroke that its raster effects cut to
    /// ([`Renderer::stroke_cut`]), with the pixel size of the place it was made for, in document units.
    pub(super) stroke: RefCell<Option<(f64, Arc<BezPath>)>>,
    /// The places of the kept stages drawn inside these places.
    inside: RefCell<HashMap<StageKey, std::rc::Rc<Self>>>,
}

/// The address of a kept stage, and the raster effects resolution and the brushes it is drawn with.
type StageKey = (usize, (u64, u64));

impl StagePlaces {
    pub(super) fn of(stage: Arc<Node>, kept: bool) -> Self {
        Self {
            stage,
            kept,
            painted: OnceCell::new(),
            geom: RefCell::default(),
            group: OnceCell::new(),
            art: RefCell::default(),
            reach: RefCell::default(),
            outline: OnceCell::new(),
            stroke: RefCell::default(),
            inside: RefCell::default(),
        }
    }

    /// The places of `stage`, a stage kept across frames that is drawn inside these places with the
    /// resolution and the brushes `at`: the same for each of these places.
    pub(super) fn inside(&self, stage: &Arc<Node>, at: (u64, u64)) -> std::rc::Rc<Self> {
        // The entry holds the stage, so no other node takes its address.
        let key = (Arc::as_ptr(stage) as usize, at);
        self.inside.borrow_mut().entry(key).or_insert_with(|| std::rc::Rc::new(Self::of(stage.clone(), true))).clone()
    }

    /// Whether `group` is the group made of the stage.
    pub(super) fn holds(&self, group: &Arc<Node>) -> bool {
        matches!(self.group.get(), Some(Some(g)) if Arc::ptr_eq(g, group))
    }

    /// Whether `a` is the stage and is not kept across frames, so that its places share what is made
    /// of it.
    pub(super) fn is_unkept_stage(&self, a: &Arc<Node>) -> bool {
        !self.kept && Arc::ptr_eq(&self.stage, a)
    }
}

/// The band pixels of a [`Kept`] image.
#[derive(Clone, Default)]
pub(super) struct KeptBands {
    /// The charge, with the image's own pixels as a shared draw.
    pub(super) pixels: BandPixels,
    /// The number of that shared draw, when the image plans bands.
    pub(super) draw: Option<u64>,
}

impl Kept {
    /// Keep an image for the passes that draw the effects after a split.
    pub(super) fn for_split(window: Rect, frame: Option<(Affine, f64, f64)>, tile_side: Option<u32>) -> Self {
        Self { window, frame, tile_side, ..Self::empty(false) }
    }

    /// Keep what the first `effects` effects of the stack paint, for the shadows and glows of a later
    /// drawing pass ([`Self::effects`]).
    pub(super) fn for_pass(effects: usize, window: Rect, frame: (Affine, f64, f64), tile_side: Option<u32>) -> Self {
        Self { effects, ..Self::for_split(window, Some(frame), tile_side) }
    }

    fn empty(shared: bool) -> Self {
        Self {
            window: Rect::ZERO,
            frame: None,
            tile_side: None,
            effects: 0,
            images: Default::default(),
            works: Default::default(),
            bands: Default::default(),
            charges: Default::default(),
            made: Default::default(),
            moved: Default::default(),
            shared,
        }
    }

    /// The pixels kept for this mode.
    pub(super) fn image(&self, mode: KeptMode) -> &std::cell::RefCell<Option<KeptImage>> {
        &self.images[mode as usize]
    }

    /// The symbols that making the image of this mode charged.
    pub(super) fn work(&self, mode: KeptMode) -> &std::cell::Cell<RasterWork> {
        &self.works[mode as usize]
    }

    /// The band pixels that making the image of this mode charged.
    pub(super) fn bands(&self, mode: KeptMode) -> &std::cell::RefCell<KeptBands> {
        &self.bands[mode as usize]
    }

    /// The charge of the image of this mode in this draw.
    pub(super) fn charge(&self, mode: KeptMode) -> &std::cell::Cell<Option<ImageCharge>> {
        &self.charges[mode as usize]
    }

    /// The frame's counts of made art after the draw of the image of this mode
    /// ([`Renderer::count_kept_made`]).
    pub(super) fn made(&self, mode: KeptMode) -> &std::cell::Cell<crate::made_art::MadeArt> {
        &self.made[mode as usize]
    }

    /// Whether the image of this mode was drawn from moved rasters.
    pub(super) fn moved(&self, mode: KeptMode) -> &std::cell::Cell<bool> {
        &self.moved[mode as usize]
    }

    /// Whether the images charge no symbols and no band pixels.
    fn is_free(&self) -> bool {
        self.charges.iter().all(|c| c.get().is_none()) && self.bands.iter().all(|b| b.borrow().pixels.is_empty())
    }

    /// Whether the kept image of this mode is on its own grid.
    pub(super) fn holds_grid(&self, mode: KeptMode) -> bool {
        matches!(&*self.image(mode).borrow(), Some(KeptImage::Grid(..)))
    }

    /// Share images on their own grids, and their charges, with another placement of the same effect.
    pub(super) fn copy_grids_from(&self, source: &Self) {
        for mode in KeptMode::ALL {
            let target = self.image(mode);
            if target.borrow().is_none()
                && let Some(grid @ KeptImage::Grid(..)) = source.image(mode).borrow().clone()
            {
                *target.borrow_mut() = Some(grid);
                self.work(mode).set(source.work(mode).get());
                *self.bands(mode).borrow_mut() = source.bands(mode).borrow().clone();
                self.moved(mode).set(source.moved(mode).get());
                self.made(mode).set(source.made(mode).get());
            }
            // A reused raster can hold the charge of an image that no placement has drawn.
            if self.charge(mode).get().is_none()
                && let Some(charge) = source.charge(mode).get().filter(|c| c.grid)
            {
                self.charge(mode).set(Some(charge));
            }
        }
    }

    /// A [`Kept`] for the placements of one path's Rasterize image (`shared`).
    pub(super) fn for_placements() -> Self {
        Self::empty(true)
    }
}

/// The pixels, width and height of a Rasterize image, and the grid that its type was drawn on.
pub(super) type GridImage = (std::rc::Rc<(Vec<u8>, usize, usize)>, Option<LettersGrid>);

#[derive(Clone)]
pub(super) enum KeptImage {
    /// The image on its own grid, as [`Renderer::rasterize_image`] makes it, and its export warnings.
    /// The image comes with the grid that effects before the Rasterize drew its type on
    /// ([`Letters::seen`]). The remaining values record omitted images, the pattern tiles drawn, a
    /// stroke lobe fallback, contour gradients and whether band fallbacks depend on the frame's allowance.
    Grid(GridImage, crate::paint::DrawWarnings, bool, Nesting, bool, crate::contour::ContourCounts, bool),
    /// An image over [`Renderer::rasterize_image`]'s limits: the content's raster with the
    /// Rasterize applied, as the first draw made it, and the transform from its pixels to
    /// document space with the grid that drew its type ([`Letters::seen`]). The remaining values
    /// record export warnings, omitted images, the pattern tiles drawn, a stroke lobe fallback,
    /// contour gradients and whether band fallbacks depend on the frame's allowance.
    Raster(
        Arc<vello_cpu::Pixmap>,
        (Affine, Option<LettersGrid>),
        crate::paint::DrawWarnings,
        bool,
        Nesting,
        bool,
        crate::contour::ContourCounts,
        bool,
    ),
}

/// A cached shadow / glow raster: premultiplied, already tinted and faded, positioned relative to
/// the view-space position of `anchor` (a document point).
pub(crate) struct ShadowEntry {
    pub(super) node: Drawn,
    pub(super) linear: [u64; 4],
    pub(super) anchor: craft_geom::Point,
    /// Pixel offset of the raster's top-left from the anchor's view position.
    pub(super) rel: (f64, f64),
    /// The blurred, tinted shadow raster.
    pub(crate) image: std::sync::Arc<vello_cpu::Pixmap>,
    /// The part of a pixel that the type in the silhouette was put on whole pixels for
    /// ([`crate::Frame::type_phase`]): the raster is made again at another one.
    pub(super) phase: Option<[i64; 2]>,
    /// View pixels per raster pixel: more than 1 for a glow made coarser to fit the budget.
    pub(super) scale: f64,
    /// `None` for a raster of the whole silhouette's reach: it draws after a pan too. For one
    /// cropped to the view, or made over such a raster, the view and the rect it was made for: it
    /// draws only there ([`PixelEntry::view`]).
    pub(super) view: Option<ViewCrop>,
    /// The size of the tiles of the picture it was made for, which the scale of a cropped raster
    /// follows ([`super::raster::tile_scale`]).
    pub(super) tile_side: Option<u32>,
    pub(super) made: Made,
    /// What the silhouette read when the raster was made.
    pub(super) inputs: Inputs,
    /// Made for the object before it moved ([`Renderer::move_shadow`]), or made over rasters
    /// made before their objects moved: only a frame rendered while interacting draws it.
    pub(super) moved: bool,
    /// Export warnings from making the silhouette, replayed whenever the shadow is drawn.
    pub(super) warnings: crate::paint::DrawWarnings,
    /// Whether a trimmed stroke fell back to keeping its lobes in the silhouette.
    pub(super) lobe_fallback: bool,
    /// The pattern tiles in the silhouette.
    pub(super) nesting: Nesting,
    /// The banded request, the reach of effects above the shadow, and their crop.
    pub(super) band_request: Option<(BandRasterRequest, f64, Option<Rect>)>,
    /// What drawing the silhouette charged the frame's allowances: each frame that reuses the
    /// shadow charges it again.
    pub(super) charge: RasterCharge,
    /// The shadows and glows drawn into the silhouette whose own silhouettes left out a symbol.
    pub(super) short: Vec<ShortShadow>,
    /// Whether an image in the silhouette failed to draw while the raster was made, as
    /// [`PixelEntry::image_left_out`].
    pub(super) image_left_out: bool,
    /// The contour gradients in the silhouette, as [`PixelEntry::contours`].
    pub(super) contours: crate::contour::ContourCounts,
    pub(crate) stamp: u64,
}

/// A shadow or glow raster ready to draw ([`Renderer::draw_shadow`]).
pub(super) struct Shadow {
    pub(super) image: std::sync::Arc<vello_cpu::Pixmap>,
    /// The pattern tiles in the silhouette.
    pub(super) nesting: Nesting,
    /// Whether the silhouette depends on the frame's remaining Rasterize band work.
    pub(super) band_work_fallback: bool,
    /// Raster to view pixels.
    pub(super) at: Affine,
    pub(super) mode: vectorcraft_doc::color::BlendMode,
    /// Made before its object moved ([`ShadowEntry::moved`]).
    pub(super) moved: bool,
    /// For a raster cropped to the view, or made over a raster that is ([`ShadowEntry::view`]), the
    /// rect it was made for, in this frame's device pixels ([`ViewCrop::served`]).
    pub(super) cropped: Option<Rect>,
    /// [`RasterCharge::left_out_at`] of its silhouette.
    pub(super) left_out_at: Option<(u64, u64, u64)>,
}

impl ShadowEntry {
    /// The bytes it holds, for [`FX_RASTER_BUDGET`].
    pub(crate) fn bytes(&self) -> usize {
        raster_bytes(&self.image) + self.made.bytes() + self.short.capacity() * size_of::<ShortShadow>() + self.charge.placement_bytes()
    }
}

/// What a cached shadow, glow or filtered raster was made from. While
/// [`crate::RenderOptions::interacting`], an object whose content only moved after the raster
/// was made draws from that raster ([`Renderer::move_shadow`], [`Renderer::move_pixel_content`]).
pub(crate) struct Made {
    /// The content's pixels as drawn into the raster before the effects ran: premultiplied RGBA,
    /// or their alpha alone under a shadow or glow that is one color ([`silhouette`]).
    pub(super) pixels: Vec<u8>,
    /// The effects run on them.
    pub(super) fx: Vec<RasterFx>,
    /// The size of the content's document-space bounds.
    pub(super) size: Size,
    /// The color channels the Photoshop-style filters were told of (none for shadows and glows).
    pub(super) channels: Option<Channels>,
    /// Feather's clip outline, moved to put the raster's anchor at the origin.
    pub(super) outline: Option<(BezPath, FillRule)>,
}

/// How far (document units) the size of a moved object's content and the points of its Feather
/// outline may lie from those of the content a raster was made from.
const MOVED_SLACK: f64 = 1e-6;

impl Made {
    /// The bytes it holds beyond the raster.
    pub(super) fn bytes(&self) -> usize {
        self.pixels.len() + self.outline.as_ref().map_or(0, |(g, _)| crate::lru::path_bytes(g))
    }

    /// Whether content of size `size` under the effects `fx`, told of `channels`, with Feather's
    /// `outline` (moved to put its anchor at the origin) may be this content moved: the same
    /// effects, channels and outline rule, and the size and outline within [`MOVED_SLACK`].
    pub(super) fn fits(&self, fx: &[&RasterFx], size: Size, channels: Option<Channels>, outline: Option<&(BezPath, FillRule)>) -> bool {
        let near = |a: f64, b: f64| (a - b).abs() <= MOVED_SLACK;
        self.fx.len() == fx.len()
            && self.fx.iter().zip(fx).all(|(a, b)| a == *b)
            && near(self.size.width, size.width)
            && near(self.size.height, size.height)
            && self.channels == channels
            && match (&self.outline, outline) {
                (None, None) => true,
                (Some((a, ra)), Some((b, rb))) => ra == rb && same_path(a, b),
                _ => false,
            }
    }
}

/// Whether `a` and `b` have the same elements with points within [`MOVED_SLACK`] of each other.
fn same_path(a: &BezPath, b: &BezPath) -> bool {
    let near = |p: &Point, q: &Point| (*p - *q).hypot() <= MOVED_SLACK;
    a.elements().len() == b.elements().len()
        && a.elements().iter().zip(b.elements()).all(|pair| match pair {
            (PathEl::MoveTo(p), PathEl::MoveTo(q)) | (PathEl::LineTo(p), PathEl::LineTo(q)) => near(p, q),
            (PathEl::QuadTo(p0, p1), PathEl::QuadTo(q0, q1)) => near(p0, q0) && near(p1, q1),
            (PathEl::CurveTo(p0, p1, p2), PathEl::CurveTo(q0, q1, q2)) => near(p0, q0) && near(p1, q1) && near(p2, q2),
            (PathEl::ClosePath, PathEl::ClosePath) => true,
            _ => false,
        })
}

/// Feather's clip outline of `content` when `chain` feathers it, moved to put `anchor` at the
/// origin ([`Made::outline`]).
pub(super) fn feather_outline(chain: &[&RasterFx], content: &Content, anchor: Point) -> Option<(BezPath, FillRule)> {
    let (g, rule) = content.outline.filter(|_| chain.iter().any(|fx| matches!(fx, RasterFx::Feather { .. })))?;
    let mut g = g.clone();
    g.apply_affine(Affine::translate(-anchor.to_vec2()));
    Some((g, rule))
}

/// The object a cached raster was made for: the drawn `Arc` itself when known (kept alive, so its
/// address, the cache key, names it alone and a key match is exact), else a copy compared by value.
pub(crate) enum Drawn {
    Shared(Arc<Node>),
    Copy(Box<Node>),
}

impl Drawn {
    pub(super) fn of(n: &Node, owner: Option<&Arc<Node>>) -> Self {
        match owner {
            Some(a) => Self::Shared(a.clone()),
            None => Self::Copy(Box::new(n.clone())),
        }
    }

    /// Is `n` the object drawn?
    pub(super) fn is(&self, n: &Node) -> bool {
        match self {
            Self::Shared(a) => std::ptr::eq(&**a, n),
            Self::Copy(c) => **c == *n,
        }
    }

    /// The id of the object drawn.
    pub(super) fn id(&self) -> NodeId {
        match self {
            Self::Shared(a) => a.id,
            Self::Copy(c) => c.id,
        }
    }
}

/// What an object's content reads from outside its own nodes, in it or in the opacity masks of the
/// objects in it ([`Reads::of`]): which parts of [`Inputs`] can change what its rasters show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Reads {
    /// Pattern paints: the pattern definitions. Their art can hold anything, so content painted
    /// with a pattern reads everything else too.
    pub(super) patterns: bool,
    /// Symbol instances, visible 3D effects with mapped art, type with inline graphics, pattern
    /// art and brush art: the symbols' art.
    /// Symbol art can hold anything, so content that shows a symbol reads everything else too.
    pub(crate) symbols: bool,
    /// Images, placed documents, symbol art, pattern art and brush art: their pixels and files,
    /// and the options and the layer's Dim Images they are drawn with.
    pub(super) images: bool,
    /// Placed documents, symbol art and brushed strokes: the global bitmap generation while
    /// progressive previews are on. Symbol and brush art can hold placed documents. Pattern tiles
    /// draw with progressive previews off.
    pub(super) placed_documents: bool,
    /// Placed document nodes, and strokes with the brush of a placed file
    /// ([`vectorcraft_doc::StrokeLayer::brush_placement`]), in the content or its opacity masks: the
    /// installed plug-ins that effects in the placed art or in the art of that brush draw with.
    pub(super) holds_placed_documents: bool,
    /// Brushed strokes, symbol art and pattern art: the brush library. Brush art can hold
    /// anything, so content that uses a brushed stroke reads everything else too.
    pub(super) brushes: bool,
    /// Type and placed documents, whose art can hold type: the fonts, whether overprinting shows
    /// ([`crate::proof::overprints`]), Discard White Overprint, and the substitution highlights.
    pub(super) text: bool,
    /// Plug-in effects on its objects: the plug-ins installed. Those in the symbol and pattern art
    /// it shows are found with the document's inputs ([`DocInputs`]). Those in brush art are found
    /// with the brush library ([`crate::brush_fx::BrushCache`]).
    pub(super) plugins: bool,
    /// 3D effects on its objects: whether their rendered images draw at Low quality
    /// ([`crate::RenderOptions::three_d_draft`]). Symbol, pattern, brush and placed document art
    /// can hold them too.
    pub(super) three_d: bool,
    /// Gradients with neighboring stops that can mix inks
    /// ([`vectorcraft_color::Gradient::mixes_inks`]): which swatches are spot inks. Symbol,
    /// pattern and brush art can hold them too.
    pub(super) spots: bool,
}

impl Reads {
    /// What the content of `n` reads.
    pub(crate) fn of(n: &Node) -> Self {
        Self::of_all(std::iter::once(n))
    }

    /// What the content of `nodes` reads together. Pattern, symbol and brush art can hold anything,
    /// so content showing any of them reads the other document resources too (#1723). Progressive bitmap
    /// readiness follows content that holds placed documents, shows symbol art or uses brushed
    /// strokes. Pattern tiles draw with progressive previews off.
    pub(crate) fn of_all<'a>(nodes: impl Iterator<Item = &'a Node>) -> Self {
        let mut reads = Self::default();
        nodes.for_each(|n| reads.add(n, n.visible, false));
        reads.placed_documents |= reads.symbols || reads.brushes;
        if reads.symbols || reads.patterns || reads.brushes {
            return Self {
                patterns: true,
                symbols: true,
                images: true,
                placed_documents: reads.placed_documents,
                holds_placed_documents: reads.holds_placed_documents,
                brushes: true,
                text: true,
                plugins: reads.plugins,
                three_d: true,
                spots: true,
            };
        }
        reads
    }

    /// Does the content read anything outside its own nodes?
    pub(crate) fn any(self) -> bool {
        self != Self::default()
    }

    /// Can installing or removing a plug-in change what the content draws? It can when an object in
    /// it has a plug-in effect, when it holds a placed document, and when it shows symbol or pattern
    /// art.
    pub(crate) fn plugins_can_change(self) -> bool {
        self.plugins || self.holds_placed_documents || self.symbols || self.patterns
    }

    /// Does the content show symbol or pattern art?
    pub(crate) fn shows_definitions(self) -> bool {
        self.symbols || self.patterns
    }

    /// Can drawing the content charge symbol art to the frame? A placed document can show symbols of
    /// its own.
    pub(super) fn can_draw_symbols(self) -> bool {
        self.symbols || self.holds_placed_documents
    }

    /// What content that reads `self` and shows pattern art reads: the patterns, symbols, images,
    /// brushes and type that art can hold, with progressive bitmap readiness, placed documents and
    /// the plug-ins as `self` reads them.
    pub(super) fn with_definitions(self) -> Self {
        Self { patterns: true, symbols: true, images: true, brushes: true, text: true, spots: true, ..self }
    }

    /// Adds what `n` and its descendants read. `drawn` is whether `n` draws: a hidden child does
    /// not. Opacity-mask art counts as drawn whatever its owner's visibility, since a forced draw
    /// of a hidden object applies its mask. A drawn blend with at least two keys can show hidden
    /// keys and their descendants in its steps, and `blend_step` keeps those descendants drawn
    /// whatever their visibility. Symbols mapped by 3D effects count only on drawn nodes and
    /// visible appearance items.
    fn add(&mut self, n: &Node, drawn: bool, blend_step: bool) {
        let pattern = |p: &vectorcraft_color::Paint| matches!(p, vectorcraft_color::Paint::Pattern { .. });
        self.plugins |= effects::has_plugin_effect(n);
        // A plug-in's painted pieces can name a pattern whose art holds 3D effects.
        self.three_d |= effects::has_revolve(n) || effects::has_solid(n) || effects::has_plugin_effect(n);
        self.symbols |= drawn
            && std::iter::once(&n.appearance.effects)
                .chain(n.appearance.items.iter().filter(|i| i.visible()).map(AppearanceItem::effects))
                .flatten()
                .any(|e| {
                    e.visible
                        && !effects::renders_wireframe(e)
                        && ((effects::takes_graphics(&e.id) && !effects::mapped_graphics(&e.params).is_empty())
                            || (effects::takes_map_art(&e.id)
                                && effects::classic_shading(&e.params).surface.id() != "wireframe"
                                && !effects::surface_maps(&e.params).is_empty()))
                });
        let two_inks = |p: &vectorcraft_color::Paint| matches!(p, vectorcraft_color::Paint::Gradient(g) if g.gradient.mixes_inks());
        for item in &n.appearance.items {
            self.spots |= two_inks(item.paint());
            self.patterns |= pattern(item.paint());
            self.brushes |= matches!(item, AppearanceItem::Stroke(s) if s.brush.is_some());
            // The brush of a placed file is not in the brush library, and its art can have effects.
            self.holds_placed_documents |= matches!(item, AppearanceItem::Stroke(s) if s.brush.is_some() && s.brush_placement.is_some());
        }
        // A brush's art can hold 3D effects too.
        self.three_d |= self.brushes;
        match &n.kind {
            NodeKind::SymbolInstance { .. } => self.symbols = true,
            NodeKind::Image(_) => self.images = true,
            // A placed document's art can hold type, drawn with the frame's type options.
            NodeKind::PlacedDocument(_) => {
                self.holds_placed_documents = true;
                self.text = true;
                self.images = true;
                self.placed_documents = true;
                self.three_d = true;
            }
            NodeKind::Text(t) => {
                if let Some(frame) = n.type_path_shape() {
                    self.add(&frame, drawn, blend_step);
                }
                self.text = true;
                self.symbols |= t.runs.iter().any(|r| r.inline.is_some());
                self.patterns |= t.runs.iter().any(|r| pattern(&r.style.fill) || pattern(&r.style.stroke));
                self.spots |= t.runs.iter().any(|r| two_inks(&r.style.fill) || two_inks(&r.style.stroke));
            }
            _ => {}
        }
        if let Some(m) = n.extras().mask.as_deref() {
            self.add(&m.art, true, blend_step);
        }
        if let Some(children) = n.children() {
            let blend_step = blend_step || matches!(&n.kind, NodeKind::Blend { children, .. } if children.len() > 1);
            for child in children {
                self.add(child, drawn && (blend_step || child.visible), blend_step);
            }
        }
    }
}

/// What a cached shadow, glow or filtered raster was drawn from besides its object, its effects
/// and the view's zoom and rotation ([`Renderer::raster_inputs`]). A raster is drawn from only
/// while its inputs equal the frame's.
#[derive(Clone)]
pub(crate) struct Inputs {
    /// What the content reads.
    pub(super) reads: Reads,
    /// A hash of the inputs as found when the raster was made: those every raster reads, those
    /// `reads` names, and what the effects read themselves ([`Inputs::with`]).
    pub(super) key: u64,
    /// Print plate used by generated brush colors in the raster.
    pub(super) brush_plate: Option<vectorcraft_doc::BrushPlate>,
    /// The document's resources and the color settings `key` was found with: holding them keeps
    /// the addresses they hashed for their values ([`DocInputs`]).
    pub(super) _doc: Arc<DocInputs>,
}

impl PartialEq for Inputs {
    fn eq(&self, other: &Self) -> bool {
        (self.reads, self.key) == (other.reads, other.key) && self.brush_plate == other.brush_plate
    }
}

impl Inputs {
    /// These inputs with `extra`, something else that the pixels or their charge depend on.
    pub(crate) fn with(mut self, extra: impl Hash) -> Self {
        let mut h = DefaultHasher::new();
        (self.key, extra).hash(&mut h);
        self.key = h.finish();
        self
    }
}

/// What raster contents read from the document by name or key, and the color settings, as a frame
/// finds them ([`Renderer::doc_inputs`]): hashes of the patterns' tilings
/// ([`crate::pattern::hash_tiling`]), of the symbols' names, art, 9-slice guides and natural sizes, of the images' keys and
/// pixels and of the swatches' and patterns' names, the address of the color settings, and whether
/// the patterns' and symbols' art has a plug-in effect. Art, pixels and previews are hashed by the
/// addresses of their shared values, and names, keys, tiles, tile types and overlaps are hashed by
/// value. The live cache keeps these inputs with each evaluated live object, with each mesh's quads
/// and with what each walk of a live object or of effect art found when it found no placed file
/// (`crate::live`), and [`Renderer::fx_art`] keeps them with art that can be made from evaluated
/// live objects.
pub(crate) struct DocInputs {
    pub(super) patterns: u64,
    pub(super) symbols: u64,
    pub(super) images: u64,
    /// The swatches' and patterns' names, which the pieces of live-effect plug-ins that paint them
    /// may name (`crate::live`).
    pub(crate) names: u64,
    pub(crate) cms: usize,
    pub(crate) raster_ppi: u64,
    /// Whether an object in a pattern's or a symbol's art, or in an opacity mask there, has a
    /// visible plug-in effect.
    pub(super) plugins: bool,
    /// Whether a pattern's or a symbol's art, or an opacity mask there, holds a placed document,
    /// whose art can have plug-in effects.
    pub(super) placed_documents: bool,
    /// [`Self::three_d`], found when Separations Preview first needs it.
    pub(super) three_d: OnceLock<ThreeDDefinitions>,
    /// The answer of [`Self::has_unmeasured_symbols`], once asked for.
    pub(super) unmeasured_symbols: OnceLock<bool>,
    /// Weak references to the values whose addresses the hashes hold: a weak reference keeps the
    /// allocation, not the value, so no other value gets one of those addresses while these
    /// inputs are kept.
    pub(super) _held: Held,
}

impl DocInputs {
    /// The symbols and patterns whose art holds a 3D effect. `doc` is the document these inputs
    /// were found in, or one with the same art.
    pub(crate) fn three_d(&self, doc: &Document) -> &ThreeDDefinitions {
        self.three_d.get_or_init(|| ThreeDDefinitions::of(doc))
    }

    /// Whether the same symbols and patterns hold a 3D effect in `other`, found in `doc`, as in
    /// `self`, whose [`Self::three_d`] is found already.
    pub(crate) fn same_three_d(&self, other: &DocInputs, doc: &Document) -> bool {
        std::ptr::eq(self, other) || self.three_d.get().is_some_and(|found| found == other.three_d(doc))
    }

    /// Whether `self` and `other` were made from the same patterns and symbols: their names,
    /// tilings and art.
    pub(crate) fn same_art(&self, other: &DocInputs) -> bool {
        (self.patterns, self.symbols) == (other.patterns, other.symbols)
    }

    /// Whether `self` and `other` were made from the same patterns: their names, tilings and art.
    pub(crate) fn same_patterns(&self, other: &DocInputs) -> bool {
        self.patterns == other.patterns
    }

    /// Whether `self` and `other` were made from the same symbols and images: their names and art,
    /// and their keys, pixels and previews.
    pub(crate) fn same_symbols_and_images(&self, other: &DocInputs) -> bool {
        (self.symbols, self.images) == (other.symbols, other.images)
    }

    /// Whether a symbol of the document holds itself or nests too deep ([`SymbolBoxes::depth`]), from
    /// the boxes of its `symbols`.
    pub(crate) fn has_unmeasured_symbols(&self, symbols: &SymbolBoxes) -> bool {
        *self.unmeasured_symbols.get_or_init(|| symbols.document().symbols.iter().any(|s| symbols.depth(&s.name).is_none()))
    }
}

/// The pattern and symbol art, the image pixels and the color settings, held weakly.
pub(super) type Held = (Vec<Weak<Node>>, Vec<Weak<Vec<u8>>>, Weak<Cms>);

/// Most bytes the shadow and filtered-content rasters of one renderer hold together, with what each
/// was made from ([`Made`]): the least recently drawn go beyond it.
pub(crate) const FX_RASTER_BUDGET: usize = 512 << 20;

/// [`FX_RASTER_BUDGET`], or less when the limit on generated objects is lowered.
pub(super) fn fx_raster_budget() -> usize {
    crate::lru::made_budget(FX_RASTER_BUDGET)
}

pub(super) fn raster_bytes(pm: &vello_cpu::Pixmap) -> usize {
    pm.width() as usize * pm.height() as usize * 4
}

/// Live-effect geometry of a node, kept across frames: the object-level result and each
/// appearance item's own result on it (filled in as items are drawn). The node is kept alive, so
/// its address names it alone and a hit is exact.
pub(crate) struct FxGeom {
    pub(crate) node: Arc<Node>,
    pub(super) g: Arc<BezPath>,
    /// Whether a trimmed stroke fell back to keeping its lobes in the object-level geometry.
    pub(super) lobe_fallback: bool,
    /// The node with its gradients moved along with its effects, when they move.
    pub(super) carried: Option<Arc<Node>>,
    pub(super) items: Vec<Option<ItemGeom>>,
    /// Painted bounds, measured when object filters need them, and what they were measured with.
    pub(super) painted_bounds: Option<(PaintedWith, Option<Rect>)>,
    /// The path with its fills' and strokes' white image boxes and the inputs that determine them.
    pub(super) row_images: Option<(PaintedWith, Option<RowImages>)>,
}

/// An outline with its fill rule ([`FxGeom::row_images`]).
pub(super) type RowImages = Arc<(BezPath, FillRule)>;

impl FxGeom {
    /// Approximate bytes of the geometry, without the node it was made of.
    pub(super) fn bytes(&self) -> usize {
        let items: usize = self.items.iter().flatten().map(|(path, ..)| size_of::<BezPath>() + crate::lru::path_bytes(path)).sum();
        let carried = self.carried.as_deref().map_or(0, crate::lru::node_bytes);
        let images = self.row_images.as_ref().and_then(|(_, made)| made.as_ref()).map_or(0, |made| crate::lru::path_bytes(&made.0));
        size_of::<Self>()
            + size_of::<BezPath>()
            + crate::lru::path_bytes(&self.g)
            + self.items.len() * size_of::<Option<ItemGeom>>()
            + items
            + carried
            + images
    }
}

/// What the painted bounds of a path are measured with besides the path and its effects.
#[derive(Clone, PartialEq)]
pub(super) struct PaintedWith {
    /// The document's raster resolution, as bits.
    pub(super) ppi: u64,
    /// Whether dashed lines are drawn as solid lines ([`Frame::stroke`]).
    ///
    /// [`Frame::stroke`]: crate::frame::Frame::stroke
    pub(super) solid_dashes: bool,
    /// For a path with a brushed stroke, what its brush art is made from and shows, as
    /// [`Renderer::brush_area`] compares them: the inputs of its rasters, whether strokes are trimmed
    /// of their lobes, and the revision of the placed files read.
    pub(super) brush_art: Option<(Inputs, (u64, u64))>,
}

/// One appearance item's own effected geometry, how its gradient follows those effects, and
/// whether a trimmed stroke fell back to keeping its lobes.
pub(super) type ItemGeom = (Arc<BezPath>, Arc<effects::Carry>, bool);
