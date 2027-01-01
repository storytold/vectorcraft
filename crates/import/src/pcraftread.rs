//! `.pcraft` documents (a layered raster document in a ZIP bundle) for File › Open and File ›
//! Place, read with craft-doc and stored as PNG. The image is, in this order:
//!
//! 1. the bundle's full-size composite, when its manifest names one;
//! 2. the canvas combined from its layers, when the document is RGB at 8 or 16 bits, every
//!    visible layer is a raster layer that blends Normal and reading those layers stays within
//!    one allowance for each 64 MB of the file ([`combine`]);
//! 3. otherwise its composite preview, with a note that names the preview's size, the canvas's
//!    and why the layers were not combined, unless the preview is the canvas's size.
//!
//! A full-size composite or preview that the manifest names but the bundle does not hold, or that
//! does not decode, is an error, as is a full-size composite of another size than the canvas. The
//! image is sized by the document's resolution, so a preview places at the canvas's size (at
//! 1 ppi when that would take less). The image of an RGB document carries the RGB ICC profile that the
//! document names, unless its PNG says what its colors are in.

use std::fmt;

use craft_doc::{Limits, Masks, PcraftBundle, PcraftLayers, RenditionKind, Samples};
use serde::Deserialize;
use serde::de::{Deserializer, IgnoredAny, MapAccess, Visitor};
use vectorcraft_doc::cancel;
use vectorcraft_doc::named_space::{NamedSpace, named_rgb_space};
use vectorcraft_doc::source::{Chunks, Source, need_memory};

use super::load::{MAX_RASTER_ALLOC, RasterImage, as_png, err, png_with_clip, raster_image};
use super::ranges::Ranges;
use super::{EngineError, Result};

/// The bytes of a file that make one chunk, for which [`MAX_WORK`] and the limits on the manifest hold.
const CHUNK_BYTES: u64 = 64 << 20;

/// The most [`reading_work`] the layers of one chunk of a file are combined with: 64 layers of the
/// largest canvas that [`combine`] takes.
const MAX_WORK: u64 = MAX_RASTER_ALLOC / 16 * 64;

/// How many times its own size a manifest takes in memory: its text and what is read from it.
const MANIFEST_COPIES: u64 = 4;

/// The bytes that [`combine`] takes for one pixel: 16 of the combined canvas, 8 of a 16-bit layer, 2 of
/// its mask, and 8 of the image made, twice while it is stored.
const PIXEL_MEMORY: u64 = 16 + 8 + 2 + 2 * 8;

/// The side of the square tiles a layer's pixels are stored in.
const TILE: u64 = 256;

/// Whether `bytes` are a `.pcraft` bundle: a ZIP archive holding the manifest craft-doc reads.
pub fn is_pcraft(bytes: &[u8]) -> bool {
    craft_doc::sniff(bytes).is_some_and(|kind| kind.extension() == "pcraft")
}

/// The image of `.pcraft` bundle `bytes` (see the module documentation), with
/// [`RasterImage::note`] saying so when only a preview smaller than the canvas was read. Stops with
/// [`EngineError::Cancelled`] when the work running on this thread is canceled.
pub(super) fn image(bytes: &[u8]) -> Result<RasterImage> {
    Ok(image_of(Source::Borrowed(bytes))?.0)
}

/// [`image`], each read within `limits`, and its layers combined only when that takes at most
/// `max_work` ([`reading_work`]).
#[cfg(any(test, feature = "test-access"))]
pub(super) fn image_within(bytes: &[u8], limits: &Limits, max_work: u64) -> Result<RasterImage> {
    Ok(source_within(Source::Borrowed(bytes), limits, max_work, self::limits().max_json)?.0)
}

