//! Inline graphics in text drawn on the canvas and written to SVG and PDF: a symbol (a red
//! circle drawn in code) set inline in a line of type.

use craft_geom::Rect;
use serde_json::{Value, json};
use vectorcraft_doc::{Document, NodeId, NodeKind, TextObject};
use vectorcraft_testkit::fixtures::{self, exec, id_of};
use vectorcraft_testkit::raster;

/// A session with a red circle symbol "Dot" (its instance deleted) and the point type
/// "Tap  now" (20 pt, baseline at y = 100) with the symbol inline after "Tap ".
fn setup(inline: bool) -> (vectorcraft_engine::Session, NodeId) {
    let mut s = fixtures::session_with(400.0, 300.0);
    fixtures::ellipse(&mut s, 300.0, 250.0, 20.0, 20.0);
    exec(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    exec(&mut s, "paint.setStroke", json!({"none": true}));
    exec(&mut s, "symbol.new", json!({"name": "Dot"}));
    exec(&mut s, "edit.clear", json!({}));
    // Type is painted with the current fill: black, not the circle's red.
    exec(&mut s, "paint.setFill", json!({"color": "#000000"}));
    let id = id_of(&exec(&mut s, "text.create", json!({"x": 20, "y": 100, "text": "Tap  now", "size": 20})));
    if inline {
        exec(&mut s, "text.insertInline", json!({"id": id.0, "at": 4, "symbol": "Dot"}));
    }
    exec(&mut s, "select.none", json!({}));
    (s, id)
}

fn doc(s: &vectorcraft_engine::Session) -> Document {
    (*s.doc().unwrap().doc).clone()
}

fn text(d: &Document, id: NodeId) -> TextObject {
    match &d.node(id).unwrap().kind {
        NodeKind::Text(t) => (**t).clone(),
        _ => panic!("not text"),
    }
}

/// Where the inline art lands, in document space.
fn art_rect(d: &Document, id: NodeId) -> Rect {
    let t = text(d, id);
    let l = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
    assert_eq!(l.inlines.len(), 1);
    t.xf.transform_rect_bbox(l.inlines[0].bounds)
}

fn red(p: [u8; 3]) -> bool {
    p[0] > 200 && p[1] < 80 && p[2] < 80
}

#[test]
fn canvas_draws_the_symbol_where_the_layout_puts_it() {
    let (s, id) = setup(true);
    let d = doc(&s);
    let r = art_rect(&d, id);
    // 20 pt tall at 20 pt type, on the pen after "Tap ", centred on the cap-height middle.
    assert!((r.height() - 20.0).abs() < 0.5 && (r.width() - 20.0).abs() < 0.5, "{r:?}");
    assert!(r.x0 > 50.0 && r.x0 < 70.0, "{r:?}");
    assert!(r.center().y < 100.0 && r.center().y > 90.0, "{r:?}");
    let img = raster::render_region(&d, Rect::new(0.0, 0.0, 200.0, 150.0), 2.0);
    let px = |x: f64, y: f64| img.over_white((x * 2.0) as u32, (y * 2.0) as u32);
    assert!(red(px(r.center().x, r.center().y)), "{:?} at {:?}", px(r.center().x, r.center().y), r.center());
    // Only there: just outside the circle, no red.
    assert!(!red(px(r.x0 - 3.0, r.center().y)) && !red(px(r.center().x, r.y0 - 3.0)));
    // Without the graphic nothing is red, and the text after it sits further left.
    let (plain, pid) = setup(false);
    let pd = doc(&plain);
    let img = raster::render_region(&pd, Rect::new(0.0, 0.0, 200.0, 150.0), 2.0);
    assert_eq!(img.count(|p| p[0] > 200 && p[1] < 80 && p[2] < 80 && p[3] > 200), 0);
    let w = text(&d, id).bounds().unwrap().width() - text(&pd, pid).bounds().unwrap().width();
    assert!((w - 20.0).abs() < 0.5, "{w}");
}

#[test]
fn canvas_applies_the_text_objects_opacity_to_its_inline_art() {
    let (mut s, id) = setup(true);
    exec(&mut s, "select.set", json!({"ids": [id.0]}));
    exec(&mut s, "transparency.set", json!({"opacity": 50}));
    let d = doc(&s);
    let r = art_rect(&d, id);
    let img = raster::render_region(&d, Rect::new(0.0, 0.0, 200.0, 150.0), 2.0);
    let p = img.over_white((r.center().x * 2.0) as u32, (r.center().y * 2.0) as u32);
    // Half red over white: pink.
    assert!(p[0] > 240 && (100..180).contains(&p[1]) && (100..180).contains(&p[2]), "{p:?}");
}

fn svg_of(s: &mut vectorcraft_engine::Session, params: Value) -> String {
    let v = exec(s, "document.serialize", params);
    v["text"]
        .as_str()
        .map(str::to_string)
        .unwrap_or_else(|| String::from_utf8(vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap()).unwrap())
}

#[test]
fn svg_keeps_live_text_and_draws_the_symbol() {
    let (mut s, id) = setup(true);
    let svg = svg_of(&mut s, json!({"format": "svg", "outlineText": false}));
    // Live text without the object replacement character; the text after the graphic is placed
    // after it.
    assert!(svg.contains("<text") && svg.contains(">Tap") && svg.contains("now<"), "{svg}");
    assert!(!svg.contains('\u{FFFC}'), "{svg}");
    // The symbol's art: a <symbol> def and a <use> of it.
    assert!(svg.contains("<symbol id=\"Dot\""), "{svg}");
    assert!(svg.matches("xlink:href=\"#Dot\"").count() == 1, "{svg}");
    // Re-imported, the art is a red circle where the canvas draws it.
    let back = vectorcraft_svg::import(&svg).unwrap();
    let img = raster::render_region(&back, Rect::new(0.0, 0.0, 200.0, 150.0), 2.0);
    let r = art_rect(&doc(&s), id);
    let p = img.over_white((r.center().x * 2.0) as u32, (r.center().y * 2.0) as u32);
    assert!(red(p), "{p:?}");
    // Text as outlines and fewer tspans still draw it.
    for params in [json!({"format": "svg", "outlineText": true}), json!({"format": "svg", "outlineText": false, "fewerTspans": true})] {
        let svg = svg_of(&mut s, params.clone());
        assert!(svg.contains("xlink:href=\"#Dot\""), "{params}: {svg}");
        assert!(!svg.contains('\u{FFFC}'), "{params}");
    }
}

/// Type `size` pt high that starts with an inline graphic of symbol "Box": a `w` × `h` pt box with a
/// 6 pt red stroke and no fill, or with `nested` an instance of the symbol made from it.
fn boxed(w: f64, h: f64, size: f64, nested: bool) -> (vectorcraft_engine::Session, NodeId) {
    let mut s = fixtures::session_with(600.0, 400.0);
    fixtures::rect(&mut s, 400.0, 300.0, w, h);
    exec(&mut s, "paint.setFill", json!({"none": true}));
    exec(&mut s, "paint.setStroke", json!({"color": "#ff0000"}));
    exec(&mut s, "stroke.set", json!({"weight": 6}));
    if nested {
        exec(&mut s, "symbol.new", json!({"name": "Inner"}));
    }
    exec(&mut s, "symbol.new", json!({"name": "Box"}));
    exec(&mut s, "edit.clear", json!({}));
    exec(&mut s, "paint.setFill", json!({"color": "#000000"}));
    exec(&mut s, "paint.setStroke", json!({"none": true}));
    let id = id_of(&exec(&mut s, "text.create", json!({"x": 60, "y": 200, "text": "a", "size": size})));
    exec(&mut s, "text.insertInline", json!({"id": id.0, "at": 0, "symbol": "Box"}));
    exec(&mut s, "select.set", json!({"ids": [id.0]}));
    (s, id)
}

/// How wide the stroke of the left side of the box that fills `art` is drawn, in points.
fn left_side(d: &Document, art: Rect) -> f64 {
    let region = art.inflate(20.0, 20.0);
    let img = raster::render_region(d, region, 4.0);
    (0..img.width / 2).filter(|x| red(img.over_white(*x, img.height / 2))).count() as f64 / 4.0
}

/// A 6 pt stroke in an inline graphic is 3, 6 and 12 pt wide in type at half, all and twice the
/// natural size of the art, on the canvas, in files and in the type's outlines. The type is as high
/// as the art's box with its stroke, 52 pt at the natural size of the 60 × 40 pt box.
#[test]
fn strokes_in_inline_graphics_scale_with_the_type() {
    for (size, want) in [(26.0, 3.0), (52.0, 6.0), (104.0, 12.0)] {
        let (mut s, id) = boxed(60.0, 40.0, size, false);
        let d = doc(&s);
        let art = art_rect(&d, id);
        let mut wrong = vec![];
        let mut check = |what: &str, d: &Document| {
            let got = left_side(d, art);
            if (got - want).abs() > 0.5 {
                wrong.push(format!("{what}: {got} pt"));
            }
        };
        check("canvas", &d);
        check("svg", &vectorcraft_svg::import(&svg_of(&mut s, json!({"format": "svg", "outlineText": false}))).unwrap());
        let v = exec(&mut s, "document.serialize", json!({"format": "pdf"}));
        let pdf = vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap();
        check("pdf", &vectorcraft_pdf::import(&pdf).unwrap());
        for (what, command, params) in [
            ("outlines", "type.createOutlines", json!({})),
            ("flattened", "object.flattenTransparency", json!({"ids": [id.0], "textToOutlines": true})),
        ] {
            exec(&mut s, command, params);
            let made = doc(&s);
            let mut text = false;
            made.walk(|n| text |= matches!(n.kind, NodeKind::Text(_)));
            assert!(!text, "{what}: the type became art");
            check(what, &made);
            exec(&mut s, "edit.undo", json!({}));
        }
        assert!(wrong.is_empty(), "{size} pt type, {want} pt wanted: {wrong:?}");
    }
}

/// The strokes of a symbol instance keep their weight in an inline graphic of another symbol as they
/// do on the page, and Create Outlines and Flatten Transparency keep them so.
#[test]
fn strokes_of_instances_in_an_inline_graphic_keep_their_weight() {
    let (mut s, id) = boxed(60.0, 40.0, 104.0, true);
    let d = doc(&s);
    let art = art_rect(&d, id);
    let drawn = left_side(&d, art);
    assert!((drawn - 6.0).abs() <= 0.5, "{drawn}");
    exec(&mut s, "type.createOutlines", json!({}));
    let outlined = left_side(&doc(&s), art);
    assert!((outlined - 6.0).abs() <= 0.5, "{outlined}");
    exec(&mut s, "edit.undo", json!({}));
    exec(&mut s, "object.flattenTransparency", json!({"ids": [id.0], "textToOutlines": true}));
    let flattened = left_side(&doc(&s), art);
    assert!((flattened - 6.0).abs() <= 0.5, "{flattened}");
}

/// Flatten Transparency with type and strokes as outlines outlines the strokes of inline graphics
/// too, at the width the canvas draws them.
#[test]
fn flattening_outlines_the_strokes_of_inline_graphics() {
    let (mut s, id) = boxed(60.0, 40.0, 26.0, false);
    let art = art_rect(&doc(&s), id);
    exec(&mut s, "object.flattenTransparency", json!({"ids": [id.0], "textToOutlines": true, "strokesToOutlines": true}));
    let made = doc(&s);
    let mut kept = vec![];
    made.walk(|n| {
        if matches!(n.kind, NodeKind::Text(_) | NodeKind::SymbolInstance { .. }) || n.appearance.painted_strokes().next().is_some() {
            kept.push(n.id);
        }
    });
    assert!(kept.is_empty(), "{kept:?}");
    let drawn = left_side(&made, art);
    assert!((drawn - 3.0).abs() <= 0.5, "{drawn}");
}

/// The stroke of a box smaller than symbol space reaches past the room the type gives the graphic.
/// The type's visual box holds it.
#[test]
fn the_visual_box_of_type_holds_the_strokes_of_its_inline_graphics() {
    let (s, id) = boxed(4.0, 4.0, 52.0, false);
    let d = doc(&s);
    let art = art_rect(&d, id);
    let drawn = left_side(&d, art);
    assert!(drawn > 10.0, "{drawn}");
    let bounds = d.node(id).unwrap().visual_bounds_with(&d.symbol_boxes()).unwrap();
    let img = raster::render_region(&d, Rect::new(bounds.x0 - 40.0, bounds.y0, bounds.x0, bounds.y1), 2.0);
    assert_eq!(img.count(|p| red([p[0], p[1], p[2]]) && p[3] > 200), 0, "nothing is drawn left of {bounds:?}");
}

/// Type measured by its glyphs' ink, as Align to Glyph Bounds and Measure Type by Glyph Bounds do,
/// counts the strokes of its inline graphics with Use Preview Bounds.
#[test]
fn glyph_bounds_with_preview_bounds_hold_the_strokes_of_inline_graphics() {
    use vectorcraft_render::effects::preview::{Measure, bounds_in_with, bounds_of_with};

    let (mut s, id) = boxed(4.0, 4.0, 52.0, false);
    // The 60 pt stroke along the sides of a 40 pt box reaches 50 pt from its center.
    let left = |s: &vectorcraft_engine::Session| art_rect(&doc(s), id).center().x - 50.0;
    let measured = bounds_of_with(&doc(&s), &[id], Measure { preview: true, glyphs: true }).unwrap();
    assert!(measured.x0 <= left(&s) + 0.5, "{measured:?}");
    // In a frame turned by an eighth, the corners of the stroke reach farthest.
    let d = doc(&s);
    let frame = craft_geom::Affine::rotate(std::f64::consts::FRAC_PI_4);
    let turned = bounds_in_with(&d.symbol_boxes(), d.node(id).unwrap(), frame, Measure { preview: true, glyphs: true }).unwrap();
    let corner = (frame * art_rect(&d, id).center()).x - 50.0 * std::f64::consts::SQRT_2;
    assert!(turned.x0 <= corner + 0.5, "{turned:?}, drawn left to {corner}");
    exec(&mut s, "prefs.set", json!({"values": {"usePreviewBounds": true, "alignGlyphBoundsPoint": true}}));
    exec(&mut s, "object.align", json!({"horizontal": "left", "to": "artboard"}));
    assert!(left(&s) >= -0.5, "the stroke is inside the artboard: {}", left(&s));
}

/// The slice of a type object is as large as what the object paints, its inline strokes included.
#[test]
fn an_object_slice_holds_the_strokes_of_inline_graphics() {
    let (mut s, id) = boxed(4.0, 4.0, 52.0, false);
    exec(&mut s, "object.slice.make", json!({}));
    let d = doc(&s);
    let center = art_rect(&d, id).center();
    let painted = Rect::from_center_size(center, (99.0, 99.0));
    let (one, listed) = (d.slice_bounds(id).unwrap(), d.object_slices());
    assert!(one.contains_rect(painted), "{one:?} holds {painted:?}");
    assert_eq!(listed, [(id, one)]);
}

/// Type on a path stands above it, outside the path's box: the box the canvas skips the type by
/// holds the strokes of its inline graphics there too.
#[test]
fn the_painted_box_of_type_on_a_path_holds_the_strokes_of_its_inline_graphics() {
    let (s, id) = boxed(4.0, 4.0, 52.0, false);
    let mut d = doc(&s);
    let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("not text") };
    let line = craft_geom::shapes::line((60.0, 300.0).into(), (400.0, 300.0).into());
    (t.kind, t.xf) = (vectorcraft_doc::TextKind::OnPath { path: line, start: 0.0, end: None }, craft_geom::Affine::IDENTITY);
    t.cached_bounds = None;
    let top = art_rect(&d, id).center().y - 50.0;
    let painted = vectorcraft_render::painted_bounds(&d, d.node(id).unwrap()).unwrap();
    assert!(painted.y0 <= top + 0.5, "{painted:?}, drawn up to {top}");
}

