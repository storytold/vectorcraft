//! The Links panel's commands: listing images with their status (`links.list`), Go To, Embed and
//! Unembed, Link Info and the Placement Options a relinked file follows.

use serde_json::{Value, json};
use vectorcraft_doc::{NodeKind, PlacementOptions};
use vectorcraft_engine_test_support::linkspanel::{png_header, png_header_as};

use crate::tests_links::{BLUE, Folder, RED, bounds, centre_colour, image, near, open, place, png, save, session, write};
use crate::*;

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

/// Place the file at `path` embedded → its id.
fn place_embedded(s: &mut Session, path: &str) -> NodeId {
    let r = run(s, "file.place", json!({"path": path, "at": [200, 150], "link": false}));
    NodeId(r["ids"][0].as_u64().unwrap())
}

/// An image past what a decode may take is drawn at reduced size: Place and Open say so and the
/// Links panel's row carries the note. One the renderer can't read at reduced size (an interlaced
/// RGBA PNG past the allowance as decoded, or an image of more pixels than the allowance has
/// bytes) isn't drawn, and the note says it is too large to draw (#1479).
#[test]
fn an_image_too_large_to_draw_is_reported() {
    const NOTE: &str = "an image of 40000 × 40000 pixels is shown at reduced size";
    const UNDRAWN: &str = "an image of 30000 × 30000 pixels is too large to draw: it needs 3.4 GB of memory, and one image can use up to 2 GB";
    let dir = Folder::new("huge");
    let (big, small, laced) = (dir.file("wall.png"), dir.file("small.png"), dir.file("laced.png"));
    write(&big, &png_header(40_000, 40_000));
    write(&small, &png(40, 20, BLUE));
    write(&laced, &png_header_as(30_000, 30_000, [8, 6, 0, 0, 1]));
    let mut s = session();
    assert_eq!(run(&mut s, "file.place", json!({"path": big, "at": [200, 150], "link": false}))["warnings"], json!([NOTE]));
    assert_eq!(run(&mut s, "file.place", json!({"path": small, "at": [20, 20], "link": false}))["warnings"], json!([]));
    assert_eq!(run(&mut s, "file.place", json!({"path": laced, "at": [20, 20], "link": false}))["warnings"], json!([UNDRAWN]));
    let l = run(&mut s, "links.list", json!({}));
    let notes: Vec<&Value> = l["links"].as_array().unwrap().iter().map(|r| &r["note"]).collect();
    assert_eq!(notes, [&json!(UNDRAWN), &Value::Null, &json!(NOTE)], "top first: the small image has nothing to say");
    // Opened as a document: said too. An image that decodes (16,000 px square) has no note.
    assert_eq!(crate::cmd::fileio::load("wall.png", &png_header(40_000, 40_000)).unwrap().warnings, [NOTE]);
    let more = crate::cmd::fileio::load("more.png", &png_header(200_000, 200_000)).unwrap().warnings;
    const MORE: &str = "an image of 200000 × 200000 pixels is too large to draw: it needs 149.1 GB of memory, and one image can use up to 2 GB";
    assert_eq!(more, [MORE], "more pixels than the allowance has bytes");
    assert!(crate::cmd::fileio::load("fine.png", &png_header(16_000, 16_000)).unwrap().warnings.is_empty());
    // 20,000 px square at 16 bits a sample is 3.2 GB decoded and 1.6 GB as RGBA: read a row at a
    // time at its own size, so nothing is said of it.
    assert!(crate::cmd::fileio::load("deep.png", &png_header_as(20_000, 20_000, [16, 6, 0, 0, 0])).unwrap().warnings.is_empty());
}

/// A gray image is counted as RGBA, 4 bytes a pixel: 23,171 × 23,170 1-bit pixels decode to 537 MB
/// of gray and are 2,147,488,280 bytes as RGBA, past the 2 GiB allowance (shown at reduced size);
/// 23,170 × 23,170 are 2,147,395,600 bytes, within it. The file within the allowance holds no
/// pixels, so Place decodes it and refuses it without the note.
#[test]
fn a_gray_image_too_large_as_rgba_is_reported_on_place() {
    const NOTE: &str = "an image of 23171 × 23170 pixels is shown at reduced size";
    let dir = Folder::new("huge-gray-place");
    let (over, within) = (dir.file("over.png"), dir.file("within.png"));
    write(&over, &png_header(23_171, 23_170));
    write(&within, &png_header(23_170, 23_170));
    let mut s = session();
    assert_eq!(run(&mut s, "file.place", json!({"path": over, "at": [200, 150], "link": false}))["warnings"], json!([NOTE]));
    assert_eq!(run(&mut s, "file.place.info", json!({"path": within}))["warnings"], json!([]), "the image within the allowance has nothing to say");
    let e = s.execute("file.place", &json!({"path": within, "at": [20, 20], "link": false})).unwrap_err();
    assert_eq!(e.to_string(), "the image's pixels can't be read");
    let l = run(&mut s, "links.list", json!({}));
    let notes: Vec<&Value> = l["links"].as_array().unwrap().iter().map(|r| &r["note"]).collect();
    assert_eq!(notes, [&json!(NOTE)]);
}

/// File › Open says the same of a gray image past the allowance as RGBA, and nothing of one within it.
#[test]
fn a_gray_image_too_large_as_rgba_is_reported_on_open() {
    let dir = Folder::new("huge-gray-open");
    let (over, within) = (dir.file("over.png"), dir.file("within.png"));
    write(&over, &png_header(23_171, 23_170));
    write(&within, &png_header(23_170, 23_170));
    let mut s = session();
    assert_eq!(open(&mut s, &over)["warnings"], json!(["an image of 23171 × 23170 pixels is shown at reduced size"]));
    assert_eq!(open(&mut s, &within)["warnings"], json!([]));
}
fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

