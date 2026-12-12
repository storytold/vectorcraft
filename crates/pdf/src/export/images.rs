use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Weak;

use super::exporter::{UNCONVERTED, UNDECODED, UNWRITABLE_IMAGE, q, writable, xf};
use super::{Arc, BlendMode, Color, Exporter, Image, Node, NodeKind, Paint, Rect, Size, Surface, cmyk, krilla};
use krilla::color::device_n::{Colorant, DeviceNSpace, Process};
use krilla::image::{BitsPerComponent, CustomImage, ImageColorspace};
use vectorcraft_doc::separated::{InkPlate, Separated};
use vectorcraft_doc::{ImageBlob, ImageObject, MAX_RASTER_ALLOC, cancel};

use crate::images::SourceProfiles;

/// The byte count of a repeated color channel, within [`vectorcraft_doc::MAX_RASTER_ALLOC`].
fn tinted_color_len(samples: usize, pixels: usize) -> Option<usize> {
    let bytes = samples.checked_mul(pixels)?;
    (u64::try_from(bytes).ok()? <= MAX_RASTER_ALLOC).then_some(bytes)
}

#[derive(Clone)]
enum Samples {
    Owned(Arc<Vec<u8>>),
    Plate(Arc<Separated>, usize),
}

impl Samples {
    fn bytes(&self) -> &[u8] {
        match self {
            Self::Owned(data) => data,
            Self::Plate(planes, index) => &planes.plates[*index].data,
        }
    }
}

impl Hash for Samples {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.bytes().hash(state);
    }
}

/// Eight-bit image samples, with an optional common alpha channel.
#[derive(Clone, Hash)]
struct Tinted {
    color: Samples,
    alpha: Option<Arc<Vec<u8>>>,
    width: u32,
    height: u32,
    space: ImageColorspace,
    device_n: Option<DeviceNSpace>,
}

impl CustomImage for Tinted {
    fn color_channel(&self) -> &[u8] {
        self.color.bytes()
    }

    fn alpha_channel(&self) -> Option<&[u8]> {
        self.alpha.as_deref().map(Vec::as_slice)
    }

    fn bits_per_component(&self) -> BitsPerComponent {
        BitsPerComponent::Eight
    }

    fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    fn icc_profile(&self) -> Option<&[u8]> {
        None
    }

    fn color_space(&self) -> ImageColorspace {
        self.space
    }

    fn device_n_space(&self) -> Option<DeviceNSpace> {
        self.device_n.clone()
    }
}

const MAX_SEPARATED_VARIANTS: usize = 4096;
const SEPARATED_LIMIT: &str = "named image plates exceeded the PDF raster preparation limit; their composite was exported instead";

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct SeparatedKey {
    source: usize,
    grid: (u32, u32),
    interpolate: bool,
    normal: bool,
}

type SeparatedEntry = (Weak<Vec<u8>>, Option<Arc<PreparedSeparated>>);
type DecodedEntry = (Weak<Vec<u8>>, Weak<Separated>);

/// One export's fixed document, color output, intent and compression policy. Bound successful
/// and rejected variants together, retaining prepared handles for the entire export. Unseen
/// variants fall back once the cache fills. Weak identities prevent address reuse without
/// keeping temporary encoded pixels alive.
#[derive(Default)]
pub(super) struct SeparatedCache {
    entries: HashMap<SeparatedKey, SeparatedEntry>,
    decoded: HashMap<usize, DecodedEntry>,
    sample_bytes: u64,
}

/// Drop uncharged decoder samples on every return, including preparation failures.
struct ExportPlateCache {
    charged: bool,
}

impl Drop for ExportPlateCache {
    fn drop(&mut self) {
        if !self.charged {
            vectorcraft_doc::separated::release_cached_plates_except(None);
        }
    }
}

pub(super) struct PreparedSeparated {
    base: Image,
    spots: Vec<Image>,
}

#[derive(Clone)]
pub(super) enum RasterDraw {
    Composite(Option<Image>),
    Separated(Arc<PreparedSeparated>),
}

pub(super) struct PieceImage {
    pub(super) node: vectorcraft_doc::NodeId,
    pub(super) source: Arc<Vec<u8>>,
    pub(super) draw: RasterDraw,
}

/// Resolve a color mask's key to its generated pixels even when the original image owns pixels
/// inline. The shown placement otherwise copies those original pixels along with the transform.
pub(super) fn shown_raster<'a>(doc: &vectorcraft_doc::Document, n: &Node, im: &'a ImageObject) -> std::borrow::Cow<'a, ImageObject> {
    let mut shown = doc.shown_image(n, im);
    if shown.key != im.key && shown.pixels.is_some() {
        shown.to_mut().pixels = None;
    }
    shown
}

