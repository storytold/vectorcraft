//! Exports whose page or crop is the size of their art hold the brush art of brushed strokes: EPS,
//! PNG, PDF and SVG of the art's bounds, Export for Screens of the full document, Save for Web,
//! Export Selection and the pictures of copied objects. HP-GL measures its page by plain paths and
//! strokes. DXF and DWG do too, but for the brush art of the strokes in live objects.

use std::sync::Arc;

use craft_geom::{Point, Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, Document, Effect, LayerColor, Node, NodeId, NodeKind};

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
    for (effect, members) in [("pathfinder.add", add), ("pathfinder.intersect", intersect)] {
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
            assert!(square, "{effect}, layer shown {layer_shown}: {w} × {h}");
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
        let expected = export_crop(&doc, &[id]);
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

/// HP-GL, DXF and DWG measure the document or selection by its plain paths and strokes.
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
