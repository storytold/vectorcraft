//! File › Open of a PSD or PSB file with its layers as objects. The import option that converts
//! layers to objects
//! (<https://helpx.adobe.com/illustrator/desktop/add-and-import-files/import-from-other-apps/photoshop-import-options.html>)
//! keeps as much of the layer structure as it can, merges the layers of a clipping mask into one
//! layer, and discards hidden layers that need merging; the rest of what this module does is
//! VectorCraft's own. Read from the layer records of the public PSD file format specification
//! (<https://www.adobe.com/devnet-apps/photoshop/fileformatashtml/>).
//!
//! Each layer becomes a layer of the document, with the layer's name, visibility, opacity and blend
//! mode, holding its pixels as an image at their place on the canvas. A layer group becomes a layer
//! whose sublayers are the group's layers (a pass-through group lets them blend with what is below
//! it; any other group is isolated). A layer mask becomes the layer's opacity mask: a gray image
//! whose outside is hidden or shown as the mask's default color says, kept and switched off when
//! the mask is disabled. A layer's opacity is multiplied by its fill opacity, except in a layer
//! that others are clipped to, whose fill opacity fades only its own pixels. Type, shape and fill
//! layers that store pixels come in as those pixels. A solid color fill layer that stores none comes
//! in as an image of its color over the canvas (an RGB, CMYK, Grayscale, Lab or HSB color), or, when
//! it has a vector mask, as that shape: a path filled with the color.
//!
//! The vector mask of any other layer or group ([`super::psdvector`]) becomes its opacity mask: the
//! mask's path, or a gray image of it combined with the layer mask, or at a density lower than 100%.
//! Densities apply to layer masks as well. A shape or fill layer that stores pixels has its vector
//! mask in them already. The mask the file stores drawn from the vector mask is used only when the
//! path can't be read, or when the layer's own mask isn't stored beside it.
//!
//! In an 8- or 16-bit CMYK file, a layer that comes in alone, stores its four ink channels and whose
//! pixels are opaque keeps its ink amounts, at the file's depth, as a CMYK image carrying the file's
//! CMYK ICC profile; so does a solid color fill drawn over the canvas in a CMYK color, at 8 bits.
//! Layers with transparency, layers whose inks take more than [`vectorcraft_doc::max_raster_alloc`],
//! layers whose inks need more memory than allowed, and the images merges make come in as RGB,
//! their inks converted through the CMYK profile the file embeds or, when it has no usable one,
//! through the color settings.
//!
//! In an RGB file, the images of the layers and of the merges carry the RGB ICC profile the file
//! embeds (image resource 1039) and keep the file's color numbers, and a fill's CMYK, Lab or
//! Grayscale color, taken as sRGB, is converted into that profile. In a Grayscale or Duotone file of
//! 8 or 16 bits they carry its gray profile: a fill's Grayscale color is in the file's numbers, and
//! any other gray of a fill is converted into the profile, which has no place for a color that isn't
//! gray. The images of layer masks carry none, and a shape that comes in as a path has a color in the
//! file's numbers converted from the profile; [`ShapeColors`] holds those of an RGB or CMYK file for the
//! color policies. A profile that is damaged, too large, or not one of the
//! file's kind of colors is left out, with a warning; images kept as inks also keep a CMYK profile that
//! only the color engine can't read, with that warning. A CMYK profile that can't convert the inks that
//! come in as RGB has a warning too. The linear colors of a 32-bit file get sRGB's curve: the profile
//! of an RGB one is that curve with the primaries and media white of the one the file embeds, and a
//! gray one has none ([`samples_profile`]). Merges, blend modes and adjustments work on the file's
//! color numbers, whatever its profile, except where a fill whose color can't be converted into the
//! profile is merged: what it is merged with is converted to sRGB first, and the image of the merge
//! carries no profile. In an 8- or 16-bit RGB file without a profile, a fill's CMYK, Lab or Grayscale
//! color keeps its sRGB numbers, and its image, and that of a merge with it, names sRGB as its space: a
//! document that the file is placed in reads only the numbers of the other images in its own RGB space.
//!
//! Layers clipped to the layer below them are merged into it as one image (named after them all,
//! joined with " + "), shown where the layer below has pixels. Layers clipped to an adjustment
//! layer, or to a fill layer drawn over the whole canvas, show over the whole canvas. A layer in a
//! blend mode VectorCraft doesn't have (Dissolve, Linear Burn, Linear Dodge, Vivid Light, Linear
//! Light, Pin Light, Hard Mix, Subtract, Divide, Darker Color, Lighter Color) is merged with the
//! layers below it in its group. A Dissolve layer's partly transparent pixels are merged as opaque
//! or transparent, opaque at the share of its pixels their transparency gives, in a fixed pattern
//! that differs from layer to layer. A layer or group in a group whose Knockout setting is 1 (read
//! as a shallow knockout) is merged with the layers below it in its group too, as the import option
//! describes: where it has pixels, they are cleared to transparency and it is drawn there at its fill
//! opacity, and its opacity fades that back toward them. In a pass-through group this is done only
//! when it and the visible layers below it are in the Normal mode. When a merge's canvases would need more
//! memory than allowed, the layer comes in alone: in the Normal mode, unclipped, or without its
//! knockout. Hidden layers are left out unless `hidden` asks for them. A hidden layer that would need
//! a merge (one in a mode VectorCraft lacks, one with a knockout in a group that changes the layers
//! below it, one that layers are clipped to, one clipped to another, an Invert, Threshold or
//! Posterize adjustment layer, or one below a merged layer) is always left out, with the layers
//! clipped to it.
//!
//! An Invert, Threshold or Posterize adjustment layer, as the import option describes for
//! adjustment layers, is merged with the visible layers below it in its group, which it changes;
//! clipped to a layer, it changes only the layers merged into that one. The rules are VectorCraft's
//! own: each color channel is taken as an 8-bit value of the RGB color the layers are drawn in,
//! Invert turns `v` into `255 − v`, Threshold makes a pixel white when the luminance of its color
//! (Rec. 709 weights on its channels read as sRGB and made linear, encoded back to 0..255) is above
//! the level and black otherwise, and Posterize maps each channel to the nearest of its evenly spaced levels, the higher
//! one on a tie. The adjusted color is composited over the color below in the layer's blend mode,
//! at its opacity times its fill opacity, through its layer mask; transparency stays as it was. One
//! with nothing visible below it in its group that draws (a layer that stores no pixels, other than
//! a solid color fill drawn over the canvas, a layer whose pixels are all transparent, or one at 0
//! opacity or 0 fill with nothing clipped to it doesn't, nor does a group of only such layers)
//! changes nothing; in a pass-through group it changes
//! what is below the group when the group is merged, and otherwise isn't applied. One that layers
//! are clipped to, and one clipped to another adjustment layer, isn't applied. One whose layer mask
//! needs more memory than allowed beside the canvases it would change isn't applied, and a clip, or
//! a merge for another layer, that it is part of goes on without it.
//!
//! Other adjustment layers, Invert, Threshold and Posterize data that can't be read (a level out of
//! range, too short, or a second adjustment block on the layer), fill layers that store no pixels and
//! whose fill or vector mask isn't read, the strokes of shapes that store no pixels, layer effects
//! that are switched on, vector masks that can't be read, the feather of masks, and the knockouts of top-level layers, of clipped layers, of layers that others are clipped
//! to and of layers in a pass-through group with a layer in another mode, and other Knockout values,
//! and adjustments whose merge, their layer mask included, needs more memory than allowed aren't applied; the warnings count them
//! and the hidden layers left out.
//!
//! With a layer comp (`layerComp`), each layer is first shown or hidden, moved and given the
//! opacity, fill opacity, blend mode and knockout the comp records for it ([`super::psdcomps`]).
//!
//! The file is untrusted: every count, length and size is checked before anything is allocated,
//! groups nest at most [`MAX_DEPTH`] deep (layers deeper than a document may nest merge into the
//! group around them, with a warning), each layer's pixels, like the canvases one step of a
//! merge holds together, must fit the memory allowed (a layer's pixels are checked alone, not
//! together with the canvases and masks held while they are read), and all the pixels decoded, the
//! canvases the merges make and the copies of the CMYK profile the images kept as inks carry must fit
//! [`TOTAL_DECODED`] times that for each chunk of them. A file has as many chunks as data of its size
//! can stand for ([`PsdSource::chunks`]), one in the web app, and past the first one the free memory is
//! checked before each allocation. A merge being tried may take that much
//! past what was read before it. What the merges that aren't made, or that a hidden layer would
//! need, decoded and made is counted apart, against the same limit. So is what is read before
//! anything is drawn, to find the layers and groups that draw nothing; once that takes more, the
//! rest are taken to draw, with a warning. The copies of the gray or RGB profile the images carry are
//! counted apart too: together they take at most the memory allowed for one image for each chunk, and the images
//! past that are converted to sRGB instead.

use std::cell::{Cell, OnceCell};
use std::collections::BTreeMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use craft_geom::{Affine, FillRule, PathData};
use image::RgbaImage;
use vectorcraft_color::blend::{blend_rgb, composite};
use vectorcraft_color::cms::{Intent, Lab, ProfileKind, lab::lab_to_srgb};
use vectorcraft_color::{BlendMode, Color, Paint as Fill};
use vectorcraft_doc::cancel;
use vectorcraft_doc::cmyk::zeroed;
use vectorcraft_doc::source::{Chunks, SPARE_MEMORY, SourceError, free_memory, need_memory};
use vectorcraft_doc::source_icc::{Scratch, neutral_srgb, rgba_in_srgb};
use vectorcraft_doc::{Appearance, Document, ImageObject, LAYER_COLORS, LayerColor, Node, NodeId, NodeKind, OpacityMask};

use super::load::{RasterImage, as_png, as_srgb_png, stored};
use super::psdcomps::{LayerComp, UNREAD_SETTINGS, layer_settings};
use super::psdread::{
    Header, Mode, Reader, Sample, TRUNCATED, Tagged, blank_sample, byte, cmyk_profile, end_sample, gray_image, ink_converter, ink_profile_note,
    layer_info, layer_samples, long_key, no_memory, row_bytes, sample, samples_profile, to_rgb,
};
use super::psdsource::{Part, PsdSource, Scan};
use super::psdvector::{Frame, Gray, MAX_COMBINED, VectorMask, readable, soften};

/// Most layer groups inside one another.
pub(super) const MAX_DEPTH: usize = 64;
/// The pixels all layers and masks decode to, merges' second readings included, and the canvases
/// the merges make may take this many times the memory allowed for one image, for each chunk of them.
const TOTAL_DECODED: u64 = 8;
/// What part of the memory allowed for one image the bits kept in [`Builder::shown`] may take: one
/// in this many.
const KEPT_SHOWN: u64 = 8;
/// Most channels one layer has (colors, transparency and masks), as many as a document may.
const MAX_CHANNELS: usize = 56;
/// The fewest bytes a layer record takes.
const MIN_RECORD: usize = 34;
const DAMAGED: &str = "the PSD file's layer records are damaged";
const OVER_ALLOWANCE: &str = "the PSD file's layers take more memory to read than allowed";
const LAYER_TOO_LARGE: &str = "a layer of the PSD file is too large to read";
/// Fixed room the TIFF writer's `estimated_size` reserves beside samples, tag payloads and strip
/// tables for an uncompressed image.
const TIFF_HEADROOM: u64 = 1 << 20;

/// The inks and their profile held with the TIFF writer's reservation and temporary profile copy:
/// samples, three profiles in all, 16 bytes per estimated strip of 1 MiB, and fixed headroom.
/// These images carry no other payloads.
pub(super) fn ink_tiff_bytes(inks: u64, profile: u64) -> u64 {
    ink_tiff_writer_bytes(inks, profile, 1)
}

/// The inks, their profile and the tag writer's temporary profile copy beside `copies` of the
/// output estimate. An uncompressed writer reserves one; a compressed writer's growing buffer
/// may hold three while reallocating.
fn ink_tiff_writer_bytes(inks: u64, profile: u64, copies: u64) -> u64 {
    let tables = (inks / TIFF_HEADROOM).saturating_add(1).saturating_mul(16);
    let output = inks.saturating_add(profile).saturating_add(tables).saturating_add(TIFF_HEADROOM);
    let held = inks.saturating_add(profile.saturating_mul(2));
    held.saturating_add(output.saturating_mul(copies))
}

#[cfg(any(test, feature = "test-access"))]
thread_local! {
    /// The layer lists imports on this thread have walked, and the most a test lets them walk
    /// before the import stops with an error.
    pub(super) static WALKS: Cell<(usize, usize)> = const { Cell::new((0, usize::MAX)) };
    /// The layer transparency planes imports on this thread have decoded for a layer's own pixels.
    pub static ALPHA_DECODES: Cell<usize> = const { Cell::new(0) };
    /// The layer transparency planes imports on this thread have decoded before anything is drawn,
    /// to find which pixels show ([`Builder::shown`]).
    pub static LOOK_DECODES: Cell<usize> = const { Cell::new(0) };
    /// The masks imports on this thread have read before anything is drawn, to find whether they
    /// hide all of their layer or group ([`Builder::masked_out`]).
    pub(super) static LOOK_MASKS: Cell<usize> = const { Cell::new(0) };
    /// Caps the first chunk of visibility scans in tests.
    pub(super) static LOOK_ALLOWANCE: Cell<u64> = const { Cell::new(u64::MAX) };
}

/// The bytes that the pixels of one chunk of a file's layers may decode to, when one image may take
/// `max_alloc`.
fn decoded_chunk(max_alloc: u64) -> u64 {
    max_alloc.saturating_mul(TOTAL_DECODED)
}

/// The error of an import whose next layer or canvas has no free memory left.
fn no_room() -> String {
    SourceError::Memory.to_string()
}

/// The keys of the tagged blocks that make a layer an adjustment layer.
const ADJUSTMENTS: [&[u8; 4]; 18] = [
    b"levl", b"curv", b"brit", b"blnc", b"hue ", b"hue2", b"selc", b"mixr", b"grdm", b"phfl", b"expA", b"vibA", b"thrs", b"nvrt", b"post", b"clrL",
    b"blwh", b"CgEd",
];

/// A layer's blend mode.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Blend {
    Mode(BlendMode),
    /// A group's Pass Through.
    Pass,
    /// A mode VectorCraft doesn't have: the layer is merged with the layers below it.
    Other(Other),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Other {
    Dissolve,
    LinearBurn,
    LinearDodge,
    VividLight,
    LinearLight,
    PinLight,
    HardMix,
    Subtract,
    Divide,
    DarkerColor,
    LighterColor,
}

impl Other {
    fn label(self) -> &'static str {
        match self {
            Other::Dissolve => "Dissolve",
            Other::LinearBurn => "Linear Burn",
            Other::LinearDodge => "Linear Dodge",
            Other::VividLight => "Vivid Light",
            Other::LinearLight => "Linear Light",
            Other::PinLight => "Pin Light",
            Other::HardMix => "Hard Mix",
            Other::Subtract => "Subtract",
            Other::Divide => "Divide",
            Other::DarkerColor => "Darker Color",
            Other::LighterColor => "Lighter Color",
        }
    }
}

/// The blend mode a record's key names (an unknown key: Normal).
fn blend(key: &[u8; 4]) -> Blend {
    use BlendMode as M;
    let mode = match key {
        b"pass" => return Blend::Pass,
        b"diss" => return Blend::Other(Other::Dissolve),
        b"lbrn" => return Blend::Other(Other::LinearBurn),
        b"lddg" => return Blend::Other(Other::LinearDodge),
        b"vLit" => return Blend::Other(Other::VividLight),
        b"lLit" => return Blend::Other(Other::LinearLight),
        b"pLit" => return Blend::Other(Other::PinLight),
        b"hMix" => return Blend::Other(Other::HardMix),
        b"fsub" => return Blend::Other(Other::Subtract),
        b"fdiv" => return Blend::Other(Other::Divide),
        b"dkCl" => return Blend::Other(Other::DarkerColor),
        b"lgCl" => return Blend::Other(Other::LighterColor),
        b"dark" => M::Darken,
        b"mul " => M::Multiply,
        b"idiv" => M::ColorBurn,
        b"lite" => M::Lighten,
        b"scrn" => M::Screen,
        b"div " => M::ColorDodge,
        b"over" => M::Overlay,
        b"sLit" => M::SoftLight,
        b"hLit" => M::HardLight,
        b"diff" => M::Difference,
        b"smud" => M::Exclusion,
        b"hue " => M::Hue,
        b"sat " => M::Saturation,
        b"colr" => M::Color,
        b"lum " => M::Luminosity,
        _ => M::Normal,
    };
    Blend::Mode(mode)
}

/// A rectangle of the canvas, in pixels: top, left, bottom, right.
#[derive(Clone, Copy, Debug, Default)]
struct Bounds {
    top: i32,
    left: i32,
    bottom: i32,
    right: i32,
}

impl Bounds {
    fn read(r: &mut Reader<'_>) -> Result<Self, String> {
        let mut v = || r.u32().map(|v| v as i32);
        Ok(Self { top: v()?, left: v()?, bottom: v()?, right: v()? })
    }
    /// Width and height (0 when empty or inverted).
    fn size(self) -> (usize, usize) {
        let side = |a: i32, b: i32| usize::try_from(i64::from(b) - i64::from(a)).unwrap_or(0);
        (side(self.left, self.right), side(self.top, self.bottom))
    }
    /// Left, top, right and bottom, the last two no less than the first.
    fn edges(self) -> [i64; 4] {
        let [left, top, right, bottom] = [self.left, self.top, self.right, self.bottom].map(i64::from);
        [left, top, right.max(left), bottom.max(top)]
    }
}

/// Where the pixels of mask `m` lie: left, top, right, bottom.
fn placed((left, top, m, _): &Gray) -> [i64; 4] {
    [*left, *top, left + i64::from(m.width()), top + i64::from(m.height())]
}

/// The place of the gray image that masks `user` and `vector` of a layer over `area` make as its
/// opacity mask: all of `area` when they hide what is outside them in part.
fn mask_art_place(user: Option<MaskInfo>, vector: Option<&VectorMask>, area: [i64; 4]) -> [i64; 4] {
    let user = user.map(|m| (m.bounds.edges(), m.outside()));
    let vector = vector.map(|v| (v.region(area), v.beyond()));
    let outside = |mask: Option<([i64; 4], u8)>| mask.map_or(255, |(_, v)| v);
    if outside(user).min(outside(vector)) != 0 && (outside(user), outside(vector)) != (255, 255) {
        return area;
    }
    match (user, vector) {
        (Some(user), Some(vector)) => overlap(user, vector),
        (Some((place, _)), None) | (None, Some((place, _))) => place,
        (None, None) => [0; 4],
    }
}

/// How many pixels the place left, top, right, bottom has.
fn pixels([left, top, right, bottom]: [i64; 4]) -> u64 {
    right.abs_diff(left).saturating_mul(bottom.abs_diff(top))
}

/// Mask `m`'s value at `x`, `y` of the canvas.
fn value_at((left, top, m, outside): &Gray, x: i64, y: i64) -> u8 {
    let inside = (*left..*left + i64::from(m.width())).contains(&x) && (*top..*top + i64::from(m.height())).contains(&y);
    if inside { m.get_pixel((x - left) as u32, (y - top) as u32).0[0] } else { *outside }
}

/// The place outside which the product of two masks is one value: that of the mask that hides
/// everything outside its own, or else one around both. Each is its place and its value outside it.
fn overlap((a, a_outside): ([i64; 4], u8), (b, b_outside): ([i64; 4], u8)) -> [i64; 4] {
    let empty = |[left, top, right, bottom]: [i64; 4]| left == right || top == bottom;
    if a_outside == 0 || empty(b) {
        a
    } else if b_outside == 0 || empty(a) {
        b
    } else {
        [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]
    }
}

/// The place that places `a` and `b` have in common, each left, top, right and bottom; one of no
/// area when there is none.
fn common(a: [i64; 4], b: [i64; 4]) -> [i64; 4] {
    let (left, top) = (a[0].max(b[0]), a[1].max(b[1]));
    [left, top, a[2].min(b[2]).max(left), a[3].min(b[3]).max(top)]
}

/// The pixels of a layer that aren't fully transparent, or those of a mask that aren't 0.
pub(super) struct Shown {
    /// The smallest place around them: left, top, right, bottom. One of no area when there are none.
    place: [i64; 4],
    /// Which pixels of `place` they are: a bit for each, by rows of [`Self::columns`] bytes, the
    /// leftmost pixel in the lowest bit. `None` when they are all of `place`.
    bits: Option<Vec<u8>>,
}

impl Shown {
    /// Every pixel of `place`.
    pub(super) fn solid(place: [i64; 4]) -> Self {
        Self { place, bits: None }
    }

    /// The pixels of `place` that `shows` gives for their column and row in it. An error when there
    /// isn't enough memory for their bits.
    pub(super) fn read([left, top, right, bottom]: [i64; 4], shows: impl Fn(usize, usize) -> bool) -> Result<Self, String> {
        let (w, rows) = ((right - left).max(0) as usize, (bottom - top).max(0) as usize);
        let (mut x0, mut y0, mut x1, mut y1, mut count) = (w, rows, 0, 0, 0u64);
        for y in 0..rows {
            for x in (0..w).filter(|&x| shows(x, y)) {
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y + 1);
                count += 1;
            }
        }
        if count == 0 {
            return Ok(Self::solid([left, top, left, top]));
        }
        let place = [left + x0 as i64, top + y0 as i64, left + x1 as i64, top + y1 as i64];
        if count == pixels(place) {
            return Ok(Self::solid(place));
        }
        let columns = Self::columns(place);
        let row = (columns.end - columns.start) as usize;
        let mut bits = zeroed::<u8>(row * (y1 - y0)).map_err(|e| e.to_string())?;
        for (y, line) in (y0..y1).zip(bits.chunks_exact_mut(row)) {
            for x in (x0..x1).filter(|&x| shows(x, y)) {
                let x = left + x as i64;
                if let Some(eight) = line.get_mut((x.div_euclid(8) - columns.start) as usize) {
                    *eight |= 1 << x.rem_euclid(8);
                }
            }
        }
        Ok(Self { place, bits: Some(bits) })
    }

    /// Are there none?
    fn is_empty(&self) -> bool {
        pixels(self.place) == 0
    }

    /// The bytes their bits take.
    fn bytes(&self) -> u64 {
        self.bits.as_ref().map_or(0, |bits| bits.len() as u64)
    }

    /// The canvas columns `place` reaches, eight pixels to one, counted from the canvas's left edge.
    /// Every place shares them, so the bits of two line up.
    fn columns([left, _, right, _]: [i64; 4]) -> Range<i64> {
        left.div_euclid(8)..(right + 7).div_euclid(8)
    }

    /// The bits of the eight pixels of column `column` in canvas row `y`, a row of `place`.
    fn eight(&self, column: i64, y: i64) -> u8 {
        let [left, top, right, _] = self.place;
        let columns = Self::columns(self.place);
        if !columns.contains(&column) {
            return 0;
        }
        match &self.bits {
            Some(bits) => bits.get(((y - top) * (columns.end - columns.start) + column - columns.start) as usize).copied().unwrap_or(0),
            None => {
                let edge = |x: i64| 1u16 << (x - column * 8).clamp(0, 8);
                (edge(right) - edge(left)) as u8
            }
        }
    }

    /// The bytes [`Self::meets`] compares at most.
    fn compared(&self, other: &Self) -> u64 {
        if self.bits.is_none() && other.bits.is_none() {
            return 0;
        }
        let place = common(self.place, other.place);
        let columns = Self::columns(place);
        columns.end.abs_diff(columns.start).saturating_mul(place[3].abs_diff(place[1]))
    }

    /// Do the two have a pixel of the canvas in common?
    pub(super) fn meets(&self, other: &Self) -> bool {
        let place = common(self.place, other.place);
        if pixels(place) == 0 {
            return false;
        }
        if self.bits.is_none() && other.bits.is_none() {
            return true;
        }
        (place[1]..place[3]).any(|y| Self::columns(place).any(|column| self.eight(column, y) & other.eight(column, y) != 0))
    }
}

/// What a layer holds besides plain pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Content {
    Pixels,
    /// A type layer: its pixels come in.
    Type,
    /// An adjustment layer: the adjustment applied (`None` for another kind, or data that can't be
    /// read, which isn't applied).
    Adjustment(Option<Adjust>),
    /// A solid color fill layer: its stored pixels, or its color over the whole canvas when it
    /// stores none, seen through its vector mask (nothing when the color or the vector mask can't be
    /// read).
    Solid(Option<Paint>),
    /// A gradient or pattern fill layer: its stored pixels, if any.
    Fill,
}

/// An adjustment the import applies.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Adjust {
    /// `nvrt`: each color channel's value `v` (0..255) becomes `255 − v`.
    Invert,
    /// `thrs`: pixels whose luminance is above the level (1..255) become white, the others black.
    Threshold(u8),
    /// `post`: each color channel takes the nearest of this many (2..255) evenly spaced levels.
    Posterize(u8),
}

impl Adjust {
    /// The adjustment of key `key` whose data is `data`; `None` when the data can't be read or its
    /// value is out of range. Invert has no data; Threshold's level and Posterize's count of levels
    /// are a 16-bit number followed by 2 bytes of padding, as psd-tools (MIT) reads them
    /// (<https://github.com/psd-tools/psd-tools>, `psd/adjustments.py`); data shorter than the 4
    /// bytes can't be read.
    fn read(key: &[u8; 4], data: &[u8]) -> Option<Self> {
        let value = || data.get(..4).map(|v| u16::from_be_bytes([v[0], v[1]]));
        match key {
            b"nvrt" => Some(Adjust::Invert),
            b"thrs" => u8::try_from(value()?).ok().filter(|&l| l >= 1).map(Adjust::Threshold),
            b"post" => u8::try_from(value()?).ok().filter(|&n| n >= 2).map(Adjust::Posterize),
            _ => None,
        }
    }

