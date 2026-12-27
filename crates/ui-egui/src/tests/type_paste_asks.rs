//! The questions Paste asks before the Type tool pastes characters of another document into the type being edited:
//! Paste Profile Mismatch, then Swatch Conflict.

use std::sync::{Arc, Mutex};

use craft::ui::contract::Role;
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint, cms};
use vectorcraft_doc::{NodeId, NodeKind, TextObject};

use super::panel_harness::Panel;
use super::sysclip::{self, Board};
use crate::VectorcraftApp;
use crate::addons::dialogs::tests as host;
use crate::dialogs::{profile_mismatch, swatch_conflict};
use crate::panels::character;

fn run(app: &mut VectorcraftApp, id: &str, p: Value) -> Value {
    app.run(id, p).unwrap_or_else(|e| panic!("{id}: {e}"))
}

fn new_doc(app: &mut VectorcraftApp) {
    run(app, "file.new", json!({"width": 400, "height": 300}));
}

fn brand(app: &mut VectorcraftApp, hex: &str) {
    run(app, "swatch.new", json!({"name": "Brand", "color": hex, "global": true}));
}

fn new_type(app: &mut VectorcraftApp, text: &str) -> u64 {
    run(app, "text.create", json!({"x": 20, "y": 200, "text": text, "size": 12}))["id"].as_u64().unwrap()
}

fn type_at(app: &VectorcraftApp, id: u64) -> TextObject {
    let NodeKind::Text(t) = &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind else { panic!("not type") };
    (**t).clone()
}

fn text_at(app: &VectorcraftApp, id: u64) -> String {
    type_at(app, id).plain_text()
}

/// Edits type `id` with bytes `start..end` of its text selected.
fn edit_type(app: &mut VectorcraftApp, id: u64, start: usize, end: usize) {
    let view = app.view_info();
    app.session.select_tool("selection", view).unwrap();
    app.session.select_tool("type", view).unwrap();
    app.session.set_tool_option("textSelection", &json!({"id": id, "start": start, "end": end}));
}

fn copy_type(app: &mut VectorcraftApp, id: u64, start: usize, end: usize) {
    edit_type(app, id, start, end);
    run(app, "edit.copy", json!({}));
    crate::background::wait_all(app);
}

/// The type the Type tool edits, and the ends of its selection.
fn selection(app: &VectorcraftApp) -> (u64, u64, u64) {
    let o = app.session.tool_options();
    let at = |key: &str| o[key].as_u64().unwrap_or_else(|| panic!("no {key} in {o}"));
    (at("editing"), at("anchor"), at("caret"))
}

/// The fill of the run of type `id` whose text is `text`: its swatch and its color.
fn fill_of(app: &VectorcraftApp, id: u64, text: &str) -> (Option<String>, Color) {
    let t = type_at(app, id);
    let run = t.runs.iter().find(|r| r.text == text).unwrap_or_else(|| panic!("no run {text:?} in {:?}", t.runs));
    let Paint::Solid { color, swatch, .. } = &run.style.fill else { panic!("{:?}", run.style.fill) };
    (swatch.clone(), *color)
}

/// The names of the active document's swatches that start with Brand.
fn brands(app: &VectorcraftApp) -> Vec<String> {
    let swatches = &app.session.active().unwrap().doc.swatches;
    swatches.iter().map(|w| w.name.clone()).filter(|name| name.starts_with("Brand")).collect()
}

fn undo_steps(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().history.undo.len()
}

/// A window whose type "Hi!" fills "Hi" with global swatch Brand, red, and "!" with a color of its own, characters
/// `start..end` of it copied, and in front a second document whose Brand is blue. Returns the type too, which is in
/// the document behind.
fn copied(start: usize, end: usize) -> (VectorcraftApp, u64, Arc<Mutex<Board>>) {
    let (app, board) = sysclip::app();
    let mut app = crate::testing::windowed(app);
    brand(&mut app, "#ff0000");
    let source = new_type(&mut app, "Hi!");
    run(&mut app, "paint.setFill", json!({"ids": [source], "swatch": "Brand"}));
    run(&mut app, "text.setRangeStyle", json!({"id": source, "start": 2, "end": 3, "fill": "#123456"}));
    copy_type(&mut app, source, start, end);
    new_doc(&mut app);
    brand(&mut app, "#0000ff");
    (app, source, board)
}

