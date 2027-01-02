//! A document of type opened and drawn with the layouts the open keeps, compared with the same
//! document drawn after laying every object out again: the nodes, bounds, baselines and pixels are
//! the same, and the first frame lays out only what it could not take. Each test runs in a
//! process of its own: kept layouts and the font database's generation belong to the whole process.

use std::sync::{Arc, Mutex, MutexGuard};

use craft_geom::{Affine, Point};
use serde_json::{Value, json};
use vectorcraft_doc::{CharStyle, Document, Node, NodeKind, TextObject, TextRun};
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::fileio;
use vectorcraft_render::{RenderOptions, Renderer};
use vectorcraft_testkit::in_own_process;
use vectorcraft_text::test_fonts::{drop_kept_layouts, layouts_on_this_thread};
use vectorcraft_text::{FontDb, KeptLayoutsFrame};

const WIDTH: u32 = 900;
const HEIGHT: u32 = 1300;

/// Taken by each test: kept layouts belong to the whole process.
static PROCESS: Mutex<()> = Mutex::new(());

fn process() -> MutexGuard<'static, ()> {
    PROCESS.lock().unwrap_or_else(|e| e.into_inner())
}

fn style() -> CharStyle {
    CharStyle { size: 40.0, ..CharStyle::default() }
}

fn file_of(objects: Vec<TextObject>) -> Vec<u8> {
    let mut doc = Document::new(f64::from(WIDTH), f64::from(HEIGHT));
    let layer = doc.layers[0].id;
    for (i, mut t) in objects.into_iter().enumerate() {
        t.xf = Affine::translate((20.0, 70.0 * (i + 1) as f64));
        let id = doc.alloc_id();
        doc.insert(Some(layer), usize::MAX, Node::new(id, NodeKind::Text(Box::new(t)))).unwrap();
    }
    vectorcraft_format::save_file(&doc)
}

fn latin() -> Vec<u8> {
    file_of(["Plain Latin type", "AVATAR office", "123 ... 456"].map(|s| TextObject::point(Point::ZERO, s, style())).into())
}

fn mixed_fonts() -> Vec<u8> {
    let font = |family: &str, text: &str| TextRun::new(text, CharStyle { font_family: family.into(), ..style() });
    let mut mixed = TextObject::point(Point::ZERO, "", style());
    mixed.runs = vec![font("Inter", "Inter "), font("JetBrains Mono", "Mono "), font("Source Serif 4", "Serif "), font("No Such Family", "Missing")];
    file_of(vec![mixed, TextObject::point(Point::ZERO, "Source Sans", style())])
}

fn complex_scripts() -> Vec<u8> {
    let scripts = [
        "\u{645}\u{631}\u{62d}\u{628}\u{627}",
        "\u{5e9}\u{5dc}\u{5d5}\u{5dd}",
        "\u{928}\u{92e}\u{938}\u{94d}\u{924}\u{947}",
        "\u{e2a}\u{e27}\u{e31}\u{e2a}\u{e14}\u{e35}",
        "\u{65e5}\u{672c}\u{8a9e} abc",
    ];
    file_of(scripts.map(|s| TextObject::point(Point::ZERO, s, style())).into())
}

/// Area type, and a story through two frames, as a session saves them.
fn threaded_story() -> Vec<u8> {
    let mut s = Session::new();
    s.add_document(Document::new(f64::from(WIDTH), f64::from(HEIGHT)), None);
    let story = "The quick brown fox jumps over the lazy dog and keeps running far beyond the first frame. ".repeat(4);
    let a = s.execute("text.create", &json!({"x": 10, "y": 10, "text": story, "size": 12, "area": {"width": 150, "height": 60}})).unwrap()["id"]
        .as_u64()
        .unwrap();
    let b = s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 150, "height": 200})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    s.execute(
        "text.create",
        &json!({"x": 10, "y": 300, "text": "Area type on its own. ".repeat(20), "size": 12, "area": {"width": 300, "height": 200}}),
    )
    .unwrap();
    vectorcraft_format::save_file(&s.doc().unwrap().doc)
}

