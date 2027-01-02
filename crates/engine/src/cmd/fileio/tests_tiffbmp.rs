//! TIFF, BMP and Targa export through `document.export`: the options reach the files, impossible
//! ones are refused, and the files open again; Targa files, and BMP and PNG files by their other
//! extensions, open and place.

use super::*;
use serde_json::{Value, json};

include!("../../tests/support/cmd/fileio/tests_tiffbmp.rs");

/// A TIFF's first directory: tag → (type, count, value or offset), in the file's byte order.
fn tags(f: &[u8]) -> std::collections::HashMap<u16, (u16, u32, u32)> {
    let big = &f[..2] == b"MM";
    let u16_at = |at: usize| {
        let b = [f[at], f[at + 1]];
        if big { u16::from_be_bytes(b) } else { u16::from_le_bytes(b) }
    };
    let u32_at = |at: usize| {
        let b = f[at..at + 4].try_into().unwrap();
        if big { u32::from_be_bytes(b) } else { u32::from_le_bytes(b) }
    };
    let dir = u32_at(4) as usize;
    (0..u16_at(dir) as usize)
        .map(|i| {
            let e = dir + 2 + i * 12;
            let (ty, count) = (u16_at(e + 2), u32_at(e + 4));
            // A lone SHORT sits in the first half of the value field.
            let value = if ty == 3 && count == 1 { u32::from(u16_at(e + 8)) } else { u32_at(e + 8) };
            (u16_at(e), (ty, count, value))
        })
        .collect()
}

#[test]
fn tiff_options_reach_the_file() {
    let mut s = session();
    let tiff = |s: &mut Session, p: Value| export(s, merge(json!({"format": "tiff"}), p));
    let rgb = tiff(&mut s, json!({}));
    assert_eq!(&rgb[..4], b"II*\0", "little-endian by default");
    let t = tags(&rgb);
    assert_eq!((t[&259].2, t[&262].2, t[&277].2), (5, 2, 4), "LZW, RGB, an alpha channel for the transparent corner");
    assert!(t.contains_key(&34675), "the sRGB profile");
    let img = image::load_from_memory_with_format(&rgb, image::ImageFormat::Tiff).unwrap().to_rgba8();
    assert_eq!(img.dimensions(), (60, 40));
    assert_eq!(img.get_pixel(5, 5).0[3], 0, "transparent where nothing is drawn");
    let black = img.get_pixel(40, 20).0;
    assert!(black[3] == 255 && black[0] < 80, "{black:?}");

    let mm = tiff(&mut s, json!({"byteOrder": "big", "lzw": false, "embedIcc": false, "background": "white", "ppi": 300}));
    assert_eq!(&mm[..4], b"MM\0*");
    let t = tags(&mm);
    assert_eq!((t[&259].2, t[&277].2, t[&296].2), (1, 3, 2), "uncompressed, opaque RGB, inches");
    assert!(!t.contains_key(&34675));
    let x_res = t[&282].2 as usize;
    assert_eq!(&mm[x_res..x_res + 8], [300u32.to_be_bytes(), 1u32.to_be_bytes()].concat(), "300/1 ppi");
    assert!(tiff(&mut s, json!({"background": "white"})).len() < mm.len() / 3 * 4, "LZW is smaller");

    // CMYK: four samples of ink; the black rectangle is black ink alone, the rest no ink.
    let cmyk = tiff(&mut s, json!({"colorModel": "cmyk", "lzw": false}));
    let t = tags(&cmyk);
    assert_eq!((t[&262].2, t[&277].2, t[&332].2), (5, 4, 1));
    let strip = t[&273];
    let first = if strip.1 == 1 { strip.2 } else { u32::from_le_bytes(cmyk[strip.2 as usize..][..4].try_into().unwrap()) } as usize;
    let px = |x: usize, y: usize| &cmyk[first + (y * 60 + x) * 4..][..4];
    assert_eq!((px(40, 0), px(5, 0)), (&[0, 0, 0, 255][..], &[0, 0, 0, 0][..]));

    let gray = tiff(&mut s, json!({"colorModel": "gray"}));
    assert_eq!((tags(&gray)[&262].2, tags(&gray)[&277].2), (1, 1), "grey, no alpha");
    assert!(s.execute("document.export", &json!({"format": "tiff", "byteOrder": "middle"})).is_err());
    // The file opens again.
    let r = s.execute("document.open", &json!({"name": "back.tif", "dataBase64": vectorcraft_format::base64_encode(&mm)})).unwrap();
    assert_eq!(r["format"], "tiff");
    for file in [&cmyk, &gray, &rgb] {
        s.execute("document.open", &json!({"name": "back.tif", "dataBase64": vectorcraft_format::base64_encode(file)})).unwrap();
    }
}

