//! Linked images: what a link records, the preview saved in place of the pixels, finding files
//! that moved, missing and modified files (`document.open`, `links.check`, `links.update`,
//! `links.relink`).

use std::path::{Path, PathBuf};

use craft_geom::Rect;
use serde_json::{Value, json};
use vectorcraft_doc::{Document, ImageObject, LinkInfo, NodeKind, StoredRoot};

use crate::*;

pub(crate) use vectorcraft_engine_test_support::links::{
    BLUE, Folder, RED, bounds, centre_colour, image, near, open, place, png, save, session, settle, write,
};

/// The first image object's JSON in a saved document.
fn saved_image(v: &mut Value) -> &mut Value {
    &mut v["document"]["layers"][0]["kind"]["children"][0]["kind"]
}

#[test]
fn two_folders_under_one_name_are_apart() {
    let a = Folder::new("folder-twice");
    let b = Folder::new("folder-twice");
    write(&a.file("a.txt"), b"a");
    drop(b);
    assert!(a.0.join("a.txt").is_file(), "dropping one folder removed the other");
}

#[test]
fn a_placed_link_records_the_file_and_the_document_saves_only_a_preview() {
    let dir = Folder::new("record");
    let pic = dir.file("art/photo.png");
    let bytes = png(600, 300, RED);
    write(&pic, &bytes);
    settle(&pic);
    let mut s = session();
    let id = place(&mut s, &pic);
    let im = image(&s, id);
    let link = im.link.clone().unwrap();
    assert_eq!((link.path.as_str(), link.size), (pic.as_str(), Some(bytes.len() as u64)));
    assert_eq!(link.hash.as_deref(), Some(vectorcraft_doc::links::hash_bytes(&bytes).as_str()));
    assert!(link.modified.is_some_and(|m| m > 1_600_000_000_000), "{link:?}");
    let blob = &s.doc().unwrap().doc.images[&im.key];
    assert!(blob.proxy.is_some() && !blob.is_proxy(), "full pixels, with a preview to save");
    let doc_path = dir.file("poster.vectorcraft");
    save(&mut s, &doc_path);
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&doc_path).unwrap()).unwrap();
    let entry = &saved["images"][&im.key];
    assert_eq!(entry["proxy"], true);
    assert!(entry["data"].as_str().unwrap().len() * 3 / 4 < bytes.len(), "the preview is smaller than the file");
    let saved_link = saved_image(&mut saved)["link"].clone();
    assert_eq!((saved_link["path"].as_str(), saved_link["relative"].as_str()), (Some(pic.as_str()), Some("art/photo.png")));
    // Embedding keeps the pixels, and no preview is saved for them.
    s.execute("file.place", &json!({"path": pic, "link": false})).unwrap();
    save(&mut s, &doc_path);
    let saved: Value = serde_json::from_slice(&std::fs::read(&doc_path).unwrap()).unwrap();
    assert_eq!(saved["images"][&im.key]["proxy"], Value::Null, "an embedded image shows it too");
}

/// A flat `w`×`h` Photoshop document of one colour (raw RGB, no layers).
fn psd(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
    let mut f = b"8BPS\0\x01\0\0\0\0\0\0\0\x03".to_vec();
    f.extend(h.to_be_bytes());
    f.extend(w.to_be_bytes());
    f.extend([0, 8, 0, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    for v in rgb {
        f.extend(std::iter::repeat_n(v, (w * h) as usize));
    }
    f
}

/// #918: a Photoshop document placed linked shows its merged image, and updates when it changes.
#[test]
fn a_linked_photoshop_document_places_and_updates() {
    let dir = Folder::new("psd");
    let pic = dir.file("art/photo.psd");
    write(&pic, &psd(600, 300, RED));
    let mut s = session();
    let id = place(&mut s, &pic);
    let link = image(&s, id).link.unwrap();
    assert_eq!(link.path, pic);
    assert!(near(centre_colour(&s.doc().unwrap().doc), RED));
    write(&pic, &psd(400, 400, BLUE));
    assert_eq!(s.execute("links.update", &json!({})).unwrap(), json!({"updated": [id.0], "missing": []}));
    let im = image(&s, id);
    assert_eq!((im.width, im.height), (400, 400));
    assert!(near(centre_colour(&s.doc().unwrap().doc), BLUE));
}

/// An uncompressed 24-bit `w`×`h` Targa file of one color.
fn targa(w: u16, h: u16, rgb: [u8; 3]) -> Vec<u8> {
    let mut f = vec![0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    f.extend(w.to_le_bytes());
    f.extend(h.to_le_bytes());
    f.extend([24, 0]);
    let [r, g, b] = rgb;
    f.extend(std::iter::repeat_n([b, g, r], usize::from(w) * usize::from(h)).flatten());
    f
}

/// A Targa file placed linked shows its pixels and updates when it changes, and a link can be
/// relinked to one.
#[test]
fn a_linked_targa_file_places_updates_and_relinks() {
    let dir = Folder::new("tga");
    let pic = dir.file("art/photo.tga");
    write(&pic, &targa(600, 300, RED));
    let mut s = session();
    let id = place(&mut s, &pic);
    assert_eq!(image(&s, id).link.unwrap().path, pic);
    assert!(near(centre_colour(&s.doc().unwrap().doc), RED));
    write(&pic, &targa(400, 400, BLUE));
    assert_eq!(s.execute("links.update", &json!({})).unwrap(), json!({"updated": [id.0], "missing": []}));
    let im = image(&s, id);
    assert_eq!((im.width, im.height), (400, 400));
    assert!(near(centre_colour(&s.doc().unwrap().doc), BLUE));
    let other = dir.file("other/red.vst");
    write(&other, &targa(300, 100, RED));
    let r = s.execute("links.relink", &json!({"ids": [id.0], "path": other})).unwrap();
    assert_eq!(r, json!({"relinked": [id.0], "notFound": []}));
    let im = image(&s, id);
    assert_eq!((im.width, im.height, im.link.unwrap().path), (300, 100, other));
    assert!(near(centre_colour(&s.doc().unwrap().doc), RED));
}

/// A BMP file named `.dib` placed linked shows its pixels, is listed as BMP and updates when it
/// changes; relinked to a PNG named `.pns`, it is listed as PNG.
#[test]
fn linked_dib_and_pns_files_place_update_and_relink() {
    let bmp = |w: u32, h: u32, rgb: [u8; 3]| {
        let mut out = vec![];
        let [r, g, b] = rgb;
        {
            let __dyn: image::DynamicImage = (image::RgbImage::from_pixel(w, h, image::Rgb([r, g, b]))).into();
            let (__w, __h) = (__dyn.width(), __dyn.height());
            let (__layout, __sample, __raw) = match __dyn {
                image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageLuma16(b) => (
                    craft_image_codecs::ChannelLayout::Gray,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                image::DynamicImage::ImageLumaA16(b) => (
                    craft_image_codecs::ChannelLayout::GrayA,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                image::DynamicImage::ImageRgb16(b) => (
                    craft_image_codecs::ChannelLayout::Rgb,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                image::DynamicImage::ImageRgba16(b) => (
                    craft_image_codecs::ChannelLayout::Rgba,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
            };
            let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
            craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Bmp, &craft_image_codecs::EncodeOptions::default())
                .map(|__b| out.extend_from_slice(&__b))
        }
        .unwrap();
        out
    };
    let dir = Folder::new("dib");
    let pic = dir.file("art/scan.DIB");
    write(&pic, &bmp(600, 300, RED));
    let mut s = session();
    let id = place(&mut s, &pic);
    assert!(near(centre_colour(&s.doc().unwrap().doc), RED));
    assert_eq!(s.execute("links.info", &json!({"id": id.0})).unwrap()["format"], "BMP");
    write(&pic, &bmp(400, 400, BLUE));
    assert_eq!(s.execute("links.update", &json!({})).unwrap(), json!({"updated": [id.0], "missing": []}));
    assert!(near(centre_colour(&s.doc().unwrap().doc), BLUE));
    let other = dir.file("other/red.pns");
    write(&other, &png(300, 100, RED));
    assert_eq!(s.execute("links.relink", &json!({"ids": [id.0], "path": other})).unwrap(), json!({"relinked": [id.0], "notFound": []}));
    let im = image(&s, id);
    assert_eq!((im.width, im.height, im.link.unwrap().path), (300, 100, other));
    assert_eq!(s.execute("links.info", &json!({"id": id.0})).unwrap()["format"], "PNG");
}

#[test]
fn the_relative_path_finds_the_file_after_the_folder_moves() {
    let a = Folder::new("move-a");
    let b = Folder::new("move-b");
    let pic = a.file("art/photo.png");
    write(&pic, &png(600, 300, RED));
    let mut s = session();
    let id = place(&mut s, &pic);
    save(&mut s, &a.file("poster.vectorcraft"));
    // Move the document with its links: the old folder is gone.
    std::fs::remove_dir_all(&b.0).unwrap();
    std::fs::rename(&a.0, &b.0).unwrap();
    let r = open(&mut s, &b.file("poster.vectorcraft"));
    assert_eq!((r["missingLinks"].clone(), r["modifiedLinks"].clone()), (json!([]), json!([])), "{r}");
    let moved = b.file("art/photo.png");
    let im = image(&s, id);
    assert_eq!(Path::new(&im.link.unwrap().path), Path::new(&moved), "the link follows the file");
    assert!(!s.doc().unwrap().doc.images[&im.key].is_proxy(), "the file's pixels were read");
    let c = s.execute("links.check", &json!({})).unwrap();
    assert_eq!((c["links"][0]["status"].as_str(), c["missing"].as_u64()), (Some("ok"), Some(0)), "{c}");
    assert!(near(centre_colour(&s.doc().unwrap().doc), RED));
}

/// A document moved to another folder while its linked file is missing keeps the file's relative
/// path when it is saved again, there or in a subfolder, so the file is found once it is back
/// beside the document.
#[test]
fn a_missing_link_keeps_its_relative_path_when_the_moved_document_is_saved() {
    let a = Folder::new("missing-save-a");
    let b = Folder::new("missing-save-b");
    let away = Folder::new("missing-save-away");
    let pic = a.file("art/photo.png");
    write(&pic, &png(600, 300, RED));
    let mut s = session();
    let id = place(&mut s, &pic);
    save(&mut s, &a.file("poster.vectorcraft"));
    // Move the document and its links, then take the links away.
    std::fs::remove_dir_all(&b.0).unwrap();
    std::fs::rename(&a.0, &b.0).unwrap();
    std::fs::rename(b.0.join("art"), away.0.join("art")).unwrap();
    let r = open(&mut s, &b.file("poster.vectorcraft"));
    assert_eq!(r["missingLinks"][0]["name"].as_str(), Some("photo.png"), "{r}");
    save(&mut s, &b.file("poster.vectorcraft"));
    std::fs::create_dir_all(b.0.join("copies")).unwrap();
    save(&mut s, &b.file("copies/poster.vectorcraft"));
    let relative = |path: &str| {
        let mut saved: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        saved_image(&mut saved)["link"]["relative"].as_str().map(str::to_string)
    };
    assert_eq!(relative(&b.file("poster.vectorcraft")).as_deref(), Some("art/photo.png"));
    assert_eq!(relative(&b.file("copies/poster.vectorcraft")).as_deref(), Some("../art/photo.png"));
    // Saved again where the last save put it, the file is still named from the folder it was read from.
    s.execute("document.save", &json!({})).unwrap();
    assert_eq!(relative(&b.file("copies/poster.vectorcraft")).as_deref(), Some("../art/photo.png"));
    // The links come back: both saved documents find the file.
    std::fs::rename(away.0.join("art"), b.0.join("art")).unwrap();
    let moved = b.file("art/photo.png");
    for doc in [b.file("poster.vectorcraft"), b.file("copies/poster.vectorcraft")] {
        let r = open(&mut s, &doc);
        assert_eq!(&r["missingLinks"], &json!([]), "{doc}: {r}");
        assert_eq!(Path::new(&image(&s, id).link.unwrap().path), Path::new(&moved), "{doc}");
    }
}

/// Export Print and Cut PDFs looks for a linked file beside the document, as the other exports do: an
/// image that was missing when a moved document opened is output from its file once that is back.
#[test]
fn print_and_cut_pdfs_find_a_linked_image_beside_the_moved_document() {
    let a = Folder::new("paired-pdf-a");
    let b = Folder::new("paired-pdf-b");
    let away = Folder::new("paired-pdf-away");
    let pic = a.file("art/photo.png");
    write(&pic, &png(600, 300, RED));
    let mut s = session();
    place(&mut s, &pic);
    let cut = s.execute("layer.new", &json!({"name": "Knife"})).unwrap()["id"].clone();
    super::rect(&mut s, 0.0, 0.0, 50.0, 50.0);
    save(&mut s, &a.file("poster.vectorcraft"));
    std::fs::remove_dir_all(&b.0).unwrap();
    std::fs::rename(&a.0, &b.0).unwrap();
    std::fs::rename(b.0.join("art"), away.0.join("art")).unwrap();
    let r = open(&mut s, &b.file("poster.vectorcraft"));
    assert_eq!(r["missingLinks"][0]["name"].as_str(), Some("photo.png"), "{r}");
    let mut warned = |name: &str| {
        let r = s.execute("cut.exportPdfs", &json!({"folder": b.0, "name": name, "cut": cut})).unwrap();
        r["warnings"].to_string().contains("linked image output as its preview")
    };
    assert!(warned("missing"));
    std::fs::rename(away.0.join("art"), b.0.join("art")).unwrap();
    assert!(!warned("found"));
}

/// A file found by name in the document's folder, then missing before the next save, keeps the
/// place it was last found: the saved relative path names that place, not the folder its old
/// relative path named.
#[test]
fn a_file_found_elsewhere_then_missing_keeps_the_place_it_was_found() {
    let dir = Folder::new("found-then-missing");
    let pic = dir.file("art/photo.png");
    write(&pic, &png(600, 300, RED));
    let mut s = session();
    let id = place(&mut s, &pic);
    let doc = dir.file("poster.vectorcraft");
    save(&mut s, &doc);
    let beside = dir.file("photo.png");
    std::fs::rename(&pic, &beside).unwrap();
    let r = open(&mut s, &doc);
    assert_eq!(&r["missingLinks"], &json!([]), "{r}");
    assert_eq!(Path::new(&image(&s, id).link.unwrap().path), Path::new(&beside));
    let away = dir.file("away.png");
    std::fs::rename(&beside, &away).unwrap();
    save(&mut s, &doc);
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&doc).unwrap()).unwrap();
    assert_eq!(saved_image(&mut saved)["link"]["relative"].as_str(), Some("photo.png"));
}

/// After a save in another folder, a file Update Links finds by name beside the saved document,
/// then missing before the next save, keeps the place it was found.
#[test]
fn a_file_update_links_finds_after_a_save_elsewhere_keeps_its_place() {
    let a = Folder::new("update-after-save-as-a");
    let b = Folder::new("update-after-save-as-b");
    let pic = a.file("art/photo.png");
    write(&pic, &png(600, 300, RED));
    let mut s = session();
    let id = place(&mut s, &pic);
    save(&mut s, &a.file("poster.vectorcraft"));
    open(&mut s, &a.file("poster.vectorcraft"));
    let doc = b.file("poster.vectorcraft");
    save(&mut s, &doc);
    let beside = b.file("photo.png");
    std::fs::rename(&pic, &beside).unwrap();
    let r = s.execute("links.update", &json!({"ids": [id.0]})).unwrap();
    assert_eq!(&r["missing"], &json!([]), "{r}");
    assert_eq!(Path::new(&image(&s, id).link.unwrap().path), Path::new(&beside));
    std::fs::remove_file(&beside).unwrap();
    s.execute("document.save", &json!({})).unwrap();
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&doc).unwrap()).unwrap();
    assert_eq!(saved_image(&mut saved)["link"]["relative"].as_str(), Some("photo.png"));
}

/// A file found at its relative path from the folder of the last save, away from its path and from
/// the folder the document was read from, is written relative to where it was found.
#[test]
fn a_file_found_beside_the_last_save_is_written_where_it_was_found() {
    let a = Folder::new("found-beside-save-a");
    let b = Folder::new("found-beside-save-b");
    let c = Folder::new("found-beside-save-c");
    write(&a.file("art/photo.png"), &png(600, 300, RED));
    let mut s = session();
    place(&mut s, &a.file("art/photo.png"));
    save(&mut s, &a.file("poster.vectorcraft"));
    open(&mut s, &a.file("poster.vectorcraft"));
    save(&mut s, &b.file("poster.vectorcraft"));
    std::fs::rename(a.0.join("art"), b.0.join("art")).unwrap();
    save(&mut s, &c.file("poster.vectorcraft"));
    let r = open(&mut s, &c.file("poster.vectorcraft"));
    assert_eq!(&r["missingLinks"], &json!([]), "{r}");
}

/// After a moved document with a missing link is saved in another folder, `links.check` finds the
/// file once it is back at the place its relative path names from the folder the document was
/// read from, which is where the saved file looks for it too.
#[test]
fn a_missing_link_comes_back_where_the_document_saved_elsewhere_looks_for_it() {
    let a = Folder::new("check-after-save-as-a");
    let b = Folder::new("check-after-save-as-b");
    let c = Folder::new("check-after-save-as-c");
    let away = Folder::new("check-after-save-as-away");
    write(&a.file("art/photo.png"), &png(600, 300, RED));
    let mut s = session();
    place(&mut s, &a.file("art/photo.png"));
    save(&mut s, &a.file("poster.vectorcraft"));
    std::fs::remove_dir_all(&b.0).unwrap();
    std::fs::rename(&a.0, &b.0).unwrap();
    std::fs::rename(b.0.join("art"), away.0.join("art")).unwrap();
    open(&mut s, &b.file("poster.vectorcraft"));
    save(&mut s, &c.file("poster.vectorcraft"));
    std::fs::rename(away.0.join("art"), b.0.join("art")).unwrap();
    let r = s.execute("links.check", &json!({})).unwrap();
    let found = r["links"][0]["found"].as_str().map(Path::new);
    assert_eq!((r["missing"].as_u64(), found), (Some(0), Some(Path::new(&b.file("art/photo.png")))), "{r}");
    let r = open(&mut s, &c.file("poster.vectorcraft"));
    assert_eq!(&r["missingLinks"], &json!([]), "{r}");
}

/// Links in symbols, graph designs, patterns and opacity masks are saved with their relative
/// paths, as links in the layers are: after the folder moves, each file is found and its link takes
/// the new path, which the next save writes relative to the document again.
#[test]
fn links_outside_the_layers_find_their_files_after_the_folder_moves() {
    let a = Folder::new("nested-move-a");
    let b = Folder::new("nested-move-b");
    let c = Folder::new("nested-move-c");
    let names = ["layer", "symbol", "design", "pattern", "mask"];
    for (i, name) in (0u8..).zip(names) {
        write(&a.file(&format!("art/{name}.png")), &png(20, 10, [20 + 40 * i, 90, 160]));
    }
    let mut s = session();
    place(&mut s, &a.file("art/layer.png"));
    let id = place(&mut s, &a.file("art/symbol.png"));
    s.execute("symbol.new", &json!({"name": "Mark", "ids": [id.0]})).unwrap();
    let id = place(&mut s, &a.file("art/design.png"));
    s.execute("graph.design", &json!({"new": "Bar"})).unwrap();
    s.execute("edit.clear", &json!({"ids": [id.0]})).unwrap();
    let id = place(&mut s, &a.file("art/pattern.png"));
    s.execute("object.pattern.make", &json!({"ids": [id.0], "edit": false})).unwrap();
    s.execute("edit.clear", &json!({"ids": [id.0]})).unwrap();
    let masked = super::rect(&mut s, 10.0, 10.0, 60.0, 60.0);
    let mask = place(&mut s, &a.file("art/mask.png"));
    s.execute("transparency.makeOpacityMask", &json!({"ids": [masked.0, mask.0]})).unwrap();
    let mut in_layers = vec![];
    s.doc().unwrap().doc.walk(|n| {
        if let NodeKind::Image(im) = &n.kind {
            in_layers.extend(im.link.as_ref().map(|l| l.name().to_string()));
        }
    });
    assert_eq!(in_layers, ["layer.png"], "only one file is shown by an object in the layers");
    // The links' paths, each image checked to show its file's pixels rather than the saved preview.
    let paths = |s: &Session| {
        let d = &s.doc().unwrap().doc;
        let mut out = vec![];
        d.visit_images(|_, im| {
            let l = im.link.as_ref().unwrap();
            assert!(!d.images[&im.key].is_proxy(), "{} shows its preview", l.name());
            out.push(PathBuf::from(&l.path));
        });
        out.sort();
        out
    };
    let files = |dir: &Folder| {
        let mut out: Vec<PathBuf> = names.iter().map(|n| PathBuf::from(dir.file(&format!("art/{n}.png")))).collect();
        out.sort();
        out
    };
    assert_eq!(paths(&s), files(&a));
    save(&mut s, &a.file("poster.vectorcraft"));
    // Move the document with its links: the old folder is gone.
    std::fs::remove_dir_all(&b.0).unwrap();
    std::fs::rename(&a.0, &b.0).unwrap();
    let r = open(&mut s, &b.file("poster.vectorcraft"));
    assert_eq!((r["missingLinks"].clone(), r["modifiedLinks"].clone()), (json!([]), json!([])), "{r}");
    assert_eq!(paths(&s), files(&b), "the links follow the files");
    // Saved again and moved again.
    save(&mut s, &b.file("poster.vectorcraft"));
    std::fs::remove_dir_all(&c.0).unwrap();
    std::fs::rename(&b.0, &c.0).unwrap();
    let r = open(&mut s, &c.file("poster.vectorcraft"));
    assert_eq!((r["missingLinks"].clone(), r["modifiedLinks"].clone()), (json!([]), json!([])), "{r}");
    assert_eq!(paths(&s), files(&c));
}

/// With Update Links: Automatically, a file in a symbol and in the layers that changed and moved
/// with the document is read again for the layers' image and for the symbol's, both are listed by
/// their ids, and both links take its new path, size and hash.
#[test]
fn a_symbols_link_to_a_moved_and_modified_file_takes_its_new_path() {
    let a = Folder::new("nested-modified-a");
    let b = Folder::new("nested-modified-b");
    let pic = a.file("art/photo.png");
    write(&pic, &png(20, 10, RED));
    let mut s = session();
    s.execute("prefs.set", &json!({"key": "updateLinks", "value": "automatically"})).unwrap();
    let id = place(&mut s, &pic);
    s.execute("symbol.new", &json!({"name": "Mark", "ids": [id.0]})).unwrap();
    let in_symbol = stored_image_in(&s, StoredRoot::Symbol(0));
    let id = place(&mut s, &pic);
    save(&mut s, &a.file("poster.vectorcraft"));
    write(&pic, &png(30, 30, BLUE));
    std::fs::remove_dir_all(&b.0).unwrap();
    std::fs::rename(&a.0, &b.0).unwrap();
    let r = open(&mut s, &b.file("poster.vectorcraft"));
    assert_eq!((r["modifiedLinks"].clone(), r["updatedLinks"][0]["ids"].clone()), (json!([]), json!([id.0, in_symbol.0])), "{r}");
    let moved = PathBuf::from(b.file("art/photo.png"));
    let blue = png(30, 30, BLUE);
    let mut images = vec![];
    s.doc().unwrap().doc.visit_images(|_, im| {
        let l = im.link.as_ref().unwrap();
        images.push((PathBuf::from(&l.path), l.size, l.hash.clone(), im.width, im.height, im.key.clone()));
    });
    let key = image(&s, id).key;
    let new = (moved, Some(blue.len() as u64), Some(vectorcraft_doc::links::hash_bytes(&blue)), 30, 30, key);
    assert_eq!(images, [new.clone(), new], "the layers' image, then the symbol's");
}

/// A link inside a symbol that the document records without a relative path, beside a link in the
/// layers to the same file that has one, takes the file's new path after the folder moves.
#[test]
fn a_symbols_link_without_a_relative_path_follows_the_moved_file() {
    let a = Folder::new("nested-unrelative-a");
    let b = Folder::new("nested-unrelative-b");
    let pic = a.file("art/photo.png");
    write(&pic, &png(20, 10, RED));
    let mut s = session();
    let id = place(&mut s, &pic);
    s.execute("symbol.new", &json!({"name": "Mark", "ids": [id.0]})).unwrap();
    place(&mut s, &pic);
    let doc_path = a.file("poster.vectorcraft");
    save(&mut s, &doc_path);
    // Removes the relative path of every link under `v` → how many it removed.
    fn unrelative(v: &mut Value) -> usize {
        match v {
            Value::Object(o) => {
                let own = match o.get_mut("link") {
                    Some(Value::Object(l)) => usize::from(l.remove("relative").is_some()),
                    _ => 0,
                };
                own + o.values_mut().map(unrelative).sum::<usize>()
            }
            Value::Array(a) => a.iter_mut().map(unrelative).sum(),
            _ => 0,
        }
    }
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&doc_path).unwrap()).unwrap();
    assert_eq!(unrelative(&mut saved["document"]["symbols"]), 1, "the symbol's link");
    assert_eq!(unrelative(&mut saved["document"]["layers"].clone()), 1, "the layers' link keeps its relative path");
    std::fs::write(&doc_path, serde_json::to_vec(&saved).unwrap()).unwrap();
    std::fs::remove_dir_all(&b.0).unwrap();
    std::fs::rename(&a.0, &b.0).unwrap();
    let r = open(&mut s, &b.file("poster.vectorcraft"));
    assert_eq!((r["missingLinks"].clone(), r["modifiedLinks"].clone()), (json!([]), json!([])), "{r}");
    let mut paths = vec![];
    s.doc().unwrap().doc.visit_images(|_, im| paths.push(PathBuf::from(&im.link.as_ref().unwrap().path)));
    let moved = PathBuf::from(b.file("art/photo.png"));
    assert_eq!(paths, [moved.clone(), moved], "the layers' link, then the symbol's");
}

/// Update Links gives a distorted image its file's new pixels between the same corners: its
/// Placement Options' fill and clip do not move or clip it. Its transform takes the new pixel size,
/// and Link Info measures its scale at its middle.
#[test]
fn update_links_keeps_a_distorted_images_corners() {
    let dir = Folder::new("distorted-update");
    let photo = dir.file("photo.png");
    write(&photo, &png(20, 10, RED));
    let mut s = session();
    let id = place(&mut s, &photo);
    s.execute("links.placementOptions", &json!({"ids": [id.0], "preserve": "fill", "clip": true})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("object.distort", &json!({"corners": [[240, 300], [260, 300], [300, 400], [200, 400]]})).unwrap();
    let corners = |s: &Session| s.doc().unwrap().doc.node(id).unwrap().image_corners().unwrap();
    let before = corners(&s);
    assert!(s.doc().unwrap().doc.node(id).unwrap().is_distorted_image());
    // The far corner of the pixels as the transform alone places them.
    let far = |s: &Session| {
        let NodeKind::Image(im) = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("an image") };
        im.xf * craft_geom::Point::new(f64::from(im.width), f64::from(im.height))
    };
    let far_before = far(&s);
    // Link Info measures the scale where the effective resolution is measured: at the middle.
    let scale_matches_ppi = |s: &mut Session| {
        let info = s.execute("links.info", &json!({"id": id.0})).unwrap();
        for i in 0..2 {
            let (scale, ppi, eff) = (info["scale"][i].as_f64().unwrap(), info["ppi"][i].as_f64().unwrap(), info["effectivePpi"][i].as_f64().unwrap());
            assert!((scale - ppi / eff * 100.0).abs() < 1e-6, "{info}");
        }
    };
    scale_matches_ppi(&mut s);
    // A copy in a symbol, distorted the same way, shows the same file.
    let copy = place(&mut s, &photo);
    s.execute("links.placementOptions", &json!({"ids": [copy.0], "preserve": "fill", "clip": true})).unwrap();
    s.execute("select.set", &json!({"ids": [copy.0]})).unwrap();
    s.execute("object.distort", &json!({"corners": [[240, 300], [260, 300], [300, 400], [200, 400]]})).unwrap();
    s.execute("symbol.new", &json!({"name": "Mark", "ids": [copy.0]})).unwrap();
    let in_symbol = |s: &Session| {
        let mut out = vec![];
        s.doc().unwrap().doc.symbols[0].art.walk(&mut |n| {
            if let NodeKind::Image(im) = &n.kind {
                out.push((n.is_distorted_image(), (im.width, im.height)));
            }
        });
        out
    };
    let symbol_corners = |s: &Session| {
        let mut out = vec![];
        s.doc().unwrap().doc.symbols[0].art.walk(&mut |n| out.extend(n.image_corners()));
        out
    };
    assert_eq!(in_symbol(&s), [(true, (20, 10))]);
    let symbol_before = symbol_corners(&s);
    assert_eq!(symbol_before.len(), 1);
    write(&photo, &png(60, 20, BLUE));
    let u = s.execute("links.update", &json!({})).unwrap();
    assert_eq!(u["updated"].as_array().unwrap().len(), 2, "{u}");
    let d = &s.doc().unwrap().doc;
    let n = d.node(id).unwrap();
    assert!(n.is_distorted_image());
    assert_eq!(corners(&s), before);
    let NodeKind::Image(im) = &n.kind else { panic!("an image") };
    assert_eq!((im.width, im.height), (60, 20));
    // The transform takes the new pixel size, so a placement by the transform keeps the old size.
    assert!(far(&s).distance(far_before) < 1e-9, "{:?} vs {far_before:?}", far(&s));
    let d = &s.doc().unwrap().doc;
    assert!(!matches!(d.parent_of(id).and_then(|p| d.node(p)).map(|p| &p.kind), Some(NodeKind::Group { clip: true, .. })), "not clipped");
    let mut clipped = false;
    d.symbols[0].art.walk(&mut |n| clipped |= matches!(n.kind, NodeKind::Group { clip: true, .. }));
    assert!(!clipped, "the symbol's image is not clipped");
    assert_eq!(in_symbol(&s), [(true, (60, 20))]);
    assert_eq!(symbol_corners(&s), symbol_before, "the symbol's image keeps its corners");
    scale_matches_ppi(&mut s);
}

/// Relink with scope `all` puts the new file's pixels between the corners of the distorted images
/// in symbols too, and scales each one's transform to the new pixel size, so a placement by the
/// transform keeps the old size.
#[test]
fn relink_of_all_instances_keeps_the_corners_of_distorted_images_in_symbols() {
    let dir = Folder::new("distorted-relink-all");
    let (photo, other) = (dir.file("photo.png"), dir.file("other.png"));
    write(&photo, &png(20, 10, RED));
    write(&other, &png(60, 20, BLUE));
    let mut s = session();
    let id = place(&mut s, &photo);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("object.distort", &json!({"corners": [[150, 100], [250, 110], [260, 200], [140, 190]]})).unwrap();
    let before = s.doc().unwrap().doc.node(id).unwrap().image_corners().unwrap();
    // The far corner of the pixels as the transform alone places them.
    let far = |s: &Session| {
        let NodeKind::Image(im) = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("an image") };
        im.xf * craft_geom::Point::new(f64::from(im.width), f64::from(im.height))
    };
    let far_before = far(&s);
    // A distorted copy in a symbol shows the same file.
    let copy = place(&mut s, &photo);
    s.execute("select.set", &json!({"ids": [copy.0]})).unwrap();
    s.execute("object.distort", &json!({"corners": [[10, 10], [60, 15], [58, 50], [5, 45]]})).unwrap();
    s.execute("symbol.new", &json!({"name": "Mark", "ids": [copy.0]})).unwrap();
    let in_symbol = |s: &Session| {
        let mut out = vec![];
        s.doc().unwrap().doc.symbols[0].art.walk(&mut |n| {
            if let NodeKind::Image(im) = &n.kind {
                out.push((n.image_quad(), (im.width, im.height)));
            }
        });
        out
    };
    let [(Some(symbol_quad), (20, 10))] = in_symbol(&s)[..] else { panic!("one distorted image in the symbol: {:?}", in_symbol(&s)) };
    let r = s.execute("links.relink", &json!({"ids": [id.0], "path": other, "scope": "all"})).unwrap();
    let relinked = r["relinked"].as_array().unwrap();
    assert!(relinked.len() == 2 && relinked.contains(&json!(id.0)), "the image and the symbol's: {r}");
    assert!(r.get("warnings").is_none(), "no preserve was given: {r}");
    let n = s.doc().unwrap().doc.node(id).unwrap().clone();
    assert_eq!((n.is_distorted_image(), n.image_corners().unwrap()), (true, before));
    assert_eq!((image(&s, id).width, image(&s, id).height), (60, 20));
    assert!(far(&s).distance(far_before) < 1e-9, "{:?} vs {far_before:?}", far(&s));
    assert_eq!(in_symbol(&s), [(Some(symbol_quad), (60, 20))], "the symbol's image keeps its corners");
}

/// Relink with scope `all` puts the new file's pixels between the corners of a distorted image in
/// an opacity mask's art.
#[test]
fn relink_of_all_instances_keeps_the_corners_of_a_distorted_image_in_an_opacity_mask() {
    let dir = Folder::new("distorted-relink-mask");
    let (photo, other) = (dir.file("photo.png"), dir.file("other.png"));
    write(&photo, &png(20, 10, RED));
    write(&other, &png(60, 20, BLUE));
    let mut s = session();
    let id = place(&mut s, &photo);
    let masked = super::rect(&mut s, 10.0, 10.0, 60.0, 60.0);
    let mask = place(&mut s, &photo);
    s.execute("select.set", &json!({"ids": [mask.0]})).unwrap();
    s.execute("object.distort", &json!({"corners": [[10, 10], [60, 15], [58, 50], [5, 45]]})).unwrap();
    s.execute("transparency.makeOpacityMask", &json!({"ids": [masked.0, mask.0]})).unwrap();
    // The image in the art of `masked`'s opacity mask: (id, corners, pixel size).
    let in_mask = |s: &Session| {
        let mut out = vec![];
        s.doc().unwrap().doc.visit_stored(|n, place| {
            if let NodeKind::Image(im) = &n.kind
                && place.mask_of == Some(masked)
            {
                out.push((n.id, n.image_quad(), (im.width, im.height)));
            }
        });
        out
    };
    let [(mask_id, Some(quad), (20, 10))] = in_mask(&s)[..] else { panic!("one distorted image in the mask: {:?}", in_mask(&s)) };
    let r = s.execute("links.relink", &json!({"ids": [id.0], "path": other, "scope": "all"})).unwrap();
    let relinked = r["relinked"].as_array().unwrap();
    assert!(relinked.len() == 2 && relinked.contains(&json!(mask_id.0)), "the image and the mask's: {r}");
    assert_eq!(in_mask(&s), [(mask_id, Some(quad), (60, 20))], "the mask's image keeps its corners");
}