fn documents() -> Vec<(&'static str, Vec<u8>)> {
    vec![("Latin", latin()), ("mixed fonts", mixed_fonts()), ("complex scripts", complex_scripts()), ("threaded story", threaded_story())]
}

/// The session `bytes` opened in, as `document.open` reads a file and then opens it.
fn open(bytes: &[u8]) -> Session {
    let name = "layouts.vectorcraft";
    let mut s = Session::new();
    let read = fileio::read_for_open(name, bytes, Some(name.into()), &Value::Null, false, false).unwrap();
    fileio::open_read(&mut s, read).unwrap();
    s
}

fn frame(doc: &Document) -> Vec<u8> {
    Renderer::new().render(doc, WIDTH, HEIGHT, Affine::IDENTITY, &RenderOptions::default()).pixels
}

fn type_objects(doc: &Document) -> Vec<TextObject> {
    let mut all = vec![];
    doc.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            all.push((**t).clone());
        }
    });
    all
}

/// Open once to load every font the document uses: a load changes the font database's generation.
fn fonts_loaded(bytes: &[u8]) {
    let s = open(bytes);
    frame(&s.doc().unwrap().doc);
    drop_kept_layouts();
}

#[test]
fn the_first_frame_draws_the_pixels_of_laying_every_object_out_again() {
    if !in_own_process("open_kept_layouts::the_first_frame_draws_the_pixels_of_laying_every_object_out_again") {
        return;
    }
    let _process = process();
    for (name, bytes) in documents() {
        fonts_loaded(&bytes);
        let s = open(&bytes);
        let doc = &s.doc().unwrap().doc;
        let taken = frame(doc);
        drop_kept_layouts();
        let again = frame(doc);
        assert!(again != frame(&Document::new(f64::from(WIDTH), f64::from(HEIGHT))), "{name}: the frame shows the type");
        let differing = taken.iter().zip(&again).filter(|(a, b)| a != b).count();
        assert_eq!((taken.len(), differing), (again.len(), 0), "{name}: bytes of the frame that differ");
    }
}

#[test]
fn the_kept_layouts_are_the_layouts_of_the_opened_objects() {
    if !in_own_process("open_kept_layouts::the_kept_layouts_are_the_layouts_of_the_opened_objects") {
        return;
    }
    let _process = process();
    for (name, bytes) in documents() {
        fonts_loaded(&bytes);
        let s = open(&bytes);
        let doc = &s.doc().unwrap().doc;
        let mut taken = 0;
        let frame_drawn = KeptLayoutsFrame::begin();
        for t in type_objects(doc) {
            let fresh = vectorcraft_text::layout(FontDb::global(), &t);
            assert_eq!(t.cached_bounds, Some(fresh.bounds), "{name}: {:?}", t.plain_text());
            assert_eq!(t.cached_baselines, fresh.baselines(), "{name}: {:?}", t.plain_text());
            if let Some(kept) = vectorcraft_text::take_kept_layout(&t) {
                let outlines =
                    |l: &vectorcraft_text::TextLayout| l.glyphs.iter().map(|g| (g.font_id, g.gid, g.origin, g.outline.clone())).collect::<Vec<_>>();
                assert!(outlines(&kept) == outlines(&fresh), "{name}: {:?}", t.plain_text());
                assert_eq!(kept.bounds, fresh.bounds, "{name}: {:?}", t.plain_text());
                taken += 1;
            }
        }
        assert!(taken > 0, "{name}: the open kept layouts");
        drop(frame_drawn);
        drop_kept_layouts();
        let again = open(&bytes);
        assert!(*again.doc().unwrap().doc == **doc, "{name}: another open reads the same document");
        drop_kept_layouts();
    }
}

#[test]
fn the_first_frame_lays_out_no_object_the_open_laid_out() {
    if !in_own_process("open_kept_layouts::the_first_frame_lays_out_no_object_the_open_laid_out") {
        return;
    }
    let _process = process();
    let bytes = latin();
    fonts_loaded(&bytes);
    let s = open(&bytes);
    let doc = &s.doc().unwrap().doc;
    let before = layouts_on_this_thread();
    frame(doc);
    assert_eq!(layouts_on_this_thread() - before, 0, "the frame takes every layout");
    // A second renderer has nothing left to take.
    let before = layouts_on_this_thread();
    frame(doc);
    assert_eq!(layouts_on_this_thread() - before, 3);
}

