//! PSD export: a layered bitmap at 8 bits per channel, written from the format's public
//! specification. The file holds the header, the resolution, colour profile, slices and XMP
//! resources, the layer records and their channels (PackBits row by row; groups as section
//! dividers), then the merged image, which readers that skip layers show. RGB, CMYK (stored as
//! 255 − ink, as the format keeps inks) or grayscale.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{Point, Rect};
use vectorcraft_brush::BrushLookup;
use vectorcraft_color::{BlendMode, cms};
use vectorcraft_doc::open_fills::{fills_nothing, fills_only_closed};
use vectorcraft_doc::text::TypeAntiAlias;
use vectorcraft_doc::{
    Appearance, AppearanceItem, Document, Effect, Knockout, LayerColor, Node, NodeId, NodeKind, PlacedDocument, SliceKind, SliceOptions, SliceSource,
    StrokeLayer, SymbolBoxes, TextObject, TextRun,
};

use super::jpeg::{self, ColorModel};
use super::psd_type;
use super::tiff::packbits;
use super::{RasterExportOptions, RasterFormat, on_white};
use crate::bounds::result_piece_paints;
use crate::placed_document::{ExactPlacedArt, exact_placed_art};
use crate::{AntiAlias, RenderOptions, Rendered, Renderer, effects, fx};

/// Most pixels a side of a PSD can have (larger images need the format's large-document variant).
pub const MAX_SIDE: u32 = 30_000;

/// The name of the record that closes a group (the format's convention).
const GROUP_END: &str = "</Layer group>";

/// The name of the group that keeps layers with blend modes from blending with the background.
const ART_GROUP: &str = "Artwork";

/// The PSD options of a raster export.
#[derive(Clone, Debug, PartialEq)]
pub struct PsdOptions {
    pub color_model: ColorModel,
    /// Write Layers: each top-level layer becomes a pixel layer. A layer holding objects that blend
    /// with the layers below it becomes a group of those objects, each a pixel layer with its blend
    /// mode, and pixel layers of the art between them. Off: one flat image, on white where nothing
    /// is drawn.
    pub layers: bool,
    /// With `layers`: layers and sublayers become groups, and every object in them a pixel layer of
    /// its own, named as the Layers panel names it (text by its text). A layer whose look comes from
    /// its objects together (a clipping mask, an opacity mask, its own appearance, knockout) stays
    /// one pixel layer. So does a group, unless it is split for the objects in it that blend with
    /// the art below, as `layers` does.
    pub max_editability: bool,
    /// With `layers`: horizontal and vertical point type in layers and sublayers is written as type
    /// layers that a reader can edit, each with its pixels: type in solid colours without strokes,
    /// effects or an appearance of its own. A layer that holds such type becomes a group of its type
    /// layers and pixel layers of the art between them.
    pub preserve_text: bool,
    /// With `layers`: hidden layers (and hidden objects) are written as hidden layers instead of
    /// being left out.
    pub hidden_layers: bool,
    /// Embed the colour profile of the colour model.
    pub embed_icc: bool,
}

impl Default for PsdOptions {
    fn default() -> Self {
        Self { color_model: ColorModel::Rgb, layers: true, max_editability: false, preserve_text: false, hidden_layers: false, embed_icc: true }
    }
}

/// The format's colour mode number.
fn mode(model: ColorModel) -> u16 {
    match model {
        ColorModel::Gray => 1,
        ColorModel::Rgb => 3,
        ColorModel::Cmyk => 4,
    }
}

/// The format's key for a blend mode.
fn blend_key(b: BlendMode) -> [u8; 4] {
    *match b {
        BlendMode::Normal => b"norm",
        BlendMode::Darken => b"dark",
        BlendMode::Multiply => b"mul ",
        BlendMode::ColorBurn => b"idiv",
        BlendMode::Lighten => b"lite",
        BlendMode::Screen => b"scrn",
        BlendMode::ColorDodge => b"div ",
        BlendMode::Overlay => b"over",
        BlendMode::SoftLight => b"sLit",
        BlendMode::HardLight => b"hLit",
        BlendMode::Difference => b"diff",
        BlendMode::Exclusion => b"smud",
        BlendMode::Hue => b"hue ",
        BlendMode::Saturation => b"sat ",
        BlendMode::Color => b"colr",
        BlendMode::Luminosity => b"lum ",
    }
}

