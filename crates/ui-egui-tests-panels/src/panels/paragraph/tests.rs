use super::*;
use vectorcraft_doc::NodeId;
use vectorcraft_engine::Session;

include!("../../../../ui-egui/src/tests/support/panels/paragraph/tests.rs");

/// Type › Bullets and Numbering › Convert to Text (`type.convertListToText`) acts on the
/// paragraphs the Type tool's selection touches: their numbers become characters of the text
/// and their list goes, while the other paragraphs stay in the list, and the Type tool's caret
/// stays next to the characters it was next to. The menu item is there and is enabled while
/// type is selected or edited.
#[test]
fn convert_to_text_makes_the_selected_paragraphs_numbers_characters() {
    use vectorcraft_doc::text::{NumberStyle, ParaList};
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let (mut app, id) = editing_text("One\nTwo");
    let text = |app: &VectorcraftApp| {
        let node = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id.as_u64().unwrap())).unwrap();
        let NodeKind::Text(text) = &node.kind else { panic!("text") };
        (text.plain_text(), text.para_at(0).list, text.para_at(1).list)
    };
    app.session.set_tool_option("selectAll", &json!(true));
    app.run("type.applyNumbers", json!({})).unwrap();
    let numbered = Some(ParaList::numbered(NumberStyle::Arabic));
    assert_eq!(text(&app), ("One\nTwo".to_string(), numbered, numbered));
    assert!(crate::menus::enabled(&app, "type.convertListToText"));
    select_range(&mut app, 5, 5);
    app.run("type.convertListToText", json!({})).unwrap();
    assert_eq!(text(&app), ("One\n2.\tTwo".to_string(), numbered, None), "the caret's paragraph");
    let options = app.session.tool_options();
    assert_eq!((options["anchor"].as_u64(), options["caret"].as_u64()), (Some(8), Some(8)), "the caret stays after the T of Two");
    let typemenu = crate::menus::menu_tree().into_iter().find(|(title, _)| *title == "Type").map(|(_, items)| items).unwrap_or_default();
    let found = typemenu.iter().any(|item| {
        matches!(item, crate::menus::Node::Submenu { label, children, .. } if label == "Bullets and Numbering"
            && children.iter().any(|n| matches!(n, crate::menus::Node::Item(i) if i.label == "Convert to Text" && i.command.id == "type.convertListToText")))
    });
    assert!(found, "Type › Bullets and Numbering › Convert to Text");
}

/// With the Selection tool, Convert to Text takes the same story as Apply Numbers: the numbers
/// of every frame of the selected story, its locked and hidden frames included, become characters
/// of the text in one undo step, and other type keeps its list.
#[test]
fn selection_tool_convert_to_text_takes_every_frame_of_the_story() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 900, "height": 300})).unwrap();
    let story = "The quick brown fox jumps over the lazy dog.\n".repeat(12);
    let area = json!({"x": 10, "y": 10, "text": story, "size": 12, "area": {"width": 150, "height": 60}});
    let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    let b = app.run("text.thread.add", json!({"from": a, "rect": [200, 10, 150, 60]})).unwrap()["id"].as_u64().unwrap();
    let c = app.run("text.thread.add", json!({"from": b, "rect": [400, 10, 150, 200]})).unwrap()["id"].as_u64().unwrap();
    let other = app.run("text.create", json!({"x": 10, "y": 250, "text": "Other", "size": 12})).unwrap()["id"].as_u64().unwrap();
    app.run("text.setFormat", json!({"ids": [other], "list": "bullet"})).unwrap();
    app.run("select.set", json!({"ids": [b]})).unwrap();
    app.run("object.lock", json!({})).unwrap();
    app.run("select.set", json!({"ids": [c]})).unwrap();
    app.run("object.hide", json!({})).unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let frame = |app: &VectorcraftApp, id: u64| match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => (t.plain_text(), (0..t.paragraph_count()).map(|i| t.para_at(i).list.is_some()).collect::<Vec<_>>()),
        _ => panic!("not text"),
    };
    let undo_steps = |app: &VectorcraftApp| app.session.active().unwrap().history.undo.len();
    app.run("type.applyNumbers", json!({})).unwrap();
    for id in [a, b, c] {
        let (_, lists) = frame(&app, id);
        assert!(!lists.is_empty() && lists.iter().all(|l| *l), "Apply Numbers numbers frame {id}");
    }
    let before = frame(&app, c);

    let steps = undo_steps(&app);
    app.run("type.convertListToText", json!({})).unwrap();
    assert_eq!(undo_steps(&app), steps + 1, "one undo step");
    for id in [a, b, c] {
        let (plain, lists) = frame(&app, id);
        assert!(lists.iter().all(|l| !*l), "frame {id} leaves the list");
        assert!(plain.contains(".\tThe quick"), "frame {id} holds its numbers as text: {plain:?}");
    }
    assert_eq!(frame(&app, other), ("Other".to_string(), vec![true]), "other type keeps its list");
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(frame(&app, c), before, "undo restores the hidden frame");
}

