//! Reading Photoshop documents (PSD, and PSB, the large document format) for File › Open and
//! File › Place (#918): the merged image, the flattened picture every PSD carries after its layers,
//! as a linked PSD shows. Written from Adobe's public "Photoshop File Formats Specification"
//! (<https://www.adobe.com/devnet-apps/photoshop/fileformatashtml/>). File › Open reads the
//! layers with [`super::psdlayers`], which shares this reader. The clipping path a document names
//! ([`clipping_path`]) clips its merged image where it opens or is placed.
//!
//! Every mode Photoshop saves a merged image in is read: Bitmap, Grayscale, Duotone (as its
//! grayscale data), Indexed, RGB, CMYK and Lab, at 1, 8, 16 and 32 bits per channel, stored raw,
//! PackBits-compressed or zipped. The merged image of a document with transparency is stored on
//! white with its alpha in the first extra channel: it comes back with straight colours. A
//! Multichannel document (8 or 16 bits), whose channels are spot inks, comes back as those inks
//! printed over white in channel order ([`inks`]). The file is untrusted: every read is checked and
//! the image's size is capped before its pixels are allocated.

use std::borrow::Cow;
use std::cell::OnceCell;
use std::sync::Arc;

use craft_geom::{Anchor, AnchorKind, PathData, Point, SubPath};
use vectorcraft_color::{
    Color,
    cms::{self, CmsError, IccProfile, Intent, Lab, PROCESS_PLATES, ProfileKind, lab::lab_to_srgb},
};
use vectorcraft_doc::cancel;
use vectorcraft_doc::cmyk::{MAX_ICC, TooLarge, copied, icc_color_space, reserved, valid_icc, zeroed};
use vectorcraft_doc::separated::{InkPlate, MAX_NAME, Separated};

use super::psdsource::{Part, PsdSource, Scan};

/// Why the profile of an RGB or a CMYK image can't be used.
pub const NOT_RGB: &str = "it is damaged or isn't a profile of RGB colors";
pub const NOT_CMYK: &str = "it is damaged or isn't a profile of CMYK colors";

/// Photoshop's colour modes (the header's numbers), as far as the merged image is concerned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    Bitmap,
    Gray,
    Indexed,
    Rgb,
    Cmyk,
    Lab,
    /// Spot inks only: [`inks`] says which channels print.
    Multichannel,
}

impl Mode {
    /// The channels holding colour (an alpha channel may follow them); for Multichannel, the fewest
    /// a file has.
    pub(super) fn colors(self) -> usize {
        match self {
            Mode::Bitmap | Mode::Gray | Mode::Indexed | Mode::Multichannel => 1,
            Mode::Rgb | Mode::Lab => 3,
            Mode::Cmyk => 4,
        }
    }
}

/// Is `bytes` a Photoshop document (PSD or PSB)?
pub fn is_psd(bytes: &[u8]) -> bool {
    bytes.starts_with(b"8BPS") && matches!(bytes.get(4..6), Some([0, 1] | [0, 2]))
}

/// What a Multichannel document's image leaves out of its file.
pub const MULTICHANNEL_NOTE: &str =
    "the spot channels of this Multichannel file came in printed together as one RGB image, without plates of their own";

/// Is a PSD or PSB file in Multichannel mode?
pub(super) fn is_multichannel(file: &PsdSource<'_>) -> bool {
    file.header().is_ok_and(|h| h.mode == Mode::Multichannel)
}

/// Is `bytes` a PSB, Photoshop's large document format?
pub fn is_psb(bytes: &[u8]) -> bool {
    is_psd(bytes) && bytes.get(4..6) == Some(&[0, 2])
}

pub(super) const TRUNCATED: &str = "the PSD file is cut short";
const DAMAGED: &str = "the PSD file's header is damaged";
/// Most channels a document has. A file with this many whose merged image has transparency stores
/// that transparency as one channel more.
const MAX_CHANNELS: usize = 56;

/// Is `error` the one the channel readers give when there isn't enough memory, rather than one about
/// the file's data?
pub(super) fn no_memory(error: &str) -> bool {
    error == TooLarge::MESSAGE
}

/// Big-endian reads through `b`, each checked against its end.
pub(super) struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    pub(super) fn new(b: &'a [u8]) -> Self {
        Self { b, at: 0 }
    }
    pub(super) fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let s = self.at.checked_add(n).and_then(|end| self.b.get(self.at..end)).ok_or(TRUNCATED)?;
        self.at += n;
        Ok(s)
    }
    pub(super) fn array<const N: usize>(&mut self) -> Result<[u8; N], String> {
        self.take(N)?.try_into().map_err(|_| TRUNCATED.to_string())
    }
    pub(super) fn u8(&mut self) -> Result<u8, String> {
        self.array::<1>().map(|[v]| v)
    }
    pub(super) fn u16(&mut self) -> Result<u16, String> {
        self.array().map(u16::from_be_bytes)
    }
    pub(super) fn u32(&mut self) -> Result<u32, String> {
        self.array().map(u32::from_be_bytes)
    }
    /// A section length: 4 bytes in a PSD, 8 in a PSB.
    pub(super) fn length(&mut self, psb: bool) -> Result<usize, String> {
        let n = if psb { self.array().map(u64::from_be_bytes)? } else { u64::from(self.u32()?) };
        usize::try_from(n).map_err(|_| TRUNCATED.to_string())
    }
    /// A section: its length, then that many bytes.
    pub(super) fn section(&mut self, psb: bool) -> Result<&'a [u8], String> {
        let n = self.length(psb)?;
        self.take(n)
    }
    pub(super) fn rest(&self) -> &'a [u8] {
        self.b.get(self.at..).unwrap_or_default()
    }
}

/// The fixed-size header and the sections after it.
pub(super) struct Header<'a> {
    pub(super) psb: bool,
    channels: usize,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) depth: u16,
    pub(super) mode: Mode,
    /// Colour mode data: an indexed image's palette (256 reds, then greens, then blues).
    palette: Cow<'a, [u8]>,
    /// The image resources.
    pub(super) resources: Cow<'a, [u8]>,
    /// The merged image: its compression method, then its channels.
    pub(super) merged: Part<'a>,
    /// What the layer and mask information gives about the layers.
    blocks: LayerBlocks<'a>,
    /// The embedded CMYK profile as read, once it is asked for ([`cmyk_profile`]).
    ink_profile: OnceCell<Result<InkRead, String>>,
}

/// The header of `file`, which starts with `head`.
pub(super) fn header<'a>(head: &[u8], file: &Part<'a>) -> Result<Header<'a>, String> {
    if !is_psd(head) {
        return Err("not a PSD file".into());
    }
    let mut r = file.scan();
    r.take(4)?;
    let psb = r.u16()? == 2;
    r.take(6)?;
    let channels = usize::from(r.u16()?);
    let height = r.u32()?;
    let width = r.u32()?;
    let depth = r.u16()?;
    let mode = match r.u16()? {
        0 => Mode::Bitmap,
        // Duotone documents keep their grayscale data in the merged image.
        1 | 8 => Mode::Gray,
        2 => Mode::Indexed,
        3 => Mode::Rgb,
        4 => Mode::Cmyk,
        7 => Mode::Multichannel,
        9 => Mode::Lab,
        m => return Err(format!("the PSD file has an unknown colour mode ({m})")),
    };
    let max_side = if psb { 300_000 } else { 30_000 };
    if !(1..=MAX_CHANNELS + 1).contains(&channels)
        || channels < mode.colors()
        || !(1..=max_side).contains(&width)
        || !(1..=max_side).contains(&height)
    {
        return Err(DAMAGED.into());
    }
    let depth_ok = match mode {
        Mode::Bitmap => depth == 1,
        Mode::Indexed => depth == 8,
        Mode::Cmyk | Mode::Lab | Mode::Multichannel => matches!(depth, 8 | 16),
        Mode::Gray | Mode::Rgb => matches!(depth, 8 | 16 | 32),
    };
    if !depth_ok {
        return Err(format!("{depth}-bit PSD files in this colour mode can't be read"));
    }
    let palette = r.section(false)?;
    let resources = r.section(false)?;
    let layers = r.section(psb)?;
    // Multichannel mode has no layers and no transparency: the merged image is all of the document.
    let layers = if mode == Mode::Multichannel { layers.sub(0, 0)? } else { layers };
    let palette = palette.sub(0, palette.len().min(PALETTE))?;
    let (palette, resources) = (palette.bytes()?, held_resources(&resources)?);
    let blocks = LayerBlocks::read(&layers, psb);
    let ink_profile = OnceCell::new();
    let h = Header { psb, channels, width, height, depth, mode, palette, resources, merged: r.rest(), blocks, ink_profile };
    if channels > MAX_CHANNELS && !merged_alpha(&h) {
        return Err(DAMAGED.into());
    }
    Ok(h)
}

/// The bytes of a palette of 256 colors.
const PALETTE: u64 = 768;

/// The ids of the image resources that are read, besides the paths (2000 to 2999).
const READ_RESOURCES: [u16; 10] = [1005, 1006, 1007, PROFILE, 1045, 1050, CHANNEL_IDS, 1065, ALTERNATE_SPOT_COLORS, 1077];

/// The id of the image resource that holds the ICC profile.
const PROFILE: u16 = 1039;

/// The bytes held of a longer profile: enough to tell that it is past [`MAX_ICC`] and not used.
const UNUSABLE_PROFILE: u32 = MAX_ICC as u32 + 2;

/// The most bytes of a block that are held whether it is read or not.
const HELD_BLOCK: u64 = 64 << 10;

/// The image resources `all`. Of more than 1 MiB on disk, the blocks of over [`HELD_BLOCK`] that are
/// never read, such as metadata, stay there: they are held as blocks without data. A profile too large
/// to use is held as its first [`UNUSABLE_PROFILE`] bytes.
fn held_resources<'a>(all: &Part<'a>) -> Result<Cow<'a, [u8]>, String> {
    if !all.is_on_disk() || all.len() <= 1 << 20 {
        return all.bytes();
    }
    let mut held = Vec::new();
    let mut r = all.scan();
    while r.rest().len() > 0 {
        let from = r.rest();
        let Ok((id, head, data)) = resource_place(&mut r) else {
            // A block that is cut short is the last one, and stays cut short.
            from.sub(0, from.len().min(HELD_BLOCK))?.append_to(&mut held)?;
            break;
        };
        // The bytes of the data that are held, when not all are: an even number, so none follows them.
        let shortened = match id {
            PROFILE if data > u64::from(UNUSABLE_PROFILE) => Some(UNUSABLE_PROFILE),
            _ if data > HELD_BLOCK && !READ_RESOURCES.contains(&id) && !(2000..=2999).contains(&id) => Some(0),
            _ => None,
        };
        if let Some(len) = shortened {
            // The head ends with the length of the data.
            from.sub(0, head - 4)?.append_to(&mut held)?;
            held.try_reserve(4).map_err(|_| TooLarge::MESSAGE)?;
            held.extend_from_slice(&len.to_be_bytes());
            from.sub(head, len.into())?.append_to(&mut held)?;
        } else {
            from.sub(0, from.len() - r.rest().len())?.append_to(&mut held)?;
        }
    }
    Ok(Cow::Owned(held))
}

