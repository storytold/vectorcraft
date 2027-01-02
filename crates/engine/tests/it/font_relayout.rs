//! Type laid out again when the fonts change (#11343): the documents that come back from the undo
//! history, a canceled preview or symbol editing are measured in the fonts available now, and
//! threaded type and text wrap follow, without an undo step and without making a saved document
//! modified. Each test runs in a process of its own: the count of font changes is the process's, so
//! a font change one of these tests makes reaches every session of the process.

use std::sync::{Arc, Mutex, MutexGuard};

use serde_json::{Value, json};
use vectorcraft_doc::{
    Document, FILE_FONT_MIME, FileFont, FileFonts, GraphDesign, ImageBlob, Node, NodeId, NodeKind, OpacityMask, Symbol, TextKind, TextObject,
    WrapShape,
};
use vectorcraft_engine::cmd::plugin::{Ready, WaitingRun};
use vectorcraft_engine::tools::{PointerEvent, PointerKind};
use vectorcraft_engine::{Session, ViewInfo};
use vectorcraft_testkit::in_own_process;
use vectorcraft_text::test_fonts::{layouts_on_this_thread, named_copy};
use vectorcraft_text::{FileFontInfo, FileGlyph, FontDb, build_file_font};

/// Held by each test while it changes the fonts of the process.
fn serial() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    TURN.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Make `family` available without telling any session, as a font installed on the system is.
fn add_face(family: &str) {
    let postscript = format!("{}-Regular", family.replace(' ', ""));
    FontDb::global().add_font(named_copy(true, (family, "Regular", "Version 1.000", &postscript)).expect("the test font builds"));
}

/// Make `family` available, as an installed font would be after Refresh Font List: the bundled
/// Inter under that name, whose glyphs are wider than the fallback font's.
fn install(s: &mut Session, family: &str) {
    add_face(family);
    s.execute("text.rescanFonts", &json!({})).unwrap();
}

fn id_of(v: &Value) -> u64 {
    v["id"].as_u64().unwrap()
}

/// Type object `id` of the active document.
fn text(s: &Session, id: u64) -> TextObject {
    match s.doc().unwrap().doc.node(NodeId(id)).map(|n| &n.kind) {
        Some(NodeKind::Text(t)) => (**t).clone(),
        _ => panic!("no type object {id}"),
    }
}

/// The width of `t`'s bounds as last measured.
fn width(t: &TextObject) -> f64 {
    t.cached_bounds.expect("measured").width()
}

/// Whether `t` was measured in the fonts available now.
fn measured_now(t: &TextObject) -> bool {
    t.cached_bounds == Some(vectorcraft_text::layout(FontDb::global(), t).bounds)
}

fn point_type(s: &mut Session, y: f64, family: &str) -> u64 {
    id_of(&s.execute("text.create", &json!({"x": 10, "y": y, "text": "Wide words", "font": family})).unwrap())
}

/// Undo and Redo bring back type measured in the fonts now; a saved state stays saved, and no undo
/// step is added.
#[test]
fn undo_and_redo_bring_back_type_measured_in_the_fonts_now() {
    if !in_own_process("font_relayout::undo_and_redo_bring_back_type_measured_in_the_fonts_now") {
        return;
    }
    let _serial = serial();
    const FAMILY: &str = "Relayout Undo Sans";
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let id = point_type(&mut s, 40.0, FAMILY);
    let fallback = width(&text(&s, id));
    s.doc_mut().unwrap().mark_saved();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    install(&mut s, FAMILY);
    assert!(measured_now(&text(&s, id)) && width(&text(&s, id)) > fallback, "the face is wider than the fallback");
    let steps = s.doc().unwrap().history.undo.len();
    s.execute("edit.undo", &json!({})).unwrap();
    let st = s.doc().unwrap();
    assert!(measured_now(&text(&s, id)), "Undo brings back type measured in the fallback");
    assert!(!st.is_dirty(), "the saved state is still the saved one");
    assert_eq!((st.history.undo.len(), st.history.redo.len()), (steps - 1, 1), "no step of its own");
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(measured_now(&text(&s, id)));
    assert!(s.doc().unwrap().is_dirty());
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(measured_now(&text(&s, id)) && !s.doc().unwrap().is_dirty());
}

/// Fonts that change while a preview is open: the preview's snapshot is not rewritten, and Cancel
/// brings back the type measured in the fonts now. Keeping an interaction that previewed nothing
/// records no step.
#[test]
fn a_preview_open_while_the_fonts_change_comes_back_measured() {
    if !in_own_process("font_relayout::a_preview_open_while_the_fonts_change_comes_back_measured") {
        return;
    }
    let _serial = serial();
    const FAMILY: &str = "Relayout Drag Sans";
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let id = point_type(&mut s, 40.0, FAMILY);
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.begin_interaction("Move").unwrap();
    s.preview("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    install(&mut s, FAMILY);
    s.cancel_interaction().unwrap();
    assert!(!s.poll_fonts(), "nothing waits once the preview ended");
    assert!(measured_now(&text(&s, id)), "Cancel brings back type measured in the fallback");
}

/// A document with an interaction open waits for it to end: what the interaction goes back to is
/// not rewritten while it is open.
#[test]
fn a_document_waits_while_its_interaction_is_open() {
    if !in_own_process("font_relayout::a_document_waits_while_its_interaction_is_open") {
        return;
    }
    let _serial = serial();
    const FAMILY: &str = "Relayout Wait Sans";
    let mut other = Session::new();
    other.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let id = point_type(&mut other, 40.0, FAMILY);
    other.execute("select.set", &json!({"ids": [id]})).unwrap();
    other.begin_interaction("Move").unwrap();
    other.preview("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    let shown = other.doc().unwrap().doc.clone();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    install(&mut s, FAMILY);
    assert!(other.poll_fonts(), "the document waits for the preview to end");
    assert!(Arc::ptr_eq(&other.doc().unwrap().doc, &shown), "nothing is measured while the preview is open");
    other.cancel_interaction().unwrap();
    assert!(!other.poll_fonts());
    assert!(measured_now(&text(&other, id)));
}

/// Keeping an interaction that previewed nothing records no step, though the fonts changed while
/// it was open.
#[test]
fn an_interaction_that_changed_nothing_records_no_step_after_the_fonts_change() {
    if !in_own_process("font_relayout::an_interaction_that_changed_nothing_records_no_step_after_the_fonts_change") {
        return;
    }
    let _serial = serial();
    const FAMILY: &str = "Relayout Keep Sans";
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let id = point_type(&mut s, 40.0, FAMILY);
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let steps = s.doc().unwrap().history.undo.len();
    s.begin_interaction("Move").unwrap();
    install(&mut s, FAMILY);
    s.commit_interaction().unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), steps, "an interaction that changed nothing records no step");
}

/// Refresh Font List outlives a canceled or failed artwork preview and stays in the journal.
#[test]
fn refreshing_fonts_is_independent_of_preview_edits() {
    if !in_own_process("font_relayout::refreshing_fonts_is_independent_of_preview_edits") {
        return;
    }
    let _serial = serial();
    for (family, ending) in [("Relayout Cancel Refresh Sans", "cancel"), ("Relayout Failed Refresh Sans", "failure")] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
        let id = point_type(&mut s, 40.0, family);
        s.execute("select.set", &json!({"ids": [id]})).unwrap();
        let original = text(&s, id);
        let fallback = width(&original);
        let steps = s.doc().unwrap().history.undo.len();
        s.begin_interaction("Move").unwrap();
        s.preview("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
        assert_ne!(text(&s, id).xf, original.xf, "the preview moves the text");
        install(&mut s, family);
        if ending == "failure" {
            assert!(s.preview("object.move", &json!({"dx": "invalid"})).is_err());
            s.commit_interaction().unwrap();
        } else {
            s.cancel_interaction().unwrap();
        }
        s.poll_fonts();
        let restored = text(&s, id);
        assert_eq!(restored.xf, original.xf, "both endings restore the original position");
        assert!(measured_now(&restored) && width(&restored) > fallback, "the restored art uses the wider refreshed font");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps, "refreshing fonts adds no artwork undo step");
        assert!(s.journal.since(0).iter().any(|(id, _)| id == "text.rescanFonts"), "refreshing fonts survives discarded preview edits");
    }
}

/// New Document from State of a state from before the fonts changed: its type is measured in the
/// fonts now.
#[test]
fn a_new_document_from_an_earlier_state_is_measured_in_the_fonts_now() {
    if !in_own_process("font_relayout::a_new_document_from_an_earlier_state_is_measured_in_the_fonts_now") {
        return;
    }
    let _serial = serial();
    const FAMILY: &str = "Relayout State Sans";
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let id = point_type(&mut s, 40.0, FAMILY);
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    install(&mut s, FAMILY);
    let rows = s.doc().unwrap().history.undo.len();
    s.execute("edit.newDocumentFromState", &json!({"index": rows - 1})).unwrap();
    assert!(measured_now(&text(&s, id)));
}

/// The type of a symbol is measured in the fonts now when symbol editing mode is left, whether the
/// symbol was edited or not; left with no edit, it records no step and the document stays saved.
#[test]
fn leaving_symbol_editing_keeps_the_symbol_measured() {
    if !in_own_process("font_relayout::leaving_symbol_editing_keeps_the_symbol_measured") {
        return;
    }
    let _serial = serial();
    for (edited, family) in [(false, "Relayout SymA Sans"), (true, "Relayout SymB Sans")] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
        let id = point_type(&mut s, 40.0, family);
        s.execute("select.set", &json!({"ids": [id]})).unwrap();
        s.execute("symbol.new", &json!({"name": "Mark"})).unwrap();
        let fallback = s.doc().unwrap().doc.symbol_art_bounds("Mark").unwrap().width();
        s.doc_mut().unwrap().mark_saved();
        let steps = s.doc().unwrap().history.undo.len();
        s.execute("symbol.edit", &json!({"name": "Mark"})).unwrap();
        if edited {
            s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 4, "height": 4})).unwrap();
        }
        install(&mut s, family);
        s.execute("symbol.exitEditing", &json!({})).unwrap();
        let d = &s.doc().unwrap().doc;
        assert!(d.symbol_edit.is_none());
        let mut texts = vec![];
        d.symbols.iter().filter(|x| x.name == "Mark").for_each(|x| {
            x.art.walk(&mut |n| {
                if let NodeKind::Text(t) = &n.kind {
                    texts.push((**t).clone());
                }
            })
        });
        assert_eq!(texts.len(), 1);
        assert!(measured_now(&texts[0]), "edited: {edited}");
        assert!(d.symbol_art_bounds("Mark").unwrap().width() > fallback, "edited: {edited}");
        if !edited {
            // Measuring is not an edit: leaving takes the entering step back, as with no font change.
            let st = s.doc().unwrap();
            assert_eq!(st.history.undo.len(), steps, "no step for leaving");
            assert!(!st.is_dirty(), "still saved");
        }
    }
}

/// Type outside the symbol that the batch measured again after entering symbol editing is no edit, so
/// leaving takes the batch's step back.
#[test]
fn leaving_after_a_batch_that_entered_and_rescanned_fonts_keeps_type_measured() {
    if !in_own_process("font_relayout::leaving_after_a_batch_that_entered_and_rescanned_fonts_keeps_type_measured") {
        return;
    }
    let _serial = serial();
    const FAMILY: &str = "Relayout Symbol Batch Sans";
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let shape = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 4, "height": 4})).unwrap());
    s.execute("select.set", &json!({"ids": [shape]})).unwrap();
    s.execute("symbol.new", &json!({"name": "Mark"})).unwrap();
    let id = point_type(&mut s, 40.0, FAMILY);
    let fallback = width(&text(&s, id));
    let steps = s.doc().unwrap().history.undo.len();

    add_face(FAMILY);
    let commands = json!({"commands": [
        {"command": "symbol.edit", "params": {"name": "Mark"}},
        {"command": "text.rescanFonts", "params": {}},
    ]});
    s.execute("command.batch", &commands).unwrap();
    let measured = text(&s, id);
    assert!(measured_now(&measured) && width(&measured) > fallback);
    s.execute("symbol.exitEditing", &json!({})).unwrap();
    let st = s.doc().unwrap();
    assert!(st.doc.symbol_edit.is_none());
    assert!(measured_now(&text(&s, id)));
    assert_eq!(st.history.undo.len(), steps);
}

/// A thread's story flows through its frames by the widths of the face that arrived: as it flows
/// in a document whose font was there from the start.
#[test]
fn threaded_type_flows_again_in_the_fonts_now() {
    if !in_own_process("font_relayout::threaded_type_flows_again_in_the_fonts_now") {
        return;
    }
    let _serial = serial();
    const FAMILY: &str = "Relayout Flow Sans";
    let story = "word ".repeat(60);
    let make = |s: &mut Session| {
        s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        let a = id_of(
            &s.execute("text.create", &json!({"x": 10, "y": 10, "text": story, "font": FAMILY, "size": 12, "area": {"width": 150, "height": 80}}))
                .unwrap(),
        );
        let b = id_of(&s.execute("text.thread.add", &json!({"from": a, "rect": [300, 10, 150, 400]})).unwrap());
        (a, b)
    };
    let mut s = Session::new();
    let (a, b) = make(&mut s);
    let held = |s: &Session, id| text(s, id).plain_text().chars().count();
    let in_fallback = held(&s, a);
    install(&mut s, FAMILY);
    let mut fresh = Session::new();
    let (fa, fb) = make(&mut fresh);
    assert!(held(&fresh, fa) < in_fallback, "the face is wider: the first frame holds less");
    assert_eq!((held(&s, a), held(&s, b)), (held(&fresh, fa), held(&fresh, fb)), "the story flows as in the face from the start");
    assert!(measured_now(&text(&s, a)) && measured_now(&text(&s, b)));
}

#[test]
fn refreshing_fonts_keeps_the_carried_font_when_threaded_text_flows() {
    if !in_own_process("font_relayout::refreshing_fonts_keeps_the_carried_font_when_threaded_text_flows") {
        return;
    }
    use craft_geom::Shape;

    let _serial = serial();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
    let story = "iiii ".repeat(60);
    let font = FileFont { family: "Relayout Carried Wide".into(), style: "Regular".into(), key: "carried".into() };
    let params = json!({
        "x": 10, "y": 10, "text": story, "font": font.family, "style": font.style, "size": 12, "area": {"width": 150, "height": 60}
    });
    let a = id_of(&s.execute("text.create", &params).unwrap());
    let b = id_of(&s.execute("text.thread.add", &json!({"from": a, "rect": [300, 10, 250, 400]})).unwrap());
    let first_len = text(&s, a).plain_text().len();

    // Bind the wide subset while the story is still split at the fallback font's line breaks.
    let info = FileFontInfo {
        family: font.family.clone(),
        style: font.style.clone(),
        postscript: "RelayoutCarriedWide-Regular".into(),
        ascent: 800.0,
        descent: -200.0,
        fs_type: None,
    };
    let glyphs = [
        FileGlyph { ch: 'i', outline: craft_geom::Rect::new(50.0, 0.0, 150.0, 700.0).to_path(0.1), advance: 1500.0 },
        FileGlyph { ch: ' ', outline: craft_geom::BezPath::new(), advance: 500.0 },
    ];
    let blob = ImageBlob::new(FILE_FONT_MIME, build_file_font(&info, &glyphs).unwrap());
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.images.insert(font.key.clone(), blob.clone());
    for id in [a, b] {
        let NodeKind::Text(t) = &mut doc.node_mut(NodeId(id)).unwrap().kind else { panic!("expected thread frame") };
        t.file_fonts = Some(Box::new(FileFonts::new(vec![font.clone()], &t.plain_text())));
        assert!(FontDb::global().bind_file_fonts(t, |key| (key == font.key).then_some(&blob)));
    }

    s.execute("text.rescanFonts", &json!({})).unwrap();

    let (first, last) = (text(&s, a), text(&s, b));
    let first_text = first.plain_text();
    assert_eq!(format!("{first_text}{}", last.plain_text()), story);
    assert!(!first_text.is_empty() && first_text.len() < first_len, "the wide subset pushes text into the second frame");
    let db = FontDb::global();
    for frame in [first, last] {
        assert!(frame.file_fonts_in_use().contains(&font));
        let laid = vectorcraft_text::layout(db, &frame);
        assert!(!laid.glyphs.is_empty());
        assert!(laid.glyphs.iter().all(|g| db.is_file_font(g.font_id)));
    }
}