/// A number field of the Paragraph panel, by name, with the `text.setFormat` key and the attribute of
/// a paragraph it sets.
type ParagraphField = (&'static str, &'static str, fn(&ParaStyle) -> f64);

/// The Paragraph panel's number fields.
const PARAGRAPH_FIELDS: [ParagraphField; 5] = [
    ("Indent left margin", "leftIndent", |p| p.left_indent),
    ("Indent right margin", "rightIndent", |p| p.right_indent),
    ("Indent first line", "firstLineIndent", |p| p.first_line_indent),
    ("Add space before paragraph", "spaceBefore", |p| p.space_before),
    ("Add space after paragraph", "spaceAfter", |p| p.space_after),
];

/// A document with two text objects, `Ab` and `Cd`, whose indents and spaces are all 10 pt.
fn two_spaced_texts() -> (VectorcraftApp, u64, u64) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let a = app.run("text.create", json!({"x": 20, "y": 40, "text": "Ab", "size": 12})).unwrap()["id"].as_u64().unwrap();
    let b = app.run("text.create", json!({"x": 20, "y": 140, "text": "Cd", "size": 12})).unwrap()["id"].as_u64().unwrap();
    let mut p = json!({"ids": [a, b]});
    for (_, key, _) in PARAGRAPH_FIELDS {
        p[key] = json!(10);
    }
    app.run("text.setFormat", p).unwrap();
    (app, a, b)
}

/// One text object `Ab` and `Cd` in two paragraphs, edited by the Type tool with the caret at
/// `caret`.
fn two_paragraphs_at(caret: usize) -> (VectorcraftApp, u64) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let id = app.run("text.create", json!({"x": 20, "y": 40, "text": "Ab\nCd", "size": 12})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": caret, "caret": caret}));
    (app, id)
}

/// The number fields of the Paragraph panel keep a value typed and not yet committed while the text
/// it was typed for stays selected, and drop it when other text with the same value is selected.
#[test]
fn an_unfinished_paragraph_value_does_not_reach_other_selected_text() {
    use crate::tests::panel_harness::Panel;
    for (name, _, read) in PARAGRAPH_FIELDS {
        let (mut app, a, b) = two_spaced_texts();
        app.run("select.set", json!({"ids": [a]})).unwrap();
        let mut p = Panel::new(app, show);
        type_unfinished(&mut p, name);
        finish_typing(&mut p);
        assert_eq!(para_values(&p.app(), a, read), [4.0], "{name}: an unchanged selection keeps 3+");
        p.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(para_values(&p.app(), a, read), [10.0], "{name}: undone");

        type_unfinished(&mut p, name);
        p.app().run("select.set", json!({"ids": [b]})).unwrap();
        finish_typing(&mut p);
        let app = p.app();
        assert_eq!((para_values(&app, a, read), para_values(&app, b, read)), (vec![10.0], vec![1.0]), "{name}: b takes 1, not 3+1");
    }
}