/// Relink, Embed and Unembed keep a distorted image's corners, each in one undo step: Relink puts
/// the new file's pixels between them whatever `preserve` and the Placement Options say, Embed
/// keeps the pixels in the document, and Unembed links the image to the file it writes.
#[test]
fn relink_embed_and_unembed_keep_a_distorted_images_corners() {
    let dir = Folder::new("distorted-relink");
    let (photo, other, written) = (dir.file("photo.png"), dir.file("other.png"), dir.file("written.png"));
    write(&photo, &png(20, 10, RED));
    write(&other, &png(60, 20, BLUE));
    let mut s = session();
    let id = place(&mut s, &photo);
    s.execute("links.placementOptions", &json!({"ids": [id.0], "preserve": "fill", "clip": true})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    // Around the artboard's center, where `centre_colour` looks.
    s.execute("object.distort", &json!({"corners": [[150, 100], [250, 110], [260, 200], [140, 190]]})).unwrap();
    let corners = |s: &Session| s.doc().unwrap().doc.node(id).unwrap().image_corners().unwrap();
    let before = corners(&s);
    let distorted = |s: &Session| s.doc().unwrap().doc.node(id).unwrap().is_distorted_image();
    let clipped = |s: &Session| {
        let d = &s.doc().unwrap().doc;
        matches!(d.parent_of(id).and_then(|p| d.node(p)).map(|p| &p.kind), Some(NodeKind::Group { clip: true, .. }))
    };
    let undo_len = |s: &Session| s.doc().unwrap().history.undo.len();
    assert!(near(centre_colour(&s.doc().unwrap().doc), RED));

    let undo = undo_len(&s);
    let r = s.execute("links.relink", &json!({"ids": [id.0], "path": other, "preserve": "fileDimensions"})).unwrap();
    // The given preserve is reported as not applied.
    let warning = format!("preserve was not applied to image {}: an image changed by Perspective Distort or Free Distort keeps its corners", id.0);
    assert_eq!(r, json!({"relinked": [id.0], "notFound": [], "warnings": [warning]}));
    assert_eq!(undo_len(&s), undo + 1);
    assert!(distorted(&s));
    assert_eq!(corners(&s), before);
    assert!(!clipped(&s), "not clipped by its Placement Options");
    let im = image(&s, id);
    assert_eq!((im.width, im.height), (60, 20));
    assert_eq!(im.link.as_ref().map(|l| l.path.as_str()), Some(other.as_str()));
    assert!(near(centre_colour(&s.doc().unwrap().doc), BLUE));

    let r = s.execute("links.embed", &json!({"ids": [id.0]})).unwrap();
    assert_eq!(r["embedded"], json!([id.0]), "{r}");
    assert_eq!(undo_len(&s), undo + 2);
    assert!(distorted(&s));
    assert_eq!(corners(&s), before);
    assert!(image(&s, id).link.is_none());
    assert!(near(centre_colour(&s.doc().unwrap().doc), BLUE));

    // A blank path names no file, and the image stays embedded.
    for blank in ["", " "] {
        assert!(vectorcraft_engine::cmd::links::unembed_path(&s, id.0, blank).is_none());
        let e = s.execute("links.unembed", &json!({"id": id.0, "path": blank})).unwrap_err();
        assert!(e.to_string().contains("dataBase64"), "{e}");
        assert!(image(&s, id).link.is_none(), "{e}");
        assert_eq!(undo_len(&s), undo + 2, "{e}");
    }

    assert!(vectorcraft_engine::cmd::links::unembed_path(&s, id.0, &written).is_some());
    let r = s.execute("links.unembed", &json!({"id": id.0, "path": written})).unwrap();
    assert_eq!(r["id"], json!(id.0), "{r}");
    assert_eq!(undo_len(&s), undo + 3);
    assert!(distorted(&s));
    assert_eq!(corners(&s), before);
    assert!(!clipped(&s));
    let im = image(&s, id);
    assert_eq!((im.width, im.height), (60, 20));
    assert!(im.link.is_some());
    assert!(Path::new(&written).exists());
    assert!(near(centre_colour(&s.doc().unwrap().doc), BLUE));

    // Undo takes each back to the same corners, and the first file's pixels in the end.
    for _ in 0..3 {
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(distorted(&s));
        assert_eq!(corners(&s), before);
    }
    assert_eq!((image(&s, id).width, image(&s, id).height), (20, 10));
    assert!(near(centre_colour(&s.doc().unwrap().doc), RED));
}

#[test]
fn relink_reports_one_preserve_warning_for_two_distorted_images() {
    let dir = Folder::new("distorted-relink-pair");
    let (photo, other) = (dir.file("photo.png"), dir.file("other.png"));
    write(&photo, &png(20, 10, RED));
    write(&other, &png(60, 20, BLUE));
    let mut s = session();
    let (a, b) = (place(&mut s, &photo), place(&mut s, &photo));
    for id in [a, b] {
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.execute("object.distort", &json!({"corners": [[150, 100], [250, 110], [260, 200], [140, 190]]})).unwrap();
    }
    let r = s.execute("links.relink", &json!({"ids": [a.0, b.0], "path": other, "preserve": "fileDimensions"})).unwrap();
    let warning =
        format!("preserve was not applied to images {}, {}: an image changed by Perspective Distort or Free Distort keeps its corners", a.0, b.0);
    assert_eq!(r, json!({"relinked": [a.0, b.0], "notFound": [], "warnings": [warning]}));
}

/// Place with Replace of a distorted image by an image file keeps its corners, in one undo step:
/// the new file's pixels fill them, the new image is linked to that file, and its transform is the
/// old image's scaled to the new pixel size. Undo brings the old image back between the same
/// corners.
#[test]
fn place_with_replace_keeps_a_distorted_images_corners() {
    let dir = Folder::new("distorted-place-replace");
    let (photo, other) = (dir.file("photo.png"), dir.file("other.png"));
    write(&photo, &png(20, 10, RED));
    write(&other, &png(60, 20, BLUE));
    let mut s = session();
    let id = place(&mut s, &photo);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    // Around the artboard's center, where `centre_colour` looks.
    s.execute("object.distort", &json!({"corners": [[150, 100], [250, 110], [260, 200], [140, 190]]})).unwrap();
    let node = |s: &Session, id: NodeId| s.doc().unwrap().doc.node(id).cloned();
    let before = node(&s, id).unwrap().image_corners().unwrap();
    let old_xf = image(&s, id).xf;
    let undo_len = |s: &Session| s.doc().unwrap().history.undo.len();
    let undo = undo_len(&s);

    let r = s.execute("file.place", &json!({"path": other, "replace": true})).unwrap();
    let new = NodeId(r["ids"][0].as_u64().unwrap());
    assert_eq!(undo_len(&s), undo + 1);
    assert!(node(&s, id).is_none(), "the old image is replaced");
    let n = node(&s, new).unwrap();
    assert!(n.is_distorted_image());
    assert_eq!(n.image_corners().unwrap(), before);
    let im = image(&s, new);
    assert_eq!((im.width, im.height), (60, 20));
    assert_eq!(im.link.as_ref().map(|l| l.path.as_str()), Some(other.as_str()));
    let want = old_xf * craft_geom::Affine::scale_non_uniform(20.0 / 60.0, 10.0 / 20.0);
    let diffs: Vec<f64> = im.xf.as_coeffs().iter().zip(want.as_coeffs()).map(|(a, b)| (a - b).abs()).collect();
    assert_eq!(diffs.len(), 6, "{:?} against {want:?}", im.xf);
    assert!(diffs.iter().all(|&d| d < 1e-9), "{:?} against {want:?}", im.xf);
    assert!(near(centre_colour(&s.doc().unwrap().doc), BLUE));

    s.execute("edit.undo", &json!({})).unwrap();
    assert!(node(&s, new).is_none());
    assert_eq!(node(&s, id).unwrap().image_corners().unwrap(), before);
    assert!(near(centre_colour(&s.doc().unwrap().doc), RED));
}

/// Unembed into a folder keeps a distorted image's corners, in one undo step.
#[test]
fn unembed_to_a_folder_keeps_a_distorted_images_corners() {
    let dir = Folder::new("distorted-unembed-folder");
    let (photo, out) = (dir.file("photo.png"), dir.file("out"));
    std::fs::create_dir_all(&out).unwrap();
    write(&photo, &png(20, 10, RED));
    let mut s = session();
    let id = place(&mut s, &photo);
    s.execute("links.embed", &json!({"ids": [id.0]})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("object.distort", &json!({"corners": [[150, 100], [250, 110], [260, 200], [140, 190]]})).unwrap();
    let corners = |s: &Session| s.doc().unwrap().doc.node(id).unwrap().image_corners().unwrap();
    let before = corners(&s);
    let undo = s.doc().unwrap().history.undo.len();
    let r = s.execute("links.unembed", &json!({"ids": [id.0], "folder": out})).unwrap();
    assert_eq!(r["unembedded"][0]["id"], json!(id.0), "{r}");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    assert!(s.doc().unwrap().doc.node(id).unwrap().is_distorted_image());
    assert_eq!(corners(&s), before);
    assert!(image(&s, id).link.is_some());
    assert!(near(centre_colour(&s.doc().unwrap().doc), RED));
}

/// Embed reads the file of a distorted image that shows its saved preview and keeps the file's
/// pixels in the document between the image's corners, in one undo step.
#[test]
fn embed_reads_a_distorted_images_file_between_its_corners() {
    let dir = Folder::new("distorted-embed-preview");
    let photo = dir.file("photo.png");
    // Large enough that the document saves a smaller preview of it.
    write(&photo, &png(600, 300, RED));
    let mut s = session();
    let id = place(&mut s, &photo);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("object.distort", &json!({"corners": [[150, 100], [250, 110], [260, 200], [140, 190]]})).unwrap();
    let corners = |s: &Session| s.doc().unwrap().doc.node(id).unwrap().image_corners().unwrap();
    let before = corners(&s);
    let doc_path = dir.file("poster.vectorcraft");
    save(&mut s, &doc_path);
    std::fs::remove_file(&photo).unwrap();
    open(&mut s, &doc_path);
    assert!(s.doc().unwrap().doc.images[&image(&s, id).key].is_proxy(), "the preview stands in");
    assert!(s.doc().unwrap().doc.node(id).unwrap().is_distorted_image());
    write(&photo, &png(400, 200, BLUE));
    let undo = s.doc().unwrap().history.undo.len();
    let r = s.execute("links.embed", &json!({"ids": [id.0]})).unwrap();
    assert_eq!(r, json!({"embedded": [id.0], "missing": []}));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    let n = s.doc().unwrap().doc.node(id).unwrap().clone();
    assert!(n.is_distorted_image());
    assert_eq!(n.image_corners().unwrap(), before);
    let im = image(&s, id);
    assert_eq!((im.width, im.height, im.link.is_none()), (400, 200, true));
    assert!(!s.doc().unwrap().doc.images[&im.key].is_proxy(), "the file's pixels are in the document");
    assert!(near(centre_colour(&s.doc().unwrap().doc), BLUE));
}

/// Update Links reads a changed file again for the images inside symbols, patterns and opacity
/// masks too: those showing the same content as an image in the layers, and those no object in the
/// layers shows. Each takes the file's place as its own Placement Options say, in one undo step,
/// and the reply lists each by its id.
#[test]
fn update_links_reads_files_again_inside_symbols_patterns_and_masks() {
    let dir = Folder::new("nested-update");
    let (photo, logo) = (dir.file("photo.png"), dir.file("logo.png"));
    write(&photo, &png(20, 10, RED));
    write(&logo, &png(20, 10, [200, 200, 20]));
    let mut s = session();
    // photo.png in the layers, and in a symbol filling its bounds, clipped to them.
    let id = place(&mut s, &photo);
    s.execute("links.placementOptions", &json!({"ids": [id.0], "preserve": "fill", "clip": true})).unwrap();
    s.execute("symbol.new", &json!({"name": "Mark", "ids": [id.0]})).unwrap();
    let in_symbol = stored_image_in(&s, StoredRoot::Symbol(0));
    let id = place(&mut s, &photo);
    // logo.png only in a pattern and in an opacity mask.
    let p = place(&mut s, &logo);
    s.execute("object.pattern.make", &json!({"ids": [p.0], "edit": false})).unwrap();
    s.execute("edit.clear", &json!({"ids": [p.0]})).unwrap();
    let p = stored_image_in(&s, StoredRoot::Pattern { pattern: 0, art: 0 });
    let masked = super::rect(&mut s, 10.0, 10.0, 60.0, 60.0);
    let mask = place(&mut s, &logo);
    s.execute("transparency.makeOpacityMask", &json!({"ids": [masked.0, mask.0]})).unwrap();
    // photo.png wider than the symbol's image is: filling its bounds overflows them.
    let (blue, green) = (png(60, 20, BLUE), png(40, 20, [20, 200, 20]));
    write(&photo, &blue);
    write(&logo, &green);
    let u = s.execute("links.update", &json!({})).unwrap();
    // By file: photo.png in the layers and the symbol, then logo.png in the mask and the pattern.
    assert_eq!(u, json!({"updated": [id.0, in_symbol.0, mask.0, p.0], "missing": []}));
    // (name, size, hash, pixel size) of each image, which shows its file's pixels.
    let images = |s: &Session| {
        let d = &s.doc().unwrap().doc;
        let mut out = vec![];
        d.visit_images(|_, im| {
            let l = im.link.as_ref().unwrap();
            assert!(!d.images[&im.key].is_proxy(), "{} shows its preview", l.name());
            out.push((l.name().to_string(), l.size, l.hash.clone(), (im.width, im.height)));
        });
        out.sort();
        out
    };
    let shown = |name: &str, bytes: &[u8], size| (name.to_string(), Some(bytes.len() as u64), Some(vectorcraft_doc::links::hash_bytes(bytes)), size);
    let logo_now = shown("logo.png", &green, (40, 20));
    let photo_now = shown("photo.png", &blue, (60, 20));
    assert_eq!(images(&s), [logo_now.clone(), logo_now, photo_now.clone(), photo_now]);
    // The symbol's image is clipped to its old bounds.
    let mut clipped = false;
    s.doc().unwrap().doc.symbols[0].art.walk(&mut |n| {
        if let NodeKind::Group { children, clip: true } = &n.kind {
            clipped |=
                matches!(&children[..], [im, c] if matches!(c.kind, NodeKind::Path { clipping: true, .. }) && matches!(im.kind, NodeKind::Image(_)));
        }
    });
    assert!(clipped, "{:?}", s.doc().unwrap().doc.symbols[0].art);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(images(&s).len(), 4, "{:?}", images(&s));
    assert!(images(&s).iter().all(|(_, _, _, size)| *size == (20, 10)), "{:?}", images(&s));
}

/// The files only art outside the layers shows: one in a symbol, a graph design, a pattern and an
/// opacity mask each, no object in the layers linked to any of them.
const NESTED: [&str; 4] = ["symbol.png", "design.png", "pattern.png", "mask.png"];

/// A document whose only links are [`NESTED`]'s files in `dir`.
fn nested_links(dir: &Folder) -> Session {
    for (i, name) in (0u8..).zip(NESTED) {
        write(&dir.file(name), &png(20, 10, [20 + 50 * i, 90, 160]));
    }
    let mut s = session();
    let id = place(&mut s, &dir.file("symbol.png"));
    s.execute("symbol.new", &json!({"name": "Mark", "ids": [id.0]})).unwrap();
    s.execute("edit.clear", &json!({"ids": [s.doc().unwrap().selection.objects[0].0]})).unwrap();
    let id = place(&mut s, &dir.file("design.png"));
    s.execute("graph.design", &json!({"new": "Bar"})).unwrap();
    s.execute("edit.clear", &json!({"ids": [id.0]})).unwrap();
    let id = place(&mut s, &dir.file("pattern.png"));
    s.execute("object.pattern.make", &json!({"ids": [id.0], "edit": false})).unwrap();
    s.execute("edit.clear", &json!({"ids": [id.0]})).unwrap();
    let masked = super::rect(&mut s, 10.0, 10.0, 60.0, 60.0);
    let mask = place(&mut s, &dir.file("mask.png"));
    s.execute("transparency.makeOpacityMask", &json!({"ids": [masked.0, mask.0]})).unwrap();
    s.execute("select.set", &json!({"ids": []})).unwrap();
    s
}

/// The id of the `links.list` row of file `name`.
fn row_id(s: &mut Session, name: &str) -> u64 {
    let list = s.execute("links.list", &json!({})).unwrap();
    let row = list["links"].as_array().unwrap().iter().find(|r| r["name"] == name).unwrap_or_else(|| panic!("{name} in {list}"));
    row["id"].as_u64().unwrap()
}

/// The link of stored object `id`.
fn stored_link(s: &Session, id: u64) -> Option<LinkInfo> {
    match &s.doc().unwrap().doc.stored_node(NodeId(id)).unwrap().0.kind {
        NodeKind::Image(im) => im.link.clone(),
        k => panic!("not an image: {k:?}"),
    }
}

/// The id of the first image stored in the art of `root`.
fn stored_image_in(s: &Session, root: StoredRoot) -> NodeId {
    let mut found = None;
    s.doc().unwrap().doc.visit_stored(|n, place| {
        if found.is_none() && place.root == root && matches!(n.kind, NodeKind::Image(_)) {
            found = Some(n.id);
        }
    });
    found.unwrap_or_else(|| panic!("no image in {root:?}"))
}

/// Images in symbols, graph designs, patterns and opacity masks are listed and checked with ids of
/// their own, one row each with what holds it, and the missing filter counts them.
#[test]
fn links_outside_the_layers_are_listed_and_checked_with_ids() {
    let dir = Folder::new("nested-ids");
    let mut s = nested_links(&dir);
    let list = s.execute("links.list", &json!({})).unwrap();
    let rows = list["links"].as_array().unwrap();
    let owners: Vec<(&str, &str)> = rows.iter().map(|r| (r["name"].as_str().unwrap(), r["owner"]["kind"].as_str().unwrap_or("-"))).collect();
    assert_eq!(owners, [("mask.png", "layers"), ("symbol.png", "symbol"), ("design.png", "graphDesign"), ("pattern.png", "pattern")], "{list}");
    assert_eq!(rows[1]["owner"]["name"], "Mark");
    let masked = s.doc().unwrap().doc.layers[0].children().unwrap().iter().find(|n| n.extras().mask.is_some()).unwrap().id;
    assert_eq!(rows[0]["owner"]["maskOf"], json!(masked.0));
    let ids: std::collections::BTreeSet<u64> = rows.iter().map(|r| r["id"].as_u64().unwrap()).collect();
    assert_eq!(ids.len(), 4, "{list}");
    assert!(rows.iter().all(|r| r["status"] == "ok" && r["linked"] == true), "{list}");
    let check = s.execute("links.check", &json!({})).unwrap();
    let checked: Vec<(&str, &Value)> = check["links"].as_array().unwrap().iter().map(|l| (l["name"].as_str().unwrap(), &l["ids"])).collect();
    assert_eq!(checked.len(), 4, "{check}");
    for (name, ids) in checked {
        assert_eq!(*ids, json!([row_id(&mut s, name)]), "{check}");
    }
    std::fs::remove_file(dir.file("design.png")).unwrap();
    let check = s.execute("links.check", &json!({})).unwrap();
    assert_eq!((check["missing"].as_u64(), check["modified"].as_u64()), (Some(1), Some(0)), "{check}");
    let design = row_id(&mut s, "design.png");
    let missing = s.execute("links.list", &json!({"show": "missing"})).unwrap();
    assert_eq!((missing["missing"].as_u64(), &missing["links"][0]["id"]), (Some(1), &json!(design)), "{missing}");
    let one = s.execute("links.check", &json!({"ids": [design]})).unwrap();
    assert_eq!(one["links"][0]["status"], "missing", "{one}");
}

/// Every links command takes the id of an image outside the layers and acts on that object: Link
/// Info, Go To (which clears the selection and names the symbol), Placement Options, Relink, Update and
/// Embed.
#[test]
fn links_commands_act_on_images_outside_the_layers_by_id() {
    let dir = Folder::new("nested-act");
    let mut s = nested_links(&dir);
    let symbol = row_id(&mut s, "symbol.png");
    let info = s.execute("links.info", &json!({"id": symbol})).unwrap();
    assert_eq!((info["fileName"].as_str(), info["status"].as_str(), info["id"].as_u64()), (Some("symbol.png"), Some("ok"), Some(symbol)), "{info}");
    let other = super::rect(&mut s, 0.0, 0.0, 5.0, 5.0);
    s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
    let go = s.execute("links.goTo", &json!({"id": symbol})).unwrap();
    assert_eq!(
        (go["onCanvas"].clone(), go["owner"]["kind"].clone(), go["owner"]["name"].clone()),
        (json!(false), json!("symbol"), json!("Mark")),
        "{go}"
    );
    assert!(s.doc().unwrap().selection.objects.is_empty(), "nothing on the canvas is selected");
    s.execute("links.placementOptions", &json!({"ids": [symbol], "preserve": "fit"})).unwrap();
    let placement = s.execute("links.placementOptions", &json!({"ids": [symbol]})).unwrap();
    assert_eq!(placement["placement"]["preserve"], "fit");
    // Relink: the symbol's image shows the new file.
    let other = dir.file("other.png");
    write(&other, &png(40, 20, BLUE));
    let r = s.execute("links.relink", &json!({"ids": [symbol], "path": other})).unwrap();
    assert_eq!(r["relinked"], json!([symbol]), "{r}");
    assert_eq!(stored_link(&s, symbol).unwrap().path, other);
    // Update: a changed pattern file is read again for the pattern's image.
    let pattern = row_id(&mut s, "pattern.png");
    let changed = png(30, 30, RED);
    write(&dir.file("pattern.png"), &changed);
    let r = s.execute("links.update", &json!({"ids": [pattern]})).unwrap();
    assert_eq!(r["updated"], json!([pattern]), "{r}");
    assert_eq!(stored_link(&s, pattern).unwrap().size, Some(changed.len() as u64));
    // Embed: the design's image keeps its pixels and no longer links.
    let design = row_id(&mut s, "design.png");
    let r = s.execute("links.embed", &json!({"ids": [design]})).unwrap();
    assert_eq!(r["embedded"], json!([design]), "{r}");
    assert!(stored_link(&s, design).is_none());
    let row = s.execute("links.list", &json!({"show": "embedded"})).unwrap();
    assert_eq!(row["links"][0]["id"], json!(design), "{row}");
    // Relink All Instances takes the other stored objects linked to the same file.
    let mask = row_id(&mut s, "mask.png");
    let r = s.execute("links.relink", &json!({"ids": [symbol], "path": dir.file("mask.png"), "scope": "all"})).unwrap();
    assert_eq!(r["relinked"], json!([symbol]), "{r}");
    let r = s.execute("links.relink", &json!({"ids": [mask], "path": other, "scope": "all"})).unwrap();
    let mut relinked: Vec<u64> = r["relinked"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect();
    relinked.sort();
    let mut both = vec![symbol, mask];
    both.sort();
    assert_eq!(relinked, both, "{r}");
}

/// Two squares with one opacity mask, made of the image placed from `photo` → the squares and the image.
fn squares_with_an_image_mask(photo: &str) -> (Session, [NodeId; 2], NodeId) {
    let mut s = session();
    let squares = [10.0, 90.0].map(|x| super::rect(&mut s, x, 10.0, 60.0, 60.0));
    let image = place(&mut s, photo);
    s.execute("transparency.makeOpacityMask", &json!({"ids": [squares[0].0, image.0]})).unwrap();
    s.edit("Share the mask", |d, _| {
        let shared = d.node(squares[0]).unwrap().extras().mask.clone();
        d.node_mut(squares[1]).unwrap().extras_mut().mask = shared;
        Ok(())
    })
    .unwrap();
    (s, squares, image)
}

/// The image in the opacity mask of each of the objects `ids`, and whether the two objects share one mask.
fn mask_images(s: &Session, ids: [NodeId; 2]) -> ([ImageObject; 2], bool) {
    let masks = ids.map(|id| s.doc().unwrap().doc.node(id).unwrap().extras().mask.as_ref().unwrap().art.clone());
    let images = masks.each_ref().map(|art| {
        let mut found = vec![];
        art.walk(&mut |n| {
            if let NodeKind::Image(im) = &n.kind {
                found.push((**im).clone());
            }
        });
        let [image] = &found[..] else { panic!("a mask with one image: {found:?}") };
        image.clone()
    });
    (images, std::sync::Arc::ptr_eq(&masks[0], &masks[1]))
}

/// Placement Options, Relink, Update Link, Embed and Unembed change an image in an opacity mask that two objects
/// share for both of them, each command in one undo step, and the objects go on sharing the mask.
#[test]
fn an_image_in_a_shared_opacity_mask_changes_for_both_objects() {
    let dir = Folder::new("shared-mask");
    let [photo, other, written] = ["photo.png", "other.png", "written.png"].map(|name| dir.file(name));
    write(&photo, &png(20, 10, RED));
    write(&other, &png(20, 10, BLUE));
    let (mut s, squares, image) = squares_with_an_image_mask(&photo);
    let shown = |s: &Session| {
        let ([shown, _], shared) = mask_images(s, squares);
        assert!(shared, "the objects share the mask");
        shown
    };
    let ids = json!([image.0]);
    s.execute("links.placementOptions", &json!({"ids": ids, "preserve": "fit"})).unwrap();
    assert_eq!(shown(&s).placement.preserve.id(), "fit");
    let r = s.execute("links.relink", &json!({"ids": ids, "path": other})).unwrap();
    assert_eq!(r["relinked"], ids, "{r}");
    assert_eq!(shown(&s).link.unwrap().path, other);
    write(&other, &png(40, 30, BLUE));
    let r = s.execute("links.update", &json!({"ids": ids})).unwrap();
    assert_eq!(r["updated"], ids, "{r}");
    let updated = shown(&s);
    assert_eq!((updated.width, updated.height), (40, 30));
    let r = s.execute("links.embed", &json!({"ids": ids})).unwrap();
    assert_eq!(r["embedded"], ids, "{r}");
    assert_eq!(shown(&s).link, None);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(shown(&s), updated, "one undo step for both objects");
    s.execute("edit.redo", &json!({})).unwrap();
    s.execute("links.unembed", &json!({"id": image.0, "path": written})).unwrap();
    assert_eq!(shown(&s).link.unwrap().path, written);
}

/// The mask of an object that moved alone is a copy, whose image has the id of the one in the mask that the objects
/// shared. Placement Options and Embed by that id change the image in both masks.
#[test]
fn an_image_changes_in_the_opacity_mask_of_an_object_that_moved_alone_too() {
    let dir = Folder::new("moved-mask");
    let photo = dir.file("photo.png");
    write(&photo, &png(20, 10, RED));
    let (mut s, squares, image) = squares_with_an_image_mask(&photo);
    s.execute("object.move", &json!({"ids": [squares[1].0], "dx": 40, "dy": 0})).unwrap();
    let ([at, moved], shared) = mask_images(&s, squares);
    assert!(!shared && at.xf != moved.xf, "the image moved with its object: {at:?}, {moved:?}");
    // Whether the image in each mask has a link, and how it keeps its size.
    let images = |s: &Session| mask_images(s, squares).0.map(|im| (im.link.is_some(), im.placement.preserve.id()));
    s.execute("links.placementOptions", &json!({"ids": [image.0], "preserve": "fit"})).unwrap();
    assert_eq!(images(&s), [(true, "fit"); 2]);
    let r = s.execute("links.embed", &json!({"ids": [image.0]})).unwrap();
    assert_eq!(r["embedded"], json!([image.0]), "{r}");
    assert_eq!(images(&s), [(false, "fit"); 2]);
}

/// Opening a document reports missing and modified files that only art outside the layers shows,
/// by their objects' ids, and those ids stay the same after the document is saved and opened again.
#[test]
fn open_reports_links_outside_the_layers_by_id() {
    let dir = Folder::new("nested-open");
    let mut s = nested_links(&dir);
    let path = dir.file("poster.vectorcraft");
    save(&mut s, &path);
    let ids: Vec<u64> = NESTED.iter().map(|name| row_id(&mut s, name)).collect();
    std::fs::remove_file(dir.file("symbol.png")).unwrap();
    write(&dir.file("pattern.png"), &png(30, 30, RED));
    let r = open(&mut s, &path);
    let names = |k: &str| r[k].as_array().unwrap().iter().map(|l| (l["name"].as_str().unwrap().to_string(), l["ids"].clone())).collect::<Vec<_>>();
    assert_eq!(names("missingLinks"), [("symbol.png".to_string(), json!([ids[0]]))], "{r}");
    assert_eq!(names("modifiedLinks"), [("pattern.png".to_string(), json!([ids[2]]))], "{r}");
    let again: Vec<u64> = NESTED.iter().map(|name| row_id(&mut s, name)).collect();
    assert_eq!(again, ids, "the ids are saved");
}

/// A document whose symbol and mask art repeat the ids of objects in the layers (or have none)
/// opens with ids of their own there, the layer tree's kept; the links commands then tell them apart.
#[test]
fn nested_objects_that_repeat_ids_open_with_ids_of_their_own() {
    let dir = Folder::new("nested-repeat");
    let mut s = nested_links(&dir);
    let layer_image = place(&mut s, &dir.file("symbol.png"));
    let path = dir.file("poster.vectorcraft");
    save(&mut s, &path);
    // The symbol's image takes the id of the image in the layers, the mask's image none.
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    saved["document"]["symbols"][0]["art"]["id"] = json!(layer_image.0);
    let layer = &mut saved["document"]["layers"][0]["kind"]["children"];
    let masked = layer.as_array_mut().unwrap().iter_mut().find(|n| n.get("mask").is_some() || n["extras"].get("mask").is_some()).unwrap();
    let mask = if masked.get("mask").is_some() { &mut masked["mask"] } else { &mut masked["extras"]["mask"] };
    mask["art"]["id"] = json!(0);
    std::fs::write(&path, serde_json::to_vec(&saved).unwrap()).unwrap();
    open(&mut s, &path);
    let list = s.execute("links.list", &json!({})).unwrap();
    let ids: Vec<u64> = list["links"].as_array().unwrap().iter().map(|r| r["id"].as_u64().unwrap()).collect();
    let unique: std::collections::BTreeSet<u64> = ids.iter().copied().collect();
    assert_eq!((ids.len(), unique.len()), (5, 5), "{list}");
    assert!(!ids.contains(&0), "{list}");
    assert_eq!(list["links"][0]["id"], json!(layer_image.0), "the layer tree keeps its ids: {list}");
    let symbol = list["links"].as_array().unwrap().iter().find(|r| r["owner"]["kind"] == "symbol").unwrap()["id"].as_u64().unwrap();
    s.execute("links.embed", &json!({"ids": [symbol]})).unwrap();
    assert!(stored_link(&s, symbol).is_none());
    assert!(image(&s, layer_image).link.is_some(), "the image in the layers stays linked");
}

/// The files of the linked images that the stored brushes of [`brush_links`] are made of: a scatter
/// brush's, an art brush's and a pattern brush's side tile.
const BRUSHED: [(&str, &str, &str); 3] = [("scatter.png", "scatter", "Specks"), ("art.png", "art", "Band"), ("side.png", "pattern", "Frame")];

/// A document whose stored brushes are made of [`BRUSHED`]'s linked images in `dir`. The art
/// brush's image is still in the layers too, so its brush art repeats that object's id; the other
/// two images were cleared from the layers.
fn brush_links(dir: &Folder) -> (Session, NodeId) {
    for (i, (name, ..)) in (0u8..).zip(BRUSHED) {
        write(&dir.file(name), &png(20, 10, [30 + 60 * i, 120, 90]));
    }
    let mut s = session();
    let mut kept = NodeId(0);
    for (name, kind, brush) in BRUSHED {
        let id = place(&mut s, &dir.file(name));
        s.execute("brush.new", &json!({"type": kind, "name": brush, "ids": [id.0]})).unwrap();
        if kind == "art" {
            kept = id;
        } else {
            s.execute("edit.clear", &json!({"ids": [id.0]})).unwrap();
        }
    }
    s.execute("select.set", &json!({"ids": []})).unwrap();
    (s, kept)
}

/// The image in the art of stored brush `name`, as the document stores it.
fn brush_image(s: &Session, name: &str) -> ImageObject {
    let b = vectorcraft_brush::find(&s.doc().unwrap().doc, name).unwrap_or_else(|| panic!("no brush {name}"));
    let mut found = None;
    b.art()[0].walk(&mut |n| {
        if let (None, NodeKind::Image(im)) = (&found, &n.kind) {
            found = Some((**im).clone());
        }
    });
    found.unwrap_or_else(|| panic!("no image in brush {name}"))
}

/// The id of the image in the art of stored brush `name`, as the document stores it.
fn brush_image_id(s: &Session, name: &str) -> u64 {
    let b = vectorcraft_brush::find(&s.doc().unwrap().doc, name).unwrap();
    let mut found = None;
    b.art()[0].walk(&mut |n| {
        if found.is_none() && matches!(n.kind, NodeKind::Image(_)) {
            found = Some(n.id.0);
        }
    });
    found.unwrap()
}

/// Images in the art of stored brushes are listed after the others, one row per image in each brush tile,
/// each with an id no other object has (the layer tree keeps its own), the brush named as what holds it; Check
/// Links and the missing filter count them, and the ids stay the same from one list to the next.
#[test]
fn links_in_stored_brush_art_are_listed_and_checked_with_ids() {
    let dir = Folder::new("brush-ids");
    let (mut s, kept) = brush_links(&dir);
    let list = s.execute("links.list", &json!({})).unwrap();
    let rows = list["links"].as_array().unwrap();
    let owners: Vec<(&str, &Value)> = rows.iter().map(|r| (r["name"].as_str().unwrap(), &r["owner"])).collect();
    let library = vectorcraft_brush::library(&s.doc().unwrap().doc);
    let index = |name: &str| library.iter().position(|b| b.name == name).unwrap();
    assert_eq!(
        owners,
        [
            ("art.png", &Value::Null),
            ("scatter.png", &json!({"kind": "brush", "name": "Specks", "index": index("Specks")})),
            ("art.png", &json!({"kind": "brush", "name": "Band", "index": index("Band")})),
            ("side.png", &json!({"kind": "brush", "name": "Frame", "index": index("Frame"), "tile": "side"})),
        ],
        "{list}"
    );
    assert_eq!(rows[0]["id"], json!(kept.0), "the layer tree keeps its ids: {list}");
    let ids: std::collections::BTreeSet<u64> = rows.iter().map(|r| r["id"].as_u64().unwrap()).collect();
    assert_eq!(ids.len(), 4, "{list}");
    assert!(!ids.contains(&0), "{list}");
    assert!(rows.iter().all(|r| r["status"] == "ok" && r["linked"] == true), "{list}");
    assert_eq!(s.execute("links.list", &json!({})).unwrap(), list, "the same ids each time");
    let other = super::rect(&mut s, 0.0, 0.0, 5.0, 5.0);
    s.execute("edit.clear", &json!({"ids": [other.0]})).unwrap();
    assert_eq!(s.execute("links.list", &json!({})).unwrap(), list, "the same ids after other objects are made");
    let check = s.execute("links.check", &json!({})).unwrap();
    assert_eq!(check["links"].as_array().unwrap().len(), 3, "{check}");
    std::fs::remove_file(dir.file("side.png")).unwrap();
    let check = s.execute("links.check", &json!({})).unwrap();
    assert_eq!(check["missing"].as_u64(), Some(1), "{check}");
    let missing = s.execute("links.list", &json!({"show": "missing"})).unwrap();
    assert_eq!(missing["links"][0]["id"], rows[3]["id"], "{missing}");
}

/// Every links command takes the id of an image in a stored brush's art and acts on that brush's art,
/// never on the image in the layers whose id the art repeated: Link Info, Go To (which clears the
/// selection and names the brush), Placement Options, Relink, Update and Embed. The ids each change
/// gives the art are kept in the library, so the next list names the same rows.
#[test]
fn links_commands_act_on_images_in_stored_brush_art_by_id() {
    let dir = Folder::new("brush-act");
    let (mut s, kept) = brush_links(&dir);
    let band = row_id_owned(&mut s, "art.png", "brush");
    assert_ne!(band, kept.0);
    let info = s.execute("links.info", &json!({"id": band})).unwrap();
    assert_eq!((info["fileName"].as_str(), info["status"].as_str(), info["id"].as_u64()), (Some("art.png"), Some("ok"), Some(band)), "{info}");
    s.execute("select.set", &json!({"ids": [kept.0]})).unwrap();
    let go = s.execute("links.goTo", &json!({"id": band})).unwrap();
    assert_eq!(
        (go["onCanvas"].clone(), go["owner"]["kind"].clone(), go["owner"]["name"].clone()),
        (json!(false), json!("brush"), json!("Band")),
        "{go}"
    );
    assert!(s.doc().unwrap().selection.objects.is_empty(), "nothing on the canvas is selected");
    s.execute("links.placementOptions", &json!({"ids": [band], "preserve": "fit"})).unwrap();
    assert_eq!(s.execute("links.placementOptions", &json!({"ids": [band]})).unwrap()["placement"]["preserve"], "fit");
    assert_eq!(brush_image(&s, "Band").placement.preserve, vectorcraft_doc::links::Preserve::Fit);
    assert_eq!(brush_image_id(&s, "Band"), band, "the brush keeps the id it is listed by");
    assert_ne!(image(&s, kept).placement.preserve, vectorcraft_doc::links::Preserve::Fit, "the image in the layers is left as it was");
    // Relink: the brush's image shows the new file; the image in the layers keeps its file.
    let other = dir.file("other.png");
    write(&other, &png(40, 20, BLUE));
    let r = s.execute("links.relink", &json!({"ids": [band], "path": other})).unwrap();
    assert_eq!(r["relinked"], json!([band]), "{r}");
    assert_eq!(brush_image(&s, "Band").link.unwrap().path, other);
    assert_eq!(image(&s, kept).link.unwrap().path, dir.file("art.png"));
    assert_eq!(row_id_owned(&mut s, "other.png", "brush"), band, "{}", s.execute("links.list", &json!({})).unwrap());
    // Update: a changed file is read again for the scatter brush's image.
    let dots = row_id_owned(&mut s, "scatter.png", "brush");
    let changed = png(30, 30, RED);
    write(&dir.file("scatter.png"), &changed);
    let r = s.execute("links.update", &json!({"ids": [dots]})).unwrap();
    assert_eq!(r["updated"], json!([dots]), "{r}");
    assert_eq!(brush_image(&s, "Specks").link.unwrap().size, Some(changed.len() as u64));
    // Embed: the pattern brush's side tile keeps its pixels and no longer links.
    let frame = row_id_owned(&mut s, "side.png", "brush");
    let r = s.execute("links.embed", &json!({"ids": [frame]})).unwrap();
    assert_eq!(r["embedded"], json!([frame]), "{r}");
    assert!(brush_image(&s, "Frame").link.is_none());
    let embedded = s.execute("links.list", &json!({"show": "embedded"})).unwrap();
    assert_eq!(embedded["links"][0]["id"], json!(frame), "{embedded}");
    // Relink All Instances takes the image in the layers and the brush's image of the same file.
    let r = s.execute("links.relink", &json!({"ids": [kept.0], "path": dir.file("scatter.png"), "scope": "all"})).unwrap();
    assert_eq!(r["relinked"], json!([kept.0]), "{r}");
    let r = s.execute("links.relink", &json!({"ids": [dots], "path": other, "scope": "all"})).unwrap();
    let mut relinked: Vec<u64> = r["relinked"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect();
    relinked.sort();
    let mut both = vec![kept.0, dots];
    both.sort();
    assert_eq!(relinked, both, "{r}");
    assert_eq!(image(&s, kept).link.unwrap().path, other);
    // One undo step puts the brushes back as they were.
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(brush_image(&s, "Specks").link.unwrap().path, dir.file("scatter.png"));
}

/// The id of the `links.list` row of file `name` whose owner is of `kind`.
fn row_id_owned(s: &mut Session, name: &str, kind: &str) -> u64 {
    let list = s.execute("links.list", &json!({})).unwrap();
    let row = list["links"].as_array().unwrap().iter().find(|r| r["name"] == name && r["owner"]["kind"] == kind);
    row.unwrap_or_else(|| panic!("{name} in {kind}: {list}"))["id"].as_u64().unwrap()
}

/// A document saved with links in its stored brushes opens with them reported by the ids the list
/// gives them, and a library entry that does not read as a brush is kept as it was. So are the fields of
/// the other entries that their brushes do not have, in an entry whose art gets ids on opening and in one
/// whose link changes.
#[test]
fn links_in_stored_brush_art_open_by_id_and_unreadable_entries_stay() {
    let dir = Folder::new("brush-open");
    let (mut s, _) = brush_links(&dir);
    let odd = json!({"name": "Odd", "type": "unknown", "art": {"id": 3}});
    s.edit("Odd brush", |d, _| {
        if let Some(list) = d.unknown.get_mut(vectorcraft_brush::DOC_KEY).and_then(Value::as_array_mut) {
            for entry in list.iter_mut().filter(|entry| entry["name"] == "Specks" || entry["name"] == "Band") {
                entry["later"] = json!(1);
                entry["art"]["later"] = json!(2);
            }
            list.push(odd.clone());
        }
        Ok(())
    })
    .unwrap();
    let path = dir.file("poster.vectorcraft");
    save(&mut s, &path);
    std::fs::remove_file(dir.file("scatter.png")).unwrap();
    let r = open(&mut s, &path);
    let dots = row_id_owned(&mut s, "scatter.png", "brush");
    assert_eq!(r["missingLinks"][0]["ids"], json!([dots]), "{r}");
    assert_eq!(brush_image_id(&s, "Specks"), dots, "the library keeps the ids opening gave");
    let band = row_id_owned(&mut s, "art.png", "brush");
    s.execute("links.embed", &json!({"ids": [band]})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let stored = doc.unknown[vectorcraft_brush::DOC_KEY].as_array().unwrap();
    assert_eq!(stored.last(), Some(&odd), "the unreadable entry is left as it was");
    for name in ["Specks", "Band"] {
        let entry = stored.iter().find(|entry| entry["name"] == name).unwrap();
        assert_eq!([&entry["later"], &entry["art"]["later"]], [&json!(1), &json!(2)], "{name}");
    }
    assert!(doc.mounted_art.is_empty());
}

/// The Color Mask of an image in a stored brush's art is made again for the new pixels when Update
/// reads the image's changed file.
#[test]
fn updating_an_image_in_stored_brush_art_makes_its_color_mask_again() {
    let dir = Folder::new("brush-mask");
    let path = dir.file("logo.png");
    write(&path, &png(12, 10, RED));
    let mut s = session();
    let id = place(&mut s, &path);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let hide_white = json!({"background": "colors", "colors": "#ffffff", "contiguous": false, "tolerance": 0, "softness": 0});
    s.execute("addon.image.colorMask", &hide_white).unwrap();
    s.execute("brush.new", &json!({"type": "scatter", "name": "Masked", "ids": [id.0]})).unwrap();
    s.execute("edit.clear", &json!({"ids": [id.0]})).unwrap();
    write(&path, &png(14, 10, BLUE));
    let row = row_id_owned(&mut s, "logo.png", "brush");
    let r = s.execute("links.update", &json!({"ids": [row]})).unwrap();
    assert_eq!(r["updated"], json!([row]), "{r}");
    let doc = &s.doc().unwrap().doc;
    let brush = vectorcraft_brush::find(doc, "Masked").unwrap();
    let mut masks = vec![];
    brush.art()[0].walk(&mut |n| {
        if let (NodeKind::Image(im), Some(m)) = (&n.kind, Document::color_mask_of(n)) {
            masks.push((m.made_for(im), doc.images.contains_key(&m.key)));
        }
    });
    assert_eq!(masks, [(true, true)], "the mask is made for the new pixels");
}

/// An image that is the clipping path of a clip goes on clipping, in the clip group its Placement
/// Options put it in when its file grows, in the layers and in a symbol's art.
#[test]
fn placement_options_clip_an_image_that_is_a_clipping_path_in_its_place() {
    let dir = Folder::new("clip-a-mask");
    let photo = dir.file("photo.png");
    write(&photo, &png(20, 10, RED));
    let mut s = session();
    let mut clips = vec![];
    for _ in 0..2 {
        let art = super::rect(&mut s, 0.0, 0.0, 400.0, 300.0);
        let id = place(&mut s, &photo);
        s.execute("links.placementOptions", &json!({"ids": [id.0], "preserve": "fill", "clip": true})).unwrap();
        // Make Clipping Mask takes no image, so the image gets the role directly, as a file can give it.
        let clip = s
            .edit("Clip by the image", |d, _| {
                d.node_mut(id).unwrap().set_clipping_path(true);
                let group = d.alloc_id();
                Ok(d.wrap(&[art, id], |children| vectorcraft_doc::Node::new(group, NodeKind::Group { children, clip: true }))?)
            })
            .unwrap();
        assert_eq!(s.doc().unwrap().doc.node(clip).unwrap().clipping_path().map(|c| c.id), Some(id));
        clips.push(clip);
    }
    s.execute("symbol.new", &json!({"name": "Mark", "ids": [clips[1].0]})).unwrap();
    write(&photo, &png(60, 20, BLUE));
    s.execute("links.update", &json!({})).unwrap();
    // The clip still clips by its last member, now a clip group of the image and its new clipping path.
    let clips_by_image_group = |n: &vectorcraft_doc::Node| {
        let [art, mask] = &n.children().unwrap()[..] else { panic!("the art and the clipping path: {n:?}") };
        assert!(n.clips() && matches!(art.kind, NodeKind::Path { .. }));
        assert_eq!(n.clipping_path().map(|c| c.id), Some(mask.id));
        let [image, path] = &mask.children().unwrap()[..] else { panic!("the image and its clipping path: {mask:?}") };
        assert!(mask.clips() && matches!(image.kind, NodeKind::Image(_)));
        assert_eq!(mask.clipping_path().map(|c| c.id), Some(path.id));
    };
    let d = &s.doc().unwrap().doc;
    clips_by_image_group(d.node(clips[0]).unwrap());
    let art = &d.symbols[0].art;
    let clip = if art.clips() { art } else { &art.children().unwrap()[0] };
    clips_by_image_group(clip);
}

/// An image that Placement Options clip, alone in a group the user made, goes into a new clip group
/// inside that group when its file grows, in the layers and in a symbol's art; the user's group
/// stays a plain group.
#[test]
fn placement_options_clip_an_image_alone_in_a_group_inside_that_group() {
    let dir = Folder::new("clip-in-group");
    let photo = dir.file("photo.png");
    write(&photo, &png(20, 10, RED));
    let mut s = session();
    let mut groups = vec![];
    for _ in 0..2 {
        let id = place(&mut s, &photo);
        s.execute("links.placementOptions", &json!({"ids": [id.0], "preserve": "fill", "clip": true})).unwrap();
        let g = NodeId(s.execute("object.group", &json!({"ids": [id.0]})).unwrap()["id"].as_u64().unwrap());
        groups.push((g, id));
    }
    let (in_symbol, _) = groups[1];
    s.execute("symbol.new", &json!({"name": "Mark", "ids": [in_symbol.0]})).unwrap();
    write(&photo, &png(60, 20, BLUE));
    s.execute("links.update", &json!({})).unwrap();
    // A plain group holding just a clip group of a clipping path and an image.
    let plain_of_clip = |n: &vectorcraft_doc::Node| match &n.kind {
        NodeKind::Group { children, clip: false } => matches!(&children[..], [c] if matches!(&c.kind,
            NodeKind::Group { children, clip: true } if matches!(&children[..], [im, p]
                if matches!(p.kind, NodeKind::Path { clipping: true, .. }) && matches!(im.kind, NodeKind::Image(_))))),
        _ => false,
    };
    let d = &s.doc().unwrap().doc;
    let (g, id) = groups[0];
    assert!(plain_of_clip(d.node(g).unwrap()), "{:?}", d.node(g));
    assert_ne!(d.parent_of(id), Some(g), "the image is in a new clip group");
    let mut found = false;
    d.symbols[0].art.walk(&mut |n| found |= plain_of_clip(n));
    assert!(found, "{:?}", d.symbols[0].art);
}

#[test]
fn a_missing_link_renders_its_preview_and_relinks() {
    let dir = Folder::new("missing");
    let pic = dir.file("photo.png");
    write(&pic, &png(600, 300, RED));
    let mut s = session();
    let id = place(&mut s, &pic);
    let placed = bounds(&s, id);
    let doc_path = dir.file("poster.vectorcraft");
    save(&mut s, &doc_path);
    std::fs::remove_file(&pic).unwrap();
    let r = open(&mut s, &doc_path);
    assert_eq!(r["missingLinks"], json!([{"name": "photo.png", "path": pic, "ids": [id.0]}]));
    let doc = &s.doc().unwrap().doc;
    assert!(doc.images[&image(&s, id).key].is_proxy(), "the preview stands in");
    assert!(near(centre_colour(doc), RED), "missing still renders");
    let c = s.execute("links.check", &json!({})).unwrap();
    assert_eq!((c["links"][0]["status"].as_str(), c["links"][0]["preview"].as_bool(), c["missing"].as_u64()), (Some("missing"), Some(true), Some(1)));
    assert_eq!(s.execute("links.update", &json!({})).unwrap(), json!({"updated": [], "missing": [id.0]}));
    // Replace: another file, smaller; the image keeps its bounds.
    let other = dir.file("other/blue.png");
    write(&other, &png(300, 100, BLUE));
    let r = s.execute("links.relink", &json!({"ids": [id.0], "path": other})).unwrap();
    assert_eq!(r, json!({"relinked": [id.0], "notFound": []}));
    let im = image(&s, id);
    assert_eq!((im.width, im.height, im.link.unwrap().path), (300, 100, other.clone()));
    let b = bounds(&s, id);
    assert!((b.x0 - placed.x0).abs() < 1e-6 && (b.y1 - placed.y1).abs() < 1e-6, "{b:?} vs {placed:?}");
    assert!(near(centre_colour(&s.doc().unwrap().doc), BLUE));
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(near(centre_colour(&s.doc().unwrap().doc), RED), "one undo step");
    // Relink to Folder: the file of the link's name there.
    write(&dir.file("found/photo.png"), &png(600, 300, BLUE));
    let r = s.execute("links.relink", &json!({"folder": dir.file("found")})).unwrap();
    assert_eq!(r, json!({"relinked": [id.0], "notFound": []}), "nothing selected: every missing link");
    assert!(near(centre_colour(&s.doc().unwrap().doc), BLUE));
    assert!(s.execute("links.relink", &json!({"ids": [id.0]})).is_err(), "path or folder");
}

/// Crop Image and its trim refuse a linked image that shows its preview: the image, its pixels,
/// its link and the history stay as they were, and it can be cropped again once its file is back.
#[test]
fn crop_and_trim_refuse_a_linked_image_that_shows_its_preview() {
    let dir = Folder::new("crop-missing");
    let pic = dir.file("photo.png");
    // Clear but for a block in the middle, so the trim has something to cut.
    let full = image::RgbaImage::from_fn(600, 300, |x, y| {
        let [r, g, b] = RED;
        if (200..400).contains(&x) && (100..200).contains(&y) { image::Rgba([r, g, b, 255]) } else { image::Rgba([0; 4]) }
    });
    let mut bytes = vec![];
    full.write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png).unwrap();
    write(&pic, &bytes);
    let mut s = session();
    let id = place(&mut s, &pic);
    let doc_path = dir.file("poster.vectorcraft");
    save(&mut s, &doc_path);
    std::fs::remove_file(&pic).unwrap();
    open(&mut s, &doc_path);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let before = image(&s, id);
    assert!(s.doc().unwrap().doc.images[&before.key].is_proxy(), "the preview stands in");
    let pixels = s.doc().unwrap().doc.images.clone();
    let b = bounds(&s, id);
    let half = json!([b.x0, b.y0, b.width() / 2.0, b.height()]);
    for p in [json!({"rect": half}), json!({"rect": [b.x0 + 0.3, b.y0 + 0.3, 50, 50], "ppi": 36}), json!({"trim": true})] {
        let e = s.execute("object.cropImage", &p).unwrap_err().to_string();
        assert!(e.contains("the linked image shows its preview"), "{p}: {e}");
        assert_eq!((image(&s, id), bounds(&s, id)), (before.clone(), b), "{p}");
        assert!(s.doc().unwrap().doc.images == pixels, "{p}: the pixels");
        assert!(s.doc().unwrap().history.undo.is_empty(), "{p}: no undo step");
    }
    // The file is back: opened again, the image is trimmed to the block it holds.
    write(&pic, &bytes);
    open(&mut s, &doc_path);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let r = s.execute("object.cropImage", &json!({"trim": true})).unwrap();
    assert_eq!((r["width"].as_u64(), r["height"].as_u64()), (Some(200), Some(100)), "{r}");
}

/// The path of the file image `id` links to.
fn link_path(s: &Session, id: NodeId) -> String {
    image(s, id).link.map(|l| l.path).unwrap_or_default()
}

/// Replace: All Instances relinks every image linked to the same file as the one given, in one
/// undo step; Selected Instances (the default) only the one given.
#[test]
fn relink_all_instances_takes_every_image_of_the_same_file() {
    let dir = Folder::new("relink-all");
    let (pic, other) = (dir.file("photo.png"), dir.file("other.png"));
    write(&pic, &png(60, 30, RED));
    write(&other, &png(60, 30, RED));
    let mut s = session();
    let (a, b, c) = (place(&mut s, &pic), place(&mut s, &pic), place(&mut s, &other));
    let blue = dir.file("new/blue.png");
    write(&blue, &png(60, 30, BLUE));
    let r = s.execute("links.relink", &json!({"ids": [a.0], "path": blue, "scope": "selected"})).unwrap();
    assert_eq!(r, json!({"relinked": [a.0], "notFound": []}));
    assert_eq!(link_path(&s, b), pic, "selected instances: the other copy keeps its file");
    s.execute("edit.undo", &json!({})).unwrap();
    let r = s.execute("links.relink", &json!({"ids": [a.0], "path": blue, "scope": "all"})).unwrap();
    assert_eq!(r, json!({"relinked": [a.0, b.0], "notFound": []}));
    assert_eq!((link_path(&s, a), link_path(&s, b), link_path(&s, c)), (blue.clone(), blue.clone(), other.clone()));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((link_path(&s, a), link_path(&s, b)), (pic.clone(), pic.clone()), "one undo step");
    // The selection stands in for ids.
    s.execute("select.set", &json!({"ids": [b.0]})).unwrap();
    let r = s.execute("links.relink", &json!({"path": blue, "scope": "all"})).unwrap();
    assert_eq!(r["relinked"], json!([b.0, a.0]));
}

/// Replace: Missing Links from This Folder relinks the given links to the chosen file, then every
/// other missing link to the file of its name in that file's folder, in one undo step; names not
/// there are listed in notFound and stay missing.
#[test]
fn relink_missing_links_from_this_folder_finds_the_others_by_name() {
    let dir = Folder::new("relink-missing-folder");
    let names = ["a.png", "b.png", "c.png", "d.png"];
    let mut s = session();
    let ids: Vec<NodeId> = names
        .iter()
        .map(|n| {
            write(&dir.file(n), &png(60, 30, RED));
            place(&mut s, &dir.file(n))
        })
        .collect();
    let doc_path = dir.file("poster.vectorcraft");
    save(&mut s, &doc_path);
    // d.png stays where it was: it isn't missing.
    for n in &names[..3] {
        std::fs::remove_file(dir.file(n)).unwrap();
    }
    open(&mut s, &doc_path);
    let found = dir.file("found/a new name.png");
    write(&found, &png(60, 30, BLUE));
    write(&dir.file("found/b.png"), &png(60, 30, BLUE));
    write(&dir.file("found/d.png"), &png(60, 30, BLUE));
    let r = s.execute("links.relink", &json!({"ids": [ids[0].0], "path": found, "scope": "missingInFolder"})).unwrap();
    assert_eq!(r, json!({"relinked": [ids[0].0, ids[1].0], "notFound": ["c.png"]}));
    let b_found = dir.0.join("found").join("b.png").to_string_lossy().into_owned();
    assert_eq!((link_path(&s, ids[0]), link_path(&s, ids[1])), (found.clone(), b_found));
    assert_eq!((link_path(&s, ids[2]), link_path(&s, ids[3])), (dir.file("c.png"), dir.file("d.png")));
    let c = s.execute("links.check", &json!({})).unwrap();
    assert_eq!(c["missing"], 1, "{c}");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.execute("links.check", &json!({})).unwrap()["missing"], 3, "one undo step");
}

/// Replace: Each Link Separately takes one file for each link, in one undo step.
#[test]
fn relink_each_link_separately_takes_a_file_for_each() {
    let dir = Folder::new("relink-each");
    let (one, two) = (dir.file("one.png"), dir.file("two.png"));
    write(&one, &png(60, 30, RED));
    write(&two, &png(60, 30, RED));
    let mut s = session();
    let (a, b, c) = (place(&mut s, &one), place(&mut s, &one), place(&mut s, &two));
    let (x, y) = (dir.file("new/x.png"), dir.file("new/y.png"));
    write(&x, &png(60, 30, BLUE));
    write(&y, &png(30, 30, BLUE));
    let paths = json!([{"ids": [a.0, b.0], "path": x}, {"ids": [c.0], "path": y}]);
    let r = s.execute("links.relink", &json!({"scope": "each", "paths": paths})).unwrap();
    assert_eq!(r, json!({"relinked": [a.0, b.0, c.0], "notFound": []}));
    assert_eq!((link_path(&s, a), link_path(&s, b), link_path(&s, c)), (x.clone(), x.clone(), y.clone()));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((link_path(&s, a), link_path(&s, c)), (one.clone(), two.clone()), "one undo step");
    // Two entries naming the same file read it once.
    let paths = json!([{"ids": [a.0], "path": y}, {"ids": [c.0], "path": y}]);
    let r = s.execute("links.relink", &json!({"scope": "each", "paths": paths})).unwrap();
    assert_eq!(r["relinked"], json!([a.0, c.0]));
}

/// With copy, a file that can't be shown stops the call before any file is copied into the
/// document's folder.
#[test]
fn relink_each_with_copy_copies_nothing_when_a_file_cant_be_read() {
    let dir = Folder::new("relink-each-copy");
    let (one, two) = (dir.file("doc/one.png"), dir.file("doc/two.png"));
    write(&one, &png(60, 30, RED));
    write(&two, &png(60, 30, RED));
    let mut s = session();
    let (a, c) = (place(&mut s, &one), place(&mut s, &two));
    save(&mut s, &dir.file("doc/poster.vectorcraft"));
    let (x, bad) = (dir.file("new/x.png"), dir.file("new/broken.png"));
    write(&x, &png(60, 30, BLUE));
    write(&bad, b"not an image");
    let paths = json!([{"ids": [a.0], "path": x}, {"ids": [c.0], "path": bad}]);
    assert!(s.execute("links.relink", &json!({"scope": "each", "paths": paths, "copy": true})).is_err());
    assert!(!Path::new(&dir.file("doc/x.png")).exists(), "no copy is left behind");
    assert_eq!(link_path(&s, a), one);
}

/// With copy, for a client whose read roots don't hold the document's folder: the reply names the
/// copy by its file name, and a copy refused there keeps the write root and names the folder and
/// the file by their names.
#[test]
fn relink_with_copy_names_the_documents_folder_by_its_name_outside_the_read_roots() {
    use crate::file_access::{AutomationRoots, confine};

    let dir = Folder::new("relink-copy-roots");
    let one = dir.file("doc/one.png");
    write(&one, &png(60, 30, RED));
    let mut s = session();
    let a = place(&mut s, &one);
    save(&mut s, &dir.file("doc/poster.vectorcraft"));
    let x = dir.file("new/x.png");
    write(&x, &png(60, 30, BLUE));
    let (new, doc) = (Path::new(&x).parent().unwrap().to_path_buf(), Path::new(&one).parent().unwrap().to_path_buf());
    let hidden = doc.to_string_lossy().into_owned();
    let p = json!({"ids": [a.0], "path": x, "copy": true});

    let writes_there = AutomationRoots::new(&[new.as_path()], &[doc.as_path()]).unwrap();
    let r = confine(writes_there.as_ref(), || s.execute("links.relink", &p)).unwrap();
    assert_eq!(r["copied"], json!([{"from": x, "to": "x.png"}]), "{r}");
    assert!(!r.to_string().contains(&hidden), "{r}");
    std::fs::remove_file(dir.file("doc/x.png")).unwrap();

    let elsewhere = AutomationRoots::new(&[new.as_path()], &[new.as_path()]).unwrap();
    let root = crate::cmd::findfiles::plain(std::fs::canonicalize(&new).unwrap()).display().to_string();
    let e = confine(elsewhere.as_ref(), || s.execute("links.relink", &p)).unwrap_err().to_string();
    assert_eq!(e, format!("doc: automation path rejected: outside the write root {root}: x.png"));
    assert!(!Path::new(&dir.file("doc/x.png")).exists());
}

/// A scope or paths that doesn't fit is refused, and nothing is relinked.
#[test]
fn relink_refuses_scopes_and_paths_that_dont_fit() {
    let dir = Folder::new("relink-bad-scope");
    let pic = dir.file("photo.png");
    write(&pic, &png(60, 30, RED));
    let mut s = session();
    let a = place(&mut s, &pic);
    let blue = dir.file("blue.png");
    write(&blue, &png(60, 30, BLUE));
    let bad = [
        json!({"ids": [a.0], "path": blue, "scope": "everything"}),
        json!({"ids": [a.0], "path": blue, "scope": 3}),
        json!({"scope": "each"}),
        json!({"scope": "each", "paths": []}),
        json!({"scope": "each", "paths": [{"ids": [a.0]}]}),
        json!({"scope": "each", "paths": [{"path": blue}]}),
        json!({"scope": "each", "paths": [{"ids": ["one"], "path": blue}]}),
        json!({"scope": "each", "paths": [{"ids": [a.0], "path": blue}, {"ids": [a.0], "path": pic}]}),
        json!({"scope": "each", "paths": [{"ids": [a.0], "path": blue}], "path": blue}),
        json!({"scope": "each", "paths": [{"ids": [a.0], "path": blue}], "ids": [a.0]}),
        json!({"scope": "all", "paths": [{"ids": [a.0], "path": blue}]}),
        json!({"ids": [a.0], "paths": [{"ids": [a.0], "path": blue}]}),
        json!({"ids": [a.0], "folder": dir.0.to_string_lossy(), "scope": "missingInFolder"}),
        json!({"ids": [a.0], "scope": "missingInFolder"}),
    ];
    for p in bad {
        assert!(s.execute("links.relink", &p).is_err(), "{p}");
        assert_eq!(link_path(&s, a), pic, "{p} relinks nothing");
    }
}

/// A link stored as a classic Mac OS path (`Disk:Folder:file`, as older `.ai` files keep them) is
/// named by its last component: the Links panel shows that name and its folder, Relink to Folder
/// looks for that name, and the document's own folder is searched for it. The stored path is kept.
#[test]
fn a_classic_mac_path_is_found_by_its_file_name() {
    const CLASSIC: &str = "Macintosh HD:Images:photo.png";
    let dir = Folder::new("classic-mac");
    let pic = dir.file("art/photo.png");
    write(&pic, &png(600, 300, RED));
    let mut s = session();
    place(&mut s, &pic);
    let mut v: Value = serde_json::from_slice(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
    saved_image(&mut v)["link"] = json!({ "path": CLASSIC });
    let doc_path = dir.file("poster.vectorcraft");
    write(&doc_path, &serde_json::to_vec(&v).unwrap());
    let r = open(&mut s, &doc_path);
    let id = s.doc().unwrap().doc.layers[0].children().unwrap()[0].id;
    assert_eq!(r["missingLinks"], json!([{"name": "photo.png", "path": CLASSIC, "ids": [id.0]}]));
    let i = s.execute("links.info", &json!({"id": id.0})).unwrap();
    assert_eq!(
        (i["fileName"].as_str(), i["location"].as_str(), i["path"].as_str()),
        (Some("photo.png"), Some("Macintosh HD:Images"), Some(CLASSIC)),
        "{i}"
    );
    // Relink to Folder: the file of the link's name there.
    let r = s.execute("links.relink", &json!({"ids": [id.0], "folder": dir.file("found")})).unwrap();
    assert_eq!(r, json!({"relinked": [], "notFound": ["photo.png"]}));
    write(&dir.file("found/photo.png"), &png(600, 300, BLUE));
    let r = s.execute("links.relink", &json!({"ids": [id.0], "folder": dir.file("found")})).unwrap();
    assert_eq!(r, json!({"relinked": [id.0], "notFound": []}));
    assert!(near(centre_colour(&s.doc().unwrap().doc), BLUE));
    // The document's folder: the file of the link's name beside the document.
    write(&dir.file("photo.png"), &png(600, 300, RED));
    let r = open(&mut s, &doc_path);
    assert_eq!((r["missingLinks"].clone(), r["modifiedLinks"].clone()), (json!([]), json!([])), "{r}");
    assert!(near(centre_colour(&s.doc().unwrap().doc), RED));
}

/// A `w`×`h` PNG of noise cut to half its length: its header reads, its pixels don't.
pub(crate) fn cut_png(w: u32, h: u32) -> Vec<u8> {
    let img = image::RgbImage::from_fn(w, h, |x, y| {
        let v = x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(40_503).rotate_left(13);
        image::Rgb([v as u8, (v >> 8) as u8, (v >> 16) as u8])
    });
    let mut out = vec![];
    {
        let __dyn: image::DynamicImage = img.into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| out.extend_from_slice(&__b))
    }
    .unwrap();
    out.truncate(out.len() / 2);
    out
}

/// A linked file whose pixels can't be read (cut short) isn't shown: Relink is an error, and
/// Update Links and Open (Update Links: Automatically) count it as missing. The image keeps what
/// it showed.
#[test]
fn a_linked_file_whose_pixels_cant_be_read_is_not_shown() {
    let dir = Folder::new("cut");
    let pic = dir.file("photo.png");
    write(&pic, &png(600, 300, RED));
    let mut s = session();
    let id = place(&mut s, &pic);
    let shown = image(&s, id);
    let doc_path = dir.file("poster.vectorcraft");
    save(&mut s, &doc_path);
    let cut = dir.file("cut.png");
    write(&cut, &cut_png(300, 100));
    let e = s.execute("links.relink", &json!({"ids": [id.0], "path": cut})).unwrap_err();
    assert!(e.to_string().ends_with("the image's pixels can't be read"), "{e}");
    write(&pic, &cut_png(300, 100));
    assert_eq!(s.execute("links.update", &json!({})).unwrap(), json!({"updated": [], "missing": [id.0]}));
    assert_eq!(image(&s, id), shown);
    assert!(near(centre_colour(&s.doc().unwrap().doc), RED));
    s.execute("prefs.set", &json!({"key": "updateLinks", "value": "automatically"})).unwrap();
    let r = open(&mut s, &doc_path);
    assert_eq!((r["missingLinks"][0]["ids"].clone(), r["updatedLinks"].clone()), (json!([id.0]), json!([])), "{r}");
    assert!(near(centre_colour(&s.doc().unwrap().doc), RED), "the image still shows its preview");
}

#[test]
fn a_modified_link_follows_the_update_links_preference() {
    let dir = Folder::new("modified");
    let pic = dir.file("photo.png");
    write(&pic, &png(600, 300, RED));
    let mut s = session();
    let id = place(&mut s, &pic);
    let placed = bounds(&s, id);
    let doc_path = dir.file("poster.vectorcraft");
    save(&mut s, &doc_path);
    write(&pic, &png(400, 400, BLUE));
    let c = s.execute("links.check", &json!({})).unwrap();
    assert_eq!((c["links"][0]["status"].as_str(), c["modified"].as_u64()), (Some("modified"), Some(1)), "{c}");

    // Ask When Modified (the default): reported, left as it was.
    let r = open(&mut s, &doc_path);
    assert_eq!((r["modifiedLinks"][0]["ids"].clone(), r["updatedLinks"].clone()), (json!([id.0]), json!([])), "{r}");
    assert!(near(centre_colour(&s.doc().unwrap().doc), RED), "the preview until updated");
    let r = s.execute("links.update", &json!({})).unwrap();
    assert_eq!(r, json!({"updated": [id.0], "missing": []}));
    let im = image(&s, id);
    assert_eq!((im.width, im.height), (400, 400));
    let b = bounds(&s, id);
    assert!((b.width() - placed.width()).abs() < 1e-6 && (b.height() - placed.height()).abs() < 1e-6, "keeps its bounds: {b:?}");
    assert!(near(centre_colour(&s.doc().unwrap().doc), BLUE));
    assert_eq!(s.doc().unwrap().history.undo.last().unwrap().label, "Update Links");
    let c = s.execute("links.check", &json!({})).unwrap();
    assert_eq!(c["links"][0]["status"], "ok");
    assert_eq!(s.execute("links.update", &json!({})).unwrap()["updated"], json!([]), "nothing left to update");

    // Automatically: read again as the document opens.
    s.execute("prefs.set", &json!({"key": "updateLinks", "value": "automatically"})).unwrap();
    let r = open(&mut s, &doc_path);
    assert_eq!((r["modifiedLinks"].clone(), r["updatedLinks"][0]["ids"].clone()), (json!([]), json!([id.0])), "{r}");
    assert!(near(centre_colour(&s.doc().unwrap().doc), BLUE));
    assert!(s.doc().unwrap().history.undo.is_empty(), "opening is not an undo step");
}

/// Preferences › File Handling › Use Low Resolution Proxy for Linked EPS (#394): an unchanged linked
/// `.eps` keeps its saved preview on open; Update Links still reads a modified file when set to
/// Automatically.
#[test]
fn low_res_proxy_eps_keeps_unchanged_preview_and_automatic_update_reads_modified_eps() {
    let dir = Folder::new("eps-proxy");
    let pic = dir.file("photo.eps");
    write(&pic, &png(600, 300, RED));
    let mut s = session();
    let id = place(&mut s, &pic);
    let doc_path = dir.file("poster.vectorcraft");
    save(&mut s, &doc_path);
    s.execute("prefs.set", &json!({"key": "lowResProxyEps", "value": true})).unwrap();
    s.execute("prefs.set", &json!({"key": "updateLinks", "value": "askWhenModified"})).unwrap();
    let r = open(&mut s, &doc_path);
    assert_eq!((r["modifiedLinks"].clone(), r["updatedLinks"].clone()), (json!([]), json!([])), "{r}");
    assert!(near(centre_colour(&s.doc().unwrap().doc), RED), "unchanged EPS stays on its preview");
    assert!(s.doc().unwrap().doc.images[&image(&s, id).key].is_proxy());
    write(&pic, &png(400, 400, BLUE));
    s.execute("prefs.set", &json!({"key": "updateLinks", "value": "automatically"})).unwrap();
    let r = open(&mut s, &doc_path);
    assert_eq!(r["updatedLinks"][0]["ids"].clone(), json!([id.0]), "modified EPS updates on open: {r}");
    assert!(!s.doc().unwrap().doc.images[&image(&s, id).key].is_proxy());
    assert!(near(centre_colour(&s.doc().unwrap().doc), BLUE));
}

#[test]
fn svg_export_keeps_restored_links_that_share_saved_pixels() {
    let dir = Folder::new("svg-distinct-links-shared-pixels");
    let (a, b) = (dir.file("a&photo.png"), dir.file("b'photo.png"));
    let pixels = png(600, 300, RED);
    write(&a, &pixels);
    write(&b, &pixels);
    let mut s = session();
    let (first, second) = (place(&mut s, &a), place(&mut s, &b));
    let path = dir.file("art.vectorcraft");
    save(&mut s, &path);
    std::fs::remove_file(&a).unwrap();
    std::fs::remove_file(&b).unwrap();
    open(&mut s, &path);
    let key = image(&s, first).key;
    assert_eq!(image(&s, second).key, key);
    assert!(s.doc().unwrap().doc.images[&key].is_proxy());

    write(&a, &pixels);
    for (second_pixels, changed) in [(&pixels, false), (&png(600, 300, BLUE), true)] {
        write(&b, second_pixels);
        let reply = s.execute("document.serialize", &json!({ "format": "svg", "images": "link" })).unwrap();
        let output = svg_text(&reply);
        assert!(output.contains(&format!("xlink:href=\"{}\"", vectorcraft_svg::xml_escape(&a))), "{output}");
        assert!(output.contains(&format!("xlink:href=\"{}\"", vectorcraft_svg::xml_escape(&b))), "{output}");
        let warnings = reply["warnings"].to_string();
        assert_eq!(warnings.contains("changed or unverifiable linked image source"), changed, "{warnings}");
        assert!(!warnings.contains("linked image output as its preview"), "{warnings}");
    }

    let moved = dir.file("moved/art.vectorcraft");
    let relative = dir.file("moved/b'photo.png");
    write(&moved, &std::fs::read(&path).unwrap());
    std::fs::remove_file(&a).unwrap();
    std::fs::remove_file(&b).unwrap();
    open(&mut s, &moved);
    assert_eq!(image(&s, first).key, image(&s, second).key);
    write(&a, &pixels);
    write(&relative, &png(600, 300, BLUE));
    let p = json!({"format": "svg", "images": "link"});
    let output = svg_text(&s.execute("document.serialize", &p).unwrap());
    assert!(output.contains(&format!("xlink:href=\"{}\"", vectorcraft_svg::xml_escape(&a))), "{output}");
    assert!(output.contains(&format!("xlink:href=\"{}\"", vectorcraft_svg::xml_escape(&relative))), "{output}");
    assert!(!output.contains(&format!("xlink:href=\"{}\"", vectorcraft_svg::xml_escape(&b))), "{output}");
}

#[test]
fn links_from_older_files_load_and_keep_their_pixels() {
    let dir = Folder::new("legacy");
    let pic = dir.file("photo.png");
    let bytes = png(600, 300, RED);
    write(&pic, &bytes);
    let mut s = session();
    s.execute("file.place", &json!({"path": pic, "at": [200, 150], "link": false})).unwrap();
    // As older versions saved a link: the path alone, the pixels embedded.
    let mut v: Value = serde_json::from_slice(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
    saved_image(&mut v)["link"] = json!(pic);
    v["format"] = json!("drawcraft");
    let legacy = serde_json::to_vec(&v).unwrap();
    let doc_path = dir.file("old.drawcraft");
    write(&doc_path, &legacy);
    let r = open(&mut s, &doc_path);
    assert_eq!((r["missingLinks"].clone(), r["modifiedLinks"].clone()), (json!([]), json!([])), "{r}");
    let st = s.doc().unwrap();
    let id = st.doc.layers[0].children().unwrap()[0].id;
    let im = image(&s, id);
    let link = im.link.unwrap();
    assert_eq!((link.path.as_str(), link.size), (pic.as_str(), Some(bytes.len() as u64)), "the details are filled in");
    assert!(s.doc().unwrap().doc.images[&im.key].proxy.is_some(), "a preview to save from now on");
    // Gone, the embedded pixels still show.
    std::fs::remove_file(&pic).unwrap();
    let r = open(&mut s, &doc_path);
    assert_eq!(r["missingLinks"][0]["name"], "photo.png");
    assert!(!s.doc().unwrap().doc.images[&im.key].is_proxy());
    assert!(near(centre_colour(&s.doc().unwrap().doc), RED));
}

#[test]
fn without_a_file_system_the_saved_preview_shows() {
    // What the web does: the document arrives as bytes and no linked file can be read.
    let dir = Folder::new("web");
    let pic = dir.file("photo.png");
    write(&pic, &png(600, 300, RED));
    let mut s = session();
    let id = place(&mut s, &pic);
    let saved = vectorcraft_format::save(&s.doc().unwrap().doc, false);
    std::fs::remove_file(&pic).unwrap();
    let doc = vectorcraft_format::load(&saved).unwrap();
    assert_eq!(doc.images.len(), 1);
    assert!(doc.images.values().all(|b| b.is_proxy()));
    assert!(near(centre_colour(&doc), RED), "the preview renders");
    let r = s.execute("document.open", &json!({"name": "poster.vectorcraft", "dataBase64": vectorcraft_format::base64_encode(&saved)})).unwrap();
    assert_eq!(r["missingLinks"][0]["ids"], json!([id.0]));
    assert!(near(centre_colour(&s.doc().unwrap().doc), RED));
    // Exports carry the preview.
    let svg = s.execute("document.serialize", &json!({"format": "svg"})).unwrap();
    assert!(svg["text"].as_str().unwrap().contains("data:image/png;base64,"));
}

#[test]
fn relative_paths_are_written_against_the_saved_file() {
    let mut d = Document::new(10.0, 10.0);
    let (lid, nid) = (d.layers[0].id, d.alloc_id());
    let root = if cfg!(windows) { "C:\\work" } else { "/work" };
    let sep = std::path::MAIN_SEPARATOR;
    let im = ImageObject {
        key: "k".into(),
        width: 1,
        height: 1,
        xf: Default::default(),
        link: Some(LinkInfo::new(format!("{root}{sep}art{sep}a.png"))),
        placement: Default::default(),
        pixels: None,
    };
    d.insert(Some(lid), 0, vectorcraft_doc::Node::new(nid, NodeKind::Image(Box::new(im)))).unwrap();
    let rel = |dest: String| {
        let d = cmd::links::with_relative_paths(&d, Default::default(), &dest).unwrap_or_else(|| d.clone());
        match &d.node(nid).unwrap().kind {
            NodeKind::Image(im) => im.link.as_ref().unwrap().relative.clone(),
            _ => None,
        }
    };
    assert_eq!(rel(format!("{root}{sep}doc.vectorcraft")).as_deref(), Some("art/a.png"));
    assert_eq!(rel(format!("{root}{sep}docs{sep}deep{sep}doc.vectorcraft")).as_deref(), Some("../../art/a.png"));
    assert_eq!(rel(format!("{root}{sep}art{sep}doc.vectorcraft")).as_deref(), Some("a.png"));
    if cfg!(windows) {
        assert_eq!(rel("D:\\other\\doc.vectorcraft".into()), None, "another drive");
        assert_eq!(rel("c:\\WORK\\doc.vectorcraft".into()).as_deref(), Some("art/a.png"), "without case");
    }
}

#[test]
fn a_placed_document_brings_its_links_with_the_files_pixels() {
    let dir = Folder::new("place-doc");
    let pic = dir.file("photo.png");
    write(&pic, &png(600, 300, RED));
    let mut s = session();
    place(&mut s, &pic);
    let doc_path = dir.file("part.vectorcraft");
    save(&mut s, &doc_path);
    let mut s = session();
    // As an editable copy (placed linked, it stays one locked object).
    s.execute("file.place", &json!({"path": doc_path, "link": false})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let mut placed = vec![];
    doc.visit_images(|_, im| placed.push(im.clone()));
    let [im] = &placed[..] else { panic!("one image: {placed:?}") };
    assert_eq!(im.link.as_ref().map(|l| l.path.as_str()), Some(pic.as_str()), "still linked");
    assert!(!doc.images[&im.key].is_proxy(), "the file's pixels, not the preview");
}

/// The placed (linked) files of a `.ai` file come in with the preview the file keeps of them: one
/// not found shows it, one found is read at once into the same bounds, which isn't a change. A copy
/// saved without PDF compatibility, placed without Link, reads the found file too.
#[test]
fn links_of_an_imported_file_are_read_where_they_are_found() {
    use vectorcraft_testkit::ai;
    let dir = Folder::new("imported");
    let pic = dir.file("photo.png").replace('\\', "/");
    // A 2×1 preview (premultiplied ARGB: a blue at half opacity) of a file of 600 × 300 px placed at
    // 60 × 30 pt, which the PDF part draws there too.
    let place = format!(
        "%AI5_BeginPlace\n[0.1 0 0 -0.1 20 80] 0 0 600 300 4 4 0\n({pic})`\n%AI26_BeginPlacedObjectPreview\n2 1 8 32 17 \x7f\x10\x10\x60\x7f\x10\x10\x60\n%AI26_EndPlacedObjectPreview\n~\n%AI5_EndPlace\n"
    );
    let doc_path = dir.file("poster.ai");
    let data = ai::editing_data(200.0, 100.0, &ai::layer("Art", &place));
    write(&doc_path, &ai::ai(data.as_bytes(), "0.56 0.56 0.87 rg 20 50 60 30 re f"));
    let placed = |s: &Session| {
        let mut found = vec![];
        s.doc().unwrap().doc.visit_images(|n, im| found.push((n.geometric_bounds().unwrap(), im.clone())));
        let [one] = &found[..] else { panic!("one image: {found:?}") };
        one.clone()
    };
    let in_place = |b: Rect| [b.x0 - 20.0, b.y0 - 20.0, b.x1 - 80.0, b.y1 - 50.0].iter().all(|d| d.abs() < 1e-6);
    let mut s = session();

    let r = open(&mut s, &doc_path);
    assert_eq!((r["missingLinks"][0]["name"].as_str(), r["missingLinks"][0]["path"].as_str()), (Some("photo.png"), Some(pic.as_str())), "{r}");
    assert!(r["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("low-resolution preview")), "{r}");
    let (b, im) = placed(&s);
    assert!(in_place(b) && im.width == 2 && s.doc().unwrap().doc.images[&im.key].is_proxy(), "{b:?} {im:?}");

    write(&pic, &png(600, 300, RED));
    let r = open(&mut s, &doc_path);
    assert_eq!((&r["missingLinks"], &r["modifiedLinks"], &r["updatedLinks"]), (&json!([]), &json!([]), &json!([])), "{r}");
    assert!(!r["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("low-resolution preview")), "{r}");
    let (b, im) = placed(&s);
    assert!(in_place(b) && (im.width, im.height) == (600, 300) && im.link.as_ref().is_some_and(|l| l.hash.is_some()), "{b:?} {im:?}");
    assert!(!s.doc().unwrap().doc.images[&im.key].is_proxy());

    let alone = dir.file("alone.ai");
    write(&alone, &ai::ai(data.as_bytes(), "BT /F1 12 Tf 10 50 Td (Saved without its PDF part) Tj ET"));
    let mut s = session();
    let shows_preview = |r: &Value| r["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("low-resolution preview"));
    let r = s.execute("file.place", &json!({"path": alone, "link": false})).unwrap();
    assert!(!shows_preview(&r), "{r}");
    let (_, im) = placed(&s);
    assert!((im.width, im.height) == (600, 300) && !s.doc().unwrap().doc.images[&im.key].is_proxy(), "{im:?}");
    std::fs::remove_file(&pic).unwrap();
    let r = s.execute("file.place", &json!({"path": alone, "link": false})).unwrap();
    assert!(shows_preview(&r), "the file is gone: {r}");
}

/// An imported pattern containing a linked raster with no saved preview, plus any additional art.
/// Synthetic legacy Illustrator layer and pattern records.
fn pattern_with_linked_placeholder(dir: &Folder, name: &str, link: &str, extra: &str) -> String {
    let path = dir.file(name);
    let source = format!(
        "%!PS-Adobe-3.0\n%%Creator: Synthetic fixture\n%AI5_FileFormat 14.0\n%AI3_Cropmarks: 0 0 200 100\n\
         %AI3_TemplateBox: 250.5 -250.5 250.5 -250.5\n%%EndComments\n%%BeginProlog\n%%EndProlog\n%%BeginSetup\n%%EndSetup\n\
         %AI3_BeginPattern: (Raster Tile)\n(Raster Tile) 0 0 20 40\n%_0 A\n%_0 Xw\n%_Ae\n%_u\n%_%AI5_File:\n%_%AI5_BeginRaster\n\
         %_({link}) 0 XG\n%_[ 10 0 0 10 0 40 ] 0 0 2 2 2 2 8 3 0 0 0 0 XF\n%_%AI5_EndRaster\n%_N\n%_U\nE\n%AI3_EndPattern\n\
         %AI5_BeginLayer\n1 1 1 1 0 0 1 0 79 128 255 0 50 0 Lb\n(Art) Ln\n0 A\n0 Xw\n\
         (Raster Tile) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n20 10 m\n20 90 L\n100 90 L\n100 10 L\n20 10 L\nf\n\
         {extra}LB\n%AI5_EndLayer--\n%%PageTrailer\ngsave annotatepage grestore showpage\n%%Trailer\n%%EOF\n"
    );
    write(&path, source.as_bytes());
    path
}

/// Each import notice follows the linked artwork still showing the corresponding preview or placeholder.
#[test]
fn imported_link_placeholder_notice_follows_the_art_that_remains() {
    let dir = Folder::new("imported-placeholder-notice");
    let rgb =
        craft_image_codecs::Image::from_raw(2, 2, craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, RED.repeat(4)).unwrap();
    let tiff = craft_image_codecs::encode(&rgb, craft_image_codecs::Format::Tiff, &Default::default()).unwrap();
    write(&dir.file("found.tif"), &tiff);
    write(&dir.file("corrupt.tif"), b"not a TIFF");
    write(&dir.file("found-preview.png"), &png(600, 300, RED));
    write(&dir.file("corrupt-preview.png"), b"not a PNG");
    let found = pattern_with_linked_placeholder(&dir, "found.ai", "found.tif", "");
    let missing = pattern_with_linked_placeholder(&dir, "missing.ai", "missing.tif", "");
    let corrupt = pattern_with_linked_placeholder(&dir, "corrupt.ai", "corrupt.tif", "");
    let preview = "%AI5_BeginPlace\n[0.1 0 0 -0.1 120 80] 0 0 600 300 4 4 0\n(missing-preview.png)`\n\
                   %AI26_BeginPlacedObjectPreview\n2 1 8 32 17 \x7f\x10\x10\x60\x7f\x10\x10\x60\n%AI26_EndPlacedObjectPreview\n~\n%AI5_EndPlace\n";
    let mixed = pattern_with_linked_placeholder(&dir, "mixed.ai", "found.tif", preview);
    let found_preview = preview.replace("missing-preview.png", "found-preview.png");
    let corrupt_preview = preview.replace("missing-preview.png", "corrupt-preview.png");
    let opposite = pattern_with_linked_placeholder(&dir, "opposite.ai", "missing.tif", &found_preview);
    let both_missing = pattern_with_linked_placeholder(&dir, "both-missing.ai", "missing.tif", preview);
    let both_found = pattern_with_linked_placeholder(&dir, "both-found.ai", "found.tif", &found_preview);
    let corrupt_saved = pattern_with_linked_placeholder(&dir, "corrupt-saved.ai", "found.tif", &corrupt_preview);
    let has_notice =
        |r: &Value| r["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap_or_default().contains("linked pictures with no preview"));
    let has_preview_notice =
        |r: &Value| r["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap_or_default().contains("low-resolution preview"));
    let mut s = session();
    for (path, want_placeholder, want_preview, want_missing) in [
        (&found, false, false, 0),
        (&missing, true, false, 1),
        (&corrupt, true, false, 1),
        (&mixed, false, true, 1),
        (&opposite, true, false, 1),
        (&both_missing, true, true, 2),
        (&both_found, false, false, 0),
        (&corrupt_saved, false, true, 1),
    ] {
        let reply = open(&mut s, path);
        assert_eq!(reply["missingLinks"].as_array().unwrap().len(), want_missing, "{reply}");
        assert_eq!(has_notice(&reply), want_placeholder, "{path}: {reply}");
        assert_eq!(has_preview_notice(&reply), want_preview, "{path}: {reply}");
        let doc = &s.doc().unwrap().doc;
        let mut linked_pattern = vec![];
        let mut linked_previews = vec![];
        doc.visit_images(|_, im| {
            if im.link.as_ref().is_some_and(|link| link.path.ends_with(".tif")) {
                linked_pattern.push(doc.images[&im.key].is_proxy());
            } else if im.link.as_ref().is_some_and(|link| link.path.ends_with(".png")) {
                linked_previews.push(doc.images[&im.key].is_proxy());
            }
        });
        assert_eq!(linked_pattern, [want_placeholder], "{path}");
        if ![&found, &missing, &corrupt].contains(&path) {
            assert_eq!(linked_previews, [want_preview], "{path}");
        }
    }
    let reply = s.execute("file.newFromTemplate", &json!({"path": found})).unwrap();
    assert_eq!(reply["missingLinks"], json!([]), "{reply}");
    assert!(!has_notice(&reply), "{reply}");
    let reply = s.execute("file.newFromTemplate", &json!({"path": opposite})).unwrap();
    assert_eq!(reply["missingLinks"].as_array().unwrap().len(), 1, "{reply}");
    assert!(has_notice(&reply) && !has_preview_notice(&reply), "{reply}");
    // Placed as an editable copy of its art, or linked.
    for link in [false, true] {
        let reply = s.execute("file.place", &json!({"path": found, "link": link})).unwrap();
        assert!(!has_notice(&reply), "link {link}: {reply}");
        let reply = s.execute("file.place", &json!({"path": opposite, "link": link})).unwrap();
        assert!(has_notice(&reply) && !has_preview_notice(&reply), "link {link}: {reply}");
    }
}

/// An SVG that links to files SVG import doesn't read but the engine does: the warning that a
/// placeholder is shown goes once the file is read, and stays for each file that is missing or can't
/// be read, also when a file of the same name in another folder was.
#[test]
fn an_svg_warns_only_of_the_links_that_still_show_a_placeholder() {
    let dir = Folder::new("svg-read-links");
    let image = |href: &str, x: u32| format!(r#"<image href="{href}" x="{x}" width="10" height="10"/>"#);
    let svg = |images: String| format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="50" height="10">{images}</svg>"#);
    let hrefs = ["found.psd", "gone.psd", "broken.psd", "a/inner.svg", "b/inner.svg"];
    let path = dir.file("art.svg");
    write(&path, svg(hrefs.iter().zip([0, 10, 20, 30, 40]).map(|(href, x)| image(href, x)).collect()).as_bytes());
    for inner in ["a/inner.svg", "b/inner.svg"] {
        write(&dir.file(inner), svg(image("photo.psd", 0)).as_bytes());
    }
    for read in ["found.psd", "a/photo.psd"] {
        write(&dir.file(read), &psd(8, 8, RED));
    }
    for broken in ["broken.psd", "b/photo.psd"] {
        write(&dir.file(broken), b"not an image");
    }
    for command in ["document.open", "file.newFromTemplate", "file.place"] {
        let mut s = session();
        let reply = s.execute(command, &json!({"path": path})).unwrap();
        let warnings = reply["warnings"].as_array().unwrap().iter().filter_map(Value::as_str);
        let named: Vec<&str> = warnings.filter(|w| w.contains("a placeholder keeps its place")).filter_map(|w| w.split('\'').nth(1)).collect();
        assert_eq!(named, ["gone.psd", "broken.psd", "photo.psd"], "{command}: {reply}");
        let doc = &s.doc().unwrap().doc;
        let mut unread = vec![];
        doc.visit_images(|_, im| {
            if doc.images[&im.key].is_proxy() {
                unread.push(im.link.as_ref().unwrap().name().to_string());
            }
        });
        assert_eq!(unread, named, "{command}: the images that show a placeholder");
    }
}

/// `poster.ai` in `dir`, a `.ai` file another app wrote, placing `src/photo.png` (relative to it)
/// under a path that no longer exists → its path.
fn imported_with_placed_file(dir: &Folder) -> String {
    imported_with_placed_file_on(dir, "0.56 0.56 0.87 rg 20 50 60 30 re f", true)
}

/// [`imported_with_placed_file`] whose PDF part draws `page`, and whose data keeps a preview of the
/// placed file or none (`preview`).
fn imported_with_placed_file_on(dir: &Folder, page: &str, preview: bool) -> String {
    use vectorcraft_testkit::ai;
    std::fs::create_dir_all(dir.0.join("src")).unwrap();
    let pixels = "%AI26_BeginPlacedObjectPreview\n2 1 8 32 17 \x7f\x10\x10\x60\x7f\x10\x10\x60\n%AI26_EndPlacedObjectPreview\n";
    let place = format!(
        "%AI5_BeginPlace\n%%FileType: 1\n[0.1 0 0 -0.1 20 80] 0 0 600 300 4 4 0\n(/no/such/folder/src/photo.png)`\n\
         %%IncludeFile:/no/such/folder/src/photo.png\n%AI17_Begin_Content_if_version_gt:24 12\n%AI28_BeginPlacedRelativePath\n(src/)\n\
         %AI28_EndPlacedRelativePath\n%AI17_Alternate_Content\n%AI17_End_Versioned_Content\n{}~\n%AI5_EndPlace\n",
        if preview { pixels } else { "" }
    );
    let doc_path = dir.file("poster.ai");
    let data = ai::editing_data(200.0, 100.0, &ai::layer("Art", &place));
    write(&doc_path, &ai::ai(data.as_bytes(), page));
    doc_path
}

/// A picture an imported `.ai` file links to, with a preview or without one, shows its PDF part's
/// copy while the file is missing, also after the document is saved and opened again. Once the file is
/// found its pixels show, and the document keeps a preview of the usual size, not the copy.
#[test]
fn a_missing_link_of_an_imported_file_shows_the_pdf_parts_copy_until_it_is_found() {
    for preview in [true, false] {
        shows_the_pdf_parts_copy_until_it_is_found(preview);
    }
}

fn shows_the_pdf_parts_copy_until_it_is_found(preview: bool) {
    let dir = Folder::new("imported-page-copy");
    // The PDF part draws 300 × 150 pixels where the picture is.
    let samples = "0f".repeat(38 * 150);
    let page = format!("q 60 0 0 30 20 50 cm BI /W 300 /H 150 /CS /G /BPC 1 /F /AHx ID {samples}> EI Q");
    let doc_path = imported_with_placed_file_on(&dir, &page, preview);
    let shown = |s: &Session| {
        let doc = &s.doc().unwrap().doc;
        let mut found = vec![];
        doc.visit_images(|n, im| found.push((im.clone(), n.visual_bounds().unwrap())));
        let [(im, bounds)] = &found[..] else { panic!("one image: {found:?}") };
        (im.clone(), *bounds, doc.images[&im.key].clone())
    };
    let noted = |r: &Value| r["warnings"].as_array().unwrap().iter().any(|w| w == vectorcraft_eps::LINKED_PAGE_PICTURES);
    let mut s = session();
    let r = open(&mut s, &doc_path);
    assert_eq!(r["missingLinks"].as_array().unwrap().len(), 1, "{r}");
    assert!(noted(&r), "{r}");
    let (im, place, blob) = shown(&s);
    assert!((im.width, im.height) == (300, 150) && blob.is_proxy(), "{im:?}");
    let saved = dir.file("poster.vectorcraft");
    save(&mut s, &saved);
    let r = open(&mut s, &saved);
    assert_eq!(r["missingLinks"].as_array().unwrap().len(), 1, "{r}");
    assert_eq!(shown(&s).0.width, 300, "the copy is saved with the document");

    write(&dir.file("src/photo.png"), &png(600, 300, RED));
    for path in [&doc_path, &saved] {
        let r = open(&mut s, path);
        assert!(r["missingLinks"].as_array().unwrap().is_empty() && !noted(&r), "{r}");
        let (im, bounds, blob) = shown(&s);
        assert!(im.width == 600 && !blob.is_proxy(), "the file's pixels: {im:?}");
        assert!((bounds.origin() - place.origin()).hypot() < 1e-6 && (bounds.size() - place.size()).to_vec2().hypot() < 1e-6, "{bounds:?} {place:?}");
        let (w, h) = vectorcraft_doc::header_size(blob.proxy.as_ref().unwrap()).unwrap();
        assert!(w.max(h) <= vectorcraft_doc::links::PROXY_SIZE, "{w} × {h}");
    }
}

/// A file with a linked picture that shows its PDF part's copy and one that shows its own preview
/// says so of each only while its file is missing.
#[test]
fn the_notes_on_missing_links_follow_what_each_still_shows() {
    use vectorcraft_eps::{LINKED_PAGE_PICTURES, LINKED_PREVIEWS};
    use vectorcraft_testkit::ai;
    let place = |name: &str, x: u32| {
        format!(
            "%AI5_BeginPlace\n%%FileType: 1\n[0.1 0 0 -0.1 {x} 80] 0 0 600 300 4 4 0\n(/no/such/folder/src/{name})`\n\
             %%IncludeFile:/no/such/folder/src/{name}\n%AI17_Begin_Content_if_version_gt:24 12\n%AI28_BeginPlacedRelativePath\n(src/)\n\
             %AI28_EndPlacedRelativePath\n%AI17_Alternate_Content\n%AI17_End_Versioned_Content\n%AI26_BeginPlacedObjectPreview\n\
             2 1 8 32 17 \x7f\x10\x10\x60\x7f\x10\x10\x60\n%AI26_EndPlacedObjectPreview\n~\n%AI5_EndPlace\n"
        )
    };
    let data = ai::editing_data(200.0, 100.0, &ai::layer("Art", &format!("{}{}", place("copy.png", 20), place("preview.png", 110))));
    // The PDF part has pixels of the first, and draws the look of the second's preview.
    let samples = "0f".repeat(38 * 150);
    let page = format!("q 60 0 0 30 20 50 cm BI /W 300 /H 150 /CS /G /BPC 1 /F /AHx ID {samples}> EI Q 0.56 0.56 0.87 rg 110 50 60 30 re f");
    for (there, want) in [(None, [true, true]), (Some("copy.png"), [false, true]), (Some("preview.png"), [true, false])] {
        let dir = Folder::new("imported-mixed-previews");
        std::fs::create_dir_all(dir.0.join("src")).unwrap();
        let doc_path = dir.file("poster.ai");
        write(&doc_path, &ai::ai(data.as_bytes(), &page));
        if let Some(name) = there {
            write(&dir.file(&format!("src/{name}")), &png(600, 300, RED));
        }
        let r = open(&mut session(), &doc_path);
        let warnings = r["warnings"].as_array().unwrap();
        assert_eq!([LINKED_PAGE_PICTURES, LINKED_PREVIEWS].map(|note| warnings.iter().any(|w| w == note)), want, "{there:?}: {r}");
    }
}

/// An EPS file of a red 600 × 300 pt box.
const RED_EPS: &str = "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 600 300\n%%EndComments\n1 0 0 setrgbcolor 0 0 600 300 rectfill\n%%EOF\n";

/// The document data of a `.ai` whose image variable `Logo` binds the object named `logo`.
fn logo_variable() -> String {
    use vectorcraft_testkit::ai::{XmlValue, variable_library_data, xml_element, xml_node};
    let kind = [("trait", XmlValue::Str("fileref")), ("varName", XmlValue::Unicode("Logo")), ("docRef", XmlValue::Raw("/XMLUIDREF : (logo) ;"))];
    let declared = xml_element("variables", &[], &[xml_node(1, "variable", XmlValue::Str(""), &kind, &[])]);
    variable_library_data(&xml_element("variableSets", &[], &[xml_element("variableSet", &[("locked", "none")], &[declared])]))
}

/// A `.ai` file of a 200 × 100 pt page with a linked file of 600 × 300 pt and its preview in the box
/// `20 50 80 80` (y up), which `bound` ties to the image variable `Logo`. `body` is the file it
/// includes, or the comment that names it.
fn ai_with_a_linked_eps(linked: &str, body: &str, bound: bool) -> Vec<u8> {
    use vectorcraft_testkit::ai;
    let art = format!(
        "%AI5_BeginPlace\n%%FileType: 0\n[0.1 0 0 -0.1 20 80] 0 0 600 300 4 4 0\n({linked})`\n{body}\n%AI26_BeginPlacedObjectPreview\n\
         2 1 8 32 17 \x7f\x10\x10\x60\x7f\x10\x10\x60\n%AI26_EndPlacedObjectPreview\n~\n%AI5_EndPlace\n{}",
        ai::named("logo")
    );
    let layer = ai::layer("Art", &art);
    let data = ai::editing_data(200.0, 100.0, &if bound { logo_variable() + &layer } else { layer });
    // The PDF part draws the look of the preview.
    ai::ai(data.as_bytes(), "0.56 0.56 0.87 rg 20 50 60 30 re f")
}

/// An EPS file that a `.ai` links to without including it takes the place of the preview, in the same
/// box, when the file is there, whether an image variable binds it or not, and the variable stays bound.
/// While the file is missing, the preview shows until Update Links finds it.
#[test]
fn a_linked_eps_of_an_ai_shows_its_file_and_keeps_its_image_variable() {
    use vectorcraft_eps::LINKED_PREVIEWS;
    for (bound, there) in [(true, true), (false, true), (true, false)] {
        let dir = Folder::new("linked-eps-of-a-variable");
        let linked = dir.file("logo.eps");
        if there {
            write(&linked, RED_EPS.as_bytes());
        }
        let named = linked.replace('\\', "/");
        let path = dir.file("poster.ai");
        write(&path, &ai_with_a_linked_eps(&named, &format!("%%IncludeFile:{named}"), bound));
        let mut s = session();
        let r = open(&mut s, &path);
        let noted = r["warnings"].as_array().is_some_and(|notes| notes.iter().any(|w| w == LINKED_PREVIEWS));
        assert_eq!((noted, r["missingLinks"].as_array().unwrap().len()), (!there, usize::from(!there)), "{r}");
        let id = s.doc().unwrap().doc.layers[0].children().unwrap()[0].id;
        if !there {
            assert!(s.doc().unwrap().doc.images[&image(&s, id).key].is_proxy());
            write(&linked, RED_EPS.as_bytes());
            let r = s.execute("links.update", &json!({})).unwrap();
            assert_eq!(r["updated"], json!([id.0]), "{r}");
        }
        let doc = &s.doc().unwrap().doc;
        let node = doc.node(id).unwrap();
        let NodeKind::PlacedDocument(p) = &node.kind else { panic!("{:?} {r}", node.kind) };
        assert_eq!(doc.images[&p.key].bytes.as_slice(), RED_EPS.as_bytes(), "the file's art");
        let (got, want) = (node.geometric_bounds().unwrap(), Rect::new(20.0, 20.0, 80.0, 50.0));
        assert!((got.origin() - want.origin()).hypot() < 1e-6 && (got.size() - want.size()).to_vec2().hypot() < 1e-6, "{got:?}");
        assert_eq!(doc.variables.objects_of("Logo"), if bound { vec![id] } else { vec![] });
        let r = s.execute("links.check", &json!({})).unwrap();
        assert_eq!((&r["links"][0]["status"], &r["links"][0]["preview"]), (&json!("ok"), &Value::Null), "{r}");
    }
}

/// Of two linked images whose file is now an EPS file, the one changed by Perspective Distort stays the
/// image it is, as a placed document can't be distorted that way, and is listed as missing. The other
/// shows the EPS file at the scale it had: a 300 ppi image at its natural size gives the file at 100%.
#[test]
fn an_eps_in_place_of_an_image_file_keeps_the_scale_and_leaves_distorted_images() {
    let dir = Folder::new("distorted-eps");
    let photo = dir.file("photo.png");
    let file = cmd::fileio::ppi::with_png_resolution(&png(600, 300, RED), (300.0, 300.0));
    write(&photo, &file);
    let mut s = session();
    let (plain, distorted) = (place(&mut s, &photo), place(&mut s, &photo));
    s.execute("links.placementOptions", &json!({"ids": [plain.0], "preserve": "transforms"})).unwrap();
    s.execute("select.set", &json!({"ids": [distorted.0]})).unwrap();
    s.execute("object.distort", &json!({"corners": [[240, 300], [260, 300], [300, 400], [200, 400]]})).unwrap();
    let size = bounds(&s, plain).size();
    assert!((size.width - 144.0).abs() < 0.1 && (size.height - 72.0).abs() < 0.1, "{size:?}");
    let before = image(&s, distorted);
    write(&photo, RED_EPS.as_bytes());
    let r = s.execute("links.update", &json!({})).unwrap();
    assert_eq!((&r["updated"], &r["missing"]), (&json!([plain.0]), &json!([distorted.0])), "{r}");
    assert_eq!(image(&s, distorted), before);
    assert!(matches!(s.doc().unwrap().doc.node(plain).unwrap().kind, NodeKind::PlacedDocument(_)));
    let size = bounds(&s, plain).size();
    assert!((size.width - 600.0).abs() < 0.5 && (size.height - 300.0).abs() < 0.5, "{size:?}");
    // The image file is back: Update Links reads it as an image again.
    write(&photo, &file);
    let r = s.execute("links.update", &json!({})).unwrap();
    assert_eq!((&r["updated"], &r["missing"]), (&json!([plain.0]), &json!([])), "{r}");
    assert_eq!((image(&s, plain).width, image(&s, plain).height), (600, 300));
    let size = bounds(&s, plain).size();
    assert!((size.width - 144.0).abs() < 0.1 && (size.height - 72.0).abs() < 0.1, "{size:?}");
}

/// A linked image that becomes a placed document of an EPS file warns of what of the file isn't read.
#[test]
fn an_eps_read_in_part_for_a_linked_image_warns() {
    let dir = Folder::new("eps-in-part");
    let photo = dir.file("photo.png");
    write(&photo, &png(60, 30, RED));
    let mut s = session();
    let id = place(&mut s, &photo);
    write(&photo, RED_EPS.replace("rectfill", "rectfill\nfrobnicate").as_bytes());
    let r = s.execute("links.update", &json!({})).unwrap();
    assert_eq!(r["updated"], json!([id.0]), "{r}");
    assert!(r["warnings"].as_array().is_some_and(|w| w.iter().any(|w| w.as_str().unwrap().contains("frobnicate"))), "{r}");
}

#[test]
fn relink_converts_between_an_image_and_an_eps_placed_document() {
    let dir = Folder::new("relink-eps");
    let (photo, art) = (dir.file("photo.png"), dir.file("links/art.eps"));
    write(&photo, &png(60, 30, RED));
    write(&art, RED_EPS.replace("rectfill", "rectfill\nfrobnicate").as_bytes());
    let mut s = session();
    let (plain, distorted) = (place(&mut s, &photo), place(&mut s, &photo));
    s.execute("object.distort", &json!({"ids": [distorted.0], "corners": [[240, 300], [260, 300], [300, 400], [200, 400]]})).unwrap();
    save(&mut s, &dir.file("poster.vectorcraft"));

    for (id, copy) in [(distorted, false), (plain, true)] {
        let before = image(&s, id);
        let e = s.execute("links.relink", &json!({"ids": [id.0], "path": art, "copy": copy})).unwrap_err().to_string();
        assert!(e.contains("not an image VectorCraft reads"), "{e}");
        assert_eq!(image(&s, id), before);
    }
    assert!(!Path::new(&dir.file("art.eps")).exists());

    let r = s.execute("links.relink", &json!({"ids": [plain.0], "path": art})).unwrap();
    assert_eq!(r["relinked"], json!([plain.0]), "{r}");
    assert!(r["warnings"].as_array().is_some_and(|w| w.iter().any(|w| w.as_str().unwrap().contains("frobnicate"))), "{r}");
    let NodeKind::PlacedDocument(p) = &s.doc().unwrap().doc.node(plain).unwrap().kind else { panic!("a placed document") };
    assert_eq!((&p.link.path, p.link.page, p.page_box), (&art, Some(1), vectorcraft_doc::PageBox::Crop));

    let r = s.execute("links.relink", &json!({"ids": [plain.0], "path": photo})).unwrap();
    assert_eq!(r["relinked"], json!([plain.0]), "{r}");
    let link = image(&s, plain).link.unwrap();
    assert_eq!((link.path, link.page), (photo, None));
}

#[test]
fn an_eps_placed_document_updates_to_an_image_and_back() {
    let dir = Folder::new("eps-update-to-png");
    let art = dir.file("art.eps");
    write(&art, RED_EPS.as_bytes());
    let mut s = session();
    let id = place(&mut s, &art);
    assert!(matches!(s.doc().unwrap().doc.node(id).unwrap().kind, NodeKind::PlacedDocument(_)));

    write(&art, &png(60, 30, BLUE));
    let r = s.execute("links.update", &json!({"ids": [id.0]})).unwrap();
    assert_eq!(r["updated"], json!([id.0]), "{r}");
    let link = image(&s, id).link.unwrap();
    assert_eq!((&link.path, link.page), (&art, None));

    write(&art, RED_EPS.as_bytes());
    let r = s.execute("links.update", &json!({"ids": [id.0]})).unwrap();
    assert_eq!(r["updated"], json!([id.0]), "{r}");
    assert!(matches!(s.doc().unwrap().doc.node(id).unwrap().kind, NodeKind::PlacedDocument(_)));
}

#[test]
fn opening_updates_only_the_undistorted_image_of_an_eps_file() {
    let dir = Folder::new("open-distorted-eps");
    let photo = dir.file("photo.png");
    write(&photo, &png(60, 30, RED));
    let mut s = session();
    let (plain, distorted) = (place(&mut s, &photo), place(&mut s, &photo));
    s.execute("object.distort", &json!({"ids": [distorted.0], "corners": [[240, 300], [260, 300], [300, 400], [200, 400]]})).unwrap();
    let doc_path = dir.file("poster.vectorcraft");
    save(&mut s, &doc_path);

    write(&photo, RED_EPS.as_bytes());
    s.execute("prefs.set", &json!({"key": "updateLinks", "value": "automatically"})).unwrap();
    let r = open(&mut s, &doc_path);
    for (field, id) in [("updatedLinks", plain), ("missingLinks", distorted)] {
        let rows = r[field].as_array().unwrap();
        assert_eq!(rows.len(), 1, "{r}");
        assert_eq!(rows[0]["ids"], json!([id.0]), "{r}");
    }
    let doc = &s.doc().unwrap().doc;
    assert!(matches!(doc.node(plain).unwrap().kind, NodeKind::PlacedDocument(_)));
    assert!(doc.node(distorted).unwrap().is_distorted_image());
}

/// An image variable shows an EPS file, and then an image file again, in the bounds of the object it
/// binds, and a data set records the file's path. The Variables panel's commands bind the placed
/// document as they bind a linked image.
#[test]
fn image_data_sets_swap_between_image_and_eps_files() {
    let dir = Folder::new("eps-data-sets");
    let (photo, art, broken) = (dir.file("photo.png"), dir.file("art.eps"), dir.file("broken.eps"));
    write(&photo, &png(40, 30, RED));
    write(&art, RED_EPS.as_bytes());
    write(&broken, b"%!PS-Adobe-3.0 EPSF-3.0\n%%EndComments\nnosuchoperator\n%%EOF\n");
    let mut s = session();
    let id = place(&mut s, &photo);
    let before = bounds(&s, id);
    s.execute("variable.define", &json!({"name": "Photo", "kind": "image"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Photo", "ids": [id.0]})).unwrap();
    for (name, path) in [("Eps", &art), ("Png", &photo), ("Broken", &broken)] {
        s.execute("dataset.new", &json!({"name": name, "values": {"Photo": path}})).unwrap();
    }
    let shown = |s: &Session| {
        let doc = &s.doc().unwrap().doc;
        match &doc.node(id).unwrap().kind {
            NodeKind::PlacedDocument(p) => (true, p.link.path.clone()),
            NodeKind::Image(im) => (false, im.link.as_ref().unwrap().path.clone()),
            other => panic!("{other:?}"),
        }
    };
    for (name, applied, want) in [("Eps", 1, (true, &art)), ("Broken", 0, (true, &art)), ("Png", 1, (false, &photo)), ("Eps", 1, (true, &art))] {
        let r = s.execute("dataset.select", &json!({"name": name})).unwrap();
        assert_eq!((r["applied"].as_u64(), r["skipped"].as_u64()), (Some(applied), Some(1 - applied)), "{name}: {r}");
        if name == "Broken" {
            let warnings = r["warnings"].as_array().unwrap();
            assert_eq!(warnings.len(), 1, "{r}");
            let reason = warnings[0].as_str().unwrap().strip_prefix("broken.eps: ").unwrap();
            assert!(reason.contains("nosuchoperator") && !reason.contains("broken.eps"), "{r}");
        }
        assert_eq!(shown(&s), (want.0, want.1.clone()), "{name}");
        let after = bounds(&s, id);
        assert!((after.origin() - before.origin()).hypot() < 1e-6 && (after.size() - before.size()).to_vec2().hypot() < 1e-6, "{name}: {after:?}");
        assert_eq!(s.doc().unwrap().doc.variables.objects_of("Photo"), [id], "{name}: still bound");
    }
    s.execute("dataset.capture", &json!({"name": "Now"})).unwrap();
    let sets = s.execute("dataset.list", &json!({})).unwrap();
    let now = sets["datasets"].as_array().unwrap().iter().find(|d| d["name"] == "Now").unwrap();
    assert_eq!(now["values"]["Photo"], json!({"image": art}));

    // Bound by the content slot, from the selection and by name.
    let r = s.execute("variable.setBinding", &json!({"id": id.0, "slot": "content"})).unwrap();
    assert_eq!(r["unbound"], json!(["Photo"]), "{r}");
    s.execute("variable.setBinding", &json!({"id": id.0, "slot": "content", "variable": "Photo"})).unwrap();
    assert_eq!(s.doc().unwrap().doc.variables.objects_of("Photo"), [id]);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let made = s.execute("variable.makeImageDynamic", &json!({})).unwrap();
    assert_eq!((&made["kind"], &made["ids"]), (&json!("image"), &json!([id.0])), "{made}");
    let shape = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
    let e = s.execute("variable.bind", &json!({"variable": "Photo", "ids": [shape]})).unwrap_err().to_string();
    assert!(e.contains("is not an image or a linked file"), "{e}");
}

/// A data set warns once for an EPS file that masked or distorted images can't show, even when the row applies nothing.
#[test]
fn image_data_sets_warn_when_masked_or_distorted_images_cannot_show_an_eps() {
    let dir = Folder::new("image-only-eps-data-sets");
    let (photo, art, other) = (dir.file("photo.png"), dir.file("art.eps"), dir.file("other.png"));
    write(&photo, &png(60, 30, RED));
    write(&art, RED_EPS.as_bytes());
    write(&other, &png(60, 30, BLUE));
    let mut s = session();
    let (distorted, masked) = (place(&mut s, &photo), place(&mut s, &photo));
    s.execute("object.distort", &json!({"ids": [distorted.0], "corners": [[240, 300], [260, 300], [300, 400], [200, 400]]})).unwrap();
    let mask = json!({"ids": [masked.0], "background": "colors", "colors": "#ffffff", "contiguous": false, "tolerance": 0, "softness": 0});
    s.execute("addon.image.colorMask", &mask).unwrap();
    let images = [distorted, masked];
    s.execute("variable.define", &json!({"name": "Photo", "kind": "image"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Photo", "ids": images.map(|id| id.0)})).unwrap();
    for (name, path) in [("First", &photo), ("Eps", &art), ("Last", &other)] {
        s.execute("dataset.new", &json!({"name": name, "values": {"Photo": path}})).unwrap();
    }

    let warning = json!(["art.eps: an image with a color mask, or changed by Perspective Distort or Free Distort, shows image files only"]);
    s.execute("dataset.select", &json!({"name": "First"})).unwrap();
    assert!(s.doc().unwrap().doc.node(masked).and_then(Document::color_mask_of).is_some());
    let before = images.map(|id| image(&s, id));
    let r = s.execute("dataset.next", &json!({})).unwrap();
    assert_eq!((&r["name"], &r["applied"], &r["skipped"], &r["warnings"]), (&json!("Eps"), &json!(0), &json!(2), &warning), "{r}");
    assert_eq!(images.map(|id| image(&s, id)), before);
    let r = s.execute("dataset.next", &json!({})).unwrap();
    assert_eq!((&r["name"], &r["applied"]), (&json!("Last"), &json!(2)), "{r}");

    let plain = place(&mut s, &photo);
    s.execute("variable.bind", &json!({"variable": "Photo", "ids": [plain.0]})).unwrap();
    let before = images.map(|id| image(&s, id));
    let r = s.execute("dataset.select", &json!({"name": "Eps"})).unwrap();
    assert_eq!((&r["applied"], &r["skipped"], &r["warnings"]), (&json!(1), &json!(2), &warning), "{r}");
    assert_eq!(images.map(|id| image(&s, id)), before);
    assert!(matches!(s.doc().unwrap().doc.node(plain).unwrap().kind, NodeKind::PlacedDocument(_)));
}

/// A `.ai` whose data includes an EPS file that can't be read is written over only with
/// `acknowledgeLoss`, whether the linked file is found or not: the linked image doesn't keep the
/// included bytes. One that can be read keeps them, also when an image variable binds it, and nothing
/// is asked.
#[test]
fn an_included_eps_that_is_not_read_asks_before_the_ai_is_written_over() {
    use vectorcraft_eps::{LINKED_PREVIEWS, PLACED_COPIES_LEFT_OUT};
    let unreadable = RED_EPS.replace("rectfill", "nosuchoperator");
    for (lost, bound, there) in [(true, true, false), (true, true, true), (false, true, false), (false, false, false)] {
        let eps = if lost { unreadable.as_str() } else { RED_EPS };
        let dir = Folder::new("included-eps-of-a-variable");
        // An image file is there now, which a linked image can show.
        let linked = dir.file("logo.png");
        if there {
            write(&linked, &png(600, 300, RED));
        }
        let named = linked.replace('\\', "/");
        let file = ai_with_a_linked_eps(&named, &format!("%%BeginDocument: {named}\n{eps}\n%%EndDocument"), bound);
        let path = dir.file("poster.ai");
        write(&path, &file);
        let mut s = session();
        let r = open(&mut s, &path);
        let doc = &s.doc().unwrap().doc;
        assert_eq!(doc.variables.objects_of("Logo").len(), usize::from(bound), "{r}");
        assert_eq!(doc.images.values().any(|blob| blob.bytes.as_slice() == eps.as_bytes()), !lost, "the included bytes: {r}");
        let noted = |note: &str| r["warnings"].as_array().is_some_and(|notes| notes.iter().any(|w| w == note));
        assert_eq!([noted(PLACED_COPIES_LEFT_OUT), noted(LINKED_PREVIEWS)], [lost, lost && !there], "{r}");
        if there {
            assert_eq!(r["missingLinks"], json!([]), "{r}");
        }
        if lost {
            let error = s.execute("document.export", &json!({"path": path})).unwrap_err().to_string();
            assert!(error.contains("left things out") && error.contains(PLACED_COPIES_LEFT_OUT), "{error}");
            assert_eq!(std::fs::read(&path).unwrap(), file);
        }
        s.execute("document.export", &json!({"path": path, "acknowledgeLoss": lost})).unwrap();
        assert_ne!(std::fs::read(&path).unwrap(), file, "written over");
    }
}

/// A linked EPS file that an older `.ai` only names shows a placeholder, and the note on it, while the
/// file is missing. The file's art takes the placeholder's place, in the same box, when it is there.
#[test]
fn a_linked_eps_that_an_older_ai_only_names_shows_its_file_once_it_is_there() {
    use vectorcraft_eps::LINKED_PLACEHOLDERS;
    let eps = b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 40 20\n%%EndComments\n1 0 0 setrgbcolor 0 0 40 20 rectfill\nshowpage\n%%EOF\n";
    for there in [false, true] {
        let dir = Folder::new("legacy-linked-eps");
        let linked = dir.file("art.eps");
        if there {
            write(&linked, eps);
        }
        let named = linked.replace('\\', "/");
        let program = format!(
            "%!PS-Adobe-3.0\n%%Creator: a script\n%%BoundingBox: 10 10 90 50\n%AI5_FileFormat 4.0\n%AI3_TemplateBox: 100 50 100 50\n\
             %AI5_ArtSize: 200 100\n%%EndComments\n%%BeginProlog\n%%EndProlog\n%%BeginSetup\n%%EndSetup\n%AI5_BeginLayer\n\
             1 1 1 1 0 0 0 79 128 255 Lb\n(Art) Ln\n0 A\n[2 0 0 2 10 10] 0 0 40 20 ({named}) `\n%%IncludeFile: {named}\n~\nLB\n\
             %AI5_EndLayer--\n%%PageTrailer\n%%Trailer\n%%EOF\n"
        );
        let doc_path = dir.file("poster.ai");
        write(&doc_path, program.as_bytes());
        let mut s = session();
        let r = open(&mut s, &doc_path);
        assert_eq!(r["warnings"].as_array().is_some_and(|notes| notes.iter().any(|w| w == LINKED_PLACEHOLDERS)), !there, "{r}");
        assert_eq!(r["missingLinks"].as_array().unwrap().len(), usize::from(!there), "{r}");
        for cmd in ["links.check", "links.list"] {
            let r = s.execute(cmd, &json!({})).unwrap();
            assert_eq!(r["links"][0]["preview"], if there { Value::Null } else { json!(true) }, "{r}");
        }
        let doc = &s.doc().unwrap().doc;
        let node = &doc.layers[0].children().unwrap()[0];
        let NodeKind::PlacedDocument(p) = &node.kind else { panic!("{:?}", node.kind) };
        assert_eq!(doc.images[&p.key].is_proxy(), !there);
        let (got, want) = (node.geometric_bounds().unwrap(), Rect::new(10.0, 50.0, 90.0, 90.0));
        assert!((got.origin() - want.origin()).hypot() < 1e-6 && (got.size() - want.size()).to_vec2().hypot() < 1e-6, "{got:?}");
        if !there {
            let id = node.id;
            write(&linked, eps);
            let r = s.execute("links.update", &json!({})).unwrap();
            assert_eq!(r["updated"], json!([id.0]), "{r}");
            let doc = &s.doc().unwrap().doc;
            let NodeKind::PlacedDocument(p) = &doc.node(id).unwrap().kind else { panic!("expected a placed document") };
            assert!(!doc.images[&p.key].is_proxy());
        }
    }
}

/// Two placements of one stored path that are kept in different folders beside the document are
/// each found in their own, also when the PDF part has the same picture for both.
#[test]
fn missing_links_with_the_same_page_picture_are_each_found_in_their_own_folder() {
    use vectorcraft_testkit::ai;
    let place = |folder: &str, x: u32, look: &str| {
        format!(
            "%AI5_BeginPlace\n%%FileType: 1\n[0.1 0 0 -0.1 {x} 80] 0 0 600 300 4 4 0\n(/no/such/folder/photo.png)`\n\
             %%IncludeFile:/no/such/folder/photo.png\n%AI17_Begin_Content_if_version_gt:24 12\n%AI28_BeginPlacedRelativePath\n({folder}/)\n\
             %AI28_EndPlacedRelativePath\n%AI17_Alternate_Content\n%AI17_End_Versioned_Content\n%AI26_BeginPlacedObjectPreview\n\
             2 1 8 32 17 {look}{look}\n%AI26_EndPlacedObjectPreview\n~\n%AI5_EndPlace\n"
        )
    };
    let art = place("one", 20, "\x7f\x10\x10\x60") + &place("two", 110, "\x7f\x11\x10\x60");
    let samples = "0f".repeat(38 * 150);
    let picture = |x: u32| format!("q 60 0 0 30 {x} 50 cm BI /W 300 /H 150 /CS /G /BPC 1 /F /AHx ID {samples}> EI Q ");
    for there in ["one", "two"] {
        let dir = Folder::new("imported-two-folders");
        std::fs::create_dir_all(dir.0.join(there)).unwrap();
        let doc_path = dir.file("poster.ai");
        write(&doc_path, &ai::ai(ai::editing_data(200.0, 100.0, &ai::layer("Art", &art)).as_bytes(), &(picture(20) + &picture(110))));
        write(&dir.file(&format!("{there}/photo.png")), &png(600, 300, RED));
        let mut s = session();
        let r = open(&mut s, &doc_path);
        let doc = &s.doc().unwrap().doc;
        let mut found = vec![];
        doc.visit_images(|_, im| found.push((im.link.as_ref().and_then(|l| l.relative.clone()), !doc.images[&im.key].is_proxy())));
        found.sort();
        assert_eq!(found, ["one", "two"].map(|f| (Some(format!("{f}/photo.png")), f == there)), "{r}");
    }
}

/// A placed file of a `.ai` file whose folder moved with the document is found by the folder the
/// file keeps relative to the document's (`src/`), and its link takes the size, modification time
/// and hash of the file found there. Not found, the link keeps no such details.
#[test]
fn links_of_an_imported_file_are_found_by_their_relative_folder() {
    let dir = Folder::new("imported-relative");
    let pic = dir.file("src/photo.png").replace('\\', "/");
    let doc_path = imported_with_placed_file(&dir);
    let link = |s: &Session| {
        let mut found = vec![];
        s.doc().unwrap().doc.visit_images(|_, im| found.push(im.clone()));
        let [im] = &found[..] else { panic!("one image: {found:?}") };
        (im.link.clone().unwrap(), s.doc().unwrap().doc.images[&im.key].is_proxy())
    };
    let mut s = session();

    let r = open(&mut s, &doc_path);
    assert_eq!(r["missingLinks"][0]["name"].as_str(), Some("photo.png"), "{r}");
    let (l, proxy) = link(&s);
    assert_eq!((l.path.as_str(), l.relative.as_deref()), ("/no/such/folder/src/photo.png", Some("src/photo.png")));
    assert!(proxy && l.size.is_none() && l.modified.is_none() && l.hash.is_none(), "{l:?}");
    // Saved beside it while the file is missing, the document keeps the folder the file is in.
    let native = dir.file("poster.vectorcraft");
    save(&mut s, &native);
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&native).unwrap()).unwrap();
    assert_eq!(saved_image(&mut saved)["link"]["relative"].as_str(), Some("src/photo.png"));

    let bytes = png(600, 300, RED);
    write(&pic, &bytes);
    settle(&pic);
    let r = open(&mut s, &native);
    assert_eq!(&r["missingLinks"], &json!([]), "the native copy finds the file: {r}");
    let r = open(&mut s, &doc_path);
    assert_eq!(&r["missingLinks"], &json!([]), "{r}");
    let (l, proxy) = link(&s);
    assert!(!proxy, "the file's pixels, not the preview");
    assert_eq!(l.path.replace('\\', "/"), pic);
    assert_eq!((l.size, l.hash.clone()), (Some(bytes.len() as u64), Some(vectorcraft_doc::links::hash_bytes(&bytes))));
    assert!(l.modified.is_some(), "{l:?}");
}

/// A Data Recovery copy of such a document keeps the file its links' relative paths name places
/// from: restored and saved beside the `.ai` file, it keeps the folder the placed file is in.
#[test]
fn a_recovered_copy_of_an_imported_file_keeps_its_links_folder() {
    let dir = Folder::new("imported-recovered");
    let doc_path = imported_with_placed_file(&dir);
    let store = std::sync::Arc::new(crate::cmd::recovery::MemoryStore::default());
    let mut s = session();
    s.recovery.set_store(store.clone());
    open(&mut s, &doc_path);
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
    let r = s.execute("file.recovery.save", &json!({})).unwrap();
    assert_eq!(r["saved"].as_array().map(Vec::len), Some(1), "{r}");
    drop(s);
    let mut s = Session::new();
    s.recovery.set_store(store);
    let r = s.execute("file.recovery.restore", &json!({})).unwrap();
    assert_eq!(r["restored"].as_array().map(Vec::len), Some(1), "{r}");
    let native = dir.file("poster.vectorcraft");
    save(&mut s, &native);
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&native).unwrap()).unwrap();
    assert_eq!(saved_image(&mut saved)["link"]["relative"].as_str(), Some("src/photo.png"));
}

/// Image `id` of the active document without pixels in the document, as a linked file that could
/// not be read leaves it.
fn without_pixels(s: &mut Session, id: NodeId) {
    let key = image(s, id).key;
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).images.remove(&key);
}

/// The text of `document.serialize`'s reply `r` (an SVG, or the SVGZ it holds).
fn svg_text(r: &Value) -> String {
    match r["text"].as_str() {
        Some(text) => text.to_string(),
        None => {
            let bytes = vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap();
            vectorcraft_svg::text_of(&bytes).unwrap().into_owned()
        }
    }
}

/// A caller confined to read roots: every SVG and SVGZ output that would name a linked image's file
/// outside them (Images: Link, Preserve Editing Capabilities, or Embed for an image without pixels
/// in the document) is refused before a file or folder is written, with an error that names no
/// file or folder, and the document keeps the link. Embed with the pixels names no file.
#[test]
fn confined_svg_output_refuses_a_linked_image_file_outside_the_read_roots() {
    use crate::file_access::{AutomationRoots, confine};

    let away = Folder::new("svg-image-away");
    let home = Folder::new("svg-image-home");
    let photo = away.file("photo.png");
    write(&photo, &png(60, 30, RED));
    let mut s = session();
    let a = place(&mut s, &photo);
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.execute("assets.add", &json!({"ids": [a.0]})).unwrap();
    let roots = AutomationRoots::new(&[home.0.as_path()], &[home.0.as_path()]).unwrap();
    let hidden = [away.0.to_string_lossy().into_owned(), home.0.to_string_lossy().into_owned(), "photo.png".to_string()];
    let refused = |s: &mut Session, cmd: &str, p: Value| {
        let e = confine(roots.as_ref(), || s.execute(cmd, &p)).expect_err(cmd).to_string();
        assert!(e.contains("a linked image file is outside the read roots"), "{cmd} {p}: {e}");
        for h in &hidden {
            assert!(!e.contains(h.as_str()), "{cmd} {p} names {h}: {e}");
        }
    };
    let out = home.file("out");
    // Every SVG output, with the options `o` given flat.
    let every = |s: &mut Session, o: &Value| {
        for format in ["svg", "svgz"] {
            let file = |name: &str| home.file(&format!("{name}.{format}"));
            let with = |p: Value| {
                let mut p = p;
                if let (Some(m), Some(o)) = (p.as_object_mut(), o.as_object()) {
                    m.extend(o.clone());
                }
                p
            };
            refused(s, "document.serialize", with(json!({"format": format})));
            refused(s, "document.export", with(json!({"format": format})));
            refused(s, "document.export", with(json!({"format": format, "path": file("export")})));
            refused(s, "document.export", with(json!({"format": format, "selectedOnly": true})));
            refused(s, "document.exportSelection", with(json!({"format": format, "path": file("selection")})));
            refused(s, "document.save", with(json!({"path": file("save")})));
            refused(s, "file.saveAs", with(json!({"format": format, "path": file("save-as")})));
            refused(s, "file.saveCopy", with(json!({"format": format, "path": file("copy")})));
            let row = with(json!({"format": format}));
            refused(s, "document.exportForScreens", json!({"folder": out, "formats": [{"format": "png"}, row]}));
            refused(s, "document.exportForScreens", json!({"zip": true, "formats": [row]}));
            refused(s, "assets.export", json!({"folder": out, "formats": [row]}));
        }
    };
    every(&mut s, &json!({"images": "link"}));
    every(&mut s, &json!({"preserveEditing": true}));
    refused(&mut s, "document.serialize", json!({"format": "svg", "svg": {"images": "link"}}));
    // Embedded pixels name no file.
    for format in ["svg", "svgz"] {
        let r = confine(roots.as_ref(), || s.execute("document.serialize", &json!({"format": format}))).unwrap();
        let text = svg_text(&r);
        assert!(text.contains("data:image/png;base64,") && !text.contains(&hidden[0]), "{format}: {text}");
    }
    // Without its pixels, an embedded image names its file.
    without_pixels(&mut s, a);
    let r = s.execute("document.serialize", &json!({"format": "svg"})).unwrap();
    assert!(svg_text(&r).contains(&format!("xlink:href=\"{photo}\"")), "{r}");
    every(&mut s, &json!({}));
    let written: Vec<_> = std::fs::read_dir(&home.0).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert!(written.is_empty(), "{written:?}");
    assert_eq!(image(&s, a).link.map(|l| l.path), Some(photo));
}

/// A confined caller's SVG leaves out hidden layers and objects, unless hidden layers are kept (as
/// a save keeps them by default), and template layers always: a linked image file outside the read
/// roots in art the file leaves out does not refuse it, and in art the file writes does.
#[test]
fn confined_svg_output_checks_only_the_linked_images_it_writes() {
    use crate::file_access::{AutomationRoots, confine};

    let away = Folder::new("svg-image-unwritten-away");
    let home = Folder::new("svg-image-unwritten-home");
    let photo = away.file("photo.png");
    write(&photo, &png(60, 30, RED));
    let roots = AutomationRoots::new(&[home.0.as_path()], &[home.0.as_path()]).unwrap();
    // A visible rectangle, and the linked image in a layer of its own.
    let setup = || {
        let mut s = session();
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
        let layer = NodeId(s.execute("layer.new", &json!({"top": true})).unwrap()["id"].as_u64().unwrap());
        s.execute("layer.setCurrent", &json!({"id": layer.0})).unwrap();
        let a = place(&mut s, &photo);
        assert!(s.doc().unwrap().doc.node(layer).unwrap().children().unwrap().iter().any(|c| c.id == a), "the image is in the new layer");
        (s, layer, a)
    };
    let written = |s: &mut Session, cmd: &str, p: Value| {
        let r = confine(roots.as_ref(), || s.execute(cmd, &p)).unwrap_or_else(|e| panic!("{cmd} {p}: {e}"));
        if cmd == "document.serialize" {
            let text = svg_text(&r);
            assert!(!text.contains(&photo) && !text.contains("photo.png"), "{cmd} {p}: {text}");
        }
    };
    let refused = |s: &mut Session, cmd: &str, p: Value| {
        let e = confine(roots.as_ref(), || s.execute(cmd, &p)).expect_err(cmd).to_string();
        assert!(e.contains("a linked image file is outside the read roots"), "{cmd} {p}: {e}");
    };
    // Exports leave hidden art out; hidden layers kept, and a save, write it.
    let hidden_art = |s: &mut Session, name: &str| {
        for format in ["svg", "svgz"] {
            written(s, "document.serialize", json!({"format": format, "images": "link"}));
            written(s, "document.export", json!({"format": format, "images": "link", "path": home.file(&format!("{name}.{format}"))}));
            written(s, "document.export", json!({"format": format, "images": "link", "svg": {"hiddenLayers": false}}));
            refused(s, "document.serialize", json!({"format": format, "images": "link", "hiddenLayers": true}));
            refused(s, "document.export", json!({"format": format, "svg": {"images": "link", "hiddenLayers": true}}));
            refused(s, "document.save", json!({"path": home.file(&format!("{name}-save.{format}")), "images": "link"}));
            refused(s, "file.saveCopy", json!({"format": format, "path": home.file(&format!("{name}-copy.{format}")), "images": "link"}));
        }
        // A save told to leave hidden layers out leaves the image out too.
        let copy = home.file(&format!("{name}-copy.svg"));
        written(s, "file.saveCopy", json!({"format": "svg", "path": copy, "images": "link", "hiddenLayers": false}));
    };
    let (mut s, layer, _) = setup();
    s.execute("layer.setProps", &json!({"ids": [layer.0], "visible": false})).unwrap();
    hidden_art(&mut s, "hidden-layer");
    let (mut s, _, a) = setup();
    s.execute("object.hide", &json!({"ids": [a.0]})).unwrap();
    hidden_art(&mut s, "hidden-object");
    // A hidden image that clips is left out too: the file clips by its frame.
    let (mut s, layer, a) = setup();
    let square = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    let square = NodeId(square["id"].as_u64().unwrap());
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let mut clip = doc.remove(a).unwrap();
    std::sync::Arc::make_mut(&mut clip).visible = false;
    let members = vec![clip, doc.remove(square).unwrap()];
    let group = vectorcraft_doc::Node::new(doc.alloc_id(), NodeKind::Group { children: members, clip: true });
    doc.insert(Some(layer), 0, group).unwrap();
    hidden_art(&mut s, "hidden-clip");
    // An opacity mask draws the root of its art even when that is hidden, so the file writes it.
    let (mut s, _, a) = setup();
    let square = NodeId(s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let mut art = vectorcraft_doc::Node::clone(&doc.remove(a).unwrap());
    art.visible = false;
    doc.node_mut(square).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
    for format in ["svg", "svgz"] {
        refused(&mut s, "document.serialize", json!({"format": format, "images": "link"}));
        refused(&mut s, "document.export", json!({"format": format, "images": "link", "svg": {"hiddenLayers": false}}));
    }
    // A template layer is never written, not even with hidden layers kept.
    let (mut s, layer, _) = setup();
    s.execute("layer.setProps", &json!({"ids": [layer.0], "template": true})).unwrap();
    for format in ["svg", "svgz"] {
        written(&mut s, "document.serialize", json!({"format": format, "images": "link"}));
        written(&mut s, "document.serialize", json!({"format": format, "images": "link", "hiddenLayers": true}));
        written(&mut s, "file.saveCopy", json!({"format": format, "path": home.file(&format!("template-copy.{format}")), "images": "link"}));
    }
    // Back to an ordinary layer, the image is written and refuses the file.
    s.execute("layer.setProps", &json!({"ids": [layer.0], "template": false})).unwrap();
    refused(&mut s, "document.serialize", json!({"format": "svg", "images": "link"}));
    // The layer of symbol editing mode is never written: editing a symbol no art uses leaves its
    // image out of the file.
    let (mut s, _, a) = setup();
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    let instance = s.execute("symbol.new", &json!({"name": "Away"})).unwrap()["id"].clone();
    s.execute("edit.clear", &json!({"ids": [instance]})).unwrap();
    s.execute("symbol.edit", &json!({"name": "Away"})).unwrap();
    assert!(s.doc().unwrap().doc.symbol_edit.is_some(), "in symbol editing mode");
    for format in ["svg", "svgz"] {
        written(&mut s, "document.serialize", json!({"format": format, "images": "link", "hiddenLayers": true}));
        written(&mut s, "file.saveCopy", json!({"format": format, "path": home.file(&format!("symbol-edit-copy.{format}")), "images": "link"}));
    }
    s.execute("symbol.exitEditing", &json!({})).unwrap();
    s.execute("symbol.place", &json!({"name": "Away"})).unwrap();
    refused(&mut s, "document.serialize", json!({"format": "svg", "images": "link"}));
}

/// A confined caller's SVG of a grayscale linked image outside the read roots that a solid fill
/// colorizes: the file gets the colorized pixels, or leaves the image out without pixels, and names
/// no file with Link or Embed. With Preserve Editing Capabilities the document the SVG carries
/// keeps the link, and the SVG is refused.
#[test]
fn confined_svg_output_writes_a_colorized_gray_image_without_its_file() {
    use crate::file_access::{AutomationRoots, confine};

    let away = Folder::new("svg-image-colorized-away");
    let home = Folder::new("svg-image-colorized-home");
    let photo = away.file("gray.png");
    let mut bytes = vec![];
    image::GrayImage::from_raw(2, 1, vec![0, 255]).unwrap().write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png).unwrap();
    write(&photo, &bytes);
    let mut s = session();
    let a = place(&mut s, &photo);
    s.execute("paint.setFill", &json!({"ids": [a.0], "color": "#ff0000"})).unwrap();
    let colorized = s.doc().unwrap().doc.node(a).unwrap().extras().colorize.clone();
    assert!(matches!(colorized.as_deref(), Some(vectorcraft_color::Paint::Solid { .. })), "{colorized:?}");
    let roots = AutomationRoots::new(&[home.0.as_path()], &[home.0.as_path()]).unwrap();
    let written = |s: &mut Session, cmd: &str, p: Value| {
        let r = confine(roots.as_ref(), || s.execute(cmd, &p)).unwrap_or_else(|e| panic!("{cmd} {p}: {e}"));
        if cmd == "document.serialize" {
            let text = svg_text(&r);
            assert!(!text.contains(&away.0.to_string_lossy().into_owned()) && !text.contains("href=\"gray.png"), "{cmd} {p}: {text}");
        }
    };
    let refused = |s: &mut Session, p: Value| {
        let e = confine(roots.as_ref(), || s.execute("document.serialize", &p)).expect_err("preserveEditing").to_string();
        assert!(e.contains("a linked image file is outside the read roots"), "{p}: {e}");
    };
    let every = |s: &mut Session, name: &str| {
        for format in ["svg", "svgz"] {
            for images in ["link", "embed"] {
                written(s, "document.serialize", json!({"format": format, "images": images}));
                written(s, "document.export", json!({"format": format, "images": images, "path": home.file(&format!("{name}-{images}.{format}"))}));
                let copy = home.file(&format!("{name}-{images}-copy.{format}"));
                written(s, "file.saveCopy", json!({"format": format, "images": images, "path": copy}));
            }
            refused(s, json!({"format": format, "preserveEditing": true}));
        }
    };
    let text = svg_text(&confine(roots.as_ref(), || s.execute("document.serialize", &json!({"format": "svg"}))).unwrap());
    assert!(text.contains("data:image/png;base64,"), "{text}");
    every(&mut s, "pixels");
    without_pixels(&mut s, a);
    every(&mut s, "missing");
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    let svg = confine(roots.as_ref(), || s.execute("clipboard.exportSvg", &json!({}))).unwrap()["svg"].as_str().unwrap().to_string();
    assert!(!svg.contains(&photo), "{svg}");
    assert_eq!(image(&s, a).link.map(|l| l.path), Some(photo));
}

/// A confined caller's SVG names each linked image file it may read, as stored: a file inside the
/// read roots, a path relative to the document's folder that leads inside them, and a URL. The
/// selected objects alone are exported when the image outside them is not selected, and a caller
/// without roots gets a file outside them named too.
#[test]
fn svg_output_names_linked_image_files_a_caller_may_read() {
    use crate::file_access::{AutomationRoots, confine};

    let away = Folder::new("svg-image-kept-away");
    let home = Folder::new("svg-image-kept-home");
    let inside = home.file("photo.png");
    let (nested, web) = (home.file("lib/photo.png"), home.file("web.png"));
    for f in [&inside, &nested, &web] {
        write(f, &png(60, 30, RED));
    }
    let url = "https://example.com/images/photo.png";
    let mut s = session();
    place(&mut s, &inside);
    place(&mut s, &nested);
    place(&mut s, &web);
    save(&mut s, &home.file("doc.vectorcraft"));
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.update_links_where(|l| l.path == nested, |l| l.path = "lib/photo.png".into());
    doc.update_links_where(|l| l.path == web, |l| l.path = url.into());
    let roots = AutomationRoots::new(&[home.0.as_path()], &[home.0.as_path()]).unwrap();
    let link = json!({"format": "svg", "images": "link"});
    for format in ["svg", "svgz"] {
        let p = json!({"format": format, "images": "link"});
        let text = svg_text(&confine(roots.as_ref(), || s.execute("document.serialize", &p)).unwrap());
        for file in [inside.as_str(), "lib/photo.png", url] {
            assert!(text.contains(&format!("xlink:href=\"{file}\"")), "{format} {file}: {text}");
        }
    }
    // An image outside them in a symbol no art uses is not written.
    let unused = away.file("unused.png");
    write(&unused, &png(60, 30, BLUE));
    let u = place(&mut s, &unused);
    s.execute("select.set", &json!({"ids": [u.0]})).unwrap();
    let instance = s.execute("symbol.new", &json!({"name": "Away"})).unwrap()["id"].clone();
    s.execute("edit.clear", &json!({"ids": [instance]})).unwrap();
    assert_eq!(s.doc().unwrap().doc.symbols.len(), 1);
    for format in ["svg", "svgz"] {
        let p = json!({"format": format, "images": "link"});
        let text = svg_text(&confine(roots.as_ref(), || s.execute("document.serialize", &p)).unwrap());
        assert!(!text.contains(&unused), "{format}: {text}");
    }
    let outside = away.file("photo.png");
    write(&outside, &png(60, 30, BLUE));
    place(&mut s, &outside);
    let r = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
    s.execute("select.set", &json!({"ids": [r["id"].clone()]})).unwrap();
    let p = json!({"format": "svg", "images": "link"});
    let r = confine(roots.as_ref(), || s.execute("document.exportSelection", &p)).unwrap();
    assert!(!r.to_string().contains(&outside), "{r}");
    let p = json!({"format": "svg", "images": "link", "selectedOnly": true});
    for cmd in ["document.serialize", "document.export"] {
        let r = confine(roots.as_ref(), || s.execute(cmd, &p)).unwrap();
        assert!(!r.to_string().contains(&outside), "{cmd}: {r}");
    }
    // The file of an artboard the image is not over.
    s.execute("artboard.new", &json!({"x": 1000, "y": 0, "width": 400, "height": 400})).unwrap();
    let p = json!({"format": "svg", "images": "link", "range": "2"});
    let r = confine(roots.as_ref(), || s.execute("document.serialize", &p)).unwrap();
    assert!(!r.to_string().contains(&outside), "{r}");
    let p = json!({"folder": home.file("screens"), "formats": [{"format": "svg", "images": "link"}], "range": "2"});
    confine(roots.as_ref(), || s.execute("document.exportForScreens", &p)).unwrap();
    // Without roots, a file outside them is named as stored.
    let text = svg_text(&s.execute("document.serialize", &link).unwrap());
    assert!(text.contains(&format!("xlink:href=\"{outside}\"")), "{text}");
}

/// The clipboard's SVG for a confined caller: embedded pixels name no file; an image whose pixels
/// the clipboard doesn't hold makes `clipboard.exportSvg` refuse with an error that names no file
/// or folder, and the system clipboard gets no SVG. A caller without roots gets the file named.
#[test]
fn confined_clipboard_svg_refuses_a_linked_image_file_outside_the_read_roots() {
    use crate::file_access::{AutomationRoots, confine};

    let away = Folder::new("clip-image-away");
    let home = Folder::new("clip-image-home");
    let photo = away.file("photo.png");
    write(&photo, &png(60, 30, RED));
    let mut s = session();
    let a = place(&mut s, &photo);
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    let roots = AutomationRoots::new(&[home.0.as_path()], &[home.0.as_path()]).unwrap();
    let r = confine(roots.as_ref(), || s.execute("clipboard.exportSvg", &json!({}))).unwrap();
    let svg = r["svg"].as_str().unwrap();
    assert!(svg.contains("data:image/png;base64,") && !svg.contains(&photo), "{svg}");

    without_pixels(&mut s, a);
    s.execute("edit.copy", &json!({})).unwrap();
    let e = confine(roots.as_ref(), || s.execute("clipboard.exportSvg", &json!({}))).unwrap_err().to_string();
    assert!(e.contains("a linked image file is outside the read roots"), "{e}");
    assert!(!e.contains(&away.0.to_string_lossy().into_owned()) && !e.contains("photo.png"), "{e}");
    assert!(confine(roots.as_ref(), || s.clipboard_svg()).is_none());
    let svg = s.execute("clipboard.exportSvg", &json!({})).unwrap()["svg"].as_str().unwrap().to_string();
    assert!(svg.contains(&format!("xlink:href=\"{photo}\"")), "{svg}");
}

/// A script's Copy, run in the read roots `script.run` came in, decides then whether the clipboard's
/// SVG names a linked image's file outside them: the report says so with `copySvgRefused`, for the
/// desktop app to leave the SVG out after the run, when the roots are no longer in force. A run
/// without roots copies the SVG as it is.
#[test]
fn a_scripts_copy_reports_an_svg_that_names_a_file_outside_the_runs_read_roots() {
    use crate::file_access::{AutomationRoots, confine};

    let away = Folder::new("script-copy-away");
    let home = Folder::new("script-copy-home");
    let photo = away.file("photo.png");
    write(&photo, &png(60, 30, RED));
    let mut s = session();
    let a = place(&mut s, &photo);
    without_pixels(&mut s, a);
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    let roots = AutomationRoots::new(&[home.0.as_path()], &[home.0.as_path()]).unwrap();
    let copy = json!({"source": "vc.run('edit.copy', {});", "name": "t.js"});
    let r = confine(roots.as_ref(), || s.execute("script.run", &copy)).unwrap();
    assert_eq!((&r["copied"], &r["copySvgRefused"]), (&json!(true), &json!(true)), "{r}");
    assert!(!s.clipboard_svg_refused(), "outside the roots the SVG would name the file");
    let r = s.execute("script.run", &copy).unwrap();
    assert_eq!((&r["copied"], &r["copySvgRefused"]), (&json!(true), &Value::Null), "{r}");
}

/// `clipboard.flavours` and the session's flavors leave out the SVG, and its markup as text, that
/// `clipboard.exportSvg` withholds from a confined caller; the PDF and the PNG are still listed. The SVG is listed
/// while its image's pixels are held, and for a caller with no read roots.
#[test]
fn confined_clipboard_flavours_leave_out_a_withheld_svg() {
    use crate::file_access::{AutomationRoots, confine};

    let away = Folder::new("clip-flavours-away");
    let home = Folder::new("clip-flavours-home");
    let photo = away.file("photo.png");
    write(&photo, &png(60, 30, RED));
    let mut s = session();
    let a = place(&mut s, &photo);
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    let roots = AutomationRoots::new(&[home.0.as_path()], &[home.0.as_path()]).unwrap();
    let (text, svg, pdf, png) = ("text/plain", "image/svg+xml", "application/pdf", "image/png");
    let listed = |s: &mut Session| confine(roots.as_ref(), || s.execute("clipboard.flavours", &json!({}))).unwrap()["flavours"].clone();
    assert_eq!(listed(&mut s), json!([svg, pdf, png, text]));

    without_pixels(&mut s, a);
    s.execute("edit.copy", &json!({})).unwrap();
    assert_eq!(listed(&mut s), json!([pdf, png]));
    let made = confine(roots.as_ref(), || s.clipboard_flavours());
    assert!(made.iter().all(|f| f.mime != svg && f.mime != text), "{:?}", made.iter().map(|f| f.mime).collect::<Vec<_>>());
    assert_eq!(confine(roots.as_ref(), || s.clipboard_flavour_types()), [pdf, png]);
    assert_eq!(s.execute("clipboard.flavours", &json!({})).unwrap()["flavours"], json!([svg, pdf, png, text]));
}

/// A confined caller's SVG with Preserve Editing Capabilities is refused while the stored brush
/// library holds an entry that does not read as a brush, or is not a list: the native document
/// carries it as it is, and its links cannot be checked. Without Preserve Editing the SVG is written.
#[test]
fn confined_preserve_editing_svg_refuses_a_brush_library_entry_it_cannot_read() {
    use crate::file_access::{AutomationRoots, confine};

    let home = Folder::new("svg-brush-entry-home");
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
    let roots = AutomationRoots::new(&[home.0.as_path()], &[home.0.as_path()]).unwrap();
    let preserve = json!({"format": "svg", "preserveEditing": true});
    confine(roots.as_ref(), || s.execute("document.serialize", &preserve)).unwrap();
    for stored in [json!(["not a brush"]), json!({"link": "/away/photo.png"})] {
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        doc.unknown.insert(vectorcraft_brush::DOC_KEY.into(), stored.clone());
        let e = confine(roots.as_ref(), || s.execute("document.serialize", &preserve)).unwrap_err().to_string();
        assert!(e.contains("a linked image file is outside the read roots"), "{stored}: {e}");
        confine(roots.as_ref(), || s.execute("document.serialize", &json!({"format": "svg"}))).unwrap();
    }
}

/// A confined caller's SVG and SVGZ with Preserve Editing Capabilities carry a native document
/// without the Export for Screens folder when it is outside the read roots, with the other export
/// settings and the art; the open document keeps the folder. A folder inside the roots, and any
/// folder without roots, stays in the attachment.
#[test]
fn confined_preserve_editing_svg_leaves_out_an_export_folder_outside_the_read_roots() {
    use crate::file_access::{AutomationRoots, confine};

    let away = Folder::new("svg-export-folder-away");
    let home = Folder::new("svg-export-folder-home");
    let outside = away.0.to_string_lossy().into_owned();
    let inside = home.file("screens");
    let mut s = session();
    let r = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
    let rect: vectorcraft_doc::NodeId = serde_json::from_value(r["id"].clone()).unwrap();
    let set_folder = |s: &mut Session, folder: &str| {
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        doc.export_settings = serde_json::from_value(json!({"folder": folder, "prefix": "web-"})).unwrap();
    };
    let roots = AutomationRoots::new(&[home.0.as_path()], &[home.0.as_path()]).unwrap();
    // The native document an SVG's text carries.
    let attached = |text: &str| {
        let data = vectorcraft_svg::editing_data(text).expect("editing data");
        vectorcraft_format::load(&vectorcraft_format::base64_decode(&data).unwrap()).unwrap()
    };
    let check = |d: &Document, folder: Option<&str>, what: &str| {
        assert_eq!(d.export_settings.get("folder").and_then(Value::as_str), folder, "{what}");
        assert_eq!(d.export_settings.get("prefix").and_then(Value::as_str), Some("web-"), "{what}");
        assert!(d.node(rect).is_some(), "{what}: no art");
    };
    // Every way an SVG is asked for with Preserve Editing, its text and its native document.
    let every = |s: &mut Session, confined: bool, folder: Option<&str>| {
        let run = |s: &mut Session, cmd: &str, p: Value| {
            let r = if confined { confine(roots.as_ref(), || s.execute(cmd, &p)) } else { s.execute(cmd, &p) };
            r.unwrap()
        };
        for format in ["svg", "svgz"] {
            let r = run(s, "document.serialize", json!({"format": format, "preserveEditing": true}));
            check(&attached(&svg_text(&r)), folder, &format!("{format} serialize"));
            let r = run(s, "document.serialize", json!({"format": format, "svg": {"preserveEditing": true}}));
            check(&attached(&svg_text(&r)), folder, &format!("{format} options object"));
            let path = home.file(&format!("export.{format}"));
            run(s, "document.export", json!({"format": format, "path": path, "preserveEditing": true}));
            let bytes = std::fs::read(&path).unwrap();
            check(&attached(&vectorcraft_svg::text_of(&bytes).unwrap()), folder, &format!("{format} export"));
        }
    };
    set_folder(&mut s, &outside);
    every(&mut s, true, None);
    assert_eq!(s.doc().unwrap().doc.export_settings.get("folder").and_then(Value::as_str), Some(outside.as_str()));
    every(&mut s, false, Some(&outside));
    // Without Preserve Editing the SVG carries no native document.
    let r = confine(roots.as_ref(), || s.execute("document.serialize", &json!({"format": "svg"}))).unwrap();
    assert!(vectorcraft_svg::editing_data(&svg_text(&r)).is_none(), "{r}");
    set_folder(&mut s, &inside);
    every(&mut s, true, Some(&inside));
}

/// The native document a file of `format` carries: the file itself, a PDF's or `.ai` file's
/// editing data, or an EPS file's.
fn carried_document(format: &str, bytes: &[u8]) -> Document {
    let native = if bytes.starts_with(b"%PDF") {
        vectorcraft_pdf::editing(bytes).expect("editing data").data
    } else if format == "eps" {
        vectorcraft_eps::native(bytes).expect("native document")
    } else {
        bytes.to_vec()
    };
    vectorcraft_format::load(&native).unwrap()
}

/// A confined caller: every output that carries the native document (a native file or template, a
/// `.ai` or EPS file, a PDF with Preserve Editing) of a document that links an image
/// file outside the read roots is refused before a file or folder is written, with an error that
/// names no file or folder, and the document keeps the link.
#[test]
fn confined_native_output_refuses_a_linked_image_file_outside_the_read_roots() {
    use crate::file_access::{AutomationRoots, confine};

    let away = Folder::new("native-image-away");
    let home = Folder::new("native-image-home");
    let photo = away.file("photo.png");
    write(&photo, &png(60, 30, RED));
    let mut s = session();
    let a = place(&mut s, &photo);
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.execute("assets.add", &json!({"ids": [a.0]})).unwrap();
    let own = home.file("own.vectorcraft");
    s.execute("file.saveAs", &json!({"path": own})).unwrap();
    let before = std::fs::read(&own).unwrap();
    let roots = AutomationRoots::new(&[home.0.as_path()], &[home.0.as_path()]).unwrap();
    let hidden = [away.0.to_string_lossy().into_owned(), home.0.to_string_lossy().into_owned(), "photo.png".to_string()];
    let refused = |s: &mut Session, cmd: &str, p: Value| {
        let e = confine(roots.as_ref(), || s.execute(cmd, &p)).expect_err(cmd);
        assert!(matches!(e, EngineError::BadParams { .. }), "{cmd} {p}: {e:?}");
        let e = e.to_string();
        assert!(e.contains("a linked image file is outside the read roots"), "{cmd} {p}: {e}");
        for h in &hidden {
            assert!(!e.contains(h.as_str()), "{cmd} {p} names {h}: {e}");
        }
    };
    let file = |name: &str| home.file(name);
    let out = file("out");
    refused(&mut s, "document.serialize", json!({}));
    for format in ["vectorcraft", "template", "pdf", "ai", "eps"] {
        refused(&mut s, "document.serialize", json!({"format": format}));
        refused(&mut s, "document.export", json!({"format": format}));
        refused(&mut s, "document.export", json!({"format": format, "selectedOnly": true}));
        refused(&mut s, "document.exportSelection", json!({"format": format}));
    }
    refused(&mut s, "document.export", json!({"format": "pdf", "path": file("export.pdf")}));
    refused(&mut s, "document.export", json!({"format": "ai", "path": file("export.ai")}));
    refused(&mut s, "document.export", json!({"format": "eps", "path": file("export.eps")}));
    refused(&mut s, "document.export", json!({"format": "vectorcraft", "path": file("export.vectorcraft")}));
    refused(&mut s, "document.exportPdf", json!({}));
    refused(&mut s, "document.exportPdf", json!({"path": file("direct.pdf")}));
    refused(&mut s, "document.exportEps", json!({"path": file("direct.eps")}));
    refused(&mut s, "document.save", json!({}));
    refused(&mut s, "document.save", json!({"path": file("save.pdf")}));
    refused(&mut s, "file.saveAs", json!({"path": file("save-as.ai")}));
    // A saved `.ai` file has the artboards as its pages, whatever `useArtboards` says.
    refused(&mut s, "file.saveAs", json!({"path": file("save-as-art.ai"), "useArtboards": false}));
    refused(&mut s, "file.saveAs", json!({"path": file("save-as.eps")}));
    refused(&mut s, "file.saveCopy", json!({"path": file("copy.vectorcraft")}));
    refused(&mut s, "file.saveAsTemplate", json!({}));
    refused(&mut s, "file.saveAsTemplate", json!({"format": "ait"}));
    refused(&mut s, "document.exportForScreens", json!({"folder": out, "formats": [{"format": "png"}, {"format": "vectorcraft"}]}));
    refused(&mut s, "document.exportForScreens", json!({"zip": true, "formats": [{"format": "pdf", "preserveEditing": true}]}));
    refused(&mut s, "assets.export", json!({"folder": out, "formats": [{"format": "ai"}]}));
    refused(&mut s, "assets.export", json!({"folder": out, "formats": [{"format": "eps"}]}));
    assert_eq!(std::fs::read(&own).unwrap(), before, "the document's own file is left as it was");
    let written: Vec<_> = std::fs::read_dir(&home.0).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(written, ["own.vectorcraft"]);
    assert_eq!(image(&s, a).link.map(|l| l.path), Some(photo));
}

/// A confined caller's native outputs are refused when the document they carry names a file
/// outside the read roots only as a data set's image, or holds stored brushes that cannot be read.
/// Outputs that carry no native document (a PDF without Preserve Editing, a PDF or `.ai` file of
/// some artboards or of the art's bounds, a legacy `.ai` file, an image, an SVG without Preserve
/// Editing) are written, and so is a native file whose data set image is inside the read roots, or
/// any data set image without roots.
#[test]
fn confined_native_output_refuses_a_data_set_image_outside_the_read_roots() {
    use crate::file_access::{AutomationRoots, confine};

    let away = Folder::new("native-dataset-away");
    let home = Folder::new("native-dataset-home");
    let outside = away.file("photo.png");
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
    s.execute("artboard.new", &json!({"x": 500, "y": 0, "width": 100, "height": 100})).unwrap();
    let set_image = |s: &mut Session, path: &str| {
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let values = [("Photo".to_string(), vectorcraft_doc::DataValue::Image(path.into()))].into_iter().collect();
        doc.variables.datasets = vec![vectorcraft_doc::DataSet { name: "Row 1".into(), values }];
    };
    set_image(&mut s, &outside);
    let roots = AutomationRoots::new(&[home.0.as_path()], &[home.0.as_path()]).unwrap();
    let refused = |s: &mut Session, cmd: &str, p: Value| {
        let e = confine(roots.as_ref(), || s.execute(cmd, &p)).expect_err(cmd).to_string();
        assert!(e.contains("a linked image file is outside the read roots"), "{cmd} {p}: {e}");
        assert!(!e.contains(&away.0.to_string_lossy().into_owned()) && !e.contains("photo.png"), "{cmd} {p}: {e}");
    };
    let written = |s: &mut Session, p: Value| {
        confine(roots.as_ref(), || s.execute("document.serialize", &p)).unwrap_or_else(|e| panic!("{p}: {e}"));
    };
    for format in ["vectorcraft", "template", "pdf", "ai", "eps"] {
        refused(&mut s, "document.serialize", json!({"format": format}));
    }
    refused(&mut s, "document.serialize", json!({"format": "svg", "preserveEditing": true}));
    refused(&mut s, "document.exportPdf", json!({}));
    for p in [
        json!({"format": "pdf", "preserveEditing": false}),
        json!({"format": "pdf", "useArtboards": false}),
        json!({"format": "pdf", "range": "2"}),
        json!({"format": "ai", "artboards": [1]}),
        json!({"format": "ai", "useArtboards": false}),
        json!({"format": "ai", "aiVersion": "7"}),
        json!({"format": "png"}),
        json!({"format": "svg"}),
    ] {
        written(&mut s, p);
    }
    // Without roots, the native document keeps the data set's image as stored.
    let r = s.execute("document.serialize", &json!({})).unwrap();
    let bytes = vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap();
    let carried = carried_document("vectorcraft", &bytes);
    assert_eq!(carried.variables.datasets[0].values["Photo"], vectorcraft_doc::DataValue::Image(outside.clone()));
    // An image inside the read roots.
    set_image(&mut s, &home.file("photo.png"));
    written(&mut s, json!({"format": "vectorcraft"}));
    // Stored brushes that cannot be read: their links cannot be checked.
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).unknown.insert(vectorcraft_brush::DOC_KEY.into(), json!(["not a brush"]));
    refused(&mut s, "document.serialize", json!({"format": "vectorcraft"}));
    written(&mut s, json!({"format": "png"}));
}

/// A confined caller's Export for Screens rows that write an artboard alone (native, `.ai` and EPS
/// files) are checked against that artboard's document: an image linked outside the read roots
/// on another artboard does not refuse them, and one on the artboard does.
#[test]
fn confined_screens_rows_check_the_artboard_each_file_holds() {
    use crate::file_access::{AutomationRoots, confine};

    let away = Folder::new("screens-board-away");
    let home = Folder::new("screens-board-home");
    let photo = away.file("photo.png");
    write(&photo, &png(60, 30, RED));
    let mut s = session();
    place(&mut s, &photo);
    s.execute("artboard.new", &json!({"x": 2000, "y": 0, "width": 100, "height": 100})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 2010, "y": 10, "width": 50, "height": 20})).unwrap();
    let roots = AutomationRoots::new(&[home.0.as_path()], &[home.0.as_path()]).unwrap();
    for format in ["vectorcraft", "ai", "eps"] {
        let p = |range: &str| json!({"range": range, "formats": [{"format": format}]});
        let r = confine(roots.as_ref(), || s.execute("document.exportForScreens", &p("2"))).unwrap_or_else(|e| panic!("{format}: {e}"));
        assert_eq!(r["files"].as_array().map(Vec::len), Some(1), "{format}: {r}");
        let e = confine(roots.as_ref(), || s.execute("document.exportForScreens", &p("1"))).expect_err(format).to_string();
        assert!(e.contains("a linked image file is outside the read roots"), "{format}: {e}");
    }
}

/// A confined caller's single-file PDF with Preserve Editing of several artboards carries the art
/// of every artboard on its pages: an image linked outside the read roots on the second artboard
/// alone refuses it. A single-file PDF of assets is refused before any link is checked.
#[test]
fn confined_single_file_pdf_checks_every_artboard_it_carries() {
    use crate::file_access::{AutomationRoots, confine};

    let away = Folder::new("single-pdf-away");
    let home = Folder::new("single-pdf-home");
    let photo = away.file("photo.png");
    write(&photo, &png(60, 30, RED));
    let mut s = session();
    let r = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
    let rect: vectorcraft_doc::NodeId = serde_json::from_value(r["id"].clone()).unwrap();
    s.execute("artboard.new", &json!({"x": 2000, "y": 0, "width": 200, "height": 200})).unwrap();
    let roots = AutomationRoots::new(&[home.0.as_path()], &[home.0.as_path()]).unwrap();
    let p = |folder: &str| json!({"range": "1-2", "folder": home.file(folder), "pdfs": "single", "formats": [{"format": "pdf", "preserveEditing": true}]});
    let r = confine(roots.as_ref(), || s.execute("document.exportForScreens", &p("plain"))).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(r["files"].as_array().map(Vec::len), Some(1), "{r}");
    let r = s.execute("file.place", &json!({"path": photo, "at": [2100, 100]})).unwrap();
    assert_eq!(r["linked"], true, "{r}");
    let e = confine(roots.as_ref(), || s.execute("document.exportForScreens", &p("linked"))).expect_err("second artboard links outside").to_string();
    assert!(e.contains("a linked image file is outside the read roots"), "{e}");
    assert!(!Path::new(&home.file("linked")).exists(), "the refused export writes no folder");
    let asset = s.execute("assets.add", &json!({"ids": [rect.0]})).unwrap()["assets"][0].as_u64().unwrap();
    let assets = json!({"assets": [asset], "folder": home.file("assets"), "pdfs": "single", "formats": [{"format": "pdf", "preserveEditing": true}]});
    let e = confine(roots.as_ref(), || s.execute("assets.export", &assets)).expect_err("single-file PDF of assets").to_string();
    assert!(e.contains("pdfs `single` writes artboards as the pages of one PDF"), "{e}");
    assert!(!Path::new(&home.file("assets")).exists(), "the refused export writes no folder");
}

/// A confined caller's native outputs (a native file or template, an EPS or `.ai` file, a PDF with
/// Preserve Editing, a package's document) carry the document without the Export for Screens
/// folder when it is outside the read roots, with the other export settings and the art; the open
/// document keeps the folder. A folder inside the roots, and any folder without roots, stays.
#[test]
fn confined_native_output_leaves_out_an_export_folder_outside_the_read_roots() {
    use crate::file_access::{AutomationRoots, confine};

    let away = Folder::new("native-export-folder-away");
    let home = Folder::new("native-export-folder-home");
    let outside = away.0.to_string_lossy().into_owned();
    let inside = home.file("screens");
    let mut s = session();
    let r = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
    let rect: vectorcraft_doc::NodeId = serde_json::from_value(r["id"].clone()).unwrap();
    s.execute("file.saveAs", &json!({"path": home.file("own.vectorcraft")})).unwrap();
    let set_folder = |s: &mut Session, folder: &str| {
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        doc.export_settings = serde_json::from_value(json!({"folder": folder, "prefix": "web-"})).unwrap();
    };
    let roots = AutomationRoots::new(&[home.0.as_path()], &[home.0.as_path()]).unwrap();
    let check = |d: &Document, folder: Option<&str>, what: &str| {
        assert_eq!(d.export_settings.get("folder").and_then(Value::as_str), folder, "{what}");
        assert_eq!(d.export_settings.get("prefix").and_then(Value::as_str), Some("web-"), "{what}");
        assert!(d.node(rect).is_some(), "{what}: no art");
    };
    let package = home.file("package");
    let every = |s: &mut Session, confined: bool, folder: Option<&str>| {
        let run = |s: &mut Session, cmd: &str, p: Value| {
            let r = if confined { confine(roots.as_ref(), || s.execute(cmd, &p)) } else { s.execute(cmd, &p) };
            r.unwrap_or_else(|e| panic!("{cmd} {p}: {e}"))
        };
        for format in ["vectorcraft", "template", "pdf", "ai", "eps"] {
            let r = run(s, "document.serialize", json!({"format": format}));
            let bytes = vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap();
            check(&carried_document(format, &bytes), folder, &format!("{format} serialize"));
        }
        let pdf = home.file("direct.pdf");
        run(s, "document.exportPdf", json!({"path": pdf}));
        check(&carried_document("pdf", &std::fs::read(&pdf).unwrap()), folder, "exportPdf");
        let eps = home.file("copy.eps");
        run(s, "file.saveCopy", json!({"path": eps}));
        check(&carried_document("eps", &std::fs::read(&eps).unwrap()), folder, "eps copy");
        let _ = std::fs::remove_dir_all(&package);
        run(s, "file.package", json!({"folder": package, "report": false, "copyFonts": false}));
        let packaged = std::fs::read(Path::new(&package).join("own Folder").join("own.vectorcraft")).unwrap();
        check(&vectorcraft_format::load_file(&packaged).unwrap().doc, folder, "package");
    };
    set_folder(&mut s, &outside);
    every(&mut s, true, None);
    assert_eq!(s.doc().unwrap().doc.export_settings.get("folder").and_then(Value::as_str), Some(outside.as_str()));
    every(&mut s, false, Some(&outside));
    set_folder(&mut s, &inside);
    every(&mut s, true, Some(&inside));
}

/// A confined caller's SVG of a placed document whose art links an image: the file draws that art
/// and names the image's file, so a file outside the read roots refuses it and one inside them is
/// written. Any output that names no file is written.
#[test]
fn confined_svg_output_checks_the_images_of_placed_documents() {
    use crate::file_access::{AutomationRoots, confine};

    let away = Folder::new("svg-placed-away");
    let home = Folder::new("svg-placed-home");
    let roots = AutomationRoots::new(&[home.0.as_path()], &[home.0.as_path()]).unwrap();
    for (photo, outside) in [(away.file("photo.png"), true), (home.file("photo.png"), false)] {
        write(&photo, &png(60, 30, RED));
        let src = home.file("src.vectorcraft");
        let mut inner = session();
        place(&mut inner, &photo);
        save(&mut inner, &src);
        let mut s = session();
        place(&mut s, &src);
        let link = json!({"format": "svg", "images": "link"});
        assert!(svg_text(&s.execute("document.serialize", &link).unwrap()).contains(&photo), "the file names the placed art's image");
        for format in ["svg", "svgz"] {
            for images in ["link", "embed"] {
                let p = json!({"format": format, "images": images});
                // Embed writes the pixels the placed file holds.
                let names = svg_text(&s.execute("document.serialize", &p).unwrap()).contains(&photo);
                assert_eq!(names, images == "link", "{p}");
                match confine(roots.as_ref(), || s.execute("document.serialize", &p)) {
                    Ok(r) => assert!(!outside || !svg_text(&r).contains(&photo), "{p}: {}", svg_text(&r)),
                    Err(e) => {
                        assert!(outside && names, "{p}: {e}");
                        assert!(e.to_string().contains("a linked image file is outside the read roots"), "{p}: {e}");
                    }
                }
            }
        }
        if outside {
            let e = confine(roots.as_ref(), || s.execute("document.serialize", &link)).unwrap_err().to_string();
            assert!(e.contains("a linked image file is outside the read roots") && !e.contains("photo.png"), "{e}");
        }
    }
}

/// Save at `src` a file whose line is drawn with a scatter brush of the linked image at `photo`,
/// which the brush art holds itself or, with `symbol`, through a symbol. Without `used` the file
/// keeps the brush and its line has a plain stroke.
fn photo_brush_source(src: &str, photo: &str, symbol: bool, used: bool) {
    use std::sync::Arc;
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Node, Symbol};

    let mut inner = session();
    let a = place(&mut inner, photo);
    let d = Arc::make_mut(&mut inner.doc_mut().unwrap().doc);
    let mut art = d.remove(a).unwrap();
    if symbol {
        d.symbols.push(Symbol { name: "Photo".into(), art, dynamic: false });
        art = Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Photo".into(), xf: Default::default() }));
    }
    let scatter = Scatter { art: Node::clone(&art), ..Default::default() };
    vectorcraft_brush::store(d, &[Brush { name: "Photos".into(), kind: BrushKind::Scatter(scatter) }]);
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    look.stroke_mut().unwrap().brush = used.then(|| "Photos".into());
    let line = Node::path(d.alloc_id(), craft_geom::shapes::line((100.0, 150.0).into(), (300.0, 150.0).into()), look);
    d.insert(Some(d.layers[0].id), 0, line).unwrap();
    save(&mut inner, src);
}

/// A confined caller's SVG of a placed document whose stroke is drawn with a brush of its own file:
/// the art of that brush is checked with the rest of the art the file writes, whether the placed
/// document has effects or another object is written as an image of its effects. An image outside the
/// read roots in that art refuses the file. One inside them, or in a brush no stroke uses, does not.
#[test]
fn confined_svg_output_checks_the_images_of_placed_documents_brushes() {
    use crate::file_access::{AutomationRoots, confine};

    let away = Folder::new("svg-placed-brush-away");
    let home = Folder::new("svg-placed-brush-home");
    let roots = AutomationRoots::new(&[home.0.as_path()], &[home.0.as_path()]).unwrap();
    // A name of its own: a confined caller finds a file of the same name beside the placed document.
    let (outside, inside) = (away.file("away-photo.png"), home.file("photo.png"));
    for photo in [&outside, &inside] {
        write(photo, &png(60, 30, RED));
    }
    let src = home.file("src.vectorcraft");
    let cases = [(&outside, false, true), (&outside, true, true), (&outside, false, false), (&inside, false, true), (&inside, true, true)];
    for (photo, symbol, used) in cases {
        photo_brush_source(&src, photo, symbol, used);
        for (reshaped, imaged) in [(false, false), (true, false), (false, true)] {
            let case = format!("outside {}, symbol {symbol}, used {used}, reshaped {reshaped}, imaged {imaged}", *photo == outside);
            let mut s = session();
            let id = place(&mut s, &src);
            if reshaped {
                let p = json!({"ids": [id.0], "item": null, "effect": "distort.transform", "params": {"moveH": 10}});
                s.execute("effect.apply", &p).unwrap();
            }
            if imaged {
                let r = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
                s.execute("effect.apply", &json!({"ids": [r["id"]], "item": null, "effect": "rasterize", "params": {}})).unwrap();
            }
            for format in ["svg", "svgz"] {
                let p = json!({"format": format, "images": "link"});
                let names = svg_text(&s.execute("document.serialize", &p).unwrap()).contains("photo.png");
                assert_eq!(names, used, "{case}, {format}: the file names the image of a brush its strokes use");
                let r = confine(roots.as_ref(), || s.execute("document.serialize", &p));
                if names && *photo == outside {
                    let e = r.expect_err(&case).to_string();
                    assert!(e.contains("a linked image file is outside the read roots") && !e.contains("photo.png"), "{case}, {format}: {e}");
                } else {
                    assert!(r.is_ok(), "{case}, {format}: {:?}", r.err());
                }
            }
        }
    }
}

/// A confined caller's SVG of a placed document inside an envelope or in the art of the document's
/// own brush: an image outside the read roots in the art of its file refuses the SVG.
#[test]
fn confined_svg_output_checks_placed_documents_in_live_objects_and_brushes() {
    use crate::file_access::{AutomationRoots, confine};
    use std::sync::Arc;
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Node};

    let away = Folder::new("svg-placed-inside-away");
    let home = Folder::new("svg-placed-inside-home");
    let roots = AutomationRoots::new(&[home.0.as_path()], &[home.0.as_path()]).unwrap();
    for (photo, outside) in [(away.file("photo.png"), true), (home.file("photo.png"), false)] {
        write(&photo, &png(60, 30, RED));
        let src = home.file("src.vectorcraft");
        let mut inner = session();
        place(&mut inner, &photo);
        save(&mut inner, &src);
        for holder in ["envelope", "brush"] {
            let mut s = session();
            let id = place(&mut s, &src);
            if holder == "envelope" {
                s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
                s.execute("object.envelope.makeWithWarp", &json!({"style": "arch", "bend": 0})).unwrap();
            } else {
                let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
                let scatter = Scatter { art: Node::clone(&d.remove(id).unwrap()), ..Default::default() };
                vectorcraft_brush::store(d, &[Brush { name: "Cards".into(), kind: BrushKind::Scatter(scatter) }]);
                let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
                look.stroke_mut().unwrap().brush = Some("Cards".into());
                let line = Node::path(d.alloc_id(), craft_geom::shapes::line((100.0, 150.0).into(), (300.0, 150.0).into()), look);
                d.insert(Some(d.layers[0].id), 0, line).unwrap();
            }
            for format in ["svg", "svgz"] {
                let r = confine(roots.as_ref(), || s.execute("document.serialize", &json!({"format": format, "images": "link"})));
                if outside {
                    let e = r.expect_err(holder).to_string();
                    assert!(e.contains("a linked image file is outside the read roots"), "{holder}, {format}: {e}");
                } else {
                    assert!(r.is_ok(), "{holder}, {format}: {:?}", r.err());
                }
            }
        }
    }
}

/// A confined caller's files that also hold the art of placed documents (`.ai` files, EPS files with
/// `editableEps`, PDFs with Preserve Editing whose art reaches past the artboards, native files of a
/// version without placed documents) name the images in that art: an image outside the read roots,
/// colorized or not, or a relative path kept of one that names another folder, refuses them. Files
/// that name the placed file alone are written.
#[test]
fn confined_editing_copies_check_the_images_of_placed_documents() {
    use crate::file_access::{AutomationRoots, confine};

    let away = Folder::new("editing-copy-placed-away");
    let home = Folder::new("editing-copy-placed-home");
    let roots = AutomationRoots::new(&[home.0.as_path()], &[home.0.as_path()]).unwrap();
    let mut gray = vec![];
    image::GrayImage::from_raw(2, 1, vec![0, 255]).unwrap().write_to(&mut std::io::Cursor::new(&mut gray), image::ImageFormat::Png).unwrap();
    // The relative path kept of the last image leads to a folder its path does not name.
    let elsewhere = "../editing-copy-private/photo.png";
    let cases = [
        ("inside", home.file("photo.png"), None, false),
        // Names of their own: a confined caller finds a file of the same name beside the placed document.
        ("outside", away.file("away-photo.png"), None, true),
        ("colorized", away.file("away-photo.png"), None, true),
        ("relative path inside", home.file("photo.png"), Some("photo.png"), false),
        ("relative path outside", home.file("photo.png"), Some(elsewhere), true),
    ];
    for (case, photo, relative, outside) in cases {
        let src = home.file("src.vectorcraft");
        let mut inner = session();
        if case == "colorized" {
            write(&photo, &gray);
            let a = place(&mut inner, &photo);
            inner.execute("paint.setFill", &json!({"ids": [a.0], "color": "#ff0000"})).unwrap();
        } else {
            write(&photo, &png(60, 30, RED));
            place(&mut inner, &photo);
        }
        let mut d = Document::clone(&inner.doc().unwrap().doc);
        d.update_links(|l| l.relative = relative.map(String::from));
        write(&src, &vectorcraft_format::save_file(&d));
        let mut s = session();
        place(&mut s, &src);
        let run = |s: &mut Session, cmd: &str, p: Value, copied: bool| {
            let r = confine(roots.as_ref(), || s.execute(cmd, &p));
            if copied && outside {
                let e = r.expect_err(cmd).to_string();
                assert!(e.contains("a linked image file is outside the read roots") && !e.contains("photo.png"), "{case}, {cmd} {p}: {e}");
            } else {
                assert!(r.is_ok(), "{case}, {cmd} {p}: {:?}", r.err());
            }
        };
        let eps = |editable: bool| json!({"format": "eps", "editableEps": editable, "previewFormat": "none", "thumbnails": false});
        for cmd in ["document.serialize", "document.export"] {
            run(&mut s, cmd, json!({"format": "ai"}), true);
            run(&mut s, cmd, json!({"format": "ai", "editingData": false}), false);
            run(&mut s, cmd, json!({"format": "pdf", "preserveEditing": true}), false);
            run(&mut s, cmd, json!({"format": "vectorcraft"}), false);
            run(&mut s, cmd, json!({"format": "vectorcraft", "version": vectorcraft_format::PLACED_SINCE - 1}), true);
        }
        run(&mut s, "document.export", eps(true), true);
        run(&mut s, "document.export", eps(false), false);
        run(&mut s, "file.saveCopy", json!({"path": home.file("copy.ai")}), true);
        // The native row looks at the same document first and is no reason to skip the `.ai` row.
        run(&mut s, "document.exportForScreens", json!({"zip": true, "formats": [{"format": "vectorcraft"}, {"format": "ai"}]}), true);
        run(&mut s, "document.exportForScreens", json!({"zip": true, "formats": [{"format": "vectorcraft"}]}), false);
        // Include Bleed: a PDF is written with the artboards as they are, so art in the bleed is
        // past them.
        let bleed = json!({"zip": true, "includeBleed": true, "formats": [{"format": "pdf", "preserveEditing": true}]});
        s.execute("document.setup", &json!({"bleed": 9})).unwrap();
        run(&mut s, "document.exportForScreens", bleed.clone(), false);
        s.execute("shape.rectangle", &json!({"x": -5, "y": 20, "width": 20, "height": 20})).unwrap();
        run(&mut s, "document.exportForScreens", bleed, true);
        s.execute("shape.rectangle", &json!({"x": -300, "y": 20, "width": 20, "height": 20})).unwrap();
        run(&mut s, "document.export", json!({"format": "pdf", "preserveEditing": true}), true);
    }
}

/// Export for Screens rows of one document that hold the art of its placed documents are each
/// checked: a native file that keeps the placed document names no image of that file's brush, which a
/// `.ai` file and a native file of a version without placed documents hold.
#[test]
fn confined_screens_rows_each_check_the_art_of_placed_documents() {
    use crate::file_access::{AutomationRoots, confine};

    let away = Folder::new("screens-placed-rows-away");
    let home = Folder::new("screens-placed-rows-home");
    let roots = AutomationRoots::new(&[home.0.as_path()], &[home.0.as_path()]).unwrap();
    let (photo, src) = (away.file("photo.png"), home.file("src.vectorcraft"));
    write(&photo, &png(60, 30, RED));
    photo_brush_source(&src, &photo, false, true);
    let mut s = session();
    place(&mut s, &src);
    let native = json!({"format": "vectorcraft"});
    let older = json!({"format": "vectorcraft", "version": vectorcraft_format::PLACED_SINCE - 1});
    let mut export = |rows: Value| confine(roots.as_ref(), || s.execute("document.exportForScreens", &json!({"zip": true, "formats": rows})));
    let r = export(json!([native]));
    assert!(r.is_ok(), "the native file names no image: {:?}", r.err());
    for (what, row) in [("the .ai file", json!({"format": "ai"})), ("the older native file", older)] {
        let e = export(json!([native, row])).expect_err(what).to_string();
        assert!(e.contains("a linked image file is outside the read roots"), "{what}: {e}");
    }
}

/// A confined caller's native file of a version without placed documents: the relative path kept of
/// the document's own image is followed from the document's folder, whatever the image's path is, so
/// one inside the read roots does not refuse the file when a placed document is there too.
#[test]
fn confined_older_native_files_follow_the_documents_own_relative_paths() {
    use crate::file_access::{AutomationRoots, confine};

    let home = Folder::new("older-native-own-relative");
    let roots = AutomationRoots::new(&[home.0.as_path()], &[home.0.as_path()]).unwrap();
    let (photo, copy, src) = (home.file("photo.png"), home.file("images/photo.png"), home.file("src.vectorcraft"));
    for path in [&photo, &copy] {
        write(path, &png(60, 30, RED));
    }
    let mut inner = session();
    inner.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
    save(&mut inner, &src);
    let mut s = session();
    place(&mut s, &photo);
    place(&mut s, &src);
    save(&mut s, &home.file("poster.vectorcraft"));
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).update_links(|l| {
        if l.name() == "photo.png" {
            l.relative = Some("images/photo.png".into());
        }
    });
    let p = json!({"format": "vectorcraft", "version": vectorcraft_format::PLACED_SINCE - 1});
    let r = confine(roots.as_ref(), || s.execute("document.export", &p));
    assert!(r.is_ok(), "{:?}", r.err());
}

/// A confined caller's SVG of a symbol holding a visible rectangle and a hidden linked image outside
/// the read roots: the file leaves the hidden image out of the symbol and is written, unless hidden
/// layers are kept, which writes the image and refuses the file.
#[test]
fn confined_svg_output_leaves_hidden_symbol_art_unchecked() {
    use crate::file_access::{AutomationRoots, confine};

    let away = Folder::new("svg-symbol-hidden-away");
    let home = Folder::new("svg-symbol-hidden-home");
    let photo = away.file("photo.png");
    write(&photo, &png(60, 30, RED));
    let mut s = session();
    let r = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap()["id"].clone();
    let a = place(&mut s, &photo);
    s.execute("object.hide", &json!({"ids": [a.0]})).unwrap();
    s.execute("select.set", &json!({"ids": [r, a.0]})).unwrap();
    s.execute("symbol.new", &json!({"name": "Mixed"})).unwrap();
    let roots = AutomationRoots::new(&[home.0.as_path()], &[home.0.as_path()]).unwrap();
    for format in ["svg", "svgz"] {
        let p = json!({"format": format, "images": "link"});
        assert!(!svg_text(&s.execute("document.serialize", &p).unwrap()).contains(&photo), "{p}");
        let text = svg_text(&confine(roots.as_ref(), || s.execute("document.serialize", &p)).unwrap());
        assert!(!text.contains(&photo), "{p}: {text}");
        let kept = json!({"format": format, "images": "link", "hiddenLayers": true});
        assert!(svg_text(&s.execute("document.serialize", &kept).unwrap()).contains(&photo), "{kept}");
        let e = confine(roots.as_ref(), || s.execute("document.serialize", &kept)).unwrap_err().to_string();
        assert!(e.contains("a linked image file is outside the read roots"), "{kept}: {e}");
    }
}

/// A confined caller's SVG of an instance whose symbol art has a hidden root, with a linked image
/// outside the read roots in it: the file writes the art and names the image's file, so it is
/// refused, with hidden layers left out too.
#[test]
fn confined_svg_output_checks_symbol_art_whose_root_is_hidden() {
    use crate::file_access::{AutomationRoots, confine};

    let away = Folder::new("svg-symbol-root-away");
    let home = Folder::new("svg-symbol-root-home");
    let photo = away.file("photo.png");
    write(&photo, &png(60, 30, RED));
    let mut s = session();
    let r = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap()["id"].clone();
    let a = place(&mut s, &photo);
    s.execute("select.set", &json!({"ids": [r, a.0]})).unwrap();
    s.execute("symbol.new", &json!({"name": "Mixed"})).unwrap();
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    std::sync::Arc::make_mut(&mut doc.symbols[0].art).visible = false;
    let roots = AutomationRoots::new(&[home.0.as_path()], &[home.0.as_path()]).unwrap();
    for format in ["svg", "svgz"] {
        let p = json!({"format": format, "images": "link"});
        assert!(svg_text(&s.execute("document.serialize", &p).unwrap()).contains(&photo), "{p}");
        let e = confine(roots.as_ref(), || s.execute("document.serialize", &p)).unwrap_err().to_string();
        assert!(e.contains("a linked image file is outside the read roots"), "{p}: {e}");
    }
}

/// A confined caller's SVG of a symbol whose art holds a hidden instance of another symbol, which
/// has a hidden root and a linked image outside the read roots: the file leaves the instance out
/// with the symbol it shows and is written, unless hidden layers are kept, which writes the image
/// and refuses the file.
#[test]
fn confined_svg_output_leaves_the_symbol_of_a_hidden_instance_unchecked() {
    use crate::file_access::{AutomationRoots, confine};

    let away = Folder::new("svg-symbol-nested-away");
    let home = Folder::new("svg-symbol-nested-home");
    let photo = away.file("photo.png");
    write(&photo, &png(60, 30, RED));
    let mut s = session();
    let a = place(&mut s, &photo);
    let inner = s.execute("symbol.new", &json!({"name": "Inner", "ids": [a.0]})).unwrap()["id"].clone();
    s.execute("object.hide", &json!({"ids": [inner]})).unwrap();
    let r = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [r, inner]})).unwrap();
    s.execute("symbol.new", &json!({"name": "Outer"})).unwrap();
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let art = &mut doc.symbols.iter_mut().find(|d| d.name == "Inner").unwrap().art;
    std::sync::Arc::make_mut(art).visible = false;
    let outer = &doc.symbols.iter().find(|d| d.name == "Outer").unwrap().art;
    let mut hidden = 0;
    outer.walk(&mut |n| hidden += usize::from(matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "Inner") && !n.visible));
    assert_eq!(hidden, 1, "the outer art holds the hidden instance");
    let roots = AutomationRoots::new(&[home.0.as_path()], &[home.0.as_path()]).unwrap();
    for format in ["svg", "svgz"] {
        let p = json!({"format": format, "images": "link"});
        assert!(!svg_text(&s.execute("document.serialize", &p).unwrap()).contains(&photo), "{p}");
        let text = svg_text(&confine(roots.as_ref(), || s.execute("document.serialize", &p)).unwrap());
        assert!(!text.contains(&photo), "{p}: {text}");
        let kept = json!({"format": format, "images": "link", "hiddenLayers": true});
        assert!(svg_text(&s.execute("document.serialize", &kept).unwrap()).contains(&photo), "{kept}");
        let e = confine(roots.as_ref(), || s.execute("document.serialize", &kept)).unwrap_err().to_string();
        assert!(e.contains("a linked image file is outside the read roots"), "{kept}: {e}");
    }
}

/// A confined caller's SVG Tiny 1.2 of an object whose opacity mask is a linked image outside the
/// read roots: the Tiny file leaves the mask out and is written; SVG 1.1 writes the mask and is
/// refused.
#[test]
fn confined_svg_tiny_output_leaves_opacity_mask_images_unchecked() {
    use crate::file_access::{AutomationRoots, confine};

    let away = Folder::new("svg-tiny-mask-away");
    let home = Folder::new("svg-tiny-mask-home");
    let photo = away.file("photo.png");
    write(&photo, &png(60, 30, RED));
    let mut s = session();
    let r = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap()["id"].clone();
    let a = place(&mut s, &photo);
    s.execute("select.set", &json!({"ids": [r, a.0]})).unwrap();
    s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
    let roots = AutomationRoots::new(&[home.0.as_path()], &[home.0.as_path()]).unwrap();
    for format in ["svg", "svgz"] {
        let tiny = json!({"format": format, "images": "link", "profile": "tiny12"});
        assert!(!svg_text(&s.execute("document.serialize", &tiny).unwrap()).contains(&photo), "{tiny}");
        let text = svg_text(&confine(roots.as_ref(), || s.execute("document.serialize", &tiny)).unwrap());
        assert!(!text.contains(&photo), "{tiny}: {text}");
        let full = json!({"format": format, "images": "link"});
        assert!(svg_text(&s.execute("document.serialize", &full).unwrap()).contains(&photo), "{full}");
        let e = confine(roots.as_ref(), || s.execute("document.serialize", &full)).unwrap_err().to_string();
        assert!(e.contains("a linked image file is outside the read roots"), "{full}: {e}");
    }
}

/// A confined caller's SVG of a linked image outside the read roots, without pixels in the
/// document, under Radial Blur: the file and the clipboard draw the rendered image in its place,
/// name no file, and are written.
#[test]
fn confined_svg_output_checks_the_images_drawn_for_pixel_effects() {
    use crate::file_access::{AutomationRoots, confine};

    let away = Folder::new("svg-flat-away");
    let home = Folder::new("svg-flat-home");
    let photo = away.file("photo.png");
    write(&photo, &png(60, 30, RED));
    let mut s = session();
    let a = place(&mut s, &photo);
    s.execute("effect.apply", &json!({"effect": "blur.radial", "ids": [a.0], "params": {"amount": 30, "quality": "draft"}})).unwrap();
    without_pixels(&mut s, a);
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    let roots = AutomationRoots::new(&[home.0.as_path()], &[home.0.as_path()]).unwrap();
    let clip =
        |s: &mut Session| confine(roots.as_ref(), || s.execute("clipboard.exportSvg", &json!({}))).unwrap()["svg"].as_str().unwrap().to_string();
    assert!(!clip(&mut s).contains(&photo));
    assert!(confine(roots.as_ref(), || s.clipboard_svg()).is_some_and(|svg| !svg.contains(&photo)));
    for format in ["svg", "svgz"] {
        for images in ["link", "embed"] {
            let p = json!({"format": format, "images": images});
            let text = svg_text(&confine(roots.as_ref(), || s.execute("document.serialize", &p)).unwrap());
            assert!(!text.contains(&photo), "{p}: {text}");
        }
    }
    // So does the file that keeps the image hidden.
    s.execute("object.hide", &json!({"ids": [a.0]})).unwrap();
    let kept = json!({"format": "svg", "images": "link", "hiddenLayers": true});
    let text = svg_text(&confine(roots.as_ref(), || s.execute("document.serialize", &kept)).unwrap());
    assert!(text.contains("display=\"none\"") && !text.contains(&photo), "{text}");
    s.execute("object.showAll", &json!({})).unwrap();
    // Without the effect, the image names its file.
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.execute("effect.remove", &json!({"index": 0})).unwrap();
    assert!(s.doc().unwrap().doc.node(a).unwrap().appearance.effects.is_empty());
    let e = confine(roots.as_ref(), || s.execute("document.serialize", &json!({"format": "svg"}))).unwrap_err().to_string();
    assert!(e.contains("a linked image file is outside the read roots"), "{e}");
}

/// How many notes about a linked image written as its preview `document.serialize` gives for `p`.
fn preview_notes(s: &mut Session, p: &Value) -> usize {
    let r = s.execute("document.serialize", p).unwrap_or_else(|e| panic!("{p}: {e}"));
    let notes = r["warnings"].as_array().map_or(&[][..], Vec::as_slice);
    notes.iter().filter(|w| w.as_str().unwrap().contains("1 linked image output as its preview")).count()
}

/// SVG Tiny 1.2 has no opacity masks, so its export gives no note about a photo that only a mask
/// shows, unless an effect on a group around the masked object draws it into an image.
#[test]
fn svg_tiny_notes_a_photo_in_an_opacity_mask_only_when_an_image_shows_it() {
    let dir = Folder::new("export-tiny-mask-link");
    let (photo, saved) = (dir.file("photo.png"), dir.file("art.vectorcraft"));
    let svg = |profile: &str| json!({"format": "svg", "images": "embed", "profile": profile, "preserveEditing": false});
    let blur = |s: &mut Session, id: Value| {
        s.execute("effect.apply", &json!({"effect": "blur.radial", "params": {"amount": 4, "quality": "draft"}, "ids": [id]})).unwrap();
    };
    for (place_in, tiny_notes) in
        [("layer", 0), ("blurred group", 1), ("symbol beside a blurred object", 0), ("hidden blurred symbol root", 1), ("unused blurred symbol", 0)]
    {
        write(&photo, &png(320, 160, RED));
        let mut s = session();
        let shown = super::rect(&mut s, 0.0, 0.0, 400.0, 300.0);
        let mask = place(&mut s, &photo);
        s.execute("transparency.makeOpacityMask", &json!({"ids": [shown.0, mask.0]})).unwrap();
        let beside = super::rect(&mut s, 420.0, 0.0, 40.0, 40.0);
        if matches!(place_in, "blurred group" | "hidden blurred symbol root") {
            s.execute("select.set", &json!({"ids": [shown.0, beside.0]})).unwrap();
            let group = s.execute("object.group", &json!({})).unwrap()["id"].clone();
            blur(&mut s, group.clone());
            if place_in == "hidden blurred symbol root" {
                s.execute("symbol.new", &json!({"name": "Card", "ids": [group]})).unwrap();
                let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
                std::sync::Arc::make_mut(&mut doc.symbols[0].art).visible = false;
            }
        } else if place_in != "layer" {
            let card = s.execute("symbol.new", &json!({"name": "Card", "ids": [shown.0]})).unwrap()["id"].clone();
            if place_in == "unused blurred symbol" {
                s.execute("select.set", &json!({"ids": [card, beside.0]})).unwrap();
                let group = s.execute("object.group", &json!({})).unwrap()["id"].clone();
                blur(&mut s, group.clone());
                s.execute("symbol.new", &json!({"name": "Unused", "ids": [group]})).unwrap();
                s.execute("edit.clear", &json!({})).unwrap();
                s.execute("symbol.place", &json!({"name": "Card", "x": 200, "y": 150})).unwrap();
            } else {
                blur(&mut s, json!(beside.0));
            }
        }
        save(&mut s, &saved);
        std::fs::remove_file(&photo).unwrap();
        open(&mut s, &saved);
        assert_eq!(preview_notes(&mut s, &svg("svg11")), 1, "SVG 1.1, {place_in}");
        assert_eq!(preview_notes(&mut s, &svg("tiny12")), tiny_notes, "SVG Tiny 1.2, {place_in}");
    }
}

/// A document moved to another folder with its linked photo: every export finds the photo by its
/// relative path from the document.
#[test]
fn exports_find_a_moved_photo_by_its_relative_path() {
    let dir = Folder::new("export-relative-link");
    let (photo, saved) = (dir.file("before/photo.png"), dir.file("before/art.vectorcraft"));
    let (moved_photo, moved) = (dir.file("after/photo.png"), dir.file("after/art.vectorcraft"));
    let bytes = png(320, 160, RED);
    write(&photo, &bytes);
    let mut s = session();
    let id = place(&mut s, &photo);
    save(&mut s, &saved);
    write(&moved, &std::fs::read(&saved).unwrap());
    std::fs::remove_file(&photo).unwrap();
    open(&mut s, &moved);
    assert!(s.doc().unwrap().doc.images[&image(&s, id).key].is_proxy());
    let formats = [
        json!({"format": "svg", "images": "embed"}),
        json!({"format": "pdf"}),
        json!({"format": "eps"}),
        json!({"format": "ai"}),
        json!({"format": "ai", "aiVersion": "7"}),
        json!({"format": "png"}),
        json!({"format": "psd"}),
        json!({"format": "emf"}),
    ];
    for found in [false, true] {
        if found {
            write(&moved_photo, &bytes);
        }
        for p in &formats {
            assert_eq!(preview_notes(&mut s, p), usize::from(!found), "{p}, found {found}");
        }
    }
    // A native file for another folder has its links relative to that one, and includes the photo.
    let copy = dir.file("copy.vectorcraft");
    s.execute("file.saveCopy", &json!({"path": copy, "includeLinked": true})).unwrap();
    std::fs::remove_file(&moved_photo).unwrap();
    open(&mut s, &copy);
    assert!(!s.doc().unwrap().doc.images[&image(&s, id).key].is_proxy(), "the copy holds the photo");
}

/// Native exports, which go into their file as they are encoded, include a photo found by its
/// relative path from the document, also a selection that its caller writes later.
#[test]
fn native_exports_include_a_moved_photo() {
    let dir = Folder::new("export-native-relative-link");
    let (photo, saved) = (dir.file("before/photo.png"), dir.file("before/art.vectorcraft"));
    let (moved_photo, moved) = (dir.file("after/photo.png"), dir.file("after/art.vectorcraft"));
    let bytes = png(320, 160, RED);
    write(&photo, &bytes);
    let mut s = session();
    place(&mut s, &photo);
    save(&mut s, &saved);
    write(&moved, &std::fs::read(&saved).unwrap());
    std::fs::remove_file(&photo).unwrap();
    open(&mut s, &moved);
    write(&moved_photo, &bytes);
    s.execute("select.all", &json!({})).unwrap();
    let params = json!({"format": "vectorcraft", "includeLinked": true});
    let [all, selection, streamed, prepared] = ["all", "selection", "streamed", "prepared"].map(|name| dir.file(&format!("{name}.vectorcraft")));
    for (command, path) in [("document.export", &all), ("document.exportSelection", &selection)] {
        s.execute(command, &json!({"path": path, "format": "vectorcraft", "includeLinked": true})).unwrap();
    }
    let (_, file) = s.export_native_selection(&params, || Ok(Vec::new())).unwrap();
    write(&streamed, &file.unwrap());
    let (_, waiting) = s.prepare_native_selection(&params).unwrap();
    let mut stream = |path: &str, fill: &mut dyn FnMut(&mut dyn std::io::Write) -> std::io::Result<()>| {
        let mut file = Vec::new();
        fill(&mut file).map_err(|e| vectorcraft_engine::EngineError::Other(e.to_string()))?;
        write(path, &file);
        Ok(())
    };
    waiting.unwrap().write_with(&prepared, &mut stream, &|| Ok(())).unwrap();
    std::fs::remove_file(&moved_photo).unwrap();
    for path in [&all, &selection, &streamed, &prepared] {
        open(&mut s, path);
        let previews: Vec<bool> = s.doc().unwrap().doc.images.values().map(|i| i.is_proxy()).collect();
        assert_eq!(previews, [false], "{path} holds the photo");
    }
}

/// The notes count the previews a file draws: a linked image without its file that is hidden, or on
/// a template layer that the format leaves out, gives none, and the same image shown gives one.
#[test]
fn exports_note_a_missing_image_only_when_it_shows() {
    let dir = Folder::new("export-hidden-link");
    let (photo, saved) = (dir.file("photo.png"), dir.file("art.vectorcraft"));
    write(&photo, &png(330, 160, RED));
    let mut s = session();
    let id = place(&mut s, &photo);
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
    save(&mut s, &saved);
    std::fs::remove_file(&photo).unwrap();
    open(&mut s, &saved);
    let formats = [
        json!({"format": "svg", "images": "embed"}),
        json!({"format": "pdf", "preserveEditing": false}),
        json!({"format": "eps"}),
        json!({"format": "png"}),
        json!({"format": "emf"}),
    ];
    for p in &formats {
        assert_eq!(preview_notes(&mut s, p), 1, "{p}, shown");
    }
    // A file that keeps hidden art, or the editing copy of all the art, holds the preview.
    let kept = [
        json!({"format": "svg", "images": "embed", "hiddenLayers": true}),
        json!({"format": "eps", "editableEps": true}),
        json!({"format": "ai"}),
        json!({"format": "ai", "aiVersion": "7", "hiddenObjects": "layer"}),
    ];
    s.execute("object.hide", &json!({"ids": [id.0]})).unwrap();
    let left_out = json!({"format": "ai", "aiVersion": "7", "hiddenObjects": "omit"});
    for p in formats.iter().chain([&left_out]) {
        assert_eq!(preview_notes(&mut s, p), 0, "{p}, hidden");
    }
    for p in &kept {
        assert_eq!(preview_notes(&mut s, p), 1, "{p}, hidden");
    }
    s.execute("object.showAll", &json!({})).unwrap();
    let layer = s.doc().unwrap().doc.layers[0].id;
    s.execute("layer.setProps", &json!({"ids": [layer.0], "template": true})).unwrap();
    for p in &formats[..2] {
        assert_eq!(preview_notes(&mut s, p), 0, "{p}, on a template layer");
    }
    assert_eq!(preview_notes(&mut s, &json!({"format": "ai", "aiVersion": "7"})), 1, "a legacy .ai file holds template layers");
}

/// A PSD layer record holds the pixels of an object at no opacity, so an image without its file that is a
/// layer of its own gives its note. In the pixels of the layer it is on, and in a flat file, it doesn't show.
#[test]
fn a_psd_notes_a_missing_image_at_no_opacity_in_a_layer_of_its_own() {
    let dir = Folder::new("export-psd-opacity-link");
    let (photo, saved) = (dir.file("photo.png"), dir.file("art.vectorcraft"));
    write(&photo, &png(350, 160, RED));
    let mut s = session();
    let id = place(&mut s, &photo);
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
    s.execute("transparency.set", &json!({"ids": [id.0], "opacity": 0})).unwrap();
    save(&mut s, &saved);
    std::fs::remove_file(&photo).unwrap();
    open(&mut s, &saved);
    assert_eq!(s.doc().unwrap().doc.node(id).unwrap().opacity, 0.0);
    for (p, noted) in
        [(json!({"format": "psd", "maxEditability": true}), 1), (json!({"format": "psd"}), 0), (json!({"format": "psd", "layers": false}), 0)]
    {
        assert_eq!(preview_notes(&mut s, &p), noted, "{p}");
    }
}

/// A linked image without its file gives no note in the export of an artboard it is not on.
#[test]
fn an_export_of_one_artboard_notes_no_missing_image_of_another() {
    let dir = Folder::new("export-artboard-link");
    let (photo, saved) = (dir.file("photo.png"), dir.file("art.vectorcraft"));
    write(&photo, &png(340, 160, RED));
    let mut s = session();
    place(&mut s, &photo);
    s.execute("artboard.new", &json!({"x": 3000, "y": 0, "width": 400, "height": 400})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 3010, "y": 10, "width": 50, "height": 20})).unwrap();
    save(&mut s, &saved);
    std::fs::remove_file(&photo).unwrap();
    open(&mut s, &saved);
    for (range, noted) in [("1", 1), ("2", 0)] {
        for format in ["svg", "pdf", "eps", "png", "psd", "emf"] {
            let p = json!({"format": format, "images": "embed", "range": range});
            assert_eq!(preview_notes(&mut s, &p), noted, "{p}");
        }
    }
}

#[test]
fn svg_link_export_finds_a_moved_source_without_recovering_its_pixels() {
    let dir = Folder::new("svg-moved-single-proxy");
    let (old, moved) = (dir.file("photo.png"), dir.file("moved/photo.png"));
    let original = png(600, 300, RED);
    write(&old, &original);
    let mut s = session();
    let id = place(&mut s, &old);
    let saved = dir.file("art.vectorcraft");
    save(&mut s, &saved);
    let moved_doc = dir.file("moved/art.vectorcraft");
    write(&moved_doc, &std::fs::read(&saved).unwrap());
    std::fs::remove_file(&old).unwrap();
    open(&mut s, &moved_doc);
    assert!(s.doc().unwrap().doc.images[&image(&s, id).key].is_proxy());

    let svg = |s: &mut Session| s.execute("document.serialize", &json!({"format": "svg", "images": "link"})).unwrap();
    let href = |p: &str| format!("xlink:href=\"{}\"", vectorcraft_svg::xml_escape(p));
    let missing = svg(&mut s);
    assert!(svg_text(&missing).contains(&href(&old)), "a missing source keeps the saved link");
    write(&moved, &png(600, 300, BLUE));
    let changed = svg(&mut s);
    let warnings = changed["warnings"].to_string();
    assert!(warnings.contains("changed or unverifiable linked image source") && !warnings.contains("output as its preview"), "{warnings}");
    assert!(missing["warnings"].to_string().contains("source that is missing or unreadable"), "{missing}");
    let embedded = s.execute("document.serialize", &json!({"format": "svg", "images": "embed"})).unwrap();
    assert!(svg_text(&embedded).contains("data:image") && embedded["warnings"].to_string().contains("output as its preview"));
    let reply = s.execute("print.preview", &json!({})).unwrap();
    assert!(reply["warnings"].to_string().contains("linked image output as its preview"), "{reply}");
    write(&moved, &original);
    let verified = svg(&mut s);
    assert!(svg_text(&verified).contains(&href(&moved)), "a verified source also keeps its own href");
    assert!(verified["warnings"].as_array().is_none_or(Vec::is_empty), "{verified}");
    let changed = svg_text(&changed);
    assert!(changed.contains(&href(&moved)) && !changed.contains(&href(&old)), "{changed}");
}

#[test]
fn svg_link_export_warns_when_effects_rasterize_a_saved_image_preview() {
    let dir = Folder::new("svg-rasterized-preview");
    let photo = dir.file("photo.png");
    let original = png(600, 300, RED);
    write(&photo, &original);
    let mut s = session();
    let id = place(&mut s, &photo);
    let saved = dir.file("art.vectorcraft");
    save(&mut s, &saved);
    std::fs::remove_file(&photo).unwrap();
    open(&mut s, &saved);

    let export = |s: &mut Session, format| s.execute("document.serialize", &json!({"format": format, "images": "link"})).unwrap();
    let href = vectorcraft_svg::xml_escape(&photo);
    let warning = "linked image output as its preview";
    let direct = export(&mut s, "svg");
    assert!(svg_text(&direct).contains(&href));
    assert!(!direct["warnings"].to_string().contains(warning));
    assert!(direct["warnings"].to_string().contains("source that is missing or unreadable"));

    s.execute("effect.apply", &json!({"effect": "blur.radial", "ids": [id.0], "params": {"amount": 30, "quality": "draft"}})).unwrap();
    for format in ["svg", "svgz"] {
        let rasterized = export(&mut s, format);
        assert!(!svg_text(&rasterized).contains(&href));
        assert!(rasterized["linked"].as_array().is_some_and(|files| !files.is_empty()));
        let warnings = rasterized["warnings"].to_string();
        assert!(warnings.contains(warning), "{warnings}");
        assert!(!warnings.contains("source that is missing or unreadable"), "{warnings}");
    }
    write(&photo, &original);
    let recovered = export(&mut s, "svg");
    assert!(!svg_text(&recovered).contains(&href));
    assert!(!recovered["warnings"].to_string().contains(warning));
}

#[test]
fn svg_link_export_warns_only_for_previews_inside_a_rasterized_clip() {
    use craft_geom::Affine;
    use vectorcraft_doc::Node;

    let dir = Folder::new("svg-rasterized-clip-preview");
    let photo = dir.file("photo.png");
    write(&photo, &png(600, 300, RED));
    let mut s = session();
    let id = place(&mut s, &photo);
    let saved = dir.file("art.vectorcraft");
    save(&mut s, &saved);
    std::fs::remove_file(&photo).unwrap();
    open(&mut s, &saved);

    let rectangle = |s: &mut Session, x, y, width, height| {
        let reply = s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": width, "height": height})).unwrap();
        NodeId(reply["id"].as_u64().unwrap())
    };
    let clip = rectangle(&mut s, 0, 0, 40, 40);
    let mark = rectangle(&mut s, 10, 10, 10, 10);
    let original = bounds(&s, id);
    let mut group = NodeId(0);
    s.edit("Clip a vector and linked image", |d, _| {
        d.node_mut(id).unwrap().transform(Affine::translate((100.0 - original.x0, 20.0 - original.y0)), false);
        let children = vec![d.remove(clip)?, d.remove(mark)?, d.remove(id)?];
        group = d.alloc_id();
        d.insert(d.default_layer(), usize::MAX, Node::new(group, NodeKind::Group { children, clip: true }))?;
        Ok(())
    })
    .unwrap();
    s.execute("effect.apply", &json!({"effect": "rasterize", "ids": [group.0], "params": {}})).unwrap();

    for overlaps in [false, true] {
        if overlaps {
            s.edit("Move the linked image into the clip", |d, _| {
                d.node_mut(id).unwrap().transform(Affine::translate((-80.0, 0.0)), false);
                Ok(())
            })
            .unwrap();
        }
        let reply = s.execute("document.serialize", &json!({"format": "svg", "images": "link"})).unwrap();
        assert!(reply["linked"].as_array().is_some_and(|files| !files.is_empty()));
        assert_eq!(reply["warnings"].to_string().contains("linked image output as its preview"), overlaps, "{}", reply["warnings"]);
    }
}

#[test]
fn svg_link_export_warns_about_rasterized_previews_only_on_exported_artboards() {
    use craft_geom::{Rect, Vec2};

    let dir = Folder::new("svg-artboard-rasterized-preview");
    let photo = dir.file("photo.png");
    write(&photo, &png(600, 300, RED));
    let mut s = session();
    let id = place(&mut s, &photo);
    let saved = dir.file("art.vectorcraft");
    save(&mut s, &saved);
    std::fs::remove_file(&photo).unwrap();
    open(&mut s, &saved);
    s.execute("effect.apply", &json!({"effect": "blur.radial", "ids": [id.0], "params": {"amount": 30, "quality": "draft"}})).unwrap();
    s.edit("Add an artboard away from the effect", |doc, _| {
        let mut away = doc.artboards[0].clone();
        away.id = doc.next_artboard_id();
        away.name = "Separate Artboard".into();
        away.rect = Rect::new(0.0, 0.0, 100.0, 100.0) + Vec2::new(10_000.0, 0.0);
        doc.artboards.push(away);
        Ok(())
    })
    .unwrap();

    for format in ["svg", "svgz"] {
        for (board, expected) in [(0, true), (1, false)] {
            let reply = s.execute("document.serialize", &json!({"format": format, "images": "link", "artboards": [board]})).unwrap();
            assert_eq!(reply["linked"].as_array().is_some_and(|files| !files.is_empty()), expected);
            assert_eq!(reply["warnings"].to_string().contains("linked image output as its preview"), expected, "{}", reply["warnings"]);
        }
    }
}

#[test]
fn svg_link_export_warns_when_effects_rasterize_nested_image_previews() {
    let dir = Folder::new("svg-nested-rasterized-preview");
    let photo = dir.file("photo.png");
    let original = png(600, 300, RED);
    write(&photo, &original);
    let mut child = session();
    place(&mut child, &photo);
    let source = dir.file("child.vectorcraft");
    save(&mut child, &source);
    let mut parent = session();
    let placement = place(&mut parent, &source);
    let nested = dir.file("nested.vectorcraft");
    save(&mut parent, &nested);

    std::fs::remove_file(&photo).unwrap();
    let export = |s: &mut Session| s.execute("document.serialize", &json!({"format": "svg", "images": "link"})).unwrap();
    let warning = "linked image output as its preview";
    let mut outer = session();
    let outer_placement = place(&mut outer, &nested);
    for (s, id, stage) in [(&mut parent, placement, false), (&mut outer, outer_placement, true)] {
        assert!(s.doc().unwrap().doc.images.values().all(|blob| !blob.is_proxy()));
        let direct = export(s);
        assert!(svg_text(&direct).contains(&vectorcraft_svg::xml_escape(&photo)));
        assert!(!direct["warnings"].to_string().contains(warning));
        if stage {
            s.execute("effect.apply", &json!({"effect": "rasterize", "ids": [id.0]})).unwrap();
            s.execute("effect.apply", &json!({"effect": "distort.transform", "ids": [id.0], "params": {"moveH": 10}})).unwrap();
            let staged = export(s);
            assert!(staged["warnings"].to_string().contains(warning), "{}", staged["warnings"]);
            // The containing blur writes a new bitmap and consumes the staged one.
            let group = s
                .edit("Wrap staged image", |d, _| {
                    let child = d.remove(id)?;
                    let group = d.alloc_id();
                    d.insert(d.default_layer(), usize::MAX, vectorcraft_doc::Node::group(group, vec![child]))?;
                    Ok(group)
                })
                .unwrap();
            s.execute("effect.apply", &json!({"effect": "blur.radial", "ids": [group.0], "params": {"amount": 30, "quality": "draft"}})).unwrap();
        } else {
            s.execute("effect.apply", &json!({"effect": "blur.radial", "ids": [id.0], "params": {"amount": 30, "quality": "draft"}})).unwrap();
        }
        let baked = export(s);
        assert!(!svg_text(&baked).contains(&vectorcraft_svg::xml_escape(&photo)));
        assert!(baked["linked"].as_array().is_some_and(|files| !files.is_empty()));
        assert!(baked["warnings"].to_string().contains(warning), "{}", baked["warnings"]);
        write(&photo, &original);
        assert!(!export(s)["warnings"].to_string().contains(warning));
        std::fs::remove_file(&photo).unwrap();
    }
}

#[test]
fn svg_link_export_keeps_verified_relative_paths_in_placements() {
    let dir = Folder::new("svg-relative-links-in-placement");
    let a = dir.file("a.png");
    let b = dir.file("original/b.png");
    let child = dir.file("original/card.vectorcraft");
    let moved = dir.file("moved/card.vectorcraft");
    let relative = dir.file("moved/b.png");
    let pixels = png(600, 300, RED);
    write(&a, &pixels);
    write(&b, &pixels);
    let mut s = session();
    let first = place(&mut s, &a);
    let second = place(&mut s, &b);
    assert_eq!(image(&s, first).key, image(&s, second).key);
    save(&mut s, &child);
    write(&moved, &std::fs::read(&child).unwrap());
    std::fs::remove_file(&b).unwrap();

    let mut parent = session();
    place(&mut parent, &moved);
    let href = |path: &str| format!("xlink:href=\"{}\"", vectorcraft_svg::xml_escape(path));
    for (replacement, expected) in [(None, false), (Some(png(600, 300, BLUE)), false), (Some(pixels), true)] {
        if let Some(bytes) = replacement {
            write(&relative, &bytes);
        }
        let svg = svg_text(&parent.execute("document.serialize", &json!({"format": "svg", "images": "link"})).unwrap());
        assert!(svg.contains(&href(&a)), "{svg}");
        assert_eq!(svg.contains(&href(&relative)), expected, "{svg}");
        assert!(!svg.contains(&href(&b)), "{svg}");
    }
}

#[test]
fn svg_link_export_reports_nested_placed_previews_only_when_rasterized_and_written() {
    let dir = Folder::new("svg-rasterized-nested-placement-preview");
    let leaf = dir.file("leaf.vectorcraft");
    let card = dir.file("card.vectorcraft");
    let mut child = session();
    child.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 100, "height": 100})).unwrap();
    save(&mut child, &leaf);
    let leaf_bytes = std::fs::read(&leaf).unwrap();
    let mut inner = session();
    place(&mut inner, &leaf);
    save(&mut inner, &card);

    let mut outer = session();
    let id = place(&mut outer, &card);
    outer.execute("effect.apply", &json!({"effect": "rasterize", "ids": [id.0]})).unwrap();
    let export = |s: &mut Session| s.execute("document.serialize", &json!({"format": "svg", "images": "link"})).unwrap();
    let warning = "placed document output as its preview";
    assert!(!export(&mut outer)["warnings"].to_string().contains(warning));
    std::fs::remove_file(&leaf).unwrap();
    let baked = export(&mut outer);
    assert!(baked["linked"].as_array().is_some_and(|files| !files.is_empty()));
    assert!(baked["warnings"].to_string().contains(warning), "{}", baked["warnings"]);
    outer
        .edit("Hide the rasterized placement", |d, _| {
            d.node_mut(id).unwrap().visible = false;
            Ok(())
        })
        .unwrap();
    assert!(!export(&mut outer)["warnings"].to_string().contains(warning));
    write(&leaf, &leaf_bytes);
}