/// Area type wraps around type whose bounds the face changed.
#[test]
fn text_wrap_follows_type_measured_again() {
    if !in_own_process("font_relayout::text_wrap_follows_type_measured_again") {
        return;
    }
    let _serial = serial();
    const FAMILY: &str = "Relayout Wrap Sans";
    let make = |s: &mut Session| {
        s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        let area = id_of(
            &s.execute("text.create", &json!({"x": 0, "y": 0, "text": "word ".repeat(200), "size": 12, "area": {"width": 400, "height": 400}}))
                .unwrap(),
        );
        let label = id_of(&s.execute("text.create", &json!({"x": 10, "y": 60, "text": "Wide words wide", "font": FAMILY, "size": 24})).unwrap());
        s.execute("select.set", &json!({"ids": [label]})).unwrap();
        s.execute("object.group", &json!({})).unwrap();
        s.execute("object.textWrap.make", &json!({})).unwrap();
        area
    };
    let mut s = Session::new();
    let area = make(&mut s);
    assert!(!text(&s, area).wrap.is_empty());
    install(&mut s, FAMILY);
    let mut fresh = Session::new();
    let fresh_area = make(&mut fresh);
    assert_eq!(text(&s, area).wrap, text(&fresh, fresh_area).wrap, "the wrap shape is the face's");
    assert!(measured_now(&text(&s, area)));
}

/// The type of the documents of another session in the process is measured when that session
/// polls (the app's frames) or runs a command.
#[test]
fn another_session_measures_its_documents_when_it_polls() {
    if !in_own_process("font_relayout::another_session_measures_its_documents_when_it_polls") {
        return;
    }
    let _serial = serial();
    const FAMILY: &str = "Relayout Other Sans";
    let mut other = Session::new();
    other.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let theirs = point_type(&mut other, 40.0, FAMILY);
    other.doc_mut().unwrap().mark_saved();
    let steps = other.doc().unwrap().history.undo.len();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    install(&mut s, FAMILY);
    assert!(!measured_now(&text(&other, theirs)), "measured in the fallback until it polls");
    assert!(!other.poll_fonts());
    assert!(measured_now(&text(&other, theirs)));
    let st = other.doc().unwrap();
    assert!(!st.is_dirty() && st.history.undo.len() == steps, "not an edit");
    // Measured once: polling again lays nothing out.
    let layouts = layouts_on_this_thread();
    assert!(!other.poll_fonts());
    assert_eq!(layouts_on_this_thread(), layouts, "measured again");
}

/// Area type measured in the fallback and then in the face that arrived ends as it is when the face
/// was there from the start: an Auto Size frame's height, and the sizes Dynamic Text's Block set.
#[test]
fn type_measured_again_ends_as_in_the_face_from_the_start() {
    if !in_own_process("font_relayout::type_measured_again_ends_as_in_the_face_from_the_start") {
        return;
    }
    let _serial = serial();
    const FAMILY: &str = "Relayout Fit Sans";
    let make = |s: &mut Session| {
        s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        let area = |s: &mut Session, y: f64, fit: &str, text: &str| {
            let p = json!({"x": 10, "y": y, "text": text, "font": FAMILY, "size": 13, "area": {"width": 170, "height": 40, "fit": fit}});
            id_of(&s.execute("text.create", &p).unwrap())
        };
        let auto = area(s, 10.0, "autoHeight", &"word ".repeat(40));
        let block = area(s, 300.0, "block", "Wide words\nmore of them here\nthird");
        (auto, block)
    };
    let mut s = Session::new();
    let (auto, block) = make(&mut s);
    let fallback = (text(&s, auto), text(&s, block));
    install(&mut s, FAMILY);
    let mut fresh = Session::new();
    let (fresh_auto, fresh_block) = make(&mut fresh);
    let frame = |t: &TextObject| match &t.kind {
        TextKind::Area { frame } => craft_geom::Shape::bounding_box(&frame.to_bezpath()),
        _ => panic!("area type"),
    };
    let sizes = |t: &TextObject| t.runs.iter().map(|r| r.style.size).collect::<Vec<_>>();
    let (a, fa) = (text(&s, auto), text(&fresh, fresh_auto));
    assert_ne!(frame(&fa).height(), frame(&fallback.0).height(), "the face sets the story in a frame of another height");
    assert_eq!(frame(&a), frame(&fa), "Auto Size");
    assert_eq!(a.cached_bounds, fa.cached_bounds);
    let (b, fb) = (text(&s, block), text(&fresh, fresh_block));
    assert_ne!(sizes(&fb), sizes(&fallback.1), "the face's lines take other sizes");
    assert_eq!(sizes(&b), sizes(&fb), "Block");
    assert_eq!(b.cached_bounds, fb.cached_bounds);
}

/// Type copied before its font arrived pastes measured in the face, as the document's own type is:
/// point type, and area type whose Auto Size frame takes another height.
#[test]
fn type_copied_before_the_fonts_changed_pastes_measured_in_the_fonts_now() {
    if !in_own_process("font_relayout::type_copied_before_the_fonts_changed_pastes_measured_in_the_fonts_now") {
        return;
    }
    let _serial = serial();
    const FAMILY: &str = "Relayout Copy Sans";
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
    let point = point_type(&mut s, 40.0, FAMILY);
    let area = json!({"width": 170, "height": 40, "fit": "autoHeight"});
    let p = json!({"x": 10, "y": 100, "text": "word ".repeat(40), "font": FAMILY, "size": 13, "area": area});
    let auto = id_of(&s.execute("text.create", &p).unwrap());
    let fallback = [point, auto].map(|id| text(&s, id).cached_bounds);
    s.execute("select.set", &json!({"ids": [point, auto]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    install(&mut s, FAMILY);
    let r = s.execute("edit.pasteInPlace", &json!({})).unwrap();
    let pasted: Vec<TextObject> = r["ids"].as_array().unwrap().iter().map(|id| text(&s, id.as_u64().unwrap())).collect();
    assert_eq!(pasted.len(), 2, "{r}");
    for (id, fallback) in [point, auto].into_iter().zip(fallback) {
        let own = text(&s, id);
        assert_ne!(own.cached_bounds, fallback, "the face measures otherwise than the fallback");
        let copy = pasted.iter().find(|t| t.plain_text() == own.plain_text()).expect("a copy of each");
        assert_eq!(copy.cached_bounds, own.cached_bounds, "pasted with the bounds measured in the fallback");
        assert!(measured_now(copy));
    }
}

/// A session that changed no fonts itself, and whose copy outlives every open document, measures the
/// copied type before the next command.
#[test]
fn copied_type_follows_another_sessions_font_change_with_no_document_open() {
    if !in_own_process("font_relayout::copied_type_follows_another_sessions_font_change_with_no_document_open") {
        return;
    }
    let _serial = serial();
    const FAMILY: &str = "Relayout Copy Other Sans";
    let mut other = Session::new();
    other.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let id = point_type(&mut other, 40.0, FAMILY);
    let fallback = width(&text(&other, id));
    other.execute("select.set", &json!({"ids": [id]})).unwrap();
    other.execute("edit.copy", &json!({})).unwrap();
    assert!(other.close_document(0));
    install(&mut Session::new(), FAMILY);
    assert!(!other.poll_fonts(), "nothing waits");
    // Measured once: polling again lays nothing out.
    let layouts = layouts_on_this_thread();
    assert!(!other.poll_fonts());
    assert_eq!(layouts_on_this_thread(), layouts, "measured again");
    other.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let r = other.execute("edit.paste", &json!({})).unwrap();
    let pasted = text(&other, r["ids"][0].as_u64().unwrap());
    assert!(measured_now(&pasted) && width(&pasted) > fallback, "pasted with the bounds measured in the fallback");
}

/// The type in the art of a symbol copied with its instance is measured in the fonts now as well.
#[test]
fn a_copied_symbols_type_pastes_measured_in_the_fonts_now() {
    if !in_own_process("font_relayout::a_copied_symbols_type_pastes_measured_in_the_fonts_now") {
        return;
    }
    let _serial = serial();
    const FAMILY: &str = "Relayout Copy Symbol Sans";
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let id = point_type(&mut s, 40.0, FAMILY);
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("symbol.new", &json!({"name": "Mark"})).unwrap();
    let fallback = s.doc().unwrap().doc.symbol_art_bounds("Mark").unwrap().width();
    s.execute("select.all", &json!({})).unwrap();
    let r = s.execute("edit.copy", &json!({})).unwrap();
    assert_eq!(r["copied"], 1, "the instance: {r}");
    install(&mut s, FAMILY);
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    s.execute("edit.paste", &json!({})).unwrap();
    let pasted = s.doc().unwrap().doc.symbol_art_bounds("Mark").expect("the symbol came with its instance").width();
    assert!(pasted > fallback, "the pasted symbol is {pasted} wide, {fallback} in the fallback");
}

/// Copied type is measured in the composite fonts copied with it, not in those of the front
/// document, which defines one of the same name otherwise.
#[test]
fn copied_type_is_measured_in_the_composite_fonts_copied_with_it() {
    if !in_own_process("font_relayout::copied_type_is_measured_in_the_composite_fonts_copied_with_it") {
        return;
    }
    let _serial = serial();
    const NAME: &str = "Relayout Copy Composite";
    let font = |roman: u32| {
        json!({"name": NAME, "parts": {
            "kanji": {"font": "Source Sans 3"},
            "roman": {"font": "JetBrains Mono", "size": roman},
            "numerals": {"font": "Inter"},
        }})
    };
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font(100)]})).unwrap();
    let id = id_of(&s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Ab12", "size": 20, "font": NAME})).unwrap());
    let own = width(&text(&s, id));
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    // Bounds that only a measuring replaces.
    let NodeKind::Text(t) = &mut s.clipboard.nodes[0].kind else { panic!("type was copied") };
    t.cached_bounds = Some(craft_geom::Rect::new(0.0, 0.0, 1.0, 1.0));
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font(50)]})).unwrap();
    install(&mut s, "Relayout Copy Back Sans");
    let NodeKind::Text(t) = &s.clipboard.nodes[0].kind else { panic!("type was copied") };
    assert!((width(t) - own).abs() < 1e-6, "{} vs {own}", width(t));
}

/// An Auto Size frame copied from an infinite canvas grows past a standard canvas's coordinate limit
/// when it is measured again on the clipboard, as it does in its document.
#[test]
fn a_copied_auto_size_frame_grows_within_its_own_canvass_limit() {
    if !in_own_process("font_relayout::a_copied_auto_size_frame_grows_within_its_own_canvass_limit") {
        return;
    }
    let _serial = serial();
    const FAMILY: &str = "Relayout Copy Far Sans";
    const ROOM: f64 = 50.0;
    let height = |t: &TextObject| match &t.kind {
        TextKind::Area { frame } => frame.bounds().expect("a frame").height(),
        _ => panic!("area type"),
    };
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200, "canvas": "infinite"})).unwrap();
    let area = json!({"width": 170, "height": 40, "fit": "autoHeight"});
    let p = json!({"x": 10, "y": 10, "text": "word ".repeat(40), "font": FAMILY, "size": 13, "area": area});
    let id = id_of(&s.execute("text.create", &p).unwrap());
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    // The frame starts `ROOM` above the standard limit, less than its text needs.
    let y = vectorcraft_doc::MAX_COORD - ROOM;
    let NodeKind::Text(t) = &mut s.clipboard.nodes[0].kind else { panic!("type was copied") };
    let near = craft_geom::Rect::new(0.0, y, 170.0, y + ROOM / 2.0);
    t.kind = TextKind::Area { frame: craft_geom::PathData::from_bezpath(&craft_geom::Shape::to_path(&near, 0.1)) };
    install(&mut s, FAMILY);
    let own = height(&text(&s, id));
    assert!(own > ROOM, "the text needs more than {ROOM} pt: {own}");
    let NodeKind::Text(t) = &s.clipboard.nodes[0].kind else { panic!("type was copied") };
    assert!((height(t) - own).abs() < 0.1, "{} pt high on the clipboard, {own} in the document", height(t));
}

/// Plain text loaded into the clipboard is set in the front document's [Normal Character Style]. When
/// that names a composite font of the document, the text (alone and in a table) is measured in it
/// again when the fonts change, and pastes in it under its own name.
#[test]
fn imported_text_keeps_the_composite_font_of_the_normal_style() {
    if !in_own_process("font_relayout::imported_text_keeps_the_composite_font_of_the_normal_style") {
        return;
    }
    let _serial = serial();
    const NAME: &str = "Relayout Import Composite";
    let parts = json!({
        "kanji": {"font": "Source Sans 3"},
        "roman": {"font": "JetBrains Mono", "size": 200},
        "numerals": {"font": "Inter"},
    });
    for (at, imported) in ["Abcd", "Abcd\tEfgh\nIj\tKl"].into_iter().enumerate() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        s.execute("type.compositeFonts.set", &json!({"fonts": [{"name": NAME, "parts": parts}]})).unwrap();
        let id = id_of(&s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Ab", "size": 20, "font": NAME})).unwrap());
        s.execute("charStyle.redefine", &json!({"name": "[Normal Character Style]", "id": id})).unwrap();
        s.execute("clipboard.importText", &json!({"text": imported})).unwrap();
        let own = s.clipboard.bounds().expect("text was loaded");
        install(&mut s, &format!("Relayout Import Other Sans {at}"));
        let now = s.clipboard.bounds().expect("text was loaded");
        assert!((now.width() - own.width()).abs() < 1e-6, "measured outside its composite font: {now:?} vs {own:?}");
        s.execute("edit.paste", &json!({"center": [200, 200]})).unwrap();
        let st = s.doc().unwrap();
        assert_eq!(st.doc.composite_fonts.len(), 1, "the document's own font is used");
        let mut families = vec![];
        for id in &st.selection.objects {
            st.doc.node(*id).unwrap().walk(&mut |n| {
                if let NodeKind::Text(t) = &n.kind {
                    families.extend(t.runs.iter().map(|r| r.style.font_family.clone()));
                }
            });
        }
        assert!(!families.is_empty() && families.iter().all(|f| f == NAME), "{families:?}");
    }
}

/// Type read for the clipboard from a file or copy that stores no bounds for it is measured, so the
/// clipboard is centered on the type and not on an estimate of it.
#[test]
fn type_read_for_the_clipboard_is_measured() {
    if !in_own_process("font_relayout::type_read_for_the_clipboard_is_measured") {
        return;
    }
    let _serial = serial();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let id = id_of(&s.execute("text.create", &json!({"x": 10, "y": 50, "text": "iiiiiiiiii", "size": 20})).unwrap());
    let own = width(&text(&s, id));
    let ai = s.execute("document.export", &json!({"format": "ai"})).unwrap()["dataBase64"].clone();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    let private = vectorcraft_engine::Clipboard::from_private(&s.clipboard.to_private()).unwrap();
    let measured = |clip: &vectorcraft_engine::Clipboard, from: &str| {
        let mut widths = vec![];
        for n in &clip.nodes {
            n.walk(&mut |n| {
                if let NodeKind::Text(t) = &n.kind {
                    widths.push(t.cached_bounds.map(|b| b.width()));
                }
            });
        }
        let [Some(width)] = widths.as_slice() else { panic!("{from}: type with no bounds: {widths:?}") };
        *width
    };
    assert!((measured(&private, "a copy of another process") - own).abs() < 1e-6);
    s.execute("clipboard.importPdf", &json!({"dataBase64": ai, "editingData": true})).unwrap();
    assert!((measured(&s.clipboard, "importPdf") - own).abs() < 1e-6);
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="400"><text x="10" y="50" font-size="20">iiiiiiiiii</text></svg>"#;
    s.execute("clipboard.importSvg", &json!({ "svg": svg })).unwrap();
    assert!(measured(&s.clipboard, "importSvg") > 0.0);
}

