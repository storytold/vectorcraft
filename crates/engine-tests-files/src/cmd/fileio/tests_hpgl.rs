//! HP-GL plotter files through the commands: `document.open` by extension or by content, File ›
//! Place as one group of paths, the dialogs' filters and the format list, files that aren't
//! HP-GL refused with a message, and `document.export` of one artboard, each or the art, with its
//! options checked.

use serde_json::{Value, json};
use vectorcraft_doc::NodeKind;

use super::*;

fn b64(bytes: &[u8]) -> String {
    vectorcraft_format::base64_encode(bytes)
}

/// [`hpgl::check`] of a document whose links are looked for by their paths alone.
fn check(doc: &vectorcraft_doc::Document, p: &Value) -> std::result::Result<(), String> {
    hpgl::check(doc, p, Default::default())
}

/// [`hpgl::automatic_pens`] of a document whose links are looked for by their paths alone.
fn automatic_pens(doc: &vectorcraft_doc::Document, p: &Value) -> std::result::Result<Vec<String>, String> {
    hpgl::automatic_pens(doc, p, Default::default())
}

/// Puts the top-left corner of the first artboard at (`x`, `y`), also outside the drawing area, where
/// `artboard.setProps` does not move it.
fn move_first_artboard(s: &mut Session, x: f64, y: f64) {
    let board = &mut std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).artboards[0];
    board.rect = board.rect.with_origin((x, y));
}

/// An inch-wide red square and a black diagonal, with the thinnest pen.
const PLOT: &[u8] = b"IN;SP2;PW0;PA0,0;PD1016,0,1016,1016,0,1016,0,0;PU;SP1;PD1016,1016;PU;";

#[test]
fn document_open_reads_a_plot_file() {
    let mut s = Session::new();
    let r = s.execute("document.open", &json!({"name": "part.plt", "dataBase64": b64(PLOT)})).unwrap();
    assert_eq!((r["format"].as_str(), r["title"].as_str()), (Some("hpgl"), Some("part.plt")), "{r}");
    let st = s.doc().unwrap();
    let board = st.doc.artboards[0].rect;
    assert!((board.width() - 72.25).abs() < 1e-9 && (board.height() - 72.25).abs() < 1e-9, "{board:?}");
    let mut paths = vec![];
    st.doc.walk(|n| {
        if let NodeKind::Path { .. } = n.kind {
            paths.push(n.clone());
        }
    });
    assert_eq!(paths.len(), 2);
    // Opened as artwork: Save asks for a name.
    assert!(st.path.is_none());

    // A plot file opens by its content in any of its names, and under a name no format reads.
    for name in ["drawing.prn", "PART.HPGL", "part.hgl", "part.hpg"] {
        let r = Session::new().execute("document.open", &json!({"name": name, "dataBase64": b64(PLOT)})).unwrap();
        assert_eq!(r["format"].as_str(), Some("hpgl"), "{name}: {r}");
    }
}

#[test]
fn file_place_places_a_plot_file_as_one_group() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let info = s.execute("file.place.info", &json!({"name": "part.plt", "dataBase64": b64(PLOT), "thumbnail": 16})).unwrap();
    assert_eq!(info["format"], "hpgl", "{info}");
    assert!((info["width"].as_f64().unwrap() - 72.25).abs() < 1e-9, "{info}");
    let r = s.execute("file.place", &json!({"name": "part.plt", "dataBase64": b64(PLOT)})).unwrap();
    assert_eq!((&r["format"], r["ids"].as_array().map(Vec::len)), (&json!("hpgl"), Some(1)), "{r}");
    let doc = &s.doc().unwrap().doc;
    let group = doc.node(vectorcraft_doc::NodeId(r["ids"][0].as_u64().unwrap())).unwrap();
    let NodeKind::Group { children, clip, .. } = &group.kind else { panic!("a group, got {:?}", group.kind) };
    assert_eq!((children.len(), *clip), (2, false), "the art's bounds, not clipped");
}

#[test]
fn file_place_a_plot_uses_the_destination_canvas_limit() {
    let params = json!({"name": "part.plt", "dataBase64": b64(PLOT), "at": [8_000_000, 0]});
    let mut standard = Session::new();
    standard.execute("file.new", &json!({"width": 300, "height": 200, "canvas": "standard"})).unwrap();
    assert!(standard.execute("file.place", &params).is_err());

    let mut infinite = Session::new();
    infinite.execute("file.new", &json!({"width": 300, "height": 200, "canvas": "infinite"})).unwrap();
    let placed = infinite.execute("file.place", &params).unwrap();
    let doc = &infinite.doc().unwrap().doc;
    let group = doc.node(vectorcraft_doc::NodeId(placed["ids"][0].as_u64().unwrap())).unwrap();
    let NodeKind::Group { children, .. } = &group.kind else { panic!("a group") };
    assert_eq!(children.len(), 2);
    assert!(group.visual_bounds().unwrap().x0 > vectorcraft_doc::MAX_COORD);
    assert!(infinite.execute("file.place", &json!({"name": "part.plt", "dataBase64": b64(PLOT), "at": [1_000_000_001, 0]})).is_err());
}

#[test]
fn a_plot_of_two_pages_opens_on_two_artboards_and_places_whole() {
    let two_pages = b"IN;SP1;PA0,0;PD1016,0;PU;PG;PA0,0;PD0,1016;PU;";
    let mut s = Session::new();
    s.execute("document.open", &json!({"name": "pages.plt", "dataBase64": b64(two_pages)})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.artboards.len(), 2);
    let (first, second) = (doc.artboards[0].rect, doc.artboards[1].rect);
    assert!(second.x0 > first.x1, "{first:?} {second:?}");
    // File › Place brings in both pages' art as one group.
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let r = s.execute("file.place", &json!({"name": "pages.plt", "dataBase64": b64(two_pages)})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let group = doc.node(vectorcraft_doc::NodeId(r["ids"][0].as_u64().unwrap())).unwrap();
    let NodeKind::Group { children, .. } = &group.kind else { panic!("a group, got {:?}", group.kind) };
    assert_eq!(children.len(), 2);
}

#[test]
fn file_place_places_every_page_of_a_plot_larger_than_the_canvas() {
    let place = |pages: &str, p: Value| {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
        let mut params = json!({"name": "pages.plt", "dataBase64": b64(pages.as_bytes())});
        if let (Some(o), Some(extra)) = (params.as_object_mut(), p.as_object()) {
            o.extend(extra.clone());
        }
        let r = s.execute("file.place", &params).unwrap();
        let doc = &s.doc().unwrap().doc;
        let group = doc.node(vectorcraft_doc::NodeId(r["ids"][0].as_u64().unwrap())).unwrap();
        let NodeKind::Group { children, .. } = &group.kind else { panic!("a group, got {:?}", group.kind) };
        let bounds: Vec<_> = children.iter().map(|c| c.visual_bounds().expect("bounds")).collect();
        (r, bounds)
    };
    // 27 pages about 708,661 pt square: opened, 25 fit on the canvas; placed into a rectangle,
    // which scales them, all 27 come in.
    let pages = format!("IN;SP1;{}", "PA0,0;PD10000000,10000000;PU;PG;".repeat(27));
    let (r, bounds) = place(&pages, json!({"rect": [0, 0, 1000, 1000]}));
    assert_eq!(bounds.len(), 27, "{r}");
    // Placed at their size, the pages that fit on the canvas centered on the artboard come in, with
    // a warning: eleven rows of five reach about 3.9 million pt above and below its center, and
    // the 56th page, which starts a twelfth row, is left out.
    let on_canvas = |b: &craft_geom::Rect| [b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.abs() <= vectorcraft_doc::MAX_COORD);
    let pages = format!("IN;SP1;{}", "PA0,0;PD10000000,10000000;PU;PG;".repeat(56));
    let (r, bounds) = place(&pages, json!({}));
    assert_eq!(bounds.len(), 55, "{r}");
    assert!(bounds.iter().all(on_canvas), "a page lies past the canvas");
    assert!(r["warnings"].to_string().contains("don't fit on the canvas"), "{r}");
    // Centered on a point 3 million pt down, two rows fit above the canvas's bottom edge.
    let (r, bounds) = place(&pages, json!({"at": [0, 3000000]}));
    assert_eq!(bounds.len(), 10, "{r}");
    assert!(bounds.iter().all(on_canvas), "a page lies past the canvas");
    // Each of more than 1,000 pages drawn at the same place has a place of its own.
    let pages = format!("IN;SP1;{}", "PA0,0;PD100,0;PU;PG;".repeat(1002));
    let (r, bounds) = place(&pages, json!({"rect": [0, 0, 1000, 1000]}));
    assert_eq!(bounds.len(), 1002, "{r}");
    assert!(!bounds[999].overlaps(bounds[1000]) && !bounds[1000].overlaps(bounds[1001]), "{:?}", &bounds[999..]);
}

#[test]
fn file_place_keeps_the_pages_of_a_plot_that_fit_where_replace_or_a_moved_artboard_puts_it() {
    // 56 pages about 708,661 pt square, in rows of five: centered 3 million pt down, two rows fit.
    let pages = format!("IN;SP1;{}", "PA0,0;PD10000000,10000000;PU;PG;".repeat(56));
    let params = json!({"name": "pages.plt", "dataBase64": b64(pages.as_bytes())});
    let on_canvas = |b: &craft_geom::Rect| [b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.abs() <= vectorcraft_doc::MAX_COORD);
    let placed = |s: &Session, r: &Value| {
        let group = s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(r["ids"][0].as_u64().unwrap())).unwrap().clone();
        let NodeKind::Group { children, .. } = &group.kind else { panic!("a group, got {:?}", group.kind) };
        children.iter().map(|c| c.visual_bounds().expect("bounds")).collect::<Vec<_>>()
    };
    // Replace centers the plot on the object it replaces, 3 million pt down.
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let old = s.execute("shape.rectangle", &json!({"x": -5, "y": 2999995, "width": 10, "height": 10})).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [old]})).unwrap();
    let mut replace = params.clone();
    replace["replace"] = json!(true);
    let r = s.execute("file.place", &replace).unwrap();
    let bounds = placed(&s, &r);
    assert_eq!(bounds.len(), 10, "{r}");
    assert!(bounds.iter().all(on_canvas), "a page lies past the canvas");
    // The first artboard moves 3 million pt down while the file is read: the plot is centered on it
    // where it is now.
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let read = s.prepare_place(&params).unwrap().read().unwrap();
    move_first_artboard(&mut s, -150.0, 2_999_900.0);
    let r = s.place_read(read).unwrap();
    let bounds = placed(&s, &r);
    assert_eq!(bounds.len(), 10, "{r}");
    assert!(bounds.iter().all(on_canvas), "a page lies past the canvas");
    // A page that ends a quarter point inside the canvas's edge is kept.
    let line = json!({"name": "line.plt", "dataBase64": b64(b"IN;SP1;PA0,0;PD1000,0;PU;")});
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let r = s.execute("file.place", &line).unwrap();
    let width = placed(&s, &r)[0].width();
    let mut edge = line.clone();
    edge["at"] = json!([vectorcraft_doc::MAX_COORD - width / 2.0 - 0.25, 0]);
    let r = s.execute("file.place", &edge).unwrap();
    assert_eq!(placed(&s, &r).len(), 1, "{r}");

    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    move_first_artboard(&mut s, 3_899_850.0, -100.0);
    let old = s.execute("shape.rectangle", &json!({"x": -5, "y": -5, "width": 10, "height": 10})).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [old]})).unwrap();
    let replace = json!({"name": "page.plt", "dataBase64": b64(b"IN;SP1;PA0,0;PD10000000,10000000;PU;"), "replace": true});
    let r = s.execute("file.place", &replace).unwrap();
    let bounds = placed(&s, &r);
    assert_eq!(bounds.len(), 1, "{r}");
    assert!(on_canvas(&bounds[0]), "a page lies past the canvas");
}

/// A plot whose file is gone when a moved artboard has it read again is placed there as it was first read,
/// and the reply says so. When the file is there, no note is given.
#[test]
fn file_place_keeps_a_plot_whose_file_is_gone_when_the_artboard_moved() {
    for gone in [false, true] {
        let dir = vectorcraft_testkit::TempDir::new("hpgl-read-again");
        let path = dir.join("part.plt");
        std::fs::write(&path, PLOT).unwrap();
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
        let read = s.prepare_place(&json!({"path": path.to_str().unwrap()})).unwrap().read().unwrap();
        s.execute("artboard.setProps", &json!({"index": 0, "x": 1000, "y": 500})).unwrap();
        if gone {
            std::fs::remove_file(&path).unwrap();
        }
        let r = s.place_read(read).unwrap();
        let id = vectorcraft_doc::NodeId(r["ids"][0].as_u64().unwrap());
        let center = s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap().center();
        assert!((center.x - 1150.0).abs() < 0.5 && (center.y - 600.0).abs() < 0.5, "gone: {gone}: {center:?}");
        let notes = r["warnings"].as_array().map_or(0, |w| w.iter().filter(|w| *w == vectorcraft_engine::cmd::place::KEPT_FILES).count());
        assert_eq!(notes, usize::from(gone), "{r}");
    }
}

/// A plot that falls off the canvas at the moved artboard is refused, whether it comes from the
/// changed file or from the first read of a file that is now gone.
#[test]
fn file_place_refuses_a_plot_that_does_not_fit_where_the_artboard_moved() {
    // The page is about 708,661 pt square and extends past the canvas at the moved artboard.
    let large: &[u8] = b"IN;SP1;PA0,0;PD10000000,10000000;PU;";
    for gone in [false, true] {
        let dir = vectorcraft_testkit::TempDir::new("hpgl-too-large");
        let path = dir.join("part.plt");
        std::fs::write(&path, if gone { large } else { PLOT }).unwrap();
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
        let read = s.prepare_place(&json!({"path": path.to_str().unwrap()})).unwrap().read().unwrap();
        if gone {
            std::fs::remove_file(&path).unwrap();
        } else {
            std::fs::write(&path, large).unwrap();
        }
        move_first_artboard(&mut s, 3_899_850.0, -100.0);
        let e = s.place_read(read).expect_err("refused");
        assert!(e.to_string().contains("no art to place"), "gone: {gone}: {e}");
        let placed: usize = s.doc().unwrap().doc.layers.iter().filter_map(|l| l.children()).map(Vec::len).sum();
        assert_eq!(placed, 0, "gone: {gone}: {e}");
    }
}

#[test]
fn files_that_are_not_hpgl_are_refused() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 50})).unwrap();
    let before = s.doc().unwrap().doc.artboards[0].rect.size();
    let script = b"set terminal png\nplot sin(x)\n";
    let e = s.execute("document.open", &json!({"name": "graph.plt", "dataBase64": b64(script)})).expect_err("refused");
    assert!(e.to_string().contains("not an HP-GL file"), "{e}");
    assert_eq!(s.doc().unwrap().doc.artboards[0].rect.size(), before);
    assert!(s.execute("file.place", &json!({"name": "graph.plt", "dataBase64": b64(script)})).is_err());
    // Text that isn't a plot opens by its name, not as HP-GL.
    assert!(detect("notes.txt", b"IN THE BEGINNING").is_none_or(|f| f.id != "hpgl"));
    // Only a plot file's own names, and names no other format reads, are read by their content:
    // text, other formats' files and the formats named as unsupported (a DWG drawing starts with
    // `AC` and digits) aren't, even when they start like a plot.
    for name in ["notes.txt", "notes.svg", "picture.tga", "drawing.dxf", "site.dwg", "old.pct"] {
        for bytes in [&b"IN"[..], b"in 5;", b"AC1032\0\0", PLOT] {
            assert!(detect(name, bytes).is_none_or(|f| f.id != "hpgl"), "{name}: {:?}", String::from_utf8_lossy(bytes));
        }
    }
    let text = s.execute("file.place", &json!({"name": "notes.txt", "dataBase64": b64(b"IN 5; PA 10;")})).unwrap();
    assert_eq!(text["format"], "txt", "{text}");
}

/// A plot file copied in a file manager pastes as its paths, also one named as a plot file that
/// starts with an instruction plot files seldom start with; a file of that name holding something
/// else does not paste as a plot, and data that isn't one is refused.
#[test]
fn a_copied_plot_file_pastes_as_its_paths() {
    use crate::cmd::clipboard::{BITMAP, HPGL, PASTE_ORDER, TEXT, file_flavour};
    let script = b"set terminal png\nplot sin(x)\n";
    assert_eq!(file_flavour("part.plt", PLOT, &PASTE_ORDER), Some(HPGL));
    assert_eq!(file_flavour("part.plt", b"SI0.2,0.3;SP1;PA0,0;PD1016,0;", &PASTE_ORDER), Some(HPGL));
    assert_eq!(file_flavour("graph.plt", script, &PASTE_ORDER), None);
    assert_eq!(file_flavour("part.plt", PLOT, &[TEXT, BITMAP]), None);
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    s.execute("clipboard.importCad", &json!({"dataBase64": b64(PLOT), "format": "hpgl"})).unwrap();
    s.execute("edit.paste", &json!({"center": [150, 100]})).unwrap();
    let mut paths = vec![];
    s.doc().unwrap().doc.walk(|n| {
        if let NodeKind::Path { .. } = n.kind {
            assert!(n.appearance.has_drawn_stroke(), "the pen draws each path: {:?}", n.geometric_bounds());
            paths.extend(n.geometric_bounds());
        }
    });
    assert_eq!(paths.len(), 2, "{paths:?}");
    assert!(paths.iter().all(|b| (b.width() - 72.0).abs() < 0.5), "an inch wide: {paths:?}");
    for (data, format) in [(&script[..], "hpgl"), (PLOT, "dwg")] {
        assert!(s.execute("clipboard.importCad", &json!({"dataBase64": b64(data), "format": format})).is_err(), "{format}");
    }
}