/// The image of the `.pcraft` bundle `file`, as [`image`] gives it, and whether its document is RGB and
/// names no color profile: the image can lack the profile the document has. No for an image read from a
/// PNG that says without a profile that its numbers are sRGB ([`named_rgb_space`]). Of a file with a
/// full-size image, neither the layers nor the preview are read. The preview is read before the layers are
/// combined. The limits on the manifest and on the work of combining the layers hold for each 64 MB of
/// the file.
pub fn image_of(file: Source<'_>) -> Result<(RasterImage, bool)> {
    image_in_chunks(file, CHUNK_BYTES, limits(), MAX_WORK)
}

/// [`image_of`] with the limits for each `chunk_bytes` of the file.
pub(super) fn image_in_chunks(file: Source<'_>, chunk_bytes: u64, one: Limits, one_work: u64) -> Result<(RasterImage, bool)> {
    let chunks = Chunks::of(file.len(), chunk_bytes);
    source_within(file, &limits_of(chunks, one), chunks.most(one_work), one.max_json)
}

/// [`limits`] for a file of `chunks`: its manifest may be as many times longer and list as many times
/// more. The limits on one entry and on one read stay.
pub(super) fn limits_of(chunks: Chunks, mut limits: Limits) -> Limits {
    limits.max_json = chunks.most(limits.max_json);
    limits.max_items = chunks.most(limits.max_items);
    limits
}

/// [`image_of`] with the file's limits and the manifest size that one chunk may read.
fn source_within(file: Source<'_>, limits: &Limits, max_work: u64, one_max_json: u64) -> Result<(RasterImage, bool)> {
    let ranges = Ranges::new(file);
    let read = PcraftBundle::open(&ranges, limits, &cancel::is_cancelled).map_err(read_err).and_then(|bundle| {
        // A manifest past the limit is refused before it is read.
        let size = bundle.manifest_size();
        let manifest_memory = (size > one_max_json && size <= limits.max_json.min(limits.max_entry)).then_some(size.saturating_mul(MANIFEST_COPIES));
        if let Some(bytes) = manifest_memory {
            need_memory(bytes)?;
        }
        let canvas: Canvas = bundle.document().map_err(read_err)?;
        let (img, srgb) = read(&bundle, &canvas, max_work, manifest_memory)?;
        Ok((img, canvas.mode == "Rgb" && canvas.icc_profile.is_none() && !srgb))
    });
    ranges.check()?;
    let read = read?;
    // Canceled while the image was decoded or encoded, which doesn't stop.
    cancel::check()?;
    Ok(read)
}

/// The image of `bundle`, whose document has `canvas`, and whether it was read from a PNG that says
/// without a profile that its numbers are sRGB. Without the check that the work wasn't canceled at its end.
fn read(bundle: &PcraftBundle<'_>, canvas: &Canvas, max_work: u64, manifest_memory: Option<u64>) -> Result<(RasterImage, bool)> {
    let (w, h) = (canvas.size.width, canvas.size.height);
    if w == 0 || h == 0 {
        return Err(err(format!("the .pcraft document's canvas of {w} × {h} pixels is empty")));
    }
    let composite = bundle.rendition(RenditionKind::Composite).map_err(read_err)?;
    if let Some(full) = composite.as_ref().filter(|c| c.is_full_composite) {
        let img = stored_png(&full.bytes, canvas.ppi(), "full-size image")?;
        if (img.width, img.height) != (w, h) {
            return Err(err(format!("the .pcraft document's full-size image is {} × {} pixels, not {w} × {h} as its canvas", img.width, img.height)));
        }
        return Ok((tagged(img, &full.bytes, bundle, canvas)?, names_srgb(&full.bytes)));
    }
    let reason = match combine(bundle, canvas, max_work, manifest_memory)? {
        Ok(img) => return Ok((img, false)),
        Err(reason) => reason,
    };
    let Some(preview) = composite else {
        return Err(err(format!("the .pcraft document has no full-size image or preview, and its layers can't be combined: {reason}")));
    };
    let (pw, ph) = vectorcraft_doc::header_size(&preview.bytes).ok_or_else(|| err("the .pcraft document's preview isn't a PNG image"))?;
    // The preview covers the canvas: its resolution is the document's (72 ppi without a usable
    // one) scaled by its size, and at least 1 ppi, the least a stored image's resolution reads as.
    let (x, y) = canvas.ppi().unwrap_or((72.0, 72.0));
    let ppi = ((x * f64::from(pw) / f64::from(w)).max(1.0), (y * f64::from(ph) / f64::from(h)).max(1.0));
    let mut img = tagged(stored_png(&preview.bytes, Some(ppi), "preview")?, &preview.bytes, bundle, canvas)?;
    let reduced = (img.width, img.height) != (w, h);
    let (pw, ph) = (img.width, img.height);
    img.note = reduced.then(|| format!("only the {pw} × {ph} preview of this {w} × {h} pixel .pcraft document was read: {reason}"));
    Ok((img, names_srgb(&preview.bytes)))
}

