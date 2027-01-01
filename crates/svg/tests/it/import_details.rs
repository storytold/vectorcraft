//! SVG import details: linked images read from the SVG's folder and kept linked (a placeholder
//! and a warning when missing), SVG images as vector art, nested clips, undisplayed objects as
//! hidden objects, and reflected or repeated gradients.

use craft_svg::tree::draw::resvg;
use std::path::{Path, PathBuf};

use craft_geom::Rect;
use vectorcraft_doc::{Document, ImageObject, LinkInfo, Node, NodeKind};
use vectorcraft_svg::{
    ImportOptions, ImportSizing, MAX_NESTED_SVG_IMAGES, MAX_NESTED_SVG_READS, SvgError, import_noting_placeholders, import_with, import_with_report,
    import_within,
};
use vectorcraft_testkit::raster::{Image, assert_pixel, assert_similar, render_artboard};

fn svg(body: &str) -> String {
    format!(r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="200" height="120">{body}</svg>"#)
}

/// All non-layer nodes in paint order.
fn art(d: &Document) -> Vec<&Node> {
    let mut v = Vec::new();
    d.walk(|n| {
        if !n.is_layer() {
            v.push(n)
        }
    });
    v
}

fn images(d: &Document) -> Vec<(&Node, &ImageObject)> {
    art(d)
        .into_iter()
        .filter_map(|n| match &n.kind {
            NodeKind::Image(im) => Some((n, &**im)),
            _ => None,
        })
        .collect()
}

/// The SVG rendered by resvg on white at 1 px/pt.
fn resvg_render(svg: &str, w: u32, h: u32) -> Image {
    let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).expect("parse");
    let mut pm = resvg::tiny_skia::Pixmap::new(w, h).unwrap();
    pm.fill(resvg::tiny_skia::Color::WHITE);
    resvg::render(&tree, resvg::tiny_skia::Transform::identity(), &mut pm.as_mut());
    Image { width: w, height: h, rgba: pm.data().to_vec() }
}

fn png(w: u32, h: u32) -> Vec<u8> {
    let img = craft_image_codecs::Image::from_raw(
        w,
        h,
        craft_image_codecs::ChannelLayout::Rgba,
        craft_image_codecs::SampleType::U8,
        [10u8, 200, 30, 255].repeat((w * h) as usize),
    )
    .unwrap();
    craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap()
}

/// A fresh folder for one test's files.
fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("vectorcraft-svg-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("img")).unwrap();
    dir
}

/// Reads files as the app does (the link knows the size and hash).
fn read(path: &str) -> Option<(Vec<u8>, LinkInfo)> {
    let bytes = std::fs::read(path).ok()?;
    let link = LinkInfo { size: Some(bytes.len() as u64), hash: Some(vectorcraft_doc::links::hash_bytes(&bytes)), ..LinkInfo::new(path) };
    Some((bytes, link))
}

fn open_in(dir: &Path, body: &str) -> (Document, Vec<String>) {
    let folder = dir.to_string_lossy();
    import_with(&svg(body), &ImportOptions { folder: Some(&folder), file: None, read: Some(&read) }).unwrap()
}