/// A grayscale TIFF can be wider than the renderer draws in one piece (#11078): art past that
/// width is where the page has it. The other color models keep the limit, and say what it is.
#[test]
fn a_gray_tiff_can_be_wider_than_one_render() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 1000, "height": 4})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 990, "y": 0, "width": 5, "height": 4})).unwrap();
    // 40 pixels a point.
    let options = |model: &str| json!({"format": "tiff", "ppi": 2880, "colorModel": model});
    let file = export(&mut s, options("gray"));
    let img = craft_image_codecs::decode_as(craft_image_codecs::Format::Tiff, &file).unwrap();
    assert_eq!((img.width(), img.height()), (40_000, 160));
    let row = &img.data()[80 * 40_000..][..40_000];
    assert_eq!(row.iter().position(|v| *v != 255), Some(39_600), "nothing is drawn before the rectangle");
    assert_eq!(row.iter().rposition(|v| *v != 255), Some(39_799), "nothing is drawn after it");
    assert_eq!(row.iter().filter(|v| **v < 80).count(), 200, "the rectangle is dark from edge to edge");
    for model in ["rgb", "cmyk"] {
        let e = s.execute("document.export", &options(model)).unwrap_err().to_string();
        assert!(e.contains("32768 pixels per side"), "{model}: {e}");
    }
}

#[test]
fn bmp_options_reach_the_file() {
    let mut s = session();
    let bmp = |s: &mut Session, p: Value| export(s, merge(json!({"format": "bmp"}), p));
    let bits = |f: &[u8]| u16::from_le_bytes([f[28], f[29]]);
    let plain = bmp(&mut s, json!({}));
    assert_eq!((&plain[..2], bits(&plain)), (&b"BM"[..], 24));
    for depth in [1, 4, 8, 16, 32] {
        assert_eq!(bits(&bmp(&mut s, json!({"depth": depth}))), depth);
    }
    let rle = bmp(&mut s, json!({"depth": 8, "rle": true}));
    assert_eq!(u32::from_le_bytes(rle[30..34].try_into().unwrap()), 1, "RLE8");
    let flipped = bmp(&mut s, json!({"flipRows": true}));
    assert_eq!(i32::from_le_bytes(flipped[22..26].try_into().unwrap()), -40, "top-down rows");
    let os2 = bmp(&mut s, json!({"fileFormat": "os2", "depth": 4}));
    assert_eq!(u32::from_le_bytes(os2[14..18].try_into().unwrap()), 12, "OS/2 core header");
    // A red square, whose gray is neither black nor white.
    let red = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 40})).unwrap()["id"].clone();
    s.execute("paint.setFill", &json!({"ids": [red], "color": "#ff0000"})).unwrap();
    let gray =
        image::load_from_memory_with_format(&bmp(&mut s, json!({"colorModel": "gray", "depth": 8})), image::ImageFormat::Bmp).unwrap().to_rgb8();
    assert_eq!(gray.dimensions(), (60, 40));
    // test-lint: allow all-unguarded the dimensions asserted above give 2,400 pixels
    assert!(gray.pixels().all(|p| p[0] == p[1] && p[1] == p[2]));
    let [r, _, _] = gray.get_pixel(5, 20).0;
    assert!(r > 0 && r < 255, "red is a middle gray: {r}");
    for bad in [
        json!({"depth": 2}),
        json!({"depth": 24, "rle": true}),
        json!({"depth": 8, "rle": true, "flipRows": true}),
        json!({"fileFormat": "os2", "depth": 32}),
        json!({"fileFormat": "amiga"}),
        json!({"colorModel": "cmyk"}),
    ] {
        let e = s.execute("document.export", &merge(json!({"format": "bmp"}), bad.clone())).unwrap_err();
        assert!(matches!(e, EngineError::BadParams { .. }), "{bad}: {e}");
    }
    let r = s.execute("document.open", &json!({"name": "back.bmp", "dataBase64": vectorcraft_format::base64_encode(&rle)})).unwrap();
    assert_eq!(r["format"], "bmp");
}