/// Paste, which opens Swatch Conflict.
fn paste_asks(app: &mut VectorcraftApp) -> craft::ui::dialog::DialogId {
    assert_eq!(run(app, "edit.paste", json!({})), json!({"dialog": swatch_conflict::KIND}));
    swatch_conflict::id(app).expect("Swatch Conflict is open")
}

/// Answers the open Swatch Conflict with `choice`.
fn answer(app: &mut VectorcraftApp, choice: &str) {
    let id = swatch_conflict::id(app).expect("Swatch Conflict is open");
    host::set(app, id, "choice", json!(choice));
    assert!(host::confirm(app, id));
    host::frame(app);
}

/// The dialogs of the window, and the pastes that wait for one, as a frame of the app settles them.
fn dialogs(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    super::picks::dialogs(app, ui);
    crate::placing::settle_swatch_paste(app);
}

/// Swatch Conflict asks before the characters go in, over the selection they were pasted at. Add Swatches brings the
/// copied color, and the edit goes on after the characters.
#[test]
fn add_swatches_pastes_the_characters_with_their_color_at_the_selection() {
    let (mut app, _, _board) = copied(0, 2);
    let into = new_type(&mut app, "abcd");
    edit_type(&mut app, into, 1, 3);
    let steps = undo_steps(&app);
    let mut panel = Panel::showing(app, dialogs);
    paste_asks(&mut panel.app());
    panel.frame();
    {
        let app = panel.app();
        assert_eq!((text_at(&app, into), undo_steps(&app)), ("abcd".into(), steps), "nothing is pasted before the answer");
    }
    panel.click_role("Add Swatches", Role::RADIO_BUTTON);
    panel.click("OK");
    let mut app = panel.app();
    assert!(swatch_conflict::id(&*app).is_none());
    assert_eq!(text_at(&app, into), "aHid");
    assert_eq!(fill_of(&app, into, "Hi"), (Some("Brand 2".into()), Color::from_hex("#ff0000").unwrap()));
    assert_eq!(selection(&app), (into, 3, 3));
    assert_eq!(undo_steps(&app), steps + 1);
    run(&mut app, "edit.undo", json!({}));
    assert_eq!((text_at(&app, into), brands(&app)), ("abcd".into(), vec!["Brand".to_owned()]));
}

/// Merge Swatches, the first choice, gives the characters the document's color.
#[test]
fn merge_swatches_pastes_the_characters_in_the_documents_color() {
    let (mut app, _, _board) = copied(0, 2);
    let into = new_type(&mut app, "ab");
    edit_type(&mut app, into, 2, 2);
    let mut panel = Panel::showing(app, dialogs);
    paste_asks(&mut panel.app());
    panel.frame();
    panel.click("OK");
    let app = panel.app();
    assert_eq!(text_at(&app, into), "abHi");
    assert_eq!(fill_of(&app, into, "Hi"), (Some("Brand".into()), Color::from_hex("#0000ff").unwrap()));
    assert_eq!(brands(&app), ["Brand"]);
}

/// Cancel leaves the text, the swatches, the undo list and the selection as they are, and the next Paste asks again.
#[test]
fn cancel_pastes_no_characters_and_keeps_the_selection() {
    let (mut app, _, _board) = copied(0, 2);
    let into = new_type(&mut app, "abcd");
    edit_type(&mut app, into, 1, 3);
    let before = (type_at(&app, into), brands(&app), undo_steps(&app), selection(&app));
    let mut panel = Panel::showing(app, dialogs);
    paste_asks(&mut panel.app());
    panel.frame();
    panel.click("Cancel");
    let mut app = panel.app();
    assert!(swatch_conflict::id(&*app).is_none());
    assert_eq!((type_at(&app, into), brands(&app), undo_steps(&app), selection(&app)), before);
    paste_asks(&mut app);
}

