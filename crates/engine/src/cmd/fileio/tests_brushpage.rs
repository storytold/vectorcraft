//! Exports whose page or crop is the size of their art hold the brush art of brushed strokes: EPS,
//! PNG, PDF and SVG of the art's bounds, Export for Screens of the full document, Save for Web,
//! Export Selection and the pictures of copied objects. So do the auto slices laid out over the
//! art. HP-GL, DXF and DWG measure their pages with strokes and effects. HP-GL leaves out all brush
//! art; DXF and DWG leave room for it only in live objects and on the path of type.

use std::sync::Arc;

use craft_geom::{PathData, Point, Rect, SubPath, Vec2, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{
    Appearance, AppearanceItem, Arrowhead, BlendOrientation, BlendSpec, Document, Effect, LayerColor, Node, NodeId, NodeKind, StrokeAlign,
    StrokeLayer, WidthProfile,
};

use super::*;

/// A session on a 100 × 100 document with one line from 50, 40 to 50, 60 on its first artboard,
/// selected. Its black 1 pt stroke has the 3 pt. Round brush with a 20 pt nib, which paints it from
/// 40, 30 to 60, 70. Also the line's id, and the artboard's top-left corner.
fn nib_session() -> (Session, NodeId, Point) {
    let mut d = Document::new(100.0, 100.0);
    let mut lib = vectorcraft_brush::library(&d);
    let Some(vectorcraft_brush::BrushKind::Calligraphic(c)) = lib.iter_mut().find(|b| b.name == "3 pt. Round").map(|b| &mut b.kind) else {
        panic!("the 3 pt. Round brush")
    };
    c.size = 20.0;
    vectorcraft_brush::store(&mut d, &lib);
    let at = d.artboards[0].rect.origin();
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    look.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
    let line = shapes::line(Point::new(at.x + 50.0, at.y + 40.0), Point::new(at.x + 50.0, at.y + 60.0));
    let (id, layer) = (d.alloc_id(), d.layers[0].id);
    d.insert(Some(layer), 0, Node::path(id, line, look)).unwrap();
    let mut s = Session::new();
    s.add_document(d, None);
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    (s, id, at)
}

/// The brush art's box with the artboard's corner at 0, 0.
const NIB: Rect = Rect::new(40.0, 30.0, 60.0, 70.0);

/// Is each side of `got` within `by` of `want`'s?
fn near(got: Rect, want: Rect, by: f64) -> bool {
    [got.x0 - want.x0, got.y0 - want.y0, got.x1 - want.x1, got.y1 - want.y1].iter().all(|d| d.abs() <= by)
}

fn b64(v: &Value) -> Vec<u8> {
    vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap()
}

/// The numbers of DSC comment `%%{key}:` of an EPS file.
fn dsc_box(eps: &[u8], key: &str) -> Rect {
    let ps = String::from_utf8(vectorcraft_eps::sections(eps).unwrap().0.to_vec()).unwrap();
    let prefix = format!("%%{key}:");
    let line = ps.lines().find_map(|l| l.strip_prefix(&prefix)).unwrap();
    let v: Vec<f64> = line.split_whitespace().map(|n| n.parse().unwrap()).collect();
    Rect::new(v[0], v[1], v[2], v[3])
}

/// The width and height in the header of a PNG file.
fn png_size(png: &[u8]) -> (f64, f64) {
    let side = |at: usize| f64::from(u32::from_be_bytes(png[at..at + 4].try_into().unwrap()));
    (side(16), side(20))
}

/// An EPS without artboards, and the central file written beside one file per artboard, are bounded
/// by the brush art.
#[test]
fn an_eps_page_of_the_art_holds_its_brush_art() {
    let (mut s, _, _) = nib_session();
    // The box is y up from the artboard's bottom-left corner; the art's y is the same either way.
    let eps = b64(&s.execute("document.export", &json!({"format": "eps"})).unwrap());
    for key in ["BoundingBox", "HiResBoundingBox"] {
        assert!(near(dsc_box(&eps, key), NIB, 1.0), "{key}: {:?}", dsc_box(&eps, key));
    }
    let selection = b64(&s.execute("document.exportSelection", &json!({"format": "eps"})).unwrap());
    let b = dsc_box(&selection, "HiResBoundingBox");
    assert!((b.width() - 20.0).abs() <= 1.0 && (b.height() - 40.0).abs() <= 1.0, "{b:?}");
}

#[test]
fn the_art_s_bounds_of_an_export_hold_its_brush_art() {
    let (mut s, _, at) = nib_session();
    let nib = NIB + at.to_vec2();
    let doc = s.doc().unwrap().doc.clone();
    for format in ["png", "pdf", "svg", "eps"] {
        let b = export_art_bounds(&doc, format).unwrap();
        assert!(near(b, nib, 0.5), "{format}: {b:?}");
    }
    let web = crate::cmd::webexport::WebSettings { clip_to_artboard: false, ..Default::default() };
    let b = crate::cmd::webexport::render(&doc, &web, false).unwrap().region;
    assert!(near(b, nib, 0.5), "Save for Web: {b:?}");

    let png = b64(&s.execute("document.export", &json!({"format": "png", "useArtboards": false})).unwrap());
    let (w, h) = png_size(&png);
    assert!((w - 20.0).abs() <= 1.0 && (h - 40.0).abs() <= 1.0, "{w} × {h}");
}

/// The box round the slices `slice.list` returns, and how many it returns.
fn listed_slices(s: &mut Session) -> (Rect, usize) {
    let list = s.execute("slice.list", &json!({})).unwrap()["slices"].as_array().unwrap().clone();
    let rect = |v: &Value| {
        let [x, y, w, h] = ["x", "y", "width", "height"].map(|k| v[k].as_f64().unwrap());
        Rect::new(x, y, x + w, y + h)
    };
    (list.iter().map(rect).reduce(|a, b| a.union(b)).unwrap(), list.len())
}

/// The region Save for Web saves of the active document with Clip to Artboard off.
fn web_region(s: &Session) -> Rect {
    let web = crate::cmd::webexport::WebSettings { clip_to_artboard: false, ..Default::default() };
    crate::cmd::webexport::region(&s.doc().unwrap().doc.without_edit_modes(), &web).unwrap().0
}

/// With the slices' Clip to Artboard off, the auto slices cover the brush art and effects that Save
/// for Web draws, so the images of the slices together hold every pixel of the whole image. Art on
/// a template layer, which is not saved, gets no slice.
#[test]
fn auto_slices_of_the_art_hold_its_brush_art() {
    let (mut s, id, at) = nib_session();
    s.execute("object.slice.create", &json!({"x": at.x + 48.0, "y": at.y + 45.0, "width": 4, "height": 10})).unwrap();
    s.execute("object.slice.clipToArtboard", &json!({"on": false})).unwrap();
    let (covered, count) = listed_slices(&mut s);
    assert!(near(covered, NIB + at.to_vec2(), 0.5), "{covered:?}");
    assert!(near(covered, web_region(&s), 1e-3), "{covered:?}");
    assert_eq!(count, 5, "the slice, and a slice above, below, left and right of it");

    let saved = s.execute("document.exportForWeb", &json!({"format": "png24", "clipToArtboard": false})).unwrap();
    let images = saved["files"].as_array().unwrap();
    assert_eq!(images.len(), count);
    let area: f64 = images.iter().map(|f| png_size(&b64(f))).map(|(w, h)| w * h).sum();
    assert_eq!(area, saved["width"].as_f64().unwrap() * saved["height"].as_f64().unwrap());

    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let shadow = Effect { id: "stylize.dropShadow".into(), params: json!({"x": 30, "y": 0, "blur": 0}), visible: true };
    doc.node_mut(id).unwrap().appearance.effects.push(shadow);
    let mut template = Node::layer(doc.alloc_id(), "Template", LayerColor::Preset(1));
    let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let far = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(at.x + 200.0, at.y, at.x + 220.0, at.y + 20.0)), look);
    if let NodeKind::Layer { template, children, .. } = &mut template.kind {
        *template = true;
        children.push(Arc::new(far));
    }
    doc.layers.push(Arc::new(template));
    let (covered, _) = listed_slices(&mut s);
    // The shadow of the plain stroke would end at 80.5, and the brush art's ends at 90.
    assert!(covered.x1 > at.x + 85.0 && covered.x1 < at.x + 199.0, "the shadow, not the template layer: {covered:?}");
    assert!(near(covered, web_region(&s), 1e-3), "{covered:?}");
}

