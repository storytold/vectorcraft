//! DXF through the commands: `document.open` with the DXF options, `document.dxfInfo`,
//! File → Place of a drawing (fitted, centred or at its origin), the format table, binary files,
//! a drawing `document.export` wrote opened again, and the image files a drawing links to.

use craft_geom::Rect;
use serde_json::{Value, json};
use vectorcraft_doc::{Node, NodeKind};

use super::*;

include!("../../../../engine/src/tests/support/cmd/fileio/tests_dxfimport.rs");

fn b64(bytes: &[u8]) -> String {
    vectorcraft_format::base64_encode(bytes)
}

fn open(s: &mut Session, bytes: &[u8], extra: Value) -> crate::Result<Value> {
    let mut p = json!({"name": "plan.dxf", "dataBase64": b64(bytes)});
    if let (Some(p), Value::Object(e)) = (p.as_object_mut(), extra) {
        p.extend(e);
    }
    s.execute("document.open", &p)
}

fn layer_names(s: &Session) -> Vec<String> {
    s.doc().unwrap().doc.layers.iter().filter_map(|l| l.name.clone()).collect()
}

fn leaves(s: &Session) -> Vec<Node> {
    let mut out = vec![];
    s.doc().unwrap().doc.walk(|n| {
        if n.children().is_none() {
            out.push(n.clone());
        }
    });
    out
}

const MM: f64 = 72.0 / 25.4;

#[test]
fn document_open_warns_when_a_truncated_dxf_has_complete_tag_pairs() {
    let bytes = plan();
    let mut s = Session::new();
    let complete = open(&mut s, &bytes, json!({})).unwrap();
    assert_eq!(complete["warnings"], json!([]));
    let entity_count = leaves(&s).len();
    assert!(entity_count > 0);

    for suffix in [b"  0\nEOF\n".as_slice(), b"  0\nENDSEC\n  0\nEOF\n".as_slice()] {
        let truncated = bytes.strip_suffix(suffix).unwrap();
        let result = open(&mut s, truncated, json!({})).unwrap();
        assert_eq!(leaves(&s).len(), entity_count);
        assert_eq!(result["warnings"], json!(["the DXF end-of-file marker is missing: the drawing may be incomplete"]));
    }
}

#[test]
fn document_open_reads_a_dxf_drawing() {
    let mut s = Session::new();
    let r = open(&mut s, &plan(), json!({})).unwrap();
    assert_eq!((r["format"].as_str(), r["title"].as_str()), (Some("dxf"), Some("plan.dxf")));
    assert_eq!(layer_names(&s), ["Walls", "Notes"]);
    let st = s.doc().unwrap();
    // Millimetres at 1:1, the artboard the art's size.
    let board = st.doc.artboards[0].rect;
    assert!((board.width() - 200.0 * MM).abs() < 1e-6 && (board.height() - 100.0 * MM).abs() < 1e-6, "{board:?}");
    assert_eq!(st.doc.units, vectorcraft_doc::Unit::Millimeters);
    assert_eq!(st.doc.symbols.len(), 1, "the block is a symbol");
    assert_eq!(leaves(&s).iter().filter(|n| matches!(n.kind, NodeKind::SymbolInstance { .. })).count(), 2);
    assert!(st.doc.layers[1].locked, "Notes is locked");
    // Saving asks for a name: DXF opens as artwork, it isn't written back.
    assert!(st.path.is_none());
}

#[test]
fn document_open_takes_the_dxf_options() {
    let mut s = Session::new();
    open(&mut s, &plan(), json!({"dxf": {"fit": true, "mergeLayers": true}})).unwrap();
    assert_eq!(layer_names(&s), ["Layer 1"]);
    let board = s.doc().unwrap().doc.artboards[0].rect;
    assert_eq!((board.width(), board.height()), (792.0, 612.0), "fitted to a landscape letter page");
    open(&mut s, &plan(), json!({"dxf": {"unit": "cm", "scale": 1}})).unwrap();
    let board = s.doc().unwrap().doc.artboards[0].rect;
    assert!((board.width() - 200.0 * MM * 10.0).abs() < 1e-6, "1 cm = 1 unit: {board:?}");
    open(&mut s, &plan(), json!({"dxf": {"layout": "Layout1"}})).unwrap();
    assert_eq!(leaves(&s).len(), 1, "the paper layout's line");
    for bad in [json!({"dxf": {"unit": "furlong"}}), json!({"dxf": {"scale": 0}}), json!({"dxf": {"layout": "Sheet 9"}}), json!({"dxf": 3})] {
        assert!(open(&mut s, &plan(), bad.clone()).is_err(), "{bad}");
    }
}

