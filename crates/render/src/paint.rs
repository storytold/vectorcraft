//! Paint conversion (solid, gradients, patterns) and image decoding.

use std::collections::{BTreeMap, HashMap};
use std::ops::ControlFlow;
use std::rc::Rc;
use std::sync::Arc;

use craft_geom::{Rect, Vec2};
use craft_image_codecs::PngRestarts;
use vectorcraft_color::{GradientKind, Paint};
use vectorcraft_doc::ImageBlob;
use vectorcraft_doc::cmyk::InkRows;
use vectorcraft_doc::resample::{Resample, resized};
use vectorcraft_effects::ColorMap;
use vello_cpu::RenderContext;
use vello_cpu::peniko::{self, ColorStop};

use super::{BlendMode, Compose, FillRule, Mix, vello_cpu};
use crate::ink::InkLut;
use crate::{Frame, Renderer};

/// Set the context paint (colours as frame `f` paints them). Returns false if nothing should be
/// drawn. `r` is charged for the work of a pattern's tile.
pub(crate) fn set_paint(ctx: &mut RenderContext, p: &Paint, bounds: Rect, f: &Frame, r: &mut Renderer) -> bool {
    match p {
        Paint::None => false,
        Paint::Solid { color: c, .. } => {
            ctx.set_paint(f.ink.color(c, 1.0));
            true
        }
        Paint::Gradient(g) if g.gradient.kind == GradientKind::Freeform => crate::freeform::set_freeform_paint(ctx, g, bounds, f.ink),
        // Diamond gradients are painted as pixels. Every original stop appears in the expanded
        // stops, so an empty source can be rejected here without preparing unused vector stops.
        Paint::Gradient(g) if g.gradient.kind == GradientKind::Diamond => {
            !g.gradient.stops.is_empty() && crate::dither::set_dithered_paint(ctx, g, bounds, bounds, f, false)
        }
        Paint::Gradient(g) => {
            // A gradient that repeats or reflects: one run of its stops over its period, which
            // the renderer extends past both ends.
            // Give each constant padded color at least one cell in the renderer's lookup table.
            let padded = g.with_drawn_padding(bounds, 1.0 / 1024.0);
            let g = padded.as_ref().unwrap_or(g);
            let spread = g.gradient.is_spread();
            let geom = if spread { g.resolve(bounds).period(g.gradient.kind, g.gradient.repeat_count()) } else { g.resolve(bounds) };
            let extend = match g.gradient.spread {
                _ if !spread => peniko::Extend::Pad,
                vectorcraft_color::GradientSpread::Reflect => peniko::Extend::Reflect,
                _ => peniko::Extend::Repeat,
            };
            let adjusted = f.gradient(&g.gradient);
            let gradient = adjusted.as_ref().unwrap_or(&g.gradient);
            let ink = if adjusted.is_some() { f.ink.base() } else { f.ink };
            let stops: Vec<ColorStop> = gradient.expanded_stops().iter().map(|(o, c, a)| ColorStop::from((*o, ink.color(c, *a)))).collect();
            if stops.is_empty() {
                return false;
            }
            let grad = match g.gradient.kind {
                GradientKind::Radial => {
                    let r = geom.length().max(1e-6) as f32;
                    // The aspect ratio squashes the circle across the gradient vector.
                    let squash = geom.radial_squash();
                    ctx.set_paint_transform(squash);
                    let g = match geom.focal {
                        // An off-centre focal point: a two-point radial from it to the extent circle.
                        Some(f) => peniko::Gradient::new_two_point_radial(squash.inverse() * f, 0.0, geom.start, r),
                        None => peniko::Gradient::new_radial(geom.start, r),
                    };
                    g.with_stops(stops.as_slice())
                }
                GradientKind::Conic => {
                    // One turn about the origin, carried onto the extent ellipse: its frame starts
                    // the sweep along the vector, and a mirrored frame reverses it. Repeated `n`
                    // times, one run takes 1/n of the turn.
                    ctx.set_paint_transform(geom.conic_frame());
                    let turn = if spread { std::f32::consts::TAU / g.gradient.repeat_count() as f32 } else { std::f32::consts::TAU };
                    peniko::Gradient::new_sweep((0.0, 0.0), 0.0, turn).with_stops(stops.as_slice())
                }
                _ => {
                    ctx.reset_paint_transform();
                    let (s, e) =
                        if geom.start.distance(geom.end) < 1e-9 { (geom.start, geom.start + Vec2::new(1.0, 0.0)) } else { (geom.start, geom.end) };
                    peniko::Gradient::new_linear(s, e).with_stops(stops.as_slice())
                }
            };
            // Colour and opacity blend each on its own, as the model samples them and as the PDF
            // and SVG exports draw them (peniko's default premultiplies).
            ctx.set_paint(grad.with_extend(extend).with_interpolation_alpha_space(peniko::InterpolationAlphaSpace::Unpremultiplied));
            true
        }
        Paint::Pattern { pattern, xf } => crate::pattern::set_pattern_paint(ctx, pattern, *xf, f, r),
    }
}

/// [`set_paint`] for a fill: a dithered gradient (dither applies to fills only) with stops is
/// drawn as pixels with fine noise ([`crate::dither`]).
pub(crate) fn set_fill_paint(ctx: &mut RenderContext, p: &Paint, bounds: Rect, f: &Frame, r: &mut Renderer) -> bool {
    match p {
        Paint::Gradient(g) if g.gradient.dither && g.gradient.kind != GradientKind::Freeform && !g.gradient.stops.is_empty() => {
            crate::dither::set_dithered_paint(ctx, g, bounds, bounds, f, true)
        }
        _ => set_paint(ctx, p, bounds, f, r),
    }
}

/// [`set_paint`] for a stroke whose outline (miters, caps and arrowheads included) fits the box
/// `area` gives: a diamond gradient, drawn as pixels, is sampled over that box too, so the parts
/// of the outline past `bounds` get the diamond's colors there. `area` runs only for a diamond.
pub(crate) fn set_stroke_paint(ctx: &mut RenderContext, p: &Paint, bounds: Rect, area: impl FnOnce() -> Rect, f: &Frame, r: &mut Renderer) -> bool {
    match p {
        Paint::Gradient(g) if g.gradient.kind == GradientKind::Diamond && !g.gradient.stops.is_empty() => {
            crate::dither::set_dithered_paint(ctx, g, bounds, area(), f, false)
        }
        _ => set_paint(ctx, p, bounds, f, r),
    }
}

/// The most images a thread names as ones there was no room to decode.
const MAX_NO_ROOM: usize = 4096;

thread_local! {
    /// Images that couldn't be decoded, or whose pixels the document doesn't hold (and so drew
    /// nothing), on this thread, counted for exports to report.
    static DECODE_FAILURES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// Images decoded, or tried, on this thread ([`image_decodes`]).
    static DECODES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// The content keys of the images there was no room to decode on this thread
    /// ([`Undecoded::NoRoom`]), each with [`decode_failures`] as its last failure was counted: the
    /// [`MAX_NO_ROOM`] that failed last. Shared, so that a [`DecodeMark`] copies them only when one
    /// is added before it is dropped.
    static NO_ROOM: std::cell::RefCell<Rc<BTreeMap<Arc<str>, u64>>> = std::cell::RefCell::default();
    /// Pixel ids refused for lack of room, with the failure count when each was last refused.
    static MISSING: std::cell::RefCell<Rc<BTreeMap<u64, u64>>> = std::cell::RefCell::default();
    /// [`decode_failures`] as the last image was refused for want of room or memory for its inks
    /// ([`refuse_inks_for_room`], [`refuse_inks`]) on this thread.
    static INKS_REFUSED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// [`decode_failures`] as the last image was refused by [`refuse_inks`] on this thread.
    static INKS_UNREAD: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// The room [`with_decode_room`] leaves on this thread.
    static DECODE_ROOM: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
thread_local! {
    /// The decode allowance of one image on this thread in place of [`allowance_for`]'s, so a
    /// test can draw an image past it without decoding gigabytes.
    pub(crate) static TEST_ALLOWANCE: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
    /// The images [`decode_or_reduction`] has tried to decode on this thread.
    pub(crate) static DECODE_ATTEMPTS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// The rows of image files [`SeekRows`] has read or passed over on this thread.
    pub(crate) static ROWS_READ: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// The RGBA images [`pixmap_of`] has made pixmaps of on this thread.
    static RGBA_COPIES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The most memory the pixels of any one image may take on this thread
/// ([`vectorcraft_doc::max_raster_alloc`]).
fn allowance() -> u64 {
    #[cfg(test)]
    if let Some(a) = TEST_ALLOWANCE.with(std::cell::Cell::get) {
        return a;
    }
    vectorcraft_doc::max_raster_alloc()
}

/// The most memory decoding the image file `bytes` may take on this thread
/// ([`vectorcraft_doc::drawn_allowance`]). Past it, the image is read at [`reduced_size`].
pub fn allowance_for(bytes: &[u8]) -> u64 {
    #[cfg(test)]
    if let Some(a) = TEST_ALLOWANCE.with(std::cell::Cell::get) {
        return a;
    }
    vectorcraft_doc::drawn_allowance(bytes)
}

/// The most memory the images being painted and one being decoded may take together: twice what one
/// may take.
fn painted_room() -> u64 {
    vectorcraft_doc::max_raster_alloc().saturating_mul(2)
}

/// Why an image has no pixels to draw ([`decode_pixmap_or_why`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Undecoded {
    /// Its pixels can't be read, at their own size or at [`reduced_size`]: decoding them again
    /// fails again.
    Unreadable,
    /// The images being painted leave no room for it within [`painted_room`]: it may be decoded
    /// once they are done.
    NoRoom,
}

/// How many images have failed to decode on this thread so far, with those drawn whose pixels the
/// document doesn't hold: an export compares the count before and after it draws to say it left
/// images out. Images that other threads (another export, the canvas, thumbnails) fail to decode
/// meanwhile are not counted.
pub fn decode_failures() -> u64 {
    DECODE_FAILURES.with(std::cell::Cell::get)
}

/// How many images [`decode_pixmap_or_why`] and [`decode_pixmap_fit`] have decoded on this thread so
/// far, failed decodes included. Images other threads decode are not counted.
pub fn image_decodes() -> u64 {
    DECODES.with(std::cell::Cell::get)
}

/// [`decode_in_room`]'s image or error.
#[cfg(test)]
pub(crate) fn decode_within_allowance(bytes: &[u8]) -> Result<image::DynamicImage, DecodeError> {
    decode_in_room(bytes, None).map_err(|(e, _)| e)
}

/// Why [`decode_in_room`] gave no image.
#[derive(Debug)]
pub(crate) enum DecodeError {
    /// The image takes more than the decode allowance, or than the room the images being painted
    /// leave: it may be read at [`reduced_size`].
    Limit(String),
    /// Its pixels can't be read.
    Unreadable(String),
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DecodeError::Limit(why) => write!(f, "the image is too large to decode: {why}"),
            DecodeError::Unreadable(why) => write!(f, "the image's pixels can't be read: {why}"),
        }
    }
}

/// The formats the renderer draws, told from their bytes: those the image crate read for it
/// before craft-image-codecs did (#778). TGA has no signature to tell it by and was never drawn.
fn drawn_format(bytes: &[u8]) -> Option<craft_image_codecs::Format> {
    use craft_image_codecs::Format as F;
    craft_image_codecs::detect(bytes).filter(|f| matches!(f, F::Png | F::Jpeg | F::Gif | F::WebP | F::Tiff | F::Bmp))
}

/// `bytes` decoded as `format` within `allowance` bytes: the pixels as stored, not turned upright,
/// at 8 bits a sample, converted to sRGB from the gray or RGB ICC profile the file carries
/// ([`vectorcraft_doc::decode::decode_drawn`]).
fn decode_as(format: craft_image_codecs::Format, bytes: &[u8], allowance: u64) -> Result<image::DynamicImage, craft_image_codecs::CodecError> {
    vectorcraft_doc::decode::decode_drawn(format, bytes, allowance)
}

/// `bytes` decoded within [`allowance_for`] them, counted as RGBA: the image's size is read from its
/// header first, and an image of more than that as RGBA gets a limit error before anything is
/// decoded (#1717). Beside the images paints hold, everything held at once until it is a pixmap
/// counts ([`vectorcraft_doc::decode::drawn_layout`]), with what shrinking it holds when it is larger
/// than `fit` or than a pixmap ([`shrunk_size`]). A failure comes with why the image gave no pixels
/// ([`room_for`]).
fn decode_in_room(bytes: &[u8], fit: Option<(u16, u16)>) -> Result<image::DynamicImage, (DecodeError, Undecoded)> {
    let allowance = allowance_for(bytes);
    let unreadable = |e: String| (DecodeError::Unreadable(e), Undecoded::Unreadable);
    let format = drawn_format(bytes).ok_or_else(|| unreadable("not an image the renderer draws".into()))?;
    let (w, h) = match vectorcraft_doc::header_size(bytes) {
        Some(size) => size,
        None => {
            return Err(match craft_image_codecs::probe_size(bytes) {
                Err(craft_image_codecs::CodecError::LimitExceeded(e)) => (DecodeError::Limit(e), Undecoded::Unreadable),
                Err(e) => unreadable(e.to_string()),
                Ok(_) => unreadable("the image's size can't be read".into()),
            });
        }
    };
    let pixels = u64::from(w) * u64::from(h);
    let rgba = pixels.saturating_mul(4);
    let limit = |held: u64, why| (DecodeError::Limit(format!("{w} × {h} pixels take {held} bytes")), why);
    // As RGBA first: reading how a PNG is stored can take the memory of its pixels.
    room_beside_painted(rgba, allowance).map_err(|why| limit(rgba, why))?;
    // The decoder refuses samples past the allowance itself, before it holds them.
    let layout = vectorcraft_doc::decode::drawn_layout(bytes, format).filter(|l| pixels.saturating_mul(l.samples) <= allowance);
    // The samples and the pixmap are each within the allowance, so with nothing painted both fit.
    if let Some(held) = layout.map(|l| l.held_for((w, h), shrunk_size((w, h), fit)))
        && !fits_beside_pinned(held)
    {
        return Err(limit(held, Undecoded::NoRoom));
    }
    // Within the allowance as RGBA and as decoded, a limit the decoder meets is a file that can't
    // hold the pixels its header declares: they can't be read.
    decode_as(format, bytes, allowance).map_err(|e| match e {
        craft_image_codecs::CodecError::LimitExceeded(m) if layout.is_none() => (DecodeError::Limit(m), Undecoded::Unreadable),
        e => unreadable(e.to_string()),
    })
}

/// The size that an image of `size` is shrunk to before it is a pixmap: `fit` when it is larger than
/// that on either side ([`decode_pixmap_fit`]), and without one the size that [`fit_pixmap`] gives it.
/// `None` when it keeps its size.
fn shrunk_size(size: (u32, u32), fit: Option<(u16, u16)>) -> Option<(u32, u32)> {
    let Some(fit) = fit else { return pixmap_size(size) };
    let fit = (u32::from(fit.0), u32::from(fit.1));
    (size.0 > fit.0 || size.1 > fit.1).then_some(fit)
}

/// Whether an image of `held` bytes may be decoded while the images being painted hold `pinned`
/// bytes: within its `allowance`, and within [`painted_room`] with them. An image over the
/// allowance may still be decoded at [`reduced_size`].
fn room_for(held: u64, pinned: u64, allowance: u64) -> Result<(), Undecoded> {
    if held > allowance {
        Err(Undecoded::Unreadable)
    } else if !fits_beside(held, pinned) {
        Err(Undecoded::NoRoom)
    } else {
        Ok(())
    }
}

/// Whether `bytes` of decoded pixels fit [`painted_room`] beside `pinned` bytes, or fit the room
/// [`with_decode_room`] leaves.
fn fits_beside(bytes: u64, pinned: u64) -> bool {
    DECODE_ROOM.with(std::cell::Cell::get).map_or_else(|| bytes.saturating_add(pinned) <= painted_room(), |room| bytes <= room)
}

/// How many bytes of decoded pixels there is room for beside `pinned` bytes ([`fits_beside`]).
fn room_beside(pinned: u64) -> u64 {
    DECODE_ROOM.with(std::cell::Cell::get).unwrap_or_else(|| painted_room().saturating_sub(pinned))
}

/// How many bytes of decoded pixels there is room for now, beside the images paints hold.
pub(crate) fn decode_room() -> u64 {
    room_beside(crate::images::store().pinned_bytes() as u64)
}

/// Runs `f` with room for `bytes` of decoded pixels on this thread, in place of what the images
/// paints hold leave, for tests of what a draw does with the images that do not fit.
#[doc(hidden)]
pub fn with_decode_room<T>(bytes: u64, f: impl FnOnce() -> T) -> T {
    struct Outer(Option<u64>);
    impl Drop for Outer {
        fn drop(&mut self) {
            DECODE_ROOM.with(|c| c.set(self.0));
        }
    }
    let _outer = Outer(DECODE_ROOM.with(|c| c.replace(Some(bytes))));
    f()
}

/// Whether `bytes` of decoded pixels may be made within `allowance` ([`room_for`]) beside the
/// images paints hold now. When those leave no room, the rasters being drawn note the room there
/// was ([`crate::images::RasterRoom`]).
fn room_beside_painted(bytes: u64, allowance: u64) -> Result<(), Undecoded> {
    let store = crate::images::store();
    let pinned = store.pinned_bytes() as u64;
    room_for(bytes, pinned, allowance).inspect_err(|why| {
        if *why == Undecoded::NoRoom {
            store.note_refused(pinned, room_beside);
        }
    })
}

