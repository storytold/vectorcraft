use super::exporter::{
    OWN_COLORS, UNCONVERTED, UNCONVERTED_NO_MEMORY, UNDECODED, UNWRITABLE_IMAGE, over_budget, q, scaled_down, too_large, writable, xf,
};
use super::paint::process_ink;
use super::{Arc, BlendMode, Color, Exporter, Image, Node, NodeKind, Paint, Rect, Size, Standard, Surface, cmyk, krilla};
use krilla::color::device_n::{Colorant, DeviceNSpace, Process};
use krilla::image::{BitsPerComponent, CustomImage, ImageColorspace};
use std::borrow::Cow;
use vectorcraft_doc::{ImageBlob, ImageObject, NodeExtras, OpacityMask};

use crate::images::{CMYK_KEPT_NO_MEMORY, CMYK_SHOWN_NO_MEMORY, JPEG_TO_ZIP, SourceProfiles, WrittenAlpha};
use crate::output::InkReading;

/// The solid paint that colorizes the shown image, when its pixels take colorization.
pub(super) fn image_colorize<'n>(n: &'n Node, blob: Option<&ImageBlob>) -> Option<&'n Paint> {
    n.extras().colorize.as_deref().filter(|p| matches!(p, Paint::Solid { .. }) && blob.is_none_or(ImageBlob::takes_colorize))
}

/// The warning for an image whose spot plates don't decode, are larger than an image is written or
/// are more than a DeviceN color space has inks for.
const PLATES_IN_PROCESS: &str =
    "the spot plates of an image that can't be read, are too large or don't share a DeviceN color space are written in process colors";

/// The warning for an image with spot plates in a file that holds none of them for it.
const PLATES_LEFT_OUT: &str = "the spot plates of images are written in their composite colors in PDF/A files, in files whose colors are RGB and in images with a color profile of their own";

/// The warnings for a PSD image whose plates can't be read, and for one whose plates can't be written.
const PSD_PLATES_UNREAD: &str = "the PSD spot plates could not be read and were left out";
const PSD_PLATES_UNWRITTEN: &str = "the PSD spot plates could not be exported";

/// The byte count of `samples` color channels of `pixels` pixels, within
/// [`crate::images::max_color_bytes`].
pub(super) fn tinted_color_len(samples: usize, pixels: usize) -> Option<usize> {
    let bytes = samples.checked_mul(pixels)?;
    (u64::try_from(bytes).ok()? <= crate::images::max_color_bytes()).then_some(bytes)
}

/// What an exporter made an image from. The keys and names in it are kept apart from each other,
/// so no image of a document is taken for another, whatever its key is.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct ImageKey {
    source: ImageSource,
    /// The size it is resampled for, to a thousandth of a point, when the Compression settings
    /// resample images.
    size: Option<String>,
    /// Viewers are asked not to smooth it, in a file whose other images they may smooth.
    pixelated: bool,
    /// How its inks are read, for a CMYK image ([`Exporter::ink_reading`]).
    inks: InkReading,
}

/// The pixels of an [`ImageKey`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum ImageSource {
    /// An image in its own colors, by its key among the document's images.
    Placed(String),
    /// The image in an opacity mask, where that is not the page's ([`Exporter::image_source`]).
    OpacityMask(String),
    /// A PSD's process base (None) or a named plate, at its exported pixel dimensions.
    Psd { key: String, plate: Option<String>, width: u32, height: u32 },
    /// Image `key` colorized with a paint ([`Exporter::colorized_image`]), a spot swatch named for a
    /// process plate in its own color with `as_shown`.
    Colorized { key: String, paint: String, overprint: bool, opaque: bool, preserved_stencil: bool, ink_colors: bool, as_shown: bool },
    /// Image `key`, shown as `shown`, with the alpha of the image `mask` ([`Exporter::masked_image`]), and
    /// without its spot plates with `plateless` ([`Exporter::leaves_plates_out`]).
    Masked { key: String, shown: String, mask: String, clip: bool, plateless: bool },
    /// A font's bitmap glyph, by a hash of its image file.
    Glyph(String),
}

impl ImageKey {
    /// The key of a font's bitmap glyph whose image file has the hash `content`.
    pub(super) fn glyph(content: String) -> Self {
        Self { source: ImageSource::Glyph(content), size: None, pixelated: false, inks: InkReading::default() }
    }

    /// The key of the image among the document's images, `None` for a font's glyph.
    pub(super) fn document_key(&self) -> Option<&str> {
        match &self.source {
            ImageSource::OpacityMask(key)
            | ImageSource::Psd { key, .. }
            | ImageSource::Placed(key)
            | ImageSource::Colorized { key, .. }
            | ImageSource::Masked { key, .. } => Some(key),
            ImageSource::Glyph(_) => None,
        }
    }
}

/// A colorized image's pixels: one color in every pixel, shown as much as its soft mask says, or,
/// opaque, each pixel the color at its own tint, with the pixels' own alpha as the soft mask when
/// they have one. Also the plates of an image with spot inks ([`Exporter::separated_image`]) and a
/// gradient's pixels in the inks it prints ([`tints_image`]) or in the process inks it puts down
/// ([`process_image`]).
#[derive(Clone, Hash)]
struct Tinted {
    color: Arc<Vec<u8>>,
    alpha: Option<Arc<Vec<u8>>>,
    width: u32,
    height: u32,
    space: ImageColorspace,
    device_n: Option<DeviceNSpace>,
}

