//! Object › Flatten Transparency with Convert All Text to Outlines or Convert All Strokes to
//! Outlines on placed documents without transparency: their type and strokes become outlines of
//! editable art, and a placed document that holds none, or whose file can't be read, stays linked.

use std::sync::{Arc, MutexGuard};

use craft_geom::{Affine, Point, Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{
    Appearance, CharStyle, Document, Effect, ImageObject, InlineArt, Node, NodeKind, RepeatSpec, Symbol, SymbolOverride, TextObject, TextRun,
};

use crate::tests_links::{BLUE, Folder, RED, open, png, save, session, write};
use crate::*;

const FLATTEN: &str = "object.flattenTransparency";

/// The colors of a picture go through the process-wide color settings, which other tests change.
fn settings_lock() -> MutexGuard<'static, ()> {
    crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner())
}

fn solid([r, g, b]: [u8; 3]) -> Paint {
    Paint::solid(Color::rgb8(r, g, b))
}

/// Large black type on the baseline y = 90.
fn letters(d: &mut Document) -> Node {
    let style = CharStyle { font_family: vectorcraft_text::FALLBACK_FAMILY.into(), size: 90.0, ..Default::default() };
    Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, 90.0), "HH", style))))
}

/// A filled and unstroked rectangle.
fn filled(d: &mut Document, r: Rect, paint: Paint) -> Node {
    Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(paint, Paint::None, 0.0))
}

/// A stroked and unfilled rectangle.
fn frame(d: &mut Document) -> Node {
    Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 80.0)), Appearance::basic(Paint::None, solid(RED), 8.0))
}

/// An instance of a new symbol `name` that holds `art`.
fn instance(d: &mut Document, name: &str, art: Node) -> Node {
    d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
    Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY })
}

/// Write a 200×100 document titled `title` that holds what `art` makes. Files read are kept by
/// content for the whole process, so each test gives its files titles of their own.
fn source(path: &str, title: &str, art: impl FnOnce(&mut Document) -> Vec<Node>) {
    let mut d = Document::new(200.0, 100.0);
    d.title = title.into();
    let layer = d.layers[0].id;
    for n in art(&mut d) {
        d.insert(Some(layer), usize::MAX, n).unwrap();
    }
    write(path, &vectorcraft_format::save_file(&d));
}

/// Place the file at `path` linked, with `params` more → its id.
fn place_with(s: &mut Session, path: &str, params: &Value) -> NodeId {
    let mut p = json!({"path": path, "at": [200, 150]});
    p.as_object_mut().unwrap().extend(params.as_object().unwrap().clone());
    let r = s.execute("file.place", &p).unwrap();
    assert_eq!(r["linked"], true, "{r}");
    NodeId(r["ids"][0].as_u64().unwrap())
}

fn place(s: &mut Session, path: &str) -> NodeId {
    place_with(s, path, &json!({}))
}

fn doc(s: &Session) -> &Document {
    &s.doc().unwrap().doc
}

fn steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

/// What a document's object tree holds.
#[derive(Debug, Default, PartialEq)]
struct Tally {
    placed: usize,
    text: usize,
    symbols: usize,
    strokes: usize,
    images: usize,
    gradients: usize,
}

fn tally(d: &Document) -> Tally {
    let mut t = Tally::default();
    d.walk(|n| {
        match &n.kind {
            NodeKind::PlacedDocument(_) => t.placed += 1,
            NodeKind::Text(_) => t.text += 1,
            NodeKind::SymbolInstance { .. } => t.symbols += 1,
            NodeKind::Image(_) => t.images += 1,
            _ => {}
        }
        t.strokes += usize::from(n.appearance.stroke().is_some_and(|s| s.visible && !s.paint.is_none()));
        t.gradients += usize::from(n.appearance.fill().is_some_and(|f| matches!(f.paint, Paint::Gradient(_))));
    });
    t
}

/// The page over white, one pixel a point.
fn picture(s: &Session) -> Vec<u8> {
    vectorcraft_render::Renderer::new().render_region(doc(s), Rect::new(0.0, 0.0, 400.0, 300.0), 1.0, true).pixels
}

/// The page shows what it showed in `before`. The letters cover about 4% of it.
fn assert_looks_like(s: &Session, before: &[u8], case: &str) {
    let after = picture(s);
    let differ = after.iter().zip(before).filter(|(a, b)| a.abs_diff(**b) > 8).count() as f64 / after.len() as f64;
    assert!(before.chunks(4).any(|px| px[..3] != [255; 3]), "{case}: the page shows the art before");
    assert!(differ < 0.005, "{case}: {differ} of the picture changed");
}

/// The Transform effects in the art of a placed document that is stretched, or turned and stretched, go
/// along when the art becomes objects, with Expand and with Flatten Transparency.
#[test]
fn a_stretched_placed_document_keeps_its_transform_effects_as_objects() {
    let _g = settings_lock();
    let dir = Folder::new("stretched-placed-effects");
    let effects =
        [("turn", json!({"rotate": 45})), ("move", json!({"moveH": 60, "moveV": 10})), ("copy", json!({"moveH": 50, "rotate": 30, "copies": 1}))];
    for (name, params) in effects {
        let src = dir.file(&format!("{name}.vectorcraft"));
        source(&src, &format!("stretched-placed-{name}"), |d| {
            // Flatten Transparency makes objects of the file for its type.
            let text = letters(d);
            let mut bar = filled(d, Rect::new(20.0, 30.0, 140.0, 70.0), solid(BLUE));
            bar.appearance.effects.push(Effect { id: "distort.transform".into(), params, visible: true });
            vec![text, bar]
        });
        for angle in [0, 30] {
            for (command, options) in [("object.expand", json!({"fill": false, "stroke": false})), (FLATTEN, json!({"textToOutlines": true}))] {
                let mut s = session();
                place(&mut s, &src);
                s.execute("object.rotate", &json!({"angle": angle})).unwrap();
                s.execute("object.scale", &json!({"sx": 60, "sy": 180})).unwrap();
                let before = picture(&s);
                s.execute(command, &options).unwrap();
                assert_eq!(tally(doc(&s)).placed, 0, "{command}: {name}, {angle}°");
                assert_looks_like(&s, &before, &format!("{command}: {name}, {angle}°"));
            }
        }
    }
}

const EMBED: &str = "links.embed";

/// Commands that make objects of the art of a placed document without type. Expand then bakes the effects
/// of the objects too.
const TO_OBJECTS: [&str; 2] = ["object.expand", EMBED];

/// Run `command`, one of [`TO_OBJECTS`], on the selected placed document `id`.
fn to_objects(s: &mut Session, id: NodeId, command: &str) {
    let params = if command == EMBED { json!({"ids": [id.0]}) } else { json!({"fill": false, "stroke": false}) };
    s.execute(command, &params).unwrap();
    assert_eq!(tally(doc(s)).placed, 0, "{command}");
}

/// The objects made of a placed document have the values that a random Transform effect gives the objects
/// of the file: an object of the page, one in an opacity mask, one in a symbol and the keys of a blend. So
/// have those of the file placed without a link.
#[test]
fn random_transforms_of_a_placed_document_keep_their_values_as_objects() {
    use vectorcraft_doc::random_transform::{flag, num, share};

    let _g = settings_lock();
    let dir = Folder::new("placed-random-transform");
    let src = dir.file("random.vectorcraft");
    let mut in_file = vec![];
    source(&src, "placed-random-transform", |d| {
        let mut moved = |d: &mut Document, x: f64, paint: Paint| {
            let mut n = filled(d, Rect::new(x, 30.0, x + 20.0, 60.0), paint);
            let params = json!({"moveH": 40, "random": true});
            n.appearance.effects.push(Effect { id: "distort.transform".into(), params, visible: true });
            in_file.push(40.0 * share(n.id.0, 2));
            n
        };
        let plain = moved(d, 10.0, solid(BLUE));
        let art = moved(d, 40.0, solid([255; 3]));
        let mut masked = filled(d, Rect::new(40.0, 30.0, 100.0, 60.0), solid(RED));
        masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
        let art = moved(d, 90.0, solid(RED));
        let symbol = instance(d, "Moved", art);
        let keys = vec![Arc::new(moved(d, 110.0, solid(BLUE))), Arc::new(moved(d, 150.0, solid(RED)))];
        let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(1), ..Default::default() };
        let blend = Node::new(d.alloc_id(), NodeKind::Blend { children: keys, spec: Box::new(spec) });
        vec![plain, masked, symbol, blend]
    });
    assert_eq!(in_file.len(), 5);
    for command in TO_OBJECTS.into_iter().chain(["file.place"]) {
        let mut s = session();
        let id = place(&mut s, &src);
        let before = picture(&s);
        if command == "file.place" {
            s = session();
            s.execute(command, &json!({"path": src, "at": [200, 150], "link": false})).unwrap();
        } else {
            to_objects(&mut s, id, command);
        }
        assert_looks_like(&s, &before, command);
        if command == "object.expand" {
            continue;
        }
        let mut moves = vec![];
        doc(&s).visit_stored(|n, _| {
            for e in n.appearance.effects.iter().filter(|e| e.id == "distort.transform") {
                assert!(!flag(&e.params, "random", false), "{} is still random", e.params);
                moves.push(num(&e.params, "moveH", 0.0));
            }
        });
        for want in &in_file {
            assert!(moves.iter().any(|got| (got - want).abs() < 1e-6), "{want} is not in {moves:?}");
        }
    }
}

