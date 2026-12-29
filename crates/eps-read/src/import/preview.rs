//! The previews an EPS file carries for apps that don't read PostScript, opened when its
//! PostScript can't be: a TIFF image or a Windows metafile behind the binary header, or an EPSI
//! bitmap in comments, stretched over the page.

use craft_geom::{Affine, Rect};
use vectorcraft_doc::source::SourceError;
use vectorcraft_doc::{Document, ImageBlob, ImageObject, Node, NodeKind};

use crate::file::EpsFile;

/// A preview's document and how the user is told about it.
pub(super) struct Preview {
    pub document: Document,
    /// What was opened instead ("its preview was placed instead, …").
    pub what: &'static str,
}

/// The best preview of `file` over `frame`: the TIFF image, else the metafile's vectors, else the EPSI
/// bitmap.
pub(super) fn preview(file: &EpsFile<'_>, frame: Rect) -> Result<Option<Preview>, SourceError> {
    const IMAGE: &str = "its preview was placed instead, at screen resolution";
    if let Some(document) = file.tiff()?.and_then(|tiff| tiff_rgba(&tiff)).and_then(|img| image_doc(img, frame)) {
        return Ok(Some(Preview { document, what: IMAGE }));
    }
    if let Some(document) = file.metafile()?.and_then(|wmf| metafile_doc(&wmf, frame)) {
        return Ok(Some(Preview { document, what: "its Windows metafile preview was opened instead, which may simplify the art" }));
    }
    Ok(file.with_bitmap(epsi)?.and_then(|img| image_doc(img, frame)).map(|document| Preview { document, what: IMAGE }))
}

/// Most pixels a TIFF preview may have: its RGBA copy is four bytes each besides the decoded image.
const MAX_PREVIEW_PIXELS: u64 = 1 << 26;

/// A TIFF preview as RGBA, the page the shared decoder picks. When that page is a palette with an
/// alpha sample, the colors are read by [`crate::tiff::palette_rgba`]: other apps' EPS previews
/// tag that alpha as associated (`ExtraSamples` 1) while their colormap holds the colors as shown,
/// and the shared decoder would brighten them.
fn tiff_rgba(tiff: &[u8]) -> Option<image::RgbaImage> {
    let mut opts = craft_image_codecs::DecodeOptions::default();
    opts.limits.max_pixels = MAX_PREVIEW_PIXELS;
    match craft_image_codecs::decode_as_with(craft_image_codecs::Format::Tiff, tiff, &opts) {
        Ok(img) => {
            let size = img.dimensions();
            match palette_page(tiff, true).filter(|(stored, o)| upright_size(stored, *o) == size) {
                Some((stored, o)) => {
                    drop(img);
                    upright(stored, o)
                }
                None => image::RgbaImage::from_raw(img.width(), img.height(), img.to_rgba8()),
            }
        }
        Err(craft_image_codecs::CodecError::LimitExceeded(_)) => None,
        Err(_) => palette_page(tiff, false).and_then(|(stored, o)| upright(stored, o)).or_else(|| crate::tiff::palette_rgba(tiff, None, false)),
    }
}

/// The palette image of the page the shared decoder opens (the TIFF's default page) as stored, and
/// that page's `Orientation`; with `alpha_only`, only a palette with an alpha sample. `None` for
/// anything else.
fn palette_page(tiff: &[u8], alpha_only: bool) -> Option<(image::RgbaImage, u16)> {
    let info = craft_image_codecs::tiff_info(tiff).ok()?;
    let index = info.default_page()?;
    let at = usize::try_from(info.pages.get(index)?.ifd_offset).ok()?;
    let stored = crate::tiff::palette_rgba(tiff, Some(at), alpha_only)?;
    Some((stored, craft_image_codecs::tiff_page_orientation(tiff, index)))
}

/// The size of `stored` turned upright for orientation `o`: width and height swap for 5 to 8.
fn upright_size(stored: &image::RgbaImage, o: u16) -> (u32, u32) {
    let (w, h) = stored.dimensions();
    if (5..=8).contains(&o) { (h, w) } else { (w, h) }
}