impl Exporter<'_> {
    /// A weak owner reserves the allocation address for every inline cache key in this export.
    fn inline_identity(&mut self, blob: &ImageBlob) -> usize {
        let identity = Arc::as_ptr(&blob.bytes) as usize;
        self.inline_images.entry(identity).or_insert_with(|| Arc::downgrade(&blob.bytes));
        identity
    }

    /// Image `im` colorized with `paint` ([`vectorcraft_doc::NodeExtras::colorize`]): every pixel
    /// in the paint's color, with the image's coverage ([`vectorcraft_doc::ImageBlob::coverage`])
    /// as its soft mask, so white pixels are transparent. A spot color is written as its tint of
    /// that ink (a DeviceN space of the one ink, which lists its Separation space), Registration in
    /// every process ink and every spot ink of the document, other colors in gray, RGB or CMYK as
    /// the Output settings write them. The coverage is resampled as the Compression settings ask
    /// ([`crate::images::coverage_sized`]). `None` when the paint isn't a solid color, the image is
    /// missing or left out, its pixels can't be decoded, or its color channel exceeds
    /// [`vectorcraft_doc::MAX_RASTER_ALLOC`]; cached by key and paint (and size when images are
    /// resampled), image rejections too.
    /// With `interpolate` (and the export's own setting), viewers may smooth it, unless every
    /// pixel is covered or not ([`crate::images::bilevel_coverage`]). With `overprint`
    /// a gray or CMYK color is written as a DeviceN space of the process inks it holds, so the plates it
    /// leaves at zero keep the inks below: the nonzero overprint mode does not apply to an image's
    /// samples (ISO 32000-1 §8.6.7).
    pub(super) fn colorized_image(&mut self, im: &vectorcraft_doc::ImageObject, paint: &Paint, interpolate: bool, overprint: bool) -> Option<Image> {
        let Paint::Solid { color, swatch, tint } = paint else { return None };
        let size = self.image_size(im);
        let interpolate = interpolate && self.interpolate;
        let mut cache = format!("{}\u{0}{paint:?}", im.key);
        if overprint {
            cache.push_str("\u{0}overprint");
        }
        if self.downsampled() {
            cache.push_str(&format!("\u{0}{:.3}x{:.3}", size.0, size.1));
        }
        if !interpolate && self.interpolate {
            cache.push_str("\u{0}pixelated");
        }
        if let Some(i) = self.images.get(&cache) {
            return i.clone();
        }
        let doc = self.doc;
        let Some((width, height, alpha)) = doc
            .image_blob(im)
            .filter(|_| !self.left_out.contains(&im.key))
            .and_then(|b| b.coverage())
            .and_then(|(w, h, cover)| crate::images::coverage_sized(w, h, cover, size, self.compression))
        else {
            self.images.insert(cache, None);
            return None;
        };
        // A mask that only covers or doesn't, a 1-bit image mask as both importers open one, is
        // never smoothed: a RIP that smooths it greys its edges, so where the same mask is drawn
        // over itself in another ink the ink below shows at the edges. krilla has no 1-bit soft
        // mask or /ImageMask, so it stays an 8-bit mask that isn't smoothed.
        let interpolate = interpolate && !crate::images::bilevel_coverage(&alpha);
        let n = alpha.len();
        let registration = swatch.as_deref() == Some(vectorcraft_color::swatch::REGISTRATION);
        let inks: Vec<(String, [f32; 4])> = if registration {
            let spots: Vec<String> = doc.swatches_iter().filter(|w| w.spot).map(|w| w.name.clone()).collect();
            spots.iter().filter_map(|name| self.spot_ink(name)).collect()
        } else {
            swatch.as_deref().and_then(|name| self.spot_ink(name)).into_iter().collect()
        };
        let spot_colorants =
            inks.into_iter().map(|(name, full)| Colorant::Spot { name, alternate: cmyk::Color::new_f32(full[0], full[1], full[2], full[3]) });
        let device_n = if registration {
            DeviceNSpace::new(Process::ALL.into_iter().map(Colorant::Process).chain(spot_colorants))
        } else {
            DeviceNSpace::new(spot_colorants)
        };
        let (samples, space, device_n) = match &device_n {
            Some(d) if registration => (vec![q(*tint); d.colorants().len()], ImageColorspace::DeviceN, Some(d.clone())),
            Some(d) => (vec![q(*tint)], ImageColorspace::DeviceN, Some(d.clone())),
            None if registration => (vec![q(*tint); 4], ImageColorspace::Cmyk, None),
            None => match self.page_color(color) {
                // An overprinting gray: black ink only.
                Color::Gray { k } if overprint && k > 0.0 => {
                    (vec![q(k)], ImageColorspace::DeviceN, DeviceNSpace::new([Colorant::Process(Process::Black)]))
                }
                Color::Gray { k } => (vec![q(1.0 - k)], ImageColorspace::Luma, None),
                // An overprinting CMYK color: the process inks it puts down.
                Color::Cmyk { c, m, y, k } if overprint && [c, m, y, k].iter().any(|v| *v > 0.0) => {
                    let inks: Vec<(Process, f32)> = Process::ALL.into_iter().zip([c, m, y, k]).filter(|(_, v)| *v > 0.0).collect();
                    let space = DeviceNSpace::new(inks.iter().map(|(p, _)| Colorant::Process(*p)));
                    (inks.iter().map(|(_, v)| q(*v)).collect(), ImageColorspace::DeviceN, space)
                }
                Color::Cmyk { c, m, y, k } => ([c, m, y, k].map(q).to_vec(), ImageColorspace::Cmyk, None),
                other => (other.to_rgb().map(q).to_vec(), ImageColorspace::Rgb, None),
            },
        };
        if tinted_color_len(samples.len(), n).is_none() {
            self.images.insert(cache, None);
            return None;
        }
        let color = Samples::Owned(Arc::new(samples.repeat(n)));
        let img = Image::from_custom(Tinted { color, alpha: Some(Arc::new(alpha)), width, height, space, device_n }, interpolate).ok();
        self.images.insert(cache, img.clone());
        img
    }

    /// Prepare the shown raster before deciding whether its opacity mask can use the grid fast
    /// path. Reuse the same resources (or rejection) for every placement on this output grid.
    pub(super) fn prepare_separated(&mut self, im: &ImageObject, blend: BlendMode, pixelated: bool) -> Option<Arc<PreparedSeparated>> {
        // A luminosity mask needs the composite brightness, not the named plates.
        if !self.overprint || self.image_left_out.is_some() || self.left_out.contains(&im.key) {
            return None;
        }
        let doc = self.doc;
        let blob = doc.image_blob(im)?;
        if !matches!(blob.bytes.get(..4)?, b"II*\0" | b"MM\0*" | b"II+\0" | b"MM\0+") {
            return None;
        }
        let dims = blob.header_size()?;
        let to = crate::images::separated_grid(self.compression, dims, self.image_size(im));
        let interpolate = self.interpolate && !pixelated;
        let normal = blend == BlendMode::Normal && !self.composite_warp;
        let key = SeparatedKey { source: Arc::as_ptr(&blob.bytes) as usize, grid: to, interpolate, normal };
        if let Some((_, found)) = self.separated_images.entries.get(&key) {
            return found.clone();
        }
        if !blob.is_separated() || cancel::check().is_err() {
            return None;
        }
        if self.separated_images.entries.len() >= MAX_SEPARATED_VARIANTS {
            self.warn(SEPARATED_LIMIT);
            return None;
        }
        let found = match self.build_separated(blob, dims, to, interpolate, normal) {
            Ok(image) => Some(Arc::new(image)),
            Err(warning) => {
                if cancel::check().is_err() {
                    return None;
                }
                self.warn(warning);
                None
            }
        };
        self.separated_images.entries.insert(key, (Arc::downgrade(&blob.bytes), found.clone()));
        found
    }

    /// Distorted images apply the original node's blend and mask around the expanded mesh.
    /// Prepare for the same size every piece uses, before choosing that outer mask's route.
    pub(super) fn prepare_distorted_separated(&mut self, n: &Node, im: &ImageObject, expanded: &Node) -> Option<Arc<PreparedSeparated>> {
        let pieces = expanded.children().and_then(|c| c.first()).map_or(&[][..], |art| vectorcraft_doc::image_quad::distorted_pieces(art));
        let first = pieces.first()?.warp_piece_image()?;
        let NodeKind::Image(first_im) = &first.kind else { return None };
        let doc = self.doc;
        let shown = shown_raster(doc, first, first_im);
        if !Arc::ptr_eq(&doc.image_blob(&shown)?.bytes, &doc.image_blob(im)?.bytes) {
            return None;
        }
        let shared = self.warp_image_size(pieces);
        if self.downsampled() && shared.is_none() {
            return None;
        }
        let outer = std::mem::replace(&mut self.warp_size, shared);
        let prepared = self.prepare_separated(&shown, n.blend, n.extras().pixelated);
        self.warp_size = outer;
        prepared
    }

    fn build_separated(
        &mut self,
        blob: &ImageBlob,
        dims: (u32, u32),
        to: (u32, u32),
        interpolate: bool,
        normal: bool,
    ) -> Result<PreparedSeparated, &'static str> {
        const WRITE_FAILED: &str = "named image plates could not be written; their composite was exported instead";
        // A process-space conversion of the assembled raster is not the same as converting its
        // process base before adding spots. Keep the established composite path, explicitly.
        if !self.out.blends_cmyk(self.doc.color_mode == vectorcraft_doc::ColorMode::Cmyk) || self.out.cmyk_pixels().is_some() {
            return Err("named image plates were converted to the composite because this Output destination cannot retain their ink amounts");
        }
        if !normal {
            return Err("named image plates were converted to the composite because the image blend mode is not Normal");
        }
        // Inspect every marked plane without decoding, including only process planes present.
        let room = MAX_RASTER_ALLOC.saturating_sub(self.separated_images.sample_bytes);
        let pixels = u64::from(dims.0) * u64::from(dims.1);
        let key = Arc::as_ptr(&blob.bytes) as usize;
        let shared = self.separated_images.decoded.get(&key).and_then(|(_, planes)| planes.upgrade()).or_else(|| blob.separated_cached());
        let decoded_bytes = shared.as_ref().map_or(0, |planes| {
            let identity = Arc::downgrade(planes);
            if self.separated_images.decoded.values().any(|(_, known)| Weak::ptr_eq(known, &identity)) {
                pixels * planes.plates.len() as u64
            } else {
                0
            }
        });
        let (process_count, most_spots) =
            blob.separated_plate_counts().ok_or("named image plates could not be read; their composite was exported instead")?;
        let most_planes = match &shared {
            Some(planes) => planes.plates.len() as u64,
            None => (process_count + most_spots) as u64,
        };
        let (_, peak) =
            crate::images::separated_alloc(dims, to, most_planes, (most_spots as u64).min(most_planes), self.compression).ok_or(SEPARATED_LIMIT)?;
        // The four-byte process base in this bound is larger than the native decoder's one-plane
        // Gray8 sample transient. Release LAST's prior reference even when reusing shared planes.
        // A source profile can need two copies while reading or embedding it.
        let icc_scratch = if self.out.source_profiles() == SourceProfiles::Keep { 2 * crate::images::MAX_ICC as u64 } else { 0 };
        if peak.checked_sub(decoded_bytes).and_then(|b| b.checked_add(icc_scratch)).is_none_or(|b| b > room) {
            return Err(SEPARATED_LIMIT);
        }
        cancel::check().map_err(|_| WRITE_FAILED)?;
        let mut decoder_cache = ExportPlateCache { charged: decoded_bytes > 0 };
        vectorcraft_doc::separated::release_cached_plates_except(shared.as_ref());
        let planes = match shared {
            Some(planes) => planes,
            None => cancel::quiet(|| blob.separated_cancellable())
                .map_err(|_| WRITE_FAILED)?
                .ok_or("named image plates could not be read; their composite was exported instead")?,
        };
        cancel::check().map_err(|_| WRITE_FAILED)?;
        let mut spots = Vec::new();
        let mut mixed = Vec::new();
        let mut converted_spot = false;
        for (index, plate) in planes.plates.iter().enumerate() {
            if plate.spot()
                && let Some((name, [c, m, y, k])) = self.spot_ink(&plate.name)
            {
                let space = DeviceNSpace::new([Colorant::Spot { name, alternate: cmyk::Color::new_f32(c, m, y, k) }]).ok_or(WRITE_FAILED)?;
                spots.push((index, space));
            } else {
                let equivalents = if plate.spot() {
                    converted_spot = true;
                    self.doc
                        .swatch(&plate.name)
                        .and_then(|w| w.paint.color())
                        .map_or(plate.cmyk, |c| self.out.cmyk(&c, self.intent).map(|v| v.clamp(0.0, 1.0)))
                } else {
                    plate.cmyk
                };
                mixed.push((plate, equivalents));
            }
        }
        let icc = self.out.cmyk_image_icc(blob);
        let (bytes, peak) =
            crate::images::separated_alloc(dims, to, planes.plates.len() as u64, spots.len() as u64, self.compression).ok_or(SEPARATED_LIMIT)?;
        let peak = peak.checked_sub(decoded_bytes).ok_or(SEPARATED_LIMIT)?;
        let bytes = if dims == to && !spots.is_empty() { bytes.checked_sub(decoded_bytes).ok_or(SEPARATED_LIMIT)? } else { bytes };
        let icc_bytes = icc.as_ref().map_or(0, |data| data.len() as u64);
        if self.separated_images.sample_bytes.checked_add(peak).and_then(|b| b.checked_add(icc_bytes * 2)).is_none_or(|b| b > MAX_RASTER_ALLOC) {
            return Err(SEPARATED_LIMIT);
        }
        let process = separated_base(dims, &mixed).ok_or(WRITE_FAILED)?;
        let process = crate::images::separated_process(process, self.compression, to).ok_or(WRITE_FAILED)?;
        cancel::check().map_err(|_| WRITE_FAILED)?;
        let base = crate::images::lossless(process, None, ImageColorspace::Cmyk, to.0, to.1, interpolate, icc.as_deref()).ok_or(WRITE_FAILED)?;
        let mut named = Vec::with_capacity(spots.len());
        for (index, space) in spots {
            cancel::check().map_err(|_| WRITE_FAILED)?;
            let color = if dims == to {
                Samples::Plate(planes.clone(), index)
            } else {
                let data = crate::images::separated_plane(&planes.plates[index].data, dims, self.compression, to).ok_or(WRITE_FAILED)?;
                Samples::Owned(Arc::new(data))
            };
            let pixels = Tinted { color, alpha: None, width: to.0, height: to.1, space: ImageColorspace::DeviceN, device_n: Some(space) };
            named.push(Image::from_custom(pixels, interpolate).map_err(|_| WRITE_FAILED)?);
        }
        cancel::check().map_err(|_| WRITE_FAILED)?;
        if converted_spot {
            self.warn("named image plates without a matching spot swatch were converted to their process equivalents");
        }
        if let Some(note) = crate::images::separated_compression_note(self.compression) {
            self.warn(note);
        }
        if dims == to && !named.is_empty() {
            self.separated_images.decoded.insert(key, (Arc::downgrade(&blob.bytes), Arc::downgrade(&planes)));
        }
        self.separated_images.sample_bytes += bytes + icc_bytes;
        decoder_cache.charged |= dims == to && !named.is_empty();
        Ok(PreparedSeparated { base, spots: named })
    }

    /// Draw the opaque process base and overprint each named plane inside the node's one mask.
    pub(super) fn draw_raster(&mut self, s: &mut Surface, im: &ImageObject, draw: RasterDraw, pixelated: bool) {
        let prepared = match draw {
            RasterDraw::Separated(prepared) => prepared,
            RasterDraw::Composite(img) => {
                self.image(s, im, img, pixelated);
                return;
            }
        };
        self.image(s, im, Some(prepared.base.clone()), pixelated);
        for ink in &prepared.spots {
            self.overprinted = true;
            crate::forms::form(s, crate::forms::Mark::Overprint, |s| self.image(s, im, Some(ink.clone()), pixelated));
        }
    }

    /// Image `im` placed `size` points wide and high, resampled and compressed as the Compression
    /// settings say ([`crate::images::recode`], [`crate::images::recode_cmyk`] for CMYK images);
    /// cached by key (and size when images are resampled). With `interpolate` (and the export's
    /// own setting), viewers may smooth it. `None`, with [`UNDECODED`] among the warnings, for an
    /// image that is missing, can't be decoded or is in [`Self::left_out`]; `None`, with
    /// [`UNCONVERTED`], for one whose colors the Output settings convert but that can only be
    /// written in its own ([`crate::images::Recoded::unconverted`]).
    fn load_image(&mut self, im: &vectorcraft_doc::ImageObject, size: (f64, f64), interpolate: bool) -> Option<Image> {
        let key = im.key.as_str();
        let c = self.compression;
        let interpolate = interpolate && self.interpolate;
        let mut cache = if self.downsampled() { format!("{key}\u{0}{:.3}x{:.3}", size.0, size.1) } else { key.to_string() };
        if let Some(blob) = &im.pixels {
            let identity = self.inline_identity(blob);
            cache.push_str(&format!("\u{0}inline:{identity}"));
        }
        if !interpolate && self.interpolate {
            cache.push_str("\u{0}pixelated");
        }
        if let Some(i) = self.images.get(&cache) {
            return i.clone();
        }
        let doc = self.doc;
        let out = self.out.clone();
        let profiles = out.source_profiles();
        let then = out.converts_tagged_pixels().then_some(&*out);
        let grey = out.converts_grey_images();
        let to_srgb = out.image_srgb_intent().map(|intent| crate::images::ToSrgb { intent, sixteen_bit: self.sixteen_bit, then, grey });
        let mut unconverted = false;
        let img = doc.image_blob(im).filter(|_| !self.left_out.contains(key)).and_then(|blob| {
            let cmyk_image = blob.is_cmyk();
            // RGB images of a CMYK document go to CMYK only with a CMYK destination; grey ones stay
            // grey ([`crate::images::recode`]).
            let rgb_in_cmyk =
                !cmyk_image && self.convert && doc.color_mode == vectorcraft_doc::ColorMode::Cmyk && !crate::images::is_grey(&blob.bytes);
            let to_cmyk = matches!(out.pixels(), Some(crate::output::Pixels::Cmyk(_)));
            let r = if cmyk_image {
                let icc = out.cmyk_image_icc(blob);
                crate::images::recode_cmyk(blob, size, c, interpolate, out.cmyk_pixels(), None, out.cmyk_tag(icc.as_deref()))
            } else {
                crate::images::recode(&blob.bytes, size, c, interpolate, out.pixels(), profiles, to_srgb)
            };
            if r.unconverted {
                // The source image would be written in its own colors: it is left out, with a
                // warning that names the conversion when it could have been written.
                unconverted = embed(blob, interpolate, self.sixteen_bit, profiles).is_some();
                return None;
            }
            // An RGB image of a CMYK document is counted once it is written: converted when the
            // recoded image goes to CMYK, kept when it is written in RGB, as it is or recoded.
            let converted = to_cmyk && r.image.is_some();
            let img = r.image.or_else(|| embed(blob, interpolate, self.sixteen_bit, profiles));
            if rgb_in_cmyk && img.is_some() {
                let set = if converted { &mut self.rgb_in_cmyk.converted } else { &mut self.rgb_in_cmyk.kept };
                set.insert(key.to_string());
            }
            // An image left out gets the warning below instead.
            for w in [r.warning, r.note].into_iter().flatten().filter(|_| img.is_some()) {
                self.warn(w);
            }
            img
        });
        if unconverted {
            self.warn(UNCONVERTED);
        } else if img.is_none() {
            self.warn(UNDECODED);
        }
        self.images.insert(cache, img.clone());
        img
    }

    /// CMYK image `im` with the alpha of its opacity mask `m`, when the mask is a greyscale image
    /// on the image's own pixel grid (an image's soft mask as it opens): the alpha is written as the
    /// image's soft mask, as an RGBA image's is, rather than as a luminosity soft mask over it,
    /// through which CoreGraphics draws CMYK images on black boxes (#2159). `shown` is `im` as it is
    /// shown ([`vectorcraft_doc::Document::shown_image`]). When a color mask shows other pixels
    /// that are not CMYK (`im`'s own pixels with the hidden colors clear), `im`'s inks are written
    /// with the mask's alpha multiplied by the shown pixels' alpha, so the hidden colors stay
    /// hidden; shown pixels that are CMYK are written themselves. `None` for other images and
    /// masks, and for shown pixels of another size; cached like [`Self::load_image`],
    /// `interpolate` as there.
    pub(super) fn masked_image(
        &mut self,
        im: &vectorcraft_doc::ImageObject,
        shown: &vectorcraft_doc::ImageObject,
        m: &vectorcraft_doc::OpacityMask,
        interpolate: bool,
    ) -> Option<Image> {
        let art = &m.art;
        let NodeKind::Image(mi) = &art.kind else { return None };
        // A color-masked image in the mask's art masks with the pixels it shows.
        let shown_mask = shown_raster(self.doc, art, mi);
        let mi = &*shown_mask;
        let plain =
            art.opacity >= 1.0 && art.blend == BlendMode::Normal && art.extras().mask.is_none() && !art.appearance.effects.iter().any(|e| e.visible);
        if m.invert || !plain || (mi.xf, mi.width, mi.height) != (im.xf, im.width, im.height) {
            return None;
        }
        let size = self.image_size(shown);
        let interpolate = interpolate && self.interpolate;
        let mut cache = format!("{}\u{0}{}\u{0}{}\u{0}{}", im.key, shown.key, mi.key, m.clip);
        for (role, image) in [("original", im), ("shown", shown), ("mask", mi)] {
            if let Some(blob) = &image.pixels {
                let identity = self.inline_identity(blob);
                cache.push_str(&format!("\u{0}{role}:{identity}"));
            }
        }
        if self.downsampled() {
            cache.push_str(&format!("\u{0}{:.3}x{:.3}", size.0, size.1));
        }
        if !interpolate && self.interpolate {
            cache.push_str("\u{0}pixelated");
        }
        if let Some(i) = self.images.get(&cache) {
            return i.clone();
        }
        let doc = self.doc;
        // Pixels a color mask shows that are not CMYK carry the hidden colors as their alpha.
        let shown_blob = doc.image_blob(shown);
        let (source, hidden) = match shown_blob {
            Some(b) if shown.key != im.key && !b.is_cmyk() => (doc.image_blob(im), Some(b)),
            b => (b, None),
        };
        let img = source.filter(|b| b.is_cmyk()).and_then(|blob| {
            let mut alpha = crate::images::mask_alpha(doc.image_blob(mi)?, im.width, im.height, m.clip)?;
            if let Some(hidden) = hidden {
                let shown_alpha = crate::images::image_alpha(hidden, im.width, im.height)?;
                for (a, s) in alpha.iter_mut().zip(shown_alpha) {
                    *a = ((u32::from(*a) * u32::from(s) + 127) / 255) as u8;
                }
            }
            let icc = self.out.cmyk_image_icc(blob);
            let tag = self.out.cmyk_tag(icc.as_deref());
            let r = crate::images::recode_cmyk(blob, size, self.compression, interpolate, self.out.cmyk_pixels(), Some(alpha), tag);
            if let (Some(w), Some(_)) = (r.warning, &r.image) {
                self.warn(w);
            }
            r.image
        });
        self.images.insert(cache, img.clone());
        img
    }

    /// [`Self::masked_image`] of image `im` of node `n`. A distorted image's is resampled for the
    /// size every piece of its mesh shares ([`Self::warp_image_size`]), measured from `expanded`,
    /// since each piece draws this one image.
    pub(super) fn node_masked_image(
        &mut self,
        n: &Node,
        im: &vectorcraft_doc::ImageObject,
        m: &vectorcraft_doc::OpacityMask,
        expanded: Option<&Node>,
    ) -> Option<Image> {
        let interpolate = !n.extras().pixelated;
        // A color-masked image keeps the colors it hides hidden.
        let shown = shown_raster(self.doc, n, im);
        let Some(g) = expanded else {
            return self.masked_image(im, &shown, m, interpolate);
        };
        let pieces = g.children().and_then(|c| c.first()).map_or(&[][..], |art| vectorcraft_doc::image_quad::distorted_pieces(art));
        let shared = self.warp_image_size(pieces).filter(|s| s.matches(self.doc, &shown));
        let outer = shared.map(|w| self.warp_size.replace(w));
        let img = self.masked_image(im, &shown, m, interpolate);
        if let Some(outer) = outer {
            self.warp_size = outer;
        }
        img
    }

    /// Draw image `im`: `img` when given (its pixels already written), else as it is loaded; with
    /// `pixelated` ([`vectorcraft_doc::NodeExtras::pixelated`]) viewers are asked not to smooth it.
    pub(super) fn image(&mut self, s: &mut Surface, im: &vectorcraft_doc::ImageObject, img: Option<Image>, pixelated: bool) {
        // An image placed or sized beyond [`MAX_COORD`] is left out.
        if !writable(s, im.xf, Rect::new(0.0, 0.0, im.width.max(1).into(), im.height.max(1).into())) {
            if self.image_left_out.is_some() {
                self.image_left_out = Some(true);
                self.warn(UNWRITABLE_IMAGE);
            }
            return;
        }
        let Some(img) = img.or_else(|| self.load_image(im, self.image_size(im), !pixelated)) else {
            self.image_left_out = self.image_left_out.map(|_| true);
            return;
        };
        let Some(size) = Size::from_wh(im.width.max(1) as f32, im.height.max(1) as f32) else {
            if self.image_left_out.is_some() {
                self.image_left_out = Some(true);
                self.warn(UNWRITABLE_IMAGE);
            }
            return;
        };
        s.push_transform(&xf(im.xf));
        s.draw_image(img, size);
        s.pop();
    }

    /// Whether the Compression settings resample any kind of image.
    fn downsampled(&self) -> bool {
        let c = self.compression;
        [c.color.downsample, c.gray.downsample, c.mono.downsample].iter().any(|d| *d != crate::Downsample::None)
    }

    /// The size image `im` is resampled for: [`Self::warp_image_size`]'s while the pieces of a
    /// mesh-warped image of the same pixels are written, else the size it is placed at.
    fn image_size(&self, im: &vectorcraft_doc::ImageObject) -> (f64, f64) {
        match &self.warp_size {
            Some(w) if w.matches(self.doc, im) => w.size,
            _ => placed_size(im),
        }
    }

    /// When `children` are the pieces of a mesh-warped image ([`Node::warp_piece_image`]) and the
    /// Compression settings resample images: the image they show, and the widest and highest any
    /// piece places it, which every piece's image is resampled for, so that the pieces paint one
    /// image. `None` for other children, pieces of different images, or a size that isn't finite
    /// and positive.
    pub(super) fn warp_image_size(&self, children: &[Arc<Node>]) -> Option<SharedSize> {
        if !self.downsampled() {
            return None;
        }
        let mut shared: Option<SharedSize> = None;
        for c in children {
            let n = c.warp_piece_image()?;
            let NodeKind::Image(im) = &n.kind else { return None };
            let im = shown_raster(self.doc, n, im);
            let resource = self.doc.image_blob(&im)?;
            let (w, h) = placed_size(&im);
            match &mut shared {
                Some(s) if s.matches(self.doc, &im) => {
                    s.size = (s.size.0.max(w), s.size.1.max(h));
                }
                Some(_) => return None,
                None => shared = Some(SharedSize { source: resource.bytes.clone(), width: im.width, height: im.height, size: (w, h) }),
            }
        }
        shared.filter(|s| s.size.0.is_finite() && s.size.1.is_finite() && s.size.0 > 0.0 && s.size.1 > 0.0)
    }
}

