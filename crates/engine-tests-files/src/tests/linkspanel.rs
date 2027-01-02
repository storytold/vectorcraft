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
    assert_eq!(b(&s, id), [-100.0, 50.0, 500.0, 250.0], "proportional, centered");
    let (s, id, _d) = relinked("pl-transforms", json!({"preserve": "transforms"}));
    assert_eq!(b(&s, id), [50.0, 100.0, 350.0, 200.0], "at the same 100%");
    let (s, id, _d) = relinked("pl-file", json!({"preserve": "fileDimensions", "align": "topLeft"}));
    assert_eq!(b(&s, id), [-100.0, 0.0, 200.0, 100.0]);
    let (mut s, id, d) = relinked("pl-fill", json!({"preserve": "fill", "align": "left", "clip": true}));
    assert_eq!(b(&s, id), [-100.0, 0.0, 800.0, 300.0], "covers the bounds");
    let clip_group = |s: &Session| {
        let doc = &s.doc().unwrap().doc;
        let g = doc.node(doc.parent_of(id).unwrap()).unwrap();
        let clip = g.clipping_path().unwrap_or_else(|| panic!("not clipped: {g:?}"));
        (g.id, clip.geometric_bounds().unwrap())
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
    let want = json!({"ids": [id.0], "placement": {"preserve": "fill", "align": "topRight", "clip": true}, "applied": []});
    assert_eq!(r, want, "placed unstretched: nothing to apply");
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

/// `r` rounded to a millionth, as `[x0, y0, x1, y1]`.
fn corners(r: craft_geom::Rect) -> [f64; 4] {
    [r.x0, r.y0, r.x1, r.y1].map(|v| (v * 1e6).round() / 1e6 + 0.0)
}

/// A 600×300 px file placed linked at the center of the artboard (-100, 0, 500, 300), then
/// squeezed to half its width (50, 0, 350, 300: a 300×300 pt square) → session, id, its folder.
fn squeezed(name: &str) -> (Session, NodeId, Folder) {
    let dir = Folder::new(name);
    let pic = dir.file("photo.png");
    write(&pic, &png(600, 300, RED));
    let mut s = session();
    let id = place(&mut s, &pic);
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "object.scale", json!({"sx": 50, "sy": 100}));
    assert_eq!(corners(bounds(&s, id)), [50.0, 0.0, 350.0, 300.0]);
    (s, id, dir)
}

/// Placement Options with `options` for image `id` → its answer and the image's bounds.
fn apply(s: &mut Session, id: NodeId, options: Value) -> (Value, [f64; 4]) {
    let mut p = options;
    p["ids"] = json!([id.0]);
    let r = run(s, "links.placementOptions", p);
    (r, corners(bounds(s, id)))
}

/// The scale Link Info gives image `id` (% of its 100% size, across and down).
fn scale_of(s: &mut Session, id: NodeId) -> [f64; 2] {
    let i = run(s, "links.info", json!({"id": id.0}));
    [0, 1].map(|k| (i["scale"][k].as_f64().unwrap() * 1e6).round() / 1e6)
}

/// Links panel › Placement Options applies the options at once: choosing Proportions (Fit or
/// Fill) or File Dimensions resets a distorted placed image's proportions
/// (https://community.adobe.com/questions-652/how-do-i-reset-a-placed-image-to-the-original-image-s-proportions-768645).
#[test]
fn placement_options_put_a_distorted_linked_image_back_in_proportion() {
    let (mut s, id, _d) = squeezed("apply-fit");
    let (r, b) = apply(&mut s, id, json!({"preserve": "fit"}));
    assert_eq!(b, [50.0, 75.0, 350.0, 225.0], "fitted inside the square, centered");
    assert_eq!(r["applied"], json!([id.0]), "{r}");
    assert_eq!(r.get("embedded"), None);
    assert_eq!(scale_of(&mut s, id), [50.0, 50.0], "uniform");

    let (mut s, id, _d) = squeezed("apply-fit-top");
    assert_eq!(apply(&mut s, id, json!({"preserve": "fit", "align": "top"})).1, [50.0, 0.0, 350.0, 150.0]);
    let (mut s, id, _d) = squeezed("apply-fit-bottom-right");
    assert_eq!(apply(&mut s, id, json!({"preserve": "fit", "align": "bottomRight"})).1, [50.0, 150.0, 350.0, 300.0]);

    let (mut s, id, _d) = squeezed("apply-fill");
    let (r, b) = apply(&mut s, id, json!({"preserve": "fill"}));
    assert_eq!(b, [-100.0, 0.0, 500.0, 300.0], "covers the square, centered");
    assert_eq!(scale_of(&mut s, id), [100.0, 100.0]);
    assert_eq!(r["applied"], json!([id.0]));
    let doc = &s.doc().unwrap().doc;
    assert!(matches!(doc.node(doc.parent_of(id).unwrap()).unwrap().kind, NodeKind::Layer { .. }), "not clipped without Clip");
    let (mut s, id, _d) = squeezed("apply-fill-left");
    assert_eq!(apply(&mut s, id, json!({"preserve": "fill", "align": "left"})).1, [50.0, 0.0, 650.0, 300.0]);

    let (mut s, id, _d) = squeezed("apply-file");
    assert_eq!(apply(&mut s, id, json!({"preserve": "fileDimensions"})).1, [-100.0, 0.0, 500.0, 300.0], "the file's 100%, centered");
    assert_eq!(scale_of(&mut s, id), [100.0, 100.0]);
    let (mut s, id, _d) = squeezed("apply-file-top-left");
    assert_eq!(apply(&mut s, id, json!({"preserve": "fileDimensions", "align": "topLeft"})).1, [50.0, 0.0, 650.0, 300.0]);
}

/// File Dimensions also takes the rotation off, at the art's top left; Fit keeps it and scales
/// the image uniformly.
#[test]
fn placement_options_on_a_rotated_image() {
    let (mut s, id, _d) = squeezed("apply-rotated-file");
    run(&mut s, "object.rotate", json!({"angle": 30}));
    let before = bounds(&s, id);
    let (_, b) = apply(&mut s, id, json!({"preserve": "fileDimensions", "align": "topLeft"}));
    let o = |v: f64| (v * 1e6).round() / 1e6 + 0.0;
    assert_eq!(b, [o(before.x0), o(before.y0), o(before.x0 + 600.0), o(before.y0 + 300.0)]);
    let i = run(&mut s, "links.info", json!({"id": id.0}));
    assert!(close(i["rotation"].as_f64().unwrap(), 0.0), "{i}");
    assert!(close(box_angle(&s, id), 0.0), "the selection box is upright too: {}", box_angle(&s, id));

    let (mut s, id, _d) = squeezed("apply-rotated-fit");
    run(&mut s, "object.rotate", json!({"angle": 30}));
    apply(&mut s, id, json!({"preserve": "fit"}));
    let i = run(&mut s, "links.info", json!({"id": id.0}));
    assert!(close(i["rotation"].as_f64().unwrap(), 30.0), "{i}");
    let [sx, sy] = scale_of(&mut s, id);
    assert!(close(sx, 50.0) && close(sy, 50.0), "{sx} {sy}");
    assert!(close(box_angle(&s, id), 30.0), "the selection box stays turned with it: {}", box_angle(&s, id));
}

/// File Dimensions puts a rotated image upright, and its selection box with it, also when the box had been reset: with
/// Placement Options, a relink and an update, with the clip group of the file's clipping path, and in a symbol. Fit
/// keeps the rotation, and a box that was reset stays so.
#[test]
fn file_dimensions_puts_a_selection_box_that_was_reset_upright() {
    let reset = |s: &mut Session| {
        run(s, "object.rotate", json!({"angle": 30}));
        run(s, "object.resetBoundingBox", json!({}));
    };
    for (how, preserve) in [("options", "fileDimensions"), ("relink", "fileDimensions"), ("options", "fit"), ("relink", "fit")] {
        let (mut s, id, d) = squeezed("reset-box");
        reset(&mut s);
        assert!(close(box_angle(&s, id), 0.0));
        write(&d.file("other.png"), &png(300, 300, BLUE));
        if how == "relink" {
            relink(&mut s, id, &d.file("other.png"), Some(preserve));
        } else {
            apply(&mut s, id, json!({"preserve": preserve}));
        }
        let turned = run(&mut s, "links.info", json!({"id": id.0}))["rotation"].as_f64().unwrap();
        assert!(close(turned, if preserve == "fit" { 30.0 } else { 0.0 }), "{how}, {preserve}: {turned}");
        assert!(close(box_angle(&s, id), 0.0), "{how}, {preserve}: {}", box_angle(&s, id));
    }

    let dir = Folder::new("reset-box-dcs");
    write(&dir.file("pic.eps"), &dcs_file());
    for how in ["options", "relink"] {
        let mut s = session();
        let placed = run(&mut s, "file.place", json!({"path": dir.file("pic.eps"), "at": [200, 150]}))["ids"][0].clone();
        let id = placed_image(&s, &placed);
        let group = clip_group_of(&s, id);
        run(&mut s, "select.set", json!({"ids": [group.0]}));
        reset(&mut s);
        if how == "relink" {
            relink(&mut s, id, &dir.file("pic.eps"), Some("fileDimensions"));
        } else {
            apply(&mut s, id, json!({"preserve": "fileDimensions"}));
        }
        let path = s.doc().unwrap().doc.node(group).unwrap().clipping_path().unwrap().id;
        let boxes = [id, group, path].map(|n| box_angle(&s, n));
        assert!(boxes.iter().all(|b| close(*b, 0.0)), "{how}: {boxes:?}");
    }

    let (mut s, _, d) = squeezed("reset-box-symbol");
    reset(&mut s);
    write(&d.file("other.png"), &png(300, 300, BLUE));
    run(&mut s, "symbol.new", json!({"name": "Turned"}));
    let inner = linked_in_symbol(&s);
    relink(&mut s, inner, &d.file("other.png"), Some("fileDimensions"));
    let doc = &s.doc().unwrap().doc;
    let mut angle = None;
    doc.symbols.iter().for_each(|sym| sym.art.walk(&mut |n| angle = if n.id == inner { Some(n.bbox_angle) } else { angle }));
    assert!(close(angle.unwrap(), 0.0), "{angle:?}");
}