/// Whether `buffers` buffers of `w`×`h` pixels, four bytes each, may be decoded whole beside the
/// images paints hold now ([`room_beside_painted`]), or why not.
pub(crate) fn within_allowance(w: u32, h: u32, buffers: u64) -> Result<(), Undecoded> {
    let bytes = (u64::from(w) * u64::from(h)).saturating_mul(4 * buffers);
    room_beside_painted(bytes, vectorcraft_doc::drawn_whole_limit(allowance(), w, h))
}

/// Whether `bytes` of decoded pixels fit beside the images paints hold, which can't be evicted from
/// the cache: a new image is decoded only while those and it fit [`painted_room`]. When they don't,
/// the rasters being drawn note the room there was ([`crate::images::RasterRoom`]).
pub(crate) fn fits_beside_pinned(bytes: u64) -> bool {
    let store = crate::images::store();
    let pinned = store.pinned_bytes() as u64;
    let fits = fits_beside(bytes, pinned);
    if !fits {
        store.note_refused(pinned, room_beside);
    }
    fits
}

/// The size at which [`decode_pixmap_or_why`] decodes encoded image `bytes` that take more than
/// [`allowance_for`] them as RGBA, or whose decoded samples do (16 bits a sample): the largest that
/// fits it as RGBA, keeping its proportions, at most the image's own size, with sides of at most
/// `u16::MAX` pixels. A CMYK TIFF whose inks and shown pixels take more than the allowance together has
/// a size at which both fit it, when its inks can be read in parts ([`InkRows`]). `None` for another image within the
/// allowance and for one that isn't decoded at
/// all: another image that isn't a PNG, JPEG, GIF or WebP; an image whose file is too short for its pixels
/// ([`vectorcraft_doc::reads_in_parts`]) when it has more of them than the allowance has bytes; and an
/// image whose decoded samples take more than the allowance, unless it is a PNG that isn't
/// interlaced whose reader's buffers ([`png_row_scratch`]) fit the allowance (read a row at a time), or
/// the free memory is known and may hold it ([`Reduction::past`]).
pub fn reduced_size(bytes: &[u8]) -> Option<(u32, u32)> {
    file_reading(bytes).map(|r| r.to)
}

/// Whether encoded image `bytes`, which are decoded at [`reduced_size`], are read again in tiles where
/// the image is drawn larger than that ([`decode_tiles`], [`decode_ink_tiles`]).
pub fn drawn_in_tiles(bytes: &[u8]) -> bool {
    tiled(bytes).is_some()
}

/// The size of an image that is [`drawn_in_tiles`], its [`reduced_size`], and the bytes that the copy
/// of that size and reading it take.
#[derive(Clone, Copy)]
pub(crate) struct Tiled {
    /// The image's original size in pixels.
    pub size: (u32, u32),
    /// The smaller copy's size in pixels.
    pub reduced: (u32, u32),
    /// The bytes of the smaller copy and the buffers used to read it.
    pub copy_bytes: u64,
    /// The file holds inks, whose tiles [`decode_ink_tiles`] reads.
    pub inks: bool,
}

/// The sizes of the image `bytes` when it is [`drawn_in_tiles`].
pub(crate) fn tiled_sizes(bytes: &[u8]) -> Option<Tiled> {
    tiled(bytes).map(|r| Tiled { size: r.size, reduced: r.to, copy_bytes: r.bytes(), inks: r.inks })
}

/// Checks whether the file's pixels are black and white after recoloring and meet the stencil's
/// opacity requirement. Returns `None` if the scan cannot finish within the available memory and
/// work budgets, if a row cannot be read, or if the render is canceled. The inks of a CMYK image are
/// shown through `lut`.
pub(crate) fn rows_bilevel(file: &Arc<Vec<u8>>, recolor: &[Arc<ColorMap>], stencil: Stencil, lut: Option<&InkLut>) -> Option<bool> {
    let r = tiled(file)?;
    let left = decode_room().checked_sub(FileRows::bytes(&r, recolor))?;
    let known = crate::images::store().use_restarts(file);
    let rows = if r.inks { None } else { Some(FileRows::open(file, &r, recolor, &known, (0, SeekRows::PLACES <= left))?) };
    vectorcraft_doc::cancel::check().ok()?;
    let pixels = u64::from(r.size.0) * u64::from(r.size.1);
    if !recolor.iter().all(|_| vectorcraft_effects::render_allowance::take_pixels(pixels)) {
        return None;
    }
    let alpha = |a: u8| match stencil {
        Stencil::Coverage => true,
        Stencil::Binary => a == 0 || a == 255,
        Stencil::Opaque => a == 255,
    };
    let two_tones = |row: &[vello_cpu::color::PremulRgba8]| row.iter().all(|px| crate::images::bilevel_pixel(*px) && alpha(px.a));
    let Some(mut rows) = rows else { return ink_rows_bilevel(file, &r, recolor, lut?, two_tones) };
    for _ in 0..r.size.1 {
        vectorcraft_doc::cancel::check().ok()?;
        if !two_tones(rows.read(true)?) {
            return Some(false);
        }
    }
    Some(true)
}

/// Whether `two_tones` holds for every row of the pixels that the inks of CMYK TIFF `bytes` show through
/// `lut`, recolored by `recolor`. `None` when they can't be read or after a cancel.
fn ink_rows_bilevel(
    bytes: &[u8],
    r: &Reduction,
    recolor: &[Arc<ColorMap>],
    lut: &InkLut,
    two_tones: impl Fn(&[vello_cpu::color::PremulRgba8]) -> bool,
) -> Option<bool> {
    let mut row = Shrink::new((r.size.0, 1), (r.size.0, 1));
    row.recolor = recolor.to_vec();
    let mut bilevel = true;
    let read = each_ink_row(
        bytes,
        r.size.1,
        0..r.size.0 as usize,
        Some(lut),
        |_| true,
        |_, _, shown| {
            row.out.clear();
            row.at = (0, 0);
            row.row(shown.iter().copied());
            row.flush();
            bilevel = two_tones(&row.out);
            Ok(if bilevel { ControlFlow::Continue(()) } else { ControlFlow::Break(()) })
        },
    );
    read.ok().map(|()| bilevel)
}

/// What [`rows_bilevel`] asks of the pixels' opacity.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stencil {
    /// Nothing: the colorized image shows its darkness alone.
    Coverage,
    /// All or nothing, for an opaque image of a stack ([`crate::images::bilevel`]).
    Binary,
    /// All ([`crate::images::opaque_stencil_bilevel`]).
    Opaque,
}

/// The rows of a PNG file from the last place known above the wanted ones on
/// ([`crate::images::ImageStore::restarts`]), or from the top. The places this read passes can be kept for
/// the next one, also when it ends early.
struct SeekRows<'a> {
    file: &'a Arc<Vec<u8>>,
    rows: craft_image_codecs::PngSeekRows<&'a [u8]>,
    /// Whether the places this read passes are kept.
    keep: bool,
}

impl<'a> SeekRows<'a> {
    /// The memory that places found in one read take at most: they are kept only where there is room.
    const PLACES: u64 = crate::images::FILE_RESTARTS as u64;

    /// Start to read `file`, opened as `dec`, for its rows from `first` on, from the last of the `known` places above
    /// them, and keep places with `keep`.
    fn open(
        file: &'a Arc<Vec<u8>>,
        dec: &craft_image_codecs::PngDecodeRows<&'a [u8]>,
        known: &PngRestarts,
        (first, keep): (u32, bool),
    ) -> Option<Self> {
        let rows = dec.seek_rows(first, known).ok()?;
        Some(Self { file, rows: if keep { rows } else { rows.without_saving() }, keep })
    }

    /// Pass over the rows above `row`. `None` when one can't be read or after a cancel.
    fn skip_to(&mut self, row: u32) -> Option<()> {
        while self.rows.row() < row {
            vectorcraft_doc::cancel::check().ok()?;
            self.skip()?;
        }
        Some(())
    }

    /// Pass over the next row. `None` when it can't be read.
    fn skip(&mut self) -> Option<()> {
        self.count();
        self.rows.skip_row().ok()
    }

    /// The samples of the next row. `None` when it can't be read.
    fn read(&mut self) -> Option<&[u8]> {
        self.count();
        self.rows.read_row().ok()
    }

    fn count(&self) {
        #[cfg(test)]
        ROWS_READ.with(|n| n.set(n.get() + 1));
    }
}

impl Drop for SeekRows<'_> {
    fn drop(&mut self) {
        if self.keep {
            crate::images::store().keep_restarts(self.file, self.rows.restarts().clone());
        }
    }
}

/// The places known in each of `files` now ([`crate::images::ImageStore::restarts`]). Another thread can drop them from
/// the store before the files are read.
pub(crate) fn stack_places(files: &[StackFile]) -> Vec<PngRestarts> {
    let mut store = crate::images::store();
    files.iter().map(|file| store.use_restarts(&file.bytes)).collect()
}

/// The pixels that [`decode_stack_tiles`] reads or passes over for `tiles` of files with the places `known`, images of
/// `size` pixels: in each file those from the last place known above the tiles to their end.
pub(crate) fn stack_pixels_read(known: &[PngRestarts], size: (u32, u32), mip: u8, tiles: &[(u32, u32)]) -> Option<u64> {
    let spans = tiles.iter().map(|tile| TileSpan::of(*tile, mip, size)).collect::<Option<Vec<_>>>()?;
    let first = spans.iter().map(|span| span.rows.start).min()?;
    let last = spans.iter().map(|span| span.rows.end).max()?;
    let from = |places: &PngRestarts| places.rows().take_while(|place| *place <= first).last().unwrap_or(0);
    let rows: u64 = known.iter().map(|places| u64::from(last - from(places))).sum();
    Some(u64::from(size.0) * rows)
}

/// The rows of an image that is [`drawn_in_tiles`], read one at a time.
struct FileRows<'a> {
    rows: SeekRows<'a>,
    /// Makes the pixels of one row.
    row: Shrink,
}

impl<'a> FileRows<'a> {
    /// The bytes that reading the rows takes, as `r` says and with `recolor`.
    fn bytes(r: &Reduction, recolor: &[Arc<ColorMap>]) -> u64 {
        let per_pixel = Shrink::ACCUMULATOR_BYTES + std::mem::size_of::<vello_cpu::color::PremulRgba8>();
        r.scratch.saturating_add(u64::from(r.size.0) * per_pixel as u64 + recolor_bytes(recolor))
    }

    /// Start to read `file` as `r` says for its rows from `first` on ([`SeekRows::open`]).
    fn open(file: &'a Arc<Vec<u8>>, r: &Reduction, recolor: &[Arc<ColorMap>], known: &PngRestarts, (first, keep): (u32, bool)) -> Option<Self> {
        use craft_image_codecs::PngDecodeRows;
        let dec = PngDecodeRows::new_bounded_streaming(file.as_slice(), &r.row_limits(allowance_for(file))).ok().filter(PngDecodeRows::streamable)?;
        let mut row = Shrink::new((r.size.0, 1), (r.size.0, 1));
        row.source = row_profile(&dec, r);
        row.recolor = recolor.to_vec();
        Some(Self { rows: SeekRows::open(file, &dec, known, (first, keep))?, row })
    }

    /// Read the next row and give its pixels, or none when they aren't `wanted`. `None` when it can't be
    /// read.
    fn read(&mut self, wanted: bool) -> Option<&[vello_cpu::color::PremulRgba8]> {
        self.row.out.clear();
        self.row.at = (0, 0);
        if !wanted {
            self.rows.skip()?;
            return Some(&self.row.out);
        }
        let hdr = self.rows.rows.header();
        self.row.png_row(hdr.layout, hdr.sample, self.rows.read()?).ok()?;
        if self.row.at.1 != 1 {
            return None;
        }
        self.row.flush();
        Some(&self.row.out)
    }

    /// The pixels of the row read last.
    fn pixels(&self) -> &[vello_cpu::color::PremulRgba8] {
        &self.row.out
    }
}

/// An image of a stack as [`decode_stack_tiles`] reads it.
pub(crate) struct StackFile {
    /// The encoded image.
    pub bytes: Arc<Vec<u8>>,
    /// Recolors its pixels before they are colorized.
    pub recolor: Vec<Arc<ColorMap>>,
}

/// The tiles (column, row) `tiles` of [`TILE`](crate::images::TILE) pixels a side of `files`, a stack's
/// images from the bottom up, each colorized with its entry of `tints` and halved `mip` times as
/// [`crate::images::stacked`] does it: for each tile, the pixels of each image. All the files are read
/// together, a row at a time, from the first tile, each from the last place above it that is `known`
/// ([`stack_places`]), to the end of the last tile. `None` when one of them isn't
/// [`drawn_in_tiles`], when they aren't all one size or there isn't a tint for each, when a row can't be
/// read, when there is no room for the tiles, or after a cancel.
pub(crate) fn decode_stack_tiles(
    files: &[StackFile],
    known: &[PngRestarts],
    tints: &[crate::images::Tint],
    mip: u8,
    tiles: &[(u32, u32)],
) -> Option<Vec<Vec<vello_cpu::Pixmap>>> {
    let StackReading { read, spans, keep } = stack_reading(files, mip, tiles).filter(|_| tints.len() == files.len())?;
    let first = spans.iter().map(|span| span.rows.start).min()?;
    if known.len() != files.len() {
        return None;
    }
    let mut rows: Vec<FileRows> = (files.iter().zip(&read).zip(known))
        .map(|((file, r), known)| FileRows::open(&file.bytes, r, &file.recolor, known, (first, keep)))
        .collect::<Option<_>>()?;
    count_decode();
    let mut sums: Vec<_> = spans.iter().map(|span| crate::images::StackSums::new(tints, mip, span.source())).collect();
    for file in &mut rows {
        file.rows.skip_to(first)?;
    }
    for y in first..spans.iter().map(|span| span.rows.end).max()? {
        vectorcraft_doc::cancel::check().ok()?;
        let wanted = spans.iter().any(|span| span.rows.contains(&y));
        for file in &mut rows {
            file.read(wanted)?;
        }
        for (span, sums) in spans.iter().zip(&mut sums).filter(|(span, _)| span.rows.contains(&y)) {
            let across = span.columns.start as usize..span.columns.end as usize;
            sums.add_row(|at| rows.get(at).and_then(|file| file.pixels().get(across.clone())).unwrap_or_default());
        }
    }
    sums.into_iter().map(crate::images::StackSums::finish).collect()
}

/// Whether [`decode_stack_tiles`] has room to read `tiles` of `files`, images of one size that are each
/// [`drawn_in_tiles`].
pub(crate) fn stack_tiles_fit(files: &[StackFile], mip: u8, tiles: &[(u32, u32)]) -> bool {
    stack_reading(files, mip, tiles).is_some()
}

/// How [`decode_stack_tiles`] reads its files.
struct StackReading {
    /// How it reads each file.
    read: Vec<Reduction>,
    /// The part of the files under each tile.
    spans: Vec<TileSpan>,
    /// Whether there is room to keep the places in the files that the read passes ([`SeekRows`]).
    keep: bool,
}

/// How [`decode_stack_tiles`] reads `tiles` of `files`. `None` when it can't or there is no room.
fn stack_reading(files: &[StackFile], mip: u8, tiles: &[(u32, u32)]) -> Option<StackReading> {
    if mip > 16 {
        return None;
    }
    let read: Vec<Reduction> = files.iter().map(|file| tiled(&file.bytes)).collect::<Option<_>>()?;
    let size = read.first()?.size;
    if read.iter().any(|r| r.size != size) {
        return None;
    }
    let mut room = read.iter().zip(files).fold(0u64, |sum, (r, file)| sum.saturating_add(FileRows::bytes(r, &file.recolor)));
    let spans = tiles.iter().map(|tile| TileSpan::of(*tile, mip, size)).collect::<Option<Vec<_>>>()?;
    for span in &spans {
        room = room.saturating_add(crate::images::StackSums::bytes(files.len() as u64, mip, span.source()));
    }
    let left = decode_room().checked_sub(room)?;
    Some(StackReading { read, spans, keep: SeekRows::PLACES.saturating_mul(files.len() as u64) <= left })
}

/// The part of an image that a tile of it shows.
struct TileSpan {
    columns: std::ops::Range<u32>,
    rows: std::ops::Range<u32>,
}

impl TileSpan {
    /// Tile (`col`, `row`) of an image of `size` pixels halved `mip` times. `None` past the image.
    fn of((col, row): (u32, u32), mip: u8, size: (u32, u32)) -> Option<Self> {
        let span = crate::images::TILE.checked_mul(1u32.checked_shl(mip.into())?)?;
        let along = |at: u32, n: u32| {
            let from = at.checked_mul(span).filter(|from| *from < n)?;
            Some(from..from.saturating_add(span).min(n))
        };
        Some(Self { columns: along(col, size.0)?, rows: along(row, size.1)? })
    }

    /// The size of the part in the image's pixels.
    fn source(&self) -> (u32, u32) {
        (self.columns.end - self.columns.start, self.rows.end - self.rows.start)
    }
}

/// Count a read of an image's file ([`image_decodes`]).
fn count_decode() {
    #[cfg(test)]
    DECODE_ATTEMPTS.with(|n| n.set(n.get() + 1));
    DECODES.with(|n| n.set(n.get() + 1));
}

/// The colors that [`recolored`] keeps the results of at once.
const RECOLORED_COLORS: usize = 1 << 14;

/// The bytes of the results kept while pixels are recolored, none without `recolor`.
fn recolor_bytes(recolor: &[Arc<ColorMap>]) -> u64 {
    if recolor.is_empty() { 0 } else { 256 << 10 }
}

/// Applies a color adjustment to 8-bit premultiplied channels.
pub(crate) fn adjust_pixel(map: &ColorMap, rgb: [u8; 3], alpha: u8) -> [u8; 3] {
    match alpha {
        0 => rgb,
        255 => map.apply_rgb8(rgb),
        _ => {
            let a = u32::from(alpha);
            let straight = rgb.map(|v| ((u32::from(v) * 255 + a / 2) / a).min(255) as u8);
            map.apply_rgb8(straight).map(|v| ((u32::from(v) * a + 127) / 255) as u8)
        }
    }
}