#[test]
fn an_edited_object_is_laid_out_again() {
    if !in_own_process("open_kept_layouts::an_edited_object_is_laid_out_again") {
        return;
    }
    let _process = process();
    let bytes = latin();
    fonts_loaded(&bytes);
    let mut s = open(&bytes);
    let id = {
        let mut ids = vec![];
        s.doc().unwrap().doc.walk(|n| {
            if matches!(n.kind, NodeKind::Text(_)) {
                ids.push(n.id.0);
            }
        });
        ids[0]
    };
    s.execute("text.setText", &json!({"id": id, "text": "Edited"})).unwrap();
    let doc = s.doc().unwrap().doc.clone();
    let before = layouts_on_this_thread();
    let edited = frame(&doc);
    assert_eq!(layouts_on_this_thread() - before, 1, "only the edited object is laid out");
    drop_kept_layouts();
    assert!(edited == frame(&doc), "the frame is what laying every object out again draws");
}

#[test]
fn changing_the_hyphenation_exceptions_or_the_fonts_lays_every_object_out_again() {
    if !in_own_process("open_kept_layouts::changing_the_hyphenation_exceptions_or_the_fonts_lays_every_object_out_again") {
        return;
    }
    let _process = process();
    let bytes = latin();
    fonts_loaded(&bytes);
    let s = open(&bytes);
    let doc = &s.doc().unwrap().doc;
    vectorcraft_text::set_hyphenation_exceptions("");
    let before = layouts_on_this_thread();
    frame(doc);
    assert_eq!(layouts_on_this_thread() - before, 3, "hyphenation exceptions were set");
    let s = open(&bytes);
    let doc = &s.doc().unwrap().doc;
    FontDb::global().add_font(vectorcraft_text::test_fonts::variable_font().unwrap());
    let generation = FontDb::global().generation();
    let before = layouts_on_this_thread();
    frame(doc);
    assert_eq!(layouts_on_this_thread() - before, 3, "fonts were added (generation {generation})");
}

/// The layout of an object the first frame culls is dropped when that frame ends.
#[test]
fn a_frame_lets_go_of_what_it_did_not_draw() {
    if !in_own_process("open_kept_layouts::a_frame_lets_go_of_what_it_did_not_draw") {
        return;
    }
    let _process = process();
    let mut objects = vec![TextObject::point(Point::ZERO, "In view", style())];
    objects.extend((0..3).map(|i| TextObject::point(Point::ZERO, &format!("Out of view {i}"), style())));
    let bytes = file_of(objects);
    fonts_loaded(&bytes);
    let s = open(&bytes);
    let doc = &s.doc().unwrap().doc;
    let small = Renderer::new().render(doc, 300, 100, Affine::IDENTITY, &RenderOptions::default());
    assert_eq!(small.width, 300);
    let out = type_objects(doc).into_iter().find(|t| t.plain_text() == "Out of view 2").unwrap();
    let _frame = KeptLayoutsFrame::begin();
    assert!(vectorcraft_text::take_kept_layout(&out).is_none());
}

/// A thumbnail lays its object out, and the first frame still takes that object's layout.
#[test]
fn a_thumbnail_leaves_the_layouts_for_the_first_frame() {
    if !in_own_process("open_kept_layouts::a_thumbnail_leaves_the_layouts_for_the_first_frame") {
        return;
    }
    let _process = process();
    let bytes = latin();
    fonts_loaded(&bytes);
    let s = open(&bytes);
    let doc = &s.doc().unwrap().doc;
    let mut ids = vec![];
    doc.walk(|n| {
        if matches!(n.kind, NodeKind::Text(_)) {
            ids.push(n.id);
        }
    });
    let before = layouts_on_this_thread();
    assert!(Renderer::new().render_thumbnail(doc, ids[0], 64).is_some());
    assert_eq!(layouts_on_this_thread() - before, 1, "the thumbnail lays its object out");
    let before = layouts_on_this_thread();
    frame(doc);
    assert_eq!(layouts_on_this_thread() - before, 0, "the frame takes every layout");
}