/// An opacity 0–1 as a byte.
fn opacity_byte(o: f32) -> u8 {
    (o.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Pixels in `model`'s planes, then alpha when `alpha`. `px` is straight RGBA; `inks` the CMYK ink
/// amounts of the same pixels, as drawn on white paper (CMYK only). The merged image (`matte`) is
/// stored on white, as readers that skip alpha show it; layers keep their colours straight under
/// their alpha.
fn planes(model: ColorModel, px: &[u8], inks: Option<&[u8]>, matte: bool, alpha: bool) -> Vec<Vec<u8>> {
    let rgba = px.as_chunks::<4>().0;
    let rgb = |p: &[u8; 4]| if matte { on_white(p) } else { [p[0], p[1], p[2]] };
    let mut out: Vec<Vec<u8>> = match model {
        ColorModel::Rgb => (0..3).map(|c| rgba.iter().map(|p| rgb(p)[c]).collect()).collect(),
        ColorModel::Gray => {
            let gray = jpeg::to_gray();
            vec![rgba.iter().map(|p| gray(rgb(p))).collect()]
        }
        ColorModel::Cmyk => {
            let inks = inks.map_or(&[][..], |i| i.as_chunks::<4>().0);
            (0..4)
                .map(|c| {
                    inks.iter()
                        .zip(rgba)
                        .map(|(k, p)| {
                            // Inks are drawn premultiplied by coverage: a layer's are straightened.
                            let a = u32::from(p[3]);
                            let ink = if matte || a == 0 { k[c] } else { ((u32::from(k[c]) * 255 + a / 2) / a).min(255) as u8 };
                            255 - ink
                        })
                        .collect()
                })
                .collect()
        }
    };
    if alpha {
        out.push(rgba.iter().map(|p| p[3]).collect());
    }
    out
}

/// Rows of `plane` (`width` bytes each) PackBits-compressed one by one: their byte counts go to
/// `counts`, the rows to `data`.
fn rle(plane: &[u8], width: usize, counts: &mut Vec<u8>, data: &mut Vec<u8>) {
    for row in plane.chunks(width.max(1)) {
        let at = data.len();
        packbits(row, data);
        // A row of at most MAX_SIDE bytes packs into fewer than 65536.
        counts.extend(u16::try_from(data.len() - at).unwrap_or(u16::MAX).to_be_bytes());
    }
}

/// One layer record (records go bottom first).
struct Record {
    name: String,
    /// Top, left, bottom, right in canvas pixels.
    rect: [i32; 4],
    /// Channel id (−1: transparency) and its data, compression code first.
    channels: Vec<(i16, Vec<u8>)>,
    blend: [u8; 4],
    opacity: u8,
    hidden: bool,
    /// Section divider: [`OPEN_GROUP`] or [`END_GROUP`].
    divider: Option<u32>,
    /// A type layer's type tool object (`TySh`).
    type_tool: Option<Vec<u8>>,
}

/// Section divider kinds.
const OPEN_GROUP: u32 = 1;
const END_GROUP: u32 = 3;

impl Record {
    /// A record without pixels: an empty layer, or a group's divider.
    fn empty(name: String, colors: usize) -> Self {
        Self {
            name,
            rect: [0; 4],
            // Raw (code 0) and no data.
            channels: std::iter::once(-1).chain(0..colors as i16).map(|id| (id, vec![0, 0])).collect(),
            blend: *b"norm",
            opacity: 255,
            hidden: false,
            divider: None,
            type_tool: None,
        }
    }

    /// A pixel layer of `planes` (colours, then alpha), `width` pixels wide, at `left`, `top`.
    fn pixels(name: String, planes: &[Vec<u8>], width: u32, height: u32, left: u32, top: u32) -> Self {
        let Some((alpha, colors)) = planes.split_last() else { return Self::empty(name, 0) };
        let channels = std::iter::once((-1, alpha))
            .chain(colors.iter().enumerate().map(|(i, p)| (i as i16, p)))
            .map(|(id, plane)| {
                let (mut counts, mut data) = (vec![0, 1], vec![]);
                rle(plane, width as usize, &mut counts, &mut data);
                counts.extend(data);
                (id, counts)
            })
            .collect();
        let [l, t, w, h] = [left, top, width, height].map(|v| i32::try_from(v).unwrap_or(i32::MAX));
        Self { channels, rect: [t, l, t.saturating_add(h), l.saturating_add(w)], ..Self::empty(name, 0) }
    }

    /// A layer of one colour (`values`: a value per plane, colours then alpha) over the whole
    /// `width` × `height` canvas, without drawing its pixels first: one packed row, repeated.
    fn solid(name: String, values: &[u8], width: u32, height: u32) -> Self {
        let Some((alpha, colors)) = values.split_last() else { return Self::empty(name, 0) };
        let channels = std::iter::once((-1, *alpha))
            .chain(colors.iter().enumerate().map(|(i, v)| (i as i16, *v)))
            .map(|(id, v)| {
                let (mut count, mut row) = (vec![], vec![]);
                rle(&vec![v; width as usize], width as usize, &mut count, &mut row);
                let mut data = vec![0, 1];
                data.extend(count.repeat(height as usize));
                data.extend(row.repeat(height as usize));
                (id, data)
            })
            .collect();
        let [w, h] = [width, height].map(|v| i32::try_from(v).unwrap_or(i32::MAX));
        Self { channels, rect: [0, 0, h, w], ..Self::empty(name, 0) }
    }

    fn write(&self, out: &mut Vec<u8>) -> Result<(), String> {
        for v in self.rect {
            out.extend(v.to_be_bytes());
        }
        out.extend((self.channels.len() as u16).to_be_bytes());
        for (id, data) in &self.channels {
            out.extend(id.to_be_bytes());
            out.extend(len32(data.len())?.to_be_bytes());
        }
        out.extend(b"8BIM");
        out.extend(self.blend);
        out.push(self.opacity);
        // Clipping: base.
        out.push(0);
        // Flags: bit 1 hidden, bit 3 "bit 4 is set", bit 4 no pixels that matter (dividers).
        out.push(0x08 | if self.hidden { 0x02 } else { 0 } | if self.divider.is_some() { 0x10 } else { 0 });
        out.push(0);
        // Extra data: no layer mask, no blending ranges, the name, then tagged blocks.
        let mut extra = vec![0; 8];
        // The name as a Pascal string of its ASCII, padded to a multiple of 4 bytes; readers take
        // the Unicode name that follows.
        let ascii: Vec<u8> = self.name.chars().map(|c| if c.is_ascii() && !c.is_ascii_control() { c as u8 } else { b'_' }).take(255).collect();
        extra.push(ascii.len() as u8);
        extra.extend(ascii);
        extra.resize(extra.len().next_multiple_of(4), 0);
        // Cut before the character that would pass 255 units, never inside a surrogate pair.
        let mut units: Vec<u16> = vec![];
        for c in self.name.chars() {
            let mut buf = [0; 2];
            let encoded = c.encode_utf16(&mut buf);
            if units.len() + encoded.len() > 255 {
                break;
            }
            units.extend_from_slice(encoded);
        }
        let mut luni = (units.len() as u32).to_be_bytes().to_vec();
        luni.extend(units.iter().flat_map(|u| u.to_be_bytes()));
        block(&mut extra, b"luni", &luni)?;
        if let Some(kind) = self.divider {
            block(&mut extra, b"lsct", &[&kind.to_be_bytes()[..], b"8BIM", &self.blend].concat())?;
        }
        if let Some(data) = &self.type_tool {
            block(&mut extra, b"TySh", data)?;
        }
        out.extend(len32(extra.len())?.to_be_bytes());
        out.extend(extra);
        Ok(())
    }
}

fn too_large() -> String {
    "the image is too large for PSD (at most 4 GB): lower the resolution".into()
}

fn len32(n: usize) -> Result<u32, String> {
    u32::try_from(n).map_err(|_| too_large())
}

/// A tagged block of additional layer information, padded to an even length.
fn block(out: &mut Vec<u8>, key: &[u8; 4], data: &[u8]) -> Result<(), String> {
    let len = data.len().next_multiple_of(2);
    out.extend(b"8BIM");
    out.extend(key);
    out.extend(len32(len)?.to_be_bytes());
    out.extend(data);
    out.resize(out.len() + len - data.len(), 0);
    Ok(())
}

/// An image resource block (no name), padded to an even length.
fn resource(out: &mut Vec<u8>, id: u16, data: &[u8]) -> Result<(), String> {
    out.extend(b"8BIM");
    out.extend(id.to_be_bytes());
    // An empty Pascal name, padded to an even length.
    out.extend([0, 0]);
    out.extend(len32(data.len())?.to_be_bytes());
    out.extend(data);
    if data.len() % 2 == 1 {
        out.push(0);
    }
    Ok(())
}

/// Everything a PSD file holds.
struct File<'a> {
    width: u32,
    height: u32,
    model: ColorModel,
    /// The merged image's planes: colours, then alpha when `alpha`.
    merged: Vec<Vec<u8>>,
    alpha: bool,
    /// Bottom first.
    records: Vec<Record>,
    ppi: f64,
    icc: Option<Arc<[u8]>>,
    /// Image resource 1050's data, when the file has slices.
    slices: Option<Vec<u8>>,
    /// The XMP packet, when the file has one.
    xmp: Option<&'a str>,
}

/// Refuse a size the format can't store.
fn check_size(w: u32, h: u32) -> Result<(), String> {
    if w > MAX_SIDE || h > MAX_SIDE {
        return Err(format!("{w} × {h} pixels is too large for PSD (at most {MAX_SIDE} pixels a side): lower the resolution"));
    }
    Ok(())
}

impl File<'_> {
    fn write(&self) -> Result<Vec<u8>, String> {
        let (w, h) = (self.width, self.height);
        check_size(w, h)?;
        let n = w as usize * h as usize;
        if n == 0 || self.merged.is_empty() || self.merged.iter().any(|p| p.len() != n) {
            return Err("PSD encoding failed: the pixel buffer doesn't match the image size".into());
        }
        let mut out = Vec::with_capacity(n * self.merged.len() / 2 + 1024);
        // Header: signature, version 1, reserved, channels, size, depth, colour mode.
        out.extend(b"8BPS");
        out.extend(1u16.to_be_bytes());
        out.extend([0; 6]);
        out.extend((self.merged.len() as u16).to_be_bytes());
        out.extend(h.to_be_bytes());
        out.extend(w.to_be_bytes());
        out.extend(8u16.to_be_bytes());
        out.extend(mode(self.model).to_be_bytes());
        // No colour mode data.
        out.extend(0u32.to_be_bytes());
        // Image resources: the resolution (16.16 fixed point, pixels per inch shown in inches), the
        // profile, the slices, the XMP packet.
        let ppi = if self.ppi.is_finite() && self.ppi > 0.0 { self.ppi } else { 72.0 };
        let fixed = (ppi.min(30_000.0) * 65536.0).round() as u32;
        let res = [fixed.to_be_bytes(), [0, 1, 0, 1], fixed.to_be_bytes(), [0, 1, 0, 1]].concat();
        let mut resources = vec![];
        resource(&mut resources, 1005, &res)?;
        if let Some(icc) = &self.icc {
            resource(&mut resources, 1039, icc)?;
        }
        if let Some(slices) = &self.slices {
            resource(&mut resources, SLICES, slices)?;
        }
        if let Some(xmp) = self.xmp {
            resource(&mut resources, XMP, xmp.as_bytes())?;
        }
        out.extend(len32(resources.len())?.to_be_bytes());
        out.extend(resources);
        self.write_layers(&mut out)?;
        // The merged image: PackBits, every row's byte count first.
        out.extend(1u16.to_be_bytes());
        let (mut counts, mut data) = (Vec::with_capacity(self.merged.len() * h as usize * 2), vec![]);
        for p in &self.merged {
            rle(p, w as usize, &mut counts, &mut data);
        }
        out.extend(counts);
        out.extend(data);
        Ok(out)
    }

    /// The layer and mask information section.
    fn write_layers(&self, out: &mut Vec<u8>) -> Result<(), String> {
        if self.records.is_empty() {
            out.extend(0u32.to_be_bytes());
            return Ok(());
        }
        let (mut info, len) = layer_info(&self.records, self.alpha)?;
        for (_, data) in self.records.iter().flat_map(|r| &r.channels) {
            info.extend(data);
        }
        info.resize(len as usize, 0);
        // The section: the layer info's length and the info, then no global layer mask.
        out.extend(len.checked_add(8).ok_or_else(too_large)?.to_be_bytes());
        out.extend(len.to_be_bytes());
        out.extend(info);
        out.extend(0u32.to_be_bytes());
        Ok(())
    }
}