/// A session on a 400 × 300 document that shows a file placed with the line of [`nib_session`],
/// selected. The line's bounds, 1 pt wide, are centered on 200, 150; the nib paints 10 pt to each
/// side, [`PLACED_NIB`]. Also the placed file's id, and the folder `name` of the file.
fn placed_nib_session(name: &str) -> (Session, NodeId, vectorcraft_testkit::TempDir) {
    let (file, _, _) = nib_session();
    let dir = vectorcraft_testkit::TempDir::new(name);
    let path = dir.join("nib.vectorcraft");
    std::fs::write(&path, vectorcraft_format::save_file(&file.doc().unwrap().doc)).unwrap();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let r = s.execute("file.place", &json!({"path": path.to_string_lossy(), "at": [200, 150], "crop": "bounding"})).unwrap();
    let id = NodeId(r["ids"][0].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    (s, id, dir)
}

/// The box of the brush art that [`placed_nib_session`] places.
const PLACED_NIB: Rect = Rect::new(190.0, 130.0, 210.0, 170.0);

/// Let go of what placing the file of [`placed_nib_session`] read, by preparing the document with
/// previews only.
fn forget_placed_nib(s: &Session) {
    let doc = &s.doc().unwrap().doc;
    drop(vectorcraft_doc::placed_document::with_previews(|| doc.with_placed_art().into_owned()));
    assert!(vectorcraft_render::encode::output_bounds(doc).unwrap().x0 > 195.0, "only the line's box is measured");
}

/// The page of an export of the art holds the brush art of a placed file that has not been read
/// yet, as it does once the file is read.
#[test]
fn an_export_page_holds_the_brush_art_of_a_placed_file_not_read_yet() {
    let (s, id, _dir) = placed_nib_session("pages-placed-nib");
    assert_exports_hold_the_placed_nib(s, id);
}

/// So does the page when the link gives a path where no file is, and the file lies beside the document.
#[test]
fn an_export_page_holds_the_brush_art_of_a_placed_file_beside_the_document() {
    let (mut s, id, dir) = placed_nib_session("pages-placed-nib-beside");
    let st = s.doc_mut().unwrap();
    st.path = Some(dir.join("parent.vectorcraft").to_string_lossy().into_owned());
    let NodeKind::PlacedDocument(p) = &mut Arc::make_mut(&mut st.doc).node_mut(id).unwrap().kind else { panic!("a placed document") };
    p.link.path = dir.join("gone").join("nib.vectorcraft").to_string_lossy().into_owned();
    p.link.relative = None;
    assert_exports_hold_the_placed_nib(s, id);
}

/// Checks the page or crop of each export of `s`, a [`placed_nib_session`] with the placed file `id`.
fn assert_exports_hold_the_placed_nib(mut s: Session, id: NodeId) {
    let nib_sized = |(w, h): (f64, f64), what: &str| {
        assert!((w - PLACED_NIB.width()).abs() <= 1.0 && (h - PLACED_NIB.height()).abs() <= 1.0, "{what}: {w} × {h}");
    };
    for format in ["png", "svg", "eps", "pdf"] {
        forget_placed_nib(&s);
        let file = b64(&s.execute("document.export", &json!({"format": format, "useArtboards": false})).unwrap());
        let size = match format {
            "png" => png_size(&file),
            "svg" => view_size(std::str::from_utf8(&file).unwrap()),
            "eps" => {
                let b = dsc_box(&file, "HiResBoundingBox");
                (b.width(), b.height())
            }
            _ => {
                let text = String::from_utf8_lossy(&file);
                let page = text.split_once("/MediaBox").unwrap().1.split_once('[').unwrap().1.split(']').next().unwrap();
                let v: Vec<f64> = page.split_whitespace().map(|n| n.parse().unwrap()).collect();
                (v[2] - v[0], v[3] - v[1])
            }
        };
        nib_sized(size, format);
    }

    forget_placed_nib(&s);
    let r = s.execute("document.exportForScreens", &json!({"fullDocument": true, "formats": [{"format": "png"}]})).unwrap();
    nib_sized(png_size(&b64(&r["files"][0])), "Full Document");

    forget_placed_nib(&s);
    let r = s.execute("document.exportSelection", &json!({"format": "png"})).unwrap();
    nib_sized(png_size(&b64(&r)), "the selection");

    forget_placed_nib(&s);
    s.execute("assets.add", &json!({"ids": [id]})).unwrap();
    forget_placed_nib(&s);
    let listed = s.execute("assets.list", &json!({})).unwrap();
    let b: Vec<f64> = listed["assets"][0]["bounds"].as_array().unwrap().iter().map(|n| n.as_f64().unwrap()).collect();
    nib_sized((b[2], b[3]), "a listed asset");

    forget_placed_nib(&s);
    let r = s.execute("css.export", &json!({"rasterize": true})).unwrap();
    let css = r["data"].as_str().unwrap();
    let px = |key: &str| -> f64 {
        let prefix = format!("{key}: ");
        let value = css.lines().find_map(|l| l.trim().strip_prefix(&prefix)).unwrap_or_else(|| panic!("{key} in {css}"));
        value.trim_end_matches("px;").parse().unwrap()
    };
    nib_sized((px("width"), px("height")), "the CSS rule");
    nib_sized(png_size(&b64(&r["images"][0])), "the CSS picture");
}

/// A plot and a drawing of the selection are cropped to what the file of a placed document draws, also
/// past the box it was placed by and before the file is read. The effect of the file's layer moves its line
/// 40 pt to the right, out of that box.
#[test]
fn a_plot_of_a_placed_file_holds_what_its_file_draws_past_its_box() {
    let (mut file, _, _) = nib_session();
    let layer = file.doc().unwrap().doc.layers[0].id;
    file.execute("effect.apply", &json!({"ids": [layer.0], "item": null, "effect": "distort.transform", "params": {"moveH": 40}})).unwrap();
    let dir = vectorcraft_testkit::TempDir::new("plots-placed-line");
    let path = dir.join("moved.vectorcraft");
    std::fs::write(&path, vectorcraft_format::save_file(&file.doc().unwrap().doc)).unwrap();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let r = s.execute("file.place", &json!({"path": path.to_string_lossy(), "at": [200, 150], "crop": "bounding"})).unwrap();
    s.execute("select.set", &json!({"ids": r["ids"]})).unwrap();
    let forget = |s: &Session| {
        let doc = &s.doc().unwrap().doc;
        drop(vectorcraft_doc::placed_document::with_previews(|| doc.with_placed_art().into_owned()));
        assert!(vectorcraft_render::encode::output_bounds(doc).unwrap().x1 < 235.0, "only the box is measured");
    };
    for format in ["hpgl", "dxf"] {
        let whole = output_art_bounds(&s.doc().unwrap().doc, format, Default::default()).unwrap();
        assert!(whole.x1 > 235.0, "{format}: the file draws past its box: {whole:?}");
        for read in ["not read", "read"] {
            if read == "not read" {
                forget(&s);
            }
            let r = s.execute("document.exportSelection", &json!({"format": format})).unwrap();
            let b: Vec<f64> = r["bounds"].as_array().unwrap().iter().map(|n| n.as_f64().unwrap()).collect();
            assert!(near(Rect::new(b[0], b[1], b[0] + b[2], b[1] + b[3]), whole, 0.5), "{format}, {read}: {r}");
            if format == "hpgl" {
                assert!(String::from_utf8(b64(&r)).unwrap().contains("PD"), "{read}: the line is plotted");
            }
            if read == "not read" {
                forget(&s);
            }
            let row = json!({"selection": "one", "formats": [{"format": format}]});
            let screens = s.execute("document.exportForScreens", &row).unwrap();
            assert_eq!(b64(&screens["files"][0]), b64(&r), "{format}, {read}: Export for Screens");
        }
    }
}

/// Exporting an asset, a layer or the selection opens the placed files those objects show and no
/// others, and measuring the art of a document does not open a file that only a hidden layer shows.
#[test]
fn measuring_an_export_opens_only_the_placed_files_it_shows() {
    use crate::cmd::place::document::OUTPUT_LOADS;

    let (mut s, shown, dir) = placed_nib_session("opens-placed-nib");
    let shown_layer = s.doc().unwrap().doc.layers[0].id;
    let mut file = Session::new();
    file.execute("file.new", &json!({"width": 60, "height": 60})).unwrap();
    file.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 30, "height": 30})).unwrap();
    let path = dir.join("square.vectorcraft");
    std::fs::write(&path, vectorcraft_format::save_file(&file.doc().unwrap().doc)).unwrap();
    let other_layer = NodeId(s.execute("layer.new", &json!({})).unwrap()["id"].as_u64().unwrap());
    let r = s.execute("file.place", &json!({"path": path.to_string_lossy(), "at": [50, 50], "crop": "bounding"})).unwrap();
    let other = NodeId(r["ids"][0].as_u64().unwrap());
    let key = |id: NodeId| match &s.doc().unwrap().doc.node(id).unwrap().kind {
        NodeKind::PlacedDocument(p) => p.key.clone(),
        _ => panic!("a placed document"),
    };
    let (shown_key, other_key) = (key(shown), key(other));
    assert_eq!(s.doc().unwrap().doc.ancestry(other).unwrap(), [other_layer, other]);

    let asset = s.execute("assets.add", &json!({"ids": [shown]})).unwrap()["assets"][0].clone();
    s.execute("select.set", &json!({"ids": [shown]})).unwrap();
    for (what, art) in [("assets", json!([asset])), ("layers", json!([shown_layer])), ("selection", json!("one"))] {
        OUTPUT_LOADS.take();
        s.execute("document.exportForScreens", &json!({what: art, "formats": [{"format": "png"}]})).unwrap();
        let opened = OUTPUT_LOADS.take();
        assert!(opened.contains(&shown_key), "{what}: the exported file is opened");
        assert!(!opened.contains(&other_key), "{what}: a file outside the export is opened");
    }

    let mut doc = Document::clone(&s.doc().unwrap().doc);
    let whole = output_art_bounds(&doc, "png", Default::default()).unwrap();
    assert!(whole.x0 < 100.0, "both files count: {whole:?}");
    assert!(OUTPUT_LOADS.take().contains(&other_key), "a file in a visible layer is opened");
    doc.node_mut(other_layer).unwrap().visible = false;
    let bounds = output_art_bounds(&doc, "png", Default::default()).unwrap();
    assert!(near(bounds, PLACED_NIB, 0.5), "{bounds:?}");
    assert_eq!(OUTPUT_LOADS.take(), [shown_key], "only the file of the visible layer is opened");
}

/// Objects measured together keep what each one has alone: an object clipped by a group keeps the
/// whole group when a member of it is another asset, and a placed file in a hidden group is opened
/// for its own asset when the group around that one is an asset too.
#[test]
fn assets_measured_together_are_measured_as_they_are_alone() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let mut square = |x: f64, w: f64, h: f64| s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": w, "height": h})).unwrap()["id"].clone();
    let (art, left, right) = (square(0.0, 100.0, 100.0), square(0.0, 60.0, 50.0), square(40.0, 60.0, 50.0));
    let clip = s.execute("object.group", &json!({"ids": [left, right]})).unwrap()["id"].clone();
    s.execute("object.clippingMask.make", &json!({"ids": [art, clip]})).unwrap();
    s.execute("assets.add", &json!({"ids": [art]})).unwrap();
    s.execute("assets.add", &json!({"ids": [left]})).unwrap();
    let listed = s.execute("assets.list", &json!({})).unwrap();
    let assets = listed["assets"].as_array().unwrap();
    assert_eq!(assets.len(), 2);
    let (w, h) = (assets[0]["bounds"][2].as_f64().unwrap(), assets[0]["bounds"][3].as_f64().unwrap());
    assert!((w - 20.0).abs() <= 0.5 && (h - 50.0).abs() <= 0.5, "the overlap of both members clips: {w} × {h}");

    let (mut s, placed, _dir) = placed_nib_session("nested-placed-nib");
    let hidden = s.execute("object.group", &json!({"ids": [placed]})).unwrap()["id"].as_u64().unwrap();
    let beside = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 30, "height": 30})).unwrap()["id"].clone();
    let around = s.execute("object.group", &json!({"ids": [hidden, beside]})).unwrap()["id"].clone();
    Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(NodeId(hidden)).unwrap().visible = false;
    s.execute("assets.add", &json!({"ids": [around]})).unwrap();
    s.execute("assets.add", &json!({"ids": [placed]})).unwrap();
    let NodeKind::PlacedDocument(p) = &s.doc().unwrap().doc.node(placed).unwrap().kind else { panic!("a placed document") };
    let key = p.key.clone();
    crate::cmd::place::document::OUTPUT_LOADS.take();
    s.execute("assets.list", &json!({})).unwrap();
    assert_eq!(crate::cmd::place::document::OUTPUT_LOADS.take(), [key.as_str()], "the hidden group's file is opened, once for both assets");
    let around = NodeId(around.as_u64().unwrap());
    export::isolated(&s.doc().unwrap().doc, &[around], "Around", Default::default()).unwrap();
    assert_eq!(crate::cmd::place::document::OUTPUT_LOADS.take(), [key], "a crop counts the hidden objects in the art");
}