/// The size the image resource (`width` × `height` pixels) is resampled for while the
/// pieces of a mesh-warped image are written ([`Exporter::warp_image_size`]).
pub(super) struct SharedSize {
    source: Arc<Vec<u8>>,
    width: u32,
    height: u32,
    size: (f64, f64),
}

impl SharedSize {
    fn matches(&self, doc: &vectorcraft_doc::Document, im: &ImageObject) -> bool {
        (self.width, self.height) == (im.width, im.height) && doc.image_blob(im).is_some_and(|blob| Arc::ptr_eq(&self.source, &blob.bytes))
    }
}

/// Interleave the process equivalents with the same ink union as `Separated::coverage_as`.
/// Only the final process buffer is allocated, and long plate combinations poll cancellation.
fn separated_base((width, height): (u32, u32), mixed: &[(&InkPlate, [f32; 4])]) -> Option<vectorcraft_doc::cmyk::Inks> {
    let pixels = usize::try_from(u64::from(width) * u64::from(height)).ok()?;
    let len = tinted_color_len(4, pixels)?;
    let mut data = Vec::new();
    data.try_reserve_exact(len).ok()?;
    for start in (0..pixels).step_by(4096) {
        cancel::check().ok()?;
        for i in start..(start + 4096).min(pixels) {
            let mut clear = [1.0f32; 4];
            for (plate, equivalents) in mixed {
                let tint = f32::from(plate.data[i]) / 255.0;
                for (c, e) in clear.iter_mut().zip(equivalents) {
                    *c *= 1.0 - tint * e;
                }
            }
            data.extend_from_slice(&clear.map(|c| ((1.0 - c) * 255.0).round() as u8));
        }
    }
    Some(vectorcraft_doc::cmyk::Inks { width, height, data })
}