#[test]
fn targa_depth_reaches_the_file() {
    let mut s = session();
    for (depth, alpha) in [(16, 1), (24, 0), (32, 8)] {
        let tga = export(&mut s, json!({"format": "tga", "depth": depth}));
        assert_eq!((tga[16], tga[17]), (depth, alpha));
        assert_eq!(u16::from_le_bytes([tga[12], tga[13]]), 60);
    }
    let tga = export(&mut s, json!({"format": "tga"}));
    assert_eq!(tga[16], 24, "24 bits by default");
    for bad in [
        json!({"depth": 8}),
        json!({"colorModel": "cmyk"}),
        json!({"colorModel": "lab"}),
        json!({"colorModel": "gray", "depth": 24}),
        json!({"colorModel": "gray", "depth": 32}),
    ] {
        let e = s.execute("document.export", &merge(json!({"format": "tga"}), bad.clone())).unwrap_err();
        assert!(matches!(e, EngineError::BadParams { .. }), "{bad}: {e}");
    }
}

/// A 4 × 4 TIFF of 50% magenta and 78% black, with a transparency channel when `alpha`, that embeds the
/// profile `icc`.
fn inks_tiff(alpha: bool, icc: Option<&[u8]>) -> Vec<u8> {
    use vectorcraft_render::encode::tiff::{ByteOrder, Compression, Image, Layout, Photometric, write};
    let samples = if alpha { 5 } else { 4 };
    let data = [0u8, 128, 0, 200, 128][..usize::from(samples)].repeat(16);
    let image = Image { width: 4, height: 4, data: &data, photometric: Photometric::Separated, samples, bits: 8, alpha };
    write(&image, &Layout { byte_order: ByteOrder::Little, compression: Compression::None, ppi: 72.0, icc, xmp: None }).unwrap()
}

/// The default color settings with the CMYK space `cmyk` and black-point compensation as `bpc` has it.
fn cmyk_settings(cmyk: &str, bpc: bool) -> std::sync::Arc<vectorcraft_color::cms::Cms> {
    use vectorcraft_color::cms;
    std::sync::Arc::new(cms::Cms::new(&cms::ColorSettings { cmyk: cmyk.into(), bpc, ..Default::default() }).unwrap())
}

/// Makes the settings of [`cmyk_settings`] the working ones of the process.
fn use_cmyk(cmyk: &str, bpc: bool) {
    vectorcraft_color::cms::set_active(cmyk_settings(cmyk, bpc).settings()).unwrap();
}

/// Files with how many times each was decoded once it was read under the generic CMYK space, then
/// under the device one, then under another without black-point compensation, and under that again.
fn files_and_decodes() -> [(&'static str, Vec<u8>, [usize; 4]); 4] {
    let mut png = std::io::Cursor::new(vec![]);
    image::RgbImage::from_pixel(4, 4, image::Rgb([90, 20, 200])).write_to(&mut png, image::ImageFormat::Png).unwrap();
    let own = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::FOGRA52_CMYK).unwrap();
    [
        ("plain.png", png.into_inner(), [1, 1, 1, 1]),
        ("inks.tif", inks_tiff(false, None), [1, 1, 1, 1]),
        ("see-through.tif", inks_tiff(true, None), [1, 2, 3, 3]),
        ("own-profile.tif", inks_tiff(true, Some(&own)), [1, 1, 2, 2]),
    ]
}

/// A file that has no inks, or keeps them, is decoded once, whatever the working CMYK space becomes
/// before it opens. One whose inks become RGB is decoded once more for each change, or, when it embeds
/// a CMYK profile, for a change of black-point compensation only.
#[test]
fn only_a_file_whose_inks_became_rgb_is_decoded_again() {
    use vectorcraft_color::cms;
    let under = cmyk_settings;
    for (name, file, decodes) in files_and_decodes() {
        load::DECODES.set(0);
        let mut read = cms::with_active(under(cms::GENERIC_CMYK, true), || read_for_open(name, &file, None, &json!({}), false, false)).unwrap();
        let mut counts = vec![load::DECODES.get()];
        for (cmyk, bpc) in [(cms::DEVICE_CMYK, true), (cms::FOGRA51_CMYK, false), (cms::FOGRA51_CMYK, false)] {
            cms::with_active(under(cmyk, bpc), || read.finish_read()).unwrap();
            counts.push(load::DECODES.get());
        }
        assert_eq!(counts, decodes, "{name}");
    }
}