/// A plot file named as one opens when its first instruction is one a plot file seldom starts with;
/// under another name it isn't taken for HP-GL.
#[test]
fn a_plot_file_by_its_name_may_start_with_any_instruction() {
    let plot = b"SI0.2,0.3;SP1;PA0,0;PD1016,0;";
    let r = Session::new().execute("document.open", &json!({"name": "part.plt", "dataBase64": b64(plot)})).unwrap();
    assert_eq!(r["format"].as_str(), Some("hpgl"), "{r}");
    assert!(detect("drawing.prn", plot).is_none_or(|f| f.id != "hpgl"));
}

#[test]
fn the_dialogs_and_the_format_list_name_hpgl() {
    let exts = ["plt", "hpgl", "hgl", "hpg"];
    for e in exts {
        assert!(OPEN_EXTS.contains(&e) && PLACE_EXTS.contains(&e) && !UNASSOCIATED_EXTS.contains(&e), "{e}");
        assert_eq!(format_for_name(&format!("a.{e}")).map(|f| f.id), Some("hpgl"), "{e}");
    }
    let filter = ("HP-GL", &exts[..]);
    assert!(open_filters().any(|f| f == filter) && place_filters().any(|f| f == filter));
    let r = Session::new().execute("document.formats", &json!({})).unwrap();
    let f = r["formats"].as_array().unwrap().iter().find(|f| f["id"] == "hpgl").unwrap().clone();
    assert_eq!((f["read"].as_bool(), f["write"].as_bool(), f["raster"].as_bool()), (Some(true), Some(true), Some(false)));
    for o in ["useArtboards", "hpglVersion", "curveTolerance", "pens", "origin", "sortPaths", "insideFirst"] {
        assert!(f["options"].get(o).is_some(), "{o}: {f}");
    }
    assert_eq!(writable_format(None, Some("x/part.plt")).unwrap().id, "hpgl");
    assert_eq!(writable_format(None, Some("x/part.hpgl")).unwrap().id, "hpgl");
}

fn bytes(v: &Value) -> Vec<u8> {
    vectorcraft_format::base64_decode(v["dataBase64"].as_str().expect("dataBase64")).unwrap()
}

/// Two 100 pt artboards side by side, a 30 pt square on each, the second one red.
fn two_boards() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100, "artboards": 2})).unwrap();
    let second = s.doc().unwrap().doc.artboards[1].rect.x0;
    s.execute("paint.setFill", &json!({"none": true})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 30, "height": 30})).unwrap();
    let red = s.execute("shape.rectangle", &json!({"x": second + 10.0, "y": 10, "width": 30, "height": 30})).unwrap()["id"].clone();
    s.execute("paint.setStroke", &json!({"ids": [red], "color": "#ff0000"})).unwrap();
    s
}

#[test]
fn export_writes_a_plot_of_one_artboard_or_each() {
    let mut s = two_boards();
    let r = s.execute("document.export", &json!({"format": "hpgl"})).unwrap();
    assert_eq!(r["format"], "hpgl");
    // The first artboard's square, 1016 units to the inch from its bottom-left corner.
    assert_eq!(String::from_utf8(bytes(&r)).unwrap(), "IN;PU;SP1;PU141,1270;PD564,1270,564,847,141,847,141,1270;PU;SP0;");
    let second = String::from_utf8(bytes(&s.execute("document.export", &json!({"format": "hpgl", "artboard": 1})).unwrap())).unwrap();
    assert_eq!(second, "IN;PU;SP1;PU141,1270;PD564,1270,564,847,141,847,141,1270;PU;SP0;", "its own square, its own pen 1");
    assert_eq!(bytes(&s.execute("document.serialize", &json!({"format": "hpgl"})).unwrap()), bytes(&r));
    let r = s.execute("document.export", &json!({"format": "hpgl", "useArtboards": true})).unwrap();
    let files = r["files"].as_array().unwrap();
    assert_eq!(files.len(), 2);
    assert!(files[1]["name"].as_str().unwrap().ends_with("-Artboard-2.plt"), "{files:?}");
    // One pen numbering for every file: the red square is pen 2 in the second.
    assert_eq!(String::from_utf8(bytes(&files[1])).unwrap(), "IN;PU;SP2;PU141,1270;PD564,1270,564,847,141,847,141,1270;PU;SP0;");
    // The bounds of the art: both squares, the second pen red, read back as two paths.
    let art = bytes(&s.execute("document.export", &json!({"format": "hpgl", "useArtboards": false, "hpglVersion": "hpgl2"})).unwrap());
    assert!(art.starts_with(b"IN;NP4;PC1,0,0,0;PC2,255,0,0;"), "{:?}", String::from_utf8_lossy(&art));
    let back = Session::new().execute("document.open", &json!({"name": "art.plt", "dataBase64": b64(&art)})).unwrap();
    assert_eq!(back["format"], "hpgl", "{back}");
    // One file holds one artboard.
    assert!(s.execute("document.export", &json!({"format": "hpgl", "artboards": [0, 1]})).is_err());
}

/// The export warns when a plot is empty or leaves art out, and says why. Art on another artboard is
/// no reason to warn about a plot that draws lines.
#[test]
fn export_warns_about_an_empty_plot_and_about_art_it_leaves_out() {
    let mut s = two_boards();
    let export = |s: &mut Session, p: Value| -> Vec<String> {
        let mut p = p;
        p["format"] = json!("hpgl");
        serde_json::from_value(s.execute("document.export", &p).unwrap()["warnings"].clone()).unwrap()
    };
    assert_eq!(export(&mut s, json!({})), Vec::<String>::new());
    assert_eq!(export(&mut s, json!({"useArtboards": true})), Vec::<String>::new());

    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100, "artboards": 2})).unwrap();
    let on = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 30, "height": 30})).unwrap()["id"].clone();
    s.execute("paint.setStroke", &json!({"ids": [on], "color": "#000000"})).unwrap();
    assert_eq!(export(&mut s, json!({"useArtboards": true})), ["the plot of artboard 2 is empty: it leaves out art off the artboard"]);
    s.execute("shape.rectangle", &json!({"x": 10, "y": 500, "width": 30, "height": 30})).unwrap();
    assert_eq!(export(&mut s, json!({})), ["the plot leaves out art off the artboard"]);
    let bare = s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 30, "height": 30})).unwrap()["id"].clone();
    s.execute("paint.setStroke", &json!({"ids": [bare], "none": true})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [bare], "none": true})).unwrap();
    s.execute("object.hide", &json!({"ids": [on]})).unwrap();
    let all = "art off the artboard, hidden or non-printing art and art with no visible fill or stroke";
    assert_eq!(export(&mut s, json!({"artboard": 0})), [format!("the plot of artboard 1 is empty: it leaves out {all}")]);

    // The number of the artboard is in the warning only when the document has more than one.
    for (artboards, empty) in [(1, "the plot is empty"), (2, "the plot of artboard 1 is empty")] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100, "artboards": artboards})).unwrap();
        assert_eq!(export(&mut s, json!({"artboard": 0})), [empty]);
        let art = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 30, "height": 30})).unwrap()["id"].clone();
        s.execute("object.hide", &json!({"ids": [art]})).unwrap();
        assert_eq!(export(&mut s, json!({"artboard": 0})), [format!("{empty}: it leaves out hidden or non-printing art")]);
    }
}

/// A plot read back opens with the same squares: as wide as the art drew them, a point at most
/// apart from the 30 pt sides plus the 0.35 mm pen.
#[test]
fn a_plot_reads_back_as_its_art() {
    let mut s = two_boards();
    let plot = bytes(&s.execute("document.export", &json!({"format": "hpgl", "useArtboards": false})).unwrap());
    let mut back = Session::new();
    back.execute("document.open", &json!({"name": "art.plt", "dataBase64": b64(&plot)})).unwrap();
    let doc = &back.doc().unwrap().doc;
    let mut paths = 0;
    doc.walk(|n| paths += usize::from(matches!(n.kind, NodeKind::Path { .. })));
    assert_eq!(paths, 2);
    let board = doc.artboards[0].rect;
    let second = s.doc().unwrap().doc.artboards[1].rect.x0;
    let pen = 0.35 * 72.0 / 25.4;
    assert!((board.width() - (second + 30.0 + pen)).abs() < 0.1, "{board:?}");
    assert!((board.height() - (30.0 + pen)).abs() < 0.1, "{board:?}");
}

/// A plot of the art's bounds is measured on the art it plots: art on a non-printing layer, on a
/// layer at 0% opacity or at 0% opacity in a group, a placed image and a path that paints nothing
/// don't move its origin, a clipping layer is measured as clipped, and a document whose only
/// visible art is such art is refused.
#[test]
fn a_plot_of_the_arts_bounds_leaves_out_the_layers_it_does_not_plot() {
    let mut s = two_boards();
    let plot = |s: &mut Session| s.execute("document.export", &json!({"format": "hpgl", "useArtboards": false})).map(|v| bytes(&v));
    let alone = plot(&mut s).unwrap();
    let printing = s.doc().unwrap().doc.layers[0].id;
    for props in [json!({"printable": false}), json!({})] {
        let layer = s.execute("layer.new", &json!({})).unwrap()["id"].clone();
        if props.as_object().unwrap().is_empty() {
            s.execute("transparency.set", &json!({"ids": [layer], "opacity": 0})).unwrap();
        } else {
            let mut p = props.clone();
            p["id"] = layer.clone();
            s.execute("layer.setProps", &p).unwrap();
        }
        s.execute("shape.rectangle", &json!({"x": -300, "y": 500, "width": 20, "height": 20})).unwrap();
        assert_eq!(plot(&mut s).unwrap(), alone, "{props}");
    }
    // An object at 0% opacity in a group, on a layer that plots.
    s.execute("layer.new", &json!({})).unwrap();
    let far = s.execute("shape.rectangle", &json!({"x": -500, "y": 700, "width": 20, "height": 20})).unwrap()["id"].clone();
    s.execute("object.group", &json!({"ids": [far]})).unwrap();
    s.execute("transparency.set", &json!({"ids": [far], "opacity": 0})).unwrap();
    assert_eq!(plot(&mut s).unwrap(), alone, "0% opacity in a group");
    // A placed image and a path whose fill and stroke paint nothing.
    let mut png = vec![];
    image::DynamicImage::new_rgb8(4, 4).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    s.execute("file.place", &json!({"name": "far.png", "dataBase64": b64(&png), "at": [-600, 800]})).unwrap();
    assert_eq!(plot(&mut s).unwrap(), alone, "a placed image");
    let bare = s.execute("shape.rectangle", &json!({"x": 500, "y": -400, "width": 20, "height": 20})).unwrap()["id"].clone();
    s.execute("paint.setStroke", &json!({"ids": [bare], "none": true})).unwrap();
    assert_eq!(plot(&mut s).unwrap(), alone, "a path that paints nothing");

    // A clipping layer's clipping path, which loses its paint, still clips the art measured: a
    // large square clipped to the first square draws nothing more.
    let clipping = s.execute("layer.new", &json!({})).unwrap()["id"].clone();
    s.execute("shape.rectangle", &json!({"x": -300, "y": -300, "width": 800, "height": 800})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 30, "height": 30})).unwrap();
    s.execute("layer.clippingMask.toggle", &json!({"id": clipping})).unwrap();
    assert_eq!(plot(&mut s).unwrap(), alone, "a clipping layer");

    s.execute("layer.setProps", &json!({"id": clipping, "visible": false})).unwrap();
    s.execute("layer.setProps", &json!({"id": printing, "visible": false})).unwrap();
    let e = plot(&mut s).unwrap_err().to_string();
    assert!(e.contains("no visible art"), "{e}");
}

/// Type of plain spaces doesn't move a plot of the art's bounds either. The line of underlined spaces is
/// plotted and measured.
#[test]
fn a_plot_of_the_arts_bounds_counts_spaces_that_draw() {
    let mut s = two_boards();
    let plot = |s: &mut Session| s.execute("document.export", &json!({"format": "hpgl", "useArtboards": false})).map(|v| bytes(&v));
    let alone = plot(&mut s).unwrap();
    let spaces = s.execute("text.create", &json!({"x": 500, "y": -400, "text": "   "})).unwrap()["id"].clone();
    assert_eq!(plot(&mut s).unwrap(), alone, "plain spaces");
    s.execute("text.setFormat", &json!({"ids": [spaces], "underline": true})).unwrap();
    assert_ne!(plot(&mut s).unwrap(), alone, "underlined spaces");
}

/// A placed image in a symbol's art doesn't move a plot of the art's bounds either, and a
/// document whose only other visible art is an instance of that symbol is refused.
#[test]
fn a_plot_of_the_arts_bounds_leaves_out_images_in_symbol_art() {
    let mut s = two_boards();
    let plot = |s: &mut Session| s.execute("document.export", &json!({"format": "hpgl", "useArtboards": false})).map(|v| bytes(&v));
    let alone = plot(&mut s).unwrap();
    let printing = s.doc().unwrap().doc.layers[0].id;
    s.execute("layer.new", &json!({})).unwrap();
    let mut png = vec![];
    image::DynamicImage::new_rgb8(4, 4).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    s.execute("file.place", &json!({"name": "far.png", "dataBase64": b64(&png), "at": [-600, 800]})).unwrap();
    s.execute("symbol.new", &json!({"name": "Far"})).unwrap();
    assert!(s.doc().unwrap().doc.symbols.iter().any(|sym| sym.name == "Far"));
    assert_eq!(plot(&mut s).unwrap(), alone, "an image in symbol art");

    s.execute("layer.setProps", &json!({"id": printing, "visible": false})).unwrap();
    let e = plot(&mut s).unwrap_err().to_string();
    assert!(e.contains("no visible art"), "{e}");

    // A symbol of a square and an image is measured by its square.
    let bounds = |s: &Session| super::export_art_bounds(&s.doc().unwrap().doc, "hpgl").unwrap();
    let square = s.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 20, "height": 20})).unwrap()["id"].clone();
    let before = bounds(&s);
    let image = s.execute("file.place", &json!({"name": "near.png", "dataBase64": b64(&png), "at": [400, 600]})).unwrap()["ids"][0].clone();
    s.execute("symbol.new", &json!({"name": "Both", "ids": [square, image]})).unwrap();
    assert_eq!(s.doc().unwrap().doc.symbols.len(), 2);
    let after = bounds(&s);
    for (a, b) in [(before.x0, after.x0), (before.y0, after.y0), (before.x1, after.x1), (before.y1, after.y1)] {
        assert!((a - b).abs() < 1e-6, "{before:?} {after:?}");
    }
}

