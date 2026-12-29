//! `clipboard.import*` commands and the system clipboard (#14769): Paste takes what the command
//! imported, not what another app copied before it. What is copied after the import still wins.

use std::sync::{Arc, Mutex};

use craft::platform::clipboard::{ClipboardError, Flavor, URI_LIST};
use serde_json::{Value, json};
use vectorcraft_doc::NodeKind;
use vectorcraft_engine::cmd::clipboard::{PNG, SVG, TEXT};
use vectorcraft_format::base64_encode;
use vectorcraft_tools::{PointerEvent, PointerKind};

use crate::sysclip::UNREADABLE;
use crate::tests_sysclip::{
    Board, app, app_with_busy_worker, blue_png, copy_elsewhere, copy_rect, count, cut_short_png, fail_writes_after_emptying, pasted, published,
    refuse_writes, run, set_busy,
};
use crate::{VectorcraftApp, background};

const SQUARE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="#00ff00"/></svg>"##;

fn import_square(app: &mut VectorcraftApp) {
    run(app, "clipboard.importSvg", json!({"svg": SQUARE}));
}

fn copy_text(board: &Arc<Mutex<Board>>, text: &str) {
    copy_elsewhere(board, vec![(TEXT, text.as_bytes().to_vec())]);
}

/// What a paste selected: "path", "image" or the type's text.
fn kinds(app: &VectorcraftApp) -> Vec<String> {
    let kind = |n: &vectorcraft_doc::Node| match &n.kind {
        NodeKind::Path { .. } => "path".to_string(),
        NodeKind::Image(_) => "image".to_string(),
        NodeKind::Text(t) => t.plain_text(),
        other => format!("{other:?}"),
    };
    pasted(app).iter().map(kind).collect()
}

fn paste(app: &mut VectorcraftApp) -> Vec<String> {
    run(app, "select.none", json!({}));
    run(app, "edit.paste", json!({}));
    kinds(app)
}

/// [`app`], on a host with a change counter or without one.
fn app_with_counter(counter: bool) -> (VectorcraftApp, Arc<Mutex<Board>>) {
    let (mut app, board) = app();
    if !counter {
        app.services.clipboard_changes = None;
    }
    (app, board)
}

/// Every Paste command takes the import, with a change counter or without one, also when what
/// another app copied before is text that can't paste.
#[test]
fn a_paste_takes_the_import_not_what_another_app_copied_before() {
    for counter in [true, false] {
        for older in ["Words another app copied", "  "] {
            let (mut app, board) = app_with_counter(counter);
            copy_text(&board, older);
            import_square(&mut app);
            for command in ["edit.paste", "edit.pasteInPlace", "edit.pasteInFront", "edit.pasteInBack", "edit.pasteWithoutFormatting"] {
                run(&mut app, "select.none", json!({}));
                run(&mut app, command, json!({}));
                assert_eq!(kinds(&app), ["path"], "counter {counter}, {older:?}, {command}");
            }
            let left = published(&board);
            assert_eq!(left.iter().map(|f| f.data.as_slice()).collect::<Vec<_>>(), [older.as_bytes()], "the other app's copy is left alone");
        }
    }
}

/// The other import commands count as [`import_square`] does.
#[test]
fn an_imported_text_or_picture_pastes_over_an_older_copy() {
    let (mut app, board) = app();
    copy_text(&board, "Words another app copied");
    run(&mut app, "clipboard.importText", json!({"text": "Imported words"}));
    assert_eq!(paste(&mut app), ["Imported words"]);
    run(&mut app, "clipboard.importImage", json!({"dataBase64": base64_encode(&blue_png())}));
    assert_eq!(paste(&mut app), ["image"]);
}