/// While the Type tool edits text, a value typed into the Paragraph panel belongs to the paragraphs
/// the selection touches: a caret in another paragraph of the same text drops it, and another caret
/// in the same paragraph keeps it.
#[test]
fn an_unfinished_paragraph_value_follows_the_paragraph_of_the_caret() {
    use crate::tests::panel_harness::Panel;
    for (to, want) in [(4, [0.0, 1.0]), (1, [4.0, 0.0])] {
        let (app, id) = two_paragraphs_at(0);
        let mut p = Panel::new(app, show);
        type_unfinished(&mut p, "Add space before paragraph");
        p.app().session.set_tool_option("textSelection", &json!({"editing": id, "anchor": to, "caret": to}));
        finish_typing(&mut p);
        assert_eq!(para_values(&p.app(), id, |s| s.space_before), want, "a caret moved to {to}");
    }
}

/// Another document whose text has the same id and indent drops the value.
#[test]
fn an_unfinished_paragraph_value_does_not_reach_another_document() {
    use crate::tests::panel_harness::Panel;
    let (mut app, a, _) = two_spaced_texts();
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let other = app.run("text.create", json!({"x": 20, "y": 40, "text": "Ab", "size": 12})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(other, a, "both documents' texts have the same id");
    app.run("text.setFormat", json!({"ids": [a], "leftIndent": 10})).unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let mut p = Panel::new(app, show);
    type_unfinished(&mut p, "Indent left margin");
    p.app().run("document.activate", json!({"index": 1})).unwrap();
    finish_typing(&mut p);
    let left = |s: &ParaStyle| s.left_indent;
    let second = para_values(&p.app(), a, left);
    p.app().run("document.activate", json!({"index": 0})).unwrap();
    let first = para_values(&p.app(), a, left);
    assert_eq!((first, second), (vec![10.0], vec![1.0]), "the other document takes 1");
}

/// File › Revert drops the value, though the restored text has the same id and indent.
#[test]
fn an_unfinished_paragraph_value_is_dropped_by_file_revert() {
    use crate::tests::panel_harness::Panel;
    let (mut app, a, _) = two_spaced_texts();
    let dir = vectorcraft_testkit::TempDir::new("paragraph-value-revert");
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    app.run("file.saveAs", json!({"path": dir.join("Type.vectorcraft")})).unwrap();
    // An unsaved change for Revert to undo, leaving the text as saved.
    app.run("shape.rectangle", json!({"x": 100, "y": 200, "width": 20, "height": 20})).unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let mut p = Panel::new(app, show);
    type_unfinished(&mut p, "Indent left margin");
    p.app().run("file.revert", json!({"confirmed": true})).unwrap();
    p.app().run("select.set", json!({"ids": [a]})).unwrap();
    finish_typing(&mut p);
    assert_eq!(para_values(&p.app(), a, |s| s.left_indent), [1.0], "Revert drops the unfinished value");
}

/// Undo drops the value, though the text it takes away and the text made and selected after it
/// have the same id and indent.
#[test]
fn an_unfinished_paragraph_value_is_dropped_by_undo() {
    use crate::tests::panel_harness::Panel;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let a = app.run("text.create", json!({"x": 20, "y": 40, "text": "Ab", "size": 12})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let mut p = Panel::new(app, show);
    type_unfinished(&mut p, "Indent left margin");
    p.app().run("edit.undo", json!({})).unwrap();
    let b = p.app().run("text.create", json!({"x": 20, "y": 40, "text": "Cd", "size": 12})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(b, a, "the new text has the undone text's id");
    p.app().run("select.set", json!({"ids": [b]})).unwrap();
    finish_typing(&mut p);
    assert_eq!(para_values(&p.app(), b, |s| s.left_indent), [1.0], "Undo drops the unfinished value");
}

/// Undo and Redo drop the value, though they leave the same text selected with the same indent.
#[test]
fn an_unfinished_paragraph_value_is_dropped_by_undo_and_redo() {
    use crate::tests::panel_harness::Panel;
    let (mut app, a, _) = two_spaced_texts();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.run("text.setFormat", json!({"ids": [a], "spaceAfter": 5})).unwrap();
    let mut p = Panel::new(app, show);
    type_unfinished(&mut p, "Indent left margin");
    p.app().run("edit.undo", json!({})).unwrap();
    p.app().run("edit.redo", json!({})).unwrap();
    p.app().run("select.set", json!({"ids": [a]})).unwrap();
    finish_typing(&mut p);
    let app = p.app();
    assert_eq!(para_values(&app, a, |s| s.space_after), [5.0], "Redo restored the space after");
    assert_eq!(para_values(&app, a, |s| s.left_indent), [1.0], "Undo and Redo drop the unfinished value");
}

/// Canceling a preview that made text frees its id without a history restore, and drops the value,
/// though the text made and selected after it has the same id and indent.
#[test]
fn an_unfinished_paragraph_value_does_not_reach_text_that_takes_a_canceled_previews_id() {
    use crate::tests::panel_harness::Panel;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let params = json!({"x": 20, "y": 40, "text": "Ab", "size": 12});
    app.session.begin_interaction("Type").unwrap();
    let first = app.session.preview("text.create", &params).unwrap()["id"].as_u64().unwrap();
    assert_eq!(app.session.active().unwrap().selection.objects.as_slice(), [NodeId(first)], "the previewed text is selected");
    let mut p = Panel::new(app, show);
    type_unfinished(&mut p, "Indent left margin");
    {
        let mut app = p.app();
        let st = app.session.active().unwrap();
        let (rollbacks, restores) = (st.rollbacks, st.history_restores);
        app.session.cancel_interaction().unwrap();
        let st = app.session.active().unwrap();
        assert!(st.rollbacks > rollbacks, "canceling the preview advances the rollback count");
        assert_eq!(st.history_restores, restores, "canceling the preview leaves the history restore count unchanged");
    }
    let second = p.app().run("text.create", params).unwrap()["id"].as_u64().unwrap();
    assert_eq!(second, first, "the new text takes the canceled preview's id");
    p.app().run("select.set", json!({"ids": [second]})).unwrap();
    finish_typing(&mut p);
    assert_eq!(para_values(&p.app(), second, |s| s.left_indent), [1.0], "the new text takes 1, not 3+1");
}

/// A caret in a paragraph that the typing in progress starts is in another paragraph than the text
/// before it, with Real-time Drawing off too.
#[test]
fn an_unfinished_paragraph_value_does_not_reach_a_paragraph_of_new_typing() {
    use crate::tests::panel_harness::Panel;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.session.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": false})).unwrap();
    let id = app.run("text.create", json!({"x": 20, "y": 40, "text": "Ab", "size": 12})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.select_tool("type");
    app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
    app.session.set_tool_option("select", &json!({"start": 2, "end": 2}));
    let view = vectorcraft_engine::ViewInfo::default();
    app.session.tool_text("\nCd", view).unwrap();
    assert_eq!(app.session.tool_options()["typing"], json!(true));
    let before = |s: &ParaStyle| s.space_before;
    assert_eq!(para_values(&app, id, before), [0.0, 0.0]);
    app.session.set_tool_option("select", &json!({"start": 1, "end": 1}));
    let mut p = Panel::new(app, show);
    type_unfinished(&mut p, "Add space before paragraph");
    p.app().session.set_tool_option("select", &json!({"start": 4, "end": 4}));
    finish_typing(&mut p);
    assert_eq!(para_values(&p.app(), id, before), [0.0, 1.0], "the new paragraph takes 1, not 3+1");
}

/// In a frame of threaded text, moving the caret into a paragraph of the typing in progress drops
/// the value.
#[test]
fn an_unfinished_paragraph_value_does_not_reach_a_paragraph_of_new_typing_in_threaded_text() {
    use crate::tests::panel_harness::Panel;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 300})).unwrap();
    app.session.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": false})).unwrap();
    let area = json!({"x": 10, "y": 10, "text": "Ab", "size": 12, "area": {"width": 150, "height": 100}});
    let id = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    app.run("text.thread.add", json!({"from": id, "rect": [200, 10, 150, 100]})).unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.select_tool("type");
    app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
    app.session.set_tool_option("select", &json!({"start": 2, "end": 2}));
    app.session.tool_text("\nCd", vectorcraft_engine::ViewInfo::default()).unwrap();
    assert_eq!(app.session.tool_options()["typing"], json!(true));
    let before = |s: &ParaStyle| s.space_before;
    assert_eq!(para_values(&app, id, before), [0.0, 0.0]);
    app.session.set_tool_option("select", &json!({"start": 1, "end": 1}));
    let mut p = Panel::new(app, show);
    type_unfinished(&mut p, "Add space before paragraph");
    p.app().session.set_tool_option("select", &json!({"start": 4, "end": 4}));
    finish_typing(&mut p);
    assert_eq!(para_values(&p.app(), id, before), [0.0, 1.0], "the new paragraph takes 1, not 3+1");
}

/// Reflow that brings another paragraph to the same caret in threaded text drops the unfinished
/// value, though both paragraphs have the same space before.
#[test]
fn an_unfinished_paragraph_value_does_not_reach_another_paragraph_after_reflow() {
    use crate::tests::panel_harness::Panel;
    fn story_frame(app: &VectorcraftApp, id: u64) -> vectorcraft_doc::TextObject {
        match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
            NodeKind::Text(t) => (**t).clone(),
            _ => panic!("not text"),
        }
    }
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 300})).unwrap();
    let area = json!({"x": 10, "y": 10, "text": "A\nB\nC", "size": 12, "area": {"width": 150, "height": 20}});
    let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    let b = app.run("text.thread.add", json!({"from": a, "rect": [200, 10, 150, 200]})).unwrap()["id"].as_u64().unwrap();
    app.run("text.setFormat", json!({"ids": [a, b], "spaceBefore": 0})).unwrap();
    assert_eq!(story_frame(&app, a).plain_text(), "A\n");
    assert_eq!(story_frame(&app, b).plain_text(), "B\nC");
    app.run("select.set", json!({"ids": [b]})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": b, "anchor": 0, "caret": 0}));
    let mut p = Panel::new(app, show);
    type_unfinished(&mut p, "Add space before paragraph");
    p.app().run("text.editRange", json!({"id": a, "start": 0, "end": 0, "insert": "The quick brown fox jumps over the lazy dog. "})).unwrap();
    assert!(!story_frame(&p.app(), a).plain_text().contains('\n'), "the first paragraph continues into the second frame");
    assert!(story_frame(&p.app(), b).plain_text().ends_with("A\nB\nC"));
    assert_eq!(super::super::character::text_editing(&p.app()), Some((NodeId(b), 0, 0)), "the caret stays at the start of the second frame");
    finish_typing(&mut p);
    assert_eq!(story_frame(&p.app(), b).para_at(0).space_before, 1.0, "the paragraph now at the caret takes 1, not 3+1");
}