/// Typing in progress becomes an undo step of its own before the question, whatever its answer.
#[test]
fn typing_before_the_question_is_a_step_of_its_own() {
    let (mut app, _, _board) = copied(0, 2);
    let into = new_type(&mut app, "ab");
    edit_type(&mut app, into, 2, 2);
    let steps = undo_steps(&app);
    let view = app.view_info();
    app.session.tool_text("c", view).unwrap();
    paste_asks(&mut app);
    answer(&mut app, "add");
    assert_eq!((text_at(&app, into), undo_steps(&app)), ("abcHi".into(), steps + 2));
    run(&mut app, "edit.undo", json!({}));
    assert_eq!(text_at(&app, into), "abc");
}

/// Text typed in the frame of a Paste that asks does not go in before the characters, and after a Paste that asks
/// nothing it follows them.
#[test]
fn text_typed_in_the_frame_of_a_paste_that_asks_stays_out() {
    use craft::behavior::{EditCommand, EditorInput};

    let frame = || [EditorInput::Edit(EditCommand::Paste), EditorInput::Text("x".into())];
    let (mut app, _, _board) = copied(0, 2);
    let into = new_type(&mut app, "abcd");
    edit_type(&mut app, into, 1, 3);
    crate::type_editing::apply_inputs(&mut app, frame());
    assert_eq!(text_at(&app, into), "abcd");
    answer(&mut app, "add");
    assert_eq!(text_at(&app, into), "aHid");

    let (mut app, _, _board) = copied(2, 3);
    let into = new_type(&mut app, "ab");
    edit_type(&mut app, into, 1, 1);
    crate::type_editing::apply_inputs(&mut app, frame());
    app.keep_typing().unwrap();
    assert_eq!(text_at(&app, into), "a!xb");
}

/// The Type tool's own Paste shortcut, vertical type and a whole story ask as the Paste command does.
#[test]
fn the_shortcut_vertical_type_and_a_threaded_story_ask() {
    let (mut app, _, _board) = copied(0, 2);
    let into = new_type(&mut app, "ab");
    edit_type(&mut app, into, 0, 2);
    assert_eq!(character::text_paste(&mut app, None, false), Ok(json!({"dialog": swatch_conflict::KIND})));
    answer(&mut app, "add");
    assert_eq!(text_at(&app, into), "Hi");

    let (mut app, _, _board) = copied(0, 2);
    let vertical = json!({"x": 200, "y": 20, "text": "ab", "size": 12, "vertical": true});
    let into = run(&mut app, "text.create", vertical)["id"].as_u64().unwrap();
    edit_type(&mut app, into, 1, 2);
    paste_asks(&mut app);
    answer(&mut app, "add");
    assert_eq!(text_at(&app, into), "aHi");

    let (mut app, _, _board) = copied(0, 2);
    let text = "Words that fill more than the frame holds. ".repeat(10);
    let area = json!({"x": 20, "y": 20, "text": text, "font": "Source Sans 3", "size": 12, "area": {"width": 100, "height": 60}});
    let a = run(&mut app, "text.create", area)["id"].as_u64().unwrap();
    let b = run(&mut app, "text.thread.add", json!({"from": a, "at": [200, 100]}))["id"].as_u64().unwrap();
    edit_type(&mut app, a, 0, 0);
    run(&mut app, "select.all", json!({}));
    assert_eq!(app.session.tool_options()["story"], json!([a, b]));
    let rest = text_at(&app, b);
    assert_ne!(rest, "", "the text goes on in the second frame");
    let steps = undo_steps(&app);
    paste_asks(&mut app);
    host::cancel(&app, swatch_conflict::id(&app).unwrap());
    host::frame(&mut app);
    assert_eq!((undo_steps(&app), &app.session.tool_options()["story"]), (steps, &json!([a, b])));
    assert_eq!(text_at(&app, b), rest, "the second frame keeps its text");
    paste_asks(&mut app);
    answer(&mut app, "add");
    assert_eq!((text_at(&app, a), text_at(&app, b)), ("Hi".into(), String::new()), "the characters replace the whole story");
    assert_eq!(undo_steps(&app), steps + 1);
}