/// Moves `r` past the image resource block it starts with, as [`block`] reads it → its id, the length
/// of what is before its data and that of its data.
fn resource_place(r: &mut Scan<'_>) -> Result<(u16, u64, u64), String> {
    let all = r.rest().len();
    r.take(4)?;
    let id = r.u16()?;
    let name = u64::from(r.u8()?);
    r.skip(name + (name + 1) % 2);
    let data = u64::from(r.u32()?);
    let head = all - r.rest().len();
    r.part(data)?;
    r.skip(data % 2);
    Ok((id, head, data))
}

/// The size of a Photoshop document, from its header.
pub(super) fn size<'a>(file: impl Into<PsdSource<'a>>) -> Option<(u32, u32)> {
    file.into().header().ok().map(|h| (h.width, h.height))
}

/// Whether a Photoshop document's merged image is black-and-white or gray, or has a palette of grays.
pub(super) fn is_gray<'a>(file: impl Into<PsdSource<'a>>) -> bool {
    file.into().header().is_ok_and(|h| match h.mode {
        Mode::Bitmap | Mode::Gray => true,
        Mode::Indexed => h.palette.get(..768).is_some_and(|p| p[..256] == p[256..512] && p[256..512] == p[512..]),
        Mode::Rgb | Mode::Cmyk | Mode::Lab | Mode::Multichannel => false,
    })
}

/// Whether a Photoshop document stores its merged image as 8- or 16-bit RGB samples or in a palette
/// of RGB colors, with no ICC profile that can be used for them ([`samples_profile`]).
pub fn untagged_rgb<'a>(file: impl Into<PsdSource<'a>>) -> bool {
    let untagged = |h: &Header<'_>| !matches!(samples_profile(h), Ok(Some(_)));
    file.into().header().is_ok_and(|h| matches!(h.mode, Mode::Rgb | Mode::Indexed) && h.depth != 32 && untagged(h))
}

/// The resolution a Photoshop document declares (pixels per inch, across and down), from its
/// ResolutionInfo resource (1005).
pub fn resolution<'a>(file: impl Into<PsdSource<'a>>) -> Option<(f64, f64)> {
    let file = file.into();
    let h = file.header().ok()?;
    let (_, _, data) = resources(&h.resources, false).find(|(id, _, _)| *id == 0x03ed)?;
    let mut d = Reader::new(data);
    // Fixed 16.16 values, each with its unit (1: per inch, 2: per centimetre) and the unit the
    // size is shown in.
    let mut axis = || -> Option<f64> {
        let v = f64::from(d.u32().ok()?) / 65536.0;
        let unit = d.u16().ok()?;
        d.u16().ok()?;
        Some(if unit == 2 { v * 2.54 } else { v })
    };
    Some((axis()?, axis()?))
}

/// The image resource blocks of `resources`, in file order: each one's id, name (the bytes of its
/// Pascal string) and data. Stops at the first block that is cut short. With `signed`, only the
/// blocks whose signature is `8BIM` are given.
pub(super) fn resources(resources: &[u8], signed: bool) -> impl Iterator<Item = (u16, &[u8], &[u8])> {
    let mut r = Reader::new(resources);
    std::iter::from_fn(move || if r.rest().is_empty() { None } else { block(&mut r).ok() })
        .filter(move |(ours, ..)| *ours || !signed)
        .map(|(_, id, name, data)| (id, name, data))
}

/// The data of the first `8BIM` image resource block `id` of `resources`. `None` when there is
/// none before the blocks end or before a block that is cut short ahead of it. An error when
/// that block itself is cut short.
pub(super) fn resource(resources: &[u8], id: u16) -> Result<Option<&[u8]>, String> {
    let mut r = Reader::new(resources);
    while !r.rest().is_empty() {
        match block(&mut r) {
            Ok((true, i, _, data)) if i == id => return Ok(Some(data)),
            Ok(_) => {}
            Err(Some((true, i))) if i == id => return Err(TRUNCATED.into()),
            Err(_) => return Ok(None),
        }
    }
    Ok(None)
}

/// An image resource block: whether its signature is `8BIM`, its id, its name (the bytes of its
/// Pascal string) and its data.
type Block<'a> = (bool, u16, &'a [u8], &'a [u8]);

/// The image resource block that `r` starts with. The final data pad may be absent. When the
/// block is cut short, the error gives whether its signature is `8BIM` and its id, if read.
fn block<'a>(r: &mut Reader<'a>) -> Result<Block<'a>, Option<(bool, u16)>> {
    let ours = r.take(4).map_err(|_| None)? == b"8BIM";
    let id = r.u16().map_err(|_| None)?;
    let mut rest = || -> Result<(&'a [u8], &'a [u8]), String> {
        // A Pascal string padded to an even size, length byte included.
        let len = usize::from(r.u8()?);
        let name = r.take(len)?;
        r.take((len + 1) % 2)?;
        let size = usize::try_from(r.u32()?).map_err(|_| TRUNCATED.to_string())?;
        let data = r.take(size)?;
        if !r.rest().is_empty() {
            r.take(size % 2)?;
        }
        Ok((name, data))
    };
    let (name, data) = rest().map_err(|_| Some((ours, id)))?;
    Ok((ours, id, name, data))
}

/// The resource naming the document's clipping path.
const CLIPPING_PATH_NAME: u16 = 2999;

/// The saved paths' resource ids.
const SAVED_PATHS: std::ops::RangeInclusive<u16> = 2000..=2997;

/// Whether a TIFF resource tag names a clip. Borrow the tag instead of converting its byte order.
/// Unreadable blocks leave this unknown, so recovery keeps the stored composite.
fn tiff_named_clip(blocks: &[u8]) -> Option<bool> {
    let mut r = Reader::new(blocks);
    while !r.rest().is_empty() {
        let little = match r.take(4).ok()? {
            b"8BIM" => false,
            b"MIB8" => true,
            _ => return None,
        };
        let id = r.array().ok()?;
        let id = if little { u16::from_le_bytes(id) } else { u16::from_be_bytes(id) };
        let name_len = usize::from(r.u8().ok()?);
        r.take(name_len + (name_len + 1) % 2).ok()?;
        let size = r.array().ok()?;
        let size = if little { u32::from_le_bytes(size) } else { u32::from_be_bytes(size) };
        let size = usize::try_from(size).ok()?;
        r.take(size).ok()?;
        r.take(size % 2).ok()?;
        if id == CLIPPING_PATH_NAME {
            return Some(true);
        }
    }
    Some(false)
}

/// Recovers the straight alpha of a plain Photoshop raster layer. Use it only if the stored
/// RGB composite exactly describes the same layer over white.
pub(super) fn tiff_layer_transparency(
    flat: &image::RgbImage,
    layers: &[u8],
    image_resources: Option<&[u8]>,
    allowance: u64,
) -> Option<image::RgbaImage> {
    use craft_psd::{BlendMode, ColorMode, Compression, Header, ImageData, MaskData, tiff::ImageSourceData};

    // Named clips have their own meaning. Limit the optional tag parse before allocation,
    // including layer copies, parsed block records and layer byte-order conversion.
    // Resource scanning borrows its tag and accepts either byte order.
    let (width, height) = flat.dimensions();
    let canvas_bytes = (u64::from(width) * u64::from(height)).saturating_mul(7);
    let resources_bytes = image_resources.map_or(0, |blocks| blocks.len() as u64);
    let used = canvas_bytes.saturating_add(resources_bytes).saturating_add((layers.len() as u64).saturating_mul(32));
    if layers.len() > vectorcraft_doc::tiff_parts::MAX_LAYER_DATA
        || used > allowance
        || image_resources.is_some_and(|blocks| tiff_named_clip(blocks) != Some(false))
    {
        return None;
    }
    let (source, _) = ImageSourceData::from_bytes(layers).ok()?;
    let [record] = source.layer_info.as_ref()?.layers.as_slice() else { return None };
    let (layer_width, layer_height) = record.rect.size().ok()?;
    // Layer::rgba8 keeps decoded color and alpha planes alongside its RGBA output.
    let layer_bytes = layer_width.checked_mul(layer_height)?.checked_mul(9)? as u64;
    let (blend, remainder) = record.blending_ranges.data.as_chunks::<8>();
    if used.saturating_add(layer_bytes) > allowance
        || !record.is_visible()
        || record.blend_mode != BlendMode::Normal
        || record.opacity != 255
        || record.clipping != 0
        || record.flags.pixel_data_irrelevant()
        || !matches!(&record.mask, MaskData::None)
        || !remainder.is_empty()
        || blend.iter().any(|range| *range != [0, 0, 255, 255, 0, 0, 255, 255])
        || record.channels.len() != 4
        || [-1, 0, 1, 2].iter().any(|&id| record.channel(id).is_none())
        || record.extra_trailing.iter().any(|&byte| byte != 0)
        || record
            .blocks
            .iter()
            .any(|block| !matches!(&block.key, b"luni" | b"lnsr" | b"lyid" | b"clbl" | b"infx" | b"knko" | b"lspf" | b"lclr" | b"shmd" | b"fxrp"))
        || source.layer_info_key != *b"Layr"
        || source.global_blocks.iter().any(|block| matches!(&block.key, b"Layr" | b"Lr16" | b"Lr32"))
    {
        return None;
    }
    let header = Header { version: source.version, reserved: [0; 6], channels: 3, height, width, depth: 8, color_mode: ColorMode::Rgb };
    let file = source.into_psd(header, Vec::new(), ImageData::new(Compression::Raw, Vec::new()));
    let layer = file.layer(0)?.rgba8_within(allowance.saturating_sub(used)).ok()?;
    let pixels = image::RgbaImage::from_raw(layer.width, layer.height, layer.data)?;
    let mut rgba = image::RgbaImage::new(width, height);
    image::imageops::replace(&mut rgba, &pixels, i64::from(layer.left), i64::from(layer.top));

    let mut transparent = false;
    for (layer_pixel, flat_pixel) in rgba.pixels().zip(flat.pixels()) {
        let alpha = u16::from(layer_pixel[3]);
        transparent |= alpha < 255;
        for channel in 0..3 {
            let on_white = (u16::from(layer_pixel[channel]) * alpha + 255 * (255 - alpha) + 127) / 255;
            if on_white != u16::from(flat_pixel[channel]) {
                return None;
            }
        }
    }
    transparent.then_some(rgba)
}