#[test]
fn svg_link_export_reports_a_saved_preview_beside_unreadable_placed_bytes() {
    let dir = Folder::new("svg-rasterized-held-placement-preview");
    let source = dir.file("drawing.vectorcraft");
    let mut child = session();
    child.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 100, "height": 100})).unwrap();
    save(&mut child, &source);

    let mut s = session();
    let id = place(&mut s, &source);
    s.execute("effect.apply", &json!({"effect": "rasterize", "ids": [id.0]})).unwrap();
    let params = json!({"format": "svg", "images": "link"});
    let warning = "placed document output as its preview";
    assert!(!s.execute("document.serialize", &params).unwrap()["warnings"].to_string().contains(warning));

    std::fs::remove_file(&source).unwrap();
    s.edit("Damage the held placed artwork", |d, _| {
        let NodeKind::PlacedDocument(p) = &d.node(id).unwrap().kind else { panic!("expected a placed document") };
        let key = p.key.clone();
        let blob = d.images.get_mut(&key).unwrap();
        assert!(blob.proxy.is_some() && !blob.is_proxy());
        blob.bytes = std::sync::Arc::new(b"invalid placed document".to_vec());
        Ok(())
    })
    .unwrap();
    let baked = s.execute("document.serialize", &params).unwrap();
    assert!(baked["linked"].as_array().is_some_and(|files| !files.is_empty()));
    assert!(baked["warnings"].to_string().contains(warning), "{}", baked["warnings"]);
}