/// The layer info of `records` up to their channel data, and its length with the data, padded to an
/// even length: an error when there are more records, or more bytes, than a file holds.
fn layer_info(records: &[Record], alpha: bool) -> Result<(Vec<u8>, u32), String> {
    let count = i16::try_from(records.len()).map_err(|_| "too many layers for PSD (at most 32767)".to_string())?;
    // A negative count: the merged image's alpha is its transparency.
    let mut info = (if alpha { -count } else { count }).to_be_bytes().to_vec();
    for r in records {
        r.write(&mut info)?;
    }
    let data: usize = records.iter().flat_map(|r| &r.channels).map(|(_, data)| data.len()).sum();
    let len = len32((info.len() + data).next_multiple_of(2))?;
    // The section holds 8 bytes more.
    len.checked_add(8).ok_or_else(too_large)?;
    Ok((info, len))
}

fn icc(o: &PsdOptions) -> Result<Option<Arc<[u8]>>, String> {
    o.embed_icc.then(|| cms::icc_bytes(&o.color_model.profile()).map_err(|e| format!("PSD colour profile: {e}"))).transpose()
}

/// `img` as a flat PSD: the merged image alone, on white where it is transparent (CMYK separated
/// from the screen colours; [`export`] draws inks), holding the XMP packet `xmp`, if any.
pub fn encode(img: &Rendered, ppi: f64, xmp: Option<&str>, o: &PsdOptions) -> Result<Vec<u8>, String> {
    let inks = (o.color_model == ColorModel::Cmyk).then(|| jpeg::separated(img));
    let merged = planes(o.color_model, &img.to_straight(), inks.as_deref(), true, false);
    File { width: img.width, height: img.height, model: o.color_model, merged, alpha: false, records: vec![], ppi, icc: icc(o)?, slices: None, xmp }
        .write()
}

/// `region` of `doc` as a PSD with `opts` (see [`PsdOptions`]). The merged image is the export's
/// render; with Write Layers each part is also drawn alone as its own layer, cropped to what it
/// paints, its opacity and blend mode in the layer's record. The user and object slices that reach
/// into `region` are written with or without layers ([`slices`]), and so is the XMP packet of `opts`.
/// Returned with the file: what its layers hold and lose.
pub(crate) fn export(r: &mut Renderer, doc: &Document, region: Rect, opts: &RasterExportOptions) -> Result<(Vec<u8>, LayerReport), String> {
    export_within(r, doc, region, opts, MAX_LAYER_BYTES)
}

/// The most channel data the layers of one file hold together: the layer section's length is 32-bit.
const MAX_LAYER_BYTES: u64 = u32::MAX as u64;

/// [`export`] whose layers hold at most `layer_bytes` of channel data together
/// ([`MAX_LAYER_BYTES`]): an error as soon as the layers drawn so far hold more, before the rest are
/// drawn and all of them copied into the file.
pub(crate) fn export_within(
    r: &mut Renderer,
    doc: &Document,
    region: Rect,
    opts: &RasterExportOptions,
    layer_bytes: u64,
) -> Result<(Vec<u8>, LayerReport), String> {
    let drawn = doc.with_open_fills_hidden();
    let doc: &Document = &drawn;
    let o = &opts.psd;
    let scale = opts.scale();
    let (width, height) = crate::region_pixels(region, scale);
    check_size(width, height)?;
    crate::options::check_raster_size(width, height, crate::options::PSD_PEAK_BYTES)?;
    let slices = slices(doc, region, scale, (width, height))?;
    let mut ro = opts.render_options(RasterFormat::Psd);
    // The layers are drawn at the merged image's supersampling, even where a smaller layer could
    // afford finer (or any, when the merged image can't): a layer and the merged image then show
    // the same colors (#10546).
    if ro.supersample {
        ro.supersample_by = crate::Renderer::region_supersample(doc, region, scale, &ro);
        ro.supersample = ro.supersample_by.is_some();
    }
    let (mut merged, mut alpha) = {
        let px = r.render_region_with(doc, region, scale, &ro).to_straight();
        let inks = (o.color_model == ColorModel::Cmyk).then(|| r.render_region_inks(doc, region, scale, &ro));
        let alpha = px.as_chunks::<4>().0.iter().any(|p| p[3] < 255);
        (planes(o.color_model, &px, inks.as_deref(), true, alpha), alpha)
    };
    let (mut records, mut report) = (vec![], LayerReport::default());
    if o.layers {
        let mut base = doc.clone();
        base.layers.clear();
        let ro = RenderOptions { background: None, ..ro };
        let boxes = doc
            .symbol_boxes()
            .with_brush_check(vectorcraft_brush::is_brush)
            .with_drawn_tiles(vectorcraft_brush::drawn_tile)
            .with_drawn_files(draws_file);
        let brushes = BrushBlends::default();
        let symbols = blending_symbols(doc, &boxes, &brushes);
        let mut parts = Parts {
            r,
            base,
            region,
            scale,
            width,
            height,
            ro,
            o,
            records: vec![],
            budget: layer_bytes,
            below: vec![],
            apart: 0,
            most_apart: MAX_APART,
            split: false,
            symbols,
            boxes: &boxes,
            brushes: &brushes,
            placed: RefCell::default(),
            lost: vec![],
            art: vec![],
        };
        let mut written = parts.add_all(doc, opts.background);
        if written.is_err() && parts.split {
            // Split layers can hold more than whole ones do: made again without splitting any.
            parts.records.clear();
            parts.below.clear();
            parts.lost.clear();
            parts.art.clear();
            (parts.budget, parts.apart, parts.most_apart) = (layer_bytes, 0, 0);
            written = parts.add_all(doc, opts.background);
        }
        written?;
        (records, report) = (parts.records, LayerReport { lost: parts.lost, art: parts.art });
    }
    // Without layers an alpha plane would be read as an extra channel: the colours, on white, stay.
    if records.is_empty() && alpha {
        merged.pop();
        alpha = false;
    }
    let xmp = opts.xmp.as_deref();
    let file = File { width, height, model: o.color_model, merged, alpha, records, ppi: opts.ppi, icc: icc(o)?, slices, xmp }.write()?;
    Ok((file, report))
}

/// The image resource that holds the slices.
const SLICES: u16 = 1050;

/// The image resource that holds the XMP packet, as UTF-8 (ISO 16684-3).
const XMP: u16 = 1060;

/// The most slices one file holds in the web app (as many as `document.open` reads there).
const MAX_SLICES: usize = 10_000;

/// The longest text of a slice, in UTF-16 units (as long as `document.open` reads).
pub(crate) const MAX_SLICE_TEXT: usize = 65_536;