/// The clipping path a PSD or PSB file names, in its pixel space (x across its width, y down
/// its height): the saved path (resources 2000 to 2997) whose name the clipping path resource
/// (2999) gives, both `8BIM` resources. `None` when the document names none, names a path it doesn't have, or that path
/// has no anchors or more records than [`craft_geom::path::MAX_READ_ANCHORS`]. Saved paths
/// use the even-odd rule. A path whose initial fill record says the fill starts with all pixels
/// begins with a subpath around the whole image, so its subpaths cut holes in it.
pub fn clipping_path<'a>(file: impl Into<PsdSource<'a>>) -> Option<PathData> {
    let file = file.into();
    let h = file.header().ok()?;
    let (_, _, named) = resources(&h.resources, true).find(|(id, _, _)| *id == CLIPPING_PATH_NAME)?;
    // A Pascal string, then the flatness and a fill rule, which the specification says is ignored.
    let len = usize::from(*named.first()?);
    let name = named.get(1..1 + len)?;
    let (_, _, data) = resources(&h.resources, true).find(|(id, n, _)| SAVED_PATHS.contains(id) && *n == name)?;
    // A path of more records than a document may hold anchors is left out before it is built.
    if data.len() / PATH_RECORD > craft_geom::path::MAX_READ_ANCHORS {
        return None;
    }
    let path = saved_path(data, f64::from(h.width), f64::from(h.height));
    (!path.is_empty()).then_some(path)
}

/// One record of a saved path: a selector, then 24 bytes.
const PATH_RECORD: usize = 26;

/// The saved path of path records `data`, scaled to an image `width` × `height` pixels. Knot
/// records come after their subpath's length record; one that comes before any, or past the knots
/// a length record counts, is left out, as is a last record cut short.
fn saved_path(data: &[u8], width: f64, height: f64) -> PathData {
    // A path point: a vertical, then a horizontal signed 8.24 fixed-point fraction of the image's
    // height and width.
    let fixed = |b: [u8; 4]| f64::from(i32::from_be_bytes(b)) / f64::from(1 << 24);
    let point = |[v0, v1, v2, v3, h0, h1, h2, h3]: [u8; 8]| Point::new(fixed([h0, h1, h2, h3]) * width, fixed([v0, v1, v2, v3]) * height);
    let mut subpaths: Vec<SubPath> = vec![];
    let mut all_pixels = false;
    // The knots the current subpath still takes.
    let mut left = 0usize;
    let (records, _) = data.as_chunks::<PATH_RECORD>();
    for &[s0, s1, ref body @ ..] in records {
        let [c0, c1, ..] = *body;
        let (points, _) = body.as_chunks::<8>();
        let [a, b, c] = [0, 1, 2].map(|i| points.get(i).copied().map_or(Point::ZERO, point));
        match u16::from_be_bytes([s0, s1]) {
            sel @ (0 | 3) => {
                left = usize::from(u16::from_be_bytes([c0, c1]));
                // Anchors are added as knots come: a count can claim more than follow.
                subpaths.push(SubPath::new(vec![], sel == 0));
            }
            sel @ (1 | 2 | 4 | 5) if left > 0 => {
                let Some(sp) = subpaths.last_mut() else { continue };
                left -= 1;
                let kind = if matches!(sel, 1 | 4) { AnchorKind::Smooth } else { AnchorKind::Corner };
                sp.anchors.push(Anchor { h_in: a, p: b, h_out: c, kind });
            }
            8 => all_pixels = [c0, c1] == [0, 1],
            _ => {}
        }
    }
    subpaths.retain(|s| !s.anchors.is_empty());
    if all_pixels && !subpaths.is_empty() {
        let all = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, width, height));
        subpaths.splice(0..0, all.subpaths);
    }
    PathData::new(subpaths)
}

/// Does the merged image keep its transparency in the first extra channel? Yes when there is one
/// and the file has one of these marks (the ones `craft_psd` takes in a file with layers):
///
/// - a negative layer count, in the layer info in use ([`layer_source`]) or in one before it that
///   holds just the count,
/// - a merged transparency tag after the layer info (`Mtrn`, `MTrn`, `Mt16` or `Mt32`),
/// - layers in a tagged block, and alpha channel names that name every extra channel, the first
///   "Transparency".
fn merged_alpha(h: &Header<'_>) -> bool {
    let extra = h.channels.saturating_sub(h.mode.colors());
    if extra == 0 {
        return false;
    }
    let source = layer_source(h);
    if source.as_ref().is_some_and(|s| s.transparent) || h.blocks.merged_transparency {
        return true;
    }
    source.is_some_and(|s| s.in_block && s.info.count != 0) && {
        let names = alpha_channel_names(h);
        names.len() == extra && names.first().is_some_and(|name| name == "Transparency")
    }
}

/// A layer info: the layer count, the layer records and their channels.
#[derive(Clone)]
struct LayerInfo<'a> {
    data: Part<'a>,
    /// The layer count, as stored: negative when the merged image has transparency. 0 when the layer
    /// info is too short to hold one.
    count: i16,
}

impl<'a> LayerInfo<'a> {
    fn new(data: Part<'a>) -> Self {
        Self { count: data.split_u16().map_or(0, |(count, _)| count as i16), data }
    }

    /// Does it hold layers? One of just a count says only whether the merged image has transparency.
    fn holds_layers(&self) -> bool {
        self.data.len() > 2 && self.count != 0
    }
}

/// Where the layer and mask information may keep the layers: the layer info it starts with, the first
/// of each kind in the tagged blocks at its end, and whether those say the merged image has
/// transparency.
#[derive(Default)]
struct LayerBlocks<'a> {
    /// The layer info at the start; `None` when it is cut short.
    section: Option<LayerInfo<'a>>,
    lr16: Option<LayerInfo<'a>>,
    lr32: Option<LayerInfo<'a>>,
    layr: Option<LayerInfo<'a>>,
    /// The first of `Lr16` and `Lr32`.
    deep: Option<LayerInfo<'a>>,
    /// One of them is a merged transparency tag.
    merged_transparency: bool,
}

impl<'a> LayerBlocks<'a> {
    /// Those of the layer and mask information `layers`.
    fn read(layers: &Part<'a>, psb: bool) -> Self {
        let mut found = Self { section: layers.scan().section(psb).ok().map(LayerInfo::new), ..Self::default() };
        for (key, data) in global_blocks(layers, psb) {
            found.merged_transparency |= craft_psd::TaggedBlock::new(key, vec![]).is_merged_transparency_marker();
            let kept = match &key {
                b"Lr16" => &mut found.lr16,
                b"Lr32" => &mut found.lr32,
                b"Layr" => &mut found.layr,
                _ => continue,
            };
            if kept.is_none() {
                let info = kept.insert(LayerInfo::new(data)).clone();
                if &key != b"Layr" {
                    found.deep.get_or_insert(info);
                }
            }
        }
        found
    }
}

/// The layer info in use ([`layer_source`]).
struct LayerSource<'a> {
    info: LayerInfo<'a>,
    /// It is in a tagged block.
    in_block: bool,
    /// Its count is negative, or that of one before it in the order, which holds just the count.
    transparent: bool,
}

/// The layer info in use. It is the first of these that [`LayerInfo::holds_layers`]:
///
/// 1. the first `Lr16` block of a 16-bit document or `Lr32` block of a 32-bit one,
/// 2. the first part of the layer and mask information,
/// 3. the first `Layr` block,
/// 4. the first `Lr16` or `Lr32` block.
///
/// When none does, it is the first block of the document's depth, or without one the first of the
/// others whose count isn't 0. A block with damaged records is still the one in use, as `craft_psd`
/// reads it: the layer info beside it may hold stand-in layers of another depth.
fn layer_source<'a>(h: &Header<'a>) -> Option<LayerSource<'a>> {
    /// The place of the section's own layer info in the order.
    const SECTION: usize = 1;
    let section = h.blocks.section.as_ref()?;
    let blocks = &h.blocks;
    let of_depth = match h.depth {
        16 => blocks.lr16.as_ref(),
        32 => blocks.lr32.as_ref(),
        _ => None,
    };
    let sources = [of_depth, Some(section), blocks.layr.as_ref(), blocks.deep.as_ref()];
    let first = |wanted: fn(&LayerInfo<'_>) -> bool| sources.iter().position(|source| source.is_some_and(wanted));
    let at = first(|info| info.holds_layers()).or(of_depth.map(|_| 0)).or_else(|| first(|info| info.count != 0))?;
    let info = sources.get(at).copied().flatten()?.clone();
    let transparent = sources.iter().take(at + 1).flatten().any(|info| info.count < 0);
    Some(LayerSource { info, in_block: at != SECTION, transparent })
}

/// The names the image resources give the channels after the color ones, as `craft_psd` reads them.
fn alpha_channel_names(h: &Header<'_>) -> Vec<String> {
    use craft_psd::{ColorMode, Compression, ImageData, ImageResource, LayerInfoPlacement, PsdFile, Version};
    // Far more than the names of every channel take: a longer resource gives no names.
    const MAX_NAMES: usize = 1 << 16;
    // The Unicode names, or the Pascal strings of a file without them.
    let names = [1045, 1006].into_iter().find_map(|id| Some((id, resource(&h.resources, id).ok()??)));
    let names = names.filter(|(_, data)| data.len() <= MAX_NAMES).map(|(id, data)| ImageResource::new(id, data.to_vec()));
    // Only the resources matter to the names.
    PsdFile {
        header: craft_psd::Header::new(Version::Psd, 1, 1, 1, 8, ColorMode::Grayscale),
        color_mode_data: vec![],
        resources: names.into_iter().collect(),
        layer_info: None,
        layer_info_placement: LayerInfoPlacement::Section,
        global_layer_mask: None,
        global_blocks: vec![],
        layer_mask_trailing: vec![],
        image_data: ImageData::new(Compression::Raw, vec![]),
        write_as_psb: false,
    }
    .alpha_channel_names()
}

/// Do tagged blocks with this key give an 8-byte length in a PSB?
pub(super) fn long_key(key: &[u8; 4]) -> bool {
    craft_psd::tagged::uses_long_length(craft_psd::Version::Psb, key)
}

/// The tagged blocks at the end of the layer and mask information, after the layer info and the
/// global layer mask info: each one's key and data, up to the first that can't be read.
fn global_blocks<'a>(layers: &Part<'a>, psb: bool) -> impl Iterator<Item = ([u8; 4], Part<'a>)> + use<'a> {
    let mut r = layers.scan();
    let found = r.section(psb).and_then(|_| r.section(false)).is_ok();
    let signed = |at: &[u8]| matches!(at.first_chunk(), Some(b"8BIM" | b"8B64"));
    std::iter::from_fn(move || {
        // Signature, key, length (8 bytes for some blocks of a PSB), data.
        if !found || !signed(r.peek(4).ok()?) {
            return None;
        }
        r.take(4).ok()?;
        let key = r.array::<4>().ok()?;
        let data = r.section(psb && long_key(&key)).ok()?;
        // The data is padded to 4 bytes, but some writers pad it to 2 or not at all (as `craft_psd`
        // reads it): the next block starts at the first signature within 3 bytes.
        let next = r.peek(7).unwrap_or_default();
        let pad = (0..=3u64).zip(0..).find(|&(_, pad)| next.get(pad..).is_some_and(signed)).map(|(pad, _)| pad);
        r.skip(pad.unwrap_or((4 - data.len() % 4) % 4));
        Some((key, data))
    })
}

/// The layer info that holds the document's layers ([`layer_source`]): the layer count, the layer
/// records and their channels. `None` when the file has no layers.
pub(super) fn layer_info<'a>(h: &Header<'a>) -> Option<Part<'a>> {
    layer_source(h).map(|source| source.info).filter(LayerInfo::holds_layers).map(|info| info.data)
}