/// Premultiplies the pixel, applies the color adjustments in order, and caches the result.
fn recolored(maps: &[Arc<ColorMap>], kept: &mut HashMap<[u8; 4], [u8; 3]>, p: [u8; 4]) -> [u8; 4] {
    let [r, g, b, a] = if p[3] == 255 { p } else { premultiply(p) };
    if a == 0 || maps.is_empty() {
        return [r, g, b, a];
    }
    if kept.len() >= RECOLORED_COLORS {
        kept.clear();
    }
    let [r, g, b] = *kept.entry([r, g, b, a]).or_insert_with(|| maps.iter().fold([r, g, b], |rgb, map| adjust_pixel(map, rgb, a)));
    [r, g, b, a]
}

/// How the tiles of an image that is [`drawn_in_tiles`] are read.
fn tiled(bytes: &[u8]) -> Option<Reduction> {
    let r = file_reading(bytes).filter(|r| r.rows && r.to != r.size)?;
    vectorcraft_doc::reads_in_parts(bytes, u64::from(r.size.0) * u64::from(r.size.1)).then_some(r)
}

/// How the image `bytes` is read at [`reduced_size`]: as [`reduction`] says, or [`ink_reduction`].
fn file_reading(bytes: &[u8]) -> Option<Reduction> {
    reduction(bytes, allowance_for(bytes)).or_else(|| ink_reduction(bytes))
}

/// How [`decode_pixmap_or_why`] reads an image past the decode allowance ([`reduced_size`]), or
/// [`decode_inks`] a CMYK TIFF.
struct Reduction {
    /// The image's size in pixels.
    size: (u32, u32),
    /// The size it is decoded at.
    to: (u32, u32),
    /// Read a row at a time (a PNG that isn't interlaced, or [`Self::inks`]) rather than decoded whole
    /// first.
    rows: bool,
    /// The rows are the inks of a CMYK TIFF ([`each_ink_row`]).
    inks: bool,
    /// The bytes reading the image takes besides the result: the PNG reader's row buffers and what
    /// converting its rows from the file's ICC profile takes ([`vectorcraft_doc::source_icc::row_scratch`]),
    /// or the image decoded whole and a band of its rows as RGBA, or the TIFF row reader and the
    /// reduction's row accumulators.
    scratch: u64,
    /// Rows read one at a time are converted from the file's ICC profile; false when converting
    /// them would take the reading past the allowance, and the rows are drawn as they are.
    convert: bool,
    /// The image is decoded whole though its samples take more than the allowance: the free memory has
    /// to hold them.
    past: bool,
}

impl Reduction {
    /// The limits for reading the image's rows, of a file that may take `allowance` bytes.
    fn row_limits(&self, allowance: u64) -> craft_image_codecs::Limits {
        png_part_limits(allowance, u64::from(self.size.0) * u64::from(self.size.1))
    }

    /// The bytes of the result and of reading it.
    fn bytes(&self) -> u64 {
        (u64::from(self.to.0) * u64::from(self.to.1) * 4).saturating_add(self.scratch)
    }

    /// Whether the result, `more` bytes and what reading the image takes fit beside the images paints
    /// hold, and with [`Self::past`] in the free memory.
    fn fits(&self, more: u64) -> bool {
        let made = u64::from(self.to.0) * u64::from(self.to.1) * 4 + more;
        let read = made.saturating_add(self.scratch);
        if !self.past {
            return fits_beside_pinned(read);
        }
        if !fits_beside_pinned(made) {
            return false;
        }
        vectorcraft_doc::source::need_memory(read).inspect_err(|_| crate::images::RasterRoom::note_memory_refused(read)).is_ok()
    }
}

/// [`reduced_size`]'s reading of `bytes` within `allowance`.
fn reduction(bytes: &[u8], allowance: u64) -> Option<Reduction> {
    use craft_image_codecs::Format as F;
    let format = drawn_format(bytes).filter(|f| matches!(f, F::Png | F::Jpeg | F::Gif | F::WebP))?;
    let (w, h, per_pixel) = vectorcraft_doc::decode::decoded_layout(bytes, format)?;
    let pixels = u64::from(w) * u64::from(h);
    let total_bytes = pixels.saturating_mul(per_pixel);
    if pixels == 0 || (pixels.saturating_mul(4) <= allowance && total_bytes <= allowance) {
        return None;
    }
    if total_bytes > allowance && format == F::Jpeg && vectorcraft_doc::cmyk::jpeg_components(bytes) == Some(4) {
        return None;
    }
    // An image of more pixels than the allowance has bytes (four times what it holds as RGBA) is
    // read only from a file that is long enough for them.
    let parts = vectorcraft_doc::reads_in_parts(bytes, pixels);
    if pixels > allowance && !parts {
        return None;
    }
    let to = fitted_dims(w, h, allowance)?;
    // A PNG that isn't interlaced or animated (and upright in pre-pixel EXIF) is read a row at a time when the reader's buffers fit the allowance.
    // Converting the rows from the file's ICC profile is counted when it fits beside the reader's
    // buffers; otherwise the rows are drawn as they are.
    let mut convert = true;
    let row_scratch = if format == F::Png {
        let streamed = craft_image_codecs::PngDecodeRows::new_bounded_streaming(bytes, &png_part_limits(allowance, pixels))
            .ok()
            .filter(|dec| dec.streamable())
            .and_then(|dec| {
                use craft_image_codecs::ChannelLayout as L;
                let color = matches!(dec.header().layout, L::Rgb | L::Rgba);
                let conversion = vectorcraft_doc::source_icc::row_scratch(dec.icc_profile(), color, w);
                let raw = png_row_scratch(&dec.header())?;
                convert = raw.saturating_add(conversion) <= allowance;
                Some(if convert { raw.saturating_add(conversion) } else { raw })
            });
        streamed.or_else(|| png_row_scratch_from_header(bytes, w, h, total_bytes)).filter(|&s| s <= allowance)
    } else {
        None
    };
    let rows = row_scratch.is_some();
    let scratch = row_scratch.unwrap_or_else(|| {
        let band = u64::from(BAND) * u64::from(w) * (per_pixel + 4);
        if total_bytes <= allowance {
            return total_bytes.saturating_add(band);
        }
        // Count the decoder's copies, JPEG coefficients and animation buffers.
        let held = vectorcraft_doc::decode::drawn_layout(bytes, format).map_or(0, |l| pixels.saturating_mul(l.held));
        let decoder = match format {
            F::Jpeg => craft_image_codecs::jpeg_worst_case_coefficients(bytes),
            F::Gif => pixels.saturating_mul(4),
            F::WebP => webp_animation_bytes(bytes, pixels),
            _ => 0,
        };
        total_bytes.max(held).saturating_add(band).saturating_add(decoder)
    });
    let past = !rows && total_bytes > allowance;
    let read = !past || (parts && vectorcraft_doc::source::free_memory().is_some());
    read.then_some(Reduction { size: (w, h), to, rows, inks: false, scratch, convert, past })
}

/// How the inks of CMYK TIFF `bytes` are read in parts ([`InkRows`]): when they and the pixels shown from
/// them take more than the allowance together, when a side is too long for a pixmap, or when they aren't
/// read whole. `None` for other images, and for one that isn't read that way.
fn ink_reduction(bytes: &[u8]) -> Option<Reduction> {
    if drawn_format(bytes) != Some(craft_image_codecs::Format::Tiff) {
        return None;
    }
    let (size, past) = vectorcraft_doc::cmyk::tiff_inks_past(bytes, 8, allowance())?;
    if !past && size.0.max(size.1) <= u32::from(u16::MAX) {
        return None;
    }
    let rows = InkRows::open(bytes).filter(|rows| rows.size() == size)?;
    // The reduced copy's budget is split between the inks and the pixels they show.
    let budget = vectorcraft_doc::raster_allowance(bytes).saturating_sub(rows.held()).min(allowance_for(bytes));
    let to = fitted_dims(size.0, size.1, budget / 2)?;
    let scratch = rows.held().saturating_add(u64::from(to.0) * Shrink::ACCUMULATOR_BYTES as u64);
    Some(Reduction { size, to, rows: true, inks: true, scratch, convert: false, past: false })
}

/// Gives `row` the requested columns of each row that `wanted` names, as inks and as pixels through
/// `lut` (empty without it). Reading stops at `end` or when `row` breaks. A cancel returns
/// [`Undecoded::NoRoom`].
fn each_ink_row(
    bytes: &[u8],
    end: u32,
    columns: std::ops::Range<usize>,
    lut: Option<&InkLut>,
    wanted: impl Fn(u32) -> bool,
    mut row: impl FnMut(u32, &[[u8; 4]], &[[u8; 4]]) -> Result<ControlFlow<()>, Undecoded>,
) -> Result<(), Undecoded> {
    vectorcraft_doc::cancel::check().map_err(|_| Undecoded::NoRoom)?;
    let rows = InkRows::open(bytes).ok_or(Undecoded::Unreadable)?;
    let (width, height) = (rows.size().0 as usize, rows.size().1);
    if columns.is_empty() || columns.end > width {
        return Err(Undecoded::Unreadable);
    }
    let mut shown = Vec::new();
    if lut.is_some() {
        let pixels = rows.pixels_at_once() / width as u64 * columns.len() as u64;
        let pixels = usize::try_from(pixels).map_err(|_| Undecoded::NoRoom)?;
        shown.try_reserve_exact(pixels).map_err(|_| Undecoded::NoRoom)?;
    }
    let mut result = Ok(());
    let read = rows.read(|top, inks| {
        let mut put = || {
            vectorcraft_doc::cancel::check().map_err(|_| Undecoded::NoRoom)?;
            let parts = (top..end).zip(inks.chunks_exact(width)).filter(|(y, _)| wanted(*y));
            give_ink_rows(parts, &columns, lut, &mut shown, &mut row)
        };
        match put() {
            Err(error) => {
                result = Err(error);
                ControlFlow::Break(())
            }
            Ok(flow) => {
                let after = top + (inks.len() / width) as u32;
                if after >= end && end < height { ControlFlow::Break(()) } else { flow }
            }
        }
    });
    result?;
    vectorcraft_doc::cancel::check().map_err(|_| Undecoded::NoRoom)?;
    read.ok_or(Undecoded::Unreadable)?.map_err(|_| Undecoded::NoRoom)
}

/// Converts the requested columns in one batch and passes the raw and shown rows to `row`.
fn give_ink_rows<'a>(
    parts: impl Iterator<Item = (u32, &'a [[u8; 4]])> + Clone,
    columns: &std::ops::Range<usize>,
    lut: Option<&InkLut>,
    shown: &mut Vec<[u8; 4]>,
    mut row: impl FnMut(u32, &[[u8; 4]], &[[u8; 4]]) -> Result<ControlFlow<()>, Undecoded>,
) -> Result<ControlFlow<()>, Undecoded> {
    let parts = parts.map(|(y, raw)| raw.get(columns.clone()).map(|part| (y, part)).ok_or(Undecoded::Unreadable));
    if let Some(lut) = lut {
        shown.clear();
        for part in parts.clone() {
            shown.extend_from_slice(part?.1);
        }
        crate::ink::show_inks(shown, lut);
    }
    let mut pixels = shown.chunks_exact(columns.len());
    for part in parts {
        let (y, stored) = part?;
        let displayed = if lut.is_some() { pixels.next().ok_or(Undecoded::Unreadable)? } else { &[] };
        if row(y, stored, displayed)?.is_break() {
            return Ok(ControlFlow::Break(()));
        }
    }
    Ok(ControlFlow::Continue(()))
}

/// An animated WebP holds an RGBA canvas and a first frame no larger than the canvas.
fn webp_animation_bytes(bytes: &[u8], pixels: u64) -> u64 {
    let animated = bytes.get(12..16) == Some(b"VP8X") && bytes.get(20).is_some_and(|flags| flags & 2 != 0);
    if animated { pixels.saturating_mul(8) } else { 0 }
}

/// Streaming retains rows, not the declared full image. Preserve the renderer's source-pixel
/// allowance even when RGBA16's declared samples exceed the shared whole-image default budget.
/// Row scratch and the reduced pixmap are admitted separately before decoding starts.
fn png_streaming_limits(source_pixels: u64) -> craft_image_codecs::Limits {
    craft_image_codecs::Limits { max_width: u32::MAX, max_height: u32::MAX, max_pixels: source_pixels, max_alloc: source_pixels.saturating_mul(8) }
}

/// [`png_streaming_limits`] of `allowance` for a PNG of `pixels` pixels, which may be more: its rows and
/// its metadata keep the limits of an image of `allowance` pixels.
fn png_part_limits(allowance: u64, pixels: u64) -> craft_image_codecs::Limits {
    craft_image_codecs::Limits { max_pixels: allowance.max(pixels), ..png_streaming_limits(allowance) }
}

/// How many rows of an image decoded whole [`reduced_pixmap`] converts to RGBA at a time.
const BAND: u32 = 16;

/// The bytes of rows already read that png 0.18's reader keeps in its stream buffer, at least,
/// before it moves the rest of the buffer back to the start.
const PNG_KEPT_ROWS: u64 = 128 << 10;

/// The deflate window png 0.18's reader keeps after the rows it has unfiltered, and the step its
/// stream buffer grows by.
const PNG_WINDOW_AND_STEP: u64 = (32 << 10) + (8 << 10);

/// The most memory `craft-image-codecs`'s PNG row decoder takes in its buffers to read its image
/// a row at a time: the stream buffer holds the rows already read up to [`PNG_KEPT_ROWS`] or four
/// rows, whichever is more, the previous and current rows, and [`PNG_WINDOW_AND_STEP`]. The buffer
/// grows by doubling its reservation, and while it grows its old reservation and the new one, up
/// to twice the size it holds, are both allocated: three times that size at most. A copy of a
/// stored row and the row given out come on top. `None` when a row given out doesn't fit memory.
fn png_row_scratch(hdr: &craft_image_codecs::PngHeader) -> Option<u64> {
    let out = u64::from(hdr.width).checked_mul(hdr.layout.channels() as u64)?.checked_mul(hdr.sample.bytes() as u64)?;
    png_row_scratch_for_row(out)
}

/// The row decoder rejects a truncated PNG's tiny IDAT before it can report its header. For a
/// size estimate, the image decoder still gives us the declared output bytes; use those only when
/// the PNG header says it is a static, non-interlaced image, the format the renderer can stream.
fn png_row_scratch_from_header(bytes: &[u8], width: u32, height: u32, total_bytes: u64) -> Option<u64> {
    const SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if bytes.get(..8)? != SIG || height == 0 || !total_bytes.is_multiple_of(u64::from(height)) {
        return None;
    }
    let mut at = 8usize;
    let mut header = false;
    loop {
        let len = u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?) as usize;
        let kind = bytes.get(at + 4..at + 8)?;
        let data_at = at.checked_add(8)?;
        let end = data_at.checked_add(len)?;
        let data = bytes.get(data_at..end)?;
        match kind {
            b"IHDR" if len == 13 && !header => {
                header = true;
                if at != 8
                    || u32::from_be_bytes(data[..4].try_into().ok()?) != width
                    || u32::from_be_bytes(data[4..8].try_into().ok()?) != height
                    || data[12] != 0
                {
                    return None;
                }
            }
            b"acTL" | b"eXIf" => return None,
            b"IDAT" if header => {
                let row = total_bytes / u64::from(height);
                return row.checked_add(1).and_then(png_row_scratch_for_row);
            }
            _ => {}
        }
        at = end.checked_add(4)?; // CRC
    }
}

fn png_row_scratch_for_row(out: u64) -> Option<u64> {
    // A filter byte and the row's samples.
    let stored = 1u64.checked_add(out)?;
    let kept = (stored * 4).next_multiple_of(64).max(PNG_KEPT_ROWS);
    let stream = kept + stored * 2 + PNG_WINDOW_AND_STEP;
    Some(stream * 3 + stored + out)
}

/// The largest size of at most `w`×`h` pixels, keeping their proportions, whose pixels take at most
/// `allowance` bytes as RGBA, with sides of at most `u16::MAX` pixels.
fn fitted_dims(w: u32, h: u32, allowance: u64) -> Option<(u32, u32)> {
    let pixels = u64::from(w) * u64::from(h);
    let s = ((allowance / 4) as f64 / pixels as f64).sqrt().min(u16::MAX as f64 / w.max(h) as f64).min(1.0);
    let side = |n: u32| ((n as f64 * s).floor() as u32).clamp(1, u16::MAX as u32);
    let (mut nw, mut nh) = (side(w), side(h));
    // Rounding can leave the product a pixel over: take a pixel off the longer side.
    while u64::from(nw) * u64::from(nh) * 4 > allowance && (nw > 1 || nh > 1) {
        if nw >= nh { nw -= 1 } else { nh -= 1 }
    }
    (u64::from(nw) * u64::from(nh) * 4 <= allowance).then_some((nw, nh))
}

/// `bytes` decoded at the size [`reduction`] gives. Each pixel of the result is the mean of the
/// image's pixels it covers. [`Undecoded::Unreadable`] when they can't be read, and
/// [`Undecoded::NoRoom`] when there is no room for the result and what reading takes
/// ([`Reduction::fits`]).
fn reduced_pixmap(bytes: &[u8], r: &Reduction) -> Result<vello_cpu::Pixmap, Undecoded> {
    if !r.fits(0) {
        return Err(Undecoded::NoRoom);
    }
    shrunk(bytes, r).ok_or(Undecoded::Unreadable)
}

/// `bytes` read and shrunk as [`reduced_pixmap`] says.
fn shrunk(bytes: &[u8], r: &Reduction) -> Option<vello_cpu::Pixmap> {
    shrunk_with_png_limits(bytes, r, &r.row_limits(allowance_for(bytes)))
}