/// Area type copied with a wrap object that holds type wraps around that type as measured in the
/// fonts now, before it is pasted. So does the type of a file loaded into the clipboard, which moves
/// it to the center given.
#[test]
fn copied_text_wrap_follows_type_measured_again() {
    if !in_own_process("font_relayout::copied_text_wrap_follows_type_measured_again") {
        return;
    }
    let _serial = serial();
    const FAMILY: &str = "Relayout Copy Wrap Sans";
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
    let p = json!({"x": 0, "y": 0, "text": "word ".repeat(200), "size": 12, "area": {"width": 400, "height": 400}});
    let area = id_of(&s.execute("text.create", &p).unwrap());
    let label = id_of(&s.execute("text.create", &json!({"x": 10, "y": 60, "text": "Wide words wide", "font": FAMILY, "size": 24})).unwrap());
    s.execute("select.set", &json!({"ids": [label]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    s.execute("object.textWrap.make", &json!({})).unwrap();
    let fallback = text(&s, area).wrap;
    s.execute("select.all", &json!({})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    let ai = s.execute("document.export", &json!({"format": "ai"})).unwrap()["dataBase64"].clone();
    let mut loaded = Session::new();
    loaded.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
    loaded.execute("clipboard.importPdf", &json!({"dataBase64": ai, "editingData": true, "center": [123.456, 78.9]})).unwrap();
    install(&mut s, FAMILY);
    assert!(!loaded.poll_fonts(), "nothing waits");
    let own = text(&s, area);
    assert!(!own.wrap.is_empty() && own.wrap != fallback, "the face changes the wrap shape");
    let area_type = |s: &Session| {
        let copied = s.clipboard.nodes.iter().find_map(|n| match &n.kind {
            NodeKind::Text(t) => Some((**t).clone()),
            _ => None,
        });
        copied.expect("the area type is on the clipboard")
    };
    assert_eq!(area_type(&s).wrap, own.wrap, "wrapped around the type as the fallback measured it");
    let (read, own) = (area_type(&loaded).wrap[0].path.bounds().unwrap(), own.wrap[0].path.bounds().unwrap());
    assert!((read.width() - own.width()).abs() < 1e-6 && (read.x0 - own.x0).abs() < 1e-6, "loaded: {read:?} vs {own:?}");
}

/// Area type copied with a wrap object of the layer above it, which it does not wrap around in its
/// document, does not wrap on the clipboard either: neither measured again nor read back from the
/// private flavour.
#[test]
fn copied_type_does_not_wrap_around_another_layers_object() {
    if !in_own_process("font_relayout::copied_type_does_not_wrap_around_another_layers_object") {
        return;
    }
    let _serial = serial();
    const FAMILY: &str = "Relayout Copy Layers Sans";
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
    let p = json!({"x": 0, "y": 0, "text": "word ".repeat(200), "font": FAMILY, "size": 12, "area": {"width": 400, "height": 400}});
    let area = id_of(&s.execute("text.create", &p).unwrap());
    s.execute("layer.new", &json!({"top": true})).unwrap();
    let square = id_of(&s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 80, "height": 80})).unwrap());
    s.execute("select.set", &json!({"ids": [square]})).unwrap();
    s.execute("object.textWrap.make", &json!({})).unwrap();
    assert!(text(&s, area).wrap.is_empty(), "the object is in another layer");
    s.execute("select.all", &json!({})).unwrap();
    assert_eq!(s.execute("edit.copy", &json!({})).unwrap()["copied"], 2);
    install(&mut s, FAMILY);
    let read = vectorcraft_engine::Clipboard::from_private(&s.clipboard.to_private()).unwrap();
    for (from, clip) in [("measured again", &s.clipboard), ("read back", &read)] {
        let copied = clip.nodes.iter().find_map(|n| match &n.kind {
            NodeKind::Text(t) => Some(t),
            _ => None,
        });
        let copied = copied.expect("the area type was copied");
        assert!(copied.wrap.is_empty(), "{from}: wrapped around the object of the other layer");
        assert!(measured_now(copied), "{from}");
    }
}

/// Type in a graph design's art is measured too.
#[test]
fn graph_design_type_is_measured_in_the_fonts_now() {
    if !in_own_process("font_relayout::graph_design_type_is_measured_in_the_fonts_now") {
        return;
    }
    let _serial = serial();
    const FAMILY: &str = "Relayout Graph Sans";
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let id = point_type(&mut s, 40.0, FAMILY);
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("graph.design", &json!({"new": "Bar"})).unwrap();
    s.execute("edit.clear", &json!({"ids": [id]})).unwrap();
    install(&mut s, FAMILY);
    let mut texts = vec![];
    for g in &s.doc().unwrap().doc.graph_designs {
        g.art.walk(&mut |n| {
            if let NodeKind::Text(t) = &n.kind {
                texts.push((**t).clone());
            }
        });
    }
    assert_eq!(texts.len(), 1);
    assert!(measured_now(&texts[0]));
}

/// Area type in `font` below a group with type in `family` that it wraps around → (the area type,
/// the group).
fn wrapped_stack(s: &mut Session, font: &str, family: &str) -> (u64, u64) {
    let p = json!({"x": 0, "y": 0, "text": "word ".repeat(200), "font": font, "size": 12, "area": {"width": 400, "height": 400}});
    let area = id_of(&s.execute("text.create", &p).unwrap());
    let label = id_of(&s.execute("text.create", &json!({"x": 10, "y": 60, "text": "Wide words wide", "font": family, "size": 24})).unwrap());
    s.execute("select.set", &json!({"ids": [label]})).unwrap();
    let group = id_of(&s.execute("object.group", &json!({})).unwrap());
    s.execute("object.textWrap.make", &json!({})).unwrap();
    (area, group)
}

/// Copies of the objects `ids` of `doc` as the art of a definition: a group.
fn art_of(doc: &mut Document, ids: &[u64]) -> Arc<Node> {
    let mut copies = vec![];
    for id in ids {
        let node = doc.node(NodeId(*id)).unwrap().clone();
        copies.push(Arc::new(doc.reid(&node)));
    }
    Arc::new(Node::group(doc.alloc_id(), copies))
}

/// The shapes that the first area type in `roots` wraps around.
fn first_wrap<'a>(roots: impl IntoIterator<Item = &'a Arc<Node>>) -> Vec<WrapShape> {
    let mut found = None;
    for root in roots {
        root.walk(&mut |n| {
            if let NodeKind::Text(t) = &n.kind
                && matches!(t.kind, TextKind::Area { .. })
            {
                found.get_or_insert_with(|| t.wrap.clone());
            }
        });
    }
    found.expect("the art has area type")
}

/// The bounds of the one shape that the first area type in `roots` wraps around, in its own space.
fn wrap_bounds<'a>(roots: impl IntoIterator<Item = &'a Arc<Node>>) -> craft_geom::Rect {
    let wrap = first_wrap(roots);
    assert_eq!(wrap.len(), 1);
    wrap[0].path.bounds().unwrap()
}

/// Area type wraps around type measured again in the art of symbols, graph designs and patterns and
/// in opacity masks, in that of an object and that of an object in a symbol, as it does on a layer:
/// in an open document, on the clipboard and in a file opened later. The document stays saved, with
/// no undo step.
#[test]
fn stored_text_wrap_follows_type_measured_again() {
    if !in_own_process("font_relayout::stored_text_wrap_follows_type_measured_again") {
        return;
    }
    let _serial = serial();
    const FAMILY: &str = "Relayout Stored Wrap Sans";
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
    let (area, group) = wrapped_stack(&mut s, "Source Sans 3", FAMILY);
    s.execute("object.pattern.make", &json!({"ids": [area, group], "name": "Tile", "edit": false})).unwrap();
    let masked = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 400, "height": 400})).unwrap());
    let instance = s
        .edit("Store the art", |doc, _| {
            let art = art_of(doc, &[area, group]);
            doc.graph_designs.push(GraphDesign { name: "Bar".into(), art: art.clone() });
            doc.node_mut(NodeId(masked)).unwrap().extras_mut().mask = Some(Box::new(OpacityMask::new((*art).clone(), true)));
            let art_with_mask = art_of(doc, &[masked]);
            doc.symbols.push(Symbol { name: "Card".into(), art, dynamic: false });
            doc.symbols.push(Symbol { name: "Masked".into(), art: art_with_mask, dynamic: false });
            let node = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Card".into(), xf: craft_geom::Affine::IDENTITY });
            Ok(doc.insert(doc.default_layer(), usize::MAX, node)?.0)
        })
        .unwrap();
    let on_layer = |s: &Session| text(s, area).wrap[0].path.bounds().unwrap();
    let mask_of = |n: &Node| n.extras().mask.as_ref().expect("the object has a mask").art.clone();
    let stored = |d: &Document| {
        let symbol = |name: &str| d.symbols.iter().find(|x| x.name == name).unwrap().art.clone();
        [
            ("symbol", wrap_bounds([&symbol("Card")])),
            ("mask in a symbol", wrap_bounds([&mask_of(&symbol("Masked").children().unwrap()[0])])),
            ("graph design", wrap_bounds([&d.graph_designs[0].art])),
            ("pattern", wrap_bounds(&d.pattern("Tile").unwrap().art)),
            ("mask", wrap_bounds([&mask_of(d.node(NodeId(masked)).unwrap())])),
        ]
    };
    let close =
        |a: craft_geom::Rect, b: craft_geom::Rect| [(a.x0, b.x0), (a.y0, b.y0), (a.x1, b.x1), (a.y1, b.y1)].iter().all(|(a, b)| (a - b).abs() < 1e-6);
    let fallback = on_layer(&s);
    s.execute("select.set", &json!({"ids": [masked, instance]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.doc_mut().unwrap().mark_saved();
    let steps = s.doc().unwrap().history.undo.len();
    let file = vectorcraft_format::save_file(&s.doc().unwrap().doc);
    let private = s.clipboard.to_private();

    install(&mut s, FAMILY);
    let own = on_layer(&s);
    assert!(own.width() > fallback.width() + 1.0, "the face is wider than the fallback");
    let st = s.doc().unwrap();
    for (what, wrap) in stored(&st.doc) {
        assert!(close(wrap, own), "{what}: {wrap:?} instead of {own:?}");
    }
    assert!(!st.is_dirty(), "measuring is not an edit");
    assert_eq!(st.history.undo.len(), steps);

    let mut opened = Session::new();
    opened.add_document(vectorcraft_format::load(&file).unwrap(), None);
    for (what, wrap) in stored(&opened.doc().unwrap().doc) {
        assert!(close(wrap, own), "opened, {what}: {wrap:?} instead of {own:?}");
    }

    // The copy, and the copy as another process reads it that has the font.
    let read = vectorcraft_engine::Clipboard::from_private(&private).unwrap();
    for (from, clipboard) in [("copied", &s.clipboard), ("read", &read)] {
        let copied = clipboard.symbols.iter().find(|x| x.name == "Card").expect("the instance's symbol is copied");
        let copied_mask = clipboard.nodes.iter().find(|n| n.extras().mask.is_some()).expect("the masked object is copied");
        for (what, wrap) in [("symbol", wrap_bounds([&copied.art])), ("mask", wrap_bounds([&mask_of(copied_mask)]))] {
            assert!(close(wrap, own), "{from}, {what}: {wrap:?} instead of {own:?}");
        }
    }
}

/// Measuring type again leaves a symbol whose type and wrap objects measure the same as it is. Type
/// in a symbol without its wrap object keeps the shape it was stored with, and type that did not wrap
/// around an object of another layer does not wrap around it in the symbol made of both, there or in
/// a file opened later.
#[test]
fn a_symbol_whose_wrap_does_not_change_is_kept() {
    if !in_own_process("font_relayout::a_symbol_whose_wrap_does_not_change_is_kept") {
        return;
    }
    let _serial = serial();
    const FAMILY: &str = "Relayout Kept Wrap Sans";
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
    let (area, group) = wrapped_stack(&mut s, FAMILY, FAMILY);
    s.execute("layer.new", &json!({"top": true})).unwrap();
    let (other, other_group) = wrapped_stack(&mut s, "Source Sans 3", "Source Sans 3");
    s.execute("layer.new", &json!({"top": true})).unwrap();
    let p = json!({"x": 0, "y": 0, "text": "word ".repeat(200), "size": 12, "area": {"width": 400, "height": 400}});
    let plain = id_of(&s.execute("text.create", &p).unwrap());
    s.edit("Store the art", |doc, _| {
        let same = art_of(doc, &[other, other_group]);
        let alone = art_of(doc, &[area]);
        let apart = art_of(doc, &[plain, group]);
        doc.symbols.push(Symbol { name: "Same".into(), art: same, dynamic: false });
        doc.symbols.push(Symbol { name: "Alone".into(), art: alone, dynamic: false });
        doc.symbols.push(Symbol { name: "Apart".into(), art: apart, dynamic: false });
        Ok(())
    })
    .unwrap();
    let art = |s: &Session, name: &str| s.doc().unwrap().doc.symbols.iter().find(|x| x.name == name).unwrap().art.clone();
    let (same, alone) = (art(&s, "Same"), art(&s, "Alone"));
    assert_eq!(first_wrap([&art(&s, "Apart")]).len(), 0);
    let fallback = text(&s, area);
    let file = vectorcraft_format::save_file(&s.doc().unwrap().doc);
    install(&mut s, FAMILY);
    let mut opened = Session::new();
    opened.add_document(vectorcraft_format::load(&file).unwrap(), None);
    for s in [&s, &opened] {
        assert_eq!(first_wrap([&art(s, "Apart")]).len(), 0);
    }
    assert!(Arc::ptr_eq(&art(&s, "Same"), &same), "the symbol was replaced");
    let now = art(&s, "Alone");
    assert!(!Arc::ptr_eq(&now, &alone), "its type is measured again");
    assert_eq!(wrap_bounds([&now]), wrap_bounds([&alone]));
    assert_ne!(text(&s, area).wrap, fallback.wrap, "on its layer the type wraps around the wider type");
}

/// Area type on a layer whose wrap shapes take more work than the limit keeps them when a face comes
/// in. The type it wraps around is measured in the face, and area type on another layer follows it as
/// long as the layer past the limit has nothing to measure.
#[test]
fn layers_past_the_wrap_limit_keep_their_shapes_when_type_is_measured_again() {
    if !in_own_process("font_relayout::layers_past_the_wrap_limit_keep_their_shapes_when_type_is_measured_again") {
        return;
    }
    let _serial = serial();
    // Each family is a face of its own: one that came in stays.
    past_the_wrap_limit("Relayout Wrap Limit Sans", true);
    past_the_wrap_limit("Relayout Wrap Room Sans", false);
}

/// Brings in face `family` with a layer past the wrap limit, whose type to wrap around is in it only
/// when `measured`, and a layer with little to wrap, whose type always is.
fn past_the_wrap_limit(family: &str, measured: bool) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
    let (area, group) = wrapped_stack(&mut s, "Source Sans 3", if measured { family } else { "Source Sans 3" });
    let short = id_of(
        &s.execute("text.create", &json!({"x": 0, "y": 450, "text": "a", "font": "Source Sans 3", "area": {"width": 50, "height": 50}})).unwrap(),
    );
    let many = id_of(&s.execute("shape.rectangle", &json!({"x": 500, "y": 500, "width": 10, "height": 10})).unwrap());
    s.execute("select.set", &json!({"ids": [many]})).unwrap();
    s.execute("object.textWrap.make", &json!({})).unwrap();
    s.execute("layer.new", &json!({"top": true})).unwrap();
    let (other, other_group) = wrapped_stack(&mut s, "Source Sans 3", family);
    // An edit past the limit is refused, so the outlines and the type below them are put in directly.
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let NodeKind::Path { path, .. } = &mut doc.node_mut(NodeId(many)).unwrap().kind else { panic!("no path") };
    path.subpaths = path.subpaths.iter().cycle().take(5000).cloned().collect();
    let layer = doc.parent_of(NodeId(area));
    let short = doc.node(NodeId(short)).unwrap().clone();
    for _ in 0..100 {
        let copy = doc.reid(&short);
        doc.insert(layer, 0, copy).unwrap();
    }
    assert!(vectorcraft_doc::text::wrap_copy_units(doc) > vectorcraft_doc::text::MAX_WRAP_WORK);
    let widths = |s: &Session| [group, other_group].map(|id| s.doc().unwrap().doc.node(NodeId(id)).unwrap().geometric_bounds().unwrap().width());
    let (saved, saved_other, fallback) = (text(&s, area).wrap, text(&s, other).wrap, widths(&s));
    assert!(!saved.is_empty() && !saved_other.is_empty());
    install(&mut s, family);
    let own = widths(&s);
    assert_eq!([own[0] > fallback[0] + 1.0, own[1] > fallback[1] + 1.0], [measured, true], "the face is wider than the fallback");
    assert_eq!(text(&s, area).wrap, saved, "past the limit");
    assert_eq!(text(&s, other).wrap == saved_other, measured, "the other layer");
}

/// A document in the back is measured in its own composite fonts, not in those of the front
/// document, which defines one of the same name otherwise.
#[test]
fn a_document_in_the_back_is_measured_in_its_own_composite_fonts() {
    if !in_own_process("font_relayout::a_document_in_the_back_is_measured_in_its_own_composite_fonts") {
        return;
    }
    let _serial = serial();
    const NAME: &str = "Relayout Composite";
    let font = |roman: u32| {
        json!({"name": NAME, "parts": {
            "kanji": {"font": "Source Sans 3"},
            "roman": {"font": "JetBrains Mono", "size": roman},
            "numerals": {"font": "Inter"},
        }})
    };
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font(100)]})).unwrap();
    let id = id_of(&s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Ab12", "size": 20, "font": NAME})).unwrap());
    let own = width(&text(&s, id));
    // Bounds that only a measuring replaces.
    if let Some(NodeKind::Text(t)) = Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(NodeId(id)).map(|n| &mut n.kind) {
        t.cached_bounds = Some(craft_geom::Rect::new(0.0, 0.0, 1.0, 1.0));
    }
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font(50)]})).unwrap();
    install(&mut s, "Relayout Back Sans");
    // Read in the back: bringing it to the front measures such type again on its own.
    let Some(NodeKind::Text(t)) = s.documents()[0].doc.node(NodeId(id)).map(|n| &n.kind) else { panic!("no type object {id}") };
    assert!((width(t) - own).abs() < 1e-6, "{} vs {own}", width(t));
}