/// The most bytes one channel row may take (a PSB at 32 bits).
pub(super) fn row_bytes(width: usize, depth: u16) -> usize {
    if depth == 1 { width.div_ceil(8) } else { width * usize::from(depth / 8) }
}

/// Undo PackBits: `src` into `dst` (a row; an overlong run ends with it) → the number of bytes of `dst`
/// that `src` gives. The rest stays as it is.
fn unpack_bits(mut src: &[u8], dst: &mut [u8]) -> usize {
    let mut at = 0;
    while let Some((&n, rest)) = src.split_first() {
        src = rest;
        let n = n as i8;
        if n >= 0 {
            let len = usize::from(n.unsigned_abs()) + 1;
            let (run, rest) = src.split_at(len.min(src.len()));
            src = rest;
            for &b in run {
                if let Some(d) = dst.get_mut(at) {
                    *d = b;
                }
                at += 1;
            }
        } else if n != -128 {
            let Some((&b, rest)) = src.split_first() else { break };
            src = rest;
            let len = usize::from(n.unsigned_abs()) + 1;
            for d in dst.iter_mut().skip(at).take(len) {
                *d = b;
            }
            at += len;
        }
        if at >= dst.len() {
            break;
        }
    }
    at.min(dst.len())
}

/// The bytes of one sample, repeated to fill four.
pub(super) type Sample = [u8; 4];

/// The sample of `depth` bits that [`sample`] reads as 1 when `full`, and as 0 otherwise.
pub(super) fn end_sample(depth: u16, full: bool) -> Sample {
    if depth == 32 && full {
        return 1.0f32.to_be_bytes();
    }
    // A set bit of a 1-bit channel is 0.
    [if full == (depth == 1) { 0 } else { 255 }; 4]
}

/// The sample of channel `c` of an image in `h`'s mode that leaves the paper bare: white, no ink, or
/// transparent in a channel after the colors. In an indexed image it is the lightest color.
pub(super) fn blank_sample(h: &Header<'_>, c: usize) -> Sample {
    match h.mode {
        mode if mode != Mode::Multichannel && c >= mode.colors() => end_sample(h.depth, false),
        Mode::Indexed => {
            let light = |i: u8| [0, 256, 512].map(|at| h.palette.get(at + usize::from(i)).map_or(0, |&v| u32::from(v))).iter().sum::<u32>();
            [(0..=255).max_by_key(|&i| light(i)).unwrap_or_default(); 4]
        }
        // The middle of the a and b axes.
        Mode::Lab if c > 0 => [128; 4],
        _ => end_sample(h.depth, true),
    }
}

/// Undo PackBits: `src` into the row `dst` → whether it gives the whole row. Samples of `depth` bits
/// that it doesn't give become `blank`.
fn unpack_row(src: &[u8], dst: &mut [u8], depth: u16, blank: Sample) -> bool {
    let given = unpack_bits(src, dst);
    if given == dst.len() {
        return true;
    }
    let size = usize::from(depth / 8).max(1);
    for (d, b) in dst.iter_mut().skip(given / size * size).zip(blank.iter().cycle()) {
        *d = *b;
    }
    false
}

/// The samples of the channels read.
pub(super) struct Samples {
    /// The rows of each channel, one channel after the other.
    pub(super) data: Vec<u8>,
    /// Whether PackBits rows ended early. Blank samples stand for those they lack.
    pub(super) short_rows: bool,
}

impl Samples {
    fn whole(data: Vec<u8>) -> Self {
        Self { data, short_rows: false }
    }
}

/// The first `channels` channels of the merged image, each as `height` rows of `row` bytes. An error
/// when there isn't enough memory for them, and with `strict` when a PackBits row ends early or runs
/// past its end.
fn channel_data(h: &Header<'_>, channels: usize, row: usize, strict: bool) -> Result<Samples, String> {
    use craft_psd::compression::packbits::decode_to_slice;
    let (rows, all) = (h.height as usize, h.channels);
    let (method, data) = h.merged.split_u16()?;
    let mut r = data.scan_samples();
    let wanted = channels * rows * row;
    match method {
        0 => r.part(wanted as u64)?.samples().map(Samples::whole),
        1 => {
            // Every row's byte count (4 bytes each in a PSB), channel by channel: those of the
            // channels read, then the others'.
            let size = if h.psb { 4 } else { 2 };
            let counts = r.part((channels * rows * size) as u64)?.bytes()?;
            r.part(((all - channels) * rows * size) as u64)?;
            let mut samples = Samples::whole(zeroed(wanted).map_err(|e| e.to_string())?);
            let out = samples.data.chunks_exact_mut(row);
            if strict {
                each_row(&mut r, (&counts, size), out, |_, src, dst| decode_to_slice(src, dst).map_err(|e| e.to_string()))?;
            } else {
                let blank: Vec<Sample> = (0..channels).map(|c| blank_sample(h, c)).collect();
                each_row(&mut r, (&counts, size), out, |i, src, dst| {
                    samples.short_rows |= !unpack_row(src, dst, h.depth, blank.get(i / rows).copied().unwrap_or_default());
                    Ok(())
                })?;
            }
            Ok(samples)
        }
        2 | 3 => inflate(&data, wanted, method == 3, h.depth, row).map(Samples::whole),
        m => Err(format!("the PSD file's image data uses an unknown compression ({m})")),
    }
}

/// Whether PackBits data that starts with `src` gives `len` bytes before the end of `src`. A row takes at
/// most two bytes for each one it gives, but bytes that give nothing (128) may come between them.
fn fills_row(src: &[u8], len: usize) -> bool {
    let (mut at, mut given) = (0, 0);
    while given < len {
        let Some(&n) = src.get(at) else { return false };
        let (takes, gives) = match usize::from(n) {
            n @ 0..=127 => (n + 2, n + 1),
            128 => (1, 0),
            n => (2, 257 - n),
        };
        at += takes;
        given += gives;
    }
    at < src.len()
}

/// Gives `unpack` the number of each row of `out`, its PackBits data and the row. The data of a row is the
/// next bytes of `r`, as many as its count of `size` bytes in `counts` says. What a large count says comes
/// after the data that fills the row is not read.
fn each_row<'o>(
    r: &mut Scan<'_>,
    (counts, size): (&[u8], usize),
    out: impl Iterator<Item = &'o mut [u8]>,
    mut unpack: impl FnMut(usize, &[u8], &mut [u8]) -> Result<(), String>,
) -> Result<(), String> {
    for (i, (dst, n)) in out.zip(counts.chunks_exact(size)).enumerate() {
        r.check_cancel()?;
        let count = n.iter().fold(0usize, |n, &b| n << 8 | usize::from(b));
        let src = r.take_start(count, dst.len().saturating_mul(2), |src| fills_row(src, dst.len()))?;
        unpack(i, src, dst)?;
    }
    Ok(())
}

/// Verify PackBits color rows before accepting a merged image in place of readable layers.
/// Other compression modes already reject missing color bytes in the regular merged read.
pub(super) fn check_merged_packbits(file: &PsdSource<'_>, max_alloc: u64) -> Result<(), String> {
    let h = file.header()?;
    if h.merged.split_u16().is_ok_and(|(method, _)| method == 1) {
        let channels = h.mode.colors() + usize::from(h.channels > h.mode.colors() && merged_alpha(h));
        let row = row_bytes(h.width as usize, h.depth);
        if (channels as u64 * row as u64).saturating_mul(u64::from(h.height)) > max_alloc {
            return Err("the merged PSD color data is too large to read".into());
        }
        channel_data(h, channels, row, true)?;
    }
    Ok(())
}

/// The note of a file whose merged image, the last part of the file, isn't all there.
pub const MERGED_CUT_SHORT: &str = "this PSD file ends early: part of its merged image is missing";

/// The note of a file whose merged image has rows that end early ([`Samples::short_rows`]).
pub const MERGED_ROWS_SHORT: &str = "this PSD file is damaged: the pixels missing from its merged image came in blank";

/// Checks whether `file` ends inside its merged image. A file that ends before the image has none.
pub fn merged_cut_short<'a>(file: impl Into<PsdSource<'a>>) -> Result<bool, cancel::Cancelled> {
    let file = file.into();
    let ends_early = |h| merged_ends_early(h, file.raster_allowance()).unwrap_or(true);
    let cut_short = file.header().is_ok_and(|h| h.merged.len() > 0 && ends_early(h));
    cancel::check()?;
    Ok(cut_short && file.is_readable())
}

/// Is the merged image of the file with header `h` shorter than its header and row lengths say? An error
/// when it ends inside the row lengths, or its zipped data is damaged. Of zipped data, the first `allowance`
/// bytes it unpacks to are checked.
fn merged_ends_early(h: &Header<'_>, allowance: u64) -> Result<bool, String> {
    let (method, data) = h.merged.split_u16()?;
    let (channels, rows) = (h.channels as u64, u64::from(h.height));
    let samples = (channels * rows).saturating_mul(row_bytes(h.width as usize, h.depth) as u64);
    match method {
        0 => Ok(data.len() < samples),
        // Zipped data is unpacked to find its end, up to what decoding the file may take.
        2 | 3 => data.inflates_short_of(samples.min(allowance)),
        1 => {
            let size = if h.psb { 4 } else { 2 };
            let mut r = data.scan_samples();
            let mut packed = 0u64;
            for _ in 0..channels {
                let counts = r.part(rows * size as u64)?.bytes()?;
                let count = |n: &[u8]| n.iter().fold(0u64, |n, &b| n << 8 | u64::from(b));
                packed = counts.chunks_exact(size).map(count).fold(packed, u64::saturating_add);
            }
            Ok(r.rest().len() < packed)
        }
        _ => Ok(false),
    }
}