/// Transforms keeps a sheared image's axes, and so its slanted clip: each larger file it is relinked to is clipped by
/// the one clip group, in the layers and in a symbol, also after a file with a clipping path of its own.
#[test]
fn relinks_of_a_sheared_image_keep_one_clip_group() {
    for nested in [false, true] {
        for files in [&["larger.png", "largest.png"][..], &["larger.png", "pic.eps", "largest.png"]] {
            let case = format!("nested {nested}, {files:?}");
            let (mut s, mut id, d) = squeezed("sheared-relinks");
            write(&d.file("larger.png"), &png(900, 450, BLUE));
            write(&d.file("largest.png"), &png(1200, 600, RED));
            write(&d.file("pic.eps"), &dcs_file());
            run(&mut s, "object.shear", json!({"angle": 20}));
            apply(&mut s, id, json!({"preserve": "transforms", "clip": true}));
            if nested {
                run(&mut s, "select.set", json!({"ids": [id.0]}));
                run(&mut s, "symbol.new", json!({"name": "Sheared"}));
                id = linked_in_symbol(&s);
            }
            // The clipping paths of Clip to Bounding Box's clip groups around the image.
            let clips = |s: &Session| -> Vec<craft_geom::PathData> {
                if nested {
                    return symbol_clips(s, "Sheared", id).into_iter().filter(|(_, ours)| *ours).map(|(path, _)| path).collect();
                }
                let doc = &s.doc().unwrap().doc;
                let groups = std::iter::successors(doc.parent_of(id), |g| doc.parent_of(*g)).map(|g| doc.node(g).unwrap());
                groups.filter(|g| g.extras().placement_clip).map(|g| g.clipping_path().unwrap().path_data().unwrap().clone()).collect()
            };
            let mut first = None;
            for file in files {
                relink(&mut s, id, &d.file(file), None);
                let now = clips(&s);
                assert_eq!(now.len(), 1, "{case}: {file}");
                let first = first.get_or_insert_with(|| now[0].clone());
                assert_eq!(&now[0], first, "{case}: {file} leaves the clip where it is");
            }
        }
    }
}

/// The angle of the selection box of object `id` of `s`.
fn box_angle(s: &Session, id: NodeId) -> f64 {
    s.doc().unwrap().doc.node(id).unwrap().bbox_angle
}

/// An update and a relink that put a rotated image upright turn its selection box with it, and the clip group a file's
/// clipping path draws it through.
#[test]
fn a_file_read_at_file_dimensions_turns_the_selection_box() {
    let (mut s, id, d) = squeezed("update-rotated");
    run(&mut s, "object.rotate", json!({"angle": 30}));
    s.edit("t", |d, _| {
        if let NodeKind::Image(im) = &mut d.node_mut(id).unwrap().kind {
            im.placement.preserve = vectorcraft_doc::links::Preserve::FileDimensions;
        }
        Ok(())
    })
    .unwrap();
    assert!(close(box_angle(&s, id), 30.0));
    write(&d.file("photo.png"), &png(300, 300, BLUE));
    run(&mut s, "links.update", json!({}));
    assert!(close(box_angle(&s, id), 0.0), "{}", box_angle(&s, id));

    let dir = Folder::new("rotated-dcs");
    write(&dir.file("pic.eps"), &dcs_file());
    let mut s = session();
    let placed = run(&mut s, "file.place", json!({"path": dir.file("pic.eps"), "at": [200, 150]}))["ids"][0].clone();
    let id = placed_image(&s, &placed);
    let group = clip_group_of(&s, id);
    run(&mut s, "select.set", json!({"ids": [group.0]}));
    run(&mut s, "object.rotate", json!({"angle": 30}));
    assert!(close(box_angle(&s, group), 30.0));
    apply(&mut s, id, json!({"preserve": "fileDimensions"}));
    assert!(close(box_angle(&s, id), 0.0) && close(box_angle(&s, group), 0.0), "{} {}", box_angle(&s, id), box_angle(&s, group));
}

/// A file of other proportions read into the same bounds leaves the selection box as it was: the art doesn't turn,
/// though its pixels are scaled another way. So it is for one that is fitted into them.
#[test]
fn a_file_of_other_proportions_leaves_the_selection_box() {
    for preserve in [vectorcraft_doc::links::Preserve::Bounds, vectorcraft_doc::links::Preserve::Fit] {
        for reset in [false, true] {
            let (mut s, id, d) = squeezed("relink-proportions");
            run(&mut s, "object.rotate", json!({"angle": 30}));
            if reset {
                run(&mut s, "object.resetBoundingBox", json!({}));
            }
            s.edit("t", |d, _| {
                if let NodeKind::Image(im) = &mut d.node_mut(id).unwrap().kind {
                    im.placement.preserve = preserve;
                }
                Ok(())
            })
            .unwrap();
            let before = box_angle(&s, id);
            assert!(close(before, if reset { 0.0 } else { 30.0 }), "{before}");
            write(&d.file("tall.png"), &png(300, 900, BLUE));
            run(&mut s, "links.relink", json!({"ids": [id.0], "path": d.file("tall.png")}));
            assert!(close(box_angle(&s, id), before), "{preserve:?}, reset {reset}: {}", box_angle(&s, id));
        }
    }
}

/// Bounds and Transforms move nothing: the file is the one shown, in the same bounds at the same
/// scale. Nor does choosing Fit again once the image is in proportion.
#[test]
fn placement_options_that_keep_the_art_move_nothing() {
    for preserve in ["bounds", "transforms"] {
        let (mut s, id, _d) = squeezed(&format!("apply-{preserve}"));
        let xf = image(&s, id).xf;
        let (r, b) = apply(&mut s, id, json!({"preserve": preserve, "align": "topLeft", "clip": true}));
        assert_eq!((b, r["applied"].clone()), ([50.0, 0.0, 350.0, 300.0], json!([])), "{preserve}");
        assert_eq!(image(&s, id).xf, xf, "{preserve}: exactly where it was");
        assert_eq!(image(&s, id).placement.preserve.id(), preserve, "but the option is set");
    }
    let (mut s, id, _d) = squeezed("apply-twice");
    apply(&mut s, id, json!({"preserve": "fit"}));
    let (r, b) = apply(&mut s, id, json!({"preserve": "fit"}));
    assert_eq!((b, r["applied"].clone()), ([50.0, 75.0, 350.0, 225.0], json!([])));
}

/// Applying Placement Options is one undo step: the image's place and its options come back.
#[test]
fn applying_placement_options_is_one_undo_step() {
    let (mut s, id, _d) = squeezed("apply-undo");
    let before = image(&s, id);
    apply(&mut s, id, json!({"preserve": "fill", "clip": true}));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(image(&s, id), before);
    assert_eq!(corners(bounds(&s, id)), [50.0, 0.0, 350.0, 300.0]);
    let doc = &s.doc().unwrap().doc;
    assert!(matches!(doc.node(doc.parent_of(id).unwrap()).unwrap().kind, NodeKind::Layer { .. }), "the clip group goes too");
    run(&mut s, "edit.redo", json!({}));
    assert_eq!(corners(bounds(&s, id)), [-100.0, 0.0, 500.0, 300.0]);
}

/// Nothing is read: an image whose file is gone (showing its saved preview) is placed again from
/// what it holds.
#[test]
fn placement_options_apply_with_the_file_missing() {
    let (mut s, id, d) = squeezed("apply-missing");
    let doc_path = d.file("poster.vectorcraft");
    save(&mut s, &doc_path);
    std::fs::remove_file(d.file("photo.png")).unwrap();
    let opened = open(&mut s, &doc_path);
    assert_eq!(opened["missingLinks"].as_array().map(Vec::len), Some(1), "{opened}");
    let (r, b) = apply(&mut s, id, json!({"preserve": "fit"}));
    assert_eq!((b, r["applied"].clone()), ([50.0, 75.0, 350.0, 225.0], json!([id.0])));
    assert_eq!(run(&mut s, "links.info", json!({"id": id.0}))["status"], "missing");
}

/// A preview doesn't keep its file's resolution, so with the file missing File Dimensions leaves
/// the image in place (answered as `previewing`) rather than size it at 72 ppi; Fit and Fill, which
/// need only its proportions, still apply. With the file read, File Dimensions honors its 300 ppi.
#[test]
fn file_dimensions_waits_for_a_missing_file() {
    // 600 × 300 px at 300 ppi: 144 × 72 pt at 100%, placed centered on (200, 150) and squeezed
    // to a 72 pt square.
    let squeezed_300 = |name: &str| {
        let dir = Folder::new(name);
        let pic = dir.file("photo.png");
        write(&pic, &crate::cmd::fileio::ppi::with_png_resolution(&png(600, 300, RED), (300.0, 300.0)));
        let mut s = session();
        let id = place(&mut s, &pic);
        run(&mut s, "select.set", json!({"ids": [id.0]}));
        run(&mut s, "object.scale", json!({"sx": 50, "sy": 100}));
        assert_eq!(corners(bounds(&s, id)), [164.0, 114.0, 236.0, 186.0]);
        (s, id, dir)
    };
    let (mut s, id, _d) = squeezed_300("apply-file-300");
    let (r, b) = apply(&mut s, id, json!({"preserve": "fileDimensions"}));
    assert_eq!((b, r["applied"].clone(), r.get("previewing")), ([128.0, 114.0, 272.0, 186.0], json!([id.0]), None), "{r}");

    let (mut s, id, d) = squeezed_300("apply-file-300-missing");
    let doc_path = d.file("poster.vectorcraft");
    save(&mut s, &doc_path);
    std::fs::remove_file(d.file("photo.png")).unwrap();
    let opened = open(&mut s, &doc_path);
    assert_eq!(opened["missingLinks"].as_array().map(Vec::len), Some(1), "{opened}");
    let xf = image(&s, id).xf;
    let (r, b) = apply(&mut s, id, json!({"preserve": "fileDimensions"}));
    assert_eq!((b, r["applied"].clone(), r["previewing"].clone()), ([164.0, 114.0, 236.0, 186.0], json!([]), json!([id.0])), "{r}");
    assert_eq!(r["warning"], "File Dimensions needs the linked file. Relink or update it first.");
    assert_eq!(image(&s, id).xf, xf, "exactly where it was");
    assert_eq!(image(&s, id).placement.preserve.id(), "fileDimensions", "but the option is set");
    let (r, b) = apply(&mut s, id, json!({"preserve": "fit"}));
    assert_eq!((b, r["applied"].clone(), r.get("previewing")), ([164.0, 132.0, 236.0, 168.0], json!([id.0]), None), "{r}");
    run(&mut s, "edit.undo", json!({}));
    let (r, b) = apply(&mut s, id, json!({"preserve": "fill"}));
    assert_eq!((b, r["applied"].clone()), ([128.0, 114.0, 272.0, 186.0], json!([id.0])), "{r}");
}

/// Placement Options are for linked files: an embedded image keeps its place, and its options are
/// set for when it is relinked.
#[test]
fn an_embedded_image_keeps_its_place() {
    let dir = Folder::new("apply-embedded");
    let pic = dir.file("photo.png");
    write(&pic, &png(600, 300, RED));
    let mut s = session();
    let id = place_embedded(&mut s, &pic);
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "object.scale", json!({"sx": 50, "sy": 100}));
    let before = corners(bounds(&s, id));
    let (r, b) = apply(&mut s, id, json!({"preserve": "fit"}));
    assert_eq!((b, r["applied"].clone(), r["embedded"].clone()), (before, json!([]), json!([id.0])));
    assert_eq!(r["warning"], "Embedded images only keep their Placement Options for when they are relinked.");
    assert_eq!(image(&s, id).placement.preserve, vectorcraft_doc::links::Preserve::Fit);
}