/// `max_entry` limits the decoded size of an entry. `max_total` is twice that and covers one
/// craft-doc call or one reader used by [`combine`].
pub(super) fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_entry = MAX_RASTER_ALLOC;
    limits.max_total = MAX_RASTER_ALLOC.saturating_mul(2);
    limits
}

/// craft-doc's error `e` as the engine's, a canceled read as [`EngineError::Cancelled`].
fn read_err(e: craft_doc::Error) -> EngineError {
    match e {
        craft_doc::Error::Cancelled => EngineError::Cancelled,
        e => err(e),
    }
}

/// PNG `png` from the bundle (its `what`) as a stored image whose PNG records resolution `ppi`. The
/// image's resolution is the one read back from the PNG, as the Links commands read it later.
fn stored_png(png: &[u8], ppi: Option<(f64, f64)>, what: &str) -> Result<RasterImage> {
    if craft_image_codecs::detect(png) != Some(craft_image_codecs::Format::Png) {
        return Err(err(format!("the .pcraft document's {what} isn't a PNG image")));
    }
    match ppi {
        Some(r) => raster_image(&super::ppi::with_png_resolution(png, r)),
        None => raster_image(png),
    }
}

/// `img`, the full-size image or the preview of `bundle` read from its PNG `png`, written again with the
/// RGB ICC profile its RGB document names, which the numbers of the document's flattened images are in.
/// `img` comes back as it is when `png` says what its colors are in, when it holds grays, and when the
/// profile or the pixels can't be read.
fn tagged(img: RasterImage, png: &[u8], bundle: &PcraftBundle<'_>, canvas: &Canvas) -> Result<RasterImage> {
    if canvas.mode != "Rgb" || canvas.icc_profile.is_none() || tells_its_colors(png) {
        return Ok(img);
    }
    let icc = match bundle.icc_profile() {
        Ok(icc) => icc.filter(|icc| vectorcraft_doc::cmyk::icc_color_space(icc) == Some(*b"RGB ")),
        Err(craft_doc::Error::Cancelled) => return Err(EngineError::Cancelled),
        Err(_) => None,
    };
    let Some(icc) = icc else { return Ok(img) };
    let allowance = vectorcraft_doc::raster_allowance(&img.blob.bytes);
    let pixels = vectorcraft_doc::decode::decode_within(&img.blob.bytes, allowance).ok().flatten();
    let Some((pixels, _)) = pixels.filter(|(pixels, _)| pixels.color().has_color()) else { return Ok(img) };
    let clip = img.clip.as_ref().map(|(path, _)| path.clone());
    match as_png(pixels, Some(icc), img.ppi) {
        Ok(written) => Ok(png_with_clip(written, clip)),
        Err(_) => Ok(img),
    }
}

/// Does PNG `png` say what space its colors are in, with an ICC profile or as a standard space?
fn tells_its_colors(png: &[u8]) -> bool {
    super::ppi::png_chunks(png).take_while(|(kind, _)| *kind != b"IDAT").any(|(kind, _)| kind == b"iCCP") || named_rgb_space(png).is_some()
}