#[test]
fn a_linked_png_resolves_against_the_svg_folder_and_stays_linked() {
    let dir = folder("linked");
    let bytes = png(40, 20);
    std::fs::write(dir.join("img").join("photo one.png"), &bytes).unwrap();
    let (d, w) = open_in(&dir, r#"<image href="img/photo%20one.png" x="10" y="20" width="80" height="40"/>"#);
    assert!(w.is_empty(), "{w:?}");
    let [(_, im)] = images(&d)[..] else { panic!("{:?}", art(&d)) };
    let link = im.link.as_ref().unwrap();
    assert_eq!(Path::new(&link.path), dir.join("img").join("photo one.png"));
    assert_eq!(link.hash, Some(vectorcraft_doc::links::hash_bytes(&bytes)));
    assert_eq!((im.width, im.height), (40, 20));
    assert_eq!(*d.images[&im.key].bytes, bytes, "the file's pixels");
    let b = im.xf.transform_rect_bbox(Rect::new(0.0, 0.0, 40.0, 20.0));
    assert!((b.x0 - 10.0).abs() < 1e-6 && (b.y0 - 20.0).abs() < 1e-6 && (b.width() - 80.0).abs() < 1e-6, "{b:?}");
}

#[test]
fn hrefs_spelling_one_file_differently_read_it_once() {
    let dir = folder("spellings");
    std::fs::write(dir.join("img").join("a.png"), png(4, 4)).unwrap();
    let reads = std::sync::atomic::AtomicUsize::new(0);
    let counting = |path: &str| {
        reads.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        read(path)
    };
    let folder = dir.to_string_lossy();
    let body = r#"<image href="img/a.png" width="4" height="4"/><image href="./img/a.png" width="4" height="4"/><image href="img/%61.png" width="4" height="4"/>"#;
    let (d, w) = import_with(&svg(body), &ImportOptions { folder: Some(&folder), file: None, read: Some(&counting) }).unwrap();
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(images(&d).len(), 3);
    assert_eq!(reads.into_inner(), 1, "one read for the three spellings");
}

#[test]
fn a_missing_link_warns_and_keeps_a_placeholder_in_its_box() {
    let dir = folder("missing");
    let (d, w) = open_in(&dir, r#"<image href="img/gone.png" x="10" y="20" width="100" height="50"/>"#);
    assert!(w.iter().any(|w| w.contains("gone.png") && w.contains("not found")), "{w:?}");
    let [(_, im)] = images(&d)[..] else { panic!("{:?}", art(&d)) };
    assert_eq!(Path::new(&im.link.as_ref().unwrap().path), dir.join("img").join("gone.png"));
    assert!(d.images[&im.key].is_proxy(), "a placeholder, not the file");
    // Stretched to the image's box, whatever its aspect.
    let b = im.xf.transform_rect_bbox(Rect::new(0.0, 0.0, im.width as f64, im.height as f64));
    assert!((b.x0 - 10.0).abs() < 1e-6 && (b.width() - 100.0).abs() < 1e-6 && (b.height() - 50.0).abs() < 1e-6, "{b:?}");
    // Without a reader nothing is read: the same placeholder.
    let (d, w) = import_with_report(&svg(r#"<image href="/abs/photo.png" width="10" height="10"/>"#)).unwrap();
    assert_eq!(images(&d)[0].1.link.as_ref().unwrap().path, "/abs/photo.png");
    assert!(!w.is_empty());
}

/// Missing files show the same placeholder, each under a key of its own: the images of one file
/// share a key, and those of another file have a different one.
#[test]
fn each_missing_file_has_its_own_placeholder_key() {
    let dir = folder("missing-keys");
    let body = r#"<image href="img/a.png" width="10" height="10"/><image href="img/b.png" x="20" width="10" height="10"/><image href="img/a.png" x="40" width="10" height="10"/>"#;
    let (d, _) = open_in(&dir, body);
    let [(_, a), (_, b), (_, a2)] = images(&d)[..] else { panic!("{:?}", art(&d)) };
    assert_eq!(Path::new(&a.link.as_ref().unwrap().path), dir.join("img").join("a.png"));
    assert_eq!(Path::new(&b.link.as_ref().unwrap().path), dir.join("img").join("b.png"));
    assert_ne!(a.key, b.key, "two files, two keys");
    assert_eq!(a.key, a2.key, "one file, one key");
    assert!(d.images[&a.key].is_proxy() && d.images[&b.key].is_proxy(), "placeholders, not the files");
    assert_eq!(d.images[&a.key].bytes, d.images[&b.key].bytes, "the same placeholder");
}

/// Import returns each placeholder the document shows by its image key, with its warning: one for
/// each spelling of the file's name, and none for a file that was read or an image never shown.
#[test]
fn placeholders_are_returned_with_their_warnings() {
    let dir = folder("noted-placeholders");
    std::fs::write(dir.join("img").join("read.png"), png(4, 4)).unwrap();
    let body = r#"<defs><image href="img/unused.png" width="10" height="10"/></defs><image href="img/read.png" width="10" height="10"/><image href="img/gone.png" x="20" width="10" height="10"/><image href="./img/gone.png" x="40" width="10" height="10"/>"#;
    let folder = dir.to_string_lossy();
    let opts = ImportOptions { folder: Some(&folder), file: None, read: Some(&read) };
    let r = import_noting_placeholders(&svg(body), &opts, &Default::default(), ImportSizing::Legacy).unwrap();
    let [_, (_, gone), (_, again)] = images(&r.document)[..] else { panic!("{:?}", art(&r.document)) };
    assert_eq!(gone.key, again.key, "one file, one key");
    let [first, second] = &r.placeholders[..] else { panic!("{:?}", r.placeholders) };
    assert!(first.key == gone.key && second.key == gone.key, "{first:?} {second:?}");
    assert!(first.warning.contains("'img/gone.png'") && second.warning.contains("'./img/gone.png'"), "{first:?} {second:?}");
    let [unused, rest @ ..] = &r.warnings[..] else { panic!("no warnings") };
    assert!(unused.contains("'img/unused.png'"), "{unused}");
    assert_eq!(rest, [first.warning.clone(), second.warning.clone()]);
}

/// Two files with the same pixels are linked under keys of their own: the images of one file share
/// a key, and those of the other file have a different one.
#[test]
fn files_with_the_same_pixels_have_keys_of_their_own() {
    let dir = folder("same-pixels");
    let bytes = png(40, 20);
    std::fs::write(dir.join("img").join("a.png"), &bytes).unwrap();
    std::fs::write(dir.join("img").join("b.png"), &bytes).unwrap();
    let body = r#"<image href="img/a.png" width="10" height="10"/><image href="img/b.png" x="20" width="10" height="10"/><image href="img/a.png" x="40" width="10" height="10"/>"#;
    let (d, w) = open_in(&dir, body);
    assert!(w.is_empty(), "{w:?}");
    let [(_, a), (_, b), (_, a2)] = images(&d)[..] else { panic!("{:?}", art(&d)) };
    assert_ne!(a.key, b.key, "two files, two keys");
    assert_eq!(a.key, a2.key, "one file, one key");
    assert_eq!(*d.images[&a.key].bytes, bytes);
    assert_eq!(*d.images[&b.key].bytes, bytes);
}

#[test]
fn hrefs_spelling_one_missing_file_differently_each_warn_and_keep_their_own_link() {
    let dir = folder("missing_twice");
    let reads = std::sync::atomic::AtomicUsize::new(0);
    let counting = |path: &str| {
        reads.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        read(path)
    };
    let folder = dir.to_string_lossy();
    let body = r#"<image href="img/gone.png" width="4" height="4"/><image href="./img/gone.png" width="4" height="4"/>"#;
    let (d, w) = import_with(&svg(body), &ImportOptions { folder: Some(&folder), file: None, read: Some(&counting) }).unwrap();
    assert_eq!(w.iter().filter(|w| w.contains("gone.png") && w.contains("not found")).count(), 2, "{w:?}");
    assert_eq!(reads.into_inner(), 1, "the failed read is cached");
    let found = images(&d);
    assert_eq!(found.len(), 2);
    for (_, im) in found {
        assert_eq!(Path::new(&im.link.as_ref().unwrap().path), dir.join("img").join("gone.png"));
    }
}

#[test]
fn svg_images_import_as_vector_art() {
    let dir = folder("svgimage");
    let inner =
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10" viewBox="0 0 20 10"><rect width="10" height="10" fill="#f00"/></svg>"##;
    std::fs::write(dir.join("img").join("logo.svg"), inner).unwrap();
    let data = format!("data:image/svg+xml;base64,{}", vectorcraft_svg::base64_encode(inner.as_bytes()));
    let body =
        format!(r#"<image href="img/logo.svg" x="10" y="10" width="40" height="20"/><image href="{data}" x="100" y="10" width="40" height="20"/>"#);
    let (d, w) = open_in(&dir, &body);
    assert!(w.is_empty(), "{w:?}");
    assert!(images(&d).is_empty());
    let mut boxes: Vec<Rect> = art(&d).iter().filter(|n| n.path_data().is_some()).filter_map(|n| n.geometric_bounds()).collect();
    boxes.sort_by(|a, b| a.x0.total_cmp(&b.x0));
    assert_eq!(boxes.len(), 2, "{:?}", art(&d));
    assert!((boxes[0].x0 - 10.0).abs() < 1e-6 && (boxes[0].width() - 20.0).abs() < 1e-6, "{boxes:?}");
    assert!((boxes[1].x0 - 100.0).abs() < 1e-6 && (boxes[1].height() - 20.0).abs() < 1e-6, "{boxes:?}");
}

/// The ids in an SVG image are its own: a clip path in it with the id that import makes up for the clip of an
/// empty layer in the SVG around it shows its art, before and after that layer.
#[test]
fn clip_paths_of_svg_images_beside_an_empty_layer_keep_their_art() {
    let clipped: String = (0..20)
        .map(|i| format!(r##"<clipPath id="vectorcraft-id-{i}"><rect width="5" height="5"/></clipPath><rect width="10" height="10" clip-path="url(#vectorcraft-id-{i})"/>"##))
        .collect();
    let inner = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20">{clipped}</svg>"#);
    let data = format!("data:image/svg+xml;base64,{}", vectorcraft_svg::base64_encode(inner.as_bytes()));
    let image = |id: &str| format!(r#"<g id="{id}"><image href="{data}" width="20" height="20"/></g>"#);
    let body = format!(
        r##"<defs><clipPath id="Open"/></defs>{}<g id="Empty" clip-path="url(#Open)"><rect width="10" height="10"/></g>{}"##,
        image("First"),
        image("Last")
    );
    let d = vectorcraft_svg::import(&svg(&body)).unwrap();
    let mut shown = vec![];
    for layer in &d.layers {
        let mut paths = 0;
        layer.walk(&mut |n| paths += usize::from(n.path_data().is_some() && !n.is_clipping_path()));
        shown.push((layer.name.as_deref(), paths));
    }
    assert_eq!(shown, [(Some("First"), 20), (Some("Empty"), 0), (Some("Last"), 20)]);
}

/// Gzipped SVG images are unpacked before usvg reads them, within the cap of an SVGZ file.
#[test]
fn svgz_images_import_as_vector_art() {
    let dir = folder("svgzimage");
    let inner =
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10" viewBox="0 0 20 10"><rect width="10" height="10" fill="#f00"/></svg>"##;
    let gz = vectorcraft_svg::compress(inner);
    std::fs::write(dir.join("img").join("logo.svgz"), &gz).unwrap();
    let data = format!("data:image/svg+xml;base64,{}", vectorcraft_svg::base64_encode(&gz));
    let body =
        format!(r#"<image href="img/logo.svgz" x="10" y="10" width="40" height="20"/><image href="{data}" x="100" y="10" width="40" height="20"/>"#);
    let (d, w) = open_in(&dir, &body);
    assert!(w.is_empty(), "{w:?}");
    assert!(images(&d).is_empty());
    let mut boxes: Vec<Rect> = art(&d).iter().filter(|n| n.path_data().is_some()).filter_map(|n| n.geometric_bounds()).collect();
    boxes.sort_by(|a, b| a.x0.total_cmp(&b.x0));
    assert_eq!(boxes.len(), 2, "{:?}", art(&d));
    assert!((boxes[0].x0 - 10.0).abs() < 1e-6 && (boxes[0].width() - 20.0).abs() < 1e-6, "{boxes:?}");
    assert!((boxes[1].x0 - 100.0).abs() < 1e-6 && (boxes[1].height() - 20.0).abs() < 1e-6, "{boxes:?}");
}

/// An SVG file of 20 × 20 holding a 5 × 5 rectangle and `images`.
fn svg_file(images: &str) -> String {
    format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><rect width="5" height="5"/>{images}</svg>"#)
}

/// Reads as [`read`] does, counting the reads of each file name.
fn counting(reads: &std::sync::Mutex<Vec<String>>) -> impl Fn(&str) -> Option<(Vec<u8>, LinkInfo)> + Sync + '_ {
    move |path: &str| {
        if let Ok(mut reads) = reads.lock() {
            reads.push(Path::new(path).file_name().unwrap().to_string_lossy().into_owned());
        }
        read(path)
    }
}

/// A raster an SVG file links to is read from that file's folder and stays linked, in its place in
/// the SVG file's art.
#[test]
fn a_raster_linked_from_a_linked_svg_file_is_read_from_its_folder() {
    let dir = folder("nested-link");
    let bytes = png(40, 20);
    std::fs::write(dir.join("img").join("photo.png"), &bytes).unwrap();
    std::fs::write(dir.join("img").join("inner.svg"), svg_file(r#"<image href="photo.png" x="2" y="4" width="10" height="5"/>"#)).unwrap();
    let (d, w) = open_in(&dir, r#"<image href="img/inner.svg" x="10" y="10" width="20" height="20"/>"#);
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(rects(&d), 1, "the SVG file's art");
    let [(_, im)] = images(&d)[..] else { panic!("{:?}", art(&d)) };
    let link = im.link.as_ref().unwrap();
    assert_eq!(Path::new(&link.path), dir.join("img").join("photo.png"));
    assert_eq!(*d.images[&im.key].bytes, bytes, "the file's pixels");
    let b = im.xf.transform_rect_bbox(Rect::new(0.0, 0.0, 40.0, 20.0));
    assert!((b.x0 - 12.0).abs() < 1e-6 && (b.y0 - 14.0).abs() < 1e-6 && (b.width() - 10.0).abs() < 1e-6, "{b:?}");
}

/// One href in two SVG files of different folders names two files: each shows its own.
#[test]
fn one_href_in_svg_files_of_different_folders_shows_each_folders_file() {
    let dir = folder("nested-same-href");
    let (outer, inner) = (png(4, 4), png(6, 6));
    std::fs::write(dir.join("photo.png"), &outer).unwrap();
    std::fs::write(dir.join("img").join("photo.png"), &inner).unwrap();
    std::fs::write(dir.join("img").join("inner.svg"), svg_file(r#"<image href="photo.png" width="10" height="10"/>"#)).unwrap();
    let (d, w) = open_in(&dir, r#"<image href="photo.png" width="10" height="10"/><image href="img/inner.svg" x="50" width="20" height="20"/>"#);
    assert!(w.is_empty(), "{w:?}");
    let [(_, a), (_, b)] = images(&d)[..] else { panic!("{:?}", art(&d)) };
    assert_eq!(Path::new(&a.link.as_ref().unwrap().path), dir.join("photo.png"));
    assert_eq!(*d.images[&a.key].bytes, outer);
    assert_eq!(Path::new(&b.link.as_ref().unwrap().path), dir.join("img").join("photo.png"));
    assert_eq!(*d.images[&b.key].bytes, inner);
}

/// A raster an SVG file links to that can't be read (missing, or refused by the reader) gets the
/// placeholder, stretched to its box, its link and a warning, as one the imported SVG links to.
#[test]
fn a_missing_raster_linked_from_a_linked_svg_file_keeps_a_placeholder() {
    let dir = folder("nested-missing");
    std::fs::write(dir.join("img").join("secret.png"), png(4, 4)).unwrap();
    let links = r#"<image href="gone.png" x="2" y="4" width="10" height="5"/><image href="secret.png" x="2" y="12" width="4" height="4"/>"#;
    std::fs::write(dir.join("img").join("inner.svg"), svg_file(links)).unwrap();
    let refusing = |path: &str| if path.ends_with("secret.png") { None } else { read(path) };
    let folder = dir.to_string_lossy();
    let body = r#"<image href="img/inner.svg" x="10" y="10" width="20" height="20"/>"#;
    let (d, w) = import_with(&svg(body), &ImportOptions { folder: Some(&folder), file: None, read: Some(&refusing) }).unwrap();
    for name in ["gone.png", "secret.png"] {
        assert!(w.iter().any(|w| w.contains(&format!("'{name}' not found"))), "{name}: {w:?}");
    }
    let [(_, gone), (_, secret)] = images(&d)[..] else { panic!("{:?}", art(&d)) };
    assert_eq!(Path::new(&gone.link.as_ref().unwrap().path), dir.join("img").join("gone.png"));
    assert_eq!(Path::new(&secret.link.as_ref().unwrap().path), dir.join("img").join("secret.png"));
    assert!(d.images[&gone.key].is_proxy() && d.images[&secret.key].is_proxy(), "placeholders, not the files");
    let b = gone.xf.transform_rect_bbox(Rect::new(0.0, 0.0, gone.width as f64, gone.height as f64));
    assert!((b.x0 - 12.0).abs() < 1e-6 && (b.width() - 10.0).abs() < 1e-6 && (b.height() - 5.0).abs() < 1e-6, "{b:?}");
}

/// An SVG file that links to itself, or to an SVG file that links back to it, is read once each
/// time it is shown: the link back gets the placeholder and a warning.
#[test]
fn svg_files_that_link_back_keep_a_placeholder_where_they_lead_back() {
    let dir = folder("nested-cycle");
    std::fs::write(dir.join("img").join("self.svg"), svg_file(r#"<image href="self.svg" width="10" height="10"/>"#)).unwrap();
    std::fs::write(dir.join("img").join("a.svg"), svg_file(r#"<image href="b.svg" width="10" height="10"/>"#)).unwrap();
    std::fs::write(dir.join("img").join("b.svg"), svg_file(r#"<image href="./a.svg" width="10" height="10"/>"#)).unwrap();
    let folder = dir.to_string_lossy();
    for (body, files, back) in [("img/self.svg", vec!["self.svg"], "self.svg"), ("img/a.svg", vec!["a.svg", "b.svg"], "./a.svg")] {
        let reads = std::sync::Mutex::new(vec![]);
        let counted = counting(&reads);
        let body = format!(r#"<image href="{body}" width="20" height="20"/><image href="./{body}" x="50" width="20" height="20"/>"#);
        let (d, w) = import_with(&svg(&body), &ImportOptions { folder: Some(&folder), file: None, read: Some(&counted) }).unwrap();
        assert_eq!(*reads.lock().unwrap(), [files.clone(), files.clone()].concat());
        let warning = format!("linked image '{back}' leads back to an SVG file that shows it: a placeholder keeps its place until it is relinked");
        assert_eq!(w, [warning.clone(), warning]);
        assert_eq!(rects(&d), 2 * files.len(), "each file's art once in each place");
        let found = images(&d);
        assert_eq!(found.len(), 2);
        for (_, im) in found {
            assert!(d.images[&im.key].is_proxy());
            assert_eq!(Path::new(&im.link.as_ref().unwrap().path), dir.join("img").join(back.trim_start_matches("./")));
        }
    }
}

/// Two SVG files that link to each other, each shown by the imported SVG, each show the other
/// once, then the placeholder of the link back to themselves.
#[test]
fn svg_files_that_link_to_each_other_each_lead_back_to_themselves() {
    let dir = folder("nested-cycle-both");
    std::fs::write(dir.join("img").join("a.svg"), svg_file(r#"<image href="b.svg" width="10" height="10"/>"#)).unwrap();
    std::fs::write(dir.join("img").join("b.svg"), svg_file(r#"<image href="a.svg" width="10" height="10"/>"#)).unwrap();
    let (d, w) = open_in(&dir, r#"<image href="img/a.svg" width="20" height="20"/><image href="img/b.svg" x="50" width="20" height="20"/>"#);
    assert_eq!(w.len(), 2, "{w:?}");
    assert_eq!(rects(&d), 4, "each file's art once in each place");
    let [(_, a), (_, b)] = images(&d)[..] else { panic!("{:?}", art(&d)) };
    assert_eq!(Path::new(&a.link.as_ref().unwrap().path), dir.join("img").join("a.svg"));
    assert_eq!(Path::new(&b.link.as_ref().unwrap().path), dir.join("img").join("b.svg"));
}

/// An SVG file shown twice, and a raster that two SVG files link to, are read once.
#[test]
fn a_repeated_linked_svg_file_is_read_once() {
    let dir = folder("nested-repeat");
    std::fs::write(dir.join("img").join("photo.png"), png(4, 4)).unwrap();
    std::fs::write(dir.join("img").join("a.svg"), svg_file(r#"<image href="photo.png" width="10" height="10"/>"#)).unwrap();
    std::fs::write(
        dir.join("img").join("b.svg"),
        svg_file(r#"<image href="a.svg" width="10" height="10"/><image href="photo.png" width="10" height="10"/>"#),
    )
    .unwrap();
    let reads = std::sync::Mutex::new(vec![]);
    let counted = counting(&reads);
    let folder = dir.to_string_lossy();
    let body = r#"<image href="img/a.svg" width="20" height="20"/><image href="./img/a.svg" width="20" height="20"/><image href="img/b.svg" width="20" height="20"/>"#;
    let (d, w) = import_with(&svg(body), &ImportOptions { folder: Some(&folder), file: None, read: Some(&counted) }).unwrap();
    assert!(w.is_empty(), "{w:?}");
    let mut reads = reads.lock().unwrap().clone();
    reads.sort();
    assert_eq!(reads, ["a.svg", "b.svg", "photo.png"]);
    let found = images(&d);
    assert_eq!(found.len(), 4);
    assert!(found.iter().all(|(_, im)| Path::new(&im.link.as_ref().unwrap().path) == dir.join("img").join("photo.png")));
}

/// A chain of SVG files, each linking to the next, is read only as deep as SVG images may nest:
/// past it the images are left out, with a warning.
#[test]
fn a_chain_of_linked_svg_files_stops_at_the_depth_cap() {
    let dir = folder("nested-chain");
    let levels = vectorcraft_svg::MAX_ELEMENT_DEPTH;
    for i in 0..levels {
        std::fs::write(dir.join("img").join(format!("{i}.svg")), svg_file(&format!(r#"<image href="{}.svg" width="10" height="10"/>"#, i + 1)))
            .unwrap();
    }
    let reads = std::sync::Mutex::new(vec![]);
    let counted = counting(&reads);
    let folder = dir.to_string_lossy();
    let opts = ImportOptions { folder: Some(&folder), file: None, read: Some(&counted) };
    let (d, w) = import_with(&svg(r#"<image href="img/0.svg" width="20" height="20"/>"#), &opts).unwrap();
    let reads = reads.lock().unwrap().len();
    assert!(reads <= levels / 2 + 4, "{reads} reads");
    assert!(rects(&d) < levels / 2, "{}", rects(&d));
    assert!(w.iter().any(|w| w.contains("nest more than")), "{w:?}");
}

/// An SVG file reached first inside an SVG file where it nests too deep to be shown, then from the
/// imported SVG, shows the raster it links to where it fits.
#[test]
fn an_svg_file_too_deep_in_one_place_shows_its_links_in_another() {
    let dir = folder("nested-deep-then-shallow");
    let depth = vectorcraft_svg::MAX_ELEMENT_DEPTH;
    let nest = |n: usize, inner: &str| format!("{}{inner}{}", "<g>".repeat(n), "</g>".repeat(n));
    std::fs::write(dir.join("img").join("photo.png"), png(4, 4)).unwrap();
    std::fs::write(dir.join("img").join("deep.svg"), svg_file(&nest(depth * 2 / 3, r#"<image href="a.svg" width="10" height="10"/>"#))).unwrap();
    std::fs::write(dir.join("img").join("a.svg"), svg_file(&nest(depth / 2, r#"<image href="photo.png" width="10" height="10"/>"#))).unwrap();
    let (d, w) = open_in(&dir, r#"<image href="img/deep.svg" width="20" height="20"/><image href="img/a.svg" x="50" width="20" height="20"/>"#);
    assert!(w.iter().any(|w| w.contains("nest more than")), "{w:?}");
    let [(_, im)] = images(&d)[..] else { panic!("{:?} {w:?}", art(&d)) };
    assert_eq!(Path::new(&im.link.as_ref().unwrap().path), dir.join("img").join("photo.png"));
}

/// The import replaces each text before usvg reads the file, so an id the spans of a text repeat
/// goes back to the element before it: masks chained past the depth cap are found there too.
#[test]
fn ids_repeated_in_a_text_hide_no_deep_masks() {
    let most = vectorcraft_svg::MAX_ELEMENT_DEPTH;
    let file = |n: usize| {
        let masks: String = (0..n).map(|i| format!("<mask id='m{i}' mask='url(#m{})'/>", i + 1)).collect();
        let spans: String = (0..n).map(|i| format!("<tspan id='m{i}'>a</tspan>")).collect();
        svg(&format!("{masks}<rect width='9' height='9' mask='url(#m0)'/><text>{spans}</text>"))
    };
    assert!(import_with_report(&file(3)).is_ok());
    let result = import_with_report(&file(most));
    assert!(matches!(result, Err(SvgError::TooDeep(cap)) if cap == most), "{:?}", result.err());
}

/// Masks chained under nested groups past the depth cap are found from a rule usvg drops (the import
/// writes what it sets in the element's `style`), and from one a later rule doesn't override in usvg.
/// Neither the masks nor the groups are too deep alone.
#[test]
fn links_set_by_rules_hide_no_deep_masks() {
    let most = vectorcraft_svg::MAX_ELEMENT_DEPTH;
    let file = |sheet: &str, n: usize| {
        let masks: String = (0..n).map(|i| format!("<mask id='m{i}' mask='url(#m{})'/>", i + 1)).collect();
        let (open, close) = ("<g>".repeat(n), "</g>".repeat(n));
        svg(&format!("<style>{sheet}</style>{masks}{open}<rect class='a' width='9' height='9'/>{close}"))
    };
    assert!(import_with_report(&file(".b { mask: url(#m0) }", most / 2)).is_ok());
    for sheet in [".a:not(.b) { mask: url(#m0) }", ".a { mask: url(#m0) !important } .a { mask: none !important }"] {
        assert!(import_with_report(&file(sheet, 3)).is_ok(), "{sheet}");
        let result = import_with_report(&file(sheet, most / 2));
        assert!(matches!(result, Err(SvgError::TooDeep(cap)) if cap == most), "{sheet} {:?}", result.err());
    }
}

/// `<use>`s in one another are each filled with a pattern whose art takes the fill of the `<use>`
/// around it. The tree holds the patterns in one another, past the depth cap, though neither they nor
/// the `<use>`s are too deep alone.
#[test]
fn patterns_taken_as_context_paints_are_measured_in_one_another() {
    let most = vectorcraft_svg::MAX_ELEMENT_DEPTH;
    let file = |n: usize, fill: &str| {
        let (open, close) = ("<g>".repeat(n), "</g>".repeat(n));
        let art = format!("{open}<rect width='2' height='2' fill='{fill}'/>{close}");
        let patterns: String =
            (0..n).map(|i| format!("<pattern id='p{i}' width='4' height='4' patternUnits='userSpaceOnUse'>{art}</pattern>")).collect();
        let uses: String = (0..n).map(|i| format!("<g id='u{i}'><use href='#u{}' fill='url(#p{i})'/></g>", i + 1)).collect();
        svg(&format!("<defs>{patterns}{uses}<rect id='u{n}' width='9' height='9' fill='context-fill'/></defs><use href='#u0'/>"))
    };
    assert!(import_with_report(&file(3, "context-fill")).is_ok());
    assert!(import_with_report(&file(most / 12, "red")).is_ok());
    let result = import_with_report(&file(most / 12, "context-fill"));
    assert!(matches!(result, Err(SvgError::TooDeep(cap)) if cap == most), "{:?}", result.err());
}

const SVG_NS: &str = r#"xmlns="http://www.w3.org/2000/svg""#;

/// An image showing `svg`, from a base64 data URL of type `mime` (none when empty).
fn image_of(mime: &str, svg: &str) -> String {
    format!(r#"<image href="data:{mime};base64,{}" width="20" height="10"/>"#, vectorcraft_svg::base64_encode(svg.as_bytes()))
}

/// An SVG showing a chain of `levels` SVG images from data URLs of type `mime`: each holds a
/// rectangle in `n` groups in one another, and the next image beside it.
fn nested_images(levels: usize, n: usize, mime: &str) -> String {
    let mut inner = String::new();
    for _ in 0..levels {
        let (open, close) = ("<g>".repeat(n), "</g>".repeat(n));
        let svg = format!(r#"<svg {SVG_NS} width="20" height="10">{open}<rect width="10" height="10"/>{inner}{close}</svg>"#);
        inner = image_of(mime, &svg);
    }
    format!(r#"<svg {SVG_NS} width="20" height="10">{inner}</svg>"#)
}

fn rects(d: &Document) -> usize {
    art(d).iter().filter(|n| n.path_data().is_some()).count()
}

/// Do the warnings `w` say that SVG images were left out for how deep they nest?
fn left_out_too_deep(w: &[String]) -> bool {
    w.iter().any(|w| w.starts_with("SVG images were left out: with the SVGs around them, their elements nest more than"))
}

/// usvg reads an SVG image while it reads the SVG showing it, on the same stack, so images in
/// images share one depth cap, whatever type their data URL has (usvg reads SVG from
/// `image/svg+xml`, `text/plain` and untyped data): what is past it is left out, with a warning,
/// where it overflowed the stack, an abort (#3562).
#[test]
fn svg_images_in_svg_images_share_the_depth_cap() {
    let most = vectorcraft_svg::MAX_ELEMENT_DEPTH;
    let left_out = |w: &[String]| w.iter().any(|w| w.contains("SVG images were left out"));
    for mime in ["image/svg+xml", "text/plain", ""] {
        // Within the cap together: all of it.
        let (d, w) = import_with_report(&nested_images(3, 20, mime)).unwrap();
        assert_eq!(rects(&d), 3, "{mime}");
        assert!(!left_out(&w), "{mime}: {w:?}");
        // Each image past the cap; each within it, but not together (the file, the image, then
        // the groups and the rectangle in each).
        for (levels, n, kept) in [(3, 1000, 0), (12, most - 4, 1)] {
            let (d, w) = import_with_report(&nested_images(levels, n, mime)).unwrap();
            assert_eq!(rects(&d), kept, "{mime}: {levels} × {n}");
            assert!(left_out_too_deep(&w), "{mime}: {levels} × {n}: {w:?}");
        }
    }
    // Shallow XML, a deep tree: a chain of `<use>`, measured as in the file itself.
    let links: String = (0..3000).map(|i| format!("<g id='u{i}'><use href='#u{}'/></g>", i + 1)).collect();
    let chain = format!(r##"<svg {SVG_NS} width="9" height="9"><defs>{links}<rect id="u3000" width="1" height="1"/></defs><use href="#u0"/></svg>"##);
    let (d, w) = import_with_report(&svg(&image_of("image/svg+xml", &chain))).unwrap();
    assert_eq!(rects(&d), 0);
    assert!(left_out_too_deep(&w), "{w:?}");
}

/// Two markers that draw each other nest in one another once. In an SVG image they count with what
/// is around the image.
#[test]
fn a_circle_of_markers_in_an_svg_image_shares_the_depth_cap() {
    let most = vectorcraft_svg::MAX_ELEMENT_DEPTH;
    let nest = |n: usize, inner: &str| format!("{}{inner}{}", "<g>".repeat(n), "</g>".repeat(n));
    let line = |marker: &str| format!("<path d='M0 0h2v2' stroke='red' marker-start='url(#{marker})'/>");
    // Marker `a` draws a line with marker `next[0]`, and marker `b` one with `next[1]`.
    let image = |next: [&str; 2]| {
        let marker = |id: &str, next: &str| format!("<marker id='{id}' markerWidth='4' markerHeight='4'>{}</marker>", nest(most / 4, &line(next)));
        let art = format!("<defs>{}{}</defs>{}", marker("a", next[0]), marker("b", next[1]), line("a"));
        image_of("image/svg+xml", &format!(r#"<svg {SVG_NS} width="20" height="10">{art}</svg>"#))
    };
    let left_out = |around: usize, next: [&str; 2]| {
        let (_, w) = import_with_report(&svg(&nest(around, &image(next)))).unwrap();
        w.iter().any(|w| w.contains("SVG images were left out"))
    };
    assert!(!left_out(0, ["b", "a"]), "the circle alone");
    assert!(!left_out(most / 2, ["none", "none"]), "the markers without the circle");
    assert!(left_out(most / 2, ["b", "a"]));
}

/// usvg reads the first text of a `<style>` alone. In an SVG image with a group that blends through, the
/// import writes the rules of all of it in `style` attributes, and the masks they name count.
#[test]
fn masks_set_after_a_comment_in_a_style_count_in_an_svg_image() {
    let most = vectorcraft_svg::MAX_ELEMENT_DEPTH;
    let warnings = |n: usize, mask: &str| {
        let sheet = format!("<style>.b {{ fill: red !important }}<!-- -->.a {{ mask: {mask} }}</style>");
        let masks: String = (0..n).map(|i| format!("<mask id='m{i}' mask='url(#m{})'/>", i + 1)).collect();
        let blends = "<g data-vc-blend-through='true'><path d='M0 0h1v1z'/></g>";
        let art = format!("{}<rect class='a' width='9' height='9'/>{}", "<g>".repeat(n), "</g>".repeat(n));
        let image = format!(r#"<svg {SVG_NS} width="20" height="10">{sheet}{masks}{blends}{art}</svg>"#);
        import_with_report(&svg(&image_of("image/svg+xml", &image))).unwrap().1
    };
    // Neither the masks nor the groups are too deep alone.
    for (n, mask) in [(3, "url(#m0)"), (most / 2, "none")] {
        let w = warnings(n, mask);
        assert!(!w.iter().any(|w| w.contains("SVG images were left out")), "{w:?}");
    }
    let w = warnings(most / 2, "url(#m0)");
    assert!(left_out_too_deep(&w), "{w:?}");
}

#[test]
fn nested_clips_intersect() {
    let body = r##"<defs><clipPath id="inner"><rect x="60" y="0" width="200" height="200"/></clipPath>
        <clipPath id="outer" clip-path="url(#inner)"><circle cx="70" cy="60" r="40"/></clipPath></defs>
        <rect width="200" height="120" fill="#06c" clip-path="url(#outer)"/>"##;
    let (d, w) = import_with_report(&svg(body)).unwrap();
    assert!(w.is_empty(), "{w:?}");
    let a = art(&d);
    assert!(matches!(&a[0].kind, NodeKind::Group { clip: true, children } if matches!(children[1].kind, NodeKind::Group { clip: true, .. })));
    let mine = render_artboard(&d);
    assert_similar(&mine, &resvg_render(&svg(body), 200, 120), 24.0, 0.003);
    // The left half of the circle is cut.
    assert_eq!(mine.over_white(45, 60), [255, 255, 255]);
    assert_ne!(mine.over_white(90, 60), [255, 255, 255]);
}

/// SVG 1.1 §14.3.5: a clip path clips to the union of its children's silhouettes, each under its
/// own `clip-rule` (https://www.w3.org/TR/SVG11/masking.html#EstablishingANewClippingPath).
#[test]
fn clip_path_children_unite_under_their_own_rules() {
    // Two squares wound in opposite directions overlap at 60–100: the overlap stays clipped in.
    let opposite = r##"<defs><clipPath id="c"><path d="M20 20H100V100H20Z"/><path d="M60 60V140H140V60Z"/></clipPath></defs>
        <rect width="200" height="200" fill="#f00" clip-path="url(#c)"/>"##;
    // A small non-zero square first, then an even-odd ring: the ring's hole stays out.
    let ring = r##"<defs><clipPath id="c"><path d="M0 0H10V10H0Z"/>
        <path clip-rule="evenodd" d="M40 20H160V140H40Z M70 50H130V110H70Z"/></clipPath></defs>
        <rect width="200" height="200" fill="#f00" clip-path="url(#c)"/>"##;
    let page = |body: &str| format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="200">{body}</svg>"#);
    for body in [opposite, ring] {
        let (d, w) = import_with_report(&page(body)).unwrap();
        assert!(w.is_empty(), "{w:?}");
        let mine = render_artboard(&d);
        assert_similar(&mine, &resvg_render(&page(body), 200, 200), 24.0, 0.003);
        // Written back out, the clip is still the union.
        let out = vectorcraft_svg::export(&d, &Default::default());
        assert_similar(&render_artboard(&vectorcraft_svg::import(&out).unwrap()), &mine, 24.0, 0.003);
    }
    let (d, _) = import_with_report(&page(opposite)).unwrap();
    let mine = render_artboard(&d);
    assert_eq!(mine.over_white(80, 80), [255, 0, 0], "the overlap is clipped in");
    assert_eq!(mine.over_white(120, 120), [255, 0, 0]);
    assert_eq!(mine.over_white(130, 30), [255, 255, 255]);
    let (d, _) = import_with_report(&page(ring)).unwrap();
    let mine = render_artboard(&d);
    assert_eq!(mine.over_white(100, 80), [255, 255, 255], "the even-odd hole stays out");
    assert_eq!(mine.over_white(50, 80), [255, 0, 0]);
    assert_eq!(mine.over_white(5, 5), [255, 0, 0]);
    // Each child keeps its own rule in the clipping group, still named after the clip path.
    let clip = &art(&d)[1];
    assert_eq!(clip.name.as_deref(), Some("c"));
    let NodeKind::Group { children, clip: false } = &clip.kind else { panic!("{clip:?}") };
    assert!(matches!(children[0].kind, NodeKind::Path { rule: craft_geom::FillRule::NonZero, .. }));
    assert!(matches!(children[1].kind, NodeKind::Compound { rule: craft_geom::FillRule::EvenOdd, .. }));
}

/// SVG 1.1 §14.3.5: a child of a clipPath element with its own clip-path is clipped by it before
/// contributing to the clip (https://www.w3.org/TR/SVG11/masking.html#EstablishingANewClippingPath).
#[test]
fn clip_path_child_clip_path_clips_child() {
    let page = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="200">
      <defs>
        <clipPath id="inner"><rect width="50" height="200"/></clipPath>
        <clipPath id="outer">
          <rect width="200" height="200" clip-path="url(#inner)"/>
        </clipPath>
      </defs>
      <rect width="200" height="200" fill="#f00" clip-path="url(#outer)"/>
    </svg>"##;
    let (d, w) = import_with_report(page).unwrap();
    assert!(w.is_empty(), "{w:?}");
    let mine = render_artboard(&d);
    assert_similar(&mine, &resvg_render(page, 200, 200), 24.0, 0.003);
    assert_eq!(mine.over_white(25, 25), [255, 0, 0], "the left strip is clipped in");
    assert_eq!(mine.over_white(100, 100), [255, 255, 255], "the right side is cut by inner clip");
    // Written back out, the clip stays identical.
    let out = vectorcraft_svg::export(&d, &Default::default());
    assert_similar(&render_artboard(&vectorcraft_svg::import(&out).unwrap()), &mine, 24.0, 0.003);
}

#[test]
fn clip_path_child_with_chained_clip_path_intersects() {
    let page = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="200">
      <defs>
        <clipPath id="base"><rect y="0" width="200" height="100"/></clipPath>
        <clipPath id="inner" clip-path="url(#base)"><rect x="0" width="50" height="200"/></clipPath>
        <clipPath id="outer">
          <rect width="200" height="200" clip-path="url(#inner)"/>
        </clipPath>
      </defs>
      <rect width="200" height="200" fill="#f00" clip-path="url(#outer)"/>
    </svg>"##;
    let (d, w) = import_with_report(page).unwrap();
    assert!(w.is_empty(), "{w:?}");
    let mine = render_artboard(&d);
    assert_similar(&mine, &resvg_render(page, 200, 200), 24.0, 0.003);
    assert_eq!(mine.over_white(25, 25), [255, 0, 0], "top left quadrant is inside both clips");
    assert_eq!(mine.over_white(25, 150), [255, 255, 255], "bottom left is cut by base clip");
    assert_eq!(mine.over_white(100, 25), [255, 255, 255], "top right is cut by inner clip");
}

#[test]
fn clip_path_deep_chain_preserves_art() {
    let mut defs = String::from(r#"<clipPath id="c0"><rect width="100" height="100"/></clipPath>"#);
    for n in 1..=20 {
        defs += &format!(r#"<clipPath id="c{n}" clip-path="url(#c{})"><rect width="100" height="100"/></clipPath>"#, n - 1);
    }
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs>{defs}</defs><rect width="100" height="100" fill="#f00" clip-path="url(#c20)"/></svg>"##
    );
    let (d, w) = import_with_report(&svg).unwrap();
    assert!(!w.is_empty(), "expected warning about deep clip nesting");
    let mine = render_artboard(&d);
    assert_eq!(mine.over_white(50, 50), [255, 0, 0], "red rect should be preserved despite depth limit");
}

#[test]
fn clip_path_child_deep_chain_preserves_art() {
    let mut defs = String::from(r#"<clipPath id="c0"><rect width="100" height="100"/></clipPath>"#);
    for n in 1..=20 {
        defs += &format!(r#"<clipPath id="c{n}" clip-path="url(#c{})"><rect width="100" height="100"/></clipPath>"#, n - 1);
    }
    defs += r#"<clipPath id="outer"><rect width="100" height="100" clip-path="url(#c20)"/></clipPath>"#;
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs>{defs}</defs><rect width="100" height="100" fill="#f00" clip-path="url(#outer)"/></svg>"##
    );
    let (d, _w) = import_with_report(&svg).unwrap();
    let mine = render_artboard(&d);
    assert_eq!(mine.over_white(50, 50), [255, 0, 0], "red rect should be preserved despite depth limit in child clip");
}

#[test]
fn clip_path_preserves_union_when_read_budget_exhausted() {
    let mut defs = String::from(r#"<clipPath id="tile"><rect width="10" height="10"/></clipPath>"#);
    let mut kids = String::new();
    for i in 0..1100 {
        let x = (i % 20) * 10;
        let y = (i / 20) * 10;
        kids += &format!(r##"<rect x="{x}" y="{y}" width="10" height="10" clip-path="url(#tile)"/>"##);
    }
    defs += &format!(r#"<clipPath id="many">{kids}</clipPath>"#);
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="600"><defs>{defs}</defs><rect width="200" height="600" fill="#f00" clip-path="url(#many)"/></svg>"##
    );
    let (d, _w) = import_with_report(&svg).unwrap();
    let mine = render_artboard(&d);
    // Early tiles processed within the 1024 read budget must be preserved in the union.
    assert_eq!(mine.over_white(5, 5), [255, 0, 0], "early tile inside read budget is preserved");
}

#[test]
fn clip_path_empty_clips_everything() {
    let page = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
      <defs>
        <clipPath id="empty"/>
      </defs>
      <rect width="100" height="100" fill="#f00" clip-path="url(#empty)"/>
    </svg>"##;
    let (d, _w) = import_with_report(page).unwrap();
    let mine = render_artboard(&d);
    assert_eq!(mine.over_white(50, 50), [255, 255, 255], "genuinely empty clip path clips away all art");
}

#[test]
fn clip_path_child_with_empty_linked_clip_clips_everything() {
    let page = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
      <defs>
        <clipPath id="empty"/>
        <clipPath id="inner" clip-path="url(#empty)">
          <rect width="100" height="100"/>
        </clipPath>
        <clipPath id="outer">
          <rect width="100" height="100" clip-path="url(#inner)"/>
        </clipPath>
      </defs>
      <rect width="100" height="100" fill="#f00" clip-path="url(#outer)"/>
    </svg>"##;
    let (d, _w) = import_with_report(page).unwrap();
    let mine = render_artboard(&d);
    assert_eq!(mine.over_white(50, 50), [255, 255, 255], "empty linked clip path clips away all art");
}

#[test]
fn undisplayed_objects_import_hidden() {
    let png = vectorcraft_svg::base64_encode(&png(1, 1));
    let body = format!(
        r##"<rect width="10" height="10" display="none"/><g style="display:none"><circle cx="50" cy="50" r="5"/></g>
        <path id="p" d="M0 0H5V5Z" style="display: none"/><image width="4" height="4" display="none" href="data:image/png;base64,{png}"/>
        <defs><rect id="t" width="3" height="3" display="none"/></defs><rect x="20" width="10" height="10"/>"##
    );
    let (d, w) = import_with_report(&svg(&body)).unwrap();
    assert!(w.is_empty(), "{w:?}");
    let top = d.layers[0].children().unwrap();
    let hidden: Vec<bool> = top.iter().map(|n| !n.visible).collect();
    assert_eq!(hidden, [true, true, true, true, false], "{top:?}");
    // An id-less group of one object is that object.
    assert!(top[1].path_data().is_some());
    assert!(matches!(top[3].kind, NodeKind::Image(_)));
    assert_eq!(top[2].name.as_deref(), Some("p"), "named after its id");
    assert!(top[0].name.is_none() && top[1].name.is_none(), "made-up ids aren't names");
}

/// An open path that export marked as unpainted opens as a path with no fill and no stroke. The other
/// paths that paint nothing (frames, guides, the path that text runs along) are left out, and so is a
/// path of an SVG image that has the id of a marked one.
#[test]
fn marked_unpainted_paths_import_as_paths() {
    let inner = r#"<svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'><path id='bent' d='M0 0H9V9' fill='none'/><rect id='dot' width='9' height='9'/></svg>"#;
    let inner = inner.replace('<', "%3C").replace('>', "%3E");
    let body = format!(
        r##"<path id="bent" d="M20 20L80 20L80 70" data-vc-unpainted="true" fill="none"/>
        <polyline points="5,5 15,5 15,15" data-vc-unpainted="true" fill="none"/>
        <line id="line" x1="1" y1="2" x2="30" y2="2" data-vc-unpainted="true" fill="none"/>
        <path id="frame" d="M0 0H24V24H0" fill="none"/><path id="hidden" d="M0 0H9V9" visibility="hidden"/>
        <path id="along" d="M0 90H150" fill="none"/><text font-size="12"><textPath href="#along">Text</textPath></text>
        <image width="9" height="9" href="data:image/svg+xml,{inner}"/>"##
    );
    let (d, w) = import_with_report(&svg(&body)).unwrap();
    assert!(w.is_empty(), "{w:?}");
    let unpainted: Vec<&Node> = art(&d).into_iter().filter(|n| n.path_data().is_some() && n.appearance.items.is_empty()).collect();
    let names: Vec<Option<&str>> = unpainted.iter().map(|n| n.name.as_deref()).collect();
    assert_eq!(names, [Some("bent"), None, Some("line")], "a made-up id is no name");
    let points = |n: &Node| {
        let [sp] = &n.path_data().unwrap().subpaths[..] else { panic!("{n:?}") };
        assert!(!sp.closed);
        sp.anchors.iter().map(|a| (a.p.x, a.p.y)).collect::<Vec<_>>()
    };
    assert_eq!(points(unpainted[0]), [(20.0, 20.0), (80.0, 20.0), (80.0, 70.0)]);
    assert_eq!(points(unpainted[1]), [(5.0, 5.0), (15.0, 5.0), (15.0, 15.0)]);
    assert_eq!(points(unpainted[2]), [(1.0, 2.0), (30.0, 2.0)]);
    assert!(art(&d).iter().any(|n| n.name.as_deref() == Some("dot")), "the image's own art is there");
}

#[test]
fn reflect_and_repeat_match_resvg() {
    for (spread, grad) in [
        (
            "reflect",
            r##"<linearGradient id="g" x1="40" y1="0" x2="70" y2="0" gradientUnits="userSpaceOnUse" spreadMethod="reflect"><stop offset="0.2" stop-color="#f00"/><stop offset="1" stop-color="#00f"/></linearGradient>"##,
        ),
        (
            "repeat",
            r##"<linearGradient id="g" x1="0.3" y1="0" x2="0.5" y2="0.3" spreadMethod="repeat"><stop offset="0" stop-color="#fc0"/><stop offset="0.5" stop-color="#063"/><stop offset="1" stop-color="#fff"/></linearGradient>"##,
        ),
        (
            "radial",
            r##"<radialGradient id="g" cx="100" cy="60" r="25" fx="90" fy="55" gradientUnits="userSpaceOnUse" spreadMethod="reflect"><stop offset="0" stop-color="#000"/><stop offset="1" stop-color="#0cf"/></radialGradient>"##,
        ),
    ] {
        let body = format!(r#"<defs>{grad}</defs><rect x="10" y="10" width="180" height="100" fill="url(#g)"/>"#);
        let (d, w) = import_with_report(&svg(&body)).unwrap();
        assert!(w.is_empty(), "{spread}: {w:?}");
        assert_similar(&render_artboard(&d), &resvg_render(&svg(&body), 200, 120), 24.0, 0.01);
    }
}

/// #1557: `transform` as a CSS property, in CSS syntax, moves the object (and wins over the
/// attribute, as in CSS), from a `style` attribute or a `<style>` rule.
#[test]
fn css_transforms_move_objects() {
    let d = import_with(
        &svg(r#"<style>.r { transform: rotate(90deg) }</style>
            <rect id="a" x="0" y="0" width="50" height="50" fill="red" style="transform: translate(100px, 100px)"/>
            <rect id="b" x="0" y="0" width="50" height="50" fill="blue" transform="translate(0 100)" style="transform: translateX(100px)"/>
            <rect id="c" class="r" x="0" y="0" width="50" height="20" fill="green"/>"#),
        &ImportOptions::default(),
    )
    .unwrap()
    .0;
    let b: Vec<Rect> = art(&d).iter().map(|n| n.geometric_bounds().unwrap()).collect();
    let near =
        |r: Rect, x0: f64, y0: f64, x1: f64, y1: f64| [(r.x0, x0), (r.y0, y0), (r.x1, x1), (r.y1, y1)].iter().all(|(a, b)| (a - b).abs() < 1e-6);
    assert!(near(b[0], 100.0, 100.0, 150.0, 150.0), "{:?}", b[0]);
    assert!(near(b[1], 100.0, 0.0, 150.0, 50.0), "{:?}", b[1]);
    assert!(near(b[2], -20.0, 0.0, 0.0, 50.0), "{:?}", b[2]);
}

/// #1557: style sheet rules with a `:not()` selector apply, with CSS precedence: against other
/// rules, the `style` attribute, `!important`, and for a shape, a group (inherited) and a hidden
/// object.
#[test]
fn not_selectors_apply() {
    let d = import_with(
        &svg(r##"<style>
            rect:not(.keep) { fill: #00ff00 }
            #b { fill: #0000ff }
            g:not(.x) { fill: #00ffff }
            .s:not(#z) { fill: #ff00ff }
            .h:not(.shown) { display: none }
            .t:not(.u) { transform: translate(100px, 0) }
            .i:not(.u) { fill: #00ff00 !important }
            </style>
            <rect id="a" x="0" y="0" width="20" height="20" fill="#ff0000"/>
            <rect id="b" x="20" y="0" width="20" height="20" fill="#ff0000"/>
            <rect class="keep" x="40" y="0" width="20" height="20" fill="#ff0000"/>
            <g><circle cx="70" cy="10" r="10"/></g>
            <rect class="s" x="80" y="0" width="20" height="20" style="fill:#ff0000"/>
            <rect class="i" x="100" y="0" width="20" height="20" style="fill:#ff0000"/>
            <rect class="h" x="0" y="40" width="20" height="20" fill="#000000"/>
            <rect class="t" x="0" y="80" width="20" height="20" fill="#000000"/>"##),
        &ImportOptions::default(),
    )
    .unwrap()
    .0;
    let im = render_artboard(&d);
    let rgb = |x: u32, y: u32| {
        let p = im.pixel(x, y);
        [p[0], p[1], p[2]]
    };
    assert_eq!(rgb(10, 10), [0, 255, 0], "rect:not(.keep) beats the fill attribute");
    assert_eq!(rgb(30, 10), [0, 0, 255], "#b is more specific");
    assert_eq!(rgb(50, 10), [255, 0, 0], ".keep is left alone");
    assert_eq!(rgb(70, 10), [0, 255, 255], "inherited from the group");
    assert_eq!(rgb(90, 10), [255, 0, 0], "the style attribute wins");
    assert_eq!(rgb(110, 10), [0, 255, 0], "!important beats the style attribute");
    assert_eq!(rgb(10, 90), [255, 255, 255], "moved by the CSS transform");
    assert_eq!(rgb(110, 90), [0, 255, 0]);
    let hidden: Vec<&Node> = art(&d).into_iter().filter(|n| !n.visible).collect();
    assert_eq!(hidden.len(), 1, "display: none from a :not() rule comes in as a hidden object");
}

/// #1561: percentages in a `<symbol>` with a `viewBox` are of the `viewBox`, so the symbol draws as
/// the same one written with numbers.
#[test]
fn percentages_in_a_symbol_are_of_its_view_box() {
    let drawing = |w: &str, h: &str, cx: &str, cy: &str| {
        let s = svg(&format!(
            r##"<defs><symbol id="s" viewBox="0 0 100 50"><rect width="{w}" height="{h}" fill="red"/><circle cx="{cx}" cy="{cy}" r="20" fill="blue"/></symbol></defs>
            <use xlink:href="#s" x="20" y="10" width="160" height="100"/>"##
        ));
        render_artboard(&import_with(&s, &ImportOptions::default()).unwrap().0)
    };
    assert_similar(&drawing("100%", "100%", "25%", "50%"), &drawing("100", "50", "25", "25"), 24.0, 0.001);
}

/// #1598: the warning for a filter that neither the live effects nor an SVG filter effect can hold
/// (here, on objects skewed past what the effect measures) names the filter, its primitives and the
/// object, and says it is drawn without it (not "a group": usvg wraps the element in one). Such a
/// filter on an object that isn't skewed that far comes in as an SVG filter effect holding the
/// filter's XML.
#[test]
fn unsupported_filters_are_named_in_the_warning() {
    let body = r#"<filter id="f"><feColorMatrix type="saturate" values="0"/></filter><filter id="t"><feTurbulence baseFrequency="0.05"/></filter>
        <rect x="0.02" y="0.02" width="0.06" height="0.06" fill="red" transform="skewX(89.95)" filter="url(#f)"/>
        <rect id="r" x="0.1" y="0.02" width="0.06" height="0.06" fill="blue" transform="skewX(89.95)" filter="url(#t)"/>
        <rect x="20" y="90" width="20" height="20" fill="red" filter="url(#f)"/>"#;
    let (d, w) = import_with_report(&svg(body)).unwrap();
    assert!(w.iter().any(|w| w == "filter 'f' (feColorMatrix) on an object isn't supported; drawn without it"), "{w:?}");
    assert!(w.iter().any(|w| w == "filter 't' (feTurbulence) on 'r' isn't supported; drawn without it"), "{w:?}");
    assert_eq!(w.iter().filter(|w| w.contains("filter")).count(), 2, "{w:?}");
    let kept: Vec<_> = art(&d).into_iter().flat_map(|n| &n.appearance.effects).collect();
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!((kept[0].id.as_str(), &kept[0].params["name"]), ("svg.filter", &serde_json::json!("f")));
    assert_eq!(kept[0].params["xml"], r#"<filter id="f"><feColorMatrix type="saturate" values="0"/></filter>"#, "as it is written");
    assert_eq!(art(&d).iter().filter(|n| n.path_data().is_some()).count(), 3, "all drawn");
}

/// #1601: Inkscape's pages become artboards, at their places (through the viewBox) and with their
/// labels.
#[test]
fn inkscape_pages_become_artboards() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:inkscape="http://www.inkscape.org/namespaces/inkscape" xmlns:sodipodi="http://sodipodi.sourceforge.net/DTD/sodipodi-0.dtd" width="200" height="200" viewBox="0 0 100 100">
        <sodipodi:namedview><inkscape:page x="0" y="0" width="100" height="100" inkscape:label="Front"/><inkscape:page x="120" y="0" width="60" height="150"/><inkscape:page x="0" y="0" width="0" height="10"/></sodipodi:namedview>
        <rect x="10" y="10" width="80" height="80" fill="red"/></svg>"#;
    let d = import_with(svg, &ImportOptions::default()).unwrap().0;
    let b: Vec<(String, Rect)> = d.artboards.iter().map(|a| (a.name.clone(), a.rect)).collect();
    assert_eq!(b, vec![("Front".to_string(), Rect::new(0.0, 0.0, 200.0, 200.0)), ("Artboard 2".to_string(), Rect::new(240.0, 0.0, 360.0, 300.0))]);
    // Hostile boxes (too large to add up, not numbers, negative) are no pages, and at most 1,000 are read.
    let pages = r#"<inkscape:page x="1e308" y="0" width="1e308" height="10"/><inkscape:page x="NaN" y="0" width="10" height="10"/><inkscape:page width="inf" height="10"/><inkscape:page width="-5" height="10"/>"#.to_string()
        + &r#"<inkscape:page width="10" height="10"/>"#.repeat(1500);
    let hostile = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:inkscape="http://www.inkscape.org/namespaces/inkscape" width="50" height="50"><g>{pages}</g></svg>"#
    );
    let d = import_with(&hostile, &ImportOptions::default()).unwrap().0;
    assert_eq!(d.artboards.len(), 1000);
    assert!(d.artboards.iter().all(|a| a.rect == Rect::new(0.0, 0.0, 10.0, 10.0)), "{:?}", d.artboards.first());
    // A file without pages keeps its one artboard.
    let d = import_with(&svg_doc(), &ImportOptions::default()).unwrap().0;
    assert_eq!(d.artboards.len(), 1);
}

/// Imported Inkscape pages recenter the document's drawing area on the final artboards rather
/// than leaving it centered on the root `<svg>` placeholder size.
#[test]
fn inkscape_pages_recenter_drawing_area() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:inkscape="http://www.inkscape.org/namespaces/inkscape" xmlns:sodipodi="http://sodipodi.sourceforge.net/DTD/sodipodi-0.dtd" width="100" height="100">
        <sodipodi:namedview>
            <inkscape:page x="0" y="0" width="100" height="100"/>
            <inkscape:page x="9000" y="0" width="100" height="100"/>
        </sodipodi:namedview>
        <rect x="10" y="10" width="20" height="20" fill="red"/></svg>"#;
    let d = import_with(svg, &ImportOptions::default()).unwrap().0;
    assert_eq!(d.artboards.len(), 2);
    assert_eq!(d.canvas_center, Some(d.artboards_center()));
    assert!(d.artboards.iter().all(|a| d.artboard_fits_drawing_area(a.rect)), "all imported pages fit inside drawing area {:?}", d.drawing_area());
}

fn svg_doc() -> String {
    svg(r#"<rect x="10" y="10" width="20" height="20"/>"#)
}

/// An ordinary nested SVG image imports within budget, while `<use>`-of-nested-image fan-out
/// past the node budget is refused with `SvgError::TooLarge` (#3564).
#[test]
fn nested_image_within_budget_imports_and_use_fan_out_is_refused() {
    let inner = r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><rect width="10" height="10" fill="red"/></svg>"#;
    let nested = format!("data:image/svg+xml;base64,{}", vectorcraft_svg::base64_encode(inner.as_bytes()));
    let single = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><image href="{nested}" width="20" height="20"/></svg>"#);
    // An ordinary nested image imports within a small budget (3 objects: Layer 1, Group, Rect).
    let (d, _) = import_within(&single, &ImportOptions::default(), 10).unwrap();
    assert!(!d.layers[0].children().unwrap().is_empty());

    // Fan-out duplicating the nested image via <use> exceeds the budget and is refused.
    let uses = "<use href=\"#item\"/>".repeat(20);
    let fanout = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
            <defs><g id="item"><image href="{nested}" width="20" height="20"/></g></defs>
            {uses}
        </svg>"#
    );
    let err = import_within(&fanout, &ImportOptions::default(), 5).unwrap_err();
    assert!(matches!(err, SvgError::TooLarge(5)), "{err:?}");
    assert_eq!(err.to_string(), "the SVG expands to more than 5 objects");

    // Highly amplified multi-level <use> tree is refused without exploding memory.
    let multi_level = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
            <defs>
                <g id="g0"><image href="{nested}" width="20" height="20"/></g>
                <g id="g1"><use href="#g0"/><use href="#g0"/></g>
                <g id="g2"><use href="#g1"/><use href="#g1"/></g>
                <g id="g3"><use href="#g2"/><use href="#g2"/></g>
                <g id="g4"><use href="#g3"/><use href="#g3"/></g>
            </defs>
            <use href="#g4"/>
        </svg>"##
    );
    let err = import_within(&multi_level, &ImportOptions::default(), 15).unwrap_err();
    assert!(matches!(err, SvgError::TooLarge(15)), "{err:?}");
}

/// Groups `g0` to `g{levels}`: `g0` a rectangle styled `style`, each other two `<use>`s of the
/// one before; one `<use>` of the last shown.
fn use_chain(levels: usize, style: &str) -> String {
    let links: String = (1..=levels).map(|i| format!(r##"<g id="g{i}"><use href="#g{0}"/><use href="#g{0}"/></g>"##, i - 1)).collect();
    svg(&format!(r##"<defs><g id="g0"><rect width="1" height="1" style="{style}"/></g>{links}</defs><use href="#g{levels}"/>"##))
}

/// A style value of 100,000 bytes.
fn long_style() -> String {
    format!("font-family:{}", "a".repeat(100_000))
}

/// A long style that a chain of `<use>`s copies, or that a style sheet rule gives to many
/// elements, is refused before usvg copies it; short styles import, a rule that matches nothing
/// costing nothing.
#[test]
fn styles_that_expand_past_the_limit_are_refused() {
    let err = import_with(&use_chain(10, &long_style()), &ImportOptions::default()).unwrap_err();
    assert!(matches!(err, SvgError::StylesTooLarge(64)), "{err:?}");
    assert_eq!(err.to_string(), "the SVG's styles expand to more than 64 MB");
    // 1,000 groups that one rule gives the long style, without any `<use>`.
    let sheet = svg(&format!("<style>g{{{}}}</style>{}", long_style(), "<g/>".repeat(1000)));
    let err = import_with(&sheet, &ImportOptions::default()).unwrap_err();
    assert!(matches!(err, SvgError::StylesTooLarge(64)), "{err:?}");

    // The chain with a short style shows its 1,024 rectangles.
    let (d, _) = import_with(&use_chain(10, "fill:red"), &ImportOptions::default()).unwrap();
    assert_eq!(art(&d).iter().filter(|n| n.children().is_none()).count(), 1024);
    // 5,000 rectangles of a class with short rules, beside a long rule that matches none of them.
    let rules = format!(".a{{fill:#123456;stroke:#654321;stroke-width:2;opacity:.5}} .b{{{}}}", long_style());
    let classed = svg(&format!("<style>{rules}</style>{}", r#"<rect class="a" width="1" height="1"/>"#.repeat(5000)));
    let (d, _) = import_with(&classed, &ImportOptions::default()).unwrap();
    assert_eq!(art(&d).len(), 5000);
}

/// `err` refuses an SVG past the element limit: the most usvg reads, or fewer on a machine whose
/// memory has room for fewer (#10165).
fn past_the_element_limit(err: &SvgError) -> bool {
    let most = vectorcraft_svg::MAX_NODES.min(999_999);
    match *err {
        SvgError::TooLarge(n) => n == most,
        SvgError::TooLargeForMemory(n, _) => n < most && n == vectorcraft_svg::max_elements(),
        _ => false,
    }
}

/// A chain of `<use>`s that makes more elements than usvg reads is refused before usvg makes them.
#[test]
fn a_use_chain_past_the_elements_usvg_reads_is_refused() {
    let err = import_with(&use_chain(20, ""), &ImportOptions::default()).unwrap_err();
    assert!(past_the_element_limit(&err), "{err:?}");
}

/// Patterns `p0` to `p2`, each filling its rectangle with the next and the last with `last`, and a
/// rectangle filled with the first.
fn pattern_ring(last: &str) -> String {
    let patterns: String = ["url(#p1)", "url(#p2)", last]
        .iter()
        .enumerate()
        .map(|(i, fill)| {
            format!(r#"<pattern id="p{i}" width="4" height="4" patternUnits="userSpaceOnUse"><rect width="2" height="2" fill="{fill}"/></pattern>"#)
        })
        .collect();
    svg(&format!(r##"<defs>{patterns}</defs><rect width="60" height="60" fill="url(#p0)"/>"##))
}

/// An SVG whose patterns paint with each other in a circle is refused, and an SVG image with one is
/// left out with a warning. Without the circle both are read.
#[test]
fn a_circle_of_patterns_is_refused_and_left_out_of_images() {
    let ring = pattern_ring("url(#p0)");
    let err = import_with(&ring, &ImportOptions::default()).unwrap_err();
    assert!(matches!(err, SvgError::EndlessLinks), "{err:?}");
    assert_eq!(err.to_string(), "the SVG's patterns, masks, clip paths, filters or markers use each other in a circle");
    let (d, _) = import_with(&pattern_ring("red"), &ImportOptions::default()).unwrap();
    assert_eq!(rects(&d), 1);

    let showing = |image: &str| {
        let body = format!(r#"<rect width="9" height="9"/>{}"#, image_of("image/svg+xml", image));
        import_with_report(&svg(&body)).unwrap()
    };
    let warning = "SVG images were left out: their patterns, masks, clip paths, filters or markers use each other in a circle";
    let (d, w) = showing(&ring);
    assert!(w.iter().any(|w| w == warning), "{w:?}");
    assert_eq!(rects(&d), 1);
    let (d, w) = showing(&pattern_ring("red"));
    assert!(!w.iter().any(|w| w == warning), "{w:?}");
    assert_eq!(rects(&d), 2);
}

/// `n` clip paths, each with two rectangles clipped by the next, and a rectangle clipped by the
/// first.
fn clip_layers(n: usize) -> String {
    let rect = |next: usize| {
        let clip = if next < n { format!(r#"clip-path="url(#c{next})""#) } else { String::new() };
        format!(r#"<rect width="60" height="60" {clip}/>"#)
    };
    let clips: String = (0..n).map(|i| format!(r#"<clipPath id="c{i}">{}</clipPath>"#, rect(i + 1).repeat(2))).collect();
    svg(&format!("{clips}{}", rect(0)))
}

/// `n` filters, each with two images of a rectangle with the next, and a rectangle with the first.
fn filter_layers(n: usize) -> String {
    let filters: String = (0..n)
        .map(|i| {
            let filter = if i + 1 < n { format!(r#"filter="url(#f{})""#, i + 1) } else { String::new() };
            let image = format!(r##"<feImage href="#r{i}"/>"##);
            format!(r#"<filter id="f{i}">{}</filter><defs><rect id="r{i}" width="9" height="9" {filter}/></defs>"#, image.repeat(2))
        })
        .collect();
    svg(&format!(r#"{filters}<rect width="60" height="60" filter="url(#f0)"/>"#))
}

/// Resources in layers that double their uses are refused before usvg converts them: clip paths
/// that usvg makes once and reads at each use, and filters it makes at each use. Fewer layers are
/// read, and an SVG image past the limit refuses the SVG showing it.
#[test]
fn resources_converted_or_read_past_the_limits_are_refused() {
    let read_too_much = |e: &SvgError| matches!(e, SvgError::TooLarge(50_000_000));
    let err = import_with(&clip_layers(24), &ImportOptions::default()).unwrap_err();
    assert!(read_too_much(&err), "{err:?}");
    let err = import_with(&svg(&image_of("image/svg+xml", &clip_layers(24))), &ImportOptions::default()).unwrap_err();
    assert!(read_too_much(&err), "{err:?}");
    assert!(import_with(&clip_layers(5), &ImportOptions::default()).is_ok());

    let err = import_with(&filter_layers(20), &ImportOptions::default()).unwrap_err();
    assert!(matches!(err, SvgError::TooLarge(n) if n == vectorcraft_svg::MAX_NODES), "{err:?}");
    assert!(import_with(&filter_layers(5), &ImportOptions::default()).is_ok());
}

/// Patterns that name one another many times, and arcs and ellipses with very large radii, are
/// refused before usvg goes through them, drawn or not. Fewer, and smaller, import.
#[test]
fn searches_and_curves_past_the_limits_are_refused() {
    let refused = |body: &str| import_with(&svg(body), &ImportOptions::default()).unwrap_err();
    let named = |n: usize| {
        let tile = |id: &str, fill: &str| {
            let rects = format!(r#"<rect width="9" height="9" fill="{fill}"/>"#).repeat(n);
            format!(r#"<pattern id="{id}" width="9" height="9" patternUnits="userSpaceOnUse">{rects}</pattern>"#)
        };
        format!(r#"{}{}<rect width="60" height="60"/>"#, tile("a", "url(#b)"), tile("b", "red"))
    };
    let err = refused(&named(30_000));
    assert!(matches!(err, SvgError::TooLarge(50_000_000)), "{err:?}");
    let (d, _) = import_with(&svg(&named(300)), &ImportOptions::default()).unwrap();
    assert_eq!(rects(&d), 1);

    let arc = |r: &str| format!(r#"<path d="M-{r} 0A{r} {r} 0 0 0 {r} 0"/>"#);
    let err = refused(&arc("1e30"));
    assert!(matches!(err, SvgError::TooLarge(50_000_000)), "{err:?}");
    let ellipses = |r: &str| format!(r#"<ellipse rx="{r}" ry="{r}"/>"#).repeat(200);
    let err = refused(&ellipses("1e38"));
    assert!(matches!(err, SvgError::TooLarge(n) if n == vectorcraft_svg::MAX_NODES), "{err:?}");
    let (d, _) = import_with(&svg(&format!("{}{}", arc("1e3"), ellipses("1e3"))), &ImportOptions::default()).unwrap();
    assert_eq!(rects(&d), 201);
}

/// A file with a gradient whose links lead into a circle of others is read, and so is an SVG image with
/// one, with a warning that links were left out. When the circle isn't opened, the file is refused with
/// [`SvgError::EndlessLinks`] and the image is left out.
#[test]
fn links_into_a_circle_are_read_also_in_images() {
    let linked = |last: &str| {
        let gradient = |id: &str, to: &str| {
            let stops = r#"<stop stop-color="red"/><stop offset="1" stop-color="blue"/>"#;
            format!(r##"<linearGradient id="{id}" href="#{to}">{stops}</linearGradient>"##)
        };
        format!(r#"{}{}{}<rect width="60" height="60" fill="url(#a)"/>"#, gradient("a", "b"), gradient("b", "c"), gradient("c", last))
    };
    let opened = |w: &[String]| w.iter().any(|w| w.starts_with("links of gradients, patterns or filters that lead into a circle were left out"));
    // Into a circle of the others, back to the first, and to itself.
    for last in ["b", "a", "c"] {
        let (d, w) = import_with_report(&svg(&linked(last))).unwrap();
        assert_eq!((rects(&d), opened(&w)), (1, last == "b"), "{last}: {w:?}");
        let shown = format!(r#"{}<rect width="60" height="60"/>"#, image_of("image/svg+xml", &svg(&linked(last))));
        let (d, w) = import_with_report(&svg(&shown)).unwrap();
        assert!(!w.iter().any(|w| w.starts_with("SVG images were left out")), "{last}: {w:?}");
        assert_eq!((rects(&d), opened(&w)), (2, last == "b"), "{last}: {w:?}");
    }
    // The rule matches the image as written but not with the key import writes in place of its data URL,
    // so only then is the filter that leads into the circle drawn.
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGNgYGD4DwABBAEAwS2OUAAAAABJRU5ErkJggg==";
    let filters = r##"<filter id="a" href="#b"/><filter id="b" href="#c"><feOffset/></filter><filter id="c" href="#b"/>"##;
    let inner = format!(
        r#"<style>image[href^="data:"]{{filter:none}}</style>{filters}<rect width="60" height="60"/><image href="data:image/png;base64,{png}" width="4" height="4" filter="url(#a)"/>"#
    );
    let (d, w) = import_with_report(&svg(&image_of("image/svg+xml", &svg(&inner)))).unwrap();
    assert!(!w.iter().any(|w| w.starts_with("SVG images were left out")), "{w:?}");
    assert!(rects(&d) > 0 && opened(&w), "{w:?}");
}

/// Long dashes count for each shape that takes them from the group around it, and stops for each shape
/// when usvg makes a plain color of a radial gradient. Shapes that share short ones import.
#[test]
fn values_shapes_share_are_refused_past_the_limits_only() {
    let refused = |body: &str| import_with(&svg(body), &ImportOptions::default()).unwrap_err();
    let dashed = |dashes: usize, shapes: usize| {
        let shapes = r#"<rect width="60" height="60"/>"#.repeat(shapes);
        format!(r#"<g stroke="red" stroke-dasharray="{}">{shapes}</g>"#, "4 ".repeat(dashes))
    };
    // 100 KiB of dashes count as 100 elements.
    let err = refused(&dashed(51_200, vectorcraft_svg::MAX_NODES / 100 + 1));
    assert!(matches!(err, SvgError::TooLarge(n) if n == vectorcraft_svg::MAX_NODES), "{err:?}");
    let (d, _) = import_with(&svg(&dashed(4, 2000)), &ImportOptions::default()).unwrap();
    assert_eq!(rects(&d), 2000);

    let radial = |stops: usize, shapes: usize| {
        let stops: String = (0..stops).map(|i| format!(r#"<stop offset="{}" stop-color="red"/>"#, i as f64 / stops as f64)).collect();
        let shapes = r#"<rect width="60" height="60" fill="url(#g)"/>"#.repeat(shapes);
        format!(r#"<radialGradient id="g" r="0">{stops}</radialGradient>{shapes}"#)
    };
    let err = refused(&radial(10_000, 5_001));
    assert!(matches!(err, SvgError::TooLarge(50_000_000)), "{err:?}");
    let (d, _) = import_with(&svg(&radial(4, 2000)), &ImportOptions::default()).unwrap();
    assert_eq!(rects(&d), 2000);
}

/// A long paint counts for each shape that takes it from the group around it, and the way to the
/// element a `<tref>` names for each `<tref>`. Shapes that share a short paint import.
#[test]
fn long_values_and_searches_for_text_are_refused_past_the_limits_only() {
    let refused = |body: &str| import_with(&svg(body), &ImportOptions::default()).unwrap_err();
    let filled = |bytes: usize, shapes: usize| {
        let shapes = r#"<rect width="60" height="60"/>"#.repeat(shapes);
        // Padded with spaces: `format!` takes no width over 65,535.
        format!(r#"<g fill="red{}">{shapes}</g>"#, " ".repeat(bytes - 3))
    };
    // 1 MiB counts as 32,768 elements read.
    let err = refused(&filled(1 << 20, 50_000_000 / 32_768 + 1));
    assert!(matches!(err, SvgError::TooLarge(50_000_000)), "{err:?}");
    let (d, _) = import_with(&svg(&filled(100, 2000)), &ImportOptions::default()).unwrap();
    assert_eq!(rects(&d), 2000);

    // The title is behind 60,000 elements, which 30,000 `<tref>`s are looked for in.
    let texts = format!("{}<title id='t'>a</title>", "<text><tref href='#t'/></text>".repeat(30_000));
    let err = refused(&texts);
    assert!(matches!(err, SvgError::TooLarge(50_000_000)), "{err:?}");
}

/// An SVG image in a pattern counts each time the pattern is used, and one beside it once.
#[test]
fn an_svg_image_in_a_pattern_counts_at_each_use() {
    // About 15,000 elements, and one.
    let (large, small) = (image_of("image/svg+xml", &use_chain(10, "")), image_of("image/svg+xml", &svg("")));
    let tiled = |image: &str, uses: usize| {
        let shapes = r#"<rect width="60" height="60" fill="url(#p)"/>"#.repeat(uses);
        format!(r#"<pattern id="p" width="20" height="10" patternUnits="userSpaceOnUse">{image}</pattern>{shapes}"#)
    };
    let err = import_with(&svg(&tiled(&large, 3500)), &ImportOptions::default()).unwrap_err();
    assert!(matches!(err, SvgError::TooLarge(50_000_000)), "{err:?}");
    let (d, _) = import_with(&svg(&format!("{}{large}", tiled(&small, 3500))), &ImportOptions::default()).unwrap();
    assert!(rects(&d) >= 3500, "{}", rects(&d));
}

/// A pattern that shows nothing is read once, however many objects it fills: read for each of
/// them, the SVG image in it would pass the most SVG images an import reads.
#[test]
fn a_pattern_without_art_is_read_once() {
    let hidden = image_of("image/svg+xml", &svg(r#"<rect width="9" height="9" visibility="hidden"/>"#));
    let uses = MAX_NESTED_SVG_IMAGES + 1;
    let filled = r#"<rect width="60" height="60" fill="url(#p)" stroke="red"/>"#.repeat(uses);
    let body = format!(r#"<pattern id="p" width="20" height="10" patternUnits="userSpaceOnUse">{hidden}</pattern>{filled}"#);
    let (d, _) = import_with(&svg(&body), &ImportOptions::default()).unwrap();
    assert_eq!(rects(&d), uses);
    assert!(d.patterns.is_empty());
}

/// A mask many objects use is read for each of them, whether usvg keeps it or not.
#[test]
fn a_mask_used_many_times_masks_each_object() {
    for units in ["userSpaceOnUse", "objectBoundingBox"] {
        let mask = format!(r#"<mask id="m" maskUnits="{units}" x="0" y="0" width="1" height="1"><rect width="60" height="60" fill="white"/></mask>"#);
        let masked = r#"<rect width="60" height="60" mask="url(#m)"/>"#.repeat(2000);
        let (d, _) = import_with(&svg(&format!("{mask}{masked}")), &ImportOptions::default()).unwrap();
        assert_eq!(art(&d).iter().filter(|n| n.extras().mask.is_some()).count(), 2000, "{units}");
    }
}

/// An SVG image whose styles expand past the limit refuses the SVG showing it, and the SVG images
/// share the limit with the SVG showing them.
#[test]
fn svg_images_whose_styles_expand_past_the_limit_refuse_the_svg() {
    let err = import_with(&svg(&image_of("image/svg+xml", &use_chain(10, &long_style()))), &ImportOptions::default()).unwrap_err();
    assert!(matches!(err, SvgError::StylesTooLarge(64)), "{err:?}");
    // Each image copies its long style 383 times (about 38 MB): one imports, two together don't.
    let image = image_of("image/svg+xml", &use_chain(7, &long_style()));
    let (d, _) = import_with(&svg(&image), &ImportOptions::default()).unwrap();
    assert!(!art(&d).is_empty());
    let err = import_with(&svg(&image.repeat(2)), &ImportOptions::default()).unwrap_err();
    assert!(matches!(err, SvgError::StylesTooLarge(64)), "{err:?}");
    // An image that doesn't decode (no size) is left out, and what it would copy doesn't count.
    let sizeless = use_chain(7, &long_style()).replacen(r#"width="200" height="120""#, r#"width="0" height="0""#, 1);
    let (d, _) = import_with(&svg(&format!("{}{image}", image_of("image/svg+xml", &sizeless).repeat(2))), &ImportOptions::default()).unwrap();
    assert!(!art(&d).is_empty());
}

/// The SVG images share the element limit with the SVG showing them: each image's `<use>` chain
/// makes 655,356 elements, so one imports and two together are refused before usvg makes the
/// second.
#[test]
fn svg_images_share_the_element_limit() {
    let chain = use_chain(16, "");
    let unshown = chain.replacen(r##"<use href="#g16"/>"##, "", 1);
    assert_ne!(chain, unshown);
    let image = image_of("image/svg+xml", &unshown);
    let rect = r#"<rect width="1" height="1"/>"#;
    // One image fits, unless this machine's memory has room for fewer elements than it makes.
    match import_with(&svg(&format!("{rect}{image}")), &ImportOptions::default()) {
        Ok(_) => {}
        Err(err) => assert!(vectorcraft_svg::max_elements() < 700_000 && past_the_element_limit(&err), "{err:?}"),
    }
    let err = import_with(&svg(&format!("{rect}{}", image.repeat(2))), &ImportOptions::default()).unwrap_err();
    assert!(past_the_element_limit(&err), "{err:?}");
}

/// A `:not()` rule, which only the import's own style cascade reads, counts toward the style limit
/// the SVG images share: each image's rule gives 400 groups the long style (about 40 MB), so one
/// imports and two together are refused.
#[test]
fn svg_images_share_the_style_limit_with_not_rules() {
    let groups = svg(&format!(r#"<style>g:not(.x){{{}}}</style>{}<rect width="1" height="1"/>"#, long_style(), "<g/>".repeat(400)));
    let image = image_of("image/svg+xml", &groups);
    assert!(import_with(&svg(&image), &ImportOptions::default()).is_ok());
    let err = import_with(&svg(&image.repeat(2)), &ImportOptions::default()).unwrap_err();
    assert!(matches!(err, SvgError::StylesTooLarge(64)), "{err:?}");
}

/// Nested SVG images exceeding `MAX_NESTED_SVG_IMAGES` are left out with a warning note (#3564).
#[test]
fn nested_svg_images_past_count_cap_are_left_out() {
    let inner = r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="5" height="5"/></svg>"#;
    let nested = format!("data:image/svg+xml;base64,{}", vectorcraft_svg::base64_encode(inner.as_bytes()));
    let images = format!(r#"<image href="{nested}" width="10" height="10"/>"#).repeat(MAX_NESTED_SVG_IMAGES + 10);
    let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="500" height="500">{images}</svg>"#);
    let (_d, warnings) = import_with(&svg, &ImportOptions::default()).unwrap();
    assert!(warnings.iter().any(|w| w.contains(&format!("more than {MAX_NESTED_SVG_IMAGES} nested SVG images"))));
}

/// A data URL shown by `<use>` elements, in the SVG and in an SVG image of it, imports as one
/// image shown at each use.
#[test]
fn data_url_images_shown_by_uses_import_at_each_use() {
    let png = vectorcraft_svg::base64_encode(&png(1, 1));
    let image = format!(r#"<image id="p" href="data:image/png;base64,{png}" width="4" height="4"/>"#);
    let uses = r##"<use href="#p" x="5"/>"##.repeat(3);
    let inner = format!(r#"<svg {SVG_NS} width="20" height="10"><defs>{image}</defs>{uses}</svg>"#);
    let (d, w) = import_with_report(&svg(&format!("<defs>{image}</defs>{uses}{}", image_of("image/svg+xml", &inner)))).unwrap();
    assert!(w.is_empty(), "{w:?}");
    let found = images(&d);
    assert_eq!(found.len(), 6);
    assert!(found.iter().all(|(_, im)| im.key == found[0].1.key && (im.width, im.height) == (1, 1)));
}

/// Nested SVG images that can't be read: text that isn't XML, and an SVG without a size.
const BROKEN_SVG_IMAGES: [&str; 2] =
    [r#"<svg xmlns="http://www.w3.org/2000/svg" width="10"#, r#"<svg xmlns="http://www.w3.org/2000/svg" width="0" height="0"/>"#];
const SMALL_SVG_IMAGE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="5" height="5"/></svg>"#;

/// `broken` images showing the broken SVG images in turn from data URLs, then `good` images
/// showing a rectangle.
fn broken_then_good(broken: usize, good: usize) -> String {
    let broken: String = (0..broken).map(|i| image_of("image/svg+xml", BROKEN_SVG_IMAGES[i % 2])).collect();
    format!(r#"<svg {SVG_NS} width="500" height="500">{broken}{}</svg>"#, image_of("image/svg+xml", SMALL_SVG_IMAGE).repeat(good))
}

/// Only nested SVG images that decode count toward `MAX_NESTED_SVG_IMAGES`: an image after that
/// many broken ones, from data URLs or a linked file shown again and again, is imported, and the
/// images past that many decoded ones are still left out.
#[test]
fn broken_nested_svg_images_do_not_use_up_the_image_allowance() {
    let allowance = |w: &[String]| w.iter().any(|w| w.contains(&format!("more than {MAX_NESTED_SVG_IMAGES} nested SVG images")));
    let (d, w) = import_with(&broken_then_good(MAX_NESTED_SVG_IMAGES + 10, 1), &ImportOptions::default()).unwrap();
    assert_eq!(rects(&d), 1, "{w:?}");
    assert_eq!(left_out(&w), [NOT_SVG, NO_SIZE]);
    let (d, w) = import_with(&broken_then_good(10, MAX_NESTED_SVG_IMAGES + 1), &ImportOptions::default()).unwrap();
    assert_eq!(rects(&d), MAX_NESTED_SVG_IMAGES, "{w:?}");
    assert!(allowance(&w), "{w:?}");

    let dir = folder("brokensvgimages");
    std::fs::write(dir.join("img").join("broken.svg"), BROKEN_SVG_IMAGES[0]).unwrap();
    std::fs::write(dir.join("img").join("good.svg"), SMALL_SVG_IMAGE).unwrap();
    let reads = std::sync::atomic::AtomicUsize::new(0);
    let counted = |path: &str| {
        reads.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        read(path)
    };
    let body = format!(
        r#"{}<image href="img/good.svg" width="10" height="10"/>"#,
        r#"<image href="img/broken.svg" width="10" height="10"/>"#.repeat(MAX_NESTED_SVG_IMAGES + 10)
    );
    let folder = dir.to_string_lossy();
    let (d, w) = import_with(&svg(&body), &ImportOptions { folder: Some(&folder), file: None, read: Some(&counted) }).unwrap();
    assert_eq!(rects(&d), 1, "{w:?}");
    assert_eq!(left_out(&w), [NOT_SVG]);
    assert_eq!(reads.into_inner(), 2, "each file is read once");
}

const UNREADABLE: &str = "images were left out: their data URLs are damaged, or hold no image VectorCraft reads";
const NOT_SVG: &str = "SVG images were left out: they aren't well-formed SVG, or their entities expand to too much text";
const NO_SIZE: &str = "SVG images were left out: their width or height is 0 or can't be used";
const NOT_HELD: &str = "images linked from embedded SVG images were left out: an embedded SVG image shows only the images it holds";

/// The warnings in `w` about images left out.
fn left_out(w: &[String]) -> Vec<&str> {
    w.iter().map(String::as_str).filter(|w| w.contains("left out")).collect()
}

/// An image from a data URL that can't be read, shown twice, is left out with one warning that
/// says why, and the rectangle after it is imported.
#[test]
fn images_from_data_urls_that_cannot_be_read_are_left_out_with_a_warning() {
    let base64 = |mime: &str, bytes: &[u8]| format!("data:{mime};base64,{}", vectorcraft_svg::base64_encode(bytes));
    let svg_image = |text: &str| base64("image/svg+xml", text.as_bytes());
    let header = &png(2, 2)[..8];
    for (what, href, expected) in [
        ("not base64", "data:image/png;base64,!!!!".to_string(), UNREADABLE),
        ("no comma", "data:image/png;base64".to_string(), UNREADABLE),
        ("a type that isn't read", base64("image/x-unknown", b"abc"), UNREADABLE),
        ("a PNG of its signature alone", base64("image/png", header), UNREADABLE),
        ("a TIFF of its signature alone", base64("image/tiff", b"II*\0"), UNREADABLE),
        ("SVG cut short", svg_image(BROKEN_SVG_IMAGES[0]), NOT_SVG),
        ("XML that isn't SVG", svg_image(r#"<html xmlns="http://www.w3.org/1999/xhtml"/>"#), NOT_SVG),
        ("SVGZ cut short", base64("image/svg+xml", &[0x1f, 0x8b, 8, 0]), NOT_SVG),
        ("an SVG of size 0", svg_image(BROKEN_SVG_IMAGES[1]), NO_SIZE),
        ("no comma, after a no-break space", "\u{a0}data:image/png;base64".to_string(), UNREADABLE),
        ("no comma, a tab in the scheme", "da&#9;ta:image/png;base64".to_string(), UNREADABLE),
        ("no comma, a line break in the scheme", "data&#10;:image/png;base64".to_string(), UNREADABLE),
        ("a link in embedded SVG", svg_image(&svg(r#"<image href="a.png" width="9" height="9"/>"#)), NOT_HELD),
    ] {
        let image = format!(r#"<image href="{href}" width="20" height="10"/>"#);
        let (d, w) = import_with_report(&svg(&format!(r#"{image}{image}<rect width="5" height="5"/>"#))).unwrap();
        assert_eq!(left_out(&w), [expected], "{what}");
        assert_eq!((images(&d).len(), rects(&d)), (0, 1), "{what}");
    }
}

/// An image with a size whose pixels can't be read keeps its place, with one warning however many
/// images there are, embedded or linked.
#[test]
fn images_whose_pixels_cannot_be_read_are_kept_with_a_warning() {
    // The signature and the header of a PNG file, without its pixels.
    let (one, two) = (png(2, 2), png(3, 3));
    let (one, two) = (&one[..33], &two[..33]);
    let dir = folder("headersalone");
    std::fs::write(dir.join("img").join("cut.png"), two).unwrap();
    let image = |href: &str| format!(r#"<image href="{href}" width="9" height="9"/>"#);
    let embedded = [one, two].map(|png| image(&format!("data:image/png;base64,{}", vectorcraft_svg::base64_encode(png)))).concat();
    let linked = image("img/cut.png");
    let both = format!("{embedded}{linked}");
    for (what, shown, count) in [("embedded", embedded, 2), ("linked", linked, 1), ("both", both, 3)] {
        let (d, w) = open_in(&dir, &format!(r#"{shown}<rect width="5" height="5"/>"#));
        assert_eq!((images(&d).len(), rects(&d)), (count, 1), "{what}: {w:?}");
        assert_eq!(w, ["images can't be shown: their pixels can't be read, and the files may be damaged"], "{what}");
    }
}

/// An image with `visibility="hidden"` whose pixels can't be read gives the warning of a shown one,
/// embedded or linked, and is not imported. One that is read gives none.
#[test]
fn hidden_images_whose_pixels_cannot_be_read_give_a_warning() {
    let whole = png(2, 2);
    let dir = folder("hiddenheadersalone");
    std::fs::write(dir.join("img").join("cut.png"), &whole[..33]).unwrap();
    std::fs::write(dir.join("img").join("whole.png"), &whole).unwrap();
    let data = |png: &[u8]| format!("data:image/png;base64,{}", vectorcraft_svg::base64_encode(png));
    for (what, href, read) in [
        ("embedded", data(&whole[..33]), false),
        ("linked", "img/cut.png".to_string(), false),
        ("embedded and read", data(&whole), true),
        ("linked and read", "img/whole.png".to_string(), true),
    ] {
        let image = format!(r#"<image href="{href}" width="9" height="9" visibility="hidden"/>"#);
        let (d, w) = open_in(&dir, &format!(r#"{image}{image}<rect width="5" height="5"/>"#));
        assert_eq!((images(&d).len(), d.images.len(), rects(&d)), (0, 0, 1), "{what}: {w:?}");
        let expected: &[&str] = if read { &[] } else { &["images can't be shown: their pixels can't be read, and the files may be damaged"] };
        assert_eq!(w, expected, "{what}");
    }
}

/// Images that are read give no warning, nor does a broken one that isn't shown. A data URL whose
/// scheme is in capitals, or has a tab in it, is one too, not the name of a file.
#[test]
fn images_that_are_read_or_not_shown_give_no_warning_that_they_are_left_out() {
    let data = vectorcraft_svg::base64_encode(&png(2, 2));
    let shown = ["data", "DATA", "da&#9;ta"].map(|scheme| format!(r#"<image href="{scheme}:image/png;base64,{data}" width="9" height="9"/>"#));
    let body =
        format!("<defs>{}</defs>{}{}", image_of("image/svg+xml", BROKEN_SVG_IMAGES[0]), shown.concat(), image_of("image/svg+xml", SMALL_SVG_IMAGE));
    let (d, w) = open_in(&folder("readimages"), &body);
    assert_eq!((images(&d).len(), rects(&d)), (3, 1), "{w:?}");
    assert!(w.is_empty(), "{w:?}");
}

/// The `<use>`s that link to art in another file are left out with one warning that counts them,
/// each once however often the art or the SVG image it is in is shown or read. Distinct linked SVG
/// files count separately. One in hidden art that comes in as hidden objects counts, but not one in other
/// hidden art, such as art that a link names or art in an SVG image. Those of art in the same SVG and those
/// in art that isn't imported give none.
#[test]
fn use_elements_linking_to_other_files_are_left_out_with_one_warning() {
    let one = "1 use element was left out: the art it links to in another file wasn't read";
    let two = "2 use elements were left out: the art they link to in another file wasn't read";
    let outside = r##"<use href="other.svg#a"/><use xlink:href="other.svg"/>"##;
    let embedded = image_of("image/svg+xml", &svg(r##"<use href="other.svg#a"/>"##));
    let hidden = r##"<g display="none"><use href="other.svg#a"/></g>"##;
    let cases = [
        ("two", outside.to_string(), vec![two]),
        ("in a hidden group", hidden.to_string(), vec![one]),
        ("hidden itself", r##"<use display="none" href="other.svg#a"/>"##.to_string(), vec![one]),
        ("hidden by a style", r##"<use style="display:none" href="other.svg#a"/>"##.to_string(), vec![one]),
        ("in hidden art that a link names", format!(r##"<g id="h" display="none">{outside}</g><use href="#h"/>"##), vec![]),
        ("in hidden art of a nested svg", format!("<svg>{hidden}</svg>"), vec![one]),
        ("in a hidden nested svg", format!(r#"<svg display="none">{outside}</svg>"#), vec![two]),
        ("in a hidden switch", format!(r#"<switch display="none"><g>{outside}</g>{hidden}</switch>"#), vec![two]),
        ("in hidden art of an SVG image", image_of("image/svg+xml", &svg(hidden)), vec![]),
        ("in art shown twice", format!(r##"<defs><g id="g">{outside}</g></defs><use href="#g"/><use href="#g"/>"##), vec![two]),
        ("in an SVG image shown twice", embedded.repeat(2), vec![one]),
        ("the art of a switch", r#"<switch><use href="other.svg"/><g/></switch>"#.to_string(), vec![one]),
        ("after an unknown switch child", r#"<switch><video/><use href="other.svg"/></switch>"#.to_string(), vec![one]),
        ("both links, the plain one in the SVG", r##"<rect id="r"/><use xlink:href="other.svg#a" href="#r"/>"##.to_string(), vec![]),
        ("in the SVG", r##"<g id="g"/><use href="#g"/><use href=" #g"/>"##.to_string(), vec![]),
        ("no link", r#"<use/><use href=""/>"#.to_string(), vec![]),
        ("not shown", format!(r#"<defs>{outside}</defs><symbol id="s">{outside}</symbol>"#), vec![]),
        ("in a mask that only art not shown has", format!(r##"<mask id="m">{outside}</mask><defs><g mask="url(#m)"/></defs>"##), vec![]),
        (
            "in a pattern that no shape takes",
            format!(r##"<pattern id="p" width="9" height="9">{outside}</pattern><g fill="url(#p)"><path d="M0 0" fill="red"/></g>"##),
            vec![],
        ),
        ("not the art of a switch", r#"<switch><g/><use href="other.svg"/></switch>"#.to_string(), vec![]),
        ("in a language not read", r#"<use systemLanguage="ja" href="other.svg"/>"#.to_string(), vec![]),
    ];
    for (what, body, expected) in cases {
        let (d, w) = import_with_report(&svg(&format!(r#"{body}<rect width="5" height="5"/>"#))).unwrap();
        assert_eq!(left_out(&w), expected, "{what}");
        assert_eq!(rects(&d), 1, "{what}");
    }

    let dir = folder("externaluses");
    let linked = svg_file(r#"<use href="other.svg#a"/>"#);
    for name in ["a.svg", "b.svg"] {
        std::fs::write(dir.join("img").join(name), linked.as_bytes()).unwrap();
    }
    let a = r#"<image href="img/a.svg" width="20" height="20"/>"#;
    let b = r#"<image href="img/b.svg" width="20" height="20"/>"#;
    let (d, w) = open_in(&dir, &format!("{a}{a}{b}"));
    assert_eq!(rects(&d), 3, "{w:?}");
    assert_eq!(left_out(&w), [two]);

    let linked = svg_file(r#"<image href="self.svg" width="10" height="10"/><use href="other.svg#a"/>"#);
    std::fs::write(dir.join("img").join("self.svg"), linked.as_bytes()).unwrap();
    let body = r#"<image href="img/self.svg" width="20" height="20"/><image href="./img/self.svg" x="50" width="20" height="20"/>"#;
    let (d, w) = open_in(&dir, body);
    assert_eq!(rects(&d), 2, "{w:?}");
    assert_eq!(left_out(&w), [one]);

    for (name, other) in [("a.svg", "b.svg"), ("b.svg", "a.svg")] {
        let linked = svg_file(&format!(r#"<image href="{other}" width="10" height="10"/><use href="{other}#a"/>"#));
        std::fs::write(dir.join("img").join(name), linked.as_bytes()).unwrap();
    }
    let (_, w) = open_in(&dir, &format!("{a}{b}"));
    assert_eq!(left_out(&w), [two]);
}

/// Such a `<use>` in what a mask, a pattern, a clip path or a filter shows counts too, and so does each
/// one that an XML entity makes or a symbol holds when a local `<use>` shows it. Hidden ones there don't.
#[test]
fn use_elements_linking_to_other_files_count_in_resources_and_entities() {
    let outside = r##"<use href="other.svg#a"/>"##;
    let hidden = r##"<use display="none" href="other.svg#a"/>"##;
    let resources = format!(
        r##"<defs><g id="g">{outside}</g><pattern id="p" width="9" height="9">{outside}{hidden}</pattern></defs>
        <mask id="m">{hidden}<g fill="url(#p)"><rect width="9" height="9"/></g></mask><clipPath id="c">{outside}{hidden}</clipPath>
        <filter id="f"><feImage href="#g"/></filter><g mask="url(#m)" clip-path="url(#c)" filter="url(#f)"><rect width="9" height="9"/></g>"##
    );
    let entity = format!("<!DOCTYPE svg [<!ENTITY u '{outside}'>]>{}", svg("&u;<g>&u;</g>"));
    let context_fill = format!(
        r##"<defs><pattern id="p" width="9" height="9">{outside}{outside}</pattern>
        <rect id="r" width="9" height="9" fill="context-fill"/></defs><use href="#r" fill="url(#p)"/>"##
    );
    let symbol = format!(r##"<symbol id="s" systemLanguage="ja">{outside}{outside}{hidden}</symbol><use href="#s"/>"##);
    let cases = [("resources", svg(&resources), 3), ("entities", entity, 2), ("context fill", svg(&context_fill), 2), ("symbol", svg(&symbol), 2)];
    for (what, text, count) in cases {
        let (_, w) = import_with_report(&text).unwrap();
        let expected = format!("{count} use elements were left out: the art they link to in another file wasn't read");
        assert_eq!(left_out(&w), [expected], "{what}");
    }
}

/// `count` rectangles, each with a filter that shows `<feImage>` `image` where the rectangle is.
fn filtered_by_image(image: &str, count: usize) -> String {
    let rects = r#"<rect width="50" height="50" filter="url(#f)"/>"#.repeat(count);
    format!(r#"<filter id="f">{image}<feComposite in2="SourceGraphic" operator="in"/></filter>{rects}"#)
}

/// An image that a filter kept as an effect holds and whose pixels can't be read gives one warning,
/// the one it gives outside a filter, and the effect is kept. An image that can be read gives none,
/// nor does one in a filter that nothing uses.
#[test]
fn filter_images_whose_pixels_cannot_be_read_give_a_warning() {
    let whole = png(2, 2);
    let image = |png: &[u8]| format!(r#"<feImage href="data:image/png;base64,{}"/>"#, vectorcraft_svg::base64_encode(png));
    // The signature and the header of a PNG file, without its pixels.
    let cut = image(&whole[..33]);
    let damaged = "images can't be shown: their pixels can't be read, and the files may be damaged";
    for (what, body, count, expected) in [
        ("damaged", filtered_by_image(&cut, 2), 2, vec![damaged]),
        ("whole", filtered_by_image(&image(&whole), 2), 2, vec![]),
        ("unused", format!(r#"{}<rect width="5" height="5"/>"#, filtered_by_image(&cut, 0)), 0, vec![]),
    ] {
        let (d, w) = import_with_report(&svg(&body)).unwrap();
        assert_eq!(w, expected, "{what}");
        let kept = art(&d).iter().flat_map(|n| &n.appearance.effects).filter(|e| e.id == vectorcraft_effects::SVG_FILTER).count();
        assert_eq!(kept, count, "{what}");
    }
}

/// The SVG filters that the objects of `d` have as effects, as XML.
fn kept_filters(d: &Document) -> Vec<String> {
    let effects = art(d).into_iter().flat_map(|n| &n.appearance.effects).filter(|e| e.id == vectorcraft_effects::SVG_FILTER);
    effects.map(|e| e.params["xml"].as_str().unwrap().to_string()).collect()
}

/// The warning that names the one file that the tests here have filters hold.
const EMBEDDED: &str = "images linked from filters are embedded in the document: img/a.png";

/// A PNG file that a filter links to is held by the filter as a data URL: the document draws it, also
/// saved and opened again without the file, and SVG export writes it. A warning names the file. An image
/// of the SVG that links to the file stays linked.
#[test]
fn a_file_linked_from_a_filter_is_held_by_the_filter() {
    let picture = png(2, 2);
    let data = format!("data:image/png;base64,{}", vectorcraft_svg::base64_encode(&picture));
    let (embedded, _) = import_with_report(&svg(&filtered_by_image(&format!(r#"<feImage href="{data}"/>"#), 1))).unwrap();
    let embedded = render_artboard(&embedded);
    let image = r#"<image x="120" href="img/a.png" width="9" height="9"/>"#;
    for (what, links, beside, linked) in [
        ("href", r#"href="img/a.png""#, "", 0),
        ("xlink:href", r#"xlink:href="img/a.png""#, "", 0),
        ("both", r#"href="img/a.png" xlink:href="img/none.png""#, "", 0),
        ("beside an image of the file", r#"href="img/a.png""#, image, 1),
    ] {
        let dir = folder("filterfile");
        std::fs::write(dir.join("img").join("a.png"), &picture).unwrap();
        let (d, w) = open_in(&dir, &format!("{}{beside}", filtered_by_image(&format!("<feImage {links}/>"), 1)));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(w, [EMBEDDED], "{what}");
        assert_eq!(images(&d).iter().filter(|(_, im)| im.link.is_some()).count(), linked, "{what}");
        let back: Document = serde_json::from_str(&serde_json::to_string(&d).unwrap()).unwrap();
        let [xml] = &kept_filters(&back)[..] else { panic!("{what}: one filter is kept") };
        assert!(xml.contains(&format!(r#"href="{data}""#)), "{what}: {xml}");
        let drawn = render_artboard(&back);
        assert_pixel(&drawn, 10, 10, [10, 200, 30, 255], 12);
        assert_pixel(&drawn, 60, 60, [255; 4], 0);
        if linked == 0 {
            assert_similar(&drawn, &embedded, 1.0, 0.0);
        }
        let out = vectorcraft_svg::export(&back, &Default::default());
        assert!(out.contains(&format!(r#"<feImage xlink:href="{data}"/>"#)), "{what}: {out}");
    }
}

/// A TIFF that a filter in use links to warns about the extra channel that isn't shown, as one an
/// `<image>` draws does, also when an `<image>` that isn't drawn links to the file too. A filter that
/// nothing uses gives no warning.
#[test]
fn a_tiff_held_by_a_filter_warns_about_its_extra_channel() {
    let channels = [vec![100; 4], vec![100; 4], vec![100; 4], vec![100; 4]];
    let tiff =
        vectorcraft_testkit::tiff::Tiff { width: 2, height: 2, photometric: 2, bits: 8, extra: &[0], channels: &channels, ..Default::default() };
    let dir = folder("filterextrachannel");
    std::fs::write(dir.join("img").join("a.tif"), vectorcraft_testkit::tiff::tiff(&tiff)).unwrap();
    let undrawn = r#"<defs><image href="img/a.tif" width="9" height="9"/></defs>"#;
    for (what, beside, uses) in [("used", "", 1), ("beside an image that isn't drawn", undrawn, 1), ("unused", "", 0)] {
        let (d, w) = open_in(&dir, &format!("{}{beside}", filtered_by_image(r#"<feImage href="img/a.tif"/>"#, uses)));
        assert_eq!(kept_filters(&d).len(), uses, "{what}");
        let lost: Vec<&str> = w.iter().map(String::as_str).filter(|w| vectorcraft_svg::is_loss(w)).collect();
        assert_eq!(lost, vec!["extra channels of TIFF images aren't shown"; uses], "{what}: {w:?}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A filter holds a BigTIFF file that it links to, as it holds a TIFF.
#[test]
fn a_filter_holds_a_bigtiff_file() {
    use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, SampleType, encode};

    let img = Image::from_raw(2, 1, ChannelLayout::Rgb, SampleType::U8, vec![10, 200, 30, 10, 200, 30]).unwrap();
    let dir = folder("filterbigtiff");
    for big in [false, true] {
        let tif = encode(&img, Format::Tiff, &EncodeOptions { tiff_bigtiff: big, ..Default::default() }).unwrap();
        std::fs::write(dir.join("img").join("a.tif"), tif).unwrap();
        let (d, w) = open_in(&dir, &filtered_by_image(r#"<feImage href="img/a.tif"/>"#, 1));
        assert_eq!(w, ["images linked from filters are embedded in the document: img/a.tif"], "BigTIFF: {big}");
        assert_eq!(kept_filters(&d).len(), 1, "BigTIFF: {big}");
        assert_pixel(&render_artboard(&d), 10, 10, [10, 200, 30, 255], 12);
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The filter of an object that a `<use>` shows from another SVG file holds the PNG file that its
/// `<feImage>` links to, from the folder of that other file: the document draws it, also saved and opened
/// again without the files, and a warning names the PNG file. A link that leads to no file from there is
/// left out with a warning.
#[test]
fn a_file_linked_from_a_filter_of_another_svg_is_held_by_the_filter() {
    let picture = png(2, 2);
    let data = format!("data:image/png;base64,{}", vectorcraft_svg::base64_encode(&picture));
    let linked = "images linked from filters were left out: a filter shows only the images it holds";
    for (href, held) in [("a.png", true), ("img/a.png", false)] {
        let dir = folder("filterotherfile");
        std::fs::write(dir.join("img").join("a.png"), &picture).unwrap();
        let other = format!(
            r##"<filter id="f"><feImage href="{href}"/><feComposite in2="SourceGraphic" operator="in"/></filter>
            <rect id="art" width="50" height="50" filter="url(#f)"/>"##
        );
        std::fs::write(dir.join("img").join("other.svg"), svg(&other)).unwrap();
        let (d, w) = open_in(&dir, r##"<use href="img/other.svg#art"/>"##);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(w.iter().any(|w| w == EMBEDDED), held, "{href}: {w:?}");
        assert_eq!(left_out(&w).contains(&linked), !held, "{href}: {w:?}");
        assert_eq!(w.iter().any(|w| vectorcraft_svg::is_loss(w)), !held, "{href}: {w:?}");
        let back: Document = serde_json::from_str(&serde_json::to_string(&d).unwrap()).unwrap();
        let filters = kept_filters(&back);
        assert_eq!(filters.len(), usize::from(held), "{href}");
        assert!(filters.iter().all(|xml| xml.contains(&format!(r#"href="{data}""#))), "{href}: {filters:?}");
        if held {
            let drawn = render_artboard(&back);
            assert_pixel(&drawn, 10, 10, [10, 200, 30, 255], 12);
            assert_pixel(&drawn, 60, 60, [255; 4], 0);
        }
    }
}

/// The warning names a file only when the document holds it: a group nested too deep is merged into the
/// one around it, and its filter goes with it.
#[test]
fn a_file_of_a_filter_the_document_does_not_keep_is_not_named() {
    let dir = folder("filterdeep");
    std::fs::write(dir.join("img").join("a.png"), png(2, 2)).unwrap();
    let filter = filtered_by_image(r#"<feImage href="img/a.png"/>"#, 0);
    let opened = |depth: usize| {
        let around: String = (0..depth).map(|i| format!(r#"<g id="g{i}">"#)).collect();
        let rects = r#"<rect width="50" height="50"/><rect x="60" width="50" height="50"/>"#;
        open_in(&dir, &format!(r#"{filter}{around}<g filter="url(#f)">{rects}</g>{}"#, "</g>".repeat(depth)))
    };
    let (shallow, deep) = (opened(2), opened(vectorcraft_doc::MAX_DEPTH + 2));
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!((kept_filters(&shallow.0).len(), shallow.1), (1, vec![EMBEDDED.to_string()]));
    assert_eq!((kept_filters(&deep.0).len(), deep.1), (0, vec![vectorcraft_doc::depth::merged_note()]));
}

/// A symbolic link in the SVG's folder to a file elsewhere isn't followed for a filter.
#[cfg(unix)]
#[test]
fn a_filter_holds_no_file_that_a_symbolic_link_leads_to_elsewhere() {
    let dir = folder("filtersymlink");
    let own = dir.join("own");
    std::fs::create_dir_all(&own).unwrap();
    std::fs::write(dir.join("other.png"), png(2, 2)).unwrap();
    std::os::unix::fs::symlink(dir.join("other.png"), own.join("link.png")).unwrap();
    let (d, w) = open_in(&own, &filtered_by_image(r#"<feImage href="link.png"/>"#, 1));
    assert!(kept_filters(&d).is_empty());
    assert_eq!(left_out(&w), ["images linked from filters were left out: a filter shows only the images it holds"]);
}

/// Only a file in the SVG's folder is embedded in a filter, however the link is written: one that a path,
/// a `file:` URL or `..` leads to elsewhere is left out with a warning, also when an image links to it, and
/// so is every file when the SVG has no folder.
#[test]
fn a_filter_holds_only_files_in_the_folder_of_the_svg() {
    let dir = folder("filterfolder");
    let own = dir.join("own");
    std::fs::create_dir_all(own.join("img")).unwrap();
    std::fs::write(own.join("img").join("a.png"), png(2, 2)).unwrap();
    std::fs::write(dir.join("other.png"), png(2, 2)).unwrap();
    let written = |p: std::path::PathBuf| p.to_string_lossy().replace('\\', "/");
    let url = |p: String| format!("file:///{}", p.trim_start_matches('/'));
    let (inside, outside) = (written(own.join("img").join("a.png")), written(dir.join("other.png")));
    let filtered = |href: &str| filtered_by_image(&format!(r#"<feImage href="{href}"/>"#), 1);
    let linked = "images linked from filters were left out: a filter shows only the images it holds";
    let cases = [
        ("a path inside", inside.clone(), true),
        ("a URL inside", url(inside.clone()), true),
        ("back inside", "../own/img/a.png".to_string(), true),
        ("a path outside", outside.clone(), false),
        ("a URL outside", url(outside.clone()), false),
        ("the folder above", "../other.png".to_string(), false),
    ];
    for (what, href, held) in cases {
        let (d, w) = open_in(&own, &filtered(&href));
        assert_eq!(kept_filters(&d).len(), usize::from(held), "{what}");
        assert_eq!(w.iter().any(|w| w == EMBEDDED), held, "{what}: {w:?}");
        assert_eq!(left_out(&w).contains(&linked), !held, "{what}: {w:?}");
    }
    let image = r#"<image href="../other.png" width="9" height="9"/>"#;
    let (d, _) = open_in(&own, &format!("{image}{}", filtered("../other.png")));
    assert_eq!((images(&d).len(), kept_filters(&d).len()), (1, 0));
    let (d, w) = import_with(&svg(&filtered(&inside)), &ImportOptions { folder: None, file: None, read: Some(&read) }).unwrap();
    assert!(kept_filters(&d).is_empty());
    assert_eq!(left_out(&w), [linked]);
}

/// A PNG of `side` × `side` pixels that don't compress.
fn noise(side: u32) -> Vec<u8> {
    let mut v = 1u32;
    let mut next = || {
        v = v.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (v >> 24) as u8
    };
    let pixels = image::RgbaImage::from_fn(side, side, |_, _| image::Rgba([next(), next(), next(), next()]));
    let mut out = std::io::Cursor::new(vec![]);
    pixels.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

/// The files that filters link to take at most 64 MB in the objects' effects, once for each object: the
/// objects past that are drawn without the filter, with a warning. Filters that nothing uses don't count.
#[test]
fn files_in_the_filters_of_many_objects_share_a_limit() {
    let dir = folder("filterobjects");
    let picture = noise(90);
    std::fs::write(dir.join("img").join("a.png"), &picture).unwrap();
    let url = "data:image/png;base64,".len() + picture.len().div_ceil(3) * 4;
    let most = (64 << 20) / url;
    let fe = r#"<feImage href="img/a.png"/>"#;
    let linked = "images linked from filters were left out: a filter shows only the images it holds";
    let (d, w) = open_in(&dir, &filtered_by_image(fe, most + 2));
    assert_eq!(kept_filters(&d).len(), most);
    assert_eq!(left_out(&w), [linked]);
    assert!(w.iter().any(|w| w.starts_with("filter ") && w.contains("isn't supported")), "{w:?}");

    let many = "url(#f) ".repeat(most + 1);
    let body = format!(r#"<rect width="50" height="50" filter="{many}"/>{}"#, filtered_by_image(fe, 1));
    let (d, w) = open_in(&dir, &body);
    assert_eq!(kept_filters(&d).len(), 1);
    assert_eq!(left_out(&w), [linked]);

    let unused: String = (0..most + 2).map(|i| format!(r#"<filter id="u{i}">{fe}</filter>"#)).collect();
    let (d, w) = open_in(&dir, &format!("{unused}{}", filtered_by_image(fe, 1)));
    assert_eq!(kept_filters(&d).len(), 1);
    assert_eq!(w, [EMBEDDED]);

    let uses = r##"<use xlink:href="#tile"/>"##.repeat(most + 2);
    let body = format!(
        r##"<defs><filter id="f">{fe}<feComposite in2="SourceGraphic" operator="in"/></filter>
        <symbol id="tile" overflow="visible"><rect width="50" height="50" filter="url(#f)"/></symbol></defs>{uses}"##
    );
    let (d, w) = open_in(&dir, &body);
    assert_eq!(w, [EMBEDDED]);
    let [symbol] = &d.symbols[..] else { panic!("one symbol is kept") };
    let mut filters = 0;
    symbol.art.walk(&mut |n| filters += n.appearance.effects.iter().filter(|e| e.id == vectorcraft_effects::SVG_FILTER).count());
    assert_eq!(filters, 1);
    assert_eq!(art(&d).into_iter().filter(|n| matches!(n.kind, NodeKind::SymbolInstance { .. })).count(), most + 2);
}

/// A filter whose embedded picture is longer than 64 KB is kept, and exporting it and importing that gives
/// the same filter. Such pictures take at most 64 MB in the effects of all objects.
#[test]
fn a_filter_keeps_a_large_embedded_picture() {
    let url = format!("data:image/png;base64,{}", vectorcraft_svg::base64_encode(&noise(200)));
    let fe = format!(r#"<feImage href="{url}"/>"#);
    let (d, w) = import_with_report(&svg(&filtered_by_image(&fe, 1))).unwrap();
    assert!(w.is_empty(), "{w:?}");
    let [kept] = &kept_filters(&d)[..] else { panic!("the filter is kept") };
    assert_eq!((kept.matches(&url).count(), url.len() > 64 << 10), (1, true));
    let again = vectorcraft_svg::import(&vectorcraft_svg::export(&d, &Default::default())).unwrap();
    let [again] = &kept_filters(&again)[..] else { panic!("the exported filter is kept") };
    assert_eq!(again.matches(&url).count(), 1);

    let most = (64 << 20) / url.len();
    let (d, w) = import_with_report(&svg(&filtered_by_image(&fe, most + 2))).unwrap();
    assert_eq!(kept_filters(&d).len(), most);
    assert_eq!(w, ["filters were left out: the pictures in the filters of all objects take too much memory together"]);
}

/// The shapes that import puts in empty layers with a filter take no filter from a style rule for paths, so
/// they leave the memory for the filters' pictures to the art after them.
#[test]
fn empty_layers_take_no_filter_from_a_style_rule() {
    let url = format!("data:image/png;base64,{}", vectorcraft_svg::base64_encode(&noise(200)));
    let layers = r#"<g filter="url(#Blur)"><g data-vc-layer="layer"/></g>"#.repeat((64 << 20) / url.len() + 1);
    let body = format!(
        r##"<style>path {{ filter: url(#f) }}</style><filter id="Blur"><feGaussianBlur stdDeviation="2"/></filter>{layers}<g id="Last">{}</g>"##,
        filtered_by_image(&format!(r#"<feImage href="{url}"/>"#), 1)
    );
    let (d, w) = import_with_report(&svg(&body)).unwrap();
    assert_eq!(w, Vec::<String>::new());
    let filters: Vec<bool> = art(&d).iter().map(|n| n.appearance.effects.iter().any(|e| e.id == vectorcraft_effects::SVG_FILTER)).collect();
    assert_eq!(filters, [true], "the one object keeps its filter");
}

/// The uses of a symbol whose art passes the limit of the filters' files stay instances of it: each has the
/// filters that fitted when the symbol was made, all or some of them left out.
#[test]
fn a_symbol_made_past_the_filter_file_limit_keeps_its_instances() {
    let dir = folder("filterpastsymbol");
    let picture = noise(90);
    std::fs::write(dir.join("img").join("a.png"), &picture).unwrap();
    let url = "data:image/png;base64,".len() + picture.len().div_ceil(3) * 4;
    let most = (64 << 20) / url;
    let tile: String = (0..2).map(|i| format!(r#"<rect y="{}" width="50" height="50" filter="url(#f)"/>"#, i * 60)).collect();
    let symbol = format!(r#"<symbol id="tile" overflow="visible">{tile}</symbol>"#);
    let uses = r##"<use xlink:href="#tile"/>"##.repeat(3);
    for fitting in [0, 1] {
        let before = filtered_by_image(r#"<feImage href="img/a.png"/>"#, most - fitting);
        let (d, w) = open_in(&dir, &format!("{symbol}{before}{uses}"));
        let [symbol] = &d.symbols[..] else { panic!("one symbol is made") };
        let mut filters = 0;
        symbol.art.walk(&mut |n| filters += n.appearance.effects.iter().filter(|e| e.id == vectorcraft_effects::SVG_FILTER).count());
        assert_eq!(filters, fitting);
        let instances = art(&d).into_iter().filter(|n| matches!(n.kind, NodeKind::SymbolInstance { .. })).count();
        assert_eq!(instances, 3, "{fitting}");
        assert_eq!(left_out(&w), ["images linked from filters were left out: a filter shows only the images it holds"]);
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The patterns and symbols that are first shown by a use of a symbol that comes in as plain art count
/// toward the 64 MB that the files in the objects' effects may take: those past it have no filter.
#[test]
fn definitions_created_during_symbol_comparisons_share_the_filter_file_limit() {
    let dir = folder("filterdefinitions");
    let picture = noise(90);
    std::fs::write(dir.join("img").join("a.png"), &picture).unwrap();
    let url = "data:image/png;base64,".len() + picture.len().div_ceil(3) * 4;
    let most = (64 << 20) / url;
    let patterns: String = (0..most + 2)
        .map(|i| {
            format!(
                r##"<pattern id="p{i}" width="50" height="50" patternUnits="userSpaceOnUse">
                <rect width="50" height="50" filter="url(#f)"/></pattern>"##
            )
        })
        .collect();
    let uses: String = (0..most + 2).map(|i| format!(r##"<use href="#tile" fill="url(#p{i})"/>"##)).collect();
    // Only the last use gives the tile's rect a mask. Its art introduces another symbol during the comparison.
    let body = format!(
        r##"<defs>
        <filter id="f"><feImage href="img/a.png"/><feComposite in2="SourceGraphic" operator="in"/></filter>
        <symbol id="tile" overflow="visible" mask="inherit"><rect width="50" height="50" mask="inherit"/></symbol>
        <symbol id="nested" overflow="visible"><rect width="50" height="50" filter="url(#f)"/></symbol>
        <mask id="m" maskUnits="userSpaceOnUse" x="0" y="0" width="50" height="50"><use href="#nested"/></mask>
        {patterns}</defs>
        <use href="#tile" fill="red"/>{uses}<use href="#tile" fill="red" mask="url(#m)"/>"##
    );
    let (d, w) = open_in(&dir, &body);
    let count_filters = |root: &Node| {
        let mut filters = 0;
        root.walk(&mut |n| filters += n.appearance.effects.iter().filter(|e| e.id == vectorcraft_effects::SVG_FILTER).count());
        filters
    };
    assert_eq!(d.patterns.len(), most + 2);
    assert_eq!(d.patterns.iter().flat_map(|p| &p.art).map(|n| count_filters(n)).sum::<usize>(), most);
    let nested = d.symbols.iter().find(|s| s.name == "nested").expect("the mask introduces a symbol");
    assert_eq!(count_filters(&nested.art), 0);
    assert_eq!(left_out(&w), ["images linked from filters were left out: a filter shows only the images it holds"]);
}

/// A file that a filter links to and can't hold (it can't be read, isn't a raster image, or is too large)
/// is left out with one warning. A filter that nothing uses gives none, and one whose file an image of
/// the SVG shows gives the one of a filter that can't be kept.
#[test]
fn images_linked_from_filters_are_left_out_with_one_warning() {
    let dir = folder("filterlink");
    std::fs::write(dir.join("img").join("a.png"), png(2, 2)).unwrap();
    std::fs::write(dir.join("img").join("a.svg"), SMALL_SVG_IMAGE).unwrap();
    // More than a filter may hold.
    std::fs::write(dir.join("img").join("large.png"), noise(520)).unwrap();
    let linked = "images linked from filters were left out: a filter shows only the images it holds";
    let fe = r#"<feImage href="img/none.png"/>"#;
    let too_large = filtered_by_image(r#"<feImage href="img/large.png"/>"#, 1);
    let image = r#"<image href="img/a.png" width="9" height="9"/>"#;
    let embedded = image_of("image/svg+xml", &svg(&filtered_by_image(fe, 1)));
    let damaged = filtered_by_image(r#"<feImage href="da&#9;ta:image/png;base64"/>"#, 1);
    // A name that starts as the keys that stand for data URLs do.
    let key = r#"<feImage href="vectorcraft-data-url-0.png"/>"#;
    for (what, body, shown, expected) in [
        ("missing", filtered_by_image(fe, 2), 0, vec![linked]),
        ("an SVG file", filtered_by_image(r#"<feImage href="img/a.svg"/>"#, 1), 0, vec![linked]),
        ("too large", too_large.clone(), 0, vec![linked]),
        ("named like a key", filtered_by_image(key, 1), 0, vec![linked]),
        ("beside an image of another file", format!("{image}{}", filtered_by_image(key, 1)), 1, vec![linked]),
        ("unused", filtered_by_image(fe, 0), 0, vec![]),
        ("in an embedded SVG", embedded, 0, vec![NOT_HELD]),
        ("missing ID in an embedded SVG", image_of("image/svg+xml", &svg(&filtered_by_image(r##"<feImage href="#missing"/>"##, 1))), 0, vec![]),
        (
            "blank image links in an embedded SVG",
            image_of("image/svg+xml", &svg(r#"<image href="" width="9" height="9"/><image href=" " width="9" height="9"/>"#)),
            0,
            vec![],
        ),
        ("a damaged data URL", damaged, 0, vec![UNREADABLE]),
    ] {
        let (d, w) = open_in(&dir, &body);
        assert_eq!(left_out(&w), expected, "{what}");
        assert_eq!(images(&d).len(), shown, "{what}");
    }
    let (d, w) = open_in(&dir, &format!(r#"<image href="img/large.png" width="9" height="9"/>{too_large}"#));
    assert_eq!(images(&d).len(), 1);
    let [one] = &w[..] else { panic!("{w:?}") };
    assert!(one.starts_with("filter ") && one.contains("isn't supported"), "{one}");
}

/// A linked SVG file that isn't well-formed is left out with one warning however often it is
/// shown, and a linked PNG without a size is a placeholder with one.
#[test]
fn linked_images_that_cannot_be_read_give_one_warning_each() {
    let dir = folder("unreadablelinks");
    std::fs::write(dir.join("img").join("broken.svg"), BROKEN_SVG_IMAGES[0]).unwrap();
    std::fs::write(dir.join("img").join("cut.png"), &png(2, 2)[..8]).unwrap();
    let uses = r##"<use href="#broken"/>"##.repeat(3);
    let body = format!(
        r#"<image id="broken" href="img/broken.svg" width="10" height="10"/>{uses}<image href="img/cut.png" width="10" height="10"/><rect width="5" height="5"/>"#
    );
    let (d, w) = open_in(&dir, &body);
    assert_eq!(left_out(&w), [NOT_SVG]);
    assert_eq!(w.iter().filter(|w| w.contains("cut.png") && w.contains("is not an image VectorCraft reads")).count(), 1, "{w:?}");
    let [(_, im)] = images(&d)[..] else { panic!("{} images: {w:?}", images(&d).len()) };
    assert!(d.images[&im.key].is_proxy(), "a placeholder");
    assert_eq!(rects(&d), 1, "{w:?}");
}

/// Every nested SVG image read, decoded or not, counts toward `MAX_NESTED_SVG_READS`: past it,
/// images are left out with a warning, also when `<use>` shows one broken linked file many times.
#[test]
fn nested_svg_images_are_read_at_most_max_nested_svg_reads_times() {
    let past = |w: &[String]| w.iter().any(|w| w.contains(&format!("read at most {MAX_NESTED_SVG_READS} times")));
    let (d, w) = import_with(&broken_then_good(MAX_NESTED_SVG_READS - 1, 1), &ImportOptions::default()).unwrap();
    assert_eq!(rects(&d), 1, "{w:?}");
    assert!(!past(&w), "{w:?}");
    let (d, w) = import_with(&broken_then_good(MAX_NESTED_SVG_READS, 1), &ImportOptions::default()).unwrap();
    assert_eq!(rects(&d), 0, "{w:?}");
    assert!(past(&w), "{w:?}");
    assert!(!w.iter().any(|w| w.contains(&format!("more than {MAX_NESTED_SVG_IMAGES} nested SVG images"))), "{w:?}");

    let dir = folder("brokensvguses");
    std::fs::write(dir.join("img").join("broken.svg"), BROKEN_SVG_IMAGES[0]).unwrap();
    std::fs::write(dir.join("img").join("good.svg"), SMALL_SVG_IMAGE).unwrap();
    let uses = r##"<use href="#broken"/>"##.repeat(2 * MAX_NESTED_SVG_READS);
    let body = format!(
        r#"<defs><g id="broken"><image href="img/broken.svg" width="10" height="10"/></g></defs>{uses}<image href="img/good.svg" width="10" height="10"/>"#
    );
    let (d, w) = open_in(&dir, &body);
    assert_eq!(rects(&d), 0, "{w:?}");
    assert!(past(&w), "{w:?}");
}

/// A nested SVG image that can't be read and is left out gives no warning about its text.
#[test]
fn broken_nested_svg_images_do_not_warn_about_their_text() {
    let text = |svg: &str| {
        let file = format!(r#"<svg {SVG_NS} width="50" height="50">{}</svg>"#, image_of("image/svg+xml", svg));
        let (_, w) = import_with(&file, &ImportOptions::default()).unwrap();
        w.iter().any(|w| w.contains("text inside an SVG image"))
    };
    assert!(!text(r#"<svg xmlns="http://www.w3.org/2000/svg" width="0" height="0"><text>Hi</text></svg>"#));
    assert!(text(r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><text>Hi</text></svg>"#));
}

/// #3566: entity references in element content count toward the expansion limit, as in
/// attributes. A 10 KB entity, a second entity that refers to it 250 times, and eight references
/// to the second inside `<desc>` would expand to about 20 MB from a file of a few KB: the import
/// refuses it before the XML reader expands anything. The namespace entities drawing apps write
/// (`&ns_svg;`) still import.
#[test]
fn entities_repeated_in_element_content_are_refused_and_namespace_entities_import() {
    let bomb = format!(
        r#"<!DOCTYPE svg [<!ENTITY a "{}"><!ENTITY b "{}">]><svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><desc>{}</desc><rect width="5" height="5"/></svg>"#,
        "x".repeat(10_000),
        "&a;".repeat(250),
        "&b;".repeat(8)
    );
    assert!(bomb.len() < 20_000, "{} bytes", bomb.len());
    match import_with(&bomb, &ImportOptions::default()) {
        Err(SvgError::Parse(e)) => assert!(e.contains("entities"), "{e}"),
        other => panic!("refused as a parse error, not {:?}", other.map(|(_, w)| w)),
    }
    let ns = r#"<?xml version="1.0"?><!DOCTYPE svg [<!ENTITY ns_svg "http://www.w3.org/2000/svg">]><svg xmlns="&ns_svg;" width="10" height="10"><rect width="5" height="5"/></svg>"#;
    let (d, _) = import_with(ns, &ImportOptions::default()).unwrap();
    assert_eq!(art(&d).len(), 1, "the rectangle");
}

/// Synthetic example from #16887, with the label inside a translated group.
#[test]
fn foreign_object_label_is_editable_multiline_text() {
    let input = r##"<svg xmlns="http://www.w3.org/2000/svg" width="220" height="100" viewBox="0 0 220 100">
  <rect x="10" y="10" width="200" height="80" fill="#cde"/>
  <g transform="translate(30 28)">
    <foreignObject width="160" height="44">
      <div xmlns="http://www.w3.org/1999/xhtml" style="text-align:center">
        <span><p style="margin:0">Check input<br/>Try again</p></span>
      </div>
    </foreignObject>
  </g>
</svg>"##;
    let (doc, warnings) = import_with(input, &ImportOptions::default()).unwrap();
    let labels = texts(&doc);
    assert_eq!(labels.len(), 1, "{warnings:?}");
    let t = labels[0];
    assert_eq!(t.plain_text(), "Check input\nTry again");
    assert_eq!(t.para.justify, vectorcraft_doc::Justify::Center);
    assert_frame(t, Rect::new(30.0, 28.0, 190.0, 72.0));
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    assert_eq!(layout.lines.len(), 2);
    assert!(!layout.overflow);
    assert!(warnings.is_empty(), "{warnings:?}");
}

fn texts(d: &Document) -> Vec<&vectorcraft_doc::TextObject> {
    art(d)
        .into_iter()
        .filter_map(|n| match &n.kind {
            NodeKind::Text(t) => Some(t.as_ref()),
            _ => None,
        })
        .collect()
}

fn assert_frame(t: &vectorcraft_doc::TextObject, expected: Rect) {
    let vectorcraft_doc::TextKind::Area { frame } = &t.kind else { panic!("expected area text") };
    let bounds = t.xf.transform_rect_bbox(frame.bounds().unwrap());
    assert!(bounds.origin().distance(expected.origin()) < 1e-5 && (bounds.size() - expected.size()).to_vec2().hypot() < 1e-5, "{bounds:?}");
}

/// The warnings about `<foreignObject>`s that importing `body` gives.
fn foreign_notes(body: &str) -> Vec<String> {
    let (_, w) = import_with(&svg(body), &ImportOptions::default()).unwrap();
    w.into_iter().filter(|w| w.contains("foreignObject")).collect()
}

/// A `<foreignObject>` with attributes `attributes` that holds `html`.
fn foreign(attributes: &str, html: &str) -> String {
    format!(r#"<foreignObject x="20" y="30" width="160" height="40" {attributes}>{html}</foreignObject>"#)
}

const LABEL: &str = r#"<div xmlns="http://www.w3.org/1999/xhtml">Label</div>"#;

/// A diagram can use a narrower font than the one available when opening it.
#[test]
fn a_narrow_nowrap_label_still_draws_its_text() {
    let label = |width: f64| {
        let input = svg(&format!(
            r#"<foreignObject width="{width}" height="22">
          <div xmlns="http://www.w3.org/1999/xhtml" style="white-space:nowrap;font-size:16px">W</div>
        </foreignObject>"#
        ));
        let (doc, _) = import_with_report(&input).unwrap();
        vectorcraft_text::layout(vectorcraft_text::FontDb::global(), texts(&doc)[0])
    };
    let wide = label(100.0);
    let narrow = label(wide.glyphs[0].advance * 0.8);
    assert_eq!(narrow.glyphs.len(), 1);
    assert!(!narrow.overflow);
}

#[test]
fn foreign_object_keeps_the_frame_and_styles_through_nested_transforms() {
    let input = svg(r##"<g transform="translate(5 8)" font-size="12">
      <g transform="scale(2)"><foreignObject x="3" y="4" width="70" height="48" transform="translate(2 1)">
        <div xmlns="http://www.w3.org/1999/xhtml" style="text-align:right;color:#123456">
          <p>One <span style="font-weight:bold;font-size:14px">two</span></p>
          <p>Three<br/><br/>four</p>
        </div>
      </foreignObject></g></g>"##);
    let (doc, warnings) = import_with_report(&input).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let labels = texts(&doc);
    assert_eq!(labels.len(), 1);
    let t = labels[0];
    assert_eq!(t.plain_text(), "One two\nThree\n\nfour");
    assert_frame(t, Rect::new(15.0, 18.0, 155.0, 114.0));
    assert_eq!(t.para.justify, vectorcraft_doc::Justify::Right);
    let bold = &t.runs.iter().find(|r| r.text.contains("two")).unwrap().style;
    assert!(bold.font_style.to_ascii_lowercase().contains("bold"));
    assert!((bold.size * t.xf.determinant().abs().sqrt() - 28.0).abs() < 1e-5);
    assert_eq!(bold.fill, vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb8(0x12, 0x34, 0x56)));
}

#[test]
fn foreign_object_imports_only_visible_text_without_a_drawn_fallback() {
    let label = foreign("", LABEL);
    let visible = foreign(
        "",
        r#"<div xmlns="http://www.w3.org/1999/xhtml">A<span hidden="">x</span><span style="display:none">y</span><span style="visibility:hidden">z</span>B</div>"#,
    );
    let html = foreign(r#"requiredExtensions="http://www.w3.org/1999/xhtml""#, LABEL);
    let input = svg(&format!(
        r#"
        <g display="none">{label}</g><g opacity="0">{label}</g><g visibility="hidden">{label}</g>
        <defs>{label}</defs>{visible}
        <switch>{label}<text y="20">Fallback</text></switch>
        <switch>{html}<rect width="8" height="8"/></switch>
        <switch>{html}<text y="20" visibility="hidden">Nothing</text></switch>"#
    ));
    let (doc, warnings) = import_with_report(&input).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(texts(&doc).iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["AB", "Fallback", "Label"]);
}

#[test]
fn foreign_object_leaves_mixed_content_out_without_reading_links() {
    let mixed = foreign("", r#"<div xmlns="http://www.w3.org/1999/xhtml">Partial<img src="x.png"/><script>bad()</script></div>"#);
    let embedded = foreign("", r#"<svg><image href="x.png" width="10" height="10"/></svg>"#);
    let input = svg(&format!("{mixed}{}{embedded}", foreign("", LABEL)));
    let refuse = |_: &str| panic!("foreign content must never read a file");
    let (doc, warnings) = import_with(&input, &ImportOptions { folder: Some("."), file: None, read: Some(&refuse) }).unwrap();
    assert_eq!(texts(&doc).iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Label"]);
    assert!(warnings.iter().any(|w| w.starts_with("2 objects") && w.contains("foreignObject")), "{warnings:?}");
    assert!(warnings.iter().any(|w| w.contains("inline scripts")), "{warnings:?}");
    assert!(import_within(&svg(&foreign("", LABEL)), &ImportOptions::default(), 0).is_err());
}

/// #14054: HTML content that a browser shows and import leaves out is counted in a warning.
#[test]
fn html_content_left_out_is_reported() {
    let div = |style: &str| foreign("", &format!(r#"<div xmlns="http://www.w3.org/1999/xhtml" style="{style}"/>"#));
    // Keep exercising the omission cases with a control, now that plain labels import.
    let control = r#"<div xmlns="http://www.w3.org/1999/xhtml"><button>Label</button></div>"#;
    let label = foreign("", control);
    let cases = [
        (label.clone(), 1),
        (format!("<g>{label}</g>{label}"), 2),
        // What Figma writes for the gradients SVG doesn't have.
        (div("background:conic-gradient(red, blue);height:100%;width:100%"), 1),
        (div("height:9px;background:0 0 / cover url(a.png)"), 1),
        (div("box-shadow:0 4px 8px rgba(0,0,0,.4)"), 1),
        (div("border:1px solid rgb(255 0 0)"), 1),
        (div("border-width:2px;border-style:solid;border-color:red"), 1),
        (div("border-top-style:dashed"), 1),
        (div("border-style:solid;border-width:0 5px 9px;border-color:transparent transparent red"), 1),
        // `fill` is for SVG only.
        (foreign("", r#"<div xmlns="http://www.w3.org/1999/xhtml" style="fill:none"><button>Label</button></div>"#), 1),
        (div("position:absolute;inset:0;background:red"), 1),
        (div("box-shadow:0 0 4px rgba(0,0,0,0), 0 4px 8px red"), 1),
        // The box is as tall as the one in it.
        (foreign("", r#"<div xmlns="http://www.w3.org/1999/xhtml" style="background:red"><div style="height:30px"/></div>"#), 1),
        (foreign("", r#"<progress xmlns="http://www.w3.org/1999/xhtml" value="1" max="2"/>"#), 1),
        (
            foreign(
                r#"requiredExtensions="http://www.w3.org/1998/Math/MathML""#,
                r#"<math xmlns="http://www.w3.org/1998/Math/MathML"><mi>x</mi></math>"#,
            ),
            1,
        ),
        // Browsers no longer read `requiredFeatures`; usvg does, and leaves the group out.
        (format!(r#"<g requiredFeatures="http://www.w3.org/TR/SVG11/feature#Extensibility">{label}</g>"#), 1),
        (foreign("", r#"<img xmlns="http://www.w3.org/1999/xhtml" src="a.png"/>"#), 1),
        // In a used symbol, once.
        (format!(r##"<symbol id="s">{label}</symbol><use href="#s"/><use href="#s" y="50"/>"##), 1),
        // A `<switch>` with nothing else, or nothing else that shows.
        (format!("<switch>{label}</switch>"), 1),
        (format!("<switch>{}<g/></switch>", foreign(r#"requiredExtensions="http://www.w3.org/1999/xhtml""#, control)), 1),
        (format!(r#"<switch>{label}<text x="20" y="50" visibility="hidden">Label</text></switch>"#), 1),
        (format!(r#"<switch>{label}<g display="none"><text x="20" y="50">Label</text></g></switch>"#), 1),
        // Other art that usvg leaves out, or that draws nothing.
        (format!(r#"<switch>{label}<text x="20" y="50" requiredFeatures="http://www.w3.org/TR/SVG11/feature#Font">Label</text></switch>"#), 1),
        (format!(r#"<switch>{label}<text x="20" y="50"><tspan display="none">Label</tspan></text></switch>"#), 1),
        (
            format!(
                r#"<switch>{label}<g><rect width="0" height="10"/><rect width="9" height="9" fill="none"/><ellipse rx="9" ry="0"/><path d="M10 10"/><polyline points="0,0"/><image width="9" height="9"/></g></switch>"#
            ),
            1,
        ),
        // Its own `visibility` shows it where the `<use>` that shows the group hides the rest.
        (format!(r##"<defs><g id="d"><g visibility="visible">{label}</g></g></defs><use href="#d" visibility="hidden"/>"##), 1),
        // usvg leaves out a `<use>` of a group that holds a `<use>` of it.
        (format!(r##"<defs><g id="d"><rect width="9" height="9"/><use href="#u"/></g></defs><switch>{label}<use id="u" href="#d"/></switch>"##), 1),
        // The other art leads back to the switch, or to the group around it.
        (format!(r##"<g id="around"><rect width="9" height="9"/><switch>{label}<use href="#around"/></switch></g>"##), 1),
        (format!(r##"<switch id="loop">{label}<use href="#loop"/></switch>"##), 1),
        // Import draws the group, not the text a browser without `<foreignObject>` never gets to.
        (format!(r#"<switch><g>{label}</g><text x="20" y="50">Label</text></switch>"#), 1),
    ];
    for (body, count) in cases {
        let w = foreign_notes(&body);
        assert!(matches!(w.as_slice(), [w] if w.starts_with(&count.to_string())), "{body}: {w:?}");
    }
}

#[test]
fn html_content_with_other_art_or_nothing_to_show_is_not_reported() {
    let label = foreign("", LABEL);
    let text = r#"<text x="20" y="50">Label</text>"#;
    let html = |html: &str| foreign("", &format!(r#"<div xmlns="http://www.w3.org/1999/xhtml">{html}</div>"#));
    for body in [
        // Other art in its place, as diagram tools write it.
        format!("<switch>{}{text}</switch>", foreign(r#"requiredFeatures="http://www.w3.org/TR/SVG11/feature#Extensibility""#, LABEL)),
        format!(r##"<defs><g id="t">{text}</g></defs><switch>{label}<g><use href="#t"/></g></switch>"##),
        format!("<switch>{text}{label}</switch>"),
        format!("<switch>{label}<style>text {{ fill: red }}</style>{text}</switch>"),
        format!(r#"<switch>{label}<ellipse rx="9"/></switch>"#),
        // A paint of its own, or the one its `<use>` stands in, whatever is around the original.
        format!(r#"<switch>{label}<text x="20" y="50" fill="none"><tspan fill="red">Label</tspan></text></switch>"#),
        format!(r##"<defs fill="none"><g id="t"><rect width="9" height="9"/></g></defs><switch>{label}<use href="#t"/></switch>"##),
        format!("<switch>{label}<g><switch>{label}{text}</switch></g></switch>"),
        // For an application only: Illustrator's own data.
        foreign(r#"requiredExtensions="http://ns.adobe.com/AdobeIllustrator/10.0/""#, LABEL),
        // Empty.
        foreign("", ""),
        html(" \n <span> </span><!-- none --><style>p { color: red }</style>"),
        html(
            r#"<p style="background: none; border: 0">&#160;</p><p style="background: red"/><p style="height: 9px; background: 0"/>
            <p style="border: 1px solid transparent"/><p style="border: solid 0 red"/><p style="border: 1px red"/>
            <p style="border-style: solid; border-width: 0"/><p style="border-style: solid; border-color: transparent"/>
            <p style="height: 9px; box-shadow: 0 4px 8px rgba(0, 0, 0, 0)"/><p style="border: 1px solid rgba(0, 0, 0, 0)"/>"#,
        ),
        html(r#"<dialog>Label</dialog><input type="hidden"/>"#),
        // Not HTML without its namespace.
        foreign("", "<div>Label</div>"),
        // Hidden.
        format!(r#"<g display="none">{label}</g>"#),
        format!("<style>.off {{ display: none }}</style>{}", foreign(r#"class="off""#, LABEL)),
        format!(r#"<g visibility="hidden">{label}</g>"#),
        foreign(r#"opacity="0""#, LABEL),
        format!(r##"<defs><g id="d">{label}</g></defs><use href="#d" visibility="hidden"/>"##),
        format!(r##"<symbol id="s" opacity="0">{label}</symbol><use href="#s"/>"##),
        html(r#"<p style="display: none">Label</p><p style="visibility: hidden">Label</p>"#),
        format!(r#"<foreignObject width="0" height="40">{LABEL}</foreignObject><foreignObject>{LABEL}</foreignObject>"#),
        // Not drawn.
        format!(r#"<defs>{label}</defs><symbol id="s">{label}</symbol>"#),
    ] {
        assert_eq!(foreign_notes(&body), Vec::<String>::new(), "{body}");
    }
}

fn import_html_label(html: &str) -> (Document, Vec<String>) {
    import_with_report(&svg(&foreign("", &format!(r#"<div xmlns="http://www.w3.org/1999/xhtml">{html}</div>"#)))).unwrap()
}

#[test]
fn html_label_tiny_visible_overflow() {
    let input = svg(&format!(r#"<foreignObject width="1" height="1" overflow="visible">{LABEL}</foreignObject>"#));
    let (doc, warnings) = import_with_report(&input).unwrap();
    let labels = texts(&doc);
    if labels.is_empty() {
        assert!(warnings.iter().any(|w| w.starts_with("1 object") && w.contains("foreignObject")));
    } else {
        let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), labels[0]);
        assert!(!layout.overflow && !layout.glyphs.is_empty());
    }
}

#[test]
fn html_label_wrapping_fits() {
    let input = svg(
        r#"<foreignObject width="75" height="19"><div xmlns="http://www.w3.org/1999/xhtml" style="font-size:16px">Hello world</div></foreignObject>"#,
    );
    let (doc, warnings) = import_with_report(&input).unwrap();
    let t = texts(&doc)[0];
    assert_eq!(t.plain_text(), "Hello world");
    assert_frame(t, Rect::new(0.0, 0.0, 75.0, 19.0));
    assert!(!vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).overflow, "{warnings:?}");
}

#[test]
fn html_label_block_spans_start_lines() {
    let (doc, warnings) = import_html_label("<span style='display:block'>A</span><span style='display:block'>B</span>");
    assert_eq!(texts(&doc)[0].plain_text(), "A\nB");
    assert!(!warnings.iter().any(|w| w.contains("simplified")), "{warnings:?}");
}

#[test]
fn html_label_inline_divs_share_a_line() {
    let (doc, warnings) = import_html_label("<div style='display:inline'>A</div><div style='display:inline'>B</div>");
    assert_eq!(texts(&doc)[0].plain_text(), "AB");
    assert!(!warnings.iter().any(|w| w.contains("simplified")), "{warnings:?}");
}

#[test]
fn html_label_inline_block_warns() {
    let (doc, warnings) = import_html_label("<span style='display:inline-block'>A</span>");
    assert_eq!(texts(&doc)[0].plain_text(), "A");
    assert!(warnings.iter().any(|w| w.starts_with("1 ") && w.contains("simplified")), "{warnings:?}");
}

#[test]
fn html_label_simplified_boxes() {
    let styles = [
        "transform:rotate(-90deg)",
        "text-transform:uppercase",
        "text-align:justify",
        "width:30px;text-align:right",
        "padding:4px",
        "margin-left:2px",
        "display:flex;align-items:center",
        "display:grid;justify-items:center",
        "position:absolute;left:2px",
        "background:red",
        "border:1px solid red",
        "box-shadow:1px 2px black",
        "opacity:0.5",
        "line-height:1.5",
    ];
    let mut missed = vec![];
    for style in styles {
        let (doc, warnings) = import_html_label(&format!(r#"<p style="{style}">Box</p>"#));
        assert_eq!(texts(&doc)[0].plain_text(), "Box");
        if !warnings.iter().any(|w| w.contains("simplified") && w.starts_with("1 ") && vectorcraft_svg::is_loss(w)) {
            missed.push(style);
        }
    }
    assert!(missed.is_empty(), "{missed:?}");
}

#[test]
fn html_label_inherited_style_losses() {
    for style in ["text-transform:uppercase", "text-align:justify"] {
        let label = foreign("", LABEL);
        let (doc, warnings) = import_with_report(&svg(&format!("<g style='{style}'>{label}</g>"))).unwrap();
        assert_eq!(texts(&doc)[0].plain_text(), "Label");
        assert!(warnings.iter().any(|w| w.contains("simplified")), "{style}: {warnings:?}");
    }
}

#[test]
fn html_label_style_resets_do_not_warn() {
    let label = foreign(
        "style='text-transform:uppercase;text-align:justify'",
        r#"<div xmlns="http://www.w3.org/1999/xhtml" style="text-transform:none;text-align:left;width:auto;transform:none">Box</div>"#,
    );
    let (doc, warnings) = import_with_report(&svg(&label)).unwrap();
    assert_eq!(texts(&doc)[0].plain_text(), "Box");
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[test]
fn html_label_counts_separate_losses() {
    let styled = foreign("", r#"<div xmlns="http://www.w3.org/1999/xhtml" style="padding:3px"><p style="background:red">A</p></div>"#);
    let control = foreign("", r#"<button xmlns="http://www.w3.org/1999/xhtml">B</button>"#);
    let (doc, warnings) = import_with_report(&svg(&format!("{styled}{styled}{control}<g display='none'>{styled}</g>"))).unwrap();
    assert_eq!(texts(&doc).len(), 2);
    assert!(warnings.iter().any(|w| w.starts_with("1 object") && w.contains("left out")), "{warnings:?}");
    assert!(warnings.iter().any(|w| w.starts_with("2 ") && w.contains("simplified")), "{warnings:?}");
}

#[test]
fn html_label_mixed_use() {
    let label = foreign("", LABEL);
    let (doc, warnings) =
        import_with_report(&svg(&format!(r##"<defs><g id="a"><text y="15">T</text>{label}</g></defs><use href="#a" font-size="21"/>"##))).unwrap();
    let items = texts(&doc);
    assert_eq!(items.len(), 2, "{warnings:?}");
    assert_eq!(items[1].plain_text(), "Label");
    assert_eq!(items[1].runs[0].style.size, items[0].runs[0].style.size);
}

#[test]
fn html_label_use_styles() {
    let label = foreign("", LABEL);
    let (doc, warnings) = import_with_report(&svg(&format!(
        r##"<defs><g id="a">{label}</g></defs><use href="#a" font-size="10" color="red"/><use href="#a" y="40" font-size="20" color="blue"/>"##
    )))
    .unwrap();
    let items = texts(&doc);
    assert_eq!(items.len(), 2, "{warnings:?}");
    let a = &items[0].runs[0].style;
    let b = &items[1].runs[0].style;
    assert_eq!(a.size * 2.0, b.size);
    assert_ne!(a.fill, b.fill);
}

#[test]
fn html_label_visible_override() {
    let label = foreign("", r#"<div xmlns="http://www.w3.org/1999/xhtml" style="visibility:visible">Shown</div>"#);
    let (doc, warnings) = import_with_report(&svg(&format!(r#"<g visibility="hidden">{label}<text y="10">Hidden</text></g>"#))).unwrap();
    assert_eq!(texts(&doc).iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Shown"], "{warnings:?}");
}

#[test]
fn html_label_nested_percentages() {
    for geometry in [r#"viewBox="0 0 50 40" width="50" height="40""#, r#"width="25%" height="40""#] {
        let (doc, _) = import_with_report(&svg(&format!(
            r#"<svg {geometry}><foreignObject x="10%" y="10%" width="80%" height="90%">{LABEL}</foreignObject></svg>"#
        )))
        .unwrap();
        assert_frame(texts(&doc)[0], Rect::new(5.0, 4.0, 45.0, 40.0));
    }
}

#[test]
fn html_label_empty_block() {
    let (doc, _) = import_html_label("<div>A</div><div><br/></div><div>B</div>");
    assert_eq!(texts(&doc)[0].plain_text(), "A\n\nB");
}

#[test]
fn html_label_preserved_whitespace() {
    for mode in ["pre-line", "pre", "pre-wrap", "break-spaces"] {
        let (doc, _) = import_html_label(&format!(r#"<p style="white-space:{mode}">A  B&#10;C</p>"#));
        let t = texts(&doc)[0];
        assert_eq!(t.plain_text(), if mode == "pre-line" { "A B\nC" } else { "A  B\nC" }, "{mode}");
        assert_eq!(t.runs[0].style.no_break, mode == "pre");
    }
}

#[test]
fn html_label_paragraph_alignment() {
    let (doc, _) = import_html_label(r#"<p style="text-align:left">A</p><p style="text-align:right">B</p>"#);
    let t = texts(&doc)[0];
    assert_eq!(t.para_at(0).justify, vectorcraft_doc::Justify::Left);
    assert_eq!(t.para_at(1).justify, vectorcraft_doc::Justify::Right);
}

#[test]
fn html_label_partial_alpha() {
    let label = foreign("fill-opacity='0.2'", r#"<div xmlns="http://www.w3.org/1999/xhtml"><span style="color:rgba(255,0,0,0.5)">A</span>B</div>"#);
    let (doc, warnings) = import_with_report(&svg(&label)).unwrap();
    let text = texts(&doc)[0];
    assert_eq!(text.plain_text(), "AB");
    assert!((text.runs[0].style.fill_opacity - 0.5).abs() < 0.003);
    assert_eq!(text.runs[1].style.fill_opacity, 1.0);
    assert!(!warnings.iter().any(|w| w.contains("simplified")), "{warnings:?}");
}

#[test]
fn html_label_hidden_use_does_not_duplicate_visible_use() {
    let label = foreign("", LABEL);
    let (doc, warnings) =
        import_with_report(&svg(&format!(r##"<defs><g id="a">{label}</g></defs><use href="#a"/><use href="#a" visibility="hidden"/>"##))).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(texts(&doc).len(), 1);
}

#[test]
fn html_label_xhtml_extension_survives_a_styled_copy() {
    let label = foreign(r#"requiredExtensions="http://www.w3.org/1999/xhtml""#, LABEL);
    let (doc, warnings) =
        import_with_report(&svg(&format!(r##"<defs><g id="a"><text y="15">T</text>{label}</g></defs><use href="#a" font-size="21"/>"##))).unwrap();
    assert_eq!(texts(&doc).len(), 2, "{warnings:?}");
}

#[test]
fn html_label_inherited_line_height() {
    for (block, style, simplified) in
        [("inherit", "inherit", true), ("inherit", "normal", true), ("3", "normal", true), ("normal", "inherit", false), ("normal", "1.5", true)]
    {
        let label = foreign(
            r#"style="line-height:1.5""#,
            &format!(
                r#"<div xmlns="http://www.w3.org/1999/xhtml" style="line-height:{block}"><span style="line-height:{style}">One<br/>Two</span></div>"#
            ),
        );
        let (doc, warnings) = import_with_report(&svg(&label)).unwrap();
        assert_eq!(texts(&doc)[0].plain_text(), "One\nTwo");
        assert_eq!(
            warnings.iter().any(|w| w.starts_with("1 ") && w.contains("simplified") && vectorcraft_svg::is_loss(w)),
            simplified,
            "{block}/{style}: {warnings:?}"
        );
    }
}

#[test]
fn html_label_wrapper_opacity() {
    for opacity in ["0.5", "50%"] {
        let (doc, warnings) = import_html_label(&format!(r#"<span style="opacity:{opacity}">Half</span><span style="opacity:0">Hidden</span>"#));
        assert_eq!(texts(&doc)[0].plain_text(), "Half");
        assert!(warnings.iter().any(|w| w.starts_with("1 ") && w.contains("simplified")), "{warnings:?}");
    }
    let (_, warnings) = import_html_label(r#"<span style="opacity:100%">Opaque</span><span style="opacity:0">Hidden</span>"#);
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[test]
fn html_label_overflowing_definition_can_fit_a_use() {
    let label = foreign("id='a'", LABEL);
    let (doc, warnings) = import_with_report(&svg(&format!("<defs font-size='500'>{label}</defs><use href='#a' font-size='12'/>"))).unwrap();
    assert_eq!(texts(&doc).len(), 1, "{warnings:?}");
    assert_eq!(texts(&doc)[0].plain_text(), "Label");
    assert!(!warnings.iter().any(|w| w.contains("left out")), "{warnings:?}");

    let (doc, warnings) =
        import_with_report(&svg(&format!("<g id='g' font-size='500'>{label}</g><use href='#a' font-size='12'/><use href='#a' font-size='500'/>")))
            .unwrap();
    assert_eq!(texts(&doc).len(), 1, "{warnings:?}");
    assert!(warnings.iter().any(|w| w.starts_with("1 object") && w.contains("left out")), "{warnings:?}");

    let body = format!("<g font-size='500'><switch>{label}<rect width='8' height='8'/></switch></g><use href='#a' font-size='12'/>");
    let (doc, warnings) = import_with_report(&svg(&body)).unwrap();
    assert_eq!(texts(&doc).len(), 1);
    assert!(art(&doc).iter().any(|n| n.path_data().is_some()));
    assert!(!warnings.iter().any(|w| w.contains("left out")), "{warnings:?}");
}

#[test]
fn html_label_overflow_in_reused_containers() {
    let label = foreign("font-size='500'", LABEL);
    let mut missed = vec![];
    for tag in ["g", "symbol"] {
        let defs = format!("<defs><{tag} id='g'>{label}</{tag}></defs>");
        for used in [false, true] {
            let uses = if used { "<use href='#g'/><use href='#g'/>" } else { "" };
            let (doc, warnings) = import_with_report(&svg(&format!("{defs}{uses}<rect width='1' height='1'/>"))).unwrap();
            assert!(texts(&doc).is_empty());
            let losses: Vec<_> = warnings.iter().filter(|w| w.contains("left out")).collect();
            if losses.len() != usize::from(used) || losses.iter().any(|w| !w.starts_with("1 object")) {
                missed.push((tag, used, warnings));
            }
        }
    }
    assert!(missed.is_empty(), "{missed:?}");
}

#[test]
fn html_label_hidden_template_is_not_a_visible_omission() {
    let label = foreign("id='a'", LABEL);
    let mut losses = vec![];
    for (open, close) in [
        ("<g visibility='hidden' font-size='500'>", "</g>"),
        ("<defs><g id='g' font-size='500'><switch>", "<rect width='8' height='8'/></switch></g></defs><use href='#g'/>"),
        ("<defs><g id='g' visibility='hidden' font-size='500'>", "</g></defs><use href='#g'/>"),
    ] {
        let body = format!("{open}{label}{close}<use href='#a' font-size='12'/>");
        let (doc, warnings) = import_with_report(&svg(&body)).unwrap();
        assert_eq!(texts(&doc).len(), 1, "{body}: {warnings:?}");
        if warnings.iter().any(|w| w.contains("left out")) {
            losses.push(body);
        }
    }
    assert!(losses.is_empty(), "{losses:?}");
}

#[test]
fn html_label_copy_does_not_reuse_a_different_frame() {
    let body = format!(
        "<defs><g id='g'><foreignObject x='50%' width='50%' height='50%'>{LABEL}</foreignObject></g></defs>
        <svg width='20' height='12'><use href='#g'/></svg><rect width='1' height='1'/>"
    );
    let (doc, warnings) = import_with_report(&svg(&body)).unwrap();
    assert!(texts(&doc).is_empty(), "{warnings:?}");
    assert!(warnings.iter().any(|w| w.starts_with("1 object") && w.contains("left out")), "{warnings:?}");
}

#[test]
fn html_label_visible_overflow_in_hidden_use() {
    let label = foreign("", r#"<div xmlns="http://www.w3.org/1999/xhtml" style="visibility:visible">Shown</div>"#);
    let (doc, warnings) =
        import_with_report(&svg(&format!(r##"<defs><g id="a">{label}</g></defs><use href="#a" visibility="hidden" font-size="500"/>"##))).unwrap();
    assert_eq!(texts(&doc)[0].plain_text(), "Shown");
    assert!(warnings.iter().any(|w| w.starts_with("1 ") && w.contains("simplified")), "{warnings:?}");

    let mixed = foreign("id='label'", r#"<div xmlns="http://www.w3.org/1999/xhtml">A<span style="visibility:visible">B</span></div>"#);
    for id in ["group", "label"] {
        let (doc, warnings) =
            import_with_report(&svg(&format!("<g id='group'>{mixed}</g><use href='#{id}' visibility='hidden' font-size='500'/>"))).unwrap();
        let items = texts(&doc);
        assert_eq!(items.len(), 1, "{id}: {warnings:?}");
        assert_eq!(items[0].plain_text(), "AB");
        assert!(warnings.iter().any(|w| w.starts_with("1 object") && w.contains("left out")), "{id}: {warnings:?}");
        assert!(!warnings.iter().any(|w| w.contains("simplified")), "{warnings:?}");
    }
}

#[test]
fn html_label_skipped_visibility_does_not_reveal_a_copy() {
    for attr in [r#"style="display:none;visibility:visible""#, r#"hidden="" style="visibility:visible""#, r#"style="opacity:0;visibility:visible""#] {
        let label = foreign("", &format!(r#"<div xmlns="http://www.w3.org/1999/xhtml">A<span {attr}>B</span></div>"#));
        let (doc, warnings) =
            import_with_report(&svg(&format!(r##"<defs><g id="a">{label}</g></defs><use href="#a"/><use href="#a" visibility="hidden"/>"##)))
                .unwrap();
        assert_eq!(texts(&doc).iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["A"], "{attr}");
        assert!(warnings.is_empty(), "{warnings:?}");
    }
}

#[test]
fn html_label_referenced_outside_switch() {
    let label = foreign(r#"id="label""#, LABEL);
    let (doc, warnings) =
        import_with_report(&svg(&format!(r##"<switch>{label}<text y="15">Fallback</text></switch><use href="#label" y="30"/>"##))).unwrap();
    assert_eq!(texts(&doc).iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Fallback", "Label"], "{warnings:?}");
}

#[test]
fn html_label_referenced_outside_copied_switch() {
    let label = foreign(r#"id="label" requiredExtensions="http://www.w3.org/1999/xhtml""#, LABEL);
    let (doc, warnings) = import_with_report(&svg(&format!(
        r##"<defs><g id="group"><text y="10">Title</text><switch>{label}<text y="30">Fallback</text></switch></g></defs>
        <use href="#group" font-size="20"/><use href="#label" y="40"/>"##
    )))
    .unwrap();
    let items = texts(&doc);
    assert_eq!(items.iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Title", "Fallback", "Label"], "{warnings:?}");
    assert_eq!(items[0].runs[0].style.size, items[1].runs[0].style.size);
}

#[test]
fn html_label_symbol_percentages() {
    let (doc, warnings) = import_with_report(&svg(&format!(
        r##"<symbol id="s" viewBox="0 0 50 40">
      <foreignObject x="10%" y="10%" width="80%" height="90%">{LABEL}</foreignObject>
      </symbol><use href="#s" width="50" height="40"/>"##
    )))
    .unwrap();
    let symbol = &doc.symbols[0];
    assert!(art(&doc).iter().any(|n| matches!(&n.kind, NodeKind::SymbolInstance { symbol: name, .. } if name == &symbol.name)), "{warnings:?}");
    let mut labels = 0;
    symbol.art.walk(&mut |n| {
        if let NodeKind::Text(t) = &n.kind {
            labels += 1;
            assert_eq!(t.plain_text(), "Label");
            assert_frame(t, Rect::new(5.0, 4.0, 45.0, 40.0));
        }
    });
    assert_eq!(labels, 1);
}

#[test]
fn html_label_switch_keeps_source_fallback_when_use_removes_fill() {
    let label = foreign("", LABEL);
    let group = format!(r#"<g id="a"><switch>{label}<rect width="15" height="10"/></switch></g>"#);
    let copy = r##"<use href="#a" x="10" fill="none"/>"##;
    for body in [format!("{group}{copy}"), format!("{copy}{group}")] {
        let (doc, warnings) = import_with_report(&svg(&body)).unwrap();
        assert_eq!(rects(&doc), 1, "{warnings:?}");
        let labels = texts(&doc);
        assert_eq!(labels.len(), 1);
        assert_frame(labels[0], Rect::new(30.0, 30.0, 190.0, 70.0));
    }
}

#[test]
fn html_label_switch_keeps_copy_fallback_when_use_restores_fill() {
    let label = foreign("", LABEL);
    let (doc, warnings) = import_with_report(&svg(&format!(
        r##"<g fill="none"><g id="a"><switch>{label}<rect width="15" height="10"/></switch></g></g>
        <use href="#a" fill="red" x="10"/>"##
    )))
    .unwrap();
    assert_eq!(rects(&doc), 1, "{warnings:?}");
    let labels = texts(&doc);
    assert_eq!(labels.len(), 1);
    assert_frame(labels[0], Rect::new(20.0, 30.0, 180.0, 70.0));
}

#[test]
fn html_label_switch_visibility_is_local_to_each_use() {
    let label = foreign("", r#"<div xmlns="http://www.w3.org/1999/xhtml" style="visibility:visible">Shown</div>"#);
    let (doc, warnings) = import_with_report(&svg(&format!(
        r##"<defs><g id="a"><switch>{label}<text y="20">Fallback</text></switch></g></defs>
        <use href="#a" visibility="hidden"/><use href="#a" visibility="visible"/>"##
    )))
    .unwrap();
    assert_eq!(texts(&doc).iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Shown", "Fallback"], "{warnings:?}");
}

#[test]
fn html_label_direct_use_outside_symbol_has_its_own_viewport() {
    let (doc, warnings) = import_with_report(&svg(&format!(
        r##"<symbol id="s" viewBox="0 0 50 40">
      <foreignObject id="label" width="100%" height="100%">{LABEL}</foreignObject>
      </symbol><use href="#s" width="50" height="40"/><use href="#label"/>"##
    )))
    .unwrap();
    assert!(art(&doc).iter().any(|n| matches!(&n.kind, NodeKind::SymbolInstance { .. })), "{warnings:?}");
    let items = texts(&doc);
    assert_eq!(items.len(), 1, "{warnings:?}");
    assert_frame(items[0], Rect::new(0.0, 0.0, 200.0, 120.0));
    let mut labels = 0;
    doc.symbols[0].art.walk(&mut |n| {
        if let NodeKind::Text(t) = &n.kind {
            labels += 1;
            assert_frame(t, Rect::new(0.0, 0.0, 50.0, 40.0));
        }
    });
    assert_eq!(labels, 1);
}

#[test]
fn html_label_group_uses_in_different_viewports() {
    let (doc, warnings) = import_with_report(&svg(&format!(
        r##"<defs><g id="a"><foreignObject width="50%" height="50%">{LABEL}</foreignObject></g></defs>
        <svg width="100" height="80"><use href="#a" color="red"/></svg>
        <svg width="160" height="100"><use href="#a" color="red"/></svg>
        <use href="#a"/>"##
    )))
    .unwrap();
    let items = texts(&doc);
    assert_eq!(items.len(), 3, "{warnings:?}");
    assert_frame(items[0], Rect::new(0.0, 0.0, 50.0, 40.0));
    assert_frame(items[1], Rect::new(0.0, 0.0, 80.0, 50.0));
    assert_frame(items[2], Rect::new(0.0, 0.0, 100.0, 60.0));
}

#[test]
fn html_label_switch_visible_instance_of_hidden_source() {
    let label = foreign("", LABEL);
    let (doc, warnings) = import_with_report(&svg(&format!(
        r##"<g visibility="hidden"><g id="a">
        <switch>{label}<rect width="15" height="10"/></switch></g></g>
        <use href="#a" fill="none" visibility="visible"/><use href="#a" visibility="visible" x="20"/>"##
    )))
    .unwrap();
    assert_eq!(rects(&doc), 1);
    assert_eq!(texts(&doc).iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Label"], "{warnings:?}");
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[test]
fn html_label_nested_use_switch_tracks_stroke() {
    let label = foreign("", LABEL);
    let (doc, warnings) = import_with_report(&svg(&format!(
        r##"<defs>
        <g id="a"><switch>{label}<line x2="20" y2="10"/></switch></g><g id="b"><use href="#a"/></g></defs>
        <use href="#b" stroke="red"/><use href="#b" x="10"/>"##
    )))
    .unwrap();
    assert_eq!(rects(&doc), 1, "{warnings:?}");
    assert_eq!(texts(&doc).len(), 1);
    assert_frame(texts(&doc)[0], Rect::new(30.0, 30.0, 190.0, 70.0));
}