/// `stored` turned upright for orientation `o`, as the shared decoder turns a page.
fn upright(stored: image::RgbaImage, o: u16) -> Option<image::RgbaImage> {
    let (w, h) = stored.dimensions();
    let raw =
        craft_image_codecs::Image::from_raw(w, h, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, stored.into_raw())
            .ok()?
            .oriented(o)
            .ok()?;
    let (w, h) = raw.dimensions();
    image::RgbaImage::from_raw(w, h, raw.into_data())
}

/// A document of `frame`'s size showing `img` stretched over it.
fn image_doc(img: image::RgbaImage, frame: Rect) -> Option<Document> {
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    let raw = craft_image_codecs::Image::from_raw(w, h, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, img.into_raw())
        .ok()?;
    let png = super::png(&raw)?;
    let mut doc = Document::new(frame.width(), frame.height());
    let blob = ImageBlob::new("image/png", png);
    let key = blob.content_key();
    doc.images.insert(key.clone(), blob);
    let xf = Affine::scale_non_uniform(frame.width() / f64::from(w), frame.height() / f64::from(h));
    let mut n = Node::new(
        doc.alloc_id(),
        NodeKind::Image(Box::new(ImageObject { key, width: w, height: h, xf, link: None, placement: Default::default(), pixels: None })),
    );
    n.name = Some("Preview".into());
    // Document::new supplies the synthetic page layer.
    std::sync::Arc::make_mut(doc.layers.first_mut()?).extras_mut().auto_layer_name = Some(1);
    let layer = doc.layers.first().map(|l| l.id)?;
    doc.insert(Some(layer), 0, n).ok()?;
    Some(doc)
}

/// A document of `frame`'s size with the metafile's art stretched from its picture frame over it.
fn metafile_doc(wmf: &[u8], frame: Rect) -> Option<Document> {
    let mut doc = vectorcraft_metafile::import_to_scale(wmf).ok()?.document;
    let from = doc.artboards.first()?.rect;
    if from.width() <= 0.0 || from.height() <= 0.0 {
        return None;
    }
    let a = Affine::translate(frame.origin().to_vec2())
        * Affine::scale_non_uniform(frame.width() / from.width(), frame.height() / from.height())
        * Affine::translate(-from.origin().to_vec2());
    // The metafile reader creates one wrapper layer for the imported picture.
    // Its named objects remain untouched.
    if let Some(layer) = doc.layers.first_mut()
        && layer.name.as_deref() == Some("Layer 1")
    {
        std::sync::Arc::make_mut(layer).extras_mut().auto_layer_name = Some(1);
    }
    let scaling = vectorcraft_doc::Scaling { strokes: true, patterns: true, ..Default::default() };
    for layer in &mut doc.layers {
        let layer = std::sync::Arc::make_mut(layer);
        for n in layer.children_mut().into_iter().flatten() {
            std::sync::Arc::make_mut(n).transform(a, scaling);
        }
        layer.keep_strokes_in_range();
    }
    if let Some(board) = doc.artboards.first_mut() {
        board.rect = frame;
    }
    doc.recenter_canvas();
    doc.layers.iter().any(|l| l.children().is_some_and(|c| !c.is_empty())).then_some(doc)
}

/// The EPSI preview in `ps`'s comments (`%%BeginPreview: width height depth lines`, hex rows,
/// 0 white and the largest value black).
/// The shared decoder intentionally tolerates blank preview lines and CR-only line endings;
/// unlike the former local parser, neither changes the decoded samples.
fn epsi(ps: &[u8]) -> Option<image::RgbaImage> {
    let bitmap = craft_eps::epsi(ps)?;
    let rgba = bitmap.gray.into_iter().flat_map(|g| [g, g, g, 255]).collect();
    image::RgbaImage::from_raw(bitmap.width, bitmap.height, rgba)
}