/// In the art of a dynamic symbol a placed image and a path that paints nothing are left out as
/// well, until an instance paints the path, and a document whose only other visible art is an
/// instance of a dynamic symbol of an image is refused.
#[test]
fn a_plot_of_the_arts_bounds_leaves_out_images_in_dynamic_symbol_art() {
    let mut s = two_boards();
    let plot = |s: &mut Session| s.execute("document.export", &json!({"format": "hpgl", "useArtboards": false})).map(|v| bytes(&v));
    let bounds = |s: &Session| super::export_art_bounds(&s.doc().unwrap().doc, "hpgl").unwrap();
    let same =
        |a: craft_geom::Rect, b: craft_geom::Rect| [(a.x0, b.x0), (a.y0, b.y0), (a.x1, b.x1), (a.y1, b.y1)].iter().all(|(a, b)| (a - b).abs() < 1e-6);
    let printing = s.doc().unwrap().doc.layers[0].id;
    s.execute("layer.new", &json!({})).unwrap();
    let mut png = vec![];
    image::DynamicImage::new_rgb8(4, 4).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let image = s.execute("file.place", &json!({"name": "far.png", "dataBase64": b64(&png), "at": [-600, 800]})).unwrap()["ids"][0].clone();
    let square = s.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 20, "height": 20})).unwrap()["id"].clone();
    let bare = s.execute("shape.rectangle", &json!({"x": 500, "y": -400, "width": 20, "height": 20})).unwrap()["id"].clone();
    s.execute("paint.setStroke", &json!({"ids": [bare], "none": true})).unwrap();
    let before = bounds(&s);
    let inst = s.execute("symbol.new", &json!({"name": "Mixed", "ids": [image, square, bare], "type": "dynamic"})).unwrap()["id"].clone();
    let after = bounds(&s);
    assert!(same(before, after), "{before:?} {after:?}");

    // A change of the path's blending mode leaves it painting nothing; once the instance paints the
    // path, the path is measured.
    let art = s.doc().unwrap().doc.symbols[0].art.clone();
    let x0 = |c: &std::sync::Arc<vectorcraft_doc::Node>| c.visual_bounds().map_or(f64::MIN, |b| b.x0);
    let at = (0..art.children().unwrap().len()).max_by(|a, b| x0(&art.children().unwrap()[*a]).total_cmp(&x0(&art.children().unwrap()[*b]))).unwrap();
    s.execute("symbol.instance.setAppearance", &json!({"id": inst, "path": [at], "blend": "multiply"})).unwrap();
    let blended = bounds(&s);
    assert!(same(before, blended), "{before:?} {blended:?}");
    s.execute("symbol.instance.setAppearance", &json!({"id": inst, "path": [at], "stroke": "#000000"})).unwrap();
    let painted = bounds(&s);
    assert!(painted.x1 > 500.0 && painted.y0 < -390.0, "{painted:?}");
    // A later change to the same object, as a file can hold, takes the paint off again.
    {
        let id = vectorcraft_doc::NodeId(inst.as_u64().unwrap());
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let n = d.node_mut(id).unwrap();
        let mut overrides = n.extras().symbol_overrides.clone();
        overrides.push(vectorcraft_doc::SymbolOverride { path: vec![at as u32], opacity: Some(0.0), ..Default::default() });
        n.extras_mut().symbol_overrides = overrides.clone();
        let taken_off = bounds(&s);
        assert!(same(before, taken_off), "{before:?} {taken_off:?}");
        overrides.pop();
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        d.node_mut(id).unwrap().extras_mut().symbol_overrides = overrides;
    }
    // Another instance, far above, that doesn't paint the path is measured without it, whether or
    // not the first one paints it.
    let other = s.execute("symbol.place", &json!({"name": "Mixed", "x": 0, "y": -5000})).unwrap()["id"].clone();
    let with_paint = bounds(&s);
    s.execute("symbol.instance.reset", &json!({"ids": [inst]})).unwrap();
    let without_paint = bounds(&s);
    assert!((with_paint.y0 - without_paint.y0).abs() < 1e-6, "{with_paint:?} {without_paint:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    let undone = bounds(&s);
    assert!(same(undone, with_paint), "{undone:?} {with_paint:?}");
    s.execute("select.set", &json!({"ids": [other]})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();

    s.execute("select.set", &json!({"ids": [inst]})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    s.execute("layer.setProps", &json!({"id": printing, "visible": false})).unwrap();
    let image = s.execute("file.place", &json!({"name": "far.png", "dataBase64": b64(&png), "at": [-600, 800]})).unwrap()["ids"][0].clone();
    s.execute("symbol.new", &json!({"name": "Image", "ids": [image], "type": "dynamic"})).unwrap();
    let e = plot(&mut s).unwrap_err().to_string();
    assert!(e.contains("no visible art"), "{e}");

    // An instance that brings a group at 0% opacity back to full opacity still draws nothing when
    // the group holds only an image.
    let image = s.execute("file.place", &json!({"name": "far.png", "dataBase64": b64(&png), "at": [-600, 800]})).unwrap()["ids"][0].clone();
    let group = s.execute("object.group", &json!({"ids": [image]})).unwrap()["id"].clone();
    s.execute("transparency.set", &json!({"ids": [group], "opacity": 0})).unwrap();
    let inst = s.execute("symbol.new", &json!({"name": "Clear", "ids": [group], "type": "dynamic"})).unwrap()["id"].clone();
    let id = vectorcraft_doc::NodeId(inst.as_u64().unwrap());
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    d.node_mut(id).unwrap().extras_mut().symbol_overrides =
        [vec![], vec![0]].into_iter().map(|path| vectorcraft_doc::SymbolOverride { path, opacity: Some(1.0), ..Default::default() }).collect();
    let e = plot(&mut s).unwrap_err().to_string();
    assert!(e.contains("no visible art"), "{e}");
}

/// A rectangle filled black, or one that paints nothing.
fn plot_rect(d: &mut vectorcraft_doc::Document, r: craft_geom::Rect, painted: bool) -> std::sync::Arc<vectorcraft_doc::Node> {
    use vectorcraft_color::{Color, Paint};
    let fill = if painted { Paint::solid(Color::BLACK) } else { Paint::None };
    let appearance = vectorcraft_doc::Appearance::basic(fill, Paint::None, 0.0);
    std::sync::Arc::new(vectorcraft_doc::Node::path(d.alloc_id(), craft_geom::shapes::rectangle(r), appearance))
}

/// A placed image 20 points wide and 10 high with its corner at (`x`, `y`).
fn plot_image(d: &mut vectorcraft_doc::Document, x: f64, y: f64) -> std::sync::Arc<vectorcraft_doc::Node> {
    use craft_geom::Affine;
    let image = vectorcraft_doc::ImageObject {
        key: "raster-1".into(),
        width: 4,
        height: 2,
        xf: Affine::translate((x, y)) * Affine::scale(5.0),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    std::sync::Arc::new(vectorcraft_doc::Node::new(d.alloc_id(), NodeKind::Image(Box::new(image))))
}

/// An instance of symbol `symbol` placed by `xf`.
fn plot_instance(d: &mut vectorcraft_doc::Document, symbol: &str, xf: craft_geom::Affine) -> vectorcraft_doc::Node {
    vectorcraft_doc::Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf })
}

/// Symbol `name` holding `art` in a group.
fn plot_symbol(d: &mut vectorcraft_doc::Document, name: &str, art: Vec<std::sync::Arc<vectorcraft_doc::Node>>, dynamic: bool) {
    let group = vectorcraft_doc::Node::group(d.alloc_id(), art);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic, name: name.into(), art: std::sync::Arc::new(group) });
}

/// Puts `n` on the first layer of `d`.
fn plot_on_layer(d: &mut vectorcraft_doc::Document, n: vectorcraft_doc::Node) {
    std::sync::Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().push(std::sync::Arc::new(n));
}

/// A painted plug-in effect on a clear gradient fill or stroke supplies plottable art.
#[test]
fn a_plot_of_the_arts_bounds_keeps_painted_effects_on_clear_gradients() {
    use craft_geom::{Affine, Rect, shapes};
    use vectorcraft_cad::hpgl::{HpglOptions, export};
    use vectorcraft_color::{Color, GradientPaint, Paint};
    use vectorcraft_doc::{Appearance, Document, Effect, Node};

    let rect = Rect::new(300.0, 300.0, 320.0, 320.0);
    let path = shapes::rectangle(rect);
    let red = Paint::solid(Color::rgb8(255, 0, 0));

    let mut clear = GradientPaint::new(Default::default());
    clear.gradient.stops.iter_mut().for_each(|s| s.opacity = 0.0);
    let clear = Paint::Gradient(Box::new(clear));
    for fill in [true, false] {
        let id = if fill { "test.engine.hpgl.clear.gradient.fill" } else { "test.engine.hpgl.clear.gradient.stroke" };
        let manifest = format!(r#"{{"id":"{id}","name":"Painted plot","version":"1","kind":"effect","api":2,"paintOutput":true,"params":{{}}}}"#);
        let output = if fill {
            json!({"objects": [{"path": path, "fills": [red]}]})
        } else {
            json!({"objects": [{"path": path, "strokes": [{"paint": red, "width": 1}]}]})
        };
        let module = wat::parse_str(vectorcraft_plugins::wat::returning(&manifest, &output.to_string())).unwrap();
        vectorcraft_plugins::registry::install_bytes(&module).unwrap();

        let mut d = Document::new(400.0, 400.0);
        let mut appearance =
            if fill { Appearance::basic(clear.clone(), Paint::None, 1.0) } else { Appearance::basic(Paint::None, clear.clone(), 1.0) };
        let item = appearance.items.iter_mut().find(|i| i.is_fill() == fill).unwrap();
        item.effects_mut().push(Effect { id: format!("plugin.{id}"), params: json!({}), visible: true });
        let n = Node::path(d.alloc_id(), path.clone(), appearance.clone());
        plot_on_layer(&mut d, n);

        let check = |d: &Document| {
            let bounds = super::export_art_bounds(d, "hpgl").expect("the painted effect is plotted");
            assert!(bounds.x0 <= rect.x0 && bounds.y0 <= rect.y0 && bounds.x1 >= rect.x1 && bounds.y1 >= rect.y1, "{bounds:?}");
            let plot = export(d, &HpglOptions { region: bounds, ..Default::default() }).unwrap();
            assert_eq!(plot.pens, vec![[255, 0, 0]]);
            assert!(String::from_utf8(plot.bytes).unwrap().contains("PD"));
        };
        check(&d);

        if fill {
            for in_symbol in [false, true] {
                let mut d = Document::new(400.0, 400.0);
                let member = plot_rect(&mut d, Rect::new(10.0, 10.0, 30.0, 30.0), false);
                let mut group = Node::group(d.alloc_id(), vec![member]);
                group.appearance = appearance.clone().into();
                let n = if in_symbol {
                    plot_symbol(&mut d, "Painted", vec![std::sync::Arc::new(group)], false);
                    plot_instance(&mut d, "Painted", Affine::IDENTITY)
                } else {
                    group
                };
                plot_on_layer(&mut d, n);
                check(&d);
            }
        }
        vectorcraft_plugins::registry::remove(id);
    }
}

/// A visible stroke of a group paints paths that have no visible paint, including in nested
/// groups. Rows without paint leave those paths out of the bounds, as does a clear gradient unless
/// the stroke's brush supplies its own art.
/// Placed images stay out of the bounds even with a visible stroke on the group.
#[test]
fn a_plot_of_the_arts_bounds_keeps_what_a_group_strokes() {
    use craft_geom::{Rect, shapes};
    use std::sync::Arc;
    use vectorcraft_color::{Color, GradientPaint, Paint};
    use vectorcraft_doc::{Appearance, Document, Node};

    let mut clear = GradientPaint::new(Default::default());
    clear.gradient.stops.iter_mut().for_each(|s| s.opacity = 0.0);
    for fill in [Paint::None, Paint::Gradient(Box::new(clear.clone()))] {
        for nested in [false, true] {
            let mut d = Document::new(400.0, 400.0);
            let square = plot_rect(&mut d, Rect::new(10.0, 10.0, 30.0, 30.0), true);
            Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().push(square);
            let far = Rect::new(300.0, 300.0, 320.0, 320.0);
            let path = Arc::new(Node::path(d.alloc_id(), shapes::rectangle(far), Appearance::basic(fill.clone(), Paint::None, 0.0)));
            let members = vec![path, plot_image(&mut d, 600.0, 600.0)];
            let members = if nested { vec![Arc::new(Node::group(d.alloc_id(), members))] } else { members };
            let group = Node::group(d.alloc_id(), members);
            let id = group.id;
            plot_on_layer(&mut d, group);
            let b = super::export_art_bounds(&d, "hpgl").unwrap();
            assert!(b.x1 < far.x0 && b.y1 < far.y0, "{b:?}");

            for (stroke, brush, painted) in [
                (Paint::None, None, false),
                (Paint::Gradient(Box::new(clear.clone())), None, false),
                (Paint::Gradient(Box::new(clear.clone())), Some("3 pt. Round"), false),
                (Paint::Gradient(Box::new(clear.clone())), Some("Leaves"), true),
                (Paint::solid(Color::BLACK), None, true),
            ] {
                let mut appearance = Appearance::basic(Paint::None, stroke, 2.0);
                appearance.stroke_mut().unwrap().brush = brush.map(str::to_owned);
                d.node_mut(id).unwrap().appearance = appearance.into();
                let b = super::export_art_bounds(&d, "hpgl").unwrap();
                if painted {
                    assert!(b.x1 >= far.x1 && b.y1 >= far.y1, "{brush:?}: {b:?}");
                    assert!(b.x1 < 600.0 && b.y1 < 600.0, "{brush:?}: {b:?}");
                } else {
                    assert!(b.x1 < far.x0 && b.y1 < far.y0, "{brush:?}: {b:?}");
                }
            }
        }
    }
}

/// An instance of a symbol whose art's root is hidden is measured as it is plotted, static or
/// dynamic, without the art the plot leaves out, and in the art of another symbol too.
#[test]
fn a_plot_of_the_arts_bounds_measures_symbol_art_whose_root_is_hidden() {
    use craft_geom::{Affine, Rect};
    for dynamic in [false, true] {
        for nested in [false, true] {
            let mut d = vectorcraft_doc::Document::new(400.0, 400.0);
            let bare = plot_rect(&mut d, Rect::new(0.0, -500.0, 10.0, -480.0), false);
            let square = plot_rect(&mut d, Rect::new(40.0, 40.0, 60.0, 60.0), true);
            plot_symbol(&mut d, "Dot", vec![bare, square], dynamic);
            std::sync::Arc::make_mut(&mut d.symbols[0].art).visible = false;
            let mut inst = plot_instance(&mut d, "Dot", Affine::translate((100.0, 0.0)));
            if nested {
                plot_symbol(&mut d, "Holder", vec![std::sync::Arc::new(inst)], dynamic);
                inst = plot_instance(&mut d, "Holder", Affine::IDENTITY);
            }
            plot_on_layer(&mut d, inst);
            let b = super::export_art_bounds(&d, "hpgl").expect("the instance is plotted");
            let exact = [(b.x0, 140.0), (b.y0, 40.0), (b.x1, 160.0), (b.y1, 60.0)].iter().all(|(a, e)| (a - e).abs() < 1e-6);
            assert!(exact, "dynamic: {dynamic}, nested: {nested}, {b:?}");
        }
    }
}

/// A Repeater color makes a clear gradient in symbol art plottable.
#[test]
fn a_plot_of_the_arts_bounds_keeps_symbol_art_painted_by_a_repeater_color() {
    use craft_geom::{Affine, Rect, shapes};
    use std::sync::Arc;
    use vectorcraft_color::{Color, GradientPaint, Paint};
    use vectorcraft_doc::{Appearance, Document, Node};

    let mut d = Document::new(400.0, 400.0);
    let r = Rect::new(10.0, 10.0, 30.0, 30.0);
    let mut clear = GradientPaint::new(Default::default());
    clear.gradient.stops.iter_mut().for_each(|s| s.opacity = 0.0);
    let square = Arc::new(Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::Gradient(Box::new(clear)), Paint::None, 0.0)));
    plot_symbol(&mut d, "Clear", vec![square], false);
    let instance = plot_instance(&mut d, "Clear", Affine::IDENTITY);
    let id = instance.id;
    plot_on_layer(&mut d, instance);
    assert!(super::export_art_bounds(&d, "hpgl").is_none());

    d.node_mut(id).unwrap().extras_mut().repeater_color = Some(Box::new(Paint::solid(Color::BLACK)));
    assert_eq!(super::export_art_bounds(&d, "hpgl"), Some(r));
}

/// A live Repeater's sampled colors make clear gradients in its symbol copies plottable.
#[test]
fn a_plot_of_the_arts_bounds_keeps_symbol_art_painted_by_a_live_repeater() {
    use craft_geom::{Affine, Rect, shapes};
    use std::sync::Arc;
    use vectorcraft_color::{GradientPaint, Paint};
    use vectorcraft_doc::repeater::{BackdropMode, BackdropSample};
    use vectorcraft_doc::{Appearance, Document, Node, RepeatKind, RepeatSpec};

    let mut d = Document::new(400.0, 400.0);
    let mut clear = GradientPaint::new(Default::default());
    clear.gradient.stops.iter_mut().for_each(|s| s.opacity = 0.0);
    let square = Arc::new(Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(40.0, 0.0, 50.0, 10.0)),
        Appearance::basic(Paint::Gradient(Box::new(clear)), Paint::None, 0.0),
    ));
    let painted = plot_rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), true);
    plot_symbol(&mut d, "Mixed", vec![painted, square], false);
    let instance = Arc::new(plot_instance(&mut d, "Mixed", Affine::IDENTITY));
    let boundary = plot_rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), true);
    let mut spec = RepeatSpec::repeater(vec![instance], boundary);
    let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
    grid.extent_w = 20.0;
    grid.extent_h = 20.0;
    grid.space_x = 0.0;
    grid.space_y = 0.0;
    grid.clipped = false;
    grid.fixed_tile_count = true;
    grid.backdrop.sample = Some(Arc::new(BackdropSample::new(1, 1, Affine::scale(20.0), vec![[0; 3]]).unwrap()));
    grid.backdrop.colorizer = BackdropMode::BackdropContent;
    let id = d.alloc_id();
    plot_on_layer(&mut d, Node::new(id, NodeKind::Repeat(spec)));
    // The layout fits the instance's 20-point placeholder square in one cell at (10, 10).
    // Its 50-by-10 symbol art is translated by (10, 10) at a fit scale of 1.
    assert_eq!(super::export_art_bounds(&d, "hpgl"), Some(Rect::new(10.0, 10.0, 60.0, 20.0)));
}

/// A rectangle filled with a gradient whose every stop is at 0% opacity.
fn plot_clear_rect(d: &mut vectorcraft_doc::Document, r: craft_geom::Rect) -> std::sync::Arc<vectorcraft_doc::Node> {
    use vectorcraft_color::{GradientPaint, Paint};
    let mut clear = GradientPaint::new(Default::default());
    clear.gradient.stops.iter_mut().for_each(|s| s.opacity = 0.0);
    let appearance = vectorcraft_doc::Appearance::basic(Paint::Gradient(Box::new(clear)), Paint::None, 0.0);
    std::sync::Arc::new(vectorcraft_doc::Node::path(d.alloc_id(), craft_geom::shapes::rectangle(r), appearance))
}