/// What another app copies after the import pastes, and the import does not come back when the
/// clipboard's content is again what it was at the import.
#[test]
fn a_copy_made_after_the_import_pastes() {
    for counter in [true, false] {
        let (mut app, board) = app_with_counter(counter);
        copy_text(&board, "Older words");
        import_square(&mut app);
        assert_eq!(paste(&mut app), ["path"]);
        copy_text(&board, "Newer words");
        assert_eq!(paste(&mut app), ["Newer words"], "counter {counter}");
        copy_text(&board, "Older words");
        assert_eq!(paste(&mut app), ["Older words"], "counter {counter}");
    }
    // With a counter, the same text copied again is a copy too.
    let (mut app, board) = app();
    copy_text(&board, "Words");
    import_square(&mut app);
    copy_text(&board, "Words");
    assert_eq!(paste(&mut app), ["Words"]);
}

/// Without a counter, a picture that replaces a picture is noticed by its bytes.
#[test]
fn a_new_picture_after_the_import_pastes_without_a_change_counter() {
    let (mut app, board) = app_with_counter(false);
    copy_elsewhere(&board, vec![(PNG, cut_short_png())]);
    import_square(&mut app);
    assert_eq!(paste(&mut app), ["path"]);
    copy_elsewhere(&board, vec![(PNG, blue_png())]);
    assert_eq!(paste(&mut app), ["image"]);
}

/// The import commands Paste runs itself for another app's copy are not imports that were asked
/// for: the next copy in another app pastes.
#[test]
fn what_a_paste_loads_is_not_an_import() {
    let (mut app, board) = app_with_counter(false);
    copy_text(&board, "First");
    assert_eq!(paste(&mut app), ["First"]);
    assert_eq!(app.session.clipboard.import.number(), None);
    copy_elsewhere(&board, vec![(SVG, SQUARE.as_bytes().to_vec())]);
    assert_eq!(paste(&mut app), ["path"]);
    assert_eq!(app.session.clipboard.import.number(), None);
}

/// An import over VectorCraft's own Copy pastes until another app copies something; a Copy in
/// VectorCraft replaces the import.
#[test]
fn an_import_after_our_own_copy_gives_way_to_later_copies() {
    let (mut app, board) = app();
    let words = run(&mut app, "text.create", json!({"x": 20, "y": 250, "text": "Own words"}))["id"].clone();
    run(&mut app, "select.set", json!({"ids": [words]}));
    run(&mut app, "edit.copy", json!({}));
    import_square(&mut app);
    assert_eq!(paste(&mut app), ["path"]);
    copy_text(&board, "Words another app copied");
    assert_eq!(paste(&mut app), ["Words another app copied"]);
    import_square(&mut app);
    run(&mut app, "select.set", json!({"ids": [words]}));
    run(&mut app, "edit.copy", json!({}));
    assert_eq!(paste(&mut app), ["Own words"]);
}

/// An import made while an earlier Copy's formats are still being made stays the newest once they
/// are written, and a copy made elsewhere after that pastes.
#[test]
fn an_import_before_a_copys_formats_are_written_stays_the_newest() {
    let (mut app, board, hold) = app_with_busy_worker("");
    copy_text(&board, "Words another app copied");
    let words = run(&mut app, "text.create", json!({"x": 20, "y": 250, "text": "Own words"}))["id"].clone();
    run(&mut app, "select.set", json!({"ids": [words]}));
    run(&mut app, "edit.copy", json!({}));
    import_square(&mut app);
    assert_eq!(paste(&mut app), ["path"]);
    drop(hold);
    background::wait_all(&mut app);
    assert_eq!(paste(&mut app), ["path"], "the formats are written");
    copy_text(&board, "Newer words");
    assert_eq!(paste(&mut app), ["Newer words"]);
}

/// The same when that write fails after emptying the clipboard: the counter moved, but nothing was
/// copied.
#[test]
fn a_copys_failed_write_does_not_replace_a_later_import() {
    let (mut app, board, hold) = app_with_busy_worker("");
    copy_text(&board, "Words another app copied");
    copy_rect(&mut app);
    run(&mut app, "clipboard.importText", json!({"text": "Imported words"}));
    fail_writes_after_emptying(&board, true);
    drop(hold);
    background::wait_all(&mut app);
    assert_eq!(paste(&mut app), ["Imported words"]);
    copy_text(&board, "Newer words");
    assert_eq!(paste(&mut app), ["Newer words"]);
}