#[test]
fn embed_keeps_the_pixels_without_the_file() {
    let dir = Folder::new("embed");
    let pic = dir.file("photo.png");
    let bytes = png(600, 300, RED);
    write(&pic, &bytes);
    let mut s = session();
    let id = place(&mut s, &pic);
    let placed = bounds(&s, id);
    run(&mut s, "select.set", json!({"ids": []}));
    assert!(s.execute("links.embed", &json!({})).is_err(), "nothing selected");
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    assert_eq!(run(&mut s, "links.embed", json!({})), json!({"embedded": [id.0], "missing": []}));
    let im = image(&s, id);
    assert!(im.link.is_none());
    assert_eq!(s.doc().unwrap().doc.images[&im.key].bytes.as_slice(), bytes.as_slice(), "the file's own bytes");
    assert_eq!(bounds(&s, id), placed);
    run(&mut s, "edit.undo", json!({}));
    assert!(image(&s, id).link.is_some(), "one undo step");
    run(&mut s, "edit.redo", json!({}));
    // Saved and reopened without the file: the full pixels, nothing missing.
    let doc_path = dir.file("poster.vectorcraft");
    save(&mut s, &doc_path);
    std::fs::remove_file(&pic).unwrap();
    let r = open(&mut s, &doc_path);
    assert_eq!(r["missingLinks"], json!([]), "{r}");
    let im = image(&s, id);
    assert!(!s.doc().unwrap().doc.images[&im.key].is_proxy());
    assert!(near(centre_colour(&s.doc().unwrap().doc), RED));
}

#[test]
fn a_missing_file_showing_its_preview_stays_linked() {
    let dir = Folder::new("embed-missing");
    let pic = dir.file("photo.png");
    write(&pic, &png(600, 300, RED));
    let mut s = session();
    let id = place(&mut s, &pic);
    let doc_path = dir.file("poster.vectorcraft");
    save(&mut s, &doc_path);
    std::fs::remove_file(&pic).unwrap();
    open(&mut s, &doc_path);
    assert_eq!(run(&mut s, "links.embed", json!({"ids": [id.0]})), json!({"embedded": [], "missing": [id.0]}));
    assert!(image(&s, id).link.is_some());
    assert!(s.doc().unwrap().history.undo.is_empty(), "nothing changed");
}

#[test]
fn unembed_writes_the_bytes_and_links_to_them() {
    let dir = Folder::new("unembed");
    let pic = dir.file("photo.png");
    let bytes = png(600, 300, RED);
    write(&pic, &bytes);
    let mut s = session();
    let id = place_embedded(&mut s, &pic);
    let placed = bounds(&s, id);
    // No path: the file's bytes come back and nothing changes.
    let r = run(&mut s, "links.unembed", json!({"id": id.0}));
    assert_eq!(r["name"], "photo.png");
    assert_eq!(vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap(), bytes);
    assert!(image(&s, id).link.is_none());
    // To a path: written there, and the image links to it.
    let out = dir.file("out/photo.png");
    std::fs::create_dir_all(dir.file("out")).unwrap();
    let r = run(&mut s, "links.unembed", json!({"id": id.0, "path": out}));
    assert_eq!(r, json!({"id": id.0, "path": out}));
    assert_eq!(std::fs::read(&out).unwrap(), bytes);
    let link = image(&s, id).link.unwrap();
    assert_eq!((link.path.as_str(), link.size), (out.as_str(), Some(bytes.len() as u64)));
    assert_eq!(bounds(&s, id), placed);
    assert_eq!(run(&mut s, "links.check", json!({}))["links"][0]["status"], "ok");
    assert!(s.execute("links.unembed", &json!({"id": id.0, "path": out})).is_err(), "linked already");
    run(&mut s, "edit.undo", json!({}));
    assert!(image(&s, id).link.is_none(), "one undo step");
    // Another extension converts.
    let jpg = dir.file("photo.jpg");
    run(&mut s, "links.unembed", json!({"id": id.0, "path": jpg}));
    assert_eq!(std::fs::read(&jpg).unwrap()[..2], [0xff, 0xd8]);
    assert!(near(centre_colour(&s.doc().unwrap().doc), RED));
    run(&mut s, "edit.undo", json!({}));
    assert!(s.execute("links.unembed", &json!({"id": id.0, "path": dir.file("photo.psd")})).is_err(), "not a format it writes");
}