/// A repeat of any kind whose source a plot draws nothing of stays out of the bounds, on a layer and
/// in the art of a static and of a dynamic symbol, and is measured once its source paints. A
/// document of only such a repeat has no art to plot.
#[test]
fn a_plot_of_the_arts_bounds_leaves_out_repeats_of_art_it_does_not_plot() {
    use craft_geom::{Affine, Rect};
    use std::sync::Arc;
    use vectorcraft_doc::{Document, Node, RepeatSpec};

    let far = Rect::new(300.0, 300.0, 320.0, 320.0);
    let near = Rect::new(10.0, 10.0, 30.0, 30.0);
    let source = |d: &mut Document, art: &str| match art {
        "image" => plot_image(d, 300.0, 300.0),
        "unpainted" => plot_rect(d, far, false),
        "clear" => plot_clear_rect(d, far),
        "group" => {
            let members = vec![plot_image(d, 300.0, 300.0), plot_clear_rect(d, far)];
            Arc::new(Node::group(d.alloc_id(), members))
        }
        "repeat" => {
            let spec = RepeatSpec::grid(vec![plot_clear_rect(d, far)], 5.0, 5.0);
            Arc::new(Node::new(d.alloc_id(), NodeKind::Repeat(spec)))
        }
        "instance" => {
            let image = plot_image(d, 300.0, 300.0);
            plot_symbol(d, "Image", vec![image], false);
            Arc::new(plot_instance(d, "Image", Affine::IDENTITY))
        }
        _ => plot_rect(d, far, true),
    };
    let repeat = |d: &mut Document, kind: &str, art: &str| {
        let source = vec![source(d, art)];
        let spec = match kind {
            "radial" => RepeatSpec::radial(source, 6, None),
            "grid" => RepeatSpec::grid(source, 10.0, 10.0),
            "mirror" => RepeatSpec::mirror(source, 90.0, 10.0),
            _ => {
                let boundary = plot_rect(d, Rect::new(300.0, 300.0, 400.0, 400.0), true);
                RepeatSpec::repeater(source, boundary)
            }
        };
        Node::new(d.alloc_id(), NodeKind::Repeat(spec))
    };
    for kind in ["radial", "grid", "mirror", "repeater"] {
        for art in ["image", "unpainted", "clear", "group", "repeat", "instance", "painted"] {
            let painted = art == "painted";
            let mut d = Document::new(400.0, 400.0);
            let alone = repeat(&mut d, kind, art);
            plot_on_layer(&mut d, alone);
            assert_eq!(super::export_art_bounds(&d, "hpgl").is_some(), painted, "{kind} of {art} alone");
            for place in ["layer", "static symbol", "dynamic symbol"] {
                let mut d = Document::new(400.0, 400.0);
                let square = plot_rect(&mut d, near, true);
                let n = Arc::new(repeat(&mut d, kind, art));
                let holder = if place == "layer" {
                    Node::group(d.alloc_id(), vec![square, n])
                } else {
                    plot_symbol(&mut d, "Holder", vec![square, n], place == "dynamic symbol");
                    plot_instance(&mut d, "Holder", Affine::IDENTITY)
                };
                plot_on_layer(&mut d, holder);
                let b = super::export_art_bounds(&d, "hpgl").expect("the square is plotted");
                if painted {
                    assert!(b.x1 > 300.0 && b.y1 > 300.0, "{kind} of {art} in a {place}: {b:?}");
                } else {
                    let exact = [(b.x0, near.x0), (b.y0, near.y0), (b.x1, near.x1), (b.y1, near.y1)].iter().all(|(a, e)| (a - e).abs() < 1e-6);
                    assert!(exact, "{kind} of {art} in a {place}: {b:?}");
                }
            }
        }
    }
}

/// Clip groups, clipping layers, blends, envelopes and intertwined objects of art that a plot draws
/// nothing of stay out of the bounds, on a layer and in symbols. A document of one alone has none.
/// Those that hold painted art are measured.
#[test]
fn a_plot_of_the_arts_bounds_leaves_out_clipped_and_live_art_it_does_not_plot() {
    use craft_geom::{Affine, Rect};
    use std::sync::Arc;
    use vectorcraft_color::Color;
    use vectorcraft_doc::{BlendSpec, Document, EnvelopeKind, LayerColor, Node};

    let far = Rect::new(300.0, 300.0, 320.0, 320.0);
    let near = Rect::new(10.0, 10.0, 30.0, 30.0);
    let art = |d: &mut Document, painted: bool| {
        if painted {
            return vec![plot_rect(d, far, true)];
        }
        vec![plot_image(d, 300.0, 300.0), plot_rect(d, far, false), plot_clear_rect(d, far)]
    };
    let clipped = |d: &mut Document, painted: bool| {
        let mut members = vec![plot_rect(d, Rect::new(290.0, 290.0, 400.0, 400.0), false)];
        members.extend(art(d, painted));
        members
    };
    let mesh = |d: &mut Document, x: f64, painted: bool| {
        let at = |u: f64, v: f64| craft_geom::Point::new(x + 20.0 * u, 300.0 + 20.0 * v);
        let opacity = if painted { 1.0 } else { 0.0 };
        let mesh = vectorcraft_doc::live::GradientMesh::from_grid(&[0.0, 1.0], &[0.0, 1.0], &at, &|_, _, _| (Color::BLACK, opacity));
        Arc::new(Node::new(d.alloc_id(), NodeKind::Mesh(mesh)))
    };
    let clipping_layer = |d: &mut Document, painted: bool| {
        let mut layer = Node::layer(d.alloc_id(), "Clipped", LayerColor::Preset(1));
        *layer.children_mut().unwrap() = clipped(d, painted);
        layer.set_clips(true);
        layer
    };
    let make = |d: &mut Document, kind: &str, painted: bool| {
        let kind = match kind {
            "clipping layer" => return clipping_layer(d, painted),
            "blend of meshes" => {
                NodeKind::Blend { children: vec![mesh(d, 300.0, painted), mesh(d, 340.0, painted)], spec: Box::new(BlendSpec::default()) }
            }
            "clip group" => NodeKind::Group { children: clipped(d, painted), clip: true },
            "blend" => {
                let far_key = Rect::new(340.0, 300.0, 360.0, 320.0);
                let keys = if painted {
                    vec![plot_rect(d, far, true), plot_rect(d, far_key, true)]
                } else {
                    vec![plot_clear_rect(d, far), plot_clear_rect(d, far_key)]
                };
                NodeKind::Blend { children: keys, spec: Box::new(BlendSpec::default()) }
            }
            "envelope" => {
                let warp = EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 };
                let options = vectorcraft_doc::live::EnvelopeOptions::NEW;
                let content = art(d, painted);
                NodeKind::Envelope { content, kind: Box::new(warp), fidelity: 100.0, editing: false, options, frame: Default::default() }
            }
            _ => NodeKind::Intertwine { children: art(d, painted) },
        };
        Node::new(d.alloc_id(), kind)
    };
    let check = |d: &Document, painted: bool, what: &str| {
        let b = super::export_art_bounds(d, "hpgl").expect("the square is plotted");
        if painted {
            assert!(b.x1 > 300.0 && b.y1 > 300.0, "{what}: {b:?}");
        } else {
            let off = [(b.x0, near.x0), (b.y0, near.y0), (b.x1, near.x1), (b.y1, near.y1)].map(|(a, e)| (a - e).abs());
            assert!(off.into_iter().fold(0.0, f64::max) < 1e-6, "{what}: {b:?}");
        }
    };
    for painted in [false, true] {
        for kind in ["clip group", "clipping layer", "blend", "blend of meshes", "envelope", "intertwined objects"] {
            let mut d = Document::new(400.0, 400.0);
            let alone = make(&mut d, kind, painted);
            plot_on_layer(&mut d, alone);
            assert_eq!(super::export_art_bounds(&d, "hpgl").is_some(), painted, "{kind} alone, painted: {painted}");
            for place in ["layer", "static symbol", "dynamic symbol"] {
                let mut d = Document::new(400.0, 400.0);
                let square = plot_rect(&mut d, near, true);
                let n = Arc::new(make(&mut d, kind, painted));
                let holder = if place == "layer" {
                    Node::group(d.alloc_id(), vec![square, n])
                } else {
                    plot_symbol(&mut d, "Holder", vec![square, n], place == "dynamic symbol");
                    plot_instance(&mut d, "Holder", Affine::IDENTITY)
                };
                plot_on_layer(&mut d, holder);
                check(&d, painted, &format!("{kind} in a {place}, painted: {painted}"));
            }
        }
        for sublayer in [false, true] {
            let what = format!("a clipping layer, painted: {painted}, sublayer: {sublayer}");
            let mut d = Document::new(400.0, 400.0);
            let layer = clipping_layer(&mut d, painted);
            if sublayer {
                plot_on_layer(&mut d, layer);
            } else {
                d.layers.push(Arc::new(layer));
            }
            assert_eq!(super::export_art_bounds(&d, "hpgl").is_some(), painted, "{what}, alone");
            let square = plot_rect(&mut d, near, true);
            Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().push(square);
            check(&d, painted, &what);
        }
    }
}

/// An instance of a dynamic symbol that gives an unpainted path in a clip group a stroke is measured with
/// the clip group. One that changes nothing is measured without it.
#[test]
fn a_plot_of_the_arts_bounds_keeps_a_clip_group_an_instance_paints_in() {
    use craft_geom::{Affine, Rect};
    use std::sync::Arc;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Document, Node, SymbolOverride};

    for painted in [true, false] {
        let mut d = Document::new(400.0, 400.0);
        let square = plot_rect(&mut d, Rect::new(10.0, 10.0, 30.0, 30.0), true);
        let clip = plot_rect(&mut d, Rect::new(290.0, 290.0, 400.0, 400.0), false);
        let path = plot_rect(&mut d, Rect::new(300.0, 300.0, 320.0, 320.0), false);
        let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![clip, path], clip: true });
        plot_symbol(&mut d, "Holder", vec![square, Arc::new(group)], true);
        let mut instance = plot_instance(&mut d, "Holder", Affine::IDENTITY);
        if painted {
            let stroke = Some(Paint::solid(Color::BLACK));
            instance.extras_mut().symbol_overrides.push(SymbolOverride { path: vec![1, 1], stroke, ..Default::default() });
        }
        plot_on_layer(&mut d, instance);
        let b = super::export_art_bounds(&d, "hpgl").expect("the square is plotted");
        assert_eq!(b.x1 > 300.0, painted, "painted: {painted}: {b:?}");
    }
}

/// The steps between two hidden keys of a blend are plotted, so a blend of painted hidden keys is
/// measured. One of hidden keys without paint is not.
#[test]
fn a_plot_of_the_arts_bounds_keeps_a_blend_whose_hidden_keys_have_paint() {
    use craft_geom::Rect;
    use std::sync::Arc;
    use vectorcraft_doc::{BlendSpacing, BlendSpec, Document, Node};

    for painted in [true, false] {
        let mut d = Document::new(400.0, 400.0);
        let keys = [300.0, 360.0].map(|x| {
            let mut key = plot_rect(&mut d, Rect::new(x, 300.0, x + 20.0, 320.0), painted);
            Arc::make_mut(&mut key).visible = false;
            key
        });
        let spec = BlendSpec { spacing: BlendSpacing::Steps(2), ..Default::default() };
        let blend = Node::new(d.alloc_id(), NodeKind::Blend { children: keys.to_vec(), spec: Box::new(spec) });
        plot_on_layer(&mut d, blend);
        assert_eq!(super::export_art_bounds(&d, "hpgl").is_some(), painted, "painted keys: {painted}");
    }
}

/// A placed file whose art a plot draws nothing of stays out of the bounds, also when a group in it has a
/// shadow. Painted art, art drawn by the file's own brush and an object with a shadow of its own count.
#[test]
fn a_plot_of_the_arts_bounds_leaves_out_a_placed_file_it_draws_nothing_of() {
    use crate::tests_links::{Folder, session, write};
    use craft_geom::Rect;
    use std::sync::Arc;
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    use vectorcraft_color::{GradientPaint, Paint};
    use vectorcraft_doc::{Appearance, Document, Effect, Node};

    let dir = Folder::new("hpgl-unpainted-placed");
    for (name, measured) in [("unpainted", false), ("painted", true), ("brushed", true), ("shadowed path", true), ("shadowed group", false)] {
        let (painted, brushed) = (name == "painted", name == "brushed");
        let src = dir.file(&format!("{name}.vectorcraft"));
        let mut file = Document::new(100.0, 50.0);
        let art = plot_rect(&mut file, Rect::new(10.0, 10.0, 90.0, 40.0), painted);
        let art = if brushed {
            let brush = Brush { name: "Trim".into(), kind: BrushKind::Scatter(Scatter::default()) };
            let mut clear = GradientPaint::new(Default::default());
            clear.gradient.stops.iter_mut().for_each(|s| s.opacity = 0.0);
            let mut look = Appearance::basic(Paint::None, Paint::Gradient(Box::new(clear)), 1.0);
            look.stroke_mut().unwrap().brush = Some(brush.name.clone());
            vectorcraft_brush::store(&mut file, &[brush]);
            let mut group = Node::group(file.alloc_id(), vec![art]);
            group.appearance = look.into();
            group
        } else if name.starts_with("shadowed") {
            let mut art = Arc::unwrap_or_clone(art);
            if name == "shadowed group" {
                art = Node::group(file.alloc_id(), vec![Arc::new(art)]);
            }
            art.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: json!({}), visible: true });
            art
        } else {
            Arc::unwrap_or_clone(art)
        };
        plot_on_layer(&mut file, art);
        write(&src, &vectorcraft_format::save_file(&file));
        let mut s = session();
        s.execute("file.place", &json!({"path": src, "at": [300, 300]})).unwrap();
        let bounds = |s: &Session| super::output_art_bounds(&s.doc().unwrap().doc, "hpgl", Default::default());
        assert_eq!(bounds(&s).is_some(), measured, "{name} alone");
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let near = Rect::new(-30.0, -30.0, -10.0, -10.0);
        let square = plot_rect(d, near, true);
        plot_on_layer(d, Arc::unwrap_or_clone(square));
        let b = bounds(&s).expect("the square is plotted");
        assert_eq!(b.x1 > near.x1 + 1.0, measured, "{name} beside a square: {b:?}");
    }
}

/// A Repeater that colors its copies makes a clear gradient in its source plottable, so it is
/// measured, and one that keeps their colors is not.
#[test]
fn a_plot_of_the_arts_bounds_keeps_a_repeater_that_colors_clear_art() {
    use craft_geom::{Affine, Rect};
    use std::sync::Arc;
    use vectorcraft_doc::repeater::{BackdropMode, BackdropSample};
    use vectorcraft_doc::{Document, Node, RepeatKind, RepeatSpec};

    for colors in [true, false] {
        let mut d = Document::new(400.0, 400.0);
        let square = plot_clear_rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0));
        let boundary = plot_rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), true);
        let mut spec = RepeatSpec::repeater(vec![square], boundary);
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        grid.backdrop.sample = Some(Arc::new(BackdropSample::new(1, 1, Affine::scale(20.0), vec![[0; 3]]).unwrap()));
        if colors {
            grid.backdrop.colorizer = BackdropMode::BackdropContent;
        }
        let id = d.alloc_id();
        plot_on_layer(&mut d, Node::new(id, NodeKind::Repeat(spec)));
        assert_eq!(super::export_art_bounds(&d, "hpgl").is_some(), colors, "colors its copies: {colors}");
    }
}

/// A Repeater of a clear gradient is measured when its boundary's effects distort its copies, when
/// it has an effect or a fill of its own, and in a group with a stroke, which draws along the
/// region the Repeater clips to. Without any of these it is not.
#[test]
fn a_plot_of_the_arts_bounds_keeps_repeaters_of_clear_art_with_effects_or_paint() {
    use craft_geom::Rect;
    use std::sync::Arc;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::repeater::BoundaryDistortion;
    use vectorcraft_doc::{Appearance, Document, Effect, Node, RepeatKind, RepeatSpec};

    let shift = || vec![Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true }];
    let black = Paint::solid(Color::BLACK);
    for (case, measured) in [("plain", false), ("distorted", true), ("own effect", true), ("own fill", true), ("stroked group", true)] {
        let mut d = Document::new(400.0, 400.0);
        let square = plot_clear_rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0));
        let boundary = plot_rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), true);
        let mut spec = RepeatSpec::repeater(vec![square], boundary);
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        if case == "distorted" {
            grid.distorted = true;
            grid.boundary_distortion = Some(Box::new(BoundaryDistortion { outline: None, effects: shift() }));
        }
        let mut n = Node::new(d.alloc_id(), NodeKind::Repeat(spec));
        match case {
            "own effect" => n.appearance.effects = shift(),
            "own fill" => n.appearance = Appearance::basic(black.clone(), Paint::None, 0.0).into(),
            "stroked group" => {
                n = Node::group(d.alloc_id(), vec![Arc::new(n)]);
                n.appearance = Appearance::basic(Paint::None, black.clone(), 2.0).into();
            }
            _ => {}
        }
        plot_on_layer(&mut d, n);
        assert_eq!(super::export_art_bounds(&d, "hpgl").is_some(), measured, "{case}");
    }
}

/// An instance's own fill stains only solid colors in its symbol's art and its stroke draws nothing,
/// so an instance of art that a plot draws nothing of stays out of the bounds with either, on a
/// layer and in the art of another symbol. An instance of painted art is measured.
#[test]
fn a_plot_of_the_arts_bounds_leaves_out_painted_instances_of_art_it_does_not_plot() {
    use craft_geom::{Affine, Rect};
    use std::sync::Arc;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Document};

    let far = Rect::new(300.0, 300.0, 320.0, 320.0);
    let near = Rect::new(10.0, 10.0, 30.0, 30.0);
    let red = Paint::solid(Color::rgb8(255, 0, 0));
    for (row, appearance) in [("fill", Appearance::basic(red.clone(), Paint::None, 0.0)), ("stroke", Appearance::basic(Paint::None, red, 2.0))] {
        for art in ["image", "unpainted", "clear", "painted"] {
            for (dynamic, nested) in [(false, false), (true, false), (false, true), (true, true)] {
                let painted = art == "painted";
                let mut d = Document::new(400.0, 400.0);
                let member = match art {
                    "image" => plot_image(&mut d, 300.0, 300.0),
                    "clear" => plot_clear_rect(&mut d, far),
                    _ => plot_rect(&mut d, far, painted),
                };
                plot_symbol(&mut d, "Far", vec![member], dynamic);
                let mut instance = plot_instance(&mut d, "Far", Affine::IDENTITY);
                instance.appearance = appearance.clone().into();
                if nested {
                    plot_symbol(&mut d, "Holder", vec![Arc::new(instance)], dynamic);
                    instance = plot_instance(&mut d, "Holder", Affine::IDENTITY);
                }
                plot_on_layer(&mut d, instance);
                let context = format!("{row}, {art}, dynamic: {dynamic}, nested: {nested}");
                assert_eq!(super::export_art_bounds(&d, "hpgl").is_some(), painted, "{context}");

                let square = plot_rect(&mut d, near, true);
                plot_on_layer(&mut d, (*square).clone());
                let b = super::export_art_bounds(&d, "hpgl").expect("the square is plotted");
                if painted {
                    assert!(b.x1 > 300.0 && b.y1 > 300.0, "{context}: {b:?}");
                } else {
                    assert_eq!(b, near, "{context}");
                }
            }
        }
    }
}