/// The size image `im` is placed at: its pixel grid's sides through its transform.
fn placed_size(im: &vectorcraft_doc::ImageObject) -> (f64, f64) {
    let [a, b, c, d, ..] = im.xf.as_coeffs();
    (im.width as f64 * a.hypot(b), im.height as f64 * c.hypot(d))
}

/// Does PNG `bytes` have 16 bits a sample: the bit depth of its IHDR chunk, which follows the
/// signature?
pub(super) fn png_16_bit(bytes: &[u8]) -> bool {
    bytes.get(12..16) == Some(b"IHDR".as_slice()) && bytes.get(24) == Some(&16)
}

/// PNG `bytes` at 8 bits a sample: decoded, and encoded again as gray or RGB, with alpha when the
/// source has it, and with the source's ICC profile. `None` when it can't be decoded.
pub(super) fn png_8_bit(bytes: &[u8]) -> Option<Vec<u8>> {
    use image::{ColorType, DynamicImage, ImageDecoder, ImageEncoder};
    let mut decoder = image::codecs::png::PngDecoder::new(std::io::Cursor::new(bytes)).ok()?;
    let icc = decoder.icc_profile().ok().flatten();
    let img = DynamicImage::from_decoder(decoder).ok()?;
    let img = match img.color() {
        ColorType::L8 | ColorType::L16 => DynamicImage::ImageLuma8(img.into_luma8()),
        ColorType::La8 | ColorType::La16 => DynamicImage::ImageLumaA8(img.into_luma_alpha8()),
        ColorType::Rgb8 | ColorType::Rgb16 => DynamicImage::ImageRgb8(img.into_rgb8()),
        _ => DynamicImage::ImageRgba8(img.into_rgba8()),
    };
    let mut png = vec![];
    let mut encoder = image::codecs::png::PngEncoder::new(&mut png);
    if let Some(icc) = icc {
        encoder.set_icc_profile(icc).ok()?;
    }
    img.write_with_encoder(encoder).ok()?;
    Some(png)
}