fn shrunk_with_png_limits(bytes: &[u8], r: &Reduction, png_limits: &craft_image_codecs::Limits) -> Option<vello_cpu::Pixmap> {
    shrunk_tinted(bytes, r, png_limits, None)
}

fn shrunk_tinted(
    bytes: &[u8],
    r: &Reduction,
    png_limits: &craft_image_codecs::Limits,
    tint: Option<&crate::images::Tint>,
) -> Option<vello_cpu::Pixmap> {
    let mut shrink = Shrink::new(r.size, r.to);
    shrink.tint = tint.cloned();
    shrink.table = tint.and_then(|t| t.table()).map(Box::new);
    if r.rows {
        use craft_image_codecs::{CodecError, PngDecodeRows};
        let mut dec = PngDecodeRows::new_bounded_streaming(bytes, png_limits).ok()?;
        if !dec.streamable() {
            return None;
        }
        let hdr = dec.header();
        shrink.source = row_profile(&dec, r);
        // Yield after each row and stop once all pixels have arrived. The pinned decoder's
        // first tail batch only locates a text chunk; later batches inflate/retain its value.
        // Never run those batches: the renderer needs pixels, not ancillary text. Its underlying
        // PNG reader also ignores text chunks before IDAT, so neither location retains text.
        for _ in 0..hdr.height {
            let _extras = dec.step_stream::<CodecError>(1, &mut || false, &mut |_y, row| shrink.png_row(hdr.layout, hdr.sample, row)).ok()?;
        }
    } else {
        // The samples of an image past the allowance take less than the scratch counted for them.
        let allowance = allowance_for(bytes).max(if r.past { r.scratch } else { 0 });
        let img = decode_as(drawn_format(bytes)?, bytes, allowance).ok()?;
        let (w, h) = (img.width(), img.height());
        for y in (0..h).step_by(BAND as usize) {
            let band = img.crop_imm(0, y, w, BAND.min(h - y)).to_rgba8();
            band.as_raw().as_chunks::<4>().0.chunks_exact(w as usize).for_each(|row| shrink.row(row.iter().copied()));
        }
    }
    shrink.finish()
}

/// CMYK TIFF `bytes` read and shrunk as `r` says ([`ink_reduction`]): the pixels its inks show through
/// `lut`, colorized with `tint`, or without `lut` the inks themselves ([`InkTile::inks`]).
fn shrunk_inks(bytes: &[u8], r: &Reduction, lut: Option<&InkLut>, tint: Option<&crate::images::Tint>) -> Result<vello_cpu::Pixmap, Undecoded> {
    let mut shrink = Shrink::new(r.size, r.to);
    shrink.inks = lut.is_none();
    shrink.tint = tint.cloned();
    shrink.table = tint.and_then(|t| t.table()).map(Box::new);
    each_ink_row(
        bytes,
        r.size.1,
        0..r.size.0 as usize,
        lut,
        |_| true,
        |_, inks, shown| {
            shrink.row(if lut.is_some() { shown } else { inks }.iter().copied());
            Ok(ControlFlow::Continue(()))
        },
    )?;
    shrink.finish().ok_or(Undecoded::Unreadable)
}

/// The pixels that the inks of CMYK TIFF `bytes` show through `lut`, at [`reduced_size`], when they are
/// read in parts ([`InkRows`]); without `lut` the inks themselves ([`InkTile::inks`]). `None` for other
/// images. A failure is counted in [`decode_failures`].
pub(crate) fn decode_inks(bytes: &[u8], lut: Option<&InkLut>) -> Option<Result<vello_cpu::Pixmap, Undecoded>> {
    let r = ink_reduction(bytes)?;
    if !r.fits(0) {
        return Some(counted(Err(Undecoded::NoRoom)));
    }
    count_decode();
    Some(counted(shrunk_inks(bytes, &r, lut, None)))
}

/// The ICC profile that the rows of the PNG `dec`, read as `r` says, are converted from
/// ([`Shrink::source`]).
fn row_profile(dec: &craft_image_codecs::PngDecodeRows<&[u8]>, r: &Reduction) -> Option<(Arc<vectorcraft_color::cms::IccProfile>, bool)> {
    use craft_image_codecs::ChannelLayout as L;
    let gray = matches!(dec.header().layout, L::Gray | L::GrayA);
    vectorcraft_doc::source_icc::source_profile(dec.icc_profile().filter(|_| r.convert), !gray).map(|p| (Arc::new(p), gray))
}

/// One tile of an image while its rows are read ([`decode_tiles`]).
struct TileRead {
    /// Its byte range in a source row, or its pixel range in a cropped CMYK row.
    part: std::ops::Range<usize>,
    /// Its rows of the image.
    rows: std::ops::Range<u32>,
    shrink: Shrink,
}

impl TileRead {
    /// The tile once all its rows were given.
    fn finish(self) -> Option<vello_cpu::Pixmap> {
        self.shrink.finish_cut(self.rows.len() as u32)
    }
}

/// Give row `y` of an image, the samples `row` of `layout`, to the tiles in `reads` that hold it. All of
/// them convert their part in `converting`, as [`Reduction::scratch`] counts the buffers for one row.
fn read_row(
    reads: &mut [TileRead],
    converting: &mut Converting,
    layout: (craft_image_codecs::ChannelLayout, craft_image_codecs::SampleType),
    y: u32,
    row: &[u8],
) -> Result<(), craft_image_codecs::CodecError> {
    for tile in reads.iter_mut().filter(|tile| tile.rows.contains(&y)) {
        let part = row.get(tile.part.clone()).ok_or_else(|| craft_image_codecs::CodecError::InvalidImage("a row is too short".into()))?;
        std::mem::swap(&mut tile.shrink.converting, converting);
        let read = tile.shrink.png_row(layout.0, layout.1, part);
        std::mem::swap(&mut tile.shrink.converting, converting);
        read?;
    }
    Ok(())
}

/// The tiles `tiles` (how many times the image is halved, and the tile's column and row) of
/// [`TILE`](crate::images::TILE) pixels a side of the image `file`, in that order, for images other than
/// CMYK TIFFs ([`decode_ink_tiles`]): each pixel is the mean of the block of the image's pixels it covers,
/// recolored by `recolor` and colorized with `tint` before that. The rows are read from the last place
/// known above the first tile ([`SeekRows`]) to the end of the last tile, and only one is held at a time.
/// `None` when the image isn't one that is [`drawn_in_tiles`], when a row can't be read, when there is no
/// room for the tiles, or after a cancel.
pub(crate) fn decode_tiles(
    file: &Arc<Vec<u8>>,
    tiles: &[(u8, (u32, u32))],
    recolor: &[Arc<ColorMap>],
    tint: Option<&crate::images::Tint>,
) -> Option<Vec<vello_cpu::Pixmap>> {
    use craft_image_codecs::PngDecodeRows;
    let r = tiled(file).filter(|r| !r.inks)?;
    let dec = PngDecodeRows::new_bounded_streaming(file.as_slice(), &r.row_limits(allowance_for(file))).ok().filter(PngDecodeRows::streamable)?;
    let hdr = dec.header();
    let mut room = r.scratch.saturating_add(recolor_bytes(recolor));
    let mut reads = tile_reads(&r, tiles, (recolor, tint), hdr.layout.channels() * hdr.sample.bytes(), &mut room)?;
    let source = row_profile(&dec, &r);
    for tile in &mut reads {
        tile.shrink.source = source.clone();
    }
    count_decode();
    let mut converting = Converting::default();
    let first = reads.iter().map(|tile| tile.rows.start).min()?;
    let known = crate::images::store().use_restarts(file);
    let mut rows = SeekRows::open(file, &dec, &known, (first, room.saturating_add(SeekRows::PLACES) <= decode_room()))?;
    rows.skip_to(first)?;
    for y in first..reads.iter().map(|tile| tile.rows.end).max()? {
        vectorcraft_doc::cancel::check().ok()?;
        if reads.iter().any(|tile| tile.rows.contains(&y)) {
            read_row(&mut reads, &mut converting, (hdr.layout, hdr.sample), y, rows.read()?).ok()?;
        } else {
            rows.skip()?;
        }
    }
    reads.into_iter().map(TileRead::finish).collect()
}

/// A tile that [`decode_ink_tiles`] reads.
pub(crate) struct InkTile {
    /// The pixels its inks show.
    pub shown: vello_cpu::Pixmap,
    /// Its inks: C, M, Y and K in place of red, green, blue and alpha.
    pub inks: Option<vello_cpu::Pixmap>,
}

/// [`decode_tiles`] of CMYK TIFF `bytes`, whose inks show through `lut`, with the inks of each tile too
/// when they are kept (`keep_inks`): the mean of those that each pixel covers. The file is read once, a
/// group of strips or rows of tiles at a time ([`InkRows`]), to its end unless it was `already_read_to_end`.
pub(crate) fn decode_ink_tiles(
    bytes: &[u8],
    tiles: &[(u8, (u32, u32))],
    (recolor, tint): (&[Arc<ColorMap>], Option<&crate::images::Tint>),
    lut: &InkLut,
    keep_inks: bool,
    already_read_to_end: bool,
) -> Option<Vec<InkTile>> {
    let r = tiled(bytes).filter(|r| r.inks)?;
    let mut room = r.scratch.saturating_add(recolor_bytes(recolor));
    let mut reads = tile_reads(&r, tiles, (recolor, tint), 1, &mut room)?;
    let mut inks = if keep_inks { tile_reads(&r, tiles, (&[], None), 1, &mut room)? } else { Vec::new() };
    for tile in &mut inks {
        tile.shrink.inks = true;
    }
    count_decode();
    let end = if already_read_to_end { reads.iter().map(|tile| tile.rows.end).max()? } else { r.size.1 };
    let left = reads.iter().map(|tile| tile.part.start).min()?;
    let right = reads.iter().map(|tile| tile.part.end).max()?;
    for tile in reads.iter_mut().chain(&mut inks) {
        tile.part = (tile.part.start - left)..(tile.part.end - left);
    }
    let rows: Vec<_> = reads.iter().map(|tile| tile.rows.clone()).collect();
    let mut converting = Converting::default();
    let read = each_ink_row(
        bytes,
        end,
        left..right,
        Some(lut),
        |y| rows.iter().any(|rows| rows.contains(&y)),
        |y, stored, shown| {
            for (tile, row) in reads.iter_mut().map(|tile| (tile, shown)).chain(inks.iter_mut().map(|tile| (tile, stored))) {
                if tile.rows.contains(&y) {
                    let part = row.get(tile.part.clone()).ok_or(Undecoded::Unreadable)?;
                    std::mem::swap(&mut tile.shrink.converting, &mut converting);
                    tile.shrink.row(part.iter().copied());
                    std::mem::swap(&mut tile.shrink.converting, &mut converting);
                }
            }
            Ok(ControlFlow::Continue(()))
        },
    );
    read.ok()?;
    let mut inks = inks.into_iter().map(TileRead::finish);
    reads
        .into_iter()
        .map(|tile| {
            let inks = if keep_inks { Some(inks.next()??) } else { None };
            Some(InkTile { shown: tile.finish()?, inks })
        })
        .collect()
}

/// The parts of an image read as `r` says that `tiles` show, each recolored and colorized as given, from
/// rows of `per_pixel` units a pixel. Their memory is added to `room`. `None` past the image, or when
/// `room` is more than there is, without a note that an image didn't fit: the smaller copy is drawn then.
fn tile_reads(
    r: &Reduction,
    tiles: &[(u8, (u32, u32))],
    (recolor, tint): (&[Arc<ColorMap>], Option<&crate::images::Tint>),
    per_pixel: usize,
    room: &mut u64,
) -> Option<Vec<TileRead>> {
    let mut reads = Vec::with_capacity(tiles.len());
    for &(mip, tile) in tiles {
        let span = TileSpan::of(tile, mip, r.size)?;
        let side = 1u32.checked_shl(mip.into())?;
        let (tw, th) = (span.source().0.div_ceil(side), span.source().1.div_ceil(side));
        let table = tint.and_then(|t| t.table());
        let tile_bytes = u64::from(tw) * (u64::from(th) * 4 + Shrink::ACCUMULATOR_BYTES as u64);
        let table_bytes = table.as_ref().map_or(0, std::mem::size_of_val);
        *room = room.saturating_add(tile_bytes + table_bytes as u64);
        if *room > decode_room() {
            return None;
        }
        let mut shrink = Shrink::new((tw.checked_mul(side)?, th.checked_mul(side)?), (tw, th));
        shrink.tint = tint.cloned();
        shrink.table = table.map(Box::new);
        shrink.recolor = recolor.to_vec();
        let part = span.columns.start as usize * per_pixel..span.columns.end as usize * per_pixel;
        reads.push(TileRead { part, rows: span.rows, shrink });
    }
    Some(reads)
}

/// An image shrunk as its RGBA rows are given ([`Shrink::row`]): each pixel of the result is the
/// mean of the image's pixels it covers, premultiplied.
struct Shrink {
    tint: Option<crate::images::Tint>,
    /// The ICC profile the rows' colors are converted to sRGB from, and whether the rows are
    /// gray ([`vectorcraft_doc::source_icc::rgba_in_srgb`]); `None` for rows already in sRGB.
    source: Option<(Arc<vectorcraft_color::cms::IccProfile>, bool)>,
    /// Recolors the pixels, in sRGB, before the tint.
    recolor: Vec<Arc<ColorMap>>,
    /// The rows are ink amounts, C, M, Y and K, each averaged on its own.
    inks: bool,
    converting: Converting,
    table: Option<Box<[[f32; 3]; 256]>>,
    /// The image's size.
    size: (u32, u32),
    /// The result's size.
    to: (u32, u32),
    /// The sums of the result row being made, a pixel each: red, green and blue times alpha, and
    /// alpha.
    sums: Vec<[u64; 4]>,
    /// How many of the image's pixels each pixel of that row has.
    counts: Vec<u64>,
    /// The result row being made, and the next row of the image.
    at: (u32, u32),
    /// The finished rows.
    out: Vec<vello_cpu::color::PremulRgba8>,
}

/// The buffers that a row is converted from [`Shrink::source`] in, kept for the next row. The tiles of
/// an image use the same ones ([`read_row`]).
#[derive(Default)]
struct Converting {
    scratch: vectorcraft_doc::source_icc::Scratch,
    /// The row converted, and a 16-bit one.
    row: Vec<[u8; 4]>,
    row16: Vec<[u16; 4]>,
    /// Colors and what [`Shrink::recolor`] makes of them.
    recolored: HashMap<[u8; 4], [u8; 3]>,
}

impl Shrink {
    /// Bytes of sums and counts per pixel in the row being made.
    const ACCUMULATOR_BYTES: usize = std::mem::size_of::<[u64; 4]>() + std::mem::size_of::<u64>();

    fn new(size: (u32, u32), to: (u32, u32)) -> Self {
        let n = to.0 as usize;
        Self {
            tint: None,
            source: None,
            recolor: Vec::new(),
            inks: false,
            converting: Converting::default(),
            table: None,
            size,
            to,
            sums: vec![[0; 4]; n],
            counts: vec![0; n],
            at: (0, 0),
            out: Vec::with_capacity(n * to.1 as usize),
        }
    }

    /// Add the image's next row, the samples `row` a PNG's reader gives for `layout` and `sample`.
    fn png_row(
        &mut self,
        layout: craft_image_codecs::ChannelLayout,
        sample: craft_image_codecs::SampleType,
        row: &[u8],
    ) -> Result<(), craft_image_codecs::CodecError> {
        use craft_image_codecs::{ChannelLayout, CodecError, Format, SampleType};
        match (layout, sample) {
            (ChannelLayout::Gray, SampleType::U8) => self.row(row.iter().map(|&g| [g, g, g, 255])),
            (ChannelLayout::GrayA, SampleType::U8) => self.row(row.as_chunks::<2>().0.iter().map(|&[g, a]| [g, g, g, a])),
            (ChannelLayout::Rgb, SampleType::U8) => self.row(row.as_chunks::<3>().0.iter().map(|&[r, g, b]| [r, g, b, 255])),
            (ChannelLayout::Rgba, SampleType::U8) => self.row(row.as_chunks::<4>().0.iter().copied()),
            (ChannelLayout::Gray, SampleType::U16) => self.row16(row.as_chunks::<2>().0.iter().map(|&g| {
                let v = u16::from_ne_bytes(g);
                [v, v, v, u16::MAX]
            })),
            (ChannelLayout::GrayA, SampleType::U16) => self.row16(row.as_chunks::<4>().0.iter().map(|&[g0, g1, a0, a1]| {
                let g = u16::from_ne_bytes([g0, g1]);
                [g, g, g, u16::from_ne_bytes([a0, a1])]
            })),
            (ChannelLayout::Rgb, SampleType::U16) => self.row16(row.as_chunks::<6>().0.iter().map(|&[r0, r1, g0, g1, b0, b1]| {
                [u16::from_ne_bytes([r0, r1]), u16::from_ne_bytes([g0, g1]), u16::from_ne_bytes([b0, b1]), u16::MAX]
            })),
            (ChannelLayout::Rgba, SampleType::U16) => self.row16(row.as_chunks::<8>().0.iter().map(|&[r0, r1, g0, g1, b0, b1, a0, a1]| {
                [u16::from_ne_bytes([r0, r1]), u16::from_ne_bytes([g0, g1]), u16::from_ne_bytes([b0, b1]), u16::from_ne_bytes([a0, a1])]
            })),
            _ => return Err(CodecError::Unsupported { format: Format::Png, reason: "unsupported PNG channel layout".into() }),
        }
        Ok(())
    }