/// The reflection of a random Transform effect on a group follows a turned placed document as the canvas
/// draws it, when the document becomes objects and when an envelope around it is expanded.
#[test]
fn a_random_reflection_in_a_turned_placed_document_stays_as_objects() {
    let _g = settings_lock();
    let dir = Folder::new("placed-random-reflection");
    let src = dir.file("reflected.vectorcraft");
    source(&src, "placed-random-reflection", |d| {
        let bar = filled(d, Rect::new(40.0, 20.0, 160.0, 40.0), solid(BLUE));
        let post = filled(d, Rect::new(40.0, 40.0, 60.0, 80.0), solid(RED));
        let mut corner = Node::group(d.alloc_id(), vec![Arc::new(bar), Arc::new(post)]);
        let params = json!({"reflectX": true, "random": true});
        corner.appearance.effects.push(Effect { id: "distort.transform".into(), params, visible: true });
        vec![corner]
    });
    for command in TO_OBJECTS.into_iter().chain(["object.envelope.expand"]) {
        let mut s = session();
        let id = place(&mut s, &src);
        s.execute("object.rotate", &json!({"angle": 30})).unwrap();
        if command == "object.envelope.expand" {
            s.execute("object.envelope.makeWithMesh", &json!({"rows": 1, "cols": 1})).unwrap();
            let before = picture(&s);
            s.execute(command, &json!({})).unwrap();
            assert_eq!(tally(doc(&s)).placed, 0, "{command}");
            assert_looks_like(&s, &before, command);
        } else {
            let before = picture(&s);
            to_objects(&mut s, id, command);
            assert_looks_like(&s, &before, command);
        }
    }
}

/// A stretched placed document draws its strokes stretched, and so do the objects made of it: a stroke of
/// a path, a dashed one, that of a group and that in an opacity mask. The strokes of one scaled evenly stay
/// strokes.
#[test]
fn a_stretched_placed_document_keeps_its_stretched_strokes_as_objects() {
    let _g = settings_lock();
    let dir = Folder::new("stretched-placed-strokes");
    for kind in ["path", "dashed", "group", "mask"] {
        let src = dir.file(&format!("{kind}.vectorcraft"));
        source(&src, &format!("stretched-placed-stroke-{kind}"), |d| {
            let mut n = frame(d);
            match kind {
                "dashed" => {
                    let stroke = n.appearance.items.iter_mut().find_map(|i| match i {
                        vectorcraft_doc::AppearanceItem::Stroke(st) => Some(st),
                        _ => None,
                    });
                    stroke.unwrap().dash = Some(vectorcraft_doc::Dash { pattern: vec![30.0, 15.0], ..Default::default() });
                }
                "group" => {
                    let look = std::mem::replace(&mut n.appearance, Appearance::basic(solid(BLUE), Paint::None, 0.0).into());
                    n = Node::group(d.alloc_id(), vec![Arc::new(n)]);
                    n.appearance = look;
                }
                "mask" => {
                    n.appearance = Appearance::basic(Paint::None, solid([255; 3]), 8.0).into();
                    let mask = vectorcraft_doc::OpacityMask::new(n, true);
                    n = filled(d, Rect::new(0.0, 0.0, 200.0, 100.0), solid(RED));
                    n.extras_mut().mask = Some(Box::new(mask));
                }
                _ => {}
            }
            vec![n]
        });
        for (angle, sx, sy) in [(0, 50, 200), (30, 50, 200), (30, 60, 60)] {
            for command in TO_OBJECTS {
                let case = format!("{kind}, {command}, {angle}°, {sx}% × {sy}%");
                let mut s = session();
                let id = place(&mut s, &src);
                s.execute("object.rotate", &json!({"angle": angle})).unwrap();
                s.execute("object.scale", &json!({"sx": sx, "sy": sy})).unwrap();
                let before = picture(&s);
                to_objects(&mut s, id, command);
                assert_looks_like(&s, &before, &case);
                let mut strokes = 0;
                doc(&s).visit_stored(|n, _| strokes += usize::from(n.appearance.stroke().is_some_and(|st| st.visible && !st.paint.is_none())));
                if sx != sy || command == EMBED {
                    assert_eq!(strokes, usize::from(sx == sy), "{case}");
                }
            }
        }
    }
}

/// A file placed without a link where a stretched placed document was looks as that document did. A stroke
/// whose outline would pass the object limit stays a stroke, with a warning.
#[test]
fn a_file_that_replaces_a_stretched_placed_document_keeps_its_stretched_strokes() {
    // The object limit is the whole process's.
    if !crate::tests::in_own_process("tests::flatten_placed_type::a_file_that_replaces_a_stretched_placed_document_keeps_its_stretched_strokes") {
        return;
    }
    let _g = settings_lock();
    let dir = Folder::new("replaced-stretched-strokes");
    let src = dir.file("frame.vectorcraft");
    source(&src, "replaced-stretched-stroke", |d| {
        let mut n = frame(d);
        n.appearance = Appearance::basic(solid(BLUE), solid(RED), 8.0).into();
        vec![n]
    });
    let replace = json!({"path": src, "link": false, "replace": true});
    for limited in [false, true] {
        let mut s = session();
        place(&mut s, &src);
        s.execute("object.scale", &json!({"sx": 50, "sy": 200})).unwrap();
        let before = picture(&s);
        let r = if limited {
            vectorcraft_doc::live::with_max_generated(0, || s.execute("file.place", &replace))
        } else {
            s.execute("file.place", &replace)
        };
        let r = r.unwrap();
        let found = tally(doc(&s));
        let left = usize::from(limited);
        assert_eq!((found.placed, found.strokes), (0, left), "limited: {limited}");
        assert_eq!(r["warnings"].as_array().unwrap().len(), left, "{r}");
        if !limited {
            assert_looks_like(&s, &before, "replaced");
        }
    }
}

/// PDF, `.ai`, EPS and PostScript files placed without a link have the stretched strokes too, and so have
/// those that replace a stretched image. Each file draws the same frame in the middle of its page.
#[test]
fn page_files_that_replace_stretched_art_keep_their_stretched_strokes() {
    use vectorcraft_testkit::pdf::{PdfPage, pdf};

    let _g = settings_lock();
    let dir = Folder::new("replaced-stretched-pages");
    let (src, image) = (dir.file("frame.vectorcraft"), dir.file("image.png"));
    source(&src, "replaced-stretched-page", |d| {
        let mut n = frame(d);
        n.appearance = Appearance::basic(solid(BLUE), solid(RED), 8.0).into();
        vec![n]
    });
    write(&image, &png(200, 100, RED));
    let [red, blue] = [RED, BLUE].map(|c| c.map(|v| format!("{:.4}", f64::from(v) / 255.0)).join(" "));
    let page = pdf(&[PdfPage::new(200.0, 100.0, &format!("{blue} rg {red} RG 8 w 20 20 160 60 re B"))], None);
    // `corner` is that of the frame on the page.
    let postscript = |head: &str, corner: &str| {
        let path = format!("newpath {corner} moveto 160 0 rlineto 0 60 rlineto -160 0 rlineto closepath");
        format!("{head}\n%%EndComments\n{path} gsave {blue} setrgbcolor fill grestore\n{red} setrgbcolor 8 setlinewidth stroke\nshowpage\n%%EOF\n")
    };
    let eps = postscript("%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 200 100", "20 20");
    // Without a bounding box, the page is 612 × 792 pt.
    let ps = postscript("%!PS-Adobe-3.0\n%%Pages: 1", "226 366");
    let files = [("frame.pdf", page.as_slice()), ("frame.ai", page.as_slice()), ("frame.eps", eps.as_bytes()), ("frame.ps", ps.as_bytes())];
    for (name, bytes) in files {
        let file = dir.file(name);
        write(&file, bytes);
        let mut s = session();
        place(&mut s, &src);
        s.execute("object.scale", &json!({"sx": 50, "sy": 200})).unwrap();
        let before = picture(&s);
        for replaced in [&src, &image] {
            let case = format!("{name} in place of {replaced}");
            s = session();
            place(&mut s, replaced);
            s.execute("object.scale", &json!({"sx": 50, "sy": 200})).unwrap();
            s.execute("file.place", &json!({"path": file, "link": false, "replace": true})).unwrap();
            let found = tally(doc(&s));
            assert_eq!((found.placed, found.images, found.strokes), (0, 0, 0), "{case}");
            assert_looks_like(&s, &before, &case);
        }
    }
}