/// A font change that changes no type's measurements leaves every document as it is: the
/// document itself (what undo steps and identity checks hold), and its threads as split.
#[test]
fn an_unrelated_font_change_leaves_documents_as_they_are() {
    if !in_own_process("font_relayout::an_unrelated_font_change_leaves_documents_as_they_are") {
        return;
    }
    let _serial = serial();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
    let p = json!({"x": 10, "y": 10, "text": "word ".repeat(60), "font": "Source Sans 3", "size": 12, "area": {"width": 150, "height": 80}});
    let a = id_of(&s.execute("text.create", &p).unwrap());
    s.execute("text.thread.add", &json!({"from": a, "rect": [300, 10, 150, 400]})).unwrap();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
    let before: Vec<_> = s.documents().iter().map(|d| d.doc.clone()).collect();
    install(&mut s, "Relayout Elsewhere Sans");
    for (d, was) in s.documents().iter().zip(&before) {
        assert!(Arc::ptr_eq(&d.doc, was), "the document was replaced");
    }
}

/// Refresh Font List as a step of `command.batch`: the steps after it read the type as measured
/// in the fonts now.
#[test]
fn a_batch_step_after_refresh_font_list_reads_the_type_measured() {
    if !in_own_process("font_relayout::a_batch_step_after_refresh_font_list_reads_the_type_measured") {
        return;
    }
    let _serial = serial();
    const FAMILY: &str = "Relayout Batch Sans";
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let id = point_type(&mut s, 40.0, FAMILY);
    let fallback = width(&text(&s, id));
    add_face(FAMILY);
    let steps = json!({"commands": [{"command": "text.rescanFonts", "params": {}}, {"command": "document.inspect", "params": {"ids": [id]}}]});
    let r = s.execute("command.batch", &steps).unwrap();
    let read = r["results"][1]["nodes"][0]["bounds"]["width"].as_f64().unwrap_or_else(|| panic!("{r}"));
    assert!(read > fallback + 1.0, "the step read {read}, the fallback's width {fallback}");
}

#[test]
fn refreshing_fonts_resamples_a_repeaters_pattern_backdrop() {
    if !in_own_process("font_relayout::refreshing_fonts_resamples_a_repeaters_pattern_backdrop") {
        return;
    }
    use vectorcraft_doc::{RepeatKind, repeater::BackdropSample};

    let _serial = serial();
    const FAMILY: &str = "Relayout Backdrop Sans";
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let rectangle = |s: &mut Session| id_of(&s.execute("shape.rectangle", &json!({"x":0,"y":0,"width":100,"height":70})).unwrap());
    let tile = rectangle(&mut s);
    let title = point_type(&mut s, 35.0, FAMILY);
    let caption = s
        .edit("Place the tile caption as a symbol", |doc, _| {
            let art = doc.remove(NodeId(title))?;
            let name = String::from("Caption");
            doc.symbols.push(vectorcraft_doc::Symbol { name: name.clone(), art, dynamic: false });
            let node = vectorcraft_doc::Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: name, xf: craft_geom::Affine::IDENTITY });
            Ok(doc.insert(doc.default_layer(), usize::MAX, node)?.0)
        })
        .unwrap();
    s.execute("object.pattern.make", &json!({"ids":[tile,caption],"name":"Font Tile","edit":false})).unwrap();
    let boundary = rectangle(&mut s);
    s.execute("paint.setFill", &json!({"ids":[boundary],"swatch":"Font Tile"})).unwrap();
    s.execute("paint.setStroke", &json!({"ids":[boundary],"none":true})).unwrap();
    let piece = id_of(&s.execute("shape.rectangle", &json!({"x":0,"y":0,"width":12,"height":12})).unwrap());
    let id = NodeId(id_of(
        &s.execute("object.repeater.make", &json!({"ids":[piece,boundary],"boundary":boundary,"colorizer":"backdropContent"})).unwrap(),
    ));
    let sample = |s: &Session| -> Arc<BackdropSample> {
        let node = s.doc().unwrap().doc.node(id).unwrap();
        let NodeKind::Repeat(repeat) = &node.kind else { panic!("the sampled Repeater") };
        let RepeatKind::Repeater(grid) = &repeat.kind else { panic!("the sampled Repeater") };
        grid.backdrop.sample.clone().unwrap()
    };
    let fallback = sample(&s);
    s.doc_mut().unwrap().mark_saved();
    let undo = s.doc().unwrap().history.undo.len();
    install(&mut s, FAMILY);
    assert!(*sample(&s) != *fallback, "painting in the installed font changes the saved backdrop");
    assert!(!s.doc().unwrap().is_dirty());
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);

    // A saved sample may be stale even when the current type metrics are already correct.
    let installed = sample(&s);
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let NodeKind::Repeat(repeat) = &mut doc.node_mut(id).unwrap().kind else { panic!("the sampled Repeater") };
    let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("the sampled Repeater") };
    grid.backdrop.sample = Some(fallback);
    s.doc_mut().unwrap().mark_saved();
    install(&mut s, "Relayout Backdrop Unrelated Sans");
    assert!(*sample(&s) == *installed, "resampling also works when no type measurements change");
    assert!(!s.doc().unwrap().is_dirty());
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
}

#[test]
fn refreshing_fonts_resamples_a_repeater_stored_only_in_brush_art() {
    if !in_own_process("font_relayout::refreshing_fonts_resamples_a_repeater_stored_only_in_brush_art") {
        return;
    }
    use vectorcraft_doc::{RepeatKind, repeater::BackdropSample};

    let _serial = serial();
    const FAMILY: &str = "Relayout Brush Backdrop Sans";
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":300,"height":200})).unwrap();
    let rectangle = |s: &mut Session| id_of(&s.execute("shape.rectangle", &json!({"x":0,"y":0,"width":100,"height":70})).unwrap());
    let tile = rectangle(&mut s);
    let title = point_type(&mut s, 35.0, FAMILY);
    s.execute("object.pattern.make", &json!({"ids":[tile,title],"name":"Font Tile","edit":false})).unwrap();
    let boundary = rectangle(&mut s);
    s.execute("paint.setFill", &json!({"ids":[boundary],"swatch":"Font Tile"})).unwrap();
    s.execute("paint.setStroke", &json!({"ids":[boundary],"none":true})).unwrap();
    let piece = id_of(&s.execute("shape.rectangle", &json!({"x":0,"y":0,"width":12,"height":12})).unwrap());
    let repeater =
        id_of(&s.execute("object.repeater.make", &json!({"ids":[piece,boundary],"boundary":boundary,"colorizer":"backdropContent"})).unwrap());
    s.execute("brush.new", &json!({"type":"scatter","name":"Font Sampler","ids":[repeater]})).unwrap();
    s.execute("edit.clear", &json!({"ids":[repeater]})).unwrap();
    assert!(s.doc().unwrap().doc.node(NodeId(repeater)).is_none());

    let sample = |s: &Session| -> Arc<BackdropSample> {
        let brushes = vectorcraft_brush::library(&s.doc().unwrap().doc);
        let brush = brushes.iter().find(|brush| brush.name == "Font Sampler").unwrap();
        let mut sample = None;
        for art in brush.art() {
            art.walk(&mut |node| {
                if let NodeKind::Repeat(repeat) = &node.kind
                    && let RepeatKind::Repeater(grid) = &repeat.kind
                {
                    sample = grid.backdrop.sample.clone();
                }
            });
        }
        sample.expect("the stored brush Repeater has a backdrop sample")
    };
    let fallback = sample(&s);
    s.doc_mut().unwrap().mark_saved();
    let undo = s.doc().unwrap().history.undo.len();
    install(&mut s, FAMILY);
    assert!(*sample(&s) != *fallback, "the stored brush samples the newly installed type face");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "font arrival adds no undo step");
    assert!(!s.doc().unwrap().is_dirty(), "font arrival leaves the saved document unmodified");
}

#[test]
fn refreshing_fonts_propagates_a_rebuilt_sample_in_a_text_free_pattern() {
    if !in_own_process("font_relayout::refreshing_fonts_propagates_a_rebuilt_sample_in_a_text_free_pattern") {
        return;
    }
    use vectorcraft_doc::{Node, RepeatKind, repeater::RepeaterGrid};

    fn grid(node: &mut Node) -> &mut RepeaterGrid {
        let NodeKind::Repeat(repeat) = &mut node.kind else { panic!("the sampled Repeater") };
        let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("the sampled Repeater") };
        grid
    }

    let _serial = serial();
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    let rectangle = |s: &mut Session, side: u32| id_of(&s.execute("shape.rectangle", &json!({"x":0,"y":0,"width":side,"height":side})).unwrap());
    let repeater = |s: &mut Session, piece, boundary| {
        NodeId(id_of(&s.execute("object.repeater.make", &json!({"ids":[piece,boundary],"boundary":boundary,"colorizer":"backdropContent"})).unwrap()))
    };
    let piece = rectangle(&mut s, 12);
    let boundary = rectangle(&mut s, 30);
    s.execute("paint.setFill", &json!({"ids":[boundary],"color":"#ff0000"})).unwrap();
    let inner = repeater(&mut s, piece, boundary);
    s.execute("object.pattern.make", &json!({"ids":[inner.0],"name":"Repeater Tile","edit":false})).unwrap();

    let piece = rectangle(&mut s, 10);
    let boundary = rectangle(&mut s, 55);
    s.execute("paint.setFill", &json!({"ids":[boundary],"swatch":"Repeater Tile"})).unwrap();
    let outer = repeater(&mut s, piece, boundary);
    let tile = rectangle(&mut s, 22);
    s.execute("paint.setFill", &json!({"ids":[tile],"color":"#ffffff"})).unwrap();
    s.execute("paint.setStroke", &json!({"ids":[tile],"none":true})).unwrap();
    s.execute("object.pattern.make", &json!({"ids":[tile],"name":"Plain Tile","edit":false})).unwrap();
    let piece = rectangle(&mut s, 10);
    let boundary = rectangle(&mut s, 55);
    s.execute("paint.setFill", &json!({"ids":[boundary],"swatch":"Plain Tile"})).unwrap();
    let unaffected = repeater(&mut s, piece, boundary);

    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let stale = grid(doc.node_mut(inner).unwrap()).backdrop.sample.clone().unwrap();
    let expected = grid(doc.node_mut(outer).unwrap()).backdrop.sample.replace(stale.clone()).unwrap();
    assert_ne!(expected, stale, "the two backdrops must have different samples");
    grid(doc.node_mut(unaffected).unwrap()).backdrop.sample = Some(stale.clone());
    let tile = doc.patterns.iter_mut().find(|tile| tile.name == "Repeater Tile").unwrap();
    grid(Arc::make_mut(&mut tile.art[0])).backdrop.sample = None;

    install(&mut s, "Relayout Stored Repeater Sans");
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let tile = doc.patterns.iter_mut().find(|tile| tile.name == "Repeater Tile").unwrap();
    assert!(grid(Arc::make_mut(&mut tile.art[0])).backdrop.sample.is_some());
    assert!(
        grid(doc.node_mut(outer).unwrap()).backdrop.sample.as_ref() == Some(&expected),
        "the outer Repeater must resample after its tile changes"
    );
    assert!(
        grid(doc.node_mut(unaffected).unwrap()).backdrop.sample.as_ref() == Some(&stale),
        "the text-free backdrop that references an unchanged tile should keep its sample"
    );
}

#[test]
fn refreshing_fonts_resamples_a_pattern_painted_by_a_live_effect() {
    if !in_own_process("font_relayout::refreshing_fonts_resamples_a_pattern_painted_by_a_live_effect") {
        return;
    }
    use craft_geom::{Affine, Rect, shapes};
    use vectorcraft_doc::{Effect, RepeatKind, color::Paint};

    let _serial = serial();
    const FAMILY: &str = "Relayout Painted Backdrop Sans";
    const PLUGIN: &str = "test.engine.fonts.painted-backdrop";
    let path = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 70.0));
    let paint = Paint::Pattern { pattern: "Effect Tile".into(), xf: Affine::IDENTITY };
    let output = json!({"objects":[{"path":path,"fills":[paint]}]}).to_string();
    let manifest = format!(r#"{{"id":"{PLUGIN}","name":"Backdrop Paint","version":"1","kind":"effect","api":3,"paintOutput":true,"params":{{}}}}"#);
    let module = wat::parse_str(vectorcraft_plugins::wat::returning(&manifest, &output)).unwrap();
    vectorcraft_plugins::registry::install_bytes(&module).unwrap();

    let mut s = Session::new();
    s.execute("file.new", &json!({"width":300,"height":200})).unwrap();
    let rect = |s: &mut Session, width, height| id_of(&s.execute("shape.rectangle", &json!({"x":0,"y":0,"width":width,"height":height})).unwrap());
    let tile = rect(&mut s, 100, 70);
    let title = point_type(&mut s, 35.0, FAMILY);
    s.execute("object.pattern.make", &json!({"ids":[tile,title],"name":"Effect Tile","edit":false})).unwrap();
    let boundary = rect(&mut s, 100, 70);
    let piece = rect(&mut s, 12, 12);
    s.edit("Add the paint-producing effect", |doc, _| {
        let node = doc.node_mut(NodeId(boundary)).unwrap();
        let fill = node.appearance.fill_mut().unwrap();
        assert!(!matches!(fill.paint, Paint::Pattern { .. }));
        fill.effects.push(Effect { id: format!("plugin.{PLUGIN}"), params: json!({}), visible: true });
        Ok(())
    })
    .unwrap();
    let id = NodeId(id_of(
        &s.execute("object.repeater.make", &json!({"ids":[piece,boundary],"boundary":boundary,"colorizer":"backdropContent"})).unwrap(),
    ));
    let sample = |s: &Session| {
        let NodeKind::Repeat(repeat) = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("sampled Repeater") };
        let RepeatKind::Repeater(grid) = &repeat.kind else { panic!("Repeater grid") };
        grid.backdrop.sample.clone().unwrap()
    };
    let fallback = sample(&s);
    install(&mut s, FAMILY);
    let updated = sample(&s);
    vectorcraft_plugins::registry::remove(PLUGIN);
    assert!(*updated != *fallback, "the effect's pattern must be repainted in the installed font");
}