    /// Add the image's next row of RGBA pixels (pixels past its width are left out), its colors
    /// converted to sRGB first from [`Shrink::source`] when there is one.
    fn row(&mut self, rgba: impl IntoIterator<Item = [u8; 4]>) {
        let Some((profile, gray)) = &self.source else { return self.add(rgba) };
        let mut row = std::mem::take(&mut self.converting.row);
        row.clear();
        row.extend(rgba.into_iter().take(self.size.0 as usize));
        // A row the CMS can't convert is added as it is.
        let _converted = vectorcraft_doc::source_icc::rgba_in_srgb(&mut row, profile, *gray, &mut self.converting.scratch);
        self.add(row.iter().copied());
        self.converting.row = row;
    }

    /// [`Shrink::row`] of a row of 16-bit RGBA pixels, converted from [`Shrink::source`] at 16
    /// bits before each sample keeps its high byte.
    fn row16(&mut self, rgba: impl IntoIterator<Item = [u16; 4]>) {
        let high = |p: [u16; 4]| p.map(|v| (v >> 8) as u8);
        let Some((profile, gray)) = &self.source else { return self.add(rgba.into_iter().map(high)) };
        let mut row = std::mem::take(&mut self.converting.row16);
        row.clear();
        row.extend(rgba.into_iter().take(self.size.0 as usize));
        // A row the CMS can't convert is added as it is.
        let _converted = vectorcraft_doc::source_icc::rgba16_in_srgb(&mut row, profile, *gray, &mut self.converting.scratch);
        self.add(row.iter().copied().map(high));
        self.converting.row16 = row;
    }

    /// Add the image's next row of RGBA pixels as they are (pixels past its width are left out).
    fn add(&mut self, rgba: impl IntoIterator<Item = [u8; 4]>) {
        if self.at.1 >= self.size.1 {
            return;
        }
        let ty = (u64::from(self.at.1) * u64::from(self.to.1) / u64::from(self.size.1)) as u32;
        if ty != self.at.0 {
            self.flush();
            self.at.0 = ty;
        }
        let (w, tw) = (u64::from(self.size.0), u64::from(self.to.0));
        for (x, p) in (0..w).zip(rgba) {
            // `tx` is the result column that the image's column `x` falls in.
            let tx = (x * tw / w) as usize;
            let pixel = (!self.recolor.is_empty() || self.tint.is_some()).then(|| recolored(&self.recolor, &mut self.converting.recolored, p));
            let rgba = match (pixel, &self.tint) {
                (Some([r, g, b, a]), Some(tint)) => {
                    let px = vello_cpu::color::PremulRgba8 { r, g, b, a };
                    let [r, g, b, alpha] = tint.rgba(px, self.table.as_deref());
                    [(r * 255.0).round() as u64, (g * 255.0).round() as u64, (b * 255.0).round() as u64, alpha.round() as u64]
                }
                (Some([r, g, b, a]), None) => [u64::from(r) * 255, u64::from(g) * 255, u64::from(b) * 255, u64::from(a)],
                (None, _) => {
                    let a = u64::from(p[3]);
                    let weight = if self.inks { 255 } else { a };
                    [u64::from(p[0]) * weight, u64::from(p[1]) * weight, u64::from(p[2]) * weight, a]
                }
            };
            if let Some(s) = self.sums.get_mut(tx) {
                for (sum, value) in s.iter_mut().zip(rgba) {
                    *sum += value;
                }
            }
            if let Some(c) = self.counts.get_mut(tx) {
                *c += 1;
            }
        }
        self.at.1 += 1;
    }

    /// Finish the result row being made.
    fn flush(&mut self) {
        for (s, n) in self.sums.iter_mut().zip(&mut self.counts) {
            let k = (*n).max(1);
            let mean = |v: u64, d: u64| ((v + d / 2) / d).min(255) as u8;
            self.out.push(vello_cpu::color::PremulRgba8 { r: mean(s[0], 255 * k), g: mean(s[1], 255 * k), b: mean(s[2], 255 * k), a: mean(s[3], k) });
            *s = [0; 4];
            *n = 0;
        }
    }

    /// [`Self::finish`] of an image of `rows` rows that may end inside its last row of blocks: a pixel
    /// there is the mean of the pixels that were given for it.
    fn finish_cut(mut self, rows: u32) -> Option<vello_cpu::Pixmap> {
        self.size.1 = rows;
        self.finish()
    }

    /// The shrunk image once every row of the image was given.
    fn finish(mut self) -> Option<vello_cpu::Pixmap> {
        if self.at.1 < self.size.1 {
            return None;
        }
        self.flush();
        let (w, h) = (u16::try_from(self.to.0).ok()?, u16::try_from(self.to.1).ok()?);
        (self.out.len() == w as usize * h as usize).then(|| vello_cpu::Pixmap::from_parts(self.out, w, h))
    }
}

/// The size of `w`×`h` pixels shrunk, keeping its proportions, to fit a pixmap's sides (at most
/// `u16::MAX` pixels). `None` when it fits them.
fn pixmap_size((w, h): (u32, u32)) -> Option<(u32, u32)> {
    let max = u16::MAX as u32;
    if w <= max && h <= max {
        return None;
    }
    let s = max as f64 / w.max(h) as f64;
    let side = |n: u32| ((n as f64 * s).round() as u32).clamp(1, max);
    Some((side(w), side(h)))
}

/// `img` shrunk to its [`pixmap_size`].
fn fit_pixmap(img: image::DynamicImage) -> image::DynamicImage {
    shrunk_to(pixmap_size((img.width(), img.height())), img)
}

/// `img` scaled to `size`, or as it is without one ([`shrunk_size`]).
fn shrunk_to(size: Option<(u32, u32)>, img: image::DynamicImage) -> image::DynamicImage {
    let Some((w, h)) = size else { return img };
    resized(img, w, h, Resample::Filter(image::imageops::FilterType::Triangle))
}

/// [`decode_pixmap_or_why`]'s pixels.
#[cfg(test)]
pub fn decode_pixmap(bytes: &[u8]) -> Option<vello_cpu::Pixmap> {
    decode_pixmap_or_why(bytes).ok()
}

/// Decode encoded image bytes into a premultiplied pixmap (shrunk to fit a pixmap's sides), or say
/// why there are no pixels. An image that takes more than the allowance as RGBA is decoded at
/// [`reduced_size`] when it has one. This does not read inks ([`decode_inks`] does). A failure is
/// counted in [`decode_failures`].
pub(crate) fn decode_pixmap_or_why(bytes: &[u8]) -> Result<vello_cpu::Pixmap, Undecoded> {
    counted(match decode_or_reduction(bytes, None) {
        Ok(img) => decoded_pixmap(img).ok_or(Undecoded::Unreadable),
        Err(r) => r.and_then(|r| reduced_pixmap(bytes, &r)),
    })
}

/// `bytes` decoded within the allowance ([`decode_in_room`], with `fit`), or, when it refuses them
/// for their size, how [`reduced_pixmap`] reads them past it; otherwise why there is no image.
fn decode_or_reduction(bytes: &[u8], fit: Option<(u16, u16)>) -> Result<image::DynamicImage, Result<Reduction, Undecoded>> {
    #[cfg(test)]
    DECODE_ATTEMPTS.with(|n| n.set(n.get() + 1));
    DECODES.with(|n| n.set(n.get() + 1));
    match decode_in_room(bytes, fit) {
        Ok(img) => Ok(img),
        Err((DecodeError::Limit(_), Undecoded::Unreadable)) => Err(reduction(bytes, allowance_for(bytes)).ok_or(Undecoded::Unreadable)),
        Err((_, why)) => Err(Err(why)),
    }
}

/// `pm`, with a failure counted in [`decode_failures`] when there is none.
fn counted(pm: Result<vello_cpu::Pixmap, Undecoded>) -> Result<vello_cpu::Pixmap, Undecoded> {
    if pm.is_err() {
        add_decode_failures(1);
    }
    pm
}

/// [`decode_pixmap_or_why`] for a picture of `w`×`h` pixels. An image that is larger on either side is
/// scaled to those sides, also when its other side is smaller, and another keeps its size. An image past
/// the decode allowance is decoded straight at `w`×`h` when that is no larger on either side and fits the
/// allowance, otherwise at [`reduced_size`]. There are no pixels for a side of 0.
pub(crate) fn decode_pixmap_fit(bytes: &[u8], w: u16, h: u16) -> Result<vello_cpu::Pixmap, Undecoded> {
    if w == 0 || h == 0 {
        return counted(Err(Undecoded::Unreadable));
    }
    counted(match decode_or_reduction(bytes, Some((w, h))) {
        Ok(img) => {
            let to = shrunk_size((img.width(), img.height()), Some((w, h)));
            image_pixmap(shrunk_to(to, img)).ok_or(Undecoded::Unreadable)
        }
        Err(r) => r.and_then(|mut r| {
            let fit = (u32::from(w), u32::from(h));
            if fit.0 <= r.to.0 && fit.1 <= r.to.1 {
                r.to = fit;
            }
            reduced_pixmap(bytes, &r)
        }),
    })
}

/// The decoding state of this thread that [`crate::carry`] carries to another thread of the same
/// operation: the failures, and the images refused for room or for their inks.
#[derive(Clone)]
pub(crate) struct DecodeState {
    failures: u64,
    no_room: BTreeMap<Arc<str>, u64>,
    missing: BTreeMap<u64, u64>,
    inks_refused: u64,
    inks_unread: u64,
}

/// This thread's [`DecodeState`].
pub(crate) fn decode_state() -> DecodeState {
    DecodeState {
        failures: DECODE_FAILURES.get(),
        no_room: NO_ROOM.with_borrow(|no_room| (**no_room).clone()),
        missing: MISSING.with_borrow(|missing| (**missing).clone()),
        inks_refused: INKS_REFUSED.get(),
        inks_unread: INKS_UNREAD.get(),
    }
}

/// Puts `state` on this thread.
pub(crate) fn set_decode_state(state: &DecodeState) {
    DECODE_FAILURES.set(state.failures);
    NO_ROOM.replace(Rc::new(state.no_room.clone()));
    MISSING.replace(Rc::new(state.missing.clone()));
    INKS_REFUSED.set(state.inks_refused);
    INKS_UNREAD.set(state.inks_unread);
}

/// Count `n` images that couldn't be decoded on this thread ([`decode_failures`]).
/// [`decode_pixmap_or_why`] and [`decode_pixmap_fit`] count each failure, the renderer counts an image
/// whose pixels the document doesn't hold, and a raster kept in a cache counts the failures it was
/// drawn with again each time it is drawn ([`DecodeFailures::count_again`]).
pub(crate) fn add_decode_failures(n: u64) {
    DECODE_FAILURES.with(|c| c.set(c.get() + n));
}

/// Note why the image whose pixels are to be kept as `key`, and whose failure was just counted, has
/// none: the shared store keeps it from being decoded again when it can't be read, and
/// [`DecodeFailures`] names it when there was no room for it.
pub(crate) fn note_undecoded(key: &crate::images::ImageKey, why: Undecoded) {
    match why {
        Undecoded::Unreadable => crate::images::store().set_undecodable(key.content.clone()),
        Undecoded::NoRoom => {
            name_no_room(std::slice::from_ref(&key.content));
            note_missing(&[key.id()]);
        }
    }
}

/// [`note_undecoded`] for an image whose inks [`decode_inks`] failed to read: one there was no room
/// for is also among those left out for want of memory for their inks
/// ([`DecodeFailures::no_memory_for_inks`]).
pub(crate) fn note_undecoded_inks(key: &crate::images::ImageKey, why: Undecoded) {
    if why == Undecoded::NoRoom {
        INKS_REFUSED.set(decode_failures());
    }
    note_undecoded(key, why);
}

/// Count the image with content key `content` as one there was no room for ([`Undecoded::NoRoom`]):
/// there isn't enough memory for its inks or its own plates, so it isn't drawn.
pub(crate) fn refuse_inks(content: &Arc<str>) {
    DecodeFailures { count: 1, no_room: vec![content.clone()], inks: true, unread: true, ..Default::default() }.count_again();
}

/// [`refuse_inks`] for an image whose inks the images being painted leave no room for, so that the
/// pixels to be kept as `key` can't be made: a kept raster without them is drawn again only when
/// there is more room, or when the store has them ([`DecodeFailures::has_more_room`]).
pub(crate) fn refuse_inks_for_room(key: &crate::images::ImageKey) {
    DecodeFailures { count: 1, no_room: vec![key.content.clone()], missing: vec![key.id()], inks: true, ..Default::default() }.count_again();
}

/// Record the content keys of images just refused for lack of room.
fn name_no_room(names: &[Arc<str>]) {
    NO_ROOM.with_borrow_mut(|all| record_refusals(all, names));
}

/// Record the pixel ids just refused for lack of room.
fn note_missing(ids: &[u64]) {
    MISSING.with_borrow_mut(|all| record_refusals(all, ids));
}

/// Record the latest failure count for each key and keep at most [`MAX_NO_ROOM`] keys.
fn record_refusals<K: Ord + Clone>(all: &mut Rc<BTreeMap<K, u64>>, keys: &[K]) {
    let at = decode_failures();
    let all = Rc::make_mut(all);
    all.extend(keys.iter().map(|key| (key.clone(), at)));
    while all.len() > MAX_NO_ROOM
        && let Some(oldest) = all.iter().min_by_key(|(_, at)| **at).map(|(key, _)| key.clone())
    {
        all.remove(&oldest);
    }
}

/// The images that failed to decode on this thread in part of a draw: how many
/// ([`decode_failures`]), and which of them there was no room for. The shared store doesn't note
/// those, so [`image_decodable`](crate::image_decodable) doesn't tell that they were left out.
#[derive(Clone, Debug, Default)]
pub struct DecodeFailures {
    count: u64,
    /// The content keys of the images there was no room for.
    no_room: Vec<Arc<str>>,
    /// For a raster kept in a cache without an image there was no room for, the room there was when
    /// the image was refused ([`Self::in_raster`]).
    room: Option<u64>,
    /// The fewest bytes a decode refused for lack of free memory needs.
    memory_needed: Option<u64>,
    /// The sorted [`crate::images::ImageKey::id`]s of pixels refused for lack of room.
    missing: Vec<u64>,
    /// Whether one of them was left out for want of room or memory for its inks or plates
    /// ([`refuse_inks_for_room`], [`refuse_inks`]).
    inks: bool,
    /// Whether one of those was left out by [`refuse_inks`]: `room` doesn't tell when it can be
    /// drawn.
    unread: bool,
}

/// Whether images left out of something for want of room may be drawn now: there is more than `room` bytes
/// for them, or `memory_needed` bytes of free memory, or the shared store holds the pixels of one of the
/// sorted ids `missing` ([`crate::images::ImageKey::id`]).
fn may_be_drawn(room: Option<u64>, memory_needed: Option<u64>, missing: &[u64]) -> bool {
    room.is_some_and(|room| decode_room() > room)
        || memory_needed.is_some_and(|bytes| vectorcraft_doc::source::need_memory(bytes).is_ok())
        || crate::images::store().holds_any(missing)
}

/// What there was for the images left out of something drawn and kept.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct LeftOut {
    /// The least room, in bytes, beside the images other draws held.
    pub(crate) room: Option<u64>,
    /// The fewest bytes of free memory that one of them needs.
    pub(crate) memory_needed: Option<u64>,
    /// The sorted [`crate::images::ImageKey::id`]s of their pixels.
    pub(crate) missing: Arc<[u64]>,
}

impl LeftOut {
    /// Whether one of the images may be drawn now ([`may_be_drawn`]).
    pub(crate) fn has_more_room(&self) -> bool {
        may_be_drawn(self.room, self.memory_needed, &self.missing)
    }

    /// Whether one of the images may fit once other draws let go of their images, or once more memory is
    /// free. One that there is no room for with nothing else held, or that the images drawn with it leave
    /// none for, doesn't.
    pub(crate) fn may_fit_later(&self) -> bool {
        self.memory_needed.is_some() || self.room.is_some_and(|room| room < painted_room())
    }
}

impl DecodeFailures {
    /// The failures counted on this thread since [`decode_failures`] was `before`.
    pub fn since(before: u64) -> Self {
        let count = decode_failures().saturating_sub(before);
        if count == 0 {
            return Self::default();
        }
        let no_room = NO_ROOM.with(|c| c.borrow().iter().filter(|(_, at)| **at > before).map(|(name, _)| name.clone()).collect());
        let missing = MISSING.with_borrow(|all| all.iter().filter(|(_, at)| **at > before).map(|(&id, _)| id).collect());
        Self { count, no_room, missing, inks: INKS_REFUSED.get() > before, unread: INKS_UNREAD.get() > before, ..Self::default() }
    }

    /// Attach the room and free memory requirements for the images the raster left out.
    pub(crate) fn in_raster(self, raster: crate::images::RasterRoom) -> Self {
        if self.any_no_room() { Self { room: raster.least(), memory_needed: raster.memory_needed(), ..self } } else { self }
    }

    /// Whether a kept raster made with these failures has to be drawn again: there was no room for
    /// an image in it, and there is more room, enough free memory, or a copy of the missing pixels
    /// in the shared store. A raster missing inks it could not read is always drawn again ([`refuse_inks`]).
    pub(crate) fn has_more_room(&self) -> bool {
        self.unread || (self.any_no_room() && may_be_drawn(self.room, self.memory_needed, &self.missing))
    }

    /// Whether an image failed to decode.
    pub fn any(&self) -> bool {
        self.count > 0
    }

    /// Whether there was no room to decode one of the images.
    pub fn any_no_room(&self) -> bool {
        !self.no_room.is_empty()
    }

    /// Whether an image was left out because there isn't enough memory for its inks or its own
    /// plates: the draw can succeed once there is.
    pub fn no_memory_for_inks(&self) -> bool {
        self.inks
    }

