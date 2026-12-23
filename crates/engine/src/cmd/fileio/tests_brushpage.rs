//! Exports whose page or crop is the size of their art hold the brush art of brushed strokes: EPS,
//! PNG, PDF and SVG of the art's bounds, Export for Screens of the full document, Save for Web and
//! Export Selection. HP-GL, DXF and DWG measure their pages by plain paths and strokes.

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
    let (b, _) = crate::cmd::webexport::region(&doc, &web).unwrap();
    assert!(near(b, nib, 0.5), "Save for Web: {b:?}");

    let png = b64(&s.execute("document.export", &json!({"format": "png", "useArtboards": false})).unwrap());
    let (w, h) = png_size(&png);
    assert!((w - 20.0).abs() <= 1.0 && (h - 40.0).abs() <= 1.0, "{w} × {h}");
}

/// The width and height of the `viewBox` of an SVG file.
fn view_size(svg: &str) -> (f64, f64) {
    let view = svg.split_once("viewBox=\"").unwrap().1.split('"').next().unwrap();
    let v: Vec<f64> = view.split_whitespace().map(|n| n.parse().unwrap()).collect();
    (v[2], v[3])
}

/// An SVG of the art's bounds, an SVG of a document without artboards and the SVG of copied objects
/// are the size of the brush art. A drop shadow's reach counts too.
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
        assert_eq!(crops.get(id), expected, "{id:?}");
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