#[test]
fn refreshing_fonts_resamples_a_repeaters_mapped_3d_text() {
    if !in_own_process("font_relayout::refreshing_fonts_resamples_a_repeaters_mapped_3d_text") {
        return;
    }
    use vectorcraft_doc::{Effect, RepeatKind, Symbol};

    let _serial = serial();
    const FAMILY: &str = "Relayout Mapped Backdrop Sans";
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":300,"height":200})).unwrap();
    let rect = |s: &mut Session, width, height| id_of(&s.execute("shape.rectangle", &json!({"x":0,"y":0,"width":width,"height":height})).unwrap());
    let title = point_type(&mut s, 35.0, FAMILY);
    let boundary = rect(&mut s, 100, 70);
    let piece = rect(&mut s, 12, 12);
    s.edit("Map text onto the Repeater boundary", |doc, _| {
        let name = String::from("3D caption");
        let art = doc.remove(NodeId(title))?;
        doc.symbols.push(Symbol { name: name.clone(), art, dynamic: false });
        let node = doc.node_mut(NodeId(boundary)).unwrap();
        node.appearance.effects.push(Effect {
            id: "threeD.rotate".into(),
            params: json!({"rotationX":0,"rotationY":0,"rotationZ":0,"graphics":[{"symbol":name}]}),
            visible: true,
        });
        Ok(())
    })
    .unwrap();
    let id = NodeId(id_of(
        &s.execute("object.repeater.make", &json!({"ids":[piece,boundary],"boundary":boundary,"colorizer":"backdropContent"})).unwrap(),
    ));
    let sample = |s: &Session| {
        let NodeKind::Repeat(repeat) = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("sampled Repeater") };
        let RepeatKind::Repeater(grid) = &repeat.kind else { panic!("Repeater grid") };
        grid.backdrop.sample.clone().unwrap()
    };
    let fallback = sample(&s);
    install(&mut s, FAMILY);
    assert!(*sample(&s) != *fallback, "mapped 3D text repaints with the installed font");
}

#[test]
fn refreshing_fonts_resamples_a_repeaters_placed_pattern_backdrop() {
    if !in_own_process("font_relayout::refreshing_fonts_resamples_a_repeaters_placed_pattern_backdrop") {
        return;
    }
    use vectorcraft_doc::{RepeatKind, repeater::BackdropSample};

    let _serial = serial();
    const FAMILY: &str = "Relayout Placed Backdrop Sans";
    let dir = vectorcraft_testkit::TempDir::new("placed-backdrop");
    let path = dir.join("placed.vectorcraft");
    let mut source = Session::new();
    source.execute("file.new", &json!({"width":100,"height":70})).unwrap();
    point_type(&mut source, 35.0, FAMILY);
    std::fs::write(&path, vectorcraft_format::save(&source.doc().unwrap().doc, false)).unwrap();

    let mut s = Session::new();
    s.execute("file.new", &json!({"width":300,"height":200})).unwrap();
    let placed = s.execute("file.place", &json!({"path":path,"link":true,"at":[50,35]})).unwrap()["ids"][0].as_u64().unwrap();
    s.edit("Unlock placed tile", |doc, _| {
        doc.node_mut(NodeId(placed)).unwrap().locked = false;
        Ok(())
    })
    .unwrap();
    let boundary = id_of(&s.execute("shape.rectangle", &json!({"x":0,"y":0,"width":100,"height":70})).unwrap());
    s.execute("object.pattern.make", &json!({"ids":[placed],"name":"Placed Tile","edit":false})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert!(matches!(doc.pattern("Placed Tile").unwrap().art[0].kind, NodeKind::PlacedDocument(_)));
    s.execute("paint.setFill", &json!({"ids":[boundary],"swatch":"Placed Tile"})).unwrap();
    s.execute("paint.setStroke", &json!({"ids":[boundary],"none":true})).unwrap();
    let piece = id_of(&s.execute("shape.rectangle", &json!({"x":0,"y":0,"width":12,"height":12})).unwrap());
    let id = NodeId(id_of(
        &s.execute("object.repeater.make", &json!({"ids":[piece,boundary],"boundary":boundary,"colorizer":"backdropContent"})).unwrap(),
    ));
    let sample = |s: &Session| -> Arc<BackdropSample> {
        let NodeKind::Repeat(repeat) = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("sampled Repeater") };
        let RepeatKind::Repeater(grid) = &repeat.kind else { panic!("Repeater grid") };
        grid.backdrop.sample.clone().unwrap()
    };
    let fallback = sample(&s);
    s.doc_mut().unwrap().mark_saved();
    let undo = s.doc().unwrap().history.undo.len();
    install(&mut s, FAMILY);
    assert!(*sample(&s) != *fallback, "font refresh must repaint text from the linked document");
    assert!(!s.doc().unwrap().is_dirty());
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
}

/// A Repeater that fills type lays out its copies in the letters of a font that becomes available, without an undo
/// step.
#[test]
fn a_repeater_in_type_fills_the_letters_of_an_installed_font() {
    if !in_own_process("font_relayout::a_repeater_in_type_fills_the_letters_of_an_installed_font") {
        return;
    }
    const FAMILY: &str = "Relayout Filled Sans";
    let _serial = serial();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":300,"height":200})).unwrap();
    let title = point_type(&mut s, 60.0, FAMILY);
    let dot = id_of(&s.execute("shape.rectangle", &json!({"x":0,"y":0,"width":2,"height":2})).unwrap());
    let repeater = NodeId(id_of(&s.execute("object.repeater.make", &json!({"ids":[title,dot],"boundary":title})).unwrap()));
    let filled = |s: &Session| {
        let NodeKind::Repeat(spec) = &s.doc().unwrap().doc.node(repeater).unwrap().kind else { panic!("Repeater") };
        spec.boundary_area().unwrap().geometric_bounds().unwrap().width()
    };
    let (fallback, undo) = (filled(&s), s.doc().unwrap().history.undo.len());
    install(&mut s, FAMILY);
    assert!(filled(&s) > fallback, "the face is wider than the fallback");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
}

/// A Repeater that fills type lays out its copies in the letters where a change of the hyphenation exceptions puts
/// them, without an undo step.
#[test]
fn a_repeater_in_type_follows_the_hyphenation_exceptions() {
    if !in_own_process("font_relayout::a_repeater_in_type_follows_the_hyphenation_exceptions") {
        return;
    }
    let _serial = serial();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":300,"height":200})).unwrap();
    let break_at = |s: &mut Session, word: &str| {
        s.execute("prefs.set", &json!({"key": "hyphenationExceptions", "value": word})).unwrap();
        s.poll_fonts();
    };
    break_at(&mut s, "hip-popotamus");
    let area = json!({"x": 10, "y": 10, "text": "a hippopotamus", "font": "Inter", "size": 12, "area": {"width": 75, "height": 60}});
    let title = id_of(&s.execute("text.create", &area).unwrap());
    s.execute("text.setFormat", &json!({"ids": [title], "hyphenate": true})).unwrap();
    let dot = id_of(&s.execute("shape.rectangle", &json!({"x":0,"y":0,"width":2,"height":2})).unwrap());
    let repeater = NodeId(id_of(&s.execute("object.repeater.make", &json!({"ids":[title,dot],"boundary":title})).unwrap()));
    let filled = |s: &Session| {
        let NodeKind::Repeat(spec) = &s.doc().unwrap().doc.node(repeater).unwrap().kind else { panic!("Repeater") };
        spec.boundary_area().unwrap().path_data().unwrap().clone()
    };
    let (early, undo) = (filled(&s), s.doc().unwrap().history.undo.len());
    break_at(&mut s, "hippopo-tamus");
    let late = filled(&s);
    break_at(&mut s, "hip-popotamus");
    let again = filled(&s);
    break_at(&mut s, "");
    assert!(late != early, "the copies fill the letters of the other line break");
    assert!(again == early, "and those of the first one again");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
}

#[test]
fn font_driven_sample_refresh_reflows_wrap_before_publishing() {
    if !in_own_process("font_relayout::font_driven_sample_refresh_reflows_wrap_before_publishing") {
        return;
    }
    use vectorcraft_doc::RepeatKind;
    use vectorcraft_doc::repeater::BackdropSample;

    let _serial = serial();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":300,"height":200})).unwrap();
    let tile = id_of(&s.execute("shape.rectangle", &json!({"x":0,"y":0,"width":60,"height":60})).unwrap());
    let title = point_type(&mut s, 35.0, "Relayout Wrap Tile Sans");
    s.execute("paint.setFill", &json!({"ids":[tile],"color":"#ffffff"})).unwrap();
    s.execute("object.pattern.make", &json!({"ids":[tile,title],"name":"Light Tile","edit":false})).unwrap();
    let frame = id_of(&s.execute("text.create", &json!({"x":0,"y":0,"text":"word ".repeat(70),"area":{"width":150,"height":100}})).unwrap());
    let boundary = id_of(&s.execute("shape.rectangle", &json!({"x":0,"y":0,"width":60,"height":60})).unwrap());
    let piece = id_of(&s.execute("shape.rectangle", &json!({"x":0,"y":0,"width":30,"height":30})).unwrap());
    s.execute("paint.setFill", &json!({"ids":[boundary],"swatch":"Light Tile"})).unwrap();
    s.execute("paint.setStroke", &json!({"ids":[piece,boundary],"none":true})).unwrap();
    let repeater = NodeId(id_of(
        &s.execute(
            "object.repeater.make",
            &json!({
                "ids":[piece,boundary],"boundary":boundary,"scaling":"backdropContent","scaleMin":20,"scaleMax":200,
                "fixedTileCount":true,"extentW":60,"extentH":60,"spaceX":0,"spaceY":0,"clipped":false
            }),
        )
        .unwrap(),
    ));
    s.execute("object.textWrap.make", &json!({"ids":[repeater.0],"offset":0})).unwrap();
    let expected = text(&s, frame).wrap;
    assert_eq!(expected.len(), 1);

    // Simulate an older saved sample and its matching wrap. Font metrics are
    // already current, but the next scan must replace both derived records.
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let before = doc.clone();
    let NodeKind::Repeat(spec) = &mut doc.node_mut(repeater).unwrap().kind else { panic!("Repeater") };
    let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("Repeater grid") };
    grid.backdrop.sample = BackdropSample::new(1, 1, craft_geom::Affine::scale(100.0), vec![[0, 0, 0]]).map(Arc::new);
    vectorcraft_doc::text::resolve_wrap(Some(&before), doc);
    assert_ne!(text(&s, frame).wrap, expected);
    let undo = s.doc().unwrap().history.undo.len();
    s.doc_mut().unwrap().mark_saved();
    s.execute("text.rescanFonts", &json!({})).unwrap();
    assert_eq!(text(&s, frame).wrap, expected);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    assert!(!s.doc().unwrap().is_dirty());
}

#[test]
fn font_refresh_resamples_a_compound_boundary_after_its_connector_moves() {
    if !in_own_process("font_relayout::font_refresh_resamples_a_compound_boundary_after_its_connector_moves") {
        return;
    }
    use craft_geom::Affine;
    use vectorcraft_doc::{Node, RepeatKind, Symbol, repeater::BackdropSample};

    let _serial = serial();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":300,"height":200})).unwrap();
    let rect = |s: &mut Session, x, y, w, h| id_of(&s.execute("shape.rectangle", &json!({"x":x,"y":y,"width":w,"height":h})).unwrap());
    let tile = rect(&mut s, 0, 0, 60, 60);
    let title = point_type(&mut s, 35.0, "Relayout Routed Boundary Sans");
    s.execute("paint.setFill", &json!({"ids":[tile],"color":"#000000"})).unwrap();
    s.execute("object.pattern.make", &json!({"ids":[tile,title],"name":"Dark Tile","edit":false})).unwrap();
    let boundary = rect(&mut s, 0, 0, 60, 60);
    let source = rect(&mut s, 0, 0, 30, 30);
    s.execute("paint.setFill", &json!({"ids":[boundary],"swatch":"Dark Tile"})).unwrap();
    s.execute("paint.setStroke", &json!({"ids":[source,boundary],"none":true})).unwrap();
    let inner = NodeId(id_of(
        &s.execute(
            "object.repeater.make",
            &json!({
                "ids":[source,boundary],"boundary":boundary,"scaling":"backdropContent","scaleMin":20,"scaleMax":200,
                "fixedTileCount":true,"extentW":60,"extentH":60,"spaceX":0,"spaceY":0,"clipped":false
            }),
        )
        .unwrap(),
    ));
    let instance = s
        .edit("Place sampled symbol", |doc, _| {
            let art = doc.remove(inner)?;
            let symbol = String::from("Sampled");
            doc.symbols.push(Symbol { name: symbol.clone(), art, dynamic: false });
            let node = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol, xf: Affine::IDENTITY });
            Ok(doc.insert(doc.default_layer(), usize::MAX, node)?.0)
        })
        .unwrap();
    // Route against the saved light sample until a font scan rebuilds it from the dark pattern.
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let NodeKind::Repeat(repeat) = &mut Arc::make_mut(&mut doc.symbols[0].art).kind else { panic!("expected Repeater") };
    let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("expected Repeater grid") };
    grid.backdrop.sample = BackdropSample::new(1, 1, Affine::scale(100.0), vec![[255; 3]]).map(Arc::new);

    let closed = rect(&mut s, 190, 90, 30, 30);
    let wire = id_of(&s.execute("connector.create", &json!({"start":{"object":instance,"port":"right"},"end":[220,120]})).unwrap());
    s.execute("select.set", &json!({"ids":[closed,wire]})).unwrap();
    let boundary = id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap());
    let piece = rect(&mut s, 190, 90, 10, 10);
    let outer = NodeId(id_of(
        &s.execute("object.repeater.make", &json!({"ids":[piece,boundary],"boundary":boundary,"colorizer":"backdropContent"})).unwrap(),
    ));
    let sample = |s: &Session| {
        let NodeKind::Repeat(repeat) = &s.doc().unwrap().doc.node(outer).unwrap().kind else { panic!("expected Repeater") };
        let RepeatKind::Repeater(grid) = &repeat.kind else { panic!("expected Repeater grid") };
        grid.backdrop.sample.clone().unwrap()
    };
    let points = |s: &mut Session| s.execute("connector.get", &json!({"id":wire})).unwrap()["points"].clone();
    let old_route = points(&mut s);
    let old_sample = sample(&s);
    s.execute("text.rescanFonts", &json!({})).unwrap();
    assert_ne!(points(&mut s), old_route, "the connector follows the resampled symbol");
    let refreshed = sample(&s);
    assert!(refreshed != old_sample, "the outer sample must cover the rerouted boundary");

    s.execute("object.repeater.options", &json!({"ids":[outer.0],"colorizer":"none"})).unwrap();
    s.execute("object.repeater.options", &json!({"ids":[outer.0],"colorizer":"backdropContent"})).unwrap();
    assert!(refreshed == sample(&s), "font refresh samples the final boundary geometry");
}