/// A picture another app copies while a Copy's formats and an import wait pastes, also when the
/// Copy's write then fails on a clipboard that never held text.
#[test]
fn a_picture_copied_before_a_copys_failed_write_pastes() {
    for counter in [true, false] {
        let (mut app, board, hold) = app_with_busy_worker("");
        if !counter {
            app.services.clipboard_changes = None;
        }
        copy_elsewhere(&board, vec![(PNG, cut_short_png())]);
        copy_rect(&mut app);
        import_square(&mut app);
        copy_elsewhere(&board, vec![(PNG, blue_png())]);
        refuse_writes(&board, true);
        drop(hold);
        background::wait_all(&mut app);
        assert_eq!(paste(&mut app), ["image"], "counter {counter}");
    }
}

/// Another app that empties the clipboard copies nothing: the import still pastes, on the canvas
/// and into type.
#[test]
fn an_emptied_clipboard_leaves_the_import() {
    for counter in [true, false] {
        let (mut app, board) = app_with_counter(counter);
        copy_text(&board, "Older words");
        run(&mut app, "clipboard.importText", json!({"text": "Imported words"}));
        copy_elsewhere(&board, vec![]);
        assert_eq!(app.import_is_newest(), Ok(true), "counter {counter}");
        assert_eq!(paste(&mut app), ["Imported words"], "counter {counter}");
        copy_text(&board, "Older words");
        assert_eq!(paste(&mut app), ["Older words"], "counter {counter}: copied again");
    }
}

/// Text copied in VectorCraft goes to the system clipboard and is newer than the import. When the
/// copy came from synthetic input, the system clipboard keeps what it held, and Paste the import.
#[test]
fn text_copied_in_vectorcraft_replaces_the_import() {
    for (synthetic, expected) in [(false, "Words another app copied"), (true, "path")] {
        let (mut app, board) = app_with_counter(false);
        copy_text(&board, "Words another app copied");
        import_square(&mut app);
        app.clipboard.set_synthetic(synthetic);
        app.clipboard_out = Some("Words another app copied".into());
        app.flush_clipboard_out();
        app.clipboard.set_synthetic(false);
        assert_eq!(paste(&mut app), [expected]);
    }
}

/// An import that fails leaves Paste on what another app copied.
#[test]
fn a_failed_import_leaves_the_other_apps_copy_to_paste() {
    let (mut app, board) = app();
    copy_text(&board, "Words another app copied");
    app.run("clipboard.importSvg", json!({"svg": "no markup"})).unwrap_err();
    assert_eq!(paste(&mut app), ["Words another app copied"]);
}

/// An import inside a batch or a script counts, for a Paste given after it. One in a batch that
/// fails is rolled back and does not.
#[test]
fn an_import_in_a_batch_or_a_script_pastes() {
    let import = json!({"command": "clipboard.importSvg", "params": {"svg": SQUARE}});
    let batch = |commands: Value| json!({ "commands": commands });
    let (mut app, board) = app();
    copy_text(&board, "Words another app copied");
    app.run("command.batch", batch(json!([import, {"command": "no.such", "params": {}}]))).unwrap_err();
    assert_eq!(paste(&mut app), ["Words another app copied"]);
    run(&mut app, "command.batch", batch(json!([import])));
    assert_eq!(paste(&mut app), ["path"]);

    for copied_after_the_script in [false, true] {
        let (mut app, board) = app_with_counter(false);
        copy_text(&board, "Words another app copied");
        app.session.script_frames = true;
        run(&mut app, "script.run", json!({"source": format!("vc.run('clipboard.importSvg', {{svg: '{SQUARE}'}});"), "name": "t.js"}));
        for _ in 0..10_000 {
            if !app.session.script_running() {
                break;
            }
            crate::script_runs::poll(&mut app);
        }
        assert!(!app.session.script_running(), "the script ends");
        if copied_after_the_script {
            copy_text(&board, "Newer words");
        }
        let expected = if copied_after_the_script { "Newer words" } else { "path" };
        assert_eq!(paste(&mut app), [expected]);
    }
}