/// An instance without a name matches a Template Repeater's area by its symbol's name, so the
/// bounds are the same as with that name on the instance.
#[test]
fn a_plot_of_the_arts_bounds_keeps_unnamed_template_sources_with_symbol_overrides() {
    use craft_geom::{Affine, Rect};
    use std::sync::Arc;
    use vectorcraft_doc::repeater::RepeaterGeometry;
    use vectorcraft_doc::repeater_template::{RepeaterTemplate, TemplateArea};
    use vectorcraft_doc::{Document, Node, RepeatKind, RepeatSpec, SymbolOverride};

    let mut d = Document::new(400.0, 400.0);
    let square = plot_rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), true);
    plot_symbol(&mut d, "Tile", vec![square], true);
    let mut instance = plot_instance(&mut d, "Tile", Affine::IDENTITY);
    instance.name = Some("Tile".into());
    instance.extras_mut().symbol_overrides = vec![SymbolOverride { path: vec![0], opacity: Some(0.5), ..Default::default() }];
    let id = instance.id;
    let boundary = plot_rect(&mut d, Rect::new(0.0, 0.0, 30.0, 30.0), true);
    let mut spec = RepeatSpec::repeater(vec![Arc::new(instance)], boundary);
    let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
    grid.geometry = RepeaterGeometry::Template;
    grid.template = RepeaterTemplate::new(vec![TemplateArea { name: "Tile".into(), bounds: Rect::new(0.0, 0.0, 10.0, 10.0) }]).map(Box::new);
    let repeat = d.alloc_id();
    plot_on_layer(&mut d, Node::new(repeat, NodeKind::Repeat(spec)));
    let named = super::export_art_bounds(&d, "hpgl").unwrap();
    for name in [None, Some(String::new())] {
        d.node_mut(id).unwrap().name = name;
        assert_eq!(super::export_art_bounds(&d, "hpgl"), Some(named));
    }
}

/// An unclipped Repeater of `sources` over a boundary 200 points on a side: a Template with one area
/// named "Tile" the size of the boundary (`template`), one that draws the sources in turn (`cycle`)
/// or one with a hex grid.
fn plot_repeater(
    d: &mut vectorcraft_doc::Document,
    layout: &str,
    sources: Vec<std::sync::Arc<vectorcraft_doc::Node>>,
) -> vectorcraft_doc::RepeatSpec {
    use vectorcraft_doc::repeater::{HexGrid, HexLayout, RepeaterGeometry};
    use vectorcraft_doc::repeater_template::{RepeaterTemplate, TemplateArea};
    let area = craft_geom::Rect::new(0.0, 0.0, 200.0, 200.0);
    let boundary = plot_rect(d, area, false);
    let mut spec = vectorcraft_doc::RepeatSpec::repeater(sources, boundary);
    let vectorcraft_doc::RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
    grid.clipped = false;
    match layout {
        "template" => {
            grid.geometry = RepeaterGeometry::Template;
            grid.template = RepeaterTemplate::new(vec![TemplateArea { name: "Tile".into(), bounds: area }]).map(Box::new);
        }
        "cycle" => grid.source_selection = vectorcraft_doc::repeater_sources::SourceSelection::Cycle,
        _ => grid.hex = Some(HexGrid { layout: HexLayout::Auto, gap: 0.0 }),
    }
    spec
}

/// The box of the squares, 10 points on a side at the origin of symbol "Tile", where the instances of
/// that symbol in the copies of `spec` draw them.
fn plotted_squares(d: &vectorcraft_doc::Document, spec: &vectorcraft_doc::RepeatSpec) -> craft_geom::Rect {
    let mut squares: Option<craft_geom::Rect> = None;
    for copy in spec.expand(Some(d)) {
        copy.walk(&mut |n| {
            if let NodeKind::SymbolInstance { xf, .. } = &n.kind {
                let square = xf.transform_rect_bbox(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
                squares = Some(squares.map_or(square, |all| all.union(square)));
            }
        });
    }
    squares.expect("the Repeater draws copies")
}

/// Whether the sides of `a` and `b` are the same up to rounding.
fn same_box(a: craft_geom::Rect, b: craft_geom::Rect) -> bool {
    [(a.x0, b.x0), (a.y0, b.y0), (a.x1, b.x1), (a.y1, b.y1)].iter().all(|(a, b)| (a - b).abs() < 1e-6)
}

/// A Template Repeater, a Repeater that draws one of its sources in each cell and one with a hex grid
/// place an instance by the box of its symbol's whole art. When the art also has objects that the
/// plot leaves out, the bounds are those of the squares the plot draws at these places, on a layer and
/// in the art of a static symbol. In the art of a dynamic symbol, and of a symbol that a hex grid
/// repeats, they take in the whole copies. A Repeater whose sources plot nothing is left out.
#[test]
fn a_plot_of_the_arts_bounds_keeps_the_places_of_copies_that_a_repeater_fits_by_their_box() {
    use craft_geom::{Affine, Rect};
    use std::sync::Arc;
    use vectorcraft_doc::{Document, Node, RepeatSpec};

    let places = ["layer", "static symbol", "dynamic symbol", "hex grid"];
    for layout in ["template", "cycle", "hex"] {
        for left_out in ["image", "repeat", "instance"] {
            for (plotted, place) in [true, false].into_iter().flat_map(|p| places.map(|place| (p, place))) {
                let mut d = Document::new(400.0, 400.0);
                let far = match left_out {
                    "image" => plot_image(&mut d, 80.0, 0.0),
                    "repeat" => {
                        let spec = RepeatSpec::grid(vec![plot_image(&mut d, 80.0, 0.0)], 5.0, 5.0);
                        Arc::new(Node::new(d.alloc_id(), NodeKind::Repeat(spec)))
                    }
                    _ => {
                        let image = plot_image(&mut d, 80.0, 0.0);
                        plot_symbol(&mut d, "Image", vec![image], false);
                        let mut n = plot_instance(&mut d, "Image", Affine::IDENTITY);
                        n.appearance = plot_rect(&mut d, Rect::ZERO, true).appearance.clone();
                        Arc::new(n)
                    }
                };
                let square = plot_rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), plotted);
                plot_symbol(&mut d, "Tile", vec![square, far], false);
                let count = if layout == "cycle" { 2 } else { 1 };
                let sources = (0..count).map(|_| Arc::new(plot_instance(&mut d, "Tile", Affine::IDENTITY))).collect();
                let spec = plot_repeater(&mut d, layout, sources);
                let squares = plotted_squares(&d, &spec);
                let mut n = Node::new(d.alloc_id(), NodeKind::Repeat(spec));
                if place != "layer" {
                    plot_symbol(&mut d, "Holder", vec![Arc::new(n)], place == "dynamic symbol");
                    n = plot_instance(&mut d, "Holder", Affine::IDENTITY);
                }
                if place == "hex grid" {
                    let outer = plot_repeater(&mut d, "hex", vec![Arc::new(n)]);
                    n = Node::new(d.alloc_id(), NodeKind::Repeat(outer));
                }
                plot_on_layer(&mut d, n);
                let context = format!("{layout}, {left_out}, plotted: {plotted}, {place}");
                let page = super::export_art_bounds(&d, "hpgl");
                assert_eq!(page.is_some(), plotted, "{context}");
                if let Some(page) = page {
                    // An SVG page leaves out nothing.
                    let whole = super::export_art_bounds(&d, "svg").unwrap();
                    if matches!(place, "dynamic symbol" | "hex grid") {
                        assert!(same_box(page, whole), "{context}: {page:?}, {whole:?}");
                    } else {
                        assert!(whole.x1 > squares.x1 + 1.0, "{context}: {whole:?}, {squares:?}");
                        assert!(same_box(page, squares), "{context}: {page:?}, {squares:?}");
                    }
                    // An instance outside the Repeater is still measured by its square alone.
                    let plain = plot_instance(&mut d, "Tile", Affine::translate((1000.0, 0.0)));
                    plot_on_layer(&mut d, plain);
                    let b = super::export_art_bounds(&d, "hpgl").unwrap();
                    assert!((b.x1 - 1010.0).abs() < 1e-6, "{context}: {b:?}");
                }
            }
        }
    }
}

/// The copies that a Repeater places by the box of a dynamic symbol's whole art are measured without
/// the square that the source instance takes the fill of.
#[test]
fn a_plot_of_the_arts_bounds_leaves_out_what_a_repeated_instance_makes_clear() {
    use craft_geom::{Affine, Rect};
    use std::sync::Arc;
    use vectorcraft_doc::{Document, Node, SymbolOverride};

    for layout in ["template", "cycle", "hex"] {
        for cleared in [false, true] {
            let mut d = Document::new(400.0, 400.0);
            let near = plot_rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), true);
            let far = plot_rect(&mut d, Rect::new(90.0, 0.0, 100.0, 10.0), true);
            plot_symbol(&mut d, "Tile", vec![near, far], true);
            let mut source = plot_instance(&mut d, "Tile", Affine::IDENTITY);
            if cleared {
                source.extras_mut().symbol_overrides =
                    vec![SymbolOverride { path: vec![1], fill: Some(vectorcraft_color::Paint::None), ..Default::default() }];
            }
            let count = if layout == "cycle" { 2 } else { 1 };
            let sources = (0..count).map(|_| Arc::new(source.clone())).collect();
            let spec = plot_repeater(&mut d, layout, sources);
            let squares = plotted_squares(&d, &spec);
            let n = Node::new(d.alloc_id(), NodeKind::Repeat(spec));
            plot_on_layer(&mut d, n);
            let page = super::export_art_bounds(&d, "hpgl").unwrap();
            assert_eq!(same_box(page, squares), cleared, "{layout}, cleared: {cleared}: {page:?}, {squares:?}");
            assert_eq!(page.x1 > squares.x1 + 1.0, !cleared, "{layout}, cleared: {cleared}: {page:?}, {squares:?}");
        }
    }
}

/// A group in symbol art keeps the paths its own stroke paints when the plot measures the art.
#[test]
fn a_plot_of_the_arts_bounds_keeps_what_a_group_strokes_in_symbol_art() {
    use craft_geom::{Affine, Rect};
    use std::sync::Arc;
    use vectorcraft_color::{Color, GradientPaint, Paint};
    use vectorcraft_doc::{Appearance, Document};

    let mut d = Document::new(400.0, 400.0);
    let square = plot_rect(&mut d, Rect::new(10.0, 10.0, 30.0, 30.0), true);
    let far = Rect::new(300.0, 300.0, 320.0, 320.0);
    let path = plot_rect(&mut d, far, false);
    plot_symbol(&mut d, "Mixed", vec![square, path], false);
    let instance = plot_instance(&mut d, "Mixed", Affine::IDENTITY);
    plot_on_layer(&mut d, instance);

    let mut clear = GradientPaint::new(Default::default());
    clear.gradient.stops.iter_mut().for_each(|s| s.opacity = 0.0);
    Arc::make_mut(&mut d.symbols[0].art).appearance = Appearance::basic(Paint::None, Paint::Gradient(Box::new(clear)), 2.0).into();
    let b = super::export_art_bounds(&d, "hpgl").unwrap();
    assert!(b.x1 < far.x0 && b.y1 < far.y0, "{b:?}");

    Arc::make_mut(&mut d.symbols[0].art).appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0).into();
    let b = super::export_art_bounds(&d, "hpgl").unwrap();
    assert!(b.x1 >= far.x1 && b.y1 >= far.y1, "{b:?}");
}

/// While Document Setup leaves open paths unfilled, the fill of a group does not paint the open
/// subpaths in it, so the page of a plot does not reach for them, nor for an image that the plot
/// leaves out: in the group, in a group in it and in a symbol's art. It does with the setting off,
/// and when the group's stroke draws them.
#[test]
fn a_plot_of_the_arts_bounds_leaves_out_open_paths_a_group_does_not_fill() {
    use craft_geom::{Affine, PathData, Point, Rect, SubPath, shapes};
    use std::sync::Arc;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Document, Node};

    let black = Paint::solid(Color::BLACK);
    let fill_only = Appearance::basic(black.clone(), Paint::None, 0.0);
    let both = Appearance::basic(black.clone(), black, 1.0);
    for (mixed, nested, symbol) in [(false, false, false), (true, false, false), (false, true, false), (false, false, true), (true, true, true)] {
        let mut d = Document::new(400.0, 400.0);
        let near = plot_rect(&mut d, Rect::new(10.0, 10.0, 30.0, 30.0), true);
        let line = SubPath::polyline(&[Point::new(300.0, 300.0), Point::new(320.0, 300.0), Point::new(320.0, 320.0)], false);
        let mut path = PathData::new(vec![line]);
        if mixed {
            path.subpaths.extend(shapes::rectangle(Rect::new(40.0, 10.0, 60.0, 30.0)).subpaths);
        }
        let far = Arc::new(Node::path(d.alloc_id(), path, Appearance::basic(Paint::None, Paint::None, 0.0)));
        let image = plot_image(&mut d, 600.0, 10.0);
        let mut members = vec![near, far, image];
        if nested {
            members = vec![Arc::new(Node::group(d.alloc_id(), members))];
        }
        if symbol {
            plot_symbol(&mut d, "Art", members, false);
            let instance = plot_instance(&mut d, "Art", Affine::IDENTITY);
            plot_on_layer(&mut d, instance);
        } else {
            let group = Node::group(d.alloc_id(), members);
            plot_on_layer(&mut d, group);
        }
        for (appearance, on, reaches) in [(&fill_only, true, false), (&fill_only, false, true), (&both, true, true)] {
            if symbol {
                Arc::make_mut(&mut d.symbols[0].art).appearance = appearance.clone().into();
            } else {
                let group = Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().last_mut().unwrap();
                Arc::make_mut(group).appearance = appearance.clone().into();
            }
            d.setup.dont_fill_open_paths = on;
            let b = super::export_art_bounds(&d, "hpgl").unwrap();
            let case = format!("mixed: {mixed}, nested: {nested}, symbol: {symbol}, setting: {on}, {b:?}");
            assert_eq!(b.x1 >= 320.0 && b.y1 >= 320.0, reaches, "{case}");
            if !reaches {
                let right = if mixed { 60.0 } else { 30.0 };
                assert!((b.x1 - right).abs() < 1e-6 && (b.y1 - 30.0).abs() < 1e-6, "{case}");
            }
        }
    }
}

/// An instance of a symbol whose only art is a filled group's open path is plotted as nothing, so it
/// takes no place on the page.
#[test]
fn a_plot_of_the_arts_bounds_leaves_out_a_symbol_of_open_paths_a_group_does_not_fill() {
    use craft_geom::{Affine, PathData, Point, Rect, SubPath};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Document, Node};

    for dynamic in [false, true] {
        let mut d = Document::new(400.0, 400.0);
        let near = plot_rect(&mut d, Rect::new(10.0, 10.0, 30.0, 30.0), true);
        plot_on_layer(&mut d, std::sync::Arc::unwrap_or_clone(near));
        let line = SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(20.0, 0.0), Point::new(20.0, 20.0)], false);
        let open = Node::path(d.alloc_id(), PathData::new(vec![line]), Appearance::basic(Paint::None, Paint::None, 0.0));
        plot_symbol(&mut d, "Open", vec![std::sync::Arc::new(open)], dynamic);
        std::sync::Arc::make_mut(&mut d.symbols[0].art).appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
        let instance = plot_instance(&mut d, "Open", Affine::translate((300.0, 300.0)));
        plot_on_layer(&mut d, instance);
        for on in [false, true] {
            d.setup.dont_fill_open_paths = on;
            let b = super::export_art_bounds(&d, "hpgl").unwrap();
            assert_eq!(b.x1 > 300.0, !on, "dynamic: {dynamic}, {b:?}");
        }
    }
}

