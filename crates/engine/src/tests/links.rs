//! Linked images: what a link records, the preview saved in place of the pixels, finding files
//! that moved, missing and modified files (`document.open`, `links.check`, `links.update`,
//! `links.relink`).

use std::path::{Path, PathBuf};

use craft_geom::Rect;
use serde_json::{Value, json};
use vectorcraft_doc::{Document, ImageObject, NodeKind};

use crate::*;

include!("support/shared/links.rs");

#[test]
fn placed_document_metadata_does_not_probe_changed_files() {
    use crate::cmd::fileio::touched;
    use vectorcraft_testkit::pdf::{PdfPage, pdf};

    let dir = Folder::new("placed-document-metadata");
    let path = dir.file("flyer.pdf");
    write(&path, &pdf(&[PdfPage::new(100.0, 50.0, "0 g 0 0 100 50 re f")], None));
    let mut s = session();
    let id = s.execute("file.place", &json!({"path": path, "link": true})).unwrap()["ids"][0].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    write(&path, b"The source PDF changed after it was placed.");

    let reads_source = |seen: &[String]| seen.iter().any(|read| Path::new(read) == Path::new(&path));
    for params in [json!({"id": id}), json!({"id": id, "metadataOnly": false})] {
        let (checked, seen) = touched(|| s.execute("links.info", &params).unwrap());
        assert_eq!(checked["status"], "modified");
        assert!(reads_source(&seen), "normal Link Info reads the changed source: {seen:?}");
    }

    for params in [json!({"id": id, "metadataOnly": true}), json!({"metadataOnly": true})] {
        let (info, seen) = touched(|| s.execute("links.info", &params).unwrap());
        assert!(!reads_source(&seen), "stored metadata must not read the changed source: {seen:?}");
        assert_eq!(info["id"], id);
        assert_eq!((info["fileName"].as_str(), info["format"].as_str()), (Some("flyer.pdf"), Some("PDF")));
        assert_eq!(info["page"], 1);
        for field in ["status", "path", "link", "location", "fileSize", "modified", "created"] {
            assert!(info.get(field).is_none(), "{field}: {info}");
        }
    }
    for value in [Value::Null, json!(0), json!("true"), json!([]), json!({})] {
        let (result, seen) = touched(|| s.execute("links.info", &json!({"id": id, "metadataOnly": value})));
        assert!(result.is_err());
        assert!(!reads_source(&seen), "an invalid flag must not read the source: {seen:?}");
    }
    let image = dir.file("picture.png");
    write(&image, &png(8, 8, RED));
    let image = place(&mut s, &image);
    assert!(s.execute("links.info", &json!({"id": image.0, "metadataOnly": true})).is_err());
}

/// With copy, for a document whose path has no folder: outside the read roots the error does not
/// name the path, and without roots it names it whole.
#[test]
fn relink_with_copy_names_a_document_path_without_a_folder_as_the_request_may_see_it() {
    use crate::file_access::{AutomationRoots, confine};

    let dir = Folder::new("relink-copy-no-folder");
    let mut s = session();
    s.doc_mut().unwrap().path = Some("/".into());
    let p = json!({"path": dir.file("x.png"), "copy": true});
    let roots = AutomationRoots::new(&[dir.0.as_path()], &[dir.0.as_path()]).unwrap();
    let e = confine(roots.as_ref(), || s.execute("links.relink", &p)).unwrap_err().to_string();
    assert_eq!(e, "invalid parameters for `links.relink`: a file or folder outside the read roots has no folder");
    let whole = s.execute("links.relink", &p).unwrap_err().to_string();
    let doc = crate::cmd::fileio::absolute_path("/");
    assert_eq!(whole, format!("invalid parameters for `links.relink`: {doc} has no folder"));
}

