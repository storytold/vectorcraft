//! Gray and RGB JPEGs stay JPEGs from import to export: an ICC-based one carries its color
//! space's profile, and a masked one carries its mask as an opacity mask (#11368).

use std::sync::Arc;

use craft::pdf::syntax::Pdf;
use craft::pdf::syntax::object::{Array, Name, Object, Stream};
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
    let content: String = (0..placements).map(|i| format!("q 50 0 0 50 {} 10 cm /Im{} Do Q\n", 10 + 60 * i, i % images.len())).collect();
    pdf_with_content(images, extra, &content, "", "")
}

pub(crate) fn pdf_with_content(images: &[(String, Vec<u8>)], extra: &[Vec<u8>], content: &str, resources: &str, more_xobjects: &str) -> Vec<u8> {
    let xobjects: String = (0..images.len()).map(|i| format!("/Im{i} {} 0 R ", 5 + i)).collect();
    let mut objs = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 100] /Resources << /XObject << {xobjects}{more_xobjects} >> {resources} >> /Contents 4 0 R >>").into_bytes(),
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
    let mut found = Vec::new();
    for child in children {
        child.walk(&mut |n| {
            let NodeKind::Image(im) = &n.kind else { return };
            let mask = n.extras().mask.as_ref().map(|m| match &m.art.kind {
                NodeKind::Image(a) => &d.images[&a.key],
                other => panic!("mask art is an image: {other:?}"),
            });
            found.push((&d.images[&im.key], mask));
        });
    }
    found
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

fn assert_transfer_draws(nested: bool) {
    let profile = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap().to_vec();
    let invert = "/TR2 << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >> /TR /Identity";
    let resources = format!("/ExtGState << /Invert << {invert} >> >>");
    let mut extra = vec![profile_stream(3, &profile)];
    let (draw, more) = if nested {
        extra.push(stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Resources << /XObject << /Im0 5 0 R >> {resources} >>"),
            b"/Invert gs /Im0 Do",
        ));
        ("/Transferred Do", "/Transferred 7 0 R")
    } else {
        ("/Invert gs /Im0 Do", "")
    };
    let content = format!("q 50 0 0 50 10 10 cm {draw} Q q 50 0 0 50 70 10 cm /Im0 Do Q q 50 0 0 50 130 10 cm {draw} Q");
    let source =
        pdf_with_content(&[("/Width 2 /Height 2 /ColorSpace [/ICCBased 6 0 R]".to_string(), jpeg(2, 2, 3))], &extra, &content, &resources, more);
    let d = import(&source).unwrap();
    let got = images(&d);
    assert_eq!(got.len(), 3);
    assert!(got.iter().all(|(blob, _)| blob.mime == "image/png"));
    let rgba = |i: usize| craft_image_codecs::decode(&got[i].0.bytes).unwrap().to_rgba8();
    let (flipped, normal, repeated) = (rgba(0), rgba(1), rgba(2));
    assert!(normal.len() >= 4);
    let expected: Vec<_> = normal.as_chunks::<4>().0.iter().flat_map(|p| [255 - p[0], 255 - p[1], 255 - p[2], p[3]]).collect();
    assert_eq!(flipped, expected);
    assert_eq!(flipped, repeated);
}

#[test]
fn jpeg_color_state_transfer_functions_decode_each_draw() {
    assert_transfer_draws(false);
}

#[test]
fn jpeg_color_state_transfer_functions_in_forms_decode_each_draw() {
    assert_transfer_draws(true);
}

#[test]
fn jpeg_color_state_identity_and_restored_functions_keep_jpeg_data() {
    let profile = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap().to_vec();
    let source = pdf_with_content(
        &[("/Width 2 /Height 2 /ColorSpace [/ICCBased 6 0 R]".to_string(), jpeg(2, 2, 3))],
        &[profile_stream(3, &profile)],
        "q /Invert gs Q q 50 0 0 50 10 10 cm /Im0 Do Q /Reset gs q 50 0 0 50 70 10 cm /Im0 Do Q",
        "/ExtGState << /Invert << /TR2 << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >> >> /Reset << /TR2 /Identity /TR << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >> >> >>",
        "",
    );
    let d = import(&source).unwrap();
    let got = images(&d);
    assert_eq!(got.len(), 2);
    assert!(got.iter().all(|(blob, _)| blob.mime == "image/jpeg"));
    assert!(std::ptr::eq(got[0].0, got[1].0));
}