/// Pastes that bring no color the document names differently, or that say what to do, ask nothing.
#[test]
fn pastes_without_a_conflict_ask_nothing() {
    let pasted = |app: &mut VectorcraftApp, command: &str, params: Value, expected: &str| {
        let into = new_type(app, "ab");
        edit_type(app, into, 2, 2);
        assert_eq!(run(app, command, params), Value::Null, "{command}");
        assert!(swatch_conflict::id(app).is_none(), "{command}");
        assert_eq!(text_at(app, into), expected);
        into
    };
    // Characters whose own color is no swatch, though the type they were copied from uses Brand.
    let (mut app, _, _board) = copied(2, 3);
    pasted(&mut app, "edit.paste", json!({}), "ab!");
    assert_eq!(brands(&app), ["Brand"]);

    let (mut app, _, board) = copied(0, 2);
    pasted(&mut app, "edit.pasteWithoutFormatting", json!({}), "abHi");
    // The command's own answer.
    let into = pasted(&mut app, "edit.paste", json!({"swatchConflict": "add"}), "abHi");
    assert_eq!(fill_of(&app, into, "Hi").0.as_deref(), Some("Brand 2"));
    app.session.prefs.paste_text_formatting = "plain".into();
    pasted(&mut app, "edit.paste", json!({}), "abHi");
    app.session.prefs.paste_text_formatting = "keep".into();
    // Text another app copied.
    sysclip::copy_elsewhere(&board, vec![(vectorcraft_engine::cmd::clipboard::TEXT, b"xyz".to_vec())]);
    let into = pasted(&mut app, "edit.paste", json!({}), "abxyz");
    // An unknown answer is refused, also where nothing asks for it.
    for (key, choice) in [("swatchConflict", "typo"), ("profileMismatch", "typo")] {
        let error = app.run("edit.paste", json!({key: choice})).unwrap_err().to_string();
        assert!(error.contains(key), "{error}");
        assert_eq!(text_at(&app, into), "abxyz");
    }

    // The document the characters come from, though its Brand has another color since the copy.
    let (mut app, source, _board) = copied(0, 2);
    run(&mut app, "document.activate", json!({"index": 0}));
    run(&mut app, "swatch.edit", json!({"name": "Brand", "color": "#00ff00"}));
    assert_eq!(text_at(&app, source), "Hi!");
    pasted(&mut app, "edit.paste", json!({}), "abHi");
}

/// A copied straight quote that Use Typographer's Quotes changes goes in as the document's quote, without its swatch,
/// so nothing asks about that swatch. With the option off, the same paste brings the swatch and asks.
#[test]
fn a_straight_quote_that_pastes_as_another_quote_asks_nothing() {
    let (mut app, _, _board) = copied(0, 2);
    run(&mut app, "document.activate", json!({"index": 0}));
    let source = new_type(&mut app, "6\"");
    run(&mut app, "paint.setFill", json!({"ids": [source], "swatch": "Brand"}));
    copy_type(&mut app, source, 1, 2);
    run(&mut app, "document.activate", json!({"index": 1}));
    let into = new_type(&mut app, "ab");
    edit_type(&mut app, into, 2, 2);
    assert_eq!(run(&mut app, "edit.paste", json!({})), Value::Null);
    assert!(swatch_conflict::id(&*app).is_none());
    assert_eq!((type_at(&app, into).runs.len(), text_at(&app, into)), (1, "ab\u{201D}".into()), "in the look of the text around it");
    assert_eq!(brands(&app), ["Brand"]);

    run(&mut app, "document.setup", json!({"typographersQuotes": false}));
    let into = new_type(&mut app, "ab");
    edit_type(&mut app, into, 2, 2);
    paste_asks(&mut app);
    answer(&mut app, "add");
    assert_eq!(text_at(&app, into), "ab\"");
    assert_eq!(fill_of(&app, into, "\""), (Some("Brand 2".into()), Color::from_hex("#ff0000").unwrap()));
}

