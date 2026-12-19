//! Gray and RGB images whose file carries an ICC profile are drawn in sRGB, converted from that
//! profile ([`vectorcraft_doc::source_icc`]); images without one, or with a profile that can't be used, are
//! drawn from their samples as they are.

use super::*;
use vectorcraft_color::cms::{self, IccProfile, Intent};
use vectorcraft_doc::cmyk::jpeg_with_icc;
use vectorcraft_doc::{ImageBlob, ImageObject, NodeKind};

/// `w` × `h` pixels of one color, `samples` (one: gray, three: RGB), encoded as `format` and
/// tagged with ICC profile `icc` when given (a JPEG's is added afterwards, as PDF import adds it).
fn solid(format: craft_image_codecs::Format, w: u32, h: u32, samples: &[u8], icc: Option<&[u8]>) -> Vec<u8> {
    use craft_image_codecs::ChannelLayout as L;
    let layout = if samples.len() == 1 { L::Gray } else { L::Rgb };
    let px = samples.repeat(w as usize * h as usize);
    let jpeg = format == craft_image_codecs::Format::Jpeg;
    let img = craft_image_codecs::Image::from_u8(w, h, layout, px).unwrap().with_icc(icc.filter(|_| !jpeg).map(<[u8]>::to_vec));
    let opts = craft_image_codecs::EncodeOptions { jpeg_quality: 100, embed_icc: !jpeg, embed_metadata: false, ..Default::default() };
    let bytes = craft_image_codecs::encode(&img, format, &opts).unwrap();
    match icc.filter(|_| jpeg) {
        Some(icc) => jpeg_with_icc(&bytes, icc).unwrap(),
        None => bytes,
    }
}

fn jpeg(samples: &[u8], icc: Option<&[u8]>) -> Vec<u8> {
    solid(craft_image_codecs::Format::Jpeg, 2, 2, samples, icc)
}

fn wide_gamut() -> Vec<u8> {
    cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap().to_vec()
}

/// A gray ICC profile (version 2.1, display class, D50 white) whose tone curve is the gamma
/// `gamma` (u8Fixed8): 1.0 is `0x0100`. 192 bytes.
fn gray_profile(gamma: u16) -> Vec<u8> {
    let mut icc = vec![0u8; 192];
    icc[..4].copy_from_slice(&192u32.to_be_bytes());
    icc[8..12].copy_from_slice(&[2, 0x10, 0, 0]);
    icc[12..16].copy_from_slice(b"mntr");
    icc[16..20].copy_from_slice(b"GRAY");
    icc[20..24].copy_from_slice(b"XYZ ");
    icc[36..40].copy_from_slice(b"acsp");
    let d50 = [0x0000_F6D6u32, 0x0001_0000, 0x0000_D32D];
    for (i, v) in d50.iter().enumerate() {
        icc[68 + i * 4..72 + i * 4].copy_from_slice(&v.to_be_bytes());
    }
    icc[128..132].copy_from_slice(&2u32.to_be_bytes());
    for (i, (sig, at, len)) in [(b"kTRC", 156u32, 14u32), (b"wtpt", 172, 20)].into_iter().enumerate() {
        let e = 132 + i * 12;
        icc[e..e + 4].copy_from_slice(sig);
        icc[e + 4..e + 8].copy_from_slice(&at.to_be_bytes());
        icc[e + 8..e + 12].copy_from_slice(&len.to_be_bytes());
    }
    icc[156..160].copy_from_slice(b"curv");
    icc[164..168].copy_from_slice(&1u32.to_be_bytes());
    icc[168..170].copy_from_slice(&gamma.to_be_bytes());
    icc[172..176].copy_from_slice(b"XYZ ");
    for (i, v) in d50.iter().enumerate() {
        icc[180 + i * 4..184 + i * 4].copy_from_slice(&v.to_be_bytes());
    }
    icc
}

/// The color of the first pixel of `bytes` as the renderer decodes them.
fn drawn(bytes: &[u8]) -> [u8; 3] {
    let c = paint::decode_pixmap(bytes).expect("decoded").sample(0, 0);
    assert_eq!(c.a, 255, "opaque");
    [c.r, c.g, c.b]
}

/// `raw` samples (0 to 255) converted from ICC profile `icc` to sRGB by the CMS, as 8-bit values
/// (a gray sample as the mean of its sRGB values).
fn converted(icc: &[u8], raw: &[u8]) -> [u8; 3] {
    let p = IccProfile::from_bytes(None, icc).unwrap();
    let v: Vec<f32> = raw.iter().map(|&s| f32::from(s) / 255.0).collect();
    let rgb = p.to_srgb(&v, Intent::RelativeColorimetric).unwrap();
    let rgb = if raw.len() == 1 { [rgb.iter().sum::<f32>() / 3.0; 3] } else { rgb };
    rgb.map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8)
}