impl CustomImage for Tinted {
    fn color_channel(&self) -> &[u8] {
        &self.color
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

/// Which of the process inks pixels of CMYK ink amounts `inks` put down where `alpha` shows them.
pub(super) fn printed_inks(inks: &[u8], alpha: &[u8]) -> [bool; 4] {
    let mut used = [false; 4];
    for (pixel, _) in inks.as_chunks::<4>().0.iter().zip(alpha).filter(|(_, a)| **a > 0) {
        for (used, ink) in used.iter_mut().zip(pixel) {
            *used |= *ink > 0;
        }
    }
    used
}

/// An image of `width` × `height` pixels of CMYK ink amounts `inks` in a DeviceN space of the `used`
/// process inks, with `alpha` as its soft mask when some pixel isn't opaque. The plates of the other
/// inks keep what is below it where it overprints (ISO 32000-1, 8.6.7). `None` without a used ink, and
/// when the buffers don't hold that many pixels.
pub(super) fn process_image(inks: &[u8], used: [bool; 4], alpha: Vec<u8>, (width, height): (u32, u32), interpolate: bool) -> Option<Image> {
    let pixels = u64::from(width) * u64::from(height);
    if pixels == 0 || inks.len() as u64 != pixels * 4 || alpha.len() as u64 != pixels {
        return None;
    }
    let colorants = Process::ALL.into_iter().zip(used).filter(|(_, used)| *used).map(|(ink, _)| Colorant::Process(ink));
    let space = DeviceNSpace::new(colorants)?;
    let tints = inks.as_chunks::<4>().0.iter().flat_map(|pixel| pixel.iter().zip(used).filter(|(_, used)| *used).map(|(ink, _)| *ink)).collect();
    tints_image(space, tints, alpha, (width, height), interpolate)
}

/// An image of `width` × `height` pixels in the inks of `space`: `tints` holds a byte for each ink of
/// each pixel, and `alpha` a byte for each pixel, which is its soft mask when some pixel isn't
/// opaque. `None` when they hold another number of bytes.
pub(super) fn tints_image(space: DeviceNSpace, tints: Vec<u8>, alpha: Vec<u8>, (width, height): (u32, u32), interpolate: bool) -> Option<Image> {
    let alpha = alpha.iter().any(|a| *a < 255).then(|| Arc::new(alpha));
    let image = Tinted { color: Arc::new(tints), alpha, width, height, space: ImageColorspace::DeviceN, device_n: Some(space) };
    Image::from_custom(image, interpolate).ok()
}

impl Exporter<'_> {
    /// Can the file not hold the overprint of an image colorized with `paint`? A PDF/A file has no
    /// DeviceN space ([`Self::colorized_image`]), so an image in a spot, gray or CMYK color sets
    /// every process plate there, and knocks out.
    pub(super) fn loses_overprint(&mut self, paint: &Paint) -> bool {
        let Paint::Solid { color, swatch, .. } = paint else { return false };
        if self.out.standard != Standard::PdfA2b || swatch.as_deref() == Some(vectorcraft_color::swatch::REGISTRATION) {
            return false;
        }
        swatch.as_deref().is_some_and(|name| self.doc.swatch(name).is_some_and(|w| w.spot))
            || match self.pixel_color(color) {
                Color::Gray { k } => k > 0.0,
                Color::Cmyk { c, m, y, k } => [c, m, y, k].iter().any(|v| *v > 0.0),
                Color::Rgb { .. } | Color::Lab { .. } => false,
            }
    }

    /// Image `im` colorized with `paint` ([`vectorcraft_doc::NodeExtras::colorize`]): every pixel
    /// in the paint's color, with the image's coverage ([`vectorcraft_doc::ImageBlob::coverage`])
    /// as its soft mask, so white pixels are transparent. A spot color is written as its tint of
    /// that ink (a DeviceN space of the one ink, which lists its Separation space; one named for a
    /// process plate is that process ink, or the swatch's own color in process inks where the file
    /// keeps the colors shown), Registration in every process ink and every spot ink of the document
    /// (the process inks alone, with a warning, when those are more than a DeviceN space of the file
    /// holds), other colors in gray, RGB or CMYK as the Output settings write them. The coverage is
    /// resampled as the Compression settings ask ([`crate::images::coverage_sized`]). `None` when the
    /// paint isn't a solid color, the image is missing or left out, its pixels can't be decoded, or
    /// its color channel exceeds [`vectorcraft_doc::MAX_RASTER_ALLOC`]; cached by key and paint (and
    /// size when images are resampled), image rejections too.
    /// With `interpolate` (and the export's own setting), viewers may smooth it, unless every
    /// pixel is covered or not ([`vectorcraft_doc::bilevel_coverage`]). With `overprint`
    /// a gray or CMYK color is written as a DeviceN space of the process inks it holds, so the plates it
    /// leaves at zero keep the inks below: the nonzero overprint mode does not apply to an image's
    /// samples (ISO 32000-1 §8.6.7). With `opaque` ([`vectorcraft_doc::NodeExtras::colorize_opaque`])
    /// each pixel is the color at the tint its darkness gives, so a white pixel puts no ink down and
    /// knocks out the inks below, as an image in one ink does; its soft mask is the alpha of its own
    /// pixels, and it has none when they are opaque. `preserved_stencil` keeps the hard sampling of
    /// a stencil made opaque by Flatten Transparency with Preserve Overprints, while its resampled
    /// image still holds fully opaque binary coverage. In PDF/A files, where the PDF writer refuses
    /// the calculator function every DeviceN space has, a spot color is written in gray, RGB or
    /// CMYK as a process color is, with a warning.
    pub(super) fn colorized_image(
        &mut self,
        im: &vectorcraft_doc::ImageObject,
        paint: &Paint,
        interpolate: bool,
        overprint: bool,
        opaque: bool,
        preserved_stencil: bool,
    ) -> Option<Image> {
        let Paint::Solid { color, swatch, tint } = paint else { return None };
        let size = self.image_size(im);
        let interpolate = interpolate && self.interpolate;
        // Opacity mask art keeps its own colors, so it doesn't share the image of the page's art.
        let ink_colors = self.ink_colors;
        // The process ink of a spot swatch named for a process plate, whose color the art keeps where
        // the file has the colors shown.
        let plate = swatch.as_deref().and_then(process_ink);
        let as_shown = plate.is_some() && self.shown_colors;
        let source =
            ImageSource::Colorized { key: im.key.clone(), paint: format!("{paint:?}"), overprint, opaque, preserved_stencil, ink_colors, as_shown };
        let cache = self.image_key(source, size, interpolate);
        if let Some(i) = self.images.get(&cache) {
            return i.clone();
        }
        let doc = self.doc;
        let compression = self.compression;
        let sized = |w, h, values| crate::images::coverage_sized(w, h, values, size, compression);
        let blob = doc.image_blob(im).filter(|_| !self.left_out.contains(&im.key));
        // How much of the color each pixel shows, and the image's own alpha: an opaque image's
        // darkness and alpha ([`vectorcraft_doc::ImageBlob::darkness_and_alpha`]), which is `None`
        // when every pixel is opaque; another image's coverage, which is also its soft mask.
        let read = if opaque {
            blob.and_then(vectorcraft_doc::ImageBlob::darkness_and_alpha)
                .and_then(|(w, h, dark, alpha)| crate::images::darkness_sized(w, h, dark, alpha, size, compression))
        } else {
            blob.and_then(vectorcraft_doc::ImageBlob::coverage).and_then(|(w, h, cover)| sized(w, h, cover)).map(|(w, h, c)| (w, h, c, None))
        };
        let Some((width, height, cover, own_alpha)) = read else {
            self.images.insert(cache, None);
            return None;
        };
        // A mask that only covers or doesn't, a 1-bit image mask as both importers open one, is
        // never smoothed: a RIP that smooths it greys its edges, so where the same mask is drawn
        // over itself in another ink the ink below shows at the edges. krilla has no 1-bit soft
        // mask or /ImageMask, so it stays an 8-bit mask that isn't smoothed. An opaque image's
        // samples are its tints, except that a preserved overprinting stencil with fully opaque
        // binary samples keeps the mask's interpolation policy.
        let binary_stencil = !opaque || preserved_stencil && own_alpha.is_none();
        let interpolate = interpolate && (!binary_stencil || !vectorcraft_doc::bilevel_coverage(cover.iter().copied()));
        let n = cover.len();
        let registration = !self.plain_rgb && swatch.as_deref() == Some(vectorcraft_color::swatch::REGISTRATION);
        let named: Vec<&str> = if registration {
            // A spot ink named for a process plate prints on that plate, which the space has already.
            doc.swatches_iter().filter(|w| w.spot && process_ink(&w.name).is_none()).map(|w| w.name.as_str()).collect()
        } else {
            swatch.as_deref().into_iter().collect()
        };
        let (used, inks): (Vec<&str>, Vec<(String, [f32; 4])>) = named.iter().filter_map(|name| Some((*name, self.spot_ink(name)?))).unzip();
        let pdf_a = self.out.standard == Standard::PdfA2b;
        let spot = !inks.is_empty();
        let direct_tints = registration || (spot && !pdf_a && !as_shown);
        if pdf_a && spot {
            self.warn("images colored with a spot color are written in process colors in PDF/A files, without the spot ink");
        }
        let too_many = registration && Process::ALL.len() + inks.len() > self.most_colorants;
        if too_many && !pdf_a {
            self.warn("images colored with Registration are written without the spot inks, which are too many for a DeviceN color space");
        }
        let spot_colorants =
            inks.into_iter().map(|(name, full)| Colorant::Spot { name, alternate: cmyk::Color::new_f32(full[0], full[1], full[2], full[3]) });
        let device_n = if pdf_a || too_many || as_shown {
            None
        } else if registration {
            DeviceNSpace::new(Process::ALL.into_iter().map(Colorant::Process).chain(spot_colorants))
        } else if let Some(plate) = plate.filter(|_| spot) {
            DeviceNSpace::new([Colorant::Process(plate)])
        } else {
            DeviceNSpace::new(spot_colorants)
        };
        let used = if device_n.is_some() { used } else { vec![] };
        let (samples, space, device_n) = match &device_n {
            Some(d) if registration => (vec![q(*tint); d.colorants().len()], ImageColorspace::DeviceN, Some(d.clone())),
            Some(d) => (vec![q(*tint)], ImageColorspace::DeviceN, Some(d.clone())),
            None if registration => (vec![q(*tint); 4], ImageColorspace::Cmyk, None),
            None => match self.pixel_color(color) {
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
                // Already in the file's RGB, as a solid fill is written.
                Color::Rgb { r, g, b } => ([r, g, b].map(q).to_vec(), ImageColorspace::Rgb, None),
                lab @ Color::Lab { .. } => (lab.to_rgb().map(q).to_vec(), ImageColorspace::Rgb, None),
            },
        };
        if tinted_color_len(samples.len(), n).is_none() {
            self.images.insert(cache, None);
            return None;
        }
        let (color, alpha) = if opaque {
            // Paper is white in gray and RGB and no ink in the ink spaces; each pixel goes from paper
            // to the color as its darkness does. The image's own alpha, if any, is its soft mask.
            let paper = if matches!(space, ImageColorspace::Luma | ImageColorspace::Rgb) { 255.0 } else { 0.0 };
            let mut tints: [Option<Vec<u8>>; 256] = std::array::from_fn(|_| None);
            let mut tinted = Vec::with_capacity(samples.len() * n);
            for &dark in &cover {
                let d = f32::from(dark) / 255.0;
                let pixel = tints[usize::from(dark)].get_or_insert_with(|| {
                    if direct_tints {
                        samples.iter().map(|&s| (paper + (f32::from(s) - paper) * d).round() as u8).collect()
                    } else {
                        match self.pixel_color(&color.tinted(d)) {
                            Color::Gray { k } if matches!(space, ImageColorspace::DeviceN) => vec![q(k)],
                            Color::Gray { k } => vec![q(1.0 - k)],
                            Color::Cmyk { c, m, y, k } if matches!(space, ImageColorspace::DeviceN) => device_n
                                .as_ref()
                                .into_iter()
                                .flat_map(|d| d.colorants())
                                .filter_map(|ink| match ink {
                                    Colorant::Process(Process::Cyan) => Some(q(c)),
                                    Colorant::Process(Process::Magenta) => Some(q(m)),
                                    Colorant::Process(Process::Yellow) => Some(q(y)),
                                    Colorant::Process(Process::Black) => Some(q(k)),
                                    _ => None,
                                })
                                .collect(),
                            Color::Cmyk { c, m, y, k } => [c, m, y, k].map(q).to_vec(),
                            Color::Rgb { r, g, b } => [r, g, b].map(q).to_vec(),
                            lab @ Color::Lab { .. } => lab.to_rgb().map(q).to_vec(),
                        }
                    }
                });
                tinted.extend_from_slice(pixel);
            }
            (tinted, own_alpha.map(Arc::new))
        } else {
            (samples.repeat(n), Some(Arc::new(cover)))
        };
        let img = Image::from_custom(Tinted { color: Arc::new(color), alpha, width, height, space, device_n }, interpolate).ok();
        if img.is_some() {
            used.iter().for_each(|name| self.note_long_ink(name));
        }
        self.images.insert(cache, img.clone());
        img
    }

    /// Whether the art being drawn shows on the page itself: it is in no opacity mask and isn't art
    /// that shows nothing ([`Self::unseen_art`]).
    fn draws_visibly(&self) -> bool {
        self.image_left_out.is_none() && !self.unseen_art
    }

    /// Whether the document has a spot swatch named `name`.
    fn has_spot_swatch(&self, name: &str) -> bool {
        self.doc.swatch(name).is_some_and(|w| w.spot)
    }

    /// Whether `blob` has a spot plate with a spot swatch of its name, outside a print job in sRGB
    /// ([`Self::plain_rgb`]).
    fn has_spot_plates(&self, blob: &vectorcraft_doc::ImageBlob) -> bool {
        !self.plain_rgb && blob.is_separated() && blob.spot_plates().iter().any(|(name, _)| self.has_spot_swatch(name))
    }

    /// Whether the image can write its plates together in a DeviceN space, with a warning for
    /// plates that are written in composite colors. PSD spot channels are written separately. An opacity
    /// mask masks by the brightness of the composite, as the canvas shows it.
    pub(super) fn separated_plate_eligibility(&self, blob: &ImageBlob) -> Result<bool, &'static str> {
        if self.image_left_out.is_some() || blob.is_psd_separated() || !self.has_spot_plates(blob) {
            return Ok(false);
        }
        if self.out.standard == Standard::PdfA2b || crate::images::declares_icc(blob) {
            return Err(PLATES_LEFT_OUT);
        }
        Ok(true)
    }