/// While the question is open: a selection moved in the type goes back for the paste, and a changed text, an edit that
/// ended and another document made active each get no characters.
#[test]
fn what_changes_while_the_question_is_open() {
    let (mut app, _, _board) = copied(0, 2);
    let into = new_type(&mut app, "abcd");
    edit_type(&mut app, into, 1, 3);
    paste_asks(&mut app);
    app.session.set_tool_option("textSelection", &json!({"id": into, "start": 4, "end": 4}));
    answer(&mut app, "add");
    assert_eq!((text_at(&app, into), selection(&app)), ("aHid".into(), (into, 3, 3)));

    /// Something that happens to the type with the given id.
    type Change = fn(&mut VectorcraftApp, u64);
    // Each with the text the type has then.
    let changes: [(Change, &str); _] = [
        (|app, into| drop(app.session.execute("text.setText", &json!({"id": into, "text": "wxyz"})).unwrap()), "wxyz"),
        (
            |app, _| {
                let view = app.view_info();
                app.session.select_tool("selection", view).unwrap();
            },
            "abcd",
        ),
        (
            |app, _| {
                let other = new_type(app, "other");
                edit_type(app, other, 0, 0);
            },
            "abcd",
        ),
    ];
    for (i, (change, text)) in changes.into_iter().enumerate() {
        let (mut app, _, _board) = copied(0, 2);
        let into = new_type(&mut app, "abcd");
        edit_type(&mut app, into, 1, 3);
        paste_asks(&mut app);
        change(&mut app, into);
        let steps = undo_steps(&app);
        let id = swatch_conflict::id(&app).expect("the question still waits");
        assert!(host::confirm(&app, id));
        crate::placing::settle_swatch_paste(&mut app);
        assert!(app.ui.status.starts_with("Couldn't paste"), "change {i}: {}", app.ui.status);
        assert_eq!((text_at(&app, into).as_str(), undo_steps(&app)), (text, steps), "change {i}");
        assert_eq!(brands(&app), ["Brand"], "change {i}");
    }

    let (mut app, source, _board) = copied(0, 2);
    let into = new_type(&mut app, "abcd");
    edit_type(&mut app, into, 1, 3);
    paste_asks(&mut app);
    run(&mut app, "document.activate", json!({"index": 0}));
    answer(&mut app, "add");
    assert_eq!(text_at(&app, source), "Hi!");
    run(&mut app, "document.activate", json!({"index": 1}));
    assert_eq!((text_at(&app, into), brands(&app)), ("abcd".into(), vec!["Brand".to_owned()]));
}

/// What another app copies while the question is open is what OK pastes: its text without the copied swatch, and for a
/// picture nothing, with a message.
#[test]
fn a_copy_elsewhere_while_the_question_is_open_is_what_pastes() {
    use vectorcraft_engine::cmd::clipboard::{PNG, TEXT};

    for (flavour, expected) in [((TEXT, b"xyz".to_vec()), "axyzd"), ((PNG, sysclip::blue_png()), "abcd")] {
        let (mut app, _, board) = copied(0, 2);
        let into = new_type(&mut app, "abcd");
        edit_type(&mut app, into, 1, 3);
        paste_asks(&mut app);
        let picture = flavour.0 == PNG;
        sysclip::copy_elsewhere(&board, vec![flavour]);
        let id = swatch_conflict::id(&app).expect("the question still waits");
        assert!(host::confirm(&app, id));
        crate::placing::settle_swatch_paste(&mut app);
        assert_eq!(text_at(&app, into), expected);
        assert_eq!(brands(&app), ["Brand"]);
        assert_eq!(app.ui.status == "Couldn't paste: the clipboard no longer holds text", picture, "{}", app.ui.status);
    }
}

/// Text a `clipboard.import*` command loads while the question is open is what OK pastes, not the characters that the
/// system clipboard still holds.
#[test]
fn an_import_while_the_question_is_open_is_what_pastes() {
    let (mut app, _, _board) = copied(0, 2);
    let into = new_type(&mut app, "abcd");
    edit_type(&mut app, into, 1, 3);
    paste_asks(&mut app);
    run(&mut app, "clipboard.importText", json!({"text": "xyz"}));
    let id = swatch_conflict::id(&app).expect("the question still waits");
    assert!(host::confirm(&app, id));
    crate::placing::settle_swatch_paste(&mut app);
    assert_eq!((text_at(&app, into), brands(&app)), ("axyzd".into(), vec!["Brand".to_owned()]), "{}", app.ui.status);
}

