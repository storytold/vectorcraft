//! Exports whose page or crop is the size of their art hold the brush art of brushed strokes: EPS,
//! PNG, PDF and SVG of the art's bounds, Export for Screens of the full document, Save for Web and
//! Export Selection. HP-GL, DXF and DWG measure their pages by plain paths and strokes.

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

/// The same with the brushed line in a blend, an envelope or a repeat, and with the blend in a clip
/// group whose clip is larger than its brush art.
#[test]
fn a_cad_page_leaves_out_the_brush_art_of_live_objects() {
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
        let mut s = Session::new();
        s.add_document(d, None);
        s.execute("select.set", &json!({"ids": [picked]})).unwrap();
        let st = s.doc().unwrap();
        for format in ["hpgl", "dxf", "dwg"] {
            if !in_clip {
                let b = export_art_bounds(&st.doc, format).unwrap();
                assert!(plain(b), "{format} of {what}: {b:?}");
            }
            let (_, b) = selection_doc(st, "document.exportSelection", format).unwrap();
            assert!(plain(b), "{format} of {what} selected: {b:?}");
        }
        let (_, b) = selection_doc(st, "document.exportSelection", "png").unwrap();
        assert!(b.x0 <= at.x + 40.5 && b.x1 >= at.x + 69.5, "a PNG of {what} holds the nib: {b:?}");
    }
}