/// A change of the fonts gives a new revision only to a document that it can change or draw otherwise: one
/// with type, with a placed document, whose art can hold type, or with font names still to look up. It
/// is no edit, so the content counts as the same and the revision without type laid out again stays.
#[test]
fn a_font_change_gives_only_a_document_with_type_a_new_revision() {
    if !in_own_process("font_relayout::a_font_change_gives_only_a_document_with_type_a_new_revision") {
        return;
    }
    let _serial = serial();
    const FAMILY: &str = "Relayout Revision Sans";
    let dir = vectorcraft_testkit::TempDir::new("font-revisions");
    let path = dir.join("placed.vectorcraft");
    std::fs::write(&path, vectorcraft_format::save(&Document::new(100.0, 70.0), false)).unwrap();
    let shape = json!({"x": 0, "y": 0, "width": 20, "height": 20});
    // Type comes first: it is made before the font is there, so laying it out again changes it.
    for (holds, moves) in [("type", true), ("a placed document", true), ("font names to look up", true), ("a path", false)] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
        s.execute("shape.rectangle", &shape).unwrap();
        match holds {
            "type" => {
                point_type(&mut s, 40.0, FAMILY);
            }
            "a placed document" => {
                s.execute("file.place", &json!({"path": path, "link": true, "at": [50, 35]})).unwrap();
            }
            "font names to look up" => {
                let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
                doc.unresolved_fonts.insert((FAMILY.into(), "Regular".into()));
            }
            _ => {}
        }
        let st = s.doc().unwrap();
        let (revision, edits, content) = (st.revision, st.revision_but_for_type(), st.content_stamp());

        install(&mut Session::new(), FAMILY);
        s.poll_fonts();
        assert!(!s.type_out_of_date(), "{holds}");
        let st = s.doc().unwrap();
        assert_eq!(st.revision > revision, moves, "{holds}: what can look different is drawn again");
        assert_eq!(st.revision_but_for_type(), edits, "{holds}: laying type out again is no edit");
        assert!(st.has_content(&content), "{holds}");

        s.execute("shape.rectangle", &shape).unwrap();
        let st = s.doc().unwrap();
        assert!(st.revision_but_for_type() > edits && !st.has_content(&content), "{holds}: an edit changes both");
        assert!(!Session::new().active_has_content(Some(&content)) && !s.active_has_content(None), "{holds}: no or another document");
    }
}

/// Clicks the Dimension tool's first point. Type is not laid out again while the tool waits for the second.
fn start_dimension(s: &mut Session) {
    let view = ViewInfo::default();
    s.select_tool("dimension", view).unwrap();
    for kind in [PointerKind::Down, PointerKind::Drag, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 150.0, 150.0), view).unwrap();
    }
    assert!(s.tool_busy(), "the first point waits for the second");
}

/// Work that is given a document laid out in the fonts now waits while an edit under way keeps the type as it is.
#[test]
fn a_layout_that_an_edit_holds_is_not_finished() {
    if !in_own_process("font_relayout::a_layout_that_an_edit_holds_is_not_finished") {
        return;
    }
    let _serial = serial();
    const FAMILY: &str = "Relayout Held Sans";
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    assert!(s.try_finish_fonts().unwrap(), "a document without type has nothing to lay out");
    let id = point_type(&mut s, 40.0, FAMILY);
    assert!(s.try_finish_fonts().unwrap());
    let fallback = width(&text(&s, id));
    start_dimension(&mut s);

    install(&mut Session::new(), FAMILY);
    assert!(!s.try_finish_fonts().unwrap());
    assert_eq!(width(&text(&s, id)), fallback);
    s.select_tool("selection", ViewInfo::default()).unwrap();
    assert!(s.try_finish_fonts().unwrap());
    assert!(width(&text(&s, id)) > fallback && measured_now(&text(&s, id)));
}

/// A script reads type laid out in the fonts now, also when a tool kept it as it was until the run began.
#[test]
fn a_script_reads_type_that_a_tool_kept_from_the_fonts_now() {
    if !in_own_process("font_relayout::a_script_reads_type_that_a_tool_kept_from_the_fonts_now") {
        return;
    }
    let _serial = serial();
    const FAMILY: &str = "Relayout Script Sans";
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let id = point_type(&mut s, 40.0, FAMILY);
    let fallback = width(&text(&s, id));
    start_dimension(&mut s);

    install(&mut Session::new(), FAMILY);
    let source = "var r = app.activeDocument.textFrames[0].geometricBounds; vc.log(String(r[2] - r[0]));";
    let report = s.execute("script.run", &json!({"source": source, "name": "measure.js"})).unwrap();
    let read: f64 = report["log"][0].as_str().and_then(|width| width.parse().ok()).unwrap_or_else(|| panic!("{report}"));
    assert!(read > fallback + 1.0, "read {read}, the fallback's width {fallback}");
}

/// The word selected with the Type tool stays selected for a script, and for the tool after it, when the layout that the
/// tool's press held until the run began moves the word to the next frame.
#[test]
fn a_script_reads_the_selected_word_after_it_flows_to_the_next_frame() {
    if !in_own_process("font_relayout::a_script_reads_the_selected_word_after_it_flows_to_the_next_frame") {
        return;
    }
    let _serial = serial();
    const FAMILY: &str = "Relayout Script Range Sans";
    let mut s = Session::new();
    s.prefs.placeholder_text = false;
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let story: String = (0..80).map(|i| format!("w{i:02}x ")).collect();
    let p = json!({"x": 10, "y": 10, "text": story, "font": FAMILY, "size": 12, "area": {"width": 150, "height": 60}});
    let a = id_of(&s.execute("text.create", &p).unwrap());
    let b = id_of(&s.execute("text.thread.add", &json!({"from": a, "rect": [300, 10, 150, 60]})).unwrap());
    let c = id_of(&s.execute("text.thread.add", &json!({"from": b, "rect": [300, 200, 150, 400]})).unwrap());
    s.execute("select.set", &json!({"ids": [b]})).unwrap();
    let view = ViewInfo::default();
    s.select_tool("type", view).unwrap();
    s.set_tool_option("textSelection", &json!({"editing": b, "anchor": 0, "caret": 0}));
    s.pointer(&PointerEvent::new(PointerKind::Down, 320.0, 20.0), view).unwrap();
    let middle = text(&s, b).plain_text();
    let word = middle.split_whitespace().last().unwrap();
    let start = middle.rfind(word).unwrap();
    s.set_tool_option("textSelection", &json!({"editing": b, "anchor": start, "caret": start + word.len()}));

    install(&mut Session::new(), FAMILY);
    assert!(s.tool_busy() && s.poll_fonts(), "the press holds the layout");
    assert_eq!(text(&s, b).plain_text(), middle);
    let source = "vc.log(app.selection.contents);";
    let report = s.execute("script.run", &json!({"source": source, "name": "read-selection.js"})).unwrap();
    assert_eq!(report["log"], json!([word]));

    assert!(!text(&s, b).plain_text().contains(word));
    let last = text(&s, c).plain_text();
    let start = last.find(word).unwrap();
    let options = s.tool_options();
    assert_eq!(options["editing"], json!(c));
    assert_eq!(options["anchor"], json!(start));
    assert_eq!(options["caret"], json!(start + word.len()));
}

/// Installs the test filter `id`, which is given type and returns its input unchanged.
fn install_type_filter(s: &mut Session, id: &str, scope: &str) {
    use vectorcraft_plugins::wat as tpl;
    let manifest = format!(
        r#"{{"id":"{id}","name":"Test {id}","kind":"filter","api":7,"permissions":["doc.read","doc.write"],"inputs":["type"],"inputScope":"{scope}"}}"#
    );
    let wasm = wat::parse_str(tpl::module(&manifest, tpl::ECHO, "", 1)).unwrap();
    s.allow_plugin_grants_from_requests();
    s.execute("plugin.install", &json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "grant": ["doc.read", "doc.write"]})).unwrap();
}

/// A filter that waits for the fonts is given the frame it was asked for on, whatever the new layout does to
/// the selection: it goes to the next frame with the Type tool's caret, and ends when the characters selected
/// are no longer in one frame.
#[test]
fn a_filter_that_waits_is_given_the_frame_it_was_asked_for_on() {
    if !in_own_process("font_relayout::a_filter_that_waits_is_given_the_frame_it_was_asked_for_on") {
        return;
    }
    let _serial = serial();
    const FILTER: &str = "test.engine.relayout.frame";
    let cases: [(&str, bool); _] = [("Relayout Filter Caret Sans", false), ("Relayout Filter Range Sans", true)];
    for (family, all_characters) in cases {
        let mut s = Session::new();
        s.prefs.placeholder_text = false;
        s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
        install_type_filter(&mut s, FILTER, "selection");
        let p = json!({"x": 10, "y": 10, "text": "word ".repeat(80), "font": family, "size": 12, "area": {"width": 150, "height": 60}});
        let a = id_of(&s.execute("text.create", &p).unwrap());
        let b = id_of(&s.execute("text.thread.add", &json!({"from": a, "rect": [300, 10, 150, 60]})).unwrap());
        let c = id_of(&s.execute("text.thread.add", &json!({"from": b, "rect": [300, 200, 150, 400]})).unwrap());
        s.execute("select.set", &json!({"ids": [b]})).unwrap();
        s.select_tool("type", ViewInfo::default()).unwrap();
        let end = text(&s, b).plain_text().len();
        let start = if all_characters { 0 } else { end };
        s.set_tool_option("textSelection", &json!({"editing": b, "start": start, "end": end}));
        let asked = json!({"id": FILTER});
        let mut waiting = WaitingRun::new(&s, asked).unwrap();

        install(&mut Session::new(), family);
        assert_eq!(waiting.prepare(&mut s).unwrap(), Ready::Now, "{family}");
        let selected = if all_characters { vec![] } else { vec![NodeId(c)] };
        assert_eq!(s.doc().unwrap().selection.objects, selected, "{family}");
        assert!(waiting.current(&s), "{family}: the new layout's selection counts as another one");
        let run = waiting.into_run();
        assert!(run.current(&s));
        assert_eq!(run.inputs(), [NodeId(b)], "{family}");
        assert!(vectorcraft_plugins::registry::remove(FILTER));
    }
}

/// A filter asked for while type is typed is given the typing, which is kept first, as one undo step.
#[test]
fn a_filter_asked_for_while_typing_is_given_the_typing() {
    if !in_own_process("font_relayout::a_filter_asked_for_while_typing_is_given_the_typing") {
        return;
    }
    let _serial = serial();
    const FAMILY: &str = "Relayout Filtered Typing Sans";
    const FILTER: &str = "test.engine.relayout.typing";
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    install_type_filter(&mut s, FILTER, "selection");
    let id = point_type(&mut s, 40.0, FAMILY);
    let steps = s.doc().unwrap().history.undo.len();
    s.begin_interaction("Typing").unwrap();
    s.preview("text.setText", &json!({"id": id, "text": "Wider words"})).unwrap();
    let asked = json!({"id": FILTER, "ids": [id]});
    let mut waiting = WaitingRun::new(&s, asked).unwrap();

    install(&mut Session::new(), FAMILY);
    assert_eq!(waiting.prepare(&mut s).unwrap(), Ready::Now);
    assert!(!s.in_interaction() && measured_now(&text(&s, id)));
    let run = waiting.into_run();
    assert!(run.current(&s));
    let given = String::from_utf8(run.run().unwrap()).unwrap();
    assert!(given.contains("Wider words"), "{given}");
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
    assert!(vectorcraft_plugins::registry::remove(FILTER));
}