/// A file its caller shares is held once while it opens: by an image that keeps the file's bytes, and
/// by a read that may decode the file again. A borrowed file is copied.
#[test]
fn a_shared_file_is_held_once_while_it_opens() {
    use std::sync::Arc;
    use vectorcraft_color::cms;
    let mut png = std::io::Cursor::new(vec![]);
    image::RgbImage::from_pixel(4, 4, image::Rgb([90, 20, 200])).write_to(&mut png, image::ImageFormat::Png).unwrap();
    let png = share_file(png.into_inner());
    let holds = |read: &ReadFile, file: &Arc<Vec<u8>>| read.document().images.values().any(|blob| Arc::ptr_eq(&blob.bytes, file));
    let shared = read_shared_for_open("art.png", &png, None, &json!({}), false, false, false).unwrap();
    assert!(holds(&shared, &png), "the image has the file's own buffer");
    let template = read_shared_for_template("art.png", &png, None, &TemplatePrefs::default()).unwrap();
    assert!(holds(&template, &png), "so has the image of a file opened as a template");
    let borrowed = read_for_open("art.png", &png, None, &json!({}), false, false).unwrap();
    assert!(!holds(&borrowed, &png), "a borrowed file is copied");
    assert_eq!(borrowed.document().images.keys().collect::<Vec<_>>(), shared.document().images.keys().collect::<Vec<_>>());

    // Its inks become RGB, so the image has other bytes, and the read keeps the file to decode it again.
    let inks = share_file(inks_tiff(true, None));
    let read_inks = |file: &Arc<Vec<u8>>| {
        cms::with_active(cmyk_settings(cms::GENERIC_CMYK, true), || {
            read_shared_for_open("inks.tif", file, None, &json!({}), false, false, false).unwrap()
        })
    };
    let read = read_inks(&inks);
    assert!(!holds(&read, &inks), "CONTROL: the image was written again");
    assert_eq!(Arc::strong_count(&inks), 2, "the read keeps the file itself");
    drop(read);
    assert_eq!(Arc::strong_count(&inks), 1);

    // A buffer with much spare room is let go: the read keeps a copy of the file.
    let mut roomy = Vec::with_capacity(inks.len() * 2);
    roomy.extend_from_slice(&inks);
    let roomy = Arc::new(roomy);
    let read = read_inks(&roomy);
    assert_eq!(Arc::strong_count(&roomy), 1, "the read keeps no roomy buffer");
    drop(read);
}

/// An image opened from a shared buffer with much spare room, as a document or as a template, keeps
/// the file's bytes in a buffer cut to size.
#[test]
fn an_opened_image_does_not_keep_the_spare_room_of_a_shared_buffer() {
    use std::sync::Arc;
    let mut png = std::io::Cursor::new(vec![]);
    image::RgbImage::from_pixel(6, 2, image::Rgb([10, 120, 220])).write_to(&mut png, image::ImageFormat::Png).unwrap();
    let png = png.into_inner();
    let mut roomy = Vec::with_capacity(png.len() * 2);
    roomy.extend_from_slice(&png);
    let roomy = Arc::new(roomy);
    let opened = read_shared_for_open("roomy.png", &roomy, None, &json!({}), false, false, false).unwrap();
    let template = read_shared_for_template("roomy.png", &roomy, None, &TemplatePrefs::default()).unwrap();
    for (read, how) in [(&opened, "opened"), (&template, "template")] {
        let image = &read.document().images.values().next().unwrap().bytes;
        assert_eq!(**image, png, "{how}");
        assert_eq!(image.capacity(), image.len(), "{how}");
    }
    assert_eq!(Arc::strong_count(&roomy), 1);
}

/// An image placed from a file read already, embedded or linked, has the buffer the place was given,
/// or a copy cut to size of a buffer with much spare room.
#[test]
fn a_placed_image_keeps_the_buffer_it_was_given() {
    use std::sync::Arc;
    let mut png = std::io::Cursor::new(vec![]);
    image::RgbImage::from_pixel(5, 3, image::Rgb([40, 160, 90])).write_to(&mut png, image::ImageFormat::Png).unwrap();
    let png = share_file(png.into_inner());
    let kept = |file: &Arc<Vec<u8>>, link: bool| {
        let mut s = session();
        let job = s.prepare_place(&json!({"path": "placed-buffer.png", "link": link})).unwrap();
        let read = job.with_bytes(Arc::clone(file)).read().unwrap();
        s.place_read(read).unwrap();
        s.doc().unwrap().doc.images.values().next().unwrap().bytes.clone()
    };
    for link in [false, true] {
        assert!(Arc::ptr_eq(&kept(&png, link), &png), "link: {link}");
    }
    let mut roomy = Vec::with_capacity(png.len() + 4096);
    roomy.extend_from_slice(&png);
    let image = kept(&Arc::new(roomy), false);
    assert_eq!(image, png);
    assert_eq!(image.capacity(), image.len());
}