    /// Straight RGB, 0..1, adjusted. Each channel is taken as an 8-bit value. Threshold measures
    /// the sRGB relative luminance (Rec. 709 weights on the linear values), encoded back to 0..255:
    /// above the level is white, at or below it black. Posterize maps a value to the nearest of
    /// its levels `k × 255 / (n − 1)`, the higher one on a tie.
    fn apply(self, rgb: [f32; 3]) -> [f32; 3] {
        use vectorcraft_color::cms::lab::{linear_to_srgb, srgb_to_linear};
        let v = rgb.map(byte);
        match self {
            Adjust::Invert => v.map(|v| f32::from(255 - v) / 255.0),
            Adjust::Threshold(level) => {
                let lin = v.map(|v| srgb_to_linear(f32::from(v) / 255.0));
                let y = byte(linear_to_srgb(0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2]));
                [if y > level { 1.0 } else { 0.0 }; 3]
            }
            Adjust::Posterize(n) => {
                let steps = u32::from(n) - 1;
                v.map(|v| {
                    let k = (2 * u32::from(v) * steps + 255) / 510;
                    ((2 * k * 255 + steps) / (2 * steps)) as f32 / 255.0
                })
            }
        }
    }
}

/// A solid color fill layer's color.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Paint {
    /// The document's RGB numbers, 0..1.
    Rgb([f32; 3]),
    /// A Grayscale color, 0 (black) to 1: the document's own number in a gray file, sRGB in others.
    Gray(f32),
    /// sRGB, 0..1.
    Srgb([f32; 3]),
    /// Ink amounts, 0..1.
    Cmyk([f32; 4]),
}

/// A layer mask's place and its color outside it.
#[derive(Clone, Copy, Debug)]
struct MaskInfo {
    /// The channel that holds its pixels: −2, or −3 for the user mask of a layer that also stores
    /// it combined with its vector mask.
    channel: i16,
    bounds: Bounds,
    default: u8,
    disabled: bool,
    /// The mask's values, and its default color, are read inverted.
    inverted: bool,
    /// How much the mask hides where it hides: all at 255, nothing at 0.
    density: u8,
    /// The mask has a feather, which isn't applied.
    feather: bool,
}

impl MaskInfo {
    /// Stored value `v` as the mask applies it.
    fn value(&self, v: u8) -> u8 {
        soften(if self.inverted { 255 - v } else { v }, self.density)
    }

    /// The value outside the mask's pixels.
    fn outside(&self) -> u8 {
        self.value(self.default)
    }

    /// Does the mask have no pixels and hide nothing outside them?
    fn hides_nothing(&self) -> bool {
        let (w, h) = self.bounds.size();
        (w == 0 || h == 0) && self.outside() == 255
    }
}

/// What the layer mask data says beside the mask of channel −2.
#[derive(Clone, Copy, Debug)]
struct MaskExtras {
    /// The pixels of channel −2 are the vector mask drawn, combined with the user mask if any.
    rendered: bool,
    /// The user mask on its own (channel −3), when channel −2 holds it combined.
    user: Option<MaskInfo>,
    /// The vector mask's density, and whether it has a feather.
    density: u8,
    feather: bool,
}

impl Default for MaskExtras {
    fn default() -> Self {
        Self { rendered: false, user: None, density: 255, feather: false }
    }
}

/// One layer record: a layer, or a group's opening or closing divider.
struct Record<'a> {
    name: String,
    bounds: Bounds,
    /// Channel id (−1 transparency, −2 the layer mask, −3 the user mask alone, 0.. the colors) and
    /// its data, compression method first.
    channels: Vec<(i16, Part<'a>)>,
    blend: Blend,
    /// The layer's opacity, 0..1.
    opacity: f32,
    /// Its fill opacity, 0..1.
    fill: f32,
    clipped: bool,
    hidden: bool,
    /// The layer mask: once [`Self::settle_masks`] has run, without the vector mask.
    mask: Option<MaskInfo>,
    mask_extras: MaskExtras,
    /// The section divider type: 0 a layer, 1 or 2 a group (open or closed in the panel), 3 the
    /// end of a group (the record below its layers).
    divider: u32,
    content: Content,
    effects: bool,
    /// Its vector mask block (`vmsk` or `vsms`), until [`Self::settle_masks`] reads it.
    vector_data: Option<Part<'a>>,
    /// How far a layer comp moves the vector mask, in pixels.
    vector_shift: (f64, f64),
    /// The vector mask that isn't in the layer's pixels already ([`Self::settle_masks`]).
    vector: Option<VectorMask>,
    /// The vector mask can't be read, and nothing the file stores shows it.
    unread_vector: bool,
    /// The layer mask holds the vector mask's pixels too.
    combined: bool,
    /// A shape's stroke is switched on (`vstk`).
    stroke: bool,
    /// A shape's fill is switched off (`vstk`).
    unfilled: bool,
    /// The Knockout setting's byte (`knko`): 0 none, 1 a shallow knockout. Any other value isn't
    /// applied.
    knockout: u8,
    /// Its `shmd` (metadata setting) block, which holds its settings for the layer comps; read only
    /// when a comp is applied ([`with_comp`]). `None` when the record has no such block, an error
    /// when the block runs past the record's extra data.
    shmd: Option<Result<Part<'a>, ()>>,
    /// Whether rows of the channels read so far end early ([`Builder::samples`]).
    short_rows: Cell<bool>,
}

/// The layer records of `info` (the layer count, the records, then their channels' data).
fn records<'a>(info: &Part<'a>, psb: bool) -> Result<Vec<Record<'a>>, String> {
    let mut r = info.scan();
    let count = usize::from((r.u16()? as i16).unsigned_abs());
    if count.saturating_mul(MIN_RECORD) as u64 > info.len() {
        return Err(DAMAGED.into());
    }
    let mut heads = Vec::with_capacity(count);
    for _ in 0..count {
        heads.push(record(&mut r, psb)?);
    }
    let mut out = Vec::with_capacity(count);
    for (mut rec, lengths) in heads {
        rec.channels = lengths.into_iter().map(|(id, n)| r.part(n).map(|d| (id, d))).collect::<Result<_, _>>()?;
        out.push(rec);
    }
    Ok(out)
}

/// One record, with the lengths of its channels' data (which follows every record).
fn record<'a>(r: &mut Scan<'a>, psb: bool) -> Result<(Record<'a>, Vec<(i16, u64)>), String> {
    let bounds = Bounds::read(&mut Reader::new(&r.array::<16>()?))?;
    let n = usize::from(r.u16()?);
    if n > MAX_CHANNELS {
        return Err(DAMAGED.into());
    }
    let mut lengths = Vec::with_capacity(n);
    for _ in 0..n {
        let id = r.u16()? as i16;
        lengths.push((id, r.length(psb)?));
    }
    if &r.array::<4>()? != b"8BIM" {
        return Err(DAMAGED.into());
    }
    let blend = blend(&r.array()?);
    let opacity = f32::from(r.u8()?) / 255.0;
    let clipped = r.u8()? != 0;
    // Bit 1: hidden.
    let hidden = r.u8()? & 2 != 0;
    r.u8()?;
    let len = r.length(false)?;
    let place = r.rest().sub(0, len)?;
    let extra = r.take(usize::try_from(len).map_err(|_| TRUNCATED)?)?;
    let mut rec = Record {
        name: String::new(),
        bounds,
        channels: vec![],
        blend,
        opacity,
        fill: 1.0,
        clipped,
        hidden,
        mask: None,
        mask_extras: MaskExtras::default(),
        divider: 0,
        content: Content::Pixels,
        effects: false,
        vector_data: None,
        vector_shift: (0.0, 0.0),
        vector: None,
        unread_vector: false,
        combined: false,
        stroke: false,
        unfilled: false,
        knockout: 0,
        shmd: None,
        short_rows: Cell::new(false),
    };
    rec.read_extra(extra, &place, psb)?;
    Ok((rec, lengths))
}

impl<'a> Record<'a> {
    /// The layer mask, blending ranges, name and tagged blocks after the record's fixed part. A
    /// damaged mask, blending ranges or name is an error; a damaged tagged block keeps what was
    /// read before it. `place` is where `extra` is in the file, for the blocks that are read later.
    fn read_extra(&mut self, extra: &[u8], place: &Part<'a>, psb: bool) -> Result<(), String> {
        let damaged = |_| DAMAGED.to_string();
        let mut e = Reader::new(extra);
        let mask = e.section(false).map_err(damaged)?;
        self.mask = match mask_info(mask) {
            Some((info, extras)) => {
                self.mask_extras = extras;
                Some(info)
            }
            None if mask.is_empty() => None,
            None => return Err(DAMAGED.into()),
        };
        // The blending ranges.
        e.section(false).map_err(damaged)?;
        // A Pascal string padded to a multiple of 4 bytes, length byte included, in the system's
        // encoding (its Unicode name follows in `luni`), read as Mac Roman as psd-tools (MIT) reads
        // it: <https://github.com/psd-tools/psd-tools>, `psd/layer_and_mask.py`.
        let n = usize::from(e.u8().map_err(damaged)?);
        let name = e.take(n).map_err(damaged)?;
        self.name = name.iter().map(|&b| craft_codepage::windows_byte(craft_codepage::MAC_ROMAN_CODE_PAGE, b)).collect();
        e.take((4 - (n + 1) % 4) % 4).map_err(damaged)?;
        // Effects in a descriptor (`lfx2`, `lmfx`) say whether they are switched on; the older
        // `lrFX` block is counted whenever it is there.
        let (mut effects, mut old_effects) = (None, false);
        // Whether an adjustment block has been read.
        let mut adjusted = false;
        while e.rest().len() >= 8 {
            let (Ok(signature), Ok(key)) = (e.array::<4>(), e.array::<4>()) else { break };
            if !matches!(&signature, b"8BIM" | b"8B64") {
                break;
            }
            let Ok(data) = e.section(psb && long_key(&key)) else {
                if &key == b"shmd" {
                    self.shmd = Some(Err(()));
                }
                break;
            };
            let end = extra.len() - e.rest().len();
            let in_file = || place.sub((end - data.len()) as u64, data.len() as u64);
            match &key {
                b"luni" => {
                    if let Some(name) = unicode(data) {
                        self.name = name;
                    }
                }
                b"lsct" | b"lsdk" => {
                    if let Some(t) = data.get(..4) {
                        self.divider = u32::from_be_bytes([t[0], t[1], t[2], t[3]]);
                    }
                    if data.get(4..8) == Some(b"8BIM")
                        && let Some(Ok(key)) = data.get(8..12).map(<[u8; 4]>::try_from)
                    {
                        self.blend = blend(&key);
                    }
                }
                b"iOpa" => self.fill = data.first().map_or(1.0, |&v| f32::from(v) / 255.0),
                b"TySh" | b"tySh" => self.content = Content::Type,
                b"SoCo" => self.content = Content::Solid(solid_color(data)),
                b"GdFl" | b"PtFl" => self.content = Content::Fill,
                // A shape's fill: the key of a fill layer's block, then that block's data.
                b"vscg" => match data.first_chunk() {
                    Some(b"SoCo") => self.content = Content::Solid(solid_color(data)),
                    _ => self.content = Content::Fill,
                },
                b"vstk" => {
                    self.stroke = switches(data, b"strokeEnabledbool").any(|on| on);
                    self.unfilled = switches(data, b"fillEnabledbool").any(|on| !on);
                }
                b"lfx2" | b"lmfx" => effects = Some(effects == Some(true) || effects_on(data)),
                b"lrFX" => old_effects = true,
                b"vmsk" | b"vsms" => self.vector_data = Some(in_file()?),
                b"knko" => self.knockout = data.first().copied().unwrap_or(0),
                b"shmd" => self.shmd = Some(Ok(in_file()?)),
                // A second adjustment block, with other blocks between them or not, makes the
                // layer's adjustment unreadable.
                k if ADJUSTMENTS.contains(&k) => {
                    let again = std::mem::replace(&mut adjusted, true);
                    self.content = Content::Adjustment(Adjust::read(k, data).filter(|_| !again));
                }
                _ => {}
            }
            // Some writers pad blocks further: skip to the next signature.
            for _ in 0..3 {
                if e.rest().is_empty() || e.rest().starts_with(b"8BIM") || e.rest().starts_with(b"8B64") {
                    break;
                }
                let _ = e.take(1);
            }
        }
        self.effects = effects.unwrap_or(old_effects);
        Ok(())
    }

    /// Does the record store no pixels (bounds of no area, or no color channel)?
    fn stores_nothing(&self) -> bool {
        let (w, h) = self.bounds.size();
        w == 0 || h == 0 || !self.channels.iter().any(|(id, _)| *id >= 0)
    }

    /// The data of channel `id`.
    fn channel(&self, id: i16) -> Option<&Part<'a>> {
        self.channels.iter().find(|(c, _)| *c == id).map(|(_, data)| data)
    }

    /// Tell the layer's user mask and its vector mask apart. The vector mask, moved as
    /// [`Self::vector_shift`] says, is read into [`Self::vector`], and [`Self::mask`] is left with
    /// the user mask. A shape or fill layer that stores pixels has its vector mask in them. When the
    /// two can't be told apart, or the path can't be read, the mask the file stores combined stays
    /// in [`Self::mask`]. `frame` holds the canvas, and `allowance` is what [`VectorMask::read`]
    /// takes it for.
    fn settle_masks(&mut self, frame: Frame, allowance: &mut usize) {
        let Some(data) = self.vector_data.take() else { return };
        let MaskExtras { rendered, user, density, feather } = self.mask_extras;
        let rendered = rendered && self.mask.is_some() && self.channel(-2).is_some();
        // The user mask, when it can be told from the combined one: its place and its pixels are
        // both stored, or neither is.
        let own = match user {
            _ if !rendered => Some(self.mask),
            Some(m) if m.hides_nothing() => Some(None),
            Some(m) if self.channel(-3).is_some() => Some(Some(m)),
            None if self.channel(-3).is_none() => Some(None),
            _ => None,
        };
        let in_pixels = matches!(self.content, Content::Solid(_) | Content::Fill) && !self.stores_nothing();
        if let (Some(own), true) = (own, in_pixels) {
            self.mask = own;
            return;
        }
        let read = own.and_then(|own| {
            let vector = VectorMask::read(&data.bytes().ok()?, Frame { shift: self.vector_shift, ..frame }, density, allowance);
            Some((own, vector.ok()?))
        });
        if let Some((own, vector)) = read {
            self.mask = own;
            self.vector = vector;
            return;
        }
        // The combined mask stands for both, unless the user mask's switch turns it off.
        self.combined = rendered;
        self.unread_vector = !in_pixels && !self.mask.is_some_and(|m| rendered && !m.disabled);
        if let Some(m) = self.mask.as_mut().filter(|_| rendered) {
            m.feather |= feather;
        }
    }

    /// The masks that are switched on (or off, when not `on`): the user mask with its data, and the
    /// vector mask.
    fn masks(&self, on: bool) -> (Option<(MaskInfo, &Part<'a>)>, Option<&VectorMask>) {
        let user = self.mask.filter(|m| m.disabled != on).and_then(|m| Some((m, self.channel(m.channel)?)));
        (user, self.vector.as_ref().filter(|v| v.disabled != on))
    }

    /// Does a mask that is switched on have a feather, which isn't applied?
    fn feathered(&self) -> bool {
        let (user, vector) = self.masks(true);
        user.is_some_and(|(m, _)| m.feather) || (vector.is_some() && self.mask_extras.feather)
    }

    /// Does the layer's fill, when it stores no pixels, have a shape (a vector mask that is switched
    /// on), or no fill at all?
    fn shaped(&self) -> bool {
        self.unread_vector || self.combined || self.unfilled || self.vector.as_ref().is_some_and(|v| !v.disabled)
    }

    /// Is the layer a fill drawn from its color over the whole canvas, seen through its vector mask
    /// if it has one (a solid color fill that stores no pixels)?
    fn color_over_canvas(&self) -> bool {
        matches!(self.content, Content::Solid(Some(_))) && self.stores_nothing() && !self.unread_vector && !self.unfilled
    }

    /// The adjustment the layer applies, if it is an adjustment layer of a kind the import applies.
    fn adjust(&self) -> Option<Adjust> {
        match self.content {
            Content::Adjustment(a) => a,
            _ => None,
        }
    }

    /// Does the layer cover the whole canvas without drawing (an adjustment layer, or a fill that
    /// stores no pixels, has no shape and isn't drawn from its color)? Layers clipped to it
    /// show over the whole canvas.
    fn covers_without_drawing(&self) -> bool {
        match self.content {
            Content::Adjustment(_) => true,
            Content::Solid(None) | Content::Fill => self.stores_nothing() && !self.shaped(),
            _ => false,
        }
    }

    /// Does the layer draw nothing (an adjustment layer, or one that stores no pixels and isn't a
    /// fill drawn from its color over the canvas; see [`Builder::image`])?
    fn draws_nothing(&self) -> bool {
        self.covers_without_drawing() || (self.stores_nothing() && !self.color_over_canvas())
    }

    /// Is the layer a fill that stores no pixels, has a shape and isn't drawn (a gradient or pattern,
    /// a color or a vector mask that can't be read, or a shape without a fill)?
    fn undrawn_shape(&self) -> bool {
        matches!(self.content, Content::Solid(_) | Content::Fill) && self.stores_nothing() && self.shaped() && !self.color_over_canvas()
    }
}

/// The values of a descriptor's switches named `key`, which ends in their type, `bool`: one byte
/// follows it.
fn switches<'d>(data: &'d [u8], key: &'static [u8]) -> impl Iterator<Item = bool> + 'd {
    data.windows(key.len() + 1).filter(move |w| w.starts_with(key)).filter_map(|w| w.last().map(|&v| v != 0))
}

/// Does an effects descriptor (`lfx2`, `lmfx`) have its master switch on and an effect switched on?
/// Read as psd-tools (MIT) reads them, a missing switch being off: `masterFXSwitch` and each
/// effect's `enab` (<https://github.com/psd-tools/psd-tools>, `api/effects.py`).
fn effects_on(data: &[u8]) -> bool {
    switches(data, b"masterFXSwitchbool").any(|on| on) && switches(data, b"enabbool").any(|on| on)
}

/// The layer mask data: the mask of channel −2 (its place, default color, disabled flag (bit 1) and
/// invert flag (bit 2)), whether its pixels are drawn from the vector mask (bit 3), the user mask on
/// its own, and the density and feather of both (bit 4). The user mask comes before the densities
/// when both are there, as the MIT-licensed psd-tools reads them
/// (<https://github.com/psd-tools/psd-tools>, `psd/layer_and_mask.py`), or after them, as the file
/// format specification lists them: the order that takes up the data and gives the user mask a
/// default color of 0 or 255.
fn mask_info(data: &[u8]) -> Option<(MaskInfo, MaskExtras)> {
    /// Where the fields after the mask's place, default color and flags begin.
    const FIELDS: usize = 18;
    let (info, flags) = mask_place(data, -2)?;
    let (softness, user_at) = if flags & 16 == 0 {
        (Softness::default(), Some(FIELDS))
    } else {
        // Only padding to a multiple of 4 follows the last field.
        let ends = |end: usize| data.len().checked_sub(end).is_some_and(|pad| pad < 4);
        let plausible = |user_at: usize| data.get(user_at + 1).is_some_and(|v| matches!(v, 0 | 255));
        let near = Softness::read(data, FIELDS);
        let alone = near.filter(|&(_, end)| ends(end)).map(|(s, _)| (s, None));
        let user_last = near.filter(|&(_, end)| ends(end + FIELDS)).map(|(s, end)| (s, Some(end)));
        let user_first = Softness::read(data, 2 * FIELDS).filter(|&(_, end)| ends(end)).map(|(s, _)| (s, Some(FIELDS)));
        let sound = |order: &(Softness, Option<usize>)| order.1.is_some_and(plausible);
        alone.or(user_first.filter(sound)).or(user_last.filter(sound)).or(user_first).or(user_last).unwrap_or_default()
    };
    let user = user_at.and_then(|at| {
        // Its flags and default color come before its place here.
        let fields = data.get(at..at.checked_add(FIELDS)?)?;
        let (head, place) = fields.split_at(2);
        mask_place(&[place, &[head[1], head[0]]].concat(), -3)
    });
    let user = user.map(|(m, _)| MaskInfo { density: softness.user.0, feather: softness.user.1, ..m });
    let rendered = flags & 8 != 0;
    // The user mask's density doesn't apply to the vector mask in the combined pixels.
    let info = MaskInfo { density: if rendered { 255 } else { softness.user.0 }, feather: softness.user.1, ..info };
    Some((info, MaskExtras { rendered, user, density: softness.vector.0, feather: softness.vector.1 }))
}

/// A mask's place, default color and flags, read from the start of `data`, for the pixels of
/// `channel`.
fn mask_place(data: &[u8], channel: i16) -> Option<(MaskInfo, u8)> {
    let mut r = Reader::new(data);
    let bounds = Bounds::read(&mut r).ok()?;
    let default = r.u8().ok()?;
    let flags = r.u8().ok()?;
    let info = MaskInfo { channel, bounds, default, disabled: flags & 2 != 0, inverted: flags & 4 != 0, density: 255, feather: false };
    Some((info, flags))
}

/// The density of a layer's user mask and vector mask, and whether each has a feather.
#[derive(Clone, Copy, Debug)]
struct Softness {
    user: (u8, bool),
    vector: (u8, bool),
}

impl Default for Softness {
    fn default() -> Self {
        Self { user: (255, false), vector: (255, false) }
    }
}

impl Softness {
    /// Read from `at` in the layer mask data, with where they end: a byte whose bits 0 to 3 say
    /// which of the user mask's density and feather and the vector mask's follow it (a byte for a
    /// density, a double for a feather).
    fn read(data: &[u8], at: usize) -> Option<(Self, usize)> {
        let mut r = Reader::new(data.get(at..)?);
        let given = r.u8().ok()?;
        let mut mask = |density: u8, feather: u8| -> Option<(u8, bool)> {
            Some((if given & density == 0 { 255 } else { r.u8().ok()? }, given & feather != 0 && f64::from_be_bytes(r.array().ok()?) > 0.0))
        };
        let (user, vector) = (mask(1, 2)?, mask(4, 8)?);
        Some((Self { user, vector }, data.len() - r.rest().len()))
    }
}

/// A `luni` block's name: a count of UTF-16 units, then the units.
fn unicode(data: &[u8]) -> Option<String> {
    let mut r = Reader::new(data);
    let n = usize::try_from(r.u32().ok()?).ok()?;
    let units: Vec<u16> = r.take(n.checked_mul(2)?).ok()?.as_chunks::<2>().0.iter().map(|u| u16::from_be_bytes(*u)).collect();
    Some(String::from_utf16_lossy(&units).trim_end_matches('\0').to_string())
}

/// Whether red, green and blue are one gray: the same at 8 bits, or less than half a step of 8 bits
/// apart. A neutral color converted from Lab or inks has channels that differ slightly, and 8 bits
/// can round those apart.
fn is_neutral([r, g, b]: [f32; 3]) -> bool {
    let same = byte(r) == byte(g) && byte(g) == byte(b);
    same || r.max(g).max(b) - r.min(g).min(b) < 0.5 / 255.0
}

/// The color of a solid color fill layer's descriptor, from the values after its color keys: red,
/// green and blue (0..255, or 0..1 in the `redFloat` keys), cyan, magenta, yellow and black (0..100
/// percent ink), gray (0..100 percent black), Lab (L 0..100, a and b) or hue (degrees), saturation
/// and brightness (0..100). `None` for a color in another model.
fn solid_color(data: &[u8]) -> Option<Paint> {
    // A key, then `doub` and a double, or `UntF`, a unit and a double.
    let value = |key: &[u8]| -> Option<f64> {
        let at = data.windows(key.len()).position(|w| w == key)? + key.len();
        let at = match data.get(at..at + 4)? {
            b"doub" => at + 4,
            b"UntF" => at + 8,
            _ => return None,
        };
        let v = f64::from_be_bytes(data.get(at..at + 8)?.try_into().ok()?);
        v.is_finite().then_some(v)
    };
    let unit = |v: f64| v.clamp(0.0, 1.0) as f32;
    let rgb = |keys: [&[u8]; 3], scale: f64| -> Option<[f32; 3]> {
        Some([unit(value(keys[0])? / scale), unit(value(keys[1])? / scale), unit(value(keys[2])? / scale)])
    };
    if let Some(c) = rgb([b"Rd  ", b"Grn ", b"Bl  "], 255.0).or_else(|| rgb([b"redFloat", b"greenFloat", b"blueFloat"], 1.0)) {
        return Some(Paint::Rgb(c));
    }
    if let (Some(c), Some(m), Some(y), Some(k)) = (value(b"Cyn "), value(b"Mgnt"), value(b"Ylw "), value(b"Blck")) {
        return Some(Paint::Cmyk([c, m, y, k].map(|v| unit(v / 100.0))));
    }
    if let Some(g) = value(b"Gry ") {
        return Some(Paint::Gray(unit(1.0 - g / 100.0)));
    }
    if let (Some(l), Some(a), Some(b)) = (value(b"Lmnc"), value(b"A   "), value(b"B   ")) {
        let [r, g, b] = lab_to_srgb(Lab { l: l as f32, a: a as f32, b: b as f32 });
        return Some(Paint::Srgb([r, g, b].map(|v| v.clamp(0.0, 1.0))));
    }
    let (h, s, b) = (value(b"H   ")?, value(b"Strt")?, value(b"Brgh")?);
    Some(Paint::Rgb(hsb(h, unit(s / 100.0), unit(b / 100.0))))
}

/// Hue `h` (degrees), saturation `s` and brightness `b` (0..1) as RGB.
fn hsb(h: f64, s: f32, b: f32) -> [f32; 3] {
    let h = (h.rem_euclid(360.0) / 60.0) as f32;
    let f = |n: f32| {
        let k = (n + h) % 6.0;
        b - b * s * k.min(4.0 - k).clamp(0.0, 1.0)
    };
    [f(5.0), f(3.0), f(1.0)]
}

/// The layer tree: records in the order the file stores them, bottom first.
pub(super) enum Item {
    Layer(usize),
    /// A group's record and its layers.
    Group(usize, Vec<Item>),
}

