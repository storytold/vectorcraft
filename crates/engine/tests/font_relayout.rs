//! Type laid out again when the fonts change (#11343): the documents that come back from the undo
//! history, a canceled preview or symbol editing are measured in the fonts available now, and
//! threaded type and text wrap follow, without an undo step and without making a saved document
//! modified. A binary of its own: the count of font changes is the process's, so a font change one
//! of these tests makes reaches every session of the process; the tests take turns
//! ([`serial`]).
// Integration tests: unwrapping and panicking on failure is fine here, unlike in shipped code (AGENTS.md › Robustness).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::{Arc, Mutex, MutexGuard};

use serde_json::{Value, json};
use vectorcraft_doc::{NodeId, NodeKind, TextKind, TextObject};
use vectorcraft_engine::{Session, ViewInfo};
use vectorcraft_text::FontDb;
use vectorcraft_text::test_fonts::{layouts_on_this_thread, named_copy};

/// Held by each test while it runs, so `cargo test`, which runs a binary's tests as threads of one
/// process, runs them one at a time.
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

/// A thread's story flows through its frames by the widths of the face that arrived: as it flows
/// in a document whose font was there from the start.
#[test]
fn threaded_type_flows_again_in_the_fonts_now() {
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

/// Area type wraps around type whose bounds the face changed.
#[test]
fn text_wrap_follows_type_measured_again() {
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

/// Type in a graph design's art is measured too.
#[test]
fn graph_design_type_is_measured_in_the_fonts_now() {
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

/// A document in the back is measured in its own composite fonts, not in those of the front
/// document, which defines one of the same name otherwise.
#[test]
fn a_document_in_the_back_is_measured_in_its_own_composite_fonts() {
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
    use vectorcraft_doc::{RepeatKind, repeater::BackdropSample};

    let _serial = serial();
    const FAMILY: &str = "Relayout Backdrop Sans";
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let rectangle = |s: &mut Session| id_of(&s.execute("shape.rectangle", &json!({"x":0,"y":0,"width":100,"height":70})).unwrap());
    let tile = rectangle(&mut s);
    let title = point_type(&mut s, 35.0, FAMILY);
    s.execute("object.pattern.make", &json!({"ids":[tile,title],"name":"Font Tile","edit":false})).unwrap();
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

/// A command reads type measured in the fonts now, also when another session changed them.
#[test]
fn a_command_reads_type_measured_in_the_fonts_now() {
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

/// The Type tool editing a frame of threaded type hears of the flow the fonts changed: after an
/// Undo, its caret is within the frame's text as it flowed.
#[test]
fn the_type_tool_follows_threaded_type_flowed_again() {
    let _serial = serial();
    const FAMILY: &str = "Relayout Caret Sans";
    let v = ViewInfo::default();
    let mut s = Session::new();
    s.prefs.placeholder_text = false;
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let p = json!({"x": 10, "y": 10, "text": "word ".repeat(80), "font": FAMILY, "size": 12, "area": {"width": 150, "height": 60}});
    let a = id_of(&s.execute("text.create", &p).unwrap());
    let b = id_of(&s.execute("text.thread.add", &json!({"from": a, "rect": [300, 10, 150, 60]})).unwrap());
    s.execute("text.thread.add", &json!({"from": b, "rect": [300, 200, 150, 400]})).unwrap();
    s.execute("select.set", &json!({"ids": [b]})).unwrap();
    s.execute("object.move", &json!({"dx": 1, "dy": 0})).unwrap();
    s.select_tool("type", v).unwrap();
    // The caret at the end of the middle frame's text, as a click there and End put it.
    let end = text(&s, b).plain_text().len();
    s.set_tool_option("textSelection", &json!({"editing": b, "start": end, "end": end}));
    let o = s.tool_options();
    assert_eq!(o["editing"], json!(b), "the Type tool edits the middle frame: {o}");
    let mut other = Session::new();
    other.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    install(&mut other, FAMILY);
    s.execute("edit.undo", &json!({})).unwrap();
    let held = text(&s, b).plain_text().len();
    assert!(held < end, "the wider face leaves less in the frame");
    let o = s.tool_options();
    let caret = o["caret"].as_u64().unwrap_or_else(|| panic!("{o}"));
    assert!(caret as usize <= held, "caret {caret} past the frame's {held} bytes");
}

/// Symbol editing: the symbol being edited takes the wrap shapes its editing layer's area type
/// takes when the type it wraps around is measured again.
#[test]
fn the_symbol_being_edited_follows_its_editing_layer() {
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

/// Refresh Font List as a step of `command.batch` while the Type tool edits a frame of threaded
/// type that flows again: the caret stays within the frame's text.
#[test]
fn the_type_tool_keeps_its_caret_through_a_batch_that_refreshes_the_font_list() {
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
    let _serial = serial();
    const FAMILY: &str = "Relayout Batch Undo Sans";
    let v = ViewInfo::default();
    let mut s = Session::new();
    s.prefs.placeholder_text = false;
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let p = json!({"x": 10, "y": 10, "text": "word ".repeat(80), "font": FAMILY, "size": 12, "area": {"width": 150, "height": 60}});
    let a = id_of(&s.execute("text.create", &p).unwrap());
    let b = id_of(&s.execute("text.thread.add", &json!({"from": a, "rect": [300, 10, 150, 60]})).unwrap());
    s.execute("text.thread.add", &json!({"from": b, "rect": [300, 200, 150, 400]})).unwrap();
    s.execute("select.set", &json!({"ids": [b]})).unwrap();
    s.execute("object.move", &json!({"dx": 1, "dy": 0})).unwrap();
    s.select_tool("type", v).unwrap();
    let end = text(&s, b).plain_text().len();
    s.set_tool_option("textSelection", &json!({"editing": b, "start": end, "end": end}));
    assert_eq!(s.tool_options()["editing"], json!(b));
    let mut other = Session::new();
    other.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    install(&mut other, FAMILY);
    s.execute("command.batch", &json!({"commands": [{"command": "edit.undo", "params": {}}]})).unwrap();
    let held = text(&s, b).plain_text().len();
    assert!(held < end, "the wider face leaves less in the frame");
    let o = s.tool_options();
    let caret = o["caret"].as_u64().unwrap_or_else(|| panic!("{o}"));
    assert!(caret as usize <= held, "caret {caret} past the frame's {held} bytes");
}

/// Select All in threaded type selects the whole story; type flowing again in the fonts now leaves
/// it selected.
#[test]
fn select_all_keeps_the_whole_story_selected_when_type_flows_again() {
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