#[test]
fn svg_link_export_checks_the_pixels_shown_by_a_color_mask() {
    let dir = Folder::new("svg-rasterized-color-mask-preview");
    let photo = dir.file("photo.png");
    let saved = dir.file("card.vectorcraft");
    let mut pixels = image::RgbImage::from_pixel(600, 300, image::Rgb(RED));
    for (x, _, pixel) in pixels.enumerate_pixels_mut() {
        if x >= 300 {
            *pixel = image::Rgb([255; 3]);
        }
    }
    pixels.save(&photo).unwrap();
    let mut s = session();
    let id = place(&mut s, &photo);
    s.execute("addon.image.colorMask", &json!({"background": "colors", "colors": "#ffffff", "contiguous": false, "tolerance": 0, "softness": 0}))
        .unwrap();
    let group = s
        .edit("Group the Color Mask image", |d, _| {
            let child = d.remove(id)?;
            let group = d.alloc_id();
            d.insert(d.default_layer(), usize::MAX, vectorcraft_doc::Node::group(group, vec![child]))?;
            Ok(group)
        })
        .unwrap();
    s.execute("effect.apply", &json!({"effect": "rasterize", "ids": [group.0]})).unwrap();
    save(&mut s, &saved);
    std::fs::remove_file(&photo).unwrap();
    open(&mut s, &saved);
    let d = &s.doc().unwrap().doc;
    let original = image(&s, id);
    assert!(d.images[&original.key].is_proxy());
    let shown = d.shown_image(d.node(id).unwrap(), &original);
    assert!(shown.link.is_none() && !d.images[&shown.key].is_proxy());

    let export = |s: &mut Session| s.execute("document.serialize", &json!({"format": "svg", "images": "link"})).unwrap();
    let warning = "linked image output as its preview";
    let masked = export(&mut s);
    assert!(masked["linked"].as_array().is_some_and(|files| !files.is_empty()));
    assert!(!masked["warnings"].to_string().contains(warning), "{}", masked["warnings"]);
    s.edit("Remove the Color Mask", |d, _| {
        d.node_mut(id).unwrap().extras_mut().color_mask = None;
        Ok(())
    })
    .unwrap();
    assert!(export(&mut s)["warnings"].to_string().contains(warning));
}