/// A CMYK image unembedded to a format without inks has the colors it had on the canvas, there and
/// in the document that links to the file. A PNG, WebP or BMP keeps the image's resolution, and no
/// file has its CMYK profile. A TIFF keeps the inks.
#[test]
fn unembed_of_a_cmyk_image_keeps_its_colors_in_another_format() {
    use vectorcraft_color::cms;
    let dir = Folder::new("unembed-cmyk");
    let inks = vectorcraft_doc::cmyk::Inks::new(8, 8, [255, 0, 0, 0].repeat(64)).unwrap();
    let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    let pic = dir.file("cyan.tif");
    write(&pic, &vectorcraft_doc::ImageBlob::cmyk_tiff_with_icc_at(&inks, Some(&icc), Some((300.0, 300.0))).unwrap().bytes);
    let mut s = session();
    let id = place_embedded(&mut s, &pic);
    let blob = |s: &Session| {
        let key = image(s, id).key;
        s.doc().unwrap().doc.images[&key].clone()
    };
    let placed = blob(&s);
    assert!(placed.cmyk_icc_profile().is_some(), "the image embeds its profile");
    let doc = &s.doc().unwrap().doc;
    let embedded = vectorcraft_render::shows_embedded_profile(doc, doc.node(id).unwrap());
    let (_, _, shown) = vectorcraft_render::cmyk_rgba(&placed, embedded).unwrap().unwrap();
    for (ext, tolerance, keeps_ppi) in [("png", 0, true), ("webp", 0, true), ("bmp", 0, true), ("jpg", 4, false)] {
        let path = dir.file(&format!("out.{ext}"));
        run(&mut s, "links.unembed", json!({"id": id.0, "path": path}));
        let written = blob(&s);
        assert!(!written.is_cmyk(), "{ext}");
        let (.., got) = written.rgba().unwrap();
        assert_eq!(got.len(), shown.len(), "{ext}");
        assert!((0..4).all(|i| got[i].abs_diff(shown[i]) <= tolerance), "{ext}: {:?}, not {:?}", &got[..4], &shown[..4]);
        let file = std::fs::read(&path).unwrap();
        if keeps_ppi {
            let (x, y) = vectorcraft_doc::ppi::resolution(&file).unwrap_or_else(|| panic!("{ext}: no resolution"));
            assert!((x - 300.0).abs() < 0.1 && (y - 300.0).abs() < 0.1, "{ext}: {x} x {y} ppi");
        }
        assert_eq!(craft_image_codecs::embedded_icc(&file).ok().flatten(), None, "{ext}: no CMYK profile on RGB pixels");
        run(&mut s, "edit.undo", json!({}));
    }
    run(&mut s, "links.unembed", json!({"id": id.0, "path": dir.file("copy.tif")}));
    assert_eq!(blob(&s).cmyk().map(|inks| inks.data[..4].to_vec()), Some(vec![255, 0, 0, 0]));
}

/// A CMYK TIFF that ends before its last strip shows as far as it goes, through the ordinary
/// decoder. Unembed to another format writes the same pixels.
#[test]
fn unembed_of_a_cut_cmyk_image_writes_what_the_canvas_shows() {
    let dir = Folder::new("unembed-cmyk-cut");
    let mut out = std::io::Cursor::new(Vec::new());
    let mut tiff = tiff::encoder::TiffEncoder::new(&mut out).unwrap();
    let mut strips = tiff.new_image::<tiff::encoder::colortype::CMYK8>(8, 8).unwrap();
    strips.rows_per_strip(4).unwrap();
    strips.write_data(&[255u8, 0, 0, 0].repeat(64)).unwrap();
    let mut bytes = out.into_inner();
    // The offset of the second strip, in the table that tag 273 points to, moves past the end.
    let long = |b: &[u8], at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as usize;
    let ifd = long(&bytes, 4);
    let tag = (0..usize::from(bytes[ifd])).map(|i| ifd + 2 + i * 12).find(|&e| bytes[e..e + 2] == 273u16.to_le_bytes()).unwrap();
    assert_eq!(long(&bytes, tag + 4), 2, "two strips");
    let second = long(&bytes, tag + 8) + 4;
    let past = u32::try_from(bytes.len() + 1024).unwrap();
    bytes[second..second + 4].copy_from_slice(&past.to_le_bytes());
    let cut = vectorcraft_doc::ImageBlob::new("image/tiff", bytes);
    assert!(cut.is_cmyk() && vectorcraft_render::cmyk_rgba(&cut, false).unwrap().is_none(), "its inks can't be read whole");
    let shown = cut.rgba().unwrap();

    let pic = dir.file("photo.png");
    write(&pic, &png(8, 8, RED));
    let mut s = session();
    let id = place_embedded(&mut s, &pic);
    let key = image(&s, id).key;
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).images.insert(key, cut);
    let path = dir.file("out.bmp");
    run(&mut s, "links.unembed", json!({"id": id.0, "path": path}));
    let written = vectorcraft_doc::ImageBlob::new("image/bmp", std::fs::read(&path).unwrap());
    assert_eq!(written.rgba().unwrap(), shown);
}

/// An embedded image whose pixels can't be read (a document stores its bytes without decoding
/// them) is not unembedded, and no file is written.
#[test]
fn unembed_of_pixels_that_cant_be_read_writes_no_file() {
    let dir = Folder::new("unembed-unread");
    let pic = dir.file("photo.png");
    write(&pic, &png(60, 30, RED));
    let mut s = session();
    let id = place_embedded(&mut s, &pic);
    let key = image(&s, id).key;
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).images.insert(key, vectorcraft_doc::ImageBlob::png(png_header(60, 30)));
    let out = dir.file("out.png");
    let e = s.execute("links.unembed", &json!({"id": id.0, "path": out})).unwrap_err();
    assert!(e.to_string().ends_with("the image's pixels can't be read"), "{e}");
    assert!(!std::path::Path::new(&out).exists(), "no file left behind");
    assert!(image(&s, id).link.is_none());
}

/// The files of folder `dir`, sorted by name.
fn files_in(dir: &str) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
}

/// The path of the file `name` in folder `dir`.
fn file_in(dir: &str, name: &str) -> String {
    std::path::Path::new(dir).join(name).to_string_lossy().into_owned()
}