fn assert_skipped_save_transfer(saves: usize, settings: &str) {
    let profile = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap().to_vec();
    let content = format!("50 0 0 50 10 10 cm /Im0 Do {settings} {} /Invert gs Q /Im0 Do {}", "q ".repeat(saves), "Q ".repeat(saves - 1));
    let source = pdf_with_content(
        &[("/Width 2 /Height 2 /ColorSpace [/ICCBased 6 0 R]".to_string(), jpeg(2, 2, 3))],
        &[profile_stream(3, &profile)],
        &content,
        "/ExtGState << /Invert << /TR2 << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >> >> >>",
        "",
    );
    let d = import(&source).unwrap();
    let got = images(&d);
    assert_eq!(got.len(), 2);
    assert!(got.iter().all(|(blob, _)| blob.mime == "image/png"));
    let normal = craft_image_codecs::decode(&got[0].0.bytes).unwrap().to_rgba8();
    let inverted = craft_image_codecs::decode(&got[1].0.bytes).unwrap().to_rgba8();
    let expected: Vec<_> = normal.as_chunks::<4>().0.iter().flat_map(|p| [255 - p[0], 255 - p[1], 255 - p[2], p[3]]).collect();
    assert!(!expected.is_empty());
    assert_eq!(inverted, expected);
}

#[test]
fn jpeg_color_state_skipped_saves_at_count_limit_keep_the_transfer() {
    assert_skipped_save_transfer(4096, "");
}

#[test]
fn jpeg_color_state_skipped_saves_at_byte_limit_keep_the_transfer() {
    assert_skipped_save_transfer(2048, &"-100 -100 200 200 re W n ".repeat(65_536));
}

fn assert_default_scope(space: &str, channels: usize, profile: &[u8], default: &str) {
    let extra = [
        profile_stream(channels as u8, profile),
        stream("/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8", &[255, 128, 255, 128]),
        stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Resources << /XObject << /Im0 5 0 R >> /ColorSpace << /{default} [/ICCBased 6 0 R] >> >>"
            ),
            b"/Im0 Do",
        ),
    ];
    let color = jpeg(2, 2, channels);
    let dict = format!("/Width 2 /Height 2 /ColorSpace /{space} /SMask 7 0 R");
    let source = pdf_with_content(
        &[(dict.clone(), color.clone())],
        &extra,
        "q 50 0 0 50 10 10 cm /Scoped Do Q q 50 0 0 50 70 10 cm /Im0 Do Q q 50 0 0 50 130 10 cm /Scoped Do Q",
        "",
        "/Scoped 8 0 R",
    );
    let d = import(&source).unwrap();
    let got = images(&d);
    assert_eq!(got.len(), 3);
    assert_eq!([got[0].0.mime.as_str(), got[1].0.mime.as_str(), got[2].0.mime.as_str()], ["image/png", "image/jpeg", "image/png"]);
    let decode = if channels == 1 { "/Decode [0 1]" } else { "/Decode [0 1 0 1 0 1]" };
    let control = pdf_with_content(&[(format!("{dict} {decode}"), color)], &extra, "q 50 0 0 50 10 10 cm /Scoped Do Q", "", "/Scoped 8 0 R");
    let control = import(&control).unwrap();
    let expected = images(&control);
    assert_eq!(expected.len(), 1);
    let rgba = |blob: &ImageBlob| craft_image_codecs::decode(&blob.bytes).unwrap().to_rgba8();
    let first = rgba(got[0].0);
    assert!(!first.is_empty());
    assert_eq!(first, rgba(expected[0].0));
    assert_eq!(first, rgba(got[2].0));
}

#[test]
fn jpeg_color_state_default_rgb_replacements_stay_in_scope() {
    let profile = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap().to_vec();
    assert_default_scope("DeviceRGB", 3, &profile, "DefaultRGB");
}