fn near(a: [u8; 3], b: [u8; 3]) -> bool {
    a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 1)
}

fn far(a: [u8; 3], b: [u8; 3]) -> bool {
    a.iter().zip(b).any(|(x, y)| x.abs_diff(y) > 8)
}

/// An RGB JPEG carrying a wide-gamut profile is drawn in sRGB as the CMS converts its samples, not
/// as its raw samples; one carrying sRGB, or no profile, is drawn from its samples unchanged.
#[test]
fn an_rgb_jpeg_is_drawn_in_srgb_from_its_profile() {
    let plain = jpeg(&[200, 60, 40], None);
    let raw = drawn(&plain);
    let want = converted(&wide_gamut(), &raw);
    assert!(far(want, raw), "the profile moves the color: {raw:?} -> {want:?}");
    let got = drawn(&jpeg(&[200, 60, 40], Some(&wide_gamut())));
    assert!(near(got, want), "drawn {got:?}, want {want:?} (raw {raw:?})");
    // Untagged: the samples as the decoder gives them.
    let samples = craft_image_codecs::decode_as(craft_image_codecs::Format::Jpeg, &plain).unwrap().to_rgba8();
    assert_eq!(raw.as_slice(), &samples[..3]);
    // Tagged sRGB: the same pixels as untagged, byte for byte.
    let srgb = jpeg(&[200, 60, 40], Some(&cms::icc_bytes(cms::SRGB).unwrap()));
    assert!(paint::decode_pixmap(&srgb).unwrap().data() == paint::decode_pixmap(&plain).unwrap().data(), "sRGB-tagged pixels unchanged");
}

/// A gray JPEG carrying a gray profile is drawn in sRGB from it, and stays gray.
#[test]
fn a_gray_jpeg_is_drawn_in_srgb_from_its_profile() {
    let linear = gray_profile(0x0100);
    let plain = jpeg(&[90], None);
    let raw = drawn(&plain);
    assert_eq!(raw[0], raw[2], "gray");
    let want = converted(&linear, &raw[..1]);
    assert!(far(want, raw), "the profile moves the level: {raw:?} -> {want:?}");
    let got = drawn(&jpeg(&[90], Some(&linear)));
    assert!(near(got, want), "drawn {got:?}, want {want:?} (raw {raw:?})");
    assert!(got[0] == got[1] && got[1] == got[2], "still gray: {got:?}");
}

/// A profile that is cut short, one whose contents the CMS can't read, and one of another color
/// space leave the samples as they are, without an error; a profile over the 16 MiB bound is not
/// used.
#[test]
fn an_unusable_profile_leaves_the_samples_as_they_are() {
    let wide = wide_gamut();
    let raw = drawn(&jpeg(&[200, 60, 40], None));
    let cut = &wide[..wide.len() / 2];
    assert_eq!(drawn(&jpeg(&[200, 60, 40], Some(cut))), raw, "cut short");
    let mut garbled = wide.clone();
    let table_end = 132 + 12 * u32::from_be_bytes(wide[128..132].try_into().unwrap()) as usize;
    garbled[table_end..].fill(0xFF);
    assert!(IccProfile::from_bytes(None, &garbled).is_err(), "the CMS refuses it");
    assert_eq!(drawn(&jpeg(&[200, 60, 40], Some(&garbled))), raw, "unreadable contents");
    let gray = gray_profile(0x0100);
    assert_eq!(drawn(&jpeg(&[200, 60, 40], Some(&gray))), raw, "a gray profile on RGB samples");
    let mut big = wide.clone();
    big.resize(vectorcraft_doc::cmyk::MAX_ICC + 1, 0);
    let len = big.len() as u32;
    big[..4].copy_from_slice(&len.to_be_bytes());
    assert!(vectorcraft_doc::source_icc::source_profile(Some(&wide), true).is_some(), "the profile itself is usable");
    assert!(vectorcraft_doc::source_icc::source_profile(Some(&big), true).is_none(), "over 16 MiB");
}