/// Several images unembed into one folder: each gets a new file named after it (a taken name
/// numbered, a file already there never replaced), links to it and keeps its bounds, linked images
/// are skipped, and one undo step makes them embedded again while the files stay.
#[test]
fn unembed_to_a_folder_writes_each_image_and_links_it_in_one_undo_step() {
    let dir = Folder::new("unembed-folder");
    let out = dir.file("out");
    for sub in ["a", "b", "out"] {
        std::fs::create_dir_all(dir.file(sub)).unwrap();
    }
    let (red, blue) = (png(60, 30, RED), png(40, 20, BLUE));
    write(&dir.file("a/photo.png"), &red);
    write(&dir.file("b/photo.png"), &blue);
    write(&dir.file("a/linked.png"), &red);
    let kept = b"not an image".to_vec();
    write(&file_in(&out, "photo.png"), &kept);
    let mut s = session();
    let a = place_embedded(&mut s, &dir.file("a/photo.png"));
    let b = place_embedded(&mut s, &dir.file("b/photo.png"));
    let linked = place(&mut s, &dir.file("a/linked.png"));
    let linked_path = image(&s, linked).link.unwrap().path;
    let (bounds_a, bounds_b) = (bounds(&s, a), bounds(&s, b));
    let undo_before = s.doc().unwrap().history.undo.len();
    let r = run(&mut s, "links.unembed", json!({"ids": [a.0, linked.0, b.0], "folder": out}));
    let (path_a, path_b) = (file_in(&out, "photo 2.png"), file_in(&out, "photo 3.png"));
    assert_eq!(r, json!({"unembedded": [{"id": a.0, "path": path_a}, {"id": b.0, "path": path_b}], "skipped": [linked.0]}));
    assert_eq!(files_in(&out), ["photo 2.png", "photo 3.png", "photo.png"]);
    assert_eq!(std::fs::read(file_in(&out, "photo.png")).unwrap(), kept, "a file already there is not replaced");
    assert_eq!(std::fs::read(&path_a).unwrap(), red);
    assert_eq!(std::fs::read(&path_b).unwrap(), blue);
    assert_eq!(image(&s, a).link.unwrap().path, path_a);
    assert_eq!(image(&s, b).link.unwrap().path, path_b);
    assert_eq!(image(&s, linked).link.unwrap().path, linked_path, "a linked image is left as it is");
    assert_eq!((bounds(&s, a), bounds(&s, b)), (bounds_a, bounds_b));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo_before + 1, "one undo step");
    run(&mut s, "edit.undo", json!({}));
    assert!(image(&s, a).link.is_none() && image(&s, b).link.is_none(), "both embedded again");
    assert_eq!(files_in(&out).len(), 3, "undo leaves the files");
    // `ids` of one image without `folder` is `id`: the bytes, and nothing changes.
    let one = run(&mut s, "links.unembed", json!({"ids": [a.0]}));
    assert_eq!(one, run(&mut s, "links.unembed", json!({"id": a.0})));
    assert!(one["dataBase64"].is_string(), "{one}");
    assert!(image(&s, a).link.is_none());
    // With no ids, the selected embedded images.
    s.doc_mut().unwrap().selection.objects = vec![b, linked];
    let r = run(&mut s, "links.unembed", json!({"folder": out}));
    assert_eq!(r, json!({"unembedded": [{"id": b.0, "path": file_in(&out, "photo 4.png")}], "skipped": []}));
    assert_eq!(std::fs::read(file_in(&out, "photo 4.png")).unwrap(), blue);
    // `id` with `folder` is `ids` of that one image.
    let r = run(&mut s, "links.unembed", json!({"id": a.0, "folder": out}));
    assert_eq!(r, json!({"unembedded": [{"id": a.0, "path": file_in(&out, "photo 5.png")}], "skipped": []}));
    assert_eq!(image(&s, a).link.unwrap().path, file_in(&out, "photo 5.png"));
}

/// An embedded image kept in a symbol's art unembeds by its id, to a named file and into a folder;
/// an id of no object is refused before a file is written.
#[test]
fn unembed_takes_the_id_of_an_image_in_a_symbols_art() {
    let dir = Folder::new("unembed-symbol");
    let out = dir.file("out");
    std::fs::create_dir_all(&out).unwrap();
    let red = png(60, 30, RED);
    write(&dir.file("photo.png"), &red);
    let mut s = session();
    let placed = place_embedded(&mut s, &dir.file("photo.png"));
    run(&mut s, "symbol.new", json!({"name": "Mark", "ids": [placed.0]}));
    let list = run(&mut s, "links.list", json!({}));
    let row = list["links"].as_array().unwrap().iter().find(|r| r["owner"]["kind"] == "symbol").cloned().expect("the symbol's image is listed");
    let id = row["id"].as_u64().unwrap();
    assert!(s.doc().unwrap().doc.node(NodeId(id)).is_none(), "the image is outside the layer tree");

    let named = file_in(&out, "named.png");
    assert_eq!(run(&mut s, "links.unembed", json!({"id": id, "path": named})), json!({"id": id, "path": named}));
    assert_eq!(std::fs::read(&named).unwrap(), red);
    assert_eq!(run(&mut s, "links.info", json!({"id": id}))["path"], named.as_str());

    run(&mut s, "edit.undo", json!({}));
    assert_eq!(run(&mut s, "links.info", json!({"id": id}))["status"], "embedded");
    let r = run(&mut s, "links.unembed", json!({"ids": [id], "folder": out}));
    let path = r["unembedded"][0]["path"].as_str().unwrap_or_else(|| panic!("{r}")).to_string();
    assert_eq!(std::fs::read(&path).unwrap(), red);
    assert_eq!(run(&mut s, "links.info", json!({"id": id}))["path"], path.as_str());

    let files = files_in(&out);
    for p in [json!({"id": 9999, "path": file_in(&out, "x.png")}), json!({"ids": [9999], "folder": out})] {
        let e = s.execute("links.unembed", &p).unwrap_err().to_string();
        assert!(e.contains("no such object"), "{p}: {e}");
    }
    assert_eq!(files_in(&out), files, "a refused request writes nothing");
}