/// `wanted` bytes of zipped image data, rows of `row` bytes; with `predicted`, each row stores the
/// difference from the sample before it. In 32-bit data a row stores the first bytes of its samples,
/// then their second bytes, and so on, and the differences run byte by byte along the whole row (as
/// psd-tools, MIT, reads it: <https://github.com/psd-tools/psd-tools>, `compression/__init__.py`).
fn inflate(src: &Part<'_>, wanted: usize, predicted: bool, depth: u16, row: usize) -> Result<Vec<u8>, String> {
    // Keep each decoded plane within the byte count admitted by the caller's memory budget.
    // Growing a Vec while reading can retain substantially more capacity than that count.
    let mut out = zeroed(wanted).map_err(|e| e.to_string())?;
    src.inflate_into(&mut out)?;
    if predicted && row > 0 {
        if depth == 1 {
            return Err("zipped 1-bit PSD image data with prediction can't be read".into());
        }
        let mut planes = vec![0u8; if depth == 32 { row } else { 0 }];
        for r in out.chunks_exact_mut(row) {
            src.check_cancel()?;
            undo_prediction(r, depth, &mut planes);
        }
    }
    Ok(out)
}

/// The samples of `depth` bits that the differences in the row `r` give ([`inflate`]), in their place.
/// `planes` has the size of the row for samples of 32 bits.
fn undo_prediction(r: &mut [u8], depth: u16, planes: &mut [u8]) {
    match depth {
        32 => {
            let w = r.len() / 4;
            let mut prev = 0u8;
            for (dst, &b) in planes.iter_mut().zip(r.iter()) {
                prev = prev.wrapping_add(b);
                *dst = prev;
            }
            for (x, s) in r.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                for (k, v) in s.iter_mut().enumerate() {
                    *v = planes.get(k * w + x).copied().unwrap_or(0);
                }
            }
        }
        16 => {
            let mut prev = 0u16;
            for s in r.as_chunks_mut::<2>().0 {
                prev = prev.wrapping_add(u16::from_be_bytes(*s));
                *s = prev.to_be_bytes();
            }
        }
        _ => (1..r.len()).for_each(|i| r[i] = r[i].wrapping_add(r[i - 1])),
    }
}

/// The transparency of a layer, as [`layer_samples`] reads it.
#[cfg(test)]
pub(super) fn layer_channel(data: &Part<'_>, rows: usize, row: usize, psb: bool, depth: u16) -> Result<Vec<u8>, String> {
    layer_samples(data, rows, row, psb, depth, end_sample(depth, false)).map(|samples| samples.data)
}

/// One channel of a layer: its compression method, then `rows` rows of `row` bytes (PackBits rows
/// after their byte counts, 4 bytes each in a PSB). A PackBits row that ends early goes on with the
/// sample `blank`.
pub(super) fn layer_samples(data: &Part<'_>, rows: usize, row: usize, psb: bool, depth: u16, blank: Sample) -> Result<Samples, String> {
    let (method, data) = data.split_u16()?;
    let mut r = data.scan_samples();
    let wanted = rows.checked_mul(row).ok_or(TRUNCATED)?;
    match method {
        0 => r.part(wanted as u64)?.samples().map(Samples::whole),
        1 => {
            let size = if psb { 4 } else { 2 };
            let counts = r.part(rows.checked_mul(size).ok_or(TRUNCATED)? as u64)?.bytes()?;
            let mut samples = Samples::whole(zeroed(wanted).map_err(|e| e.to_string())?);
            each_row(&mut r, (&counts, size), samples.data.chunks_exact_mut(row.max(1)), |_, src, dst| {
                samples.short_rows |= !unpack_row(src, dst, depth, blank);
                Ok(())
            })?;
            Ok(samples)
        }
        2 | 3 => inflate(&data, wanted, method == 3, depth, row).map(Samples::whole),
        m => Err(format!("the PSD file's layer data uses an unknown compression ({m})")),
    }
}

/// sRGB's transfer curve, for 32-bit documents, whose values are linear.
fn srgb_encode(v: f32) -> f32 {
    if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

/// Sample `x` of a channel row, 0..1.
pub(super) fn sample(row: &[u8], x: usize, depth: u16, linear: bool) -> f32 {
    match depth {
        1 => {
            // Bitmap: a set bit is black.
            let bit = row.get(x / 8).map_or(0, |b| (b >> (7 - x % 8)) & 1);
            if bit == 1 { 0.0 } else { 1.0 }
        }
        16 => row.get(x * 2..x * 2 + 2).map_or(0.0, |s| f32::from(u16::from_be_bytes([s[0], s[1]])) / 65535.0),
        32 => {
            let v = row.get(x * 4..x * 4 + 4).map_or(0.0, |s| f32::from_be_bytes([s[0], s[1], s[2], s[3]]));
            let v = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
            if linear { srgb_encode(v) } else { v }
        }
        _ => row.get(x).map_or(0.0, |&b| f32::from(b) / 255.0),
    }
}

pub(super) fn byte(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// The RGB color of a pixel whose color channels `v` gives (0..1, as stored), in `h`'s mode: the
/// file's own numbers in a gray, RGB or Indexed document ([`samples_profile`]), sRGB otherwise.
pub(super) fn to_rgb(h: &Header<'_>, v: impl Fn(usize) -> f32, cmyk: &impl Fn([f32; 4]) -> [f32; 3]) -> [f32; 3] {
    match h.mode {
        // A Multichannel document's channels are drawn together by [`print`].
        Mode::Bitmap | Mode::Gray | Mode::Multichannel => [v(0); 3],
        Mode::Indexed => {
            let i = usize::from(byte(v(0)));
            [0, 256, 512].map(|at| h.palette.get(at + i).map_or(0.0, |&c| f32::from(c) / 255.0))
        }
        Mode::Rgb => [v(0), v(1), v(2)],
        // Inks are stored as 1 − amount.
        Mode::Cmyk => cmyk([0, 1, 2, 3].map(|c| 1.0 - v(c))),
        Mode::Lab => lab_to_srgb(Lab { l: v(0) * 100.0, a: v(1) * 255.0 - 128.0, b: v(2) * 255.0 - 128.0 }),
    }
}

/// An ink of a Multichannel document: the channel holding its samples, its color (sRGB) and its
/// solidity, 0 (lets what is below show through) to 1 (covers it).
struct Ink {
    channel: usize,
    color: [f32; 3],
    solidity: f32,
}

/// The channel display information: its form with a version, then the older one.
const DISPLAY_INFO: [u16; 2] = [1077, 1007];

/// The identifiers of the channels, 4 bytes each.
const CHANNEL_IDS: u16 = 1053;

/// The plain colors that stand for spot inks picked from a color book, by channel identifier.
const ALTERNATE_SPOT_COLORS: u16 = 1067;

/// Whether the display records in `body` take 14 bytes, the last one padding, rather than 13. The
/// records may describe fewer or more channels than the document's `channels`, so a length that
/// fits both sizes doesn't tell: the size whose records hold more channel kinds does.
fn padded_records(body: &[u8], channels: usize) -> bool {
    if !body.len().is_multiple_of(14) {
        return false;
    }
    let kinds = |size: usize| -> i32 {
        let kind = |rec: &[u8]| match rec.get(12) {
            Some(1 | 2) => 1,
            // Also what a record cut at the wrong place often holds there.
            Some(0) => 0,
            _ => -1,
        };
        body.chunks_exact(size).take(channels).map(kind).sum()
    };
    match kinds(14).cmp(&kinds(13)) {
        std::cmp::Ordering::Equal => body.len() == channels * 14 || !body.len().is_multiple_of(13),
        more => more.is_gt(),
    }
}

/// The inks of Multichannel document `h` in the order they print: its spot channels, with the color
/// and solidity the channel display information gives them. An ink in a color space [`ink_color`]
/// doesn't read takes its alternate spot color, or is black without one. These rules are
/// VectorCraft's own: a channel without display information is a black ink, saved selections stay
/// out, and a document whose channels are all saved selections is its first channel in gray.
fn inks(h: &Header<'_>, cmyk: &impl Fn([f32; 4]) -> [f32; 3]) -> Vec<Ink> {
    use craft_psd::channel_resources::{alternate_spot_colors, display_info};
    /// The channel kind of a spot ink; the others are saved selections.
    const SPOT: u8 = 2;
    let find = |id| resource(&h.resources, id).ok().flatten();
    let [versioned, older] = DISPLAY_INFO.map(find);
    let records: Vec<_> = match (versioned, older) {
        // Some writers pad the records after the version as the older form does.
        (Some(data), _) => match data.get(4..).filter(|b| padded_records(b, h.channels)) {
            Some(body) => display_info(body, false).take(h.channels).collect(),
            None => display_info(data, true).take(h.channels).collect(),
        },
        (None, Some(data)) => display_info(data, false).take(h.channels).collect(),
        (None, None) => vec![],
    };
    // The specification puts a length before the identifiers; files also come without it.
    let ids = find(CHANNEL_IDS).unwrap_or_default().as_chunks::<4>().0;
    let ids = ids.get(ids.len().saturating_sub(h.channels)..).unwrap_or_default();
    let alternates = find(ALTERNATE_SPOT_COLORS).unwrap_or_default();
    let alternate = |channel: usize| {
        let id = u32::from_be_bytes(*ids.get(channel)?);
        alternate_spot_colors(alternates).find(|a| a.id == id).and_then(|a| ink_color(a.space, a.components, cmyk))
    };
    let mut inks: Vec<Ink> = (0..h.channels)
        .filter_map(|channel| {
            let Some(r) = records.get(channel) else { return Some(Ink { channel, color: [0.0; 3], solidity: 0.0 }) };
            let color = || ink_color(r.space, r.components, cmyk).or_else(|| alternate(channel)).unwrap_or_default();
            (r.kind == SPOT).then(|| Ink { channel, color: color(), solidity: f32::from(r.opacity.min(100)) / 100.0 })
        })
        .collect();
    if inks.is_empty() {
        inks.push(Ink { channel: 0, color: [0.0; 3], solidity: 0.0 });
    }
    inks
}

/// The sRGB color of a color structure: a color space number and its four components. `None` for a
/// color book's space, whose components aren't documented.
fn ink_color(space: u16, components: [u16; 4], cmyk: &impl Fn([f32; 4]) -> [f32; 3]) -> Option<[f32; 3]> {
    let [a, b, c, _] = components.map(|v| f32::from(v) / 65535.0);
    let rgb = match space {
        0 => [a, b, c],
        1 => vectorcraft_color::hsb_to_rgb([a * 360.0, b, c]),
        // Stored as 1 − amount.
        2 => cmyk(components.map(|v| 1.0 - f32::from(v) / 65535.0)),
        // L in hundredths, a and b as signed hundredths.
        7 => {
            let [l, a, b, _] = components;
            lab_to_srgb(Lab { l: f32::from(l) / 100.0, a: f32::from(a as i16) / 100.0, b: f32::from(b as i16) / 100.0 })
        }
        // A gray level in hundredths of a percent, 0 black (as `craft_psd::aco` reads it).
        8 => [f32::from(components[0]) / 10000.0; 3],
        _ => return None,
    };
    Some(rgb.map(|v| v.clamp(0.0, 1.0)))
}

/// The sRGB color of a pixel whose channels `v` gives (0..1, as stored: 0 is solid ink), `inks`
/// printed over white one after the other.
fn print(inks: &[Ink], v: impl Fn(usize) -> f32) -> [f32; 3] {
    inks.iter().fold([1.0; 3], |below, ink| {
        let amount = 1.0 - v(ink.channel);
        let mut out = below;
        for (p, c) in out.iter_mut().zip(ink.color) {
            // A transparent ink multiplies what is below it, an opaque one covers it.
            let solid = c * (*p + (1.0 - *p) * ink.solidity);
            *p = *p * (1.0 - amount) + solid * amount;
        }
        out
    })
}

/// Why the profile of a gray document can't be used.
const NOT_GRAY: &str = "it is damaged or isn't a profile of gray colors";

/// Why a profile of more than [`MAX_ICC`] bytes can't be used.
const LARGE_PROFILE: &str = "it is larger than 16 MiB";

/// The warning for inks read as RGB in a file whose CMYK profile can be read but isn't
/// [`IccProfile::usable`].
pub const UNUSABLE_INK_PROFILE: &str =
    "the CMYK profile the file embeds can't convert to and from sRGB, so the inks read as RGB were converted through the color settings";

/// The warning for inks read as RGB when the embedded CMYK profile is readable but malformed.
pub(super) const DAMAGED_INK_PROFILE: &str =
    "the CMYK profile the file embeds is damaged, so the inks read as RGB were converted through the color settings";

/// The ICC profile (image resource 1039) a document embeds, whatever it holds: `None` without one,
/// and no bytes for one whose block is cut short.
fn embedded_icc<'a>(h: &'a Header<'_>) -> Option<&'a [u8]> {
    match resources(&h.resources, false).find(|(id, _, _)| *id == 1039) {
        Some((_, _, data)) => Some(data).filter(|data| !data.is_empty()),
        None => resource(&h.resources, 1039).is_err().then_some(&[]),
    }
}

/// `icc` read as a profile of colors in `space`: a well-formed one ([`valid_icc`]) of less than
/// 10 MiB ([`IccProfile::from_bytes`]). The error says why it can't be used, `not` for one that is
/// damaged or of another color space.
fn read_profile(icc: &[u8], space: [u8; 4], not: &str) -> Result<IccProfile, String> {
    if icc.len() > MAX_ICC {
        return Err(LARGE_PROFILE.into());
    }
    if !valid_icc(icc, space) {
        return Err(not.into());
    }
    IccProfile::from_bytes(None, icc).map_err(|e| e.to_string())
}

/// A CMYK profile that is well-formed or readable, with any warning about using it to convert inks.
pub(super) struct InkProfile<'a> {
    pub(super) bytes: &'a [u8],
    pub(super) read: InkRead,
}

/// What reading an [`InkProfile`] gives.
#[derive(Clone)]
pub(super) struct InkRead {
    /// The profile, unless the color engine can't read it.
    pub(super) profile: Option<Arc<IccProfile>>,
    /// Why the profile can't convert the inks that become RGB. `None` for one that converts them.
    conversion_note: Option<String>,
}

impl InkRead {
    /// The profile, when it converts the inks that become RGB.
    fn converting(self) -> Option<Arc<IccProfile>> {
        self.profile.filter(|_| self.conversion_note.is_none())
    }
}

/// The embedded CMYK profile, if any, read once for the file. A well-formed profile stays with the
/// inks when the color engine refuses it for its size or its kind. One with damaged contents, such as
/// a tag table that lists a tag twice, is dropped ([`IccProfile::check_contents`]).
pub(super) fn cmyk_profile<'a>(h: &'a Header<'_>) -> Result<Option<InkProfile<'a>>, String> {
    if h.mode != Mode::Cmyk {
        return Ok(None);
    }
    let Some(bytes) = embedded_icc(h) else { return Ok(None) };
    let read = h.ink_profile.get_or_init(|| read_ink_profile(bytes)).clone()?;
    Ok(Some(InkProfile { bytes, read }))
}

/// `bytes` read as a CMYK profile for [`cmyk_profile`].
fn read_ink_profile(bytes: &[u8]) -> Result<InkRead, String> {
    if bytes.len() > MAX_ICC {
        return Err(LARGE_PROFILE.into());
    }
    if icc_color_space(bytes) != Some(*b"CMYK") {
        return Err(NOT_CMYK.into());
    }
    let well_formed = valid_icc(bytes, *b"CMYK");
    match IccProfile::from_bytes(None, bytes) {
        Ok(profile) => {
            let conversion_note = if !well_formed {
                Some(DAMAGED_INK_PROFILE.into())
            } else if !profile.usable() {
                Some(UNUSABLE_INK_PROFILE.into())
            } else {
                None
            };
            Ok(InkRead { profile: Some(Arc::new(profile)), conversion_note })
        }
        Err(e) if well_formed => {
            if e != CmsError::LargeTables {
                IccProfile::check_contents(bytes).map_err(|damage| damage.to_string())?;
            }
            Ok(InkRead { profile: None, conversion_note: Some(left_out_note("CMYK", &e.to_string())) })
        }
        Err(_) => Err(NOT_CMYK.into()),
    }
}

/// The warning for a CMYK document whose profile is dropped or unreadable, or whose profile can't
/// convert the inks that became RGB (`converted`).
pub(super) fn ink_profile_note(profile: Result<Option<InkProfile<'_>>, String>, converted: bool) -> Option<String> {
    match profile {
        Err(why) => Some(left_out_note("CMYK", &why)),
        Ok(Some(InkProfile { read, .. })) if converted || read.profile.is_none() => read.conversion_note,
        Ok(_) => None,
    }
}

/// How [`left_out_note`] starts for a CMYK document.
pub const CMYK_PROFILE_NOTE_PREFIX: &str = "the profile the file embeds can't be used for its CMYK colors (";

/// The warning for a document whose images carry no profile because the one it embeds can't be used
/// for its `colors`, and `why`.
fn left_out_note(colors: &str, why: &str) -> String {
    if colors == "CMYK" {
        format!("{CMYK_PROFILE_NOTE_PREFIX}{why}), so they show as those of a file without one")
    } else {
        format!("the profile the file embeds can't be used for its {colors} colors ({why}), so they show as those of a file without one")
    }
}

/// A profile as a file, and as read.
pub(super) type Tagged<'a> = (Cow<'a, [u8]>, IccProfile);