    /// Image `blob` placed `size` points wide and high in a DeviceN space of its process inks and its
    /// spot inks, with `alpha` (one sample a pixel) as its soft mask, when it holds a spot plate
    /// ([`vectorcraft_doc::separated`]) that has ink and a spot swatch of its name; a plate without one
    /// prints as its process equivalent. `None` for other images, for one with the spot channels of a
    /// PSD, which [`Self::psd_plates`] writes, with its own warnings, in an opacity mask, and in a print
    /// job in sRGB ([`Self::plain_rgb`]), where every spot ink is in process colors. `Err` with a warning
    /// where the file can't hold the plates (its colors are RGB, it is a PDF/A file, it converts inks from
    /// the image's own profile, its plates can't be read or written or are too large, or the inks don't
    /// share a DeviceN space), for the image in its composite colors, when that is written.
    fn separated_image(
        &mut self,
        blob: &ImageBlob,
        alpha: Option<&[u8]>,
        size: (f64, f64),
        interpolate: bool,
    ) -> Result<Option<(Image, WrittenAlpha)>, &'static str> {
        // The plates of an image that isn't eligible are not decoded, so ones without ink warn too.
        if !self.separated_plate_eligibility(blob)? {
            return Ok(None);
        }
        let out = self.out.clone();
        let plates = blob.try_separated();
        self.lacks_inks |= plates.is_err() && self.draws_visibly();
        let Ok(Some(image)) = plates else { return Err(PLATES_IN_PROCESS) };
        let mut kept: Vec<(&vectorcraft_doc::separated::InkPlate, Colorant)> = vec![];
        for plate in image.spots().filter(|p| p.data.iter().any(|v| *v > 0)) {
            if let Some((name, full)) = self.spot_ink(&plate.name) {
                kept.push((plate, Colorant::Spot { name, alternate: cmyk::Color::new_f32(full[0], full[1], full[2], full[3]) }));
            }
        }
        if kept.is_empty() {
            return Ok(None);
        }
        let plates: Vec<_> = kept.iter().map(|(plate, _)| *plate).collect();
        let sized = crate::images::plates_sized(&image, &plates, alpha, size, self.compression).ok_or(PLATES_IN_PROCESS)?;
        let (width, height) = (sized.width, sized.height);
        let inks = match out.cmyk_pixels().map(|p| p.convert(&sized.inks)) {
            None => sized.inks,
            Some((inks, ImageColorspace::Cmyk)) => inks,
            Some(_) => return Err(PLATES_LEFT_OUT),
        };
        let inks = inks.as_chunks::<4>().0;
        let process: Vec<usize> = (0..4).filter(|&i| inks.iter().any(|px| px[i] > 0)).collect();
        let colorants = process.iter().map(|&i| Colorant::Process(Process::ALL[i])).chain(kept.into_iter().map(|(_, ink)| ink));
        let device_n = DeviceNSpace::new(colorants).ok_or(PLATES_IN_PROCESS)?;
        let len = tinted_color_len(device_n.colorants().len(), inks.len()).ok_or(PLATES_IN_PROCESS)?;
        let mut color = Vec::with_capacity(len);
        for (i, px) in inks.iter().enumerate() {
            color.extend(process.iter().map(|&ink| px[ink]).chain(sized.spots.iter().map(|plate| plate[i])));
        }
        let alpha = sized.alpha.map(Arc::new);
        let written = alpha.clone().map(|alpha| (width, height, alpha));
        let space = ImageColorspace::DeviceN;
        let tinted = Tinted { color: Arc::new(color), alpha, width, height, space, device_n: Some(device_n) };
        Image::from_custom(tinted, interpolate).map(|image| Some((image, written))).map_err(|_| PLATES_IN_PROCESS)
    }

    /// An opaque PSD first knocks out the art below with its process image. Its named inks
    /// overprint that base regardless of the document's overprint setting. Keeping one
    /// colorant per spot image also lets the PDF importer recover the original spot inks.
    pub(super) fn psd_plates(&mut self, s: &mut Surface, im: &vectorcraft_doc::ImageObject, extras: &NodeExtras) -> bool {
        // A luminosity mask uses the composite's brightness and has no inks to overprint.
        if self.image_left_out.is_some() {
            return false;
        }
        let Some(blob) = self.doc.image_blob(im).filter(|b| b.is_psd_separated()) else {
            return false;
        };
        if self.left_out.contains(&im.key) {
            return false;
        }
        let plates = blob.try_separated();
        self.lacks_inks |= plates.is_err() && self.draws_visibly();
        let Ok(Some(separated)) = plates else {
            return self.psd_composite(im, extras, PSD_PLATES_UNREAD);
        };
        let source_size = (separated.width, separated.height);
        let c = self.compression;
        let (width, height) = crate::images::psd_grid(c, source_size, self.image_size(im));
        let mut colors = Vec::with_capacity(separated.plates.len());
        for plate in separated.spots() {
            if let Some((name, [c, m, y, k])) = self.spot_ink(&plate.name) {
                colors.push((plate, Colorant::Spot { name, alternate: cmyk::Color::new_f32(c, m, y, k) }));
            }
        }
        let converts = colors.len() != separated.spots().count();
        if converts {
            self.warn("a PSD plate without a matching spot swatch was converted to process inks");
        }
        let interpolate = self.interpolate && !extras.pixelated;
        let plate_key = |plate, interpolate: bool| ImageKey {
            source: ImageSource::Psd { key: im.key.clone(), plate, width, height },
            size: None,
            pixelated: !interpolate,
            inks: InkReading::default(),
        };
        let key = plate_key(None, interpolate);
        let out = &self.out;
        let doc = self.doc;
        let intent = self.intent;
        let (mut invalid_profile, mut incomplete_profile) = (false, None);
        let base = self
            .images
            .entry(key)
            .or_insert_with(|| {
                let own = |ink: &str| colors.iter().any(|(plate, _)| plate.name == ink);
                let icc = blob.cmyk_icc_profile();
                let differs = icc.as_deref().filter(|icc| !out.source().has_cmyk_icc(icc));
                let swatch_color = |p: &vectorcraft_doc::separated::InkPlate| doc.swatch(&p.name).and_then(|w| w.paint.color());
                // The swatches of the spot plates that are written in process inks are separated into the profile.
                let mixes = separated.has_psd_equivalents() && separated.spots().any(|p| !own(&p.name) && swatch_color(p).is_some());
                let embedded =
                    differs.and_then(|icc| out.source().with_cmyk_icc(icc).ok()).filter(|space| !mixes || space.separating_intent(intent).is_some());
                invalid_profile = differs.is_some() && embedded.is_none();
                let equivalent = |p: &vectorcraft_doc::separated::InkPlate| {
                    let swatch = swatch_color(p);
                    match (embedded.as_ref().filter(|_| separated.has_psd_equivalents()), swatch) {
                        (Some(space), Some(color)) => {
                            let intent = space.separating_intent(intent).unwrap_or(intent);
                            out.source().inks_in(space, &color, intent)
                        }
                        (None, Some(color)) => out.source_cmyk(&color, intent),
                        (_, None) if invalid_profile => p.cmyk,
                        (_, None) => separated.psd_equivalent(&p.name).unwrap_or(p.cmyk),
                    }
                };
                let inks = separated.process_inks(&own, &equivalent);
                let samples = crate::images::psd_process_sized(inks, c, (width, height))?;
                // Profile conversion can change the ink endpoints without changing their hard edges.
                let interpolate = interpolate && !vectorcraft_doc::bilevel_coverage(samples.iter().copied());
                // Existing documents kept fallback values in the document's CMYK space.
                let source_profile = icc.as_deref().filter(|_| !invalid_profile && separated.has_psd_equivalents());
                let convert = source_profile.and_then(|icc| out.psd_cmyk_pixels(embedded.as_ref().unwrap_or_else(|| out.source()), icc));
                let transform = if source_profile.is_some() { convert.as_deref() } else { out.cmyk_pixels() };
                let (samples, space) = match transform {
                    Some(convert) => convert.convert(&samples),
                    None => (samples, ImageColorspace::Cmyk),
                };
                let tag = if transform.is_none() && !invalid_profile { out.psd_cmyk_tag(icc.as_deref()) } else { None };
                let used = (mixes && !invalid_profile) || convert.is_some() || tag.is_some_and(|icc| out.supports_image_icc(icc));
                incomplete_profile = icc.as_deref().filter(|_| used).and_then(|icc| crate::output::incomplete_image_profile(icc, mixes));
                crate::images::lossless(samples, None, space, width, height, interpolate, tag)
            })
            .clone();
        if invalid_profile {
            self.warn(crate::output::PSD_PROFILE_UNUSED);
        }
        if let Some(warning) = incomplete_profile {
            self.warn(warning);
        }
        let Some(base) = base else {
            return self.psd_composite(im, extras, PSD_PLATES_UNWRITTEN);
        };
        let mut images = Vec::with_capacity(colors.len());
        for (plate, colorant) in colors {
            let interpolate = interpolate && !vectorcraft_doc::bilevel_coverage(plate.data.iter().copied());
            let cache = plate_key(Some(plate.name.clone()), interpolate);
            let img = self.images.entry(cache).or_insert_with(move || {
                let samples = crate::images::psd_plate_sized(plate.data.clone(), source_size, c, (width, height))?;
                Image::from_custom(
                    Tinted {
                        color: Arc::new(samples),
                        alpha: None,
                        width,
                        height,
                        space: ImageColorspace::DeviceN,
                        device_n: DeviceNSpace::new([colorant]),
                    },
                    interpolate,
                )
                .ok()
            });
            let Some(img) = img.clone() else {
                return self.psd_composite(im, extras, PSD_PLATES_UNWRITTEN);
            };
            images.push(img);
        }
        self.image(s, im, Some(base), extras);
        for img in images {
            self.overprinted = true;
            crate::forms::form(s, crate::forms::Mark::Overprint, |s| self.image(s, im, Some(img), extras));
        }
        true
    }

    /// `false`, for an image whose plates [`Self::psd_plates`] can't write: its composite is drawn
    /// instead, with `warning`. A composite that is left out too has a warning of its own.
    fn psd_composite(&mut self, im: &ImageObject, extras: &NodeExtras, warning: &str) -> bool {
        if self.load_image(im, self.image_size(im), extras).is_some() {
            self.warn(warning);
        }
        false
    }

    /// Whether an image drawn now keeps RGB pixels that are all gray in RGB ([`crate::output::ColorOut::keeps_neutral_rgb`]).
    /// In an opacity mask they are gray samples, whose brightness masks: black in four inks is not fully black.
    pub(super) fn keeps_neutral_rgb(&self) -> bool {
        self.out.keeps_neutral_rgb() && self.image_left_out.is_none()
    }

    /// Where the pixels of image `im` come from as it is drawn now. A mask counts no conversions, keeps no
    /// neutral RGB and has no spot plates, so its image is not the page's.
    fn image_source(&self, im: &ImageObject) -> ImageSource {
        let converted = self.convert && (self.doc.color_mode == vectorcraft_doc::ColorMode::Cmyk || self.out.keeps_neutral_rgb());
        if (self.image_left_out.is_some() && converted) || self.leaves_plates_out(im) {
            ImageSource::OpacityMask(im.key.clone())
        } else {
            ImageSource::Placed(im.key.clone())
        }
    }

    /// Whether `im` is an image of ink plates in an opacity mask, which shows none of them
    /// ([`Self::separated_plate_eligibility`]).
    fn leaves_plates_out(&self, im: &ImageObject) -> bool {
        self.image_left_out.is_some() && self.doc.image_blob(im).is_some_and(ImageBlob::is_separated)
    }

    /// Image `im` placed `size` points wide and high, resampled and compressed as the Compression
    /// settings say ([`crate::images::recode`], [`crate::images::recode_cmyk`] for CMYK images);
    /// cached by key (and size when images are resampled). The image object's `extras` say how its
    /// pixels show: unless [`vectorcraft_doc::NodeExtras::pixelated`] (and with the export's own
    /// setting), viewers may smooth it, and a CMYK image's inks are read as [`Self::ink_reading`]
    /// says. `None`, with [`UNDECODED`] among the warnings, for an image that is missing, can't be
    /// decoded or is in [`Self::left_out`]; `None`, with [`UNCONVERTED`], for one whose colors the
    /// Output settings convert but that can only be written in its own
    /// ([`crate::images::Recoded::unconverted`]), or [`UNCONVERTED_NO_MEMORY`] for one whose inks
    /// there isn't enough memory for; a print job in sRGB ([`Self::plain_rgb`]) writes that one as it
    /// is, with [`OWN_COLORS`]. An image of more pixels than are written
    /// ([`crate::images::MAX_EMBED_PIXELS`]) is written scaled down, with
    /// [`scaled_down`] among the warnings, and is `None`, with [`too_large`], when it can't be. An
    /// image the memory budget refuses is `None`, with [`over_budget`], whether it was being
    /// recoded or decoded to be written as it is ([`embed_or_refusal`]); neither a too large nor a
    /// refused image is written as it is instead.
    fn load_image(&mut self, im: &vectorcraft_doc::ImageObject, size: (f64, f64), extras: &NodeExtras) -> Option<Image> {
        let key = im.key.as_str();
        let c = self.compression;
        let interpolate = !extras.pixelated && self.interpolate;
        let inks = self.ink_reading(extras);
        let cache = ImageKey { inks, ..self.image_key(self.image_source(im), size, interpolate) };
        if let Some(i) = self.images.get(&cache) {
            return i.clone();
        }
        let doc = self.doc;
        let blob = doc.image_blob(im).filter(|_| !self.left_out.contains(key));
        let plates_lost = match blob.map_or(Ok(None), |blob| self.separated_image(blob, None, size, interpolate)) {
            Ok(Some((img, _))) => {
                self.images.insert(cache, Some(img.clone()));
                return Some(img);
            }
            Ok(None) => None,
            Err(warning) => Some(warning),
        };
        let out = self.out.clone();
        let profiles = out.source_profiles();
        let then = out.converts_tagged_pixels().then_some(&*out);
        let grey = out.converts_grey_images();
        let to_srgb = out.image_srgb_intent().map(|intent| crate::images::ToSrgb { intent, sixteen_bit: self.sixteen_bit, then, grey });
        // The warning for an image left out because its colors weren't converted.
        let mut unconverted = None;
        let mut no_memory = false;
        let mut budget_refused = None;
        let mut oversize = None;
        let img = doc.image_blob(im).filter(|_| !self.left_out.contains(key)).and_then(|blob| {
            let cmyk_image = blob.is_cmyk();
            // RGB images of a CMYK document go to CMYK only with a CMYK destination; grey ones stay
            // grey ([`crate::images::recode`]).
            let rgb_in_cmyk = !cmyk_image
                && self.convert
                && self.image_left_out.is_none()
                && doc.color_mode == vectorcraft_doc::ColorMode::Cmyk
                && !crate::images::is_grey(&blob.bytes);
            let to_cmyk = matches!(out.pixels(), Some(crate::output::Pixels::Cmyk(_)));
            let r = if cmyk_image {
                out.recode_cmyk_image(blob, size, c, interpolate, None, inks)
            } else {
                crate::images::recode(
                    &blob.bytes,
                    size,
                    c,
                    interpolate,
                    out.pixels(),
                    crate::images::ImageOutput { profiles, to_srgb, sixteen_bit: self.sixteen_bit, keeps_rgb: self.keeps_neutral_rgb() },
                )
            };
            no_memory = r.no_memory;
            budget_refused = r.budget_refused;
            oversize = r.oversize;
            let keep_original = budget_refused.is_none() && oversize.is_none();
            let left_unconverted = r.unconverted && budget_refused.is_none();
            // The image as it is, when the budget allows the decoding that takes; a refusal is
            // reported as one, like the recoder's.
            let mut embed_warning = None;
            let mut original = |profiles| match embed_or_refusal(blob, interpolate, self.sixteen_bit, profiles, |w| embed_warning = Some(w)) {
                Ok(img) => Some(img),
                Err(refused) => {
                    budget_refused = refused;
                    None
                }
            };
            if left_unconverted {
                let own = (keep_original && (self.plain_rgb || !r.no_memory)).then(|| original(profiles)).flatten();
                // A print job in sRGB draws the image in its own colors.
                if self.plain_rgb && own.is_some() {
                    for w in [Some(OWN_COLORS), embed_warning].into_iter().flatten() {
                        self.warn(w);
                    }
                    return own;
                }
                // The source image would be written in its own colors: it is left out, with a
                // warning that names the memory it lacked, or the conversion when it could have
                // been written.
                unconverted = if r.no_memory { Some(UNCONVERTED_NO_MEMORY) } else { own.is_some().then_some(UNCONVERTED) };
                return None;
            }
            // An RGB image of a CMYK document is counted once it is written: converted when the
            // recoded image goes to CMYK, kept when it is written in RGB, as it is or recoded.
            let converted = to_cmyk && r.image.is_some();
            let img = r.image.or_else(|| keep_original.then(|| original(r.fallback_profiles.unwrap_or(profiles))).flatten());
            if rgb_in_cmyk && img.is_some() {
                let set = if converted { &mut self.rgb_in_cmyk.converted } else { &mut self.rgb_in_cmyk.kept };
                set.insert(key.to_string());
            }
            // An image left out gets the warning below instead.
            let warnings = [plates_lost.map(Cow::Borrowed), r.warning.map(Cow::Borrowed), r.note, embed_warning.map(Cow::Borrowed)];
            for w in warnings.into_iter().flatten().filter(|_| img.is_some()) {
                self.warn(w);
            }
            img
        });
        if let Some(source) = budget_refused {
            self.warn(over_budget(source));
        } else if let Some(warning) = unconverted {
            self.warn(warning);
        } else if let Some(source) = oversize {
            self.warn(img.as_ref().map_or_else(|| too_large(source), |i| scaled_down(source, i.size())));
        } else if img.is_none() {
            self.warn(UNDECODED);
        }
        self.lacks_inks |= no_memory && self.draws_visibly();
        // Not cached without its inks until that is noted for the page.
        if !no_memory || self.draws_visibly() {
            self.images.insert(cache, img.clone());
        }
        img
    }

    /// How the inks of a CMYK image are read whose object has `extras`. While opacity mask art is
    /// written, they are not separated again as those of the page are
    /// ([`crate::output::ColorOut::separate_images`]): masks keep their source colors. Where the
    /// Output settings convert CMYK images, an RGB document's image with
    /// [`vectorcraft_doc::NodeExtras::embedded_profile`] is read through the profile it embeds, as
    /// the canvas shows it; a CMYK document shows every image through its own profile.
    fn ink_reading(&self, extras: &NodeExtras) -> InkReading {
        InkReading {
            keep_inks: self.image_left_out.is_some() && self.out.separates_cmyk_images(),
            own_profile: extras.embedded_profile && self.doc.color_mode != vectorcraft_doc::ColorMode::Cmyk && self.out.converts_cmyk_images(),
        }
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
    /// with the `extras` of `im`'s object as there. With `retain_alpha`, the result includes the
    /// written soft mask when it has a sample below 255.
    pub(super) fn masked_image(
        &mut self,
        im: &vectorcraft_doc::ImageObject,
        shown: &vectorcraft_doc::ImageObject,
        m: &vectorcraft_doc::OpacityMask,
        extras: &NodeExtras,
        retain_alpha: bool,
    ) -> Option<(Image, WrittenAlpha)> {
        let mi = self.grid_mask_source(im, m)?;
        let mi = &*mi;
        let size = self.image_size(shown);
        let interpolate = !extras.pixelated && self.interpolate;
        let plateless = self.leaves_plates_out(im);
        let source = ImageSource::Masked { key: im.key.clone(), shown: shown.key.clone(), mask: mi.key.clone(), clip: m.clip, plateless };
        let inks = self.ink_reading(extras);
        let cache = ImageKey { inks, ..self.image_key(source, size, interpolate) };
        if let Some(i) = self.images.get(&cache) {
            if i.is_none() || !retain_alpha {
                return i.clone().map(|i| (i, None));
            }
            if let Some(a) = self.mask_alphas.get(&cache) {
                return i.clone().map(|i| (i, a.clone()));
            }
            // An earlier undistorted use cached the image without alpha for seam checks.
        }
        let doc = self.doc;
        // Pixels a color mask shows that are not CMYK carry the hidden colors as their alpha.
        let shown_blob = doc.image_blob(shown);
        let (source, hidden) = match shown_blob {
            Some(b) if shown.key != im.key && !b.is_cmyk() => (doc.image_blob(im), Some(b)),
            b => (b, None),
        };
        let mut shown_instead = false;
        let img = source.filter(|b| b.is_cmyk()).and_then(|blob| {
            let mut alpha = crate::images::mask_alpha(doc.image_blob(mi)?, im.width, im.height, m.clip)?;
            if let Some(hidden) = hidden {
                let shown_alpha = crate::images::image_alpha(hidden, im.width, im.height)?;
                for (a, s) in alpha.iter_mut().zip(shown_alpha) {
                    *a = ((u32::from(*a) * u32::from(s) + 127) / 255) as u8;
                }
            }
            let retained = |written: WrittenAlpha| written.filter(|(_, _, a)| retain_alpha && a.iter().any(|v| *v < 255));
            let plates_lost = match self.separated_image(blob, Some(&alpha), size, interpolate) {
                Ok(Some((image, written))) => return Some((image, retained(written))),
                Ok(None) => None,
                Err(warning) => Some(warning),
            };
            let shows = alpha.iter().any(|a| *a > 0);
            let r = self.out.recode_cmyk_image(blob, size, self.compression, interpolate, Some(alpha), inks);
            // The shown RGB pixels are used instead of the inks. Without a color mask the image is
            // loaded again by itself, which reports the memory it lacks.
            shown_instead = shows && hidden.is_some() && (r.no_memory || r.warning == Some(CMYK_KEPT_NO_MEMORY));
            if r.image.is_some() {
                for w in [plates_lost.map(Cow::Borrowed), r.warning.map(Cow::Borrowed), r.note].into_iter().flatten() {
                    self.warn(w);
                }
            }
            r.image.map(|i| (i, retained(r.written_alpha)))
        });
        if shown_instead {
            // A colorized image is drawn from the shown pixels anyway.
            let colorized = matches!(extras.colorize.as_deref(), Some(Paint::Solid { .. })) && hidden.is_some_and(|b| b.takes_colorize());
            if !colorized {
                self.lacks_inks |= self.draws_visibly();
                self.warn(CMYK_SHOWN_NO_MEMORY);
            }
            // Not cached until reported for the page: another object can show the image there in its
            // own colors.
            if colorized || !self.draws_visibly() {
                return None;
            }
        }
        if retain_alpha && let Some((_, a)) = &img {
            self.mask_alphas.insert(cache.clone(), a.clone());
        }
        self.images.insert(cache, img.as_ref().map(|(i, _)| i.clone()));
        img
    }

    /// Whether the corners line up for a pixel mask. A separated PSD needs a mask around all of its inks.
    pub(super) fn shares_mask_grid(&self, n: &Node, im: &ImageObject, m: &OpacityMask) -> bool {
        n.image_quad() == m.art.image_quad() && !self.doc.image_blob(im).is_some_and(ImageBlob::is_psd_separated)
    }

    /// The image that supplies pixels for a mask on the same grid.
    fn grid_mask_source<'m>(&self, im: &ImageObject, m: &'m OpacityMask) -> Option<std::borrow::Cow<'m, ImageObject>> {
        let art = &m.art;
        let NodeKind::Image(mi) = &art.kind else { return None };
        let shown = self.doc.shown_image(art, mi);
        let plain =
            art.opacity >= 1.0 && art.blend == BlendMode::Normal && art.extras().mask.is_none() && !art.appearance.effects.iter().any(|e| e.visible);
        (!m.invert && plain && (shown.xf, shown.width, shown.height) == (im.xf, im.width, im.height)).then_some(shown)
    }

    /// Checks whether a distorted image can carry the mask in its pixels before decoding either image.
    pub(super) fn can_mask_distorted_image(&self, n: &Node, m: &OpacityMask) -> bool {
        let NodeKind::Image(im) = &n.kind else { return false };
        if !n.is_distorted_image() || !self.shares_mask_grid(n, im, m) {
            return false;
        }
        let shown = self.doc.shown_image(n, im);
        let Some(blob) = self.doc.image_blob(&shown) else { return false };
        let source = if shown.key != im.key && !blob.is_cmyk() { self.doc.image_blob(im) } else { Some(blob) };
        source.is_some_and(ImageBlob::is_cmyk)
            && self.grid_mask_source(im, m).is_some_and(|mi| self.doc.image_blob(&mi).is_some_and(|mask| !mask.is_cmyk()))
    }

    /// [`Self::masked_image`] of image `im` of node `n`. A distorted image's is resampled for the
    /// size every piece of its mesh shares ([`Self::warp_image_size`]), since each piece draws this
    /// one image; its expanded art, whose pieces were measured, is left in `expanded` for drawing.
    pub(super) fn node_masked_image(
        &mut self,
        n: &Node,
        im: &vectorcraft_doc::ImageObject,
        m: &vectorcraft_doc::OpacityMask,
        expanded: &mut Option<Node>,
    ) -> Option<(Image, WrittenAlpha)> {
        // A color-masked image keeps the colors it hides hidden.
        let shown = self.doc.shown_image(n, im);
        if !n.is_distorted_image() {
            return self.masked_image(im, &shown, m, n.extras(), false);
        }
        let g = expanded.insert(vectorcraft_effects::expand_live_deep_placed(self.doc, n, self.tile_placement));
        let pieces = g.children().and_then(|c| c.first()).map_or(&[][..], |art| vectorcraft_doc::image_quad::distorted_pieces(art));
        let shared =
            self.warp_image_size(pieces).map(|s| SharedSize { key: shown.key.clone(), width: shown.width, height: shown.height, size: s.size });
        let outer = shared.map(|w| self.warp_size.replace(w));
        let img = self.masked_image(im, &shown, m, n.extras(), true);
        if let Some(outer) = outer {
            self.warp_size = outer;
        }
        img
    }

    /// Draw image `im`, whose object has `extras`: `img` when given (its pixels already written),
    /// else as it is loaded ([`Self::load_image`]).
    pub(super) fn image(&mut self, s: &mut Surface, im: &vectorcraft_doc::ImageObject, img: Option<Image>, extras: &NodeExtras) {
        // An image placed or sized beyond [`MAX_COORD`] is left out.
        let pixels = Rect::new(0.0, 0.0, im.width.max(1).into(), im.height.max(1).into());
        let placed = im.xf.transform_rect_bbox(pixels);
        if !writable(s, im.xf, pixels) {
            if self.left_out_of_mask(s, placed) {
                self.warn(UNWRITABLE_IMAGE);
            }
            return;
        }
        let Some(img) = img.or_else(|| self.load_image(im, self.image_size(im), extras)) else {
            self.left_out_of_mask(s, placed);
            return;
        };
        let Some(size) = Size::from_wh(im.width.max(1) as f32, im.height.max(1) as f32) else {
            if self.left_out_of_mask(s, placed) {
                self.warn(UNWRITABLE_IMAGE);
            }
            return;
        };
        s.push_transform(&xf(im.xf));
        s.draw_image(img, size);
        s.pop();
    }

    /// The key of the image made from `source` for `size`; `interpolate` is whether viewers may
    /// smooth it, the export's own setting included.
    fn image_key(&self, source: ImageSource, size: (f64, f64), interpolate: bool) -> ImageKey {
        let size = self.downsampled().then(|| format!("{:.3}x{:.3}", size.0, size.1));
        ImageKey { source, size, pixelated: !interpolate && self.interpolate, inks: InkReading::default() }
    }

    /// Whether the Compression settings resample any kind of image.
    pub(super) fn downsampled(&self) -> bool {
        let c = self.compression;
        [c.color.downsample, c.gray.downsample, c.mono.downsample].iter().any(|d| *d != crate::Downsample::None)
    }

    /// The size image `im` is resampled for: [`Self::warp_image_size`]'s while the pieces of a
    /// mesh-warped image of the same pixels are written, else the size it is placed at.
    fn image_size(&self, im: &vectorcraft_doc::ImageObject) -> (f64, f64) {
        match &self.warp_size {
            Some(w) if (w.key.as_str(), w.width, w.height) == (im.key.as_str(), im.width, im.height) => w.size,
            _ => placed_size(im, self.tile_placement),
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
            let im = self.doc.shown_image(n, im);
            let (w, h) = placed_size(&im, self.tile_placement);
            match &mut shared {
                Some(s) if (s.key.as_str(), s.width, s.height) == (im.key.as_str(), im.width, im.height) => {
                    s.size = (s.size.0.max(w), s.size.1.max(h));
                }
                Some(_) => return None,
                None => shared = Some(SharedSize { key: im.key.clone(), width: im.width, height: im.height, size: (w, h) }),
            }
        }
        shared.filter(|s| s.size.0.is_finite() && s.size.1.is_finite() && s.size.0 > 0.0 && s.size.1 > 0.0)
    }
}