/// A batch that fails part way writes no file and changes nothing; requests that don't fit the
/// command are refused before anything is written.
#[test]
fn unembed_to_a_folder_that_fails_leaves_no_file_and_no_change() {
    let dir = Folder::new("unembed-folder-fail");
    let out = dir.file("out");
    std::fs::create_dir_all(&out).unwrap();
    write(&dir.file("one.png"), &png(60, 30, RED));
    write(&dir.file("two.png"), &png(60, 30, BLUE));
    let mut s = session();
    let a = place_embedded(&mut s, &dir.file("one.png"));
    let b = place_embedded(&mut s, &dir.file("two.png"));
    // The second image's pixels can't be read: the first one's file is removed again.
    let key = image(&s, b).key;
    let saved = s.doc().unwrap().doc.images.get(&key).cloned().unwrap();
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).images.insert(key.clone(), vectorcraft_doc::ImageBlob::png(png_header(60, 30)));
    let undo_before = s.doc().unwrap().history.undo.len();
    let e = s.execute("links.unembed", &json!({"ids": [a.0, b.0], "folder": out})).unwrap_err();
    assert!(e.to_string().ends_with("the image's pixels can't be read"), "{e}");
    assert!(files_in(&out).is_empty(), "no file left behind");
    assert!(image(&s, a).link.is_none() && image(&s, b).link.is_none());
    assert_eq!(s.doc().unwrap().history.undo.len(), undo_before);
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).images.insert(key, saved);

    let refused = |s: &mut Session, p: Value| s.execute("links.unembed", &p).unwrap_err().to_string();
    let both = "give `path` or `folder`, not both";
    assert!(refused(&mut s, json!({"ids": [a.0, a.0], "folder": out})).ends_with("`ids` names an object twice"));
    assert!(refused(&mut s, json!({"id": a.0, "path": file_in(&out, "x.png"), "folder": out})).ends_with(both));
    assert!(refused(&mut s, json!({"ids": [a.0], "path": file_in(&out, "x.png"), "folder": out})).ends_with(both));
    assert!(refused(&mut s, json!({"ids": [a.0, b.0]})).ends_with("missing `folder`"));
    assert!(refused(&mut s, json!({"ids": []})).ends_with("missing `folder`"));
    assert!(refused(&mut s, json!({"id": a.0, "ids": [b.0], "folder": out})).ends_with("give `id` or `ids`, not both"));
    assert!(refused(&mut s, json!({"id": a.0, "ids": [b.0]})).ends_with("give `id` or `ids`, not both"));
    assert!(refused(&mut s, json!({"ids": [a.0], "folder": 5})).ends_with("`folder` must be a string"));
    assert!(refused(&mut s, json!({"ids": [], "folder": out})).ends_with("select an image"));
    let file = dir.file("one.png");
    assert!(refused(&mut s, json!({"ids": [a.0], "folder": file})).ends_with(&format!("{file} is not a folder")));
    run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10}));
    let rect = s.doc().unwrap().selection.objects[0];
    assert!(refused(&mut s, json!({"ids": [a.0, rect.0], "folder": out})).ends_with(&format!("object {} is not an image", rect.0)));
    assert!(files_in(&out).is_empty(), "nothing written for a refused request");
    run(&mut s, "links.unembed", json!({"ids": [a.0], "folder": out}));
    assert!(refused(&mut s, json!({"ids": [a.0], "folder": out})).ends_with(&format!("image {} is linked already", a.0)));
    assert_eq!(files_in(&out), ["one.png"]);
}

/// Under automation write roots, a folder outside them takes no file.
#[test]
fn unembed_to_a_folder_outside_the_write_roots_is_refused() {
    use crate::file_access::{AutomationRoots, confine};
    let dir = Folder::new("unembed-folder-roots");
    let (inside, outside) = (dir.file("inside"), dir.file("outside"));
    std::fs::create_dir_all(&inside).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    write(&file_in(&inside, "pic.png"), &png(60, 30, RED));
    let mut s = session();
    let id = place_embedded(&mut s, &file_in(&inside, "pic.png"));
    let roots = AutomationRoots::new(&[dir.0.as_path()], &[std::path::Path::new(&inside)]).unwrap();
    let p = json!({"ids": [id.0], "folder": outside});
    let e = confine(roots.as_ref(), || s.execute("links.unembed", &p)).unwrap_err().to_string();
    assert!(e.contains("outside the write root"), "{e}");
    assert!(files_in(&outside).is_empty());
    assert!(image(&s, id).link.is_none());
    let p = json!({"ids": [id.0], "folder": inside});
    confine(roots.as_ref(), || s.execute("links.unembed", &p)).unwrap();
    assert!(image(&s, id).link.is_some());
}

#[test]
fn go_to_selects_the_image() {
    let dir = Folder::new("goto");
    let pic = dir.file("photo.png");
    write(&pic, &png(600, 300, RED));
    let mut s = session();
    let id = place(&mut s, &pic);
    run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10}));
    assert_ne!(s.doc().unwrap().selection.objects, vec![id]);
    let r = run(&mut s, "links.goTo", json!({"id": id.0}));
    assert_eq!(r, json!({"id": id.0, "bounds": [-100.0, 0.0, 500.0, 300.0], "onCanvas": true}));
    assert_eq!(s.doc().unwrap().selection.objects, vec![id]);
    let rect = s.doc().unwrap().doc.layers[0].children().unwrap()[1].id;
    assert!(s.execute("links.goTo", &json!({"id": rect.0})).is_err(), "not an image");
}