    /// What there was for the images that a raster has no room for ([`Self::in_raster`]). `None` when it
    /// leaves none out for that.
    pub(crate) fn left_out(&self) -> Option<LeftOut> {
        let left_out = || LeftOut { room: self.room, memory_needed: self.memory_needed, missing: self.missing.as_slice().into() };
        self.any_no_room().then(left_out)
    }

    /// Whether there was no room to decode `blob`.
    pub fn no_room_for(&self, blob: &ImageBlob) -> bool {
        !self.no_room.is_empty() && self.no_room.contains(&crate::images::blob_id(blob).content)
    }

    /// Whether there was no room to decode an image that is none of `blobs`.
    pub fn no_room_outside<'a>(&self, blobs: impl IntoIterator<Item = &'a ImageBlob>) -> bool {
        if self.no_room.is_empty() {
            return false;
        }
        let mut left: Vec<&Arc<str>> = self.no_room.iter().collect();
        for blob in blobs {
            let content = crate::images::blob_id(blob).content;
            left.retain(|name| **name != content);
            if left.is_empty() {
                return false;
            }
        }
        true
    }

    /// Count these failures again, for a draw of a raster that was made with them. A raster being
    /// drawn with it leaves the same images out, and notes the room there is for them now.
    pub(crate) fn count_again(&self) {
        add_decode_failures(self.count);
        if self.inks {
            INKS_REFUSED.set(decode_failures());
        }
        if self.unread {
            INKS_UNREAD.set(decode_failures());
        }
        if !self.missing.is_empty() {
            note_missing(&self.missing);
        }
        if !self.no_room.is_empty() {
            name_no_room(&self.no_room);
            if let Some(bytes) = self.memory_needed {
                crate::images::RasterRoom::note_memory_refused(bytes);
            }
            if (self.room.is_some() || self.memory_needed.is_none()) && crate::images::drawing_raster() {
                let store = crate::images::store();
                store.note_refused(store.pinned_bytes() as u64, room_beside);
            }
        }
    }

    fn combine(mut self, other: Self) -> Self {
        self.count += other.count;
        self.no_room.extend(other.no_room);
        self.no_room.sort_unstable();
        self.no_room.dedup();
        self.missing.extend(other.missing);
        self.missing.sort_unstable();
        self.missing.dedup();
        self.inks |= other.inks;
        self.unread |= other.unread;
        self
    }
}

/// The failures counted on this thread when a draw that may be discarded starts.
pub(crate) struct DecodeMark {
    count: u64,
    no_room: Rc<BTreeMap<Arc<str>, u64>>,
    missing: Rc<BTreeMap<u64, u64>>,
    inks: u64,
    unread: u64,
}

impl DecodeMark {
    pub(crate) fn now() -> Self {
        Self {
            count: decode_failures(),
            no_room: NO_ROOM.with_borrow(Rc::clone),
            missing: MISSING.with_borrow(Rc::clone),
            inks: INKS_REFUSED.get(),
            unread: INKS_UNREAD.get(),
        }
    }

    /// Take back the failures counted since, for a draw that is discarded.
    pub(crate) fn restore(self) {
        DECODE_FAILURES.set(self.count);
        NO_ROOM.set(self.no_room);
        MISSING.set(self.missing);
        INKS_REFUSED.set(self.inks);
        INKS_UNREAD.set(self.unread);
    }

    /// The failures counted since, taken back: the draw that shows them counts them
    /// ([`DecodeFailures::count_again`]).
    pub(crate) fn take(self) -> DecodeFailures {
        let failed = DecodeFailures::since(self.count);
        self.restore();
        failed
    }
}

/// What drawing has counted on this thread for the warnings of an export ([`decode_failures`],
/// [`rasterize_band_fallbacks`](crate::rasterize_band_fallbacks),
/// [`uncut_strokes`](crate::addons::halftone::uncut_strokes) and
/// [`strokes_cut`](vectorcraft_brush::strokes_cut)) before drawing art that may be discarded.
pub struct DrawMark {
    decoded: DecodeMark,
    bands: u64,
    strokes: u64,
    brush_cuts: u64,
}

/// The export warnings that a cached draw reports whenever its result is used.
#[derive(Clone, Default)]
pub(crate) struct DrawWarnings {
    decoded: DecodeFailures,
    bands: u64,
    strokes: u64,
    brush_cuts: u64,
}

impl DrawWarnings {
    pub(crate) fn in_raster(mut self, room: crate::images::RasterRoom) -> Self {
        self.decoded = self.decoded.in_raster(room);
        self
    }

    pub(crate) fn has_more_room(&self) -> bool {
        self.decoded.has_more_room()
    }

    /// Count the warnings from this draw again.
    pub(crate) fn replay(&self) {
        self.decoded.count_again();
        crate::fx::add_rasterize_band_fallbacks(self.bands);
        crate::addons::halftone::add_uncut_strokes(self.strokes);
        crate::brush_fx::add_brush_cuts(self.brush_cuts);
    }

    /// Combine the warnings from two draws.
    pub(crate) fn combine(self, other: Self) -> Self {
        Self {
            decoded: self.decoded.combine(other.decoded),
            bands: self.bands.wrapping_add(other.bands),
            strokes: self.strokes.wrapping_add(other.strokes),
            brush_cuts: self.brush_cuts.wrapping_add(other.brush_cuts),
        }
    }
}

impl DrawMark {
    /// Record the current drawing warning counts.
    pub fn now() -> Self {
        Self {
            decoded: DecodeMark::now(),
            bands: crate::rasterize_band_fallbacks(),
            strokes: crate::addons::halftone::uncut_strokes(),
            brush_cuts: vectorcraft_brush::strokes_cut(),
        }
    }

    /// The drawing warnings counted since this mark.
    pub(crate) fn warnings(&self) -> DrawWarnings {
        DrawWarnings {
            decoded: DecodeFailures::since(self.decoded.count),
            bands: crate::rasterize_band_fallbacks().wrapping_sub(self.bands),
            strokes: crate::addons::halftone::uncut_strokes().wrapping_sub(self.strokes),
            brush_cuts: vectorcraft_brush::strokes_cut().wrapping_sub(self.brush_cuts),
        }
    }

    pub(crate) fn take(self) -> DrawWarnings {
        let warnings = self.warnings();
        self.restore();
        warnings
    }

    /// Take back what was counted since, for art that is discarded.
    pub fn restore(self) {
        self.decoded.restore();
        crate::fx::restore_rasterize_band_fallbacks(self.bands);
        crate::addons::halftone::restore_uncut_strokes(self.strokes);
        vectorcraft_brush::restore_strokes_cut(self.brush_cuts);
    }
}

/// An RGBA image as a premultiplied pixmap, in the buffer the image held.
fn pixmap_of(img: image::RgbaImage) -> Option<vello_cpu::Pixmap> {
    #[cfg(test)]
    RGBA_COPIES.with(|n| n.set(n.get() + 1));
    let (w, h) = pixmap_sides(img.width(), img.height())?;
    let mut data = img.into_raw();
    // An image's buffer may be longer than its pixels, and a pixmap's may not.
    data.truncate(usize::from(w) * usize::from(h) * 4);
    data.shrink_to_fit();
    for p in data.as_chunks_mut::<4>().0 {
        *p = premultiply(*p);
    }
    let pixels = bytemuck::allocation::try_cast_vec(data).unwrap_or_else(|(_, data)| bytemuck::cast_slice(&data).to_vec());
    Some(vello_cpu::Pixmap::from_parts(pixels, w, h))
}

/// The sides of a pixmap of `w` × `h` pixels, or `None` without pixels or with a side too long.
fn pixmap_sides(w: u32, h: u32) -> Option<(u16, u16)> {
    let (w, h) = (u16::try_from(w).ok()?, u16::try_from(h).ok()?);
    (w > 0 && h > 0).then_some((w, h))
}

/// Straight color `rgba`, premultiplied.
fn premultiply([r, g, b, a]: [u8; 4]) -> [u8; 4] {
    let m = |c: u8| ((u16::from(c) * u16::from(a) + 127) / 255) as u8;
    [m(r), m(g), m(b), a]
}

/// `img`'s pixels, premultiplied, with `rgba` giving the straight color of one.
fn premultiplied<P: image::Pixel>(img: &image::ImageBuffer<P, Vec<P::Subpixel>>, rgba: impl Fn(&P) -> [u8; 4]) -> Option<vello_cpu::Pixmap> {
    let (w, h) = pixmap_sides(img.width(), img.height())?;
    let data = img.pixels().map(|p| vello_cpu::color::PremulRgba8::from_u8_array(premultiply(rgba(p)))).collect();
    Some(vello_cpu::Pixmap::from_parts(data, w, h))
}

/// `img` as a pixmap: an 8-bit RGBA image in its own buffer, and any other beside its samples
/// ([`pixmap_fits`]). An 8-bit gray image goes straight to its pixels: `into_rgba8` takes gray to RGBA
/// through floating point, which takes longer than decoding a large scan or image mask.
fn image_pixmap(img: image::DynamicImage) -> Option<vello_cpu::Pixmap> {
    match img {
        image::DynamicImage::ImageLuma8(img) => premultiplied(&img, |&image::Luma([v])| [v, v, v, u8::MAX]),
        image::DynamicImage::ImageLumaA8(img) => premultiplied(&img, |&image::LumaA([v, a])| [v, v, v, a]),
        img => pixmap_of(img.into_rgba8()),
    }
}

/// Decoded image `img` as [`decode_pixmap_or_why`] makes it a pixmap.
pub(crate) fn decoded_pixmap(img: image::DynamicImage) -> Option<vello_cpu::Pixmap> {
    image_pixmap(fit_pixmap(img))
}

/// Whether decoded image `img` and the pixmap [`decoded_pixmap`] makes of it fit beside the images
/// paints hold ([`fits_beside_pinned`]): 8-bit RGBA becomes the pixmap in its own buffer. An image that
/// is shrunk first ([`pixmap_size`]) is held beside the shrunk one.
pub(crate) fn pixmap_fits(img: &image::DynamicImage) -> bool {
    fits_beside_pinned(vectorcraft_doc::decode::held_to_draw(img, pixmap_size((img.width(), img.height()))))
}

/// The substitution highlights' pink: Preferences › Highlight Substituted Fonts and Highlight
/// Alternate Glyphs, and Document Setup's Highlight Substituted Glyphs (screen only).
pub(crate) const SUBSTITUTED: [u8; 4] = [255, 120, 190, 110];

pub(crate) fn fill_rule(r: FillRule) -> peniko::Fill {
    match r {
        FillRule::NonZero => peniko::Fill::NonZero,
        FillRule::EvenOdd => peniko::Fill::EvenOdd,
    }
}

pub(crate) fn blend_mode(b: vectorcraft_color::BlendMode) -> BlendMode {
    use vectorcraft_color::BlendMode as B;
    let mix = match b {
        B::Normal => Mix::Normal,
        B::Darken => Mix::Darken,
        B::Multiply => Mix::Multiply,
        B::ColorBurn => Mix::ColorBurn,
        B::Lighten => Mix::Lighten,
        B::Screen => Mix::Screen,
        B::ColorDodge => Mix::ColorDodge,
        B::Overlay => Mix::Overlay,
        B::SoftLight => Mix::SoftLight,
        B::HardLight => Mix::HardLight,
        B::Difference => Mix::Difference,
        B::Exclusion => Mix::Exclusion,
        B::Hue => Mix::Hue,
        B::Saturation => Mix::Saturation,
        B::Color => Mix::Color,
        B::Luminosity => Mix::Luminosity,
    };
    BlendMode::new(mix, Compose::SrcOver)
}