/// The image that the pieces of a distorted image draw while they are written, when its opacity
/// mask is its own pixel grid ([`Exporter::masked_image`]).
pub(super) struct PieceImage {
    /// The key of the image as it is shown.
    pub(super) key: String,
    /// The image written with the mask as its alpha.
    pub(super) image: Image,
    /// The soft mask written into `image`.
    pub(super) alpha: WrittenAlpha,
}

impl PieceImage {
    /// The soft mask written into the image, for deciding how the pieces overlap; `None` when it
    /// is opaque everywhere.
    pub(super) fn piece_alpha(&self) -> Option<vectorcraft_effects::PieceAlpha<'_>> {
        let (width, height, alpha) = self.alpha.as_ref()?;
        Some(vectorcraft_effects::PieceAlpha { key: &self.key, width: *width, height: *height, alpha: alpha.as_slice() })
    }
}

/// The size the pixels of image `key` (`width` × `height` pixels) are resampled for while the
/// pieces of a mesh-warped image are written ([`Exporter::warp_image_size`]).
pub(super) struct SharedSize {
    key: String,
    width: u32,
    height: u32,
    size: (f64, f64),
}

/// The size image `im` is placed at: its pixel grid's sides through its transform, then `placement`.
fn placed_size(im: &vectorcraft_doc::ImageObject, placement: craft_geom::Affine) -> (f64, f64) {
    let [a, b, c, d, ..] = (placement * im.xf).as_coeffs();
    (im.width as f64 * a.hypot(b), im.height as f64 * c.hypot(d))
}