#[cfg(test)]
mod tests {
    use super::{Rect, epsi, metafile_doc};
    use crate::import::tests_generators::wmf_rectangle_with;

    /// A metafile preview's strokes are kept within the range a document takes at the size of the
    /// page the preview is stretched over: a pen of 1 inch on a picture of 1 inch, less than the
    /// picture's diagonal, the widest a metafile's strokes come in.
    #[test]
    fn a_stretched_metafile_previews_strokes_are_kept_in_range() {
        let max = vectorcraft_doc::MAX_COORD;
        // CreatePenIndirect: a solid black pen 1,000 units wide, 1,000 to the inch.
        let wmf = wmf_rectangle_with(1000, vec![0x02FA, 0, 1000, 0, 0, 0]);
        for (stretch, want) in [(2.0, 144.0), (60_000.0, max)] {
            let doc = metafile_doc(&wmf, Rect::new(0.0, 0.0, 72.0 * stretch, 72.0 * stretch)).unwrap();
            let mut widths = vec![];
            doc.walk(|n| widths.extend(n.appearance.stroke().map(|st| st.width)));
            let [width] = widths[..] else { panic!("one stroke: {widths:?}") };
            assert!((width - want).abs() < 0.01, "{stretch}: {width}");
        }
    }

    /// Dashes past the range at the picture's own size that the preview's scale brings into it are
    /// the picture's dashes scaled. The dashed pen is 20,000 units wide, one unit to the inch, so
    /// its dashes, 3 times its width, are 4,320,000 points, and the page is a quarter of the
    /// picture's size.
    #[test]
    fn a_shrunk_metafile_previews_dashes_are_scaled_before_they_are_kept_in_range() {
        // CreatePenIndirect: a dashed black pen.
        let wmf = wmf_rectangle_with(1, vec![0x02FA, 1, 20_000, 0, 0, 0]);
        let doc = metafile_doc(&wmf, Rect::new(0.0, 0.0, 18_000.0, 18_000.0)).unwrap();
        let mut dashes = vec![];
        doc.walk(|n| dashes.extend(n.appearance.stroke().and_then(|st| st.dash.clone()).map(|d| d.pattern)));
        let [dash] = &dashes[..] else { panic!("one dashed stroke: {dashes:?}") };
        assert!(dash.len() == 2 && (dash[0] - 1_080_000.0).abs() < 1.0 && (dash[1] - 360_000.0).abs() < 1.0, "{dash:?}");
    }

    #[test]
    fn shared_epsi_depths_keep_row_padding_and_opaque_grayscale() {
        for (depth, row, gray) in [(1, "40", [255, 0, 255]), (2, "18", [255, 170, 85]), (4, "05a0", [255, 170, 85]), (8, "0055aa", [255, 170, 85])] {
            let source = format!("%%BeginPreview: 3 2 {depth} 2\n% {row}\n% {row}\n%%EndPreview\n");
            let image = epsi(source.as_bytes()).expect("ordinary EPSI preview");
            assert_eq!(image.dimensions(), (3, 2));
            let expected: Vec<u8> = gray.into_iter().cycle().take(6).flat_map(|g| [g, g, g, 255]).collect();
            assert_eq!(image.as_raw(), &expected, "depth {depth}");
        }
    }

    #[test]
    fn shared_epsi_intentionally_accepts_blank_and_cr_only_lines() {
        let ordinary = "%%BeginPreview: 3 2 2 2\n% 18\n% e4\n%%EndPreview\n";
        let expected = epsi(ordinary.as_bytes()).expect("ordinary preview");
        for source in [ordinary.replace('\n', "\r"), ordinary.replace("% e4", "\n% e4")] {
            let image = epsi(source.as_bytes()).expect("documented shared decoder tolerance");
            assert_eq!(image, expected);
        }
        let gray = [255, 170, 85, 0, 85, 170];
        let rgba: Vec<u8> = gray.into_iter().flat_map(|g| [g, g, g, 255]).collect();
        assert_eq!(expected.as_raw(), &rgba);
    }
}