/// The image of a CMYK TIFF kept as it is holds the buffer of a file the caller shares, and a copy of
/// one it lends.
#[test]
fn a_cmyk_tiff_kept_as_it_is_shares_its_files_buffer() {
    use std::sync::Arc;
    let inks = vectorcraft_doc::cmyk::Inks::new(4, 4, [188, 0, 91, 23].repeat(16)).unwrap();
    let file = vectorcraft_doc::ImageBlob::cmyk_tiff(&inks).unwrap().bytes;
    let shared = FileBytes::Shared(&file).raster_image().unwrap();
    assert!(Arc::ptr_eq(&shared.blob.bytes, &file));
    let lent = FileBytes::Borrowed(&file).raster_image().unwrap();
    assert!(!Arc::ptr_eq(&lent.blob.bytes, &file));
    assert_eq!(lent.blob.bytes, file);
}

/// A file held past its read is the shared buffer itself, except one with much spare room at its end.
#[test]
fn to_shared_copies_borrowed_bytes_and_buffers_with_excess_capacity() {
    use std::sync::Arc;

    type Hold = fn(FileBytes<'_>) -> Arc<Vec<u8>>;
    let bytes = b"abc";
    let held: [Hold; 2] = [|file| file.to_shared(), |file| file.try_shared("a.pdf").unwrap()];
    for hold in held {
        let shared = Arc::new(bytes.to_vec());
        assert!(Arc::ptr_eq(&hold(FileBytes::Shared(&shared)), &shared));

        let mut roomy = Vec::with_capacity(4096);
        roomy.extend_from_slice(bytes);
        let roomy = Arc::new(roomy);
        let compact = hold(FileBytes::Shared(&roomy));
        assert_eq!(compact.as_slice(), bytes);
        assert_eq!(compact.capacity(), compact.len());

        let borrowed = hold(FileBytes::Borrowed(bytes));
        assert_eq!(borrowed.as_slice(), bytes);
        assert_ne!(borrowed.as_ptr(), bytes.as_ptr());
    }
}

/// Placing a file read apart from the session, and pasting a bitmap another app copied, decode it again
/// for a change of the color settings only when its inks became RGB in colors the change gives others,
/// as opening it does.
#[test]
fn only_a_placed_or_pasted_image_whose_inks_became_rgb_is_decoded_again() {
    use vectorcraft_color::cms;
    if !crate::tests::in_own_process("cmd::fileio::tests_tiffbmp::only_a_placed_or_pasted_image_whose_inks_became_rgb_is_decoded_again") {
        return;
    }
    let changes = [(cms::DEVICE_CMYK, true), (cms::FOGRA51_CMYK, false), (cms::FOGRA51_CMYK, false)];
    for (name, file, decodes) in files_and_decodes() {
        let data = json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(&file)});
        let mut s = session();
        use_cmyk(cms::GENERIC_CMYK, true);
        load::DECODES.set(0);
        let mut read = s.prepare_place(&data).unwrap().read().unwrap();
        let mut counts = vec![load::DECODES.get()];
        for (cmyk, bpc) in changes {
            use_cmyk(cmyk, bpc);
            let now = ImagePolicies::of(&s.doc().unwrap().doc);
            if !read.follows(&now) {
                read = read.with_policies(now).unwrap();
            }
            counts.push(load::DECODES.get());
        }
        assert_eq!(counts, decodes, "{name}: placed");

        use_cmyk(cms::GENERIC_CMYK, true);
        load::DECODES.set(0);
        s.execute("clipboard.importImage", &json!({"dataBase64": data["dataBase64"]})).unwrap();
        let mut counts = vec![load::DECODES.get()];
        for (cmyk, bpc) in changes {
            use_cmyk(cmyk, bpc);
            s.execute("edit.paste", &json!({})).unwrap();
            counts.push(load::DECODES.get());
        }
        assert_eq!(counts, decodes, "{name}: pasted");
    }
}