/// The strokes of a file that replaces a stretched placed document stay strokes in a group with an effect
/// that reshapes its members, where the canvas draws them in the mean scale. So do those of art that
/// becomes a clipping path.
#[test]
fn new_art_in_a_reshaped_group_or_for_a_clipping_path_keeps_its_strokes() {
    let _g = settings_lock();
    let dir = Folder::new("replaced-reshaped-strokes");
    let src = dir.file("frame.vectorcraft");
    source(&src, "replaced-reshaped-stroke", |d| vec![frame(d)]);
    let mut s = session();
    let id = place(&mut s, &src);
    s.execute("object.scale", &json!({"sx": 50, "sy": 200})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    let group = doc(&s).parent_of(id).unwrap();
    s.execute("effect.apply", &json!({"effect": "distort.transform", "ids": [group.0], "params": {"rotate": 15}})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let before = picture(&s);
    let r = s.execute("file.place", &json!({"path": src, "link": false, "replace": true})).unwrap();
    let found = tally(doc(&s));
    assert_eq!((found.placed, found.strokes, &r["warnings"]), (0, 1, &json!([])));
    assert_looks_like(&s, &before, "in a reshaped group");

    for clips in [false, true] {
        let mut d = Document::new(400.0, 300.0);
        let layer = d.layers[0].id;
        let n = frame(&mut d);
        let art = Node::group(d.alloc_id(), vec![Arc::new(n)]);
        let stretch = Affine::scale_non_uniform(0.5, 2.0);
        let (placed, kept) = vectorcraft_flatten::placed::place_new_art(&mut d, (Some(layer), clips), art, stretch).unwrap();
        d.insert(Some(layer), usize::MAX, placed).unwrap();
        assert_eq!((tally(&d).strokes, kept), (usize::from(clips), false), "clipping path: {clips}");
    }
}

/// Strokes stay live through an uneven stretch when an effect reshapes the placed document or a 3D
/// effect reshapes the stroked path itself.
#[test]
fn a_reshaped_placed_document_keeps_its_strokes_as_objects() {
    let _g = settings_lock();
    let dir = Folder::new("reshaped-placed-strokes");
    for own_3d in [false, true] {
        let src = dir.file(&format!("frame-{own_3d}.vectorcraft"));
        source(&src, &format!("reshaped-placed-stroke-{own_3d}"), |d| {
            let mut n = frame(d);
            if own_3d {
                n.appearance.effects.push(Effect {
                    id: "threeD.extrude".into(),
                    params: json!({"depth": 20, "position": "isometricTop"}),
                    visible: true,
                });
            }
            vec![n]
        });
        let mut s = session();
        let id = place(&mut s, &src);
        s.execute("object.scale", &json!({"sx": 50, "sy": 200})).unwrap();
        if !own_3d {
            s.execute("effect.apply", &json!({"effect": "distort.transform", "params": {"rotate": 15}})).unwrap();
        }
        let before = (!own_3d).then(|| picture(&s));
        to_objects(&mut s, id, EMBED);
        assert_eq!(tally(doc(&s)).strokes, 1, "3D effect on the path: {own_3d}");
        if let Some(before) = before {
            assert_looks_like(&s, &before, "reshaped");
        }
    }
}

#[test]
fn flattening_placed_effects_uses_the_files_composite_font() {
    let _g = settings_lock();
    let dir = Folder::new("flatten-placed-composite-font");
    let family = vectorcraft_text::FALLBACK_FAMILY;
    let font = |size| json!({"name": "Source Mix", "parts": {"kanji": {"font": family}, "roman": {"font": family, "size": size}}});
    let mut draft = session();
    draft.execute("type.compositeFonts.set", &json!({"fonts": [font(160)]})).unwrap();
    draft.execute("text.create", &json!({"x": 20, "y": 90, "text": "Waffle", "size": 24, "font": "Source Mix"})).unwrap();
    let live = dir.file("composite-live.vectorcraft");
    let outlined = dir.file("composite-outlined.vectorcraft");
    write(&live, &vectorcraft_format::save_file(doc(&draft)));
    draft.execute("type.createOutlines", &json!({})).unwrap();
    write(&outlined, &vectorcraft_format::save_file(doc(&draft)));

    for (transform, envelope) in [(false, false), (true, false), (false, true), (true, true)] {
        let flattened = |source| {
            let mut s = session();
            s.execute("type.compositeFonts.set", &json!({"fonts": [font(80)]})).unwrap();
            place(&mut s, source);
            if transform {
                s.execute("effect.apply", &json!({"effect": "distort.transform", "params": {"rotate": 15, "moveH": 6}})).unwrap();
            }
            if envelope {
                s.execute("object.envelope.makeWithWarp", &json!({"style": "arc", "bend": 25})).unwrap();
            }
            s.execute("object.setProps", &json!({"opacity": 60})).unwrap();
            let result = s.execute(FLATTEN, &json!({"textToOutlines": true})).unwrap();
            assert!(result["vector"].as_u64().is_some_and(|count| count > 0), "{result}");
            assert_eq!(tally(doc(&s)).placed, 0, "the linked file was flattened");
            picture(&s)
        };
        let expected = flattened(outlined.as_str());
        assert!(expected.as_chunks::<4>().0.iter().any(|px| px[..3] != [255; 3]));
        assert!(flattened(live.as_str()) == expected, "Transform {transform}, envelope {envelope}");
    }
}

#[test]
fn flattening_outlines_the_type_of_a_linked_file_without_transparency() {
    let _g = settings_lock();
    let dir = Folder::new("flatten-type");
    let src = dir.file("sign.vectorcraft");
    source(&src, "flatten-type", |d| vec![letters(d)]);
    let mut s = session();
    let id = place(&mut s, &src);
    let before = picture(&s);
    let start = steps(&s);

    // Without the outline options, and with the one that finds nothing, the link stays.
    for options in [json!({}), json!({"strokesToOutlines": true})] {
        let mut p = options.clone();
        p["ids"] = json!([id.0]);
        let r = s.execute(FLATTEN, &p).unwrap();
        assert_eq!((&r["ids"], &r["warning"]), (&json!([id.0]), &Value::Null), "{r}");
        assert_eq!((tally(doc(&s)).placed, steps(&s)), (1, start), "{options}");
    }

    // The Flattener Preview lists the placed document for its type.
    let p = json!({"ids": [id.0], "textToOutlines": true, "highlight": "outlinedText"});
    let preview = s.execute("flattener.preview", &p).unwrap();
    assert_eq!((&preview["counts"]["outlinedText"], &preview["regions"][0]["id"]), (&json!(1), &json!(id.0)), "{preview}");

    let r = s.execute(FLATTEN, &json!({"ids": [id.0], "textToOutlines": true})).unwrap();
    assert_eq!((r["vector"].as_u64(), r["rasterized"].as_u64()), (Some(0), Some(0)), "{r}");
    assert_eq!(tally(doc(&s)), Tally::default(), "outlines alone");
    assert_looks_like(&s, &before, "type");
    assert_eq!(steps(&s), start + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(matches!(doc(&s).node(id).unwrap().kind, NodeKind::PlacedDocument(_)), "one undo step brings the link back");
}

#[test]
fn flattening_outlines_the_strokes_of_a_linked_file_without_transparency() {
    let _g = settings_lock();
    let dir = Folder::new("flatten-strokes");
    let src = dir.file("frame.vectorcraft");
    source(&src, "flatten-strokes", |d| vec![frame(d)]);
    let mut s = session();
    let id = place(&mut s, &src);
    let before = picture(&s);
    s.execute(FLATTEN, &json!({"ids": [id.0], "textToOutlines": true})).unwrap();
    assert_eq!(tally(doc(&s)).placed, 1, "a file without type stays linked");
    let preview = s.execute("flattener.preview", &json!({"ids": [id.0], "strokesToOutlines": true})).unwrap();
    assert_eq!(preview["counts"]["outlinedStrokes"], 1, "{preview}");
    s.execute(FLATTEN, &json!({"ids": [id.0], "strokesToOutlines": true})).unwrap();
    assert_eq!(tally(doc(&s)), Tally::default());
    assert_looks_like(&s, &before, "strokes");
}

/// The stroke of a group around a placed document goes around the other members alone, also when the art
/// of the file takes its place.
#[test]
fn a_painted_group_keeps_its_look_when_a_placed_document_in_it_becomes_art() {
    let _g = settings_lock();
    let dir = Folder::new("placed-in-painted-group");
    let src = dir.file("frame.vectorcraft");
    source(&src, "placed-in-painted-group", |d| vec![frame(d)]);
    for (command, params) in [("links.embed", json!({})), (FLATTEN, json!({"strokesToOutlines": true}))] {
        let mut s = session();
        let id = place(&mut s, &src);
        s.edit("Paint a group", |d, _| {
            let layer = d.layers[0].id;
            let beside = filled(d, Rect::new(20.0, 20.0, 60.0, 60.0), solid(BLUE));
            let placed = d.remove(id).expect("the placed document");
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(beside), placed]);
            // Wider than the stroke of the file's frame.
            group.appearance = Appearance::basic(Paint::None, solid(BLUE), 16.0).into();
            d.insert(Some(layer), 0, group).unwrap();
            Ok(())
        })
        .unwrap();
        let (before, start) = (picture(&s), steps(&s));
        let mut p = params.clone();
        p["ids"] = json!([id.0]);
        s.execute(command, &p).unwrap();
        assert_eq!((tally(doc(&s)).placed, steps(&s)), (0, start + 1), "{command}");
        assert_looks_like(&s, &before, command);
    }
}

/// A symbol whose art holds a placed document in a painted group looks the same after Embed. Instances of a
/// dynamic symbol can change the group's stroke, so there it stays, and a warning tells of it.
#[test]
fn embedding_a_placed_document_in_a_symbol_keeps_the_look_of_a_painted_group() {
    let _g = settings_lock();
    let dir = Folder::new("placed-in-painted-symbol");
    let src = dir.file("frame.vectorcraft");
    source(&src, "placed-in-painted-symbol", |d| vec![frame(d)]);
    for dynamic in [false, true] {
        let mut s = session();
        let id = place(&mut s, &src);
        s.edit("Make a symbol", |d, _| {
            let layer = d.layers[0].id;
            let beside = filled(d, Rect::new(20.0, 20.0, 60.0, 60.0), solid(BLUE));
            let placed = d.remove(id).unwrap();
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(beside), placed]);
            group.appearance = Appearance::basic(Paint::None, solid(BLUE), 16.0).into();
            d.symbols.push(Symbol { dynamic, name: "Card".into(), art: Arc::new(group) });
            let shown = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Card".into(), xf: Affine::IDENTITY });
            d.insert(Some(layer), 0, shown)?;
            Ok(())
        })
        .unwrap();
        let before = picture(&s);
        let reply = s.execute("links.embed", &json!({"ids": [id.0]})).unwrap();
        assert_eq!(reply["embedded"], json!([id.0]), "{reply}");
        let warned = reply["warnings"].as_array().is_some_and(|all| all.contains(&json!(vectorcraft_flatten::own_paint::PAINTED_OVER)));
        assert_eq!(warned, dynamic, "{reply}");
        if !dynamic {
            assert_looks_like(&s, &before, "symbol");
        }
    }
}

/// The region of a clipping path is the placed document's frame before and after Embed.
#[test]
fn embedding_a_placed_clipping_path_keeps_the_group_paint() {
    let _g = settings_lock();
    let dir = Folder::new("placed-clipping-path");
    let src = dir.file("frame.vectorcraft");
    source(&src, "placed-clipping-path", |d| vec![frame(d)]);
    let mut s = session();
    let id = place(&mut s, &src);
    let group = s
        .edit("Paint a clipping group", |d, _| {
            let layer = d.layers[0].id;
            let art = filled(d, Rect::new(180.0, 130.0, 240.0, 190.0), solid(RED));
            let mut placed = d.remove(id).unwrap();
            Arc::make_mut(&mut placed).set_clipping_path(true);
            let mut group = Node::group(d.alloc_id(), vec![placed, Arc::new(art)]);
            group.set_clips(true);
            group.appearance = Appearance::basic(Paint::None, solid(BLUE), 16.0).into();
            group.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 4}), visible: true });
            let id = group.id;
            d.insert(Some(layer), 0, group)?;
            Ok(id)
        })
        .unwrap();

    let reply = s.execute("links.embed", &json!({"ids": [id.0]})).unwrap();
    assert_eq!(reply["embedded"], json!([id.0]));
    assert_eq!(tally(doc(&s)).placed, 0);
    let group = doc(&s).node(group).unwrap();
    assert!(group.appearance.stroke().is_some());
    assert!(group.clipping_path().is_some());
}