#[test]
fn dxf_info_lists_layouts_layers_and_units() {
    let mut s = Session::new();
    let r = s.execute("document.dxfInfo", &json!({"dataBase64": b64(&plan())})).unwrap();
    assert_eq!(r["version"], "2000");
    assert_eq!(r["units"], "Millimeters");
    assert_eq!(r["layouts"], json!(["Model", "Layout1"]));
    assert_eq!(r["layers"], json!(["Walls", "Notes"]));
    assert_eq!((r["unit"].as_str(), r["scale"].as_f64()), (Some("Millimeters"), Some(1.0)));
}

#[test]
fn damaged_binary_dxf_says_so() {
    let mut s = Session::new();
    let mut bytes = vectorcraft_cad::import::BINARY_SENTINEL.to_vec();
    bytes.extend([0u8; 64]);
    let e = open(&mut s, &bytes, json!({})).unwrap_err().to_string();
    assert!(e.contains("binary DXF") && e.contains("damaged"), "{e}");
    let e = s.execute("document.dxfInfo", &json!({"dataBase64": b64(&bytes)})).unwrap_err().to_string();
    assert!(e.contains("binary DXF"), "{e}");
}

#[test]
fn dxf_is_readable_and_detected_by_content() {
    let f = format("dxf").unwrap();
    assert!(f.read && f.write);
    assert!(OPEN_EXTS.contains(&"dxf") && PLACE_EXTS.contains(&"dxf"));
    assert_eq!(detect("drawing.txt", &plan()).map(|f| f.id), Some("dxf"), "the content tells");
    let mut s = Session::new();
    let r = s.execute("document.formats", &json!({})).unwrap();
    assert!(r["readable"].as_array().unwrap().contains(&json!("dxf")));
}

/// A DXF drawing copied in a file manager pastes as its objects at 1:1, centred where the paste
/// puts it; data that isn't a DXF drawing, and a format `clipboard.importCad` doesn't read, are
/// refused.
#[test]
fn a_copied_dxf_drawing_pastes_as_its_objects() {
    use crate::cmd::clipboard::{BITMAP, DXF, PASTE_ORDER, TEXT, file_flavour};
    let dxf = plan();
    assert_eq!(file_flavour("plan.dxf", &dxf, &PASTE_ORDER), Some(DXF));
    assert_eq!(file_flavour("plan.txt", &dxf, &PASTE_ORDER), Some(DXF), "the content tells");
    assert_eq!(file_flavour("plan.dxf", &dxf, &[TEXT, BITMAP]), None, "not when only text or a bitmap is asked for");
    assert_eq!(file_flavour("plan.dxf", b"a note, not a drawing", &PASTE_ORDER), None, "by its bytes, not its name");
    let mut s = page();
    let r = s.execute("clipboard.importCad", &json!({"dataBase64": b64(&dxf), "format": "dxf"})).unwrap();
    assert!(r["count"].as_u64().is_some_and(|n| n > 0), "{r}");
    s.execute("edit.paste", &json!({"center": [300, 200]})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let pasted: Vec<_> = doc.layers.iter().flat_map(|l| l.children().into_iter().flatten()).collect();
    let b = pasted.iter().fold(None, |b, n| craft_geom::union_opt(b, n.geometric_bounds())).unwrap();
    assert!((b.width() - 200.0 * MM).abs() < 1e-6 && (b.height() - 100.0 * MM).abs() < 1e-6, "{b:?}");
    assert!((b.center().x - 300.0).abs() < 1e-6 && (b.center().y - 200.0).abs() < 1e-6, "{b:?}");
    let mut refused = |p: Value| s.execute("clipboard.importCad", &p).unwrap_err().to_string();
    let plot = b64(b"IN;SP1;PA0,0;PD100,0;");
    assert!(refused(json!({"dataBase64": plot, "format": "dxf"})).contains("isn't a DXF drawing"));
    assert!(refused(json!({"dataBase64": b64(&dxf), "format": "svg"})).contains("format must be"));
    assert!(refused(json!({"dataBase64": b64(&dxf)})).contains("format must be"));
}

/// A document of one 600 × 400 artboard.
fn page() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    s
}