/// Clip to Bounding Box clips art that now overflows to its old bounds, in a clip group of its
/// own; applied again it adds nothing.
#[test]
fn clip_to_bounding_box_clips_the_filled_image() {
    let (mut s, id, _d) = squeezed("apply-clip");
    let (r, b) = apply(&mut s, id, json!({"preserve": "fill", "clip": true}));
    assert_eq!((b, r["applied"].clone()), ([-100.0, 0.0, 500.0, 300.0], json!([id.0])));
    let clip_group = |s: &Session| {
        let doc = &s.doc().unwrap().doc;
        let g = doc.node(doc.parent_of(id).unwrap()).unwrap();
        (g.id, g.children().unwrap().len(), corners(g.clipping_path().expect("a clip group").geometric_bounds().unwrap()))
    };
    let (group, n, clip) = clip_group(&s);
    assert_eq!((n, clip), (2, [50.0, 0.0, 350.0, 300.0]), "clipped to the square it was squeezed into");
    let (r, _) = apply(&mut s, id, json!({"preserve": "fill", "clip": true}));
    assert_eq!((clip_group(&s).0, r["applied"].clone()), (group, json!([])), "no second clip group");
}

/// The rectangle of the clip group holding just image `id` of `s`, as [`corners`].
fn own_clip(s: &Session, id: NodeId) -> [f64; 4] {
    let doc = &s.doc().unwrap().doc;
    let g = doc.node(doc.parent_of(id).unwrap()).unwrap();
    assert_eq!(g.children().unwrap().len(), 2);
    corners(g.clipping_path().expect("a clip group").geometric_bounds().unwrap())
}

/// Once Clip to Bounding Box clips a filled image, its clip's rectangle is the bounds the options
/// place it in: a new alignment moves the image within it, and Fit fits it inside.
#[test]
fn a_clipped_image_is_placed_in_its_clip() {
    let (mut s, id, _d) = squeezed("apply-clip-align");
    apply(&mut s, id, json!({"preserve": "fill", "clip": true}));
    let (r, b) = apply(&mut s, id, json!({"align": "left"}));
    assert_eq!((b, r["applied"].clone(), own_clip(&s, id)), ([50.0, 0.0, 650.0, 300.0], json!([id.0]), [50.0, 0.0, 350.0, 300.0]));
    let (_, b) = apply(&mut s, id, json!({"align": "right"}));
    assert_eq!((b, own_clip(&s, id)), ([-250.0, 0.0, 350.0, 300.0], [50.0, 0.0, 350.0, 300.0]));
    let (_, b) = apply(&mut s, id, json!({"preserve": "fit", "align": "center"}));
    assert_eq!((b, own_clip(&s, id)), ([50.0, 75.0, 350.0, 225.0], [50.0, 0.0, 350.0, 300.0]), "fitted inside the clip");
}

/// A clipped, filled image whose file changes fills its clip again: the clip keeps its rectangle.
#[test]
fn a_clipped_image_updates_in_its_clip() {
    let (mut s, id, d) = squeezed("apply-clip-update");
    apply(&mut s, id, json!({"preserve": "fill", "clip": true}));
    write(&d.file("photo.png"), &png(300, 600, RED));
    assert_eq!(run(&mut s, "links.update", json!({})), json!({"updated": [id.0], "missing": []}));
    assert_eq!((corners(bounds(&s, id)), own_clip(&s, id)), ([50.0, -150.0, 350.0, 450.0], [50.0, 0.0, 350.0, 300.0]));
}

/// Transforms keeps a clipped image where it is when its file changes, and its clip as it was.
#[test]
fn a_clipped_image_keeps_its_place_and_clip_with_transforms() {
    let (mut s, id, d) = squeezed("apply-clip-transforms");
    apply(&mut s, id, json!({"preserve": "fill", "clip": true}));
    let (r, b) = apply(&mut s, id, json!({"align": "left"}));
    assert_eq!((b, r["applied"].clone()), ([50.0, 0.0, 650.0, 300.0], json!([id.0])));
    let (r, b) = apply(&mut s, id, json!({"preserve": "transforms", "align": "center"}));
    assert_eq!((b, r["applied"].clone()), ([50.0, 0.0, 650.0, 300.0], json!([])));
    write(&d.file("photo.png"), &png(600, 300, BLUE));
    run(&mut s, "links.update", json!({}));
    assert_eq!((corners(bounds(&s, id)), own_clip(&s, id)), ([50.0, 0.0, 650.0, 300.0], [50.0, 0.0, 350.0, 300.0]), "the same size: unmoved");
    // A bigger file at the same scale, centered on the art's own bounds: the clip isn't widened.
    write(&d.file("photo.png"), &png(1200, 600, RED));
    run(&mut s, "links.update", json!({}));
    assert_eq!((corners(bounds(&s, id)), own_clip(&s, id)), ([-250.0, -150.0, 950.0, 450.0], [50.0, 0.0, 350.0, 300.0]));
}

/// The clipping path of the clip group holding image `id` of `s` (with whether Clip to Bounding
/// Box made it) and the clip groups between it and its layer.
fn clips_around(s: &Session, id: NodeId) -> (craft_geom::PathData, bool, usize) {
    let doc = &s.doc().unwrap().doc;
    let g = doc.node(doc.parent_of(id).unwrap()).unwrap();
    let NodeKind::Path { path, .. } = &g.clipping_path().expect("a clip group").kind else { panic!("no clipping path") };
    let mut depth = 0;
    let mut at = id;
    while let Some(p) = doc.parent_of(at) {
        if matches!(doc.node(p).unwrap().kind, NodeKind::Group { clip: true, .. }) {
            depth += 1;
        }
        at = p;
    }
    (path.clone(), g.extras().placement_clip, depth)
}

/// A rectangle the user clips a linked image with is the user's crop, not Clip to Bounding Box's
/// clip, even with Clip on: Placement Options and an update place the image in its own bounds and
/// never reshape the crop.
#[test]
fn a_rectangular_crop_the_user_made_is_left_alone() {
    let (mut s, id, d) = squeezed("apply-user-crop");
    apply(&mut s, id, json!({"preserve": "fit", "clip": true}));
    assert_eq!(corners(bounds(&s, id)), [50.0, 75.0, 350.0, 225.0], "in proportion, nothing to clip");
    let crop = run(&mut s, "shape.rectangle", json!({"x": 50, "y": 75, "width": 100, "height": 100}));
    run(&mut s, "object.clippingMask.make", json!({"ids": [crop["id"], id.0]}));
    let (path, ours, _) = clips_around(&s, id);
    assert!(!ours);
    let (r, b) = apply(&mut s, id, json!({"align": "topLeft"}));
    assert_eq!((b, r["applied"].clone()), ([50.0, 75.0, 350.0, 225.0], json!([])), "placed in its own bounds, not the crop");
    write(&d.file("photo.png"), &png(600, 600, RED));
    run(&mut s, "links.update", json!({}));
    assert_eq!(corners(bounds(&s, id)), [50.0, 75.0, 200.0, 225.0], "fitted to its own bounds");
    assert_eq!(clips_around(&s, id), (path, false, 1), "the crop as drawn");
}

/// An update that clips an image inside a mask the user drew gives it a clip group of its own, as
/// OK does; the mask keeps its shape, and the next update reshapes only that clip group.
#[test]
fn an_update_never_reshapes_a_mask_the_user_drew() {
    let (mut s, id, d) = squeezed("update-mask");
    let mask = NodeId(run(&mut s, "shape.ellipse", json!({"x": 100, "y": 50, "width": 200, "height": 200}))["id"].as_u64().unwrap());
    run(&mut s, "object.clippingMask.make", json!({"ids": [mask.0, id.0]}));
    let ellipse = |s: &Session| match &s.doc().unwrap().doc.node(mask).unwrap().kind {
        NodeKind::Path { path, .. } => path.clone(),
        k => panic!("not a path: {k:?}"),
    };
    let drawn = ellipse(&s);
    // Fill and Clip set without applying them, then a wider file comes in.
    let o = PlacementOptions { preserve: vectorcraft_doc::links::Preserve::Fill, clip: true, ..Default::default() };
    s.edit("t", |d, _| {
        if let NodeKind::Image(im) = &mut d.node_mut(id).unwrap().kind {
            im.placement = o;
        }
        Ok(())
    })
    .unwrap();
    write(&d.file("photo.png"), &png(900, 300, RED));
    run(&mut s, "links.update", json!({}));
    let (clip, ours, depth) = clips_around(&s, id);
    assert_eq!((corners(clip.bounds().unwrap()), ours, depth), ([50.0, 0.0, 350.0, 300.0], true, 2), "a clip group of its own inside the mask");
    assert_eq!(ellipse(&s), drawn, "the mask keeps its shape");
    write(&d.file("photo.png"), &png(1200, 300, BLUE));
    run(&mut s, "links.update", json!({}));
    let (clip, ours, depth) = clips_around(&s, id);
    assert_eq!((corners(clip.bounds().unwrap()), ours, depth), ([50.0, 0.0, 350.0, 300.0], true, 2), "no third clip");
    assert_eq!(ellipse(&s), drawn);
}

/// The clip groups around image `inner` in symbol `name`'s art, outermost first: each one's
/// clipping path and whether it is Clip to Bounding Box's own.
fn symbol_clips(s: &Session, name: &str, inner: NodeId) -> Vec<(craft_geom::PathData, bool)> {
    fn walk(n: &vectorcraft_doc::Node, inner: NodeId, out: &mut Vec<(craft_geom::PathData, bool)>) -> bool {
        if n.id == inner {
            return true;
        }
        let Some(children) = n.children() else { return false };
        for c in children {
            let at = out.len();
            if let Some(NodeKind::Path { path, clipping: true, .. }) = n.clipping_path().map(|c| &c.kind) {
                out.push((path.clone(), n.extras().placement_clip));
            }
            if walk(c, inner, out) {
                return true;
            }
            out.truncate(at);
        }
        false
    }
    let doc = &s.doc().unwrap().doc;
    let sym = doc.symbols.iter().find(|y| y.name == name).unwrap();
    let mut out = vec![];
    assert!(walk(&sym.art, inner, &mut out), "the image is in the symbol");
    out
}

/// Outside the layers too (a symbol's art), an update that clips an image inside a mask the user
/// drew gives it a clip group of its own, marked as Clip to Bounding Box's, and never reshapes the
/// mask; the next update reshapes only that clip group.
#[test]
fn an_update_in_a_symbol_never_reshapes_a_mask_the_user_drew() {
    let (mut s, id, d) = squeezed("update-mask-symbol");
    let mask = run(&mut s, "shape.ellipse", json!({"x": 100, "y": 50, "width": 200, "height": 200}))["id"].clone();
    run(&mut s, "object.clippingMask.make", json!({"ids": [mask, id.0]}));
    // An ellipse: its anchors have handles, a rectangle's none.
    let curved = |p: &craft_geom::PathData| p.anchors().any(|(_, _, a)| a.h_in != a.p);
    let o = PlacementOptions { preserve: vectorcraft_doc::links::Preserve::Fill, clip: true, ..Default::default() };
    s.edit("t", |d, _| {
        if let NodeKind::Image(im) = &mut d.node_mut(id).unwrap().kind {
            im.placement = o;
        }
        Ok(())
    })
    .unwrap();
    let group = s.doc().unwrap().doc.parent_of(id).unwrap();
    run(&mut s, "symbol.new", json!({"name": "Masked", "ids": [group.0]}));
    let mut inner = None;
    s.doc().unwrap().doc.symbols.iter().find(|y| y.name == "Masked").unwrap().art.walk(&mut |n: &vectorcraft_doc::Node| {
        if matches!(n.kind, NodeKind::Image(_)) {
            inner = Some(n.id);
        }
    });
    let inner = inner.expect("the image in the symbol");
    assert_eq!(symbol_clips(&s, "Masked", inner).len(), 1, "the mask alone");
    write(&d.file("photo.png"), &png(900, 300, RED));
    run(&mut s, "links.update", json!({}));
    let clips = symbol_clips(&s, "Masked", inner);
    assert_eq!(clips.len(), 2, "a clip group of its own inside the mask");
    assert!(!clips[0].1 && clips[1].1, "the mask is the user's, the inner group Clip to Bounding Box's: {clips:?}");
    assert!(curved(&clips[0].0) && !curved(&clips[1].0), "the mask keeps its shape: {clips:?}");
    write(&d.file("photo.png"), &png(1200, 300, BLUE));
    run(&mut s, "links.update", json!({}));
    let again = symbol_clips(&s, "Masked", inner);
    assert_eq!(again.len(), 2, "no third clip");
    assert!(curved(&again[0].0) && again[1].1, "the mask keeps its shape: {again:?}");
}