/// Dynamic Text enlarges type to fill its path, and the strokes of its inline graphics with it. The
/// painted box holds them at the size they are drawn at, whether or not the type's layout is cached.
#[test]
fn the_painted_box_of_dynamic_text_holds_the_strokes_of_its_inline_graphics() {
    let (mut s, _) = boxed(4.0, 4.0, 52.0, false);
    let path = id_of(&exec(&mut s, "path.create", json!({"d": "M100 300 L500 300"})));
    let id = id_of(&exec(&mut s, "text.createInPath", json!({"path": path.0, "mode": "onPath", "text": "a", "size": 12, "at": [100, 300]})));
    exec(&mut s, "text.insertInline", json!({"id": id.0, "at": 0, "symbol": "Box"}));
    exec(&mut s, "type.dynamicText", json!({"ids": [id.0], "on": true}));
    let mut d = doc(&s);
    let art = art_rect(&d, id);
    assert!(art.height() > 24.0, "the type grew to more than twice its 12 pt: {art:?}");
    // In type of 52 pt, the stroke reaches 50 pt from the center of the graphic.
    let top = art.center().y - art.height() * 50.0 / 52.0;
    let painted = |d: &Document| vectorcraft_render::painted_bounds(d, d.node(id).unwrap()).unwrap();
    let cached = painted(&d);
    assert!(cached.y0 <= top + 0.5, "{cached:?}, drawn up to {top}");
    let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("not text") };
    t.cached_bounds = None;
    let laid_out = painted(&d);
    assert!(laid_out.y0 <= top + 0.5, "{laid_out:?}, drawn up to {top}");
}