/// Resource 1050's data for the user and object slices of `doc` that reach into `region`, in the
/// "Slices resource format" of the Photoshop File Formats Specification
/// (<https://www.adobe.com/devnet-apps/photoshop/fileformatashtml/>), version 6: the bounds of all
/// the slices, the group's name, the count, then one record per slice. `None` when no slice
/// reaches into `region`. Each rectangle is the slice as laid out ([`super::slice_layout`]),
/// clipped to `region` and given in the `size` canvas's pixels at `scale`, at least one pixel
/// each way. Every slice is written as one the user made (origin 2): an object slice keeps its
/// rectangle and options. Auto slices aren't written; a reader lays them out again. An HTML Text
/// slice is written as No Image with its type's text as HTML. Text alignment is written as the
/// default. An error when a slice's bounds aren't finite, or there is a text longer than
/// [`MAX_SLICE_TEXT`], or more than 4 GB of slices ([`room`]), and in the web app for more than
/// [`MAX_SLICES`] slices.
fn slices(doc: &Document, region: Rect, scale: f64, (w, h): (u32, u32)) -> Result<Option<Vec<u8>>, String> {
    let users: HashMap<NodeId, &SliceOptions> = doc.slices.iter().map(|s| (s.id, &s.options)).collect();
    let mut found = vec![];
    // The art's size places only auto slices, which aren't written.
    for area in doc.slice_layout(|_| None).iter().filter(|a| a.source != SliceSource::Auto) {
        let Some(id) = area.id else { continue };
        let r = area.rect;
        if ![r.x0, r.y0, r.x1, r.y1].iter().all(|v| v.is_finite()) {
            // Its number among all the slices.
            let number = super::slice_layout(doc).iter().find(|a| a.id == area.id).map_or(area.number, |a| a.number);
            return Err(format!("slice {number} has no finite bounds and can't be written to PSD"));
        }
        let Some(options) = users.get(&id).copied().or_else(|| doc.slice_options(id)) else { continue };
        // The part inside `region`, found before the region is rounded to whole pixels.
        let (x0, y0, x1, y1) = (r.x0.max(region.x0), r.y0.max(region.y0), r.x1.min(region.x1), r.y1.min(region.y1));
        if !(x0 < x1 && y0 < y1) {
            continue;
        }
        let edge = |v: f64, origin: f64, max: u32| ((v - origin) * scale).clamp(0.0, f64::from(max));
        let (l, t, r, b) = (edge(x0, region.x0, w), edge(y0, region.y0, h), edge(x1, region.x0, w), edge(y1, region.y0, h));
        // Whole pixels, at least one each way.
        let span = |a: f64, b: f64, max: u32| {
            let max = i64::from(max);
            let (mut a, mut b) = ((a.round() as i64).clamp(0, max), (b.round() as i64).clamp(0, max));
            if b <= a {
                a = a.min(max - 1);
                b = a + 1;
            }
            (a as i32, b as i32)
        };
        let ((l, r), (t, b)) = (span(l, r, w), span(t, b, h));
        let text = match options.kind {
            SliceKind::HtmlText => doc.node(id).map(html_text).unwrap_or_default(),
            _ => options.text.clone(),
        };
        found.push(([l, t, r, b], options, text));
    }
    if found.is_empty() {
        return Ok(None);
    }
    if cfg!(target_family = "wasm") && found.len() > MAX_SLICES {
        let count = found.len();
        return Err(format!("the document has {count} slices, more than the {MAX_SLICES} a PSD file holds"));
    }
    let (mut top, mut left, mut bottom, mut right) = (i32::MAX, i32::MAX, 0, 0);
    for ([l, t, r, b], _, _) in &found {
        (left, top, right, bottom) = (left.min(*l), top.min(*t), right.max(*r), bottom.max(*b));
    }
    let mut out = 6u32.to_be_bytes().to_vec();
    for v in [top, left, bottom, right] {
        out.extend(v.to_be_bytes());
    }
    let stem = doc.title.rsplit_once('.').map_or(doc.title.as_str(), |(s, _)| s);
    unicode(&mut out, stem)?;
    out.extend((found.len() as u32).to_be_bytes());
    // IDs from 1.
    for ((rect, o, text), id) in found.into_iter().zip(1u32..) {
        out.extend(id.to_be_bytes());
        // Group 0; made by the user.
        out.extend(0u32.to_be_bytes());
        out.extend(2u32.to_be_bytes());
        unicode(&mut out, &o.name)?;
        out.extend(u32::from(o.kind == SliceKind::Image).to_be_bytes());
        for v in rect {
            out.extend(v.to_be_bytes());
        }
        for s in [&o.url, &o.target, &o.message, &o.alt] {
            unicode(&mut out, s)?;
        }
        // The cell text is HTML, as a No Image slice shows it.
        out.push(1);
        unicode(&mut out, &text)?;
        // The default horizontal and vertical alignment.
        out.extend([0; 8]);
        out.extend(background(o));
    }
    Ok(Some(out))
}

/// A slice's background as alpha, red, green and blue: none (all 0), the matte (alpha 0 over a
/// colour) or an opaque `#rrggbb`.
fn background(o: &SliceOptions) -> [u8; 4] {
    let bg = o.background.trim();
    if bg.eq_ignore_ascii_case("matte") {
        return [0, 255, 255, 255];
    }
    let hex = bg.strip_prefix('#').filter(|h| h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit()));
    match hex.and_then(|h| u32::from_str_radix(h, 16).ok()) {
        Some(c) => {
            let [_, r, g, b] = c.to_be_bytes();
            [255, r, g, b]
        }
        None => [0; 4],
    }
}

/// The text of type object `n` as the HTML an HTML Text slice shows: `&`, `<` and `>` escaped, a
/// line break as `<br>` (CR LF is one break). Empty for anything but type.
fn html_text(n: &Node) -> String {
    let NodeKind::Text(t) = &n.kind else { return String::new() };
    t.plain_text()
        .replace("\r\n", "\n")
        .split(['\n', '\r', '\u{2028}', '\u{2029}'])
        .map(|l| l.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;"))
        .collect::<Vec<_>>()
        .join("<br>")
}

/// `s` as a Unicode string: a count of UTF-16 units, then the units. An error past
/// [`MAX_SLICE_TEXT`] units, or when the string would take `out` past [`room`].
fn unicode(out: &mut Vec<u8>, s: &str) -> Result<(), String> {
    let units = s.encode_utf16().count();
    if units > MAX_SLICE_TEXT {
        return Err(format!("a slice's text has more than the {MAX_SLICE_TEXT} characters a PSD file holds"));
    }
    room(out.len(), units)?;
    out.extend((units as u32).to_be_bytes());
    out.extend(s.encode_utf16().flat_map(|u| u.to_be_bytes()));
    Ok(())
}

/// An error when `units` UTF-16 units and their count, added to a slices resource of `len` bytes,
/// make it longer than the 4 GB a PSD resource holds.
pub(crate) fn room(len: usize, units: usize) -> Result<(), String> {
    let end = units.checked_mul(2).and_then(|n| n.checked_add(4)).and_then(|n| n.checked_add(len));
    match end.map(u32::try_from) {
        Some(Ok(_)) => Ok(()),
        _ => Err("the slices are too large for PSD (at most 4 GB)".into()),
    }
}

/// Draws the parts of a document as layer records, bottom first.
struct Parts<'a> {
    r: &'a mut Renderer,
    /// The document without its layers: each part is drawn on it alone.
    base: Document,
    region: Rect,
    scale: f64,
    width: u32,
    height: u32,
    /// Transparent: a part's pixels alone.
    ro: RenderOptions,
    o: &'a PsdOptions,
    records: Vec<Record>,
    /// Bytes of channel data the records may still take.
    budget: u64,
    /// Where the visible records paint, in canvas pixels: what the next one can blend with.
    below: Vec<Rect>,
    /// How many objects are written apart from the art around them because they, or objects in them,
    /// blend with the art below.
    apart: usize,
    /// How many there may be ([`MAX_APART`], or none when a file can't hold the split layers).
    most_apart: usize,
    /// A layer or group with blending objects is written in parts that `most_apart` can keep together.
    split: bool,
    /// The symbols whose instances blend with the art below ([`blending_symbols`]).
    symbols: HashSet<String>,
    /// The boxes of the exported document, which keep what they found of its placed files and brushes.
    boxes: &'a SymbolBoxes<'a>,
    /// The brushes of the exported document.
    brushes: &'a BrushBlends,
    /// The type laid out for its inline graphics.
    placed: RefCell<PlacedInlines>,
    /// Objects written as pixels that no longer blend with the art below.
    lost: Vec<LostBlend>,
    /// What the parts drawn so far show ([`LayerReport::art`]).
    art: Vec<Arc<Node>>,
}

/// What the layer records of an exported PSD hold and lose.
#[derive(Clone, Debug, Default)]
pub struct LayerReport {
    /// The objects whose pixels no longer blend with the layers below them.
    pub lost: Vec<LostBlend>,
    /// The art that the records draw, bottom first, each part visible and at full opacity as its record
    /// draws it (the record of a hidden or see-through layer holds its pixels) and holding the hidden
    /// objects its pixels leave out.
    /// The merged image draws the visible art of the document besides.
    pub art: Vec<Arc<Node>>,
}

/// The most objects ([`Inner::count`]) that Write Layers writes apart because they blend with the
/// art below them: past it, a layer with such objects stays one pixel layer. Each adds up to four
/// records (its own or its group's two, and the art under it and on top in its group), so they stay
/// far under the 32767 a file holds.
pub(crate) const MAX_APART: usize = 2_000;

/// An object written as pixels that no longer blend with the layers below it, though the art in the
/// object does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LostBlend {
    pub id: NodeId,
    /// The name the Layers panel shows.
    pub name: String,
}