/// The file's own brush draws the stroke that is outlined, not a brush of the document's with its
/// name.
#[test]
fn flattening_outlines_a_linked_files_brushed_stroke_with_the_files_brush() {
    let _g = settings_lock();
    let dir = Folder::new("flatten-brush");
    let src = dir.file("brushed.vectorcraft");
    let nib = |s: &mut Session, size: f64| {
        let p = json!({"type": "calligraphic", "name": "Nib", "params": {"angle": 0, "roundness": 100, "size": size}});
        s.execute("brush.new", &p).unwrap();
    };
    let mut file = session();
    nib(&mut file, 40.0);
    let line = file.execute("shape.line", &json!({"x1": 80, "y1": 150, "x2": 320, "y2": 150})).unwrap()["id"].clone();
    file.execute("brush.apply", &json!({"name": "Nib", "ids": [line]})).unwrap();
    save(&mut file, &src);

    let mut s = session();
    nib(&mut s, 4.0);
    let id = place(&mut s, &src);
    let before = picture(&s);
    s.execute(FLATTEN, &json!({"ids": [id.0], "strokesToOutlines": true})).unwrap();
    assert_eq!(tally(doc(&s)), Tally::default());
    assert_looks_like(&s, &before, "brushed stroke");
}

/// Type is outlined wherever the file holds it, and keeps its place, clipping and paint.
#[test]
fn flattening_outlines_type_in_groups_symbols_and_clips_of_a_linked_file() {
    let _g = settings_lock();
    type Art = fn(&mut Document) -> Vec<Node>;
    let cases: [(&str, Art); 5] = [
        ("clip group", |d| {
            let clip = filled(d, Rect::new(0.0, 0.0, 70.0, 100.0), Paint::None);
            let art = letters(d);
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(clip), Arc::new(art)]);
            group.set_clips(true);
            vec![group]
        }),
        ("type that clips", |d| {
            let clip = letters(d);
            let art = filled(d, Rect::new(0.0, 0.0, 200.0, 100.0), solid(BLUE));
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(clip), Arc::new(art)]);
            group.set_clips(true);
            vec![group]
        }),
        ("symbol", |d| {
            let art = letters(d);
            vec![instance(d, "Sign", art)]
        }),
        ("symbol in a symbol", |d| {
            let art = letters(d);
            let inner = instance(d, "Sign", art);
            let art = Node::group(d.alloc_id(), vec![Arc::new(inner)]);
            vec![instance(d, "Outer", art)]
        }),
        ("symbol with a fill effect", |d| {
            let art = letters(d);
            let mut n = instance(d, "Sign", art);
            *n.appearance = Appearance::basic(solid(RED), Paint::None, 0.0);
            let effect = Effect { id: "path.offsetPath".into(), params: json!({"offset": 3}), visible: true };
            n.appearance.items[0].effects_mut().push(effect);
            vec![n]
        }),
    ];
    let dir = Folder::new("flatten-type-in");
    for (case, art) in cases {
        let src = dir.file(&format!("{case}.vectorcraft"));
        source(&src, &format!("flatten-type-in-{case}"), art);
        let mut s = session();
        let id = place(&mut s, &src);
        let before = picture(&s);
        s.execute(FLATTEN, &json!({"ids": [id.0], "textToOutlines": true})).unwrap();
        assert_eq!(tally(doc(&s)), Tally::default(), "{case}");
        assert_looks_like(&s, &before, case);
    }
}

/// Only what holds type is taken apart: a symbol and a file without it stay linked in the art.
#[test]
fn flattening_keeps_the_images_gradients_and_other_links_of_a_linked_files_art() {
    let _g = settings_lock();
    let dir = Folder::new("flatten-kinds");
    let (plain, card, src) = (dir.file("plain.vectorcraft"), dir.file("card.vectorcraft"), dir.file("poster.vectorcraft"));
    source(&plain, "flatten-kinds-plain", |d| vec![filled(d, Rect::new(0.0, 0.0, 20.0, 20.0), solid(BLUE))]);
    source(&card, "flatten-kinds-card", |d| {
        d.images.insert("photo".into(), vectorcraft_doc::ImageBlob::new("image/png", png(20, 20, RED)));
        let image =
            ImageObject { key: "photo".into(), width: 20, height: 20, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        let gradient = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(Default::default())));
        let star = filled(d, Rect::new(160.0, 0.0, 200.0, 20.0), solid(BLUE));
        vec![
            Node::new(d.alloc_id(), NodeKind::Image(Box::new(image))),
            filled(d, Rect::new(40.0, 0.0, 150.0, 15.0), gradient),
            instance(d, "Star", star),
            letters(d),
        ]
    });
    let mut file = session();
    place(&mut file, &card);
    place(&mut file, &plain);
    save(&mut file, &src);

    let mut s = session();
    let id = place(&mut s, &src);
    let before = picture(&s);
    s.execute(FLATTEN, &json!({"ids": [id.0], "textToOutlines": true})).unwrap();
    assert_eq!(tally(doc(&s)), Tally { placed: 1, symbols: 1, images: 1, gradients: 1, ..Default::default() });
    assert_looks_like(&s, &before, "nested file");
}

/// The page a PDF placement shows is the one outlined, in the font the file carries.
#[test]
fn flattening_outlines_the_shown_page_of_a_pdf_in_the_font_it_carries() {
    use vectorcraft_doc::{FILE_FONT_MIME, FileFont, FileFonts, ImageBlob};
    use vectorcraft_text::{FileFontInfo, FileGlyph, build_file_font};

    const FAMILY: &str = "Flatten Placed Page Font";
    let _g = settings_lock();
    let dir = Folder::new("flatten-pdf");
    let src = dir.file("pages.pdf");
    let mut d = Document::new(200.0, 100.0);
    d.title = "flatten-pdf".into();
    let mut second = d.artboards[0].clone();
    (second.id, second.rect) = (1, Rect::new(300.0, 0.0, 500.0, 100.0));
    d.artboards.push(second);
    // `x` is a bar 0.8 em wide and 0.7 em high.
    let info = FileFontInfo { family: FAMILY.into(), style: "Regular".into(), ..Default::default() };
    let glyph = FileGlyph { ch: 'x', outline: craft_geom::Shape::to_path(&Rect::new(0.0, 0.0, 800.0, 700.0), 0.1), advance: 900.0 };
    d.images.insert("font".into(), ImageBlob::new(FILE_FONT_MIME, build_file_font(&info, &[glyph]).unwrap()));
    let mut t = TextObject::point(Point::new(340.0, 90.0), "x", CharStyle { font_family: FAMILY.into(), size: 100.0, ..Default::default() });
    let font = FileFont { family: FAMILY.into(), style: "Regular".into(), key: "font".into() };
    t.file_fonts = Some(Box::new(FileFonts::new(vec![font], "x")));
    let layer = d.layers[0].id;
    let first = filled(&mut d, Rect::new(0.0, 0.0, 200.0, 100.0), solid(RED));
    d.insert(Some(layer), usize::MAX, first).unwrap();
    let bar = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    d.insert(Some(layer), usize::MAX, bar).unwrap();
    // Opening a document binds the fonts it carries, and one made in memory has them bound here.
    let warnings = vectorcraft_text::FontDb::global().bind_document_file_fonts(&mut d);
    assert!(warnings.is_empty(), "{warnings:?}");
    let p = json!({"range": "all", "preserveEditing": false, "advanced": {"outlineText": false}});
    write(&src, &cmd::fileio::encode_all(&d, "pdf", &p).unwrap().files[0].1);

    let mut s = session();
    let id = place_with(&mut s, &src, &json!({"page": 2}));
    let before = picture(&s);
    let preview = s.execute("flattener.preview", &json!({"ids": [id.0], "textToOutlines": true})).unwrap();
    assert_eq!(preview["counts"]["outlinedText"], 1, "the page is read with its type: {preview}");
    s.execute(FLATTEN, &json!({"ids": [id.0], "textToOutlines": true})).unwrap();
    assert_eq!(tally(doc(&s)), Tally::default());
    assert_looks_like(&s, &before, "page 2");
    let mut ink: Option<Rect> = None;
    doc(&s).walk(|n| {
        if n.appearance.fill().is_some_and(|f| !f.paint.is_none())
            && matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
            && let Some(b) = n.geometric_bounds()
        {
            ink = Some(ink.map_or(b, |r| r.union(b)));
        }
    });
    let ink = ink.expect("the outlined letter");
    assert!((ink.width() - 80.0).abs() < 1.0 && (ink.height() - 70.0).abs() < 1.0, "the bar of the file's font: {ink:?}");
}

/// Writes a file titled `title` with type and a blue square in a layer whose look makes a group of
/// it. That group nests the square deeper than an object can be.
fn deep_source(path: &str, title: &str) {
    source(path, title, |d| {
        // A hidden effect makes a group of the layer and adds no transparency.
        let hidden = Effect { id: "distort.transform".into(), params: json!({"scaleH": 50, "scaleV": 50}), visible: false };
        Arc::make_mut(&mut d.layers[0]).appearance.effects.push(hidden);
        let mut art = filled(d, Rect::new(2.0, 2.0, 14.0, 14.0), solid(BLUE));
        // The layer is 1 deep and the square one level short of the limit.
        for _ in 0..vectorcraft_doc::depth::MAX_DEPTH - 3 {
            art = Node::group(d.alloc_id(), vec![Arc::new(art)]);
        }
        vec![art, letters(d)]
    });
}

/// The group for the look of a file's layer adds a level to the art that takes the place of a linked
/// file: art that then nests too deep is merged, with a warning, and the type is outlined.
#[test]
fn flattening_merges_deep_art_in_a_layer_with_a_look_and_warns() {
    let _g = settings_lock();
    let dir = Folder::new("flatten-deep-look");
    let src = dir.file("deep.vectorcraft");
    deep_source(&src, "flatten-deep-look");
    let mut s = session();
    let id = place(&mut s, &src);
    let before = picture(&s);
    // The square covers 144 pixels, too few for the picture check to miss.
    let blue = |pixels: &[u8]| pixels.chunks(4).filter(|px| px.iter().zip(BLUE).all(|(a, b)| a.abs_diff(b) <= 8)).count();
    assert!(blue(&before) >= 100, "the page shows the square before");
    let r = s.execute(FLATTEN, &json!({"ids": [id.0], "textToOutlines": true})).unwrap();
    let merged = vectorcraft_doc::depth::merged_note();
    assert_eq!((&r["warning"], &r["warningDetails"]), (&json!(merged), &json!([merged])), "{r}");
    assert_eq!(tally(doc(&s)), Tally::default(), "outlines alone");
    assert!(!doc(&s).too_deep(None));
    assert_looks_like(&s, &before, "deep art");
    assert!(blue(&picture(&s)) >= 100, "the merged art keeps the square");
}