/// With Ask When Pasting on, Paste Profile Mismatch comes first and Swatch Conflict after its answer. Converted
/// characters change their numbers, and Cancel on either question pastes nothing.
#[test]
fn the_profile_question_comes_before_the_swatch_question() {
    // Color Settings and assigned profiles are the whole process's.
    if !crate::testing::in_own_process("tests::type_paste_asks::the_profile_question_comes_before_the_swatch_question") {
        return;
    }
    let (mut app, source, _board) = copied(0, 2);
    run(&mut app, "document.activate", json!({"index": 0}));
    run(&mut app, "edit.assignProfile", json!({"rgb": cms::WIDE_GAMUT_RGB}));
    run(&mut app, "edit.colorSettings", json!({"askMismatchPaste": true}));
    copy_type(&mut app, source, 0, 3);
    run(&mut app, "document.activate", json!({"index": 1}));
    let into = new_type(&mut app, "ab");
    edit_type(&mut app, into, 1, 1);
    let steps = undo_steps(&app);
    let numbers = Color::from_hex("#123456").unwrap();
    let asks = |app: &mut VectorcraftApp| {
        assert_eq!(run(app, "edit.paste", json!({})), json!({"dialog": profile_mismatch::PASTE_KIND}));
        assert!(swatch_conflict::id(app).is_none(), "one question at a time");
        profile_mismatch::paste_id(app).expect("Paste Profile Mismatch is open")
    };
    let id = asks(&mut app);
    host::cancel(&app, id);
    host::frame(&mut app);
    assert!(app.pending_paste.is_none() && swatch_conflict::id(&app).is_none());

    let id = asks(&mut app);
    host::set(&app, id, "rgb", json!("convert"));
    assert!(host::confirm(&app, id));
    host::frame(&mut app);
    let id = swatch_conflict::id(&app).expect("Swatch Conflict follows");
    host::cancel(&app, id);
    host::frame(&mut app);
    assert_eq!((text_at(&app, into), undo_steps(&app), selection(&app)), ("ab".into(), steps, (into, 1, 1)));

    for (choice, kept) in [("convert", false), ("preserveNumbers", true)] {
        let into = new_type(&mut app, "ab");
        edit_type(&mut app, into, 1, 1);
        let id = asks(&mut app);
        host::set(&app, id, "rgb", json!(choice));
        assert!(host::confirm(&app, id));
        host::frame(&mut app);
        answer(&mut app, "merge");
        assert_eq!(text_at(&app, into), "aHi!b");
        assert_eq!(fill_of(&app, into, "Hi").0.as_deref(), Some("Brand"));
        assert_eq!(fill_of(&app, into, "!").1 == numbers, kept, "{choice}");
    }

    // The policy decides with Ask When Pasting off.
    run(&mut app, "edit.colorSettings", json!({"askMismatchPaste": false}));
    let into = new_type(&mut app, "ab");
    edit_type(&mut app, into, 1, 1);
    paste_asks(&mut app);
    answer(&mut app, "merge");
    assert_eq!(text_at(&app, into), "aHi!b");

    // Another profile assigned while Swatch Conflict is open: the profile question comes again.
    run(&mut app, "edit.colorSettings", json!({"askMismatchPaste": true}));
    let into = new_type(&mut app, "ab");
    edit_type(&mut app, into, 1, 1);
    let id = asks(&mut app);
    host::set(&app, id, "rgb", json!("preserveNumbers"));
    assert!(host::confirm(&app, id));
    host::frame(&mut app);
    app.session.execute("edit.assignProfile", &json!({"rgb": cms::PROPHOTO_RGB})).unwrap();
    answer(&mut app, "merge");
    assert_eq!(text_at(&app, into), "ab", "nothing is pasted before the new answer");
    let id = profile_mismatch::paste_id(&app).expect("Paste Profile Mismatch is open again");
    host::cancel(&app, id);
    host::frame(&mut app);
    assert_eq!(text_at(&app, into), "ab");
}
