//! TIFF, BMP and Targa export through `document.export`: the options reach the files, impossible
//! ones are refused, and the files open again; Targa files, and BMP and PNG files by their other
//! extensions, open and place.

use serde_json::{Value, json};

use super::*;

include!("../../../../engine/src/tests/support/cmd/fileio/tests_tiffbmp.rs");

#[test]
fn targa_color_model_gray_writes_grayscale() {
    let mut s = session();
    let gray = export(&mut s, json!({"format": "tga", "colorModel": "gray"}));
    assert_eq!((gray[2], gray[16], gray[17]), (3, 8, 0), "grayscale, 8 bits by default, no alpha");
    let img = image::load_from_memory_with_format(&gray, image::ImageFormat::Tga).unwrap().to_rgba8();
    assert_eq!(img.dimensions(), (60, 40));
    assert_eq!(img.get_pixel(5, 5).0, [255; 4], "flattened on white");
    let black = img.get_pixel(40, 20).0;
    assert!(black[0] == black[1] && black[1] == black[2] && black[0] < 80, "{black:?}");

    let alpha = export(&mut s, json!({"format": "tga", "colorModel": "gray", "depth": 16}));
    assert_eq!((alpha[2], alpha[16], alpha[17]), (3, 16, 8), "grayscale with an 8-bit alpha");
    let img = image::load_from_memory_with_format(&alpha, image::ImageFormat::Tga).unwrap().to_rgba8();
    assert_eq!(img.get_pixel(5, 5).0[3], 0, "transparent where nothing is drawn");
    assert_eq!(img.get_pixel(40, 20).0[3], 255);

    for file in [gray, alpha] {
        let r = s.execute("document.open", &json!({"name": "back.tga", "dataBase64": vectorcraft_format::base64_encode(&file)})).unwrap();
        assert_eq!(r["format"], "tga");
    }
}

/// The RGBA pixels of the image `document.open` or `file.place` stored for the first object of the
/// active document's first layer.
fn stored_pixels(s: &Session) -> image::RgbaImage {
    let doc = &s.doc().unwrap().doc;
    let im = match &doc.layers[0].children().unwrap()[0].kind {
        vectorcraft_doc::NodeKind::Image(im) => im.clone(),
        other => panic!("expected an image, got {other:?}"),
    };
    image::load_from_memory(&doc.images[&im.key].bytes).unwrap().to_rgba8()
}

/// Targa files open and place at their pixel size with the transparency they store, by any of the
/// four Targa extensions; copied in a file manager they paste as a bitmap; the dialogs list them.
#[test]
fn targa_files_open_and_place() {
    use crate::cmd::clipboard::{PASTE_ORDER, file_flavour};
    let mut s = session();
    let b64 = vectorcraft_format::base64_encode;
    // VectorCraft's own exports: the transparent corner stays transparent at 16 and 32 bits (24
    // bits are flattened on white) and the black rectangle stays black.
    for depth in [16, 24, 32] {
        let tga = export(&mut s, json!({"format": "tga", "depth": depth}));
        let r = s.execute("document.open", &json!({"name": "art.tga", "dataBase64": b64(&tga)})).unwrap();
        assert_eq!((&r["format"], &r["warnings"]), (&json!("tga"), &json!([])), "{depth} bits: {r}");
        assert_eq!(s.doc().unwrap().doc.artboards[0].rect.size(), craft_geom::Size::new(60.0, 40.0));
        let px = stored_pixels(&s);
        assert_eq!(px.dimensions(), (60, 40));
        let corner = if depth == 24 { [255; 4] } else { [0, 0, 0, 0] };
        assert_eq!(px.get_pixel(5, 5).0[3], corner[3], "{depth} bits: the corner's alpha");
        if depth == 24 {
            assert_eq!(px.get_pixel(5, 5).0, corner, "flattened on white");
        }
        let black = px.get_pixel(40, 20).0;
        assert!(black[3] == 255 && black[..3].iter().all(|c| *c < 80), "{depth} bits: {black:?}");
        // The next export starts from the session's document again.
        s = session();
    }
    let tga = export(&mut s, json!({"format": "tga", "depth": 32}));
    for name in ["art.vda", "ART.ICB", "art.vst"] {
        let r = s.execute("document.open", &json!({"name": name, "dataBase64": b64(&tga)})).unwrap();
        assert_eq!(r["format"], "tga", "{name}: {r}");
    }
    s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
    let r = s.execute("file.place", &json!({"name": "art.tga", "dataBase64": b64(&tga)})).unwrap();
    assert_eq!((&r["format"], r["ids"].as_array().map(Vec::len)), (&json!("tga"), Some(1)), "{r}");
    assert_eq!(stored_pixels(&s).get_pixel(5, 5).0[3], 0, "placed with its transparency");
    // Copied in a file manager, a Targa file pastes as a bitmap.
    assert_eq!(file_flavour("art.tga", &tga, &PASTE_ORDER), Some("image/x-tga"));
    let r = s.execute("clipboard.importImage", &json!({"mime": "image/x-tga", "dataBase64": b64(&tga)})).unwrap();
    assert_eq!((&r["count"], &r["pixelWidth"], &r["pixelHeight"]), (&json!(1), &json!(60), &json!(40)), "{r}");
    // The dialogs list the four extensions; the desktop packaging doesn't associate them.
    for e in ["tga", "vda", "icb", "vst"] {
        assert!(OPEN_EXTS.contains(&e) && PLACE_EXTS.contains(&e) && UNASSOCIATED_EXTS.contains(&e), "{e}");
    }
    let targa = ("Targa", &["tga", "vda", "icb", "vst"][..]);
    assert!(open_filters().any(|f| f == targa) && place_filters().any(|f| f == targa));
}