/// The page of a plot reaches the open subpaths that Document Setup leaves unfilled in a path with a
/// closed one too, which the plot draws as lines when the fill showed a color. In the art of a dynamic
/// symbol the fill that an instance gives the path decides.
#[test]
fn a_plot_of_the_arts_bounds_reaches_the_open_subpaths_of_a_filled_path() {
    use craft_geom::{Affine, PathData, Point, Rect, SubPath, shapes};
    use vectorcraft_color::{Color, GradientPaint, Paint};
    use vectorcraft_doc::{Appearance, Document, Node, SymbolOverride};

    let mut clear = GradientPaint::new(Default::default());
    clear.gradient.stops.iter_mut().for_each(|s| s.opacity = 0.0);
    let (black, clear) = (Paint::solid(Color::BLACK), Paint::Gradient(Box::new(clear)));
    // The path's own fill, the fill an instance gives it, and whether the page reaches the subpath.
    let cases = [
        (&black, None, true),
        (&clear, None, false),
        (&black, Some(&Paint::None), false),
        (&black, Some(&clear), false),
        (&Paint::None, Some(&black), true),
        (&clear, Some(&black), true),
    ];
    for (fill, given, reaches) in cases {
        let mut d = Document::new(400.0, 400.0);
        let near = plot_rect(&mut d, Rect::new(10.0, 10.0, 30.0, 30.0), true);
        plot_on_layer(&mut d, std::sync::Arc::unwrap_or_clone(near));
        let line = SubPath::polyline(&[Point::new(300.0, 300.0), Point::new(320.0, 300.0), Point::new(320.0, 320.0)], false);
        let mut path = PathData::new(vec![line]);
        path.subpaths.extend(shapes::rectangle(Rect::new(40.0, 10.0, 60.0, 30.0)).subpaths);
        let mixed = Node::path(d.alloc_id(), path, Appearance::basic(fill.clone(), Paint::None, 0.0));
        if let Some(given) = given {
            plot_symbol(&mut d, "Art", vec![std::sync::Arc::new(mixed)], true);
            let mut instance = plot_instance(&mut d, "Art", Affine::IDENTITY);
            instance.extras_mut().symbol_overrides = vec![SymbolOverride { path: vec![0], fill: Some(given.clone()), ..Default::default() }];
            plot_on_layer(&mut d, instance);
        } else {
            plot_on_layer(&mut d, mixed);
        }
        d.setup.dont_fill_open_paths = true;
        let b = super::export_art_bounds(&d, "hpgl").unwrap();
        assert_eq!(b.x1 >= 320.0 && b.y1 >= 320.0, reaches, "{fill:?}, {given:?}, {b:?}");
    }
}

/// A group's own stroke draws nothing for a symbol instance, so an instance of a symbol that a plot
/// draws nothing of stays out of the bounds in a stroked group too.
#[test]
fn a_plot_of_the_arts_bounds_leaves_unplotted_instances_out_of_a_stroked_group() {
    use craft_geom::{Affine, Rect};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Document, Node};

    for image in [true, false] {
        let mut d = Document::new(400.0, 400.0);
        let far = if image { plot_image(&mut d, 300.0, 300.0) } else { plot_rect(&mut d, Rect::new(300.0, 300.0, 320.0, 320.0), false) };
        plot_symbol(&mut d, "Far", vec![far], false);
        let square = plot_rect(&mut d, Rect::new(10.0, 10.0, 30.0, 30.0), true);
        let instance = plot_instance(&mut d, "Far", Affine::IDENTITY);
        let mut group = Node::group(d.alloc_id(), vec![square, std::sync::Arc::new(instance)]);
        group.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0).into();
        plot_on_layer(&mut d, group);
        let b = super::export_art_bounds(&d, "hpgl").unwrap();
        assert!(b.x1 < 300.0 && b.y1 < 300.0, "image: {image}, {b:?}");
    }
}

/// A color adjustment on a group draws nothing by the members' shapes: paths that paint nothing and
/// images in the group stay out of the bounds.
#[test]
fn a_plot_of_the_arts_bounds_leaves_unplotted_art_out_of_an_adjusted_group() {
    use craft_geom::Rect;
    use vectorcraft_doc::{Document, Effect, Node};

    let mut d = Document::new(400.0, 400.0);
    let square = plot_rect(&mut d, Rect::new(10.0, 10.0, 30.0, 30.0), true);
    let path = plot_rect(&mut d, Rect::new(10.0, 300.0, 30.0, 320.0), false);
    let image = plot_image(&mut d, 300.0, 10.0);
    let mut group = Node::group(d.alloc_id(), vec![square, path, image]);
    group.appearance.effects.push(Effect { id: "adjust.hueSaturation".into(), params: json!({"hue": 120}), visible: true });
    plot_on_layer(&mut d, group);
    let b = super::export_art_bounds(&d, "hpgl").unwrap();
    assert!(b.x1 < 300.0 && b.y1 < 300.0, "{b:?}");
}

/// A color adjustment on a group in the art of a symbol, its root or a group inside it, leaves the
/// same objects out of the bounds as one on a layer: next to a painted square the bounds are the
/// square's, and an instance of art that plots nothing is left out, with an adjustment of its own
/// too. A geometry effect keeps them, because it works by the box of all the members.
#[test]
fn a_plot_of_the_arts_bounds_leaves_unplotted_art_out_of_an_adjusted_group_in_symbol_art() {
    use craft_geom::{Affine, Rect};
    use std::sync::Arc;
    use vectorcraft_doc::{Document, Effect, Node};

    let adjust = || Effect { id: "adjust.hueSaturation".into(), params: json!({"hue": 120}), visible: true };
    let shift = || Effect { id: "distort.transform".into(), params: json!({"moveH": 0.0}), visible: true };
    for (dynamic, inner) in [(false, false), (true, false), (false, true), (true, true)] {
        for (effect, square, measured) in [(adjust(), true, false), (adjust(), false, false), (shift(), true, true)] {
            let mut d = Document::new(400.0, 400.0);
            let mut members = vec![plot_rect(&mut d, Rect::new(10.0, 300.0, 30.0, 320.0), false), plot_image(&mut d, 300.0, 10.0)];
            if square {
                members.push(plot_rect(&mut d, Rect::new(10.0, 10.0, 30.0, 30.0), true));
            }
            let context = format!("{}, dynamic: {dynamic}, inner group: {inner}, square: {square}", effect.id);
            if inner {
                let mut group = Node::group(d.alloc_id(), members);
                group.appearance.effects.push(effect);
                plot_symbol(&mut d, "Adjusted", vec![Arc::new(group)], dynamic);
            } else {
                plot_symbol(&mut d, "Adjusted", members, dynamic);
                Arc::make_mut(&mut d.symbols[0].art).appearance.effects.push(effect);
            }
            let mut instance = plot_instance(&mut d, "Adjusted", Affine::IDENTITY);
            if !square {
                instance.appearance.effects.push(adjust());
            }
            plot_on_layer(&mut d, instance);
            let b = super::export_art_bounds(&d, "hpgl");
            assert_eq!(b.is_some(), square, "{context}: {b:?}");
            if let Some(b) = b {
                assert_eq!(b.x1 > 300.0 && b.y1 > 300.0, measured, "{context}: {b:?}");
                assert_eq!(b.x1 < 50.0 && b.y1 < 50.0, !measured, "{context}: {b:?}");
            }
        }
    }
}

/// A layer's geometry effect works by the box of all its members, so the bounds are measured with
/// the paths that paint nothing and the images in it: scaled about the center of that box, the
/// square lands to the left of where its own center would put it.
#[test]
fn a_plot_of_the_arts_bounds_measures_a_layers_effect_by_all_its_members() {
    use craft_geom::Rect;
    use std::sync::Arc;
    use vectorcraft_doc::{Document, Effect};

    for image in [true, false] {
        let mut d = Document::new(400.0, 400.0);
        let square = plot_rect(&mut d, Rect::new(10.0, 10.0, 30.0, 30.0), true);
        let far = if image { plot_image(&mut d, 300.0, 10.0) } else { plot_rect(&mut d, Rect::new(300.0, 10.0, 320.0, 30.0), false) };
        let layer = Arc::make_mut(&mut d.layers[0]);
        layer.children_mut().unwrap().extend([square, far]);
        layer.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"scaleH": 200.0}), visible: true });
        // The box runs from x 10 to 320, so the scale maps x to 2x - 165 and the square starts at -145.
        let b = super::export_art_bounds(&d, "hpgl").unwrap();
        assert!((b.x0 + 145.0).abs() < 1e-6, "image: {image}, {b:?}");
    }
}

/// An instance's own geometry effect works by the box of its symbol's whole art, including paths
/// that paint nothing, whether the instance is on a layer or in symbol art, art whose root is hidden
/// included. An instance of the same symbol without an effect is measured without those paths.
#[test]
fn a_plot_of_the_arts_bounds_measures_an_instances_effect_by_its_whole_art() {
    use craft_geom::{Affine, Rect};
    use std::sync::Arc;
    use vectorcraft_doc::{Document, Effect};

    for (nested, hidden_root) in [(false, false), (true, false), (true, true)] {
        let mut d = Document::new(400.0, 400.0);
        let square = plot_rect(&mut d, Rect::new(10.0, 10.0, 30.0, 30.0), true);
        let far = plot_rect(&mut d, Rect::new(300.0, 10.0, 320.0, 30.0), false);
        plot_symbol(&mut d, "Mixed", vec![square, far], false);
        let mut instance = plot_instance(&mut d, "Mixed", Affine::IDENTITY);
        instance.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"scaleH": 200.0}), visible: true });
        if nested {
            plot_symbol(&mut d, "Holder", vec![Arc::new(instance)], false);
            Arc::make_mut(&mut d.symbols[1].art).visible = !hidden_root;
            instance = plot_instance(&mut d, "Holder", Affine::IDENTITY);
        }
        plot_on_layer(&mut d, instance);
        // The whole art's box runs from x 10 to 320, so x maps to 2x - 165 and the square starts at -145.
        let b = super::export_art_bounds(&d, "hpgl").unwrap();
        assert!((b.x0 + 145.0).abs() < 1e-6, "nested: {nested}, hidden root: {hidden_root}, {b:?}");

        // The square of a plain instance ends at x 5030, and the path that paints nothing at 5320.
        let plain = plot_instance(&mut d, "Mixed", Affine::translate((5000.0, 0.0)));
        plot_on_layer(&mut d, plain);
        let b = super::export_art_bounds(&d, "hpgl").unwrap();
        assert!((b.x0 + 145.0).abs() < 1e-6 && (b.x1 - 5030.0).abs() < 1e-6, "nested: {nested}, a plain instance too: {b:?}");
    }
}

/// A plain instance of a symbol with 9-slice guides, static or dynamic, is placed through the
/// guides and measured without what the plot leaves out, beside an instance of the same symbol whose
/// own effect takes in the symbol's whole art.
#[test]
fn a_plot_of_the_arts_bounds_places_a_plain_9_slice_instance_beside_one_with_an_effect() {
    use craft_geom::{Affine, Rect};
    use vectorcraft_doc::{Document, Effect, SymbolNineSlice};

    for dynamic in [false, true] {
        let mut d = Document::new(400.0, 400.0);
        let frame = plot_rect(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), false);
        let square = plot_rect(&mut d, Rect::new(40.0, 40.0, 60.0, 60.0), true);
        plot_symbol(&mut d, "Panel", vec![frame, square], dynamic);
        d.set_symbol_nine_slice("Panel", Some(SymbolNineSlice::default()));
        let mut changed = plot_instance(&mut d, "Panel", Affine::IDENTITY);
        changed.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 0.0}), visible: true });
        plot_on_layer(&mut d, changed);
        let plain = plot_instance(&mut d, "Panel", Affine::translate((1000.0, 0.0)) * Affine::scale_non_uniform(2.0, 1.0));
        plot_on_layer(&mut d, plain);
        // Scaled 2 times across, the middle column maps x to 3x + 950: the plain instance's square
        // ends at x 1130, and the frame that paints nothing at 1200.
        let b = super::export_art_bounds(&d, "hpgl").unwrap();
        assert!((b.x1 - 1130.0).abs() < 1e-6, "dynamic: {dynamic}, {b:?}");
    }
}

/// An effect of an instance of a symbol with 9-slice guides places its result by the box of the
/// symbol's whole art, its non-printing layer included, so the bounds keep that layer: without it
/// they would miss the plotted art.
#[test]
fn a_plot_of_the_arts_bounds_keeps_the_layers_that_place_a_9_slice_instances_effect() {
    use craft_geom::{Affine, Rect};
    use std::sync::Arc;
    use vectorcraft_doc::{Document, Effect, LayerColor, Node, NodeKind, SymbolNineSlice};

    let mut d = Document::new(400.0, 400.0);
    let square = plot_rect(&mut d, Rect::new(10.0, 10.0, 30.0, 30.0), true);
    let far = plot_rect(&mut d, Rect::new(300.0, 10.0, 320.0, 30.0), true);
    let mut layer = Node::layer(d.alloc_id(), "Notes", LayerColor::Preset(0));
    if let NodeKind::Layer { children, printable, .. } = &mut layer.kind {
        *printable = false;
        children.push(far);
    }
    plot_symbol(&mut d, "Panel", vec![square, Arc::new(layer)], false);
    d.set_symbol_nine_slice("Panel", Some(SymbolNineSlice::default()));
    let mut instance = plot_instance(&mut d, "Panel", Affine::IDENTITY);
    instance.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"scaleH": 200.0}), visible: true });
    plot_on_layer(&mut d, instance);
    // The whole art's box runs from x 10 to 320, so x maps to 2x - 165 and the square starts at
    // -145. Without the layer the box would end at 30, and the bounds would start at 0.
    let b = super::export_art_bounds(&d, "hpgl").unwrap();
    assert!((b.x0 + 145.0).abs() < 1e-6, "{b:?}");
}

/// The copies of a symbol that the bounds are measured on, for an instance's own effect and for the
/// changes an instance makes to a dynamic symbol's art, never take the name of a symbol of the
/// document, whatever characters its name holds.
#[test]
fn a_plot_of_the_arts_bounds_tells_its_symbol_copies_from_the_documents_symbols() {
    use craft_geom::{Affine, Rect};
    use vectorcraft_doc::{Document, Effect, SymbolOverride};

    for (dynamic, taken) in [(false, "Dot\0used"), (true, "Dot\u{0}0")] {
        let mut d = Document::new(400.0, 400.0);
        let square = plot_rect(&mut d, Rect::new(10.0, 10.0, 30.0, 30.0), true);
        let other = plot_rect(&mut d, Rect::new(1000.0, 10.0, 1020.0, 30.0), true);
        plot_symbol(&mut d, "Dot", vec![square], dynamic);
        plot_symbol(&mut d, taken, vec![other], false);
        let mut instance = plot_instance(&mut d, "Dot", Affine::IDENTITY);
        if dynamic {
            instance.extras_mut().symbol_overrides = vec![SymbolOverride { path: vec![0], opacity: Some(0.5), ..Default::default() }];
        } else {
            instance.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 0.0}), visible: true });
        }
        plot_on_layer(&mut d, instance);
        let b = super::export_art_bounds(&d, "hpgl").unwrap();
        assert!((b.x0 - 10.0).abs() < 1e-6 && (b.x1 - 30.0).abs() < 1e-6, "{taken:?}: {b:?}");
    }
}

/// A transparent layer stays out of the art used by an instance's own effect unless its opacity
/// override shows the layer.
#[test]
fn a_plot_of_the_arts_bounds_keeps_layers_shown_by_an_instance_with_an_effect() {
    use craft_geom::{Affine, Rect};
    use std::sync::Arc;
    use vectorcraft_doc::{Document, Effect, LayerColor, Node, SymbolOverride};

    let mut d = Document::new(400.0, 400.0);
    let square = plot_rect(&mut d, Rect::new(10.0, 10.0, 30.0, 30.0), true);
    let far = plot_rect(&mut d, Rect::new(300.0, 10.0, 320.0, 30.0), true);
    let mut layer = Node::layer(d.alloc_id(), "Far", LayerColor::Preset(0));
    layer.opacity = 0.0;
    layer.children_mut().unwrap().push(far);
    plot_symbol(&mut d, "Mixed", vec![square, Arc::new(layer)], true);
    let mut instance = plot_instance(&mut d, "Mixed", Affine::IDENTITY);
    instance.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 0.0}), visible: true });
    instance.extras_mut().symbol_overrides = vec![SymbolOverride { path: vec![1], opacity: Some(1.0), ..Default::default() }];
    let id = instance.id;
    plot_on_layer(&mut d, instance);
    let b = super::export_art_bounds(&d, "hpgl").unwrap();
    assert!((b.x1 - 320.0).abs() < 1e-6, "{b:?}");

    d.node_mut(id).unwrap().extras_mut().symbol_overrides.clear();
    let b = super::export_art_bounds(&d, "hpgl").unwrap();
    assert!((b.x1 - 30.0).abs() < 1e-6, "{b:?}");
}

/// A compound shape is made from the art of the symbol instances in it, so its stroke draws around
/// a path in that art that paints nothing, and the bounds hold it. A stroke of a plain group draws
/// nothing for the instance, with a geometry effect on the group too, and another instance of the
/// symbol is measured without the path.
#[test]
fn a_plot_of_the_arts_bounds_keeps_symbol_art_that_a_compound_shape_strokes() {
    use craft_geom::{Affine, Rect, shapes};
    use std::sync::Arc;
    use vectorcraft_color::{Color, GradientPaint, Paint};
    use vectorcraft_doc::{Appearance, Document, Effect, Node};

    let mut d = Document::new(400.0, 400.0);
    let square = plot_rect(&mut d, Rect::new(10.0, 10.0, 30.0, 30.0), true);
    let far = Rect::new(300.0, 300.0, 320.0, 320.0);
    let mut clear = GradientPaint::new(Default::default());
    clear.gradient.stops.iter_mut().for_each(|s| s.opacity = 0.0);
    let path = Arc::new(Node::path(d.alloc_id(), shapes::rectangle(far), Appearance::basic(Paint::Gradient(Box::new(clear)), Paint::None, 0.0)));
    plot_symbol(&mut d, "Mixed", vec![square, path], false);
    let instance = plot_instance(&mut d, "Mixed", Affine::IDENTITY);
    let group = Node::group(d.alloc_id(), vec![Arc::new(instance)]);
    let id = group.id;
    plot_on_layer(&mut d, group);
    let bounds = |d: &Document| super::export_art_bounds(d, "hpgl").unwrap();
    let without_far = |b: Rect| b.x1 < far.x0 && b.y1 < far.y0;
    assert!(without_far(bounds(&d)), "{:?}", bounds(&d));

    d.node_mut(id).unwrap().extras_mut().compound_shape = true;
    let b = super::export_art_bounds(&d, "hpgl");
    assert!(b.is_none_or(without_far), "a compound shape that paints nothing: {b:?}");

    let group = d.node_mut(id).unwrap();
    group.extras_mut().compound_shape = false;
    group.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0).into();
    assert!(without_far(bounds(&d)), "a stroke: {:?}", bounds(&d));

    let transform = Effect { id: "distort.transform".into(), params: json!({"moveH": 1.0}), visible: true };
    d.node_mut(id).unwrap().appearance.effects.push(transform);
    assert!(without_far(bounds(&d)), "a stroke and an effect: {:?}", bounds(&d));

    let group = d.node_mut(id).unwrap();
    group.appearance.effects.clear();
    group.extras_mut().compound_shape = true;
    let b = bounds(&d);
    assert!(b.x1 >= far.x1 && b.y1 >= far.y1, "a stroked compound shape: {b:?}");

    // The square of the other instance ends at y 5030 and the path in its art at 5320.
    let other = plot_instance(&mut d, "Mixed", Affine::translate((0.0, 5000.0)));
    plot_on_layer(&mut d, other);
    let b = bounds(&d);
    assert!(b.x1 >= far.x1 && b.y1 >= 5030.0 && b.y1 < 5300.0, "another instance: {b:?}");
}