#[test]
fn the_list_shows_each_image_with_its_status() {
    let dir = Folder::new("list");
    let (a, b) = (dir.file("a.png"), dir.file("b.png"));
    write(&a, &png(600, 300, RED));
    write(&b, &png(40, 20, BLUE));
    let mut s = session();
    let linked = place(&mut s, &a);
    let embedded = place_embedded(&mut s, &b);
    let l = run(&mut s, "links.list", json!({}));
    let rows = l["links"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    // Top first.
    assert_eq!((rows[0]["id"].as_u64(), rows[0]["status"].as_str(), rows[0]["name"].as_str()), (Some(embedded.0), Some("embedded"), Some("b.png")));
    assert_eq!(
        (rows[1]["id"].as_u64(), rows[1]["status"].as_str(), rows[1]["path"].as_str(), rows[1]["format"].as_str()),
        (Some(linked.0), Some("ok"), Some(a.as_str()), Some("PNG"))
    );
    assert_eq!((rows[1]["pixelWidth"].as_u64(), rows[1]["pixelHeight"].as_u64()), (Some(600), Some(300)));
    write(&a, &png(300, 300, BLUE));
    let l = run(&mut s, "links.list", json!({"sort": "status"}));
    assert_eq!((l["modified"].as_u64(), l["embedded"].as_u64(), l["missing"].as_u64()), (Some(1), Some(1), Some(0)));
    assert_eq!(l["links"][0]["status"], "modified", "modified before embedded");
    let l = run(&mut s, "links.list", json!({"show": "embedded"}));
    assert_eq!(l["links"].as_array().unwrap().len(), 1);
    std::fs::remove_file(&a).unwrap();
    assert_eq!(run(&mut s, "links.list", json!({"show": "missing"}))["links"][0]["id"], linked.0);
    assert_eq!(run(&mut s, "links.list", json!({"sort": "name"}))["links"][0]["name"], "a.png");
    assert!(s.execute("links.list", &json!({"show": "broken"})).is_err());
    assert!(s.execute("links.list", &json!({"sort": "date"})).is_err());
}

#[test]
fn sort_by_size_lists_the_smallest_file_first() {
    let dir = Folder::new("list-size");
    let files = [("a.png", png(600, 300, RED)), ("b.png", png(10, 10, BLUE)), ("c.png", png(100, 100, RED)), ("d.png", png(10, 10, BLUE))];
    let mut s = session();
    for (name, bytes) in &files {
        let path = dir.file(name);
        write(&path, bytes);
        place(&mut s, &path);
    }
    let e = dir.file("e.png");
    write(&e, &png(1, 1, RED));
    place_embedded(&mut s, &e);
    let names = |s: &mut Session| -> Vec<String> {
        let l = run(s, "links.list", json!({"sort": "size"}));
        l["links"].as_array().unwrap().iter().map(|r| r["name"].as_str().unwrap_or_default().to_string()).collect()
    };
    // Smallest first, equal sizes by name, the embedded image (no file) last.
    let mut want: Vec<(usize, &str)> = files.iter().map(|(n, b)| (b.len(), *n)).collect();
    want.sort();
    assert!(want[0].0 < want[2].0 && want[2].0 < want[3].0, "{want:?}");
    let mut want: Vec<String> = want.iter().map(|(_, n)| n.to_string()).collect();
    want.push("e.png".into());
    assert_eq!(names(&mut s), want);
    // A missing file sorts by the size the document keeps of it.
    std::fs::remove_file(dir.file("a.png")).unwrap();
    assert_eq!(names(&mut s), want);
    // A modified file sorts by its size now.
    let bigger = png(900, 900, BLUE);
    assert!(bigger.len() > files[0].1.len());
    write(&dir.file("c.png"), &bigger);
    let got = names(&mut s);
    assert_eq!(got[got.len() - 2..], ["c.png".to_string(), "e.png".to_string()]);
}

#[test]
fn link_info_has_the_file_and_placement_details() {
    let dir = Folder::new("info");
    let pic = dir.file("photo.png");
    let bytes = png(600, 300, RED);
    write(&pic, &bytes);
    let mut s = session();
    let id = place(&mut s, &pic);
    let i = run(&mut s, "links.info", json!({"id": id.0}));
    assert_eq!((i["status"].as_str(), i["fileName"].as_str(), i["format"].as_str()), (Some("ok"), Some("photo.png"), Some("PNG")));
    assert_eq!(std::path::Path::new(i["location"].as_str().unwrap()), dir.0.as_path());
    assert_eq!((i["fileSize"].as_u64(), i["pixelWidth"].as_u64(), i["colorMode"].as_str()), (Some(bytes.len() as u64), Some(600), Some("RGB")));
    assert_eq!((i["ppi"].clone(), i["effectivePpi"].clone(), i["scale"].clone()), (json!([72.0, 72.0]), json!([72.0, 72.0]), json!([100.0, 100.0])));
    assert!(i["modified"].as_u64().is_some());
    assert_eq!(i["placement"], json!({"preserve": "bounds", "align": "center", "clip": false}));
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "object.scale", json!({"sx": 50}));
    run(&mut s, "object.rotate", json!({"angle": 30}));
    let i = run(&mut s, "links.info", json!({}));
    let num = |v: &Value, k: usize| v.get(k).and_then(Value::as_f64).unwrap();
    assert!(close(num(&i["scale"], 0), 50.0) && close(num(&i["effectivePpi"], 0), 144.0), "{i}");
    assert!(close(i["rotation"].as_f64().unwrap(), 30.0), "counter-clockwise: {i}");
    let embedded = place_embedded(&mut s, &pic);
    let i = run(&mut s, "links.info", json!({"id": embedded.0}));
    assert_eq!((i["status"].as_str(), i["linked"].as_bool(), i["fileName"].as_str()), (Some("embedded"), Some(false), None));
}

