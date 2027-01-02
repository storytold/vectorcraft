//! HEIC and HEIF Open, Place, pixel, color and resolution regressions using original synthetic
//! fixtures (quadrants of four colors, lossy HEVC, so colors are compared within a tolerance).

use super::heifread::is_heif;
use super::*;
#[cfg(feature = "heif")]
use serde_json::json;

include!("../../tests/support/cmd/fileio/tests_heifread_import.rs");

const PPI300: &[u8] = include_bytes!("../../../tests/fixtures/heif/quadrants-300ppi.heic");

const EVERY_FIXTURE: [&[u8]; 12] =
    [QUADRANTS, ALPHA, TEN_BIT, GRID, GRID16, PPI300, ROTATED, ROTATED_300X150, TONES, TONES_P3_NCLX, TONES_P3_ICC, TONES_P3_ICC_ONLY];

#[cfg(feature = "heif")]
#[test]
fn quadrants_open_and_place_as_their_pixels() {
    assert_quadrants(&decoded(QUADRANTS), 32, "quadrants.heic");
    for name in ["photo.heic", "photo.heif", "unknown.bin"] {
        let mut s = Session::new();
        let encoded = vectorcraft_format::base64_encode(QUADRANTS);
        let opened = s.execute("document.open", &json!({"name": name, "dataBase64": encoded})).unwrap();
        assert_eq!(opened["format"], "heif", "{name}");
        assert_eq!(s.doc().unwrap().doc.artboards[0].rect.size(), craft_geom::Size::new(32.0, 32.0));
        let blob = s.doc().unwrap().doc.images.values().next().unwrap();
        assert_quadrants(&image::load_from_memory(&blob.bytes).unwrap().to_rgba8(), 32, name);
        s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        let placed = s.execute("file.place", &json!({"name": name, "dataBase64": encoded})).unwrap();
        assert_eq!(placed["format"], "heif", "{name}");
    }
    assert!(load::texture_image(QUADRANTS).is_ok());
    // The general brand alone, without `heic`.
    let mut general = QUADRANTS.to_vec();
    assert_eq!(&QUADRANTS[8..28], b"heic\0\0\0\0mif1heicmiaf");
    general[8..12].copy_from_slice(b"mif1");
    general[20..24].copy_from_slice(b"miaf");
    assert_quadrants(&decoded(&general), 32, "mif1 only");
}

#[test]
fn signatures_and_every_extension() {
    for bytes in EVERY_FIXTURE {
        assert!(is_heif(bytes));
        assert_eq!(load::detect("unknown.bin", bytes).map(|f| f.id), Some("heif"));
    }
    for ext in ["heic", "heif"] {
        assert_eq!(load::detect(&format!("a.{ext}"), b"invalid").map(|f| f.id), Some("heif"));
        assert!(OPEN_EXTS.contains(&ext) && PLACE_EXTS.contains(&ext) && UNASSOCIATED_EXTS.contains(&ext), "{ext}");
    }
    // A brand only among the compatible ones counts, and so do the general brands alone.
    assert!(is_heif(b"\0\0\0\x14ftypabcd\0\0\0\0heic"));
    assert!(is_heif(b"\0\0\0\x18ftypmif1\0\0\0\0mif1heix"));
    assert!(is_heif(b"\0\0\0\x18ftypmsf1\0\0\0\0msf1hevc"));
    assert!(is_heif(b"\0\0\0\x18ftypmif1\0\0\0\0mif1miaf"));
    // A 64-bit box size (ISO/IEC 14496-12 4.2).
    assert!(is_heif(b"\0\0\0\x01ftyp\0\0\0\0\0\0\0\x18heic\0\0\0\0"));
    let mut extended = b"\0\0\0\x01ftyp\0\0\0\0\0\0\0\x18heic\0\0\0\0".to_vec();
    extended.extend_from_slice(&QUADRANTS[QUADRANTS.windows(4).position(|w| w == b"meta").unwrap() - 4..]);
    assert_eq!(load::detect("unknown.bin", &extended).map(|f| f.id), Some("heif"));
    // AVIF, with its brand major or compatible, and brands heic-rs doesn't read.
    assert!(!is_heif(b"\0\0\0\x18ftypavif\0\0\0\0mif1miaf"));
    assert!(!is_heif(b"\0\0\0\x1cftypmif1\0\0\0\0mif1avifmiaf"));
    assert!(!is_heif(b"\0\0\0\x1cftypheic\0\0\0\0mif1heicavis"));
    assert!(!is_heif(b"\0\0\0\x18ftyphevx\0\0\0\0hevxiso8"));
    assert!(!is_heif(b"\0\0\0\x18ftypisom\0\0\0\0isomavc1"));
    // A box shorter than its brands, longer than the file, or of another type.
    assert!(!is_heif(b"\0\0\0\x0cftypheic"));
    assert!(!is_heif(b"\0\0\0\x40ftypheic\0\0\0\0mif1"));
    assert!(!is_heif(b"\0\0\0\x14styphei\0\0\0\0\0heic"));
    assert!(!is_heif(b""));
}