#[test]
fn jpeg_color_state_default_gray_replacements_stay_in_scope() {
    let profile = cms::icc_bytes(cms::GRAY).unwrap().to_vec();
    assert_default_scope("DeviceGray", 1, &profile, "DefaultGray");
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
fn retained_device_jpeg_profiles_follow_export_settings_with_and_without_masks() {
    use vectorcraft_doc::cmyk::{jpeg_with_icc, jpeg_without_icc};

    for (space, channels, profile_name) in [("DeviceRGB", 3, cms::WIDE_GAMUT_RGB), ("DeviceGray", 1, cms::GRAY)] {
        let profile = cms::icc_bytes(profile_name).unwrap().to_vec();
        let mut malformed = profile.clone();
        malformed[36..40].fill(0);
        let plain = jpeg(2, 2, channels);
        for (name, icc, valid) in [("tagged", Some(&profile), true), ("untagged", None, false), ("malformed", Some(&malformed), false)] {
            let bytes = icc.map_or_else(|| plain.clone(), |p| jpeg_with_icc(&plain, p).unwrap());
            let dict = format!("/Width 2 /Height 2 /ColorSpace /{space}");
            for mask in ["", "/SMask 6 0 R"] {
                let source = pdf_with_images(
                    &[(format!("{dict} {mask}"), bytes.clone())],
                    &[stream("/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8", &[255, 128, 255, 128])],
                );
                let d = import(&source).unwrap();
                let got = images(&d);
                assert_eq!(got.len(), 1);
                assert!(got.iter().all(|(blob, _)| blob.mime == "image/jpeg" && blob.bytes.as_slice() == bytes.as_slice()));
                assert_eq!(got[0].1.is_some(), !mask.is_empty());
                for compatibility in ["1.4", "1.5"] {
                    for remove in [false, true] {
                        let what = format!("{space}, {name}, mask={mask}, PDF {compatibility}, remove={remove}");
                        // These generated profiles need a compatible output setting to retain their ICC tags.
                        let settings = if remove {
                            serde_json::json!({"compatibility": compatibility, "output": {"profiles": "none"}})
                        } else {
                            serde_json::json!({"compatibility": compatibility})
                        };
                        let options = PdfOptions { settings: serde_json::from_value(settings).unwrap(), ..Default::default() };
                        let out = export_with_report(&d, &options).unwrap();
                        assert!(out.warnings.is_empty(), "{what}: {:?}", out.warnings);
                        let pdf = Pdf::new(Arc::new(out.bytes)).unwrap();
                        let jpegs: Vec<_> = pdf
                            .objects()
                            .into_iter()
                            .filter_map(|o| match o {
                                Object::Stream(s) if s.dict().get::<Name<'_>>(b"Filter").is_some_and(|n| n.as_ref() == b"DCTDecode") => Some(s),
                                _ => None,
                            })
                            .collect();
                        assert!(!jpegs.is_empty(), "{space}, {name}: JPEG data survives export");
                        let expected = if remove { jpeg_without_icc(&bytes).unwrap() } else { bytes.clone() };
                        for s in jpegs {
                            assert_eq!(s.raw_data().as_ref(), expected.as_slice(), "{what}");
                            if valid && !remove && compatibility == "1.5" {
                                let cs = s
                                    .dict()
                                    .get::<Array<'_>>(b"ColorSpace")
                                    .unwrap_or_else(|| panic!("{what}: {:?}", s.dict().get::<Object<'_>>(b"ColorSpace")));
                                let mut it = cs.flex_iter();
                                assert_eq!(it.next::<Name<'_>>().unwrap().as_ref(), b"ICCBased");
                                assert_eq!(it.next::<Stream<'_>>().unwrap().decoded().unwrap().as_ref(), profile.as_slice());
                            } else {
                                assert_eq!(s.dict().get::<Name<'_>>(b"ColorSpace").unwrap().as_ref(), space.as_bytes());
                            }
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn rgb_and_gray_jpegs_report_zip_when_profile_stripping_fails() {
    for (space, channels, profile_name) in [("DeviceRGB", 3, cms::WIDE_GAMUT_RGB), ("DeviceGray", 1, cms::GRAY)] {
        let profile = cms::icc_bytes(profile_name).unwrap();
        let mut bytes = vectorcraft_doc::cmyk::jpeg_with_icc(&jpeg(8, 8, channels), &profile).unwrap();
        let marker = bytes.windows(12).position(|data| data == b"ICC_PROFILE\0").unwrap();
        bytes.splice(marker - 4..marker - 4, [0, 0, 0]);
        let pdf = pdf_with_images(&[(format!("/Width 8 /Height 8 /ColorSpace /{space}"), bytes.clone())], &[]);
        let doc = import(&pdf).unwrap();
        assert_eq!(images(&doc)[0].0.bytes.as_slice(), bytes.as_slice());

        for (profiles, filter, warns) in [("none", "FlateDecode", true), ("default", "DCTDecode", false)] {
            let settings = serde_json::json!({
                "compression": {"color": {"compression": "jpeg"}, "gray": {"compression": "jpeg"}},
                "output": {"profiles": profiles},
            });
            let options = PdfOptions { settings: serde_json::from_value(settings).unwrap(), ..Default::default() };
            let out = export_with_report(&doc, &options).unwrap();
            assert_eq!(written_filters(&out.bytes), [filter], "{space}, {profiles}");
            assert_eq!(out.warnings.iter().any(|w| w.contains("ZIP instead of JPEG")), warns, "{space}, {profiles}: {:?}", out.warnings);
        }
    }
}

#[test]
fn untagged_padded_rgb_and_gray_jpegs_keep_their_original_dct_data() {
    for (space, channels) in [("DeviceRGB", 3), ("DeviceGray", 1)] {
        let mut bytes = jpeg(8, 8, channels);
        let first = 4 + usize::from(u16::from_be_bytes(bytes[4..6].try_into().unwrap()));
        bytes.splice(first..first, [0, 0, 0]);
        let pdf = pdf_with_images(&[(format!("/Width 8 /Height 8 /ColorSpace /{space}"), bytes.clone())], &[]);
        let doc = import(&pdf).unwrap();
        assert_eq!(images(&doc)[0].0.bytes.as_slice(), bytes.as_slice());
        let settings = serde_json::json!({"output": {"profiles": "none"}});
        let options = PdfOptions { settings: serde_json::from_value(settings).unwrap(), ..Default::default() };
        let out = export_with_report(&doc, &options).unwrap();
        assert_eq!(written_filters(&out.bytes), ["DCTDecode"], "{space}");
        let pdf = Pdf::new(Arc::new(out.bytes)).unwrap();
        assert!(pdf.objects().into_iter().any(|o| matches!(o, Object::Stream(s) if s.raw_data().as_ref() == bytes.as_slice())), "{space}");
        assert!(out.warnings.is_empty(), "{space}: {:?}", out.warnings);
    }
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