/// In symbol art, a stroke of an inline graphic past the type's box takes clicks, as a character's
/// stroke does.
#[test]
fn an_inline_stroke_past_the_box_of_type_in_a_symbol_takes_clicks() {
    use vectorcraft_doc::hit::{HitOptions, hit_test};

    let (mut s, id) = boxed(4.0, 4.0, 52.0, false);
    let art = art_rect(&doc(&s), id);
    let holder = id_of(&exec(&mut s, "symbol.new", json!({"name": "Holder", "ids": [id.0]})));
    let d = doc(&s);
    let hit = |x: f64| hit_test(&d, craft_geom::Point::new(x, art.center().y), HitOptions::default()).map(|h| h.leaf);
    assert_eq!(hit(art.x0 - 15.0), Some(holder), "on the stroke");
    assert_eq!(hit(art.x0 - 40.0), None, "past the stroke");
}

#[test]
fn pdf_draws_the_symbol_art() {
    let (mut s, id) = setup(true);
    let v = exec(&mut s, "document.serialize", json!({"format": "pdf"}));
    let bytes = vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap();
    let back = vectorcraft_pdf::import(&bytes).unwrap();
    let r = art_rect(&doc(&s), id);
    let img = raster::render_region(&back, Rect::new(0.0, 0.0, 200.0, 150.0), 2.0);
    let p = img.over_white((r.center().x * 2.0) as u32, (r.center().y * 2.0) as u32);
    assert!(red(p), "{p:?} at {:?}", r.center());
    // Without it, nothing red.
    let (mut plain, _) = setup(false);
    let v = exec(&mut plain, "document.serialize", json!({"format": "pdf"}));
    let back = vectorcraft_pdf::import(&vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap()).unwrap();
    let img = raster::render_region(&back, Rect::new(0.0, 0.0, 200.0, 150.0), 2.0);
    assert_eq!(img.count(|p| p[0] > 200 && p[1] < 80 && p[2] < 80 && p[3] > 200), 0);
}