/// An image drawn twice is decoded once, and the pixels kept for the second render are the
/// converted ones.
#[test]
fn a_kept_image_keeps_its_converted_colors() {
    // A color no other test uses, since every test shares the store.
    let tagged = solid(craft_image_codecs::Format::Jpeg, 8, 8, &[190, 70, 55], Some(&wide_gamut()));
    let want = drawn(&tagged);
    assert!(far(want, drawn(&solid(craft_image_codecs::Format::Jpeg, 8, 8, &[190, 70, 55], None))), "converted");
    let mut d = Document::new(8.0, 8.0);
    d.images.insert("tagged".into(), ImageBlob::new("image/jpeg", tagged));
    let id = d.alloc_id();
    let im = ImageObject { key: "tagged".into(), width: 8, height: 8, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
    d.insert(Some(d.layers[0].id), 0, Node::new(id, NodeKind::Image(Box::new(im)))).unwrap();
    let opts = RenderOptions { smooth_images: false, ..Default::default() };
    let decodes = image_decodes();
    for pass in 0..2 {
        let p = Renderer::new().render(&d, 8, 8, Affine::IDENTITY, &opts).pixel(4, 4);
        assert!(near([p[0], p[1], p[2]], want), "pass {pass}: {p:?}, want {want:?}");
    }
    assert_eq!(image_decodes(), decodes + 1, "decoded once");
}

/// The pixels a checked image hands on ([`vectorcraft_doc::ImageBlob::checked_with_pixels`]),
/// kept with [`keep_decoded_image`], are the converted pixels a renderer decodes.
#[test]
fn checked_pixels_kept_for_the_renderer_are_converted() {
    let tagged = solid(craft_image_codecs::Format::Jpeg, 6, 5, &[185, 75, 50], Some(&wide_gamut()));
    let blob = ImageBlob::new("image/jpeg", tagged.clone());
    let (blob, decoded) = blob.checked_with_pixels(false).unwrap();
    assert!(keep_decoded_image(&blob, decoded.unwrap()));
    let key = blobs::blob_key(&blob).0;
    let kept = images::store().peek(&key).unwrap();
    let c = kept.sample(0, 0);
    let want = drawn(&tagged);
    assert!(far(want, drawn(&solid(craft_image_codecs::Format::Jpeg, 6, 5, &[185, 75, 50], None))), "converted");
    assert!(near([c.r, c.g, c.b], want), "kept {c:?}, want {want:?}");
}

/// Images past the decode allowance are converted as they are reduced: a PNG read a row at a time,
/// and a JPEG decoded whole and shrunk.
#[test]
fn reduced_images_are_converted_from_their_profile() {
    let wide = wide_gamut();
    // 607,500 bytes of RGB, 810,000 as RGBA: past 700,000, and read a row at a time.
    let png = solid(craft_image_codecs::Format::Png, 450, 450, &[200, 60, 40], Some(&wide));
    let pm = with_allowance(700_000, || paint::decode_pixmap(&png)).expect("decoded at reduced size");
    assert!(pm.width() < 450, "reduced");
    let c = pm.sample(10, 10);
    let want = converted(&wide, &[200, 60, 40]);
    assert!(far(want, [200, 60, 40]), "converted");
    assert!(near([c.r, c.g, c.b], want), "PNG rows {c:?}, want {want:?}");
    // 14,400 bytes of RGB, 19,200 as RGBA: past 16,000, decoded whole and shrunk.
    let jpeg = solid(craft_image_codecs::Format::Jpeg, 80, 60, &[200, 60, 40], Some(&wide));
    let raw = drawn(&solid(craft_image_codecs::Format::Jpeg, 80, 60, &[200, 60, 40], None));
    let pm = with_allowance(16_000, || paint::decode_pixmap(&jpeg)).expect("decoded at reduced size");
    assert!(pm.width() < 80, "reduced");
    let c = pm.sample(36, 27);
    let want = converted(&wide, &raw);
    assert!(near([c.r, c.g, c.b], want), "JPEG {c:?}, want {want:?}");
}

/// A 16-bit PNG read a row at a time is converted from its 16-bit samples, so a dark level that
/// its high byte alone would make black keeps its tone.
#[test]
fn a_reduced_16_bit_png_is_converted_before_it_loses_precision() {
    let linear = gray_profile(0x0100);
    let level = 255u16;
    let img = craft_image_codecs::Image::from_u16(450, 450, craft_image_codecs::ChannelLayout::Gray, &vec![level; 450 * 450]).unwrap();
    let opts = craft_image_codecs::EncodeOptions { embed_icc: true, ..Default::default() };
    let png = craft_image_codecs::encode(&img.with_icc(Some(linear.clone())), craft_image_codecs::Format::Png, &opts).unwrap();
    // 405,000 bytes of samples, 810,000 as RGBA: past 700,000, and read a row at a time.
    let pm = with_allowance(700_000, || paint::decode_pixmap(&png)).expect("decoded at reduced size");
    assert!(pm.width() < 450, "reduced");
    let c = pm.sample(10, 10);
    let p = IccProfile::from_bytes(None, &linear).unwrap();
    let rgb = p.to_srgb(&[f32::from(level) / 65_535.0], Intent::RelativeColorimetric).unwrap();
    let want = ((rgb.iter().sum::<f32>() / 3.0) * 255.0).round() as u8;
    assert!(want > 8, "the level is not black in sRGB: {want}");
    assert!(c.r.abs_diff(want) <= 1 && c.r == c.g && c.g == c.b, "{c:?}, want {want}");
}