/// Turning Clip off lets the art out of the clip group Clip to Bounding Box made, in one undo step.
#[test]
fn clip_off_lets_the_art_go() {
    let (mut s, id, _d) = squeezed("apply-clip-off");
    apply(&mut s, id, json!({"preserve": "fill", "clip": true}));
    let (r, b) = apply(&mut s, id, json!({"clip": false}));
    assert_eq!((b, r["applied"].clone()), ([-100.0, 0.0, 500.0, 300.0], json!([id.0])));
    let doc = &s.doc().unwrap().doc;
    assert!(matches!(doc.node(doc.parent_of(id).unwrap()).unwrap().kind, NodeKind::Layer { .. }), "unclipped");
    run(&mut s, "edit.undo", json!({}));
    assert!(clips_around(&s, id).1, "clipped again");
}

/// OK with the options as they were and nothing to move records no undo step.
#[test]
fn placement_options_that_change_nothing_leave_no_undo_step() {
    let (mut s, id, _d) = squeezed("apply-no-op");
    apply(&mut s, id, json!({"preserve": "fit"}));
    let steps = s.doc().unwrap().history.undo.len();
    let (r, _) = apply(&mut s, id, json!({"preserve": "fit", "align": "center", "clip": false}));
    assert_eq!(r["applied"], json!([]));
    assert_eq!(s.doc().unwrap().history.undo.len(), steps, "nothing changed");
    apply(&mut s, id, json!({"align": "top"}));
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
}

/// File Dimensions on a rotated image Clip to Bounding Box has clipped: the art comes back at 100%,
/// unrotated, and stays in the same clip group, its rectangle turned with the old bounds.
#[test]
fn file_dimensions_keeps_a_rotated_clip() {
    let (mut s, id, _d) = squeezed("apply-rotated-clip");
    run(&mut s, "object.rotate", json!({"angle": 30}));
    apply(&mut s, id, json!({"preserve": "fill", "clip": true}));
    let (clip, ours, depth) = clips_around(&s, id);
    assert!(ours && depth == 1);
    let (r, _) = apply(&mut s, id, json!({"preserve": "fileDimensions"}));
    assert_eq!(r["applied"], json!([id.0]));
    let i = run(&mut s, "links.info", json!({"id": id.0}));
    assert!(close(i["rotation"].as_f64().unwrap(), 0.0), "{i}");
    assert_eq!(scale_of(&mut s, id), [100.0, 100.0]);
    assert_eq!(clips_around(&s, id), (clip, true, 1), "the same clip, not a second");
}

/// Fit takes a shear off as well as a stretch: the image comes back square-cornered, in
/// proportion.
#[test]
fn fit_takes_a_shear_off() {
    let (mut s, id, _d) = squeezed("apply-shear");
    let xf = image(&s, id).xf * craft_geom::Affine::new([1.0, 0.0, 0.5, 1.0, 0.0, 0.0]);
    s.edit("t", |d, _| {
        if let NodeKind::Image(im) = &mut d.node_mut(id).unwrap().kind {
            im.xf = xf;
        }
        Ok(())
    })
    .unwrap();
    let (r, _) = apply(&mut s, id, json!({"preserve": "fit"}));
    assert_eq!(r["applied"], json!([id.0]));
    let [a, b, c, d, ..] = image(&s, id).xf.as_coeffs();
    assert!(close(a * c + b * d, 0.0), "square corners: {:?}", image(&s, id).xf);
    assert!(close(a.hypot(b), c.hypot(d)), "in proportion: {:?}", image(&s, id).xf);
}

/// The clip group holding image `id` of `s`.
fn clip_group_of(s: &Session, id: NodeId) -> NodeId {
    s.doc().unwrap().doc.parent_of(id).unwrap()
}

/// Clip off keeps what the clip group carries besides the clip: one given an opacity stays, a
/// plain group without its clipping path.
#[test]
fn clip_off_keeps_the_groups_opacity() {
    let (mut s, id, _d) = squeezed("apply-clip-off-opacity");
    apply(&mut s, id, json!({"preserve": "fill", "clip": true}));
    let g = clip_group_of(&s, id);
    s.edit("t", |d, _| {
        d.node_mut(g).unwrap().opacity = 0.5;
        Ok(())
    })
    .unwrap();
    let (r, _) = apply(&mut s, id, json!({"clip": false}));
    assert_eq!(r["applied"], json!([id.0]));
    let doc = &s.doc().unwrap().doc;
    let group = doc.node(g).unwrap();
    assert!(matches!(&group.kind, NodeKind::Group { children, clip: false } if children.len() == 1), "{group:?}");
    assert_eq!((group.opacity, group.extras().placement_clip), (0.5, false));
}

/// A clip group Clip to Bounding Box made is the user's once released: made a clipping mask again
/// around a shape the user drew, Clip off and an update leave it.
#[test]
fn a_released_placement_clip_is_the_users() {
    let (mut s, id, d) = squeezed("apply-released-clip");
    apply(&mut s, id, json!({"preserve": "fill", "clip": true}));
    let g = clip_group_of(&s, id);
    run(&mut s, "select.set", json!({"ids": [g.0]}));
    run(&mut s, "object.clippingMask.release", json!({}));
    assert!(!s.doc().unwrap().doc.node(g).unwrap().extras().placement_clip);
    // Clipping again, with the user's ellipse for its path (as the Layers panel's clip toggle does).
    let ellipse = craft_geom::shapes::ellipse(craft_geom::Rect::new(100.0, 50.0, 300.0, 250.0));
    s.edit("t", |doc, _| {
        let c = doc.node(g).unwrap().children().unwrap().iter().find(|c| matches!(c.kind, NodeKind::Path { .. })).unwrap().id;
        if let NodeKind::Path { path, clipping, .. } = &mut doc.node_mut(c).unwrap().kind {
            (*path, *clipping) = (ellipse.clone(), true);
        }
        doc.node_mut(g).unwrap().set_clips(true);
        Ok(())
    })
    .unwrap();
    apply(&mut s, id, json!({"clip": false}));
    assert_eq!(clip_group_of(&s, id), g, "the user's mask stays");
    write(&d.file("photo.png"), &png(900, 300, RED));
    run(&mut s, "links.update", json!({}));
    let doc = &s.doc().unwrap().doc;
    let NodeKind::Path { path, .. } = &doc.node(g).unwrap().clipping_path().unwrap().kind else { panic!() };
    assert_eq!(*path, ellipse, "never reshaped");
}

/// After File Dimensions has unrotated a clipped image, its clip, still turned with the old bounds,
/// is still its clip: a new alignment moves the art in it, and a bigger file is clipped by it.
#[test]
fn a_rotated_clip_stays_the_images_after_file_dimensions() {
    let (mut s, id, d) = squeezed("apply-rotated-clip-later");
    run(&mut s, "object.rotate", json!({"angle": 45}));
    apply(&mut s, id, json!({"preserve": "fill", "clip": true}));
    apply(&mut s, id, json!({"preserve": "fileDimensions"}));
    let (clip, _, _) = clips_around(&s, id);
    let box_ = clip.bounds().unwrap();
    let (r, b) = apply(&mut s, id, json!({"align": "topLeft"}));
    assert_eq!(r["applied"], json!([id.0]));
    assert_eq!([b[0], b[1]], corners(box_)[..2], "at the clip's bounding box's top left");
    write(&d.file("photo.png"), &png(1200, 600, RED));
    run(&mut s, "links.update", json!({}));
    assert_eq!(clips_around(&s, id), (clip, true, 1), "the rotated clip, not the art's own rectangle");
}

/// File Dimensions centers a sheared image in the bounding box of the art as it was placed.
#[test]
fn file_dimensions_centers_a_sheared_image_in_its_bounding_box() {
    let (mut s, id, _d) = squeezed("apply-shear-file");
    let before = bounds(&s, id);
    let xf = image(&s, id).xf * craft_geom::Affine::new([1.0, 0.0, 0.5, 1.0, 0.0, 0.0]);
    s.edit("t", |d, _| {
        if let NodeKind::Image(im) = &mut d.node_mut(id).unwrap().kind {
            im.xf = xf;
        }
        Ok(())
    })
    .unwrap();
    let sheared = bounds(&s, id);
    assert!(sheared.width() > before.width());
    let (_, b) = apply(&mut s, id, json!({"preserve": "fileDimensions"}));
    let mid = |r: [f64; 4]| [(r[0] + r[2]) / 2.0, (r[1] + r[3]) / 2.0];
    assert_eq!(mid(b), mid(corners(sheared)));
}

/// A clip group that an export asset, a saved selection or a variable names stays as a plain group with
/// Clip off, so what names it goes on doing so, also with a relink. Without them the group goes. Either way, what was
/// selected stays selected: the group, or the image in its place.
#[test]
fn clip_off_keeps_a_group_that_something_names() {
    for named in ["nothing", "asset", "selection", "variable"] {
        for relinked in [false, true] {
            let case = format!("{named}, relinked {relinked}");
            let (mut s, id, d) = squeezed("apply-clip-off-named");
            write(&d.file("wide.png"), &png(900, 300, BLUE));
            apply(&mut s, id, json!({"preserve": "fill", "clip": true}));
            let g = clip_group_of(&s, id);
            match named {
                "asset" => drop(run(&mut s, "assets.add", json!({"ids": [g.0], "name": "Photo"}))),
                _ => s
                    .edit("t", |d, _| {
                        if named == "selection" {
                            d.saved_selections = vec![vectorcraft_doc::SavedSelection { name: "Photo".into(), objects: vec![g] }].into();
                        }
                        if named == "variable" {
                            d.variables.variables.push(vectorcraft_doc::variables::Variable {
                                name: "Shown".into(),
                                kind: vectorcraft_doc::variables::VariableKind::Visibility,
                            });
                            d.variables.bindings.insert(g, ["Shown".to_string()].into());
                        }
                        Ok(())
                    })
                    .unwrap(),
            }
            run(&mut s, "select.set", json!({"ids": [g.0]}));
            if relinked {
                s.edit("t", |d, _| {
                    let NodeKind::Image(im) = &mut d.node_mut(id).unwrap().kind else { panic!("an image") };
                    im.placement.clip = false;
                    Ok(())
                })
                .unwrap();
                relink(&mut s, id, &d.file("wide.png"), None);
            } else {
                apply(&mut s, id, json!({"clip": false}));
            }
            let st = s.doc().unwrap();
            let group = st.doc.node(g);
            assert_eq!(group.is_some(), named != "nothing", "{case}");
            if let Some(group) = group {
                assert!(matches!(&group.kind, NodeKind::Group { children, clip: false } if children.len() == 1), "{case}: {group:?}");
            }
            assert_eq!(st.selection.objects, [if group.is_some() { g } else { id }], "{case}");
            match named {
                "asset" => assert_eq!(st.doc.assets[0].nodes, [g], "{case}"),
                "selection" => assert_eq!(st.doc.saved_selections[0].objects, [g], "{case}"),
                "variable" => assert!(st.doc.variables.bindings.contains_key(&g), "{case}"),
                _ => {}
            }
        }
    }
}