/// Reduce opaque tint samples in display or plate space, within the ordinary decode allowance. The inks
/// of a CMYK image are shown through `lut`.
pub(crate) fn decode_reduced_tinted(bytes: &[u8], tint: &crate::images::Tint, lut: Option<&InkLut>) -> Result<vello_cpu::Pixmap, Undecoded> {
    #[cfg(test)]
    DECODE_ATTEMPTS.with(|n| n.set(n.get() + 1));
    DECODES.with(|n| n.set(n.get() + 1));
    let made = (|| {
        let allowance = allowance_for(bytes);
        let r = file_reading(bytes).ok_or(Undecoded::Unreadable)?;
        if !r.fits(256 * 3 * 4) {
            return Err(Undecoded::NoRoom);
        }
        if r.inks {
            return shrunk_inks(bytes, &r, Some(lut.ok_or(Undecoded::Unreadable)?), Some(tint));
        }
        shrunk_tinted(bytes, &r, &r.row_limits(allowance), Some(tint)).ok_or(Undecoded::Unreadable)
    })();
    counted(made)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tiles of an image convert their parts of a row in the same buffers, one after another.
    #[test]
    fn tiles_convert_their_rows_in_the_same_buffers() {
        use craft_image_codecs::{ChannelLayout, SampleType};

        let icc = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::WIDE_GAMUT_RGB).unwrap();
        let profile = Arc::new(vectorcraft_doc::source_icc::source_profile(Some(&icc), true).unwrap());
        for (sample, bytes) in [(SampleType::U8, 3), (SampleType::U16, 6)] {
            let mut reads: Vec<TileRead> = (0..3)
                .map(|at| {
                    let mut shrink = Shrink::new((4, 1), (4, 1));
                    shrink.source = Some((profile.clone(), false));
                    TileRead { part: at * 4 * bytes..(at + 1) * 4 * bytes, rows: 0..1, shrink }
                })
                .collect();
            let mut converting = Converting::default();
            read_row(&mut reads, &mut converting, (ChannelLayout::Rgb, sample), 0, &vec![200; 12 * bytes]).unwrap();
            assert_eq!(converting.row.len() + converting.row16.len(), 4, "{sample:?}: the row of the last tile");
            let own: Vec<usize> = reads.iter().map(|tile| tile.shrink.converting.row.capacity() + tile.shrink.converting.row16.capacity()).collect();
            assert_eq!(own, [0; 3], "{sample:?}: buffers that the tiles hold");
        }
    }

    /// An image over the allowance as RGBA never fits, so it is noted as undecodable; one that only
    /// the images being painted leave no room for is not, and is tried again later.
    #[test]
    fn only_the_room_painted_images_take_is_tried_again() {
        let max = vectorcraft_doc::MAX_RASTER_ALLOC;
        assert_eq!(room_for(max + 1, 0, max), Err(Undecoded::Unreadable));
        assert_eq!(room_for(max + 1, 2 * max, max), Err(Undecoded::Unreadable));
        assert_eq!(room_for(max, max + 1, max), Err(Undecoded::NoRoom));
        assert_eq!(room_for(max, max, max), Ok(()));
    }

    /// An image is drawn whole within the limit the app has now, and at reduced size past it.
    #[test]
    fn an_image_is_drawn_whole_within_the_current_limit() {
        let mut png = Vec::new();
        let image = image::RgbImage::from_pixel(400, 400, image::Rgb([10, 20, 30]));
        image.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        // The images other tests paint at the same time don't count against this one.
        let drawn = |max: u64| {
            vectorcraft_doc::with_max_raster_alloc(max, || {
                let shown = with_decode_room(u64::MAX, || decode_pixmap(&png)).map(|pm| (u32::from(pm.width()), u32::from(pm.height())));
                (reduced_size(&png), shown)
            })
        };
        let rgba = 400 * 400 * 4;
        assert_eq!(drawn(rgba), (None, Some((400, 400))));
        let (reduced, shown) = drawn(rgba - 1);
        assert!(reduced.is_some_and(|(w, h)| w < 400 && h <= 400), "{reduced:?}");
        assert_eq!(shown, reduced, "drawn at the size the note is said of");
    }

    /// With 16 GB for one image, one of 6.7 billion bytes as RGBA is drawn whole when a pixmap can
    /// hold its sides, and is read at reduced size when it can't.
    #[test]
    fn an_image_too_long_for_a_pixmap_keeps_the_usual_limit() {
        let header = |w: u32, h: u32| {
            let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
            png.extend([w.to_be_bytes(), h.to_be_bytes()].concat());
            png.extend([8, 6, 0, 0, 0, 0, 0, 0, 0]);
            png.resize(4 << 20, 0);
            png
        };
        vectorcraft_doc::with_max_raster_alloc(16 << 30, || {
            assert_eq!(allowance_for(&header(42_000, 40_000)), 16 << 30);
            assert_eq!(allowance_for(&header(70_000, 24_000)), vectorcraft_doc::MAX_RASTER_ALLOC);
        });
    }

    /// The inks of a CMYK image and the pixels shown from them take two buffers, however the image is
    /// turned: only its own sides count against the longest side a pixmap has.
    #[test]
    fn a_tall_cmyk_image_fits_as_a_wide_one_does() {
        let fits = |max: u64, w: u32, h: u32| {
            vectorcraft_doc::with_max_raster_alloc(max, || with_decode_room(u64::MAX, || [(w, h), (h, w)].map(|(w, h)| crate::blobs::inks_fit(w, h))))
        };
        // Two buffers of 2.4 billion bytes.
        let over = Err(Undecoded::Unreadable);
        assert_eq!(fits(8 << 30, 40_000, 15_000), [Ok(()), Ok(())]);
        assert_eq!(fits(4 << 30, 40_000, 15_000), [over, over], "both buffers count");
        assert_eq!(fits(8 << 30, 65_536, 1), [over, over], "a side too long for a pixmap");
    }

    /// A CMYK image with room for its RGB pixels but not for its inks as well is left out, and drawn
    /// from its inks once there is room. One over the allowance is drawn from its inks too, read in parts.
    #[test]
    fn a_cmyk_image_without_room_for_its_inks_is_not_kept_in_rgb() {
        let blob = |black| {
            let inks = vectorcraft_doc::cmyk::Inks::new(100, 1, [201, 37, 118, black].repeat(100)).unwrap();
            ImageBlob::cmyk_tiff(&inks).unwrap()
        };
        let draw = |blob: &ImageBlob, room| {
            let before = decode_failures();
            let drawn = with_decode_room(room, || crate::blobs::blob_pixmap(blob, false));
            (drawn.map(|(_, pm)| pm), DecodeFailures::since(before))
        };
        let image = blob(61);
        let (key, lut, _) = crate::blobs::blob_key(&image);
        for room in [100 * 4, 100 * 8 - 1] {
            let (drawn, failed) = draw(&image, room);
            assert!(drawn.is_none(), "room for {room} bytes");
            assert!(failed.no_room_for(&image) && failed.no_memory_for_inks());
            assert!(crate::blobs::lookup(&key, false).is_none(), "nothing is kept for it");
        }
        let (drawn, failed) = draw(&image, 100 * 8);
        let shown = crate::ink::cmyk_pixmap(&image, &lut.unwrap(), 0).unwrap().unwrap();
        assert_eq!(drawn.unwrap().data(), shown.data());
        assert!(!failed.any());

        let over = blob(62);
        let (_, lut, _) = crate::blobs::blob_key(&over);
        let shown = crate::ink::cmyk_pixmap(&over, &lut.unwrap(), 0).unwrap().unwrap();
        let rgb = with_decode_room(u64::MAX, || decode_pixmap(&over.bytes)).unwrap();
        assert_ne!(rgb.data(), shown.data(), "plain TIFF decode must differ from the display table");
        let past = |room| {
            let previous = TEST_ALLOWANCE.replace(Some(100 * 8 - 1));
            let result = draw(&over, room);
            TEST_ALLOWANCE.set(previous);
            result
        };
        let (drawn, failed) = past(100 * 8);
        assert!(drawn.is_none() && failed.no_room_for(&over), "no room for a group of its rows");
        let (drawn, failed) = past(1 << 30);
        let drawn = drawn.unwrap();
        assert!(drawn.width() < 100, "both the inks and the pixels fit the allowance: {}", drawn.width());
        assert_eq!(drawn.data(), &shown.data()[..drawn.data().len()], "its inks are read in parts");
        assert!(!failed.any());
    }

    /// The strip and one display row exceed the seven-eighths budget.
    #[test]
    fn a_cmyk_image_with_scratch_past_the_raster_limit_has_no_reduction() {
        let inks = vectorcraft_doc::cmyk::Inks::new(100, 1, [201, 37, 118, 64].repeat(100)).unwrap();
        let blob = ImageBlob::cmyk_tiff(&inks).unwrap();
        vectorcraft_doc::with_max_raster_alloc(799, || {
            assert!(InkRows::open(&blob.bytes).is_none());
            assert_eq!(reduced_size(&blob.bytes), None);
        });
    }

    /// A single strip needs 12 bytes per pixel at 16 bits and 8 bytes per pixel at 8 bits.
    #[test]
    fn a_deep_cmyk_image_needs_room_for_its_samples_and_its_inks() {
        use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, SampleType, encode};
        let blob = |image: Image| ImageBlob::new("image/tiff", encode(&image, Format::Tiff, &EncodeOptions::default()).unwrap());
        let deep = blob(Image::from_u16(100, 1, ChannelLayout::Cmyk, &[11_263, 53_721, 29_119, 60_407].repeat(100)).unwrap());
        let eight = blob(Image::from_raw(100, 1, ChannelLayout::Cmyk, SampleType::U8, [43, 197, 109, 223].repeat(100)).unwrap());
        let draw = |blob: &ImageBlob, room| with_decode_room(room, || crate::blobs::blob_pixmap(blob, false));
        let (key, _, _) = crate::blobs::blob_key(&deep);
        assert!(draw(&deep, 100 * 12 - 1).is_none());
        assert!(crate::blobs::lookup(&key, false).is_none());
        assert!(draw(&deep, 100 * 12).is_some());
        assert!(draw(&eight, 100 * 8).is_some());
        // Its inks are read again for its plates.
        let again = |room| with_decode_room(room, || crate::ink::sized_key_inks(&key, Some(&deep), (100, 1), &key));
        assert!(again(100 * 12 - 1).is_err());
        assert!(again(100 * 12).unwrap().is_some());
    }

    /// The inks of a 16-bit CMYK image in several strips take 8 bytes a pixel to read. Reading them
    /// again needs that room too, also when the image itself is already drawn.
    #[cfg(target_pointer_width = "64")]
    #[test]
    fn the_inks_of_a_deep_cmyk_image_in_strips_need_room_when_read_again() {
        use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, TiffCompression, encode};
        // PackBits gives each row a strip.
        let options = EncodeOptions { tiff_compression: TiffCompression::PackBits, ..Default::default() };
        let image = Image::from_u16(100, 4, ChannelLayout::Cmyk, &[9_421, 50_387, 31_744, 61_153].repeat(400)).unwrap();
        let blob = ImageBlob::new("image/tiff", encode(&image, Format::Tiff, &options).unwrap());
        assert_eq!(blob.inks_memory(), Some(400 * 8));
        let (key, _) = with_decode_room(400 * 8, || crate::blobs::blob_pixmap(&blob, false)).unwrap();
        let again = |room| with_decode_room(room, || crate::ink::sized_key_inks(&key, Some(&blob), (100, 4), &key));
        assert!(again(400 * 8 - 1).is_err());
        assert!(again(400 * 8).unwrap().is_some());
    }

    /// An image needs room for its decoded samples and the RGBA made of them: 12 bytes a pixel in
    /// 16-bit RGBA, 7 in 8-bit RGB and 5 in gray. Without that room it isn't noted as one that can't be
    /// read. Shrunk to a smaller size first, an opaque image needs no RGBA at its own size, but room for
    /// both sizes of its samples.
    #[test]
    fn an_image_needs_room_for_its_samples_and_the_pixels_made_of_them() {
        use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, SampleType, encode};
        for format in [Format::Png, Format::Tiff] {
            let file = |image: Image| encode(&image, format, &EncodeOptions::default()).unwrap();
            let deep = file(Image::from_u16(100, 1, ChannelLayout::Rgba, &[11_263, 53_721, 29_119, 65_535].repeat(100)).unwrap());
            let rgb = file(Image::from_raw(100, 1, ChannelLayout::Rgb, SampleType::U8, [97, 203, 44].repeat(100)).unwrap());
            let gray = file(Image::from_raw(100, 1, ChannelLayout::Gray, SampleType::U8, vec![97; 100]).unwrap());
            for (bytes, needed) in [(&deep, 100 * 12), (&rgb, 100 * 7), (&gray, 100 * 5)] {
                let read = |room| with_decode_room(room, || decode_pixmap_or_why(bytes));
                assert_eq!(read(needed - 1).err(), Some(Undecoded::NoRoom), "{format:?}, {needed} bytes");
                assert!(read(needed).is_ok(), "{format:?}, {needed} bytes");
            }
            let fit = |room, w| with_decode_room(room, || decode_pixmap_fit(&rgb, w, 1)).map(|pm| pm.width());
            let shrunk = (100 + 50) * 3;
            assert_eq!([fit(shrunk - 1, 50), fit(shrunk, 50)], [Err(Undecoded::NoRoom), Ok(50)], "{format:?}, shrunk");
            assert_eq!([fit(100 * 7 - 1, 100), fit(100 * 7, 100)], [Err(Undecoded::NoRoom), Ok(100)], "{format:?}, at its own size");
        }
    }

    /// An image decoded whole takes both requested sides if either side exceeds the request.
    /// A smaller image keeps its size, and a request with a zero side has no picture.
    /// Past the allowance, the requested sides are used when both fit the reduced size.
    #[test]
    fn an_image_larger_than_a_picture_on_one_side_takes_the_pictures_size() {
        use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, encode};
        let image = Image::from_u8(80, 60, ChannelLayout::Rgb, [30, 120, 200].repeat(80 * 60)).unwrap();
        let jpeg = encode(&image, Format::Jpeg, &EncodeOptions::default()).unwrap();
        let fit = |w, h| decode_pixmap_fit(&jpeg, w, h).map(|pm| (pm.width(), pm.height()));
        assert_eq!([fit(20, 70), fit(80, 60), fit(90, 70)], [Ok((20, 70)), Ok((80, 60)), Ok((80, 60))]);
        let before = decode_failures();
        assert_eq!([fit(0, 2), fit(2, 0)], [Err(Undecoded::Unreadable); 2]);
        assert_eq!(decode_failures() - before, 2);
        // Its RGB samples are within this allowance, and its RGBA is past it.
        TEST_ALLOWANCE.set(Some(16_000));
        let past = fit(20, 15);
        TEST_ALLOWANCE.set(None);
        assert_eq!(past, Ok((20, 15)));
    }

    /// A request past the allowance that exceeds one reduced side uses the reduced size for both sides.
    #[test]
    fn a_mixed_axis_fit_past_the_allowance_uses_the_reduced_size() {
        use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, encode};

        let image = Image::from_u8(80, 60, ChannelLayout::Rgb, [30, 120, 200].repeat(80 * 60)).unwrap();
        let jpeg = encode(&image, Format::Jpeg, &EncodeOptions::default()).unwrap();
        // The JPEG's samples fit the allowance, but its full RGBA pixels do not.
        let previous = TEST_ALLOWANCE.replace(Some(16_000));
        let reduced = reduced_size(&jpeg).unwrap();
        let fitted = with_decode_room(1 << 20, || decode_pixmap_fit(&jpeg, 20, 70).map(|pm| (u32::from(pm.width()), u32::from(pm.height()))));
        TEST_ALLOWANCE.set(previous);
        assert!(20 < reduced.0 && 70 > reduced.1);
        assert_eq!(fitted, Ok(reduced));
    }

    /// An image with a side too long for a pixmap is shrunk to fit one, and needs room for both of its
    /// sizes, decoded from its file and decoded already.
    #[test]
    fn an_image_too_long_for_a_pixmap_needs_room_for_both_sizes() {
        let (long, max) = (u32::from(u16::MAX) + 5, u32::from(u16::MAX));
        let rgba = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(long, 1, image::Rgba([12, 188, 73, 255])));
        let mut png = vec![];
        rgba.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let needed = u64::from(long + max) * 4;
        let read = |room| with_decode_room(room, || decode_pixmap_or_why(&png)).map(|pm| pm.width());
        assert_eq!([read(needed - 1), read(needed)], [Err(Undecoded::NoRoom), Ok(u16::MAX)]);
        assert_eq!([needed - 1, needed].map(|room| pixmap_room(&rgba, room)), [false, true]);
    }

    /// With nothing else painted, an image whose RGBA takes all that one image may take has room to be
    /// shrunk, even by a single pixel.
    #[test]
    fn an_image_as_large_as_one_may_be_is_shrunk_with_nothing_painted() {
        let mut png = vec![];
        image::RgbaImage::from_pixel(100, 1, image::Rgba([41, 188, 73, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let fit = || decode_pixmap_fit(&png, 99, 1).map(|pm| pm.width());
        // What the decoder takes for itself doesn't matter here.
        TEST_ALLOWANCE.set(Some(1 << 20));
        let fitted = vectorcraft_doc::with_max_raster_alloc(100 * 4, || [(100 + 99) * 4 - 1, painted_room()].map(|room| with_decode_room(room, fit)));
        TEST_ALLOWANCE.set(None);
        assert_eq!(fitted, [Err(Undecoded::NoRoom), Ok(99)]);
    }

    /// Pixels decoded elsewhere are kept only while they and the RGBA made of them fit.
    #[test]
    fn decoded_pixels_are_kept_with_room_for_the_rgba_made_of_them() {
        let rgb = image::RgbImage::from_pixel(50, 2, image::Rgb([12, 188, 73]));
        let mut png = vec![];
        rgb.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let blob = ImageBlob::new("image/png", png);
        let keep = |img: image::DynamicImage, room| with_decode_room(room, || crate::images::keep_decoded_image(&blob, img));
        assert!(!keep(rgb.clone().into(), 100 * 7 - 1));
        assert!(!crate::images::image_cached(&blob));
        assert!(pixmap_room(&rgb.clone().into(), 100 * 7) && !pixmap_room(&rgb.clone().into(), 100 * 7 - 1));
        let rgba = image::DynamicImage::ImageRgba8(image::DynamicImage::from(rgb.clone()).to_rgba8());
        assert!(pixmap_room(&rgba, 100 * 4) && !pixmap_room(&rgba, 100 * 4 - 1), "in its own buffer");
        assert!(keep(rgb.into(), 100 * 7));
    }

    /// [`pixmap_fits`] with room for `room` bytes.
    fn pixmap_room(img: &image::DynamicImage, room: u64) -> bool {
        with_decode_room(room, || pixmap_fits(img))
    }

    /// 8-bit RGBA pixels are premultiplied in the buffer they were decoded to, and spare bytes past the
    /// last pixel are left out.
    #[test]
    fn an_rgba_image_becomes_a_pixmap_in_its_own_buffer() {
        let samples = [[200, 100, 50, 255], [200, 100, 50, 128], [200, 100, 50, 0]].concat();
        let want = [[200, 100, 50, 255], [100, 50, 25, 128], [0, 0, 0, 0]];
        let img = image::RgbaImage::from_raw(3, 1, samples.clone()).unwrap();
        let buffer = img.as_raw().as_ptr().addr();
        let pm = decoded_pixmap(img.into()).unwrap();
        assert_eq!(pm.data().as_ptr().addr(), buffer, "no copy");
        assert_eq!(pm.data().iter().map(|p| p.to_u8_array()).collect::<Vec<_>>(), want);

        let longer = image::RgbaImage::from_raw(3, 1, [samples, vec![9; 5]].concat()).unwrap();
        let pm = decoded_pixmap(longer.into()).unwrap();
        assert_eq!(pm.data().iter().map(|p| p.to_u8_array()).collect::<Vec<_>>(), want);
    }

    /// An image is refused during the draw of a raster, and there is room again before the draw is
    /// done: the raster is drawn again when there is more room than the image was refused with.
    #[test]
    fn a_raster_keeps_the_room_an_image_was_refused_with() {
        let mut png = vec![];
        image::RgbaImage::from_pixel(9, 8, image::Rgba([143, 201, 58, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let blob = ImageBlob::new("image/png", png);
        let failed = with_decode_room(1_000, || {
            let (raster, before) = (crate::images::RasterRoom::start(), decode_failures());
            assert!(with_decode_room(10, || crate::blobs::blob_pixmap(&blob, false)).is_none());
            DecodeFailures::since(before).in_raster(raster)
        });
        assert!(failed.no_room_for(&blob));
        assert_eq!([10, 11].map(|room| with_decode_room(room, || failed.has_more_room())), [false, true]);
    }

    /// An image left out of a raster may fit later when other draws took room, or when free memory was
    /// short, but not when the raster's own images take all the room there is.
    #[test]
    fn an_image_the_rasters_own_images_leave_no_room_for_does_not_fit_later() {
        let left_out = |room, memory_needed| {
            let failed = DecodeFailures { count: 1, no_room: vec!["photo".into()], missing: vec![3], room, memory_needed, ..Default::default() };
            failed.left_out().filter(LeftOut::may_fit_later)
        };
        let may_fit = |room, memory_needed| Some(LeftOut { room, memory_needed, missing: [3].into() });
        let most = painted_room();
        assert_eq!(left_out(Some(most - 1), None), may_fit(Some(most - 1), None), "other draws held images");
        assert_eq!(left_out(None, Some(9)), may_fit(None, Some(9)), "there wasn't enough free memory");
        assert_eq!(left_out(Some(most), None), None, "its own images take the room");
        let unreadable = DecodeFailures { count: 1, room: Some(0), ..Default::default() };
        assert_eq!(unreadable.left_out(), None, "an image that can't be read");
        let refused = LeftOut { room: Some(10), ..LeftOut::default() };
        assert_eq!([10, 11].map(|room| with_decode_room(room, || refused.has_more_room())), [false, true]);
    }

    /// A raster without a CMYK image there was no room for is drawn again only when there is more
    /// room, also when the raster is counted into another. One without an image whose inks couldn't be
    /// read is always drawn again.
    #[test]
    fn a_raster_without_inks_for_want_of_room_is_kept_until_there_is_more() {
        use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, encode};
        let inks = vectorcraft_doc::cmyk::Inks::new(10, 10, [57, 143, 88, 29].repeat(100)).unwrap();
        let blob = ImageBlob::cmyk_tiff(&inks).unwrap();
        let raster = |draw: &dyn Fn()| {
            let (raster, mark) = (crate::images::RasterRoom::start(), DecodeMark::now());
            draw();
            mark.take().in_raster(raster)
        };
        let again_past = |failed: &DecodeFailures, room: u64| [room, room + 1].map(|room| with_decode_room(room, || failed.has_more_room()));
        let again = |failed: &DecodeFailures| again_past(failed, 500);
        let inner = with_decode_room(500, || raster(&|| assert!(crate::blobs::blob_pixmap(&blob, false).is_none())));
        let outer = with_decode_room(500, || raster(&|| inner.count_again()));
        for failed in [&inner, &outer] {
            assert!(failed.no_memory_for_inks() && failed.no_room_for(&blob));
            assert_eq!(again(failed), [false, true]);
        }
        let (key, _, _) = crate::blobs::blob_key(&blob);
        let unread = with_decode_room(500, || raster(&|| refuse_inks(&key.content)));
        assert_eq!(again(&unread), [true, true]);

        // A 16-bit TIFF of one strip takes 12 bytes a pixel, to draw and to read its inks again.
        let samples = [23_517, 49_931, 7_283, 35_117].repeat(100);
        let deep = encode(&Image::from_u16(100, 1, ChannelLayout::Cmyk, &samples).unwrap(), Format::Tiff, &EncodeOptions::default()).unwrap();
        let deep = ImageBlob::new("image/tiff", deep);
        let (key, _, _) = crate::blobs::blob_key(&deep);
        let drawn = || assert!(crate::blobs::blob_pixmap(&deep, false).is_none());
        let reread = || assert!(crate::ink::sized_key_inks(&key, Some(&deep), (100, 1), &key).is_err());
        for draw in [&drawn as &dyn Fn(), &reread] {
            let failed = with_decode_room(1_000, || raster(draw));
            assert!(failed.no_memory_for_inks());
            assert_eq!(again_past(&failed, 1_000), [false, true]);
        }
    }

    /// A raster without a CMYK image there was no room for is drawn again with the same room once
    /// another draw has kept the pixels it lacks, also when it is counted into another raster. Pixels
    /// of other images, and other pixels of the same image, don't have it drawn again.
    #[test]
    fn a_raster_without_an_image_is_drawn_again_once_the_store_has_its_pixels() {
        let blob = |black| {
            let inks = vectorcraft_doc::cmyk::Inks::new(10, 10, [91, 14, 176, black].repeat(100)).unwrap();
            ImageBlob::cmyk_tiff(&inks).unwrap()
        };
        let (image, other) = (blob(33), blob(34));
        let raster = |draw: &dyn Fn()| {
            let (raster, mark) = (crate::images::RasterRoom::start(), DecodeMark::now());
            with_decode_room(500, draw);
            mark.take().in_raster(raster)
        };
        let again = |failed: &DecodeFailures| with_decode_room(500, || failed.has_more_room());
        let draw_elsewhere = |blob: &ImageBlob| with_decode_room(u64::MAX, || crate::blobs::blob_pixmap(blob, false)).unwrap();

        let failed = raster(&|| assert!(crate::blobs::blob_pixmap(&image, false).is_none()));
        let outer = raster(&|| failed.count_again());
        assert!(failed.no_room_for(&image) && !again(&failed) && !again(&outer));
        let remaining = blob(35);
        let after_discard = raster(&|| {
            let discarded = DecodeMark::now();
            assert!(crate::blobs::blob_pixmap(&image, false).is_none());
            discarded.restore();
            assert!(crate::blobs::blob_pixmap(&remaining, false).is_none());
        });
        assert!(after_discard.no_room_for(&remaining) && !after_discard.no_room_for(&image));
        let _other = draw_elsewhere(&other);
        assert!(!again(&failed) && !again(&outer), "pixels of another image");
        let (key, pixels) = draw_elsewhere(&image);
        assert!(again(&failed) && again(&outer));
        assert!(!again(&after_discard));

        let drawn = raster(&|| assert!(crate::blobs::blob_pixmap(&image, false).is_some()));
        assert!(!drawn.any());
        let plate = crate::ink::ink_key(&key, crate::ink::Ink::K);
        let without_plate = raster(&|| refuse_inks_for_room(&plate));
        assert!(without_plate.no_room_for(&image) && !again(&without_plate), "the pixels it is drawn with");
        let _plate = crate::images::store().insert(plate, pixels);
        assert!(again(&without_plate));
    }

    /// A raster without a 16-bit CMYK TIFF past the ink limit is kept until there is more room.
    #[test]
    fn a_raster_without_a_deep_cmyk_image_past_the_limit_for_one_image_is_kept() {
        // One strip, declared and not stored: the tags, then the four depths.
        let size = 17_000u32;
        let samples = size * size * 8;
        let depths = 8 + 2 + 9 * 12 + 4;
        let tags = [
            (256u16, 4u16, 1u32, size),
            (257, 4, 1, size),
            (258, 3, 4, depths),
            (259, 3, 1, 1),
            (262, 3, 1, 5),
            (273, 4, 1, depths + 8),
            (277, 3, 1, 4),
            (278, 4, 1, size),
            (279, 4, 1, samples),
        ];
        let mut file = b"II*\0\x08\0\0\0\x09\0".to_vec();
        for (tag, kind, count, value) in tags {
            file.extend(tag.to_le_bytes().into_iter().chain(kind.to_le_bytes()));
            file.extend(count.to_le_bytes().into_iter().chain(value.to_le_bytes()));
        }
        file.extend([0; 4]);
        file.extend([16, 0].repeat(4));
        let blob = ImageBlob::new("image/tiff", file);

        // The samples and the inks made of them.
        let held = u64::from(samples) / 2 * 3;
        assert!(u64::from(samples) > vectorcraft_doc::MAX_RASTER_ALLOC);
        assert_eq!(blob.inks_memory(), Some(held));
        let fits = |limit, room| vectorcraft_doc::with_max_raster_alloc(limit, || with_decode_room(room, || crate::blobs::deep_inks_fit(&blob, 2)));
        assert!(fits(held, held));
        assert!(!fits(held, held - 1));
        assert!(!fits(held - 1, u64::MAX));

        assert_eq!(crate::images::image_known_decodable(&blob), None);
        let decodes = image_decodes();
        let failed = vectorcraft_doc::with_max_raster_alloc(held - 1, || {
            with_decode_room(held, || {
                let (raster, mark) = (crate::images::RasterRoom::start(), DecodeMark::now());
                assert!(crate::blobs::blob_pixmap(&blob, false).is_none());
                mark.take().in_raster(raster)
            })
        });
        assert!(failed.no_memory_for_inks());
        assert!(failed.no_room_for(&blob));
        assert_eq!(crate::images::image_known_decodable(&blob), None);
        assert_eq!(image_decodes(), decodes);
        assert!(!with_decode_room(held, || failed.has_more_room()));
        assert!(with_decode_room(held + 1, || failed.has_more_room()));
    }

    /// A PNG read only a row at a time whose reader's buffers fit the allowance is still read when
    /// converting its rows from its ICC profile would not fit too: its rows are drawn as they are.
    /// With room for the conversion, the rows are converted and the conversion is counted.
    #[test]
    fn a_streamed_png_is_read_when_its_profile_conversion_does_not_fit() {
        let wide = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::WIDE_GAMUT_RGB).unwrap().to_vec();
        // 16-bit RGBA, 1,620,000 bytes of samples: past both allowances, so only rows are read.
        let img = craft_image_codecs::Image::from_u16(
            450,
            450,
            craft_image_codecs::ChannelLayout::Rgba,
            &[51_400u16, 10_280, 10_280, 65_535].repeat(450 * 450),
        )
        .unwrap()
        .with_icc(Some(wide));
        let opts = craft_image_codecs::EncodeOptions { embed_icc: true, ..Default::default() };
        let png = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &opts).unwrap();
        let tight = reduction(&png, 600_000).expect("read a row at a time");
        assert!(tight.rows && !tight.convert, "the rows are not converted");
        let roomy = reduction(&png, 800_000).expect("read a row at a time");
        assert!(roomy.rows && roomy.convert, "the rows are converted");
        assert!(roomy.scratch >= tight.scratch + vectorcraft_doc::source_icc::RUN_BYTES, "the conversion is counted");
    }

    #[test]
    fn streaming_header_accepts_rgba16_above_whole_image_default() {
        // Header-only fixture: opening the stream checks declared size without allocating or
        // decoding the 1.2 GB canvas. Padding meets the decoder's compressed-size plausibility
        // bound; no rows are requested from this deliberately incomplete image.
        let (w, h) = (10_000u32, 15_000u32);
        let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
        let ihdr = [&b"IHDR"[..], &w.to_be_bytes(), &h.to_be_bytes(), &[16, 6, 0, 0, 0]].concat();
        let mut idat = b"IDAT\x78\x9c".to_vec();
        idat.resize(1_200_000, 0);
        for chunk in [&ihdr[..], &idat, b"IEND"] {
            bytes.extend((chunk.len() as u32 - 4).to_be_bytes());
            bytes.extend(chunk);
            let mut crc = flate2::Crc::new();
            crc.update(chunk);
            bytes.extend(crc.sum().to_be_bytes());
        }
        let default = craft_image_codecs::Limits { max_alloc: 1 << 30, max_pixels: 150_000_000, ..Default::default() };
        assert!(craft_image_codecs::PngDecodeRows::new_streaming(&bytes, &default).is_err());
        let rows = craft_image_codecs::PngDecodeRows::new_streaming(&bytes, &png_streaming_limits(150_000_000)).unwrap();
        assert_eq!((rows.header().width, rows.header().height), (w, h));
        assert!(rows.streamable());
        assert!(craft_image_codecs::PngDecodeRows::new_streaming(&bytes, &png_streaming_limits(149_999_999)).is_err());
    }

    #[test]
    fn streaming_reduction_does_not_retain_text_after_pixels() {
        let mut bytes = Vec::new();
        striped(8).write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png).unwrap();
        let mut chunk = b"tEXtComment\0".to_vec();
        chunk.extend(std::iter::repeat_n(b'x', 1 << 20));
        // PNG's IEEE CRC over type and payload, kept local to this fixture.
        let mut crc = u32::MAX;
        for &byte in &chunk {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xedb88320 & 0u32.wrapping_sub(crc & 1));
            }
        }
        let mut tail = ((chunk.len() - 4) as u32).to_be_bytes().to_vec();
        tail.extend(chunk);
        tail.extend((!crc).to_be_bytes());
        bytes.splice(bytes.len() - 12..bytes.len() - 12, tail);
        let limits = craft_image_codecs::Limits { max_alloc: 1 << 19, ..Default::default() };
        let mut full = craft_image_codecs::PngDecodeRows::new_streaming(&bytes, &limits).unwrap();
        assert!(full.step_stream::<craft_image_codecs::CodecError>(1, &mut || true, &mut |_, _| Ok(())).is_err());
        // The renderer stops after the pixels instead of retaining ancillary text.
        let r = Reduction { size: (8, 1), to: (4, 1), rows: true, inks: false, scratch: 0, convert: true, past: false };
        let reduced = shrunk_with_png_limits(&bytes, &r, &limits).unwrap();
        assert_eq!((reduced.width(), reduced.height()), (4, 1));
        assert!(red_at_its_coverage(&reduced));
    }

    /// The renderer's decoding through craft-image-codecs gives the pixels the image crate gave it
    /// (#778), at 8 bits a sample: the same channels and samples for PNGs of each color type and depth,
    /// GIF, WebP, TIFF and BMP, and JPEG samples within two steps (the two decoders' IDCTs round
    /// differently). The EXIF orientation is left to the caller, as before.
    #[test]
    fn decoded_pixels_are_those_the_image_crate_gave() {
        use image::{DynamicImage as D, ImageFormat as F};
        let rgba = image::RgbaImage::from_fn(13, 7, |x, y| image::Rgba([(x * 19) as u8, (y * 37) as u8, ((x + y) * 11) as u8, (x * y * 5) as u8]));
        let rgba16 = image::ImageBuffer::<image::Rgba<u16>, _>::from_fn(13, 7, |x, y| {
            image::Rgba([(x * 4_999) as u16, (y * 9_001) as u16, 300, 65_535 - (x * y) as u16])
        });
        let images = [
            D::ImageRgba8(rgba.clone()),
            D::ImageRgb8(D::ImageRgba8(rgba.clone()).to_rgb8()),
            D::ImageLuma8(D::ImageRgba8(rgba.clone()).to_luma8()),
            D::ImageLumaA8(D::ImageRgba8(rgba.clone()).to_luma_alpha8()),
            D::ImageRgba16(rgba16.clone()),
            D::ImageRgb16(D::ImageRgba16(rgba16.clone()).to_rgb16()),
            D::ImageLuma16(D::ImageRgba16(rgba16.clone()).to_luma16()),
            D::ImageLumaA16(D::ImageRgba16(rgba16).to_luma_alpha16()),
        ];
        let encoded = |img: &D, f: F| {
            let mut out = Vec::new();
            img.write_to(&mut std::io::Cursor::new(&mut out), f).ok().map(|()| out)
        };
        let mut files: Vec<(String, Vec<u8>)> = Vec::new();
        for img in &images {
            for f in [F::Png, F::Tiff, F::Bmp, F::Gif, F::WebP, F::Jpeg] {
                if let Some(bytes) = encoded(img, f) {
                    files.push((format!("{f:?} {:?}", img.color()), bytes));
                }
            }
        }
        // A palette PNG with a transparent entry and a 1-bit gray PNG, as other writers make them.
        let png = |w: u32, h: u32, depth: u8, color: u8, extra: &[&[u8]], rows: &[u8]| {
            let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
            std::io::Write::write_all(&mut z, rows).unwrap();
            let idat = [&b"IDAT"[..], &z.finish().unwrap()].concat();
            let ihdr = [&b"IHDR"[..], &w.to_be_bytes(), &h.to_be_bytes(), &[depth, color, 0, 0, 0]].concat();
            let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
            for chunk in [&ihdr[..]].into_iter().chain(extra.iter().copied()).chain([&idat[..], b"IEND"]) {
                out.extend((chunk.len() as u32 - 4).to_be_bytes());
                out.extend(chunk);
                let mut crc = flate2::Crc::new();
                crc.update(chunk);
                out.extend(crc.sum().to_be_bytes());
            }
            out
        };
        let plte: &[u8] = b"PLTE\xff\0\0\0\xff\0\0\0\xff";
        files.push(("indexed PNG".into(), png(4, 2, 8, 3, &[plte, b"tRNS\xff\0"], &[0, 0, 1, 2, 1, 0, 2, 1, 0, 0])));
        files.push(("indexed PNG, opaque".into(), png(4, 2, 8, 3, &[plte], &[0, 0, 1, 2, 1, 0, 2, 1, 0, 0])));
        files.push(("1-bit PNG".into(), png(10, 2, 1, 0, &[], &[0, 0b1010_1100, 0b0100_0000, 0, 0b0011_1111, 0b1100_0000])));
        assert!(files.len() > 20, "{}", files.len());
        for (what, bytes) in &files {
            let want = image::load_from_memory(bytes).unwrap();
            let got = decode_within_allowance(bytes).unwrap();
            let jpeg = what.starts_with("Jpeg");
            let channels = |img: &D| (img.color().has_color(), img.color().has_alpha());
            if !jpeg {
                assert_eq!(channels(&got), channels(&want), "{what}");
            }
            assert_eq!(got.color().bytes_per_pixel(), got.color().channel_count(), "{what}: 8 bits a sample");
            let (g, w) = (got.to_rgba8(), want.to_rgba8());
            assert_eq!(g.dimensions(), w.dimensions(), "{what}");
            let tolerance = if jpeg { 2 } else { 0 };
            let worst = g.as_raw().iter().zip(w.as_raw()).map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(0);
            assert!(worst <= tolerance, "{what}: samples {worst} apart");
            // Read past the allowance at reduced size, the same image is read whole first.
            let read = Reduction { size: w.dimensions(), to: w.dimensions(), rows: false, inks: false, scratch: 0, convert: true, past: false };
            let whole = shrunk(bytes, &read).unwrap();
            assert_eq!((u32::from(whole.width()), u32::from(whole.height())), w.dimensions(), "{what}");
        }
    }

    /// Opaque red beside clear black, every other column of a `w` × 1 image.
    fn striped(w: u32) -> image::RgbaImage {
        image::RgbaImage::from_fn(w, 1, |x, _| if x % 2 == 0 { image::Rgba([200, 30, 30, 255]) } else { image::Rgba([0, 0, 0, 0]) })
    }

    /// Does each pixel of `pm` hold red at its own coverage (premultiplied, within a step)?
    fn red_at_its_coverage(pm: &vello_cpu::Pixmap) -> bool {
        let m = |c: u8, a: u8| ((u16::from(c) * u16::from(a) + 127) / 255) as u8;
        pm.data().iter().all(|p| p.r.abs_diff(m(200, p.a)) <= 1 && p.g.abs_diff(m(30, p.a)) <= 1 && p.b.abs_diff(m(30, p.a)) <= 1)
    }

    /// A placed image drawn smaller keeps the color of its opaque pixels at its cut-out edges: the
    /// clear pixels beside them do not darken them.
    #[test]
    fn an_image_drawn_smaller_keeps_its_color_beside_clear_pixels() {
        let mut png = Vec::new();
        striped(8).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let pm = decode_pixmap_fit(&png, 2, 1).unwrap();
        assert_eq!((pm.width(), pm.height()), (2, 1));
        // test-lint: allow all-unguarded the pixmap has the width and height asserted above
        assert!(pm.data().iter().all(|p| p.a > 0));
        assert!(red_at_its_coverage(&pm), "{:?}", pm.data());
    }

    /// An image wider than a pixmap may be is shrunk to fit with its colors weighted by alpha the same way.
    #[test]
    fn an_image_shrunk_to_fit_a_pixmap_keeps_its_color_beside_clear_pixels() {
        let pm = decoded_pixmap(image::DynamicImage::ImageRgba8(striped(u32::from(u16::MAX) + 4465))).unwrap();
        assert_eq!(pm.width(), u16::MAX);
        assert!(red_at_its_coverage(&pm));
    }

    /// A gray image of every value, with and without alpha of every value, gets the pixels its RGBA
    /// copy gets, without that copy being made, decoded already or read from a PNG at its own size.
    #[test]
    fn a_gray_image_becomes_a_pixmap_without_an_rgba_copy() {
        let gray = image::DynamicImage::ImageLuma8(image::GrayImage::from_fn(256, 1, |x, _| image::Luma([x as u8])));
        let alpha = image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_fn(256, 256, |x, y| image::LumaA([x as u8, y as u8])));
        for img in [gray, alpha] {
            let mut png = Vec::new();
            img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
            let want = pixmap_of(img.to_rgba8()).unwrap();
            let copies = RGBA_COPIES.get();
            let read = decode_pixmap_fit(&png, want.width(), want.height()).unwrap();
            assert_eq!(RGBA_COPIES.get(), copies, "decode_pixmap_fit");
            let decoded = decoded_pixmap(img).unwrap();
            assert_eq!(RGBA_COPIES.get(), copies, "decoded_pixmap");
            for got in [read, decoded] {
                assert_eq!((got.width(), got.height()), (want.width(), want.height()));
                assert!(got.data() == want.data());
            }
        }
    }
}