/// PDF, EPS and print output that outlines the type of a linked file warns, once, of the file's art
/// that nests too deep in place of it, where it is on an exported page.
#[test]
fn output_warns_of_deep_art_of_a_linked_file_on_its_pages() {
    let _g = settings_lock();
    let dir = Folder::new("output-deep-look");
    let src = dir.file("deep.vectorcraft");
    deep_source(&src, "output-deep-look");
    let merged = json!(vectorcraft_doc::depth::merged_note());
    let outlined = json!({"textToOutlines": true});
    let print = json!({"advanced": {"flattenerPreset": "Outlined"}});
    for (at, warns) in [([200, 150], 1), ([2000, 150], 0)] {
        let mut s = session();
        s.execute("flattener.presets.save", &json!({"name": "Outlined", "preset": "high", "textToOutlines": true})).unwrap();
        let id = place_with(&mut s, &src, &json!({ "at": at }));
        // Art on the page in the same group does not put the file there.
        let on_page = s.execute("shape.rectangle", &json!({"x": 300, "y": 250, "width": 20, "height": 20})).unwrap()["id"].clone();
        s.execute("select.set", &json!({"ids": [id.0, on_page]})).unwrap();
        s.execute("object.group", &json!({})).unwrap();
        for (what, command, params) in [
            ("PDF 1.3", "document.exportPdf", json!({"compatibility": "1.3", "preserveEditing": false, "flattener": outlined})),
            ("EPS", "document.exportEps", json!({"artboards": [0], "flattener": outlined, "previewFormat": "none"})),
            ("print to PDF", "file.print", json!({"format": "pdf", "settings": print})),
            ("print to PostScript", "file.print", json!({"format": "postscript", "settings": print})),
        ] {
            let r = s.execute(command, &params).unwrap();
            let told = r["warnings"].as_array().unwrap().iter().filter(|w| **w == merged).count();
            assert_eq!(told, warns, "{what} at {at:?}: {}", r["warnings"]);
        }
    }
}

/// A linked PDF page with overlapping rectangles and two small faded squares on them becomes paths and an
/// image of each square. The rectangles alone split into more regions than the balance allows.
#[test]
fn flattening_a_linked_pdf_rasterizes_only_its_faded_areas() {
    let _g = settings_lock();
    let dir = Folder::new("flatten-pdf-areas");
    let src = dir.file("page.pdf");
    let mut d = Document::new(200.0, 100.0);
    d.title = "flatten-pdf-areas".into();
    let layer = d.layers[0].id;
    let mut art = vec![];
    for (row, column) in (0..9_u8).flat_map(|row| (0..19_u8).map(move |column| (row, column))) {
        let (x, y) = (10.0 * f64::from(column), 10.0 * f64::from(row));
        let shade = (column + 2 * row) % 5;
        art.push(filled(&mut d, Rect::new(x, y, x + 15.0, y + 15.0), solid([40 * shade, 90, 200 - 30 * shade])));
    }
    for r in [Rect::new(23.0, 23.0, 33.0, 33.0), Rect::new(153.0, 43.0, 163.0, 53.0)] {
        let mut square = filled(&mut d, r, solid([250, 240, 230]));
        let mask = filled(&mut d, r, solid([128, 128, 128]));
        square.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true)));
        art.push(square);
    }
    for n in art {
        d.insert(Some(layer), usize::MAX, n).unwrap();
    }
    write(&src, &cmd::fileio::encode_all(&d, "pdf", &json!({"preserveEditing": false})).unwrap().files[0].1);

    let mut s = session();
    let id = place(&mut s, &src);
    let before = picture(&s);
    let r = s.execute(FLATTEN, &json!({"ids": [id.0], "balance": 40, "lineArtPpi": 144})).unwrap();
    assert_eq!(r["rasterized"], 2, "{r}");
    // Each square touches 3 by 3 of the 171 rectangles, which split into 629 regions.
    assert!((171 - 2 * 9..300).contains(&r["vector"].as_u64().unwrap()), "{r}");
    assert_eq!(tally(doc(&s)), Tally { images: 2, ..Default::default() });
    assert_looks_like(&s, &before, "flattened page");
    // Each image shows its own square. The squares are too small to count in the whole picture.
    let mut middles = vec![];
    doc(&s).walk(|n| {
        if matches!(n.kind, NodeKind::Image(_)) {
            middles.extend(n.geometric_bounds().map(|b| b.center()));
        }
    });
    let after = picture(&s);
    let color = |pixels: &[u8], middle: Point| {
        let at = (middle.y as usize - 1) * 400 + middle.x as usize - 1;
        [0, 1, 2].map(|c| i32::from(pixels[4 * at + c]))
    };
    let apart = |a: [i32; 3], b: [i32; 3]| (0..3).map(|c| (a[c] - b[c]).abs()).max().unwrap_or(0);
    let [first, second] = middles[..] else { panic!("the middles of two images: {middles:?}") };
    let (was_first, was_second) = (color(&before, first), color(&before, second));
    assert!(apart(was_first, was_second) > 24, "the squares show {was_first:?} and {was_second:?}");
    for (middle, was) in [(first, was_first), (second, was_second)] {
        let is = color(&after, middle);
        assert!(apart(was, is) <= 8, "the square at {middle:?} showed {was:?} and now {is:?}");
    }
}

/// A file that can't be read stays linked, with a warning and no undo step.
#[test]
fn flattening_keeps_a_missing_file_linked_and_warns() {
    let _g = settings_lock();
    let dir = Folder::new("flatten-missing");
    let (src, saved) = (dir.file("sign.vectorcraft"), dir.file("parent.vectorcraft"));
    source(&src, "flatten-missing", |d| vec![letters(d)]);
    let mut s = session();
    let id = place(&mut s, &src);
    save(&mut s, &saved);
    std::fs::remove_file(&src).unwrap();
    open(&mut s, &saved);
    for changed in [false, true] {
        if changed {
            source(&src, "flatten-missing-changed", |d| vec![letters(d), frame(d)]);
        }
        let start = steps(&s);
        let r = s.execute(FLATTEN, &json!({"ids": [id.0], "textToOutlines": true})).unwrap();
        assert!(r["warning"].as_str().unwrap().starts_with("1 placed document can still hold type or strokes"), "{r}");
        assert_eq!(r["warningDetails"], json!([r["warning"]]), "{r}");
        assert_eq!((tally(doc(&s)).placed, steps(&s)), (1, start), "changed: {changed}");
        let r = s.execute(FLATTEN, &json!({"ids": [id.0]})).unwrap();
        assert_eq!(r["warning"], Value::Null, "without the options the file isn't looked for: {r}");
    }
}

/// A file placed in the placed file that can't be read stays linked in the outlined art.
#[test]
fn flattening_warns_for_a_missing_file_in_a_linked_file() {
    let _g = settings_lock();
    let dir = Folder::new("flatten-missing-child");
    let (child, card) = (dir.file("child.vectorcraft"), dir.file("card.vectorcraft"));
    source(&child, "flatten-missing-child", |d| vec![letters(d)]);
    let mut file = session();
    place(&mut file, &child);
    let p = json!({"x": 20, "y": 80, "text": "HH", "size": 60, "font": vectorcraft_text::FALLBACK_FAMILY});
    file.execute("text.create", &p).unwrap();
    save(&mut file, &card);
    std::fs::remove_file(&child).unwrap();
    let mut s = session();
    let id = place(&mut s, &card);
    let r = s.execute(FLATTEN, &json!({"ids": [id.0], "textToOutlines": true})).unwrap();
    assert!(r["warning"].as_str().unwrap().contains("1 placed document can still hold"), "{r}");
    assert_eq!(tally(doc(&s)), Tally { placed: 1, ..Default::default() });
}

/// Each placed document that stays linked in the outlined art of one linked file counts.
#[test]
fn flattening_counts_every_missing_file_left_in_a_linked_file() {
    let _g = settings_lock();
    let dir = Folder::new("flatten-missing-children");
    let card = dir.file("card.vectorcraft");
    let children = ["one", "two"].map(|name| dir.file(&format!("{name}.vectorcraft")));
    let mut file = session();
    for (i, child) in children.iter().enumerate() {
        source(child, &format!("flatten-missing-children-{i}"), |d| vec![letters(d)]);
        place(&mut file, child);
    }
    let p = json!({"x": 20, "y": 80, "text": "HH", "size": 60, "font": vectorcraft_text::FALLBACK_FAMILY});
    file.execute("text.create", &p).unwrap();
    save(&mut file, &card);
    for child in &children {
        std::fs::remove_file(child).unwrap();
    }
    let mut s = session();
    let id = place(&mut s, &card);
    let r = s.execute(FLATTEN, &json!({"ids": [id.0], "textToOutlines": true})).unwrap();
    assert_eq!(tally(doc(&s)), Tally { placed: 2, ..Default::default() });
    assert!(r["warning"].as_str().unwrap().starts_with("2 placed documents can still hold"), "{r}");
}

/// A placed document draws its file's art without the fill and stroke set on it, and so does the
/// art that takes its place.
#[test]
fn flattening_does_not_paint_the_undrawn_fill_and_stroke_of_a_linked_file() {
    let _g = settings_lock();
    let dir = Folder::new("flatten-painted");
    let src = dir.file("sign.vectorcraft");
    source(&src, "flatten-painted", |d| vec![letters(d)]);
    let mut s = session();
    let id = place(&mut s, &src);
    s.edit("Paint the placed document", |d, _| {
        *d.node_mut(id).unwrap().appearance = Appearance::basic(solid(BLUE), solid(RED), 10.0);
        Ok(())
    })
    .unwrap();
    let before = picture(&s);
    s.execute(FLATTEN, &json!({"ids": [id.0], "textToOutlines": true})).unwrap();
    assert_eq!(tally(doc(&s)), Tally::default());
    assert_looks_like(&s, &before, "painted");
}