#[test]
fn svg_link_export_warns_when_effects_rasterize_a_zero_opacity_knockout() {
    use vectorcraft_doc::{Knockout, Node, NodeId};

    let dir = Folder::new("svg-rasterized-knockout-preview");
    let photo = dir.file("photo.png");
    let original = png(600, 300, RED);
    write(&photo, &original);
    let mut s = session();
    let below = s.execute("shape.rectangle", &json!({"x": 190, "y": 140, "width": 30, "height": 30})).unwrap()["id"].as_u64().unwrap();
    let id = place(&mut s, &photo);
    let saved = dir.file("art.vectorcraft");
    save(&mut s, &saved);
    std::fs::remove_file(&photo).unwrap();
    open(&mut s, &saved);
    s.edit("Use the linked image as a knockout shape", |d, _| {
        let below = d.remove(NodeId(below))?;
        let mut upper = d.remove(id)?;
        std::sync::Arc::make_mut(&mut upper).opacity = 0.0;
        let mut group = Node::group(d.alloc_id(), vec![below, upper]);
        group.knockout = Knockout::On;
        d.insert(d.default_layer(), usize::MAX, group)?;
        Ok(())
    })
    .unwrap();
    let export = |s: &mut Session| s.execute("document.serialize", &json!({"format": "svg", "images": "link"})).unwrap();
    let warning = "linked image output as its preview";
    assert!(!export(&mut s)["warnings"].to_string().contains(warning));
    s.execute("effect.apply", &json!({"effect": "blur.radial", "ids": [id.0], "params": {"amount": 30, "quality": "draft"}})).unwrap();
    let baked = export(&mut s);
    let svg = svg_text(&baked);
    assert!(svg.contains("knockout-art") && !svg.contains(&vectorcraft_svg::xml_escape(&photo)), "{svg}");
    assert!(baked["linked"].as_array().is_some_and(|files| !files.is_empty()));
    assert!(baked["warnings"].to_string().contains(warning), "{}", baked["warnings"]);
    write(&photo, &original);
    assert!(!export(&mut s)["warnings"].to_string().contains(warning));
}