/// Reflow that brings an earlier paragraph with identical text to the same caret drops the
/// unfinished value, though the frame-local paragraph index, text hash and space before stay the same.
#[test]
fn an_unfinished_paragraph_value_does_not_reach_an_identical_paragraph_after_reflow() {
    use crate::tests::panel_harness::Panel;
    fn story_frame(app: &VectorcraftApp, id: u64) -> vectorcraft_doc::TextObject {
        match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
            NodeKind::Text(t) => (**t).clone(),
            _ => panic!("not text"),
        }
    }
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 300})).unwrap();
    let area = json!({"x": 10, "y": 10, "text": "X\nX\nX\nZ", "size": 12, "area": {"width": 150, "height": 35}});
    let first = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    let second = app.run("text.thread.add", json!({"from": first, "rect": [200, 10, 150, 200]})).unwrap()["id"].as_u64().unwrap();
    app.run("text.setFormat", json!({"ids": [first, second], "spaceBefore": 0})).unwrap();
    assert_eq!(story_frame(&app, first).plain_text(), "X\nX\n");
    assert_eq!(story_frame(&app, second).plain_text(), "X\nZ");
    app.run("select.set", json!({"ids": [second]})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": second, "anchor": 0, "caret": 0}));
    let mut p = Panel::new(app, show);
    type_unfinished(&mut p, "Add space before paragraph");
    p.app().run("text.setFormat", json!({"id": first, "start": 0, "end": 0, "spaceAfter": 30})).unwrap();
    assert_eq!(story_frame(&p.app(), first).plain_text(), "X\n");
    assert_eq!(story_frame(&p.app(), second).plain_text(), "X\nX\nZ");
    assert_eq!(super::super::character::text_editing(&p.app()), Some((NodeId(second), 0, 0)), "the caret stays at the start of the second frame");
    finish_typing(&mut p);
    assert_eq!(story_frame(&p.app(), second).para_at(0).space_before, 1.0, "the paragraph now at the caret takes 1, not 3+1");
}