/// Does PNG `png` say without an ICC profile that its numbers are sRGB?
fn names_srgb(png: &[u8]) -> bool {
    named_rgb_space(png) == Some(NamedSpace::Srgb)
}

/// The document members that size the image and decide whether its layers can be combined.
#[derive(Deserialize)]
struct Canvas {
    size: Size,
    resolution_dpi: f32,
    mode: String,
    depth: String,
    #[serde(default)]
    icc_profile: Option<IgnoredAny>,
}

#[derive(Deserialize)]
struct Size {
    width: u32,
    height: u32,
}

impl Canvas {
    /// The document's resolution, when it is a usable one.
    fn ppi(&self) -> Option<(f64, f64)> {
        let dpi = f64::from(self.resolution_dpi);
        (dpi.is_finite() && (1.0..=100_000.0).contains(&dpi)).then_some((dpi, dpi))
    }
}

/// The document's layers, bottom first.
#[derive(Deserialize)]
struct Layers {
    layers: Vec<Layer>,
}

/// The members of a layer that change how it draws. Members that don't (its name, locks, label,
/// id, links, XMP and the blocks kept for PSD files) are skipped; any other member is kept in
/// `unknown`, so a layer with a setting this reader doesn't know is not combined.
#[derive(Default)]
struct Layer {
    visible: bool,
    blend: String,
    opacity: f32,
    fill_opacity: f32,
    clipped: bool,
    mask: Option<Mask>,
    vector_mask: Option<Toggle>,
    effects: Option<Effects>,
    kind: String,
    frame: bool,
    advanced_blending: bool,
    unknown: Option<String>,
}

#[derive(Deserialize)]
struct Mask {
    enabled: bool,
    density: f32,
    feather: f32,
}

#[derive(Deserialize)]
struct Toggle {
    #[serde(default = "yes")]
    enabled: bool,
}

fn yes() -> bool {
    true
}

#[derive(Deserialize)]
struct Effects {
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    items: Vec<IgnoredAny>,
}

/// A layer's `content`: its kind. A group's children are skipped: a visible group is not combined.
#[derive(Deserialize)]
struct Content {
    kind: String,
}

impl<'de> Deserialize<'de> for Layer {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct LayerVisitor;
        impl<'de> Visitor<'de> for LayerVisitor {
            type Value = Layer;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a layer object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<Layer, A::Error> {
                let mut l = Layer { fill_opacity: 1.0, ..Layer::default() };
                let (mut visible, mut blend, mut opacity, mut kind) = (None, None, None, None);
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "visible" => visible = Some(map.next_value()?),
                        "blend" => blend = Some(map.next_value()?),
                        "opacity" => opacity = Some(map.next_value()?),
                        "fill_opacity" => l.fill_opacity = map.next_value()?,
                        "clipped" => l.clipped = map.next_value()?,
                        "mask" => l.mask = map.next_value()?,
                        "vector_mask" => l.vector_mask = map.next_value()?,
                        "effects" => l.effects = map.next_value()?,
                        "content" => kind = Some(map.next_value::<Content>()?.kind),
                        "frame" => l.frame = map.next_value::<Option<IgnoredAny>>()?.is_some(),
                        "excluded_channels" => l.advanced_blending |= map.next_value::<u32>()? != 0,
                        "blend_if" | "advanced" => l.advanced_blending |= map.next_value::<Option<IgnoredAny>>()?.is_some(),
                        "id" | "name" | "locks" | "label" | "psd_blocks" | "psd_id" | "fill_cache" | "link_group" | "video" | "xmp" => {
                            map.next_value::<IgnoredAny>()?;
                        }
                        _ => {
                            map.next_value::<IgnoredAny>()?;
                            l.unknown.get_or_insert(key);
                        }
                    }
                }
                l.visible = visible.ok_or_else(|| serde::de::Error::missing_field("visible"))?;
                l.blend = blend.ok_or_else(|| serde::de::Error::missing_field("blend"))?;
                l.opacity = opacity.ok_or_else(|| serde::de::Error::missing_field("opacity"))?;
                l.kind = kind.ok_or_else(|| serde::de::Error::missing_field("content"))?;
                Ok(l)
            }
        }
        d.deserialize_map(LayerVisitor)
    }
}