/// After Clip off the image is the key object that its clip group was.
#[test]
fn clip_off_makes_the_image_the_key_object() {
    let (mut s, id, _d) = squeezed("apply-clip-off-both-selected");
    let other = run(&mut s, "shape.rectangle", json!({"x": 600, "y": 0, "width": 20, "height": 20}))["id"].as_u64().unwrap();
    apply(&mut s, id, json!({"preserve": "fill", "clip": true}));
    let g = clip_group_of(&s, id);
    s.edit("t", |_, sel| {
        sel.set([g, NodeId(other)]);
        sel.key = Some(g);
        Ok(())
    })
    .unwrap();
    run(&mut s, "links.placementOptions", json!({"ids": [id.0], "clip": false}));
    let sel = &s.doc().unwrap().selection;
    assert_eq!((&sel.objects[..], sel.key), (&[id, NodeId(other)][..], Some(id)));
}

/// Clip off on the clip group isolation mode is in ends isolation mode.
#[test]
fn clip_off_ends_isolating_its_group() {
    let (mut s, id, _d) = squeezed("apply-clip-off-isolated");
    apply(&mut s, id, json!({"preserve": "fill", "clip": true}));
    let g = clip_group_of(&s, id);
    run(&mut s, "select.set", json!({"ids": [g.0]}));
    run(&mut s, "object.isolate", json!({}));
    assert_eq!(s.doc().unwrap().isolation, Some(g));
    apply(&mut s, id, json!({"clip": false}));
    assert_eq!(s.doc().unwrap().isolation, None);
}

/// Far from the origin a clip a little wider than the bounds is still not the bounds' rectangle,
/// and a thin image's overflow across its short side is still an overflow.
#[test]
fn clip_tolerances_follow_the_art_not_its_place() {
    let (mut s, id, _d) = squeezed("apply-far");
    run(&mut s, "object.move", json!({"dx": 8000, "dy": 0}));
    let r = run(&mut s, "shape.rectangle", json!({"x": 8049.996, "y": 0, "width": 300.008, "height": 300}));
    run(&mut s, "object.clippingMask.make", json!({"ids": [r["id"], id.0]}));
    apply(&mut s, id, json!({"preserve": "fill", "clip": true}));
    let (clip, ours, depth) = clips_around(&s, id);
    assert_eq!((corners(clip.bounds().unwrap()), ours, depth), ([8050.0, 0.0, 8350.0, 300.0], true, 2), "a clip of its own inside");
}

/// An image changed by Free Distort keeps its corners: the options are kept for a relink, and it is
/// not among the ids applied.
#[test]
fn a_distorted_image_keeps_its_corners() {
    let (mut s, id, _d) = squeezed("apply-distorted");
    run(&mut s, "object.distort", json!({"corners": [[150, 50], [250, 50], [300, 250], [100, 250]]}));
    assert!(s.doc().unwrap().doc.node(id).unwrap().is_distorted_image());
    let before = image(&s, id).xf;
    let (r, _) = apply(&mut s, id, json!({"preserve": "fill", "clip": true}));
    assert_eq!((&r["applied"], &r["placement"]["preserve"]), (&json!([]), &json!("fill")));
    assert_eq!(image(&s, id).xf, before);
    assert!(s.doc().unwrap().doc.node(id).unwrap().is_distorted_image());
}

/// A clip group the image is already in isn't reshaped: a mask the user drew stays as drawn and
/// the image gets a clip group of its own inside it; without Clip, the mask is left alone.
#[test]
fn an_existing_clip_group_is_not_reshaped() {
    let (mut s, id, _d) = squeezed("apply-mask");
    let mask = NodeId(run(&mut s, "shape.ellipse", json!({"x": 100, "y": 50, "width": 200, "height": 200}))["id"].as_u64().unwrap());
    let outer = run(&mut s, "object.clippingMask.make", json!({"ids": [mask.0, id.0]}))["id"].as_u64().unwrap();
    let path_of = |s: &Session, id: NodeId| match &s.doc().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Path { path, .. } => path.clone(),
        k => panic!("not a path: {k:?}"),
    };
    let ellipse = path_of(&s, mask);
    // Without Clip: only the image changes.
    apply(&mut s, id, json!({"preserve": "fill"}));
    assert_eq!(path_of(&s, mask), ellipse);
    assert_eq!(s.doc().unwrap().doc.parent_of(id), Some(NodeId(outer)));
    run(&mut s, "edit.undo", json!({}));
    // With Clip: the ellipse stays, the image clipped inside it by a rectangle of its own.
    let (r, _) = apply(&mut s, id, json!({"preserve": "fill", "clip": true}));
    assert_eq!(r["applied"], json!([id.0]));
    assert_eq!(path_of(&s, mask), ellipse, "the user's mask isn't reshaped");
    let doc = &s.doc().unwrap().doc;
    let inner = doc.parent_of(id).unwrap();
    assert_ne!(inner, NodeId(outer));
    assert_eq!(doc.parent_of(inner), Some(NodeId(outer)));
    let clip = doc.node(inner).unwrap().clipping_path().expect("a clip group");
    assert_eq!(corners(clip.geometric_bounds().unwrap()), [50.0, 0.0, 350.0, 300.0]);
}

/// A placed document takes its place again the same way, from the artboard it shows.
#[test]
fn placement_options_apply_to_a_placed_document() {
    let dir = Folder::new("apply-placed");
    let path = dir.file("card.vectorcraft");
    let mut d = vectorcraft_doc::Document::new(200.0, 100.0);
    let layer = d.layers[0].id;
    let rect = vectorcraft_doc::Node::path(
        d.alloc_id(),
        craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 200.0, 100.0)),
        vectorcraft_doc::Appearance::basic(vectorcraft_color::Paint::None, vectorcraft_color::Paint::None, 0.0),
    );
    d.insert(Some(layer), 0, rect).unwrap();
    write(&path, &vectorcraft_format::save_file(&d));
    let mut s = session();
    let id = place(&mut s, &path);
    assert!(matches!(s.doc().unwrap().doc.node(id).unwrap().kind, NodeKind::PlacedDocument(_)));
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "object.scale", json!({"sx": 50, "sy": 100}));
    assert_eq!(corners(bounds(&s, id)), [150.0, 100.0, 250.0, 200.0]);
    std::fs::remove_file(&path).unwrap();
    let (r, b) = apply(&mut s, id, json!({"preserve": "fit"}));
    assert_eq!((b, r["applied"].clone()), ([150.0, 125.0, 250.0, 175.0], json!([id.0])));
}

/// A clip group of the user's whose clipping path is already the rectangle of the image's bounds is kept, and the
/// image gets one of its own inside it, as in any other: a new alignment then moves the image in that rectangle.
/// Clip off takes the image's own away again. So does a relink in a symbol.
#[test]
fn a_clip_to_the_images_own_bounds_is_kept() {
    let (mut s, id, _d) = squeezed("apply-own-clip");
    let r = run(&mut s, "shape.rectangle", json!({"x": 50, "y": 0, "width": 300, "height": 300}));
    let outer = NodeId(run(&mut s, "object.clippingMask.make", json!({"ids": [r["id"], id.0]}))["id"].as_u64().unwrap());
    let (r, b) = apply(&mut s, id, json!({"preserve": "fill", "clip": true}));
    assert_eq!((b, r["applied"].clone()), ([-100.0, 0.0, 500.0, 300.0], json!([id.0])), "moved");
    let inner = clip_group_of(&s, id);
    assert_ne!(inner, outer, "a clip group of its own");
    assert_eq!(s.doc().unwrap().doc.parent_of(inner), Some(outer), "inside the user's");
    let (r, b) = apply(&mut s, id, json!({"align": "topLeft"}));
    assert_eq!((b, r["applied"].clone()), ([50.0, 0.0, 650.0, 300.0], json!([id.0])), "aligned in the rectangle");
    assert_eq!(clip_group_of(&s, id), inner);
    apply(&mut s, id, json!({"clip": false}));
    assert_eq!(s.doc().unwrap().doc.parent_of(id), Some(outer), "the user's clip group stays");

    // Filled by a relink in a symbol, then relinked with another alignment. A symbol holds its art scaled into a box
    // of 20 pt.
    let (mut s, id, d) = squeezed("nested-own-clip");
    let r = run(&mut s, "shape.rectangle", json!({"x": 50, "y": 0, "width": 300, "height": 300}));
    let outer = run(&mut s, "object.clippingMask.make", json!({"ids": [r["id"], id.0]}))["id"].clone();
    run(&mut s, "symbol.new", json!({"ids": [outer], "name": "Masked"}));
    let inner = linked_in_symbol(&s);
    let placed = |s: &Session| {
        let (mut groups, mut at) = (0, None);
        s.doc().unwrap().doc.symbols[0].art.walk(&mut |n: &vectorcraft_doc::Node| {
            groups += usize::from(matches!(n.kind, NodeKind::Group { clip: true, .. }));
            if let NodeKind::Image(im) = &n.kind {
                at = Some(im.xf.transform_rect_bbox(craft_geom::Rect::new(0.0, 0.0, f64::from(im.width), f64::from(im.height))));
            }
        });
        (groups, corners(at.expect("an image")))
    };
    let (_, [x, y, ..]) = placed(&s);
    for (name, align, left) in [("wide.png", "center", -10.0), ("wider.png", "topLeft", 0.0)] {
        write(&d.file(name), &png(600, 300, BLUE));
        run(&mut s, "links.placementOptions", json!({"ids": [inner.0], "preserve": "fill", "align": align, "clip": true}));
        run(&mut s, "links.relink", json!({"ids": [inner.0], "path": d.file(name)}));
        assert_eq!(placed(&s), (2, [x + left, y, x + left + 40.0, y + 20.0]), "{align}");
    }
}