/// Image `blob` as it is: PNG, JPEG, GIF and WebP through the PDF writer (JPEG data unchanged),
/// other formats (a TIFF) decoded with their 16-bit samples and, when `profiles` keeps it (not in
/// PDF/X-1a), the ICC profile they carry ([`crate::images::decoded_image`]). When `profiles`
/// doesn't keep it, an image that carries a gray or RGB profile is written without it, and so is
/// one whose gray or RGB profile is malformed ([`crate::images::valid_icc`]): a JPEG with its data
/// unchanged, an image of another format decoded. With [`SourceProfiles::Remove`], an image that
/// carries any profile is written without it, a JPEG without its `ICC_PROFILE` segments (decoded
/// when those can't be taken out). Without `sixteen_bit` (a file before PDF 1.5), a PNG or another
/// image of 16 bits a sample is written at 8 bits ([`png_8_bit`]).
/// Retained DeviceGray and DeviceRGB JPEGs use this profile policy with or without an opacity mask;
/// import preserves their embedded profiles so export can honor Keep, Remove, and Untag alike.
pub(super) fn embed(blob: &vectorcraft_doc::ImageBlob, interpolate: bool, sixteen_bit: bool, profiles: SourceProfiles) -> Option<Image> {
    // The header's size first: the writer's decoders allocate what it declares, and the encoded
    // bytes of an image that is far larger than any the app reads may be a few kilobytes.
    let size = image::ImageReader::new(std::io::Cursor::new(blob.bytes.as_slice())).with_guessed_format().ok()?.into_dimensions();
    if size.is_ok_and(|(w, h)| u64::from(w) * u64::from(h) > crate::images::MAX_EMBED_PIXELS) {
        return None;
    }
    let bytes = blob.bytes.as_ref().clone();
    // The PDF writer keeps a gray or RGB image's ICC profile: unless `profiles` keeps it, or when
    // the profile is malformed, such a JPEG is written without its profile, and an image of another
    // format is decoded and written without it. The color space is read from the header's bytes
    // 16..20 even in a profile cut short, as the PDF writer reads it. With `Remove`, a JPEG's
    // `ICC_PROFILE` segments are taken out also when they don't make up a profile the decoder reads.
    let remove = profiles == SourceProfiles::Remove;
    let jpeg = matches!(blob.mime.as_str(), "image/jpeg" | "image/jpg");
    let unkept = crate::images::source_icc(&bytes).is_some_and(|icc| match icc.get(16..20) {
        _ if remove => true,
        Some(space @ (b"GRAY" | b"RGB ")) => {
            profiles != SourceProfiles::Keep || <[u8; 4]>::try_from(space).is_ok_and(|s| !crate::images::valid_icc(&icc, s))
        }
        _ => false,
    });
    let strip = (remove && jpeg) || unkept;
    let direct = match blob.mime.as_str() {
        "image/jpeg" | "image/jpg" if strip => {
            crate::images::jpeg_data(&bytes, remove).and_then(|data| Image::from_jpeg_with_icc(data.into(), None, interpolate).ok())
        }
        _ if strip => None,
        "image/png" if !sixteen_bit && png_16_bit(&bytes) => png_8_bit(&bytes).and_then(|png| Image::from_png(png.into(), interpolate).ok()),
        "image/png" => Image::from_png(bytes.clone().into(), interpolate).ok(),
        "image/jpeg" | "image/jpg" => Image::from_jpeg(bytes.clone().into(), interpolate).ok(),
        "image/gif" => Image::from_gif(bytes.clone().into(), interpolate).ok(),
        "image/webp" => Image::from_webp(bytes.clone().into(), interpolate).ok(),
        _ => None,
    };
    direct.or_else(|| crate::images::decoded_image(&bytes, interpolate, sixteen_bit, profiles))
}