fn placed(s: &mut Session, dxf: Value) -> (Value, Rect) {
    let mut p = json!({"name": "plan.dxf", "dataBase64": b64(&plan())});
    if !dxf.is_null() {
        p["dxf"] = dxf;
    }
    let undo = s.doc().unwrap().history.undo.len();
    let r = s.execute("file.place", &p).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
    let id = vectorcraft_doc::NodeId(r["ids"][0].as_u64().unwrap());
    let b = s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
    (r, b)
}

#[test]
fn file_place_puts_a_drawing_in_as_one_group() {
    let mut s = page();
    let (r, b) = placed(&mut s, Value::Null);
    assert_eq!(r["format"], "dxf");
    let st = s.doc().unwrap();
    let id = vectorcraft_doc::NodeId(r["ids"][0].as_u64().unwrap());
    assert!(matches!(st.doc.node(id).unwrap().kind, NodeKind::Group { clip: false, .. }));
    assert_eq!(st.doc.symbols.len(), 1, "its symbol joins the document");
    // Centred on the artboard at 1:1.
    assert!((b.center().x - 300.0).abs() < 0.5 && (b.center().y - 200.0).abs() < 0.5, "{b:?}");
    assert!((b.width() - 200.0 * MM).abs() < 1.0, "{b:?}");
    // Fit: the artboard's size.
    let (_, b) = placed(&mut s, json!({"fit": true}));
    assert!((b.width() - 600.0).abs() < 1.0 && (b.center().y - 200.0).abs() < 0.5, "{b:?}");
    // Not centred: the drawing's origin on the artboard's bottom-left corner.
    let (_, b) = placed(&mut s, json!({"center": false, "unit": "pt", "scale": 1}));
    assert!((b.x0 - 0.0).abs() < 0.5 && (b.y1 - 400.0).abs() < 0.5, "{b:?}");
}

/// A drawing of three lines from the origin: one 100 long on a plain layer, one 300 long on a
/// frozen layer and one 50 long on a locked layer.
fn layer_states() -> Vec<u8> {
    let mut pairs = vec![(0, "SECTION"), (2, "TABLES"), (0, "TABLE"), (2, "LAYER")];
    for (name, flags) in [("Plain", "0"), ("Frozen", "1"), ("Locked", "4")] {
        pairs.extend([(0, "LAYER"), (2, name), (70, flags), (62, "1")]);
    }
    pairs.extend([(0, "ENDTAB"), (0, "ENDSEC"), (0, "SECTION"), (2, "ENTITIES")]);
    for (layer, x) in [("Plain", "100"), ("Frozen", "300"), ("Locked", "50")] {
        pairs.extend([(0, "LINE"), (8, layer), (10, "0"), (20, "0"), (11, x), (21, "0")]);
    }
    pairs.extend([(0, "ENDSEC"), (0, "EOF")]);
    pairs.iter().map(|(c, v)| format!("{c:>3}\n{v}\n")).collect::<String>().into_bytes()
}

#[test]
fn placing_with_merged_layers_leaves_hidden_art_out_and_unlocks_the_rest() {
    for merge in [true, false] {
        let mut s = page();
        let dxf = json!({"mergeLayers": merge, "unit": "pt", "scale": 1});
        s.execute("file.place", &json!({"name": "states.dxf", "dataBase64": b64(&layer_states()), "dxf": dxf})).unwrap();
        let states: Vec<(bool, bool, f64)> =
            leaves(&s).iter().map(|n| (n.visible, n.locked, n.geometric_bounds().unwrap().width().round())).collect();
        assert_eq!(states, [(true, false, 100.0), (true, false, 50.0)], "mergeLayers: {merge}");
    }
    // Opened, the same drawing keeps the hidden and locked objects.
    let mut s = Session::new();
    s.execute("document.open", &json!({"name": "states.dxf", "dataBase64": b64(&layer_states()), "dxf": {"mergeLayers": true}})).unwrap();
    let states: Vec<(bool, bool)> = leaves(&s).iter().map(|n| (n.visible, n.locked)).collect();
    assert_eq!(states, [(true, false), (false, false), (true, true)]);
}