/// A small move counts far from the origin too: an image that overflows its clip by half a point moves by it there.
#[test]
fn a_new_alignment_moves_an_image_far_from_the_origin() {
    const FAR: f64 = 900_000_000.0;
    let (mut s, id, _d) = squeezed("apply-far-align");
    run(&mut s, "document.setup", json!({"canvas": "infinite"}));
    s.edit("t", |d, _| {
        if let Some(NodeKind::Image(im)) = d.node_mut(id).map(|n| &mut n.kind) {
            im.xf = craft_geom::Affine::new([599.5 / 600.0, 0.0, 0.0, 1.0, FAR, 0.0]);
        }
        Ok(())
    })
    .unwrap();
    let (_, b) = apply(&mut s, id, json!({"preserve": "fill", "align": "left", "clip": true}));
    assert_eq!(b, [FAR, 0.0, FAR + 600.0, 300.0]);
    let (r, b) = apply(&mut s, id, json!({"align": "right"}));
    assert_eq!((b, &r["applied"]), ([FAR - 0.5, 0.0, FAR + 599.5, 300.0], &json!([id.0])));
    // Nothing moves once it is there.
    let (r, _) = apply(&mut s, id, json!({"align": "right"}));
    assert_eq!(r["applied"], json!([]));
}

/// Several warnings are joined in `warning` and listed one by one in `warningDetails`, which the status bar translates.
#[test]
fn placement_options_list_each_warning() {
    let (mut s, id, d) = squeezed("apply-warnings");
    write(&d.file("kept.png"), &png(40, 20, BLUE));
    let embedded = place_embedded(&mut s, &d.file("kept.png"));
    let doc_path = d.file("poster.vectorcraft");
    save(&mut s, &doc_path);
    std::fs::remove_file(d.file("photo.png")).unwrap();
    open(&mut s, &doc_path);
    let r = run(&mut s, "links.placementOptions", json!({"ids": [id.0, embedded.0], "preserve": "fileDimensions"}));
    let details = [
        "Embedded images only keep their Placement Options for when they are relinked.",
        "File Dimensions needs the linked file. Relink or update it first.",
    ];
    assert_eq!((&r["warningDetails"], &r["warning"]), (&json!(details), &json!(details.join(" "))), "{r}");
}

/// A single-file DCS file whose composite is drawn through a clipping path, the left half of its
/// 20 × 10 pt page.
fn dcs_file() -> Vec<u8> {
    let plate = "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 20 10\n%%EndComments\n20 10 scale\n2 2 8 [2 0 0 -2 0 2] <0000ffff> image\nshowpage\n%%Trailer\n%%EOF\n";
    let header = |at: usize| {
        format!(
            "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 20 10\n%%PlateFile: (Cyan) EPS #{at:010} {:010}\n%%EndComments\ngsave newpath 0 0 moveto 10 0 lineto 10 10 lineto 0 10 lineto closepath clip newpath\n20 10 scale 2 2 8 [2 0 0 -2 0 2] <808080808080808080808080> false 3 colorimage grestore showpage\n%%EOF\n",
            plate.len()
        )
    };
    let at = header(0).len();
    [header(at).into_bytes(), plate.as_bytes().to_vec()].concat()
}

/// The image of placed object `id` (itself, or inside the DCS file's clip group).
fn placed_image(s: &Session, placed: &Value) -> NodeId {
    let n = s.doc().unwrap().doc.node(NodeId(placed.as_u64().unwrap())).unwrap().clone();
    let mut found = None;
    n.walk(&mut |c: &vectorcraft_doc::Node| {
        if found.is_none() && matches!(c.kind, NodeKind::Image(_)) {
            found = Some(c.id);
        }
    });
    found.expect("an image")
}

/// Relinked with Clip to Bounding Box from a DCS file to a file that overflows its bounds: the DCS
/// file's clip group takes Clip to Bounding Box's rectangle (the old clipping path no longer
/// applies), not a second clip group inside it.
#[test]
fn relinked_from_a_dcs_file_with_clip_the_files_clip_group_takes_the_rectangle() {
    let dir = Folder::new("dcs-clip-relink");
    write(&dir.file("pic.eps"), &dcs_file());
    let mut s = session();
    let placed = run(&mut s, "file.place", json!({"path": dir.file("pic.eps"), "at": [200, 150]}))["ids"][0].clone();
    let id = placed_image(&s, &placed);
    let old = bounds(&s, id);
    run(&mut s, "links.placementOptions", json!({"ids": [id.0], "preserve": "fill", "clip": true}));
    write(&dir.file("wide.png"), &png(600, 100, BLUE));
    run(&mut s, "links.relink", json!({"ids": [id.0], "path": dir.file("wide.png")}));
    let (path, ours, depth) = clips_around(&s, id);
    assert_eq!((ours, depth), (true, 1), "one clip group, Clip to Bounding Box's");
    assert_eq!(path.bounds().map(corners), Some(corners(old)), "the image's old bounds");
}

/// A DCS file relinked inside Clip to Bounding Box's clip group gets its own clip group inside
/// it; Clip off still lets go of Clip to Bounding Box's, leaving the file's.
#[test]
fn clip_off_lets_go_of_clip_to_bounding_boxs_group_around_a_dcs_files() {
    let dir = Folder::new("dcs-nest-off");
    write(&dir.file("photo.png"), &png(600, 300, RED));
    write(&dir.file("wide.png"), &png(900, 300, RED));
    write(&dir.file("pic.eps"), &dcs_file());
    let mut s = session();
    let id = place(&mut s, &dir.file("photo.png"));
    run(&mut s, "links.placementOptions", json!({"ids": [id.0], "preserve": "fill", "clip": true}));
    run(&mut s, "links.relink", json!({"ids": [id.0], "path": dir.file("wide.png")}));
    assert_eq!((clips_around(&s, id).1, clips_around(&s, id).2), (true, 1));
    run(&mut s, "links.relink", json!({"ids": [id.0], "path": dir.file("pic.eps")}));
    assert_eq!((clips_around(&s, id).1, clips_around(&s, id).2), (false, 2), "the file's clip group inside Clip to Bounding Box's");
    run(&mut s, "links.placementOptions", json!({"ids": [id.0], "clip": false}));
    assert_eq!((clips_around(&s, id).1, clips_around(&s, id).2), (false, 1), "only the file's is left");
}

/// A DCS file's clipping path taking Clip to Bounding Box's group, or going from it, leaves the
/// group no longer Clip to Bounding Box's.
#[test]
fn a_dcs_files_clip_leaves_no_clip_to_bounding_box_mark() {
    let dir = Folder::new("dcs-unmark");
    write(&dir.file("pic.eps"), &dcs_file());
    let mut s = session();
    let placed = run(&mut s, "file.place", json!({"path": dir.file("pic.eps"), "at": [200, 150]}))["ids"][0].clone();
    let id = placed_image(&s, &placed);
    let group = clip_group_of(&s, id);
    s.edit("t", |d, _| {
        if let Some(g) = d.node_mut(group) {
            g.extras_mut().placement_clip = true;
        }
        Ok(())
    })
    .unwrap();
    write(&dir.file("plain.png"), &png(20, 10, BLUE));
    run(&mut s, "links.relink", json!({"ids": [id.0], "path": dir.file("plain.png")}));
    let doc = &s.doc().unwrap().doc;
    let g = doc.node(doc.parent_of(id).unwrap()).unwrap();
    assert!(matches!(g.kind, NodeKind::Group { clip: false, .. }) && !g.extras().placement_clip, "{g:?}");
}

/// An image in a symbol that Clip to Bounding Box clips fills the same frame each time its file
/// changes, as one in the layers does.
#[test]
fn a_filled_image_in_a_symbol_keeps_its_frame_when_relinked() {
    let dir = Folder::new("nested-fill-frame");
    write(&dir.file("a.png"), &png(200, 100, RED));
    write(&dir.file("b.png"), &png(600, 100, BLUE));
    write(&dir.file("c.png"), &png(100, 600, RED));
    let mut s = session();
    let id = place(&mut s, &dir.file("a.png"));
    run(&mut s, "links.placementOptions", json!({"ids": [id.0], "preserve": "fill", "clip": true}));
    run(&mut s, "symbol.new", json!({"name": "Mark", "ids": [id.0]}));
    // The image of the symbol's art, its bounds there and the clipping paths around it.
    let nested = |s: &Session| {
        let (mut image, mut clips) = (None, vec![]);
        s.doc().unwrap().doc.symbols[0].art.walk(&mut |n: &vectorcraft_doc::Node| match &n.kind {
            NodeKind::Image(_) => image = Some((n.id, corners(n.geometric_bounds().unwrap()))),
            NodeKind::Path { path, clipping: true, .. } => clips.push(corners(path.bounds().unwrap())),
            _ => {}
        });
        let (id, bounds) = image.unwrap();
        (id, bounds, clips)
    };
    let (_, frame, _) = nested(&s);
    for file in ["b.png", "c.png", "b.png"] {
        let at = nested(&s).0;
        run(&mut s, "links.relink", json!({"ids": [at.0], "path": dir.file(file)}));
        assert_eq!(nested(&s).2, [frame], "{file}: one clip, the image's first frame");
    }
}

/// A clip Clip to Bounding Box made whose path the user reshapes is the user's in a symbol too, as in the layers: a
/// relink gives the image a clip group of its own inside it and leaves the shape.
#[test]
fn a_reshaped_clip_in_a_symbol_is_the_users() {
    let (mut s, id, d) = squeezed("nested-reshaped");
    write(&d.file("wide.png"), &png(900, 300, BLUE));
    apply(&mut s, id, json!({"preserve": "fill", "clip": true}));
    let group = clip_group_of(&s, id);
    run(&mut s, "symbol.new", json!({"name": "Reshaped", "ids": [group.0]}));
    let inner = {
        let mut inner = None;
        s.doc().unwrap().doc.symbols[0].art.walk(&mut |n: &vectorcraft_doc::Node| {
            if matches!(n.kind, NodeKind::Image(_)) {
                inner = Some(n.id);
            }
        });
        inner.unwrap()
    };
    fn cut_corner(n: &mut vectorcraft_doc::Node) {
        if let NodeKind::Path { path, clipping: true, .. } = &mut n.kind {
            path.subpaths[0].anchors.pop();
        }
        for c in n.children_mut().into_iter().flatten() {
            cut_corner(std::sync::Arc::make_mut(c));
        }
    }
    s.edit("t", |d, _| {
        cut_corner(std::sync::Arc::make_mut(&mut d.symbols[0].art));
        Ok(())
    })
    .unwrap();
    run(&mut s, "links.relink", json!({"ids": [inner.0], "path": d.file("wide.png")}));
    let clips = symbol_clips(&s, "Reshaped", inner);
    assert_eq!(clips[0].0.anchors().count(), 3, "the user's shape stays: {clips:?}");
    assert_eq!(clips.len(), 2, "the image's own clip inside it: {clips:?}");
}

/// Clip off keeps a clipping path the user painted, as Release Clipping Mask does: only the plain rectangle Clip to
/// Bounding Box made goes.
#[test]
fn clip_off_keeps_a_clipping_path_the_user_painted() {
    let (mut s, id, _d) = squeezed("apply-clip-off-painted");
    apply(&mut s, id, json!({"preserve": "fill", "clip": true}));
    let doc = &s.doc().unwrap().doc;
    let path = doc.node(doc.parent_of(id).unwrap()).unwrap().clipping_path().unwrap().id;
    s.edit("t", |d, _| {
        let (none, black) = (vectorcraft_color::Paint::None, vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK));
        d.node_mut(path).unwrap().appearance = vectorcraft_doc::Appearance::basic(none, black, 2.0).into();
        Ok(())
    })
    .unwrap();
    apply(&mut s, id, json!({"clip": false}));
    let doc = &s.doc().unwrap().doc;
    let kept = doc.node(path).expect("the painted path stays");
    assert!(!kept.is_clipping_path(), "it clips no more");
    assert!(matches!(doc.node(doc.parent_of(id).unwrap()).unwrap().kind, NodeKind::Group { clip: false, .. }), "a plain group of both");
}