/// The layers of the group of record `g`, looked for in `items` and the groups inside them.
fn find_group(items: &[Item], g: usize) -> Option<&[Item]> {
    items.iter().find_map(|item| match item {
        Item::Group(i, children) if *i == g => Some(children.as_slice()),
        Item::Group(_, children) => find_group(children, g),
        Item::Layer(_) => None,
    })
}

/// The records of `items`: those that show, then those that are hidden, as `hidden` says of each
/// record, or in a hidden group.
pub(super) fn shown_first(items: &[Item], hidden: &dyn Fn(usize) -> bool) -> Vec<usize> {
    fn sort(items: &[Item], hidden: &dyn Fn(usize) -> bool, within_hidden: bool, sorted: &mut [Vec<usize>; 2]) {
        for item in items {
            let (i, children) = match item {
                Item::Layer(i) => (*i, &[][..]),
                Item::Group(i, children) => (*i, children.as_slice()),
            };
            let unseen = within_hidden || hidden(i);
            let [shown, rest] = sorted;
            if unseen {
                rest.push(i)
            } else {
                shown.push(i)
            }
            sort(children, hidden, unseen, sorted);
        }
    }
    let mut sorted = [vec![], vec![]];
    sort(items, hidden, false, &mut sorted);
    sorted.concat()
}

fn tree(records: &[Record<'_>]) -> Result<Vec<Item>, String> {
    let mut stack: Vec<Vec<Item>> = vec![vec![]];
    for (i, rec) in records.iter().enumerate() {
        match rec.divider {
            3 => {
                if stack.len() > MAX_DEPTH {
                    return Err("the PSD file's layer groups are nested too deeply".into());
                }
                stack.push(vec![]);
            }
            1 | 2 => {
                // A group without its end divider holds nothing.
                let children = if stack.len() > 1 { stack.pop().unwrap_or_default() } else { vec![] };
                if let Some(top) = stack.last_mut() {
                    top.push(Item::Group(i, children));
                }
            }
            _ => {
                if let Some(top) = stack.last_mut() {
                    top.push(Item::Layer(i));
                }
            }
        }
    }
    // Groups the file never closes: their layers join the group around them.
    while stack.len() > 1 {
        let inner = stack.pop().unwrap_or_default();
        if let Some(top) = stack.last_mut() {
            top.extend(inner);
        }
    }
    Ok(stack.pop().unwrap_or_default())
}

/// Straight RGBA, 0..1, at `left`, `top` on the canvas.
#[derive(Clone, Default)]
struct Canvas {
    left: i64,
    top: i64,
    width: usize,
    height: usize,
    px: Vec<[f32; 4]>,
    /// Its colors are sRGB in a file whose other colors are numbers of its profile, or RGB numbers without
    /// one: a fill that can't be converted into them ([`Builder::srgb_fill`]), or a merge with one.
    srgb: bool,
    /// The place of the canvas (its left, top, right and bottom) around its colors that are inks
    /// converted to RGB ([`Builder::drawn_from_inks`]), if it has any.
    inks: Option<[i64; 4]>,
}

/// Is `x`, `y` of the canvas in `place`, a left, top, right and bottom?
fn within([left, top, right, bottom]: [i64; 4], x: i64, y: i64) -> bool {
    (left..right).contains(&x) && (top..bottom).contains(&y)
}

/// `place`, a left, top, right and bottom, grown around the pixel at `x`, `y` of the canvas.
fn reach(place: &mut Option<[i64; 4]>, x: i64, y: i64) {
    let [left, top, right, bottom] = place.unwrap_or([x, y, x, y]);
    *place = Some([left.min(x), top.min(y), right.max(x + 1), bottom.max(y + 1)]);
}

impl Canvas {
    fn from_image(left: i64, top: i64, img: &RgbaImage) -> Self {
        let px = img.pixels().map(|p| p.0.map(|v| f32::from(v) / 255.0)).collect();
        Self { left, top, width: img.width() as usize, height: img.height() as usize, px, srgb: false, inks: None }
    }
    /// Can the color at `x`, `y` of the canvas be an ink's ([`Self::inks`])?
    fn inked(&self, x: i64, y: i64) -> bool {
        self.inks.is_some_and(|place| within(place, x, y))
    }
    /// The place around the painted pixels in [`Self::inks`].
    fn painted_inks(&self) -> Option<[i64; 4]> {
        let painted = |x: i64, y: i64| self.get(x, y).is_some_and(|p| p[3] > 0.0);
        let [left, top, right, bottom] = self.inks?;
        // Each side moves in to the first painted pixel: at once where the place is all painted.
        let top = (top..bottom).find(|&y| (left..right).any(|x| painted(x, y)))?;
        let bottom = (top..bottom).rfind(|&y| (left..right).any(|x| painted(x, y)))? + 1;
        let left = (left..right).find(|&x| (top..bottom).any(|y| painted(x, y)))?;
        let right = (left..right).rfind(|&x| (top..bottom).any(|y| painted(x, y)))? + 1;
        Some([left, top, right, bottom])
    }
    /// Its left, top, right and bottom.
    fn edges(&self) -> [i64; 4] {
        [self.left, self.top, self.left + self.width as i64, self.top + self.height as i64]
    }
    fn get(&self, x: i64, y: i64) -> Option<[f32; 4]> {
        let (x, y) = (usize::try_from(x - self.left).ok()?, usize::try_from(y - self.top).ok()?);
        if x >= self.width || y >= self.height {
            return None;
        }
        self.px.get(y * self.width + x).copied()
    }
    /// Returns the canvas as an image cropped to its painted pixels after checking room for it.
    /// Returns `None` when nothing is painted.
    fn to_image(&self, check: impl FnOnce(u64) -> Result<(), String>) -> Result<Option<(i64, i64, RgbaImage)>, String> {
        let painted = |x: usize, y: usize| self.px.get(y * self.width + x).is_some_and(|p| p[3] > 0.0);
        let mut rows = (0..self.height).filter(|&y| (0..self.width).any(|x| painted(x, y)));
        let Some(y0) = rows.next() else { return Ok(None) };
        let y1 = rows.next_back().unwrap_or(y0);
        let mut cols = (0..self.width).filter(|&x| (y0..=y1).any(|y| painted(x, y)));
        let Some(x0) = cols.next() else { return Ok(None) };
        let x1 = cols.next_back().unwrap_or(x0);
        let (w, h) = (x1 - x0 + 1, y1 - y0 + 1);
        check(16 * self.px.len() as u64 + 4 * w as u64 * h as u64)?;
        let img = RgbaImage::from_fn(w as u32, h as u32, |x, y| {
            let p = self.px.get((y0 + y as usize) * self.width + x0 + x as usize).copied().unwrap_or_default();
            image::Rgba(p.map(byte))
        });
        Ok(Some((self.left + x0 as i64, self.top + y0 as i64, img)))
    }
}

/// The blend function of a mode VectorCraft doesn't have, on straight RGB.
fn blend_other(mode: Other, b: [f32; 3], s: [f32; 3]) -> [f32; 3] {
    let each = |f: fn(f32, f32) -> f32| [0, 1, 2].map(|i| f(b[i].clamp(0.0, 1.0), s[i].clamp(0.0, 1.0)).clamp(0.0, 1.0));
    // Darker and Lighter Color compare the total of the channel values.
    let total = |c: [f32; 3]| c[0] + c[1] + c[2];
    let burn = |b: f32, s: f32| blend_rgb(BlendMode::ColorBurn, [b; 3], [s; 3])[0];
    let dodge = |b: f32, s: f32| blend_rgb(BlendMode::ColorDodge, [b; 3], [s; 3])[0];
    match mode {
        // Dissolve's pixels are opaque or transparent (`coverage`); the opaque ones replace.
        Other::Dissolve => s,
        Other::LinearBurn => each(|b, s| b + s - 1.0),
        Other::LinearDodge => each(|b, s| b + s),
        Other::VividLight => [0, 1, 2].map(|i| {
            let (b, s) = (b[i].clamp(0.0, 1.0), s[i].clamp(0.0, 1.0));
            if s <= 0.5 { burn(b, 2.0 * s) } else { dodge(b, 2.0 * s - 1.0) }
        }),
        Other::LinearLight => each(|b, s| b + 2.0 * s - 1.0),
        Other::PinLight => each(|b, s| if s <= 0.5 { b.min(2.0 * s) } else { b.max(2.0 * s - 1.0) }),
        Other::HardMix => each(|b, s| if b + s >= 1.0 { 1.0 } else { 0.0 }),
        Other::Subtract => each(|b, s| b - s),
        Other::Divide => each(|b, s| if s <= 0.0 { if b <= 0.0 { 0.0 } else { 1.0 } } else { b / s }),
        Other::DarkerColor => {
            if total(s) < total(b) {
                s
            } else {
                b
            }
        }
        Other::LighterColor => {
            if total(s) > total(b) {
                s
            } else {
                b
            }
        }
    }
}

/// Source-over compositing of straight `s` onto straight `b` in `mode`, as
/// [`vectorcraft_color::blend::composite`] does for the modes it has.
fn over(mode: Blend, b: [f32; 4], s: [f32; 4]) -> [f32; 4] {
    let other = match mode {
        Blend::Mode(m) => return composite(m, b, s),
        Blend::Pass => return composite(BlendMode::Normal, b, s),
        Blend::Other(o) => o,
    };
    let (ab, a) = (b[3].clamp(0.0, 1.0), s[3].clamp(0.0, 1.0));
    let ao = a + ab * (1.0 - a);
    if ao <= 0.0 {
        return [0.0; 4];
    }
    let mixed = blend_other(other, [b[0], b[1], b[2]], [s[0], s[1], s[2]]);
    let c = |i: usize| ((1.0 - ab) * s[i] + ab * mixed[i]) * a + (1.0 - a) * ab * b[i];
    [c(0) / ao, c(1) / ao, c(2) / ao, ao]
}

/// What one entry of a layer list becomes: a layer of the document.
struct Unit<'i> {
    name: String,
    visible: bool,
    opacity: f32,
    blend: Blend,
    /// The record whose layer mask the layer takes.
    mask_of: Option<usize>,
    /// The record the layer comes from (each record has its own Dissolve pattern).
    record: usize,
    body: Body<'i>,
    /// While layers are clipped to it: how its merged canvas is shaped.
    clip: Option<Clip>,
    /// Layers are clipped to it, merged into it or not.
    base: bool,
}

impl Unit<'_> {
    /// Is it what a merge of layers in modes VectorCraft lacks made: one image, visible, at full
    /// opacity in the Normal mode, without a mask?
    fn is_merge(&self) -> bool {
        matches!(self.body, Body::Merged(_))
            && self.clip.is_none()
            && self.mask_of.is_none()
            && self.visible
            && self.opacity >= 1.0
            && self.blend == Blend::Mode(BlendMode::Normal)
    }
}

/// The shape of a layer merged with the layers clipped to it.
enum Clip {
    /// The layer's own transparency at each pixel of its canvas; the canvas holds its pixels at its
    /// fill opacity, the clipped layers composited over them.
    Shape(Vec<f32>),
    /// The whole canvas of the file (a layer that covers it without drawing): the canvas holds the
    /// clipped layers alone.
    Whole,
}

enum Body<'i> {
    /// A layer record's pixels.
    Layer(usize),
    /// A group's record and its layers.
    Group(usize, &'i [Item]),
    /// Layers merged into one image.
    Merged(Canvas),
}

/// Where a layer list is.
#[derive(Clone, Copy, PartialEq)]
enum Level {
    /// The file's top level.
    Top,
    /// An isolated group, or a group drawn on its own.
    Group,
    /// A pass-through group whose layers blend with what is below it.
    Pass,
}

/// What a knockout's merge with the layers below it gives.
enum Knocked {
    /// The merged canvas.
    Merged(Canvas),
    /// Nothing below it draws, it draws nothing, it is at 0 fill and cuts no painted pixel below
    /// it, or what is below it and the merge are both transparent: it comes in as a layer of its own.
    Nothing,
    /// The canvases would need more memory than allowed.
    TooLarge,
}

/// A unit's body drawn alone.
#[derive(Clone)]
enum Drawn {
    /// It draws nothing.
    Nothing,
    Canvas(Canvas),
    /// Its canvas would need more memory than allowed.
    TooLarge,
}

/// When a drawing that failed because of a layer's pixels or a mask alone fails again.
#[derive(Clone, Copy)]
enum Fails {
    /// Each time: a layer's pixels need more than all of the memory allowed.
    Always,
    /// With at least `held` bytes held, drawn onto a canvas that covers at least `onto` (left, top,
    /// right, bottom; `None` for onto nothing).
    Beside { held: u64, onto: Option<[i64; 4]> },
}

/// What the warnings say.
#[derive(Default)]
struct Notes {
    types: usize,
    adjustments: usize,
    /// Adjustment layers of a kind the import applies that it couldn't apply (warned of with
    /// `adjustments`).
    unadjusted: usize,
    fills: usize,
    effects: usize,
    vector_masks: usize,
    /// Shapes that store no pixels and whose stroke is switched on.
    strokes: usize,
    /// Layers with a mask whose feather wasn't applied.
    feathers: usize,
    /// Layers whose mask densities weren't applied, since the mask needs more memory than allowed.
    densities: usize,
    /// Layers whose knockout wasn't applied.
    knockouts: usize,
    /// Hidden layers left out, and layers clipped to them.
    hidden: usize,
    merged: Vec<&'static str>,
    unmerged: usize,
    /// Clipped layers left unclipped: the merge needs more memory than allowed.
    unclipped: usize,
    /// Layers clipped to a fill that isn't drawn.
    clipped_out: usize,
    /// Opaque CMYK layers read as RGB because their inks need more memory than allowed.
    rgb_inks: usize,
    /// Layers with rows that end early ([`Record::short_rows`]).
    short_rows: usize,
    /// Whether a layer of the document has colors that, in a CMYK file, are inks converted to RGB
    /// ([`Builder::drawn_from_inks`]).
    converted: bool,
}

/// The counts a merge that can't be made gives back.
#[derive(Clone, Copy)]
struct Counts {
    /// The bytes spent so far (see [`Builder::spent`]).
    spent: u64,
    skipped: usize,
    /// The knockouts counted as not applied.
    unknocked: usize,
    merged: usize,
    unmerged: usize,
    unclipped: usize,
    clipped_out: usize,
    /// The groups found to read no pixels.
    blank: usize,
    /// The adjustment layers counted as not applied (see [`Builder::unadjust`]).
    unadjusted: usize,
}

/// Adds the warning for `n` things to `out`: `one` when `n` is 1, `many` with the count in place
/// of `{n}` when it is more, none when it is 0. Each form is a whole sentence, the key of its own
/// catalog row.
fn note(out: &mut Vec<String>, n: usize, (one, many): (&str, &str)) {
    match n {
        0 => {}
        1 => out.push(one.to_string()),
        n => out.push(many.replace("{n}", &n.to_string())),
    }
}

const TYPE_AS_PIXELS: (&str, &str) =
    ("1 type layer came in as pixels: the text isn't editable", "{n} type layers came in as pixels: the text isn't editable");
const INKS_AS_RGB: (&str, &str) = (
    "1 CMYK layer came in as RGB: its inks need more memory than allowed",
    "{n} CMYK layers came in as RGB: their inks need more memory than allowed",
);

/// The layer warnings in English, the form for one layer and the form for more, in the order a
/// file's warnings list them.
pub const LAYER_WARNINGS: [(&str, &str); 15] = [
    TYPE_AS_PIXELS,
    ("1 adjustment layer was not applied", "{n} adjustment layers were not applied"),
    (
        "1 fill layer was not drawn (a gradient or pattern fill, a color that can't be read, or a shape that stores no pixels)",
        "{n} fill layers were not drawn (a gradient or pattern fill, a color that can't be read, or a shape that stores no pixels)",
    ),
    ("the layer effects of 1 layer weren't drawn", "the layer effects of {n} layers weren't drawn"),
    ("the vector masks of 1 layer weren't applied", "the vector masks of {n} layers weren't applied"),
    ("the stroke of 1 shape layer wasn't drawn", "the strokes of {n} shape layers weren't drawn"),
    ("the mask feather of 1 layer wasn't applied", "the mask feather of {n} layers wasn't applied"),
    (
        "the mask density of 1 layer wasn't applied: the mask needs more memory than allowed",
        "the mask density of {n} layers wasn't applied: the masks need more memory than allowed",
    ),
    ("the knockout of 1 layer wasn't applied", "the knockout of {n} layers wasn't applied"),
    (
        "1 layer was left out (hidden layers and the layers clipped to them)",
        "{n} layers were left out (hidden layers and the layers clipped to them)",
    ),
    ("1 layer clipped to a fill layer that wasn't drawn was left out", "{n} layers clipped to fill layers that weren't drawn were left out"),
    (
        "1 layer in blend modes VectorCraft doesn't have came in as Normal: the merge needs more memory than allowed",
        "{n} layers in blend modes VectorCraft doesn't have came in as Normal: the merge needs more memory than allowed",
    ),
    (
        "1 layer clipped to the layer below came in unclipped: the merge needs more memory than allowed",
        "{n} layers clipped to the layer below came in unclipped: the merge needs more memory than allowed",
    ),
    INKS_AS_RGB,
    (
        "this PSD file is damaged: the pixels missing from 1 layer came in blank",
        "this PSD file is damaged: the pixels missing from {n} layers came in blank",
    ),
];

/// The warning for layers merged with the layers below them, `{modes}` the blend modes' names.
pub const MERGED_WARNING: &str = "layers in blend modes VectorCraft doesn't have ({modes}) were merged with the layers below them";

/// Does the warning report layers left out, merged or drawn without a part of their look or of the chosen
/// layer comp, or slices that can't be read? Type that came in as pixels, CMYK layers that came in as RGB
/// and slices without a place on the canvas do not count.
pub fn is_loss(note: &str) -> bool {
    fn matches_template(note: &str, template: &str, field: &str, valid: impl FnOnce(&str) -> bool) -> bool {
        template.split_once(field).and_then(|(start, end)| note.strip_prefix(start)?.strip_suffix(end)).is_some_and(valid)
    }

    LAYER_WARNINGS
        .into_iter()
        .filter(|w| ![TYPE_AS_PIXELS, INKS_AS_RGB].contains(w))
        .chain([COMP_SETTINGS_UNREAD, PLACED_LAYER_COMPS])
        .any(|(one, many)| note == one || matches_template(note, many, "{n}", |count| count.parse::<usize>().is_ok_and(|n| n > 1)))
        || matches_template(note, MERGED_WARNING, "{modes}", |modes| !modes.is_empty())
        || note == UNCHECKED_WARNING
        || note.starts_with(super::psdslices::SLICES_UNREAD)
        || note == vectorcraft_doc::depth::merged_note()
}

impl Notes {
    fn warnings(self) -> Vec<String> {
        let [
            types,
            adjustments,
            fills,
            effects,
            masks,
            strokes,
            feathers,
            densities,
            knockouts,
            hidden,
            clipped_out,
            unmerged,
            unclipped,
            rgb_inks,
            short_rows,
        ] = LAYER_WARNINGS;
        let mut out = vec![];
        note(&mut out, self.types, types);
        note(&mut out, self.adjustments + self.unadjusted, adjustments);
        note(&mut out, self.fills, fills);
        note(&mut out, self.effects, effects);
        note(&mut out, self.vector_masks, masks);
        note(&mut out, self.strokes, strokes);
        note(&mut out, self.feathers, feathers);
        note(&mut out, self.densities, densities);
        note(&mut out, self.knockouts, knockouts);
        note(&mut out, self.hidden, hidden);
        note(&mut out, self.clipped_out, clipped_out);
        if !self.merged.is_empty() {
            out.push(MERGED_WARNING.replace("{modes}", &self.merged.join(", ")));
        }
        note(&mut out, self.unmerged, unmerged);
        note(&mut out, self.unclipped, unclipped);
        note(&mut out, self.rgb_inks, rgb_inks);
        note(&mut out, self.short_rows, short_rows);
        out
    }

    fn counts(&self, spent: u64, skipped: usize, unknocked: usize, blank: usize, unadjusted: usize) -> Counts {
        Counts {
            spent,
            skipped,
            unknocked,
            merged: self.merged.len(),
            unmerged: self.unmerged,
            unclipped: self.unclipped,
            clipped_out: self.clipped_out,
            blank,
            unadjusted,
        }
    }
}

/// What [`Builder::inks`] makes of a layer.
enum Inks {
    /// The layer's ink amounts as a CMYK image, at its place on the canvas.
    Kept(i64, i64, Box<craft_image_codecs::Image>),
    /// A layer read as RGBA instead, with its transparency plane when it was decoded to see whether
    /// it is opaque. The flag says the memory limit prevented keeping opaque inks.
    Rgb(Option<Vec<u8>>, bool),
}

struct Builder<'a, F> {
    h: &'a Header<'a>,
    records: &'a [Record<'a>],
    /// The records as layers and groups (see [`tree`]).
    tree: &'a [Item],
    /// Hidden layers come in, hidden.
    hidden: bool,
    max_alloc: u64,
    /// The chunks of layer pixels that a file of this size can hold, each of [`decoded_chunk`] at most.
    chunks: Chunks,
    /// Bytes held by the copies of what is below the pass-through groups being merged, and by the
    /// masks [`Self::veil`] reads.
    held: u64,
    /// The opacity and layer mask of each group whose layers are being drawn, and the layer mask of
    /// each clipping base being merged, outermost first: what a layer draws where one of them is 0
    /// doesn't show.
    veils: Vec<(f32, Option<Gray>)>,
    cmyk: F,
    /// The file's CMYK ICC profile, which the images kept as inks carry.
    icc: Option<&'a [u8]>,
    /// The gray or RGB ICC profile the file's gray or RGB numbers are in, as a file and as read
    /// ([`samples_profile`]).
    profile: Option<Tagged<'a>>,
    /// Bytes of the copies of [`Self::profile`] the images made so far carry.
    tagged: u64,
    /// The colors of the paths made so far ([`ShapeColors::fills`]).
    shapes: BTreeMap<NodeId, ShapeColor>,
    doc: Document,
    /// Canvas pixels to points.
    to_doc: Affine,
    ppi: Option<(f64, f64)>,
    layers: usize,
    notes: Notes,
    /// The records [`Notes`] counted.
    noted: Vec<bool>,
    /// Those records, in the order they were counted.
    noted_log: Vec<usize>,
    /// The records counted as hidden layers left out.
    skipped: Vec<bool>,
    /// Those records, in the order they were counted.
    skip_log: Vec<usize>,
    /// The records counted as knockouts not applied.
    unknocked: Vec<bool>,
    /// Those records, in the order they were counted.
    unknock_log: Vec<usize>,
    /// The records counted as layers clipped to a fill that isn't drawn.
    clipped_out: Vec<bool>,
    /// Those records, in the order they were counted.
    clipped_out_log: Vec<usize>,
    /// The records counted as clipped layers left unclipped.
    unclipped: Vec<bool>,
    /// Those records, in the order they were counted.
    unclip_log: Vec<usize>,
    /// The records counted as adjustment layers the import applies that weren't applied.
    unadjusted: Vec<bool>,
    /// Those records, in the order they were counted.
    unadjust_log: Vec<usize>,
    /// The records that came in as layers of the document (hidden ones too, with `hidden`): not left
    /// out, though a drawing for a merge that wasn't made counted them.
    kept: Vec<bool>,
    /// Bytes of layer and mask pixels decoded, and of canvases the merges made, so far.
    spent: Cell<u64>,
    /// Those bytes that merges not made, and merges a hidden layer would need, took: given back to
    /// `spent` and counted here instead, against the same limit.
    wasted: Cell<u64>,
    /// `spent` when the innermost merge being tried began: until it is made or given up, it may
    /// spend the whole allowance past that (see [`Self::spend`]).
    trial: Cell<u64>,
    /// The layers whose pixels were read so far (each time they were).
    painted: Cell<usize>,
    /// What each group gave when drawn alone without reading any layer's pixels (nothing, or a
    /// canvas without pixels, whatever the memory left): drawing it again gives that without
    /// walking its layers.
    blank: Vec<Option<Drawn>>,
    /// The pass-through groups that laid nothing onto nothing (see [`Self::laid_nothing`]).
    laid_blank: Vec<bool>,
    /// The groups of both, in the order they were found.
    blank_log: Vec<usize>,
    /// When the last drawing that failed fails again; `None` for one that failed for its canvases
    /// together.
    fails: Option<Fails>,
    /// When each group is known to fail: it isn't tried again then. Such a drawing spends little, so
    /// the allowances wouldn't stop nested groups from drawing it twice for each level.
    too_large: Vec<Option<Fails>>,
    /// How many times a merge was counted as not made because it needed more memory than allowed.
    squeezed: usize,
    /// The adjustment layer whose own merge with the layers below it is being made: a layer mask of
    /// its too large to read stops that merge, where one of another adjustment layer drawn in it
    /// leaves that one out.
    adjusting: Option<usize>,
    /// Whether each record's stored transparency is 0 everywhere, once [`Self::clear`] has read it.
    clear: Vec<Cell<Option<bool>>>,
    /// Whether each record's layer mask hides all of it, once [`Self::masked_out`] has read it.
    masked_out: Vec<Cell<Option<bool>>>,
    /// The pixels of each layer that aren't fully transparent, once [`Self::shown`] has read them.
    shown: Vec<OnceCell<Rc<Shown>>>,
    /// Bytes of the bits in [`Self::shown`], at most one in [`KEPT_SHOWN`] of the memory allowed for
    /// one image.
    kept_shown: Cell<u64>,
    /// Bytes [`Self::look`] counted so far: `u64::MAX` once its allowance is used up.
    looked: Cell<u64>,
}