impl Parts<'_> {
    fn colors(&self) -> usize {
        self.o.color_model.channels()
    }

    /// Takes the channel data of `record` from the `budget`: an error when it is more than is left.
    fn charge(&mut self, record: &Record) -> Result<(), String> {
        let bytes: u64 = record.channels.iter().map(|(_, data)| data.len() as u64).sum();
        self.budget = self.budget.checked_sub(bytes).ok_or_else(too_large)?;
        Ok(())
    }

    /// Keeps `record`, or an error when the `budget` has no room for it ([`Self::charge`]). What it
    /// paints is below the records that follow it.
    fn push(&mut self, record: Record) -> Result<(), String> {
        self.charge(&record)?;
        if !record.hidden && record.rect != [0; 4] {
            let [top, left, bottom, right] = record.rect.map(f64::from);
            self.below.push(Rect::new(left, top, right, bottom));
        }
        self.records.push(record);
        Ok(())
    }

    /// Every layer of `doc`, over the `background` colour when there is one: an error when a file
    /// can't hold their records.
    fn add_all(&mut self, doc: &Document, background: Option<[u8; 3]>) -> Result<(), String> {
        if let Some(bg) = background {
            self.background(bg)?;
        }
        for l in &doc.layers {
            self.add(l, false)?;
        }
        if background.is_some() {
            self.keep_background_apart()?;
        }
        layer_info(&self.records, false).map(|_| ())
    }

    /// The export's background colour as the bottom layer.
    fn background(&mut self, rgb: [u8; 3]) -> Result<(), String> {
        let px = [rgb[0], rgb[1], rgb[2], 255];
        let inks = (self.o.color_model == ColorModel::Cmyk).then(|| jpeg::separated(&Rendered { width: 1, height: 1, pixels: px.to_vec() }));
        let values: Vec<u8> = planes(self.o.color_model, &px, inks.as_deref(), false, true).iter().map(|p| p.first().copied().unwrap_or(0)).collect();
        // Not in `below`: the art doesn't blend with the background ([`Self::keep_background_apart`]).
        let record = Record::solid("Background".into(), &values, self.width, self.height);
        self.charge(&record)?;
        self.records.push(record);
        Ok(())
    }

    /// The render puts the background under the finished art, which blends only with itself: when a
    /// layer over the background (the first record) has a blend mode, all of them go in one group
    /// that blends only what is in it.
    fn keep_background_apart(&mut self) -> Result<(), String> {
        if self.records.iter().all(|r| matches!(&r.blend, b"norm" | b"pass")) {
            return Ok(());
        }
        let colors = self.colors();
        let end = Record { divider: Some(END_GROUP), ..Record::empty(GROUP_END.into(), colors) };
        self.charge(&end)?;
        self.records.insert(1, end);
        self.push(Record { divider: Some(OPEN_GROUP), ..Record::empty(ART_GROUP.into(), colors) })
    }

    /// Node `n` (a top-level layer, or a part of one that gets records of its own) and its parts.
    fn add(&mut self, n: &Node, changed_paths: bool) -> Result<(), String> {
        // Templates and guides aren't artwork.
        if n.is_template() || n.is_guide() || !(n.visible || self.o.hidden_layers) {
            return Ok(());
        }
        let (below, lost) = (self.below.len(), self.lost.len());
        let _kept = (!n.visible).then(vectorcraft_doc::placed_document::KeptReads::begin);
        if !n.visible {
            // The merged image doesn't draw it, so the files placed in it are read here, before what
            // blends in it is measured ([`Self::over`]), and stay read for that.
            self.base.layers = vec![Arc::new(Node { visible: true, ..n.clone() })];
            crate::placed_document::read_drawn_files(&super::template_sublayers_drawn(&self.base));
        }
        self.add_parts(n, changed_paths)?;
        if !drawn(n) {
            // Nothing in it shows: it is below nothing, and blends with nothing.
            self.below.truncate(below);
            self.lost.truncate(lost);
        }
        Ok(())
    }

    /// [`Self::add`] of a node that is written.
    fn add_parts(&mut self, n: &Node, changed_paths: bool) -> Result<(), String> {
        let (hidden, opacity) = (!n.visible, opacity_byte(n.opacity));
        if self.o.preserve_text
            && let Some(t) = psd_type::editable(n)
        {
            let record = self.draw(n);
            let [top, left, bottom, right] = record.rect.map(f64::from);
            let origin = Point::new(self.region.x0, self.region.y0);
            let aa = if self.ro.anti_alias == AntiAlias::None { TypeAntiAlias::None } else { t.anti_alias };
            let type_tool = Some(psd_type::type_block(t, origin, self.scale, Rect::new(left, top, right, bottom), aa));
            return self.push(Record { blend: blend_key(n.blend), opacity, hidden, type_tool, ..record });
        }
        let hidden_layers = self.o.hidden_layers;
        let per_object = self.o.max_editability && splits(n);
        let by = self.blending(changed_paths);
        let inner = self.inner(n, by);
        let blending = members(n, by, &|_| false).count;
        // On a page that is a knockout group, art blends only with what its layer holds: that layer
        // stays whole.
        let fits = self.apart + blending <= self.most_apart && (blending == 0 || !self.base.page_knockout);
        // A layer with a blend mode of its own blends as a whole either way, so its type stays type.
        let typed = self.o.preserve_text && holds_type(n, by, hidden_layers);
        let changed_paths = by.in_group(n).changed_paths;
        let split = per_object || fits && (typed || inner.over && !inner.lost);
        self.split |= split && !per_object && blending > 0;
        // A group in normal blending that isn't isolated lets its layers blend with what is below it.
        let pass = n.blend == BlendMode::Normal && !n.isolate;
        if inner.over && !(split && pass) {
            self.lost.push(LostBlend { id: n.id, name: n.display_name() });
        }
        if split && let Some(children) = n.children() {
            // Other groups blend only what is in them.
            let outer = (!pass).then(|| std::mem::take(&mut self.below));
            self.push(Record { divider: Some(END_GROUP), ..Record::empty(GROUP_END.into(), self.colors()) })?;
            if per_object {
                for c in children {
                    self.add(c, changed_paths)?;
                }
            } else {
                // The art between type layers and objects that blend with the art below stays
                // together, one pixel layer per stretch.
                let mut stretch: Vec<Arc<Node>> = vec![];
                for c in children {
                    let by = self.blending(changed_paths);
                    let blends = self.blends_over(c, by);
                    if blends || self.o.preserve_text && type_layer(c, by, hidden_layers) {
                        self.add_stretch(n, std::mem::take(&mut stretch))?;
                        self.apart += usize::from(blends);
                        self.add(c, changed_paths)?;
                    } else {
                        stretch.push(c.clone());
                    }
                }
                self.add_stretch(n, stretch)?;
            }
            if let Some(outer) = outer {
                let own = std::mem::replace(&mut self.below, outer);
                self.below.extend(own);
            }
            let blend = if pass { *b"pass" } else { blend_key(n.blend) };
            return self.push(Record { divider: Some(OPEN_GROUP), blend, opacity, hidden, ..Record::empty(n.display_name(), self.colors()) });
        }
        let record = self.draw(n);
        self.push(Record { blend: blend_key(n.blend), opacity, hidden, ..record })
    }

    /// The blending inside `n` ([`inner`]), over the layers written so far.
    fn inner(&self, n: &Node, by: Blending) -> Inner {
        let symbols = self.base.symbol_boxes();
        inner(n, by, &|c| self.over(&symbols, c))
    }

    fn blending(&self, changed_paths: bool) -> Blending<'_> {
        Blending {
            doc: &self.base,
            symbols: &self.symbols,
            boxes: self.boxes,
            brushes: Some(self.brushes),
            placed: &self.placed,
            in_symbol: false,
            changed_paths,
        }
    }

    /// Does child `c` of a group that is split blend, itself or something inside it, with a layer
    /// written so far?
    fn blends_over(&self, c: &Node, by: Blending) -> bool {
        drawn(c) && (c.blend != BlendMode::Normal && self.over(&self.base.symbol_boxes(), c) || self.inner(c, by).over)
    }

    /// Does `n` paint in `region` where a layer written so far paints (judged by their bounds)?
    /// Never on a page that is a knockout group: its art doesn't blend with the art below.
    fn over(&self, symbols: &SymbolBoxes, n: &Node) -> bool {
        if self.below.is_empty() || self.base.page_knockout {
            return false;
        }
        // With its brush art, as `draw` measures the layers.
        let painted = || craft_geom::union_opt(super::drawn_bounds(symbols, n), fx::brush_art_bounds(symbols, n));
        let bounds = if reaches_beyond(n) { Some(self.canvas()) } else { painted().and_then(|b| self.pixels(b)) };
        bounds.is_some_and(|b| self.below.iter().any(|r| r.x0 < b.x1 && b.x0 < r.x1 && r.y0 < b.y1 && b.y0 < r.y1))
    }

    /// The whole canvas, in its pixels.
    fn canvas(&self) -> Rect {
        Rect::new(0.0, 0.0, f64::from(self.width), f64::from(self.height))
    }

    /// The canvas pixels that art with bounds `b` can paint, with a pixel's margin for
    /// anti-aliasing. `None` when there are none.
    fn pixels(&self, b: Rect) -> Option<Rect> {
        let (o, s, canvas) = (self.region, self.scale, self.canvas());
        let b = [
            ((b.x0 - o.x0) * s).floor() - 1.0,
            ((b.y0 - o.y0) * s).floor() - 1.0,
            ((b.x1 - o.x0) * s).ceil() + 1.0,
            ((b.y1 - o.y0) * s).ceil() + 1.0,
        ];
        if !b.iter().all(|v| v.is_finite()) {
            return None;
        }
        let [x0, y0, x1, y1] = b;
        let b = Rect::new(x0.clamp(0.0, canvas.x1), y0.clamp(0.0, canvas.y1), x1.clamp(0.0, canvas.x1), y1.clamp(0.0, canvas.y1));
        (b.x0 < b.x1 && b.y0 < b.y1).then_some(b)
    }

    /// `nodes`, children of group or layer `layer` next to each other, drawn together as one pixel
    /// layer named after it (nothing when they paint nothing).
    fn add_stretch(&mut self, layer: &Node, nodes: Vec<Arc<Node>>) -> Result<(), String> {
        if nodes.is_empty() {
            return Ok(());
        }
        let mut part = layer.clone();
        if let Some(children) = part.children_mut() {
            *children = nodes;
        }
        let record = self.draw(&part);
        if record.rect == [0; 4] {
            return Ok(());
        }
        self.push(record)
    }

    /// `n` drawn alone, visible, at full opacity in normal blending (its record carries those).
    fn draw(&mut self, n: &Node) -> Record {
        let _kept = vectorcraft_doc::placed_document::KeptReads::begin();
        let name = n.display_name();
        let mut part = n.clone();
        self.art.push(Arc::new(Node { visible: true, opacity: 1.0, ..n.clone() }));
        (part.visible, part.opacity, part.blend) = (true, 1.0, BlendMode::Normal);
        let layer = if part.is_layer() {
            part
        } else {
            let mut l = Node::layer(self.base.alloc_id(), "", LayerColor::Preset(0));
            if let Some(children) = l.children_mut() {
                children.push(Arc::new(part));
            }
            l
        };
        // What the part paints, in canvas pixels (all of it when effects may reach further than the
        // art's bounds say).
        let whole = reaches_beyond(&layer);
        self.base.layers = vec![Arc::new(layer)];
        let (region, s) = (self.region, self.scale);
        // `base` is drawn as it is held.
        // The layer is cropped to the pixels it paints, so bounds that hold more are not approximate.
        let read = || super::without_opened_sizes(|| super::read_output_bounds_as_held(&self.base));
        let bounds = if whole { Some(self.canvas()) } else { read().and_then(|b| self.pixels(b)) };
        let colors = self.colors();
        let Some(Rect { x0, y0, x1, y1 }) = bounds else { return Record::empty(name, colors) };
        let sub = Rect::new(region.x0 + x0 / s, region.y0 + y0 / s, region.x0 + x1 / s, region.y0 + y1 / s);
        let img = self.r.render_region_with(&self.base, sub, s, &self.ro);
        let inks = (self.o.color_model == ColorModel::Cmyk).then(|| self.r.render_region_inks(&self.base, sub, s, &self.ro));
        let (left, top) = (x0 as u32, y0 as u32);
        // Within the canvas, cropped to the pixels it paints.
        let (iw, ih) = (img.width.min(self.width - left) as usize, img.height.min(self.height - top) as usize);
        let px = img.to_straight();
        let painted = |x: usize, y: usize| px.get((y * img.width as usize + x) * 4 + 3).is_some_and(|a| *a > 0);
        let rows: Vec<usize> = (0..ih).filter(|y| (0..iw).any(|x| painted(x, *y))).collect();
        let (Some(&cy0), Some(&cy1)) = (rows.first(), rows.last()) else { return Record::empty(name, colors) };
        let cols: Vec<usize> = (0..iw).filter(|x| (cy0..=cy1).any(|y| painted(*x, y))).collect();
        let (Some(&cx0), Some(&cx1)) = (cols.first(), cols.last()) else { return Record::empty(name, colors) };
        let crop = |buf: &[u8]| -> Vec<u8> {
            (cy0..=cy1)
                .flat_map(|y| buf.get((y * img.width as usize + cx0) * 4..(y * img.width as usize + cx1 + 1) * 4).unwrap_or_default())
                .copied()
                .collect()
        };
        let planes = planes(self.o.color_model, &crop(&px), inks.as_deref().map(crop).as_deref(), false, true);
        Record::pixels(name, &planes, (cx1 - cx0 + 1) as u32, (cy1 - cy0 + 1) as u32, left + cx0 as u32, top + cy0 as u32)
    }
}

