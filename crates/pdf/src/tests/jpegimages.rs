//! Gray and RGB JPEGs stay JPEGs from import to export: an ICC-based one carries its color
//! space's profile, and a masked one carries its mask as an opacity mask (#11368).

use std::sync::Arc;

use craft::pdf::syntax::Pdf;
use craft::pdf::syntax::object::{Name, Object, Stream};
use vectorcraft_color::cms;
use vectorcraft_doc::{Document, ImageBlob, NodeKind};

use crate::*;

/// `w` × `h` pixels of photo-like noise with `n` components a pixel (1 gray, 3 RGB) as a JPEG.
pub(crate) fn jpeg(w: u32, h: u32, n: usize) -> Vec<u8> {
    let mut seed = 0x2545_f491_u32;
    let px: Vec<u8> = (0..w as usize * h as usize * n)
        .map(|i| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            ((i / n % w as usize) as u32 * 3 + (seed >> 26)) as u8
        })
        .collect();
    let layout = if n == 1 { craft_image_codecs::ChannelLayout::Gray } else { craft_image_codecs::ChannelLayout::Rgb };
    let img = craft_image_codecs::Image::from_u8(w, h, layout, px).unwrap();
    let opts = craft_image_codecs::EncodeOptions { jpeg_quality: 85, embed_icc: false, embed_metadata: false, ..Default::default() };
    craft_image_codecs::encode(&img, craft_image_codecs::Format::Jpeg, &opts).unwrap()
}

pub(crate) fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut s = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
    s.extend_from_slice(data);
    s.extend_from_slice(b"\nendstream");
    s
}

/// A 300 × 100 pt page drawing image XObjects `images` (dictionary entries after the type, stream
/// data), 50 pt wide each: objects 5…, then the `extra` objects.
fn pdf_with_images(images: &[(String, Vec<u8>)], extra: &[Vec<u8>]) -> Vec<u8> {
    pdf_with_placements(images, extra, images.len())
}