#[test]
fn a_drawing_export_writes_opens_again() {
    let mut s = page();
    s.execute("paint.setFill", &json!({"none": true})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 200, "height": 100})).unwrap();
    s.execute("shape.ellipse", &json!({"x": 350, "y": 100, "width": 100, "height": 100})).unwrap();
    let r = s.execute("document.export", &json!({"format": "dxf", "unit": "pt"})).unwrap();
    let bytes = vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap();
    let r = open(&mut s, &bytes, json!({"dxf": {"unit": "pt", "scale": 1, "center": false}})).unwrap();
    assert_eq!(r["format"], "dxf");
    let all: Vec<Rect> = leaves(&s).iter().filter_map(|n| n.geometric_bounds()).collect();
    assert_eq!(all.len(), 2, "{all:?}");
    let h = s.doc().unwrap().doc.artboards[0].rect.height();
    // The export's origin is the artboard's bottom-left: the art keeps its place above it.
    let union = all.iter().copied().reduce(|a, b| a.union(b)).unwrap();
    assert!((union.width() - 350.0).abs() < 2.0 && (union.y1 - h + 200.0).abs() < 2.0, "{union:?} on {h}");
}

/// A folder of a drawing linking `img\photo.png`, a 30 × 20 pixel PNG beside it, and `gone.png`,
/// which isn't there (removed when dropped).
pub(super) struct Linked(std::path::PathBuf);

impl Linked {
    pub(super) fn new(tag: &str) -> Self {
        Self::with_hidden_copy(tag, false)
    }