/// BMP files named `.dib` or `.rle` (an RLE8 bitmap) and PNG files named `.pns` open and place as
/// BMP and PNG, in any case; the dialogs and a drop on the window take them by their extension, and
/// the desktop packaging doesn't associate them.
#[test]
fn dib_rle_and_pns_files_open_and_place() {
    let mut s = session();
    let b64 = vectorcraft_format::base64_encode;
    let bmp = export(&mut s, json!({"format": "bmp"}));
    let rle = export(&mut s, json!({"format": "bmp", "depth": 8, "rle": true}));
    assert_eq!(u32::from_le_bytes(rle[30..34].try_into().unwrap()), 1, "RLE8");
    let png = export(&mut s, json!({"format": "png"}));
    for (name, bytes, id) in [
        ("art.dib", &bmp, "bmp"),
        ("ART.DIB", &bmp, "bmp"),
        ("art.rle", &rle, "bmp"),
        ("Art.RLE", &rle, "bmp"),
        ("art.pns", &png, "png"),
        ("ART.PNS", &png, "png"),
    ] {
        assert_eq!(readable_format_for_name(name).map(|f| f.id), Some(id), "{name}");
        let r = s.execute("document.open", &json!({"name": name, "dataBase64": b64(bytes)})).unwrap();
        assert_eq!((&r["format"], &r["warnings"]), (&json!(id), &json!([])), "{name}: {r}");
        assert_eq!(stored_pixels(&s).dimensions(), (60, 40), "{name}");
        s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        let r = s.execute("file.place", &json!({"name": name, "dataBase64": b64(bytes)})).unwrap();
        assert_eq!((&r["format"], r["ids"].as_array().map(Vec::len)), (&json!(id), Some(1)), "{name}: {r}");
        let black = stored_pixels(&s).get_pixel(40, 20).0;
        assert!(black[3] == 255 && black[..3].iter().all(|c| *c < 80), "{name}: {black:?}");
    }
    // The dialogs list the extensions; the desktop packaging doesn't associate them.
    for e in ["dib", "rle", "pns"] {
        assert!(OPEN_EXTS.contains(&e) && PLACE_EXTS.contains(&e) && UNASSOCIATED_EXTS.contains(&e), "{e}");
    }
    let (bitmap, png) = (("BMP", &["bmp", "dib", "rle"][..]), ("PNG", &["png", "pns"][..]));
    assert!(open_filters().any(|f| f == bitmap) && place_filters().any(|f| f == bitmap));
    assert!(open_filters().any(|f| f == png) && place_filters().any(|f| f == png));
    // An export picks BMP or PNG by extension only for `.bmp` and `.png`: an export to one of the
    // other names is refused as before, and save panels don't offer them. An explicit `format`
    // writes that format to any name except `.dws` and `.dwt`, which are refused with their hint.
    let named: Vec<&str> = export_extensions().into_iter().filter(|e| ["bmp", "dib", "rle", "png", "pns"].contains(e)).collect();
    assert_eq!(named, ["png", "bmp"]);
    for (name, id) in [("x.dib", "bmp"), ("x.rle", "bmp"), ("x.pns", "png")] {
        assert!(format_for_name(name).is_none() && writable_format(None, Some(name)).is_err(), "{name}");
        assert_eq!(writable_format(Some(id), Some(name)).map(|f| f.id), Ok(id), "{name}");
        assert!(s.execute("document.export", &json!({"path": name})).is_err(), "{name}");
    }
    for id in ["bmp", "png"] {
        assert!(writable_format(Some(id), Some("x.dwt")).is_err_and(|e| e.contains(".dwt")), "{id}");
    }
}

#[test]
fn the_formats_are_listed_and_write_one_file_per_artboard() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 30, "height": 20, "artboards": 2})).unwrap();
    let r = s.execute("document.formats", &json!({})).unwrap();
    let find = |id: &str| r["formats"].as_array().unwrap().iter().find(|f| f["id"] == id).unwrap().clone();
    let (tiff, bmp, tga) = (find("tiff"), find("bmp"), find("tga"));
    assert_eq!((tiff["write"].as_bool(), tiff["read"].as_bool()), (Some(true), Some(true)));
    assert_eq!((bmp["write"].as_bool(), tga["write"].as_bool(), tga["read"].as_bool()), (Some(true), Some(true), Some(true)));
    for (f, keys) in [
        (&tiff, &["colorModel", "lzw", "byteOrder", "embedIcc", "ppi", "antiAlias"][..]),
        (&bmp, &["colorModel", "depth", "fileFormat", "rle", "flipRows", "reduction", "dither"]),
        (&tga, &["depth", "ppi", "antiAlias", "background"]),
    ] {
        for k in keys {
            assert!(f["options"].get(*k).is_some(), "{} takes {k}", f["id"]);
        }
    }
    assert_eq!(format_for_name("a.tga").map(|f| f.id), Some("tga"));
    let r = s.execute("document.export", &json!({"format": "tiff", "useArtboards": true})).unwrap();
    let files: Vec<&str> = r["files"].as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap()).collect();
    assert_eq!(files, ["Untitled-1-Artboard-1.tif", "Untitled-1-Artboard-2.tif"]);
}