#[cfg(feature = "heif")]
#[test]
fn the_containers_rotation_is_applied() {
    // A 32 × 16 image, red then blue, stored with a quarter turn clockwise.
    let img = decoded(ROTATED);
    assert_eq!(img.dimensions(), (16, 32));
    assert!(close(img.get_pixel(8, 4).0, [255, 0, 0, 255], 8), "{:?}", img.get_pixel(8, 4));
    assert!(close(img.get_pixel(8, 27).0, [0, 0, 255, 255], 8), "{:?}", img.get_pixel(8, 27));
    let mut s = Session::new();
    s.execute("document.open", &json!({"name": "a.heic", "dataBase64": vectorcraft_format::base64_encode(ROTATED)})).unwrap();
    assert_eq!(s.doc().unwrap().doc.artboards[0].rect.size(), craft_geom::Size::new(16.0, 32.0));
}

#[cfg(feature = "heif")]
#[test]
fn exif_resolution_sizes_the_image_and_72_ppi_without_it() {
    let got = ppi::resolution(PPI300).unwrap();
    assert!((got.0 - 300.0).abs() < 0.01 && (got.1 - 300.0).abs() < 0.01, "{got:?}");
    assert_eq!(ppi::resolution(QUADRANTS), None);
    let mut s = Session::new();
    s.execute("document.open", &json!({"name": "a.heic", "dataBase64": vectorcraft_format::base64_encode(PPI300)})).unwrap();
    let size = s.doc().unwrap().doc.artboards[0].rect.size();
    assert!((size.width - 7.68).abs() < 0.001 && (size.height - 7.68).abs() < 0.001, "{size:?}");
    let blob = s.doc().unwrap().doc.images.values().next().unwrap();
    let stored = ppi::resolution(&blob.bytes).unwrap();
    assert!((stored.0 - 300.0).abs() < 0.01 && (stored.1 - 300.0).abs() < 0.01);
    // 32 × 16 pixels at 300 ppi across and 150 down, turned a quarter: 16 × 32 pixels at 150 ppi
    // across and 300 down, the same 7.68 × 7.68 pt either way.
    assert_eq!(ppi::resolution(ROTATED_300X150), Some((300.0, 150.0)), "as stored");
    let img = load::raster_image(ROTATED_300X150).unwrap();
    assert_eq!((img.width, img.height, img.ppi), (16, 32, Some((150.0, 300.0))));
    let mut s = Session::new();
    s.execute("document.open", &json!({"name": "a.heic", "dataBase64": vectorcraft_format::base64_encode(ROTATED_300X150)})).unwrap();
    let size = s.doc().unwrap().doc.artboards[0].rect.size();
    assert!((size.width - 7.68).abs() < 0.001 && (size.height - 7.68).abs() < 0.001, "{size:?}");
}

#[cfg(not(feature = "heif"))]
#[test]
fn a_build_without_the_decoder_refuses_heif_files_with_a_message() {
    for bytes in EVERY_FIXTURE {
        assert_eq!(load::detect("unknown.bin", bytes).map(|f| f.id), Some("heif"));
        let error = load::raster_image(bytes).err().unwrap().to_string();
        assert!(error.contains("can't be opened in this build"), "{error}");
    }
    assert_eq!(ppi::resolution(PPI300), None);
}