/// Does PNG `bytes` have 16 bits a sample: the bit depth of its IHDR chunk, which follows the
/// signature?
#[cfg(test)]
pub(super) fn png_16_bit(bytes: &[u8]) -> bool {
    bytes.get(12..16) == Some(b"IHDR".as_slice()) && bytes.get(24) == Some(&16)
}

/// [`embed_or_refusal`] without the reason it gives no image.
pub(super) fn embed(blob: &vectorcraft_doc::ImageBlob, interpolate: bool, sixteen_bit: bool, profiles: SourceProfiles) -> Option<Image> {
    embed_or_refusal(blob, interpolate, sixteen_bit, profiles, |_| {}).ok()
}

/// Image `blob` as it is: a JPEG through the PDF writer with its data unchanged; PNG, GIF, WebP and
/// other formats (a TIFF) decoded and packed within the shared image budget, with their 16-bit
/// samples when `sixteen_bit` allows them (PDF 1.5 and later, else at 8 bits) and, when `profiles`
/// keeps it (not in PDF/X-1a), the ICC profile they carry
/// ([`crate::images::decoded_image_or_refusal`]). When `profiles` doesn't keep it, an image that
/// carries a gray or RGB profile is written without it, and so is one whose gray or RGB profile is
/// malformed ([`crate::images::valid_icc`]). With [`SourceProfiles::Remove`], an image that
/// carries any profile is written without it, a JPEG without its `ICC_PROFILE` segments (decoded
/// and compressed with ZIP when those can't be taken out, with a call to `warn` on success).
/// A CMYK JPEG that needs this decoding must use the CMYK recoder to preserve its ink values.
/// `Err` with the size its header declares when the budget refuses
/// the decoding, and `Err` with `None` when the image can't be written.
/// Retained DeviceGray and DeviceRGB JPEGs use this profile policy with or without an opacity mask;
/// import preserves their embedded profiles so export can honor Keep, Remove, and Untag alike.
pub(super) fn embed_or_refusal(
    blob: &vectorcraft_doc::ImageBlob,
    interpolate: bool,
    sixteen_bit: bool,
    profiles: SourceProfiles,
    warn: impl FnOnce(&'static str),
) -> Result<Image, Option<(u32, u32)>> {
    // The header's size first: the writer's decoders allocate what it declares, and the encoded
    // bytes of an image that is far larger than any the app reads may be a few kilobytes. A PNG's,
    // JPEG's or GIF's size is read from its bytes, without a decoder that would copy its metadata.
    let size = crate::images::header_size(&blob.bytes);
    if size.is_some_and(|(w, h)| u64::from(w) * u64::from(h) > crate::images::max_embed_pixels()) {
        return Err(None);
    }
    // Only a JPEG's data is written without decoding it. The PDF writer decodes the pixels of the
    // other formats, so they are decoded within the budget instead, before a profile is read.
    if !matches!(blob.mime.as_str(), "image/jpeg" | "image/jpg") {
        return crate::images::decoded_image_or_refusal(&blob.bytes, interpolate, sixteen_bit, profiles);
    }
    let bytes = &blob.bytes;
    // The PDF writer keeps a gray or RGB image's ICC profile: unless `profiles` keeps it, or when
    // the profile is malformed, such a JPEG is written without its profile. The color space is read
    // from the header's bytes 16..20 even in a profile cut short, as the PDF writer reads it. With
    // `Remove`, a JPEG's `ICC_PROFILE` segments are taken out also when they don't make up a
    // profile the decoder reads.
    let remove = profiles == SourceProfiles::Remove;
    let invalid = profiles == SourceProfiles::Keep
        && crate::images::source_icc(bytes).is_some_and(|icc| match icc.get(16..20) {
            Some(space @ (b"GRAY" | b"RGB ")) => <[u8; 4]>::try_from(space).is_ok_and(|s| !crate::images::valid_icc(&icc, s)),
            _ => false,
        });
    let decode = || {
        if remove && blob.is_cmyk() {
            // CMYK lossless decoding already ran in the recoder. The generic decoder loses the inks.
            return Err(None);
        }
        crate::images::decoded_image_or_refusal(bytes, interpolate, sixteen_bit, profiles)
    };
    let direct = if profiles != SourceProfiles::Keep || invalid {
        let Some(data) = crate::images::jpeg_data(bytes, remove) else {
            return decode().inspect(|_| warn(JPEG_TO_ZIP));
        };
        Image::from_jpeg_with_icc(data.into(), None, interpolate).ok()
    } else {
        Image::from_jpeg(bytes.clone().into(), interpolate).ok()
    };
    direct.map_or_else(decode, Ok)
}

#[cfg(test)]
mod tests {
    use super::{Exporter, ImageSource, tinted_color_len};
    use craft_geom::Affine;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Document, ImageBlob, ImageObject, NodeExtras};

    /// The PDF writer holds the document's own bytes of a JPEG that is written as it is, not a copy.
    #[test]
    fn a_jpeg_written_as_it_is_shares_the_documents_bytes() {
        use super::SourceProfiles;
        let mut jpeg = vec![];
        let pixels = image::DynamicImage::ImageRgb8(image::RgbImage::new(8, 8));
        pixels.write_to(&mut std::io::Cursor::new(&mut jpeg), image::ImageFormat::Jpeg).unwrap();
        let blob = ImageBlob::new("image/jpeg", jpeg);
        for profiles in [SourceProfiles::Keep, SourceProfiles::Remove] {
            let image = super::embed(&blob, false, true, profiles).unwrap();
            assert!(std::sync::Arc::strong_count(&blob.bytes) > 1, "the written image has a copy of the bytes");
            drop(image);
        }
    }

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
    fn fallback_decoding_reserves_tiff_profiles_before_probing_them() {
        use super::SourceProfiles;
        use crate::images::{TEST_RECODE_BYTES, TEST_RECODE_PROFILE_READS};
        use image::ImageEncoder;
        let mut bytes = Vec::new();
        let mut encoder = image::codecs::tiff::TiffEncoder::new(std::io::Cursor::new(&mut bytes));
        encoder.set_icc_profile(vec![0; 1 << 20]).unwrap();
        encoder.write_image(&[60, 120, 200].repeat(16 * 16), 16, 16, image::ExtendedColorType::Rgb8).unwrap();
        let blob = ImageBlob::new("image/tiff", bytes);
        for (profiles, budget, writes) in
            [(SourceProfiles::Keep, 512 << 10, false), (SourceProfiles::Remove, 512 << 10, true), (SourceProfiles::Keep, 8 << 20, true)]
        {
            let before = TEST_RECODE_PROFILE_READS.get();
            let old = TEST_RECODE_BYTES.replace(budget);
            let image = super::embed(&blob, false, true, profiles);
            assert_eq!(TEST_RECODE_BYTES.replace(old), budget);
            assert_eq!(image.is_some(), writes);
            if !writes || profiles == SourceProfiles::Remove {
                assert_eq!(TEST_RECODE_PROFILE_READS.get(), before);
            }
        }
        let broken = ImageBlob::new("image/tiff", b"II*\0\0\0\0\0".to_vec());
        assert!(super::embed(&broken, false, true, SourceProfiles::Keep).is_none());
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
            assert!(exporter.colorized_image(&image, &paint, true, false, false, false).is_none(), "{key}");
            let source = ImageSource::Colorized {
                key: key.into(),
                paint: format!("{paint:?}"),
                overprint: false,
                opaque: false,
                preserved_stencil: false,
                ink_colors: exporter.ink_colors,
                as_shown: false,
            };
            let cache = exporter.image_key(source, (1.0, 1.0), true);
            assert!(matches!(exporter.images.get(&cache), Some(None)), "rejection for {key} was not cached");
            assert!(exporter.colorized_image(&image, &paint, true, false, false, false).is_none(), "second call for {key}");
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
            assert!(exporter.colorized_image(&image("pic", scale), &paint, true, false, false, false).is_some(), "colorized at {scale}");
            let art = vectorcraft_doc::Node::new(doc.layers[0].id, vectorcraft_doc::NodeKind::Image(Box::new(image("alpha", scale))));
            let mask = vectorcraft_doc::OpacityMask::new(art, true);
            let inks = image("inks", scale);
            assert!(exporter.masked_image(&inks, &inks, &mask, &NodeExtras::default(), false).is_some_and(|(_, a)| a.is_none()), "masked at {scale}");
        }
        assert_eq!(exporter.images.len(), 2, "{:?}", exporter.images.keys().collect::<Vec<_>>());
        assert!(exporter.mask_alphas.is_empty());
    }

    /// An image whose spot plates can't be read is written in its composite colors, with a warning about
    /// the plates. One that is left out, because its composite can't be read either, has only the warning
    /// for that.
    #[test]
    fn an_image_that_is_left_out_has_no_warning_about_its_spot_plates() {
        use super::{Node, NodeKind, PLATES_IN_PROCESS, PSD_PLATES_UNREAD, UNDECODED};
        use vectorcraft_doc::separated::{InkPlate, Separated};
        let paint = Paint::solid(Color::cmyk(0.0, 0.6, 1.0, 0.0));
        let plate = InkPlate { name: "Ink".into(), cmyk: [0.0, 0.6, 1.0, 0.0], data: vec![128, 0] };
        let plates = Separated::new(2, 1, vec![plate]).unwrap();
        let dcs = ImageBlob::separated_tiff(&plates, None, &[]).unwrap();
        let psd = ImageBlob::psd_separated_tiff(&plates, None, None, None).unwrap();
        for (image, lost) in [(dcs, PLATES_IN_PROCESS), (psd, PSD_PLATES_UNREAD)] {
            // The composite comes first in the file, then the plate.
            for (damaged, warning) in [(&[1][..], lost), (&[0, 1][..], UNDECODED)] {
                let mut doc = Document::new_with_mode(100.0, 100.0, vectorcraft_doc::ColorMode::Cmyk);
                doc.swatches.push(vectorcraft_color::Swatch { name: "Ink".into(), paint: paint.clone(), global: true, spot: true });
                let bytes = vectorcraft_testkit::tiff::with_damaged_strips(&image.bytes, damaged);
                doc.images.insert("plates".into(), ImageBlob::new("image/tiff", bytes));
                let (key, xf) = ("plates".into(), Affine::scale(20.0));
                let im = ImageObject { key, width: 2, height: 1, xf, link: None, placement: Default::default(), pixels: None };
                let n = Node::new(doc.alloc_id(), NodeKind::Image(Box::new(im)));
                doc.insert(doc.default_layer(), 0, n).unwrap();
                let out = crate::export_with_report(&doc, &crate::PdfOptions::default()).unwrap();
                assert_eq!(out.warnings, [warning], "damaged: {damaged:?}");
            }
        }
    }

    /// An image whose key holds another image's key and the marks of how that one is written is
    /// written with its own pixels.
    #[test]
    fn an_image_key_never_stands_for_another_image_written_another_way() {
        let gray = |width: u32, height: u32| {
            let mut png = vec![];
            image::GrayImage::from_pixel(width, height, image::Luma([90]))
                .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                .unwrap();
            ImageBlob::png(png)
        };
        let image = |key: &str, width: u32, height: u32| ImageObject {
            key: key.into(),
            width,
            height,
            xf: Affine::scale(10.0),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let paint = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let pixelated = "pic\u{0}pixelated".to_string();
        let colorized = format!("pic\u{0}{paint:?}");
        let masked = "inks\u{0}inks\u{0}pic\u{0}true".to_string();
        let mut doc = Document::new(100.0, 100.0);
        doc.images.insert("pic".into(), gray(2, 2));
        let inks = vectorcraft_doc::cmyk::Inks::new(2, 2, [0u8, 102, 255, 0].repeat(4)).unwrap();
        doc.images.insert("inks".into(), ImageBlob::cmyk_tiff(&inks).unwrap());
        for key in [&pixelated, &colorized, &masked] {
            doc.images.insert(key.clone(), gray(3, 1));
        }
        let settings = crate::PdfSettings::default();
        let mut exporter = Exporter::new(&doc, &settings);

        let (pic, inks) = (image("pic", 2, 2), image("inks", 2, 2));
        let size = |i: Option<super::Image>| i.map(|i| i.size());
        let (smooth, hard) = (NodeExtras::default(), NodeExtras { pixelated: true, ..NodeExtras::default() });
        assert_eq!(size(exporter.load_image(&pic, (20.0, 20.0), &hard)), Some((2, 2)));
        assert_eq!(size(exporter.colorized_image(&pic, &paint, true, false, false, false)), Some((2, 2)));
        let art = vectorcraft_doc::Node::new(doc.layers[0].id, vectorcraft_doc::NodeKind::Image(Box::new(pic)));
        let mask = vectorcraft_doc::OpacityMask::new(art, true);
        assert_eq!(size(exporter.masked_image(&inks, &inks, &mask, &smooth, false).map(|(i, _)| i)), Some((2, 2)));
        for key in [&pixelated, &colorized, &masked] {
            assert_eq!(size(exporter.load_image(&image(key, 3, 1), (30.0, 10.0), &smooth)), Some((3, 1)), "{key:?}");
            // The writer leaves an image it can't write out by this key.
            assert!(exporter.images.keys().any(|k| k.document_key() == Some(key.as_str())), "{key:?}");
        }
        assert_eq!(exporter.images.len(), 6);
    }

    #[test]
    fn tinted_color_rejects_oversized_and_overflowing_buffers() {
        let max = usize::try_from(vectorcraft_doc::MAX_RASTER_ALLOC).unwrap_or(usize::MAX);
        assert_eq!(tinted_color_len(4, max / 4), Some(max));
        assert_eq!(tinted_color_len(4, max / 4 + 1), None);
        assert_eq!(tinted_color_len(4, usize::MAX), None);
    }
}