/// The profile bytes and parsed ICC profile for the decoded samples, or `None` when they use sRGB:
/// a document without a profile, one of other colors than gray and RGB, and a 32-bit one that is
/// gray or whose profile has sRGB's primaries. The error is the warning for a profile that can't be
/// used ([`usable_profile`]), whose document's samples use sRGB too.
pub(super) fn samples_profile<'a>(h: &'a Header<'_>) -> Result<Option<Tagged<'a>>, String> {
    let (space, colors, not) = match h.mode {
        Mode::Gray if h.depth != 32 => (*b"GRAY", "gray", NOT_GRAY),
        Mode::Rgb | Mode::Indexed => (*b"RGB ", "RGB", NOT_RGB),
        _ => return Ok(None),
    };
    let Some(icc) = embedded_icc(h) else { return Ok(None) };
    usable_profile(icc, space, not, h.depth == 32).map_err(|why| left_out_note(colors, &why))
}

/// `icc` as the profile of samples in `space`: one that can be read ([`read_profile`]) and converts
/// to sRGB with the relative colorimetric intent. `linear` RGB samples of 32 bits get sRGB's curve
/// ([`sample`]), and their profile is rebuilt from the embedded primaries and that curve
/// ([`IccProfile::with_srgb_curve`]); `None` when the primaries are sRGB's too. The error says why
/// the profile can't be used.
fn usable_profile<'a>(icc: &'a [u8], space: [u8; 4], not: &str, linear: bool) -> Result<Option<Tagged<'a>>, String> {
    let profile = read_profile(icc, space, not)?;
    let (icc, profile) = if linear {
        if profile.has_srgb_primaries() {
            return Ok(None);
        }
        let icc = profile.with_srgb_curve().ok_or("it has no usable primaries for 32-bit colors")?;
        let profile = IccProfile::from_bytes(None, &icc).map_err(|e| e.to_string())?;
        (Cow::Owned(icc), profile)
    } else {
        (Cow::Borrowed(icc), profile)
    };
    profile.to_srgb(&[1.0; 3], Intent::RelativeColorimetric).ok_or("its colors can't be converted to sRGB")?;
    Ok(Some((icc, profile)))
}

/// Gray pixels `img` (red, green and blue alike) as gray and alpha, which a gray ICC profile can be
/// stored beside, in the memory they are in. An error when their size is damaged.
pub(super) fn gray_image(img: image::RgbaImage) -> Result<image::DynamicImage, String> {
    let (w, h) = img.dimensions();
    let mut samples = img.into_raw();
    let pixels = samples.len() / 4;
    for i in 0..pixels {
        samples.copy_within(i * 4..i * 4 + 1, i * 2);
        samples.copy_within(i * 4 + 3..i * 4 + 4, i * 2 + 1);
    }
    samples.truncate(pixels * 2);
    let gray = image::GrayAlphaImage::from_raw(w, h, samples).ok_or(DAMAGED)?;
    Ok(gray.into())
}

/// The conversion of ink amounts (0..1) to sRGB for a document's colors that don't keep their inks:
/// through a CMYK document's own profile when it has a usable one, else through the active color
/// settings ([`vectorcraft_doc::source_icc::cmyk_source_of`]). The embedded profile is used if it passes
/// [`valid_icc`] and has a usable transform. It is asked for when the first color converts, and shared
/// with what else reads it ([`cmyk_profile`]).
pub(super) fn ink_converter(h: &Header<'_>) -> impl Fn([f32; 4]) -> [f32; 3] {
    let cms = std::cell::LazyCell::new(move || {
        let own = cmyk_profile(h).ok().flatten().and_then(|profile| profile.read.converting());
        vectorcraft_doc::source_icc::cmyk_source_of(own)
    });
    move |inks| cms.cmyk_to_srgb(inks, false)
}

/// The merged image of a document whose inks aren't kept ([`decode_tagged`]).
pub(super) struct TaggedImage {
    pub(super) img: image::DynamicImage,
    /// The profile its pixels are in ([`samples_profile`]).
    pub(super) icc: Option<Vec<u8>>,
    /// The warning for an embedded profile that can't be used.
    pub(super) note: Option<String>,
    /// [`Samples::short_rows`].
    pub(super) short_rows: bool,
}