/// While another app holds the clipboard open, whether it copied something can't be told: Paste
/// says so and pastes nothing. Held open at the import, it is compared with from the next Paste on.
#[test]
fn a_busy_clipboard_after_the_import() {
    let (mut app, board) = app_with_counter(false);
    copy_text(&board, "Words another app copied");
    import_square(&mut app);
    set_busy(&board, true);
    let e = app.run("edit.paste", json!({})).unwrap_err();
    assert!(e.starts_with("Couldn't paste from the clipboard: another app is using the clipboard"), "{e}");
    assert_eq!(count(&app), 0);
    set_busy(&board, false);
    assert_eq!(paste(&mut app), ["path"]);

    set_busy(&board, true);
    import_square(&mut app);
    set_busy(&board, false);
    assert_eq!(paste(&mut app), ["path"]);
    copy_text(&board, "Newer words");
    assert_eq!(paste(&mut app), ["Newer words"]);
}

/// The copy buttons that write at once ([`VectorcraftApp::copy_text_now`]) copy after the import too,
/// also when the clipboard held the same text.
#[test]
fn text_written_at_once_replaces_the_import() {
    let (mut app, board) = app_with_counter(false);
    copy_text(&board, "10 mm");
    import_square(&mut app);
    assert_eq!(app.copy_text_now("10 mm"), Ok(true));
    assert_eq!(paste(&mut app), ["10 mm"]);
}

/// Text a copy button writes while an earlier Copy's formats are still being made stays on the clipboard once they are
/// ready. A press by injected input and one the clipboard refuses write nothing, and those formats are written.
#[test]
fn text_written_at_once_outlives_a_copy_still_being_made() {
    for (synthetic, refused) in [(false, false), (true, false), (false, true)] {
        let (mut app, board, hold) = app_with_busy_worker("");
        copy_rect(&mut app);
        app.clipboard.set_synthetic(synthetic);
        refuse_writes(&board, refused);
        let copied = app.copy_text_now("10 mm");
        assert_eq!(copied.is_err(), refused);
        let written = copied == Ok(true);
        assert_eq!(written, !synthetic && !refused);
        app.clipboard.set_synthetic(false);
        refuse_writes(&board, false);
        drop(hold);
        background::wait_all(&mut app);
        let formats = published(&board);
        assert_eq!(formats.len() == 1 && formats[0].data == b"10 mm", written);
        assert!(!formats.is_empty());
    }
}

/// Text a command copied before the import, not written yet when the import ran, is older.
#[test]
fn an_import_after_queued_text_is_the_newer() {
    let (mut app, board) = app();
    app.clipboard_out = Some("Queued words".into());
    import_square(&mut app);
    assert_eq!(published(&board).iter().map(|f| f.data.as_slice()).collect::<Vec<_>>(), [b"Queued words"], "the text is written");
    app.flush_clipboard_out();
    assert_eq!(paste(&mut app), ["path"]);
}

/// Text copied through egui, as Copy Color As does, reaches the clipboard as the frame ends. Copied
/// before the import in that frame it is older, copied after it newer.
#[test]
fn text_copied_through_egui_in_the_imports_frame_keeps_its_order() {
    for copied_first in [true, false] {
        let (mut app, board) = app_with_counter(false);
        copy_text(&board, "Older words");
        let ctx = egui::Context::default();
        app.ui_ctx = Some(ctx.clone());
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            if copied_first {
                ui.ctx().copy_text("Color".into());
            }
            import_square(&mut app);
            if !copied_first {
                ui.ctx().copy_text("Color".into());
            }
            app.drop_formats_after_egui_copy(ui.ctx());
        });
        out.textures_delta.clear();
        // The host writes the frame's text once the frame has ended.
        let [egui::OutputCommand::CopyText(text)] = &out.platform_output.commands[..] else { panic!("one text is copied") };
        copy_text(&board, text);
        assert_eq!(app.import_is_newest(), Ok(copied_first));
    }
}