/// Why visible layer `l` can't be combined by [`combine`], or `None` when it can.
fn unsupported(l: &Layer) -> Option<String> {
    let unit = |v: f32| v.is_finite() && (0.0..=1.0).contains(&v);
    if let Some(key) = &l.unknown {
        return Some(format!("a visible layer has a setting this version doesn't read (`{key}`)"));
    }
    if l.kind != "raster" {
        let kind = match l.kind.as_str() {
            "group" => "a visible layer group",
            "text" => "a visible type layer",
            "shape" => "a visible shape layer",
            "smart" => "a visible smart object",
            "adjustment" => "a visible adjustment layer",
            "fill" => "a visible fill layer",
            _ => "a visible layer of a kind this version doesn't read",
        };
        return Some(format!("the document has {kind}"));
    }
    let reason = if l.blend != "Normal" {
        "a visible layer blends in a mode other than Normal"
    } else if !unit(l.opacity) || !unit(l.fill_opacity) {
        "a visible layer's opacity is out of range"
    } else if l.clipped {
        "a visible layer is clipped to the layer below it"
    } else if l.effects.as_ref().is_some_and(|e| e.enabled && !e.items.is_empty()) {
        "a visible layer has layer effects"
    } else if l.vector_mask.as_ref().is_some_and(|v| v.enabled) {
        "a visible layer has a vector mask"
    } else if l.mask.as_ref().is_some_and(|m| m.enabled && (m.feather != 0.0 || !unit(m.density))) {
        "a visible layer has a feathered layer mask"
    } else if l.advanced_blending {
        "a visible layer uses advanced blending options"
    } else if l.frame {
        "a visible layer has a frame"
    } else {
        return None;
    };
    Some(reason.into())
}

/// The work of reading `layers` from a bundle opened once, on a canvas of `w` × `h` pixels.
/// Opening it for the first of them takes `opening` bytes. For each layer, craft-doc fills the
/// canvas, reads the tiles over it, and does the same for a layer mask that is on. Layers may share
/// tiles, which are read again for each, so what the bundle's files are larger packed than unpacked
/// (`padding`) counts for every layer. Each byte and each pixel, up to the edge of the last tile,
/// counts as one. [`combine`] may read a layer once more with a new reader, and then counts
/// `opening` again but not the layer: pixels are read at most twice as often as they are counted.
fn reading_work<'a>(layers: impl Iterator<Item = &'a Layer>, (w, h): (u32, u32), opening: u64, padding: u64) -> u64 {
    let pixels = u64::from(w).next_multiple_of(TILE).saturating_mul(u64::from(h).next_multiple_of(TILE));
    layers.enumerate().fold(0, |work: u64, (i, l)| {
        let opening = if i == 0 { opening } else { 0 };
        let mask = if l.mask.as_ref().is_some_and(|m| m.enabled) { pixels } else { 0 };
        work.saturating_add(opening).saturating_add(padding).saturating_add(pixels).saturating_add(mask)
    })
}