/// A frame of ink amounts ends like any other.
#[test]
fn an_ink_frame_lets_go_of_what_it_did_not_draw() {
    if !in_own_process("open_kept_layouts::an_ink_frame_lets_go_of_what_it_did_not_draw") {
        return;
    }
    let _process = process();
    let mut objects = vec![TextObject::point(Point::ZERO, "In view", style())];
    objects.extend((0..3).map(|i| TextObject::point(Point::ZERO, &format!("Out of view {i}"), style())));
    let bytes = file_of(objects);
    fonts_loaded(&bytes);
    let s = open(&bytes);
    let doc = &s.doc().unwrap().doc;
    let region = craft_geom::Rect::new(0.0, 0.0, 300.0, 100.0);
    assert!(!Renderer::new().render_region_inks(doc, region, 1.0, &RenderOptions::default()).is_empty());
    let out = type_objects(doc).into_iter().find(|t| t.plain_text() == "Out of view 2").unwrap();
    let _frame = KeptLayoutsFrame::begin();
    assert!(vectorcraft_text::take_kept_layout(&out).is_none());
}

/// The wrap outline of a group containing type depends on the fonts available when the
/// document opens. The saved outline was made with the fallback face.
#[test]
fn opening_rebuilds_text_wrap_after_measuring_the_label() {
    if !in_own_process("open_kept_layouts::opening_rebuilds_text_wrap_after_measuring_the_label") {
        return;
    }
    let _process = process();
    const FAMILY: &str = "Open Wrap Sans";
    let make = |thread: bool| {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": WIDTH, "height": HEIGHT})).unwrap();
        let area = s
            .execute(
                "text.create",
                &json!({
                    "x": 25, "y": 55, "text": "word ".repeat(60),
                    "size": 18, "area": {"width": 400, "height": 115}
                }),
            )
            .unwrap();
        if thread {
            s.execute("text.thread.add", &json!({"from": area["id"], "rect": [25, 240, 400, 400]})).unwrap();
        }
        let label = s.execute("text.create", &json!({"x": 40, "y": 110, "text": "Wide words wide", "font": FAMILY, "size": 36})).unwrap();
        s.execute("select.set", &json!({"ids": [label["id"]]})).unwrap();
        s.execute("object.group", &json!({})).unwrap();
        s.execute("object.textWrap.make", &json!({})).unwrap();
        s
    };
    let files = [false, true].map(|thread| {
        let s = make(thread);
        (thread, vectorcraft_format::save_file(&s.doc().unwrap().doc))
    });
    let face = vectorcraft_text::test_fonts::named_copy(true, (FAMILY, "Regular", "Version 1.000", "OpenWrapSans-Regular")).unwrap();
    FontDb::global().add_font(face);
    for (thread, bytes) in files {
        let fresh = make(thread);
        let expected = &fresh.doc().unwrap().doc;
        let saved = vectorcraft_format::load(&bytes).unwrap();
        let want = type_objects(expected);
        if thread {
            assert_ne!(type_objects(&saved)[0].plain_text(), want[0].plain_text(), "the new outline moves the frame break");
        }
        let mut added = Session::new();
        added.add_document(saved, None);
        for s in [open(&bytes), added] {
            let opened = s.doc().unwrap();
            let actual = &opened.doc;
            let got = type_objects(actual);
            assert!(!want[0].wrap.is_empty());
            assert_eq!(got[0].wrap, want[0].wrap, "wrap follows the label as measured on open");
            assert_eq!(got[0].plain_text(), want[0].plain_text());
            assert_eq!(got[0].cached_baselines, want[0].cached_baselines);
            assert!(frame(actual) == frame(expected), "first frame with threading {thread}");
            assert!(!opened.is_dirty());
            assert!(opened.history.undo.is_empty());
        }
    }
}