#[test]
fn svg_link_export_warns_when_colorizing_a_saved_image_preview() {
    let dir = Folder::new("svg-colorized-preview");
    let photo = dir.file("gray.png");
    let mut original = std::io::Cursor::new(Vec::new());
    image::GrayImage::from_fn(600, 300, |x, _| image::Luma([(x % 256) as u8])).write_to(&mut original, image::ImageFormat::Png).unwrap();
    write(&photo, original.get_ref());
    let mut s = session();
    let id = place(&mut s, &photo);
    s.execute("paint.setFill", &json!({"ids": [id.0], "color": "#ff0000"})).unwrap();
    let saved = dir.file("art.vectorcraft");
    save(&mut s, &saved);
    std::fs::remove_file(&photo).unwrap();
    open(&mut s, &saved);
    let export = |s: &mut Session| s.execute("document.serialize", &json!({"format": "svg", "images": "link"})).unwrap();
    let missing = export(&mut s);
    assert!(!svg_text(&missing).contains(&vectorcraft_svg::xml_escape(&photo)));
    let warning = "colorizes a linked image using its saved preview";
    assert!(missing["warnings"].to_string().contains(warning), "{}", missing["warnings"]);
    write(&photo, original.get_ref());
    assert!(!export(&mut s)["warnings"].to_string().contains(warning));
}