/// Combines the canvas of `bundle` from its layers or reports why it can't.
/// The document must be RGB at 8 or 16 bits, and the canvas's pixels as 32-bit floating-point RGBA
/// must fit within [`MAX_RASTER_ALLOC`]. The [`reading_work`] of all visible layers must fit
/// within `max_work` before any is read. Each visible layer must be a raster layer that blends
/// Normal at an opacity and fill opacity between 0 and 1, with no clipping, layer effects, vector
/// mask, frame or advanced blending options, and a layer mask that is off or not feathered.
/// The pixels of hidden layers and of layer masks that are off are not read.
/// Each layer is laid over the layers below it as the straight-alpha Normal blend lays a source
/// over a backdrop, its alpha scaled by its opacity, its fill opacity and its layer mask (the mask
/// value scaled toward opaque by the mask's density). An RGB ICC profile the document names is
/// kept in the PNG. Another profile prevents combining, as does a visible layer without saved
/// pixels or with samples other than 8 or 16 bits.
fn combine(
    bundle: &PcraftBundle<'_>,
    canvas: &Canvas,
    max_work: u64,
    manifest_memory: Option<u64>,
) -> Result<std::result::Result<RasterImage, String>> {
    let no = |reason: &str| Ok(Err(reason.to_string()));
    if canvas.mode != "Rgb" {
        return Ok(Err(format!("the document's color mode is {}, not RGB", canvas.mode)));
    }
    let deep = match canvas.depth.as_str() {
        "U8" => false,
        "U16" => true,
        _ => return no("the document stores 32-bit samples"),
    };
    let (w, h) = (canvas.size.width, canvas.size.height);
    let pixels = u64::from(w) * u64::from(h);
    if pixels.saturating_mul(16) > MAX_RASTER_ALLOC {
        return no("the canvas is too large to combine its layers");
    }
    let Layers { layers } = bundle.document().map_err(read_err)?;
    let visible: Vec<usize> = layers.iter().enumerate().filter(|(_, l)| l.visible).map(|(i, _)| i).collect();
    if let Some(reason) = visible.iter().find_map(|&i| unsupported(&layers[i])) {
        return Ok(Err(reason));
    }
    // The bundle's list of files is gone through twice, to read it and to index it by name for the
    // first tile of a layers' reader, which also reads the manifest. Files larger packed than
    // unpacked take more to read than their size says.
    let opening = bundle.manifest_size().saturating_add(bundle.directory_size().saturating_mul(2));
    let too_many = || no("the document's visible layers are too many to combine at its size");
    let work = reading_work(visible.iter().map(|&i| &layers[i]), (w, h), opening, bundle.padding());
    if work > max_work {
        return too_many();
    }
    let mut remaining = max_work - work;
    let icc = match canvas.icc_profile {
        Some(_) => bundle.icc_profile().map_err(read_err)?,
        None => None,
    };
    if icc.as_deref().is_some_and(|icc| vectorcraft_doc::cmyk::icc_color_space(icc) != Some(*b"RGB ")) {
        return no("the document's color profile isn't an RGB profile");
    }
    let n = usize::try_from(pixels).map_err(err)?;
    let no_memory = || no("there isn't enough free memory to combine its layers");
    if manifest_memory.is_some_and(|bytes| need_memory(bytes.saturating_add(pixels.saturating_mul(PIXEL_MEMORY))).is_err()) {
        return no_memory();
    }
    let Ok(mut out) = vectorcraft_doc::cmyk::zeroed::<[f32; 4]>(n) else { return no_memory() };
    let mut reader: Option<PcraftLayers<'_>> = None;
    for i in visible {
        let l = &layers[i];
        // A reader counts all it reads against one read's limit. A layer that goes past what is
        // left of it is read by a new reader.
        let read = match reader.as_mut().map(|used| used.layer_rgba(&[i], Masks::Enabled)) {
            None | Some(Err(craft_doc::Error::LimitExceeded(_))) => {
                if reader.is_some() {
                    let Some(left) = remaining.checked_sub(opening) else {
                        return too_many();
                    };
                    remaining = left;
                    drop(reader.take());
                }
                let opened = bundle.layers().map_err(read_err)?;
                reader.insert(opened).layer_rgba(&[i], Masks::Enabled)
            }
            Some(read) => read,
        };
        let Some(px) = read.map_err(read_err)? else {
            return no("a visible layer has no saved pixels");
        };
        if (px.width, px.height) != (w, h) || px.rgba.len() != n * 4 {
            return Err(err("a layer of the .pcraft document doesn't cover its canvas"));
        }
        let Some(rgba) = Levels::of(&px.rgba) else { return no("a visible layer stores 32-bit samples") };
        let mask = match &px.mask {
            Some(m) => match Levels::of(&m.alpha).filter(|_| m.alpha.len() == n) {
                Some(levels) => Some((levels, m.density)),
                None => return no("a visible layer's mask stores 32-bit samples"),
            },
            None => None,
        };
        lay(&mut out, w as usize, &rgba, mask.as_ref(), l.opacity * l.fill_opacity)?;
    }
    drop(reader);
    cancel::check()?;
    let img: image::DynamicImage = if deep {
        let samples = out.iter().flat_map(|p| level16(*p)).collect();
        image::ImageBuffer::from_raw(w, h, samples)
            .map(image::DynamicImage::ImageRgba16)
            .ok_or_else(|| err("the combined layers don't fit the canvas"))?
    } else {
        let samples = out.iter().flat_map(|p| level8(*p)).collect();
        image::ImageBuffer::from_raw(w, h, samples)
            .map(image::DynamicImage::ImageRgba8)
            .ok_or_else(|| err("the combined layers don't fit the canvas"))?
    };
    drop(out);
    as_png(img, icc, canvas.ppi()).map(Ok)
}