/// An import a key runs after the frame's copies were counted is newer than them, and older than the same
/// text copied in a later frame.
#[test]
fn text_copied_through_egui_in_a_later_frame_replaces_the_import() {
    let (mut app, board) = app_with_counter(false);
    copy_text(&board, "Older words");
    let ctx = egui::Context::default();
    app.ui_ctx = Some(ctx.clone());
    for (imports, newest) in [(true, true), (false, false)] {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.ctx().copy_text("Color".into());
            app.drop_formats_after_egui_copy(ui.ctx());
            if imports {
                import_square(&mut app);
            }
        });
        out.textures_delta.clear();
        copy_text(&board, "Color");
        assert_eq!(app.import_is_newest(), Ok(newest));
    }
}

/// Where the host has its own check ([`crate::Services::clipboard_check`]), the clipboard is read
/// with it. A read that fails once after the import pastes nothing, and the import stays.
#[test]
fn a_failed_check_after_the_import_pastes_nothing() {
    type Held = Result<&'static str, ClipboardError>;
    let (mut app, board) = app_with_counter(false);
    let held: Arc<Mutex<Held>> = Arc::new(Mutex::new(Ok("Older words")));
    let read = Arc::clone(&held);
    app.services.clipboard_check = Some(Box::new(move |_| read.lock().unwrap().clone().map(|text| Some(Flavor::text(text))).map_err(Into::into)));
    copy_text(&board, "Older words");
    import_square(&mut app);
    *held.lock().unwrap() = Err(ClipboardError::TimedOut);
    assert_eq!(app.run("edit.paste", json!({})).unwrap_err(), format!("Couldn't paste from the clipboard: {UNREADABLE}"));
    assert_eq!(count(&app), 0);
    *held.lock().unwrap() = Ok("Older words");
    assert_eq!(paste(&mut app), ["path"]);
    *held.lock().unwrap() = Ok("Newer words");
    assert_eq!(app.import_is_newest(), Ok(false));
}

/// What a host's own check answers for each format asked for alone, or for all a paste reads.
type Answer = Result<Option<Flavor>, ClipboardError>;

/// The answers for the text, the copied files' paths and what a paste reads.
type Answers = Arc<Mutex<[Answer; 3]>>;

/// [`app_with_counter`] without a counter, on a host whose check gives [`Answers`].
fn app_with_check(text: Answer, files: Answer, any: Answer) -> (VectorcraftApp, Arc<Mutex<Board>>, Answers) {
    let (mut app, board) = app_with_counter(false);
    let answers = Arc::new(Mutex::new([text, files, any]));
    let read = Arc::clone(&answers);
    app.services.clipboard_check = Some(Box::new(move |formats| {
        let at = [&[TEXT][..], &[URI_LIST]].iter().position(|&alone| alone == formats).unwrap_or(2);
        read.lock().unwrap()[at].clone().map_err(Into::into)
    }));
    (app, board, answers)
}

/// When the text can't be read, another format beside it does not stand for a new copy: Paste says
/// that it can't tell and pastes nothing.
#[test]
fn a_failed_text_read_is_not_a_new_copy() {
    let art = Ok(Some(Flavor::new(SVG, SQUARE.as_bytes().to_vec())));
    let (mut app, board, answers) = app_with_check(Ok(Some(Flavor::text("Older words"))), Ok(None), art);
    copy_text(&board, "Older words");
    run(&mut app, "clipboard.importText", json!({"text": "Imported words"}));
    answers.lock().unwrap()[0] = Err(ClipboardError::TimedOut);
    app.run("edit.paste", json!({})).unwrap_err();
    assert_eq!(count(&app), 0);
    answers.lock().unwrap()[0] = Ok(Some(Flavor::text("Older words")));
    assert_eq!(paste(&mut app), ["Imported words"]);
}