/// Placement Options move an image together with the clipping path its own file draws it through.
#[test]
fn a_dcs_files_clip_follows_its_image_when_placement_options_move_it() {
    let dir = Folder::new("dcs-clip-follows");
    write(&dir.file("pic.eps"), &dcs_file());
    let mut s = session();
    let placed = run(&mut s, "file.place", json!({"path": dir.file("pic.eps"), "at": [200, 150]}))["ids"][0].clone();
    let id = placed_image(&s, &placed);
    let group = clip_group_of(&s, id);
    // Squeezed to half its width, the file's clip with it.
    run(&mut s, "select.set", json!({"ids": [group.0]}));
    run(&mut s, "object.scale", json!({"sx": 50, "sy": 100}));
    // The file's path is the left half of its picture.
    let halves = |s: &Session| {
        let (path, b) = (clips_around(s, id).0.bounds().unwrap(), bounds(s, id));
        ((path.x0 - b.x0).abs() < 1e-6 && (path.width() - b.width() / 2.0).abs() < 1e-6, path, b)
    };
    assert!(halves(&s).0, "{:?}", halves(&s));
    let (r, _) = apply(&mut s, id, json!({"preserve": "fit"}));
    assert_eq!(r["applied"], json!([id.0]));
    assert!(halves(&s).0, "fitted: {:?}", halves(&s));
    apply(&mut s, id, json!({"preserve": "fileDimensions"}));
    assert!(halves(&s).0, "at the file's size: {:?}", halves(&s));
}

/// Relinks `id` to the file at `path`, with a `preserve` choice when given.
fn relink(s: &mut Session, id: NodeId, path: &str, preserve: Option<&str>) {
    let mut params = json!({"ids": [id.0], "path": path});
    if let Some(preserve) = preserve {
        params["preserve"] = json!(preserve);
    }
    run(s, "links.relink", params);
}

/// An embedded image keeps Clip to Bounding Box's clip group when Clip is turned off, and a relink lets it out,
/// also when the new file brings a clipping path of its own or the relink names a Preserve choice.
#[test]
fn a_relink_lets_an_embedded_image_out_of_a_clip_turned_off() {
    for (dcs, preserve) in [(false, None), (true, None), (false, Some("fill")), (true, Some("fill")), (false, Some("bounds"))] {
        let (mut s, id, d) = squeezed("embedded-clip-off");
        write(&d.file("pic.eps"), &dcs_file());
        write(&d.file("wide.png"), &png(900, 300, BLUE));
        apply(&mut s, id, json!({"preserve": "fill", "clip": true}));
        run(&mut s, "links.embed", json!({"ids": [id.0]}));
        apply(&mut s, id, json!({"clip": false}));
        assert_eq!((clips_around(&s, id).1, clips_around(&s, id).2), (true, 1), "embedded: it waits for a relink");
        relink(&mut s, id, &d.file(if dcs { "pic.eps" } else { "wide.png" }), preserve);
        let doc = &s.doc().unwrap().doc;
        if dcs {
            assert_eq!((clips_around(&s, id).1, clips_around(&s, id).2), (false, 1), "only the file's clip group, {preserve:?}");
        } else {
            assert!(matches!(doc.node(doc.parent_of(id).unwrap()).unwrap().kind, NodeKind::Layer { .. }), "unclipped, {preserve:?}");
        }
    }
}

/// The linked object in the art of the first symbol of `s`.
fn linked_in_symbol(s: &Session) -> NodeId {
    let mut inner = None;
    s.doc().unwrap().doc.symbols[0].art.walk(&mut |n: &vectorcraft_doc::Node| {
        if matches!(n.kind, NodeKind::Image(_) | NodeKind::PlacedDocument(_)) {
            inner = Some(n.id);
        }
    });
    inner.expect("a linked object in the symbol")
}

/// A relink lets an image in a symbol out of Clip to Bounding Box's clip group once Clip is off, as in the layers:
/// a file's own clipping path, a group's opacity and a mask the user drew stay. A Preserve choice of the relink
/// changes none of it.
#[test]
fn a_relink_lets_an_image_in_a_symbol_out_of_a_clip_turned_off() {
    for (dcs, faded, masked, preserve) in [
        (false, false, false, None),
        (true, false, false, None),
        (false, true, false, None),
        (false, false, true, None),
        (false, false, false, Some("fill")),
        (true, false, false, Some("fill")),
        (false, false, true, Some("bounds")),
    ] {
        let case = format!("dcs {dcs}, faded {faded}, masked {masked}, {preserve:?}");
        let (mut s, id, d) = squeezed("nested-clip-off");
        write(&d.file("pic.eps"), &dcs_file());
        write(&d.file("wide.png"), &png(900, 300, BLUE));
        apply(&mut s, id, json!({"preserve": "fill", "clip": true}));
        let mut group = clip_group_of(&s, id);
        if faded {
            s.edit("t", |d, _| {
                d.node_mut(group).unwrap().opacity = 0.5;
                Ok(())
            })
            .unwrap();
        }
        if masked {
            let mask = run(&mut s, "shape.ellipse", json!({"x": 100, "y": 50, "width": 200, "height": 200}))["id"].clone();
            run(&mut s, "object.clippingMask.make", json!({"ids": [mask, group.0]}));
            group = s.doc().unwrap().doc.parent_of(group).unwrap();
        }
        run(&mut s, "symbol.new", json!({"name": "Clipped", "ids": [group.0]}));
        let inner = linked_in_symbol(&s);
        let before = symbol_clips(&s, "Clipped", inner).len();
        run(&mut s, "links.placementOptions", json!({"ids": [inner.0], "clip": false}));
        assert_eq!(symbol_clips(&s, "Clipped", inner).len(), before, "{case}: art in a symbol waits for a relink");
        relink(&mut s, inner, &d.file(if dcs { "pic.eps" } else { "wide.png" }), preserve);
        let clips = symbol_clips(&s, "Clipped", inner);
        assert!(clips.iter().all(|(_, ours)| !ours), "{case}: {clips:?}");
        assert_eq!(clips.len(), usize::from(dcs) + usize::from(masked), "{case}: {clips:?}");
        let mut fades = false;
        s.doc().unwrap().doc.symbols[0].art.walk(&mut |n: &vectorcraft_doc::Node| fades |= n.opacity == 0.5);
        assert_eq!(fades, faded, "{case}: the group's opacity stays");
    }
}

/// So does an image in a symbol whose file's own clip group is inside Clip to Bounding Box's: the file's stays when the
/// new file has a clipping path too.
#[test]
fn a_relink_lets_an_image_in_a_symbol_and_its_files_clip_out_of_a_clip_turned_off() {
    for (file, left) in [("other.eps", 1), ("wide.png", 0)] {
        let (mut s, id, d) = squeezed("nested-dcs-clip-off");
        write(&d.file("pic.eps"), &dcs_file());
        write(&d.file("other.eps"), &dcs_file());
        write(&d.file("wide.png"), &png(900, 300, BLUE));
        apply(&mut s, id, json!({"preserve": "fill", "clip": true}));
        let group = clip_group_of(&s, id);
        run(&mut s, "links.relink", json!({"ids": [id.0], "path": d.file("pic.eps")}));
        run(&mut s, "symbol.new", json!({"name": "Clipped", "ids": [group.0]}));
        let inner = linked_in_symbol(&s);
        let marks = |s: &Session| symbol_clips(s, "Clipped", inner).iter().filter(|(_, ours)| *ours).count();
        assert_eq!((symbol_clips(&s, "Clipped", inner).len(), marks(&s)), (2, 1), "the file's clip group inside Clip to Bounding Box's");
        run(&mut s, "links.placementOptions", json!({"ids": [inner.0], "clip": false}));
        run(&mut s, "links.relink", json!({"ids": [inner.0], "path": d.file(file)}));
        assert_eq!((symbol_clips(&s, "Clipped", inner).len(), marks(&s)), (left, 0), "{file}");
    }
}

/// So does a placed document in a symbol.
#[test]
fn a_relink_lets_a_placed_document_in_a_symbol_out_of_a_clip_turned_off() {
    for preserve in [None, Some("fill")] {
        let dir = Folder::new("nested-document-clip-off");
        let path = dir.file("card.vectorcraft");
        let mut d = vectorcraft_doc::Document::new(200.0, 100.0);
        let layer = d.layers[0].id;
        let rect = vectorcraft_doc::Node::path(
            d.alloc_id(),
            craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 200.0, 100.0)),
            vectorcraft_doc::Appearance::basic(vectorcraft_color::Paint::None, vectorcraft_color::Paint::None, 0.0),
        );
        d.insert(Some(layer), 0, rect).unwrap();
        write(&path, &vectorcraft_format::save_file(&d));
        let mut s = session();
        let id = place(&mut s, &path);
        run(&mut s, "select.set", json!({"ids": [id.0]}));
        run(&mut s, "object.scale", json!({"sx": 50, "sy": 100}));
        apply(&mut s, id, json!({"preserve": "fill", "clip": true}));
        let group = clip_group_of(&s, id);
        run(&mut s, "symbol.new", json!({"name": "Clipped", "ids": [group.0]}));
        let inner = linked_in_symbol(&s);
        run(&mut s, "links.placementOptions", json!({"ids": [inner.0], "clip": false}));
        assert_eq!(symbol_clips(&s, "Clipped", inner).len(), 1);
        relink(&mut s, inner, &path, preserve);
        assert_eq!(symbol_clips(&s, "Clipped", inner).len(), 0, "in a symbol, {preserve:?}");
    }
}

/// Puts object `id`, alone, into `groups` groups, one inside the other.
fn group_alone(s: &mut Session, id: NodeId, groups: usize) {
    let mut art = id;
    for _ in 0..groups {
        run(s, "select.set", json!({"ids": [art.0]}));
        run(s, "object.group", json!({}));
        art = s.doc().unwrap().doc.parent_of(art).unwrap();
    }
}