/// Is `n`, a member of a layer or group, part of what an export shows? An object at no opacity, or
/// whose art has no paint, isn't ([`result_piece_paints`]).
fn drawn(n: &Node) -> bool {
    n.visible && !n.is_template() && !n.is_guide() && result_piece_paints(n)
}

/// The members of layer or group `n` when it can be written as a group of them without changing its
/// look.
fn parts(n: &Node) -> Option<&[Arc<Node>]> {
    let (NodeKind::Layer { children, clip: false, .. } | NodeKind::Group { children, clip: false }) = &n.kind else { return None };
    // A Shaper group doesn't draw its first member, and a Pathfinder effect draws its result.
    let whole =
        n.extras().mask.is_some() || n.extras().shaper.is_some() || n.knockout == Knockout::On || fx::has_object_fx(n) || effects::has_pathfinder(n);
    (!whole).then_some(children)
}

/// Can layer `n` be written as a group of its parts without changing its look?
fn splits(n: &Node) -> bool {
    n.is_layer() && parts(n).is_some()
}

/// The art inside an object that blends with what is below the object.
#[derive(Clone, Copy, Default)]
struct Inner {
    /// How many objects blend, with the groups and layers that hold them.
    count: usize,
    /// One of them paints over a layer already written.
    over: bool,
    /// One of them can't have a PSD layer of its own that blends as it does: its blend mode is on a
    /// fill or stroke or in a symbol's art, or it is inside an object that isn't split ([`parts`])
    /// or that has a blend mode of its own.
    lost: bool,
}

/// What finding the art that blends takes from the document.
#[derive(Clone, Copy)]
struct Blending<'a> {
    /// Its symbols, for the shapes of its art ([`has_shape`]).
    doc: &'a Document,
    /// Its [`blending_symbols`].
    symbols: &'a HashSet<String>,
    /// What tells whether the art of its placed files and brushes blends.
    boxes: &'a SymbolBoxes<'a>,
    /// The brushes its strokes draw with; `None` in the art of a brush, whose strokes are drawn without
    /// their own.
    brushes: Option<&'a BrushBlends>,
    /// The type in it laid out so far.
    placed: &'a RefCell<PlacedInlines>,
    /// The art is a symbol's or a brush's, which its instances or strokes can scale.
    in_symbol: bool,
    /// Stroke paths can differ from the stored paths when this art is drawn.
    changed_paths: bool,
}

impl Blending<'_> {
    /// The blend search context for the members of group or layer `n`.
    fn in_group(self, n: &Node) -> Self {
        Self { changed_paths: self.changed_paths || !n.appearance.effects.is_empty() || n.extras().shaper.is_some(), ..self }
    }
}

/// The runs whose inline graphics the layout places, by the address of their type in the exported
/// document, which stays as it is during the export ([`inline_blends`]).
type PlacedInlines = HashMap<*const TextObject, Vec<usize>>;

