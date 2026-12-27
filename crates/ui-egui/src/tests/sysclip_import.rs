//! `clipboard.import*` commands and the system clipboard (#14769): Paste takes what the command
//! imported, not what another app copied before it. What is copied after the import still wins.

use std::sync::{Arc, Mutex};

use craft::platform::clipboard::{ClipboardError, Flavor, URI_LIST};
use serde_json::json;
use vectorcraft_doc::NodeKind;
use vectorcraft_engine::cmd::clipboard::{PNG, SVG, TEXT};
use vectorcraft_tools::{PointerEvent, PointerKind};

use crate::sysclip::UNREADABLE;
use crate::tests_sysclip::{
    Board, app, app_with_busy_worker, blue_png, copy_elsewhere, copy_rect, count, cut_short_png, pasted, published, refuse_writes, run,
};
use crate::{VectorcraftApp, background};

include!("../tests/support/tests/sysclip_import.rs");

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