/// [`decode_rgba`] with CMYK converted by [`ink_converter`], and the profile the document's pixels are
/// in ([`samples_profile`]). Pixels in a gray profile come back as gray, with alpha when some are
/// see-through, others as RGBA.
pub(super) fn decode_tagged(file: &PsdSource<'_>, max_alloc: u64) -> Result<TaggedImage, String> {
    let h = file.header()?;
    let (img, short_rows) = decode_rgba(file, max_alloc, ink_converter(h))?;
    match samples_profile(h) {
        Ok(Some((icc, profile))) => {
            let img = if profile.kind == ProfileKind::Gray {
                let opaque = img.pixels().all(|p| p.0[3] == 255);
                let gray = gray_image(img)?;
                if opaque { gray.into_luma8().into() } else { gray }
            } else {
                img.into()
            };
            Ok(TaggedImage { img, icc: Some(icc.into_owned()), note: None, short_rows })
        }
        Ok(None) => Ok(TaggedImage { img: img.into(), icc: None, note: ink_profile_note(cmyk_profile(h), true), short_rows }),
        Err(note) => Ok(TaggedImage { img: img.into(), icc: None, note: Some(note), short_rows }),
    }
}

/// An opaque CMYK composite and the warning for an embedded profile that can't be used.
pub(super) struct InkImage {
    pub(super) image: craft_image_codecs::Image,
    pub(super) note: Option<String>,
    /// [`Samples::short_rows`].
    pub(super) short_rows: bool,
}

/// Whether [`decode_cmyk`] gives the inks of a PSD or PSB, when they fit in memory: its merged image
/// is CMYK without transparency.
pub(super) fn opaque_cmyk(file: &PsdSource<'_>) -> bool {
    file.header().is_ok_and(|h| h.mode == Mode::Cmyk && !merged_alpha(h))
}

/// An opaque CMYK composite as its original 8- or 16-bit ink samples. Other modes,
/// composites with transparency, and images whose inks take more than
/// [`vectorcraft_doc::max_raster_alloc`] or that need more than `max_alloc` bytes return `None`.
pub(super) fn decode_cmyk(file: &PsdSource<'_>, max_alloc: u64) -> Result<Option<InkImage>, String> {
    use craft_image_codecs::{ChannelLayout, Image, SampleType};
    let h = file.header()?;
    if h.mode != Mode::Cmyk || merged_alpha(h) {
        return Ok(None);
    }
    let pixels = u64::from(h.width) * u64::from(h.height);
    let sample_bytes = usize::from(h.depth / 8);
    let samples = pixels * 4 * sample_bytes as u64;
    if samples > vectorcraft_doc::max_raster_alloc() {
        return Ok(None);
    }
    let profile = cmyk_profile(h);
    let icc = profile.as_ref().ok().and_then(|profile| profile.as_ref()).map(|profile| profile.bytes);
    if samples.saturating_mul(2).saturating_add(icc.map_or(0, |p| p.len() as u64)) > max_alloc {
        return Ok(None);
    }
    let (count, width) = (pixels as usize, h.width as usize);
    let Samples { data, short_rows } = channel_data(h, 4, row_bytes(width, h.depth), false)?;
    let mut out = reserved(samples as usize).map_err(|e| e.to_string())?;
    for line in 0..h.height as usize {
        h.merged.check_cancel()?;
        for i in line * width..(line + 1) * width {
            for channel in 0..4 {
                let at = (channel * count + i) * sample_bytes;
                if h.depth == 8 {
                    out.push(255 - data.get(at).copied().ok_or(TRUNCATED)?);
                } else {
                    let pair = data.get(at..at + 2).ok_or(TRUNCATED)?.try_into().map_err(|_| TRUNCATED)?;
                    out.extend((65535 - u16::from_be_bytes(pair)).to_ne_bytes());
                }
            }
        }
    }
    let sample = if h.depth == 16 { SampleType::U16 } else { SampleType::U8 };
    let mut image = Image::from_raw(h.width, h.height, ChannelLayout::Cmyk, sample, out).map_err(|e| e.to_string())?;
    image.icc = icc.map(<[u8]>::to_vec);
    Ok(Some(InkImage { image, note: ink_profile_note(profile, false), short_rows }))
}

/// The names and display colors of the named printing channels. DisplayInfo (1077, or legacy
/// 1007) distinguishes spot inks (kind 2) from saved selections. Names use resource 1045 (UTF-16)
/// or 1006 (a series of Pascal strings, without the padding of the enclosing resource block).
/// Both resources list saved alpha and spot names. Only the merged image holds these samples,
/// after its color channels.
fn spot_channels(h: &Header<'_>) -> Result<Vec<(usize, String, Color)>, String> {
    use craft_psd::channel_resources::{DisplayInfo, display_info};
    let multichannel = h.mode == Mode::Multichannel;
    let colors = if multichannel { 0 } else { h.mode.colors() };
    let extras = h.channels - colors;
    if extras == 0 {
        return Ok(vec![]);
    }
    let (data, versioned) = if let Some(display) = resource(&h.resources, 1077)? {
        let body = display.strip_prefix(&1u32.to_be_bytes()).ok_or(UNKNOWN_DISPLAY_INFO)?;
        // Some writers include the legacy padding in the versioned records.
        let documented_counts = [extras, extras.saturating_sub(usize::from(merged_alpha(h)))];
        if documented_counts.iter().any(|&n| body.len() == n * 14) && !documented_counts.iter().any(|&n| body.len() == n * 13) {
            (body, false)
        } else {
            (display, true)
        }
    } else if let Some(display) = resource(&h.resources, 1007)? {
        (display, false)
    } else {
        return Ok(vec![]);
    };
    let records = display_info(data, versioned);
    let (header_len, stride) = if versioned { (4, 13) } else { (0, 14) };
    if data.len() != header_len + records.len() * stride {
        return Err("the PSD spot channel display information is incomplete".into());
    }
    if !display_info(data, versioned).any(|record| record.kind == 2) {
        return Ok(vec![]);
    }
    let first = if records.len() == extras {
        colors
    } else if records.len() + 1 == extras && merged_alpha(h) {
        colors + 1
    } else {
        return Err("the PSD spot channel metadata does not match the merged image".into());
    };
    let unicode = resource(&h.resources, 1045)?;
    let mut unicode_names = craft_psd::unicode_names::records(unicode.unwrap_or_default());
    let legacy = if unicode.is_none() { resource(&h.resources, 1006)? } else { None };
    if multichannel && unicode.is_none() && legacy.is_none() {
        return Ok(vec![]);
    }
    let mut legacy_names = Reader::new(legacy.unwrap_or_default());
    let mut result = vec![];
    for (i, DisplayInfo { space, components: values, kind, .. }) in records.enumerate() {
        let name = if unicode.is_some() {
            let text = unicode_names.next().ok_or(TRUNCATED)?;
            if kind != 2 {
                continue;
            }
            // A UTF-8 name of at most MAX_NAME bytes cannot need more UTF-16 units.
            if text.len() > (MAX_NAME + 1) * 2 {
                return Err("a PSD spot channel name is too long".into());
            }
            String::from_utf16_lossy(&text.as_chunks::<2>().0.iter().copied().map(u16::from_be_bytes).collect::<Vec<_>>())
                .trim_end_matches('\0')
                .to_string()
        } else {
            let n = usize::from(legacy_names.u8()?);
            let data = legacy_names.take(n)?;
            if kind != 2 {
                continue;
            }
            match std::str::from_utf8(data) {
                Ok(name) => name.to_string(),
                Err(_) => data.iter().map(|&b| craft_codepage::windows_byte(craft_codepage::MAC_ROMAN_CODE_PAGE, b)).collect(),
            }
        };
        let [a, b, c, d] = values.map(|v| f32::from(v) / 65535.0);
        let color = match space {
            0 => Color::rgb(a, b, c),
            1 => {
                let [r, g, b] = vectorcraft_color::hsb_to_rgb([a * 360.0, b, c]);
                Color::rgb(r, g, b)
            }
            2 => Color::cmyk(1.0 - a, 1.0 - b, 1.0 - c, 1.0 - d),
            7 => Color::Lab { l: f32::from(values[0]) / 100.0, a: f32::from(values[1] as i16) / 100.0, b: f32::from(values[2] as i16) / 100.0 },
            8 => Color::Gray { k: 1.0 - (f32::from(values[0]) / 10000.0).clamp(0.0, 1.0) },
            _ => return Err(format!("the PSD spot ink `{name}` uses an unsupported display color space ({space})")),
        };
        result.push((first + i, name, color));
    }
    let mut used = std::collections::HashSet::new();
    for (_, name, _) in &result {
        if name.len() > MAX_NAME || (!name.is_empty() && !used.insert(name.clone())) {
            return Err("the PSD spot channel names are too long or repeated".into());
        }
    }
    for (index, name, color) in &mut result {
        let base = match name.as_str() {
            "" => format!("Spot Color {}", *index - first + 1),
            n if multichannel && is_multichannel_process_ink(n, color) => continue,
            n if PROCESS_PLATES.contains(&n) || matches!(n, "[None]" | vectorcraft_color::swatch::REGISTRATION) => format!("{n} Spot"),
            _ => continue,
        };
        let mut candidate = base.clone();
        let mut suffix = 2;
        while !used.insert(candidate.clone()) {
            candidate = format!("{base} {suffix}");
            suffix += 1;
        }
        *name = candidate;
    }
    Ok(result)
}

/// A converted CMYK file can still name its process inks. A spot ink with the same name and a
/// different equivalent remains separate from the process plate.
fn is_multichannel_process_ink(name: &str, color: &Color) -> bool {
    let Some(index) = PROCESS_PLATES.iter().position(|&process| process == name) else { return false };
    let mut pure = [0.0; 4];
    pure[index] = 1.0;
    let [c, m, y, k] = pure;
    *color == Color::cmyk(c, m, y, k)
}

pub(super) struct SpotImage<'a> {
    pub plates: Separated,
    pub icc: Option<&'a [u8]>,
    pub profile_note: Option<&'static str>,
}

pub(super) fn has_spots(file: &PsdSource<'_>) -> Result<bool, String> {
    Ok(!spot_channels(file.header()?)?.is_empty())
}

/// Returns whether the header identifies a CMYK document, or false if the header is unreadable.
/// For a file on disk, the caller asks [`PsdSource::check`] for read errors.
pub fn uses_cmyk_context<'a>(file: impl Into<PsdSource<'a>>) -> bool {
    file.into().header().is_ok_and(|h| h.mode == Mode::Cmyk)
}

#[derive(Debug)]
pub enum SpotError {
    Unavailable(String),
    Damaged(String),
}

pub const PSD_SPOTS_LEFT_OUT: &str = "PSD spot channels were left out";
pub const PSD_UNKNOWN_CHANNELS: &str =
    "The PSD's extra channels could not be identified because its channel display information uses an unsupported version";
const UNKNOWN_DISPLAY_INFO: &str = "unrecognized PSD channel display information";

impl SpotError {
    pub fn note(&self) -> String {
        let detail = match self {
            Self::Unavailable(detail) | Self::Damaged(detail) => detail,
        };
        if detail == UNKNOWN_DISPLAY_INFO {
            return PSD_UNKNOWN_CHANNELS.into();
        }
        format!("{PSD_SPOTS_LEFT_OUT}: {detail}")
    }
}