/// Deleting text that brings another paragraph to the same caret drops the unfinished value,
/// though both paragraphs have the same index and space before.
#[test]
fn an_unfinished_paragraph_value_does_not_reach_another_paragraph_after_deleting_text() {
    use crate::tests::panel_harness::Panel;
    fn frame(app: &VectorcraftApp, id: u64) -> vectorcraft_doc::TextObject {
        match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
            NodeKind::Text(t) => (**t).clone(),
            _ => panic!("not text"),
        }
    }
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let area = json!({"x": 10, "y": 10, "text": "A\nB\nC", "size": 12, "area": {"width": 150, "height": 100}});
    let id = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    app.run("text.setFormat", json!({"ids": [id], "spaceBefore": 0})).unwrap();
    assert_eq!(para_values(&app, id, |s| s.space_before), [0.0, 0.0, 0.0]);
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 2, "caret": 2}));
    let mut p = Panel::new(app, show);
    type_unfinished(&mut p, "Add space before paragraph");
    p.app().run("text.editRange", json!({"id": id, "start": 0, "end": 2, "insert": ""})).unwrap();
    assert_eq!(frame(&p.app(), id).plain_text(), "B\nC");
    assert_eq!(super::super::character::text_editing(&p.app()), Some((NodeId(id), 2, 2)), "the caret stays at byte 2 in C");
    finish_typing(&mut p);
    assert_eq!(para_values(&p.app(), id, |s| s.space_before), [0.0, 1.0], "C takes 1, not 3+1, and B keeps 0");
}