/// A document with the file of [`placed_nib_session`] that was opened while the file was not there, so
/// nothing has been read of it, with its objects selected.
struct UnreadNib {
    s: Session,
    /// Where the document looks for the file.
    path: std::path::PathBuf,
    /// What the file holds.
    bytes: Vec<u8>,
    /// The folder of the file and of the document.
    dir: vectorcraft_testkit::TempDir,
}

impl UnreadNib {
    /// Opens the document, with what `add` adds to it, in the folder `name`. The file is not put back yet.
    fn open(name: &str, add: impl FnOnce(&mut Session)) -> Self {
        let (mut s, _, dir) = placed_nib_session(name);
        add(&mut s);
        let (path, parent) = (dir.join("nib.vectorcraft"), dir.join("parent.vectorcraft"));
        s.execute("document.save", &json!({"path": parent.to_string_lossy()})).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let mut s = Session::new();
        s.execute("document.open", &json!({"path": parent.to_string_lossy()})).unwrap();
        s.execute("select.all", &json!({})).unwrap();
        let previews: Vec<bool> = s.doc().unwrap().doc.images.values().map(|blob| blob.is_proxy()).collect();
        assert_eq!(previews, [true], "the document has only the preview");
        let nib = Self { s, path, bytes, dir };
        nib.forget();
        nib
    }

    /// Lets go of the art that was read of the file, by preparing the document with previews only.
    fn forget(&self) {
        let doc = &self.s.doc().unwrap().doc;
        drop(vectorcraft_doc::placed_document::with_previews(|| doc.with_placed_art().into_owned()));
    }

    fn put_back(&self) {
        std::fs::write(&self.path, &self.bytes).unwrap();
    }

    /// Removes the file, and lets go of the art that was read of it.
    fn remove(&self) {
        std::fs::remove_file(&self.path).unwrap();
        self.forget();
    }
}

/// One export looks for a missing placed file once at each path, however many files it writes and also
/// when it measures the art first. The next export looks for it again.
#[test]
fn the_files_of_one_export_look_for_a_missing_placed_file_once() {
    assert_one_export_looks_once("missing-placed-nib", false);
}

/// One export reads a placed file once, however many files it writes and also when it measures the art
/// first. The next export reads it again.
#[test]
fn the_files_of_one_export_read_a_placed_file_once() {
    assert_one_export_looks_once("read-placed-nib", true);
}

/// Checks that each of two runs of every export looks for a placed file, and once at each path. The file is
/// `there`, or missing.
fn assert_one_export_looks_once(name: &str, there: bool) {
    use crate::cmd::place::document::LINKED_TRIES;

    let nib = UnreadNib::open(name, |s| {
        // The placed file is on the cut layer, which both files of a paired export hold.
        let line = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 60, "height": 40})).unwrap()["id"].clone();
        s.execute("addon.packaging.setRole", &json!({"ids": [line], "role": "cut"})).unwrap();
        s.execute("layer.new", &json!({"name": "Artwork", "top": true})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 120, "y": 20, "width": 60, "height": 40})).unwrap();
    });
    if there {
        nib.put_back();
    }
    let UnreadNib { mut s, dir, .. } = nib;
    let cut = s.doc().unwrap().doc.layers.iter().find(|l| l.name.as_deref() != Some("Artwork")).unwrap().id.0;
    for export in ["first", "second"] {
        for (command, params) in [
            ("document.exportForScreens", json!({"fullDocument": true, "formats": [{"format": "pdf"}, {"format": "svg"}]})),
            ("document.exportPdf", json!({"useArtboards": false})),
            ("document.exportSelection", json!({"format": "pdf"})),
            ("document.serialize", json!({"format": "vectorcraft", "includeLinked": true})),
            ("labelPrint.preview", json!({"selection": true})),
            ("labelPrint.dryRun", json!({"selection": true})),
            ("cut.exportPdfs", json!({"folder": dir.to_string_lossy(), "name": export, "cut": cut, "marks": null})),
        ] {
            LINKED_TRIES.take();
            s.execute(command, &params).unwrap();
            let mut tried = LINKED_TRIES.take();
            let all = tried.len();
            tried.sort_unstable();
            tried.dedup();
            assert_ne!(all, 0, "{export} {command}: the file is looked for");
            assert_eq!(all, tried.len(), "{export} {command}: {tried:?}");
        }
    }
}

/// A prepared export writes a placed file as it was read to measure the art, also once the file has been
/// removed: the page has the size of the file's brush art and shows it.
#[test]
fn a_prepared_export_draws_the_placed_file_it_was_measured_with() {
    let mut nib = UnreadNib::open("prepared-placed-nib", |_| ());
    let params = json!({"fullDocument": true, "formats": [{"format": "png"}, {"format": "svg"}]});
    let files = |nib: &mut UnreadNib| nib.s.execute("document.exportForScreens", &params).unwrap()["files"].clone();
    let with_preview = files(&mut nib);

    nib.put_back();
    let prepared = nib.s.prepare_screen_export("document.exportForScreens", &params).unwrap();
    nib.remove();
    let written = prepared.write(&mut |path, _| panic!("{path} is written without a folder")).unwrap();
    let (w, h) = png_size(&b64(&written["files"][0]));
    assert!((w - PLACED_NIB.width()).abs() <= 1.0 && (h - PLACED_NIB.height()).abs() <= 1.0, "{w} × {h}");

    nib.put_back();
    let with_file = files(&mut nib);
    assert_eq!(written["files"], with_file);
    assert_ne!(with_preview[0], with_file[0], "the preview alone gives another picture");
}

/// A prepared selection in the app's own format holds a linked file as it was read to measure the
/// selection, also once the file has been removed.
#[test]
fn a_prepared_selection_holds_the_placed_file_it_was_measured_with() {
    let mut nib = UnreadNib::open("selected-placed-nib", |_| ());
    nib.put_back();
    let (_, waiting) = nib.s.prepare_native_selection(&json!({"format": "vectorcraft", "includeLinked": true})).unwrap();
    nib.remove();
    let mut file = Vec::new();
    let mut stream = |_: &str, fill: &mut dyn FnMut(&mut dyn std::io::Write) -> std::io::Result<()>| {
        file.clear();
        fill(&mut file).map_err(|e| crate::EngineError::Other(e.to_string()))
    };
    waiting.unwrap().write_with("selection.vectorcraft", &mut stream, &|| Ok(())).unwrap();
    let saved = vectorcraft_format::load(&file).unwrap();
    let held: Vec<bool> = saved.images.values().map(|blob| *blob.bytes == nib.bytes).collect();
    assert_eq!(held, [true]);
}

/// The file of an object whose link is broken is not taken from another object's link to the same
/// file when its crop is measured, as it is not when the object is exported alone.
#[test]
fn a_crop_looks_for_files_through_the_links_of_its_own_objects() {
    use crate::cmd::place::document::OUTPUT_LOADS;

    let (mut s, broken, dir) = placed_nib_session("broken-placed-nib");
    let copy = dir.join("copy.vectorcraft");
    std::fs::copy(dir.join("nib.vectorcraft"), &copy).unwrap();
    let r = s.execute("file.place", &json!({"path": copy.to_string_lossy(), "at": [100, 150], "crop": "bounding"})).unwrap();
    let linked = NodeId(r["ids"][0].as_u64().unwrap());
    let parent = dir.join("parent.vectorcraft");
    s.execute("document.save", &json!({"path": parent.to_string_lossy()})).unwrap();
    let file = std::fs::read(&copy).unwrap();
    std::fs::remove_file(dir.join("nib.vectorcraft")).unwrap();
    std::fs::remove_file(&copy).unwrap();
    let mut s = Session::new();
    s.execute("document.open", &json!({"path": parent.to_string_lossy()})).unwrap();
    std::fs::write(&copy, file).unwrap();
    let doc = &s.doc().unwrap().doc;
    let key = |id: NodeId| match &doc.node(id).unwrap().kind {
        NodeKind::PlacedDocument(p) => p.key.clone(),
        _ => panic!("a placed document"),
    };
    let shared = key(broken);
    assert_eq!(shared, key(linked));
    assert!(doc.images[&shared].is_proxy(), "only the preview is saved");

    OUTPUT_LOADS.take();
    export::isolated(doc, &[broken], "Broken", Default::default()).unwrap();
    assert_eq!(OUTPUT_LOADS.take(), [""; 0], "the other object's file is opened");
    export::isolated(doc, &[linked], "Linked", Default::default()).unwrap();
    assert_eq!(OUTPUT_LOADS.take(), [shared.as_str()]);

    // Measured together, each object still has the size it has alone: the one with the broken link
    // has the size of its preview, the box of the 1 pt line.
    let sized = |[of_broken, of_linked]: [f64; 2], what: &str| {
        assert!(of_broken < 5.0, "{what}: the other object's file counts: {of_broken}");
        assert!((of_linked - PLACED_NIB.width()).abs() <= 1.0, "{what}: {of_linked}");
    };
    let assets = [broken, linked].map(|id| s.execute("assets.add", &json!({"ids": [id]})).unwrap()["assets"][0].clone());
    let mut other = Session::new();
    other.execute("file.new", &json!({"width": 40, "height": 40})).unwrap();
    other.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap();
    let path = dir.join("other.vectorcraft");
    std::fs::write(&path, vectorcraft_format::save_file(&other.doc().unwrap().doc)).unwrap();
    let r = s.execute("file.place", &json!({"path": path.to_string_lossy(), "at": [100, 150], "crop": "bounding"})).unwrap();
    let beside = r["ids"][0].clone();
    let around = s.execute("object.group", &json!({"ids": [linked, beside]})).unwrap()["id"].clone();
    s.execute("assets.add", &json!({"ids": [around]})).unwrap();
    OUTPUT_LOADS.take();
    let listed = s.execute("assets.list", &json!({})).unwrap();
    sized([0, 1].map(|i| listed["assets"][i]["bounds"][2].as_f64().unwrap()), "listed assets");
    let (again, once): (Vec<_>, Vec<_>) = OUTPUT_LOADS.take().into_iter().partition(|key| *key == shared);
    assert_eq!(again.len(), 2, "opened for all the assets, and once more for the two with the same link");
    assert_eq!(once.len(), 1, "a file with one link is opened once: {once:?}");
    let r = s.execute("document.exportForScreens", &json!({"assets": assets, "formats": [{"format": "png"}]})).unwrap();
    sized([0, 1].map(|i| png_size(&b64(&r["files"][i])).0), "exported assets");
    let r = s.execute("css.selection", &json!({"ids": [broken, linked], "rasterize": true, "unnamed": true})).unwrap();
    let width = |id: NodeId| -> f64 {
        let rule = r["rules"].as_array().unwrap().iter().find(|rule| rule["id"].as_u64() == Some(id.0)).unwrap();
        let css = rule["css"].as_str().unwrap();
        let value = css.lines().find_map(|l| l.trim().strip_prefix("width: ")).unwrap_or_else(|| panic!("a width in {css}"));
        value.trim_end_matches("px;").parse().unwrap()
    };
    sized([broken, linked].map(width), "CSS rules");
}