/// A copied file that is saved again, or that the import's request could not read, is no new copy;
/// another file is.
#[test]
fn copied_files_are_told_by_their_paths() {
    let list = |path: &str| Ok(Some(Flavor::new(URI_LIST, format!("file://{path}\r\n").into_bytes())));
    let (mut app, _board, answers) = app_with_check(Ok(None), list("/art/logo.svg"), Ok(None));
    import_square(&mut app);
    answers.lock().unwrap()[2] = Ok(Some(Flavor::new(SVG, b"<svg/>".to_vec())));
    assert_eq!(app.import_is_newest(), Ok(true));
    answers.lock().unwrap()[1] = list("/art/other.svg");
    assert_eq!(app.import_is_newest(), Ok(false));
}

/// When what is on offer can't be read, other formats than at the import are a new copy, which Paste
/// then reads as it does without an import.
#[test]
fn an_unreadable_offer_of_other_formats_is_a_new_copy() {
    let (text, late): (Answer, Answer) = (Ok(Some(Flavor::text("Older words"))), Err(ClipboardError::TimedOut));
    for [at_the_import, later] in [[text.clone(), Ok(None)], [text.clone(), late.clone()], [late, text]] {
        let (mut app, board, answers) = app_with_check(at_the_import, Ok(None), Ok(None));
        copy_text(&board, "Older words");
        import_square(&mut app);
        copy_elsewhere(&board, vec![(PNG, blue_png())]);
        answers.lock().unwrap()[0] = later;
        assert_eq!(app.import_is_newest(), Ok(false));
    }
    // Whatever comes after an empty clipboard is a new copy.
    let (mut app, board, _answers) = app_with_check(Ok(None), Ok(None), Ok(None));
    import_square(&mut app);
    copy_elsewhere(&board, vec![(PNG, blue_png())]);
    assert_eq!(app.import_is_newest(), Ok(false));
}

/// When a Copy's write fails while another app starts to copy, the clipboard can't be read then: what
/// that app copied is still newer than the import.
#[test]
fn a_copy_under_way_at_a_failed_write_pastes() {
    let (mut app, board, hold) = app_with_busy_worker("");
    app.services.clipboard_changes = None;
    let shared = Arc::clone(&board);
    app.services.clipboard_check = Some(Box::new(move |formats| {
        let held = published(&shared);
        if held.is_empty() {
            return Err(ClipboardError::TimedOut.into());
        }
        Ok(held.into_iter().find(|f| formats.contains(&f.mime)).map(|f| Flavor::new(f.mime, f.data)))
    }));
    copy_text(&board, "Older words");
    copy_rect(&mut app);
    import_square(&mut app);
    fail_writes_after_emptying(&board, false);
    drop(hold);
    background::wait_all(&mut app);
    copy_text(&board, "Newer words");
    assert_eq!(paste(&mut app), ["Newer words"]);
}

/// A picture on offer that does not arrive in time, at the import or after it, is still the older copy
/// when it arrives later. Until then Paste can't tell.
#[test]
fn a_picture_that_does_not_arrive_in_time_is_not_a_new_copy() {
    let picture = |data: Vec<u8>| Ok(Some(Flavor::new(PNG, data)));
    for late_at_the_import in [true, false] {
        let first = if late_at_the_import { Ok(None) } else { picture(cut_short_png()) };
        let (mut app, board, answers) = app_with_check(Ok(None), Ok(None), first);
        copy_elsewhere(&board, vec![(PNG, cut_short_png())]);
        import_square(&mut app);
        answers.lock().unwrap()[2] = Ok(None);
        assert_eq!(app.import_is_newest().is_ok(), late_at_the_import);
        answers.lock().unwrap()[2] = picture(cut_short_png());
        assert_eq!(app.import_is_newest(), Ok(true), "late at the import: {late_at_the_import}");
        answers.lock().unwrap()[2] = picture(blue_png());
        assert_eq!(app.import_is_newest(), Ok(false), "late at the import: {late_at_the_import}");
    }
}

