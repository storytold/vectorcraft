//! AVIF Open, Place, pixel, color and resolution regressions using original synthetic fixtures
//! (quadrants of four colors and four mid tones, written with libavif's `avifenc`; most are
//! lossless, so colors are compared within a small tolerance for the 10-bit and 4:2:0 ones).

use super::avifread::is_avif;
use super::heifread::is_heif;
use super::*;
#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
use serde_json::json;

include!("../../tests/support/cmd/fileio/tests_avifread.rs");
include!("../../tests/support/cmd/fileio/tests_avifread_import.rs");

const EVERY_FIXTURE: [&[u8]; 13] =
    [QUADRANTS, ALPHA, TEN_BIT, LOSSY_420, GRID, PPI300, ROTATED, ROTATED_300X150, MIRRORED, TONES, TONES_P3_NCLX, TONES_BT2020_NCLX, SEQUENCE];

#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
#[test]
fn quadrants_open_and_place_as_their_pixels() {
    assert_quadrants(&decoded(QUADRANTS), 32, 1, "quadrants.avif");
    for name in ["photo.avif", "unknown.bin"] {
        let mut s = Session::new();
        let encoded = vectorcraft_format::base64_encode(QUADRANTS);
        let opened = s.execute("document.open", &json!({"name": name, "dataBase64": encoded})).unwrap();
        assert_eq!(opened["format"], "avif", "{name}");
        assert_eq!(s.doc().unwrap().doc.artboards[0].rect.size(), craft_geom::Size::new(32.0, 32.0));
        let blob = s.doc().unwrap().doc.images.values().next().unwrap();
        assert_quadrants(&image::load_from_memory(&blob.bytes).unwrap().to_rgba8(), 32, 1, name);
        s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        let placed = s.execute("file.place", &json!({"name": name, "dataBase64": encoded})).unwrap();
        assert_eq!(placed["format"], "avif", "{name}");
    }
    assert!(load::texture_image(QUADRANTS).is_ok());
}

#[test]
fn signatures_and_every_extension() {
    for bytes in EVERY_FIXTURE {
        assert!(is_avif(bytes));
        assert!(!is_heif(bytes));
        assert_eq!(load::detect("unknown.bin", bytes).map(|f| f.id), Some("avif"));
    }
    assert_eq!(load::detect("a.avif", b"invalid").map(|f| f.id), Some("avif"));
    assert!(OPEN_EXTS.contains(&"avif") && PLACE_EXTS.contains(&"avif") && UNASSOCIATED_EXTS.contains(&"avif"));
    // A brand only among the compatible ones counts, the sequence brand too.
    assert!(is_avif(b"\0\0\0\x18ftypmif1\0\0\0\0mif1avif"));
    assert!(is_avif(b"\0\0\0\x14ftypavis\0\0\0\0msf1"));
    // A 64-bit box size (ISO/IEC 14496-12 4.2).
    assert!(is_avif(b"\0\0\0\x01ftyp\0\0\0\0\0\0\0\x18avif\0\0\0\0"));
    // A relink names a damaged file's error only for a format it recognizes.
    assert!(load::is_raster_image(b"\0\0\0\x01ftyp\0\0\0\0\0\0\0\x18avif\0\0\0\0"));
    // HEIC brands, a cut-short `ftyp` and other files aren't AVIF.
    assert!(!is_avif(b"\0\0\0\x18ftypheic\0\0\0\0mif1heic"));
    assert!(!is_avif(b"\0\0\0\x0cftypavif"));
    assert!(!is_avif(b"\x89PNG\r\n\x1a\n"));
    assert!(!is_avif(b""));
}

/// Opening or placing an SVG file reads the links its import left as placeholders, an AVIF file
/// with its own reader: the image is upright, in the box the SVG gives it.
#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
#[test]
fn an_avif_file_that_an_svg_links_to_is_read_with_its_links() {
    use crate::tests::links::{Folder, write};
    use vectorcraft_doc::NodeKind;
    let dir = Folder::new("avif-svg");
    let (pic, art) = (dir.file("art/turned.avif"), dir.file("art/art.svg"));
    write(&pic, ROTATED);
    write(&art, br#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><image href="turned.avif" width="16" height="32"/></svg>"#);
    for command in ["document.open", "file.place"] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        s.execute(command, &json!({"path": art})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let mut images = vec![];
        doc.walk(|n| {
            if let NodeKind::Image(im) = &n.kind {
                images.push((**im).clone());
            }
        });
        let [im] = &images[..] else { panic!("{command}: {} images", images.len()) };
        assert!(im.link.as_ref().is_some_and(|l| l.hash.is_some()), "{command}: {:?}", im.link);
        assert_eq!(image::load_from_memory(&doc.images[&im.key].bytes).unwrap().to_rgba8(), decoded(ROTATED), "{command}");
        let shown = im.xf.transform_rect_bbox(craft_geom::Rect::new(0.0, 0.0, im.width.into(), im.height.into()));
        assert!((shown.height() - shown.width() * 2.0).abs() < 1e-6, "{command}: {shown:?}");
    }
}

#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
#[test]
fn exif_resolution_out_of_range_is_72_ppi() {
    let placed = |ppi| {
        let bytes = tones(&Parts { ppi: Some(ppi), ..Parts::default() });
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        let r = s.execute("file.place", &json!({"name": "a.avif", "dataBase64": vectorcraft_format::base64_encode(&bytes)})).unwrap();
        (load::raster_image(&bytes).unwrap().ppi, r["width"].as_f64().unwrap(), r["height"].as_f64().unwrap())
    };
    assert_eq!(placed([(144, 1), (288, 1)]), (Some((144.0, 288.0)), 16.0, 8.0));
    for ppi in [[(0, 1), (0, 1)], [(300, 1), (0, 1)], [(1, 2), (300, 1)], [(200_000, 1), (300, 1)], [(300, 0), (300, 0)]] {
        assert_eq!(placed(ppi), (None, 32.0, 32.0), "{ppi:?}");
    }
}

#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
#[test]
fn embedded_and_linked_avif_files_survive_a_save_and_a_relink() {
    use crate::tests::links::{Folder, image as placed_image, open, place, save, session, write};
    let shown = |s: &Session, id| {
        let doc = &s.doc().unwrap().doc;
        image::load_from_memory(&doc.images[&placed_image(s, id).key].bytes).unwrap().to_rgba8()
    };
    let dir = Folder::new("avif");
    let (pic, other, saved) = (dir.file("art/quadrants.avif"), dir.file("art/tones.avif"), dir.file("poster.vectorcraft"));
    write(&pic, QUADRANTS);
    write(&other, TONES);
    let mut s = session();
    let id = place(&mut s, &pic);
    assert_eq!(s.execute("links.info", &json!({"id": id.0})).unwrap()["format"], "AVIF");
    assert_quadrants(&shown(&s, id), 32, 1, "linked");
    let r = s.execute("links.relink", &json!({"ids": [id.0], "path": other})).unwrap();
    assert_eq!(r, json!({"relinked": [id.0], "notFound": []}));
    assert_eq!(shown(&s, id), decoded(TONES));
    s.execute("links.relink", &json!({"ids": [id.0], "path": pic})).unwrap();
    s.execute("links.embed", &json!({"ids": [id.0]})).unwrap();
    save(&mut s, &saved);
    // The embedded pixels open without the file they came from.
    std::fs::remove_file(&pic).unwrap();
    let mut s = Session::new();
    open(&mut s, &saved);
    assert!(placed_image(&s, id).link.is_none());
    assert_quadrants(&shown(&s, id), 32, 1, "embedded, saved and reopened");
}