impl<F: Fn([f32; 4]) -> [f32; 3]> Builder<'_, F> {
    fn record(&self, i: usize) -> Result<&Record<'_>, String> {
        self.records.get(i).ok_or_else(|| DAMAGED.to_string())
    }

    /// Refuse to allocate `bytes` past the memory allowed.
    fn fits(&self, bytes: u64) -> Result<(), String> {
        if bytes > self.max_alloc { Err(LAYER_TOO_LARGE.into()) } else { Ok(()) }
    }

    /// The allowance of the whole import: [`decoded_chunk`] for each chunk of the file.
    fn allowance(&self) -> u64 {
        self.chunks.most(decoded_chunk(self.max_alloc))
    }

    /// Count `bytes` of decoded pixels, or of a canvas a merge makes, as [`Self::spend_reading`] does
    /// for pixels that need no other memory to read.
    fn spend(&self, bytes: u64) -> Result<(), String> {
        self.spend_reading(bytes, bytes)
    }

    /// Counts decoded bytes against the import allowance and checks for cancellation.
    fn spend_reading(&self, bytes: u64, held: u64) -> Result<(), String> {
        cancel::check().map_err(|e| e.to_string())?;
        let total = self.spent.get().saturating_add(bytes);
        self.spent.set(total);
        self.check_reading(total, held)
    }

    /// Checks room for a buffer made from pixels that are already counted.
    fn check_buffer(&self, held: u64) -> Result<(), String> {
        cancel::check().map_err(|e| e.to_string())?;
        self.check_reading(self.spent.get(), held)
    }

    /// Checks the projected decoded total and the peak bytes held by the read.
    /// A merge trial counts only its own decoded bytes against the import allowance.
    fn check_reading(&self, total: u64, held: u64) -> Result<(), String> {
        let chunk = decoded_chunk(self.max_alloc);
        if total <= chunk {
            return Ok(());
        }
        let counted = total.saturating_sub(self.trial.get());
        if counted > self.allowance() {
            return Err(OVER_ALLOWANCE.into());
        }
        match free_memory() {
            Some(free) if held > 0 && free < held.saturating_add(SPARE_MEMORY) => Err(no_room()),
            // Without a reading of the free memory, one chunk is all there is room for.
            None if counted > chunk => Err(OVER_ALLOWANCE.into()),
            _ => Ok(()),
        }
    }

    /// Start trying a merge that may not be made: what it spends counts against the whole
    /// allowance, however much was spent before it. Gives what [`Self::tried`] takes back.
    fn try_from_here(&self) -> u64 {
        self.trial.replace(self.spent.get())
    }

    /// End the merge tried since [`Self::try_from_here`] gave `outer`. A merge that is `made` keeps
    /// what it spent, which must then fit the allowance with what was spent before it.
    fn tried(&self, outer: u64, made: bool) -> Result<(), String> {
        self.trial.set(outer);
        if made { self.spend(0) } else { Ok(()) }
    }

    /// Moves the bytes spent since `spent` to the discarded-merge budget.
    /// Limits discarded work to one chunk when free memory is unknown.
    fn refund(&self, spent: u64) -> Result<(), String> {
        let since = self.spent.get().saturating_sub(spent);
        self.spent.set(self.spent.get().min(spent));
        let total = self.wasted.get().saturating_add(since);
        self.wasted.set(total);
        let chunk = decoded_chunk(self.max_alloc);
        if total > chunk && (total > self.allowance() || free_memory().is_none()) {
            return Err(OVER_ALLOWANCE.into());
        }
        Ok(())
    }

    /// Whether the file's numbers are gray ones in a gray profile.
    fn gray_profile(&self) -> bool {
        self.profile.as_ref().is_some_and(|(_, profile)| profile.kind == ProfileKind::Gray)
    }

    /// A fill's color `paint` as red, green and blue, and whether they are numbers of the file's
    /// profile, which the pixels of its layers are in; sRGB ones otherwise.
    fn numbers(&self, paint: Paint) -> ([f32; 3], bool) {
        let gray = self.h.mode == Mode::Gray;
        match paint {
            Paint::Gray(v) => ([v; 3], gray),
            Paint::Rgb(rgb) => (rgb, !gray),
            Paint::Srgb(rgb) => (rgb, false),
            Paint::Cmyk(ink) => ((self.cmyk)(ink), false),
        }
    }

    /// A fill's color `paint` as sRGB, converted from the file's profile when its numbers are in it.
    fn shown_rgb(&self, paint: Paint) -> [f32; 3] {
        let (rgb, own) = self.numbers(paint);
        let Some((_, profile)) = self.profile.as_ref().filter(|_| own) else { return rgb };
        let Some(shown) = profile.to_srgb(&rgb, Intent::RelativeColorimetric) else { return rgb };
        if profile.kind == ProfileKind::Gray { [neutral_srgb(&shown); 3] } else { shown }
    }

    /// Whether the file's pixels are RGB numbers that nothing says the colors of: it has no profile for
    /// them. A document that the file is placed in reads them in its own RGB space
    /// ([`super::psdread::untagged_rgb`]).
    fn untagged_rgb(&self) -> bool {
        self.profile.is_none() && matches!(self.h.mode, Mode::Rgb | Mode::Indexed) && self.h.depth != 32
    }

    /// A fill's color `paint` in the numbers of the file's pixels, and `false`; its sRGB numbers, and
    /// `true`, when it can't be converted into them: into a profile that only converts out of its space,
    /// or into RGB numbers without a profile ([`Self::untagged_rgb`]). The pixels of any other file
    /// without a profile are sRGB.
    fn file_rgb(&self, paint: Paint) -> ([f32; 3], bool) {
        let (rgb, own) = self.numbers(paint);
        if own {
            return (rgb, false);
        }
        if self.profile.is_none() {
            return (rgb, self.untagged_rgb());
        }
        self.in_profile(rgb).map_or((rgb, true), |converted| (converted, false))
    }

    /// sRGB color `rgb` converted into the file's profile; `None` without a profile, with one that
    /// has no conversion from sRGB, and for a color that isn't gray with a gray one.
    fn in_profile(&self, rgb: [f32; 3]) -> Option<[f32; 3]> {
        let (_, profile) = self.profile.as_ref()?;
        let values = profile.from_srgb(rgb, Intent::RelativeColorimetric)?;
        if profile.kind == ProfileKind::Gray {
            return values.first().filter(|_| is_neutral(rgb)).map(|v| [*v; 3]);
        }
        values.try_into().ok()
    }

    /// Whether record `i` is a fill over the canvas in sRGB numbers rather than the file's:
    /// [`Self::file_rgb`] couldn't convert its color.
    fn srgb_fill(&self, i: usize) -> Result<bool, String> {
        let rec = self.record(i)?;
        let Content::Solid(Some(paint)) = rec.content else { return Ok(false) };
        Ok(rec.color_over_canvas() && self.file_rgb(paint).1)
    }

    /// Whether record `i`'s RGBA pixels are inks converted to RGB, in a CMYK file: not those of a
    /// fill over the canvas in another kind of color.
    fn drawn_from_inks(&self, i: usize) -> Result<bool, String> {
        let rec = self.record(i)?;
        Ok(match rec.content {
            Content::Solid(Some(paint)) if rec.color_over_canvas() => matches!(paint, Paint::Cmyk(_)),
            _ => self.h.mode == Mode::Cmyk,
        })
    }

    /// The whole canvas: left, top, right, bottom.
    fn canvas(&self) -> [i64; 4] {
        [0, 0, i64::from(self.h.width), i64::from(self.h.height)]
    }

    /// Where the color of `rec`, a fill drawn from it ([`Record::color_over_canvas`]), needs to be:
    /// the part of the canvas its vector mask, switched on, reaches, when that hides all the rest.
    fn color_place(&self, rec: &Record<'_>) -> [i64; 4] {
        match rec.masks(true).1 {
            Some(v) if v.beyond() == 0 && !v.path.is_empty() => v.region(self.canvas()),
            _ => self.canvas(),
        }
    }

    /// The bytes reading a layer's `w` × `rows` stored pixels as RGBA takes: its color and
    /// transparency planes and the image made from them. The sides must have been checked.
    fn rgba_bytes(&self, w: usize, rows: usize) -> u64 {
        let planes = (self.h.mode.colors() as u64 + 1) * row_bytes(w, self.h.depth) as u64;
        planes.saturating_add(4 * w as u64).saturating_mul(rows as u64)
    }

    /// The bytes reading record `i` with [`Self::image`] takes, and those of its canvas. None for a
    /// record that draws nothing, or whose size is damaged (reading it says so).
    fn drawn_bytes(&self, i: usize) -> Result<(u64, u64), String> {
        let rec = self.record(i)?;
        if rec.color_over_canvas() {
            let px = pixels(self.color_place(rec));
            return Ok((px.saturating_mul(4), px.saturating_mul(16)));
        }
        let (w, rows) = rec.bounds.size();
        let max_side = if self.h.psb { 300_000 } else { 30_000 };
        if rec.draws_nothing() || w > max_side || rows > max_side {
            return Ok((0, 0));
        }
        Ok((self.rgba_bytes(w, rows), 16 * w as u64 * rows as u64))
    }

    /// The samples of a channel of record `rec` whose data is `data`, as `rows` rows of `row` bytes. A row
    /// that ends early goes on with the sample `blank`, and is noted in [`Record::short_rows`].
    fn samples(&self, rec: &Record<'_>, data: &Part<'_>, (rows, row): (usize, usize), blank: Sample) -> Result<Vec<u8>, String> {
        let samples = layer_samples(data, rows, row, self.h.psb, self.h.depth, blank)?;
        rec.short_rows.set(rec.short_rows.get() || samples.short_rows);
        Ok(samples.data)
    }

    /// [`Self::samples`] of the transparency of a layer's own pixels.
    fn alpha_plane(&self, rec: &Record<'_>, data: &Part<'_>, size: (usize, usize)) -> Result<Vec<u8>, String> {
        #[cfg(any(test, feature = "test-access"))]
        ALPHA_DECODES.set(ALPHA_DECODES.get() + 1);
        self.samples(rec, data, size, end_sample(self.h.depth, false))
    }

    /// Record `i`'s pixels as straight RGBA, at their place on the canvas; `None` when it has none.
    fn image(&self, i: usize) -> Result<Option<(i64, i64, RgbaImage)>, String> {
        self.image_with(i, None)
    }

    /// [`Self::image`], with `alpha`, the record's transparency plane when it has already been
    /// decoded, in place of decoding it again.
    fn image_with(&self, i: usize, alpha: Option<Vec<u8>>) -> Result<Option<(i64, i64, RgbaImage)>, String> {
        let rec = self.record(i)?;
        let h = self.h;
        let max_side = if h.psb { 300_000 } else { 30_000 };
        let (w, rows) = match rec.content {
            Content::Adjustment(_) => return Ok(None),
            // A fill layer that stores no pixels: its vector mask, if it has one, is applied with
            // the layer mask.
            Content::Solid(Some(paint)) if rec.color_over_canvas() => {
                let place = self.color_place(rec);
                let bytes = pixels(place).saturating_mul(4);
                if bytes == 0 {
                    return Ok(None);
                }
                self.fits(bytes)?;
                self.spend(bytes)?;
                let (rgb, _) = self.file_rgb(paint);
                let px = image::Rgba([byte(rgb[0]), byte(rgb[1]), byte(rgb[2]), 255]);
                let [left, top, right, bottom] = place;
                let (Ok(w), Ok(rows)) = (u32::try_from(right - left), u32::try_from(bottom - top)) else { return Err(DAMAGED.into()) };
                self.painted.set(self.painted.get() + 1);
                return Ok(Some((left, top, RgbaImage::from_pixel(w, rows, px))));
            }
            Content::Pixels | Content::Type | Content::Solid(_) | Content::Fill => rec.bounds.size(),
        };
        if rec.stores_nothing() {
            return Ok(None);
        }
        if w > max_side || rows > max_side {
            return Err(DAMAGED.into());
        }
        let colors = h.mode.colors();
        let row = row_bytes(w, h.depth);
        let rgba_bytes = self.rgba_bytes(w, rows);
        self.fits(rgba_bytes)?;
        let reused = alpha.as_ref().map_or(0, |plane| plane.len() as u64);
        self.spend_reading(4 * w as u64 * rows as u64, rgba_bytes.saturating_sub(reused))?;
        let plane = |color: usize| -> Result<Option<Vec<u8>>, String> {
            match rec.channels.iter().find(|(c, _)| usize::try_from(*c) == Ok(color)) {
                Some((_, data)) => self.samples(rec, data, (rows, row), blank_sample(h, color)).map(Some),
                None => Ok(None),
            }
        };
        let planes = (0..colors).map(plane).collect::<Result<Vec<_>, _>>()?;
        let alpha = match alpha {
            Some(alpha) => Some(alpha),
            None => match rec.channels.iter().find(|(c, _)| *c == -1) {
                Some((_, data)) => Some(self.alpha_plane(rec, data, (rows, row))?),
                None => None,
            },
        };
        let linear = h.depth == 32;
        let mut img = RgbaImage::new(w as u32, rows as u32);
        for (y, line) in img.rows_mut().enumerate() {
            cancel::check().map_err(|e| e.to_string())?;
            for (x, px) in line.enumerate() {
                let at = |p: &Option<Vec<u8>>, linear: bool, missing: f32| {
                    p.as_ref().and_then(|p| p.get(y * row..(y + 1) * row)).map_or(missing, |r| sample(r, x, h.depth, linear))
                };
                let rgb = to_rgb(h, |c| planes.get(c).map_or(0.0, |p| at(p, linear, 0.0)), &self.cmyk);
                px.0 = [byte(rgb[0]), byte(rgb[1]), byte(rgb[2]), byte(at(&alpha, false, 1.0))];
            }
        }
        self.painted.set(self.painted.get() + 1);
        Ok(Some((i64::from(rec.bounds.left), i64::from(rec.bounds.top), img)))
    }

    /// An opaque layer whose inks don't fit, read as RGBA instead, which takes `bytes` bytes: an
    /// error past [`vectorcraft_doc::MAX_RASTER_ALLOC`], however much more one image may take, as
    /// for the merged image of a CMYK file.
    fn opaque_as_rgb(&self, alpha: Option<Vec<u8>>, bytes: u64) -> Result<Inks, String> {
        if bytes > vectorcraft_doc::MAX_RASTER_ALLOC {
            return Err(LAYER_TOO_LARGE.into());
        }
        Ok(Inks::Rgb(alpha, true))
    }

    /// Record `i`'s pixels as their ink amounts, at their place on the canvas, in a CMYK file of 8
    /// or 16 bits: a layer that stores its four inks and either no transparency or transparency that
    /// is opaque everywhere, at the file's depth, or a solid color fill drawn over the canvas in a
    /// CMYK color, at 8 bits. [`Inks::Rgb`] for any other layer, and for one whose inks take more than
    /// [`vectorcraft_doc::max_raster_alloc`] or that needs more than the memory allowed:
    /// [`Self::image_with`] reads those as RGBA. An error once the import is canceled, before
    /// anything is decoded.
    fn inks(&self, i: usize) -> Result<Inks, String> {
        use craft_image_codecs::{ChannelLayout, Image, SampleType};
        let rec = self.record(i)?;
        let h = self.h;
        if h.mode != Mode::Cmyk || !matches!(h.depth, 8 | 16) {
            return Ok(Inks::Rgb(None, false));
        }
        cancel::check().map_err(|e| e.to_string())?;
        let too_many = |inks: u64| inks > vectorcraft_doc::max_raster_alloc();
        // The inks with their copy of the profile, the TIFF made from them with another, and the
        // tag writer's temporary copy, held together.
        let encoded = |inks: u64| ink_tiff_bytes(inks, self.icc.map_or(0, |p| p.len() as u64));
        match rec.content {
            Content::Adjustment(_) => return Ok(Inks::Rgb(None, false)),
            Content::Solid(Some(paint)) if rec.color_over_canvas() => {
                let Paint::Cmyk(ink) = paint else { return Ok(Inks::Rgb(None, false)) };
                let (w, rows) = (h.width as usize, h.height as usize);
                let bytes = 4 * w as u64 * rows as u64;
                if w == 0 || rows == 0 {
                    return Ok(Inks::Rgb(None, false));
                }
                if too_many(bytes) || encoded(bytes) > self.max_alloc {
                    return self.opaque_as_rgb(None, pixels(self.color_place(rec)).saturating_mul(4));
                }
                self.spend_reading(bytes, encoded(bytes))?;
                let data = ink.map(byte).repeat(w * rows);
                let img = Image::from_raw(h.width, h.height, ChannelLayout::Cmyk, SampleType::U8, data).map_err(|e| e.to_string())?;
                self.painted.set(self.painted.get() + 1);
                return Ok(Inks::Kept(0, 0, Box::new(img)));
            }
            Content::Pixels | Content::Type | Content::Solid(_) | Content::Fill => {}
        }
        if rec.stores_nothing() {
            return Ok(Inks::Rgb(None, false));
        }
        let (w, rows) = rec.bounds.size();
        let max_side = if h.psb { 300_000 } else { 30_000 };
        if w > max_side || rows > max_side {
            return Err(DAMAGED.into());
        }
        if w == 0 || rows == 0 {
            return Ok(Inks::Rgb(None, false));
        }
        let sample_bytes = usize::from(h.depth / 8);
        let row = row_bytes(w, h.depth);
        let out_len = 4 * w as u64 * rows as u64 * sample_bytes as u64;
        let find = |id: i16| rec.channel(id);
        let Some(inked) = (0..4).map(find).collect::<Option<Vec<_>>>() else { return Ok(Inks::Rgb(None, false)) };
        // The four ink channels and the inks put together; then the inks and their TIFF. The
        // transparency plane is dropped before the inks are read.
        let held = (4 * row as u64 * rows as u64).saturating_add(out_len).max(encoded(out_len));
        let native_fits = !too_many(out_len) && held <= self.max_alloc;
        // When the inks don't fit, the layer is read as RGBA whether it is opaque or not. Check
        // that budget before reading transparency so transparent layers aren't counted as memory fallbacks.
        if !native_fits {
            self.fits(self.rgba_bytes(w, rows))?;
        }
        let alpha = if let Some(data) = find(-1) {
            // The final CMYK or RGBA read accounts for the layer in the decoded budget.
            let plane_bytes = row as u64 * rows as u64;
            self.check_reading(self.spent.get().saturating_add(plane_bytes), plane_bytes)?;
            let alpha = self.alpha_plane(rec, data, (rows, row))?;
            // Opaque in 8 and 16 bits alike: every byte of every sample is 255. A layer that isn't
            // hands its decoded transparency on to the RGBA read.
            if alpha.iter().any(|&b| b != 255) {
                return Ok(Inks::Rgb(Some(alpha), false));
            }
            Some(alpha)
        } else {
            None
        };
        if !native_fits {
            return self.opaque_as_rgb(alpha, self.rgba_bytes(w, rows));
        }
        drop(alpha);
        self.spend_reading(out_len, held)?;
        let plane = |(color, data)| self.samples(rec, data, (rows, row), blank_sample(h, color));
        let planes = inked.into_iter().enumerate().map(plane).collect::<Result<Vec<_>, _>>()?;
        let mut out = Vec::with_capacity(out_len as usize);
        for y in 0..rows {
            cancel::check().map_err(|e| e.to_string())?;
            for x in 0..w {
                let at = y * row + x * sample_bytes;
                for plane in &planes {
                    // Inks are stored as 1 − amount.
                    let s = plane.get(at..at + sample_bytes).ok_or(DAMAGED)?;
                    match *s {
                        [v] => out.push(255 - v),
                        [hi, lo] => out.extend((65535 - u16::from_be_bytes([hi, lo])).to_ne_bytes()),
                        _ => return Err(DAMAGED.into()),
                    }
                }
            }
        }
        let sample = if h.depth == 16 { SampleType::U16 } else { SampleType::U8 };
        let img = Image::from_raw(w as u32, rows as u32, ChannelLayout::Cmyk, sample, out).map_err(|e| e.to_string())?;
        self.painted.set(self.painted.get() + 1);
        Ok(Inks::Kept(i64::from(rec.bounds.left), i64::from(rec.bounds.top), Box::new(img)))
    }

    /// Record `i`'s layer mask and vector mask, those switched on, as gray values at their place,
    /// with the value outside them; `None` when it has none.
    fn mask(&self, i: usize) -> Result<Option<Gray>, String> {
        let rec = self.record(i)?;
        self.gray(rec, rec.masks(true))
    }

    /// The masks `user` and `vector` of record `rec` ([`Record::masks`]) as one: the product of
    /// their values.
    fn gray(&self, rec: &Record<'_>, (user, vector): (Option<(MaskInfo, &Part<'_>)>, Option<&VectorMask>)) -> Result<Option<Gray>, String> {
        let user = user.map(|(m, data)| self.user_gray(rec, m, data)).transpose()?;
        let Some(vector) = vector else { return Ok(user) };
        let area = self.vector_area(rec);
        let bytes = pixels(vector.region(area));
        self.fits(bytes)?;
        let user_bytes = user.as_ref().map_or(0, |gray| gray.2.as_raw().len() as u64);
        self.spend_reading(bytes, bytes.saturating_add(user_bytes))?;
        let vector = vector.gray(area)?;
        let Some(user) = user else { return Ok(Some(vector)) };
        let place = overlap((placed(&user), user.3), (placed(&vector), vector.3));
        let both = user_bytes.saturating_add(vector.2.as_raw().len() as u64);
        let bytes = pixels(place);
        self.fits(bytes)?;
        self.spend_reading(bytes, bytes.saturating_add(both))?;
        let [left, top, right, bottom] = place;
        let (Ok(w), Ok(h)) = (u32::try_from(right - left), u32::try_from(bottom - top)) else { return Err(DAMAGED.into()) };
        let product = |a: u8, b: u8| ((u16::from(a) * u16::from(b) + 127) / 255) as u8;
        let img = image::GrayImage::from_fn(w, h, |x, y| {
            let (x, y) = (left + i64::from(x), top + i64::from(y));
            image::Luma([product(value_at(&user, x, y), value_at(&vector, x, y))])
        });
        Ok(Some((left, top, img, product(user.3, vector.3))))
    }

    /// The part of the canvas (left, top, right, bottom) where the vector mask of record `rec`
    /// matters: a layer's own pixels, or the whole canvas for a group, an adjustment layer and a fill
    /// that stores none.
    fn vector_area(&self, rec: &Record<'_>) -> [i64; 4] {
        if rec.divider == 0 && !rec.stores_nothing() && !matches!(rec.content, Content::Adjustment(_)) { rec.bounds.edges() } else { self.canvas() }
    }

    /// Mask `m` of record `rec`, whose channel holds `data`, as [`Self::mask`] gives it.
    fn user_gray(&self, rec: &Record<'_>, m: MaskInfo, data: &Part<'_>) -> Result<Gray, String> {
        let (w, rows) = m.bounds.size();
        let max_side = if self.h.psb { 300_000 } else { 30_000 };
        if w > max_side || rows > max_side {
            return Err(DAMAGED.into());
        }
        let row = row_bytes(w, self.h.depth);
        let held = (row as u64 + w as u64).saturating_mul(rows as u64);
        self.fits(held)?;
        self.spend_reading(w as u64 * rows as u64, held)?;
        // The stored value that hides: the largest one in an inverted mask.
        let hidden = end_sample(self.h.depth, m.inverted);
        let plane = self.samples(rec, data, (rows, row), hidden)?;
        let img = image::GrayImage::from_fn(w as u32, rows as u32, |x, y| {
            let r = plane.get(y as usize * row..(y as usize + 1) * row).unwrap_or_default();
            image::Luma([m.value(byte(sample(r, x as usize, self.h.depth, false)))])
        });
        Ok((i64::from(m.bounds.left), i64::from(m.bounds.top), img, m.outside()))
    }

    /// Do record `i`'s layer mask and vector mask, those switched on, fit the memory allowed for
    /// reading them with [`Self::mask`] beside `live` bytes of canvases held while they are read, and
    /// the copies of what is below the pass-through groups being merged? `true` when it has none, and
    /// when the layer mask's size is damaged (reading it says so).
    fn mask_fits(&self, i: usize, live: u64) -> Result<bool, String> {
        Ok(self.mask_bytes(i)?.is_none_or(|(_, held)| held.saturating_add(live) <= self.room()))
    }

    /// Returns the decoded and peak byte counts for reading record `i`'s enabled masks.
    /// Returns `None` if the raster mask's dimensions are invalid.
    fn mask_bytes(&self, i: usize) -> Result<Option<(u64, u64)>, String> {
        let rec = self.record(i)?;
        let (user, vector) = rec.masks(true);
        let (mut decoded, mut plane) = (0u64, 0u64);
        if let Some((m, _)) = user {
            let (w, rows) = m.bounds.size();
            let max_side = if self.h.psb { 300_000 } else { 30_000 };
            if w > max_side || rows > max_side {
                return Ok(None);
            }
            decoded = w as u64 * rows as u64;
            plane = row_bytes(w, self.h.depth) as u64 * rows as u64;
        }
        if let Some(v) = vector {
            let region = v.region(self.vector_area(rec));
            decoded = decoded.saturating_add(pixels(region));
            if let Some((m, _)) = user {
                decoded = decoded.saturating_add(pixels(overlap((m.bounds.edges(), m.outside()), (region, v.beyond()))));
            }
        }
        Ok(Some((decoded, decoded.saturating_add(plane))))
    }

    /// Does record `i` store pixels that are all fully transparent, so that it paints nothing?
    /// Its transparency is read once. `false` when it stores none, or has no transparency, or its
    /// transparency can't be read within the memory allowed or is damaged (drawing it says so), or
    /// [`Self::look`]'s allowance is used up; one that didn't fit the memory allowed is read again
    /// the next time.
    fn clear(&self, i: usize) -> Result<bool, String> {
        if let Some(clear) = self.clear.get(i).and_then(Cell::get) {
            return Ok(clear);
        }
        let rec = self.record(i)?;
        let clear = if rec.draws_nothing() || rec.color_over_canvas() {
            false
        } else {
            let Some(shown) = self.shown(i, 0)? else { return Ok(false) };
            shown.is_empty()
        };
        if let Some(c) = self.clear.get(i) {
            c.set(Some(clear));
        }
        Ok(clear)
    }

    /// Does record `i` have a layer mask, switched on, that hides all of it? The mask is 0 over every
    /// pixel that isn't fully transparent of the layers whose stored pixels show where it draws: a
    /// layer's own, and a group's those of its visible layers, in the groups inside it too (every
    /// pixel of a layer whose transparency can't be read). For an adjustment layer, a layer that stores no
    /// pixels and a group with one of those in it, which can change pixels anywhere below them, it
    /// is 0 everywhere, the value outside it included. The mask is read once. `false` when it has
    /// none, or it can't be read within the memory allowed or is damaged (drawing it says so), or
    /// [`Self::look`]'s allowance is used up; a `false` that a read skipped for lack of memory
    /// decided is worked out again the next time. `group` says the record opens a group.
    fn masked_out(&self, i: usize, group: bool) -> Result<bool, String> {
        if let Some(out) = self.masked_out.get(i).and_then(Cell::get) {
            return Ok(out);
        }
        let rec = self.record(i)?;
        // The layers whose stored pixels show where it draws, when they all do.
        let layers = if group {
            match find_group(self.tree, i) {
                Some(items) => {
                    let mut layers = vec![];
                    self.painters(items, &mut layers)?.then_some(layers)
                }
                None => None,
            }
        } else {
            (!rec.stores_nothing() && !matches!(rec.content, Content::Adjustment(_))).then(|| vec![i])
        };
        let (user, vector) = rec.masks(true);
        // The value outside its masks: 0 when either hides everything there.
        let outside = user.map_or(255, |(m, _)| m.outside()).min(vector.map_or(255, VectorMask::beyond));
        // Whether a read skipped for lack of memory decided it.
        let mut squeezed = false;
        // Held while the mask is read. One whose size is damaged takes nothing: reading it fails at
        // once.
        let (decoded, bytes) = self.mask_bytes(i)?.unwrap_or_default();
        let looked = self.looked.get();
        let out = if (layers.is_none() && outside != 0) || !self.has_mask(Some(i))? {
            false
        } else if bytes > self.room() {
            squeezed = true;
            false
        } else if !self.look(decoded, bytes)? {
            false
        } else {
            // Counted by `look` alone: the mask is read again, and counted against the import's
            // allowance, where the layer is drawn or its opacity mask is made.
            #[cfg(any(test, feature = "test-access"))]
            LOOK_MASKS.set(LOOK_MASKS.get() + 1);
            let spent = self.spent.replace(0);
            let trial = self.trial.replace(0);
            let read = self.mask(i);
            let read_bytes = self.spent.replace(spent);
            self.trial.set(trial);
            self.looked.set(looked.saturating_add(read_bytes));
            let read = read.and_then(|mask| {
                let Some(mask) = mask else { return Ok(None) };
                let place = placed(&mask);
                let columns = Shown::columns(place);
                let bits = (columns.end - columns.start) as u64 * u64::from(mask.2.height());
                if !self.look(0, bits)? {
                    return Ok(None);
                }
                let shown = Shown::read(place, |x, y| mask.2.get_pixel(x as u32, y as u32).0[0] != 0)?;
                Ok(Some((shown, place, mask.3)))
            });
            match read {
                // 0 everywhere hides all of anything.
                Ok(Some((mask, _, 0))) if mask.is_empty() => true,
                Ok(Some((mask, place, outside))) => match &layers {
                    Some(layers) => {
                        let mut hides = true;
                        for &l in layers {
                            // Every pixel counts when its transparency can't be read beside the mask.
                            let layer = match self.shown(l, bytes)? {
                                Some(layer) => layer,
                                None => {
                                    squeezed = true;
                                    Rc::new(Shown::solid(self.record(l)?.bounds.edges()))
                                }
                            };
                            if !self.hides(&mask, place, outside, &layer)? {
                                hides = false;
                                break;
                            }
                        }
                        hides
                    }
                    None => false,
                },
                Ok(None) => false,
                Err(e) if e == cancel::Cancelled.to_string() => return Err(e),
                // One that is damaged is as damaged the next time.
                Err(e) => {
                    squeezed = no_memory(&e) || e == OVER_ALLOWANCE || e == no_room();
                    false
                }
            }
        };
        if (out || !squeezed)
            && let Some(c) = self.masked_out.get(i)
        {
            c.set(Some(out));
        }
        Ok(out)
    }

    /// Push onto `out` the layers in `items` (in the groups inside them too) that store pixels,
    /// without the hidden ones and the ones clipped to those, which never draw. `false` when one of
    /// the others can change or draw pixels where it stores none: an adjustment layer, or a fill that
    /// stores no pixels.
    fn painters(&self, items: &[Item], out: &mut Vec<usize>) -> Result<bool, String> {
        // Whether the layer the next clipped ones clip to is hidden.
        let mut base_hidden = false;
        for item in items {
            let (Item::Layer(i) | Item::Group(i, _)) = item;
            let r = self.record(*i)?;
            if !r.clipped {
                base_hidden = r.hidden;
            }
            if r.hidden || (r.clipped && base_hidden) {
                continue;
            }
            match item {
                Item::Layer(l) => {
                    if r.covers_without_drawing() || r.color_over_canvas() || matches!(r.content, Content::Adjustment(_)) {
                        return Ok(false);
                    }
                    if !r.stores_nothing() {
                        out.push(*l);
                    }
                }
                Item::Group(_, children) => {
                    if !self.painters(children, out)? {
                        return Ok(false);
                    }
                }
            }
        }
        Ok(true)
    }

    /// Does a layer mask hide every pixel of `layer`, which holds a layer's pixels that aren't fully
    /// transparent? The mask's pixels lie in `place`, `mask` holds those that aren't 0, and `outside`
    /// is its value elsewhere. `false` when [`Self::look`]'s allowance is used up.
    fn hides(&self, mask: &Shown, place: [i64; 4], outside: u8, layer: &Shown) -> Result<bool, String> {
        if layer.is_empty() {
            return Ok(true);
        }
        // Each side of the layer's place has a pixel at it that shows: one past the mask's pixels
        // takes the value outside them.
        if outside != 0 && common(layer.place, place) != layer.place {
            return Ok(false);
        }
        Ok(self.look(mask.compared(layer), 0)? && !mask.meets(layer))
    }

    /// The pixels of layer `l` that aren't fully transparent: every pixel when it stores no
    /// transparency, or one that is damaged. `None` when reading its transparency beside `beside`
    /// bytes of masks needs more memory than allowed, or [`Self::look`]'s allowance is used up. Its
    /// transparency is read once while [`Self::kept_shown`] has room for the answer.
    fn shown(&self, l: usize, beside: u64) -> Result<Option<Rc<Shown>>, String> {
        let kept = self.shown.get(l);
        if let Some(shown) = kept.and_then(OnceCell::get) {
            return Ok(Some(Rc::clone(shown)));
        }
        let rec = self.record(l)?;
        let place = rec.bounds.edges();
        let (w, rows) = rec.bounds.size();
        let max_side = if self.h.psb { 300_000 } else { 30_000 };
        let shown = match rec.channel(-1) {
            // The sides are checked first: the row's size could overflow otherwise.
            Some(data) if !rec.draws_nothing() && !rec.color_over_canvas() && w <= max_side && rows <= max_side => {
                let (depth, row) = (self.h.depth, row_bytes(w, self.h.depth));
                let bytes = (row as u64).saturating_mul(rows as u64);
                // Counted by `look` alone: the transparency is read again, and counted against the
                // import's allowance, where the layer is drawn.
                // The bits made from it ([`Shown::columns`]) are held beside it.
                let bits = (w as u64 / 8 + 2).saturating_mul(rows as u64);
                let held = bytes.saturating_add(bits);
                if held.saturating_add(beside) > self.room() || !self.look(bytes, held)? {
                    return Ok(None);
                }
                #[cfg(any(test, feature = "test-access"))]
                LOOK_DECODES.set(LOOK_DECODES.get() + 1);
                let read = self.samples(rec, data, (rows, row), end_sample(depth, false)).and_then(|plane| {
                    if depth == 8 {
                        return Shown::read(place, |x, y| plane.get(y * row + x).is_none_or(|&v| v != 0));
                    }
                    Shown::read(place, |x, y| plane.get(y * row..(y + 1) * row).is_none_or(|r| byte(sample(r, x, depth, false)) != 0))
                });
                match read {
                    Ok(shown) => shown,
                    Err(e) if no_memory(&e) => return Ok(None),
                    Err(_) => Shown::solid(place),
                }
            }
            _ => Shown::solid(place),
        };
        let shown = Rc::new(shown);
        let total = self.kept_shown.get().saturating_add(shown.bytes());
        if let Some(kept) = kept
            && total <= self.max_alloc / KEPT_SHOWN
            && kept.set(Rc::clone(&shown)).is_ok()
        {
            self.kept_shown.set(total);
        }
        Ok(Some(shown))
    }

    /// Counts visibility scan bytes and checks for cancellation.
    /// Scans beyond the first chunk require known free memory for the next read.
    /// Returns `false` when a scan exceeds the allowance or available memory.
    fn look(&self, bytes: u64, held: u64) -> Result<bool, String> {
        cancel::check().map_err(|e| e.to_string())?;
        let total = self.looked.get().saturating_add(bytes);
        let chunk = decoded_chunk(self.max_alloc);
        #[cfg(any(test, feature = "test-access"))]
        let chunk = chunk.min(LOOK_ALLOWANCE.get());
        let fits = self.looked.get() != u64::MAX && total <= self.chunks.most(chunk) && (total <= chunk || need_memory(held).is_ok());
        self.looked.set(if fits { total } else { u64::MAX });
        Ok(fits)
    }

    /// Multiply `c`'s transparency by record `i`'s layer mask.
    fn apply_mask(&self, c: &mut Canvas, i: usize) -> Result<(), String> {
        let Some((left, top, m, default)) = self.mask(i)? else { return Ok(()) };
        let (w, h) = (i64::from(m.width()), i64::from(m.height()));
        for (k, p) in c.px.iter_mut().enumerate() {
            let (x, y) = (c.left + (k % c.width.max(1)) as i64, c.top + (k / c.width.max(1)) as i64);
            let inside = (left..left + w).contains(&x) && (top..top + h).contains(&y);
            let v = if inside { m.get_pixel((x - left) as u32, (y - top) as u32).0[0] } else { default };
            p[3] *= f32::from(v) / 255.0;
        }
        Ok(())
    }

    /// What `items` (a layer list, bottom first) become, before the modes VectorCraft lacks are
    /// merged: layers clipped to the one below are merged into it, and hidden ones are left out
    /// unless `keep_hidden`. Hidden layers a clip would merge are always left out.
    fn units<'i>(&mut self, items: &'i [Item], keep_hidden: bool) -> Result<Vec<Unit<'i>>, String> {
        let mut out: Vec<Unit<'i>> = vec![];
        // The layer the next clipped layers clip to: its index in `out`, or `None` when it was left
        // out (its clipped layers go with it).
        let mut base: Option<Option<usize>> = None;
        // The next clipped layers come in unclipped: a merge with their base didn't fit.
        let mut unclipped = false;
        // The layer mask of that layer, once a merge with it needed it (see `clip`).
        let mut veil: Option<Gray> = None;
        for item in items {
            let (i, body) = match item {
                Item::Layer(i) => (*i, Body::Layer(*i)),
                Item::Group(i, children) => (*i, Body::Group(*i, children)),
            };
            let rec = self.record(i)?;
            let (name, hidden, clipped, blend) = (rec.name.clone(), rec.hidden, rec.clipped, rec.blend);
            let opacity = rec.opacity * rec.fill;
            if clipped && let Some(b) = base {
                match b {
                    // Clipped to a layer left out, or hidden itself: left out.
                    None => self.skip(i),
                    Some(_) if hidden => self.skip(i),
                    // A hidden base (with `keep_hidden`) would need the merge: it is left out with
                    // the layers clipped to it.
                    Some(b) if out.get(b).is_some_and(|u| !u.visible) => {
                        if b < out.len() {
                            let u = out.remove(b);
                            self.skip(u.record);
                        }
                        self.skip(i);
                        base = Some(None);
                    }
                    Some(b) => {
                        // Counted even when it draws nothing (an adjustment layer).
                        self.note(i)?;
                        // A clipped layer's knockout isn't applied.
                        if self.record(i)?.knockout != 0 {
                            self.unknock(i);
                        }
                        if let Some(u) = out.get_mut(b) {
                            u.base = true;
                        }
                        let spent = self.spent.get();
                        let outer = self.try_from_here();
                        let made = !unclipped && self.clip(&mut out, b, &body, i, &name, blend, opacity, &mut veil)?;
                        self.tried(outer, made)?;
                        if made {
                            continue;
                        }
                        self.refund(spent)?;
                        // The merge doesn't fit: this layer and the next ones clipped to the same
                        // base come in as layers of their own; an adjustment layer, which would
                        // change more than its base, isn't applied.
                        unclipped = true;
                        if self.adjustment(&body)?.is_some() {
                            self.squeezed += 1;
                            self.unadjust(i);
                            continue;
                        }
                        self.unclip(i);
                        out.push(Unit { name, visible: true, opacity, blend, mask_of: Some(i), record: i, body, clip: None, base: false });
                    }
                }
                continue;
            }
            unclipped = false;
            veil = None;
            if hidden && !keep_hidden {
                self.skip(i);
                base = Some(None);
                continue;
            }
            self.note(i)?;
            out.push(Unit { name, visible: !hidden, opacity, blend, mask_of: Some(i), record: i, body, clip: None, base: false });
            base = Some(Some(out.len() - 1));
        }
        for u in &mut out {
            self.finish_clip(u);
        }
        Ok(out)
    }

    /// Merge the layer of record `i` (`body`, named `name`, drawn alone with its layer mask, at
    /// `opacity` in `blend`) into unit `b` of `out`, which it is clipped to. The base's own layer
    /// mask stays its opacity mask, which hides the clipped layers with it. `false`, with `out` as
    /// it was, when the canvases would need more memory than allowed. `veil` holds that mask once it
    /// has been read, so that it is read once for all the layers clipped to the base.
    #[allow(clippy::too_many_arguments)]
    fn clip(
        &mut self,
        out: &mut [Unit<'_>],
        b: usize,
        body: &Body<'_>,
        i: usize,
        name: &str,
        blend: Blend,
        opacity: f32,
        veil: &mut Option<Gray>,
    ) -> Result<bool, String> {
        let Some(u) = out.get(b) else { return Ok(true) };
        // The base's mask isn't applied here, but sRGB colors that it hides don't change the others.
        if veil.is_none() {
            *veil = u.mask_of.map_or(Ok(None), |m| self.veil(m, &[&u.body, body]))?;
        }
        self.behind(veil, |s| s.clip_veiled(out, b, body, i, name, blend, opacity))
    }

    /// [`Self::clip`], with the base's layer mask in [`Self::veils`].
    #[allow(clippy::too_many_arguments)]
    fn clip_veiled(
        &mut self,
        out: &mut [Unit<'_>],
        b: usize,
        body: &Body<'_>,
        i: usize,
        name: &str,
        blend: Blend,
        opacity: f32,
    ) -> Result<bool, String> {
        let Some(u) = out.get(b) else { return Ok(true) };
        let (whole, undrawn, fill, base_opacity, base_adjusts, base_adjustment) = {
            let r = self.record(u.record)?;
            let layer = matches!(u.body, Body::Layer(_));
            // The base as a layer, or as the canvas of the layers already clipped to it.
            let adjustment = (layer || u.clip.is_some()) && matches!(r.content, Content::Adjustment(_));
            (layer && r.covers_without_drawing(), layer && r.undrawn_shape(), r.fill, r.opacity, layer && r.adjust().is_some(), adjustment)
        };
        // Nothing clipped to a shape that isn't drawn is drawn either.
        if undrawn && u.clip.is_none() {
            self.clip_out(i);
            return Ok(true);
        }
        // A clipped adjustment layer changes the merged canvas in place, through its layer mask.
        let adjust = self.adjustment(body)?;
        // Its layer mask too large to read needs more memory than allowed: it isn't applied, and the
        // layers clipped above it still clip to the base.
        if adjust.is_some() && !base_adjustment && !self.mask_fits(i, 0)? {
            self.squeezed += 1;
            self.unadjust(i);
            return Ok(true);
        }
        let mut layer = match adjust {
            Some(_) => Canvas::default(),
            None => match self.draw_body(body, Some(i))? {
                Drawn::Nothing => return Ok(true),
                Drawn::TooLarge => return Ok(false),
                Drawn::Canvas(c) => c,
            },
        };
        let room = self.room();
        let layer_bytes = 16 * layer.px.len() as u64;
        let Some(u) = out.get_mut(b) else { return Ok(true) };
        if u.clip.is_none() {
            // An adjustment layer that others are clipped to isn't applied.
            if base_adjusts {
                let record = u.record;
                self.unadjust(record);
            }
            let (canvas, clip) = if whole {
                (Canvas::default(), Clip::Whole)
            } else {
                match self.draw_body(&u.body, None)? {
                    Drawn::TooLarge => return Ok(false),
                    // A base that draws nothing shows nothing of its clipped layers either.
                    Drawn::Nothing => (Canvas::default(), Clip::Shape(vec![])),
                    Drawn::Canvas(mut c) => {
                        // Its transparency, 4 bytes a pixel, is kept beside the canvas.
                        if (20 * c.px.len() as u64).saturating_add(layer_bytes) > room {
                            return Ok(false);
                        }
                        self.spend(4 * c.px.len() as u64)?;
                        let shape = c.px.iter().map(|p| p[3]).collect();
                        for p in &mut c.px {
                            p[3] = fill;
                        }
                        c.inks = c.inks.filter(|_| fill > 0.0);
                        (c, Clip::Shape(shape))
                    }
                }
            };
            u.body = Body::Merged(canvas);
            u.clip = Some(clip);
            u.opacity = base_opacity;
        }
        let Body::Merged(c) = &mut u.body else { return Ok(true) };
        if let Some(a) = adjust {
            // Clipped to an adjustment layer, it would change the layers below that one: not applied.
            if base_adjustment {
                self.unadjust(i);
                return Ok(true);
            }
            // The mask is read beside the merged canvas and the base's shape.
            let shape = match &u.clip {
                Some(Clip::Shape(s)) => 4 * s.len() as u64,
                _ => 0,
            };
            if !self.mask_fits(i, (16 * c.px.len() as u64).saturating_add(shape))? {
                self.squeezed += 1;
                self.unadjust(i);
                return Ok(true);
            }
            let mask = self.mask(i)?;
            adjust_onto(c, a, blend, opacity, mask.as_ref(), i);
            u.name.push_str(" + ");
            u.name.push_str(name);
            return Ok(true);
        }
        match &u.clip {
            Some(Clip::Shape(shape)) => {
                if (20 * c.px.len() as u64).saturating_add(layer_bytes) > room {
                    return Ok(false);
                }
                // sRGB colors that show nowhere in the shape don't change the base's.
                layer.srgb = layer.srgb && (c.srgb || self.shows_in(c, shape, &layer));
                self.same_colors(c, &mut layer, opacity);
                clip_onto(c, shape, &layer, blend, opacity, i);
            }
            _ => {
                let mut acc = (!c.px.is_empty()).then(|| std::mem::take(c));
                let laid = match self.ready(&mut acc, &mut layer, opacity, room) {
                    Ok(true) => blend_onto(&mut acc, &layer, (blend, i), opacity, Some(self.canvas()), room, &|n| self.spend(n)),
                    other => other,
                };
                *c = acc.unwrap_or_default();
                if !laid? {
                    return Ok(false);
                }
            }
        }
        u.name.push_str(" + ");
        u.name.push_str(name);
        Ok(true)
    }

    /// Unit `u`'s merged canvas, once every layer clipped to it is in: transparent outside its
    /// shape.
    fn finish_clip(&self, u: &mut Unit<'_>) {
        let Some(clip) = u.clip.take() else { return };
        let Body::Merged(c) = &mut u.body else { return };
        match clip {
            Clip::Shape(shape) => c.px.iter_mut().zip(shape).for_each(|(p, a)| p[3] *= a),
            Clip::Whole => {
                let (w, h, width) = (i64::from(self.h.width), i64::from(self.h.height), c.width.max(1));
                for (k, p) in c.px.iter_mut().enumerate() {
                    let (x, y) = (c.left + (k % width) as i64, c.top + (k / width) as i64);
                    if !(0..w).contains(&x) || !(0..h).contains(&y) {
                        p[3] = 0.0;
                    }
                }
            }
        }
    }

    /// Count what record `i` holds that doesn't come in.
    fn note(&mut self, i: usize) -> Result<(), String> {
        // Once, though a merge may draw it again.
        match self.noted.get_mut(i) {
            Some(true) => return Ok(()),
            Some(n) => {
                *n = true;
                self.noted_log.push(i);
            }
            None => {}
        }
        let (content, undrawn, effects, unread_vector, stroke, feathered) = {
            let rec = self.record(i)?;
            let empty = rec.stores_nothing();
            // A shape whose fill is switched off has none to draw.
            let undrawn = empty && !rec.unfilled && !rec.color_over_canvas();
            (rec.content, undrawn, rec.effects, rec.unread_vector, rec.stroke && empty, rec.feathered())
        };
        match content {
            Content::Type => self.notes.types += 1,
            // One the import applies is counted only where it isn't (see `unadjust`).
            Content::Adjustment(None) => self.notes.adjustments += 1,
            // A fill drawn from neither its pixels nor its color.
            Content::Fill | Content::Solid(_) if undrawn => self.notes.fills += 1,
            _ => {}
        }
        self.notes.effects += usize::from(effects);
        self.notes.vector_masks += usize::from(unread_vector);
        self.notes.strokes += usize::from(stroke);
        self.notes.feathers += usize::from(feathered);
        Ok(())
    }

    /// What [`Self::note`] has counted so far: the length of its log, and the counts.
    fn noted_so_far(&self) -> (usize, [usize; 7]) {
        let n = &self.notes;
        (self.noted_log.len(), [n.types, n.adjustments, n.fills, n.effects, n.vector_masks, n.strokes, n.feathers])
    }

    /// Forget what [`Self::note`] counted since `so_far`, for layers that are left out.
    fn unnote(&mut self, (logged, counts): (usize, [usize; 7])) {
        for i in self.noted_log.split_off(logged) {
            if let Some(n) = self.noted.get_mut(i) {
                *n = false;
            }
        }
        let n = &mut self.notes;
        [n.types, n.adjustments, n.fills, n.effects, n.vector_masks, n.strokes, n.feathers] = counts;
    }

    /// Count record `i` as a layer whose knockout isn't applied (once).
    fn unknock(&mut self, i: usize) {
        if let Some(s) = self.unknocked.get_mut(i)
            && !*s
        {
            *s = true;
            self.notes.knockouts += 1;
            self.unknock_log.push(i);
        }
    }

    /// Does unit `u`, at `level` above the units `below` it, take a shallow knockout this import
    /// applies? Only a layer or group in a group, neither clipped nor a base of clipped layers, does;
    /// in a pass-through group, only when it and the visible units below it are in the Normal mode, so
    /// that none of them blends with what is below the group. Any other knockout is counted as not
    /// applied. One at 0 opacity, or with no visible unit below it, changes nothing below it: it needs
    /// no merge, and a hidden one isn't left out for it.
    fn knocks(&mut self, u: &Unit<'_>, below: &[Unit<'_>], level: Level) -> Result<bool, String> {
        let rec = self.record(u.record)?;
        if rec.knockout == 0 {
            return Ok(false);
        }
        let normal = |u: &Unit<'_>| u.blend == Blend::Mode(BlendMode::Normal);
        let blends_out = level == Level::Pass && !(normal(u) && below.iter().filter(|b| b.visible).all(normal));
        let applies = rec.knockout == 1 && level != Level::Top && !blends_out && !rec.clipped && !u.base && !matches!(u.body, Body::Merged(_));
        // Its fill opacity isn't checked: at 0 fill it still clears what is below it.
        let changes = rec.opacity > 0.0 && below.iter().any(|b| b.visible);
        if !applies {
            self.unknock(u.record);
        }
        Ok(applies && changes)
    }

    /// Count record `i` as a hidden layer left out (once).
    fn skip(&mut self, i: usize) {
        if let Some(s) = self.skipped.get_mut(i)
            && !*s
        {
            *s = true;
            self.notes.hidden += 1;
            self.skip_log.push(i);
        }
    }

    /// Count record `i` as a layer clipped to a fill that isn't drawn (once).
    fn clip_out(&mut self, i: usize) {
        if let Some(s) = self.clipped_out.get_mut(i)
            && !*s
        {
            *s = true;
            self.notes.clipped_out += 1;
            self.clipped_out_log.push(i);
        }
    }

    /// Count record `i` as a clipped layer left unclipped (once).
    fn unclip(&mut self, i: usize) {
        self.squeezed += 1;
        if let Some(s) = self.unclipped.get_mut(i)
            && !*s
        {
            *s = true;
            self.notes.unclipped += 1;
            self.unclip_log.push(i);
        }
    }

    /// Count record `i` as an adjustment layer the import applies that wasn't applied (once).
    fn unadjust(&mut self, i: usize) {
        if let Some(s) = self.unadjusted.get_mut(i)
            && !*s
        {
            *s = true;
            self.notes.unadjusted += 1;
            self.unadjust_log.push(i);
        }
    }

    /// The adjustment `body` applies: a layer record that is an adjustment layer the import applies.
    fn adjustment(&self, body: &Body<'_>) -> Result<Option<Adjust>, String> {
        match body {
            Body::Layer(i) => Ok(self.record(*i)?.adjust()),
            _ => Ok(None),
        }
    }

    /// The records of the adjustment layers kept in `out` at `level` (in a pass-through group, to
    /// change what is below the group), those kept in the visible pass-through groups of `out`
    /// included: from the first one with nothing that draws below it in `out`, as [`Self::leading`]
    /// keeps them. A group whose layer mask hides all of it keeps none.
    fn pending(&self, out: &[Unit<'_>], level: Level) -> Result<Vec<usize>, String> {
        let (mut records, mut draws) = (vec![], false);
        if level != Level::Pass {
            return Ok(records);
        }
        // A hidden unit, kept with the hidden layers, or one at 0 opacity, changes nothing.
        for u in out.iter().filter(|u| u.visible && u.opacity > 0.0) {
            if self.adjustment(&u.body)?.is_some() {
                records.push(u.record);
                continue;
            }
            if let (Body::Group(_, items), Blend::Pass) = (&u.body, u.blend)
                && (!draws || !records.is_empty())
                && !u.mask_of.map(|g| self.masked_out(g, true)).transpose()?.unwrap_or(false)
            {
                let (inner, inner_draws) = self.leading(items)?;
                records.extend(inner);
                draws |= inner_draws;
                continue;
            }
            draws = draws || self.unit_draws(u)?;
        }
        Ok(records)
    }

    /// Does unit `u` draw? An adjustment layer, a layer that draws nothing or whose pixels are all
    /// transparent, a group of such layers, and a unit whose layer mask hides all of it, don't.
    fn unit_draws(&self, u: &Unit<'_>) -> Result<bool, String> {
        let draws = match &u.body {
            Body::Layer(i) => !self.record(*i)?.draws_nothing() && !self.clear(*i)?,
            Body::Group(_, items) => self.draws(items)?,
            // Clipped layers merged with a base that has no pixels have none either.
            Body::Merged(c) => c.px.iter().any(|p| p[3] > 0.0),
        };
        // A base merged with the layers clipped to it draws within its own pixels, or, when it covers
        // the canvas without drawing, anywhere: its mask hides all of it as it hides the base (see
        // `base_draws`).
        let hidden = |m: usize| match &u.body {
            Body::Layer(_) => self.masked_out(m, false),
            Body::Group(..) => self.masked_out(m, true),
            Body::Merged(_) => self.masked_out(m, matches!(self.record(m)?.divider, 1 | 2)),
        };
        Ok(draws && !u.mask_of.map(hidden).transpose()?.unwrap_or(false))
    }

    /// The adjustment layers the import applies that a pass-through group with the layers `items`
    /// keeps to change what is below it: from the first one with nothing that draws below it in the
    /// group (hidden and clipped layers, other adjustment layers, layers and groups at 0 opacity, and
    /// layers and groups that draw nothing aren't counted), it and every one above it, in the
    /// pass-through groups inside it too; one at 0 opacity isn't kept. Also whether anything in
    /// `items` draws.
    fn leading(&self, items: &[Item]) -> Result<(Vec<usize>, bool), String> {
        let (mut records, mut draws) = (vec![], false);
        for (k, item) in items.iter().enumerate() {
            let (i, r, children) = match item {
                Item::Layer(i) => (*i, self.record(*i)?, None),
                Item::Group(g, children) => (*g, self.record(*g)?, Some(children)),
            };
            // A clipped one draws as part of the one it is clipped to.
            if r.hidden || r.clipped {
                continue;
            }
            let (clips, drawn) = self.base_draws(items, k)?;
            // One in a mode VectorCraft lacks (an adjustment layer aside), or with a shallow knockout
            // that cuts what is below it, is merged with the layers below it in the group, which
            // takes the ones kept so far with them (see `merged`).
            if (matches!(r.blend, Blend::Other(_)) && (children.is_some() || r.adjust().is_none())) || self.cuts(items, k, clips, drawn && draws)? {
                records.clear();
            }
            // One that layers are clipped to isn't kept, and a pass-through group they are clipped to
            // is drawn alone (see `clip`). One at 0 opacity changes nothing (see `adjust_below`).
            let keeps = !clips && r.opacity * r.fill > 0.0 && (!draws || !records.is_empty());
            match children {
                None if r.adjust().is_some() && !clips => {
                    if keeps {
                        records.push(i);
                    }
                }
                // A pass-through group whose layer mask hides all of it draws and changes nothing.
                Some(children) if r.blend == Blend::Pass && keeps && !self.masked_out(i, true)? => {
                    let (inner, inner_draws) = self.leading(children)?;
                    records.extend(inner);
                    draws |= inner_draws;
                }
                _ => draws |= drawn,
            }
        }
        Ok((records, draws))
    }

    /// Does item `k` of `items`, a pass-through group's layers, take a shallow knockout that is merged
    /// with the layers below it (see [`Self::knocks`])? Only one that `clips` nothing, is in the
    /// Normal mode over visible layers in the Normal mode back to the last one merged for its mode,
    /// and where it and something below it draw (`draws`).
    fn cuts(&self, items: &[Item], k: usize, clips: bool, draws: bool) -> Result<bool, String> {
        let record = |item: &Item| match item {
            Item::Layer(i) | Item::Group(i, _) => self.record(*i),
        };
        let Some(r) = items.get(k).map(record).transpose()? else { return Ok(false) };
        let normal = Blend::Mode(BlendMode::Normal);
        if r.knockout != 1 || clips || !draws || r.blend != normal {
            return Ok(false);
        }
        for below in items.get(..k).unwrap_or_default().iter().rev() {
            let b = record(below)?;
            if b.hidden || b.clipped {
                continue;
            }
            match b.blend {
                Blend::Other(_) if matches!(below, Item::Group(..)) || b.adjust().is_none() => break,
                blend if blend != normal => return Ok(false),
                _ => {}
            }
        }
        Ok(true)
    }

    /// Does anything in `items` draw: a visible layer or group that isn't clipped and draws (see
    /// [`Self::base_draws`])?
    fn draws(&self, items: &[Item]) -> Result<bool, String> {
        for (k, item) in items.iter().enumerate() {
            let r = match item {
                Item::Layer(i) => self.record(*i)?,
                Item::Group(g, _) => self.record(*g)?,
            };
            if !r.hidden && !r.clipped && self.base_draws(items, k)?.1 {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// For item `k` of `items`, visible and not clipped: whether visible layers are clipped to it,
    /// and whether it draws, above 0 opacity: by its own pixels (a group's, those of its layers)
    /// above 0 fill, or by those of the layers clipped to it that draw, which show in its pixels at
    /// any fill, or over the canvas when it is a layer that covers it without drawing and that its
    /// layer mask doesn't hide all of.
    fn base_draws(&self, items: &[Item], k: usize) -> Result<(bool, bool), String> {
        let Some(item) = items.get(k) else { return Ok((false, false)) };
        let (r, own) = self.pixels(item)?;
        let covers = match item {
            Item::Layer(i) => r.covers_without_drawing() && !self.masked_out(*i, false)?,
            Item::Group(..) => false,
        };
        let (mut clips, mut clips_draw) = (false, false);
        for above in items.get(k + 1..).unwrap_or_default() {
            let c = match above {
                Item::Layer(i) => self.record(*i)?,
                Item::Group(g, _) => self.record(*g)?,
            };
            if !c.clipped {
                break;
            }
            if c.hidden {
                continue;
            }
            clips = true;
            if !clips_draw && c.opacity * c.fill > 0.0 {
                clips_draw = self.pixels(above)?.1;
            }
        }
        let drawn = (r.fill > 0.0 && own) || (clips_draw && (covers || own));
        Ok((clips, r.opacity > 0.0 && drawn))
    }

    /// `item`'s record, and whether it has pixels of its own: a layer that draws, or a group with
    /// something in it that draws (see [`Self::draws`]), that its layer mask doesn't hide all of.
    fn pixels(&self, item: &Item) -> Result<(&Record<'_>, bool), String> {
        Ok(match item {
            Item::Layer(i) => {
                let r = self.record(*i)?;
                (r, !r.draws_nothing() && !self.clear(*i)? && !self.masked_out(*i, false)?)
            }
            Item::Group(g, children) => (self.record(*g)?, self.draws(children)? && !self.masked_out(*g, true)?),
        })
    }

    /// `items`' units, at `level`, with the layers in blend modes VectorCraft lacks, and in a group
    /// the layers with a shallow knockout, merged with those below.
    fn merged<'i>(&mut self, items: &'i [Item], keep_hidden: bool, level: Level) -> Result<Vec<Unit<'i>>, String> {
        #[cfg(any(test, feature = "test-access"))]
        {
            let (walked, most) = WALKS.get();
            if walked >= most {
                return Err("the import walked more layer lists than the test allows".into());
            }
            WALKS.set((walked + 1, most));
        }
        let mut out: Vec<Unit<'i>> = vec![];
        for mut u in self.units(items, keep_hidden)? {
            // A hidden layer in a mode VectorCraft lacks would need the merge for its mode: it is left
            // out without being drawn.
            if !u.visible && matches!(u.blend, Blend::Other(_)) {
                self.skip(u.record);
                continue;
            }
            if self.knocks(&u, &out, level)? {
                let saved = self.saved();
                let noted = self.noted_so_far();
                let squeezed = self.squeezed;
                let outer = self.try_from_here();
                let knocked = self.knock(&out, &u)?;
                self.tried(outer, u.visible && matches!(knocked, Knocked::Merged(_)))?;
                match knocked {
                    // A hidden layer that would need the merge is left out, and nothing its drawing
                    // counted is counted.
                    Knocked::Merged(_) | Knocked::TooLarge if !u.visible => {
                        self.restore(saved)?;
                        self.unnote(noted);
                        self.skip(u.record);
                        continue;
                    }
                    Knocked::Merged(canvas) => {
                        // Adjustment layers kept below it in the group are merged with nothing to change.
                        for r in self.pending(&out, level)? {
                            self.unadjust(r);
                        }
                        self.take_merge(&mut out, &u, canvas);
                        if let Blend::Other(other) = u.blend
                            && !self.notes.merged.contains(&other.label())
                        {
                            self.notes.merged.push(other.label());
                        }
                        continue;
                    }
                    // Nothing below it, or nothing of its own, to knock out: it comes in as a layer,
                    // with the hidden layers its drawing left out (see `kept`). What its drawing
                    // read is read again when it comes in. A hidden one may still be left out by a
                    // later merge: what its drawing counted is counted when it comes in instead.
                    Knocked::Nothing if !u.visible => {
                        self.restore(saved)?;
                        self.unnote(noted);
                    }
                    // A merge below it that its held canvas left without the memory it needed may
                    // be made when they come in without it: what drawing them counted is given back
                    // and counted again then.
                    Knocked::Nothing if self.squeezed != squeezed => self.restore(saved)?,
                    Knocked::Nothing => self.refund(saved.spent)?,
                    Knocked::TooLarge => {
                        self.restore(saved)?;
                        self.squeezed += 1;
                        self.unknock(u.record);
                    }
                }
            }
            if self.adjustment(&u.body)?.is_some() {
                self.adjust_below(&mut out, u, level)?;
                continue;
            }
            let Blend::Other(other) = u.blend else {
                out.push(u);
                continue;
            };
            // A merge that can't be made counts nothing its groups would have counted.
            let saved = self.saved();
            let pending = self.pending(&out, level)?;
            let outer = self.try_from_here();
            let made = self.merge_into(&mut out, &u)?;
            self.tried(outer, made)?;
            if made {
                // Adjustment layers kept below it in the group are merged with nothing to change.
                for r in pending {
                    self.unadjust(r);
                }
                if !self.notes.merged.contains(&other.label()) {
                    self.notes.merged.push(other.label());
                }
            } else {
                self.restore(saved)?;
                self.squeezed += 1;
                self.notes.unmerged += 1;
                u.blend = Blend::Mode(BlendMode::Normal);
                out.push(u);
            }
        }
        Ok(out)
    }

    /// `out` replaced by one layer, the merge of its visible units with `top` (see
    /// [`Self::take_merge`]). `false` when the canvas would need more memory than allowed.
    fn merge_into<'i>(&mut self, out: &mut Vec<Unit<'i>>, top: &Unit<'_>) -> Result<bool, String> {
        match out.as_mut_slice() {
            // Onto the previous merge alone: composited onto its canvas, in place.
            [prev] if prev.is_merge() => {
                let mut acc = match &mut prev.body {
                    Body::Merged(c) => Some(std::mem::take(c)),
                    _ => None,
                };
                let made = self.composite(&mut acc, top);
                if let Body::Merged(c) = &mut prev.body {
                    *c = acc.unwrap_or_default();
                }
                if made? {
                    prev.name.push_str(" + ");
                    prev.name.push_str(&top.name);
                    Ok(true)
                } else {
                    Ok(false)
                }
            }
            _ => match self.merge(out, top)? {
                Some(canvas) => {
                    self.take_merge(out, top, canvas);
                    Ok(true)
                }
                None => Ok(false),
            },
        }
    }

    /// Adjustment layer `u` (one the import applies), at `level`, merged with the visible units
    /// `out` below it in its list: they become one layer, adjusted. A hidden one would need the
    /// merge and is left out. With nothing visible below it that draws (other adjustment layers and
    /// layers and groups that draw nothing or are at 0 opacity don't count), or at 0 opacity, it
    /// changes nothing
    /// and comes in as nothing, except in a pass-through group, where it is kept to change what is
    /// below the group when the group is drawn onto it; there, once one is kept (in the group or in
    /// a pass-through group in it), the ones above it are kept too, in order. One that layers are clipped to, and one whose merge needs more memory
    /// than allowed, isn't applied, and is counted.
    fn adjust_below<'i>(&mut self, out: &mut Vec<Unit<'i>>, u: Unit<'i>, level: Level) -> Result<(), String> {
        if !u.visible {
            self.skip(u.record);
            return Ok(());
        }
        // One that layers are clipped to, kept as a layer because they drew nothing or their merge
        // didn't fit, isn't applied.
        if u.base {
            self.unadjust(u.record);
            return Ok(());
        }
        if u.opacity <= 0.0 {
            return Ok(());
        }
        // A unit that draws nothing has nothing to change.
        let mut below = false;
        for b in out.iter().filter(|b| b.visible && b.opacity > 0.0) {
            below = below || self.unit_draws(b)?;
        }
        // Kept below it in the group, or in a pass-through group below it there.
        let pending = !self.pending(out, level)?.is_empty();
        if level == Level::Pass && (pending || !below) {
            out.push(u);
            return Ok(());
        }
        if !below {
            return Ok(());
        }
        let saved = self.saved();
        let outer = self.try_from_here();
        let adjusting = self.adjusting.replace(u.record);
        let made = self.merge_into(out, &u);
        self.adjusting = adjusting;
        let made = made?;
        self.tried(outer, made)?;
        if !made {
            self.restore(saved)?;
            self.squeezed += 1;
            self.unadjust(u.record);
        } else if let Blend::Other(other) = u.blend
            && !self.notes.merged.contains(&other.label())
        {
            self.notes.merged.push(other.label());
        }
        Ok(())
    }

    /// The counts as they are, for [`Self::restore`].
    fn saved(&self) -> Counts {
        self.notes.counts(self.spent.get(), self.skip_log.len(), self.unknock_log.len(), self.blank_log.len(), self.unadjust_log.len())
    }

    /// The counts as they were before a merge that couldn't be made, the bytes it spent counted as
    /// wasted (see [`Self::refund`]).
    fn restore(&mut self, c: Counts) -> Result<(), String> {
        self.refund(c.spent)?;
        for i in self.skip_log.split_off(c.skipped) {
            if let Some(s) = self.skipped.get_mut(i) {
                *s = false;
                self.notes.hidden = self.notes.hidden.saturating_sub(1);
            }
        }
        for i in self.unknock_log.split_off(c.unknocked) {
            if let Some(s) = self.unknocked.get_mut(i) {
                *s = false;
                self.notes.knockouts = self.notes.knockouts.saturating_sub(1);
            }
        }
        // The groups found since: what their drawing counted is given back, so they are drawn again.
        for g in self.blank_log.split_off(c.blank) {
            if let Some(b) = self.blank.get_mut(g) {
                *b = None;
            }
            if let Some(b) = self.laid_blank.get_mut(g) {
                *b = false;
            }
        }
        for i in self.unclip_log.split_off(c.unclipped) {
            if let Some(s) = self.unclipped.get_mut(i) {
                *s = false;
                self.notes.unclipped = self.notes.unclipped.saturating_sub(1);
            }
        }
        for i in self.clipped_out_log.split_off(c.clipped_out) {
            if let Some(s) = self.clipped_out.get_mut(i) {
                *s = false;
                self.notes.clipped_out = self.notes.clipped_out.saturating_sub(1);
            }
        }
        for i in self.unadjust_log.split_off(c.unadjusted) {
            if let Some(s) = self.unadjusted.get_mut(i) {
                *s = false;
                self.notes.unadjusted = self.notes.unadjusted.saturating_sub(1);
            }
        }
        self.notes.merged.truncate(c.merged);
        self.notes.unmerged = c.unmerged;
        Ok(())
    }

    /// The visible units `below` with `top` composited over them; `None` when the canvas would need
    /// more memory than allowed.
    fn merge(&mut self, below: &[Unit<'_>], top: &Unit<'_>) -> Result<Option<Canvas>, String> {
        let mut acc: Option<Canvas> = None;
        for u in below.iter().filter(|u| u.visible).chain([top]) {
            if !self.composite(&mut acc, u)? {
                return Ok(None);
            }
        }
        Ok(Some(acc.unwrap_or_default()))
    }

    /// `out` replaced by one layer: `canvas`, the merge of its visible units with `top`, named after
    /// them, bottom first. Its hidden units are left out.
    fn take_merge<'i>(&mut self, out: &mut Vec<Unit<'i>>, top: &Unit<'_>, canvas: Canvas) {
        let mut name = String::new();
        for (k, b) in out.iter_mut().filter(|b| b.visible).enumerate() {
            if k == 0 {
                name = std::mem::take(&mut b.name);
            } else {
                name.push_str(" + ");
                name.push_str(&b.name);
            }
        }
        if out.iter().any(|b| b.visible) {
            name.push_str(" + ");
        }
        name.push_str(&top.name);
        // Hidden layers below are left out with the rest.
        for b in out.iter().filter(|b| !b.visible).map(|b| b.record).collect::<Vec<_>>() {
            self.skip(b);
        }
        out.clear();
        out.push(Unit {
            name,
            visible: true,
            opacity: 1.0,
            blend: Blend::Mode(BlendMode::Normal),
            mask_of: None,
            record: top.record,
            body: Body::Merged(canvas),
            clip: None,
            base: false,
        });
    }

    /// The visible units `below` with `top`, a layer with a shallow knockout, knocking them out: where
    /// `top` has pixels, what is below it in its group is cleared to transparency (the group's own
    /// backdrop) and `top` is drawn there at its fill opacity; its opacity then fades all of that
    /// back toward the units below as they were. Its layer mask shapes the cut.
    fn knock(&mut self, below: &[Unit<'_>], top: &Unit<'_>) -> Result<Knocked, String> {
        let (fill, opacity) = {
            let rec = self.record(top.record)?;
            (rec.fill, rec.opacity)
        };
        let mut k = match self.draw_body(&top.body, top.mask_of)? {
            Drawn::Nothing => return Ok(Knocked::Nothing),
            Drawn::TooLarge => return Ok(Knocked::TooLarge),
            Drawn::Canvas(c) if c.px.iter().all(|p| p[3] <= 0.0) => return Ok(Knocked::Nothing),
            Drawn::Canvas(c) => c,
        };
        // At 0 fill, beside every layer below it, it cuts nothing: no canvas for them is needed.
        if fill <= 0.0 && self.beside(below, &k)? {
            return Ok(Knocked::Nothing);
        }
        // The layer's canvas is held while the units below are drawn.
        let bytes = 16 * k.px.len() as u64;
        self.held = self.held.saturating_add(bytes);
        let mut acc: Option<Canvas> = None;
        let mut drawn = Ok(true);
        for u in below.iter().filter(|u| u.visible) {
            drawn = self.composite(&mut acc, u);
            if !matches!(drawn, Ok(true)) {
                break;
            }
        }
        self.held = self.held.saturating_sub(bytes);
        if !drawn? {
            return Ok(Knocked::TooLarge);
        }
        // Nothing below draws.
        let Some(below) = acc.as_ref() else { return Ok(Knocked::Nothing) };
        // At 0 fill it draws nothing of its own: where it cuts no painted pixel below, no canvas for
        // the merge is needed.
        if fill <= 0.0 && !cuts_paint(below, &k, top.blend, opacity, top.record) {
            return Ok(Knocked::Nothing);
        }
        let clear = |c: &Canvas| c.px.iter().all(|p| p[3] <= 0.0);
        let below_clear = clear(below);
        if !self.ready(&mut acc, &mut k, fill * opacity, self.room())?
            || !knock_onto(&mut acc, &k, (top.blend, top.record), fill, opacity, self.room(), &|n| self.spend(n))?
        {
            return Ok(Knocked::TooLarge);
        }
        // Nothing below to cut, and nothing of its own drawn at its fill opacity.
        if below_clear && acc.as_ref().is_none_or(clear) {
            return Ok(Knocked::Nothing);
        }
        Ok(acc.map_or(Knocked::Nothing, Knocked::Merged))
    }

    /// Do the pixels `knock` paints lie outside the bounds of every visible unit `below`? Only the
    /// bounds of layers and of merged canvases are known without drawing them: with a group below,
    /// `false`.
    fn beside(&self, below: &[Unit<'_>], knock: &Canvas) -> Result<bool, String> {
        let width = knock.width.max(1);
        let mut painted: Option<[i64; 4]> = None;
        for (k, _) in knock.px.iter().enumerate().filter(|(_, p)| p[3] > 0.0) {
            let (x, y) = (knock.left + (k % width) as i64, knock.top + (k / width) as i64);
            painted = Some(painted.map_or([x, y, x + 1, y + 1], |[l, t, r, b]| [l.min(x), t.min(y), r.max(x + 1), b.max(y + 1)]));
        }
        let Some([left, top, right, bottom]) = painted else { return Ok(true) };
        for u in below.iter().filter(|u| u.visible) {
            let [l, t, r, b] = match &u.body {
                Body::Merged(c) => [c.left, c.top, c.left + c.width as i64, c.top + c.height as i64],
                Body::Layer(i) => {
                    let rec = self.record(*i)?;
                    match rec.content {
                        Content::Adjustment(_) => continue,
                        Content::Solid(Some(_)) if rec.color_over_canvas() => self.color_place(rec),
                        _ => {
                            let (w, h) = rec.bounds.size();
                            let (l, t) = (i64::from(rec.bounds.left), i64::from(rec.bounds.top));
                            [l, t, l + w as i64, t + h as i64]
                        }
                    }
                }
                Body::Group(..) => return Ok(false),
            };
            if l < right && left < r && t < bottom && top < b {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The bytes a merge step may still take: the memory allowed, less the copies of what is below
    /// the pass-through groups being merged.
    fn room(&self) -> u64 {
        self.max_alloc.saturating_sub(self.held)
    }

    /// Note pass-through group `g` as laying nothing onto nothing when `acc`, nothing before, still
    /// is and no layer's pixels were read since `painted`: laying its layers onto nothing again
    /// gives nothing, with the same notes.
    fn laid_nothing(&mut self, g: usize, acc: &Option<Canvas>, painted: usize) {
        if acc.is_none()
            && self.painted.get() == painted
            && let Some(b) = self.laid_blank.get_mut(g)
            && !*b
        {
            *b = true;
            self.blank_log.push(g);
        }
    }

    /// Note when group `g`, whose drawing onto a canvas with the edges `onto` just failed, fails
    /// again, when [`Self::fails`] says that it does.
    fn failed(&mut self, g: usize, onto: Option<[i64; 4]>) {
        self.fails = match self.fails {
            // What was held inside the group, such as copies of the canvas it is laid onto, comes on
            // top of what is held around it.
            Some(Fails::Beside { .. }) => Some(Fails::Beside { held: self.held, onto }),
            fails => fails,
        };
        if self.fails.is_some()
            && let Some(t) = self.too_large.get_mut(g)
        {
            *t = self.fails;
        }
    }

    /// Is group `g` known to fail with the bytes held now, drawn onto `acc` (see [`Self::failed`])?
    fn fails_again(&mut self, g: usize, acc: Option<&Canvas>) -> bool {
        let known = self.too_large.get(g).copied().flatten();
        let again = match known {
            None => false,
            Some(Fails::Always) => true,
            Some(Fails::Beside { held, onto }) => {
                let covers = onto.is_none_or(|[l, t, r, b]| {
                    acc.map(Canvas::edges).is_some_and(|[left, top, right, bottom]| left <= l && top <= t && right >= r && bottom >= b)
                });
                self.held >= held && covers
            }
        };
        if again {
            self.fails = known;
        }
        again
    }

    /// Unit `u` composited onto `acc`. A pass-through group lays its layers onto `acc` one by one,
    /// so that they blend with what is below it; at less than full opacity or with a layer mask, the
    /// result is then faded back toward `acc` as it was by the opacity and the mask. Anything else
    /// is drawn alone first. `false` when the canvas or a mask would need more memory than allowed.
    fn composite(&mut self, acc: &mut Option<Canvas>, u: &Unit<'_>) -> Result<bool, String> {
        if let (Body::Group(g, items), Blend::Pass) = (&u.body, u.blend) {
            if self.fails_again(*g, acc.as_ref()) {
                return Ok(false);
            }
            let onto = acc.as_ref().map(Canvas::edges);
            let mask = match u.mask_of {
                Some(i) if !self.mask_fits(i, 0)? => {
                    // A group at 0 opacity, or of layers that all store no pixels and draw nothing,
                    // needs no mask.
                    let mut layers = vec![];
                    if u.opacity > 0.0 && !(self.painters(items, &mut layers)? && layers.is_empty()) {
                        // With less held, a clip onto the group could draw it with nothing for the
                        // mask to hide.
                        self.fails = Some(Fails::Beside { held: self.held, onto });
                        return Ok(false);
                    }
                    None
                }
                Some(i) => self.mask(i)?,
                None => None,
            };
            // Onto nothing, a group that laid nothing onto nothing before lays nothing again.
            let (fresh, painted) = (acc.is_none(), self.painted.get());
            if fresh && self.laid_blank.get(*g) == Some(&true) {
                return Ok(true);
            }
            if u.opacity >= 1.0 && mask.is_none() {
                let laid = self.lay(acc, items, Level::Pass)?;
                if !laid {
                    self.failed(*g, onto);
                } else if fresh {
                    self.laid_nothing(*g, acc, painted);
                }
                return Ok(laid);
            }
            let bytes = acc.as_ref().map_or(0, |c| 16 * c.px.len() as u64);
            if bytes > self.room() {
                return Ok(false);
            }
            self.spend(bytes)?;
            let mut below = acc.clone();
            self.held = self.held.saturating_add(bytes);
            self.veils.push((u.opacity, mask));
            let laid = self.lay(acc, items, Level::Pass);
            let mask = self.veils.pop().and_then(|(_, m)| m);
            self.held = self.held.saturating_sub(bytes);
            if !laid? {
                self.failed(*g, onto);
                return Ok(false);
            }
            if fresh {
                self.laid_nothing(*g, acc, painted);
            }
            if let Some(after) = acc.as_mut() {
                if let Some(under) = below.as_mut() {
                    self.same_colors(after, under, 1.0);
                }
                fade(after, below.as_ref(), u.opacity, mask.as_ref());
            }
            return Ok(true);
        }
        // An adjustment layer changes `acc` where it is, through its layer mask.
        if let Some(a) = self.adjustment(&u.body)? {
            if let Some(c) = acc.as_mut() {
                let mask = match u.mask_of {
                    // A layer mask too large to read beside the canvas needs more memory than
                    // allowed: the adjustment isn't applied, and the rest of the merge goes on.
                    Some(i) if !self.mask_fits(i, 16 * c.px.len() as u64)? => {
                        // The adjustment's own merge isn't made then.
                        if self.adjusting == Some(u.record) {
                            return Ok(false);
                        }
                        self.squeezed += 1;
                        self.unadjust(u.record);
                        return Ok(true);
                    }
                    Some(i) => self.mask(i)?,
                    None => None,
                };
                adjust_onto(c, a, u.blend, u.opacity, mask.as_ref(), u.record);
            }
            return Ok(true);
        }
        let mut c = match self.draw_body(&u.body, u.mask_of)? {
            Drawn::Nothing => return Ok(true),
            Drawn::Canvas(c) => c,
            Drawn::TooLarge => return Ok(false),
        };
        self.fails = None;
        if !self.ready(acc, &mut c, u.opacity, self.room())? {
            return Ok(false);
        }
        blend_onto(acc, &c, (u.blend, u.record), u.opacity, None, self.room(), &|n| self.spend(n))
    }

    /// `items`' layers, the layers of a group at `level`, composited onto `acc` one by one; `false`
    /// when a canvas would need more memory than allowed.
    fn lay(&mut self, acc: &mut Option<Canvas>, items: &[Item], level: Level) -> Result<bool, String> {
        for c in self.merged(items, false, level)? {
            // Only what stops this drawing counts, not the merges tried before it.
            self.fails = None;
            if !self.composite(acc, &c)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Does record `mask_of` have a layer mask or a vector mask that is switched on?
    fn has_mask(&self, mask_of: Option<usize>) -> Result<bool, String> {
        let Some(i) = mask_of else { return Ok(false) };
        let (user, vector) = self.record(i)?.masks(true);
        Ok(user.is_some() || vector.is_some())
    }

    /// A unit's body drawn alone, with the layer mask of record `mask_of`, before its own opacity
    /// and blend mode. Its canvas counts against the import's allowance.
    fn draw_body(&mut self, body: &Body<'_>, mask_of: Option<usize>) -> Result<Drawn, String> {
        let mut c = match body {
            Body::Merged(c) => {
                let bytes = 16 * c.px.len() as u64;
                if bytes > self.room() {
                    return Ok(Drawn::TooLarge);
                }
                self.spend(bytes)?;
                c.clone()
            }
            Body::Layer(i) => {
                // Checked before its pixels are read: they may need more memory than allowed where
                // the layer apart doesn't, as a shape comes in as its path and a CMYK layer as its
                // inks.
                let (read, canvas) = self.drawn_bytes(*i)?;
                if read > self.max_alloc || canvas > self.room() {
                    let never = read.max(canvas) > self.max_alloc;
                    self.fails = Some(if never { Fails::Always } else { Fails::Beside { held: self.held, onto: None } });
                    return Ok(Drawn::TooLarge);
                }
                let Some((left, top, img)) = self.image(*i)? else { return Ok(Drawn::Nothing) };
                self.spend(canvas)?;
                let c = Canvas::from_image(left, top, &img);
                Canvas { srgb: self.srgb_fill(*i)?, inks: self.drawn_from_inks(*i)?.then_some(c.edges()), ..c }
            }
            Body::Group(g, _) if self.fails_again(*g, None) => return Ok(Drawn::TooLarge),
            Body::Group(g, items) => {
                let drawn = match self.blank.get(*g).cloned().flatten() {
                    Some(d) => d,
                    None => {
                        let painted = self.painted.get();
                        let mut acc: Option<Canvas> = None;
                        let mut veil = mask_of.map_or(Ok(None), |i| self.veil(i, &[body]))?;
                        // The mask counts among the bytes held when the group is known to fail.
                        let laid = self.behind(&mut veil, |s| {
                            if s.fails_again(*g, None) {
                                return Ok(false);
                            }
                            let laid = s.lay(&mut acc, items, Level::Group)?;
                            if !laid {
                                s.failed(*g, None);
                            }
                            Ok(laid)
                        })?;
                        if !laid {
                            return Ok(Drawn::TooLarge);
                        }
                        let d = acc.map_or(Drawn::Nothing, Drawn::Canvas);
                        if self.painted.get() == painted
                            && let Some(b) = self.blank.get_mut(*g)
                        {
                            *b = Some(d.clone());
                            self.blank_log.push(*g);
                        }
                        d
                    }
                };
                match drawn {
                    Drawn::Canvas(c) => c,
                    other => return Ok(other),
                }
            }
        };
        if let Some(i) = mask_of {
            if self.mask_fits(i, 0)? {
                self.apply_mask(&mut c, i)?;
            } else if c.px.iter().any(|p| p[3] > 0.0) {
                // With less held, a merge inside the group could leave nothing for the mask to hide.
                self.fails = Some(Fails::Beside { held: self.held, onto: None });
                return Ok(Drawn::TooLarge);
            }
        }
        // sRGB colors that no pixel shows don't change the colors of what they are drawn onto.
        c.srgb = c.srgb && self.shows(&c);
        c.inks = c.painted_inks();
        Ok(Drawn::Canvas(c))
    }

    /// A new layer of the document named `name`, colored as the next new layer would be.
    fn layer(&mut self, name: &str) -> Node {
        let n = Node::layer(self.doc.alloc_id(), name, LayerColor::Preset((self.layers % LAYER_COLORS.len()) as u8));
        self.layers += 1;
        n
    }

    /// `img`, colors as [`Self::image`] gives them, at `left`, `top` on the canvas as an image of
    /// the document named `name`, carrying the file's gray or RGB ICC profile. The copies the images
    /// carry take at most the memory allowed for one image together for each chunk of the file, and past
    /// the first chunk only free memory; past that, an image's colors are converted to sRGB and it
    /// carries none.
    fn image_node(&mut self, name: &str, left: i64, top: i64, mut img: RgbaImage) -> Result<Node, String> {
        let gray = self.gray_profile();
        let mut icc = None;
        if let Some((bytes, profile)) = &self.profile {
            let copy = bytes.len() as u64;
            let total = self.tagged.saturating_add(copy);
            if total <= self.max_alloc || (total <= self.chunks.most(self.max_alloc) && need_memory(copy).is_ok()) {
                self.tagged = total;
                icc = Some(bytes.to_vec());
            } else {
                // `samples_profile` keeps only profiles that convert to sRGB.
                let _converted = rgba_in_srgb(img.as_chunks_mut::<4>().0, profile, gray, &mut Scratch::default());
            }
        }
        if gray && icc.is_some() {
            return self.png_node(name, left, top, gray_image(img)?, icc);
        }
        self.png_node(name, left, top, img, icc)
    }

    /// `acc` grown to cover `src`, which goes onto it at `opacity`, and the two in the same colors
    /// ([`Self::same_colors`]). `false`, with both as they were, when they take more than `room`
    /// ([`cover`]).
    fn ready(&self, acc: &mut Option<Canvas>, src: &mut Canvas, opacity: f32, room: u64) -> Result<bool, String> {
        if !cover(acc, src, room, &|n| self.spend(n))? {
            return Ok(false);
        }
        if let Some(acc) = acc.as_mut() {
            self.same_colors(acc, src, opacity);
        }
        Ok(true)
    }

    /// Do the groups being drawn all show what they draw at `x`, `y` of the canvas ([`Self::veils`])?
    fn unveiled(&self, x: i64, y: i64) -> bool {
        self.veils.iter().all(|(opacity, mask)| *opacity > 0.0 && mask_at(mask.as_ref(), x, y) > 0)
    }

    /// Does `c` have a painted pixel that the groups being drawn show?
    fn shows(&self, c: &Canvas) -> bool {
        let width = c.width.max(1);
        c.px.iter().enumerate().any(|(k, p)| p[3] > 0.0 && self.unveiled(c.left + (k % width) as i64, c.top + (k / width) as i64))
    }

    /// Does `layer` have a painted pixel that the groups being drawn show and that lies where
    /// `shape`, the transparency of each pixel of `base`, shows `base`? Only the pixels both cover
    /// are read.
    fn shows_in(&self, base: &Canvas, shape: &[f32], layer: &Canvas) -> bool {
        let (columns, rows) = shared(base, layer);
        rows.flat_map(|y| columns.clone().map(move |x| (x, y))).any(|(x, y)| {
            let k = (y - base.top) as usize * base.width + (x - base.left) as usize;
            shape.get(k).is_some_and(|&a| a > 0.0) && layer.get(x, y).is_some_and(|p| p[3] > 0.0) && self.unveiled(x, y)
        })
    }

    /// Record `i`'s layer mask, for [`Self::veils`] while `bodies`, which it hides, are drawn alone.
    /// `None` when none of them is or holds a fill in sRGB numbers ([`Self::srgb_fill`]), when the
    /// record has no mask, or when the mask is damaged or can't be read within the memory allowed
    /// (applying it, or making the opacity mask from it, says so).
    fn veil(&self, i: usize, bodies: &[&Body<'_>]) -> Result<Option<Gray>, String> {
        // An RGB profile converts every color from sRGB or none, a gray one only grays.
        let takes_every_color =
            if self.profile.is_none() { !self.untagged_rgb() } else { !self.gray_profile() && self.in_profile([1.0; 3]).is_some() };
        if takes_every_color {
            return Ok(None);
        }
        let mut found = false;
        for body in bodies {
            found |= match body {
                Body::Layer(i) => self.srgb_fill(*i)?,
                Body::Group(_, items) => self.holds_srgb_fill(items)?,
                Body::Merged(_) => false,
            };
        }
        if !found || !self.mask_fits(i, 0)? {
            return Ok(None);
        }
        Ok(self.mask(i).unwrap_or(None))
    }

    /// What `draw` makes with `veil`, a mask from [`Self::veil`], in [`Self::veils`] and its bytes
    /// counted as held. The mask is back in `veil` afterwards. The masks held at once fit the memory
    /// allowed ([`Self::mask_fits`]), and a layer read beside them has to fit it alone
    /// ([`Self::fits`]), so that together they take at most twice that. A layer refused for the
    /// masks beside it would stop the import of a file whose layers fit.
    fn behind<T>(&mut self, veil: &mut Option<Gray>, draw: impl FnOnce(&mut Self) -> Result<T, String>) -> Result<T, String> {
        let bytes = veil.as_ref().map_or(0, |(_, _, m, _)| m.len() as u64);
        self.held = self.held.saturating_add(bytes);
        self.veils.push((1.0, veil.take()));
        let made = draw(self);
        *veil = self.veils.pop().and_then(|(_, m)| m);
        self.held = self.held.saturating_sub(bytes);
        made
    }

    /// Is one of `items`, or of the layers of the groups among them, a fill in sRGB numbers
    /// ([`Self::srgb_fill`])?
    fn holds_srgb_fill(&self, items: &[Item]) -> Result<bool, String> {
        for item in items {
            let found = match item {
                Item::Layer(i) => self.srgb_fill(*i)?,
                Item::Group(_, children) => self.holds_srgb_fill(children)?,
            };
            if found {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Canvases `a` and `b`, about to be composited with `b` at `opacity`, in the same colors: when
    /// one holds sRGB colors, the other's are converted to sRGB from the file's profile, a run of
    /// pixels at a time. sRGB colors that don't show leave the other canvas as it is.
    fn same_colors(&self, a: &mut Canvas, b: &mut Canvas, opacity: f32) {
        if a.srgb == b.srgb {
            return;
        }
        let shows = |c: &Canvas| c.px.iter().any(|p| p[3] > 0.0);
        if a.srgb && !shows(a) {
            a.srgb = false;
            return;
        }
        if b.srgb && (opacity <= 0.0 || !shows(b)) {
            b.srgb = false;
            return;
        }
        let c = if a.srgb { b } else { a };
        c.srgb = true;
        let Some((_, profile)) = &self.profile else { return };
        let gray = profile.kind == ProfileKind::Gray;
        let (mut src, mut dst) = (vec![], vec![]);
        for run in c.px.chunks_mut(4096) {
            src.clear();
            if gray {
                src.extend(run.iter().map(|p| p[0]));
            } else {
                src.extend(run.iter().flat_map(|p| [p[0], p[1], p[2]]));
            }
            dst.resize(run.len() * 3, 0.0);
            // `samples_profile` keeps only profiles that convert to sRGB.
            if profile.to_srgb_pixels(&src, &mut dst, Intent::RelativeColorimetric).is_none() {
                return;
            }
            for (p, rgb) in run.iter_mut().zip(dst.as_chunks::<3>().0) {
                let [r, g, b] = if gray { [neutral_srgb(rgb); 3] } else { *rgb };
                let [.., alpha] = *p;
                *p = [r, g, b, alpha];
            }
        }
    }

    /// `img` at `left`, `top` on the canvas as an image of the document named `name`, with the ICC
    /// profile `icc`.
    fn png_node(&mut self, name: &str, left: i64, top: i64, img: impl Into<image::DynamicImage>, icc: Option<Vec<u8>>) -> Result<Node, String> {
        let img: image::DynamicImage = img.into();
        let samples = img.as_bytes().len() as u64;
        let profile = icc.as_ref().map_or(0, |bytes| bytes.len() as u64);
        self.check_buffer(samples.saturating_add(profile).saturating_mul(2))?;
        let raster = as_png(img, icc, self.ppi).map_err(|e| e.to_string())?;
        Ok(self.raster_node(name, left, top, raster))
    }

    /// sRGB colors `img` ([`Self::srgb_fill`]) at `left`, `top` on the canvas as an image of the document
    /// named `name`, without a profile. In a file of RGB numbers without a profile, the image names sRGB as
    /// its space, which tells it from the images of those numbers.
    fn srgb_node(&mut self, name: &str, left: i64, top: i64, img: RgbaImage) -> Result<Node, String> {
        if !self.untagged_rgb() {
            return self.png_node(name, left, top, img, None);
        }
        self.check_buffer((img.as_raw().len() as u64).saturating_mul(2))?;
        let raster = as_srgb_png(img, self.ppi).map_err(|e| e.to_string())?;
        Ok(self.raster_node(name, left, top, raster))
    }

    /// Inks `img` at `left`, `top` on the canvas as a CMYK image of the document named `name`,
    /// carrying the file's CMYK ICC profile and resolution.
    fn ink_node(&mut self, name: &str, left: i64, top: i64, mut img: craft_image_codecs::Image) -> Result<Node, String> {
        // Each image keeps its own copy of the profile.
        self.spend(self.icc.map_or(0, |p| p.len() as u64))?;
        img.icc = self.icc.map(<[u8]>::to_vec);
        img.meta.dpi = self.ppi.map(|(x, y)| (x as f32, y as f32));
        let size = img.dimensions();
        let mut opts = craft_image_codecs::EncodeOptions::default();
        let (inks, profile) = (img.data().len() as u64, self.icc.map_or(0, |p| p.len() as u64));
        let compressed = ink_tiff_writer_bytes(inks, profile, 3);
        let held = if compressed <= self.max_alloc {
            opts.tiff_compression = craft_image_codecs::TiffCompression::Deflate;
            compressed
        } else {
            ink_tiff_bytes(inks, profile)
        };
        self.check_buffer(held)?;
        let tiff = craft_image_codecs::encode(&img, craft_image_codecs::Format::Tiff, &opts).map_err(|e| e.to_string())?;
        let raster = stored(tiff, "image/tiff", size, self.ppi).map_err(|e| e.to_string())?;
        Ok(self.raster_node(name, left, top, raster))
    }

    /// Image `raster` at `left`, `top` on the canvas as an image of the document named `name`.
    fn raster_node(&mut self, name: &str, left: i64, top: i64, raster: RasterImage) -> Node {
        let RasterImage { key, blob, width, height, .. } = raster;
        let xf = self.to_doc * Affine::translate((left as f64, top as f64));
        let mut n = Node::new(
            self.doc.alloc_id(),
            NodeKind::Image(Box::new(ImageObject { key: key.clone(), width, height, xf, link: None, placement: Default::default(), pixels: None })),
        );
        n.name = Some(name.to_string());
        self.doc.images.insert(key, blob);
        n
    }

    /// Layers of the document for `items`, the layers at `level`, bottom first.
    fn list(&mut self, items: &[Item], level: Level) -> Result<Vec<Arc<Node>>, String> {
        let mut out = vec![];
        for u in self.merged(items, self.hidden, level)? {
            if let Some(n) = self.node(u)? {
                out.push(Arc::new(n));
            }
        }
        Ok(out)
    }

    /// The layer of the document unit `u` becomes; `None` for a layer that draws nothing (an
    /// adjustment layer, or one without pixels).
    fn node(&mut self, u: Unit<'_>) -> Result<Option<Node>, String> {
        if let Some(k) = self.kept.get_mut(u.record) {
            *k = true;
        }
        // An adjustment layer kept in a pass-through group with nothing below it in the group: the
        // layers below the group aren't changed by it.
        if self.adjustment(&u.body)?.is_some() {
            self.unadjust(u.record);
            return Ok(None);
        }
        // A shape comes in as its path, which its vector mask then doesn't mask again.
        let shape = match &u.body {
            Body::Layer(i) => self.shape_node(&u.name, *i)?,
            _ => None,
        };
        let drawn = shape.is_some();
        let children = match &u.body {
            Body::Layer(i) => match shape {
                Some(shape) => vec![Arc::new(shape)],
                None => match self.inks(*i)? {
                    Inks::Kept(left, top, img) => vec![Arc::new(self.ink_node(&u.name, left, top, *img)?)],
                    Inks::Rgb(alpha, limited) => match self.image_with(*i, alpha)? {
                        Some((left, top, img)) => {
                            // Only final nodes count: merge trials draw through `image`, not `node`.
                            self.notes.rgb_inks += usize::from(limited);
                            self.notes.converted |= self.drawn_from_inks(*i)?;
                            let image =
                                if self.srgb_fill(*i)? { self.srgb_node(&u.name, left, top, img) } else { self.image_node(&u.name, left, top, img) };
                            vec![Arc::new(image?)]
                        }
                        None => return Ok(None),
                    },
                },
            },
            Body::Merged(c) => match c.to_image(|held| self.check_buffer(held))? {
                Some((left, top, img)) => {
                    self.notes.converted |= c.inks.is_some();
                    let image = if c.srgb { self.srgb_node(&u.name, left, top, img) } else { self.image_node(&u.name, left, top, img) };
                    vec![Arc::new(image?)]
                }
                None => return Ok(None),
            },
            Body::Group(_, items) => {
                // The group's mask becomes its opacity mask, but sRGB colors that it hides don't change
                // the others in a merge of its layers.
                let mut veil = u.mask_of.map_or(Ok(None), |m| self.veil(m, &[&u.body]))?;
                self.behind(&mut veil, |s| s.list(items, if u.blend == Blend::Pass { Level::Pass } else { Level::Group }))?
            }
        };
        let mut layer = self.layer(&u.name);
        layer.visible = u.visible;
        layer.opacity = u.opacity.clamp(0.0, 1.0);
        (layer.blend, layer.isolate) = match u.blend {
            Blend::Mode(m) => (m, matches!(u.body, Body::Group(..))),
            Blend::Pass | Blend::Other(_) => (BlendMode::Normal, false),
        };
        if let Some(c) = layer.children_mut() {
            *c = children;
        }
        if let Some(i) = u.mask_of {
            layer.extras_mut().mask = self.opacity_mask(i, drawn)?.map(Box::new);
        }
        Ok(Some(layer))
    }

    /// Record `i` as a path named `name` filled with its color, when it is a solid color fill that
    /// stores no pixels and shows inside its vector mask. A CMYK color keeps its ink amounts in a
    /// CMYK file; any other comes in as RGB, the document's gray or RGB numbers converted from its
    /// profile, which a path can't carry. [`Self::shapes`] takes the file's own numbers.
    fn shape_node(&mut self, name: &str, i: usize) -> Result<Option<Node>, String> {
        let rec = self.record(i)?;
        let (_, vector) = rec.masks(true);
        let Some(vector) = vector.filter(|v| rec.color_over_canvas() && v.is_plain() && !v.outside) else { return Ok(None) };
        let (color, own) = match rec.content {
            Content::Solid(Some(Paint::Cmyk(inks))) if self.h.mode == Mode::Cmyk => {
                let [c, m, y, k] = inks;
                (Color::cmyk(c, m, y, k), Some(ShapeColor::Cmyk(inks)))
            }
            Content::Solid(Some(paint)) => {
                let srgb = self.shown_rgb(paint);
                let (numbers, foreign) = self.file_rgb(paint);
                let own = matches!(self.h.mode, Mode::Rgb | Mode::Indexed) && (!foreign || self.untagged_rgb());
                (Color::from_display_rgb(srgb), own.then_some(ShapeColor::Rgb { numbers: (!foreign).then_some(numbers), srgb }))
            }
            _ => return Ok(None),
        };
        let (path, rule) = (vector.path.clone(), vector.rule);
        let node = self.path_node(name, &path, rule, color);
        if let Some(own) = own {
            self.shapes.insert(node.id, own);
        }
        Ok(Some(node))
    }

    /// `path`, in the canvas's pixels, as a path of the document named `name`, filled with `color`.
    fn path_node(&mut self, name: &str, path: &PathData, fill_rule: FillRule, color: Color) -> Node {
        let appearance = Appearance::basic(Fill::solid(color), Fill::None, 0.0);
        let mut n = Node::path(self.doc.alloc_id(), path.transformed(self.to_doc), appearance);
        if let NodeKind::Path { rule, .. } = &mut n.kind {
            *rule = fill_rule;
        }
        n.name = Some(name.to_string());
        n
    }

    /// Record `i`'s vector mask and layer mask as an opacity mask; without the vector mask when the
    /// layer is `drawn` in its shape. The masks that are switched off are left out when another one
    /// is on; when none is on, they are kept, switched off. A vector mask alone is its path, white
    /// where the layer shows inside it and black where it shows outside, unless its density is lower
    /// than 100%. Any other mask is a gray image, outside which the layer is hidden or shown as the
    /// value there says (a mask of no pixels hides all of it, or none). When that image doesn't fit
    /// the memory allowed, the densities aren't applied, and then the vector mask isn't, which the
    /// warnings count.
    fn opacity_mask(&mut self, i: usize, drawn: bool) -> Result<Option<OpacityMask>, String> {
        // The records outlive this borrow of the builder.
        let records = self.records;
        let rec = records.get(i).ok_or(DAMAGED)?;
        let (mut user, mut vector) = rec.masks(true);
        vector = vector.filter(|_| !drawn);
        let disabled = user.is_none() && vector.is_none();
        if disabled {
            (user, vector) = rec.masks(false);
        }
        let mut vector = vector.cloned();
        let area = self.vector_area(rec);
        let too_large = |user: Option<(MaskInfo, &Part<'_>)>, vector: Option<&VectorMask>| {
            let bytes = pixels(mask_art_place(user.map(|(m, _)| m), vector, area)).saturating_mul(5);
            self.fits(bytes).is_err()
        };
        let (mut hard, mut dropped) = (false, false);
        let path_alone = user.is_none() && vector.as_ref().is_some_and(VectorMask::is_plain);
        if !path_alone && too_large(user, vector.as_ref()) {
            hard = user.is_some_and(|(m, _)| m.density != 255) || vector.as_ref().is_some_and(|v| v.density != 255);
            user = user.map(|(m, data)| (MaskInfo { density: 255, ..m }, data));
            vector = vector.map(|v| VectorMask { density: 255, ..v });
            dropped = user.is_some() && vector.is_some() && too_large(user, vector.as_ref());
            if dropped {
                vector = None;
            }
        }
        self.notes.densities += usize::from(hard);
        self.notes.vector_masks += usize::from(dropped);
        let linked = user.is_some() || vector.as_ref().is_none_or(|v| v.linked);
        if let (None, Some(v)) = (user, &vector)
            && v.is_plain()
        {
            let art = self.path_node("Vector Mask", &v.path, v.rule, if v.outside { Color::BLACK } else { Color::WHITE });
            return Ok(Some(OpacityMask { disabled, linked, ..OpacityMask::new(art, !v.outside) }));
        }
        let Some(mut gray) = self.gray(rec, (user, vector.as_ref()))? else { return Ok(None) };
        // An opacity mask hides or shows all of what is outside its art: art over all of the layer
        // gives another value there.
        if !matches!(gray.3, 0 | 255) {
            let bytes = pixels(area);
            self.fits(bytes)?;
            self.spend_reading(bytes, bytes.saturating_add(gray.2.as_raw().len() as u64))?;
            let [left, top, right, bottom] = area;
            let (Ok(w), Ok(h)) = (u32::try_from(right - left), u32::try_from(bottom - top)) else { return Err(DAMAGED.into()) };
            let whole = image::GrayImage::from_fn(w, h, |x, y| image::Luma([value_at(&gray, left + i64::from(x), top + i64::from(y))]));
            gray = (left, top, whole, gray.3);
        }
        let (left, top, gray, default) = gray;
        // Its values are amounts of coverage, so the image carries no profile.
        let (art, clip) = if gray.width() == 0 || gray.height() == 0 {
            if default == 255 {
                return Ok(None);
            }
            let black = RgbaImage::from_pixel(1, 1, image::Rgba([0, 0, 0, 255]));
            (self.png_node("Layer Mask", left, top, black, None)?, true)
        } else {
            let held = 5 * u64::from(gray.width()) * u64::from(gray.height());
            self.fits(held)?;
            self.check_buffer(held)?;
            let rgba = RgbaImage::from_fn(gray.width(), gray.height(), |x, y| {
                let v = gray.get_pixel(x, y).0[0];
                image::Rgba([v, v, v, 255])
            });
            drop(gray);
            (self.png_node("Layer Mask", left, top, rgba, None)?, default == 0)
        };
        Ok(Some(OpacityMask { disabled, linked, ..OpacityMask::new(art, clip) }))
    }
}

/// The coverage of a pixel at `x`, `y` of the canvas with `alpha`, 0..1, in `blend`: in Dissolve
/// fully opaque or fully transparent, opaque at a share of the pixels equal to `alpha`, chosen by a
/// fixed hash of the pixel's place and of `record`, so that each layer has its own pattern; `alpha`
/// in every other mode.
fn coverage(blend: Blend, alpha: f32, x: i64, y: i64, record: usize) -> f32 {
    if !matches!(blend, Blend::Other(Other::Dissolve)) {
        return alpha;
    }
    let mut h = (x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (y as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
        ^ (record as u64).wrapping_mul(0x1656_67B1_9E37_79F9);
    h ^= h >> 31;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 29;
    // The top 24 bits, 0..1.
    let r = (h >> 40) as f32 / (1u64 << 24) as f32;
    if r < alpha { 1.0 } else { 0.0 }
}

/// The columns and rows of the canvas that both `a` and `b` cover.
fn shared(a: &Canvas, b: &Canvas) -> (Range<i64>, Range<i64>) {
    (
        a.left.max(b.left)..(a.left + a.width as i64).min(b.left + b.width as i64),
        a.top.max(b.top)..(a.top + a.height as i64).min(b.top + b.height as i64),
    )
}

/// `layer` (of record `record`) composited onto `base`, the canvas of the layer it is clipped to,
/// in `blend` at `opacity`, where the two overlap. The base's `shape` determines where the result shows.
fn clip_onto(base: &mut Canvas, shape: &[f32], layer: &Canvas, blend: Blend, opacity: f32, record: usize) {
    let (columns, rows) = shared(base, layer);
    for y in rows {
        for x in columns.clone() {
            let Some(mut s) = layer.get(x, y) else { continue };
            let k = (y - base.top) as usize * base.width + (x - base.left) as usize;
            let Some(b) = base.px.get_mut(k) else { continue };
            s[3] = coverage(blend, s[3] * opacity, x, y, record);
            if layer.inked(x, y) && s[3] > 0.0 && shape.get(k).is_some_and(|&a| a > 0.0) {
                reach(&mut base.inks, x, y);
            }
            *b = over(blend, *b, s);
        }
    }
}

/// The value of `mask` (its place, its gray values and the value outside it) at `x`, `y` of the
/// canvas; 255 without one.
fn mask_at(mask: Option<&Gray>, x: i64, y: i64) -> u8 {
    mask.map_or(255, |m| value_at(m, x, y))
}

/// `after` faded back toward `before` (transparent where it has no pixels) by `opacity` times the
/// value of `mask` ([`mask_at`]) at each pixel, in premultiplied color. The inks of each count where
/// it shows.
fn fade(after: &mut Canvas, before: Option<&Canvas>, opacity: f32, mask: Option<&Gray>) {
    let width = after.width.max(1);
    let (drawn, mut inks) = (after.inks, None);
    for (k, p) in after.px.iter_mut().enumerate() {
        let (x, y) = (after.left + (k % width) as i64, after.top + (k / width) as i64);
        let t = opacity * f32::from(mask_at(mask, x, y)) / 255.0;
        let b = before.and_then(|c| c.get(x, y)).unwrap_or([0.0; 4]);
        let alpha = (1.0 - t) * b[3] + t * p[3];
        if alpha <= 0.0 {
            *p = [0.0; 4];
            continue;
        }
        let shown = t * p[3] > 0.0 && drawn.is_some_and(|place| within(place, x, y));
        if shown || ((1.0 - t) * b[3] > 0.0 && before.is_some_and(|c| c.inked(x, y))) {
            reach(&mut inks, x, y);
        }
        let mix = |i: usize| ((1.0 - t) * b[3] * b[i] + t * p[3] * p[i]) / alpha;
        *p = [mix(0), mix(1), mix(2), alpha];
    }
    after.inks = inks;
}

/// `c` changed by adjustment `a` (of record `record`): at each pixel, the adjusted color is
/// composited over the color as it was in `blend`, at `opacity` times the value of `mask`
/// ([`mask_at`]) there. The transparency of each pixel stays as it was.
fn adjust_onto(c: &mut Canvas, a: Adjust, blend: Blend, opacity: f32, mask: Option<&Gray>, record: usize) {
    let width = c.width.max(1);
    let opacity = opacity.clamp(0.0, 1.0);
    for (k, p) in c.px.iter_mut().enumerate() {
        if p[3] <= 0.0 {
            continue;
        }
        let (x, y) = (c.left + (k % width) as i64, c.top + (k / width) as i64);
        let t = coverage(blend, opacity * f32::from(mask_at(mask, x, y)) / 255.0, x, y, record);
        if t <= 0.0 {
            continue;
        }
        let rgb = [p[0], p[1], p[2]];
        let [r, g, b] = a.apply(rgb);
        let mixed = over(blend, [rgb[0], rgb[1], rgb[2], 1.0], [r, g, b, t]);
        *p = [mixed[0], mixed[1], mixed[2], p[3]];
    }
}

/// `src` (of record `record`) at `opacity` composited onto `acc` (nothing when `None`) in `blend`,
/// on a canvas covering both (`acc` itself when it covers `src`; a larger one is counted with
/// `spend`). `false`, with `acc` as it was, when the canvases held, `acc` and `src` and a larger
/// canvas when one is needed, would take more than `max_alloc` bytes.
/// When the result clips to the document, `clip` limits where source ink colors show.
fn blend_onto(
    acc: &mut Option<Canvas>,
    src: &Canvas,
    (blend, record): (Blend, usize),
    opacity: f32,
    clip: Option<[i64; 4]>,
    max_alloc: u64,
    spend: &dyn Fn(u64) -> Result<(), String>,
) -> Result<bool, String> {
    if !cover(acc, src, max_alloc, spend)? {
        return Ok(false);
    }
    let Some(out) = acc.as_mut() else { return Ok(false) };
    // Only the source's rows and columns change.
    let (sw, x0, y0) = (src.width.max(1), (src.left - out.left) as usize, (src.top - out.top) as usize);
    for (k, s) in src.px.iter().enumerate() {
        let Some(p) = out.px.get_mut((y0 + k / sw) * out.width + x0 + k % sw) else { continue };
        let (x, y) = (src.left + (k % sw) as i64, src.top + (k / sw) as i64);
        let a = coverage(blend, s[3] * opacity, x, y, record);
        if src.inked(x, y) && a > 0.0 && clip.is_none_or(|place| within(place, x, y)) {
            reach(&mut out.inks, x, y);
        }
        *p = over(blend, *p, [s[0], s[1], s[2], a]);
    }
    Ok(true)
}

/// `knock` (of record `record`, in `blend`, with its `fill` and `opacity`), a layer with a shallow
/// knockout, knocking out `acc`, on a canvas covering both, as [`blend_onto`] makes it. Where
/// `knock` has pixels, its transparency is the share of `acc` cleared and replaced by its color at
/// `fill`; `opacity` then fades that back toward `acc` (in Dissolve, each pixel is cleared fully
/// or not at all, at the share its transparency times `opacity` gives). `false`, with `acc` as it
/// was, when the canvases would take more than `max_alloc` bytes.
fn knock_onto(
    acc: &mut Option<Canvas>,
    knock: &Canvas,
    (blend, record): (Blend, usize),
    fill: f32,
    opacity: f32,
    max_alloc: u64,
    spend: &dyn Fn(u64) -> Result<(), String>,
) -> Result<bool, String> {
    if !cover(acc, knock, max_alloc, spend)? {
        return Ok(false);
    }
    let Some(out) = acc.as_mut() else { return Ok(false) };
    let (fill, opacity) = (fill.clamp(0.0, 1.0), opacity.clamp(0.0, 1.0));
    let (kw, x0, y0) = (knock.width.max(1), (knock.left - out.left) as usize, (knock.top - out.top) as usize);
    for (k, s) in knock.px.iter().enumerate() {
        let Some(p) = out.px.get_mut((y0 + k / kw) * out.width + x0 + k % kw) else { continue };
        let (x, y) = (knock.left + (k % kw) as i64, knock.top + (k / kw) as i64);
        let t = coverage(blend, s[3].clamp(0.0, 1.0) * opacity, x, y, record);
        let below = p[3].clamp(0.0, 1.0);
        let alpha = (1.0 - t) * below + t * fill;
        if alpha <= 0.0 {
            *p = [0.0; 4];
            continue;
        }
        if knock.inked(x, y) && t * fill > 0.0 {
            reach(&mut out.inks, x, y);
        }
        let mix = |i: usize| ((1.0 - t) * below * p[i] + t * fill * s[i]) / alpha;
        *p = [mix(0), mix(1), mix(2), alpha];
    }
    // Inks that were cleared don't show.
    out.inks = out.painted_inks();
    Ok(true)
}

/// Does `knock`, as [`knock_onto`] takes it, clear any of a pixel of `below` that has paint?
fn cuts_paint(below: &Canvas, knock: &Canvas, blend: Blend, opacity: f32, record: usize) -> bool {
    let (kw, opacity) = (knock.width.max(1), opacity.clamp(0.0, 1.0));
    knock.px.iter().enumerate().any(|(k, s)| {
        let (x, y) = (knock.left + (k % kw) as i64, knock.top + (k / kw) as i64);
        below.get(x, y).is_some_and(|b| b[3] > 0.0) && coverage(blend, s[3].clamp(0.0, 1.0) * opacity, x, y, record) > 0.0
    })
}

/// `acc` grown, when it doesn't already, to a canvas covering itself and `src` (a new one counted
/// with `spend`). `false`, with `acc` as it was, when the canvases held, `acc` and `src` and a
/// larger canvas when one is needed, would take more than `max_alloc` bytes.
fn cover(acc: &mut Option<Canvas>, src: &Canvas, max_alloc: u64, spend: &dyn Fn(u64) -> Result<(), String>) -> Result<bool, String> {
    let (mut left, mut top, mut right, mut bottom) = (src.left, src.top, src.left + src.width as i64, src.top + src.height as i64);
    if let Some(a) = acc.as_ref() {
        left = left.min(a.left);
        top = top.min(a.top);
        right = right.max(a.left + a.width as i64);
        bottom = bottom.max(a.top + a.height as i64);
    }
    let (Ok(width), Ok(height)) = (usize::try_from(right - left), usize::try_from(bottom - top)) else { return Ok(false) };
    let held = (src.px.len() as u64).saturating_add(acc.as_ref().map_or(0, |a| a.px.len() as u64));
    let covers = acc.as_ref().is_some_and(|a| (a.left, a.top, a.width, a.height) == (left, top, width, height));
    if covers {
        if held.saturating_mul(16) > max_alloc {
            return Ok(false);
        }
    } else {
        let bytes = (width as u64).saturating_mul(height as u64).saturating_mul(16);
        if bytes.saturating_add(held.saturating_mul(16)) > max_alloc {
            return Ok(false);
        }
        spend(bytes)?;
        let srgb = acc.as_ref().map_or(src.srgb, |a| a.srgb);
        let inks = acc.as_ref().and_then(|a| a.inks);
        let mut out = Canvas { left, top, width, height, px: vec![[0.0; 4]; width * height], srgb, inks };
        if let Some(a) = acc.take() {
            for (y, row) in a.px.chunks(a.width.max(1)).enumerate() {
                let at = (a.top - top) as usize + y;
                let start = at * width + (a.left - left) as usize;
                if let Some(dst) = out.px.get_mut(start..start + row.len()) {
                    dst.copy_from_slice(row);
                }
            }
        }
        *acc = Some(out);
    }
    Ok(true)
}

/// A file read with its layers ([`import_active`]).
#[derive(Debug)]
pub struct Layers {
    /// The document made from the file, with the file's layers as its layers.
    pub doc: Document,
    /// What doesn't come in.
    pub warnings: Vec<String>,
    /// The colors that the color policies act on in place of those that the paths in `doc` have.
    pub shapes: ShapeColors,
}

/// The colors of the paths that the solid color shapes of an RGB or CMYK file came in as, in the
/// file's own numbers. An image carries the file's profile with its numbers, and a path can't: the
/// color policies of the document that takes the file in act on these instead.
#[derive(Clone, Debug, Default)]
pub struct ShapeColors {
    /// Each path's color, by the path's id. A color that can't be converted into the file's profile
    /// is not among them.
    pub fills: BTreeMap<NodeId, ShapeColor>,
    /// The ICC profile of the numbers, as the file's images carry it. Empty without one.
    pub icc: Vec<u8>,
}

/// The color of a solid color shape ([`ShapeColors`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ShapeColor {
    /// A color of an RGB file.
    Rgb {
        /// The numbers that an image of the color has in the file's profile, 0..1. In a file without a
        /// profile, `None` for a color that isn't RGB, which has no numbers of the file's.
        numbers: Option<[f32; 3]>,
        /// The color in sRGB, 0..1, for a path that the numbers can't be converted for.
        srgb: [f32; 3],
    },
    /// The ink amounts of a CMYK color in a CMYK file, 0..1.
    Cmyk([f32; 4]),
}

impl ShapeColors {
    /// `fills` with the profile they are in: `profile` in an RGB file, `inks` in a CMYK one.
    fn of(fills: BTreeMap<NodeId, ShapeColor>, profile: Option<Tagged<'_>>, inks: Option<&[u8]>) -> Self {
        let icc = match fills.values().next() {
            Some(ShapeColor::Rgb { .. }) => profile.map(|(icc, _)| icc.into_owned()),
            Some(ShapeColor::Cmyk(_)) => inks.map(<[u8]>::to_vec),
            None => None,
        };
        Self { fills, icc: icc.unwrap_or_default() }
    }
}

/// `file` with its layers as layers of the document (see the module documentation), with warnings
/// for what doesn't come in. `None` when the file has no layers (its merged image is all of it).
/// CMYK that doesn't keep its inks converts through `cmyk` (ink amounts 0..1 → sRGB). With a layer
/// comp `comp`, the layers are as it records them ([`with_comp`]).
pub(super) fn import_comp(
    file: &PsdSource<'_>,
    hidden: bool,
    comp: Option<&LayerComp>,
    max_alloc: u64,
    cmyk: impl Fn([f32; 4]) -> [f32; 3],
) -> Result<Option<Layers>, String> {
    let h = file.header()?;
    // With a comp, the merged image isn't what the comp shows: no layers is an error.
    let no_layers = || if comp.is_some() { Err("the file has no layers for the layer comp".to_string()) } else { Ok(None) };
    let Some(info) = layer_info(h) else { return no_layers() };
    let mut records = records(&info, h.psb)?;
    if records.is_empty() {
        return no_layers();
    }
    let ppi = super::ppi::psd_resolution(file).filter(|(x, y)| x.is_finite() && y.is_finite() && *x > 0.0 && *y > 0.0);
    let (sx, sy) = crate::ppi::pt_per_px(ppi);
    let frame = Frame {
        size: (f64::from(h.width), f64::from(h.height)),
        shift: (0.0, 0.0),
        limit: (crate::MAX_COORD / sx.abs(), crate::MAX_COORD / sy.abs()),
    };
    let (unread_settings, placed_layer_comps) = comp.map_or(Ok((0, 0)), |comp| with_comp(&mut records, comp, (sx, sy), frame))?;
    let items = tree(&records)?;
    // The layers that show take from the allowance before the hidden ones.
    let order = shown_first(&items, &|i| records.get(i).is_some_and(|r| r.hidden));
    let mut allowance = MAX_COMBINED;
    for i in order {
        if let Some(rec) = records.get_mut(i) {
            rec.settle_masks(frame, &mut allowance);
        }
    }
    let doc = Document::new(f64::from(h.width) * sx, f64::from(h.height) * sy);
    let (profile, unusable_profile) = match samples_profile(h) {
        Ok(profile) => (profile, None),
        Err(note) => (None, Some(note)),
    };
    let ink_profile = cmyk_profile(h);
    let mut b = Builder {
        h,
        records: &records,
        tree: &items,
        hidden,
        max_alloc,
        chunks: file.chunks(decoded_chunk(max_alloc)),
        held: 0,
        veils: vec![],
        cmyk,
        icc: ink_profile.as_ref().ok().and_then(|profile| profile.as_ref()).map(|profile| profile.bytes),
        profile,
        tagged: 0,
        shapes: BTreeMap::new(),
        doc,
        to_doc: Affine::scale_non_uniform(sx, sy),
        ppi,
        layers: 0,
        notes: Notes::default(),
        noted: vec![false; records.len()],
        noted_log: vec![],
        skipped: vec![false; records.len()],
        skip_log: vec![],
        unknocked: vec![false; records.len()],
        unknock_log: vec![],
        clipped_out: vec![false; records.len()],
        clipped_out_log: vec![],
        unclipped: vec![false; records.len()],
        unclip_log: vec![],
        unadjusted: vec![false; records.len()],
        unadjust_log: vec![],
        kept: vec![false; records.len()],
        spent: Cell::new(0),
        wasted: Cell::new(0),
        trial: Cell::new(0),
        painted: Cell::new(0),
        blank: vec![None; records.len()],
        laid_blank: vec![false; records.len()],
        blank_log: vec![],
        fails: None,
        too_large: vec![None; records.len()],
        squeezed: 0,
        adjusting: None,
        clear: vec![Cell::new(None); records.len()],
        masked_out: vec![Cell::new(None); records.len()],
        shown: vec![OnceCell::new(); records.len()],
        kept_shown: Cell::new(0),
        looked: Cell::new(0),
    };
    let layers = b.list(&items, Level::Top)?;
    // A drawing for a knockout or a clip leaves hidden layers out; those that came in anyway aren't.
    b.notes.hidden = b.skipped.iter().zip(&b.kept).filter(|&(s, k)| *s && !*k).count();
    b.notes.short_rows = records.iter().filter(|rec| rec.short_rows.get()).count();
    let unchecked = b.looked.get() == u64::MAX;
    let Builder { mut doc, notes, shapes, profile, icc, .. } = b;
    let shapes = ShapeColors::of(shapes, profile, icc);
    if !layers.is_empty() {
        doc.layers = layers;
    }
    // Groups nest up to `MAX_DEPTH`, deeper than a document may: what is too deep merges into
    // the group around it, with a warning.
    let converted = notes.converted;
    let mut warnings = notes.warnings();
    note(&mut warnings, unread_settings, COMP_SETTINGS_UNREAD);
    note(&mut warnings, placed_layer_comps, PLACED_LAYER_COMPS);
    if unchecked {
        warnings.push(UNCHECKED_WARNING.into());
    }
    warnings.extend(unusable_profile.or_else(|| ink_profile_note(ink_profile, converted)));
    doc.limit_depth_noting(&mut warnings);
    Ok(Some(Layers { doc, warnings, shapes }))
}

/// The warning for layers whose layer comp settings can't be read, for one layer and for more.
pub(super) const COMP_SETTINGS_UNREAD: (&str, &str) = (
    "1 layer's settings for the layer comp can't be read: it came in as the file stores it",
    "{n} layers' settings for the layer comp can't be read: they came in as the file stores them",
);

/// The warning for layers and groups taken to draw because [`Builder::look`]'s allowance was used up.
pub(super) const UNCHECKED_WARNING: &str =
    "checking which layers draw nothing needs more memory than allowed: adjustment layers and knockouts may not be applied where they should be";

/// The warning for placed layers whose own layer comp the chosen comp picks, for one layer and for more.
pub(super) const PLACED_LAYER_COMPS: (&str, &str) = (
    "1 placed layer shows its stored pixels, not the layer comp the comp picks for it",
    "{n} placed layers show their stored pixels, not the layer comps the comp picks for them",
);

/// [`import_comp`] without a layer comp: the layers as the file stores them, and the warnings.
#[cfg(any(test, feature = "test-access"))]
pub fn import<'a>(
    file: impl Into<PsdSource<'a>>,
    hidden: bool,
    max_alloc: u64,
    cmyk: impl Fn([f32; 4]) -> [f32; 3],
) -> Result<Option<(Document, Vec<String>)>, String> {
    let read = import_comp(&file.into(), hidden, None, max_alloc, cmyk)?;
    Ok(read.map(|layers| (layers.doc, layers.warnings)))
}

/// [`import_comp`] within the memory allowed for one image, CMYK converted with the CMYK profile
/// the file embeds or the active color settings ([`ink_converter`]): what `document.open` and
/// `file.place` read a PSD or PSB file's layers with.
pub fn import_active<'a>(file: impl Into<PsdSource<'a>>, hidden: bool, comp: Option<&LayerComp>) -> Result<Option<Layers>, String> {
    let file = file.into();
    import_comp(&file, hidden, comp, file.raster_allowance(), ink_converter(file.header()?))
}

/// Applies the visibility, position and appearance settings recorded for `comp`. A layer's
/// offset moves its pixels and masks. A group's offset moves only its masks. Each child uses its
/// own offset, if recorded. Returns the number of records kept as stored because their settings
/// can't be read or their moves exceed the coordinate range, and the number of placed layers
/// with an internal comp selection. Returns an error if the read is canceled.
fn with_comp(records: &mut [Record<'_>], comp: &LayerComp, scale: (f64, f64), frame: Frame) -> Result<(usize, usize), String> {
    let mut unread = 0;
    let mut placed_layer_comps = 0;
    for rec in records {
        let Some(shmd) = rec.shmd.take() else { continue };
        let s = match shmd.map_err(|()| UNREAD_SETTINGS.to_string()).and_then(|data| layer_settings(&data.bytes()?, comp)) {
            Ok(Some(s)) => s,
            Ok(None) => continue,
            Err(e) if e == cancel::Cancelled.to_string() => return Err(e),
            Err(_) => {
                unread += 1;
                continue;
            }
        };
        placed_layer_comps += usize::from(s.placed_layer_comp);
        if let Some((dx, dy)) = s.offset
            && move_comp_layer(rec, dx, dy, scale, frame).is_none()
        {
            unread += 1;
            continue;
        }
        if let Some(visible) = s.visible {
            rec.hidden = !visible;
        }
        if let Some(opacity) = s.opacity {
            rec.opacity = opacity;
        }
        if let Some(fill) = s.fill {
            rec.fill = fill;
        }
        if let Some(key) = s.blend {
            rec.blend = blend(&key);
        }
        if let Some(knockout) = s.knockout {
            rec.knockout = knockout;
        }
        // Effects the comp switches on aren't applied: the warnings count them.
        rec.effects |= s.effects;
    }
    Ok((unread, placed_layer_comps))
}

/// Moves the layer and its masks if every moved edge fits in an `i32` and is within
/// the document coordinate limit after converting pixels to points, and so is every point of a
/// vector mask that was within it on the canvas of `frame`.
fn move_comp_layer(rec: &mut Record<'_>, dx: i64, dy: i64, (sx, sy): (f64, f64), frame: Frame) -> Option<()> {
    let edge = |value: i32, offset, scale: f64| {
        let px = i32::try_from(i64::from(value).checked_add(offset)?).ok()?;
        ((f64::from(px) * scale).abs() <= crate::MAX_COORD).then_some(px)
    };
    let moved = |b: Bounds| {
        Some(Bounds { top: edge(b.top, dy, sy)?, left: edge(b.left, dx, sx)?, bottom: edge(b.bottom, dy, sy)?, right: edge(b.right, dx, sx)? })
    };
    let bounds = if matches!(rec.divider, 1 | 2) { rec.bounds } else { moved(rec.bounds)? };
    // Nothing moves unless everything can.
    let shift = (dx as f64, dy as f64);
    if let Some(data) = &rec.vector_data {
        let data = data.bytes().ok()?;
        if readable(&data, frame) && !readable(&data, Frame { shift, ..frame }) {
            return None;
        }
    }
    let user = match rec.mask_extras.user {
        Some(m) => Some(MaskInfo { bounds: moved(m.bounds)?, ..m }),
        None => None,
    };
    if let Some(mask) = &mut rec.mask {
        mask.bounds = moved(mask.bounds)?;
    }
    rec.mask_extras.user = user;
    rec.vector_shift = shift;
    rec.bounds = bounds;
    Some(())
}

/// What a PSD or PSB file holds (`document.psdInfo`, the PSD Import Options dialog).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PsdInfo {
    /// The large document format.
    pub psb: bool,
    /// The canvas, in pixels.
    pub width: u32,
    pub height: u32,
    /// The layers, group markers left out.
    pub layers: usize,
    /// The layers among them that are hidden.
    pub hidden: usize,
    /// The layer groups.
    pub groups: usize,
    /// The slices that come in with `importSlices` (those generated automatically, and those
    /// outside the canvas, left out).
    pub slices: usize,
}

/// What a PSD or PSB file holds, read from its header, its slices and its layer records without
/// decoding any pixels. A file without layer records, or whose layer records can't be read, has zero
/// layers. Without `layerComp`, the file opens and places as its merged image. Opening or placing
/// the file with `layerComp` returns an error. This function returns an error if the slice read is canceled.
pub fn info<'a>(file: impl Into<PsdSource<'a>>) -> Result<PsdInfo, String> {
    let file = file.into();
    let h = file.header()?;
    let records = layer_info(h).and_then(|info| records(&info, h.psb).ok()).unwrap_or_default();
    let layers = records.iter().filter(|r| r.divider == 0);
    Ok(PsdInfo {
        psb: h.psb,
        width: h.width,
        height: h.height,
        layers: layers.clone().count(),
        hidden: layers.filter(|r| r.hidden).count(),
        groups: records.iter().filter(|r| matches!(r.divider, 1 | 2)).count(),
        slices: super::psdslices::count(&file)?,
    })
}