/// Clip to Bounding Box's clip group holds the picture through any number of the user's groups that hold just it:
/// Clip off lets it out, a Fill places it in the clip's rectangle, and a relink gives it no second clip. That holds
/// in the layers and in a symbol, also when the file has a clipping path of its own, and the groups stay.
#[test]
fn a_clip_is_found_through_the_groups_around_its_picture() {
    let plain_groups = |art: &vectorcraft_doc::Node| {
        let mut plain = 0;
        art.walk(&mut |n: &vectorcraft_doc::Node| plain += usize::from(matches!(n.kind, NodeKind::Group { clip: false, .. })));
        plain
    };
    for (groups, nested, dcs) in [1, 2, 3].into_iter().flat_map(|g| [(g, false, false), (g, true, false), (g, false, true), (g, true, true)]) {
        let case = format!("{groups} groups, nested {nested}, a DCS file {dcs}");
        let (mut s, id, d) = squeezed("clip-through-groups");
        write(&d.file("wide.png"), &png(900, 300, BLUE));
        write(&d.file("tall.png"), &png(300, 900, RED));
        write(&d.file("pic.eps"), &dcs_file());
        apply(&mut s, id, json!({"preserve": "fill", "clip": true}));
        let (outer, rect) = (clip_group_of(&s, id), corners(clips_around(&s, id).0.bounds().unwrap()));
        // The file's own clip group, inside Clip to Bounding Box's, goes into the groups with the picture.
        let mut held = id;
        if dcs {
            run(&mut s, "links.relink", json!({"ids": [id.0], "path": d.file("pic.eps")}));
            held = clip_group_of(&s, id);
            assert_ne!(held, outer, "{case}");
        }
        group_alone(&mut s, held, groups);
        let files = usize::from(dcs);
        if nested {
            run(&mut s, "symbol.new", json!({"name": "Grouped", "ids": [outer.0]}));
            let inner = linked_in_symbol(&s);
            let clips =
                |s: &Session| symbol_clips(s, "Grouped", inner).into_iter().map(|(p, ours)| (corners(p.bounds().unwrap()), ours)).collect::<Vec<_>>();
            let plain = |s: &Session| plain_groups(&s.doc().unwrap().doc.symbols.iter().find(|y| y.name == "Grouped").unwrap().art);
            let (before, were) = (clips(&s), plain(&s));
            assert_eq!(before.iter().filter(|(_, ours)| *ours).count(), 1, "{case}");
            if !dcs {
                for file in ["wide.png", "tall.png"] {
                    run(&mut s, "links.relink", json!({"ids": [inner.0], "path": d.file(file)}));
                    assert_eq!(clips(&s), before, "{case}: {file} fills the one clip");
                }
            }
            run(&mut s, "links.placementOptions", json!({"ids": [inner.0], "clip": false}));
            let again = if dcs { "pic.eps" } else { "wide.png" };
            run(&mut s, "links.relink", json!({"ids": [inner.0], "path": d.file(again)}));
            let left = clips(&s);
            assert_eq!((left.len(), left.iter().any(|(_, ours)| *ours)), (files, false), "{case}: only the file's clip is left");
            assert_eq!(plain(&s), were, "{case}: the user's groups stay");
        } else {
            if !dcs {
                for file in ["wide.png", "tall.png"] {
                    run(&mut s, "links.relink", json!({"ids": [id.0], "path": d.file(file)}));
                    let doc = &s.doc().unwrap().doc;
                    let clip = doc.node(outer).unwrap().clipping_path().unwrap();
                    assert_eq!(corners(clip.path_data().unwrap().bounds().unwrap()), rect, "{case}: {file} fills the one clip");
                    let b = bounds(&s, id);
                    assert!(b.x0 <= rect[0] + 1e-6 && b.y0 <= rect[1] + 1e-6 && b.x1 >= rect[2] - 1e-6 && b.y1 >= rect[3] - 1e-6, "{case}: {b:?}");
                    assert!((b.width() - (rect[2] - rect[0])).abs() < 1e-6 || (b.height() - (rect[3] - rect[1])).abs() < 1e-6, "{case}: {b:?}");
                }
            }
            let (r, _) = apply(&mut s, id, json!({"clip": false}));
            assert_eq!(r["applied"], json!([id.0]), "{case}");
            let doc = &s.doc().unwrap().doc;
            assert!(doc.node(outer).is_none(), "{case}: let out");
            let (mut at, mut clips, mut plain) = (id, 0, 0);
            while let Some(p) = doc.parent_of(at) {
                match doc.node(p).unwrap().kind {
                    NodeKind::Group { clip: true, .. } => clips += 1,
                    NodeKind::Group { .. } => plain += 1,
                    _ => {}
                }
                at = p;
            }
            assert_eq!((clips, plain), (files, groups), "{case}: the file's clip and the user's groups stay");
        }
    }
}

/// Options that clip a picture again once it and its clip group were sheared put a second clip group inside the
/// slanted one. Turning Clip off lets the picture out of both, in the layers and in a symbol.
#[test]
fn clip_off_lets_go_of_every_clip_around_a_sheared_picture() {
    for (preserve, nested, between) in [
        ("fill", false, "nothing"),
        ("fill", true, "nothing"),
        ("fill", false, "group"),
        ("fill", true, "group"),
        ("fill", false, "two groups"),
        ("fill", true, "two groups"),
        ("fill", false, "mask"),
        ("fill", true, "mask"),
        ("fileDimensions", false, "nothing"),
        ("fileDimensions", true, "nothing"),
    ] {
        let case = format!("{preserve}, nested {nested}, {between} between");
        let (mut s, id, d) = squeezed("sheared-clips-off");
        write(&d.file("wide.png"), &png(900, 300, BLUE));
        apply(&mut s, id, json!({"preserve": "fill", "clip": true}));
        let group = clip_group_of(&s, id);
        run(&mut s, "select.set", json!({"ids": [group.0]}));
        run(&mut s, "object.scale", json!({"sx": 50, "sy": 50}));
        run(&mut s, "object.shear", json!({"angle": 20}));
        apply(&mut s, id, json!({"preserve": preserve}));
        let stays = usize::from(between == "mask");
        let groups = ["nothing", "group", "two groups"].iter().position(|b| *b == between).unwrap_or(1);
        let inner = clip_group_of(&s, id);
        group_alone(&mut s, inner, groups);
        if between == "mask" {
            // The user's group becomes a clip group of the user's ellipse.
            let group = s.doc().unwrap().doc.parent_of(clip_group_of(&s, id)).unwrap();
            let ellipse = NodeId(run(&mut s, "shape.ellipse", json!({"x": 60, "y": 60, "width": 90, "height": 90}))["id"].as_u64().unwrap());
            s.edit("t", |d, _| {
                let mut mask = std::sync::Arc::unwrap_or_clone(d.remove(ellipse)?);
                mask.appearance = Default::default();
                if let NodeKind::Path { clipping, .. } = &mut mask.kind {
                    *clipping = true;
                }
                d.insert(Some(group), 1, mask)?;
                if let NodeKind::Group { clip, .. } = &mut d.node_mut(group).unwrap().kind {
                    *clip = true;
                }
                Ok(())
            })
            .unwrap();
        }
        assert_eq!(clips_around(&s, id).2, 2 + stays, "{case}");
        if nested {
            run(&mut s, "symbol.new", json!({"name": "Sheared", "ids": [group.0]}));
            let inner = linked_in_symbol(&s);
            run(&mut s, "links.placementOptions", json!({"ids": [inner.0], "clip": false}));
            run(&mut s, "links.relink", json!({"ids": [inner.0], "path": d.file("wide.png")}));
            let clips: Vec<bool> = symbol_clips(&s, "Sheared", inner).into_iter().map(|(_, ours)| ours).collect();
            assert_eq!(clips, vec![false; stays], "{case}: only the user's mask stays");
        } else {
            apply(&mut s, id, json!({"clip": false}));
            let doc = &s.doc().unwrap().doc;
            let mut around = doc.node(doc.parent_of(id).unwrap()).unwrap();
            for _ in 0..groups {
                let clips = matches!(around.kind, NodeKind::Group { clip: true, .. });
                assert!(matches!(around.kind, NodeKind::Group { .. }) && clips == (between == "mask"), "{case}: the user's group stays");
                around = doc.node(doc.parent_of(around.id).unwrap()).unwrap();
            }
            assert!(matches!(around.kind, NodeKind::Layer { .. }), "{case}: unclipped");
        }
    }
}

/// The reply names the linked pictures that stay in place: those outside the layers until they are relinked, and
/// distorted ones, which keep their corners then too.
#[test]
fn placement_options_say_which_linked_art_stays_in_place() {
    let (mut s, id, _d) = squeezed("apply-waiting");
    let (r, _) = apply(&mut s, id, json!({"preserve": "fit"}));
    assert_eq!((r.get("waiting"), r.get("distorted"), r.get("warning")), (None, None, None), "{r}");
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "symbol.new", json!({"name": "Waits"}));
    let inner = linked_in_symbol(&s);
    let r = run(&mut s, "links.placementOptions", json!({"ids": [inner.0], "preserve": "fill"}));
    assert_eq!((r["applied"].clone(), r["waiting"].clone(), r.get("distorted")), (json!([]), json!([inner.0]), None), "{r}");
    assert_eq!(r["warning"], "Linked files in symbols, patterns and opacity masks take their Placement Options when they are relinked or updated.");

    let (mut s, id, _d) = squeezed("apply-distorted-warning");
    run(&mut s, "object.distort", json!({"corners": [[150, 50], [250, 50], [300, 250], [100, 250]]}));
    let r = run(&mut s, "links.placementOptions", json!({"ids": [id.0], "preserve": "fill"}));
    assert_eq!((r["applied"].clone(), r.get("waiting"), r["distorted"].clone()), (json!([]), None, json!([id.0])), "{r}");
    assert_eq!(r["warning"], "Placement Options don't move distorted images. They keep their corners.");
}

/// Turning Clip off also lets art out of its clip group once the two were sheared, in the layers and in a symbol. A
/// shape that is no slanted rectangle is the user's.
#[test]
fn clip_off_lets_go_of_a_sheared_clip() {
    for nested in [false, true] {
        let (mut s, id, d) = squeezed("sheared-clip-off");
        write(&d.file("wide.png"), &png(900, 300, BLUE));
        apply(&mut s, id, json!({"preserve": "fill", "clip": true}));
        let group = clip_group_of(&s, id);
        run(&mut s, "select.set", json!({"ids": [group.0]}));
        run(&mut s, "object.shear", json!({"angle": 20}));
        assert_eq!((clips_around(&s, id).1, clips_around(&s, id).2), (true, 1));
        if nested {
            run(&mut s, "symbol.new", json!({"name": "Sheared", "ids": [group.0]}));
            let inner = linked_in_symbol(&s);
            run(&mut s, "links.placementOptions", json!({"ids": [inner.0], "clip": false}));
            run(&mut s, "links.relink", json!({"ids": [inner.0], "path": d.file("wide.png")}));
            assert_eq!(symbol_clips(&s, "Sheared", inner).len(), 0);
        } else {
            let (r, _) = apply(&mut s, id, json!({"clip": false}));
            assert_eq!(r["applied"], json!([id.0]));
            let doc = &s.doc().unwrap().doc;
            assert!(matches!(doc.node(doc.parent_of(id).unwrap()).unwrap().kind, NodeKind::Layer { .. }), "unclipped");
        }
    }
    let (mut s, id, _d) = squeezed("reshaped-clip-off");
    apply(&mut s, id, json!({"preserve": "fill", "clip": true}));
    let clip = {
        let doc = &s.doc().unwrap().doc;
        doc.node(clip_group_of(&s, id)).unwrap().clipping_path().unwrap().id
    };
    s.edit("t", |d, _| {
        if let NodeKind::Path { path, .. } = &mut d.node_mut(clip).unwrap().kind {
            let a = &mut path.subpaths[0].anchors[0];
            let to = a.p + craft_geom::Vec2::new(10.0, 15.0);
            (a.p, a.h_in, a.h_out) = (to, to, to);
        }
        Ok(())
    })
    .unwrap();
    apply(&mut s, id, json!({"clip": false}));
    assert_eq!(clips_around(&s, id).2, 1, "the user's shape stays");
}