/// The placement whose file holds a brush, if one does, and the name by which strokes name it.
type BrushName = (Option<Arc<str>>, String);

/// The blending tiles of each brush.
type BlendingTiles = HashMap<BrushName, HashSet<usize>>;

/// The path a brush can follow when checking which tiles it draws.
#[derive(Clone, Copy)]
enum BrushPath<'a> {
    /// The stroke belongs to the exported document, which stays fixed during export.
    Stored(&'a Node),
    /// The stroke belongs to generated art whose address can be reused.
    Temporary(&'a Node),
    /// The rendered path can differ from the source, so every tile counts.
    Changed,
}

/// Resolves brushes and records which tiles and stored strokes blend with the art below them.
#[derive(Default)]
struct BrushBlends {
    lookup: BrushLookup,
    tiles: RefCell<BlendingTiles>,
    strokes: RefCell<HashMap<(*const Node, *const StrokeLayer), bool>>,
}

impl BrushBlends {
    /// Whether any tile drawn by the stroke blends. A brush with no blending tiles needs no path. The
    /// answer for a stored path is kept by the addresses of the object and the stroke, because
    /// objects can share one appearance. It is kept only once the brush is found: a brush in a
    /// placed file is not found until the file is read.
    fn stroke_blends(&self, stroke: &StrokeLayer, by: Blending, path: BrushPath<'_>) -> bool {
        let Some(name) = &stroke.brush else { return false };
        let Some((brush, resolved)) = self.lookup.resolved_stroke(by.boxes.document(), stroke) else { return false };
        let placement = &resolved.brush_placement;
        // Every stroke with the brush shares this answer, whatever its own art. The tile as drawn is a
        // copy, so the type in it is not kept by address in `by.placed`.
        let own_tile_blends = |tile: Node| {
            let placed = RefCell::default();
            let inside = Blending { brushes: None, in_symbol: true, placed: &placed, ..by };
            tile.blend != BlendMode::Normal || !tile.isolate && blends_through(&tile, inside)
        };
        // The art of a placed file's brush can name symbols of that file, which `by.symbols` lacks.
        let blends = |tile: &Node| match placement {
            Some(_) => by.boxes.brush_tile_blends(tile),
            None => vectorcraft_brush::drawn_tile(by.boxes.document(), tile).is_some_and(own_tile_blends),
        };
        let mut cache = self.tiles.borrow_mut();
        let tiles = cache
            .entry((placement.clone(), name.clone()))
            .or_insert_with(|| brush.numbered_art().into_iter().filter_map(|(number, tile)| blends(tile).then_some(number)).collect());
        if tiles.is_empty() {
            return false;
        }
        let drawn = |n: &Node| brush.drawn_art(n, stroke, || n.stroke_path()).into_iter().any(|(number, _)| tiles.contains(&number));
        match path {
            BrushPath::Stored(n) => {
                let key = (std::ptr::from_ref(n), std::ptr::from_ref(stroke));
                *self.strokes.borrow_mut().entry(key).or_insert_with(|| drawn(n))
            }
            BrushPath::Temporary(n) => drawn(n),
            BrushPath::Changed => true,
        }
    }
}

/// Whether the layers show placed document `p` of `doc`, which is placed in `depth` files, with the art
/// of its file. A file that cannot be read is drawn as its saved preview, a picture, or not at all.
fn draws_file(doc: &Document, p: &PlacedDocument, depth: usize) -> bool {
    let art = doc.images.get(&p.key).and_then(|blob| exact_placed_art(p, blob, depth));
    matches!(art, Some(ExactPlacedArt::Document { saved_preview: false, .. }))
}

/// What blends inside `n` with what is below `n`. `over` tells whether an object paints over a layer
/// already written.
fn inner(n: &Node, by: Blending, over: &dyn Fn(&Node) -> bool) -> Inner {
    if n.isolate {
        return Inner::default();
    }
    if parts(n).is_none() {
        return if blends_through(n, by) { Inner { count: 1, over: over(n), lost: true } } else { Inner::default() };
    }
    let found = members(n, by, over);
    let blends = found.count > 0;
    Inner { count: found.count + usize::from(blends), lost: found.lost || blends && n.blend != BlendMode::Normal, ..found }
}

/// What blends among the members of `n` ([`parts`]), whether or not `n` lets it reach what is below
/// `n`.
fn members(n: &Node, by: Blending, over: &dyn Fn(&Node) -> bool) -> Inner {
    let mut found = Inner::default();
    let by = by.in_group(n);
    for c in parts(n).unwrap_or_default().iter().filter(|c| drawn(c)) {
        let own = c.blend != BlendMode::Normal;
        let inside = inner(c, by, over);
        found.count += inside.count + usize::from(own);
        found.over = found.over || inside.over || own && over(c);
        found.lost |= inside.lost;
    }
    found
}

/// Does layer `n`, or a sublayer that can be written as a group, hold point type that can be a type
/// layer? Not when art in it blends in a way that a PSD layer of its own can't ([`Inner::lost`]):
/// split from the art around it, it would no longer blend with it. Hidden type counts only when
/// `hidden` (Include Hidden Layers) writes it.
fn holds_type(n: &Node, by: Blending, hidden: bool) -> bool {
    let Some(children) = n.children().filter(|_| splits(n)) else { return false };
    let inside = by.in_group(n);
    children.iter().any(|c| type_layer(c, inside, hidden)) && !members(n, by, &|_| false).lost
}

/// Is child `c` written as a type layer, or as a group holding one ([`holds_type`])? A hidden child
/// is written only when `hidden`.
fn type_layer(c: &Node, by: Blending, hidden: bool) -> bool {
    (c.visible || hidden) && (psd_type::editable(c).is_some() || holds_type(c, by, hidden))
}

/// Does own fill or stroke `i` of layer or group `n` have a shape to paint? Its Pathfinder and
/// geometry effects are applied first, as [`effects::evaluate_container`] applies them, and the
/// shapes are the ones it paints ([`effects::member_shapes`]): images, symbol instances and guides
/// give none, and a clipping path gives its outline. Raster effects, color adjustments, Crop Marks
/// and Vector Halftone work on what the fills and strokes have painted, and add no shape. A 3D
/// effect builds its own. A fill that Don't Fill Open Paths limits to closed subpaths
/// ([`fills_only_closed`]) needs one in the art it paints ([`paints_closed_shape`]).
fn has_shape(doc: &Document, n: &Node, i: &AppearanceItem) -> bool {
    if effects::has_solid(n) || effects::has_revolve(n) {
        return true;
    }
    if fills_only_closed(i) {
        return paints_closed_shape(doc, n, i);
    }
    let reshaped = effects::has_pathfinder(n) || effects::has_geometry(&n.appearance.effects);
    let art = reshaped.then(|| effects::evaluate_container(Some(doc), n)).flatten();
    effects::member_shapes(Some(doc), art.as_ref().unwrap_or(n)).iter().any(|(path, _)| !path.is_empty())
}

/// Does fill `i` of layer or group `n`, limited to closed subpaths, paint one? The evaluation of `n`
/// tells which subpaths count: a member that a Pathfinder effect of its own closes does, and an open one
/// that a geometry effect closes afterward does not. When a generation limit refuses the evaluation,
/// each closed member counts.
fn paints_closed_shape(doc: &Document, n: &Node, i: &AppearanceItem) -> bool {
    // Art whose subpaths are settled no longer has the limit on its fill.
    let paints = |c: &Node| c.appearance.items.iter().any(|i| !fills_nothing(c, i)) && c.geometric_bounds().is_some();
    painted_art_has(doc, n, i, &paints)
        .unwrap_or_else(|| effects::member_shapes(Some(doc), n).iter().any(|(path, _)| path.subpaths.iter().any(|sp| sp.closed)))
}

/// Does `holds` hold for an object of the art that `i`, one of the fills and strokes of layer or group `n`,
/// paints? The others are hidden, as an effect can take the width of a stroke of `n` that is not `i`. `None`
/// when a generation limit refuses that art.
fn painted_art_has(doc: &Document, n: &Node, i: &AppearanceItem, holds: &dyn Fn(&Node) -> bool) -> Option<bool> {
    let mut own = n.clone();
    for (item, from) in own.appearance.items.iter_mut().zip(&n.appearance.items) {
        if !std::ptr::eq(from, i) {
            match item {
                AppearanceItem::Fill(fill) => fill.visible = false,
                AppearanceItem::Stroke(stroke) => stroke.visible = false,
            }
        }
    }
    let art = effects::evaluate_container(Some(doc), &own)?;
    let mut found = false;
    effects::each_own_paint_art_in(Some(doc), &own, &art, &mut |_, painted| painted.walk(&mut |c| found = found || holds(c)));
    Some(found)
}

/// Does the brush art of a stroke that layer or group `n` paints its members with blend with what is below `n`?
/// The strokes are looked at in the art that `n` paints with them: a translucent one over several shapes is a
/// translucent group of opaque strokes there, whose brush art still blends. That art is made only for a brush
/// that has blending tiles. Every tile counts for a 3D effect, which builds shapes of its own, and when a
/// generation limit refuses the art.
fn own_brush_blends(n: &Node, by: Blending) -> bool {
    let Some(brushes) = by.brushes else { return false };
    n.appearance.items.iter().any(|i| {
        let AppearanceItem::Stroke(s) = i else { return false };
        let draws = s.blend == BlendMode::Normal && s.opacity > 0.0 && effects::paints(i);
        if !draws || !brushes.stroke_blends(s, by, BrushPath::Changed) {
            return false;
        }
        if effects::has_solid(n) || effects::has_revolve(n) {
            return true;
        }
        let blends = |c: &Node| brush_blends(&c.appearance, by, BrushPath::Temporary(c));
        painted_art_has(by.doc, n, i, &blends).unwrap_or(true)
    })
}

/// Does fill or stroke `i` of `n` paint in a blend mode, given a shape? One with no paint or at no
/// opacity doesn't. A stroke of no weight does when an effect of its own paints for it (Rasterize's
/// white background).
fn item_blends(n: &Node, i: &AppearanceItem) -> bool {
    let adds_paint = |e: &Effect| e.visible && !effects::is_geometry_only(&e.id);
    i.blend() != BlendMode::Normal && i.opacity() > 0.0 && (effects::paints(i) || effects::draws_effects(n, i) && i.effects().iter().any(adds_paint))
}

/// Does art inside `n` blend with what is below `n` when `n` doesn't isolate it? Only what the
/// renderer paints counts:
/// - The fills and strokes of paths, compound paths and type paint them, and those of a type path
///   paint the path.
/// - Those of a layer or group paint the shapes in it ([`has_shape`], and [`own_brush_blends`] for the
///   brushes of its strokes).
/// - Those of an image paint only with an effect that gives them a shape.
/// - Those of a symbol instance only stain its art, and other live objects don't draw theirs.
///
/// An instance blends when its symbol does, or when it gives an object of its art a blend mode or
/// paints a fill or stroke that has one. One that takes its symbol's blend modes away still counts.
/// Type blends when the symbol of an inline graphic that it draws does ([`inline_blends`]). A placed
/// document blends when the art of its file does, and a painted stroke with a brush when the brush's
/// art does.
fn blends_through(n: &Node, by: Blending) -> bool {
    let items = || n.appearance.items.iter().filter(|i| item_blends(n, i));
    let inside = |c: &Node, by| c.blend != BlendMode::Normal || !c.isolate && blends_through(c, by);
    match &n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => items().next().is_some() || brush_blends(&n.appearance, by, BrushPath::Stored(n)),
        NodeKind::Text(t) => {
            let type_path = |path: Node| {
                let owner = if n.appearance.effects.is_empty() { &path } else { n };
                path.appearance.items.iter().any(|i| item_blends(&path, i)) || brush_blends(&path.appearance, by, BrushPath::Temporary(owner))
            };
            items().next().is_some()
                || brush_blends(&n.appearance, by, BrushPath::Stored(n))
                || n.type_path_shape().is_some_and(type_path)
                || inline_blends(t, by)
        }
        NodeKind::PlacedDocument(_) => by.boxes.shown_art_blends(n),
        NodeKind::Image(_) => items().any(|i| effects::gives_image_shape(i.effects())),
        NodeKind::SymbolInstance { symbol, .. } => by.symbols.contains(symbol) || by.boxes.overrides_blend(n, symbol),
        NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } => {
            // A Shaper group doesn't draw its first member, and a compound shape draws its members
            // as one area in its own fills and strokes, unless they are too many to combine.
            let mut members = children.iter().skip(usize::from(n.extras().shaper.is_some())).filter(|c| drawn(c));
            let outlined = |c: &Node| effects::outline_object(Some(by.doc), c);
            let (outer, by) = (by, by.in_group(n));
            members.any(|c| inside(c, by)) && effects::compound_shape_area(Some(by.doc), n, Some(&outlined)).is_none()
                || items().any(|i| effects::draws(i) && has_shape(by.doc, n, i))
                || own_brush_blends(n, outer)
        }
        // Their art is made from these: a blend's steps from two of them, whatever each one paints.
        _ => {
            let by = Blending { changed_paths: true, ..by };
            n.children().is_some_and(|children| children.iter().any(|c| c.visible && inside(c, by)))
        }
    }
}