/// A filter on a selected graph takes the art drawn in the fonts now. A run asking for art that
/// no longer exists cannot start.
#[test]
fn a_waiting_filter_on_a_graph_takes_its_redrawn_art() {
    if !in_own_process("font_relayout::a_waiting_filter_on_a_graph_takes_its_redrawn_art") {
        return;
    }
    let _serial = serial();
    const FAMILY: &str = "Relayout Filter Graph Sans";
    const FILTER: &str = "test.engine.relayout.graph";
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    install_type_filter(&mut s, FILTER, "selection");
    let tag = point_type(&mut s, 40.0, FAMILY);
    // Type sets the design frame. The fitted text's link to its path makes the redrawn mark use new IDs.
    let path = id_of(&s.execute("shape.rectangle", &json!({"x": 10, "y": 45, "width": 80, "height": 20})).unwrap());
    let caption = id_of(&s.execute("text.create", &json!({"x": 10, "y": 55, "text": "Tag", "font": "Inter"})).unwrap());
    let fitted = id_of(&s.execute("type.fitTextToPath", &json!({"id": caption, "path": path})).unwrap());
    s.execute("select.set", &json!({"ids": [tag, fitted]})).unwrap();

    s.execute("graph.design", &json!({"new": "Tag"})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    let rows: [[u32; 1]; _] = [[3], [5]];
    let graph = json!({"type": "column", "x": 100, "y": 100, "width": 200, "height": 200, "series": ["A"], "rows": rows});
    let id = id_of(&s.execute("graph.create", &graph).unwrap());
    s.execute("graph.column", &json!({"id": id, "design": "Tag", "columnType": "uniform"})).unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let mut selected = WaitingRun::new(&s, json!({"id": FILTER})).unwrap();
    let before = selected.run().inputs().to_vec();
    assert!(!before.is_empty());
    let next = s.doc().unwrap().doc.peek_next_id();
    let future = next..next + 1000;
    let ids = before.iter().map(|id| id.0).chain(future.clone()).collect::<Vec<_>>();
    let mut explicit = WaitingRun::new(&s, json!({"id": FILTER, "ids": ids})).unwrap();

    install(&mut Session::new(), FAMILY);
    assert!(s.try_finish_fonts().unwrap());
    let doc = &s.doc().unwrap().doc;
    assert!(before.iter().any(|id| doc.node(*id).is_none()), "the graph uses new art IDs");
    assert_eq!(selected.prepare(&mut s).unwrap(), Ready::Now);
    let inputs = selected.run().inputs();
    assert_eq!(inputs.len(), before.len());
    assert!(inputs.iter().all(|id| s.doc().unwrap().doc.node(*id).is_some()));
    assert!(inputs.iter().any(|id| future.contains(&id.0)), "the redraw uses some of the requested future IDs");
    assert_eq!(explicit.prepare(&mut s).unwrap(), Ready::Never);
    assert!(vectorcraft_plugins::registry::remove(FILTER));
}

/// A scoped filter cannot start if layout moves its Type tool caret onto another layer.
#[test]
fn a_waiting_filter_stops_when_the_caret_moves_to_another_layer() {
    if !in_own_process("font_relayout::a_waiting_filter_stops_when_the_caret_moves_to_another_layer") {
        return;
    }
    use vectorcraft_engine::cmd::plugin::FilterRun;

    let _serial = serial();
    const FAMILY: &str = "Relayout Filter Layer Sans";
    const FILTER: &str = "test.engine.relayout.layer";
    let mut s = Session::new();
    s.prefs.placeholder_text = false;
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    install_type_filter(&mut s, FILTER, "activeLayer");
    let p = json!({"x": 10, "y": 10, "text": "word ".repeat(80), "font": FAMILY, "size": 12, "area": {"width": 150, "height": 60}});
    let a = id_of(&s.execute("text.create", &p).unwrap());
    let b = id_of(&s.execute("text.thread.add", &json!({"from": a, "rect": [300, 10, 150, 60]})).unwrap());
    s.execute("layer.new", &json!({"name": "Last frame", "top": true})).unwrap();
    point_type(&mut s, 150.0, "Inter");
    let p = json!({"x": 300, "y": 200, "text": "", "area": {"width": 150, "height": 400}});
    let c = id_of(&s.execute("text.create", &p).unwrap());
    let last_layer = s.doc().unwrap().current_layer();
    s.execute("text.thread.add", &json!({"from": b, "to": c})).unwrap();
    s.execute("select.set", &json!({"ids": [b]})).unwrap();
    assert_ne!(s.doc().unwrap().current_layer(), last_layer);
    s.select_tool("type", ViewInfo::default()).unwrap();
    let end = text(&s, b).plain_text().len();
    s.set_tool_option("textSelection", &json!({"editing": b, "start": end, "end": end}));
    let asked = json!({"id": FILTER});
    let mut waiting = WaitingRun::new(&s, asked.clone()).unwrap();
    assert!(waiting.run().has_scoped_input());
    assert!(waiting.current(&s));

    install(&mut Session::new(), FAMILY);
    assert_eq!(waiting.prepare(&mut s).unwrap(), Ready::Never);
    assert_eq!(s.tool_options()["editing"], c);
    assert_eq!(s.doc().unwrap().current_layer(), last_layer);
    let on_new_layer = FilterRun::prepare(&s, &asked).unwrap();
    assert!(on_new_layer.inputs().len() >= waiting.run().inputs().len());
    assert!(vectorcraft_plugins::registry::remove(FILTER));
}

/// A command reads type measured in the fonts now, also when another session changed them.
#[test]
fn a_command_reads_type_measured_in_the_fonts_now() {
    if !in_own_process("font_relayout::a_command_reads_type_measured_in_the_fonts_now") {
        return;
    }
    let _serial = serial();
    const FAMILY: &str = "Relayout Read Sans";
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let id = point_type(&mut s, 40.0, FAMILY);
    let fallback = width(&text(&s, id));
    let mut other = Session::new();
    other.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    install(&mut other, FAMILY);
    let r = s.execute("document.inspect", &json!({"ids": [id]})).unwrap();
    let read = r["nodes"][0]["bounds"]["width"].as_f64().unwrap_or_else(|| panic!("{r}"));
    assert!(read > fallback + 1.0, "read {read}, the fallback's width {fallback}");
}

/// Typing holds back laying the document out again; writing the document out keeps the typing, as
/// one undo step, and lays it out.
#[test]
fn a_document_written_while_typing_is_laid_out_in_the_fonts_now() {
    if !in_own_process("font_relayout::a_document_written_while_typing_is_laid_out_in_the_fonts_now") {
        return;
    }
    let _serial = serial();
    const FAMILY: &str = "Relayout Written Sans";
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let (typed, beside) = (point_type(&mut s, 40.0, FAMILY), point_type(&mut s, 80.0, FAMILY));
    let steps = s.doc().unwrap().history.undo.len();
    s.begin_interaction("Typing").unwrap();
    s.preview("text.setText", &json!({"id": typed, "text": "Wider words"})).unwrap();
    let mut other = Session::new();
    other.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    install(&mut other, FAMILY);
    s.poll_fonts();
    assert!(!measured_now(&text(&s, beside)), "typing holds the document");
    s.finish_fonts().unwrap();
    for id in [typed, beside] {
        assert!(measured_now(&text(&s, id)), "{id}");
    }
    assert_eq!(text(&s, typed).runs[0].text, "Wider words");
    assert!(!s.in_interaction());
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
}

/// A drag stays open, and nothing is recorded, when the document is written out during it.
#[test]
fn a_document_written_during_a_drag_is_laid_out_in_the_fonts_now() {
    if !in_own_process("font_relayout::a_document_written_during_a_drag_is_laid_out_in_the_fonts_now") {
        return;
    }
    let _serial = serial();
    const FAMILY: &str = "Relayout Dragged Sans";
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let id = point_type(&mut s, 40.0, FAMILY);
    let steps = s.doc().unwrap().history.undo.len();
    s.begin_interaction("Move").unwrap();
    s.preview("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    let at = text(&s, id).xf;
    let mut other = Session::new();
    other.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    install(&mut other, FAMILY);
    s.finish_fonts().unwrap();
    assert!(measured_now(&text(&s, id)));
    assert_eq!(text(&s, id).xf, at, "what is dragged stays where it is");
    assert!(s.in_interaction());
    assert_eq!(s.doc().unwrap().history.undo.len(), steps);
}

/// An Auto Size frame of type in `family`: a file keeps the frame's height, which follows the font.
fn auto_size_type(s: &mut Session, family: &str) -> u64 {
    let area = json!({"width": 170, "height": 40, "fit": "autoHeight"});
    let p = json!({"x": 10, "y": 10, "text": "word ".repeat(40), "font": family, "size": 13, "area": area});
    id_of(&s.execute("text.create", &p).unwrap())
}

/// The height of the frame of area type `id` in `doc`.
fn frame_height(doc: &vectorcraft_doc::Document, id: u64) -> f64 {
    match doc.node(NodeId(id)).map(|n| &n.kind) {
        Some(NodeKind::Text(t)) => match &t.kind {
            TextKind::Area { frame } => frame.bounds().expect("a frame").height(),
            _ => panic!("{id} is not area type"),
        },
        _ => panic!("no type object {id}"),
    }
}

/// A save under a dialog's preview writes the drawing from before the preview, which the fonts that
/// arrived meanwhile lay out in the file as well. The preview stays.
#[test]
fn a_save_during_a_dialog_preview_is_laid_out_in_the_fonts_now() {
    if !in_own_process("font_relayout::a_save_during_a_dialog_preview_is_laid_out_in_the_fonts_now") {
        return;
    }
    use vectorcraft_engine::cmd::fileio::{SaveMode, save_job, save_plan};
    let _serial = serial();
    const FAMILY: &str = "Relayout Dialog Sans";
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
    let id = auto_size_type(&mut s, FAMILY);
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.begin_interaction("Move").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = true;
    s.preview("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    let confirmed = s.doc().unwrap().interaction.as_ref().unwrap().doc.clone();
    let mut other = Session::new();
    other.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
    install(&mut other, FAMILY);
    let fresh = auto_size_type(&mut other, FAMILY);
    let in_the_face = frame_height(&other.doc().unwrap().doc, fresh);
    assert_ne!(frame_height(&confirmed, id), in_the_face, "the face sets the story in a frame of another height");

    let dir = vectorcraft_testkit::TempDir::new("relayout-dialog-save");
    let plan = save_plan(&s, SaveMode::SaveAs, &json!({"path": dir.join("type.vectorcraft").to_string_lossy()})).unwrap();
    let mut file = vec![];
    let job = save_job(&mut s, plan).unwrap();
    job.write(|_, bytes| {
        file = bytes.to_vec();
        Ok(())
    })
    .unwrap();
    let written = vectorcraft_format::load(&file).unwrap();
    assert_eq!(frame_height(&written, id), in_the_face, "the file has the frame laid out in the fallback");
    let it = s.doc().unwrap().interaction.as_ref().expect("the preview stays");
    assert_eq!(it.doc, confirmed, "Cancel goes back to the same drawing");
}

/// The bytes `document.serialize` gives hold the document on show laid out in the fonts now while a
/// drag keeps it from being laid out. The drag goes on with the document it had.
#[test]
fn a_document_serialized_during_a_drag_is_laid_out_in_the_fonts_now() {
    if !in_own_process("font_relayout::a_document_serialized_during_a_drag_is_laid_out_in_the_fonts_now") {
        return;
    }
    let _serial = serial();
    const FAMILY: &str = "Relayout Serialized Sans";
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
    let id = auto_size_type(&mut s, FAMILY);
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.begin_interaction("Move").unwrap();
    s.preview("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    let shown = s.doc().unwrap().doc.clone();
    let mut other = Session::new();
    other.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
    install(&mut other, FAMILY);
    let fresh = auto_size_type(&mut other, FAMILY);
    let in_the_face = frame_height(&other.doc().unwrap().doc, fresh);
    assert_ne!(frame_height(&shown, id), in_the_face, "the face sets the story in a frame of another height");

    let r = s.execute("document.serialize", &json!({})).unwrap();
    let bytes = vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap();
    let written = vectorcraft_format::load(&bytes).unwrap();
    assert_eq!(frame_height(&written, id), in_the_face, "the bytes have the frame laid out in the fallback");
    assert!(s.in_interaction());
    assert!(Arc::ptr_eq(&s.doc().unwrap().doc, &shown), "the document on show was replaced");
}

/// An export while the Dimension tool waits for its second point writes the document laid out in the
/// fonts now. The tool goes on with the document it had.
#[test]
fn a_document_exported_between_the_clicks_of_a_tool_is_laid_out_in_the_fonts_now() {
    if !in_own_process("font_relayout::a_document_exported_between_the_clicks_of_a_tool_is_laid_out_in_the_fonts_now") {
        return;
    }
    let _serial = serial();
    const FAMILY: &str = "Relayout Exported Sans";
    let view = ViewInfo::default();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
    let id = auto_size_type(&mut s, FAMILY);
    s.select_tool("dimension", view).unwrap();
    for kind in [PointerKind::Down, PointerKind::Drag, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 400.0, 400.0), view).unwrap();
    }
    let shown = s.doc().unwrap().doc.clone();
    let mut other = Session::new();
    other.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
    install(&mut other, FAMILY);
    let fresh = auto_size_type(&mut other, FAMILY);
    let in_the_face = frame_height(&other.doc().unwrap().doc, fresh);
    assert_ne!(frame_height(&shown, id), in_the_face, "the face sets the story in a frame of another height");

    let r = s.execute("document.export", &json!({"format": "vectorcraft"})).unwrap();
    let bytes = vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap();
    let written = vectorcraft_format::load(&bytes).unwrap();
    assert_eq!(frame_height(&written, id), in_the_face, "the file has the frame laid out in the fallback");
    assert!(s.tool_busy(), "the first point still waits for the second");
    assert!(Arc::ptr_eq(&s.doc().unwrap().doc, &shown), "the open document was replaced");

    // So does an export that stops with a panic.
    let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| s.with_layout_now::<()>(|_| panic!("a writer fails"))));
    assert!(stopped.is_err());
    assert!(Arc::ptr_eq(&s.doc().unwrap().doc, &shown), "the panic left the laid-out copy open");

    // Export for Screens keeps its settings in the document, and nothing else changes in it.
    s.execute("document.exportForScreens", &json!({"formats": [{"format": "vectorcraft"}]})).unwrap();
    let doc = s.doc().unwrap().doc.clone();
    assert_ne!(doc.export_settings, shown.export_settings, "the settings are kept");
    assert_eq!(frame_height(&doc, id), frame_height(&shown, id), "the open document was laid out under the tool");
    assert!(s.tool_busy());
}

/// The Type tool editing a frame of threaded type hears of the flow the fonts changed: after an
/// Undo, its caret is within the frame's text as it flowed.
#[test]
fn the_type_tool_follows_threaded_type_flowed_again() {
    if !in_own_process("font_relayout::the_type_tool_follows_threaded_type_flowed_again") {
        return;
    }
    threaded_type_follows_font_change_during_history("edit.undo", "Relayout Caret Sans", false);
}

#[test]
fn the_type_tool_follows_threaded_type_flowed_again_during_redo() {
    if !in_own_process("font_relayout::the_type_tool_follows_threaded_type_flowed_again_during_redo") {
        return;
    }
    threaded_type_follows_font_change_during_history("edit.redo", "Relayout Redo Caret Sans", false);
}

fn threaded_type_follows_font_change_during_history(command: &str, family: &str, batch: bool) {
    let _serial = serial();
    let v = ViewInfo::default();
    let mut s = Session::new();
    s.prefs.placeholder_text = false;
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let p = json!({"x": 10, "y": 10, "text": "word ".repeat(80), "font": family, "size": 12, "area": {"width": 150, "height": 60}});
    let a = id_of(&s.execute("text.create", &p).unwrap());
    let b = id_of(&s.execute("text.thread.add", &json!({"from": a, "rect": [300, 10, 150, 60]})).unwrap());
    s.execute("text.thread.add", &json!({"from": b, "rect": [300, 200, 150, 400]})).unwrap();
    s.execute("select.set", &json!({"ids": [b]})).unwrap();
    s.execute("object.move", &json!({"dx": 1, "dy": 0})).unwrap();
    if command == "edit.redo" {
        s.execute("edit.undo", &json!({})).unwrap();
    }
    s.select_tool("type", v).unwrap();
    // The caret at the end of the middle frame's text, as a click there and End put it.
    let end = text(&s, b).plain_text().len();
    s.set_tool_option("textSelection", &json!({"editing": b, "start": end, "end": end}));
    let o = s.tool_options();
    assert_eq!(o["editing"], json!(b), "the Type tool edits the middle frame: {o}");
    let mut other = Session::new();
    other.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    install(&mut other, family);
    if batch {
        s.execute("command.batch", &json!({"commands": [{"command": command, "params": {}}]})).unwrap();
    } else {
        s.execute(command, &json!({})).unwrap();
    }
    let held = text(&s, b).plain_text().len();
    assert!(held < end, "the wider face leaves less in the frame");
    let o = s.tool_options();
    assert_eq!(o["editing"], json!(b), "history keeps the middle frame: {o}");
    let caret = o["caret"].as_u64().unwrap_or_else(|| panic!("{o}"));
    assert!(caret as usize <= held, "caret {caret} past the frame's {held} bytes");
}

/// Symbol editing: the symbol being edited takes the wrap shapes its editing layer's area type
/// takes when the type it wraps around is measured again.
#[test]
fn the_symbol_being_edited_follows_its_editing_layer() {
    if !in_own_process("font_relayout::the_symbol_being_edited_follows_its_editing_layer") {
        return;
    }
    let _serial = serial();
    const FAMILY: &str = "Relayout Edit Sans";
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
    let area = id_of(
        &s.execute("text.create", &json!({"x": 0, "y": 0, "text": "word ".repeat(200), "size": 12, "area": {"width": 400, "height": 400}})).unwrap(),
    );
    let label = id_of(&s.execute("text.create", &json!({"x": 10, "y": 60, "text": "Wide words wide", "font": FAMILY, "size": 24})).unwrap());
    s.execute("select.set", &json!({"ids": [label]})).unwrap();
    let group = id_of(&s.execute("object.group", &json!({})).unwrap());
    s.execute("object.textWrap.make", &json!({})).unwrap();
    let fallback = text(&s, area);
    assert_eq!(fallback.wrap.len(), 1);
    let fallback_width = craft_geom::Shape::bounding_box(&fallback.wrap[0].path.to_bezpath()).width();
    s.execute("select.set", &json!({"ids": [area, group]})).unwrap();
    s.execute("symbol.new", &json!({"name": "Card"})).unwrap();
    s.execute("symbol.edit", &json!({"name": "Card"})).unwrap();
    install(&mut s, FAMILY);
    let d = &s.doc().unwrap().doc;
    let layer = d.symbol_edit.as_ref().unwrap().layer;
    let wraps = |n: &vectorcraft_doc::Node| {
        let mut out = vec![];
        n.walk(&mut |n| {
            if let NodeKind::Text(t) = &n.kind
                && matches!(t.kind, TextKind::Area { .. })
            {
                out.push(t.wrap.clone());
            }
        });
        out
    };
    let on_layer = wraps(d.node(layer).unwrap());
    let in_symbol = wraps(&d.symbols.iter().find(|x| x.name == "Card").unwrap().art);
    assert_eq!(on_layer.len(), 1);
    assert_eq!(in_symbol.len(), 1);
    assert_eq!(on_layer[0].len(), 1);
    assert_eq!(in_symbol[0].len(), 1);
    let (on_layer, in_symbol) = (&on_layer[0][0], &in_symbol[0][0]);
    assert!(craft_geom::Shape::bounding_box(&on_layer.path.to_bezpath()).width() > fallback_width, "the wider font changes the wrap");
    assert_eq!(in_symbol.wrap, on_layer.wrap);
    assert_eq!(on_layer.path.subpaths.len(), 1);
    assert_eq!(in_symbol.path.subpaths.len(), 1);
    let (on_layer, in_symbol) = (&on_layer.path.subpaths[0], &in_symbol.path.subpaths[0]);
    assert!(on_layer.closed && in_symbol.closed);
    assert_eq!(on_layer.anchors.len(), 4);
    assert_eq!(in_symbol.anchors.len(), 4);
    // Resolving the wrap independently in the definition and editing layer can round differently.
    for (stored, edited) in in_symbol.anchors.iter().zip(&on_layer.anchors) {
        assert_eq!(stored.kind, edited.kind);
        for (a, b) in [(stored.p, edited.p), (stored.h_in, edited.h_in), (stored.h_out, edited.h_out)] {
            assert!(a.distance(b) < 1e-9, "stored {a:?}, editing layer {b:?}");
        }
    }
}

