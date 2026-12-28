//! Targa layouts and alpha.

use super::load::raster_image;

/// A Targa header: no image id or color map, image type `kind`, `w` × `h` pixels of `depth` bits,
/// image descriptor `descriptor`.
fn targa_header(kind: u8, w: u16, h: u16, depth: u8, descriptor: u8) -> Vec<u8> {
    let mut f = vec![0, 0, kind, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    f.extend(w.to_le_bytes());
    f.extend(h.to_le_bytes());
    f.extend([depth, descriptor]);
    f
}

/// The limit the app has now decides what Open and Place read: 1,440,000 bytes as RGBA are more than
/// 1 MB and less than 2 MB. The message names both amounts.
#[test]
fn an_image_is_opened_within_the_current_limit() {
    let mut bmp = Vec::new();
    image::RgbImage::new(600, 600).write_to(&mut std::io::Cursor::new(&mut bmp), image::ImageFormat::Bmp).unwrap();
    let open = |max: u64| vectorcraft_doc::with_max_raster_alloc(max, || raster_image(&bmp).map(|i| (i.width, i.height)).map_err(|e| e.to_string()));
    assert_eq!(open(2 << 20), Ok((600, 600)));
    let refused = "an image of 600 × 600 pixels is too large to draw: it needs 2 MB of memory, and one image can use up to 1 MB";
    assert_eq!(open(1 << 20), Err(refused.into()));
}

/// With 4 GB for one image, an interlaced image of 3.6 billion bytes as RGBA is not too large to
/// draw. A file too short to hold it keeps the usual 2 GB.
#[test]
fn a_larger_limit_applies_to_a_file_long_enough_for_its_size() {
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    png.extend([30_000u32.to_be_bytes(), 30_000u32.to_be_bytes()].concat());
    png.extend([8, 6, 0, 0, 1, 0, 0, 0, 0]);
    let note = |file: &[u8], max: u64| vectorcraft_doc::with_max_raster_alloc(max, || super::load::too_large_note(file));
    let refused = "an image of 30000 × 30000 pixels is too large to draw: it needs 3.4 GB of memory, and one image can use up to 2 GB";
    assert_eq!(note(&png, 4 << 30).as_deref(), Some(refused), "the header alone");
    png.resize(1_000_000, 0);
    assert_eq!(note(&png, 4 << 30), None);
    assert_eq!(note(&png, 2 << 30).as_deref(), Some(refused));
    // 70,000 × 10,000 pixels fit 4 GB, but one side is past what is drawn in one piece: the usual
    // limit holds, and an interlaced image can't be read at reduced size.
    png[16..24].copy_from_slice(&[70_000u32.to_be_bytes(), 10_000u32.to_be_bytes()].concat());
    let long = vectorcraft_doc::with_max_raster_alloc(4 << 30, || super::load::size_note(&png));
    assert_eq!(
        long.as_deref(),
        Some("an image of 70000 × 10000 pixels is too large to draw: it needs 2.7 GB of memory, and one image can use up to 2 GB")
    );
}

/// Targa pixels in every layout: run-length encoded rows stored top down (as the `image` crate
/// writes them), a 16-bit file whose one attribute bit per pixel is its alpha, with runs, stored
/// right to left and top down, 32-bit files with no attribute bits (opaque), with eight, and with
/// each Attributes Type in an extension area, and color-mapped files whose 16-bit entries carry the
/// attribute bit.
#[test]
fn targa_layouts_and_alpha_read() {
    let src = image::RgbaImage::from_fn(3, 2, |x, y| image::Rgba([x as u8 * 100, y as u8 * 200, 50, if x == 1 { 128 } else { 255 }]));
    let mut rle = Vec::new();
    src.write_to(&mut std::io::Cursor::new(&mut rle), image::ImageFormat::Tga).unwrap();
    assert_eq!((rle[2], rle[17] & 0x20), (10, 0x20), "run-length encoded true color, stored top down");
    assert_eq!(raster_image(&rle).map(|r| image::load_from_memory(&r.blob.bytes).unwrap().to_rgba8()).unwrap(), src);

    // 3 × 2, 5-5-5 color and an attribute bit, right to left (bit 4), top down (bit 5): a raw
    // packet of red, blue and a clear pixel for the first row, then a run of green.
    let mut f = targa_header(10, 3, 2, 16, 0x31);
    f.push(0x02);
    f.extend([0xfc00u16, 0x801f, 0x0000].iter().flat_map(|v| v.to_le_bytes()));
    f.push(0x82);
    f.extend(0x83e0u16.to_le_bytes());
    let img = image::load_from_memory(&raster_image(&f).unwrap().blob.bytes).unwrap().to_rgba8();
    let px = |x, y| img.get_pixel(x, y).0;
    assert_eq!((px(2, 0), px(1, 0), px(0, 0)[3]), ([255, 0, 0, 255], [0, 0, 255, 255], 0), "the first row, right to left");
    assert!((0..3).all(|x| px(x, 1) == [0, 255, 0, 255]), "the run");

    // 2 × 1 at 32 bits with no attribute bits: the fourth byte isn't alpha, whatever it holds.
    for fourth in [[0, 0], [0, 255]] {
        let mut f = targa_header(2, 2, 1, 32, 0x20);
        f.extend([10, 20, 30, fourth[0], 40, 50, 60, fourth[1]]);
        let img = image::load_from_memory(&raster_image(&f).unwrap().blob.bytes).unwrap().to_rgba8();
        assert_eq!((img.get_pixel(0, 0).0, img.get_pixel(1, 0).0), ([30, 20, 10, 255], [60, 50, 40, 255]), "{fourth:?}");
    }
    // The same with eight attribute bits: the fourth byte is alpha, also when it is 0 everywhere.
    let mut f = targa_header(2, 2, 1, 32, 0x28);
    f.extend([10, 20, 30, 0, 40, 50, 60, 0]);
    let img = image::load_from_memory(&raster_image(&f).unwrap().blob.bytes).unwrap().to_rgba8();
    assert!(img.pixels().all(|p| p.0[3] == 0));
    // The extension area's Attributes Type: undefined data (1, 2) isn't alpha, premultiplied colors
    // (4) are divided by their alpha, and alpha (3) or 0, the field left unset, keeps it.
    for (kind, want) in [(0, [50, 50, 50, 128]), (1, [50, 50, 50, 255]), (2, [50, 50, 50, 255]), (3, [50, 50, 50, 128]), (4, [100, 100, 100, 128])] {
        let mut f = targa_header(2, 1, 1, 32, 0x28);
        f.extend([50, 50, 50, 128]);
        let mut area = vec![0; 495];
        area[..2].copy_from_slice(&495u16.to_le_bytes());
        area[494] = kind;
        let at = f.len() as u32;
        f.extend(area);
        f.extend(at.to_le_bytes());
        f.extend([0; 4]);
        f.extend(b"TRUEVISION-XFILE.\0");
        let img = image::load_from_memory(&raster_image(&f).unwrap().blob.bytes).unwrap().to_rgba8();
        assert_eq!(img.get_pixel(0, 0).0, want, "Attributes Type {kind}");
    }

    // Color-mapped, one attribute bit, top down: 16-bit entries 5 (clear black) and 6 (red), as a
    // raw row of 8-bit indices and as runs.
    for (kind, data) in [(1, vec![6, 5, 6]), (9, vec![0x80, 6, 0x00, 5, 0x80, 6])] {
        let mut f = vec![0, 1, kind, 5, 0, 2, 0, 16, 0, 0, 0, 0, 3, 0, 1, 0, 8, 0x21];
        f.extend([0x0000u16, 0xfc00].iter().flat_map(|v| v.to_le_bytes()));
        f.extend(data);
        let img = image::load_from_memory(&raster_image(&f).unwrap().blob.bytes).unwrap().to_rgba8();
        let row: Vec<[u8; 4]> = (0..3).map(|x| img.get_pixel(x, 0).0).collect();
        assert_eq!(row, [[255, 0, 0, 255], [0, 0, 0, 0], [255, 0, 0, 255]], "image type {kind}");
    }

    // A grayscale image the decoder could hold whose RGBA pixels pass the allowance is refused from
    // its header.
    let huge = targa_header(11, 32768, 32768, 8, 0);
    let e = raster_image(&huge).err().expect("refused");
    assert_eq!(e.to_string(), "an image of 32768 × 32768 pixels is too large to draw: it needs 4 GB of memory, and one image can use up to 2 GB");

    // Headers with values the specification doesn't define aren't Targa files.
    for bad in [targa_header(2, 0, 1, 24, 0), targa_header(1, 1, 1, 8, 0), targa_header(2, 1, 1, 12, 0), targa_header(2, 1, 1, 24, 0xc0)] {
        assert!(!super::tgaread::is_targa(&bad), "{bad:?}");
    }
    assert!(raster_image(b"nothing an image reader knows").is_err());
}