/// A dynamic symbol instance's fill override paints a compound shape made from the whole art of
/// its nested symbol instance, including a path that paints nothing.
#[test]
fn a_plot_of_the_arts_bounds_keeps_symbol_art_that_a_compound_shape_override_paints() {
    use craft_geom::{Affine, Rect};
    use std::sync::Arc;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Document, Node, SymbolOverride};

    let mut d = Document::new(400.0, 400.0);
    let square = plot_rect(&mut d, Rect::new(10.0, 10.0, 30.0, 30.0), true);
    let far = Rect::new(300.0, 300.0, 320.0, 320.0);
    let path = plot_rect(&mut d, far, false);
    plot_symbol(&mut d, "Mixed", vec![square, path], false);
    let inner = plot_instance(&mut d, "Mixed", Affine::IDENTITY);
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(inner)]);
    group.extras_mut().compound_shape = true;
    plot_symbol(&mut d, "Holder", vec![Arc::new(group)], true);
    let mut outer = plot_instance(&mut d, "Holder", Affine::IDENTITY);
    outer.extras_mut().symbol_overrides = vec![SymbolOverride { path: vec![0], fill: Some(Paint::solid(Color::BLACK)), ..Default::default() }];
    plot_on_layer(&mut d, outer);
    let b = super::export_art_bounds(&d, "hpgl").unwrap();
    assert!(b.x1 >= far.x1 && b.y1 >= far.y1, "{b:?}");
}

/// The art of a symbol with 9-slice guides, static or dynamic, is placed whole and measured
/// without what the plot leaves out: a frame that paints nothing sets where the guides place the
/// painted art inside it, and is not measured itself.
#[test]
fn a_plot_of_the_arts_bounds_places_9_slice_symbol_art_by_all_of_it() {
    use craft_geom::{Affine, Rect};
    // Static and dynamic, and with the instance's fill staining the art.
    for (dynamic, stained) in [(false, false), (true, false), (false, true)] {
        let mut d = vectorcraft_doc::Document::new(400.0, 400.0);
        let frame = plot_rect(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), false);
        let square = plot_rect(&mut d, Rect::new(40.0, 40.0, 60.0, 60.0), true);
        plot_symbol(&mut d, "Panel", vec![frame, square], dynamic);
        d.set_symbol_nine_slice("Panel", Some(vectorcraft_doc::SymbolNineSlice::default()));
        let mut wide = plot_instance(&mut d, "Panel", Affine::scale_non_uniform(2.0, 1.0));
        if stained {
            let red = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0));
            wide.appearance = vectorcraft_doc::Appearance::basic(red, vectorcraft_color::Paint::None, 0.0).into();
        }
        plot_on_layer(&mut d, wide);
        // Scaled 2 times across, the middle column maps x to 3x - 50: the square draws from x 70
        // to 130.
        let b = super::export_art_bounds(&d, "hpgl").unwrap();
        let exact = [(b.x0, 70.0), (b.y0, 40.0), (b.x1, 130.0), (b.y1, 60.0)].iter().all(|(a, e)| (a - e).abs() < 1e-6);
        assert!(exact, "dynamic: {dynamic}, stained: {stained}, {b:?}");
    }
}

/// An instance with a Pathfinder effect of its own is measured as the canvas draws it, without the
/// effect: Outline would add strokes that reach past the filled square.
#[test]
fn a_plot_of_the_arts_bounds_leaves_out_an_instances_pathfinder_effect() {
    use craft_geom::{Affine, Rect};
    let mut d = vectorcraft_doc::Document::new(400.0, 400.0);
    let square = plot_rect(&mut d, Rect::new(40.0, 40.0, 60.0, 60.0), true);
    plot_symbol(&mut d, "Panel", vec![square], false);
    d.set_symbol_nine_slice("Panel", Some(vectorcraft_doc::SymbolNineSlice::default()));
    let mut instance = plot_instance(&mut d, "Panel", Affine::IDENTITY);
    instance.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.outline".into(), params: json!({}), visible: true });
    plot_on_layer(&mut d, instance);
    let b = super::export_art_bounds(&d, "hpgl").unwrap();
    let exact = [(b.x0, 40.0), (b.y0, 40.0), (b.x1, 60.0), (b.y1, 60.0)].iter().all(|(a, e)| (a - e).abs() < 1e-6);
    assert!(exact, "{b:?}");
}

/// In art placed through 9-slice guides, a group with a fill of its own keeps the path it paints,
/// which paints nothing by itself.
#[test]
fn a_plot_of_the_arts_bounds_keeps_what_a_group_paints_in_9_slice_symbol_art() {
    use craft_geom::{Affine, Rect};
    let mut d = vectorcraft_doc::Document::new(400.0, 400.0);
    let frame = plot_rect(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), false);
    let bare = plot_rect(&mut d, Rect::new(40.0, 40.0, 60.0, 60.0), false);
    let mut group = vectorcraft_doc::Node::group(d.alloc_id(), vec![bare]);
    let black = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
    group.appearance = vectorcraft_doc::Appearance::basic(black, vectorcraft_color::Paint::None, 0.0).into();
    plot_symbol(&mut d, "Panel", vec![frame, std::sync::Arc::new(group)], false);
    d.set_symbol_nine_slice("Panel", Some(vectorcraft_doc::SymbolNineSlice::default()));
    let wide = plot_instance(&mut d, "Panel", Affine::scale_non_uniform(2.0, 1.0));
    plot_on_layer(&mut d, wide);
    let b = super::export_art_bounds(&d, "hpgl").expect("the group's path is plotted");
    let exact = [(b.x0, 70.0), (b.y0, 40.0), (b.x1, 130.0), (b.y1, 60.0)].iter().all(|(a, e)| (a - e).abs() < 1e-6);
    assert!(exact, "{b:?}");
}

/// A symbol instance in the clipping path of a clip group or a clipping layer, with 9-slice guides
/// or without, clips nothing, so the plot is as large as the square that clips. The square paints
/// nothing and still clips.
#[test]
fn a_plot_of_the_arts_bounds_leaves_out_instances_in_a_clipping_path() {
    use craft_geom::{Affine, Rect};
    use std::sync::Arc;
    use vectorcraft_doc::{LayerColor, Node};
    for (sliced, layer) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut d = vectorcraft_doc::Document::new(400.0, 400.0);
        let panel = plot_rect(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), true);
        plot_symbol(&mut d, "Panel", vec![panel], false);
        if sliced {
            d.set_symbol_nine_slice("Panel", Some(vectorcraft_doc::SymbolNineSlice::default()));
        }
        let square = plot_rect(&mut d, Rect::new(10.0, 20.0, 60.0, 80.0), false);
        let wide = Arc::new(plot_instance(&mut d, "Panel", Affine::scale_non_uniform(3.0, 1.0)));
        let mask = Arc::new(Node::group(d.alloc_id(), vec![square, wide]));
        let art = plot_rect(&mut d, Rect::new(0.0, 0.0, 400.0, 400.0), true);
        if layer {
            let mut clip = Node::layer(d.alloc_id(), "Clipped", LayerColor::Preset(2));
            *clip.children_mut().unwrap() = vec![mask, art];
            clip.set_clips(true);
            d.layers.push(Arc::new(clip));
        } else {
            let clip = Node::new(d.alloc_id(), NodeKind::Group { children: vec![mask, art], clip: true });
            plot_on_layer(&mut d, clip);
        }
        let b = super::export_art_bounds(&d, "hpgl").unwrap();
        let exact = [(b.x0, 10.0), (b.y0, 20.0), (b.x1, 60.0), (b.y1, 80.0)].iter().all(|(a, e)| (a - e).abs() < 1e-6);
        assert!(exact, "9-slice guides: {sliced}, clipping layer: {layer}, {b:?}");
    }
}

/// A non-printing sublayer in the clipping path of a clipping layer does not clip the plot, so the
/// plot is as large as the square beside it, which paints nothing and still clips.
#[test]
fn a_plot_of_the_arts_bounds_leaves_non_printing_layers_in_a_clipping_path_out() {
    use craft_geom::Rect;
    use std::sync::Arc;
    use vectorcraft_doc::{LayerColor, Node};
    let mut d = vectorcraft_doc::Document::new(400.0, 400.0);
    let layer = |d: &mut vectorcraft_doc::Document, members: Vec<Arc<Node>>| {
        let mut l = Node::layer(d.alloc_id(), "Layer", LayerColor::Preset(2));
        *l.children_mut().unwrap() = members;
        l
    };
    let wide = plot_rect(&mut d, Rect::new(0.0, 0.0, 300.0, 100.0), true);
    let mut unprinted = layer(&mut d, vec![wide]);
    if let NodeKind::Layer { printable, .. } = &mut unprinted.kind {
        *printable = false;
    }
    let square = plot_rect(&mut d, Rect::new(10.0, 20.0, 60.0, 80.0), false);
    let mask = Arc::new(layer(&mut d, vec![square, Arc::new(unprinted)]));
    let art = plot_rect(&mut d, Rect::new(0.0, 0.0, 400.0, 400.0), true);
    let mut clip = layer(&mut d, vec![mask, art]);
    clip.set_clips(true);
    d.layers.push(Arc::new(clip));
    let b = super::export_art_bounds(&d, "hpgl").expect("the square clips the art");
    let exact = [(b.x0, 10.0), (b.y0, 20.0), (b.x1, 60.0), (b.y1, 80.0)].iter().all(|(a, e)| (a - e).abs() < 1e-6);
    assert!(exact, "{b:?}");
}

/// A symbol without guides in the art of a symbol with 9-slice guides is measured without what the
/// plot leaves out, in the placed art and in an instance of its own.
#[test]
fn a_plot_of_the_arts_bounds_leaves_out_unplotted_art_of_symbols_in_9_slice_art() {
    use craft_geom::{Affine, Rect};
    let mut d = vectorcraft_doc::Document::new(400.0, 400.0);
    let far = plot_rect(&mut d, Rect::new(45.0, -500.0, 55.0, -480.0), false);
    let dot = plot_rect(&mut d, Rect::new(45.0, 45.0, 55.0, 55.0), true);
    plot_symbol(&mut d, "Dot", vec![far, dot], false);
    let frame = plot_rect(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), false);
    let inner = std::sync::Arc::new(plot_instance(&mut d, "Dot", Affine::IDENTITY));
    plot_symbol(&mut d, "Panel", vec![frame, inner], false);
    d.set_symbol_nine_slice("Panel", Some(vectorcraft_doc::SymbolNineSlice::default()));
    let wide = plot_instance(&mut d, "Panel", Affine::scale_non_uniform(2.0, 1.0));
    plot_on_layer(&mut d, wide);
    let near = |b: Rect, e: [f64; 4]| [b.x0, b.y0, b.x1, b.y1].iter().zip(e).all(|(a, e)| (a - e).abs() < 1e-6);
    // The dot's box is in the middle column, which maps x to 3x - 50.
    let b = super::export_art_bounds(&d, "hpgl").unwrap();
    assert!(near(b, [85.0, 45.0, 115.0, 55.0]), "{b:?}");
    let own = plot_instance(&mut d, "Dot", Affine::translate((200.0, 0.0)));
    plot_on_layer(&mut d, own);
    let b = super::export_art_bounds(&d, "hpgl").unwrap();
    assert!(near(b, [85.0, 45.0, 255.0, 55.0]), "{b:?}");
}

/// The copy of a dynamic symbol that an instance's changes are measured on keeps the symbol's
/// 9-slice guides.
#[test]
fn a_plot_of_the_arts_bounds_measures_changed_9_slice_instances_by_their_guides() {
    use craft_geom::{Affine, Rect};
    let mut d = vectorcraft_doc::Document::new(400.0, 400.0);
    let bar = plot_rect(&mut d, Rect::new(10.0, 40.0, 70.0, 60.0), true);
    plot_symbol(&mut d, "Bar", vec![bar], false);
    let frame = plot_rect(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), false);
    let inner = std::sync::Arc::new(plot_instance(&mut d, "Bar", Affine::IDENTITY));
    plot_symbol(&mut d, "Panel", vec![frame, inner], true);
    d.set_symbol_nine_slice("Panel", Some(vectorcraft_doc::SymbolNineSlice::default()));
    let mut wide = plot_instance(&mut d, "Panel", Affine::scale_non_uniform(2.0, 1.0));
    wide.extras_mut().symbol_overrides =
        vec![vectorcraft_doc::SymbolOverride { path: vec![0], fill: Some(vectorcraft_color::Paint::None), ..Default::default() }];
    plot_on_layer(&mut d, wide);
    // The bar crosses the left guide and is placed by the middle column's map, x to 3x - 50: it
    // draws from x -20 to 160.
    let b = super::export_art_bounds(&d, "hpgl").unwrap();
    let exact = |b: Rect| [(b.x0, -20.0), (b.y0, 40.0), (b.x1, 160.0), (b.y1, 60.0)].iter().all(|(a, e)| (a - e).abs() < 1e-6);
    assert!(exact(b), "{b:?}");
    // The same instance in the art of a symbol without guides.
    let wide = std::sync::Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().pop().unwrap();
    plot_symbol(&mut d, "Holder", vec![wide], false);
    let holder = plot_instance(&mut d, "Holder", Affine::IDENTITY);
    plot_on_layer(&mut d, holder);
    let b = super::export_art_bounds(&d, "hpgl").unwrap();
    assert!(exact(b), "{b:?}");
}

/// An instance in a dynamic symbol's art, in a group at 0% opacity that an instance of the symbol
/// brings back to full opacity, is measured with the paint it gives its own symbol's art.
#[test]
fn a_plot_of_the_arts_bounds_measures_instances_that_an_instance_brings_back() {
    use craft_geom::{Affine, Rect};
    let mut d = vectorcraft_doc::Document::new(400.0, 400.0);
    let bare = plot_rect(&mut d, Rect::new(300.0, 300.0, 320.0, 320.0), false);
    plot_symbol(&mut d, "Inner", vec![bare], true);
    let mut inner = plot_instance(&mut d, "Inner", Affine::IDENTITY);
    let black = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
    inner.extras_mut().symbol_overrides = vec![vectorcraft_doc::SymbolOverride { path: vec![0], fill: Some(black), ..Default::default() }];
    plot_symbol(&mut d, "Outer", vec![std::sync::Arc::new(inner)], true);
    std::sync::Arc::make_mut(&mut d.symbols[1].art).opacity = 0.0;
    let mut outer = plot_instance(&mut d, "Outer", Affine::IDENTITY);
    outer.extras_mut().symbol_overrides = vec![vectorcraft_doc::SymbolOverride { path: vec![], opacity: Some(1.0), ..Default::default() }];
    plot_on_layer(&mut d, outer);
    let b = super::export_art_bounds(&d, "hpgl").expect("the painted rectangle is plotted");
    assert!((b.x0 - 300.0).abs() < 1e-6 && (b.x1 - 320.0).abs() < 1e-6, "{b:?}");
}

/// A placed image with a Vector Halftone effect is measured when the effect makes dots, and left
/// out when it would take more cells than the effect makes.
#[test]
fn a_plot_of_the_arts_bounds_measures_images_by_their_halftone_dots() {
    let mut s = two_boards();
    let plot = |s: &mut Session| s.execute("document.export", &json!({"format": "hpgl", "useArtboards": false})).map(|v| bytes(&v));
    let printing = s.doc().unwrap().doc.layers[0].id;
    s.execute("layer.new", &json!({})).unwrap();
    let mut png = vec![];
    image::DynamicImage::new_rgb8(100, 100).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    s.execute("file.place", &json!({"name": "dots.png", "dataBase64": b64(&png), "at": [300, 300]})).unwrap();
    s.execute("layer.setProps", &json!({"id": printing, "visible": false})).unwrap();

    // At 300 lines per inch a 100 pt image takes more cells than the effect makes.
    s.execute("effect.apply", &json!({"effect": "addon.color.halftone", "params": {"frequency": 300}})).unwrap();
    let e = plot(&mut s).unwrap_err().to_string();
    assert!(e.contains("no visible art"), "{e}");

    s.execute("effect.apply", &json!({"effect": "addon.color.halftone", "params": {"frequency": 20}})).unwrap();
    let out = String::from_utf8(plot(&mut s).unwrap()).unwrap();
    assert!(out.contains("PD"), "{out}");
}