/// Cancel in pattern editing mode puts back the pattern's art measured in the fonts now.
#[test]
fn canceling_pattern_editing_brings_back_type_measured_in_the_fonts_now() {
    if !in_own_process("font_relayout::canceling_pattern_editing_brings_back_type_measured_in_the_fonts_now") {
        return;
    }
    let _serial = serial();
    const FAMILY: &str = "Relayout Tile Sans";
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let id = point_type(&mut s, 40.0, FAMILY);
    s.execute("object.pattern.make", &json!({"ids": [id], "name": "Tiles", "edit": false})).unwrap();
    s.execute("edit.clear", &json!({"ids": [id]})).unwrap();
    s.execute("object.pattern.edit", &json!({"name": "Tiles"})).unwrap();
    install(&mut s, FAMILY);
    s.execute("object.pattern.cancel", &json!({})).unwrap();
    let mut texts = vec![];
    for p in s.doc().unwrap().doc.patterns.iter().filter(|p| p.name == "Tiles") {
        for art in &p.art {
            art.walk(&mut |n| {
                if let NodeKind::Text(t) = &n.kind {
                    texts.push((**t).clone());
                }
            });
        }
    }
    assert_eq!(texts.len(), 1);
    assert!(measured_now(&texts[0]));
}

/// The Type tool editing a frame of threaded type that flows again when a face arrives (no command
/// of its own): its caret stays within the frame's text.
#[test]
fn the_type_tool_keeps_its_caret_in_type_that_flowed_again() {
    if !in_own_process("font_relayout::the_type_tool_keeps_its_caret_in_type_that_flowed_again") {
        return;
    }
    let _serial = serial();
    const FAMILY: &str = "Relayout Typing Sans";
    let v = ViewInfo::default();
    let mut s = Session::new();
    s.prefs.placeholder_text = false;
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let p = json!({"x": 10, "y": 10, "text": "word ".repeat(80), "font": FAMILY, "size": 12, "area": {"width": 150, "height": 60}});
    let a = id_of(&s.execute("text.create", &p).unwrap());
    let b = id_of(&s.execute("text.thread.add", &json!({"from": a, "rect": [300, 10, 150, 60]})).unwrap());
    s.execute("text.thread.add", &json!({"from": b, "rect": [300, 200, 150, 400]})).unwrap();
    s.select_tool("type", v).unwrap();
    let end = text(&s, b).plain_text().len();
    s.set_tool_option("textSelection", &json!({"editing": b, "start": end, "end": end}));
    assert_eq!(s.tool_options()["editing"], json!(b));
    let mut other = Session::new();
    other.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    install(&mut other, FAMILY);
    assert!(!s.poll_fonts(), "nothing waits");
    let held = text(&s, b).plain_text().len();
    assert!(held < end, "the wider face leaves less in the frame");
    let o = s.tool_options();
    let caret = o["caret"].as_u64().unwrap_or_else(|| panic!("{o}"));
    assert!(caret as usize <= held, "caret {caret} past the frame's {held} bytes");
}

/// Font relayout in a background document leaves the Type selection at the range the field scrub started with.
#[test]
fn background_font_relayout_preserves_a_field_scrubs_text_range() {
    if !in_own_process("font_relayout::background_font_relayout_preserves_a_field_scrubs_text_range") {
        return;
    }
    let _serial = serial();
    const FAMILY: &str = "Relayout Background Scrub Sans";
    let mut s = Session::new();
    s.prefs.real_time_drawing = true;
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    point_type(&mut s, 40.0, FAMILY);
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let story = "The quick brown fox jumps over the lazy dog. ".repeat(10);
    let area = json!({"x": 10, "y": 10, "text": story, "size": 12, "area": {"width": 150, "height": 60}});
    let a = id_of(&s.execute("text.create", &area).unwrap());
    s.execute("text.thread.add", &json!({"from": a, "rect": [200, 10, 150, 400]})).unwrap();
    s.execute("select.set", &json!({"ids": [a]})).unwrap();
    s.select_tool("type", ViewInfo::default()).unwrap();
    let end = text(&s, a).plain_text().len();
    let start = end / 2;
    s.set_tool_option("textSelection", &json!({"editing": a, "anchor": start, "caret": end}));
    s.begin_interaction("Character").unwrap();
    let it = s.doc_mut().unwrap().interaction.as_mut().unwrap();
    it.dialog = true;
    it.keep_on_switch = true;
    it.field_preview = true;
    s.preview("text.setRangeStyle", &json!({"id": a, "start": start, "end": end, "size": 24})).unwrap();
    assert!(text(&s, a).plain_text().len() < end, "the size preview pushes text into the next frame");
    assert_eq!(s.tool_options()["caret"], json!(end));

    let background = s.documents()[0].doc.clone();
    let mut other = Session::new();
    other.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    install(&mut other, FAMILY);
    assert!(s.poll_fonts(), "the active document waits for the scrub to end");
    assert!(!Arc::ptr_eq(&s.documents()[0].doc, &background), "the background document reflows");
    let options = s.tool_options();
    assert_eq!(options["anchor"], json!(start));
    assert_eq!(options["caret"], json!(end));
}

/// Refresh Font List as a step of `command.batch` while the Type tool edits a frame of threaded
/// type that flows again: the caret stays within the frame's text.
#[test]
fn the_type_tool_keeps_its_caret_through_a_batch_that_refreshes_the_font_list() {
    if !in_own_process("font_relayout::the_type_tool_keeps_its_caret_through_a_batch_that_refreshes_the_font_list") {
        return;
    }
    let _serial = serial();
    const FAMILY: &str = "Relayout Batch Caret Sans";
    let v = ViewInfo::default();
    let mut s = Session::new();
    s.prefs.placeholder_text = false;
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let p = json!({"x": 10, "y": 10, "text": "word ".repeat(80), "font": FAMILY, "size": 12, "area": {"width": 150, "height": 60}});
    let a = id_of(&s.execute("text.create", &p).unwrap());
    let b = id_of(&s.execute("text.thread.add", &json!({"from": a, "rect": [300, 10, 150, 60]})).unwrap());
    s.execute("text.thread.add", &json!({"from": b, "rect": [300, 200, 150, 400]})).unwrap();
    s.select_tool("type", v).unwrap();
    let end = text(&s, b).plain_text().len();
    s.set_tool_option("textSelection", &json!({"editing": b, "start": end, "end": end}));
    assert_eq!(s.tool_options()["editing"], json!(b));
    add_face(FAMILY);
    s.execute("command.batch", &json!({"commands": [{"command": "text.rescanFonts", "params": {}}]})).unwrap();
    let held = text(&s, b).plain_text().len();
    assert!(held < end, "the wider face leaves less in the frame");
    let o = s.tool_options();
    let caret = o["caret"].as_u64().unwrap_or_else(|| panic!("{o}"));
    assert!(caret as usize <= held, "caret {caret} past the frame's {held} bytes");
}

/// Symbol editing: area type in the symbol whose Auto Size frame grows around a wrap object that
/// widened; type outside it with an inline graphic of the symbol takes the symbol's new size.
#[test]
fn inline_graphics_follow_the_symbol_being_edited() {
    if !in_own_process("font_relayout::inline_graphics_follow_the_symbol_being_edited") {
        return;
    }
    let _serial = serial();
    const FAMILY: &str = "Relayout Inline Sans";
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
    let area = id_of(
        &s.execute("text.create", &json!({"x": 0, "y": 0, "text": "word ".repeat(60), "size": 12, "area": {"width": 200, "height": 100}})).unwrap(),
    );
    s.execute("text.areaOptions", &json!({"id": area, "fit": "autoHeight"})).unwrap();
    let label = id_of(&s.execute("text.create", &json!({"x": 10, "y": 30, "text": "Wide words wide", "font": FAMILY, "size": 24})).unwrap());
    s.execute("select.set", &json!({"ids": [label]})).unwrap();
    let group = id_of(&s.execute("object.group", &json!({})).unwrap());
    s.execute("object.textWrap.make", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [area, group]})).unwrap();
    s.execute("symbol.new", &json!({"name": "Card"})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    let line = id_of(&s.execute("text.create", &json!({"x": 10, "y": 400, "text": "In", "size": 12})).unwrap());
    s.execute("text.insertInline", &json!({"id": line, "at": 0, "symbol": "Card"})).unwrap();
    s.execute("symbol.edit", &json!({"name": "Card"})).unwrap();
    let before = s.doc().unwrap().doc.symbol_art_bounds("Card").unwrap();
    install(&mut s, FAMILY);
    let d = &s.doc().unwrap().doc;
    assert_ne!(d.symbol_art_bounds("Card").unwrap(), before, "the symbol's art changed size");
    let t = text(&s, line);
    assert!(matches!(d.inline_resolved(&t), std::borrow::Cow::Borrowed(_)), "the inline graphic keeps the symbol's old size");
}

/// A `command.batch` whose Undo brings back threaded type measured before the fonts changed: the
/// Type tool's caret ends within the frame's text as it flowed.
#[test]
fn the_type_tool_follows_type_flowed_again_after_a_batch_undo() {
    if !in_own_process("font_relayout::the_type_tool_follows_type_flowed_again_after_a_batch_undo") {
        return;
    }
    threaded_type_follows_font_change_during_history("edit.undo", "Relayout Batch Undo Sans", true);
}

#[test]
fn the_type_tool_follows_type_flowed_again_after_a_batch_redo() {
    if !in_own_process("font_relayout::the_type_tool_follows_type_flowed_again_after_a_batch_redo") {
        return;
    }
    threaded_type_follows_font_change_during_history("edit.redo", "Relayout Batch Redo Sans", true);
}

/// An ordinary first batch step observes measured type and retains the same story range.
#[test]
fn an_ordinary_batch_read_follows_the_font_reflow_range() {
    if !in_own_process("font_relayout::an_ordinary_batch_read_follows_the_font_reflow_range") {
        return;
    }
    let _serial = serial();
    const FAMILY: &str = "Relayout Batch Range Sans";
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let story: String = (0..80).map(|i| format!("w{i:02}x ")).collect();
    let p = json!({"x": 10, "y": 10, "text": story, "font": FAMILY, "size": 12, "area": {"width": 150, "height": 60}});
    let a = id_of(&s.execute("text.create", &p).unwrap());
    let b = id_of(&s.execute("text.thread.add", &json!({"from": a, "rect": [300, 10, 150, 60]})).unwrap());
    let c = id_of(&s.execute("text.thread.add", &json!({"from": b, "rect": [300, 200, 150, 400]})).unwrap());
    s.execute("select.set", &json!({"ids": [b]})).unwrap();
    s.select_tool("type", ViewInfo::default()).unwrap();
    let middle = text(&s, b).plain_text();
    let selected = middle.split_whitespace().last().unwrap();
    let start = middle.rfind(selected).unwrap();
    s.set_tool_option("textSelection", &json!({"editing": b, "start": start, "end": start + selected.len()}));
    assert_eq!(s.tool_options()["editing"], json!(b));
    let mut other = Session::new();
    other.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    install(&mut other, FAMILY);
    let result = s.execute("command.batch", &json!({"commands": [{"command": "text.getRange", "params": {"id": c}}]})).unwrap();
    let after = text(&s, c).plain_text();
    assert_eq!(result["results"][0]["text"], after);
    let options = s.tool_options();
    assert_eq!(options["editing"], json!(c), "the selected word moved into the last frame");
    let start = options["start"].as_u64().unwrap() as usize;
    let end = options["end"].as_u64().unwrap() as usize;
    assert_eq!(&after[start..end], selected);
    assert_eq!([a, b, c].map(|id| text(&s, id).plain_text()).concat(), story);
}

#[test]
fn a_failed_history_first_batch_restores_the_font_reflow_range() {
    if !in_own_process("font_relayout::a_failed_history_first_batch_restores_the_font_reflow_range") {
        return;
    }
    check_failed_history_first_batch("Relayout Failed History Batch Sans", false);
}

#[test]
fn a_failed_history_first_batch_warns_when_the_font_reflow_range_is_locked() {
    if !in_own_process("font_relayout::a_failed_history_first_batch_warns_when_the_font_reflow_range_is_locked") {
        return;
    }
    check_failed_history_first_batch("Relayout Failed History Locked Sans", true);
}

fn check_failed_history_first_batch(family: &str, locked: bool) {
    let _serial = serial();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let uid = s.doc().unwrap().uid;
    let story: String = (0..80).map(|i| format!("w{i:02}x ")).collect();
    let p = json!({"x": 10, "y": 10, "text": story, "font": family, "size": 12, "area": {"width": 150, "height": 60}});
    let a = id_of(&s.execute("text.create", &p).unwrap());
    let b = id_of(&s.execute("text.thread.add", &json!({"from": a, "rect": [300, 10, 150, 60]})).unwrap());
    let c = id_of(&s.execute("text.thread.add", &json!({"from": b, "rect": [300, 200, 150, 400]})).unwrap());
    if locked {
        s.execute("object.lock", &json!({"ids": [c]})).unwrap();
    }
    s.execute("select.set", &json!({"ids": [b]})).unwrap();
    s.execute("object.move", &json!({"dx": 1, "dy": 0})).unwrap();
    s.select_tool("type", ViewInfo::default()).unwrap();
    let middle = text(&s, b).plain_text();
    let selected = middle.split_whitespace().last().unwrap();
    let start = middle.rfind(selected).unwrap();
    s.set_tool_option("textSelection", &json!({"editing": b, "start": start, "end": start + selected.len()}));
    assert_eq!(s.tool_options()["editing"], json!(b));
    let mut other = Session::new();
    other.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    install(&mut other, family);
    let error = s.execute(
        "command.batch",
        &json!({"commands": [
            {"command": "edit.undo", "params": {}},
            {"command": "select.set", "params": {"ids": [999999]}}
        ]}),
    );
    assert!(error.is_err(), "the later step must fail: {error:?}");
    assert_eq!(s.doc().unwrap().uid, uid);
    assert_eq!([a, b, c].map(|id| text(&s, id).plain_text()).concat(), story);
    let options = s.tool_options();
    if locked {
        assert_eq!(options["editing"], Value::Null);
        assert!(s.doc().unwrap().selection.is_empty());
        let warning = "The selected characters moved to another frame when the type was laid out again. Select them again.";
        assert_eq!(s.poll_fonts_with_warning().1, Some(warning));
    } else {
        assert_eq!(options["editing"], json!(c), "the original selected word moved into the last frame");
        let start = options["start"].as_u64().unwrap() as usize;
        let end = options["end"].as_u64().unwrap() as usize;
        assert_eq!(&text(&s, c).plain_text()[start..end], selected);
        assert_eq!(s.poll_fonts_with_warning().1, None);
    }
}

/// Select All in threaded type selects the whole story; type flowing again in the fonts now leaves
/// it selected.
#[test]
fn select_all_keeps_the_whole_story_selected_when_type_flows_again() {
    if !in_own_process("font_relayout::select_all_keeps_the_whole_story_selected_when_type_flows_again") {
        return;
    }
    let _serial = serial();
    const FAMILY: &str = "Relayout Select All Sans";
    let v = ViewInfo::default();
    let mut s = Session::new();
    s.prefs.placeholder_text = false;
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let p = json!({"x": 10, "y": 10, "text": "word ".repeat(80), "font": FAMILY, "size": 12, "area": {"width": 150, "height": 60}});
    let a = id_of(&s.execute("text.create", &p).unwrap());
    let b = id_of(&s.execute("text.thread.add", &json!({"from": a, "rect": [300, 10, 150, 60]})).unwrap());
    let c = id_of(&s.execute("text.thread.add", &json!({"from": b, "rect": [300, 200, 150, 400]})).unwrap());
    s.select_tool("type", v).unwrap();
    s.set_tool_option("textSelection", &json!({"editing": b, "start": 0, "end": 0}));
    s.set_tool_option("selectAll", &json!({"story": [a, b, c], "editing": b}));
    let all = s.tool_options()["end"].as_u64().unwrap();
    let mut other = Session::new();
    other.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    install(&mut other, FAMILY);
    assert!(!s.poll_fonts(), "nothing waits");
    let o = s.tool_options();
    assert_eq!((o["start"].as_u64(), o["end"].as_u64()), (Some(0), Some(all)), "the whole story stays selected: {o}");
    assert_eq!(o["story"], json!([a, b, c]), "{o}");
}