/// An image whose inks became RGB and that can't be decoded again is placed and pasted in the colors it
/// was read with, and each reply says so once. Under the color settings it was read with, it has the
/// right colors, and the reply doesn't say so.
#[test]
fn a_placed_or_pasted_image_that_cannot_be_decoded_again_keeps_its_colors_with_a_note() {
    use vectorcraft_color::cms;
    if !crate::tests::in_own_process("cmd::fileio::tests_tiffbmp::a_placed_or_pasted_image_that_cannot_be_decoded_again_keeps_its_colors_with_a_note")
    {
        return;
    }
    let file = inks_tiff(true, None);
    let pixels = |s: &Session| s.doc().unwrap().doc.images.values().map(|blob| blob.bytes.to_vec()).collect::<Vec<_>>();
    let notes = |r: &Value| r["warnings"].as_array().map_or(0, |w| w.iter().filter(|w| *w == load::OLD_INK_COLORS).count());
    use_cmyk(cms::GENERIC_CMYK, true);
    let first = raster_image(&file).unwrap().blob.bytes.to_vec();

    for (cmyk, said) in [(cms::DEVICE_CMYK, 1), (cms::FOGRA51_CMYK, 1), (cms::GENERIC_CMYK, 0)] {
        let mut s = session();
        use_cmyk(cms::GENERIC_CMYK, true);
        let job = s.prepare_place(&json!({"path": "see-through.tif", "link": false})).unwrap();
        // The file can be read once.
        let read = job.with_bytes(share_file(file.clone())).read().unwrap().with_file_now(vec![]);
        use_cmyk(cms::DEVICE_CMYK, true);
        let now = ImagePolicies::of(&s.doc().unwrap().doc);
        assert!(!read.follows(&now), "to decode again");
        let read = read.with_policies(now).unwrap();
        assert!(read.follows(&ImagePolicies::of(&s.doc().unwrap().doc)), "it isn't tried again");
        use_cmyk(cmyk, true);
        let r = s.place_read(read).unwrap();
        assert_eq!(notes(&r), said, "{cmyk}: {r}");
        assert!(pixels(&s) == [first.clone()], "{cmyk}: placed in the colors of the first read");
    }

    // The bitmap can't be read any more, or there wasn't the memory to keep it.
    for kept in [Some(vec![]), None] {
        let mut s = session();
        use_cmyk(cms::GENERIC_CMYK, true);
        let mut read = crate::cmd::clipboard::read_image(&file).unwrap();
        read.keep_bytes(kept);
        s.import_image_read(read, &json!({})).unwrap();
        for (cmyk, said) in [(cms::DEVICE_CMYK, 1), (cms::DEVICE_CMYK, 1), (cms::GENERIC_CMYK, 0)] {
            use_cmyk(cmyk, true);
            let r = s.execute("edit.paste", &json!({})).unwrap();
            assert_eq!(notes(&r), said, "{cmyk}: {r}");
            assert!(pixels(&s) == [first.clone()], "{cmyk}: pasted in the colors of the first read");
        }
    }
}

/// An image that couldn't be decoded again for a CMYK profile is decoded again once another profile is
/// loaded under the name of that one, and has no note then.
#[test]
fn a_placed_image_is_decoded_again_for_another_profile_of_the_same_name() {
    use vectorcraft_color::cms;
    const NAME: &str = "Test Press Loaded Twice";
    if !crate::tests::in_own_process("cmd::fileio::tests_tiffbmp::a_placed_image_is_decoded_again_for_another_profile_of_the_same_name") {
        return;
    }
    let load_as_name = |space: &str| {
        cms::register_icc(&cms::icc_bytes(space).unwrap(), Some(NAME.into())).unwrap();
        use_cmyk(NAME, true);
    };
    let file = inks_tiff(true, None);
    let mut s = session();
    use_cmyk(cms::GENERIC_CMYK, true);
    let job = s.prepare_place(&json!({"path": "see-through.tif", "link": false})).unwrap();
    let read = job.with_bytes(share_file(file.clone())).read().unwrap();

    load_as_name(cms::FOGRA51_CMYK);
    let first_profile = raster_image(&file).unwrap().blob.bytes.to_vec();
    let now = ImagePolicies::of(&s.doc().unwrap().doc);
    // The file can't be read for the first profile, and can be again after that.
    let read = read.with_file_now(vec![]).with_policies(now).unwrap().with_file_now(file.clone());
    assert!(read.follows(&ImagePolicies::of(&s.doc().unwrap().doc)), "it isn't tried again for the same profile");

    load_as_name(cms::FOGRA52_CMYK);
    let new = raster_image(&file).unwrap().blob.bytes.to_vec();
    assert!(new != first_profile, "the profiles give the inks other colors");
    let now = ImagePolicies::of(&s.doc().unwrap().doc);
    assert!(!read.follows(&now), "to decode again");
    let r = s.place_read(read.with_policies(now).unwrap()).unwrap();
    assert!(!r.to_string().contains(load::OLD_INK_COLORS), "{r}");
    let images: Vec<_> = s.doc().unwrap().doc.images.values().map(|blob| blob.bytes.to_vec()).collect();
    assert!(images == [new], "placed in the colors of the second profile");
}