/// Two objects that hold links to two copies of a file in opposite orders are measured apart: the
/// first copy found gives the file's art, and what is linked in it is looked for beside that copy.
#[test]
fn a_crop_keeps_the_order_of_its_links_to_a_file() {
    let (mut s, first, dir) = placed_nib_session("ordered-placed-nib");
    let (nib, copy) = (dir.join("nib.vectorcraft"), dir.join("copy.vectorcraft"));
    std::fs::copy(&nib, &copy).unwrap();
    // Cropped as the first, so that all four show one read of the file.
    let [second, third, fourth] = [&copy, &copy, &nib]
        .map(|path| s.execute("file.place", &json!({"path": path.to_string_lossy(), "crop": "bounding"})).unwrap()["ids"][0].clone());
    let mut group = |ids: Value| NodeId(s.execute("object.group", &json!({"ids": ids})).unwrap()["id"].as_u64().unwrap());
    let (one, other) = (group(json!([first, second])), group(json!([third, fourth])));
    let crops = export::OutputCrops::of(&s.doc().unwrap().doc, &[one, other], Default::default());
    assert!(crops.own(&[one]).is_none(), "the first object has the links in the order of both together");
    assert!(crops.own(&[other]).is_some(), "the other object looks beside the copy first");
}

/// The slices and the saved image hold the brush art of a placed file that has not been read yet, as
/// they do once it is read: `slice.list` gives the slices Save for Web cuts.
#[test]
fn auto_slices_hold_the_brush_art_of_a_placed_file_not_read_yet() {
    let (mut s, _, _dir) = placed_nib_session("slices-placed-nib");
    s.execute("object.slice.create", &json!({"x": 198, "y": 148, "width": 4, "height": 4})).unwrap();
    s.execute("object.slice.clipToArtboard", &json!({"on": false})).unwrap();
    forget_placed_nib(&s);
    let (covered, count) = listed_slices(&mut s);
    assert!(near(covered, PLACED_NIB, 0.5), "{covered:?}");
    assert_eq!(count, 5, "the slice, and a slice above, below, left and right of it");
    forget_placed_nib(&s);
    let saved = s.execute("document.exportForWeb", &json!({"format": "png24", "clipToArtboard": false})).unwrap();
    assert_eq!(saved["files"].as_array().unwrap().len(), count);
    let (w, h) = (saved["width"].as_f64().unwrap(), saved["height"].as_f64().unwrap());
    assert!((w - 20.0).abs() <= 1.0 && (h - 40.0).abs() <= 1.0, "{w} × {h}");
}

/// While an opacity mask is edited, the auto slices leave out the editing layer, as Save for Web does.
#[test]
fn auto_slices_leave_out_the_mask_editing_layer() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 300})).unwrap();
    s.execute("object.slice.create", &json!({"x": 50, "y": 50, "width": 20, "height": 20})).unwrap();
    s.execute("object.slice.clipToArtboard", &json!({"on": false})).unwrap();
    let obj = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 200, "height": 200})).unwrap()["id"].clone();
    let mask = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 200})).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [obj, mask]})).unwrap();
    s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
    s.execute("transparency.editOpacityMask", &json!({})).unwrap();
    s.execute("shape.ellipse", &json!({"x": 250, "y": 250, "width": 40, "height": 40})).unwrap();
    assert!(s.doc().unwrap().doc.mask_edit.is_some());
    let (covered, _) = listed_slices(&mut s);
    assert!(covered.x1 < 250.0, "{covered:?}");
    assert!(near(covered, web_region(&s), 1e-3), "{covered:?}");
}

/// With the slices not clipped to the artboards, the tiles of Save for Web cover the brush art that
/// its image holds, and `slice.list` gives the same rectangles.
#[test]
fn auto_slices_hold_the_brush_art_of_the_image() {
    let (mut s, _, at) = nib_session();
    s.execute("object.slice.create", &json!({"x": at.x + 45.0, "y": at.y + 45.0, "width": 10, "height": 10})).unwrap();
    s.execute("object.slice.clipToArtboard", &json!({"on": false})).unwrap();
    let list = s.execute("slice.list", &json!({})).unwrap()["slices"].as_array().unwrap().clone();
    let side = |v: &Value, key: &str| v[key].as_f64().unwrap();
    let tiles = list.iter().map(|v| Rect::from_origin_size((side(v, "x"), side(v, "y")), (side(v, "width"), side(v, "height"))));
    let covered = tiles.reduce(|a, b| a.union(b)).unwrap();
    assert!(near(covered, NIB + at.to_vec2(), 0.5), "{covered:?}");

    let r = s.execute("document.exportForWeb", &json!({"format": "png24", "slices": "all", "clipToArtboard": false})).unwrap();
    let files = r["files"].as_array().unwrap();
    assert_eq!(files.len(), list.len());
    let pixels: f64 = files.iter().map(|f| png_size(&b64(f))).map(|(w, h)| w * h).sum();
    assert_eq!(pixels, side(&r, "width") * side(&r, "height"), "every pixel of the image is in one tile");
}

/// The width and height of the `viewBox` of an SVG file.
fn view_size(svg: &str) -> (f64, f64) {
    let view = svg.split_once("viewBox=\"").unwrap().1.split('"').next().unwrap();
    let v: Vec<f64> = view.split_whitespace().map(|n| n.parse().unwrap()).collect();
    (v[2], v[3])
}

/// An SVG of the art's bounds, an SVG of a document without artboards and the SVG of copied objects
/// are the size of the brush art. A drop shadow's reach counts too, except in SVG Tiny, which leaves
/// the shadow out.
#[test]
fn an_svg_of_the_art_holds_its_brush_art() {
    let (mut s, id, _) = nib_session();
    let bounds_only = json!({"format": "svg", "useArtboards": false});
    let export = |s: &mut Session, params: &Value| view_size(std::str::from_utf8(&b64(&s.execute("document.export", params).unwrap())).unwrap());
    let is_nib = |(w, h): (f64, f64)| (w - 20.0).abs() <= 1.0 && (h - 40.0).abs() <= 1.0;

    let size = export(&mut s, &bounds_only);
    assert!(is_nib(size), "without artboards chosen: {size:?}");

    s.execute("edit.copy", &json!({})).unwrap();
    let copied = s.execute("clipboard.exportSvg", &json!({})).unwrap();
    let size = view_size(copied["svg"].as_str().unwrap());
    assert!(is_nib(size), "copied: {size:?}");

    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.artboards.clear();
    let size = export(&mut s, &json!({"format": "svg"}));
    assert!(is_nib(size), "a document without artboards: {size:?}");

    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let shadow = Effect { id: "stylize.dropShadow".into(), params: json!({"x": 30, "y": 0, "blur": 0}), visible: true };
    doc.node_mut(id).unwrap().appearance.effects.push(shadow);
    let (w, h) = export(&mut s, &bounds_only);
    assert!(w > 48.0 && h > 39.0, "with a shadow 30 pt to the right: {w} × {h}");
    let size = export(&mut s, &json!({"format": "svg", "useArtboards": false, "profile": "tiny12"}));
    assert!(is_nib(size), "SVG Tiny without the shadow: {size:?}");
}

/// The PNG, PDF and EMF of copied objects are the size of the brush art and effects. A paste still
/// centers the objects by their visual bounds, which hold neither.
#[test]
fn the_pictures_of_copied_objects_hold_their_brush_art() {
    use crate::cmd::clipboard::{EMF, PDF, PNG};
    let (mut s, id, _) = nib_session();
    let is_nib = |(w, h): (f64, f64)| (w - 20.0).abs() <= 1.0 && (h - 40.0).abs() <= 1.0;
    s.execute("edit.copy", &json!({})).unwrap();

    let flavours = s.clipboard.flavours(false, true, true);
    let data = |mime: &str| &flavours.iter().find(|f| f.mime == mime).unwrap_or_else(|| panic!("no {mime}")).data;
    let page = |d: &Document| (d.artboards[0].rect.width(), d.artboards[0].rect.height());
    for (mime, size) in [
        (PNG, png_size(data(PNG))),
        (PDF, page(&vectorcraft_pdf::import(data(PDF)).unwrap())),
        (EMF, page(&vectorcraft_metafile::import(data(EMF)).unwrap().document)),
    ] {
        assert!(is_nib(size), "{mime}: {size:?}");
    }
    let png = s.execute("clipboard.exportPng", &json!({"scale": 2})).unwrap();
    let (w, h) = png_size(&b64(&png));
    assert!((w - 40.0).abs() <= 2.0 && (h - 80.0).abs() <= 2.0, "at two pixels a point: {w} × {h}");

    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let shadow = Effect { id: "stylize.dropShadow".into(), params: json!({"x": 30, "y": 0, "blur": 0}), visible: true };
    doc.node_mut(id).unwrap().appearance.effects.push(shadow);
    s.execute("edit.copy", &json!({})).unwrap();
    let (w, h) = png_size(&b64(&s.execute("clipboard.exportPng", &json!({})).unwrap()));
    assert!(w > 48.0 && h > 39.0, "with a shadow 30 pt to the right: {w} × {h}");

    let visual = s.clipboard.bounds().unwrap();
    assert!(visual.width() < 2.0, "{visual:?}");
    let pasted = s.execute("edit.paste", &json!({"center": [300, 200]})).unwrap();
    let pasted = NodeId(pasted["ids"][0].as_u64().unwrap());
    let c = s.doc().unwrap().doc.node(pasted).unwrap().geometric_bounds().unwrap().center();
    assert!((c.x - 300.0).abs() < 1e-6 && (c.y - 200.0).abs() < 1e-6, "{c:?}");
}

/// Copied objects whose brush art reaches past the largest canvas get a picture of their visual
/// bounds, and a note, once for a Copy of several formats.
#[test]
fn the_picture_of_copied_brush_art_past_the_largest_canvas_is_its_visual_bounds() {
    let (mut s, id, _) = nib_session();
    let cut = |notes: &[String]| notes.iter().filter(|n| n.contains("cut to the objects' visual bounds")).count();
    s.execute("edit.copy", &json!({})).unwrap();
    assert_eq!(cut(&s.clipboard.flavours_with_warnings(false, true, false).1), 0, "within the canvas");

    let limit = vectorcraft_doc::CanvasKind::Infinite.coord_limit();
    // The 20 pt nib reaches 5 pt past the canvas, the 1 pt stroke does not.
    let line = shapes::line(Point::new(limit - 5.0, 40.0), Point::new(limit - 5.0, 60.0));
    let node = Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap();
    node.kind = Node::path(id, line, Appearance::default()).kind;
    s.execute("edit.copy", &json!({})).unwrap();

    let drawn = svg_art_page_bounds(&s.clipboard.to_document(), false).unwrap();
    assert!(drawn.x1 > limit + 4.0, "the brush art is past the canvas: {drawn:?}");
    let (w, h) = png_size(&b64(&s.execute("clipboard.exportPng", &json!({})).unwrap()));
    assert!(w <= 2.0 && h <= 21.0, "{w} × {h}");
    let (_, notes) = s.clipboard.flavours_with_warnings(false, true, false);
    assert_eq!(cut(&notes), 1, "{notes:?}");

    // A plain 12 pt stroke reaches 1 pt past the canvas, and the picture holds all of it.
    let stroke = Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap().appearance.stroke_mut().unwrap();
    (stroke.brush, stroke.width) = (None, 12.0);
    s.execute("edit.copy", &json!({})).unwrap();
    assert!(s.clipboard.bounds().unwrap().x1 > limit, "the stroke is past the canvas");
    let png = s.execute("clipboard.exportPng", &json!({})).unwrap();
    assert!(png_size(&b64(&png)).0 >= 12.0);
    let (_, notes) = s.clipboard.flavours_with_warnings(false, true, false);
    assert_eq!(cut(&notes), 0, "a plain stroke is whole: {notes:?}");
}