/// In a Repeat, every copy becomes outlines; as a clipping path, the link clips by its box as before.
#[test]
fn flattening_places_repeats_of_linked_files_and_leaves_those_that_clip() {
    let _g = settings_lock();
    let dir = Folder::new("flatten-holders");
    let src = dir.file("sign.vectorcraft");
    source(&src, "flatten-holders", |d| vec![letters(d)]);
    let mut s = session();
    let id = place(&mut s, &src);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("object.scale", &json!({"sx": 50, "sy": 50, "ids": [id.0]})).unwrap();
    let repeat = s.execute("object.repeat.grid", &json!({"ids": [id.0], "rows": 2, "cols": 2})).unwrap()["id"].clone();
    let before = picture(&s);
    s.execute(FLATTEN, &json!({"ids": [repeat], "textToOutlines": true})).unwrap();
    assert_eq!(tally(doc(&s)), Tally::default());
    assert_looks_like(&s, &before, "repeat");

    let mut s = session();
    let id = place(&mut s, &src);
    let group = s
        .edit("Clip by the placed document", |d, _| {
            let art = filled(d, Rect::new(0.0, 0.0, 400.0, 300.0), solid(BLUE));
            let (layer, at, _) = d.position(id).unwrap();
            let clip = d.remove(id)?;
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(Node::clone(&clip)), Arc::new(art)]);
            group.set_clips(true);
            let group_id = group.id;
            d.insert(layer, at, group)?;
            Ok(group_id)
        })
        .unwrap();
    let start = steps(&s);
    let r = s.execute(FLATTEN, &json!({"ids": [group.0], "textToOutlines": true})).unwrap();
    assert_eq!((tally(doc(&s)).placed, steps(&s), &r["warning"]), (1, start, &Value::Null), "{r}");

    // The preview doesn't list the link that clips either, also when transparent art covers it.
    let over = see_through(&mut s);
    let preview = s.execute("flattener.preview", &json!({"ids": [group.0, over], "textToOutlines": true})).unwrap();
    assert!(preview["counts"]["transparentObjects"].as_u64() > Some(0), "{preview}");
    assert_eq!(preview["counts"]["outlinedText"], 0, "{preview}");
}

/// Art that shows its strokes past its shapes takes the place of a link in an envelope at the size
/// the link had there.
#[test]
fn flattening_keeps_the_size_of_a_linked_file_in_an_envelope() {
    let _g = settings_lock();
    let dir = Folder::new("flatten-envelope");
    let src = dir.file("sign.vectorcraft");
    source(&src, "flatten-envelope", |d| {
        let mut border = frame(d);
        *border.appearance = Appearance::basic(Paint::None, solid(RED), 30.0);
        vec![border, letters(d)]
    });
    let mut s = session();
    let id = place_with(&mut s, &src, &json!({"crop": "bounding"}));
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let envelope = s.execute("object.envelope.makeWithWarp", &json!({"style": "arch", "bend": 20})).unwrap()["id"].clone();
    let before = doc(&s).node(id).unwrap().geometric_bounds().unwrap();
    s.execute(FLATTEN, &json!({"ids": [envelope], "textToOutlines": true})).unwrap();
    assert_eq!((tally(doc(&s)).placed, tally(doc(&s)).text), (0, 0));
    let after = doc(&s).node(id).unwrap().geometric_bounds().unwrap();
    let moved = [after.x0 - before.x0, after.y0 - before.y0, after.x1 - before.x1, after.y1 - before.y1];
    assert!(moved.iter().all(|d| d.abs() < 0.01), "{before:?} became {after:?}");
}

/// An envelope in the art of a placed document maps a symbol instance from the 20 × 20 square that stands for
/// it, and so it does the outlines of the type in the symbol.
#[test]
fn flattening_the_type_of_an_instance_in_an_envelope_of_a_linked_file_keeps_the_box_of_the_envelope() {
    use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions, envelope_source};
    let _g = settings_lock();
    let dir = Folder::new("flatten-instance-in-envelope");
    let src = dir.file("sign.vectorcraft");
    source(&src, "flatten-instance-in-envelope", |d| {
        let art = letters(d);
        let content = vec![Arc::new(instance(d, "Word", art))];
        let kind = Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 0 });
        let envelope = NodeKind::Envelope { content, kind, fidelity: 50.0, editing: false, options: EnvelopeOptions::NEW, frame: Default::default() };
        vec![Node::new(d.alloc_id(), envelope)]
    });
    let mut s = session();
    let id = place(&mut s, &src);
    s.execute(FLATTEN, &json!({"ids": [id.0], "textToOutlines": true})).unwrap();
    assert_eq!(tally(doc(&s)), Tally::default(), "the file and the instance are art, with outlined type");
    let mut boxes = vec![];
    doc(&s).walk(|n| {
        if let NodeKind::Envelope { options, .. } = &n.kind {
            assert_ne!(options.bounds_shift, [0.0; 4], "the letters are larger than the square");
            boxes.push(envelope_source(n).unwrap().bounds);
        }
    });
    let [kept] = boxes[..] else { panic!("one envelope: {boxes:?}") };
    assert!((kept.width() - 20.0).abs() < 1e-6 && (kept.height() - 20.0).abs() < 1e-6, "{kept:?}");
}

/// The copies of a Repeat are placed before the link they show, selected alone, is opened for its
/// strokes: the art measures less than the box of the link, and copies placed by it would move.
#[test]
fn flattening_the_strokes_of_a_linked_file_in_a_repeat_keeps_its_copies_in_place() {
    let _g = settings_lock();
    let dir = Folder::new("flatten-repeat-strokes");
    let src = dir.file("bar.vectorcraft");
    source(&src, "flatten-repeat-strokes", |d| {
        let line = shapes::line(Point::new(20.0, 50.0), Point::new(80.0, 50.0));
        vec![Node::path(d.alloc_id(), line, Appearance::basic(Paint::None, solid(RED), 30.0))]
    });
    let mut s = session();
    let id = place_with(&mut s, &src, &json!({"at": [70, 70], "crop": "bounding"}));
    s.execute("object.repeat.grid", &json!({"ids": [id.0], "rows": 2, "cols": 3})).unwrap();
    let before = picture(&s);
    s.execute(FLATTEN, &json!({"ids": [id.0], "strokesToOutlines": true})).unwrap();
    assert_eq!(tally(doc(&s)), Tally::default());
    let mut repeats = 0;
    doc(&s).walk(|n| repeats += usize::from(matches!(n.kind, NodeKind::Repeat(_))));
    assert_eq!(repeats, 0, "the copies are placed");
    assert_looks_like(&s, &before, "repeated strokes");
}

/// The stroke of a clipping layer's clipping path shows under the copy of a see-through linked file in
/// a layer above after its strokes become outlines. The link itself lies beside the clipping layer.
#[test]
fn flattening_the_strokes_of_a_repeated_linked_file_keeps_the_stroke_of_a_clipping_path_under_a_copy() {
    let _g = settings_lock();
    let dir = Folder::new("flatten-repeat-over-clip");
    let src = dir.file("bar.vectorcraft");
    source(&src, "flatten-repeat-over-clip", |d| {
        let line = shapes::line(Point::new(20.0, 50.0), Point::new(80.0, 50.0));
        vec![Node::path(d.alloc_id(), line, Appearance::basic(Paint::None, solid(RED), 30.0))]
    });
    let mut s = session();
    let id = place_with(&mut s, &src, &json!({"at": [70, 70], "crop": "bounding"}));
    s.execute("transparency.set", &json!({"ids": [id.0], "opacity": 50})).unwrap();
    let link = doc(&s).node(id).unwrap().geometric_bounds().unwrap();
    s.execute("object.repeat.grid", &json!({"ids": [id.0], "rows": 1, "cols": 2, "hSpacing": 20})).unwrap();
    // The left side of the clipping path runs down through the middle of the copy.
    let left = (link.center().x + link.width() + 20.0).round();
    assert!(link.x1 < left - 10.0, "the link is beside the stroke: {link:?}");
    let layer = s
        .edit("Clipping layer below", |d, _| {
            let stroke = Appearance::basic(Paint::None, solid(BLUE), 20.0);
            let mut clip = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(left, 20.0, left + 120.0, 200.0)), stroke);
            clip.set_clipping_path(true);
            let art = filled(d, Rect::new(left + 60.0, 120.0, left + 100.0, 160.0), solid(RED));
            let mut layer = Node::layer(d.alloc_id(), "Clipped", vectorcraft_doc::LayerColor::Preset(1));
            layer.set_clips(true);
            *layer.children_mut().unwrap() = vec![Arc::new(clip), Arc::new(art)];
            let id = layer.id;
            d.layers.insert(0, Arc::new(layer));
            Ok(id)
        })
        .unwrap();

    let color = |pixels: &[u8], x: usize, y: usize| std::array::from_fn::<u8, 4, _>(|k| pixels[(y * 400 + x) * 4 + k]);
    let before = picture(&s);
    let column = left as usize;
    let stroke = color(&before, column, 35);
    let even = |x: usize, y: usize| (x - 1..=x + 1).all(|i| (y - 1..=y + 1).all(|k| color(&before, i, k) == color(&before, x, y)));
    let covered: Vec<(usize, usize)> = (column - 7..column + 7)
        .flat_map(|x| (40..120).map(move |y| (x, y)))
        .filter(|&(x, y)| color(&before, x, y) != stroke && even(x, y))
        .collect();
    assert!(covered.len() > 100, "the copy is over the stroke at {covered:?}");

    let ids = json!([layer.0, id.0]);
    let preview = json!({"ids": ids, "strokesToOutlines": true, "highlight": "allAffected"});
    let affected = s.execute("flattener.preview", &preview).unwrap()["regions"].clone();
    assert!(affected.as_array().unwrap().iter().any(|r| r["id"] == layer.0), "{affected}");

    s.execute(FLATTEN, &json!({"ids": ids, "strokesToOutlines": true})).unwrap();
    assert!(!doc(&s).node(layer).unwrap().clips(), "the clipping path is with the art of the layer");
    let after = picture(&s);
    for (x, y) in covered {
        let (was, is) = (color(&before, x, y), color(&after, x, y));
        for (a, b) in was.into_iter().zip(is) {
            assert!(a.abs_diff(b) <= 8, "at {x}, {y}: {was:?} became {is:?}");
        }
    }
}