/// Lay a layer's pixels `rgba` over `out`, rows of `width` pixels, its alpha scaled by `opacity` and
/// by its layer mask, given with the mask's density. Stops before the next row with
/// [`EngineError::Cancelled`] when the work running on this thread is canceled.
pub(super) fn lay(out: &mut [[f32; 4]], width: usize, rgba: &Levels, mask: Option<&(Levels, f32)>, opacity: f32) -> Result<()> {
    let width = width.max(1);
    for (y, row) in out.chunks_mut(width).enumerate() {
        cancel::check()?;
        for (x, b) in row.iter_mut().enumerate() {
            let p = y * width + x;
            let coverage = mask.map_or(1.0, |(m, density)| 1.0 - density * (1.0 - m.at(p)));
            let s = [rgba.at(p * 4), rgba.at(p * 4 + 1), rgba.at(p * 4 + 2), rgba.at(p * 4 + 3)];
            *b = over(*b, s, opacity * coverage);
        }
    }
    Ok(())
}

/// 8- or 16-bit samples read as levels from 0 to 1.
pub(super) enum Levels<'a> {
    U8(&'a [u8]),
    U16(&'a [u16]),
}

impl<'a> Levels<'a> {
    fn of(s: &'a Samples) -> Option<Self> {
        match s {
            Samples::U8(v) => Some(Levels::U8(v)),
            Samples::U16(v) => Some(Levels::U16(v)),
            _ => None,
        }
    }

    fn at(&self, i: usize) -> f32 {
        match self {
            Levels::U8(v) => v.get(i).map_or(0.0, |&v| f32::from(v) / 255.0),
            Levels::U16(v) => v.get(i).map_or(0.0, |&v| f32::from(v) / 65535.0),
        }
    }
}

/// Straight-alpha source `s` laid over backdrop `b` with the Normal blend, the source's alpha
/// scaled by `k`.
fn over(b: [f32; 4], s: [f32; 4], k: f32) -> [f32; 4] {
    let sa = s[3] * k;
    if sa <= 0.0 {
        return b;
    }
    let kb = b[3] * (1.0 - sa);
    let a = sa + kb;
    if a <= 0.0 {
        return [0.0; 4];
    }
    let mix = |c: usize| (kb * b[c] + sa * s[c]) / a;
    [mix(0), mix(1), mix(2), a]
}

fn level8(p: [f32; 4]) -> [u8; 4] {
    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    if p[3] <= 0.0 { [0; 4] } else { [q(p[0]), q(p[1]), q(p[2]), q(p[3])] }
}

fn level16(p: [f32; 4]) -> [u16; 4] {
    let q = |v: f32| (v.clamp(0.0, 1.0) * 65535.0).round() as u16;
    if p[3] <= 0.0 { [0; 4] } else { [q(p[0]), q(p[1]), q(p[2]), q(p[3])] }
}