/// Writes the process inks that `convert` gives for the red, green and blue 8-bit samples `rgb` of `h`'s
/// pixels to the plates `inks`. An error once the current job is canceled.
pub(super) fn rgb_to_inks(h: &Header<'_>, rgb: [&[u8]; 3], convert: impl Fn([f32; 3]) -> [f32; 4], inks: &mut [InkPlate]) -> Result<(), String> {
    if rgb.iter().all(|plane| plane.iter().all(|&v| v == 255)) {
        return Ok(());
    }
    // After a cancel, the rest of the tables is filled without a conversion, and the first line stops the job.
    let convert = |rgb| {
        if h.merged.check_cancel().is_err() {
            return [0.0; 4];
        }
        convert(rgb)
    };
    let cmy = cms::ProofLut::build(|rgb| {
        let [c, m, y, _] = convert(rgb);
        [c, m, y]
    });
    let black = cms::ProofLut::build(|rgb| [convert(rgb)[3], 0.0, 0.0]);
    let width = h.width as usize;
    for line in 0..h.height as usize {
        h.merged.check_cancel()?;
        for i in line * width..(line + 1) * width {
            let pixel = rgb.map(|plane| plane[i]);
            // White represents clear paper even when a profile maps its white point to a tint.
            if pixel == [255; 3] {
                continue;
            }
            let pixel = pixel.map(|v| f32::from(v) / 255.0);
            let [c, m, y] = cmy.apply(pixel);
            let [k, ..] = black.apply(pixel);
            for (plate, amount) in inks.iter_mut().zip([c, m, y, k]) {
                plate.data[i] = byte(amount);
            }
        }
    }
    Ok(())
}

/// The process and spot plates of an 8-bit opaque RGB, grayscale, CMYK or named Multichannel PSD or PSB. Keep spot
/// amounts independently of the RGB preview and display solidity. CMYK samples keep their values.
pub(super) fn decode_spots<'a>(file: &'a PsdSource<'_>, max_alloc: u64, cms: &cms::Cms) -> Result<Option<SpotImage<'a>>, SpotError> {
    let h = file.header().map_err(SpotError::Unavailable)?;
    let spots = spot_channels(h).map_err(SpotError::Unavailable)?;
    let Some((last, _, _)) = spots.last() else {
        return Ok(None);
    };
    if h.depth != 8 || !matches!(h.mode, Mode::Rgb | Mode::Gray | Mode::Cmyk | Mode::Multichannel) || merged_alpha(h) {
        return Err(SpotError::Unavailable("these PSD spot channels require an opaque 8-bit RGB, CMYK, grayscale or Multichannel image".into()));
    }
    let read = last + 1;
    let pixels = u64::from(h.width) * u64::from(h.height);
    let process: &[&str] = if h.mode == Mode::Multichannel { &[] } else { &PROCESS_PLATES };
    let plates = spots.len() + process.len();
    let own = cmyk_profile(h).ok().flatten();
    let icc = own.as_ref().map(|profile| profile.bytes);
    if !Separated::fits(h.width, h.height, plates) || pixels * (read + plates + 5) as u64 + icc.map_or(0, |p| p.len() as u64) > max_alloc {
        return Err(SpotError::Unavailable("the PSD spot plates exceed the image size limit".into()));
    }
    let raw = channel_data(h, read, h.width as usize, true)
        .map_err(|reason| if file.is_readable() { SpotError::Damaged(reason) } else { SpotError::Unavailable(reason) })?
        .data;
    let mut planes = raw.chunks_exact(pixels as usize);
    let check_cancel = || h.merged.check_cancel().map_err(SpotError::Unavailable);
    let intent = cms::Intent::RelativeColorimetric;
    let same_profile = icc.is_some_and(|profile| cms.has_cmyk_icc(profile));
    let embedded = own.filter(|_| !same_profile).and_then(|own| cms.with_cmyk_profile(own.read.profile?).ok());
    let usable = same_profile || embedded.is_some();
    // With an unusable source profile, interpret both the unchanged base ink numbers and the
    // spot equivalents in the document's CMYK space, as for an untagged file.
    let rgb_profile = if h.mode == Mode::Rgb { samples_profile(h).ok().flatten().map(|(_, profile)| profile) } else { None };
    let profile_note = match h.mode {
        Mode::Cmyk if !usable && !matches!(resource(&h.resources, 1039), Ok(None)) => {
            Some("the PSD's embedded CMYK profile could not be used: its inks are interpreted in the document's CMYK space")
        }
        Mode::Rgb if rgb_profile.is_none() && !matches!(resource(&h.resources, 1039), Ok(None)) => {
            Some("the PSD's embedded RGB profile could not be used: its colors are interpreted as sRGB")
        }
        _ => None,
    };
    let icc = icc.filter(|_| usable);
    let mut equivalents = Vec::new();
    let mut inks = Vec::with_capacity(plates);
    for &name in process {
        let data = zeroed(pixels as usize).map_err(|e| SpotError::Unavailable(e.to_string()))?;
        inks.push(InkPlate { name: name.into(), cmyk: [0.0; 4], data });
    }
    match h.mode {
        // Every stored channel is described by its named ink or is a saved selection.
        Mode::Multichannel => {}
        Mode::Cmyk => {
            for (plate, plane) in inks.iter_mut().zip(planes.by_ref()) {
                check_cancel()?;
                for (amount, &sample) in plate.data.iter_mut().zip(plane) {
                    *amount = 255 - sample;
                }
            }
        }
        Mode::Gray => {
            check_cancel()?;
            let gray = planes.next().ok_or_else(|| SpotError::Damaged(TRUNCATED.into()))?;
            for (amount, &sample) in inks[3].data.iter_mut().zip(gray) {
                *amount = 255 - sample;
            }
        }
        _ => {
            let mut plane = || planes.next().ok_or_else(|| SpotError::Damaged(TRUNCATED.into()));
            let convert = |rgb: [f32; 3]| {
                let srgb = rgb_profile.as_ref().and_then(|profile| profile.to_srgb(&rgb, intent)).unwrap_or(rgb);
                cms.srgb_to_cmyk(srgb, intent)
            };
            rgb_to_inks(h, [plane()?, plane()?, plane()?], convert, &mut inks).map_err(SpotError::Unavailable)?;
        }
    }
    let planes = raw.chunks_exact(pixels as usize).collect::<Vec<_>>();
    inks.retain(|p| p.data.iter().any(|&v| v != 0));
    for (index, name, color) in spots {
        check_cancel()?;
        let plane = planes.get(index).ok_or_else(|| SpotError::Damaged(TRUNCATED.into()))?;
        let mut data = copied(plane).map_err(|e| SpotError::Unavailable(e.to_string()))?;
        for amount in &mut data {
            *amount = 255 - *amount;
        }
        let cmyk = if let Some(space) = &embedded {
            let own = match color {
                Color::Cmyk { .. } => space.to_cmyk(&color, intent),
                _ => cms.inks_in(space, &color, intent),
            };
            equivalents.push((name.clone(), own));
            // The swatch is defined in the document's space.
            if matches!(color, Color::Cmyk { .. }) { space.inks_in(cms, &color, intent) } else { cms.to_cmyk(&color, intent) }
        } else {
            let own = cms.to_cmyk(&color, intent);
            if same_profile {
                equivalents.push((name.clone(), own));
            }
            own
        };
        inks.push(InkPlate { name, cmyk, data });
    }
    let plates = Separated::new(h.width, h.height, inks).ok_or_else(|| SpotError::Unavailable("the PSD spot plates can't be kept".into()))?;
    Ok(Some(SpotImage { plates: plates.with_psd_equivalents(equivalents), icc, profile_note }))
}

/// [`decode_rgba`]'s image.
#[cfg(any(test, feature = "test-access"))]
pub fn decode<'a>(file: impl Into<PsdSource<'a>>, max_alloc: u64, cmyk: impl Fn([f32; 4]) -> [f32; 3]) -> Result<image::RgbaImage, String> {
    decode_rgba(&file.into(), max_alloc, cmyk).map(|(img, _)| img)
}

/// A Photoshop document's merged image as straight RGBA, with its [`Samples::short_rows`]. For
/// Multichannel, its [`inks`] print over white to produce an opaque image. CMYK converts through `cmyk`
/// (ink amounts 0..1 → sRGB). Fails before allocating the image if it would need more than `max_alloc`
/// bytes.
pub(super) fn decode_rgba(file: &PsdSource<'_>, max_alloc: u64, cmyk: impl Fn([f32; 4]) -> [f32; 3]) -> Result<(image::RgbaImage, bool), String> {
    let h = file.header()?;
    let colors = h.mode.colors();
    let alpha = merged_alpha(h);
    let inks = (h.mode == Mode::Multichannel).then(|| inks(h, &cmyk));
    // Of a Multichannel document, the channels up to its last ink.
    let channels = inks.as_ref().and_then(|inks| inks.last()).map_or(colors + usize::from(alpha), |ink| ink.channel + 1);
    let (w, rows) = (h.width as usize, h.height as usize);
    let row = row_bytes(w, h.depth);
    // The channels read and the RGBA image made of them.
    let need = (channels as u64 * row as u64).saturating_add(4 * w as u64).saturating_mul(rows as u64);
    let too_large = || format!("the PSD image is too large to read ({} × {} pixels)", h.width, h.height);
    if need > max_alloc {
        return Err(too_large());
    }
    let Samples { data, short_rows } = channel_data(h, channels, row, false)?;
    let rgba = zeroed(w * rows * 4).map_err(|_| too_large())?;
    let mut out = image::RgbaImage::from_raw(h.width, h.height, rgba).ok_or_else(too_large)?;
    let linear = h.depth == 32;
    for (y, line) in out.rows_mut().enumerate() {
        h.merged.check_cancel()?;
        let planes: Vec<&[u8]> = (0..channels).map(|c| data.get((c * rows + y) * row..(c * rows + y + 1) * row).unwrap_or_default()).collect();
        for (x, px) in line.enumerate() {
            let v = |c: usize| planes.get(c).map_or(0.0, |p| sample(p, x, h.depth, false));
            let rgb = match &inks {
                Some(inks) => print(inks, v),
                None => to_rgb(h, v, &cmyk),
            };
            let a = if alpha { v(colors) } else { 1.0 };
            // The merged image is stored on white: take the white back out, of 32-bit samples while
            // they are linear.
            let straight = |c: f32| if a <= 0.0 { 0.0 } else { (c - (1.0 - a)) / a };
            let rgb = if alpha { rgb.map(straight) } else { rgb };
            let rgb = if linear { rgb.map(|c| srgb_encode(c.clamp(0.0, 1.0))) } else { rgb };
            px.0 = [byte(rgb[0]), byte(rgb[1]), byte(rgb[2]), byte(a)];
        }
    }
    Ok((out, short_rows))
}