#[cfg(test)]
mod tests {
    use super::{Arc, Exporter, tinted_color_len};
    use craft_geom::Affine;
    use vectorcraft_color::{BlendMode, Color, Paint, Swatch};
    use vectorcraft_doc::separated::{InkPlate, Separated};
    use vectorcraft_doc::{ColorMode, Document, ImageBlob, ImageObject};

    #[test]
    fn an_image_whose_header_declares_far_more_pixels_than_the_app_reads_is_left_out() {
        // A real 8 × 8 PNG whose IHDR (width, height at 16..24) claims 65535 × 65535, with its CRC fixed.
        let mut png = vec![];
        image::DynamicImage::ImageRgb8(image::RgbImage::new(8, 8)).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        png[16..24].copy_from_slice(&[0, 0, 0xFF, 0xFF, 0, 0, 0xFF, 0xFF]);
        let crc =
            !png[12..29].iter().fold(!0u32, |c, b| (0..8).fold(c ^ u32::from(*b), |c, _| if c & 1 == 1 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 }));
        png[29..33].copy_from_slice(&crc.to_be_bytes());
        assert!(super::embed(&ImageBlob::png(png), false, true, super::SourceProfiles::Keep).is_none());
    }

    #[test]
    fn untagging_a_retained_device_jpeg_preserves_its_profile_segments_with_or_without_a_mask() {
        use craft::pdf::syntax::Pdf;
        use craft::pdf::syntax::object::{Name, Object};
        use craft::pdf::write::backend as krilla;
        use vectorcraft_color::cms;

        use crate::tests::jpegimages::{jpeg, pdf_with_placements, stream};

        for (space, channels, profile_name) in [("DeviceRGB", 3, cms::WIDE_GAMUT_RGB), ("DeviceGray", 1, cms::GRAY)] {
            let profile = cms::icc_bytes(profile_name).unwrap();
            let bytes = vectorcraft_doc::cmyk::jpeg_with_icc(&jpeg(2, 2, channels), &profile).unwrap();
            for mask in ["", "/SMask 6 0 R"] {
                let source = pdf_with_placements(
                    &[(format!("/Width 2 /Height 2 /ColorSpace /{space} {mask}"), bytes.clone())],
                    &[stream("/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8", &[255, 128, 255, 128])],
                    1,
                );
                let doc = crate::import(&source).unwrap();
                let blob = doc.images.values().find(|b| b.mime == "image/jpeg").unwrap();
                let image = super::embed(blob, false, true, super::SourceProfiles::Untag).unwrap();
                let mut pdf = krilla::Document::new();
                let mut page = pdf.start_page_with(krilla::page::PageSettings::from_wh(50.0, 50.0).unwrap());
                let mut surface = page.surface();
                surface.draw_image(image, krilla::geom::Size::from_wh(50.0, 50.0).unwrap());
                surface.finish();
                page.finish();
                let pdf = Pdf::new(std::sync::Arc::new(pdf.finish().unwrap())).unwrap();
                let written: Vec<_> = pdf
                    .objects()
                    .into_iter()
                    .filter_map(|o| match o {
                        Object::Stream(s) if s.dict().get::<Name<'_>>(b"Subtype").is_some_and(|n| n.as_ref() == b"Image") => Some(s),
                        _ => None,
                    })
                    .collect();
                assert!(!written.is_empty());
                for s in written {
                    assert_eq!(s.raw_data().as_ref(), bytes.as_slice());
                    assert_eq!(s.dict().get::<Name<'_>>(b"ColorSpace").unwrap().as_ref(), space.as_bytes());
                }
            }
        }
    }

    #[test]
    fn colorized_image_caches_rejected_images() {
        let mut doc = Document::new(10.0, 10.0);
        doc.images.insert("bad".into(), ImageBlob::png(vec![1, 2, 3]));
        doc.images.insert("left-out".into(), ImageBlob::png(vec![1, 2, 3]));
        let settings = crate::PdfSettings::default();
        let mut exporter = Exporter::new(&doc, &settings);
        exporter.left_out.insert("left-out".into());
        let paint = Paint::solid(Color::rgb(1.0, 0.0, 0.0));

        for key in ["missing", "bad", "left-out"] {
            let image =
                ImageObject { key: key.into(), width: 1, height: 1, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
            assert!(exporter.colorized_image(&image, &paint, true, false).is_none(), "{key}");
            let cache = format!("{key}\u{0}{paint:?}");
            assert!(matches!(exporter.images.get(&cache), Some(None)), "rejection for {key} was not cached");
            assert!(exporter.colorized_image(&image, &paint, true, false).is_none(), "second call for {key}");
        }
        assert_eq!(exporter.images.len(), 3);
    }

    /// Without downsampling, a colorized image and a CMYK image with a grid mask are made once for
    /// every size they are placed at.
    #[test]
    fn colorized_and_grid_masked_images_are_made_once_for_every_size_without_downsampling() {
        let gray = |pixels: Vec<u8>| {
            let mut png = vec![];
            image::GrayImage::from_raw(2, 2, pixels).unwrap().write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
            ImageBlob::png(png)
        };
        let mut doc = Document::new(100.0, 100.0);
        doc.images.insert("pic".into(), gray(vec![0, 255, 128, 64]));
        doc.images.insert("alpha".into(), gray(vec![255, 128, 0, 64]));
        let inks = vectorcraft_doc::cmyk::Inks::new(2, 2, [0u8, 102, 255, 0].repeat(4)).unwrap();
        doc.images.insert("inks".into(), ImageBlob::cmyk_tiff(&inks).unwrap());
        let settings = crate::PdfSettings::default();
        let mut exporter = Exporter::new(&doc, &settings);
        let paint = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let image = |key: &str, scale: f64| ImageObject {
            key: key.into(),
            width: 2,
            height: 2,
            xf: Affine::scale(scale),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        for scale in [10.0, 20.0] {
            assert!(exporter.colorized_image(&image("pic", scale), &paint, true, false).is_some(), "colorized at {scale}");
            let art = vectorcraft_doc::Node::new(doc.layers[0].id, vectorcraft_doc::NodeKind::Image(Box::new(image("alpha", scale))));
            let mask = vectorcraft_doc::OpacityMask::new(art, true);
            let inks = image("inks", scale);
            assert!(exporter.masked_image(&inks, &inks, &mask, true).is_some(), "masked at {scale}");
        }
        assert_eq!(exporter.images.len(), 2, "{:?}", exporter.images.keys().collect::<Vec<_>>());
    }

    #[test]
    fn separated_placements_share_preparation_by_source_and_grid() {
        let raster = |sample| {
            let plates = vec![InkPlate { name: "Ink".into(), cmyk: [0.0, 1.0, 0.0, 0.0], data: vec![sample, 255] }];
            ImageBlob::separated_tiff(&Separated::new(2, 1, plates).unwrap(), None, &[]).unwrap()
        };
        let mut doc = Document::new_with_mode(100.0, 100.0, ColorMode::Cmyk);
        doc.images.insert("img".into(), raster(0));
        doc.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)), global: true, spot: true });
        let settings = crate::PdfSettings::default();
        let mut exporter = Exporter::new(&doc, &settings);
        let mut im =
            ImageObject { key: "img".into(), width: 2, height: 1, xf: Affine::scale(10.0), link: None, placement: Default::default(), pixels: None };
        exporter.overprint = true;
        let first = exporter.prepare_separated(&im, BlendMode::Normal, false).unwrap();
        assert_eq!(first.spots.len(), 1);
        im.xf = Affine::scale(20.0);
        let repeated = exporter.prepare_separated(&im, BlendMode::Normal, false).unwrap();
        assert!(Arc::ptr_eq(&first, &repeated), "reuse the prepared base and spot handles across placements");
        let pixelated = exporter.prepare_separated(&im, BlendMode::Normal, true).unwrap();
        assert!(!Arc::ptr_eq(&first, &pixelated), "different interpolation needs a different resource");
        for _ in 0..2 {
            assert!(exporter.prepare_separated(&im, BlendMode::Multiply, false).is_none());
        }
        let misses = exporter.separated_images.entries.values().filter(|(_, prepared)| prepared.is_none()).count();
        assert_eq!(misses, 1, "the non-Normal rejection is cached independently of the Normal resource");
        im.pixels = Some(Arc::new(raster(128)));
        let inline = exporter.prepare_separated(&im, BlendMode::Normal, false).unwrap();
        assert_ne!(first.spots, inline.spots, "same placement key with different pixels requires a different resource");
    }

    #[test]
    fn separated_preparation_rejects_before_decoding_when_the_process_base_does_not_fit() {
        let raster = |sample| {
            let plates = vectorcraft_color::cms::PROCESS_PLATES
                .iter()
                .map(|name| InkPlate { name: (*name).into(), cmyk: [0.0; 4], data: vec![sample, 255] })
                .collect();
            ImageBlob::separated_tiff(&Separated::new(2, 1, plates).unwrap(), None, &[]).unwrap()
        };
        let doc = Document::new_with_mode(100.0, 100.0, ColorMode::Cmyk);
        let mut settings = crate::PdfSettings::default();
        settings.output.profiles = Some(crate::ProfileInclusion::None);
        let mut exporter = Exporter::new(&doc, &settings);
        exporter.out = Arc::new(crate::output::ColorOut::new(&doc, &settings).unwrap());
        let warm = Arc::downgrade(&raster(0).separated().unwrap());
        let replacement = raster(128);

        // The four two-pixel plates alone fit. Preparing the process base alongside them doesn't.
        exporter.separated_images.sample_bytes = super::MAX_RASTER_ALLOC - 12;
        let dims = (2, 1);
        assert_eq!(exporter.build_separated(&replacement, dims, dims, true, true).err(), Some(super::SEPARATED_LIMIT));
        assert!(warm.upgrade().is_some(), "budget rejection must happen before the decoder replaces LAST");

        exporter.separated_images.sample_bytes = 0;
        assert!(exporter.build_separated(&replacement, dims, dims, true, true).is_ok());
        assert!(warm.upgrade().is_none(), "the admitted replacement reached the decoder");
    }

    #[test]
    fn separated_reserve_counts_present_process_planes() {
        let mut doc = Document::new_with_mode(100.0, 100.0, ColorMode::Cmyk);
        doc.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)), global: true, spot: true });
        let mut settings = crate::PdfSettings::default();
        settings.output.profiles = Some(crate::ProfileInclusion::None);
        for process in [false, true] {
            let mut plates = vec![InkPlate { name: "Ink".into(), cmyk: [0.0, 1.0, 0.0, 0.0], data: vec![0, 255] }];
            if process {
                plates.push(InkPlate { name: "Black".into(), cmyk: [0.0; 4], data: vec![128, 0] });
            }
            let blob = ImageBlob::separated_tiff(&Separated::new(2, 1, plates).unwrap(), None, &[]).unwrap();
            let required = if process { 12 } else { 10 };
            for room in [required - 1, required] {
                vectorcraft_doc::separated::release_cached_plates_except(None);
                let mut exporter = Exporter::new(&doc, &settings);
                exporter.out = Arc::new(crate::output::ColorOut::new(&doc, &settings).unwrap());
                exporter.separated_images.sample_bytes = super::MAX_RASTER_ALLOC - room;
                let result = exporter.build_separated(&blob, (2, 1), (2, 1), true, true);
                if room < required {
                    assert_eq!(result.err(), Some(super::SEPARATED_LIMIT));
                    assert!(blob.separated_cached().is_none(), "reject before decoding");
                } else {
                    let prepared = result.unwrap();
                    assert_eq!(prepared.spots.len(), 1);
                    assert_eq!(exporter.separated_images.sample_bytes, super::MAX_RASTER_ALLOC);
                }
            }
        }
    }

    #[test]
    fn separated_reduced_and_process_only_exports_release_decoder_ownership() {
        let doc = Document::new_with_mode(100.0, 100.0, ColorMode::Cmyk);
        let mut settings = crate::PdfSettings::default();
        settings.output.profiles = Some(crate::ProfileInclusion::None);
        for name in ["Black", "Unmatched"] {
            let blob = ImageBlob::separated_tiff(
                &Separated::new(2, 1, vec![InkPlate { name: name.into(), cmyk: [0.0, 1.0, 0.0, 0.0], data: vec![128, 255] }]).unwrap(),
                None,
                &[],
            )
            .unwrap();
            for grid in [(2, 1), (1, 1)] {
                let mut exporter = Exporter::new(&doc, &settings);
                exporter.out = Arc::new(crate::output::ColorOut::new(&doc, &settings).unwrap());
                let owned = blob.separated().unwrap();
                let weak = Arc::downgrade(&owned);
                drop(owned);
                let prepared = exporter.build_separated(&blob, (2, 1), grid, true, true).unwrap();
                assert!(prepared.spots.is_empty());
                assert!(weak.upgrade().is_none(), "no uncharged full-size samples survive preparation");
                assert!(blob.separated_cached().is_none());
                // Ordinary plate queries still populate and reuse their cache after export.
                let queried = blob.separated().unwrap();
                assert!(Arc::ptr_eq(&queried, &blob.separated().unwrap()));
            }
        }
    }

    #[test]
    fn inline_composites_cache_by_allocation_and_reserve_expired_addresses() {
        let doc = Document::new(10.0, 10.0);
        let settings = crate::PdfSettings::default();
        let mut exporter = Exporter::new(&doc, &settings);
        let mut png = Vec::new();
        image::RgbImage::from_pixel(2, 1, image::Rgb([20, 40, 60])).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let mut im = ImageObject {
            key: "inline".into(),
            width: 2,
            height: 1,
            xf: Affine::IDENTITY,
            link: None,
            placement: Default::default(),
            pixels: Some(Arc::new(ImageBlob::png(png))),
        };
        let source = Arc::downgrade(&im.pixels.as_ref().unwrap().bytes);
        let first = exporter.load_image(&im, (2.0, 1.0), true).unwrap();
        assert_eq!(exporter.load_image(&im, (2.0, 1.0), true), Some(first));
        assert_eq!(exporter.images.len(), 1);
        assert!(std::sync::Weak::ptr_eq(&source, exporter.inline_images.values().next().unwrap()));
        im.pixels = Some(Arc::new(ImageBlob::png(vec![1, 2, 3])));
        assert!(exporter.load_image(&im, (2.0, 1.0), true).is_none());
        assert!(exporter.load_image(&im, (2.0, 1.0), true).is_none());
        assert_eq!(exporter.images.len(), 2, "the failed source has its own cached rejection");
        assert_eq!(exporter.inline_images.len(), 2);
        assert!(source.upgrade().is_none(), "cache keys keep only weak source owners");
        assert!(exporter.inline_images.values().any(|known| std::sync::Weak::ptr_eq(known, &source)));
    }

    #[test]
    fn inline_grid_masks_cache_each_source_and_reject_invalid_replacements() {
        let doc = Document::new_with_mode(10.0, 10.0, ColorMode::Cmyk);
        let settings = crate::PdfSettings::default();
        let mut exporter = Exporter::new(&doc, &settings);
        let blob = ImageBlob::cmyk_tiff(&vectorcraft_doc::cmyk::Inks::new(2, 1, vec![0, 255, 0, 0, 255, 0, 0, 0]).unwrap()).unwrap();
        let im = ImageObject {
            key: "inline".into(),
            width: 2,
            height: 1,
            xf: Affine::IDENTITY,
            link: None,
            placement: Default::default(),
            pixels: Some(Arc::new(blob)),
        };
        let mask_blob = |samples| {
            let mut png = Vec::new();
            image::GrayImage::from_raw(2, 1, samples).unwrap().write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
            ImageBlob::png(png)
        };
        let mut mask_im = im.clone();
        mask_im.key = "mask".into();
        mask_im.pixels = Some(Arc::new(mask_blob(vec![255, 128])));
        let mask = |image| {
            vectorcraft_doc::OpacityMask::new(vectorcraft_doc::Node::new(doc.layers[0].id, vectorcraft_doc::NodeKind::Image(Box::new(image))), true)
        };
        let first = exporter.masked_image(&im, &im, &mask(mask_im.clone()), true).unwrap();
        assert_eq!(exporter.masked_image(&im, &im, &mask(mask_im.clone()), true), Some(first.clone()));
        assert_eq!(exporter.inline_images.len(), 2);
        mask_im.pixels = Some(Arc::new(mask_blob(vec![128, 255])));
        let changed = exporter.masked_image(&im, &im, &mask(mask_im.clone()), true).unwrap();
        assert_ne!(first, changed, "a different allocation with the same mask key must not reuse stale alpha");
        mask_im.pixels = Some(Arc::new(ImageBlob::png(vec![1, 2, 3])));
        for _ in 0..2 {
            assert!(exporter.masked_image(&im, &im, &mask(mask_im.clone()), true).is_none());
        }
        assert_eq!(exporter.images.len(), 3);
        assert_eq!(exporter.inline_images.len(), 4);
    }

    #[test]
    fn failed_preparation_releases_decoder_samples_on_early_return() {
        let blob = ImageBlob::separated_tiff(
            &Separated::new(2, 1, vec![InkPlate { name: "Ink".into(), cmyk: [0.0, 1.0, 0.0, 0.0], data: vec![0, 255] }]).unwrap(),
            None,
            &[],
        )
        .unwrap();
        for charged in [false, true] {
            let attempt = || -> Result<(), &'static str> {
                let _cache = super::ExportPlateCache { charged };
                blob.separated().ok_or("decode failed")?;
                Err("preparation failed after decoding")
            };
            let decoded = Arc::downgrade(&blob.separated().unwrap());
            assert_eq!(attempt(), Err("preparation failed after decoding"));
            assert_eq!(decoded.upgrade().is_some(), charged);
            assert_eq!(blob.separated_cached().is_some(), charged);
            assert_eq!(blob.separated().unwrap().plates[0].data, [0, 255], "ordinary queries still work after failure");
            vectorcraft_doc::separated::release_cached_plates_except(None);
        }
    }

    #[test]
    fn separated_variants_charge_shared_decoded_samples_once() {
        let plates = vec![InkPlate { name: "Ink".into(), cmyk: [0.0, 1.0, 0.0, 0.0], data: vec![0, 255] }];
        let blob = ImageBlob::separated_tiff(&Separated::new(2, 1, plates).unwrap(), None, &[]).unwrap();
        let mut doc = Document::new_with_mode(100.0, 100.0, ColorMode::Cmyk);
        doc.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)), global: true, spot: true });
        let mut settings = crate::PdfSettings::default();
        settings.output.profiles = Some(crate::ProfileInclusion::None);
        let mut exporter = Exporter::new(&doc, &settings);
        exporter.out = Arc::new(crate::output::ColorOut::new(&doc, &settings).unwrap());
        let first = exporter.build_separated(&blob, (2, 1), (2, 1), true, true).unwrap();
        let first_bytes = exporter.separated_images.sample_bytes;
        let second = exporter.build_separated(&blob, (2, 1), (2, 1), false, true).unwrap();
        assert_eq!(exporter.separated_images.sample_bytes - first_bytes, 8);
        assert_eq!((first.spots.len(), second.spots.len()), (1, 1));
        let alias = ImageBlob::new(blob.mime.clone(), blob.bytes.as_ref().clone());
        assert!(!Arc::ptr_eq(&blob.bytes, &alias.bytes));
        let before_alias = exporter.separated_images.sample_bytes;
        let aliased = exporter.build_separated(&alias, (2, 1), (2, 1), true, true).unwrap();
        assert_eq!(exporter.separated_images.sample_bytes - before_alias, 8);
        assert_eq!(aliased.spots.len(), 1);
        let decoded = blob.separated_cached().unwrap();
        let reduced = exporter.build_separated(&blob, (2, 1), (1, 1), true, true).unwrap();
        assert_eq!(reduced.spots.len(), 1);
        assert!(Arc::ptr_eq(&decoded, &blob.separated_cached().unwrap()), "a resized variant keeps already charged planes available");
        drop(decoded);
        // Profiles are disabled: only a new process base fits, not another decoded set.
        let room = 8;
        exporter.separated_images.sample_bytes = super::MAX_RASTER_ALLOC - room;
        assert!(exporter.build_separated(&blob, (2, 1), (2, 1), true, true).is_ok());
        let other = ImageBlob::separated_tiff(
            &Separated::new(2, 1, vec![InkPlate { name: "Ink".into(), cmyk: [0.0, 1.0, 0.0, 0.0], data: vec![255, 0] }]).unwrap(),
            None,
            &[],
        )
        .unwrap();
        exporter.separated_images.sample_bytes = super::MAX_RASTER_ALLOC - room;
        assert!(exporter.build_separated(&other, (2, 1), (2, 1), true, true).is_err());
    }

    #[test]
    fn separated_shared_reuse_releases_unaccounted_decoder_samples() {
        let raster = |sample| {
            ImageBlob::separated_tiff(
                &Separated::new(2, 1, vec![InkPlate { name: "Ink".into(), cmyk: [0.0, 1.0, 0.0, 0.0], data: vec![sample, 255] }]).unwrap(),
                None,
                &[],
            )
            .unwrap()
        };
        let a = raster(0);
        let b = raster(128);
        let mut doc = Document::new_with_mode(100.0, 100.0, ColorMode::Cmyk);
        doc.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)), global: true, spot: true });
        let mut settings = crate::PdfSettings::default();
        settings.output.profiles = Some(crate::ProfileInclusion::None);
        let mut exporter = Exporter::new(&doc, &settings);
        exporter.out = Arc::new(crate::output::ColorOut::new(&doc, &settings).unwrap());
        let first = exporter.build_separated(&a, (2, 1), (2, 1), true, true).unwrap();
        // Keep A's pending sample allocation alive even if background compression has finished.
        let retained = a.separated().unwrap();
        let reduced = exporter.build_separated(&b, (2, 1), (1, 1), true, true).unwrap();
        assert_eq!((first.spots.len(), reduced.spots.len()), (1, 1));
        assert!(b.separated_cached().is_none(), "reduced samples must not leave a full decoded set in LAST");
        let before = exporter.separated_images.sample_bytes;
        let variant = exporter.build_separated(&a, (2, 1), (2, 1), false, true).unwrap();
        assert!(b.separated_cached().is_none(), "shared reuse leaves no unrelated full decoded set");
        assert_eq!(exporter.separated_images.sample_bytes - before, 8);
        assert_eq!(variant.spots.len(), 1);
        let identity = Arc::as_ptr(&a.bytes) as usize;
        assert!(Arc::ptr_eq(&retained, &exporter.separated_images.decoded[&identity].1.upgrade().unwrap()));
        let charged = exporter.separated_images.sample_bytes;
        let token = vectorcraft_doc::cancel::CancelToken::new();
        token.cancel();
        let result = vectorcraft_doc::cancel::scope(&token, None, || exporter.build_separated(&a, (2, 1), (2, 1), true, true));
        assert!(result.is_err());
        assert_eq!(exporter.separated_images.sample_bytes, charged);
    }

    #[test]
    fn tinted_color_rejects_oversized_and_overflowing_buffers() {
        let max = usize::try_from(vectorcraft_doc::MAX_RASTER_ALLOC).unwrap_or(usize::MAX);
        assert_eq!(tinted_color_len(4, max / 4), Some(max));
        assert_eq!(tinted_color_len(4, max / 4 + 1), None);
        assert_eq!(tinted_color_len(4, usize::MAX), None);
    }
}