/// The status bar shows what reading an SVG another app copied left out, once the paste is done:
/// one note as it is, and the first of several with their count and all of them in the hover, from a
/// batch too. The next paste without notes, also one in a batch, clears the message, and leaves a
/// message shown since. A batch that discards its paste clears nothing and shows no notes of it.
#[test]
fn pasting_another_apps_svg_shows_what_reading_it_left_out() {
    let (mut app, board) = app();
    let lab = SQUARE.replace("#00ff00", "lab(50% 40 60)");
    copy_elsewhere(&board, vec![(SVG, lab.clone().into_bytes())]);
    assert_eq!(paste(&mut app), ["path"]);
    assert!(app.ui.status.starts_with("colors") && app.ui.status.contains("lab(50% 40 60)"), "{}", app.ui.status);

    let svg = lab.replace("<rect", r#"<rect style="stroke:var(--no)""#);
    copy_elsewhere(&board, vec![(SVG, svg.clone().into_bytes())]);
    assert_eq!(paste(&mut app), ["path"]);
    let (status, notes) = app.ui.status_notes.clone().expect("the notes are kept");
    assert_eq!(app.ui.status, status);
    assert!(status.starts_with("Pasted with 2 notes: ") && status.ends_with(&notes[0]), "{status}");
    for left_out in ["lab(50% 40 60)", "--no"] {
        assert!(notes.iter().any(|note| note.contains(left_out)), "{notes:?}");
    }

    app.status("");
    let batch = json!({"commands": [{"command": "edit.pasteInPlace", "params": {}}]});
    run(&mut app, "command.batch", batch.clone());
    assert_eq!(app.ui.status, status);
    import_square(&mut app);
    run(&mut app, "edit.pasteInPlace", json!({}));
    assert_eq!(app.ui.status, "");

    let mut discarded = batch.clone();
    discarded["discard"] = json!(true);
    for (newer, left) in [(None, ""), (Some("Another message"), "Another message")] {
        run(&mut app, "clipboard.importSvg", json!({"svg": lab}));
        run(&mut app, "edit.pasteInPlace", json!({}));
        let warning = app.ui.status.clone();
        assert!(warning.contains("lab(50% 40 60)"), "{warning}");
        run(&mut app, "clipboard.importSvg", json!({"svg": svg}));
        run(&mut app, "command.batch", discarded.clone());
        assert_eq!(app.ui.status, warning, "a discarded paste with notes leaves the message");
        import_square(&mut app);
        run(&mut app, "command.batch", discarded.clone());
        assert_eq!(app.ui.status, warning, "a discarded paste leaves the message");
        if let Some(message) = newer {
            app.status(message);
        }
        run(&mut app, "command.batch", batch.clone());
        assert_eq!(app.ui.status, left);
    }
}

/// `edit.paste` while type is edited takes the import's text, nothing from imported art, and a
/// later copy's text. The editor's paste key takes the system clipboard's text all along.
#[test]
fn a_paste_into_type_takes_the_imports_text() {
    let texts = |app: &VectorcraftApp| -> Vec<String> {
        let doc = &app.session.active().unwrap().doc;
        doc.layers[0].children().unwrap().iter().filter_map(|n| if let NodeKind::Text(t) = &n.kind { Some(t.plain_text()) } else { None }).collect()
    };
    let (mut app, board) = app();
    copy_text(&board, "Older words");
    app.select_tool("type");
    let view = app.view_info();
    for kind in [PointerKind::Down, PointerKind::Up] {
        app.session.pointer(&PointerEvent::new(kind, 100.0, 100.0), view).unwrap();
    }
    assert!(app.session.tool_wants_text());
    run(&mut app, "clipboard.importText", json!({"text": "Imported"}));
    run(&mut app, "edit.paste", json!({}));
    crate::panels::character::text_paste(&mut app, None, false).unwrap();
    import_square(&mut app);
    run(&mut app, "edit.paste", json!({}));
    copy_text(&board, ", newer");
    run(&mut app, "edit.paste", json!({}));
    app.select_tool("selection");
    assert_eq!(texts(&app), ["ImportedOlder words, newer"]);
}