/// Area type that wraps around a link keeps wrapping around its box, not into the art that takes
/// its place.
#[test]
fn flattening_keeps_type_wrapped_around_the_box_of_a_linked_file() {
    let _g = settings_lock();
    let dir = Folder::new("flatten-wrap");
    let src = dir.file("frame.vectorcraft");
    source(&src, "flatten-wrap", |d| vec![frame(d)]);
    let text = "HHHH ".repeat(400);
    // Type wraps around the upright box of a turned link.
    for (crop, angle) in [("bounding", 0), ("bounding", 30), ("artboard", 0), ("artboard", 30)] {
        let case = format!("{crop}, {angle} degrees");
        let mut s = session();
        let p = json!({"x": 0, "y": 20, "text": text, "size": 9, "font": vectorcraft_text::FALLBACK_FAMILY, "area": {"width": 400, "height": 260}});
        s.execute("text.create", &p).unwrap();
        let id = place_with(&mut s, &src, &if crop == "bounding" { json!({"crop": crop}) } else { json!({}) });
        if angle != 0 {
            s.execute("object.rotate", &json!({"angle": angle, "ids": [id.0]})).unwrap();
        }
        let unwrapped = picture(&s);
        s.execute("object.textWrap.make", &json!({"ids": [id.0]})).unwrap();
        let before = picture(&s);
        assert!(unwrapped != before, "{case}: the type wraps around the link");
        s.execute(FLATTEN, &json!({"ids": [id.0], "strokesToOutlines": true})).unwrap();
        assert_eq!(tally(doc(&s)), Tally { text: 1, ..Default::default() }, "{case}");
        assert_looks_like(&s, &before, &case);
    }
}

/// A symbol instance with an effect on its fill stays as it is when the symbol holds a linked file,
/// with a warning that counts each linked file in the symbol: the type beside it is outlined, and
/// the page looks the same.
#[test]
fn flattening_keeps_a_file_in_a_symbol_with_a_fill_effect_and_warns() {
    let _g = settings_lock();
    let dir = Folder::new("flatten-symbol-file");
    let card = dir.file("card.vectorcraft");
    source(&card, "flatten-symbol-file", |d| {
        d.images.insert("photo".into(), vectorcraft_doc::ImageBlob::new("image/png", png(60, 60, RED)));
        let image =
            ImageObject { key: "photo".into(), width: 60, height: 60, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        vec![Node::new(d.alloc_id(), NodeKind::Image(Box::new(image))), letters(d)]
    });
    for (links, warning) in [(1, "1 placed document can still hold"), (2, "2 placed documents can still hold")] {
        let src = dir.file(&format!("poster-{links}.vectorcraft"));
        let mut file = session();
        let placed: Vec<_> = (0..links).map(|_| place(&mut file, &card)).collect();
        file.edit("Make a symbol of the links", |d, _| {
            let layer = d.layers[0].id;
            let mut art = vec![];
            for link in &placed {
                art.push(d.remove(*link)?);
            }
            let art = Node::group(d.alloc_id(), art);
            let mut n = instance(d, "Card", art);
            *n.appearance = Appearance::basic(Paint::None, Paint::None, 0.0);
            n.appearance.items[0].effects_mut().push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 3}), visible: true });
            d.insert(Some(layer), usize::MAX, n)?;
            let beside = letters(d);
            d.insert(Some(layer), usize::MAX, beside)?;
            Ok(())
        })
        .unwrap();
        save(&mut file, &src);

        let mut s = session();
        let id = place(&mut s, &src);
        let before = picture(&s);
        let r = s.execute(FLATTEN, &json!({"ids": [id.0], "textToOutlines": true})).unwrap();
        assert!(r["warning"].as_str().unwrap().contains(warning), "{links}: {r}");
        assert_eq!(tally(doc(&s)), Tally { symbols: 1, ..Default::default() }, "{links}");
        assert_looks_like(&s, &before, &format!("{links} in a symbol"));
    }
}

/// A linked file whose only strokes are in a symbol instance is replaced for the strokes the
/// instance shows: one it adds to its symbol's art counts, and one it takes away does not.
#[test]
fn flattening_outlines_the_strokes_that_a_symbol_instance_adds() {
    let _g = settings_lock();
    let dir = Folder::new("flatten-instance-strokes");
    for (case, adds) in [("adds", true), ("removes", false)] {
        let title = format!("flatten-instance-{case}");
        let src = dir.file(&format!("{case}.vectorcraft"));
        source(&src, &title, |d| {
            let art = if adds { filled(d, Rect::new(20.0, 20.0, 180.0, 80.0), solid(BLUE)) } else { frame(d) };
            let mut n = instance(d, "Badge", art);
            d.symbols[0].dynamic = true;
            let stroke = Some(if adds { solid(RED) } else { Paint::None });
            n.extras_mut().symbol_overrides = vec![SymbolOverride { stroke, ..Default::default() }];
            // The removed stroke leaves nothing to see.
            let beside = filled(d, Rect::new(0.0, 0.0, 10.0, 10.0), solid(BLUE));
            vec![n, beside]
        });
        let mut s = session();
        let id = place(&mut s, &src);
        let before = picture(&s);
        let p = json!({"ids": [id.0], "strokesToOutlines": true});
        let counted = s.execute("flattener.preview", &p).unwrap()["counts"]["outlinedStrokes"].clone();
        assert_eq!(counted, usize::from(adds), "{case}: the preview counts the file");
        s.execute(FLATTEN, &p).unwrap();
        assert_eq!(tally(doc(&s)), Tally { placed: usize::from(!adds), ..Default::default() }, "{case}");
        assert_looks_like(&s, &before, case);
    }
}

/// A half-transparent rectangle over the page → its id.
fn see_through(s: &mut Session) -> u64 {
    s.edit("Cover the page", |d, _| {
        let mut n = filled(d, Rect::new(0.0, 0.0, 400.0, 300.0), solid(BLUE));
        n.opacity = 0.5;
        let (id, layer) = (n.id, d.layers[0].id);
        d.insert(Some(layer), usize::MAX, n)?;
        Ok(id.0)
    })
    .unwrap()
}

/// Flattened art is outlined throughout: the preview lists a linked file under transparent art for
/// strokes that only a Repeat in it holds.
#[test]
fn the_preview_lists_a_flattened_file_for_the_strokes_of_its_repeats() {
    let _g = settings_lock();
    let dir = Folder::new("flatten-preview-repeat");
    let src = dir.file("tiles.vectorcraft");
    let mut file = session();
    let tile = file
        .edit("Add a stroked tile", |d, _| {
            let (n, layer) = (frame(d), d.layers[0].id);
            let id = n.id;
            d.insert(Some(layer), usize::MAX, n)?;
            Ok(id.0)
        })
        .unwrap();
    file.execute("object.repeat.grid", &json!({"ids": [tile], "rows": 2, "cols": 2})).unwrap();
    save(&mut file, &src);
    let mut s = session();
    let id = place(&mut s, &src);
    let counts = |s: &mut Session, ids: Value| {
        s.execute("flattener.preview", &json!({"ids": ids, "strokesToOutlines": true})).unwrap()["counts"]["outlinedStrokes"].clone()
    };
    assert_eq!(counts(&mut s, json!([id.0])), 0, "alone, the Repeat keeps its strokes");
    let over = see_through(&mut s);
    assert_eq!(counts(&mut s, json!([id.0, over])), 1);
}

/// What a PDF 1.3 file of `s` holds on its page, with the flattener options `flattener`.
fn exported(s: &mut Session, flattener: Value) -> Tally {
    let p = json!({"compatibility": "1.3", "preserveEditing": false, "advanced": {"outlineText": false}, "flattener": flattener});
    let r = s.execute("document.exportPdf", &p).unwrap();
    let bytes = vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap();
    tally(&cmd::fileio::page_document(&bytes, 0, &Default::default()).unwrap().0)
}

/// An export with the option outlines the type of linked files in the exported file alone.
#[test]
fn exports_that_flatten_outline_the_type_of_linked_files_and_keep_the_link() {
    let _g = settings_lock();
    let dir = Folder::new("flatten-export");
    let src = dir.file("sign.vectorcraft");
    source(&src, "flatten-export", |d| vec![letters(d)]);
    let mut s = session();
    place(&mut s, &src);
    let start = steps(&s);
    assert!(exported(&mut s, json!({})).text > 0, "type stays type without the option");
    let flat = exported(&mut s, json!({"textToOutlines": true}));
    assert_eq!((flat.text, flat.images), (0, 0), "{flat:?}");
    assert_eq!((tally(doc(&s)).placed, steps(&s)), (1, start), "the open document keeps its link");
}

/// An instance of a new symbol `name` that holds `art`, with an effect on its fill.
fn instance_with_a_fill_effect(d: &mut Document, name: &str, art: Node) -> Node {
    let mut n = instance(d, name, art);
    *n.appearance = Appearance::basic(Paint::None, Paint::None, 0.0);
    n.appearance.items[0].effects_mut().push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 3}), visible: true });
    n
}

/// Write a file at `src` with a symbol instance that has an effect on its fill and whose symbol
/// holds the linked file `card`; with `beside`, large type too.
fn poster_with_a_live_symbol(src: &str, card: &str, beside: bool) {
    let mut file = session();
    let link = place(&mut file, card);
    file.edit("Make a symbol of the link", |d, _| {
        let layer = d.layers[0].id;
        let link = d.remove(link)?;
        let art = Node::group(d.alloc_id(), vec![link]);
        let n = instance_with_a_fill_effect(d, "Card", art);
        d.insert(Some(layer), usize::MAX, n)?;
        if beside {
            let n = letters(d);
            d.insert(Some(layer), usize::MAX, n)?;
        }
        Ok(())
    })
    .unwrap();
    save(&mut file, src);
}

