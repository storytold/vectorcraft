//! `.pcraft` documents built here from scratch: the layers laid over each other and the work they may take.

include!("../../engine/src/tests/support/cmd/fileio/tests_pcraftread_import.rs");

/// The limits on the manifest and on the work hold for each chunk of the file. Those on one entry and one
/// read stay.
#[cfg(not(target_family = "wasm"))]
#[test]
fn the_limits_on_the_manifest_grow_with_the_chunks_of_the_file() {
    use super::pcraftread::{image_in_chunks, limits, limits_of};
    use vectorcraft_doc::source::{Chunks, Source};

    let one = limits();
    let three = limits_of(Chunks::of(3, 1), one);
    assert_eq!(limits_of(Chunks::default(), one), one);
    assert_eq!((three.max_json, three.max_items), (3 * one.max_json, 3 * one.max_items));
    assert_eq!((three.max_entry, three.max_total), (one.max_entry, one.max_total));

    // A hidden layer with more values than one chunk may list, in a file of more than two megabytes.
    let values = usize::try_from(one.max_items).unwrap() + 1;
    let hidden = layer(false, "Normal", 1.0, &raster(&rgba8([0; 4])), &format!(r#","xmp":[0{}]"#, ",0".repeat(values)));
    let file = Bundle::new(vec![plain([255, 0, 0, 255], 1.0), hidden]).bytes();
    let read = |chunk_bytes| {
        image_in_chunks(Source::Borrowed(&file), chunk_bytes, one, u64::MAX).map(|(img, _)| (img.width, img.note)).map_err(|e| e.to_string())
    };
    let refused = read(u64::MAX);
    assert!(refused.as_ref().is_err_and(|e| e.contains("limit exceeded")), "{refused:?}");
    assert_eq!(read(1 << 20), Ok((300, None)));
}

/// The layers are combined within the work of all the chunks of the file.
#[cfg(not(target_family = "wasm"))]
#[test]
fn the_work_of_combining_layers_grows_with_the_chunks_of_the_file() {
    use super::pcraftread::{image_in_chunks, limits};
    use vectorcraft_doc::source::Source;

    let file = Bundle::new(vec![plain([255, 0, 0, 255], 1.0); 3]).bytes();
    let read = |chunk_bytes| image_in_chunks(Source::Borrowed(&file), chunk_bytes, limits(), 2 * 512 * 256).unwrap().0;
    let preview = read(file.len() as u64);
    assert_eq!(preview.width, 30);
    assert!(preview.note.unwrap().contains("too many to combine"));
    let combined = read((file.len() as u64).div_ceil(2));
    assert_eq!((combined.width, combined.note), (300, None));
}

/// A long manifest needs free memory, with more for the canvas that is combined.
#[cfg(not(target_family = "wasm"))]
#[test]
fn a_long_manifest_needs_free_memory() {
    use super::pcraftread::{image_in_chunks, limits};
    use vectorcraft_doc::source::{SPARE_MEMORY, Source, SourceError, with_free};

    let mut bundle = Bundle::new(vec![plain([255, 0, 0, 255], 1.0)]);
    let file = bundle.bytes();
    let size = super::zip::entries(&file).unwrap().into_iter().find(|(name, _)| name == "manifest.json").unwrap().1.len() as u64;
    let mut one = limits();
    one.max_json = size.div_ceil(2);
    let read = |file: &[u8], one, free| {
        with_free(Some(free), None, || image_in_chunks(Source::Borrowed(file), (file.len() as u64).div_ceil(2), one, u64::MAX))
            .map(|(img, _)| (img.width, img.note))
            .map_err(|e| e.to_string())
    };
    let room = SPARE_MEMORY + 4 * size;
    assert_eq!(read(&file, one, room - 1), Err(SourceError::Memory.to_string()));
    let (width, note) = read(&file, one, room).unwrap();
    assert_eq!(width, 30);
    let reason = "isn't enough free memory to combine its layers";
    assert!(note.unwrap().contains(reason));
    assert_eq!(read(&file, one, room + 3 * (1 << 20)), Ok((300, None)));

    bundle.preview = None;
    let error = read(&bundle.bytes(), one, room).unwrap_err();
    assert!(error.contains(reason), "{error}");

    let mut too_small = one;
    too_small.max_entry = size - 1;
    let error = read(&file, too_small, 0).unwrap_err();
    assert!(error.contains("limit exceeded") && error.contains("manifest.json"), "{error}");
    let mut short = one;
    short.max_json = size;
    assert_eq!(read(&file, short, 0), Ok((300, None)));
}

/// `payload` in a zstd frame that stores it uncompressed.
fn stored_zstd(payload: &[u8]) -> Vec<u8> {
    assert!(payload.len() <= 1 << 17, "one block");
    let size = payload.len() as u32;
    let block = (size << 3) | 1;
    [&[0x28, 0xB5, 0x2F, 0xFD, 0xA0][..], &size.to_le_bytes(), &block.to_le_bytes()[..3], payload].concat()
}

/// `bundle` with the ICC profile `icc` as its document's.
fn with_profile(bundle: Bundle<'_>, icc: &[u8]) -> Vec<u8> {
    let hash = blake3::hash(icc).to_hex().to_string();
    let named = format!(r#""{hash}""#);
    let mut files = super::zip::entries(&Bundle { icc: &named, ..bundle }.bytes()).unwrap();
    files.push((format!("blobs/{hash}.zst"), stored_zstd(icc)));
    super::zip::store(&files).unwrap()
}

/// PNG `png` with `chunks`, each with its type and data, after its signature and `IHDR`.
fn png_with(png: &[u8], chunks: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    let mut out = png[..33].to_vec();
    for (kind, data) in chunks {
        let body = [&kind[..], data].concat();
        out.extend((data.len() as u32).to_be_bytes());
        out.extend(&body);
        out.extend(crc32fast::hash(&body).to_be_bytes());
    }
    out.extend(&png[33..]);
    out
}

/// The full-size image, the combined layers and the preview of an RGB document keep their numbers and
/// carry the RGB profile the document names. A PNG that has a profile of its own keeps it, and neither the
/// flattened image of a document in another mode nor a gray PNG takes the document's profile.
#[test]
fn the_image_carries_the_rgb_profile_the_document_names() {
    use vectorcraft_color::cms;

    let wide = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap().to_vec();
    let own = cms::icc_bytes(cms::DISPLAY_P3).unwrap().to_vec();
    let read = |bundle, icc: &[u8]| {
        let img = super::pcraftread::image(&with_profile(bundle, icc)).unwrap();
        let png = craft_image_codecs::decode(&img.blob.bytes).unwrap();
        ((img.width, img.height), img.ppi, png.to_rgba8()[..4].to_vec(), png.icc)
    };
    // Its layer can't be combined.
    let multiply = || Bundle::new(vec![layer(true, "Multiply", 1.0, &raster(&rgba8([0; 4])), "")]);
    let full = |pixels: Vec<u8>| {
        let mut bundle = multiply();
        bundle.full = Some(Some(pixels));
        bundle
    };
    let green = || png(300, 200, [40, 200, 90, 255]);

    let (size, ppi, pixel, icc) = read(multiply(), &wide);
    assert_eq!((size, pixel), ((30, 20), vec![9, 9, 9, 255]), "the preview");
    assert!(ppi.is_some_and(|(x, y)| (x - 15.0).abs() < 0.1 && (y - 15.0).abs() < 0.1), "{ppi:?}");
    assert!(icc.as_ref() == Some(&wide), "the preview");
    let (size, _, pixel, icc) = read(full(green()), &wide);
    assert_eq!((size, pixel), ((300, 200), vec![40, 200, 90, 255]), "the full-size image");
    assert!(icc.as_ref() == Some(&wide), "the full-size image");
    let (size, _, pixel, icc) = read(Bundle::new(vec![plain([40, 200, 90, 255], 1.0)]), &wide);
    assert_eq!((size, pixel), ((300, 200), vec![40, 200, 90, 255]), "the layers");
    assert!(icc.as_ref() == Some(&wide), "the layers");

    let tagged = craft_image_codecs::decode(&green()).unwrap().with_icc(Some(own.clone()));
    let tagged = craft_image_codecs::encode(&tagged, craft_image_codecs::Format::Png, &Default::default()).unwrap();
    let (_, profile) = super::ppi::png_chunks(&tagged).find(|(kind, _)| *kind == b"iCCP").unwrap();
    let mut bad_crc = png_with(&green(), &[(b"iCCP", profile)]);
    bad_crc[33 + 8 + profile.len()] ^= 1;
    assert!(read(full(tagged), &wide).3.as_ref() == Some(&own), "its own profile");
    assert_eq!(read(full(bad_crc), &wide).3.as_ref(), Some(&wide), "a profile chunk with a wrong checksum");

    // An sRGB image that its Exif data turns by 180 degrees, so that the image stored has other chunks.
    let exif = b"II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x03\0\0\0\0\0\0\0";
    let turned = png_with(&green(), &[(b"sRGB", &[0]), (b"eXIf", exif)]);
    assert_eq!(read(full(turned), &wide).3, None, "a standard space of its own");
    let chromaticities = [31_270u32, 32_900, 64_000, 33_000, 30_000, 60_000, 15_000, 6_000].map(u32::to_be_bytes).concat();
    let numbers = png_with(&green(), &[(b"gAMA", &45_455u32.to_be_bytes()), (b"cHRM", &chromaticities)]);
    assert_eq!(read(full(numbers), &wide).3, None, "the gamma and chromaticities of sRGB");

    let mut cmyk = multiply();
    cmyk.mode = "Cmyk";
    assert_eq!(read(cmyk, &wide).3, None, "a document in another mode");
    let mut gray = vec![];
    image::GrayImage::from_pixel(300, 200, image::Luma([90])).write_to(&mut std::io::Cursor::new(&mut gray), image::ImageFormat::Png).unwrap();
    assert_eq!(read(full(gray), &wide).3, None, "a gray PNG");
    let gray_profile = cms::icc_bytes(cms::GRAY).unwrap();
    assert_eq!(read(multiply(), &gray_profile).3, None, "a gray profile");
}

/// The image of an RGB document without a profile can lack one, unless it is read from a PNG that says that
/// its numbers are sRGB: the full-size image, or the preview when it is the image.
#[test]
fn a_png_names_the_space_of_a_document_without_a_profile() {
    let green = |w, h| png(w, h, [40, 200, 90, 255]);
    let srgb = |w, h| png_with(&green(w, h), &[(b"sRGB", &[0])]);
    let display_p3 = png_with(&green(300, 200), &[(b"cICP", &[12, 13, 0, 1])]);
    // Its layer can't be combined.
    let multiply = || layer(true, "Multiply", 1.0, &raster(&rgba8([0; 4])), "");
    for (what, full, preview, layer, untagged) in [
        ("the full-size image", Some(srgb(300, 200)), green(30, 20), multiply(), false),
        ("a full-size image that names none", Some(green(300, 200)), srgb(30, 20), multiply(), true),
        ("a full-size image in Display P3", Some(display_p3), srgb(30, 20), multiply(), true),
        ("the preview", None, srgb(30, 20), multiply(), false),
        ("a preview that names none", None, green(30, 20), multiply(), true),
        ("the combined layers", None, srgb(30, 20), plain([40, 200, 90, 255], 1.0), true),
    ] {
        let bundle = Bundle { full: full.map(Some), preview: Some(Some(preview)), ..Bundle::new(vec![layer]) }.bytes();
        let (_, says) = super::pcraftread::image_of(vectorcraft_doc::source::Source::Borrowed(&bundle)).unwrap();
        assert_eq!(says, untagged, "{what}");
    }
}

/// A preview whose document names a profile that can't be read comes in without one.
#[test]
fn a_profile_that_cannot_be_read_leaves_the_preview_without_one() {
    let mut bundle = Bundle::new(vec![layer(true, "Multiply", 1.0, &raster(&rgba8([0; 4])), "")]);
    bundle.icc = r#""0000000000000000000000000000000000000000000000000000000000000000""#;
    let img = super::pcraftread::image(&bundle.bytes()).unwrap();
    assert_eq!((img.width, img.height), (30, 20));
    assert_eq!(craft_image_codecs::decode(&img.blob.bytes).unwrap().icc, None);
}

/// Each layer may take the bytes of one read: layers that are larger together are combined, and one
/// that is larger alone is refused, also when the layers below it took less.
#[test]
fn each_layer_may_take_the_bytes_of_one_read() {
    use super::pcraftread::{image_within, limits};
    let read = |layers: Vec<String>| {
        let mut limits = limits();
        limits.max_total = 280_000;
        image_within(&Bundle::new(layers).bytes(), &limits, u64::MAX).map(|img| img.width).map_err(|e| e.to_string())
    };
    // A layer of the 300 × 200 canvas is 240,000 bytes, and its layer mask 60,000.
    let red = || plain([255, 0, 0, 255], 1.0);
    let mask = format!(r#"{{"surface":{},"enabled":true,"linked":true,"density":1.0,"feather":0.0}}"#, surface("U8", "Grayscale", false, "ff"));
    let masked = layer_with(true, "Normal", 1.0, &raster(&rgba8([0; 4])), &mask, NO_EFFECTS, "");
    assert_eq!(read(vec![red(), red(), red()]), Ok(300));
    let refused = read(vec![red(), masked]);
    assert!(refused.as_ref().is_err_and(|e| e.contains("limit exceeded")), "{refused:?}");
}

/// Without the memory for the canvas that the layers are combined on, the preview is read.
#[test]
fn a_canvas_without_the_memory_for_it_leaves_the_preview() {
    use super::pcraftread::{image_within, limits};
    let file = Bundle::new(vec![plain([255, 0, 0, 255], 1.0)]).bytes();
    let read = |room| {
        let img = vectorcraft_doc::cmyk::with_image_room(room, || image_within(&file, &limits(), u64::MAX)).unwrap();
        (img.width, img.note.is_some_and(|note| note.contains("isn't enough free memory to combine its layers")))
    };
    // Four 32-bit samples for each pixel of the 300 × 200 canvas.
    let canvas = 300 * 200 * 16;
    assert_eq!((read(canvas), read(canvas - 1)), ((300, false), (30, true)));
}

/// Opening the file again for a layer counts toward the file's allowance: past it the preview is
/// read.
#[test]
fn reopening_a_reader_counts_against_the_work_limit() {
    use super::pcraftread::{image_within, limits};
    let red = || plain([255, 0, 0, 255], 1.0);
    let name = "n".repeat(20_000);
    let hidden = layer(false, "Normal", 1.0, &raster(&rgba8([0; 4])), "").replacen(r#""name":"L""#, &format!(r#""name":"{name}""#), 1);
    let file = Bundle::new(vec![red(), red(), red(), hidden]).bytes();
    let max_work = 3 * 512 * 256 + 40_000;
    let mut limits = limits();
    let combined = image_within(&file, &limits, max_work).unwrap();
    assert_eq!((combined.width, combined.note), (300, None));

    // Each layer needs 240,000 bytes. The 40,000 allowance covers one opening of more than
    // 20,000 bytes. The next opening exceeds the work limit.
    limits.max_total = 280_000;
    let preview = image_within(&file, &limits, max_work).unwrap();
    assert_eq!(preview.width, 30);
    assert!(preview.note.as_deref().is_some_and(|note| note.contains("too many to combine")));
}

/// The visible layers of a file share one allowance, checked before any of them is read: past it
/// the preview is read, with a note that says why.
#[test]
fn layers_past_the_files_allowance_leave_the_preview() {
    use super::pcraftread::{image_within, limits};
    // Room for three layers over the two 256-pixel tiles of a 300 × 200 canvas, without the bytes
    // that opening the file reads.
    let allowance = 3 * 512 * 256;
    let read = |file: &[u8]| {
        let img = image_within(file, &limits(), allowance).unwrap();
        (img.width, img.note.unwrap_or_default())
    };
    let left = |(width, note): (u32, String)| assert!(width == 30 && note.contains("too many to combine"), "{width}: {note}");
    let red = || plain([255, 0, 0, 255], 1.0);
    let hidden = |name: &str| layer(false, "Normal", 1.0, &raster(&rgba8([0; 4])), "").replace(r#""name":"L""#, &format!(r#""name":"{name}""#));

    let two = Bundle::new(vec![red(), red(), hidden("L"), hidden("L")]).bytes();
    assert_eq!(read(&two), (300, String::new()), "hidden layers don't count");
    let three = Bundle::new(vec![red(), red(), red()]).bytes();
    left(read(&three));
    assert_eq!(super::pcraftread::image(&three).unwrap().width, 300, "the allowance of an opened file has room for it");

    // A layer whose tile is missing is an error once the layers are read, and is not met before.
    let missing = rgba8([0; 4]).replace(r#""tiles":[]"#, &format!(r#""tiles":[{{"tx":0,"ty":0,"hash":"{}"}}]"#, "0".repeat(64)));
    let broken = Bundle::new(vec![layer(true, "Normal", 1.0, &raster(&missing), ""), red(), red()]).bytes();
    assert!(super::pcraftread::image(&broken).is_err());
    left(read(&broken));

    // A layer mask counts as a layer does while it is on. One that is off is not read.
    let masked = |on: bool| {
        let gray = surface("U8", "Grayscale", false, "00");
        let mask = format!(r#"{{"surface":{gray},"enabled":{on},"linked":true,"density":1.0,"feather":0.0}}"#);
        let top = layer_with(true, "Normal", 1.0, &raster(&rgba8([0; 4])), &mask, NO_EFFECTS, "");
        read(&Bundle::new(vec![red(), top]).bytes())
    };
    left(masked(true));
    assert_eq!(masked(false), (300, String::new()));

    // The manifest, hidden layers included, and the archive's list of files count once for all
    // layers. Two layers leave room for about 130,000 bytes.
    let named = |bytes: usize| Bundle::new(vec![red(), red(), hidden(&"n".repeat(bytes))]).bytes();
    assert_eq!(read(&named(70_000)), (300, String::new()), "twice that would be too long");
    let long = named(140_000);
    left(read(&long));
    // A file named as the manifest is in another case isn't the one read.
    let mut files = super::zip::entries(&long).unwrap();
    files.insert(0, ("MANIFEST.JSON".into(), b"{}".to_vec()));
    left(read(&super::zip::store(&files).unwrap()));
    // The list is gone through twice, so one of 80,000 bytes is too long.
    let mut files = super::zip::entries(&two).unwrap();
    files.push(("a".repeat(40_000), vec![]));
    assert_eq!(read(&super::zip::store(&files).unwrap()), (300, String::new()));
    files.push(("b".repeat(40_000), vec![]));
    left(read(&super::zip::store(&files).unwrap()));

    // What the archive's files are larger packed than the archive says they are unpacked counts for
    // each layer, as layers may share files: 80,000 bytes are too many for two layers.
    let mut files = super::zip::entries(&two).unwrap();
    files.push(("pad".into(), vec![0; 80_000]));
    let mut padded = super::zip::store(&files).unwrap();
    assert_eq!(read(&padded).0, 300);
    // The size of the last file, 24 bytes into its record: a 46-byte header and the name.
    let at = padded.len() - 22 - (46 + "pad".len()) + 24;
    padded[at..at + 4].fill(0);
    left(read(&padded));
}

/// A layer that was read is not laid over the ones below it once the read is canceled.
#[test]
fn a_canceled_read_stops_while_layers_are_combined() {
    use super::pcraftread::{Levels, lay};
    use vectorcraft_doc::cancel::{CancelToken, scope};
    let red = Levels::U8(&[255, 0, 0, 255, 255, 0, 0, 255]);
    let mut out = [[0.0; 4]; 2];
    let token = CancelToken::new();
    token.cancel();
    let laid = scope(&token, None, || lay(&mut out, 1, &red, None, 1.0));
    assert!(matches!(laid, Err(crate::EngineError::Cancelled)));
    assert_eq!(out, [[0.0; 4]; 2]);
    lay(&mut out, 1, &red, None, 1.0).unwrap();
    assert_eq!(out, [[1.0, 0.0, 0.0, 1.0]; 2]);
}