/// With Low Resolution Proxy on, export reads the linked EPS file's full pixels, not the preview.
#[test]
fn low_res_proxy_eps_export_uses_full_resolution_from_the_linked_file() {
    let dir = Folder::new("eps-proxy-export");
    let pic = dir.file("photo.eps");
    write(&pic, &png(600, 300, RED));
    let mut s = session();
    let id = place(&mut s, &pic);
    let doc_path = dir.file("poster.vectorcraft");
    save(&mut s, &doc_path);
    s.execute("prefs.set", &json!({"key": "lowResProxyEps", "value": true})).unwrap();
    let r = open(&mut s, &doc_path);
    assert_eq!((r["modifiedLinks"].clone(), r["updatedLinks"].clone()), (json!([]), json!([])), "{r}");
    let key = image(&s, id).key;
    assert!(s.doc().unwrap().doc.images[&key].is_proxy());
    let doc = &s.doc().unwrap().doc;
    let (full, warnings) = cmd::links::full_linked_images(doc, doc, Default::default());
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(!full.images[&key].is_proxy());
    let dim = craft_image_codecs::decode(full.images[&key].bytes.as_ref()).unwrap().dimensions();
    assert_eq!(dim, (600, 300));
    let png_out = s.execute("document.export", &json!({"format": "png"})).unwrap();
    let bytes = vectorcraft_format::base64_decode(png_out["dataBase64"].as_str().unwrap()).unwrap();
    let rendered = craft_image_codecs::decode(&bytes)
        .map(|__cimg| {
            let (__w, __h) = __cimg.dimensions();
            match (__cimg.layout(), __cimg.sample_type()) {
                (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                _ => image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(__w, __h, __cimg.to_rgba8()).unwrap()),
            }
        })
        .unwrap();
    assert!(rendered.width() >= 400 && rendered.height() >= 300);
    assert!(near(centre_colour(&s.doc().unwrap().doc), RED), "canvas still shows the preview");
}

/// An SVG linking two missing files: once one of them is found, export reads its pixels into its
/// own images only, and the other file's image keeps its placeholder.
#[test]
fn export_reads_a_found_svg_link_into_its_own_images_only() {
    let dir = Folder::new("svg-missing-keys");
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><image href="a.png" width="20" height="20"/><image href="b.png" x="20" width="20" height="20"/></svg>"#;
    let svg_path = dir.file("art.svg");
    write(&svg_path, svg.as_bytes());
    let mut s = session();
    open(&mut s, &svg_path);
    let mut found = vec![];
    s.doc().unwrap().doc.visit_images(|_, im| found.push(im.clone()));
    let [a, b] = &found[..] else { panic!("two images: {found:?}") };
    assert!(a.link.as_ref().unwrap().path.ends_with("a.png") && b.link.as_ref().unwrap().path.ends_with("b.png"));
    let placeholder = s.doc().unwrap().doc.images[&b.key].bytes.clone();

    let bytes = png(20, 20, RED);
    write(&dir.file("a.png"), &bytes);
    let doc = &s.doc().unwrap().doc;
    let (full, warnings) = cmd::links::full_linked_images(doc, doc, Default::default());
    assert_eq!(warnings.len(), 1, "b.png is still missing: {warnings:?}");
    assert_eq!(*full.images[&a.key].bytes, bytes, "a.png's pixels");
    assert_eq!(full.images[&b.key].bytes, placeholder, "b.png keeps its placeholder");
}

/// An SVG linking two files with the same pixels, saved with previews only: once one file is gone
/// and the other has changed, export reads the changed file into its own images only.
#[test]
fn export_reads_a_changed_svg_link_into_its_own_images_only() {
    let dir = Folder::new("svg-same-pixels");
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><image href="a.png" width="20" height="20"/><image href="b.png" x="20" width="20" height="20"/></svg>"#;
    let svg_path = dir.file("art.svg");
    write(&svg_path, svg.as_bytes());
    write(&dir.file("a.png"), &png(600, 300, RED));
    write(&dir.file("b.png"), &png(600, 300, RED));
    let mut s = session();
    open(&mut s, &svg_path);
    let doc_path = dir.file("art.vectorcraft");
    save(&mut s, &doc_path);
    std::fs::remove_file(dir.file("a.png")).unwrap();
    let blue = png(600, 300, BLUE);
    write(&dir.file("b.png"), &blue);

    open(&mut s, &doc_path);
    let mut found = vec![];
    s.doc().unwrap().doc.visit_images(|_, im| found.push(im.clone()));
    let [a, b] = &found[..] else { panic!("two images: {found:?}") };
    assert!(a.link.as_ref().unwrap().path.ends_with("a.png") && b.link.as_ref().unwrap().path.ends_with("b.png"));
    assert_ne!(a.key, b.key, "two files, two keys");
    let doc = &s.doc().unwrap().doc;
    assert!(doc.images[&a.key].is_proxy() && doc.images[&b.key].is_proxy(), "previews");
    let preview = doc.images[&a.key].bytes.clone();
    let (full, warnings) = cmd::links::full_linked_images(doc, doc, Default::default());
    assert_eq!(warnings.len(), 1, "a.png is missing: {warnings:?}");
    assert_eq!(*full.images[&b.key].bytes, blue, "b.png's new pixels");
    assert_eq!(full.images[&a.key].bytes, preview, "a.png keeps its preview");
}