/// Link Info reads within the opener's roots for an unconfined caller, and never past a confined
/// caller's own roots.
#[test]
fn link_info_stays_within_the_asking_callers_roots() {
    let dir = Folder::new("info-roots");
    let other = Folder::new("info-other");
    let pic = dir.file("photo.png");
    write(&pic, &png(60, 30, RED));
    let mut s = session();
    let id = place(&mut s, &pic);
    let roots = |p: &std::path::Path| crate::file_access::AutomationRoots::new(&[p], &[]).unwrap().unwrap();
    s.active_mut().unwrap().opened_by = Some(roots(&dir.0));
    assert_eq!(run(&mut s, "links.info", json!({"id": id.0}))["status"], "ok");
    let narrow = roots(&other.0);
    let i = crate::file_access::confine(Some(&narrow), || run(&mut s, "links.info", json!({"id": id.0})));
    assert_ne!(i["status"], "ok", "{i}");
}

/// A confined caller's `links.list`, `links.check` and `links.info` replies, and its
/// `document.open` reply, leave out the path and folder of a linked file outside its read roots
/// and keep the row with the file's name. A file found by name inside the roots shows its path.
#[test]
fn link_paths_outside_the_read_roots_are_left_out() {
    let away = Folder::new("lrr-away");
    let home = Folder::new("lrr-home");
    let pic = away.file("photo.png");
    let bytes = png(60, 30, RED);
    write(&pic, &bytes);
    let mut s = session();
    let id = place(&mut s, &pic);
    let roots = crate::file_access::AutomationRoots::new(&[&home.0], &[]).unwrap().unwrap();
    let ask = |s: &mut Session, cmd: &str, p: Value| crate::file_access::confine(Some(&roots), || run(s, cmd, p));
    let hidden = |r: &Value| assert!(!r.to_string().contains("lrr-away"), "{r}");
    let list = ask(&mut s, "links.list", json!({}));
    hidden(&list);
    let row = &list["links"][0];
    assert_eq!((row["id"].as_u64(), row["name"].as_str(), row["status"].as_str()), (Some(id.0), Some("photo.png"), Some("missing")), "{list}");
    let check = ask(&mut s, "links.check", json!({}));
    hidden(&check);
    assert_eq!((check["links"][0]["name"].as_str(), check["missing"].as_u64()), (Some("photo.png"), Some(1)), "{check}");
    let info = ask(&mut s, "links.info", json!({"id": id.0}));
    hidden(&info);
    assert_eq!(
        (info["fileName"].as_str(), info["status"].as_str(), info["linked"].as_bool()),
        (Some("photo.png"), Some("missing"), Some(true)),
        "{info}"
    );
    for k in ["path", "link", "location", "fileSize", "modified", "created"] {
        assert!(info.get(k).is_none(), "{k}: {info}");
    }
    // Unconfined, the same replies carry the paths.
    assert_eq!(run(&mut s, "links.list", json!({}))["links"][0]["path"], json!(pic));
    let i = run(&mut s, "links.info", json!({"id": id.0}));
    assert_eq!((&i["path"], &i["link"], i["fileSize"].as_u64()), (&json!(pic), &json!(pic), Some(bytes.len() as u64)), "{i}");
    // Saved inside the roots next to a copy of the file: the copy is found by name and shown.
    save(&mut s, &home.file("poster.vectorcraft"));
    let copy = home.file("photo.png");
    write(&copy, &bytes);
    let check = ask(&mut s, "links.check", json!({}));
    hidden(&check);
    assert_eq!((check["links"][0]["status"].as_str(), &check["links"][0]["found"]), (Some("ok"), &json!(copy)), "{check}");
    let list = ask(&mut s, "links.list", json!({}));
    hidden(&list);
    assert_eq!(list["links"][0]["found"], json!(copy), "{list}");
    // Opened again without the copy: the missing link's row has no path.
    std::fs::remove_file(&copy).unwrap();
    let opened = ask(&mut Session::new(), "document.open", json!({"path": home.file("poster.vectorcraft")}));
    hidden(&opened);
    assert_eq!(opened["missingLinks"][0]["name"], "photo.png", "{opened}");
}

/// A 600×300 pt image at the centre of the artboard, its placement options set to `options`,
/// relinked to a 300×100 px file → the image's id and session.
fn relinked(name: &str, options: Value) -> (Session, NodeId, Folder) {
    let dir = Folder::new(name);
    let (pic, other) = (dir.file("photo.png"), dir.file("blue.png"));
    write(&pic, &png(600, 300, RED));
    write(&other, &png(300, 100, BLUE));
    let mut s = session();
    let id = place(&mut s, &pic);
    let mut p = options;
    p["ids"] = json!([id.0]);
    run(&mut s, "links.placementOptions", p);
    run(&mut s, "links.relink", json!({"ids": [id.0], "path": other}));
    (s, id, dir)
}