/// Deleting text before the caret so that an identical paragraph takes the caret's place drops
/// a value typed and not yet committed.
#[test]
fn an_unfinished_paragraph_value_does_not_reach_an_identical_paragraph_after_deleting_text() {
    use crate::tests::panel_harness::Panel;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let area = json!({"x": 10, "y": 10, "text": "A\nB\nB\nC", "size": 12, "area": {"width": 150, "height": 100}});
    let id = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    app.run("text.setFormat", json!({"ids": [id], "spaceBefore": 0})).unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 2, "caret": 2}));
    let mut p = Panel::new(app, show);
    type_unfinished(&mut p, "Add space before paragraph");
    p.app().run("text.editRange", json!({"id": id, "start": 0, "end": 2, "insert": ""})).unwrap();
    assert_eq!(super::super::character::text_editing(&p.app()), Some((NodeId(id), 2, 2)), "the caret stays at byte 2 in the second B");
    finish_typing(&mut p);
    assert_eq!(para_values(&p.app(), id, |s| s.space_before), [0.0, 1.0, 0.0], "the second B takes 1, not 3+1");
}

/// Deleting text before the caret drops a value typed and not yet committed, even when the text
/// from the start of the story through the caret's paragraph reads the same afterward.
#[test]
fn an_unfinished_paragraph_value_does_not_reach_an_identical_paragraph_after_an_edit_before_it() {
    use crate::tests::panel_harness::Panel;
    for (text, start, end, insert, caret, want) in [("X\nX\nX\nZ", 0, 2, "", 2, vec![0.0, 1.0, 0.0]), ("A\nB", 0, 0, "A\n", 0, vec![1.0, 0.0, 0.0])] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        let area = json!({"x": 10, "y": 10, "text": text, "size": 12, "area": {"width": 150, "height": 100}});
        let id = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
        app.run("text.setFormat", json!({"ids": [id], "spaceBefore": 0})).unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        app.session.select_tool("type", Default::default()).unwrap();
        app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": caret, "caret": caret}));
        let mut p = Panel::new(app, show);
        type_unfinished(&mut p, "Add space before paragraph");
        p.app().run("text.editRange", json!({"id": id, "start": start, "end": end, "insert": insert})).unwrap();
        assert_eq!(super::super::character::text_editing(&p.app()), Some((NodeId(id), caret, caret)), "{text}: the caret stays");
        finish_typing(&mut p);
        assert_eq!(para_values(&p.app(), id, |s| s.space_before), want, "{text}: the caret's paragraph takes 1, not 3+1");
    }
}

