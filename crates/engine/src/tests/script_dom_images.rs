//! Placed and raster items in the script object model: placing a file with `PlacedItems.add()`,
//! relinking, embedding, the encoded image's header, and the file checks.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with};

use crate::*;

/// A fresh folder for test `name`, with a `main` folder for the script and an `outside` folder the
/// script may not read, by its real path.
fn folder(name: &str) -> PathBuf {
    let base = std::env::temp_dir().join(format!("vc-dom-images-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("main")).unwrap();
    std::fs::create_dir_all(base.join("outside")).unwrap();
    PathBuf::from(plain_path(&std::fs::canonicalize(&base).unwrap().to_string_lossy()))
}

/// A `w`×`h` 8-bit gray PNG.
fn gray_png(w: u32, h: u32) -> Vec<u8> {
    let raw = vec![128u8; (w * h) as usize];
    let img = craft_image_codecs::Image::from_raw(w, h, craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, raw).unwrap();
    craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap()
}

/// The path as the inside of a single-quoted script string: JSON escapes backslashes, quotes,
/// line breaks and control characters, and the apostrophe is escaped as well.
fn js_path(p: &Path) -> String {
    let quoted = Value::String(plain_path(&p.to_string_lossy())).to_string();
    quoted[1..quoted.len() - 1].replace('\'', "\\'")
}

fn plain_path(path: &str) -> String {
    if let Some(tail) = path.strip_prefix(r"\\?\UNC\") { format!(r"\\{tail}") } else { path.strip_prefix(r"\\?\").unwrap_or(path).to_string() }
}

#[test]
fn fixture_paths_strip_verbatim_prefixes_on_every_platform() {
    let drive = format!("{}{}", r"\\?\", r"C:\x\a.png");
    let unc = format!("{}{}", r"\\?\UNC\", r"server\share\a.png");
    assert_eq!(plain_path(&drive), r"C:\x\a.png");
    assert_eq!(plain_path(&unc), r"\\server\share\a.png");
    assert_eq!(js_path(Path::new(&drive)), r"C:\\x\\a.png");
    assert_eq!(js_path(Path::new("a\nb'c\"d")), r#"a\nb\'c\"d"#);
    assert_eq!(plain_path("/tmp/a.png"), "/tmp/a.png");
}

/// A session with one 400 × 300 pt document.
fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s
}

/// Runs `text` as `main/main.jsx` in `base`.
fn run(s: &mut Session, base: &Path, text: &str) -> Result<Value> {
    let main = base.join("main/main.jsx");
    std::fs::write(&main, text).unwrap();
    s.execute("script.run", &json!({"path": main.to_string_lossy()}))
}

fn log(s: &mut Session, base: &Path, text: &str) -> Vec<Value> {
    let r = run(s, base, text).unwrap_or_else(|e| panic!("{text}: {e}"));
    r["log"].as_array().cloned().unwrap_or_default()
}

fn failure(s: &mut Session, base: &Path, text: &str) -> String {
    run(s, base, text).map(|r| panic!("{text} ran: {r}")).unwrap_err().to_string()
}

fn undo_steps(s: &Session) -> usize {
    s.active().unwrap().history.undo.len()
}

/// The images of the active document: (id, linked path).
fn images(s: &Session) -> Vec<(NodeId, Option<String>)> {
    let mut out = vec![];
    s.active().unwrap().doc.walk(|n| {
        if let NodeKind::Image(im) = &n.kind {
            out.push((n.id, im.link.as_ref().map(|l| l.path.clone())));
        }
    });
    out
}

/// Places `path` linked (`link`) with the engine's own command, outside any script.
fn place(s: &mut Session, path: &Path, link: bool) -> NodeId {
    let r = s.execute("file.place", &json!({"path": path.to_string_lossy(), "link": link})).unwrap();
    NodeId(r["ids"][0].as_u64().unwrap())
}

#[test]
fn placed_add_file_keeps_wrapper_identity_in_collections() {
    let base = folder("bound-identity");
    let png = base.join("main/a.png");
    std::fs::write(&png, gray_png(4, 4)).unwrap();
    let mut s = session();
    let out = log(
        &mut s,
        &base,
        &format!(
            "var d = app.activeDocument, p = d.placedItems.add(); p.file = new File('{}'); p.name = 'placed'; d.selection = [p];\
             vc.log(p === d.placedItems[0]); vc.log(p === d.placedItems.getByName('placed'));\
             vc.log(p === d.pageItems[0]); vc.log(p === d.selection[0]);",
            js_path(&png)
        ),
    );
    assert_eq!(out, vec![json!(true); 4]);
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn placed_add_file_links_one_image() {
    let base = folder("add");
    let png = base.join("main/a.png");
    std::fs::write(&png, gray_png(40, 20)).unwrap();
    let mut s = session();
    let out = log(
        &mut s,
        &base,
        &format!(
            "var d = app.activeDocument, p = d.placedItems.add(); vc.log(p.file); vc.log(d.placedItems.length);\
             var m = ''; try {{ p.width; }} catch (e) {{ m = e.message; }} vc.log(m);\
             p.file = new File('{}'); vc.log(d.placedItems.length); vc.log(p.typename); vc.log(p.file.name);\
             vc.log(p.width); vc.log(d.placedItems[0].file.name); vc.log(d.rasterItems.length);\
             try {{ p.file = new File('{}'); }} catch (e) {{ m = e.message; }} vc.log(m);",
            js_path(&png),
            js_path(&png)
        ),
    );
    assert_eq!(out[..3], [json!(null), json!(0), json!("PlacedItem.file is required")]);
    assert_eq!(out[3..9], [json!(1), json!("PlacedItem"), json!("a.png"), json!(40), json!("a.png"), json!(0)]);
    assert_eq!(out[9], json!("PlacedItem.file is read-only: use relink"));
    let imgs = images(&s);
    assert_eq!(imgs.len(), 1);
    assert_eq!(imgs[0].1.as_deref().map(Path::new), Some(png.as_path()));
    assert_eq!(undo_steps(&s), 1);
    let _ = std::fs::remove_dir_all(base);
}

/// A `placedItems.add()` result made before File › Revert is stale, as the document's other objects
/// are, and places nothing.
#[test]
fn a_placed_items_add_result_is_stale_after_a_revert() {
    let base = folder("add-revert");
    let png = base.join("main/a.png");
    std::fs::write(&png, gray_png(4, 2)).unwrap();
    let mut s = session();
    s.execute("document.save", &json!({"path": base.join("main/saved.vectorcraft").to_string_lossy()})).unwrap();
    let assign = format!("p.file = new File('{}')", js_path(&png));
    for read in ["p.file", assign.as_str()] {
        let e = failure(
            &mut s,
            &base,
            &format!("var d = app.activeDocument; d.pathItems.rectangle(0, 0, 10, 10); var p = d.placedItems.add(); vc.run('file.revert'); {read};"),
        );
        assert!(e.contains("Stale page item"), "{read}: {e}");
    }
    assert!(images(&s).is_empty());
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn placed_file_refuses_bad_values_without_changing_the_document() {
    let base = folder("bad");
    std::fs::write(base.join("main/notes.txt"), "hello").unwrap();
    std::fs::write(base.join("outside/b.png"), gray_png(4, 4)).unwrap();
    let big = std::fs::File::create(base.join("main/big.png")).unwrap();
    big.set_len((256 << 20) + 1).unwrap();
    drop(big);
    let mut s = session();
    let cases = [
        ("'a.png'", "must be a File"),
        ("{}", "must be a File"),
        (&format!("new File('{}')", js_path(&base.join("main/notes.txt"))), "not an image"),
        (&format!("new File('{}')", js_path(&base.join("outside/b.png"))), "Script file access denied"),
        (&format!("new File('{}')", js_path(&base.join("main/big.png"))), "larger than 256 MiB"),
        (&format!("new File('{}')", js_path(&base.join("main/none.png"))), "does not exist"),
        (&format!("new Folder('{}')", js_path(&base.join("main"))), "must be a File"),
    ];
    for (value, message) in cases {
        let e = failure(&mut s, &base, &format!("app.activeDocument.placedItems.add().file = {value};"));
        assert!(e.contains(message), "{value}: {e}");
        assert!(!e.contains("outside"), "{value}: {e}");
        assert!(images(&s).is_empty(), "{value}");
        assert_eq!(undo_steps(&s), 0, "{value}");
    }
    let _ = std::fs::remove_dir_all(base);
}

/// An SVG of two filled rectangles whose art spans 40 × 20 pt.
const TWO_RECTS: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><rect width="10" height="20" fill="#0000ff"/><rect x="30" width="10" height="20" fill="#ff0000"/></svg>"##;

/// The id a command's result gives under `id`.
fn made(s: &mut Session, id: &str, params: Value) -> NodeId {
    NodeId(s.execute(id, &params).unwrap()["id"].as_u64().unwrap())
}

fn rect(s: &mut Session, x: f64) -> NodeId {
    made(s, "shape.rectangle", json!({"x": x, "y": 10, "width": 20, "height": 20}))
}

/// The children of `id`, bottom first, each with its name.
fn children(s: &Session, id: NodeId) -> Vec<(NodeId, Option<String>)> {
    let doc = &s.active().unwrap().doc;
    doc.node(id).unwrap().children().unwrap().iter().map(|n| (n.id, n.name.clone())).collect()
}

/// `createFromFile` on the document's, a layer's and a group's `groupItems` puts a group of the file's
/// art on top of the current layer, of that layer and of that group, in one undo step for the run,
/// with the selection and the current layer kept.
#[test]
fn create_from_file_places_a_vector_file_on_top_of_the_collections_container() {
    let base = folder("group-from-file");
    let svg = base.join("main/art.svg");
    std::fs::write(&svg, TWO_RECTS).unwrap();
    let mut s = session();
    let back = s.active().unwrap().doc.layers[0].id;
    let inner = rect(&mut s, 10.0);
    s.execute("select.set", &json!({"ids": [inner.0]})).unwrap();
    let holder = made(&mut s, "object.group", json!({}));
    let above_holder = rect(&mut s, 40.0);
    let front = made(&mut s, "layer.new", json!({}));
    let chosen = rect(&mut s, 70.0);
    s.execute("select.set", &json!({"ids": [chosen.0]})).unwrap();
    assert_eq!(s.active().unwrap().active_layer, Some(front));
    let before = undo_steps(&s);
    let out = log(
        &mut s,
        &base,
        &format!(
            "var d = app.activeDocument, f = new File('{}'), l = d.layers[1], g = l.groupItems[0];\
             var made = [d.groupItems.createFromFile(f), l.groupItems.createFromFile(f), g.groupItems.createFromFile(f)];\
             for (var i = 0; i < made.length; i++) vc.log([made[i].typename, made[i].name, made[i].pathItems.length, made[i].parent.typename]);\
             vc.log(l.groupItems.length);",
            js_path(&svg)
        ),
    );
    let row = |parent: &str| json!(["GroupItem", "art.svg", 2, parent]);
    assert_eq!(out, vec![row("Layer"), row("Layer"), row("GroupItem"), json!(2)]);
    let art = Some("art.svg".to_string());
    for (container, first) in [(front, vec![chosen]), (back, vec![holder, above_holder]), (holder, vec![inner])] {
        let kids = children(&s, container);
        assert_eq!(kids[..kids.len() - 1].iter().map(|(id, _)| *id).collect::<Vec<_>>(), first, "{container:?}");
        let (top, name) = kids.last().unwrap();
        assert_eq!(*name, art, "{container:?}");
        // Centered on the 400 × 300 pt artboard at the file's own size.
        let b = s.active().unwrap().doc.node(*top).unwrap().geometric_bounds().unwrap();
        assert!((b.x0 - 180.0).abs() < 1e-6 && (b.y0 - 140.0).abs() < 1e-6, "{b:?}");
        assert!((b.width() - 40.0).abs() < 1e-6 && (b.height() - 20.0).abs() < 1e-6, "{b:?}");
    }
    let st = s.active().unwrap();
    assert_eq!(st.selection.objects, vec![chosen]);
    assert_eq!(st.active_layer, Some(front));
    assert_eq!(undo_steps(&s), before + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(children(&s, front).len(), 1);
    assert_eq!(children(&s, back).len(), 2);
    assert_eq!(children(&s, holder).len(), 1);
    let _ = std::fs::remove_dir_all(base);
}

/// Writes the active document of `s` to `file` as a VectorCraft document.
fn write_native(s: &mut Session, file: &Path) {
    let native = s.execute("document.serialize", &json!({"format": "vectorcraft"})).unwrap();
    std::fs::write(file, vectorcraft_format::base64_decode(native["dataBase64"].as_str().unwrap()).unwrap()).unwrap();
}

/// A native document's first artboard comes in clipped to it, with the swatch and the symbol its art
/// uses, as File › Place embeds one.
#[test]
fn create_from_file_takes_the_first_artboard_with_its_swatches_and_symbols() {
    let base = folder("group-from-native");
    let mut src = Session::new();
    src.execute("file.new", &json!({"width": 100, "height": 50, "artboards": 2})).unwrap();
    src.execute("swatch.new", &json!({"name": "Brand", "color": "#ff0000", "global": true})).unwrap();
    rect(&mut src, 10.0);
    src.execute("paint.setFill", &json!({"swatch": "Brand"})).unwrap();
    rect(&mut src, 40.0);
    src.execute("symbol.new", &json!({"name": "Star"})).unwrap();
    let second = src.active().unwrap().doc.artboards[1].rect;
    rect(&mut src, second.x0 + 5.0);
    let file = base.join("main/two.vectorcraft");
    write_native(&mut src, &file);
    let mut s = session();
    let out = log(
        &mut s,
        &base,
        &format!("var g = app.activeDocument.groupItems.createFromFile(new File('{}')); vc.log([g.typename, g.clipped]);", js_path(&file)),
    );
    assert_eq!(out, vec![json!(["GroupItem", true])]);
    let st = s.active().unwrap();
    let group = st.doc.layers[0].children().unwrap().last().unwrap();
    // The clipping path, then the first artboard's two objects.
    assert_eq!(group.children().unwrap().len(), 3);
    let frame = group.children().unwrap()[0].geometric_bounds().unwrap();
    assert!((frame.width() - 100.0).abs() < 1e-6 && (frame.height() - 50.0).abs() < 1e-6, "{frame:?}");
    assert!(st.doc.swatch("Brand").is_some());
    assert!(st.doc.symbols.iter().any(|x| x.name == "Star"));
    assert_eq!(undo_steps(&s), 1);
    let _ = std::fs::remove_dir_all(base);
}

/// An HP-GL plot comes in with the art of each page in its own place and no clipping path, as
/// `file.place` places one, also when nothing is drawn before its first page advance.
#[test]
fn create_from_file_brings_in_every_page_of_a_plot() {
    let base = folder("group-from-plot");
    let plot = base.join("main/pages.plt");
    for start in ["IN;SP1;", "IN;SP1;PG;"] {
        std::fs::write(&plot, format!("{start}PA0,0;PD1016,0;PU;PG;PA0,0;PD0,1016;PU;")).unwrap();
        let mut s = session();
        let out = log(
            &mut s,
            &base,
            &format!(
                "var g = app.activeDocument.groupItems.createFromFile(new File('{}')); vc.log([g.typename, g.clipped, g.pathItems.length]);",
                js_path(&plot)
            ),
        );
        assert_eq!(out, vec![json!(["GroupItem", false, 2])], "{start}");
        let st = s.active().unwrap();
        let group = st.doc.layers[0].children().unwrap().last().unwrap();
        let pages: Vec<_> = group.children().unwrap().iter().map(|n| n.geometric_bounds().unwrap()).collect();
        // An inch across on the first page, an inch down on the second, which lies to its right.
        assert!((pages[0].width() - 72.0).abs() < 1e-6 && (pages[1].height() - 72.0).abs() < 1e-6, "{start}: {pages:?}");
        assert!(pages[1].x0 > pages[0].x1, "{start}: {pages:?}");
    }
    let _ = std::fs::remove_dir_all(base);
}

/// An image, a text file and a file whose first artboard shows no art are refused, as are a value that
/// is no `File`, a missing file and one the script may not read. The document stays as it was, the id
/// it gives next included.
#[test]
fn create_from_file_refuses_a_file_without_vector_art_and_leaves_the_document_unchanged() {
    let base = folder("group-refused");
    let main = base.join("main");
    std::fs::write(main.join("a.png"), gray_png(4, 4)).unwrap();
    std::fs::write(main.join("notes.txt"), "hello").unwrap();
    std::fs::write(main.join("empty.svg"), r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"/>"#).unwrap();
    std::fs::write(base.join("outside/b.svg"), TWO_RECTS).unwrap();
    // Art on the second artboard only, then hidden art on the first one as well.
    let mut src = Session::new();
    src.execute("file.new", &json!({"width": 100, "height": 50, "artboards": 2})).unwrap();
    let second = src.active().unwrap().doc.artboards[1].rect;
    rect(&mut src, second.x0 + 5.0);
    write_native(&mut src, &main.join("blank.vectorcraft"));
    let hidden = rect(&mut src, 10.0);
    src.execute("object.hide", &json!({"ids": [hidden.0]})).unwrap();
    write_native(&mut src, &main.join("hidden.vectorcraft"));
    // A page whose only art is an image of more pixels than the reader takes, which it leaves out.
    let resources = format!("/XObject << /Im0 {} 0 R >>", first_extra(1));
    let page = PdfPage { resources, ..PdfPage::new(100.0, 50.0, "q 100 0 0 50 0 0 cm /Im0 Do Q") };
    let image = "<< /Type /XObject /Subtype /Image /Width 32768 /Height 32769 /ColorSpace /DeviceGray /BitsPerComponent 8 \
                 /Filter /ASCIIHexDecode /Length 3 >>\nstream\n00>\nendstream";
    std::fs::write(main.join("skipped.pdf"), pdf_with(&[page], &[image], None)).unwrap();
    let mut s = session();
    let keep = rect(&mut s, 10.0);
    s.execute("select.set", &json!({"ids": [keep.0]})).unwrap();
    let (doc, steps) = (s.active().unwrap().doc.clone(), undo_steps(&s));
    let file = |p: PathBuf| format!("new File('{}')", js_path(&p));
    let cases = [
        ("'a.svg'".to_string(), "imageFile must be a File"),
        (String::new(), "imageFile must be a File"),
        (file(main.join("none.svg")), "does not exist"),
        (file(base.join("outside/b.svg")), "Script file access denied"),
        (file(main.join("a.png")), "The file is not vector art"),
        (file(main.join("notes.txt")), "The file is not vector art"),
        (file(main.join("empty.svg")), "has no art to place"),
        (file(main.join("blank.vectorcraft")), "the first page or artboard of `blank.vectorcraft` has no art to place"),
        (file(main.join("hidden.vectorcraft")), "the first page or artboard of `hidden.vectorcraft` has no art to place"),
        (file(main.join("skipped.pdf")), "an image could not be decoded and was skipped"),
    ];
    for (value, message) in cases {
        let text = format!("try {{ app.activeDocument.groupItems.createFromFile({value}); vc.log('made'); }} catch (e) {{ vc.log(e.message); }}");
        let out = log(&mut s, &base, &text);
        assert_eq!(out.len(), 1, "{value}: {out:?}");
        assert!(out[0].as_str().unwrap().contains(message), "{value}: {out:?}");
        let st = s.active().unwrap();
        assert!(st.doc == doc, "{value}: the document changed");
        assert_eq!(st.selection.objects, vec![keep], "{value}");
        assert_eq!(undo_steps(&s), steps, "{value}");
    }
    let _ = std::fs::remove_dir_all(base);
}

/// A group on a locked artboard takes no group, as with `groupItems.add()`.
#[test]
fn create_from_file_refuses_a_group_on_a_locked_artboard() {
    let base = folder("group-locked-artboard");
    let svg = base.join("main/art.svg");
    std::fs::write(&svg, TWO_RECTS).unwrap();
    let mut s = session();
    let inner = rect(&mut s, 10.0);
    s.execute("select.set", &json!({"ids": [inner.0]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 0, "locked": true})).unwrap();
    let doc = s.active().unwrap().doc.clone();
    let out = log(
        &mut s,
        &base,
        &format!(
            "var g = app.activeDocument.groupItems[0].groupItems;\
             try {{ g.createFromFile(new File('{}')); vc.log('made'); }} catch (e) {{ vc.log(e.message); }}",
            js_path(&svg)
        ),
    );
    assert_eq!(out.len(), 1, "{out:?}");
    assert!(out[0].as_str().unwrap().contains("the layer or group is hidden or locked"), "{out:?}");
    assert!(s.active().unwrap().doc == doc, "the document changed");
    let _ = std::fs::remove_dir_all(base);
}

/// A locked layer and a Live Paint group take no group, and the document stays as it was.
#[test]
fn create_from_file_refuses_a_container_that_takes_no_groups() {
    let base = folder("group-container");
    let svg = base.join("main/art.svg");
    std::fs::write(&svg, TWO_RECTS).unwrap();
    let mut s = session();
    let back = s.active().unwrap().doc.layers[0].id;
    let line = made(&mut s, "shape.line", json!({"x1": 0, "y1": 0, "x2": 100, "y2": 0}));
    s.execute("livePaint.make", &json!({"ids": [line.0]})).unwrap();
    let locked = made(&mut s, "layer.new", json!({}));
    s.execute("layer.setProps", &json!({"id": locked.0, "locked": true})).unwrap();
    s.execute("layer.setCurrent", &json!({"id": back.0})).unwrap();
    let (doc, steps) = (s.active().unwrap().doc.clone(), undo_steps(&s));
    for (collection, message) in [
        ("d.layers[0].groupItems", "the layer or group is hidden or locked"),
        ("d.layers[1].groupItems[0].groupItems", "a Live Paint group, which takes paths with Live Paint › Merge"),
    ] {
        let out = log(
            &mut s,
            &base,
            &format!(
                "var d = app.activeDocument; try {{ {collection}.createFromFile(new File('{}')); vc.log('made'); }} catch (e) {{ vc.log(e.message); }}",
                js_path(&svg)
            ),
        );
        assert_eq!(out.len(), 1, "{collection}: {out:?}");
        assert!(out[0].as_str().unwrap().contains(message), "{collection}: {out:?}");
        assert!(s.active().unwrap().doc == doc, "{collection}: the document changed");
        assert_eq!(undo_steps(&s), steps, "{collection}");
    }
    let _ = std::fs::remove_dir_all(base);
}

/// While an Objects on Path group is isolated, the art a script places on a layer does not join the
/// group's path, the group stays isolated, and the run's commands give the same document again, also
/// when the script caught the errors of files that are refused.
#[test]
fn create_from_file_places_on_the_layer_while_a_group_is_isolated() {
    let base = folder("group-isolated");
    let (svg, png, blank) = (base.join("main/art.svg"), base.join("main/a.png"), base.join("main/blank.vectorcraft"));
    std::fs::write(&svg, TWO_RECTS).unwrap();
    std::fs::write(&png, gray_png(4, 4)).unwrap();
    write_native(&mut session(), &blank);
    let setup = || {
        let mut s = session();
        let path = made(&mut s, "shape.ellipse", json!({"x": 10, "y": 10, "width": 100, "height": 60}));
        let (a, b) = (rect(&mut s, 20.0), rect(&mut s, 50.0));
        let on_path = made(&mut s, "object.objectsOnPath.attach", json!({"path": path.0, "ids": [a.0, b.0]}));
        s.execute("object.isolate", &json!({"id": on_path.0})).unwrap();
        (s, on_path)
    };
    let (mut s, on_path) = setup();
    let layer = s.active().unwrap().doc.layers[0].id;
    let members = s.active().unwrap().doc.node(on_path).unwrap().clone();
    let start = s.journal.len();
    let out = log(
        &mut s,
        &base,
        &format!(
            "var g = app.activeDocument.groupItems, files = ['{}', '{}', '{}'];\
             for (var i = 0; i < files.length; i++) try {{ g.createFromFile(new File(files[i])); vc.log('made'); }} catch (e) {{ vc.log(e.message); }}",
            js_path(&png),
            js_path(&blank),
            js_path(&svg)
        ),
    );
    assert_eq!(out.len(), 3, "{out:?}");
    assert_eq!(out[0], json!("The file is not vector art"));
    assert!(out[1].as_str().unwrap().contains("has no art to place"), "{out:?}");
    assert_eq!(out[2], json!("made"));
    let st = s.active().unwrap();
    assert_eq!(st.isolation, Some(on_path));
    assert!(*st.doc.node(on_path).unwrap() == members, "the isolated group changed");
    let (group, name) = children(&s, layer).pop().unwrap();
    assert_eq!(name.as_deref(), Some("art.svg"));
    let b = st.doc.node(group).unwrap().geometric_bounds().unwrap();
    assert!((b.x0 - 180.0).abs() < 1e-6 && (b.y0 - 140.0).abs() < 1e-6, "{b:?}");
    assert!((b.width() - 40.0).abs() < 1e-6 && (b.height() - 20.0).abs() < 1e-6, "{b:?}");
    let (mut replay, _) = setup();
    for (id, params) in s.journal.since(start) {
        replay.replay(id, params).unwrap();
    }
    assert_eq!(format!("{:?}", replay.active().unwrap().doc.layers), format!("{:?}", st.doc.layers));
    assert_eq!(replay.active().unwrap().isolation, st.isolation);
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn a_plain_object_shaped_like_a_file_is_not_one() {
    let base = folder("forged");
    std::fs::write(base.join("outside/b.png"), gray_png(4, 4)).unwrap();
    let mut s = session();
    let forged = js_path(&base.join("outside/b.png"));
    let e = failure(&mut s, &base, &format!("var f = {{}}; f['\\u0000fileRef'] = '{forged}'; app.activeDocument.placedItems.add().file = f;"));
    assert!(e.contains("not plain data"), "{e}");
    assert!(images(&s).is_empty());
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn a_forged_or_altered_file_does_not_change_the_path() {
    let base = folder("forged-proto");
    let (a, b, c) = (base.join("main").join("a.png"), base.join("main/b.png"), base.join("outside/c.png"));
    std::fs::write(&a, gray_png(10, 10)).unwrap();
    std::fs::write(&b, gray_png(20, 10)).unwrap();
    std::fs::write(&c, gray_png(30, 10)).unwrap();
    let mut s = session();
    let forged = js_path(&c);
    let make = format!(
        "var f = Object.create(File.prototype); f.__vcPath = '{forged}';\
         Object.defineProperty(f, 'fsName', {{value: '{forged}', enumerable: true}});\
         Object.defineProperty(f, 'path', {{value: '{forged}', enumerable: true}});"
    );
    for target in ["app.activeDocument.placedItems.add().file = f;", "app.activeDocument.placedItems[0].relink(f);"] {
        if target.contains("relink") {
            place(&mut s, &a, true);
        }
        let e = failure(&mut s, &base, &format!("{make} {target}"));
        assert!(e.contains("must be a File") && !e.contains("c.png"), "{target}: {e}");
    }
    let id = images(&s)[0].0;
    assert_eq!(images(&s), vec![(id, Some(a.to_string_lossy().into_owned()))]);
    let alter = format!(
        "f.__vcPath = '{forged}'; Object.defineProperty(f, '__vcPath', {{value: '{forged}'}});\
         Object.defineProperty(f, 'fsName', {{value: '{forged}', enumerable: true}});"
    );
    let out = log(
        &mut s,
        &base,
        &format!(
            "var f = new File('{}'); {alter} var p = app.activeDocument.placedItems.add(); p.file = f; vc.log(p.file.name);\
             f = new File('{}'); {alter} p.relink(f); vc.log(p.file.name);",
            js_path(&b),
            js_path(&a)
        ),
    );
    assert_eq!(out, vec![json!("b.png"), json!("a.png")]);
    let paths: Vec<_> = images(&s).into_iter().map(|(_, p)| p).collect();
    assert_eq!(paths.len(), 2);
    assert!(paths.iter().all(|p| p.as_deref().map(Path::new) == Some(a.as_path())), "{paths:?}");
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn a_placed_items_add_result_is_a_relative_object() {
    let base = folder("relative");
    let (a, b) = (base.join("main/a.png"), base.join("main/b.png"));
    std::fs::write(&a, gray_png(10, 10)).unwrap();
    std::fs::write(&b, gray_png(20, 10)).unwrap();
    let mut s = session();
    let first = place(&mut s, &a, true);
    let out = log(
        &mut s,
        &base,
        &format!(
            "var d = app.activeDocument, q = d.placedItems[0], p = d.placedItems.add(), m = '';\
             try {{ q.move(p, ElementPlacement.PLACEBEFORE); }} catch (e) {{ m = e.message; }} vc.log(m);\
             p.file = new File('{}'); q.move(p, ElementPlacement.PLACEBEFORE);",
            js_path(&b)
        ),
    );
    assert_eq!(out, vec![json!("PlacedItem.file is required")]);
    let order: Vec<NodeId> = images(&s).into_iter().map(|(id, _)| id).collect();
    assert_eq!(order.len(), 2);
    assert_eq!(order[1], first, "{order:?}");
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn a_file_that_is_not_an_image_is_refused_before_placing() {
    let base = folder("text");
    let notes = base.join("main/notes.txt");
    std::fs::write(&notes, "hello").unwrap();
    let mut s = session();
    let out = log(
        &mut s,
        &base,
        &format!("try {{ app.activeDocument.placedItems.add().file = new File('{}'); }} catch (e) {{ vc.log(e.message); }}", js_path(&notes)),
    );
    assert_eq!(out, vec![json!("The file is not an image")]);
    assert_eq!(s.active().unwrap().doc.layers[0].children().map_or(0, |c| c.len()), 0);
    assert_eq!(undo_steps(&s), 0);
    let _ = std::fs::remove_dir_all(base);
}

/// How many times the engine read the file at `path` on this thread since the last call.
#[cfg(not(target_arch = "wasm32"))]
fn reads_of(path: &Path) -> usize {
    crate::cmd::fileio::FILES_READ.with(|r| r.take().iter().filter(|p| crate::cmd::findfiles::same_path(Path::new(p), path)).count())
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn placing_or_relinking_from_a_script_reads_the_file_once() {
    let base = folder("read-once");
    let (a, b) = (base.join("main/a.png"), base.join("main/b.png"));
    std::fs::write(&a, gray_png(10, 10)).unwrap();
    std::fs::write(&b, gray_png(20, 10)).unwrap();
    let mut s = session();
    reads_of(&a);
    log(&mut s, &base, &format!("app.activeDocument.placedItems.add().file = new File('{}');", js_path(&a)));
    assert_eq!(reads_of(&a), 1, "placing reads the file once");
    log(&mut s, &base, &format!("app.activeDocument.placedItems[0].relink(new File('{}'));", js_path(&b)));
    assert_eq!(reads_of(&b), 1, "relinking reads the file once");
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn relinking_to_a_file_that_is_not_an_image_keeps_the_link() {
    let base = folder("relink-text");
    let (a, notes) = (base.join("main").join("a.png"), base.join("main/notes.txt"));
    std::fs::write(&a, gray_png(10, 10)).unwrap();
    std::fs::write(&notes, "hello").unwrap();
    let mut s = session();
    let id = place(&mut s, &a, true);
    let before = undo_steps(&s);
    let e = failure(&mut s, &base, &format!("app.activeDocument.placedItems[0].relink(new File('{}'));", js_path(&notes)));
    assert!(e.contains("The file is not an image") && !e.contains("notes.txt"), "{e}");
    assert_eq!(images(&s), vec![(id, Some(a.to_string_lossy().into_owned()))]);
    assert_eq!(undo_steps(&s), before);
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn placed_items_add_is_bounded() {
    let base = folder("pending");
    let mut s = session();
    let e = failure(&mut s, &base, "var p = app.activeDocument.placedItems; for (var i = 0; i < 1025; i++) p.add();");
    assert!(e.contains("at most 1024"), "{e}");
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn relink_denied_path_preserves_old_link() {
    let base = folder("relink");
    // The engine stores the path a script relinks to with the system's own separators, so each
    // name is joined separately.
    let (a, b, c) = (base.join("main").join("a.png"), base.join("main").join("b.png"), base.join("outside").join("c.png"));
    std::fs::write(&a, gray_png(10, 10)).unwrap();
    std::fs::write(&b, gray_png(20, 10)).unwrap();
    std::fs::write(&c, gray_png(30, 10)).unwrap();
    let mut s = session();
    let id = place(&mut s, &a, true);
    let e = failure(&mut s, &base, &format!("app.activeDocument.placedItems[0].relink(new File('{}'));", js_path(&c)));
    assert!(e.contains("Script file access denied") && !e.contains("c.png"), "{e}");
    assert_eq!(images(&s), vec![(id, Some(a.to_string_lossy().into_owned()))]);
    let before = undo_steps(&s);
    let out = log(&mut s, &base, &format!("var p = app.activeDocument.placedItems[0]; p.relink(new File('{}')); vc.log(p.file.name);", js_path(&b)));
    assert_eq!(out, vec![json!("b.png")]);
    assert_eq!(images(&s), vec![(id, Some(b.to_string_lossy().into_owned()))]);
    assert_eq!(undo_steps(&s), before + 1);
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn embed_reclassifies_and_stales_wrapper() {
    let base = folder("embed");
    let a = base.join("main/a.png");
    std::fs::write(&a, gray_png(10, 10)).unwrap();
    let mut s = session();
    let id = place(&mut s, &a, true);
    let out = log(
        &mut s,
        &base,
        "var d = app.activeDocument, p = d.placedItems[0]; p.embed(); var m = '';\
         try { p.name; } catch (e) { m = e.message; } vc.log(m);\
         vc.log(d.placedItems.length); var r = d.rasterItems[0]; vc.log(r.typename);\
         vc.log(r.embedded); vc.log(r.file); vc.log(r.status === RasterLinkState.NODATA); r.embedded = true;\
         try { r.embedded = false; } catch (e) { m = e.message; } vc.log(m);",
    );
    assert_eq!(out[..6], [json!("Stale page item"), json!(0), json!("RasterItem"), json!(true), json!(null), json!(true)]);
    assert!(out[6].as_str().unwrap().contains("cannot be linked"), "{out:?}");
    assert_eq!(images(&s), vec![(id, None)]);
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn embed_gives_raster_item_a_new_object() {
    let base = folder("embed-new");
    let a = base.join("main/a.png");
    std::fs::write(&a, gray_png(10, 10)).unwrap();
    let mut s = session();
    place(&mut s, &a, true);
    let out = log(
        &mut s,
        &base,
        "var d = app.activeDocument, p = d.placedItems[0], q = d.pageItems[0]; vc.log(p === q); p.embed();\
         var r = d.rasterItems[0]; vc.log(p === r); vc.log(r.typename); vc.log(d.pageItems[0] === r); var m = '';\
         try { p.name; } catch (e) { m = e.message; } vc.log(m);",
    );
    assert_eq!(out, vec![json!(true), json!(false), json!("RasterItem"), json!(true), json!("Stale page item")]);
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn missing_link_embed_reports_error() {
    let base = folder("missing");
    let a = base.join("main").join("a.png");
    std::fs::write(&a, gray_png(10, 10)).unwrap();
    let mut s = session();
    let id = place(&mut s, &a, true);
    std::fs::remove_file(&a).unwrap();
    let before = undo_steps(&s);
    let e = failure(&mut s, &base, "app.activeDocument.placedItems[0].embed();");
    assert!(e.contains("Linked image is missing"), "{e}");
    assert_eq!(images(&s), vec![(id, Some(a.to_string_lossy().into_owned()))]);
    assert_eq!(undo_steps(&s), before);
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn embed_keeps_an_exact_image_id_above_javascript_integer_precision() {
    let base = folder("embed-big-id");
    let png = base.join("main/a.png");
    std::fs::write(&png, gray_png(4, 4)).unwrap();
    let mut s = session();
    let big = (1u64 << 53) + 1;
    s.active_mut().unwrap().change_unsaved(|d| std::sync::Arc::make_mut(d).raise_next_id(big));
    let id = place(&mut s, &png, true);
    assert_eq!(id, NodeId(big));
    let out =
        log(&mut s, &base, "var d = app.activeDocument; d.placedItems[0].embed(); vc.log(d.placedItems.length); vc.log(d.rasterItems[0].embedded);");
    assert_eq!(out, [json!(0), json!(true)]);
    assert_eq!(images(&s), vec![(id, None)]);
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn raster_metadata_uses_encoded_header_not_rgb_fallback() {
    let base = folder("meta");
    let (g, c) = (base.join("main/g.png"), base.join("main/c.png"));
    std::fs::write(&g, gray_png(6, 4)).unwrap();
    std::fs::write(&c, super::links::png(3, 2, [10, 20, 30])).unwrap();
    let mut s = session();
    place(&mut s, &g, false);
    place(&mut s, &c, false);
    let out = log(
        &mut s,
        &base,
        "var r = app.activeDocument.rasterItems, t = [];\
         for (var i = 0; i < r.length; i++) t.push([r[i].imageColorSpace, r[i].channels, r[i].bitsPerChannel, r[i].transparent, r[i].colorizedGrayscale]);\
         vc.log(t); vc.log(r[1].boundingBox); vc.log(r[0].imageColorSpace === ImageColorSpace.RGB); var m = r[0].matrix; vc.log([m.typename, m.mValueA, m.mValueD]);",
    );
    // The collection lists the images topmost first, as `pageItems` does: the color image placed last comes first.
    assert_eq!(out[0], json!([["ImageColorSpace.RGB", 4, 8, true, false], ["ImageColorSpace.Grayscale", 1, 8, false, false]]));
    assert_eq!(out[1], json!([0, 4, 6, 0]));
    assert_eq!(out[2], json!(true));
    let m = out[3].as_array().unwrap();
    assert_eq!(m[0], json!("Matrix"));
    assert!(m[1].as_f64().unwrap() > 0.0 && m[2].as_f64().unwrap() < 0.0, "{m:?}");
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn image_matrix_assignment_transforms_the_image() {
    let base = folder("matrix");
    let g = base.join("main/g.png");
    std::fs::write(&g, gray_png(10, 20)).unwrap();
    let mut s = session();
    let id = place(&mut s, &g, false);
    let before = undo_steps(&s);
    let out = log(
        &mut s,
        &base,
        "var r = app.activeDocument.rasterItems[0], m = r.matrix;\
         m.mValueA = 0; m.mValueB = 2; m.mValueC = -3; m.mValueD = 0; m.mValueTX = 50; m.mValueTY = 60; r.matrix = m;\
         var n = r.matrix; vc.log([n.mValueA, n.mValueB, n.mValueC, n.mValueD, n.mValueTX, n.mValueTY]); r.matrix = n;",
    );
    let got: Vec<f64> = out[0].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
    for (g, w) in got.iter().zip([0.0, 2.0, -3.0, 0.0, 50.0, 60.0]) {
        assert!((g - w).abs() < 1e-6, "{got:?}");
    }
    let xf = match &s.active().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Image(im) => im.xf.as_coeffs(),
        _ => panic!("not an image"),
    };
    assert!((xf[1] + 2.0).abs() < 1e-6 && (xf[2] + 3.0).abs() < 1e-6, "{xf:?}");
    assert_eq!(undo_steps(&s), before + 1);
    log(&mut s, &base, "var r = app.activeDocument.rasterItems[0]; r.matrix = r.matrix;");
    assert_eq!(undo_steps(&s), before + 1);
    // A change smaller than 1e-9 to the linear part still counts.
    log(&mut s, &base, "var r = app.activeDocument.rasterItems[0], m = r.matrix; m.mValueB = m.mValueB * (1 + 1e-10); r.matrix = m;");
    assert_eq!(undo_steps(&s), before + 2);
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn a_tiny_matrix_change_still_transforms_the_image() {
    let base = folder("matrix-tiny");
    let g = base.join("main/g.png");
    std::fs::write(&g, gray_png(10, 20)).unwrap();
    let mut s = session();
    let id = place(&mut s, &g, false);
    let before = undo_steps(&s);
    let tx = |s: &Session| match &s.active().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Image(im) => im.xf.as_coeffs()[4],
        _ => panic!("not an image"),
    };
    let old = tx(&s);
    log(&mut s, &base, "var r = app.activeDocument.rasterItems[0], m = r.matrix; m.mValueTX = m.mValueTX + 5e-10; r.matrix = m;");
    assert_eq!(undo_steps(&s), before + 1);
    assert!(tx(&s) != old, "the image did not move");
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn a_stale_placed_item_is_not_a_relative_object() {
    let base = folder("stale-relative");
    let a = base.join("main/a.png");
    std::fs::write(&a, gray_png(4, 4)).unwrap();
    let mut s = session();
    place(&mut s, &a, true);
    place(&mut s, &a, true);
    place(&mut s, &a, true);
    let out = log(
        &mut s,
        &base,
        &format!(
            "var d = app.activeDocument, p = d.placedItems[0], q = d.placedItems[1], r = d.placedItems[2], m = [];\
             r.move(q, ElementPlacement.PLACEBEFORE); m.push('live');\
             var n = d.placedItems.add(); n.file = new File('{}'); r.move(n, ElementPlacement.PLACEAFTER); m.push('added');\
             p.embed();\
             try {{ r.move(p, ElementPlacement.PLACEBEFORE); }} catch (e) {{ m.push(e.message); }}\
             try {{ r.duplicate(p, ElementPlacement.PLACEAFTER); }} catch (e) {{ m.push(e.message); }}\
             n.embed();\
             try {{ r.move(n, ElementPlacement.PLACEBEFORE); }} catch (e) {{ m.push(e.message); }}\
             try {{ r.duplicate(n, ElementPlacement.PLACEAFTER); }} catch (e) {{ m.push(e.message); }}\
             vc.log(m);",
            js_path(&a)
        ),
    );
    assert_eq!(out, vec![json!(["live", "added", "Stale page item", "Stale page item", "Stale page item", "Stale page item"])]);
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn image_matrix_refuses_locked_hidden_and_locked_artboard_images() {
    let base = folder("matrix-locks");
    let g = base.join("main/g.png");
    std::fs::write(&g, gray_png(10, 20)).unwrap();
    let mut s = session();
    let id = place(&mut s, &g, true);
    // A moved matrix and the matrix the image already has are refused alike.
    let sets = [
        "var p = app.activeDocument.placedItems[0], m = p.matrix; m.mValueTX = m.mValueTX + 5; p.matrix = m;",
        "var p = app.activeDocument.placedItems[0]; p.matrix = p.matrix;",
    ];
    let refused = |s: &mut Session, message: &str| {
        for set in sets {
            let (was, before) = (s.active().unwrap().doc.clone(), undo_steps(s));
            let e = failure(s, &base, set);
            assert!(e.contains(message), "{set}: {e}");
            assert_eq!(*s.active().unwrap().doc, *was, "{set}");
            assert_eq!(undo_steps(s), before, "{set}");
        }
    };
    for (field, set_to, message) in [("locked", true, "cannot transform locked objects"), ("visible", false, "cannot transform hidden objects")] {
        s.execute("object.setProps", &json!({"ids": [id.0], field: set_to})).unwrap();
        refused(&mut s, message);
        s.execute("object.setProps", &json!({"ids": [id.0], field: !set_to})).unwrap();
    }
    s.edit("Lock Artboard", |d, _| {
        d.artboards[0].locked = true;
        Ok(())
    })
    .unwrap();
    refused(&mut s, "cannot transform objects on a locked artboard");
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn image_matrix_refuses_bad_values_without_changing_the_image() {
    let base = folder("matrix-bad");
    let g = base.join("main/g.png");
    std::fs::write(&g, gray_png(10, 20)).unwrap();
    let mut s = session();
    let id = place(&mut s, &g, true);
    let xf = |s: &Session| match &s.active().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Image(im) => im.xf,
        _ => panic!("not an image"),
    };
    let (was, before) = (xf(&s), undo_steps(&s));
    let cases = [
        ("m.mValueA = NaN;", "mValueA is not a finite number"),
        ("m.mValueTY = -Infinity;", "mValueTY is not a finite number"),
        ("m.mValueB = '1';", "finite mValueB"),
        ("delete m.mValueTX;", "finite mValueTX"),
        ("m = 5;", "finite mValueA"),
        ("m.mValueA = 0; m.mValueD = 0;", "no area"),
        ("m.mValueA = 1e300;", "outside the canvas"),
        ("m.mValueTX = 9e6;", "outside the canvas"),
        ("m.mValueA = 1e6;", "outside the canvas"),
    ];
    for (change, message) in cases {
        let e = failure(&mut s, &base, &format!("var p = app.activeDocument.placedItems[0], m = p.matrix; {change} p.matrix = m;"));
        assert!(e.contains(message), "{change}: {e}");
        assert_eq!(xf(&s), was, "{change}");
        assert_eq!(undo_steps(&s), before, "{change}");
    }
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn image_file_getter_hides_out_of_scope_link() {
    let base = folder("hide");
    let b = base.join("outside/secret.png");
    std::fs::write(&b, gray_png(4, 4)).unwrap();
    let mut s = session();
    place(&mut s, &b, true);
    let e = failure(&mut s, &base, "vc.log(app.activeDocument.placedItems[0].file.fsName);");
    assert!(e.contains("Script file access denied") && !e.contains("secret"), "{e}");
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn image_file_getter_resolves_document_relative_and_fallback_paths() {
    let base = folder("resolved-file");
    let png = base.join("main/a.png");
    std::fs::write(&png, gray_png(4, 4)).unwrap();
    for (stored, relative) in [
        ("a.png".to_string(), None),
        (base.join("missing/a.png").to_string_lossy().into_owned(), None),
        (base.join("missing/old.png").to_string_lossy().into_owned(), Some("a.png".to_string())),
    ] {
        let mut s = session();
        let image = place(&mut s, &png, true);
        s.doc_mut().unwrap().path = Some(base.join("main/page.vectorcraft").to_string_lossy().into_owned());
        if relative.is_some() {
            s.doc_mut().unwrap().path = Some(base.join("main/saved/page.vectorcraft").to_string_lossy().into_owned());
            s.doc_mut().unwrap().links_from = Some(base.join("main/original.vectorcraft").to_string_lossy().into_owned());
        }
        s.edit("Set linked path", |d, _| {
            let NodeKind::Image(im) = &mut d.node_mut(image).unwrap().kind else { panic!("not an image") };
            im.link.as_mut().unwrap().path = stored.clone();
            im.link.as_mut().unwrap().relative = relative.clone();
            Ok(())
        })
        .unwrap();
        let out = log(&mut s, &base, &format!("vc.log(app.activeDocument.placedItems[0].file.fsName === new File('{}').fsName);", js_path(&png)));
        assert_eq!(out, [json!(true)], "{stored}");
    }
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn image_file_getter_hides_a_link_to_an_open_document_out_of_scope() {
    let base = folder("hidedoc");
    let b = base.join("outside/secret.png");
    std::fs::write(&b, gray_png(4, 4)).unwrap();
    let mut s = session();
    place(&mut s, &b, true);
    // The linked file is also the file of an open document, which the script's commands may read.
    s.doc_mut().unwrap().path = Some(b.to_string_lossy().into_owned());
    let e = failure(&mut s, &base, "vc.log(app.activeDocument.placedItems[0].file.fsName);");
    assert!(e.contains("Script file access denied") && !e.contains("secret"), "{e}");
    let _ = std::fs::remove_dir_all(base);
}

/// Assigning `file` or `matrix` checks the item before the value: an `add()` result with no file
/// throws `PlacedItem.file is required`, and one that was embedded throws `Stale page item`.
#[test]
fn assignments_check_the_item_before_the_value() {
    let base = folder("receiver");
    let a = base.join("main/a.png");
    std::fs::write(&a, gray_png(4, 4)).unwrap();
    let mut s = session();
    let out = log(
        &mut s,
        &base,
        &format!(
            "var d = app.activeDocument, n = d.placedItems.add(), p = d.placedItems.add(), m = [];\
             try {{ n.matrix = null; }} catch (e) {{ m.push(e.message); }}\
             p.file = new File('{0}'); p.embed();\
             try {{ p.file = new File('{0}'); }} catch (e) {{ m.push(e.message); }}\
             try {{ p.matrix = null; }} catch (e) {{ m.push(e.message); }}\
             try {{ d.rasterItems[0].matrix = null; }} catch (e) {{ m.push(e.name); }}\
             vc.log(m);",
            js_path(&a)
        ),
    );
    assert_eq!(out, vec![json!(["PlacedItem.file is required", "Stale page item", "Stale page item", "TypeError"])]);
    let _ = std::fs::remove_dir_all(base);
}

/// `removeAll()` deletes no image when one is on a locked artboard, in both collections.
#[test]
fn remove_all_keeps_images_on_a_locked_artboard() {
    let base = folder("locked-board");
    let a = base.join("main/a.png");
    std::fs::write(&a, gray_png(4, 4)).unwrap();
    let mut s = session();
    let linked = place(&mut s, &a, true);
    let embedded = place(&mut s, &a, false);
    let lock = |s: &mut Session, locked: bool| {
        s.edit("Lock Artboard", |d, _| {
            d.artboards[0].locked = locked;
            Ok(())
        })
        .unwrap();
    };
    lock(&mut s, true);
    let steps = undo_steps(&s);
    let e = failure(&mut s, &base, "app.activeDocument.placedItems.removeAll();");
    assert!(e.contains(&format!("cannot delete objects on a locked artboard: {}", linked.0)), "{e}");
    let e = failure(&mut s, &base, "app.activeDocument.rasterItems.removeAll();");
    assert!(e.contains(&format!("cannot delete objects on a locked artboard: {}", embedded.0)), "{e}");
    assert_eq!(images(&s).len(), 2);
    assert_eq!(undo_steps(&s), steps);
    lock(&mut s, false);
    let out = log(&mut s, &base, "var d = app.activeDocument; d.placedItems.removeAll(); d.rasterItems.removeAll(); vc.log(d.pageItems.length);");
    assert_eq!(out, vec![json!(0)]);
    let _ = std::fs::remove_dir_all(base);
}

/// `placedItems` and `rasterItems` read with a name give what `getByName` gives, the topmost image of
/// that name, and a name none of their images has throws as it does, read or assigned, and is not
/// `in` the collection. The text of a number that is not an array index is looked up as a name.
#[test]
fn image_collections_read_with_a_name_give_the_named_image() {
    let base = folder("by-name");
    let a = base.join("main/a.png");
    std::fs::write(&a, gray_png(4, 4)).unwrap();
    let mut s = session();
    for link in [true, false] {
        for _ in 0..4 {
            place(&mut s, &a, link);
        }
    }
    let steps = undo_steps(&s);
    for (list, other) in [("placedItems", "rasterItems"), ("rasterItems", "placedItems")] {
        let out = log(
            &mut s,
            &base,
            &format!(
                "var d = app.activeDocument, c = d.{list}, odd = 'a \"b\"/\\u00fc #1', m = [];\
                 c[0].name = 'Twin'; c[1].name = 'Twin'; c[2].name = '-1'; c[3].name = odd; d.{other}[0].name = 'Other';\
                 vc.log([c['Twin'] === c[0], c['Twin'] === c.getByName('Twin'), c[odd] === c[3], c['-1'] === c[2], c['1'] === c[1]]);\
                 vc.log([odd in c, '-1' in c, 'Other' in c, '' in c, '1.5' in c, c['1.5'] === undefined, c[4] === undefined]);\
                 try {{ c['Other']; }} catch (e) {{ m.push(e.message); }}\
                 try {{ c['']; }} catch (e) {{ m.push(e.message); }}\
                 try {{ c['Other'] = 1; }} catch (e) {{ m.push(e.message); }}\
                 vc.log(m);"
            ),
        );
        assert_eq!(
            out,
            [
                json!([true, true, true, true, true]),
                json!([true, true, false, false, false, true, true]),
                json!(["Not found", "Not found", "Not found"])
            ],
            "{list}"
        );
    }
    assert_eq!(undo_steps(&s), steps + 2);
    let _ = std::fs::remove_dir_all(base);
}

/// The group made of `first`, at its bottom, and `above`.
fn group_of(s: &mut Session, first: NodeId, above: NodeId) -> NodeId {
    s.execute("select.set", &json!({"ids": [first.0, above.0]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    let d = &s.active().unwrap().doc;
    let g = d.parent_of(first).unwrap();
    assert_eq!(d.node(g).unwrap().children().unwrap().iter().map(|n| n.id).collect::<Vec<_>>(), [first, above]);
    g
}

/// `removeAll()` on images releases the mask of a clip group whose clipping path is one of them, so
/// the art above it is not made the clipping path.
#[test]
fn remove_all_images_releases_the_mask_of_a_clipping_image() {
    let base = folder("clipping-image");
    let a = base.join("main/a.png");
    std::fs::write(&a, gray_png(4, 4)).unwrap();
    for (link, list) in [(true, "placedItems"), (false, "rasterItems")] {
        let mut s = session();
        let mask = place(&mut s, &a, link);
        let art = NodeId(s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
        let g = group_of(&mut s, mask, art);
        s.edit("Clip", |d, _| {
            d.node_mut(g).unwrap().set_clips(true);
            Ok(())
        })
        .unwrap();
        let steps = undo_steps(&s);
        log(&mut s, &base, &format!("app.activeDocument.{list}.removeAll();"));
        let group = s.active().unwrap().doc.node(g).unwrap();
        assert!(!group.clips(), "{list}");
        assert_eq!(group.children().unwrap().iter().map(|n| n.id).collect::<Vec<_>>(), [art], "{list}");
        assert_eq!(undo_steps(&s), steps + 1, "{list}");
    }
    let _ = std::fs::remove_dir_all(base);
}

/// `removeAll()` on images and on symbol instances refuses to leave an image first in an ordinary
/// group named as a tracing.
#[test]
fn remove_all_images_or_instances_makes_no_tracing() {
    let base = folder("remove-all-names");
    let a = base.join("main/a.png");
    std::fs::write(&a, gray_png(4, 4)).unwrap();
    for list in ["rasterItems", "symbolItems"] {
        let mut s = session();
        let first = if list == "rasterItems" {
            place(&mut s, &a, false)
        } else {
            s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
            s.execute("symbol.new", &json!({"name": "Mark"})).unwrap();
            NodeId(s.execute("symbol.place", &json!({"name": "Mark", "x": 100, "y": 100})).unwrap()["id"].as_u64().unwrap())
        };
        let above = place(&mut s, &a, true);
        let g = group_of(&mut s, first, above);
        // An unclipped group of that name with an image first is a tracing already, so the embedded
        // image is a clipping path instead.
        s.edit("Name", |d, _| {
            let group = d.node_mut(g).unwrap();
            group.name = Some("Image Trace".into());
            group.set_clips(list == "rasterItems");
            Ok(())
        })
        .unwrap();
        let (before, steps) = (vectorcraft_format::save(&s.active().unwrap().doc, false), undo_steps(&s));
        let e = failure(&mut s, &base, &format!("app.activeDocument.{list}.removeAll();"));
        assert!(e.contains("Only Image Trace can make a tracing"), "{list}: {e}");
        assert_eq!(vectorcraft_format::save(&s.active().unwrap().doc, false), before, "{list}");
        assert_eq!(undo_steps(&s), steps, "{list}");
    }
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn stale_and_foreign_placed_items_are_refused() {
    let base = folder("stale");
    let a = base.join("main/a.png");
    std::fs::write(&a, gray_png(4, 4)).unwrap();
    let mut s = session();
    let id = place(&mut s, &a, true);
    place(&mut s, &a, false);
    let out = log(
        &mut s,
        &base,
        "var p = app.activeDocument.placedItems[0], m = []; p.remove();\
         try { p.relink(null); } catch (e) { m.push(e.message); }\
         var g = Object.getOwnPropertyDescriptor(RasterItem.prototype, 'embedded').get;\
         try { g.call(1); } catch (e) { m.push(e.name); }\
         m.push(g.call(app.activeDocument.rasterItems[0]));\
         try { PlacedItem.prototype.embed.call(app.activeDocument); } catch (e) { m.push(e.message); }\
         vc.log(m);",
    );
    assert_eq!(out, vec![json!(["Stale page item", "TypeError", true, "this is not a PlacedItem"])]);
    assert!(s.active().unwrap().doc.node(id).is_none());
    let _ = std::fs::remove_dir_all(base);
}

/// A document in color mode `mode` with an embedded 2 × 1 image of `blob`.
fn with_image(mode: &str, blob: vectorcraft_doc::ImageBlob) -> (Session, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300, "colorMode": mode})).unwrap();
    let id = s
        .edit("Place", |d, _| {
            d.images.insert("pixels".into(), blob);
            let id = d.alloc_id();
            let im = vectorcraft_doc::ImageObject {
                key: "pixels".into(),
                width: 2,
                height: 1,
                xf: Default::default(),
                link: None,
                placement: Default::default(),
                pixels: None,
            };
            d.insert(d.default_layer(), 0, vectorcraft_doc::Node::new(id, NodeKind::Image(Box::new(im))))?;
            Ok(id)
        })
        .unwrap();
    (s, id)
}

/// A 2 × 1 PNG with `layout`'s channels, each sample mid gray.
fn png_of(layout: craft_image_codecs::ChannelLayout, channels: usize) -> vectorcraft_doc::ImageBlob {
    let img = craft_image_codecs::Image::from_raw(2, 1, layout, craft_image_codecs::SampleType::U8, vec![128; 2 * channels]).unwrap();
    vectorcraft_doc::ImageBlob::png(
        craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap(),
    )
}

fn gray_blob() -> vectorcraft_doc::ImageBlob {
    vectorcraft_doc::ImageBlob::png(gray_png(2, 1))
}

/// The color image `id` is drawn in.
fn colorize_of(s: &Session, id: NodeId) -> Option<vectorcraft_color::Paint> {
    s.active().unwrap().doc.node(id).unwrap().extras().colorize.as_deref().cloned()
}

/// How many `paint.setFill` commands the journal holds.
fn fills_run(s: &Session) -> usize {
    s.journal.iter().filter(|(id, _)| id == "paint.setFill").count()
}

/// The writes of one run share its undo step.
#[test]
fn colorize_and_overprint_in_one_run_make_one_undo_step() {
    let base = folder("color-one-run");
    let (mut s, id) = with_image("rgb", gray_blob());
    let before = undo_steps(&s);
    log(&mut s, &base, "var r = app.activeDocument.rasterItems[0], c = new RGBColor(); c.red = 255; r.colorize(c); r.overprint = true;");
    assert!(colorize_of(&s, id).is_some());
    assert!(s.active().unwrap().doc.node(id).unwrap().colorize_overprints());
    assert_eq!(undo_steps(&s), before + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(colorize_of(&s, id), None);
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn colorize_draws_a_gray_image_in_the_color_in_one_undo_step() {
    use vectorcraft_color::{Color, Paint};
    let base = folder("colorize");
    let (mut s, id) = with_image("rgb", gray_blob());
    let (before, new_art, recent) = (undo_steps(&s), s.paint.fill.clone(), s.recent_colors.clone());
    let red = "var r = app.activeDocument.rasterItems[0], c = new RGBColor(); c.red = 255;";
    let out = log(&mut s, &base, &format!("{red} vc.log(r.colorizedGrayscale); vc.log(r.colorize(c) === undefined); vc.log(r.colorizedGrayscale);"));
    assert_eq!(out, [json!(false), json!(true), json!(true)]);
    assert_eq!(colorize_of(&s, id), Some(Paint::solid(Color::Rgb { r: 1.0, g: 0.0, b: 0.0 })));
    assert_eq!(undo_steps(&s), before + 1);
    assert_eq!((s.paint.fill.clone(), s.recent_colors.clone()), (new_art, recent), "the paint for new art stays");

    // The color the image has records nothing and runs no command.
    assert_eq!(fills_run(&s), 1);
    log(&mut s, &base, &format!("{red} r.colorize(c);"));
    assert_eq!(undo_steps(&s), before + 1);
    assert_eq!(fills_run(&s), 1);

    log(&mut s, &base, "var c = new CMYKColor(); c.magenta = 100; app.activeDocument.rasterItems[0].colorize(c);");
    assert_eq!(colorize_of(&s, id), Some(Paint::solid(Color::Cmyk { c: 0.0, m: 1.0, y: 0.0, k: 0.0 })));
    assert_eq!(undo_steps(&s), before + 2);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(colorize_of(&s, id), Some(Paint::solid(Color::Rgb { r: 1.0, g: 0.0, b: 0.0 })));
    let _ = std::fs::remove_dir_all(base);
}

/// An RGB color is stored as CMYK in a CMYK document, and giving it again records nothing.
#[test]
fn colorize_with_an_rgb_color_in_a_cmyk_document_repeats_without_a_step() {
    use vectorcraft_color::{Color, Paint};
    let base = folder("colorize-cmyk");
    let (mut s, id) = with_image("cmyk", gray_blob());
    let before = undo_steps(&s);
    let text = "var c = new RGBColor(); c.red = 200; c.green = 30; c.blue = 60; app.activeDocument.rasterItems[0].colorize(c);";
    log(&mut s, &base, text);
    let first = colorize_of(&s, id);
    assert!(matches!(first, Some(Paint::Solid { color: Color::Cmyk { .. }, .. })), "{first:?}");
    assert_eq!(undo_steps(&s), before + 1);
    log(&mut s, &base, text);
    assert_eq!(colorize_of(&s, id), first);
    assert_eq!(undo_steps(&s), before + 1);
    assert_eq!(fills_run(&s), 1, "the second run runs no command");
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn colorize_refuses_other_colors_and_images_without_changing_them() {
    use craft_image_codecs::ChannelLayout;
    let base = folder("colorize-refused");
    let (mut s, id) = with_image("rgb", gray_blob());
    let before = undo_steps(&s);
    for color in ["new GrayColor()", "new LabColor()", "new NoColor()", "new SpotColor()", "new GradientColor()"] {
        let e = failure(&mut s, &base, &format!("app.activeDocument.rasterItems[0].colorize({color});"));
        assert!(e.contains("must be an RGBColor or a CMYKColor"), "{color}: {e}");
    }
    for (value, message) in [("5", "must be a color object"), ("", "must be a color object"), ("{typename: 'RGBColor', red: 300}", "from 0 to 255")] {
        let e = failure(&mut s, &base, &format!("app.activeDocument.rasterItems[0].colorize({value});"));
        assert!(e.contains(message), "{value}: {e}");
    }
    assert_eq!(colorize_of(&s, id), None);
    assert_eq!(undo_steps(&s), before);

    let red = "var c = new RGBColor(); c.red = 255; app.activeDocument.rasterItems[0].colorize(c);";
    for (blob, message) in [
        (png_of(ChannelLayout::Rgb, 3), "only a grayscale or 1-bit image can be colorized"),
        (png_of(ChannelLayout::GrayA, 2), "a process color can't colorize a grayscale image with transparency"),
    ] {
        let (mut s, id) = with_image("rgb", blob);
        let before = undo_steps(&s);
        let e = failure(&mut s, &base, red);
        assert!(e.contains(message), "{e}");
        assert_eq!(colorize_of(&s, id), None, "{message}");
        assert!(s.active().unwrap().doc.node(id).unwrap().appearance.items.is_empty(), "{message}: no fill was added");
        assert_eq!(undo_steps(&s), before, "{message}");
    }
    let _ = std::fs::remove_dir_all(base);
}

/// An image with an alpha channel takes black, which in a CMYK document is the black ink alone.
#[test]
fn colorize_takes_black_on_an_image_with_an_alpha_channel() {
    use vectorcraft_color::{Color, Paint};
    let base = folder("colorize-alpha");
    let rgb = ("rgb", "var c = new RGBColor();", Color::Rgb { r: 0.0, g: 0.0, b: 0.0 });
    let cmyk = ("cmyk", "var c = new CMYKColor(); c.black = 100;", Color::Cmyk { c: 0.0, m: 0.0, y: 0.0, k: 1.0 });
    for (mode, color, stored) in [rgb, cmyk] {
        let (mut s, id) = with_image(mode, png_of(craft_image_codecs::ChannelLayout::GrayA, 2));
        log(&mut s, &base, &format!("{color} app.activeDocument.rasterItems[0].colorize(c);"));
        assert_eq!(colorize_of(&s, id), Some(Paint::solid(stored)), "{mode}");
    }
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn raster_overprint_follows_the_color_of_a_colorized_image() {
    let base = folder("overprint");
    let (mut s, id) = with_image("rgb", gray_blob());
    let before = undo_steps(&s);
    let overprints = |s: &Session| s.active().unwrap().doc.node(id).unwrap().colorize_overprints();
    let set = |on: bool| format!("var r = app.activeDocument.rasterItems[0]; r.overprint = {on}; vc.log(r.overprint);");
    let e = failure(&mut s, &base, &set(true));
    assert!(e.contains("only a colorized grayscale image can overprint"), "{e}");
    assert_eq!(log(&mut s, &base, &set(false)), [json!(false)]);
    assert_eq!(undo_steps(&s), before);

    s.execute("paint.setFill", &json!({"ids": [id.0], "color": "#ff0000"})).unwrap();
    let before = undo_steps(&s);
    for (on, steps) in [(false, 0), (true, 1), (true, 1), (false, 2)] {
        assert_eq!(log(&mut s, &base, &set(on)), [json!(on)]);
        assert_eq!(overprints(&s), on);
        assert_eq!(undo_steps(&s), before + steps, "overprint = {on}");
    }
    let e = failure(&mut s, &base, "app.activeDocument.rasterItems[0].overprint = 1;");
    assert!(e.contains("overprint must be true or false"), "{e}");

    // A fill added to the image follows the property, and one that differs from the color reads false.
    let black = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
    let mut fill = vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(black));
    *fill.overprint_mut() = true;
    s.edit("Fill", |d, _| {
        d.node_mut(id).unwrap().appearance.items.push(fill);
        Ok(())
    })
    .unwrap();
    let fills = |s: &Session| s.active().unwrap().doc.node(id).unwrap().appearance.items.iter().map(|i| i.overprint()).collect::<Vec<_>>();
    let before = undo_steps(&s);
    assert_eq!(log(&mut s, &base, "vc.log(app.activeDocument.rasterItems[0].overprint);"), [json!(false)]);
    for (on, steps) in [(false, 1), (true, 2), (true, 2)] {
        assert_eq!(log(&mut s, &base, &set(on)), [json!(on)]);
        assert_eq!((overprints(&s), fills(&s)), (on, vec![on]), "overprint = {on}");
        assert_eq!(undo_steps(&s), before + steps, "overprint = {on}");
    }
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn colorize_and_overprint_refuse_a_locked_or_hidden_image() {
    let base = folder("color-locked");
    let (mut s, id) = with_image("rgb", gray_blob());
    s.execute("paint.setFill", &json!({"ids": [id.0], "color": "#ff0000"})).unwrap();
    let color = colorize_of(&s, id);
    let refused = |s: &mut Session, message: &str| {
        let before = undo_steps(s);
        for text in ["r.colorize(new CMYKColor());", "r.overprint = true;"] {
            let e = failure(s, &base, &format!("var r = app.activeDocument.rasterItems[0]; {text}"));
            assert!(e.contains(&format!("Cannot edit RasterItem {}", id.0)) && e.contains(message), "{text}: {e}");
        }
        // The color and the overprint the image has are not a change.
        log(s, &base, "var r = app.activeDocument.rasterItems[0], c = new RGBColor(); c.red = 255; r.colorize(c); r.overprint = false;");
        assert_eq!(colorize_of(s, id), color, "{message}");
        assert!(!s.active().unwrap().doc.node(id).unwrap().colorize_overprints(), "{message}");
        assert_eq!(undo_steps(s), before, "{message}");
    };
    for (field, set_to) in [("locked", true), ("visible", false)] {
        s.execute("object.setProps", &json!({"ids": [id.0], field: set_to})).unwrap();
        refused(&mut s, "is hidden or locked");
        s.execute("object.setProps", &json!({"ids": [id.0], field: !set_to})).unwrap();
    }
    s.edit("Lock Artboard", |d, _| {
        d.artboards[0].locked = true;
        Ok(())
    })
    .unwrap();
    refused(&mut s, "on a locked artboard");
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn colorants_name_the_inks_of_the_image() {
    use vectorcraft_doc::ImageBlob;
    use vectorcraft_doc::separated::{InkPlate, Separated};
    let base = folder("colorants");
    let plate = |name: &str, cmyk| InkPlate { name: name.into(), cmyk, data: vec![255, 0] };
    let plates = vec![plate("Harbor Blue", [1.0, 0.4, 0.0, 0.0]), plate("Black", [0.0, 0.0, 0.0, 1.0])];
    let separated = ImageBlob::separated_tiff(&Separated::new(2, 1, plates).unwrap(), None, &[]).unwrap();
    let cmyk = ImageBlob::cmyk_tiff(&vectorcraft_doc::cmyk::Inks { width: 2, height: 1, data: vec![0; 8] }).unwrap();
    let read = "vc.log(app.activeDocument.rasterItems[0].colorants);";
    for (blob, names) in [
        (separated, json!(["Harbor Blue", "Black"])),
        (cmyk, json!(["Cyan", "Magenta", "Yellow", "Black"])),
        (png_of(craft_image_codecs::ChannelLayout::Rgb, 3), json!([])),
        (gray_blob(), json!([])),
        // Its header is not read, so `channels` throws, but it has no inks to name.
        (ImageBlob::new("image/webp", b"RIFF\x0c\0\0\0WEBPVP8L\0\0\0\0".to_vec()), json!([])),
    ] {
        let (mut s, _) = with_image("cmyk", blob);
        assert_eq!(log(&mut s, &base, read), [names]);
    }

    // A colorized image names the spot swatch its color is linked to, and no ink for a process color.
    let (mut s, id) = with_image("cmyk", gray_blob());
    let ink = json!({"name": "Harbor Blue", "color": {"c": 100, "m": 40, "y": 0, "k": 0}, "spot": true});
    s.execute("swatch.new", &ink).unwrap();
    s.execute("paint.setFill", &json!({"ids": [id.0], "swatch": "Harbor Blue"})).unwrap();
    assert_eq!(log(&mut s, &base, read), [json!(["Harbor Blue"])]);
    s.execute("paint.setFill", &json!({"ids": [id.0], "color": {"c": 100, "m": 40, "y": 0, "k": 0}})).unwrap();
    assert_eq!(log(&mut s, &base, read), [json!([])]);
    // A global process swatch is linked to the color as a spot swatch is, and is not an ink.
    let global = json!({"name": "Dock Red", "color": {"c": 0, "m": 90, "y": 80, "k": 0}, "global": true});
    s.execute("swatch.new", &global).unwrap();
    s.execute("paint.setFill", &json!({"ids": [id.0], "swatch": "Dock Red"})).unwrap();
    let paint = colorize_of(&s, id);
    assert!(matches!(&paint, Some(vectorcraft_color::Paint::Solid { swatch: Some(name), .. }) if name == "Dock Red"), "{paint:?}");
    assert_eq!(log(&mut s, &base, read), [json!([])]);

    // Colorizing in the components of the linked swatch takes the link off once, and then changes nothing.
    s.execute("paint.setFill", &json!({"ids": [id.0], "swatch": "Harbor Blue"})).unwrap();
    let before = undo_steps(&s);
    let same = "var c = new CMYKColor(); c.cyan = 100; c.magenta = 40; app.activeDocument.rasterItems[0].colorize(c);";
    for _ in 0..2 {
        assert_eq!(log(&mut s, &base, &format!("{same} {read}")), [json!([])]);
        assert_eq!(colorize_of(&s, id), Some(vectorcraft_color::Paint::solid(vectorcraft_color::Color::Cmyk { c: 1.0, m: 0.4, y: 0.0, k: 0.0 })));
        assert_eq!(undo_steps(&s), before + 1);
    }
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn image_members_check_the_image_first() {
    let base = folder("later");
    let a = base.join("main/a.png");
    std::fs::write(&a, gray_png(4, 4)).unwrap();
    let mut s = session();
    place(&mut s, &a, true);
    let out = log(
        &mut s,
        &base,
        "var d = app.activeDocument, p = d.placedItems[0], n = d.placedItems.add(), m = [];\
         try { n.contentVariable; } catch (e) { m.push(e.message); }\
         p.embed(); try { p.contentVariable; } catch (e) { m.push(e.message); }\
         var r = d.rasterItems[0]; r.remove();\
         try { r.colorize(5); } catch (e) { m.push(e.message); }\
         try { r.overprint = 5; } catch (e) { m.push(e.message); }\
         try { r.colorants; } catch (e) { m.push(e.message); }\
         vc.log(m);",
    );
    let stale = "Stale page item";
    assert_eq!(out, vec![json!(["PlacedItem.file is required", stale, stale, stale, stale])]);
    let _ = std::fs::remove_dir_all(base);
}

/// The `file` of a `PlacedItems.add()` result with no file is null while its document is open, and
/// the item is stale once that document is closed.
#[test]
fn a_pending_placed_items_file_is_stale_once_its_document_closes() {
    let base = folder("pending-closed");
    let mut s = session();
    let out = log(
        &mut s,
        &base,
        "var p = app.activeDocument.placedItems.add(); vc.log(p.file); vc.run('file.close', {});\
         var m = ''; try { vc.log(p.file); } catch (e) { m = e.message; } vc.log(m);",
    );
    assert_eq!(out, vec![json!(null), json!("Stale page item")]);
    let _ = std::fs::remove_dir_all(base);
}

/// Assigning `file` binds the placed item to the image `file.place` made, by its exact id, also
/// for an id above 2^53, which a script number does not hold exactly.
#[test]
fn a_placed_items_file_binds_the_exact_id_of_the_image_placed() {
    let base = folder("big-id");
    let png = base.join("main/a.png");
    std::fs::write(&png, gray_png(4, 4)).unwrap();
    let mut s = session();
    let big = (1u64 << 53) + 1;
    s.active_mut().unwrap().change_unsaved(|d| std::sync::Arc::make_mut(d).raise_next_id(big));
    let out = log(
        &mut s,
        &base,
        &format!("var p = app.activeDocument.placedItems.add(); p.file = new File('{}'); vc.log(p.file.name); vc.log(p.width);", js_path(&png)),
    );
    assert_eq!(out, vec![json!("a.png"), json!(4)]);
    let imgs = images(&s);
    assert_eq!(imgs.len(), 1, "{imgs:?}");
    assert_eq!(imgs[0].0, NodeId(big));
    let _ = std::fs::remove_dir_all(base);
}

/// The `placedItems` and `rasterItems` of a layer and of a group list the images directly in them.
/// An item from their `placedItems.add()` goes on top of their contents when it gets its `file`,
/// and the current layer stays the same.
#[test]
fn a_layers_and_a_groups_placed_and_raster_items_are_the_images_directly_in_them() {
    let base = folder("scoped-lists");
    let (a, b) = (base.join("main/a.png"), base.join("main/b.png"));
    std::fs::write(&a, gray_png(4, 4)).unwrap();
    std::fs::write(&b, gray_png(6, 6)).unwrap();
    let mut s = session();
    let out = log(
        &mut s,
        &base,
        &format!(
            "var d = app.activeDocument, L = d.layers[0], g = L.groupItems.add(); L.pathItems.rectangle(100, 10, 20, 20);\
             var top = d.layers.add(); top.name = 'Top';\
             var p = L.placedItems.add(); vc.log(L.placedItems.length); p.file = new File('{}'); p.name = 'a';\
             var q = g.placedItems.add(); q.file = new File('{}');\
             vc.log([L.placedItems.length, g.placedItems.length, top.placedItems.length, d.placedItems.length]);\
             vc.log([L.pageItems[0] === p, g.pageItems[0] === q, p.parent.typename, q.parent.typename, d.activeLayer.name]);\
             var P = L.placedItems; vc.log([P.typename, P.parent.typename, g.placedItems.parent.typename]);\
             vc.log([P[0] === p, P[1] === undefined, P.index(0) === p, P.getByName('a') === p, P['a'] === p, 'b' in P]);\
             q.embed(); vc.log([g.placedItems.length, g.rasterItems.length, L.rasterItems.length, d.rasterItems.length]);\
             vc.log([g.rasterItems.typename, g.rasterItems[0].typename, g.rasterItems.parent.typename]);\
             P.removeAll(); vc.log([L.placedItems.length, g.rasterItems.length, L.pageItems.length]);\
             g.rasterItems.removeAll(); vc.log([d.rasterItems.length, g.pageItems.length, L.pageItems.length]);",
            js_path(&a),
            js_path(&b)
        ),
    );
    assert_eq!(out[..2], [json!(0), json!([1, 1, 0, 2])]);
    assert_eq!(out[2], json!([true, true, "Layer", "GroupItem", "Top"]));
    assert_eq!(out[3], json!(["PlacedItems", "Layer", "GroupItem"]));
    assert_eq!(out[4], json!([true, true, true, true, true, false]));
    assert_eq!(out[5..7], [json!([0, 1, 0, 1]), json!(["RasterItems", "RasterItem", "GroupItem"])]);
    // The layer keeps the rectangle and the group, and the group stays when it is empty.
    assert_eq!(out[7..], [json!([0, 1, 2]), json!([0, 0, 2])]);
    assert!(images(&s).is_empty());
    let _ = std::fs::remove_dir_all(base);
}

/// A PSD file with a clipping path, placed through a layer's and a group's `placedItems.add()`,
/// goes in as its whole clip group: the path still clips the image, and nothing is left elsewhere.
#[test]
fn a_clipped_file_placed_in_a_layer_or_group_keeps_its_clipping_path() {
    let base = folder("scoped-clipped");
    let psd = base.join("main/cut.psd");
    std::fs::write(&psd, crate::cmd::fileio::tests_psdread::clipped_psd()).unwrap();
    let mut s = session();
    let out = log(
        &mut s,
        &base,
        &format!(
            "var d = app.activeDocument, f = new File('{}'), L = d.layers[0], g = L.groupItems.add(), top = d.layers.add();\
             var p = g.placedItems.add(); p.file = f; var q = L.placedItems.add(); q.file = f;\
             vc.log([p.parent === g.pageItems[0], p.parent.clipped, p.parent.pageItems.length]);\
             vc.log([q.parent === L.pageItems[0], q.parent.clipped, q.parent.pageItems.length]);\
             vc.log([g.pageItems.length, L.pageItems.length, top.pageItems.length, d.placedItems.length]);",
            js_path(&psd)
        ),
    );
    assert_eq!(out, [json!([true, true, 2]), json!([true, true, 2]), json!([1, 2, 0, 2])]);
    let _ = std::fs::remove_dir_all(base);
}

/// An item from a layer's `placedItems.add()` places nothing while the layer is locked or hidden
/// or once it is deleted, nor for a file that is no image; it can take its file once the layer is
/// shown and unlocked.
#[test]
fn a_layers_placed_item_is_placed_only_while_the_layer_takes_art() {
    let base = folder("scoped-refused");
    let (png, notes) = (base.join("main/a.png"), base.join("main/notes.txt"));
    std::fs::write(&png, gray_png(4, 4)).unwrap();
    std::fs::write(&notes, "hello").unwrap();
    let mut s = session();
    let out = log(
        &mut s,
        &base,
        &format!(
            "var d = app.activeDocument, f = new File('{}'), first = d.layers[0], l = d.layers.add(), m = [];\
             d.activeLayer = first; first.name = 'First'; var p = l.placedItems.add(), q = l.placedItems.add();\
             l.locked = true; try {{ p.file = f; }} catch (e) {{ m.push(e.message); }}\
             try {{ l.placedItems.add(); }} catch (e) {{ m.push(e.message); }}\
             l.locked = false; l.visible = false; try {{ p.file = f; }} catch (e) {{ m.push(e.message); }}\
             l.visible = true; vc.log(m); vc.log(d.placedItems.length); m = '';\
             try {{ p.file = new File('{}'); }} catch (e) {{ m = e.message; }} vc.log([m !== '', d.pageItems.length, d.activeLayer.name]);\
             p.file = f; vc.log([l.placedItems.length, first.placedItems.length, d.activeLayer.name]);\
             l.remove(); m = ''; try {{ q.file = f; }} catch (e) {{ m = e.message; }} vc.log(m); vc.log(d.placedItems.length);\
             var g = first.groupItems.add(), t = g.placedItems.add(); g.name = 'Image Trace';\
             try {{ t.file = f; }} catch (e) {{ m = e.message; }} \
             vc.log([m.indexOf('Only Image Trace can make a tracing') >= 0, g.typename, g.pageItems.length]);",
            js_path(&png),
            js_path(&notes)
        ),
    );
    let says = "the layer or group is hidden or locked";
    assert_eq!(out[..2], [json!([says, says, says]), json!(0)]);
    assert_eq!(out[2..4], [json!([true, 0, "First"]), json!([1, 0, "First"])]);
    assert_eq!(out[4..6], [json!("Stale page item"), json!(0)]);
    // An image first in a group named as a tracing would make the group one.
    assert_eq!(out[6..], [json!([true, "GroupItem", 0])]);
    assert!(images(&s).is_empty());
    let _ = std::fs::remove_dir_all(base);
}

/// A `PlacedItem` that was embedded is stale as the relative object of `move`: the raster item
/// it became is named by a fresh wrapper.
#[test]
fn a_stale_placed_item_is_refused_as_the_relative_object_of_move() {
    let base = folder("stale-relative-move");
    let a = base.join("main/a.png");
    std::fs::write(&a, gray_png(4, 4)).unwrap();
    let mut s = session();
    place(&mut s, &a, true);
    let rect = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    let out = log(
        &mut s,
        &base,
        "var d = app.activeDocument, p = d.placedItems[0], x = null, m = '';\
         for (var i = 0; i < d.pageItems.length; i++) { if (d.pageItems[i].typename == 'PathItem') x = d.pageItems[i]; }\
         p.embed(); try { x.move(p, ElementPlacement.PLACEAFTER); } catch (e) { m = e.message; } vc.log(m);\
         x.move(d.rasterItems[0], ElementPlacement.PLACEAFTER); vc.log([d.pageItems[0].typename, d.pageItems[1].typename]);",
    );
    assert_eq!(out, vec![json!("Stale page item"), json!(["RasterItem", "PathItem"])]);
    assert!(s.active().unwrap().doc.node(NodeId(rect)).is_some());
    let _ = std::fs::remove_dir_all(base);
}