/// The painted brush stroke whose art can reach the backdrop. Translucent strokes and strokes with
/// a blend mode draw their brush art in an isolated group.
fn backdrop_brush(item: &AppearanceItem) -> Option<&StrokeLayer> {
    match item {
        AppearanceItem::Stroke(s) if s.brush.is_some() && s.opacity >= 1.0 && s.blend == BlendMode::Normal && effects::paints(item) => Some(s),
        _ => None,
    }
}

/// Whether the painted strokes of `look` draw any blending brush tiles. When the path can change,
/// every tile counts ([`vectorcraft_brush::Brush::drawn_art`]).
fn brush_blends(look: &Appearance, by: Blending, path: BrushPath<'_>) -> bool {
    let path = if by.changed_paths { BrushPath::Changed } else { path };
    by.brushes.is_some_and(|brushes| look.items.iter().filter_map(backdrop_brush).any(|s| brushes.stroke_blends(s, by, path)))
}

/// Does an inline graphic of type `t` blend? Only the ones the layout places are drawn: one past
/// the end of the frame or path isn't. Type is laid out only when the symbol of one of them blends.
fn inline_blends(t: &TextObject, by: Blending) -> bool {
    let blends = |r: &TextRun| r.inline.as_ref().is_some_and(|art| by.symbols.contains(&art.symbol));
    if !t.runs.iter().any(blends) {
        return false;
    }
    // Shrink Text and Dynamic Text fit the type in document points, so a scaled instance of the
    // symbol that holds it can place graphics that the symbol's own art doesn't.
    let refits = t.area.fit.min_scale().is_some() || t.dynamic_text;
    if by.in_symbol && refits {
        return true;
    }
    let mut placed = by.placed.borrow_mut();
    let runs = placed.entry(std::ptr::from_ref(t)).or_insert_with(|| {
        let t = by.doc.inline_resolved(t);
        vectorcraft_text::laid_out(&t).inlines.iter().map(|g| g.run).collect()
    });
    runs.iter().any(|run| t.runs.get(*run).is_some_and(blends))
}

/// The symbols of `doc` whose art blends with what is below an instance of them, directly or
/// through the symbols in it.
fn blending_symbols(doc: &Document, boxes: &SymbolBoxes, brushes: &BrushBlends) -> HashSet<String> {
    let mut found = HashSet::new();
    let placed = RefCell::default();
    // Until a round finds no more: symbols nest, and a damaged file may nest them in a circle.
    loop {
        // Whether a brush's tiles blend depends on the symbols found so far.
        brushes.tiles.borrow_mut().clear();
        let by = Blending { doc, symbols: &found, boxes, brushes: Some(brushes), placed: &placed, in_symbol: true, changed_paths: true };
        let blends = |art: &Node| art.blend != BlendMode::Normal || !art.isolate && blends_through(art, by);
        let more: Vec<String> = doc.symbols.iter().filter(|s| !found.contains(&s.name) && blends(&s.art)).map(|s| s.name.clone()).collect();
        if more.is_empty() {
            return found;
        }
        found.extend(more);
    }
}

/// Does anything in `n` carry effects of its own that may paint outside the art's bounds?
fn reaches_beyond(n: &Node) -> bool {
    fx::has_object_fx(n) || n.children().is_some_and(|c| c.iter().any(|c| reaches_beyond(c)))
}