/// Two edits between panel draws that leave the story's text as it was, deleting the first
/// paragraph and typing an identical one back after the caret's, drop a value typed and not yet
/// committed: the caret is in another paragraph now.
#[test]
fn an_unfinished_paragraph_value_does_not_reach_a_paragraph_after_edits_that_cancel_out_in_the_text() {
    use crate::tests::panel_harness::Panel;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let area = json!({"x": 10, "y": 10, "text": "X\nX\nX\nZ", "size": 12, "area": {"width": 150, "height": 100}});
    let id = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    app.run("text.setFormat", json!({"ids": [id], "spaceBefore": 0})).unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 2, "caret": 2}));
    let mut p = Panel::new(app, show);
    type_unfinished(&mut p, "Add space before paragraph");
    p.app().run("text.editRange", json!({"id": id, "start": 0, "end": 2, "insert": ""})).unwrap();
    p.app().run("text.editRange", json!({"id": id, "start": 4, "end": 4, "insert": "X\n"})).unwrap();
    assert_eq!(super::super::character::text_editing(&p.app()), Some((NodeId(id), 2, 2)), "the caret stays at byte 2");
    finish_typing(&mut p);
    assert_eq!(para_values(&p.app(), id, |s| s.space_before), [0.0, 1.0, 0.0, 0.0], "the caret's paragraph takes 1, not 3+1");
}

/// Two edits between panel draws after the caret's paragraph that leave the story's text as it was
/// keep a value typed and not yet committed: the text through the caret's paragraph never changed.
#[test]
fn an_unfinished_paragraph_value_survives_edits_after_its_paragraph_that_cancel_out_in_the_text() {
    use crate::tests::panel_harness::Panel;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let area = json!({"x": 10, "y": 10, "text": "A\nB", "size": 12, "area": {"width": 150, "height": 100}});
    let id = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    app.run("text.setFormat", json!({"ids": [id], "spaceBefore": 0})).unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 0}));
    let mut p = Panel::new(app, show);
    type_unfinished(&mut p, "Add space before paragraph");
    p.app().run("text.editRange", json!({"id": id, "start": 2, "end": 3, "insert": "C"})).unwrap();
    p.app().run("text.editRange", json!({"id": id, "start": 2, "end": 3, "insert": "B"})).unwrap();
    assert_eq!(super::super::character::text_editing(&p.app()), Some((NodeId(id), 0, 0)), "the caret stays at byte 0");
    finish_typing(&mut p);
    assert_eq!(para_values(&p.app(), id, |s| s.space_before), [4.0, 0.0], "A takes 3+1 and B keeps 0");
    // Reading the story in the undo steps between the draws builds no lookup table in them.
    let app = p.app();
    let st = app.session.doc().unwrap();
    for e in &st.history.undo {
        assert!(!e.doc.has_lookup_cache(), "step {} keeps a lookup table", e.label);
    }
}

/// Edits between panel draws that replace the caret's paragraph with an identical one, mixed with
/// edits after it, and leave the story's text as it was, drop a value typed and not yet committed.
#[test]
fn an_unfinished_paragraph_value_does_not_reach_a_replaced_paragraph_after_edits_that_cancel_out() {
    use crate::tests::panel_harness::Panel;
    // The story's text, the edits as (start, end, insert), and each paragraph's space before.
    type Case = (&'static str, &'static [(u64, u64, &'static str)], &'static [f64]);
    let cases: &[Case] = &[
        ("A\nB", &[(2, 3, "C"), (0, 0, "A\n"), (2, 4, ""), (2, 3, "B")], &[1.0, 0.0]),
        ("A\nB", &[(0, 3, "XYZ"), (0, 3, "A\nB")], &[1.0, 0.0]),
        ("A\nA\nB", &[(0, 5, "A\nC"), (0, 3, "A\nA\nB")], &[1.0, 0.0, 0.0]),
    ];
    for &(text, edits, want) in cases {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        let area = json!({"x": 10, "y": 10, "text": text, "size": 12, "area": {"width": 150, "height": 100}});
        let id = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
        app.run("text.setFormat", json!({"ids": [id], "spaceBefore": 0})).unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        app.session.select_tool("type", Default::default()).unwrap();
        app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 0}));
        let mut p = Panel::new(app, show);
        type_unfinished(&mut p, "Add space before paragraph");
        for &(start, end, insert) in edits {
            p.app().run("text.editRange", json!({"id": id, "start": start, "end": end, "insert": insert})).unwrap();
        }
        assert_eq!(super::super::character::text_editing(&p.app()), Some((NodeId(id), 0, 0)), "{edits:?}: the caret stays at byte 0");
        finish_typing(&mut p);
        assert_eq!(para_values(&p.app(), id, |s| s.space_before), want, "{edits:?}: the first paragraph takes 1, not 3+1");
    }
}