#[test]
fn export_options_are_checked() {
    let mut s = two_boards();
    let refused = |s: &mut Session, p: Value| s.execute("document.export", &p).expect_err("refused").to_string();
    let cases = [
        (json!({"format": "hpgl", "hpglVersion": "hpgl3"}), "`hpglVersion` must be one of hpgl, hpgl2"),
        (json!({"format": "hpgl", "hpglVersion": 2}), "`hpglVersion` must be a string"),
        (json!({"format": "hpgl", "curveTolerance": 0}), "`curveTolerance` must be between 0.01 and 10 (got 0)"),
        (json!({"format": "hpgl", "curveTolerance": "fine"}), "`curveTolerance` must be a number"),
        (json!({"format": "hpgl", "pens": []}), "`pens` must be an array of 1 to 255 #rrggbb colors"),
        (json!({"format": "hpgl", "pens": ["#ff0000", "red"]}), "`pens` must be an array of 1 to 255 #rrggbb colors"),
        (json!({"format": "hpgl", "pens": "#ff0000"}), "`pens` must be an array of 1 to 255 #rrggbb colors"),
        (json!({"format": "hpgl", "origin": "top"}), "`origin` must be one of bottomLeft, center"),
        (json!({"format": "hpgl", "sortPaths": "yes"}), "`sortPaths` must be true or false"),
        (json!({"format": "hpgl", "insideFirst": 1}), "`insideFirst` must be true or false"),
    ];
    for (p, want) in cases {
        let e = refused(&mut s, p.clone());
        assert!(e.contains(want), "{p}: {e}");
    }
    let many: Vec<String> = (0..256).map(|i| format!("#{:02x}0000", i % 256)).collect();
    assert!(refused(&mut s, json!({"format": "hpgl", "pens": many})).contains("`pens`"));
    // Given options take effect: the center as the origin, a pen table (black is pen 2), and the
    // square starting at its corner nearest the origin.
    let p = json!({"format": "hpgl", "origin": "CENTER", "pens": ["#ff0000", "#000000"], "curveTolerance": 10, "sortPaths": true});
    let plot = String::from_utf8(bytes(&s.execute("document.export", &p).unwrap())).unwrap();
    assert_eq!(plot, "IN;PU;SP2;PU-141,141;PD-564,141,-564,564,-141,564,-141,141;PU;SP0;");
    // The check a dialog runs refuses the same options, and passes the given ones.
    let doc = s.doc().unwrap().doc.clone();
    assert!(check(&doc, &json!({"pens": ["#ff0000", "red"]})).unwrap_err().contains("`pens`"));
    assert!(check(&doc, &json!({"curveTolerance": 11})).unwrap_err().contains("`curveTolerance`"));
    assert_eq!(check(&doc, &p), Ok(()));
    // It checks the artboard choice as the export does: an artboard or range past the document's,
    // a `useArtboards` that isn't true or false, and the art's bounds when no art shows.
    let mut blank = Session::new();
    blank.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let blank_doc = blank.doc().unwrap().doc.clone();
    for (on_blank, p) in [
        (false, json!({"format": "hpgl", "artboard": 2})),
        (false, json!({"format": "hpgl", "useArtboards": true, "range": "1-3"})),
        (false, json!({"format": "hpgl", "artboards": [0, 1]})),
        (false, json!({"format": "hpgl", "useArtboards": "yes"})),
        (true, json!({"format": "hpgl", "useArtboards": false})),
    ] {
        let (session, d) = if on_blank { (&mut blank, &blank_doc) } else { (&mut s, &doc) };
        assert!(check(d, &p).is_err(), "{p}");
        assert!(session.execute("document.export", &p).is_err(), "{p}");
    }
    // An artboard with no width is refused before the writer refuses it.
    let mut flat = vectorcraft_doc::Document::clone(&doc);
    flat.artboards[1].rect = craft_geom::Rect::new(200.0, 0.0, 200.0, 100.0);
    assert_eq!(check(&flat, &json!({"artboard": 1})).unwrap_err(), check(&flat, &json!({"useArtboards": true})).unwrap_err());
    assert!(check(&flat, &json!({"artboard": 1})).unwrap_err().contains("the export region is empty"));
    assert_eq!(check(&flat, &json!({})), Ok(()));
    // A document with no artboard has nothing to plot on one, or on each.
    flat.artboards.clear();
    for p in [json!({}), json!({"useArtboards": true})] {
        assert!(check(&flat, &p).unwrap_err().contains("the document has no artboard"), "{p}");
    }
    // An area of the page is a raster export's option: the export refuses it, and so does the check.
    let rect = json!({"format": "hpgl", "rect": [0, 0, 10, 10]});
    assert!(s.execute("document.export", &rect).is_err());
    assert!(check(&doc, &rect).unwrap_err().contains("rect applies to raster formats"));
    assert_eq!(check(&doc, &json!({"useArtboards": true, "range": "2"})), Ok(()));
    assert_eq!(check(&doc, &json!({"useArtboards": false})), Ok(()));
}

/// The pens an export without a pen table uses: one per color the plotted art draws in, in the
/// order it first draws in each, over the artboards or the art's bounds the export plots.
#[test]
fn automatic_pens_list_the_plotted_art_s_colors_in_pen_order() {
    let s = two_boards();
    let doc = &s.doc().unwrap().doc;
    let pens = |p: Value| automatic_pens(doc, &p).unwrap();
    assert_eq!(pens(json!({})), ["#000000"], "the first artboard");
    assert_eq!(pens(json!({"artboard": 1})), ["#ff0000"]);
    assert_eq!(pens(json!({"useArtboards": true})), ["#000000", "#ff0000"], "one numbering for every file");
    assert_eq!(pens(json!({"useArtboards": false})), ["#000000", "#ff0000"], "the art's bounds");
    // The pens given and the path order are not the export's own pens.
    assert_eq!(pens(json!({"useArtboards": true, "pens": ["#00ff00"], "sortPaths": true})), ["#000000", "#ff0000"]);
    // A refused artboard choice or option is an error, not an empty table.
    assert!(automatic_pens(doc, &json!({"artboard": 5})).is_err());
    assert!(automatic_pens(doc, &json!({"curveTolerance": 20})).unwrap_err().contains("`curveTolerance`"));
    // So is an area of the page, which the export and the check refuse for HP-GL.
    assert!(automatic_pens(doc, &json!({"rect": [0, 0, 10, 10]})).unwrap_err().contains("rect applies to raster formats"));

    // Art outside every artboard is plotted only with the art's bounds.
    let mut off = Session::new();
    off.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    off.execute("paint.setFill", &json!({"none": true})).unwrap();
    off.execute("paint.setStroke", &json!({"color": "#0000ff"})).unwrap();
    off.execute("shape.rectangle", &json!({"x": 500, "y": 500, "width": 30, "height": 30})).unwrap();
    let doc = &off.doc().unwrap().doc;
    assert_eq!(automatic_pens(doc, &json!({})), Ok(vec![]));
    assert_eq!(automatic_pens(doc, &json!({"useArtboards": false})), Ok(vec!["#0000ff".to_string()]));
}

/// The pens and the check leave the template sublayers of a layer out of the layer's own fill, as
/// the plot does.
#[test]
fn automatic_pens_leave_template_sublayers_out_of_a_layers_fill() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Document, LayerColor, Node};

    // A red-filled layer whose only art is a black square in a sublayer.
    let doc = |template: bool| {
        let mut d = Document::new(100.0, 100.0);
        let rect = craft_geom::shapes::rectangle(craft_geom::Rect::new(20.0, 20.0, 80.0, 80.0));
        let square = Node::path(d.alloc_id(), rect, Appearance::basic(Paint::solid(Color::rgb8(0, 0, 0)), Paint::None, 0.0));
        let mut notes = Node::layer(d.alloc_id(), "Notes", LayerColor::Preset(1));
        if let NodeKind::Layer { children, template: is_template, .. } = &mut notes.kind {
            *is_template = template;
            children.push(std::sync::Arc::new(square));
        }
        let mut art = Node::layer(d.alloc_id(), "Art", LayerColor::Preset(0));
        art.appearance.set_fill(Paint::solid(Color::rgb8(255, 0, 0)));
        art.children_mut().unwrap().push(std::sync::Arc::new(notes));
        d.layers = vec![std::sync::Arc::new(art)];
        d
    };
    let red = "#ff0000".to_string();
    assert!(automatic_pens(&doc(false), &json!({})).unwrap().contains(&red), "an ordinary sublayer takes the fill");
    assert_eq!(automatic_pens(&doc(true), &json!({})), Ok(vec![]));
    let whole = json!({"useArtboards": false});
    assert!(automatic_pens(&doc(false), &whole).unwrap().contains(&red));
    assert!(check(&doc(true), &whole).is_err(), "the plot has no art, and the export refuses it");
}

/// A placed document opened with only its preview is plotted with its file's art (the plot reads
/// the file), so the check and the pens of a dialog measure that art as the export does.
#[test]
fn a_placed_document_s_pens_are_those_of_its_file_s_art() {
    use crate::tests_links::{Folder, open, save, session, write};
    let dir = Folder::new("hpgl-placed");
    let src = dir.file("logo.vectorcraft");
    let mut d = vectorcraft_doc::Document::new(100.0, 50.0);
    let layer = d.layers[0].id;
    let id = d.alloc_id();
    let red = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb8(255, 0, 0));
    let look = vectorcraft_doc::Appearance::basic(red, vectorcraft_color::Paint::None, 0.0);
    let rect = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 100.0, 50.0));
    d.insert(Some(layer), 0, vectorcraft_doc::Node::path(id, rect, look)).unwrap();
    write(&src, &vectorcraft_format::save_file(&d));
    let mut s = session();
    s.execute("file.place", &json!({"path": src, "at": [200, 150]})).unwrap();
    let poster = dir.file("poster.vectorcraft");
    save(&mut s, &poster);
    open(&mut s, &poster);
    let doc = &s.doc().unwrap().doc;
    assert!(doc.images.values().any(vectorcraft_doc::ImageBlob::is_proxy), "opened with the preview only");
    for p in [json!({}), json!({"useArtboards": false})] {
        assert_eq!(automatic_pens(doc, &p), Ok(vec!["#ff0000".to_string()]), "{p}");
        assert_eq!(check(doc, &p), Ok(()), "{p}");
    }
    let plot = String::from_utf8(bytes(&s.execute("document.export", &json!({"format": "hpgl"})).unwrap())).unwrap();
    assert!(plot.contains("SP1;") && plot.contains("PD"), "{plot}");
}

/// The check and the pens of a dialog read a placed file that the document holds only a preview of and
/// that no command has read, found beside the document, as the export does.
#[test]
fn a_placed_file_that_was_never_read_gives_the_pens_of_its_art() {
    use crate::tests_links::{Folder, open, place, save, session, write};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_engine::cmd::links::LinkBase;
    let dir = Folder::new("hpgl-never-read");
    let art = |color| {
        let mut d = vectorcraft_doc::Document::new(100.0, 50.0);
        let look = vectorcraft_doc::Appearance::basic(Paint::solid(color), Paint::None, 0.0);
        let rect = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 100.0, 50.0));
        let path = vectorcraft_doc::Node::path(d.alloc_id(), rect, look);
        d.insert(Some(d.layers[0].id), 0, path).unwrap();
        vectorcraft_format::save_file(&d)
    };
    let (red, poster) = (dir.file("red.vectorcraft"), dir.file("poster.vectorcraft"));
    write(&red, &art(Color::rgb8(255, 0, 0)));
    let mut s = session();
    let id = place(&mut s, &red);
    save(&mut s, &poster);
    open(&mut s, &poster);

    // The object now stands for the blue file, with the preview of the red one.
    let blue = art(Color::rgb8(0, 0, 255));
    write(&dir.file("blue.vectorcraft"), &blue);
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let NodeKind::PlacedDocument(p) = &mut doc.node_mut(id).unwrap().kind else { panic!("a placed document") };
    let (hash, was) = (vectorcraft_doc::links::hash_bytes(&blue), p.link.hash.clone().unwrap());
    let key = p.key.replace(&was, &hash);
    assert_ne!(key, p.key);
    p.link = vectorcraft_doc::LinkInfo { hash: Some(hash), ..vectorcraft_doc::LinkInfo::new(dir.file("gone/blue.vectorcraft")) };
    let preview = std::mem::replace(&mut p.key, key.clone());
    let preview = doc.images.remove(&preview).unwrap();
    assert!(preview.is_proxy());
    doc.images.insert(key, preview);

    let st = s.doc().unwrap();
    let art_bounds = json!({"useArtboards": false});
    assert_eq!(automatic_pens(&st.doc, &json!({})), Ok(vec![]), "the file is not at the path of its link");
    assert_eq!(hpgl::check(&st.doc, &art_bounds, LinkBase::of(st)), Ok(()));
    for p in [json!({}), art_bounds] {
        assert_eq!(hpgl::automatic_pens(&st.doc, &p, LinkBase::of(st)), Ok(vec!["#0000ff".to_string()]), "{p}");
    }
    let export = s.execute("document.export", &json!({"format": "hpgl", "hpglVersion": "hpgl2"})).unwrap();
    let plot = String::from_utf8_lossy(&bytes(&export)).into_owned();
    assert!(plot.contains("PC1,0,0,255;"), "{plot}");
}

/// A stroke with a clear gradient plots when its brush has art of its own. In a placed file, that
/// is the brush of the file, whatever the document's brush of the same name is.
#[test]
fn a_placed_file_s_stroke_plots_by_the_brush_of_its_file() {
    use crate::tests_links::{Folder, session, write};
    use vectorcraft_brush::{Brush, BrushKind, Calligraphic, Scatter};
    use vectorcraft_color::{GradientPaint, Paint};
    use vectorcraft_doc::{Appearance, Document, Node};

    let dir = Folder::new("hpgl-placed-brush");
    let dots = || Brush { name: "Trim".into(), kind: BrushKind::Scatter(Scatter::default()) };
    let nib = || Brush { name: "Trim".into(), kind: BrushKind::Calligraphic(Calligraphic::default()) };
    let source = |name: &str, brush: Brush| {
        let src = dir.file(name);
        let mut d = Document::new(100.0, 60.0);
        vectorcraft_brush::store(&mut d, &[brush]);
        let mut clear = GradientPaint::new(Default::default());
        clear.gradient.stops.iter_mut().for_each(|s| s.opacity = 0.0);
        let mut look = Appearance::basic(Paint::None, Paint::Gradient(Box::new(clear)), 1.0);
        look.stroke_mut().unwrap().brush = Some("Trim".into());
        let line = Node::path(d.alloc_id(), craft_geom::shapes::line((10.0, 30.0).into(), (90.0, 30.0).into()), look);
        d.insert(Some(d.layers[0].id), 0, line).unwrap();
        write(&src, &vectorcraft_format::save_file(&d));
        src
    };
    let (dotted, inked) = (source("dots.vectorcraft", dots()), source("nib.vectorcraft", nib()));
    for (case, src, own, plotted) in [
        ("dots in the file, a nib in the document", &dotted, vec![nib()], true),
        ("dots in the file, no such brush in the document", &dotted, vec![], true),
        ("a nib in the file, dots in the document", &inked, vec![dots()], false),
    ] {
        for moved in [false, true] {
            let mut s = session();
            let id = s.execute("file.place", &json!({"path": src, "at": [200, 150]})).unwrap()["ids"][0].clone();
            vectorcraft_brush::store(std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc), &own);
            if moved {
                let params = json!({"moveH": 10});
                s.execute("effect.apply", &json!({"ids": [id], "item": null, "effect": "distort.transform", "params": params})).unwrap();
            }
            let pens = automatic_pens(&s.doc().unwrap().doc, &json!({})).unwrap();
            assert_eq!(pens.len(), usize::from(plotted), "{case}, moved: {moved}: {pens:?}");
            let plot = String::from_utf8(bytes(&s.execute("document.export", &json!({"format": "hpgl"})).unwrap())).unwrap();
            assert_eq!(plot.matches("PD").count(), usize::from(plotted), "{case}, moved: {moved}: {plot}");
        }
    }
}

/// `insideFirst` draws the square inside the other one first, though it was made last.
#[test]
fn inside_first_draws_the_inner_square_first() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.execute("paint.setFill", &json!({"none": true})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 80, "height": 80})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 30, "y": 30, "width": 20, "height": 20})).unwrap();
    let starts = |s: &mut Session, p: Value| {
        let plot = String::from_utf8(bytes(&s.execute("document.export", &p).unwrap())).unwrap();
        (plot.find("PU141,1270;").unwrap(), plot.find("PU423,988;").unwrap())
    };
    let (outer, inner) = starts(&mut s, json!({"format": "hpgl"}));
    assert!(outer < inner);
    let (outer, inner) = starts(&mut s, json!({"format": "hpgl", "insideFirst": true}));
    assert!(inner < outer);
}

/// Export Selection plots the selected square alone (the red one, made last), from the
/// bottom-left corner of its bounds.
#[test]
fn export_selection_writes_a_plot_of_the_selection() {
    let mut s = two_boards();
    let r = s.execute("document.exportSelection", &json!({"format": "hpgl"})).unwrap();
    assert_eq!(r["format"], "hpgl");
    let plot = String::from_utf8(bytes(&r)).unwrap();
    assert_eq!(plot.matches("PD").count(), 1, "{plot}");
    assert!(plot.starts_with("IN;PU;SP1;PU7,430;PD"), "{plot}");
}