/// Loading a file must not expand a large wrap object into every text frame without a bound.
#[test]
fn opening_keeps_saved_shapes_when_rebuilding_would_copy_too_much() {
    if !in_own_process("open_kept_layouts::opening_keeps_saved_shapes_when_rebuilding_would_copy_too_much") {
        return;
    }
    let _process = process();
    let mut doc = Document::new(600.0, 600.0);
    let layer = doc.layers[0].id;
    let rect = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 200.0, 200.0));
    let mut t = TextObject::point(Point::ZERO, "word", style());
    t.kind = vectorcraft_doc::TextKind::Area { frame: rect.clone() };
    for _ in 0..100 {
        let node = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t.clone())));
        doc.insert(Some(layer), usize::MAX, node).unwrap();
    }
    let mut path = rect;
    path.subpaths.resize(4100, path.subpaths[0].clone());
    let mut shape = Node::path(doc.alloc_id(), path, Default::default());
    shape.extras_mut().wrap = Some(vectorcraft_doc::TextWrap::default());
    doc.insert(Some(layer), usize::MAX, shape).unwrap();
    let mut s = Session::new();
    let bytes = vectorcraft_format::save_file(&doc);
    let result = fileio::open_bytes(&mut s, "wrapping.vectorcraft", &bytes, None).unwrap();
    assert!(result["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("Text Wrap")));
    assert!(type_objects(&s.doc().unwrap().doc).iter().all(|t| t.wrap.is_empty()));
}

/// The art of symbols has the limit of the layers: past it, a symbol's type keeps its saved shapes,
/// type on the layers still wraps, and the file opens with one warning.
#[test]
fn opening_keeps_saved_shapes_in_a_symbol_past_the_wrap_limit() {
    if !in_own_process("open_kept_layouts::opening_keeps_saved_shapes_in_a_symbol_past_the_wrap_limit") {
        return;
    }
    let _process = process();
    let mut doc = Document::new(600.0, 600.0);
    let layer = doc.layers[0].id;
    let rect = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 200.0, 200.0));
    let mut t = TextObject::point(Point::ZERO, "word", style());
    t.kind = vectorcraft_doc::TextKind::Area { frame: rect.clone() };
    let wrap_object = |path: craft_geom::PathData, doc: &mut Document| {
        let mut shape = Node::path(doc.alloc_id(), path, Default::default());
        shape.extras_mut().wrap = Some(vectorcraft_doc::TextWrap::default());
        shape
    };
    let node = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t.clone())));
    doc.insert(Some(layer), usize::MAX, node).unwrap();
    let shape = wrap_object(rect.clone(), &mut doc);
    doc.insert(Some(layer), usize::MAX, shape).unwrap();
    let mut art = vec![];
    t.wrap = vec![vectorcraft_doc::WrapShape { path: rect.clone(), member_ends: vec![], wrap: vectorcraft_doc::TextWrap::default() }];
    for _ in 0..100 {
        art.push(Arc::new(Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t.clone())))));
    }
    let mut path = rect;
    path.subpaths.resize(4100, path.subpaths[0].clone());
    // Grouped with type, whose outline fonts change.
    let mut object = wrap_object(path, &mut doc);
    let wrap = object.extras_mut().wrap.take();
    let label = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::ZERO, "Label", style()))));
    let mut object = Node::group(doc.alloc_id(), vec![Arc::new(object), Arc::new(label)]);
    object.extras_mut().wrap = wrap;
    art.push(Arc::new(object));
    let art = Arc::new(Node::group(doc.alloc_id(), art));
    doc.symbols.push(vectorcraft_doc::Symbol { name: "Heavy".into(), art, dynamic: false });
    let mut s = Session::new();
    let bytes = vectorcraft_format::save_file(&doc);
    let result = fileio::open_bytes(&mut s, "symbol.vectorcraft", &bytes, None).unwrap();
    let about_wrap = result["warnings"].as_array().unwrap().iter().filter(|w| w.as_str().unwrap().contains("Text Wrap"));
    assert_eq!(about_wrap.count(), 1);
    let doc = &s.doc().unwrap().doc;
    assert_eq!(type_objects(doc).iter().map(|t| t.wrap.len()).collect::<Vec<_>>(), [1]);
    let heavy = &doc.symbols.iter().find(|x| x.name == "Heavy").unwrap().art;
    let kept = heavy.children().unwrap().iter().filter(|n| matches!(&n.kind, NodeKind::Text(text) if text.wrap == t.wrap));
    assert_eq!(kept.count(), 100);
}
