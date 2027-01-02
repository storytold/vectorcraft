//! Reading Pixar picture files: every channel set, storage mode, packet kind and alpha mode
//! decodes to the pixels it stores, tiled pictures assemble with their border and null tiles, the
//! files open, place and paste, and damaged files are refused with a message.

use serde_json::json;

use super::pxrread::{decode, is_pxr};
use super::*;

include!("../../tests/support/cmd/fileio/tests_pxrread.rs");

/// For the question File › Open asks, a color picture is missing an RGB profile, and a gray one,
/// whose only color channel is R, with or without A, is not asked about.
#[test]
fn only_a_color_picture_is_missing_a_profile() {
    use super::imagepolicy::ImageProfile;
    for (format, data, missing) in
        [(RGB, &[1u8, 2, 3][..], true), (0b0110, &[9, 8][..], true), (R, &[128][..], false), (R | 1, &[128, 255][..], false)]
    {
        let file = one(head(1, 1, format, 2), data);
        let loaded = super::load::load_with("art.pxr", &file, &super::pdfimport::LoadOptions::default()).unwrap();
        let says = loaded.image_profile.unwrap();
        assert_eq!(matches!(says, ImageProfile::Missing(vectorcraft_doc::ColorMode::Rgb)), missing, "{format:04b}");
    }
}

#[test]
fn damaged_files_are_refused_with_a_message() {
    let message = |f: &[u8]| raster_image(f).err().expect("refused").to_string();
    let rgb = one(head(2, 1, RGB, 2), &[1, 2, 3, 4, 5, 6]);
    let (short, header, data) = ("the Pixar file is cut short", "the Pixar file's header is damaged", "the Pixar file's image data is damaged");

    // A header, tile table or dumped tile cut short, and a tile whose writing wasn't finished.
    assert_eq!(message(&rgb[..300]), short);
    assert_eq!(message(&rgb[..516]), short);
    assert_eq!(message(&rgb[..rgb.len() - 1]), short);
    let mut unfinished = rgb.clone();
    unfinished[516..520].copy_from_slice(&(-1i32).to_le_bytes());
    assert_eq!(message(&unfinished), short);
    let mut far = rgb.clone();
    far[512..516].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(message(&far), short, "a pointer past the end of the file");
    let mut inside = rgb.clone();
    inside[512..516].copy_from_slice(&512u32.to_le_bytes());
    assert_eq!(message(&inside), data, "a pointer into the table of pointers");
    // A refused open leaves the active document as it was.
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 50})).unwrap();
    let before = s.doc().unwrap().doc.artboards[0].rect.size();
    let e = s.execute("document.open", &json!({"name": "a.pxr", "dataBase64": vectorcraft_format::base64_encode(&rgb[..516])}));
    assert!(e.expect_err("refused").to_string().contains(short));
    assert_eq!(s.doc().unwrap().doc.artboards[0].rect.size(), before);

    // Encoded data cut short: in a packet header, a sample and a run length.
    let mut cut = packet(1, 2).to_vec();
    cut.extend([1, 2, 3, 4]);
    assert_eq!(message(&one(head(2, 1, RGB, 0), &cut)), short);
    assert_eq!(message(&one(head(2, 1, RGB, 0), &[0x01])), short);
    assert_eq!(message(&one(head(2, 1, RGB, 0), &packet(2, 1))), short);
    // A block end that moves past the end of the file.
    let mut h = head(1, 1, RGB, 0);
    h.block = 4096;
    assert_eq!(message(&one(h, &packet(0, 1))), short);

    // Header values the format doesn't define.
    let with = |at: usize, v: u16| {
        let mut f = rgb.clone();
        f[at..at + 2].copy_from_slice(&v.to_le_bytes());
        message(&f)
    };
    for (at, v, what) in [
        (416, 0, "no height"),
        (418, 0, "no width"),
        (420, 0, "no tile height"),
        (422, 0, "no tile width"),
        (424, 0, "no channels"),
        (424, 16, "a channel bit past A"),
        (426, 4, "storage mode 4"),
        (430, 2, "alpha mode 2"),
    ] {
        assert_eq!(with(at, v), header, "{what}");
    }

    // Packets the format doesn't define, packets past the end of the scan line, packets with a
    // shared A in a picture without A, and a block end without a blocking factor.
    let encoded = |format: u16, data: &[u8]| message(&one(head(2, 1, format, 0), data));
    assert_eq!(encoded(RGB, &[&packet(5, 1)[..], &[0; 8]].concat()), data, "kind 5");
    assert_eq!(encoded(RGB, &[&packet(1, 3)[..], &[0; 9]].concat()), data, "three pixels in a row of two");
    assert_eq!(encoded(RGB, &[&packet(2, 1)[..], &[2, 0, 0, 0]].concat()), data, "a run of three in a row of two");
    assert_eq!(encoded(RGB, &[&packet(3, 1)[..], &[0; 4]].concat()), data, "a shared A without A");
    assert_eq!(encoded(1, &[&packet(4, 1)[..], &[0; 4]].concat()), data, "a shared A without color");
    assert_eq!(encoded(RGB, &packet(0, 1)), data, "a block end without a blocking factor");
    // A block end right after another one: an empty block.
    let mut h = head(2, 1, RGB, 0);
    h.block = 2;
    assert_eq!(message(&one(h, &[&packet(0, 1)[..], &packet(0, 1), &packet(1, 2), &[0; 6]].concat())), data, "two block ends in a row");
    // Tiles that share their encoded data read more than the file holds: a scan line of 2000
    // one-pixel packets, shown one pixel wide, is read once per tile.
    let row: Vec<u8> = (0..2000).flat_map(|_| [&packet(1, 1)[..], &[5, 6, 7]].concat()).collect();
    let mut h = head(1, 1, RGB, 0);
    h.tile = (2000, 1);
    assert_eq!(pixels(&pxr(0, h, 520, &[Some(row.clone())])), [[5, 6, 7, 255]], "the one tile alone");
    h.size = (1, 3);
    let mut shared = pxr(0, h, 600, &[Some(row.clone()), None, None]);
    let first = shared[512..520].to_vec();
    shared[520..528].copy_from_slice(&first);
    shared[528..536].copy_from_slice(&first);
    assert_eq!(message(&shared), data, "three tiles on the same data");

    // Past the allowance, from the header, before any tile is read.
    let huge = pxr(0, head(65535, 65535, RGBA, 2), 520, &[None]);
    assert_eq!(message(&huge), "an image of 65535 × 65535 pixels is too large to draw");
    assert!(decode(&rgb, 7).is_err(), "2 × 1 RGBA is 8 bytes");
    assert!(decode(&rgb, 8).is_ok());

    // Only the magic number makes a Pixar file.
    assert!(is_pxr(&rgb));
    for bad in [[0x80, 0xe8, 0, 1], [0xe8, 0x80, 0, 0], [0, 0, 0xe8, 0x80]] {
        assert!(!is_pxr(&bad), "{bad:?}");
    }
}