#[test]
fn a_relinked_file_follows_the_placement_options() {
    let b = |s: &Session, id| {
        let r = bounds(s, id);
        [r.x0, r.y0, r.x1, r.y1].map(|v| (v * 1e6).round() / 1e6)
    };
    // The old bounds: -100, 0, 500, 300.
    let (s, id, _d) = relinked("pl-bounds", json!({"preserve": "bounds"}));
    assert_eq!(b(&s, id), [-100.0, 0.0, 500.0, 300.0], "stretched into the bounds");
    let (s, id, _d) = relinked("pl-fit", json!({"preserve": "fit"}));
    assert_eq!(b(&s, id), [-100.0, 50.0, 500.0, 250.0], "proportional, centred");
    let (s, id, _d) = relinked("pl-transforms", json!({"preserve": "transforms"}));
    assert_eq!(b(&s, id), [50.0, 100.0, 350.0, 200.0], "at the same 100%");
    let (s, id, _d) = relinked("pl-file", json!({"preserve": "fileDimensions", "align": "topLeft"}));
    assert_eq!(b(&s, id), [-100.0, 0.0, 200.0, 100.0]);
    let (mut s, id, d) = relinked("pl-fill", json!({"preserve": "fill", "align": "left", "clip": true}));
    assert_eq!(b(&s, id), [-100.0, 0.0, 800.0, 300.0], "covers the bounds");
    let clip_group = |s: &Session| {
        let doc = &s.doc().unwrap().doc;
        let g = doc.node(doc.parent_of(id).unwrap()).unwrap();
        let NodeKind::Group { children, clip: true } = &g.kind else { panic!("not clipped: {g:?}") };
        (g.id, children[0].geometric_bounds().unwrap())
    };
    let (group, clip) = clip_group(&s);
    assert_eq!(clip, craft_geom::Rect::new(-100.0, 0.0, 500.0, 300.0), "clipped to the old bounds");
    // Relinked again: the same clip group, its path following.
    run(&mut s, "links.relink", json!({"ids": [id.0], "path": d.file("photo.png")}));
    assert_eq!(clip_group(&s).0, group);
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.undo", json!({}));
    assert!(
        matches!(s.doc().unwrap().doc.node(s.doc().unwrap().doc.parent_of(id).unwrap()).unwrap().kind, NodeKind::Layer { .. }),
        "one undo step each"
    );
}

/// Read without options, `links.placementOptions` names the options that differ between the images. An option set for
/// all of them is no longer named, and the others keep each image's own value.
#[test]
fn placement_options_name_the_options_that_differ() {
    let dir = Folder::new("placement-mixed");
    let pic = dir.file("photo.png");
    write(&pic, &png(600, 300, RED));
    let mut s = session();
    let (a, b) = (place(&mut s, &pic).0, place(&mut s, &pic).0);
    let read = |s: &mut Session| run(s, "links.placementOptions", json!({"ids": [a, b]}));
    assert!(read(&mut s).get("mixed").is_none(), "the images have the same options");
    run(&mut s, "links.placementOptions", json!({"ids": [a], "preserve": "fit", "align": "topLeft"}));
    run(&mut s, "links.placementOptions", json!({"ids": [b], "preserve": "fill", "align": "bottomRight", "clip": true}));
    let first = json!({"preserve": "fit", "align": "topLeft", "clip": false});
    assert_eq!(read(&mut s), json!({"ids": [a, b], "placement": first, "mixed": ["preserve", "align", "clip"]}));
    run(&mut s, "links.placementOptions", json!({"ids": [a, b], "preserve": "transforms"}));
    assert_eq!(read(&mut s)["mixed"], json!(["align", "clip"]));
}

#[test]
fn placement_options_read_set_and_round_trip() {
    let dir = Folder::new("placement");
    let pic = dir.file("photo.png");
    write(&pic, &png(600, 300, RED));
    let mut s = session();
    let id = place(&mut s, &pic);
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    assert_eq!(
        run(&mut s, "links.placementOptions", json!({})),
        json!({"ids": [id.0], "placement": {"preserve": "bounds", "align": "center", "clip": false}})
    );
    let r = run(&mut s, "links.placementOptions", json!({"preserve": "fill", "align": "topRight", "clip": true}));
    assert_eq!(r, json!({"ids": [id.0], "placement": {"preserve": "fill", "align": "topRight", "clip": true}}));
    assert!(s.execute("links.placementOptions", &json!({"preserve": "stretch"})).is_err());
    assert!(s.execute("links.placementOptions", &json!({"align": "middle"})).is_err());
    // Saved and opened again.
    let doc_path = dir.file("poster.vectorcraft");
    save(&mut s, &doc_path);
    let saved: Value = serde_json::from_slice(&std::fs::read(&doc_path).unwrap()).unwrap();
    assert_eq!(
        saved["document"]["layers"][0]["kind"]["children"][0]["kind"]["placement"],
        json!({"preserve": "fill", "align": "topRight", "clip": true})
    );
    open(&mut s, &doc_path);
    let want = PlacementOptions { preserve: vectorcraft_doc::links::Preserve::Fill, align: vectorcraft_doc::links::Align::TopRight, clip: true };
    assert_eq!(image(&s, id).placement, want);
    run(&mut s, "select.all", json!({}));
    run(&mut s, "links.placementOptions", json!({"preserve": "bounds", "align": "center", "clip": false}));
    save(&mut s, &doc_path);
    let saved: Value = serde_json::from_slice(&std::fs::read(&doc_path).unwrap()).unwrap();
    assert_eq!(saved["document"]["layers"][0]["kind"]["children"][0]["kind"]["placement"], Value::Null, "the default isn't written");
}

#[test]
fn the_links_commands_are_reachable_headless() {
    for id in [
        "links.list",
        "links.goTo",
        "links.embed",
        "links.unembed",
        "links.info",
        "links.placementOptions",
        "links.relink",
        "links.update",
        "links.check",
    ] {
        let c = crate::find_command(id).unwrap_or_else(|| panic!("{id} is not a command"));
        assert!(!c.params.is_empty(), "{id} documents its params");
    }
    // Without a document every one says why instead of failing silently.
    let mut s = Session::new();
    assert!(s.execute("links.list", &json!({})).is_err());
}