/// The file two `links.relink` calls point images at, read ahead of them, is the one both use, also
/// where one of them copies it: the file holds something else by then. Once the read is dropped, the
/// command reads the file.
#[test]
fn a_file_read_ahead_of_relinks_is_not_read_again() {
    let dir = Folder::new("relink-ahead");
    let (first, other) = (dir.file("photo.png"), dir.file("new/blue.png"));
    write(&first, &png(40, 20, RED));
    let blue = png(30, 30, BLUE);
    write(&other, &blue);
    let mut s = session();
    let ids = [place(&mut s, &first), place(&mut s, &first)];
    std::fs::create_dir(dir.file("doc")).unwrap();
    save(&mut s, &dir.file("doc/art.vectorcraft"));
    let calls = [json!({"ids": [ids[0].0], "path": other}), json!({"ids": [ids[1].0], "path": other, "copy": true})];
    let job = s.prepare_relink(&calls).unwrap();
    assert_eq!((job.name().as_str(), job.calls().len()), ("blue.png", 2));
    let read = job.read().unwrap();
    write(&other, b"no picture");
    s.hand_in_relink(Some(read));
    for (id, call) in ids.iter().zip(&calls) {
        let r = s.execute("links.relink", call).unwrap();
        assert_eq!(r["relinked"], json!([id.0]));
        let im = image(&s, *id);
        assert_eq!((im.width, im.height), (30, 30));
        assert!(*s.doc().unwrap().doc.images[&im.key].bytes == blue, "the pixels that were read");
    }
    let copy = image(&s, ids[1]).link.unwrap().path;
    assert!(copy != other && std::fs::read(&copy).unwrap() == blue, "{copy}");
    s.hand_in_relink(None);
    let e = s.execute("links.relink", &calls[0]).unwrap_err().to_string();
    assert!(e.contains("blue.png"), "{e}");
}