/// Canceling the second decode of a placed or pasted image is an error, not a decode that failed: the
/// image doesn't come in with its old colors. A bitmap on the clipboard is decoded again by the next
/// paste.
#[test]
fn canceling_the_second_decode_of_a_placed_or_pasted_image_is_an_error() {
    use crate::cancel::{CancelToken, scope};
    use vectorcraft_color::cms;
    if !crate::tests::in_own_process("cmd::fileio::tests_tiffbmp::canceling_the_second_decode_of_a_placed_or_pasted_image_is_an_error") {
        return;
    }
    let file = inks_tiff(true, None);
    let mut s = session();
    use_cmyk(cms::GENERIC_CMYK, true);
    let old = raster_image(&file).unwrap().blob.bytes.to_vec();
    let data = json!({"name": "see-through.tif", "dataBase64": vectorcraft_format::base64_encode(&file)});
    let placed = s.prepare_place(&data).unwrap().read().unwrap();
    let pasted = crate::cmd::clipboard::read_image(&file).unwrap();
    use_cmyk(cms::DEVICE_CMYK, true);
    let new = raster_image(&file).unwrap().blob.bytes.to_vec();
    assert!(old != new, "the spaces give the inks other colors");

    let token = CancelToken::new();
    token.cancel();
    let now = ImagePolicies::of(&s.doc().unwrap().doc);
    let r = scope(&token, None, || placed.with_policies(now));
    assert!(matches!(r, Err(EngineError::Cancelled)), "placed");
    let work = pasted.imported().unwrap().work(&s.doc().unwrap().doc).unwrap();
    let r = scope(&token, None, work);
    assert!(matches!(r, Err(EngineError::Cancelled)), "pasted: {r:?}");

    s.import_image_read(pasted, &json!({})).unwrap();
    let r = s.execute("edit.paste", &json!({})).unwrap();
    assert!(!r.to_string().contains(load::OLD_INK_COLORS), "{r}");
    let images: Vec<_> = s.doc().unwrap().doc.images.values().map(|blob| blob.bytes.to_vec()).collect();
    assert!(images == [new], "pasted in the new colors");
}

/// A file whose inks became RGB and that can't be decoded again opens in the colors it was read with,
/// and says so once.
#[test]
fn a_file_that_cannot_be_decoded_again_keeps_its_colors_with_a_note() {
    use vectorcraft_color::cms;
    let file = inks_tiff(true, None);
    let under = |cmyk: &str| cmyk_settings(cmyk, cms::ColorSettings::default().bpc);
    let pixels = |read: &load::ReadFile| read.document().images.values().map(|blob| blob.bytes.to_vec()).collect::<Vec<_>>();
    // The file can't be read any more, or there wasn't the memory to keep it.
    for kept in [Some(vec![]), None] {
        let mut read =
            cms::with_active(under(cms::GENERIC_CMYK), || read_for_open("see-through.tif", &file, None, &json!({}), false, false)).unwrap();
        let first = pixels(&read);
        assert_eq!(first.len(), 1);
        read.keep_bytes(kept);
        cms::with_active(under(cms::DEVICE_CMYK), || {
            assert!(read.read_left(), "to decode again");
            read.finish_read().unwrap();
            assert!(!read.read_left(), "it isn't tried again");
            assert!(pixels(&read) == first, "the colors of the first read");
            let r = open_read(&mut Session::new(), read).unwrap();
            assert_eq!(r["warnings"].as_array().unwrap().iter().filter(|w| *w == load::OLD_INK_COLORS).count(), 1, "{r}");
        });
    }
}