/// The PNG that Copy offers of large brush art has at most 4096 pixels a side. Art too large for
/// that gets no PNG and a note, once, although its stroke alone would fit.
#[test]
fn the_png_of_large_copied_brush_art_is_bounded() {
    use crate::cmd::clipboard::PNG;
    let (mut s, id, _) = nib_session();
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let mut lib = vectorcraft_brush::library(doc);
    let Some(vectorcraft_brush::BrushKind::Calligraphic(c)) = lib.iter_mut().find(|b| b.name == "3 pt. Round").map(|b| &mut b.kind) else {
        panic!("the 3 pt. Round brush")
    };
    // A flat nib, 1296 pt wide for each point of stroke weight.
    (c.angle, c.roundness, c.size) = (0.0, 1.0, 1296.0);
    vectorcraft_brush::store(doc, &lib);
    let copy = |s: &mut Session, weight: f64| {
        let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        doc.node_mut(id).unwrap().appearance.stroke_mut().unwrap().width = weight;
        s.execute("edit.copy", &json!({})).unwrap();
        s.clipboard.flavours_with_warnings(false, false, false)
    };
    let too_large = |notes: &[String]| notes.iter().filter(|n| n.contains("too large to copy as a picture")).count();

    let (flavours, notes) = copy(&mut s, 10.0);
    let (w, h) = png_size(&flavours.iter().find(|f| f.mime == PNG).expect("a PNG").data);
    assert!((4095.0..=4096.0).contains(&w) && h < 200.0, "{w} × {h}");
    assert_eq!(too_large(&notes), 0, "{notes:?}");

    let (flavours, notes) = copy(&mut s, 400.0);
    assert!(s.clipboard.bounds().unwrap().width() < 500.0, "the stroke alone is small");
    assert!(!flavours.iter().any(|f| f.mime == PNG));
    assert_eq!(too_large(&notes), 1, "{notes:?}");
    let e = s.execute("clipboard.exportPng", &json!({})).unwrap_err().to_string();
    assert!(e.contains("raster exports are limited"), "{e}");
}

/// Hidden art counts toward an SVG of the art's bounds when the file keeps it, and not otherwise.
#[test]
fn an_svg_of_the_art_holds_the_hidden_art_it_keeps() {
    let (mut s, _, at) = nib_session();
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let mut hidden = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(at.x + 40.0, at.y + 30.0, at.x + 160.0, at.y + 40.0)), look);
    hidden.visible = false;
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), 0, hidden).unwrap();
    for (keep, width) in [(false, 20.0), (true, 120.0)] {
        let r = s.execute("document.export", &json!({"format": "svg", "useArtboards": false, "hiddenLayers": keep})).unwrap();
        let (w, h) = view_size(std::str::from_utf8(&b64(&r)).unwrap());
        assert!((w - width).abs() <= 1.0 && (h - 40.0).abs() <= 1.0, "hiddenLayers {keep}: {w} × {h}");
    }
}

/// With `hiddenLayers`, the page is the size of the result of a Pathfinder effect, shown or hidden:
/// the file has nothing of a hidden member. Shown, the one here would cut the result of Intersect to
/// 10 × 10 pt, and Add would take it in, 50 pt to the right. The group has a fill of its own, so it is
/// measured by that result and not by its members too.
#[test]
fn an_svg_of_the_art_holds_a_pathfinder_result_beside_a_hidden_member() {
    for (effect, right) in [("pathfinder.intersect", 0.0), ("pathfinder.add", 150.0)] {
        let mut s = Session::new();
        let mut doc = Document::new(200.0, 200.0);
        let at = doc.artboards[0].rect.origin();
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let mut square = |x: f64, side: f64, visible: bool| {
            let origin = Point::new(at.x + x, at.y);
            let mut n = Node::path(doc.alloc_id(), shapes::rectangle(Rect::from_origin_size(origin, (side, side))), look.clone());
            n.visible = visible;
            Arc::new(n)
        };
        let members = vec![square(0.0, 100.0, true), square(0.0, 100.0, true), square(right, 10.0, false)];
        let mut group = Node::group(doc.alloc_id(), members);
        group.appearance = look.into();
        group.appearance.effects.push(Effect { id: effect.into(), params: json!({}), visible: true });
        let layer = doc.layers[0].id;
        let group = doc.insert(Some(layer), 0, group).unwrap();
        s.add_document(doc, None);
        for (group_shown, keep) in [(true, false), (true, true), (false, true)] {
            let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            doc.node_mut(group).unwrap().visible = group_shown;
            let r = s.execute("document.export", &json!({"format": "svg", "useArtboards": false, "hiddenLayers": keep})).unwrap();
            let (w, h) = view_size(std::str::from_utf8(&b64(&r)).unwrap());
            let square = (w - 100.0).abs() <= 1.0 && (h - 100.0).abs() <= 1.0;
            assert!(square, "{effect}, group shown {group_shown}, hiddenLayers {keep}: {w} × {h}");
        }
    }
}

/// As [`an_svg_of_the_art_holds_a_pathfinder_result_beside_a_hidden_member`], for a clipping layer.
/// Shown, the hidden member 50 pt to the right would be part of the result of Add, and the hidden
/// clipping path would cut the result of Intersect to 10 × 10 pt.
#[test]
fn an_svg_of_the_art_holds_a_clipping_layer_s_pathfinder_result_beside_a_hidden_member() {
    // Each member's distance from the left edge, its side and whether it is shown, the clipping path first.
    let add = [(0.0, 100.0, true), (0.0, 100.0, true), (150.0, 10.0, false)];
    let intersect = [(0.0, 10.0, false), (0.0, 100.0, true), (0.0, 100.0, true)];
    // Without the hidden clipping path, the small member would clip in its place.
    let hidden_mask = [(0.0, 10.0, false), (0.0, 50.0, true), (0.0, 100.0, true)];
    let cases = [("pathfinder.add", add), ("pathfinder.intersect", intersect), ("pathfinder.add", hidden_mask)];
    for ((effect, members), on_top) in cases.into_iter().flat_map(|case| [(case, false), (case, true)]) {
        let mut s = Session::new();
        let mut doc = Document::new(200.0, 200.0);
        let at = doc.artboards[0].rect.origin();
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let mut squares = members.map(|(x, side, visible)| {
            let origin = Point::new(at.x + x, at.y);
            let mut n = Node::path(doc.alloc_id(), shapes::rectangle(Rect::from_origin_size(origin, (side, side))), look.clone());
            n.visible = visible;
            n
        });
        squares[0].set_clipping_path(true);
        if on_top {
            squares.rotate_left(1);
        }
        let layer = Arc::make_mut(&mut doc.layers[0]);
        let NodeKind::Layer { clip, children, .. } = &mut layer.kind else { panic!("expected a layer") };
        *clip = true;
        *children = squares.into_iter().map(Arc::new).collect();
        layer.appearance.effects.push(Effect { id: effect.into(), params: json!({}), visible: true });
        s.add_document(doc, None);
        for layer_shown in [true, false] {
            Arc::make_mut(&mut Arc::make_mut(&mut s.doc_mut().unwrap().doc).layers[0]).visible = layer_shown;
            let r = s.execute("document.export", &json!({"format": "svg", "useArtboards": false, "hiddenLayers": true})).unwrap();
            let (w, h) = view_size(std::str::from_utf8(&b64(&r)).unwrap());
            let square = (w - 100.0).abs() <= 1.0 && (h - 100.0).abs() <= 1.0;
            assert!(square, "{effect}, clipping path on top {on_top}, layer shown {layer_shown}: {w} × {h}");
        }
    }
}

#[test]
fn export_for_screens_of_the_full_document_holds_its_brush_art() {
    let (mut s, _, _) = nib_session();
    let r = s.execute("document.exportForScreens", &json!({"fullDocument": true, "formats": [{"format": "png"}]})).unwrap();
    let (w, h) = png_size(&b64(&r["files"][0]));
    assert!((w - 20.0).abs() <= 1.0 && (h - 40.0).abs() <= 1.0, "{w} × {h}");
}

#[test]
fn export_selection_crops_to_the_brush_art() {
    let (mut s, id, at) = nib_session();
    let nib = NIB + at.to_vec2();
    let r = s.execute("document.exportSelection", &json!({"format": "svg"})).unwrap();
    let v: Vec<f64> = r["bounds"].as_array().unwrap().iter().map(|n| n.as_f64().unwrap()).collect();
    let b = Rect::new(v[0], v[1], v[0] + v[2], v[1] + v[3]);
    assert!(near(b, nib, 0.5), "{b:?}");
    let doc = &s.doc().unwrap().doc;
    let b = export::export_crop(doc, &[id]).unwrap();
    assert!(near(b, nib, 0.5), "{b:?}");
}

/// The crop of a brushed member of a larger clip group holds its brush art, and an export that
/// measures paths crops to the stroke.
#[test]
fn a_clipped_member_is_cropped_to_its_brush_art() {
    let (mut s, id, at) = nib_session();
    let clip = json!({"x": at.x + 5.0, "y": at.y + 5.0, "width": 90, "height": 90});
    let clip = s.execute("shape.rectangle", &clip).unwrap()["id"].as_u64().unwrap();
    s.execute("object.clippingMask.make", &json!({"ids": [clip, id]})).unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let st = s.doc().unwrap();
    for (format, want) in [("png", NIB), ("dxf", Rect::new(49.5, 40.0, 50.5, 60.0))] {
        let (_, b) = selection_doc(st, "document.exportSelection", format).unwrap();
        assert!(near(b, want + at.to_vec2(), 1.0), "{format}: {b:?}");
    }
}

