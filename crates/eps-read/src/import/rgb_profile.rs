//! Art read as sRGB numbers, put in the RGB profile the document is tagged with. The colors of a
//! tagged document's art are numbers in its profile, but a PDF's colors in calibrated RGB spaces
//! come in as sRGB numbers, and the pixels of an image without a profile are sRGB.

use std::io::Write;
use std::sync::Arc;
use vectorcraft_color::{Color, cms};
use vectorcraft_doc::inks::map_node_colors;
use vectorcraft_doc::{ColorMode, Document, ImageBlob, Node};
use vectorcraft_pdf::{IccDigest, RgbNumbers};

/// The bytes of a PNG file before its second chunk: the signature and the `IHDR` chunk.
const PNG_HEAD: usize = 33;

/// The RGB profile of a document in RGB, other than sRGB.
pub(super) struct RgbProfile {
    name: String,
    /// Of its bytes, when they are available.
    digest: Option<IccDigest>,
    cms: Arc<cms::Cms>,
}

impl RgbProfile {
    /// The profile `doc` is tagged with; `None` for a CMYK document, one without an RGB profile
    /// and one in sRGB, whose art needs no conversion.
    pub(super) fn of(doc: &Document) -> Option<Self> {
        let name = doc.color_profiles.rgb.as_deref().filter(|name| doc.color_mode == ColorMode::Rgb && *name != cms::SRGB)?;
        let digest = cms::icc_bytes(name).ok().map(|icc| IccDigest::of(&icc));
        Some(Self { name: name.to_string(), digest, cms: cms::for_document(Some(name), None) })
    }

    /// `f` with this profile as the active RGB space, as when a document tagged with it is drawn.
    pub(super) fn active_in<T>(&self, f: impl FnOnce() -> T) -> T {
        cms::with_active(self.cms.clone(), f)
    }

    /// `color`, whose RGB is sRGB numbers, in this profile. A color in another model stays as it is.
    fn of_srgb(&self, color: &Color) -> Color {
        let Color::Rgb { r, g, b } = *color else { return *color };
        self.cms.assumed_srgb_to_rgb([r, g, b]).map_or(*color, |[r, g, b]| Color::rgb(r, g, b))
    }

    /// Put the RGB colors of `node` and its subtree, the art of opacity masks included, in this
    /// profile: they take the numbers `numbers` has for them, those of the PDF they come from
    /// ([`vectorcraft_pdf::ImportReport::srgb_but`]), and the others are converted from sRGB.
    pub(super) fn convert(&self, node: &mut Node, numbers: &RgbNumbers) {
        map_node_colors(node, &mut |color, _| numbers.of(color, self.digest).unwrap_or_else(|| self.of_srgb(&numbers.moved_back(color))));
        self.convert_masks(node, numbers);
    }

    /// [`Self::convert`] the art of the opacity masks of `node` and its subtree.
    fn convert_masks(&self, node: &mut Node, numbers: &RgbNumbers) {
        if let Some(mask) = node.extras_if_any().and_then(|e| e.mask.as_mut()) {
            self.convert(Arc::make_mut(&mut mask.art), numbers);
        }
        for child in node.children_mut().into_iter().flatten() {
            self.convert_masks(Arc::make_mut(child), numbers);
        }
    }

    /// [`Self::convert`] the art of `page`, a PDF's pages. Its swatches stay as they are: they are
    /// its inks and the default ones.
    pub(super) fn convert_page(&self, page: &mut Document, numbers: &RgbNumbers) {
        for root in page.art_roots_mut() {
            self.convert(Arc::make_mut(root), numbers);
        }
    }

    /// The `iCCP` chunk that tags a PNG with this profile, at the size its header gives
    /// ([`cms::icc::sized`]); `None` when its bytes aren't available.
    pub(super) fn png_chunk(&self) -> Option<Vec<u8>> {
        let bytes = cms::icc_bytes(&self.name).ok()?;
        let icc = cms::icc::sized(&bytes);
        // The profile's name in the file, and compression method 0 (zlib).
        let mut data = b"iCCPdocument\0\0".to_vec();
        let mut zlib = flate2::write::ZlibEncoder::new(&mut data, flate2::Compression::default());
        zlib.write_all(&icc).ok()?;
        zlib.finish().ok()?;
        let mut crc = flate2::Crc::new();
        crc.update(&data);
        let mut chunk = u32::try_from(data.len() - 4).ok()?.to_be_bytes().to_vec();
        chunk.extend_from_slice(&data);
        chunk.extend_from_slice(&crc.sum().to_be_bytes());
        Some(chunk)
    }

    /// The image `blob`, 8-bit RGB pixels that are numbers in this profile, converted to sRGB, with
    /// its alpha channel as it is; `None` for other pixels and when the profile's bytes aren't
    /// available.
    pub(super) fn image_in_srgb(&self, blob: &ImageBlob) -> Option<ImageBlob> {
        use craft_image_codecs::{ChannelLayout, Image, SampleType};
        use image::DynamicImage;

        let bytes = cms::icc_bytes(&self.name).ok()?;
        let icc = cms::icc::sized(&bytes);
        let img = craft_image_codecs::decode(&blob.bytes).ok()?;
        let ((w, h), layout) = (img.dimensions(), img.layout());
        let pixels = match (layout, img.sample_type()) {
            (ChannelLayout::Rgb, SampleType::U8) => image::RgbImage::from_raw(w, h, img.into_data()).map(DynamicImage::ImageRgb8),
            (ChannelLayout::Rgba, SampleType::U8) => image::RgbaImage::from_raw(w, h, img.into_data()).map(DynamicImage::ImageRgba8),
            _ => None,
        }?;
        let pixels = vectorcraft_doc::source_icc::in_srgb(pixels, Some(&icc)).into_bytes();
        Some(ImageBlob::new("image/png", super::png(&Image::from_u8(w, h, layout, pixels).ok()?)?))
    }
}

/// The PNG image `blob`, which has no profile, with `chunk` ([`RgbProfile::png_chunk`]) after its
/// header, where the format puts it; `None` when it isn't a PNG.
pub(super) fn tagged(blob: &ImageBlob, chunk: &[u8]) -> Option<ImageBlob> {
    let (head, rest) = blob.bytes.split_at_checked(PNG_HEAD)?;
    if !head.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR") {
        return None;
    }
    Some(ImageBlob::new("image/png", [head, chunk, rest].concat()))
}