    fn with_hidden_copy(tag: &str, hidden_copy: bool) -> Self {
        let dir = std::env::temp_dir().join(format!("vectorcraft-dxfimage-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("img")).unwrap();
        let img = craft_image_codecs::Image::from_raw(
            30,
            20,
            craft_image_codecs::ChannelLayout::Rgba,
            craft_image_codecs::SampleType::U8,
            [230u8, 20, 20, 255].repeat(600),
        )
        .unwrap();
        let png = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
        std::fs::write(dir.join("img").join("photo.png"), png).unwrap();
        let image = |def: &'static str, x: &'static str, layer: &'static str| {
            [(0, "IMAGE"), (8, layer), (10, x), (20, "0"), (11, "1"), (21, "0"), (12, "0"), (22, "1"), (13, "30"), (23, "20"), (340, def)]
        };
        let mut pairs: Vec<(i32, &str)> = vec![(0, "SECTION"), (2, "HEADER"), (9, "$ACADVER"), (1, "AC1015"), (0, "ENDSEC")];
        if hidden_copy {
            pairs.extend([(0, "SECTION"), (2, "TABLES"), (0, "TABLE"), (2, "LAYER")]);
            pairs.extend([(0, "LAYER"), (2, "Hidden"), (70, "0"), (62, "-1"), (0, "ENDTAB"), (0, "ENDSEC")]);
        }
        pairs.extend([(0, "SECTION"), (2, "ENTITIES")]);
        pairs.extend(image("1F", "0", "0"));
        pairs.extend(image("2A", "100", "0"));
        if hidden_copy {
            pairs.extend(image("1F", "0", "Hidden"));
        }
        pairs.extend([(0, "ENDSEC"), (0, "SECTION"), (2, "OBJECTS")]);
        pairs.extend([(0, "IMAGEDEF"), (5, "1F"), (1, r"img\photo.png"), (10, "30"), (20, "20")]);
        pairs.extend([(0, "IMAGEDEF"), (5, "2A"), (1, "gone.png"), (10, "30"), (20, "20")]);
        pairs.extend([(0, "ENDSEC"), (0, "EOF")]);
        let text: String = pairs.iter().map(|(c, v)| format!("{c:>3}\n{v}\n")).collect();
        std::fs::write(dir.join("plan.dxf"), text).unwrap();
        Self(dir)
    }

    pub(super) fn drawing(&self) -> String {
        self.0.join("plan.dxf").to_string_lossy().into_owned()
    }
}

impl Drop for Linked {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The images of the active document: each one's link's file name, size, and whether its pixels
/// are its file's (not the placeholder).
fn images(s: &Session) -> Vec<(String, (u32, u32), bool)> {
    let st = s.doc().unwrap();
    let mut out = vec![];
    st.doc.visit_images(|_, im| {
        let read = st.doc.images.get(&im.key).is_some_and(|b| !b.is_proxy());
        out.push((im.link.as_ref().map(|l| l.name().to_string()).unwrap_or_default(), (im.width, im.height), read));
    });
    out
}

#[test]
fn opening_a_drawing_reads_its_images_from_its_folder_and_warns_of_missing_ones() {
    let dir = Linked::new("open");
    let mut s = Session::new();
    let r = s.execute("document.open", &json!({"path": dir.drawing()})).unwrap();
    assert_eq!(images(&s), [("photo.png".to_string(), (30, 20), true), ("gone.png".to_string(), (30, 20), false)]);
    let missing = r["missingLinks"].as_array().unwrap();
    assert_eq!(missing.iter().map(|m| m["name"].as_str()).collect::<Vec<_>>(), [Some("gone.png")], "{r}");
    let warnings: Vec<&str> = r["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(warnings.iter().any(|w| w.contains("'gone.png' wasn't found")), "{warnings:?}");
    assert!(!warnings.iter().any(|w| w.contains("photo.png")), "{warnings:?}");
}

#[test]
fn placing_a_drawing_reads_its_images_from_its_folder_and_warns_of_missing_ones() {
    let dir = Linked::new("place");
    let mut s = page();
    let r = s.execute("file.place", &json!({"path": dir.drawing(), "dxf": {"unit": "pt", "scale": 1}})).unwrap();
    assert_eq!(images(&s), [("photo.png".to_string(), (30, 20), true), ("gone.png".to_string(), (30, 20), false)]);
    let warnings: Vec<&str> = r["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(warnings.iter().any(|w| w.contains("'gone.png' wasn't found")), "{warnings:?}");
}

/// A drawing fitted to the artboard is laid out again when the artboard changed since it was read. An
/// image it links to, or the drawing itself, that is gone by then comes in as it was first read, where a
/// place on that artboard puts it, and the reply says so once. The image that was missing from the start
/// keeps its placeholder and its note.
#[test]
fn placing_a_drawing_laid_out_again_keeps_the_images_that_are_gone() {
    let bounds = |s: &Session, r: &Value| {
        let id = vectorcraft_doc::NodeId(r["ids"][0].as_u64().unwrap());
        s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap()
    };
    for gone in [&[][..], &["img/photo.png"], &["plan.dxf"], &["plan.dxf", "img/photo.png"]] {
        let dir = Linked::new("laid-out-again");
        let params = json!({"path": dir.drawing(), "dxf": {"fit": true}});
        let mut large = Session::new();
        large.execute("file.new", &json!({"width": 1200, "height": 800})).unwrap();
        let r = large.execute("file.place", &params).unwrap();
        let want = bounds(&large, &r);

        let mut s = page();
        let read = s.prepare_place(&params).unwrap().read().unwrap();
        s.execute("artboard.setProps", &json!({"index": 0, "width": 1200, "height": 800})).unwrap();
        for name in gone {
            std::fs::remove_file(dir.0.join(name)).unwrap();
        }
        let r = s.place_read(read).unwrap();
        assert_eq!(images(&s), [("photo.png".to_string(), (30, 20), true), ("gone.png".to_string(), (30, 20), false)], "{gone:?}: {r}");
        let b = bounds(&s, &r);
        assert!((b.width() - 1200.0).abs() < 1.0, "{gone:?}: {b:?}");
        let off = [b.x0 - want.x0, b.y0 - want.y0, b.x1 - want.x1, b.y1 - want.y1].into_iter().fold(0.0f64, |m, d| m.max(d.abs()));
        assert!(off < 1e-6, "{gone:?}: {b:?}, not {want:?}");
        let warnings: Vec<&str> = r["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        assert!(warnings.iter().any(|w| w.contains("'gone.png' wasn't found")), "{gone:?}: {warnings:?}");
        assert!(!warnings.iter().any(|w| w.contains("photo.png")), "{gone:?}: {warnings:?}");
        let kept = warnings.iter().filter(|w| **w == vectorcraft_engine::cmd::place::KEPT_FILES).count();
        assert_eq!(kept, usize::from(!gone.is_empty()), "{gone:?}: {warnings:?}");
    }
}

/// An image that is gone when its drawing is laid out again isn't replaced by another image of the same
/// file name beside the drawing.
#[test]
fn placing_a_drawing_laid_out_again_takes_no_other_image_of_the_same_name() {
    use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, SampleType, encode};
    let dir = Linked::new("other-image-of-the-name");
    let other = Image::from_raw(40, 10, ChannelLayout::Rgba, SampleType::U8, [20u8, 20, 230, 255].repeat(400)).unwrap();
    std::fs::write(dir.0.join("photo.png"), encode(&other, Format::Png, &EncodeOptions::default()).unwrap()).unwrap();
    let mut s = page();
    let read = s.prepare_place(&json!({"path": dir.drawing(), "dxf": {"fit": true}})).unwrap().read().unwrap();
    s.execute("artboard.setProps", &json!({"index": 0, "width": 1200, "height": 800})).unwrap();
    std::fs::remove_file(dir.0.join("img/photo.png")).unwrap();
    let r = s.place_read(read).unwrap();
    assert_eq!(images(&s), [("photo.png".to_string(), (30, 20), true), ("gone.png".to_string(), (30, 20), false)], "{r}");
    let warnings: Vec<&str> = r["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert_eq!(warnings.iter().filter(|w| **w == vectorcraft_engine::cmd::place::KEPT_FILES).count(), 1, "{warnings:?}");
}

/// Two images of one file name in different folders have the same note when their files are missing. When
/// one was read first and is kept, the note of the one that was missing from the start stays.
#[test]
fn placing_a_drawing_laid_out_again_keeps_the_note_of_a_missing_image_of_the_same_name() {
    let dir = Linked::new("laid-out-again-two-of-the-name");
    let text = std::fs::read_to_string(dir.0.join("plan.dxf")).unwrap();
    assert!(text.contains("gone.png"));
    std::fs::write(dir.0.join("plan.dxf"), text.replace("gone.png", r"lost\photo.png")).unwrap();
    let mut s = page();
    let read = s.prepare_place(&json!({"path": dir.drawing(), "dxf": {"fit": true}})).unwrap().read().unwrap();
    s.execute("artboard.setProps", &json!({"index": 0, "width": 1200, "height": 800})).unwrap();
    std::fs::remove_file(dir.0.join("img/photo.png")).unwrap();
    let r = s.place_read(read).unwrap();
    assert_eq!(images(&s), [("photo.png".to_string(), (30, 20), true), ("photo.png".to_string(), (30, 20), false)], "{r}");
    let warnings: Vec<&str> = r["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert_eq!(warnings.iter().filter(|w| w.contains("'photo.png' wasn't found")).count(), 1, "{warnings:?}");
    assert_eq!(warnings.iter().filter(|w| **w == vectorcraft_engine::cmd::place::KEPT_FILES).count(), 1, "{warnings:?}");
}

/// A drawing that names another file for its image when it is laid out again, one of the same name in a
/// folder where it isn't, shows a placeholder for that file, not the image of the file it named before.
/// Another spelling of the same path names the same file. A hidden copy does not block the visible image.
#[test]
fn placing_a_drawing_laid_out_again_gives_an_image_only_to_the_file_it_was_read_from() {
    for (named, kept) in [(r"other\photo.png", false), ("img/photo.png", true), (r".\img\photo.png", true)] {
        let dir = Linked::with_hidden_copy("names-another-file", true);
        let mut s = page();
        let read = s.prepare_place(&json!({"path": dir.drawing(), "dxf": {"fit": true}})).unwrap().read().unwrap();
        s.execute("artboard.setProps", &json!({"index": 0, "width": 1200, "height": 800})).unwrap();
        let text = std::fs::read_to_string(dir.0.join("plan.dxf")).unwrap();
        assert!(text.contains(r"img\photo.png"));
        std::fs::write(dir.0.join("plan.dxf"), text.replace(r"img\photo.png", named)).unwrap();
        std::fs::remove_file(dir.0.join("img/photo.png")).unwrap();
        let r = s.place_read(read).unwrap();
        assert_eq!(images(&s), [("photo.png".to_string(), (30, 20), kept), ("gone.png".to_string(), (30, 20), false)], "{named}: {r}");
        let warnings: Vec<&str> = r["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        assert_eq!(warnings.iter().any(|w| w.contains("'photo.png' wasn't found")), !kept, "{named}: {warnings:?}");
        assert_eq!(warnings.contains(&vectorcraft_engine::cmd::place::KEPT_FILES), kept, "{named}: {warnings:?}");
    }
}

#[test]
fn placing_a_drawing_keeps_missing_links_anchored_to_its_folder() {
    let source = Linked::new("place-missing-source");
    let destination = Linked::new("place-missing-destination");
    let mut s = page();
    s.doc_mut().unwrap().path = Some(destination.0.join("art.vectorcraft").to_string_lossy().into_owned());
    s.execute("file.place", &json!({"path": source.drawing(), "dxf": {"unit": "pt", "scale": 1}})).unwrap();
    let mut missing = vec![];
    s.doc().unwrap().doc.visit_images(|_, im| {
        if let Some(link) = im.link.as_ref().filter(|link| link.name() == "gone.png") {
            missing.push(std::path::PathBuf::from(&link.path));
        }
    });
    assert_eq!(missing, [source.0.join("gone.png")]);
    assert!(missing[0].is_absolute());
    assert!(!missing[0].starts_with(&destination.0));
}

/// A drawing is opened without its images and saved in another folder. The open document and the saved one
/// find the images once they are in the drawing's folder, at the paths the drawing names.
#[test]
fn a_drawing_saved_in_another_folder_finds_its_missing_images_beside_the_drawing() {
    let dir = Linked::new("saved-elsewhere");
    let (photo, gone) = (dir.0.join("img").join("photo.png"), dir.0.join("gone.png"));
    let png = std::fs::read(&photo).unwrap();
    std::fs::remove_file(&photo).unwrap();
    let mut s = Session::new();
    s.execute("document.open", &json!({"path": dir.drawing()})).unwrap();
    assert_eq!(images(&s), [("photo.png".to_string(), (30, 20), false), ("gone.png".to_string(), (30, 20), false)]);
    std::fs::create_dir(dir.0.join("jobs")).unwrap();
    let saved = dir.0.join("jobs").join("plan.vectorcraft").to_string_lossy().into_owned();
    s.execute("document.save", &json!({"path": saved})).unwrap();

    for file in [&photo, &gone] {
        std::fs::write(file, &png).unwrap();
    }
    let r = s.execute("links.check", &json!({})).unwrap();
    let found = |name: &str| {
        let row = r["links"].as_array().unwrap().iter().find(|row| row["name"] == name).unwrap();
        row["found"].as_str().map(std::path::PathBuf::from)
    };
    assert_eq!((r["missing"].as_u64(), found("photo.png"), found("gone.png")), (Some(0), Some(photo), Some(gone)), "{r}");

    let mut s = Session::new();
    let r = s.execute("document.open", &json!({"path": saved})).unwrap();
    assert_eq!(r["missingLinks"], json!([]), "{r}");
    assert_eq!(images(&s), [("photo.png".to_string(), (30, 20), true), ("gone.png".to_string(), (30, 20), true)]);
}

/// The relative paths of a placed drawing's missing images lead from the document to the drawing's folder,
/// also in a document that was opened from a folder of its own.
#[test]
fn the_missing_images_of_a_placed_drawing_are_saved_relative_to_the_document() {
    let (source, destination) = (Linked::new("placed-saved-source"), Linked::new("placed-saved-destination"));
    for folder in [&source, &destination] {
        std::fs::remove_file(folder.0.join("img").join("photo.png")).unwrap();
    }
    let path = destination.0.join("art.vectorcraft").to_string_lossy().into_owned();
    page().execute("document.save", &json!({"path": path})).unwrap();
    let mut s = Session::new();
    s.execute("document.open", &json!({"path": path})).unwrap();
    s.execute("file.place", &json!({"path": source.drawing(), "dxf": {"unit": "pt", "scale": 1}})).unwrap();
    s.execute("document.save", &json!({"path": path})).unwrap();

    let mut s = Session::new();
    s.execute("document.open", &json!({"path": path})).unwrap();
    let mut relative = vec![];
    s.doc().unwrap().doc.visit_images(|_, im| relative.extend(im.link.as_ref().and_then(|link| link.relative.clone())));
    let folder = source.0.file_name().unwrap().to_string_lossy();
    assert_eq!(relative, [format!("../{folder}/img/photo.png"), format!("../{folder}/gone.png")]);
}