/// [`ObjectCrops`] gives objects in plain, clipping and transformed groups, a clipping path, objects
/// in a hidden layer, layers and groups the crop [`export_crop`] gives them.
#[test]
fn object_crops_match_the_crop_of_an_isolated_object() {
    let (s, top, at) = nib_session();
    let mut doc = Document::clone(&s.doc().unwrap().doc);
    let layer = doc.layers[0].id;
    let look = Appearance::clone(&doc.node(top).unwrap().appearance);
    let line = |doc: &mut Document, x: f64| {
        Arc::new(Node::path(doc.alloc_id(), shapes::line(Point::new(at.x + x, at.y + 40.0), Point::new(at.x + x, at.y + 60.0)), look.clone()))
    };

    let nested = line(&mut doc, 20.0);
    let nested_id = nested.id;
    let group = Node::group(doc.alloc_id(), vec![nested]);
    let group = doc.insert(Some(layer), 1, group).unwrap();

    let mut clip = Node::path(
        doc.alloc_id(),
        shapes::rectangle(Rect::new(at.x + 60.0, at.y + 35.0, at.x + 80.0, at.y + 65.0)),
        Appearance::basic(Paint::None, Paint::None, 0.0),
    );
    if let NodeKind::Path { clipping, .. } = &mut clip.kind {
        *clipping = true;
    }
    let clip_id = clip.id;
    let member = line(&mut doc, 70.0);
    let member_id = member.id;
    let clipped = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), member], clip: true });
    doc.insert(Some(layer), 2, clipped).unwrap();

    let hidden = line(&mut doc, 10.0);
    let hidden_id = hidden.id;
    let mut hidden_layer = Node::layer(doc.alloc_id(), "Hidden", LayerColor::Preset(1));
    hidden_layer.visible = false;
    hidden_layer.children_mut().unwrap().push(hidden);
    doc.insert(None, 1, hidden_layer).unwrap();

    let moved = line(&mut doc, 30.0);
    let moved_id = moved.id;
    let mut transformed = Node::group(doc.alloc_id(), vec![moved]);
    transformed.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 30}), visible: true });
    doc.insert(Some(layer), 3, transformed).unwrap();

    let drawn = doc.without_template_sublayers();
    let crops = ObjectCrops::new(&doc, &drawn);
    for id in [top, nested_id, member_id, clip_id, hidden_id, layer, group, moved_id] {
        let expected = export::export_crop(&doc, &[id]);
        assert!(expected.is_some(), "{id:?}");
        assert_eq!(crops.get(id, false).map(|(crop, _)| crop), expected, "{id:?}");
    }
    // The box that picks the artboard of a CSS rule leaves out the brush art.
    let (crop, art) = crops.get(top, true).unwrap();
    assert!(crop.width() > 19.0 && art.width() < 2.0, "{crop:?}, {art:?}");
}

/// The box that picks the artboard of a CSS rule leaves out brush art wherever it is drawn: by the
/// brushed lines of a blend, by a line that a Transform effect moves and in the art of a symbol.
#[test]
fn the_box_that_picks_a_css_rules_artboard_leaves_out_all_brush_art() {
    let (s, top, at) = nib_session();
    let mut doc = Document::clone(&s.doc().unwrap().doc);
    let layer = doc.layers[0].id;
    let look = Appearance::clone(&doc.node(top).unwrap().appearance);
    let line = |doc: &mut Document, x: f64| {
        Node::path(doc.alloc_id(), shapes::line(Point::new(at.x + x, at.y + 40.0), Point::new(at.x + x, at.y + 60.0)), look.clone())
    };
    let blend = |doc: &mut Document| {
        let children = vec![Arc::new(line(doc, 50.0)), Arc::new(line(doc, 60.0))];
        Node::new(doc.alloc_id(), NodeKind::Blend { children, spec: Box::default() })
    };

    let blended = blend(&mut doc);
    let mut moved = line(&mut doc, 50.0);
    moved.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 10}), visible: true });
    let art = blend(&mut doc);
    doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Nib Blend".into(), art: Arc::new(art) });
    let placed = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Nib Blend".into(), xf: craft_geom::Affine::IDENTITY });

    // Each object with a plain square from x 0 to 10. Without brush art they all end at x 60, plus
    // the reach of a 1 pt stroke, up to 5 pt with its miter limit.
    let cases = [("a blend", blended), ("a Transform effect", moved), ("a symbol", placed)].map(|(what, n)| {
        let square = Node::path(
            doc.alloc_id(),
            shapes::rectangle(Rect::new(at.x, at.y + 40.0, at.x + 10.0, at.y + 60.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        let group = Node::group(doc.alloc_id(), vec![Arc::new(square), Arc::new(n)]);
        (what, doc.insert(Some(layer), 0, group).unwrap())
    });
    let drawn = doc.without_template_sublayers();
    let crops = ObjectCrops::new(&doc, &drawn);
    for (what, id) in cases {
        let (crop, art) = crops.get(id, true).unwrap();
        assert!(crop.x1 >= at.x + 69.5, "{what}: the crop holds the 20 pt nib: {crop:?}");
        assert!(art.x0 == at.x && art.x1 >= at.x + 60.0 && art.x1 <= at.x + 65.5, "{what}: {art:?}");
        assert!(art.y0 >= at.y + 34.5 && art.y1 <= at.y + 65.5, "{what}: {art:?}");
    }
}

/// The picture of a brushed line in exported CSS has the size its rule gives, so the page shows the
/// art where the rule puts it.
#[test]
fn a_css_picture_has_the_size_of_its_rule() {
    let (mut s, _, _) = nib_session();
    let opts = json!({"rasterize": true, "position": true});
    let r = s.execute("css.export", &opts).unwrap();
    let css = r["data"].as_str().unwrap();
    let px = |key: &str| -> f64 {
        let prefix = format!("{key}: ");
        let value = css.lines().find_map(|l| l.trim().strip_prefix(&prefix)).unwrap_or_else(|| panic!("{key} in {css}"));
        value.trim_end_matches("px;").parse().unwrap()
    };
    let (w, h) = png_size(&b64(&r["images"][0]));
    let (width, height) = (px("width"), px("height"));
    for (key, expected) in [("left", NIB.x0), ("top", NIB.y0), ("width", NIB.width()), ("height", NIB.height())] {
        assert!((px(key) - expected).abs() <= 0.5, "{key}: {css}");
    }
    // The picture has whole pixels.
    assert!((w - width).abs() <= 1.0 && (h - height).abs() <= 1.0, "{w} × {h} for {width} × {height}");
    let selection = s.execute("css.selection", &opts).unwrap();
    assert_eq!(selection["css"].as_str().unwrap(), css.trim_end());
}

/// HP-GL, DXF and DWG measure the document or selection where its effects draw it: a line at x 50
/// with a Transform effect that moves it by 30 pt is measured at x 80.
#[test]
fn a_cad_page_holds_what_effects_draw() {
    let (s, id, at) = nib_session();
    let mut doc = Document::clone(&s.doc().unwrap().doc);
    let line = doc.node_mut(id).unwrap();
    line.appearance.stroke_mut().unwrap().brush = None;
    line.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 30}), visible: true });
    let mut s = Session::new();
    s.add_document(doc.clone(), None);
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    // A 1 pt stroke reaches up to 5 pt past the line with its miter limit.
    let drawn = |x0: f64, x1: f64| x0 >= at.x + 74.5 && x1 <= at.x + 85.5;
    for format in ["hpgl", "dxf", "dwg"] {
        let b = export_art_bounds(&doc, format).unwrap();
        assert!(drawn(b.x0, b.x1), "{format}: {b:?}");
        // DWG writing is unavailable in some builds.
        if format != "dwg" {
            let r = s.execute("document.exportSelection", &json!({"format": format})).unwrap();
            let (x, w) = (r["bounds"][0].as_f64().unwrap(), r["bounds"][2].as_f64().unwrap());
            assert!(drawn(x, x + w), "{format}: {r}");
        }
    }
}

/// Fit to Artwork Bounds sizes the artboard to the brush art, also when only that art is on it, and
/// an artboard that fits it records no undo step.
#[test]
fn an_artboard_fits_its_brush_art() {
    let (mut s, _, at) = nib_session();
    let nib = NIB + at.to_vec2();
    // The second artboard lies between the brush art's left edge and the 1 pt line.
    for board in [Rect::new(at.x, at.y, at.x + 100.0, at.y + 100.0), Rect::new(at.x + 30.0, at.y + 40.0, at.x + 45.0, at.y + 60.0)] {
        Arc::make_mut(&mut s.doc_mut().unwrap().doc).artboards[0].rect = board;
        assert!(s.doc().unwrap().any_art_to_fit(&[0]), "the command is on for {board:?}");
        s.execute("artboard.fitToArt", &json!({"index": 0})).unwrap();
        let fitted = s.doc().unwrap().doc.artboards[0].rect;
        assert!(near(fitted, nib, 0.5), "{board:?}: {fitted:?}");
        let before = s.doc().unwrap().doc.clone();
        s.execute("artboard.fitToArt", &json!({"index": 0})).unwrap();
        assert!(Arc::ptr_eq(&before, &s.doc().unwrap().doc), "the artboard already fits");
    }
}

/// Fit to Selected Art sizes the artboard to the brush art of the selected object and to what its
/// effects paint, and leaves out the brush art of an object that is not selected.
#[test]
fn an_artboard_fits_the_brush_art_and_effects_of_the_selection() {
    let (mut s, id, at) = nib_session();
    let nib = NIB + at.to_vec2();
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let look = Appearance::clone(&doc.node(id).unwrap().appearance);
    let (other, layer) = (doc.alloc_id(), doc.layers[0].id);
    let line = shapes::line(Point::new(at.x + 200.0, at.y + 40.0), Point::new(at.x + 200.0, at.y + 60.0));
    doc.insert(Some(layer), 1, Node::path(other, line, look)).unwrap();
    s.execute("artboard.fitToSelection", &json!({"index": 0})).unwrap();
    let fitted = s.doc().unwrap().doc.artboards[0].rect;
    assert!(near(fitted, nib, 0.5), "{fitted:?}");

    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let shadow = Effect { id: "stylize.dropShadow".into(), params: json!({"x": 30, "y": 0, "blur": 0}), visible: true };
    doc.node_mut(id).unwrap().appearance.effects.push(shadow);
    s.execute("artboard.fitToSelection", &json!({"index": 0})).unwrap();
    let fitted = s.doc().unwrap().doc.artboards[0].rect;
    assert!(fitted.x1 > nib.x1 + 28.0 && fitted.x1 < at.x + 190.0, "with a shadow 30 pt to the right: {fitted:?}");
}