/// The warnings of the output `command` with `params` on symbol instances that stay live.
fn live_warnings(s: &mut Session, command: &str, params: &Value) -> Vec<String> {
    let r = s.execute(command, params).unwrap();
    let warnings = r["warnings"].as_array().unwrap().iter().filter_map(Value::as_str);
    warnings.filter(|w| w.contains("symbol instance that is in perspective")).map(str::to_owned).collect()
}

/// The warnings that [`live_warnings`] finds when type (`text`) or strokes stay.
fn warnings_for(text: bool, strokes: bool) -> Vec<String> {
    let what = match (text, strokes) {
        (false, false) => return vec![],
        (true, false) => "type",
        (false, true) => "strokes",
        (true, true) => "type and strokes",
    };
    vec![format!(
        "{what} may not be converted to outlines in a placed document's symbol instance that is in perspective or has effects on its fills or strokes: its symbol or opacity mask holds another placed document"
    )]
}

/// PDF, EPS and print output warn about the type and strokes that the outline options leave in a
/// symbol of a placed file that holds another linked file, also when the options change nothing
/// else. Type that the file writes as outlines anyway gives no warning.
#[test]
fn outputs_warn_about_type_and_strokes_left_in_a_symbol_of_a_linked_file() {
    let _g = settings_lock();
    let dir = Folder::new("flatten-live-output");
    let card = dir.file("card.vectorcraft");
    source(&card, "flatten-live-output", |d| vec![letters(d), frame(d)]);
    for beside in [false, true] {
        let src = dir.file(&format!("poster-{beside}.vectorcraft"));
        poster_with_a_live_symbol(&src, &card, beside);
        let mut s = session();
        place(&mut s, &src);
        for (text, strokes) in [(false, false), (true, false), (false, true), (true, true)] {
            let flattener = json!({"textToOutlines": text, "strokesToOutlines": strokes});
            let name = format!("Outlines {text} {strokes}");
            s.execute("flattener.presets.save", &json!({"name": name, "options": flattener})).unwrap();
            let pdf = |outline: bool| json!({"compatibility": "1.3", "preserveEditing": false, "advanced": {"outlineText": outline}, "flattener": flattener});
            let eps = json!({"previewFormat": "none", "thumbnails": false, "flattener": flattener});
            let print = |format: &str, artboards: &str| json!({"format": format, "settings": {"artboards": artboards, "advanced": {"flattenerPreset": name}}});
            for (command, params, text) in [
                ("document.exportPdf", pdf(false), text),
                ("document.exportPdf", pdf(true), false),
                ("document.exportEps", eps, false),
                ("file.print", print("pdf", "all"), text),
                ("file.print", print("pdf", "ignore"), text),
                ("file.print", print("postscript", "all"), text),
            ] {
                assert_eq!(live_warnings(&mut s, command, &params), warnings_for(text, strokes), "beside: {beside}, {command} {params}");
            }
        }
    }
}

/// The two outline options together also turn the strokes of type, of its inline graphics and of a
/// Repeat with type into fills: an EPS file, which writes type as outlines, warns when they leave
/// such strokes in a symbol of a linked file.
#[test]
fn an_eps_warns_about_strokes_left_with_type_in_a_symbol_of_a_linked_file() {
    let _g = settings_lock();
    let dir = Folder::new("flatten-live-stroked-type");
    for art in ["plain type", "stroked type", "inline graphic", "repeat"] {
        let (card, src) = (dir.file(&format!("card {art}.vectorcraft")), dir.file(&format!("poster {art}.vectorcraft")));
        source(&card, &format!("flatten-live-stroked-type {art}"), |d| {
            let mut n = letters(d);
            if let NodeKind::Text(t) = &mut n.kind {
                match art {
                    "stroked type" => (t.runs[0].style.stroke, t.runs[0].style.stroke_width) = (solid(RED), 4.0),
                    "inline graphic" => {
                        let graphic = frame(d);
                        d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(graphic) });
                        let style = t.runs[0].style.clone();
                        t.runs.push(TextRun::inline(InlineArt::new("Mark"), style));
                    }
                    _ => {}
                }
            }
            if art == "repeat" {
                let members = vec![Arc::new(n), Arc::new(frame(d))];
                n = Node::new(d.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(members, 10.0, 10.0)));
            }
            vec![n]
        });
        poster_with_a_live_symbol(&src, &card, false);
        let mut s = session();
        place(&mut s, &src);
        for text in [false, true] {
            let flattener = json!({"textToOutlines": text, "strokesToOutlines": true});
            let params = json!({"previewFormat": "none", "thumbnails": false, "flattener": flattener});
            let warns = !live_warnings(&mut s, "document.exportEps", &params).is_empty();
            assert_eq!(warns, art != "plain type" && text, "{art}, text to outlines: {text}");
        }
    }
}

/// The strokes of type count too when that type is in an inline graphic, in a symbol instance that
/// has an effect on its fill and holds a linked file of its own.
#[test]
fn an_eps_warns_about_stroked_type_in_a_live_symbol_of_an_inline_graphic() {
    let _g = settings_lock();
    let dir = Folder::new("flatten-live-inline-instance");
    let [plain, card, src] = ["plain", "card", "poster"].map(|name| dir.file(&format!("{name}.vectorcraft")));
    source(&plain, "flatten-live-inline-instance", |d| vec![filled(d, Rect::new(20.0, 20.0, 60.0, 60.0), solid(BLUE))]);
    let mut file = session();
    let link = place(&mut file, &plain);
    file.edit("Put the link in an inline graphic", |d, _| {
        let layer = d.layers[0].id;
        let link = d.remove(link)?;
        let mut stroked = letters(d);
        if let NodeKind::Text(t) = &mut stroked.kind {
            (t.runs[0].style.stroke, t.runs[0].style.stroke_width) = (solid(RED), 4.0);
        }
        let art = Node::group(d.alloc_id(), vec![link, Arc::new(stroked)]);
        let live = instance_with_a_fill_effect(d, "Pin", art);
        let mark = Node::group(d.alloc_id(), vec![Arc::new(live)]);
        d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(mark) });
        let mut n = letters(d);
        if let NodeKind::Text(t) = &mut n.kind {
            let style = t.runs[0].style.clone();
            t.runs.push(TextRun::inline(InlineArt::new("Mark"), style));
        }
        d.insert(Some(layer), usize::MAX, n)?;
        Ok(())
    })
    .unwrap();
    save(&mut file, &card);
    poster_with_a_live_symbol(&src, &card, false);
    let mut s = session();
    place(&mut s, &src);
    for text in [false, true] {
        let flattener = json!({"textToOutlines": text, "strokesToOutlines": true});
        let params = json!({"previewFormat": "none", "thumbnails": false, "flattener": flattener});
        assert_eq!(live_warnings(&mut s, "document.exportEps", &params), warnings_for(false, text), "text to outlines: {text}");
    }
}

/// An export warns about a symbol instance that stays live only when it shows on a page of the
/// file. A Repeat shows the instance on the pages of its copies too.
#[test]
fn exports_warn_about_a_live_symbol_only_on_the_pages_that_show_it() {
    let _g = settings_lock();
    let dir = Folder::new("flatten-live-pages");
    let (card, src) = (dir.file("card.vectorcraft"), dir.file("poster.vectorcraft"));
    source(&card, "flatten-live-pages", |d| vec![letters(d)]);
    poster_with_a_live_symbol(&src, &card, false);
    let mut s = session();
    let id = place(&mut s, &src);
    s.execute("artboard.new", &json!({"x": 1000, "y": 0, "width": 400, "height": 300})).unwrap();
    let count = |s: &mut Session, board: usize| {
        let p = json!({
            "artboards": [board], "compatibility": "1.3", "preserveEditing": false,
            "advanced": {"outlineText": false}, "flattener": {"textToOutlines": true}
        });
        live_warnings(s, "document.exportPdf", &p).len()
    };
    assert_eq!((count(&mut s, 0), count(&mut s, 1)), (1, 0));
    s.execute("object.hide", &json!({"ids": [id.0]})).unwrap();
    assert_eq!(count(&mut s, 0), 0, "hidden art is not in the file");
    s.execute("object.showAll", &json!({})).unwrap();
    // The second copy goes onto the second artboard, 1000 pt to the right.
    let width = doc(&s).node(id).unwrap().geometric_bounds().unwrap().width();
    s.execute("object.repeat.grid", &json!({"ids": [id.0], "rows": 1, "cols": 2, "hSpacing": 1000.0 - width})).unwrap();
    assert_eq!((count(&mut s, 0), count(&mut s, 1)), (1, 1), "in a Repeat");
}

/// An export finds a nested file beside the copy of the placed file it reads, and outlines its
/// type, also when the document has something else under the nested file's key.
#[test]
fn exports_outline_a_nested_file_found_beside_a_moved_copy() {
    let _g = settings_lock();
    let primary = Folder::new("flatten-nested-primary");
    let backup = Folder::new("flatten-nested-backup");
    let (child, card) = (primary.file("child.vectorcraft"), primary.file("card.vectorcraft"));
    let (child_copy, card_copy) = (backup.file("child.vectorcraft"), backup.file("card.vectorcraft"));
    source(&child, "flatten-nested", |d| vec![letters(d)]);
    let mut file = session();
    let nested = place(&mut file, &child);
    let NodeKind::PlacedDocument(p) = &doc(&file).node(nested).unwrap().kind else { panic!("a placed document") };
    let key = p.key.clone();
    save(&mut file, &card);
    write(&child_copy, &std::fs::read(&child).unwrap());
    write(&card_copy, &std::fs::read(&card).unwrap());
    let saved = primary.file("parent.vectorcraft");
    let mut s = session();
    place(&mut s, &card_copy);
    save(&mut s, &saved);
    // The path the card gives for its link now has another file.
    source(&child, "flatten-nested-changed", |d| vec![frame(d)]);
    open(&mut s, &saved);
    assert!(exported(&mut s, json!({})).text > 0);
    for clash in [false, true] {
        if clash {
            s.edit("Use the key", |d, _| {
                d.images.insert(key.clone(), vectorcraft_doc::ImageBlob::new("image/png", png(20, 20, RED)));
                Ok(())
            })
            .unwrap();
        }
        let flat = exported(&mut s, json!({"textToOutlines": true}));
        assert_eq!((flat.text, flat.images), (0, 0), "clash: {clash}, {flat:?}");
    }
}