/// Inserting text that brings another paragraph to the same caret drops the unfinished value,
/// though both paragraphs have the same index and space before.
#[test]
fn an_unfinished_paragraph_value_does_not_reach_another_paragraph_after_inserting_text() {
    use crate::tests::panel_harness::Panel;
    fn frame(app: &VectorcraftApp, id: u64) -> vectorcraft_doc::TextObject {
        match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
            NodeKind::Text(t) => (**t).clone(),
            _ => panic!("not text"),
        }
    }
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let area = json!({"x": 10, "y": 10, "text": "A\nB", "size": 12, "area": {"width": 150, "height": 100}});
    let id = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    app.run("text.setFormat", json!({"ids": [id], "spaceBefore": 0})).unwrap();
    assert_eq!(para_values(&app, id, |s| s.space_before), [0.0, 0.0]);
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 0}));
    let mut p = Panel::new(app, show);
    type_unfinished(&mut p, "Add space before paragraph");
    p.app().run("text.editRange", json!({"id": id, "start": 0, "end": 0, "insert": "New\n"})).unwrap();
    assert_eq!(frame(&p.app(), id).plain_text(), "New\nA\nB");
    assert_eq!(super::super::character::text_editing(&p.app()), Some((NodeId(id), 0, 0)), "the caret stays at byte 0 in New");
    finish_typing(&mut p);
    assert_eq!(para_values(&p.app(), id, |s| s.space_before), [1.0, 0.0, 0.0], "New takes 1, not 3+1, and A and B keep 0");
}

/// Replacing the typing in progress with a newline in threaded text drops a paragraph field's unfinished
/// value when the caret enters another paragraph at the same byte offset.
#[test]
fn an_unfinished_paragraph_value_does_not_follow_a_newline_at_the_same_offset_in_threaded_text() {
    use crate::tests::panel_harness::Panel;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 300})).unwrap();
    app.session.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": false})).unwrap();
    let area = json!({"x": 10, "y": 10, "text": "AbCd", "size": 12, "area": {"width": 150, "height": 100}});
    let id = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    app.run("text.thread.add", json!({"from": id, "rect": [200, 10, 150, 100]})).unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.select_tool("type");
    app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
    app.session.set_tool_option("select", &json!({"start": 2, "end": 2}));
    app.session.tool_text("x", vectorcraft_engine::ViewInfo::default()).unwrap();
    assert_eq!(app.session.tool_options()["typing"], json!(true));
    let before = |s: &ParaStyle| s.space_before;
    assert_eq!(para_values(&app, id, before), [0.0]);
    app.session.set_tool_option("select", &json!({"start": 3, "end": 3}));
    let mut p = Panel::new(app, show);
    type_unfinished(&mut p, "Add space before paragraph");
    p.app().session.set_tool_option("select", &json!({"start": 2, "end": 3}));
    p.app().session.tool_text("\n", vectorcraft_engine::ViewInfo::default()).unwrap();
    p.app().session.set_tool_option("select", &json!({"start": 3, "end": 3}));
    finish_typing(&mut p);
    assert_eq!(para_values(&p.app(), id, before), [0.0, 1.0], "the second paragraph takes 1, not 3+1");
}