pub(crate) fn pdf_with_placements(images: &[(String, Vec<u8>)], extra: &[Vec<u8>], placements: usize) -> Vec<u8> {
    let xobjects: String = (0..images.len()).map(|i| format!("/Im{i} {} 0 R ", 5 + i)).collect();
    let content: String = (0..placements).map(|i| format!("q 50 0 0 50 {} 10 cm /Im{} Do Q\n", 10 + 60 * i, i % images.len())).collect();
    let mut objs = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 100] /Resources << /XObject << {xobjects}>> >> /Contents 4 0 R >>").into_bytes(),
        stream("", content.as_bytes()),
    ];
    for (dict, data) in images {
        objs.push(stream(&format!("/Type /XObject /Subtype /Image /BitsPerComponent 8 /Filter /DCTDecode {dict}"), data));
    }
    objs.extend_from_slice(extra);
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut at = vec![];
    for (i, o) in objs.iter().enumerate() {
        at.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend_from_slice(o);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for a in at {
        out.extend_from_slice(format!("{a:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).as_bytes());
    out
}

/// A profile stream of `n` components holding `icc`.
fn profile_stream(n: u8, icc: &[u8]) -> Vec<u8> {
    stream(&format!("/N {n}"), icc)
}

/// Each image of `d` in paint order: its blob, and its opacity mask's blob.
fn images(d: &Document) -> Vec<(&ImageBlob, Option<&ImageBlob>)> {
    let NodeKind::Layer { children, .. } = &d.layers[0].kind else { panic!("a layer") };
    children
        .iter()
        .filter_map(|n| {
            let NodeKind::Image(im) = &n.kind else { return None };
            let mask = n.extras().mask.as_ref().map(|m| match &m.art.kind {
                NodeKind::Image(a) => &d.images[&a.key],
                other => panic!("mask art is an image: {other:?}"),
            });
            Some((&d.images[&im.key], mask))
        })
        .collect()
}

/// The filters of the image XObjects of `pdf` that aren't soft masks.
fn written_filters(pdf: &[u8]) -> Vec<String> {
    let file = Pdf::new(Arc::new(pdf.to_vec())).unwrap();
    let smasks: Vec<_> = file
        .objects()
        .into_iter()
        .filter_map(|o| match o {
            Object::Stream(s) => s.dict().get::<Stream<'_>>(b"SMask").and_then(|m| m.dict().obj_id()),
            _ => None,
        })
        .collect();
    file.objects()
        .into_iter()
        .filter_map(|o| match o {
            Object::Stream(s)
                if s.dict().get::<Name<'_>>(b"Subtype").is_some_and(|n| n.as_ref() == b"Image")
                    && !s.dict().obj_id().is_some_and(|id| smasks.contains(&id)) =>
            {
                Some(s.dict().get::<Name<'_>>(b"Filter").map(|n| n.as_str().to_string()).unwrap_or_default())
            }
            _ => None,
        })
        .collect()
}

#[test]
fn repeated_jpeg_placements_reuse_the_retained_bytes_and_move_the_mask() {
    let rgb = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap().to_vec();
    let source_images = [("/Width 2 /Height 2 /ColorSpace [/ICCBased 6 0 R] /SMask 7 0 R".to_string(), jpeg(2, 2, 3))];
    let source = pdf_with_placements(
        &source_images,
        &[
            profile_stream(3, &rgb),
            stream("/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8", &[255, 128, 255, 128]),
        ],
        3,
    );
    crate::import_image::TEST_JPEG_READS.set(0);
    let d = crate::import::read(&source, &ImportOptions::default()).unwrap().document;
    let reads = crate::import_image::TEST_JPEG_READS.get();
    let got = images(&d);
    assert_eq!(got.len(), 3);
    assert_eq!(reads, source_images.len(), "each distinct JPEG is read once across all placements");
    assert!(got.iter().all(|(blob, mask)| blob.mime == "image/jpeg" && mask.is_some()));
    assert!(got.windows(2).all(|pair| std::ptr::eq(pair[0].0, pair[1].0)));
    let NodeKind::Layer { children, .. } = &d.layers[0].kind else { panic!("a layer") };
    let positions: Vec<_> = children
        .iter()
        .filter_map(|n| {
            let NodeKind::Image(im) = &n.extras().mask.as_ref()?.art.kind else { return None };
            Some(im.xf.translation().x)
        })
        .collect();
    assert_eq!(positions.len(), got.len());
    assert!(positions.len() >= 2);
    assert!(positions.windows(2).all(|pair| pair[1] > pair[0]), "{positions:?}");
}

#[test]
fn an_opaque_mask_keeps_the_jpeg_without_an_opacity_mask() {
    let color = jpeg(2, 2, 3);
    let source = pdf_with_images(
        &[("/Width 2 /Height 2 /ColorSpace /DeviceRGB /SMask 6 0 R".to_string(), color)],
        &[stream("/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8", &[255; 4])],
    );
    let r = import_with_report(&source, &ImportOptions::default()).unwrap();
    let got = images(&r.document);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].0.mime, "image/jpeg");
    assert!(got[0].1.is_none());
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
}

#[test]
fn icc_based_jpegs_stay_jpegs_carrying_their_profile() {
    let rgb = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap().to_vec();
    let gray = cms::icc_bytes(cms::GRAY).unwrap().to_vec();
    let (color, mono) = (jpeg(64, 32, 3), jpeg(64, 32, 1));
    let dict = |space: &str| format!("/Width 64 /Height 32 /ColorSpace {space}");
    // Objects 5 and 6 are the images, 7 and 8 the profiles.
    let source = pdf_with_images(
        &[(dict("[/ICCBased 7 0 R]"), color.clone()), (dict("[/ICCBased 8 0 R]"), mono.clone())],
        &[profile_stream(3, &rgb), profile_stream(1, &gray)],
    );
    let r = import_with_report(&source, &ImportOptions::default()).unwrap();
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let got = images(&r.document);
    assert_eq!(got.len(), 2);
    let scan = |b: &[u8]| vectorcraft_doc::cmyk::jpeg_without_icc(b).unwrap();
    for ((blob, mask), (src, icc)) in got.iter().zip([(&color, &rgb), (&mono, &gray)]) {
        assert_eq!(blob.mime, "image/jpeg");
        assert!(mask.is_none());
        assert!(scan(&blob.bytes) == scan(src), "the JPEG's data as it is");
        assert_eq!(crate::images::source_icc(&blob.bytes).as_ref(), Some(icc), "the color space's profile");
    }
}

#[test]
fn an_icc_based_jpeg_is_saved_as_jpeg_near_its_source_size() {
    let rgb = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap().to_vec();
    // Two photos, objects 5 and 6, in one profile, object 7.
    let source = pdf_with_images(
        &[
            ("/Width 256 /Height 256 /ColorSpace [/ICCBased 7 0 R]".to_string(), jpeg(256, 256, 3)),
            ("/Width 200 /Height 256 /ColorSpace [/ICCBased 7 0 R]".to_string(), jpeg(200, 256, 3)),
        ],
        &[profile_stream(3, &rgb)],
    );
    let d = import(&source).unwrap();
    let out = export_with_report(&d, &PdfOptions::default()).unwrap();
    assert_eq!(written_filters(&out.bytes), ["DCTDecode", "DCTDecode"]);
    assert!(out.bytes.len() < source.len() * 3 / 2, "{} bytes saved from {}", out.bytes.len(), source.len());
}

#[test]
fn a_masked_jpeg_stays_a_jpeg_with_its_mask_as_an_opacity_mask() {
    let color = jpeg(2, 2, 3);
    // Object 7 is image 1's soft mask, object 8 a soft mask with Matte for image 2.
    let smask = |more: &str| {
        stream(
            &format!("/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8 {more}"),
            &[255, 128, 255, 128],
        )
    };
    let source = pdf_with_images(
        &[
            ("/Width 2 /Height 2 /ColorSpace /DeviceRGB /SMask 7 0 R".to_string(), color.clone()),
            ("/Width 2 /Height 2 /ColorSpace /DeviceRGB /SMask 8 0 R".to_string(), color.clone()),
        ],
        &[smask(""), smask("/Matte [0 0 0]")],
    );
    let r = import_with_report(&source, &ImportOptions::default()).unwrap();
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let got = images(&r.document);
    assert_eq!(got.len(), 2);
    let (blob, mask) = got[0];
    assert_eq!((blob.mime.as_str(), blob.bytes.as_slice()), ("image/jpeg", color.as_slice()), "the JPEG as it is");
    let mask = craft_image_codecs::decode(&mask.expect("an opacity mask").bytes).unwrap().to_rgba8();
    let alpha: Vec<u8> = mask.as_chunks::<4>().0.iter().map(|p| p[0]).collect();
    assert_eq!(alpha, [255, 128, 255, 128], "the mask's values");
    // Colors premultiplied by a Matte are decoded: the image opens with its alpha.
    assert_eq!(got[1].0.mime, "image/png");
}

#[test]
fn a_calibrated_jpeg_or_one_whose_profile_or_frame_doesnt_fit_its_color_space_is_decoded() {
    let color = jpeg(4, 4, 3);
    let rgb = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap().to_vec();
    let mut lab = rgb.clone();
    lab[16..20].copy_from_slice(b"Lab ");
    // Objects 5 to 9 are the images, 10 the profile.
    let source = pdf_with_images(
        &[
            // A three-component space whose profile isn't an RGB one.
            ("/Width 4 /Height 4 /ColorSpace [/ICCBased 10 0 R]".to_string(), color.clone()),
            // A gray space over a JPEG of three components.
            ("/Width 4 /Height 4 /ColorSpace /DeviceGray".to_string(), color.clone()),
            // A Decode array inverting the samples.
            ("/Width 4 /Height 4 /ColorSpace /DeviceRGB /Decode [1 0 1 0 1 0]".to_string(), color.clone()),
            // A calibrated space, whose samples only the decoder maps to RGB.
            ("/Width 4 /Height 4 /ColorSpace [/CalRGB << /WhitePoint [0.9505 1 1.089] /Gamma [1.8 1.8 1.8] >>]".to_string(), color.clone()),
            // Samples coded without the YCbCr transform a JPEG file of three components implies.
            ("/Width 4 /Height 4 /ColorSpace /DeviceRGB /DecodeParms << /ColorTransform 0 >>".to_string(), color),
        ],
        &[profile_stream(3, &lab)],
    );
    let d = import(&source).unwrap();
    let got = images(&d);
    assert_eq!(got.len(), 5);
    assert!(got.iter().all(|(b, _)| b.mime == "image/png"), "{:?}", got.iter().map(|(b, _)| &b.mime).collect::<Vec<_>>());
}