/// The half of opening that the desktop app runs on a thread of its own (`read_for_open`) reads
/// the linked files and lays out the type. The half left for the UI thread (`open_read`) reads no
/// file: with a linked file moved away in between, it opens the document that `document.open` opens.
#[test]
fn a_file_read_for_opening_has_its_links_read_and_its_type_laid_out() {
    let dir = Folder::new("read-for-open");
    let tif = dir.file("art/photo.tif");
    let mut tiff = vec![];
    {
        let __dyn: image::DynamicImage = (image::RgbImage::from_pixel(600, 300, image::Rgb(RED))).into();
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
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Tiff, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| tiff.extend_from_slice(&__b))
    }
    .unwrap();
    write(&tif, &tiff);
    // The two opens compared below read the TIFF and the changed file at different times. With
    // settled file times, both opens record the same link times however long each one takes.
    settle(&tif);
    let (gone, changed) = (dir.file("gone.png"), dir.file("changed.png"));
    write(&gone, &png(300, 100, BLUE));
    write(&changed, &png(300, 100, BLUE));
    let mut s = session();
    let photo = place(&mut s, &tif);
    place(&mut s, &gone);
    place(&mut s, &changed);
    let area = json!({"width": 150, "height": 20, "fit": "autoHeight"});
    let r = s.execute("text.create", &json!({"x": 20, "y": 40, "text": "Linked files and type. ".repeat(12), "area": area})).unwrap();
    let text = NodeId(r["id"].as_u64().unwrap());
    s.execute("text.areaOptions", &json!({"ids": [text.0], "columns": 2})).unwrap();
    let doc_path = dir.file("poster.vectorcraft");
    save(&mut s, &doc_path);
    std::fs::remove_file(&gone).unwrap();
    write(&changed, &png(200, 200, RED));
    settle(&changed);
    let bytes = std::fs::read(&doc_path).unwrap();
    let away = dir.file("away.tif");
    for update in ["askWhenModified", "automatically"] {
        let mut at_once = session();
        at_once.execute("prefs.set", &json!({"key": "updateLinks", "value": update})).unwrap();
        let expected = open(&mut at_once, &doc_path);
        let rows = if update == "automatically" { &expected["updatedLinks"] } else { &expected["modifiedLinks"] };
        assert!(expected["missingLinks"][0]["name"] == "gone.png" && rows[0]["name"] == "changed.png", "{update}: {expected}");
        let file = cmd::fileio::read_for_open(&doc_path, &bytes, Some(doc_path.clone()), &Value::Null, update == "automatically", false).unwrap();
        let doc = file.document();
        let NodeKind::Image(im) = &doc.node(photo).unwrap().kind else { panic!("not an image") };
        assert!(!doc.images[&im.key].is_proxy(), "{update}: the TIFF is read, not the preview saved for it");
        let NodeKind::Text(t) = &doc.node(text).unwrap().kind else { panic!("not type") };
        assert!(t.cached_bounds.is_some(), "{update}: the type is laid out");
        std::fs::rename(&tif, &away).unwrap();
        let mut opened = session();
        let r = cmd::fileio::open_read(&mut opened, file).unwrap();
        std::fs::rename(&away, &tif).unwrap();
        assert_eq!(r, expected, "{update}");
        let (a, b) = (at_once.doc().unwrap(), opened.doc().unwrap());
        assert!(*b.doc == *a.doc, "{update}: the same document");
        assert!(b.history.undo.is_empty() && !b.is_dirty(), "{update}");
    }
}

/// Opening lays out each type object with the plans the objects before it left on the font's
/// face: its bounds and baselines are those of a layout in a font database of its own, which holds
/// no plans. The objects share a script and direction and differ in features and language. Only
/// bundled Latin glyphs are set, which every font database holds.
#[test]
fn type_read_for_opening_has_the_layout_of_a_font_database_with_no_plans() {
    let dir = Folder::new("read-for-open-plans");
    let style = vectorcraft_doc::CharStyle { size: 100.0, ..Default::default() };
    let manual = vectorcraft_doc::CharStyle { kerning: Some(0.0), ..style.clone() };
    let turkish = vectorcraft_doc::CharStyle { language: Some("tr".into()), ..style.clone() };
    let mut doc = Document::new(800.0, 600.0);
    let layer = doc.layers[0].id;
    for (text, style) in [("AVAV", &style), ("AVAV", &manual), ("office", &turkish), ("To Wa", &style), ("To Wa", &manual)] {
        let t = vectorcraft_doc::TextObject::point(craft_geom::Point::new(20.0, 120.0), text, style.clone());
        let id = doc.alloc_id();
        doc.insert(Some(layer), usize::MAX, vectorcraft_doc::Node::new(id, NodeKind::Text(Box::new(t)))).unwrap();
    }
    let doc_path = dir.file("type.vectorcraft");
    let bytes = vectorcraft_format::save_file(&doc);
    let file = cmd::fileio::read_for_open(&doc_path, &bytes, Some(doc_path.clone()), &Value::Null, false, false).unwrap();
    let mut seen = 0;
    file.document().walk(|node| {
        if let NodeKind::Text(t) = &node.kind {
            let fresh = vectorcraft_text::layout(&vectorcraft_text::FontDb::with_font_dirs(vec![]), t);
            assert_eq!(t.cached_bounds, Some(fresh.bounds), "{:?}", t.plain_text());
            assert_eq!(t.cached_baselines, fresh.baselines(), "{:?}", t.plain_text());
            seen += 1;
        }
    });
    assert_eq!(seen, 5);
}