/// A selected member of a clipping group is measured on its own and not by the clip, and one member
/// of a compound path with the compound path's plain stroke. An effect or a brushed stroke on the
/// compound path makes the whole count, and a compound shape always counts whole. Guides count only
/// when they are all that is selected.
#[test]
fn an_artboard_fits_selected_members_and_guides() {
    let (mut s, top, at) = nib_session();
    let nib = NIB + at.to_vec2();
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let layer = doc.layers[0].id;
    let look = Appearance::clone(&doc.node(top).unwrap().appearance);
    let line = |doc: &mut Document, x: f64, look: Appearance| {
        Arc::new(Node::path(doc.alloc_id(), shapes::line(Point::new(at.x + x, at.y + 40.0), Point::new(at.x + x, at.y + 60.0)), look))
    };

    let plain = Appearance::basic(Paint::None, Paint::None, 0.0);
    let mut clip = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(at.x, at.y, at.x + 400.0, at.y + 400.0)), plain.clone());
    if let NodeKind::Path { clipping, .. } = &mut clip.kind {
        *clipping = true;
    }
    let member = line(doc, 50.0, look.clone());
    let clipped = member.id;
    let group = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), member], clip: true });
    doc.insert(Some(layer), 1, group).unwrap();

    let members = vec![line(doc, 50.0, plain.clone()), line(doc, 150.0, plain.clone())];
    let (left_member, right_member) = (members[0].id, members[1].id);
    let mut compound = Node::new(doc.alloc_id(), NodeKind::Compound { children: members, rule: craft_geom::FillRule::NonZero });
    // Brushed strokes that are turned off, have no paint or are fully transparent do not count, nor do
    // effects that are turned off.
    let shadow = |x: f64, visible: bool| Effect { id: "stylize.dropShadow".into(), params: json!({"x": x, "y": 0, "blur": 0}), visible };
    let mut stroked = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 10.0);
    stroked.effects.push(shadow(30.0, false));
    stroked.stroke_mut().unwrap().effects.push(shadow(30.0, false));
    let [mut hidden, mut blank, mut clear] = [(); 3].map(|()| look.stroke().unwrap().clone());
    hidden.visible = false;
    blank.paint = Paint::None;
    clear.opacity = 0.0;
    stroked.items.extend([hidden, blank, clear].map(AppearanceItem::Stroke));
    compound.appearance = stroked.clone().into();
    let compound_id = compound.id;
    doc.insert(Some(layer), 2, compound).unwrap();
    let ten = |x: f64| Rect::new(at.x + x - 5.0, at.y + 40.0, at.x + x + 5.0, at.y + 60.0);

    let shaped = [50.0, 150.0].map(|x| {
        let r = Rect::new(at.x + x, at.y + 40.0, at.x + x + 20.0, at.y + 60.0);
        Arc::new(Node::path(doc.alloc_id(), shapes::rectangle(r), plain.clone()))
    });
    let shape_member = shaped[1].id;
    let mut shape = Node::group(doc.alloc_id(), shaped.to_vec());
    shape.extras_mut().compound_shape = true;
    shape.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
    doc.insert(Some(layer), 3, shape).unwrap();
    let shape_box = Rect::new(at.x + 50.0, at.y + 40.0, at.x + 170.0, at.y + 60.0);

    let mut guide = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(at.x + 300.0, at.y, at.x + 320.0, at.y + 30.0)), plain);
    if let NodeKind::Path { guide, .. } = &mut guide.kind {
        *guide = true;
    }
    let guide_id = guide.id;
    doc.insert(Some(layer), 4, guide).unwrap();

    let guide_box = Rect::new(at.x + 300.0, at.y, at.x + 320.0, at.y + 30.0);
    for (what, ids, want) in [
        ("a clipped member", vec![clipped], nib),
        ("a compound path's member", vec![right_member], ten(150.0)),
        ("both members", vec![right_member, left_member], ten(50.0).union(ten(150.0))),
        ("a compound shape's member", vec![shape_member], shape_box),
        ("a line and a guide", vec![top, guide_id], nib),
        ("a guide", vec![guide_id], guide_box),
    ] {
        s.doc_mut().unwrap().selection.objects = ids;
        s.execute("artboard.fitToSelection", &json!({"index": 0})).unwrap();
        let fitted = s.doc().unwrap().doc.artboards[0].rect;
        assert!(near(fitted, want, 0.5), "{what}: {fitted:?}");
    }

    // A stroke of the compound path with one of these goes by the outline of the whole.
    s.doc_mut().unwrap().selection.objects = vec![right_member];
    type Change<'a> = &'a dyn Fn(&mut StrokeLayer);
    let changes: [(&str, Change); 6] = [
        ("aligned inside", &|stroke| stroke.align = StrokeAlign::Inside),
        ("aligned outside", &|stroke| stroke.align = StrokeAlign::Outside),
        ("a start arrowhead", &|stroke| stroke.start_arrow = Some(Arrowhead::Triangle)),
        ("an end arrowhead", &|stroke| stroke.end_arrow = Some(Arrowhead::Triangle)),
        ("a width profile", &|stroke| stroke.profile = Some(WidthProfile::lens())),
        ("an effect on the stroke", &|stroke| stroke.effects.push(shadow(0.0, true))),
    ];
    for (what, change) in changes {
        let mut look = stroked.clone();
        // The 10 pt stroke, below the ones that paint nothing.
        change(look.items.iter_mut().find_map(|i| if let AppearanceItem::Stroke(s) = i { Some(s) } else { None }).unwrap());
        let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        doc.node_mut(compound_id).unwrap().appearance = look.into();
        s.execute("artboard.fitToSelection", &json!({"index": 0})).unwrap();
        let fitted = s.doc().unwrap().doc.artboards[0].rect;
        assert!(fitted.x0 < at.x + 51.0 && fitted.x1 > at.x + 149.0, "{what}: {fitted:?}");
    }

    // Turned a quarter about its center by an effect, the compound path with its plain stroke lies
    // above and below that center.
    let mut turned = stroked;
    turned.effects = vec![Effect { id: "distort.transform".into(), params: json!({"rotate": 90}), visible: true }];
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.node_mut(compound_id).unwrap().appearance = turned.into();
    s.execute("artboard.fitToSelection", &json!({"index": 0})).unwrap();
    let fitted = s.doc().unwrap().doc.artboards[0].rect;
    assert!(fitted.contains(Point::new(at.x + 100.0, at.y)) && fitted.contains(Point::new(at.x + 100.0, at.y + 100.0)), "{fitted:?}");

    // A brushed stroke makes the whole count.
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.node_mut(compound_id).unwrap().appearance = look.into();
    s.execute("artboard.fitToSelection", &json!({"index": 0})).unwrap();
    let fitted = s.doc().unwrap().doc.artboards[0].rect;
    assert!(near(fitted, nib.union(nib + Vec2::new(100.0, 0.0)), 0.5), "{fitted:?}");
}

/// A selected member of a compound path inside another goes by the outer one's plain stroke, which
/// draws it. A template layer in a selected group with an effect does not count. A blend's key counts
/// where the blend draws it, a quarter turn from where it is stored.
#[test]
fn an_artboard_fits_nested_members_and_turned_keys() {
    let (mut s, top, at) = nib_session();
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let layer = doc.layers[0].id;
    let brushed = Appearance::clone(&doc.node(top).unwrap().appearance);
    let stroked = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 10.0);
    let line = |doc: &mut Document, x: f64, look: &Appearance| {
        let along = shapes::line(Point::new(at.x + x, at.y + 40.0), Point::new(at.x + x, at.y + 60.0));
        Arc::new(Node::path(doc.alloc_id(), along, look.clone()))
    };

    let plain = Appearance::basic(Paint::None, Paint::None, 0.0);
    let inner = vec![line(doc, 150.0, &plain), line(doc, 250.0, &plain)];
    let member = inner[0].id;
    let mut inner = Node::new(doc.alloc_id(), NodeKind::Compound { children: inner, rule: craft_geom::FillRule::NonZero });
    inner.appearance = brushed.into();
    let parts = vec![line(doc, 50.0, &plain), Arc::new(inner)];
    let mut outer = Node::new(doc.alloc_id(), NodeKind::Compound { children: parts, rule: craft_geom::FillRule::NonZero });
    outer.appearance = stroked.clone().into();
    doc.insert(Some(layer), 1, outer).unwrap();

    let far = line(doc, 350.0, &stroked);
    let mut template = Node::layer(doc.alloc_id(), "Template", LayerColor::Preset(1));
    if let NodeKind::Layer { template, children, .. } = &mut template.kind {
        *template = true;
        children.push(far);
    }
    let members = vec![line(doc, 50.0, &stroked), Arc::new(template)];
    let mut group = Node::group(doc.alloc_id(), members);
    // Half a turn about the center of the group's art.
    group.appearance = Appearance {
        effects: vec![Effect { id: "distort.transform".into(), params: json!({"rotate": 180}), visible: true }],
        ..Appearance::basic(Paint::None, Paint::None, 0.0)
    }
    .into();
    let group_id = group.id;
    doc.insert(Some(layer), 2, group).unwrap();

    // Both keys lie on the first anchor of a closed square spine, so the second one, a lap on, is
    // turned to the direction of the side that closes the square.
    let corner = Point::new(at.x + 50.0, at.y + 50.0);
    let square = [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)].map(|(x, y)| corner + Vec2::new(x, y));
    let filled = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let keys = [(); 2].map(|()| {
        let tall = Rect::from_center_size(corner, (10.0, 20.0));
        Arc::new(Node::path(doc.alloc_id(), shapes::rectangle(tall), filled.clone()))
    });
    let key = keys[1].id;
    let spec = BlendSpec {
        orientation: BlendOrientation::AlignToPath,
        spine: Some(PathData::single(SubPath::polyline(&square, true))),
        key_anchors: vec![0, 0],
        ..Default::default()
    };
    let blend = Node::new(doc.alloc_id(), NodeKind::Blend { children: keys.to_vec(), spec: Box::new(spec) });
    doc.insert(Some(layer), 3, blend).unwrap();

    let ten = |x: f64| Rect::new(at.x + x - 5.0, at.y + 40.0, at.x + x + 5.0, at.y + 60.0);
    let mut fitted = |id: NodeId| {
        s.doc_mut().unwrap().selection.objects = vec![id];
        s.execute("artboard.fitToSelection", &json!({"index": 0})).unwrap();
        s.doc().unwrap().doc.artboards[0].rect
    };
    let nested = fitted(member);
    assert!(near(nested, ten(150.0), 0.5), "a member of a nested compound path: {nested:?}");
    let grouped = fitted(group_id);
    assert!(grouped.contains(corner) && grouped.x1 < at.x + 150.0, "a group with a template layer: {grouped:?}");
    let turned = fitted(key);
    assert!(near(turned, Rect::from_center_size(corner, (20.0, 10.0)), 0.5), "a turned key: {turned:?}");
}