/// The command reports an open or decode failure from the read ahead even if the file is replaced
/// before decoding again with the current color settings.
#[test]
fn a_file_that_could_not_be_read_ahead_is_reported_by_the_relink() {
    let dir = Folder::new("relink-ahead-broken");
    let (first, other) = (dir.file("photo.png"), dir.file("other.png"));
    write(&first, &png(40, 20, RED));
    for broken in [false, true] {
        if broken {
            write(&other, b"no picture");
        }
        let mut s = session();
        let id = place(&mut s, &first);
        let call = json!({"ids": [id.0], "path": other});
        let read = s.prepare_relink(std::slice::from_ref(&call)).unwrap().read().unwrap();
        write(&other, &png(30, 30, BLUE));
        let now = vectorcraft_engine::cmd::fileio::ImagePolicies::of(&s.doc().unwrap().doc);
        s.hand_in_relink(Some(read.with_policies(now).unwrap()));
        let e = s.execute("links.relink", &call).unwrap_err().to_string();
        assert!(e.contains("other.png"), "{e}");
        assert_eq!(image(&s, id).link.unwrap().path, first);
        s.hand_in_relink(None);
        s.execute("links.relink", &call).unwrap();
        assert_eq!(image(&s, id).link.unwrap().path, other);
    }
}

/// After the files were read, a call runs with the params it was given while they name the same
/// images, and otherwise for those of its images that are left.
#[test]
fn a_relink_read_ahead_goes_to_the_images_that_are_left() {
    let dir = Folder::new("relink-ahead-left");
    let (first, other) = (dir.file("photo.png"), dir.file("new/blue.png"));
    write(&first, &png(40, 20, RED));
    write(&other, &png(30, 30, BLUE));
    let mut s = session();
    let [a, b] = [place(&mut s, &first), place(&mut s, &first)].map(|id| id.0);
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    let each = |rows: &[u64]| {
        let paths: Vec<Value> = rows.iter().map(|id| json!({"ids": [id], "path": if *id == a { &other } else { &first }})).collect();
        json!({"scope": "each", "paths": paths})
    };
    let calls = [json!({"ids": [a, b], "path": other}), json!({"path": other}), each(&[a, b]), json!({"ids": [b], "path": other})];
    let given = s.prepare_relink(&calls).unwrap().calls().to_vec();
    let left = |s: &Session| given.iter().map(|call| s.relink_left(call, &Default::default())).collect::<Vec<_>>();
    assert_eq!(left(&s), calls.clone().map(Some));
    // The call without ids took the selected images.
    s.execute("select.set", &json!({"ids": [a]})).unwrap();
    assert_eq!(left(&s)[1], Some(json!({"scope": "each", "paths": [{"ids": [a, b], "path": other}]})));
    // Once `b` is deleted, the selected image is the one that is left of the call without ids.
    s.execute("edit.clear", &json!({"ids": [b]})).unwrap();
    assert_eq!(left(&s), [Some(each(&[a])), Some(calls[1].clone()), Some(each(&[a])), None]);
}

/// Relink of All Instances whose files were read keeps to the instances it had: one of them is
/// relinked after the image it was given for was deleted, and an image that links to the file only
/// since then keeps its link.
#[test]
fn a_relink_of_all_instances_read_ahead_keeps_its_instances() {
    let dir = Folder::new("relink-ahead-all");
    let (first, second, other) = (dir.file("photo.png"), dir.file("second.png"), dir.file("other.png"));
    write(&first, &png(40, 20, RED));
    write(&second, &png(20, 20, RED));
    write(&other, &png(30, 30, BLUE));
    let mut s = session();
    let [given, instance, late] = [&first, &first, &second].map(|path| place(&mut s, path));
    let call = json!({"ids": [given.0], "path": other, "scope": "all"});
    let job = s.prepare_relink(std::slice::from_ref(&call)).unwrap();
    let calls = job.calls().to_vec();
    let read = job.read().unwrap();
    s.execute("edit.clear", &json!({"ids": [given.0]})).unwrap();
    s.execute("links.relink", &json!({"ids": [late.0], "path": first})).unwrap();
    let left = s.relink_left(&calls[0], &Default::default()).unwrap();
    s.hand_in_relink(Some(read));
    assert_eq!(s.execute("links.relink", &left).unwrap()["relinked"], json!([instance.0]));
    assert_eq!(image(&s, late).link.unwrap().path, first);
}

#[test]
fn a_folder_relink_read_ahead_reports_missing_files_after_an_image_is_deleted() {
    let dir = Folder::new("relink-ahead-folder");
    let (first, second, third) = (dir.file("a.png"), dir.file("b.png"), dir.file("c.png"));
    for path in [&first, &second, &third] {
        write(path, &png(40, 20, RED));
    }
    let replacement = dir.file("found/a.png");
    write(&replacement, &png(30, 30, BLUE));
    let folder = std::path::Path::new(&replacement).parent().unwrap();
    let mut s = session();
    let [a, b, c] = [&first, &second, &third].map(|path| place(&mut s, path).0);
    let call = json!({"ids": [a, b, c], "folder": folder});
    let job = s.prepare_relink(&[call]).unwrap();
    let calls = job.calls().to_vec();
    let read = job.read().unwrap();
    s.execute("edit.clear", &json!({"ids": [b]})).unwrap();
    s.hand_in_relink(Some(read));
    let left = s.relink_left(&calls[0], &Default::default()).unwrap();
    assert_eq!(left, json!({"ids": [a, c], "folder": folder}));
    let reply = s.execute("links.relink", &left).unwrap();
    assert_eq!(reply, json!({"relinked": [a], "notFound": ["c.png"]}));
    assert_eq!(image(&s, NodeId(a)).link.unwrap().path, replacement);
}

#[test]
fn a_folder_relink_uses_the_matches_from_before_the_read() {
    let dir = Folder::new("relink-ahead-folder-matches");
    let names = ["a.png", "b.png", "c.png", "d.png"];
    let sources = names.map(|name| dir.file(name));
    let replacements = names.map(|name| dir.file(&format!("found/{name}")));
    let folder = std::path::Path::new(&replacements[0]).parent().unwrap();
    let red = png(40, 20, RED);
    let blue = png(30, 30, BLUE);
    for path in &sources {
        write(path, &red);
    }
    for path in &replacements[..2] {
        write(path, &blue);
    }
    let mut s = session();
    let [a, b, c, d] = sources.each_ref().map(|path| place(&mut s, path).0);
    let params = json!({"ids": [a, b, c], "folder": folder});
    let job = s.prepare_relink(std::slice::from_ref(&params)).unwrap();
    let call = job.calls()[0].clone();
    let read = job.read().unwrap();
    std::fs::remove_file(&replacements[1]).unwrap();
    for path in &replacements[2..] {
        write(path, &blue);
    }
    s.hand_in_relink(Some(read));
    let left = s.relink_left(&call, &Default::default()).unwrap();
    assert_eq!(left, params);
    assert_eq!(s.execute("links.relink", &left).unwrap(), json!({"relinked": [a, b], "notFound": ["c.png"]}));
    for (id, path) in [(a, &replacements[0]), (b, &replacements[1]), (c, &sources[2])] {
        assert_eq!(&image(&s, NodeId(id)).link.unwrap().path, path);
    }
    let uncovered = json!({"ids": [d], "folder": folder});
    assert_eq!(s.execute("links.relink", &uncovered).unwrap(), json!({"relinked": [d], "notFound": []}));
    assert_eq!(image(&s, NodeId(d)).link.unwrap().path, replacements[3]);
}

#[test]
fn a_folder_relink_read_ahead_keeps_the_prepared_file_after_a_link_changes_name() {
    let dir = Folder::new("relink-ahead-folder-renamed");
    let (first, prepared, other) = (dir.file("a.png"), dir.file("found/a.png"), dir.file("found/b.png"));
    write(&first, &png(40, 20, RED));
    write(&prepared, &png(30, 30, BLUE));
    write(&other, &png(20, 20, RED));
    let folder = std::path::Path::new(&prepared).parent().unwrap();
    let mut s = session();
    let id = place(&mut s, &first);
    let job = s.prepare_relink(&[json!({"ids": [id.0], "folder": folder})]).unwrap();
    let call = job.calls()[0].clone();
    let read = job.read().unwrap();
    s.execute("links.relink", &json!({"ids": [id.0], "path": other})).unwrap();
    assert_eq!(link_path(&s, id), other);

    s.hand_in_relink(Some(read));
    let left = s.relink_left(&call, &Default::default()).unwrap();
    assert_eq!(s.execute("links.relink", &left).unwrap(), json!({"relinked": [id.0], "notFound": []}));
    assert_eq!(link_path(&s, id), prepared);
}

#[test]
fn a_missing_in_folder_relink_read_ahead_reports_missing_names_after_a_given_image_is_deleted() {
    let dir = Folder::new("relink-ahead-missing-in-folder");
    let sources = ["a.png", "b.png", "c.png", "d.png"].map(|name| dir.file(name));
    let mut s = session();
    let [given, deleted, found, missing] = sources.each_ref().map(|path| {
        write(path, &png(40, 20, RED));
        place(&mut s, path)
    });
    let doc = dir.file("art.vectorcraft");
    save(&mut s, &doc);
    for path in &sources {
        std::fs::remove_file(path).unwrap();
    }
    open(&mut s, &doc);
    let (chosen, matched) = (dir.file("found/chosen.png"), dir.file("found/c.png"));
    write(&chosen, &png(30, 30, BLUE));
    write(&matched, &png(20, 20, BLUE));
    let params = json!({"ids": [given.0, deleted.0], "path": chosen, "scope": "missingInFolder"});
    let job = s.prepare_relink(&[params]).unwrap();
    let call = job.calls()[0].clone();
    let read = job.read().unwrap();
    s.execute("edit.clear", &json!({"ids": [deleted.0]})).unwrap();
    // A file that appears in the folder after it was searched is not one of those that were read.
    write(&dir.file("found/d.png"), &png(20, 20, BLUE));

    s.hand_in_relink(Some(read));
    let left = s.relink_left(&call, &Default::default()).unwrap();
    assert_eq!(s.execute("links.relink", &left).unwrap(), json!({"relinked": [given.0, found.0], "notFound": ["d.png"]}));
    assert_eq!((link_path(&s, given), link_path(&s, found), link_path(&s, missing)), (chosen, matched, sources[3].clone()));
}

/// The changed file read ahead of `links.update` is the one the command shows, although the file holds
/// something else by then. Once the read is used, the command reads the file, which is no picture.
#[test]
fn a_file_read_ahead_of_an_update_is_not_read_again() {
    let dir = Folder::new("update-ahead");
    let photo = dir.file("photo.png");
    let blue = png(30, 30, BLUE);
    for given in [true, false] {
        write(&photo, &png(40, 20, RED));
        let mut s = session();
        let id = place(&mut s, &photo);
        let call = if given { json!({"ids": [id.0]}) } else { json!({}) };
        write(&photo, &blue);
        let job = s.prepare_update(&call).unwrap();
        assert_eq!(job.name(), "photo.png");
        let read = job.read().unwrap();
        write(&photo, b"no picture");
        s.hand_in_update(Some(read));
        let r = s.execute("links.update", &call).unwrap();
        assert_eq!((&r["updated"], &r["missing"]), (&json!([id.0]), &json!([])), "{call}");
        let im = image(&s, id);
        assert_eq!((im.width, im.height), (30, 30), "{call}");
        assert!(*s.doc().unwrap().doc.images[&im.key].bytes == blue, "{call}: the pixels that were read");
        let r = s.execute("links.update", &call).unwrap();
        assert_eq!((&r["updated"], &r["missing"]), (&json!([]), &json!([id.0])), "{call}");
    }
}

/// Given objects with `changedOnly`, `links.update` reads the files that a call without `ids` reads: the changed ones and
/// those of images that show their preview. It makes no undo step when none of them is read.
#[test]
fn an_update_of_changed_files_leaves_the_unchanged_ones_given_to_it() {
    let dir = Folder::new("update-changed-only");
    let [changed, kept, gone] = [("changed.png", 40), ("kept.png", 50), ("gone.png", 60)].map(|(name, width)| {
        let path = dir.file(name);
        write(&path, &png(width, 20, RED));
        path
    });
    let mut s = session();
    let [a, b, c] = [&changed, &kept, &gone].map(|path| place(&mut s, path).0);
    let steps = |s: &Session| s.doc().unwrap().history.undo.len();
    let before = steps(&s);
    let r = s.execute("links.update", &json!({"ids": [a, b, c], "changedOnly": true})).unwrap();
    assert_eq!((r, steps(&s)), (json!({"updated": [], "missing": []}), before));

    write(&changed, &png(30, 30, BLUE));
    std::fs::remove_file(&gone).unwrap();
    let r = s.execute("links.update", &json!({"ids": [b, c], "changedOnly": true})).unwrap();
    assert_eq!((r, steps(&s)), (json!({"updated": [], "missing": [c]}), before), "only the objects given");
    let r = s.execute("links.update", &json!({"ids": [a, b, c], "changedOnly": true})).unwrap();
    assert_eq!((r, steps(&s)), (json!({"updated": [a], "missing": [c]}), before + 1));
    assert_eq!(image(&s, NodeId(a)).width, 30);

    // With false, each file given is read, as in a call without it.
    for params in [json!({"ids": [b]}), json!({"ids": [b], "changedOnly": false})] {
        assert_eq!(s.execute("links.update", &params).unwrap()["updated"], json!([b]), "{params}");
    }
    for wrong in [json!(null), json!("yes")] {
        let refused = s.execute("links.update", &json!({"ids": [b], "changedOnly": wrong})).unwrap_err().to_string();
        assert!(refused.contains("`changedOnly` must be true or false"), "{refused}");
    }

    // In a document that was opened without the file, the image shows the preview that the document saved.
    let poster = dir.file("poster.vectorcraft");
    write(&kept, &png(600, 300, RED));
    s.execute("links.update", &json!({"ids": [b]})).unwrap();
    save(&mut s, &poster);
    std::fs::remove_file(&kept).unwrap();
    open(&mut s, &poster);
    assert!(shows_preview(&s, b));
    write(&kept, &png(600, 300, RED));
    let r = s.execute("links.update", &json!({"ids": [b], "changedOnly": true})).unwrap();
    assert_eq!((&r["updated"], shows_preview(&s, b)), (&json!([b]), false));
}

/// Whether image `id` shows the preview that the document saved, in place of its file.
fn shows_preview(s: &Session, id: u64) -> bool {
    s.doc().unwrap().doc.images[&image(s, NodeId(id)).key].is_proxy()
}

/// A file that was missing when it was read ahead is reported missing, although it is there again by
/// then, and an unchanged one is updated only when its image is given without `changedOnly`. What was read ahead for
/// one of these calls is not used for the other.
#[test]
fn an_update_reports_what_the_read_ahead_found() {
    let dir = Folder::new("update-ahead-missing");
    let [gone, kept] = ["gone.png", "kept.png"].map(|name| dir.file(name));
    write(&gone, &png(40, 20, RED));
    write(&kept, &png(40, 20, BLUE));
    let mut s = session();
    let [a, b] = [place(&mut s, &gone).0, place(&mut s, &kept).0];
    let (given, changed_only) = (json!({"ids": [a, b]}), json!({"ids": [a, b], "changedOnly": true}));
    for (call, updated) in [(&json!({}), json!([])), (&given, json!([b])), (&changed_only, json!([]))] {
        std::fs::remove_file(&gone).unwrap();
        let job = s.prepare_update(call).unwrap();
        assert_eq!(job.name(), "2 files");
        let read = job.read().unwrap();
        write(&gone, &png(40, 20, RED));
        s.hand_in_update(Some(read));
        let r = s.execute("links.update", call).unwrap();
        assert_eq!((&r["updated"], &r["missing"]), (&updated, &json!([a])), "{call}");
    }
    // Both files are there now and unchanged.
    for (ahead, call, updated) in [(&changed_only, &given, json!([a, b])), (&given, &changed_only, json!([]))] {
        let read = s.prepare_update(ahead).unwrap().read().unwrap();
        s.hand_in_update(Some(read));
        let r = s.execute("links.update", call).unwrap();
        assert_eq!((&r["updated"], &r["missing"]), (&updated, &json!([])), "{call}, read ahead for {ahead}");
    }
}

/// Two images of one stored path whose relative paths lead to different files are each given the file
/// found when they were read ahead, although a file is at the stored path again by then.
#[test]
fn an_update_uses_the_places_its_read_ahead_found() {
    let dir = Folder::new("update-ahead-places");
    let photo = dir.file("gone/photo.png");
    write(&photo, &png(40, 20, RED));
    let mut s = session();
    place(&mut s, &photo);
    place(&mut s, &photo);
    let mut d = Document::clone(&s.doc().unwrap().doc);
    let mut relatives = ["a/photo.png", "b/photo.png"].into_iter();
    d.update_links(|l| l.relative = relatives.next().map(String::from));
    let poster = dir.file("poster.vectorcraft");
    write(&poster, &vectorcraft_format::save_file(&d));
    let r = open(&mut s, &poster);
    assert_eq!((&r["missingLinks"], &r["modifiedLinks"]), (&json!([]), &json!([])), "{r}");

    std::fs::remove_file(&photo).unwrap();
    write(&dir.file("a/photo.png"), &png(30, 30, BLUE));
    write(&dir.file("b/photo.png"), &png(60, 30, RED));
    let read = s.prepare_update(&json!({})).unwrap().read().unwrap();
    write(&photo, &png(10, 10, BLUE));
    assert!(read.again(s.doc().unwrap()).is_none(), "the document is unchanged");
    s.hand_in_update(Some(read));
    let r = s.execute("links.update", &json!({})).unwrap();
    assert_eq!((r["updated"].as_array().unwrap().len(), &r["missing"]), (2, &json!([])), "{r}");
    let mut shown = vec![];
    s.doc().unwrap().doc.visit_images(|_, im| shown.push((PathBuf::from(&im.link.as_ref().unwrap().path), im.width)));
    shown.sort();
    assert_eq!(shown, [(PathBuf::from(dir.file("a/photo.png")), 30), (PathBuf::from(dir.file("b/photo.png")), 60)]);
}

/// A color change retries reads for targets that still have their links. Given an earlier read,
/// the command still reads a relinked target's current file.
#[test]
fn an_update_read_retries_only_targets_that_keep_their_links() {
    if !super::in_own_process("tests::links::an_update_read_retries_only_targets_that_keep_their_links") {
        return;
    }
    let dir = Folder::new("update-ahead-again");
    let (first, other) = (dir.file("photo.png"), dir.file("other.png"));
    write(&first, &png(40, 20, RED));
    write(&other, &png(30, 30, BLUE));
    let mut s = session();
    let id = place(&mut s, &first);
    let call = json!({"ids": [id.0]});
    let read = s.prepare_update(&call).unwrap().read().unwrap();
    assert!(read.again(s.doc().unwrap()).is_none(), "nothing changed");

    s.execute("edit.assignProfile", &json!({"rgb": vectorcraft_color::cms::WIDE_GAMUT_RGB})).unwrap();
    let read = read.again(s.doc().unwrap()).expect("other color settings").read().unwrap();
    assert!(read.again(s.doc().unwrap()).is_none(), "it was read for them");

    let kept = dir.file("kept.png");
    write(&kept, &png(40, 20, RED));
    let kept_id = place(&mut s, &kept);
    let both = s.prepare_update(&json!({"ids": [id.0, kept_id.0]})).unwrap().read().unwrap();

    s.execute("links.relink", &json!({"ids": [id.0], "path": other})).unwrap();
    assert!(read.again(s.doc().unwrap()).is_none(), "the only target has another link");
    assert!(both.again(s.doc().unwrap()).is_none(), "the remaining read still holds");
    s.hand_in_update(Some(read));
    let r = s.execute("links.update", &call).unwrap();
    assert_eq!(r["updated"], json!([id.0]));
    let im = image(&s, id);
    assert_eq!((im.link.unwrap().path, im.width), (other.clone(), 30));

    // The update found the image as the relink left it, so the last step is the relink's.
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.assignProfile", &json!({"rgb": vectorcraft_color::cms::SRGB})).unwrap();
    s.execute("links.relink", &json!({"ids": [id.0], "path": other})).unwrap();
    let retry = both.again(s.doc().unwrap()).expect("other color settings for the remaining target");
    assert_eq!(retry.name(), "kept.png");
    let read = retry.read().unwrap();

    s.execute("edit.undo", &json!({})).unwrap();
    let retry = read.again(s.doc().unwrap()).expect("the original link is restored");
    assert_eq!(retry.name(), "2 files");
    assert!(retry.read().unwrap().again(s.doc().unwrap()).is_none());
}

/// The file of a linked image that has no pixels in the document is read ahead of `links.embed`, also
/// under color policies that change no image: the file is gone when the image is embedded.
#[test]
fn the_file_of_an_image_without_pixels_is_read_ahead_of_an_embed() {
    let dir = Folder::new("embed-ahead-without-pixels");
    let photo = dir.file("photo.png");
    let bytes = png(40, 20, RED);
    write(&photo, &bytes);
    let mut s = session();
    let id = place(&mut s, &photo);
    without_pixels(&mut s, id);
    let of = json!({"ids": [id.0]});
    let read = s.prepare_embed(&of).unwrap().read().unwrap();
    std::fs::remove_file(&photo).unwrap();
    s.hand_in_embed(Some(read));
    let r = s.execute("links.embed", &of).unwrap();
    assert_eq!((&r["embedded"], &r["missing"]), (&json!([id.0]), &json!([])));
    let im = image(&s, id);
    assert!(im.link.is_none() && *s.doc().unwrap().doc.images[&im.key].bytes == bytes, "the file's bytes");
}