/// A linked picture that shows its PDF part's copy, whose file comes back at the path the `.ai` file
/// keeps, is output from that file without updating links: with the file's own clipping path, size
/// and plates (those of a DCS file, in the file or in files of their own), and its spot color among
/// the swatches.
#[test]
fn a_link_that_shows_the_pdf_parts_copy_is_output_from_its_file_once_that_is_back() {
    use crate::tests::dcs::{plate_eps, two_plates};
    use vectorcraft_testkit::ai;
    let main = "%!PS-Adobe-2.0 EPSF-1.2\n%%BoundingBox: 0 0 20 10\n%%CyanPlate: pic.C\n%%BlackPlate: pic.K\n%%EndComments\nshowpage\n";
    let in_one = [("photo.eps", two_plates())];
    let in_files = [
        ("pic.C", plate_eps([0, 255, 255, 255]).into_bytes()),
        ("pic.K", plate_eps([255, 255, 255, 0]).into_bytes()),
        ("photo.eps", main.as_bytes().to_vec()),
    ];
    // The last path is written another way than the one its file is found at, as `C:/…` is on Windows.
    for (files, stored, clipped, spot) in
        [(&in_one[..], "photo.eps", true, true), (&in_files[..], "photo.eps", false, false), (&in_one[..], "./photo.eps", true, true)]
    {
        let dir = Folder::new("page-copy-output");
        let at = format!("{}/{stored}", dir.0.to_string_lossy().replace('\\', "/"));
        let place = format!(
            "%AI5_BeginPlace\n%%FileType: 1\n[0.1 0 0 -0.1 20 80] 0 0 600 300 4 4 0\n({at})`\n%%IncludeFile:{at}\n\
             %AI26_BeginPlacedObjectPreview\n2 1 8 32 17 \x7f\x10\x10\x60\x7f\x10\x10\x60\n%AI26_EndPlacedObjectPreview\n~\n%AI5_EndPlace\n"
        );
        let samples = "0f".repeat(38 * 150);
        let page = format!("q 60 0 0 30 20 50 cm BI /W 300 /H 150 /CS /G /BPC 1 /F /AHx ID {samples}> EI Q");
        let doc_path = dir.file("poster.ai");
        write(&doc_path, &ai::ai(ai::editing_data(200.0, 100.0, &ai::layer("Art", &place)).as_bytes(), &page));
        let mut s = session();
        open(&mut s, &doc_path);
        let doc = &s.doc().unwrap().doc;
        let mut keys = vec![];
        doc.visit_images(|_, im| keys.push(im.key.clone()));
        let [key] = &keys[..] else { panic!("one image: {keys:?}") };
        assert!(vectorcraft_eps::is_page_picture(key) && doc.images[key].is_proxy(), "{key}");

        for (name, bytes) in files {
            write(&dir.file(name), bytes);
        }
        let (full, warnings) = cmd::links::full_linked_images(doc, doc, Default::default());
        assert!(warnings.is_empty(), "{at}: {warnings:?}");
        assert!(!full.images[key].is_proxy() && full.images[key].separated().is_some(), "the file's plates");
        let (mut found, mut clips) = (vec![], 0);
        full.visit_images(|_, im| {
            let link = im.link.as_ref().unwrap();
            found.push((im.width, im.height, link.size, link.hash.clone()));
        });
        full.walk(|n| clips += usize::from(matches!(n.kind, NodeKind::Group { clip: true, .. })));
        let photo = &files.iter().find(|(name, _)| *name == "photo.eps").unwrap().1;
        let hash = vectorcraft_doc::links::hash_bytes(photo);
        assert_eq!(found, [(2, 2, Some(photo.len() as u64), Some(hash))], "the file's pixels and link details");
        assert_eq!(clips, usize::from(clipped), "the file's clipping path");
        assert_eq!(full.swatches.iter().any(|w| w.name == "PANTONE 185 C"), spot);
        assert!(doc.images[key].is_proxy(), "the document keeps the copy until links are updated");
    }
}