/// A click of the Artboard tool on an object fits a new artboard to its brush art as Fit to Selected
/// Art does, and a second click selects that artboard. The tool's cursor measures the object once for
/// a version of the document.
#[test]
fn an_artboard_tool_click_fits_brush_art_and_finds_its_artboard_again() {
    use crate::ViewInfo;
    use crate::tests::previewbounds::{steady_live_inputs, with_steady_reads};
    use vectorcraft_tools::{Mods, PointerEvent, PointerKind};
    let (mut s, id, at) = nib_session();
    let on = Point::new(at.x + 50.0, at.y + 50.0);
    s.select_tool("artboard", ViewInfo::default()).unwrap();
    for click in ["first", "second"] {
        s.set_tool_option("active", &json!(0));
        s.pointer(&PointerEvent::new(PointerKind::Down, on.x, on.y), ViewInfo::default()).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, on.x, on.y), ViewInfo::default()).unwrap();
        let boards = &s.doc().unwrap().doc.artboards;
        assert_eq!(boards.len(), 2, "the {click} click");
        assert!(near(boards[1].rect, NIB + at.to_vec2(), 0.5), "{:?}", boards[1].rect);
        assert_eq!(s.tool_options()["active"], 1, "the {click} click makes the fitted artboard active");
    }

    let measures = || crate::doc_state::CLICKED_ART_MEASURES.with(std::cell::Cell::get);
    let _steady = steady_live_inputs();
    let (unchanged, changed) = with_steady_reads(|| {
        s.cursor(on, Mods::default(), ViewInfo::default());
        let before = measures();
        for dy in [-3.0, 0.0, 3.0] {
            s.cursor(Point::new(on.x, on.y + dy), Mods::default(), ViewInfo::default());
        }
        let unchanged = measures() - before;
        let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        doc.node_mut(id).unwrap().appearance.stroke_mut().unwrap().width += 1.0;
        s.cursor(on, Mods::default(), ViewInfo::default());
        (unchanged, measures() - before - unchanged)
    });
    assert_eq!(unchanged, 0, "the document has not changed");
    assert_eq!(changed, 1, "a changed document is measured again");
}

/// HP-GL, DXF and DWG measure a brushed stroke of the document or selection by its width.
#[test]
fn a_cad_page_leaves_out_brush_art() {
    let (mut s, _, at) = nib_session();
    let doc = s.doc().unwrap().doc.clone();
    for format in ["hpgl", "dxf", "dwg"] {
        let b = export_art_bounds(&doc, format).unwrap();
        assert!(b.x0 > at.x + 48.0 && b.x1 < at.x + 52.0, "{format}: {b:?}");
        // DWG writing is unavailable in some builds.
        if format != "dwg" {
            let r = s.execute("document.exportSelection", &json!({"format": format})).unwrap();
            let (x, w) = (r["bounds"][0].as_f64().unwrap(), r["bounds"][2].as_f64().unwrap());
            assert!(x > at.x + 48.0 && w < 4.0, "{format}: {r}");
        }
    }
}

/// The page of an HP-GL plot, which draws a brushed stroke along its path in live objects too, leaves out
/// the brush art of a blend, an envelope or a repeat, and of a blend in a clip group whose clip is larger
/// than its brush art. DXF and DWG files hold that brush art, and so do their pages.
#[test]
fn only_an_hpgl_page_leaves_out_the_brush_art_of_live_objects() {
    use vectorcraft_doc::{EnvelopeKind, RepeatKind, RepeatSpec};
    let (s, top, at) = nib_session();
    let mut base = Document::clone(&s.doc().unwrap().doc);
    let layer = base.layers[0].id;
    let look = Appearance::clone(&base.node(top).unwrap().appearance);
    base.remove(top).unwrap();
    let line = |doc: &mut Document, x: f64| {
        Arc::new(Node::path(doc.alloc_id(), shapes::line(Point::new(at.x + x, at.y + 40.0), Point::new(at.x + x, at.y + 60.0)), look.clone()))
    };
    let blend = |doc: &mut Document| {
        let children = vec![line(doc, 50.0), line(doc, 60.0)];
        Node::new(doc.alloc_id(), NodeKind::Blend { children, spec: Box::default() })
    };
    let envelope = |doc: &mut Document| {
        let content = vec![line(doc, 50.0), line(doc, 60.0)];
        let kind = Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 0 });
        let (options, frame) = (Default::default(), Box::default());
        Node::new(doc.alloc_id(), NodeKind::Envelope { content, kind, fidelity: 100.0, editing: false, options, frame })
    };
    let repeat = |doc: &mut Document| {
        let kind = RepeatKind::Mirror { angle: 90.0, center: Point::new(at.x + 55.0, at.y + 50.0) };
        let source = vec![line(doc, 50.0)];
        Node::new(doc.alloc_id(), NodeKind::Repeat(RepeatSpec { kind, source }))
    };
    let clipped = |doc: &mut Document| {
        let area = shapes::rectangle(Rect::new(at.x + 5.0, at.y + 5.0, at.x + 95.0, at.y + 95.0));
        let mut clip = Node::path(doc.alloc_id(), area, Appearance::basic(Paint::None, Paint::None, 0.0));
        if let NodeKind::Path { clipping, .. } = &mut clip.kind {
            *clipping = true;
        }
        let member = blend(doc);
        Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(member)], clip: true })
    };
    let cases = [
        ("a blend", blend(&mut base)),
        ("an envelope", envelope(&mut base)),
        ("a repeat", repeat(&mut base)),
        ("a clipped blend", clipped(&mut base)),
    ];
    for (what, n) in cases {
        let mut d = base.clone();
        let mut picked = n.id;
        // The blend in the clip group is selected; the page of the whole group is its clip.
        let in_clip = matches!(n.kind, NodeKind::Group { .. });
        if in_clip {
            picked = n.children().unwrap()[1].id;
        }
        d.insert(Some(layer), 0, n).unwrap();
        // The lines end at x 50 and 60, plus the reach of a 1 pt stroke, up to 5 pt with its miter
        // limit. The 20 pt nib would reach 10 pt.
        let plain = |b: Rect| b.x0 >= at.x + 44.5 && b.x1 <= at.x + 65.5 && b.y0 >= at.y + 34.5 && b.y1 <= at.y + 65.5;
        let holds_nib = |b: Rect| b.x0 <= at.x + 40.5 && b.x1 >= at.x + 69.5;
        let mut s = Session::new();
        s.add_document(d, None);
        s.execute("select.set", &json!({"ids": [picked]})).unwrap();
        let st = s.doc().unwrap();
        for format in ["hpgl", "dxf", "dwg", "png"] {
            let fits = |b: Rect| if format == "hpgl" { plain(b) } else { holds_nib(b) };
            if !in_clip {
                let b = export_art_bounds(&st.doc, format).unwrap();
                assert!(fits(b), "{format} of {what}: {b:?}");
            }
            let (_, b) = selection_doc(st, "document.exportSelection", format).unwrap();
            assert!(fits(b), "{format} of {what} selected: {b:?}");
        }
    }
}

/// The page of a DXF or DWG file holds the brush art of the objects in a live object: here a blend of
/// brushed lines at x 50 and 60, whose 20 pt nib paints from x 40 to 70.
#[test]
fn a_cad_page_holds_the_brush_art_in_a_blend() {
    let (s, top, at) = nib_session();
    let mut doc = Document::clone(&s.doc().unwrap().doc);
    let (layer, first) = (doc.layers[0].id, doc.remove(top).unwrap());
    let line = shapes::line(Point::new(at.x + 60.0, at.y + 40.0), Point::new(at.x + 60.0, at.y + 60.0));
    let second = Arc::new(Node::path(doc.alloc_id(), line, Appearance::clone(&first.appearance)));
    let blend = Node::new(doc.alloc_id(), NodeKind::Blend { children: vec![first, second], spec: Box::default() });
    let id = doc.insert(Some(layer), 0, blend).unwrap();
    let mut s = Session::new();
    s.add_document(doc.clone(), None);
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    for format in ["dxf", "dwg"] {
        let b = export_art_bounds(&doc, format).unwrap();
        assert!(b.x0 <= at.x + 40.5 && b.x1 >= at.x + 69.5, "{format}: {b:?}");
        // DWG writing is unavailable in some builds.
        if format != "dwg" {
            let r = s.execute("document.exportSelection", &json!({"format": format})).unwrap();
            let (x, w) = (r["bounds"][0].as_f64().unwrap(), r["bounds"][2].as_f64().unwrap());
            assert!(x <= at.x + 40.5 && x + w >= at.x + 69.5, "{format}: {r}");
        }
    }
}

/// DXF and DWG, and Fit to Artwork Bounds, leave room for the brush art of a blend's lines, and HP-GL,
/// which plots along the lines, does not.
/// Fit to Artwork Bounds leaves out a square beside the artboard, which the pages hold.
#[test]
fn a_cad_page_and_a_fitted_artboard_leave_room_for_the_brush_art_of_a_blend() {
    let (s, line, at) = nib_session();
    let mut doc = Document::clone(&s.doc().unwrap().doc);
    let layer = doc.layers[0].id;
    let look = Appearance::clone(&doc.node(line).unwrap().appearance);
    // The blend's lines are at x 50 and 60, so its brush art ends at x 70.
    let children = [50.0, 60.0]
        .map(|x| {
            let path = shapes::line(Point::new(at.x + x, at.y + 40.0), Point::new(at.x + x, at.y + 60.0));
            Arc::new(Node::path(doc.alloc_id(), path, look.clone()))
        })
        .to_vec();
    let blend = Node::new(doc.alloc_id(), NodeKind::Blend { children, spec: Box::default() });
    let blend = doc.insert(Some(layer), 0, blend).unwrap();
    let square = Node::path(
        doc.alloc_id(),
        shapes::rectangle(Rect::new(at.x + 200.0, at.y + 40.0, at.x + 220.0, at.y + 60.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    doc.insert(Some(layer), 0, square).unwrap();
    let mut s = Session::new();
    s.add_document(doc.clone(), None);
    s.execute("select.set", &json!({"ids": [blend]})).unwrap();
    for format in ["hpgl", "dxf", "dwg"] {
        let b = export_art_bounds(&doc, format).unwrap();
        assert!(b.x1 >= at.x + 220.0, "{format}: the page holds the square: {b:?}");
        // DWG writing is unavailable in some builds.
        if format != "dwg" {
            let r = s.execute("document.exportSelection", &json!({"format": format})).unwrap();
            let (x, w) = (r["bounds"][0].as_f64().unwrap(), r["bounds"][2].as_f64().unwrap());
            if format == "hpgl" {
                // A 1 pt stroke reaches up to 5 pt past the last line with its miter limit.
                assert!(x + w >= at.x + 60.0 && x + w <= at.x + 65.5, "{format}: the crop holds the strokes without the brush art: {r}");
            } else {
                assert!(x + w >= at.x + 69.5, "{format}: the crop leaves room for the brush art: {r}");
            }
        }
    }
    s.execute("artboard.fitToArt", &json!({"index": 0})).unwrap();
    let fitted = s.doc().unwrap().doc.artboards[0].rect;
    assert!(fitted.x1 >= at.x + 69.5 && fitted.x1 < at.x + 200.0, "{fitted:?}");
}
