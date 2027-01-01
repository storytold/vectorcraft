//! Each test has a process of its own: a host's indexes are the whole process's.

use sha2::{Digest, Sha256};
use vectorcraft_text::Settled;

use super::super::tests::{answer_cancel, app_for, fields, folder, is_open, pump};
use super::super::{Act, Answer, settle};
use super::*;
use crate::testing::in_own_process;

const FAMILY: &str = "Aa Host Family";

/// The Regular and Bold files of [`FAMILY`], given to the font database in a host's index.
fn give_index() -> [Vec<u8>; 2] {
    let files = [("Regular", 400), ("Bold", 700)].map(|(style, weight)| {
        let postscript = format!("AaHostFamily-{style}");
        let face = vectorcraft_text::test_fonts::FamilyStyle {
            style,
            legacy: (&format!("{FAMILY} {style}"), "Regular"),
            postscript: &postscript,
            weight,
            italic: false,
        };
        vectorcraft_text::test_fonts::family_style(FAMILY, face).unwrap()
    });
    let entry = |path: &str, weight: u16, bytes: &[u8]| {
        let sha256: String = Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect();
        json!({"path": path, "size": bytes.len(), "sha256": sha256, "style": "normal", "weight": weight})
    };
    let index = json!({
        "schema": 1, "version": "1.0", "source": "test-host", "commit": "0".repeat(40),
        "source_info": {"id": "test-host", "name": "A test's fonts", "file_urls": ["https://fonts.test/{path}"]},
        "families": [{"family": FAMILY, "license": "OFL", "files": [entry("Regular.ttf", 400, &files[0]), entry("Bold.ttf", 700, &files[1])]}]
    });
    FontDb::global().set_host_indexes(vec![("page".into(), index.to_string().into_bytes())]).unwrap();
    files
}

/// A new document with type in `style` of `font` → its uid.
fn document(app: &mut VectorcraftApp, font: &str, style: &str) -> u64 {
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("text.create", json!({"x": 10, "y": 40, "text": "Type", "font": font, "style": style})).unwrap();
    app.session.active().unwrap().uid
}

fn take() -> Vec<FaceRequest> {
    FontDb::global().take_face_requests(usize::MAX)
}

/// The fetch of `face` fails, and the shell says so.
fn fail(app: &mut VectorcraftApp, face: &FaceRequest) {
    fail_together(app, std::slice::from_ref(face));
}

/// The fetches of `faces` fail in one frame.
fn fail_together(app: &mut VectorcraftApp, faces: &[FaceRequest]) {
    let refused = faces.iter().map(|face| {
        let Settled::Refused(why) = FontDb::global().settle(face, Err("HTTP 503".into())) else { panic!("refused") };
        (face.clone(), why)
    });
    app.host_fonts_refused(&refused.collect::<Vec<_>>());
}

/// `hostFont` of the open dialog's rows.
fn rows(app: &VectorcraftApp) -> Vec<Value> {
    fields(app).map(|f| f["fonts"].as_array().unwrap().iter().map(|row| row["hostFont"].clone()).collect()).unwrap_or_default()
}

/// Try Again on the open dialog's first row.
fn try_again(app: &mut VectorcraftApp) {
    let state = app.dialogs().unwrap().with(|h| h.get::<MissingFontsDialog>().map(|d| d.state.clone())).expect("the dialog");
    answer_cancel(app);
    let act = Act::RetryHostFont(state.fonts[0].clone());
    settle(app, Answer { act, state });
}

#[test]
fn a_failed_host_font_is_retried_and_the_dialog_closes_when_it_arrives() {
    if !in_own_process("dialogs::missing_fonts::host_fonts::tests::a_failed_host_font_is_retried_and_the_dialog_closes_when_it_arrives") {
        return;
    }
    let [regular, _] = give_index();
    let mut app = app_for(&folder("host-retry"));
    document(&mut app, FAMILY, "Regular");
    let first = take().remove(0);
    fail(&mut app, &first);
    assert!(app.ui.status.contains("HTTP 503"), "{}", app.ui.status);
    pump(&mut app);
    assert_eq!(rows(&app), ["failed"]);

    try_again(&mut app);
    assert_eq!(rows(&app), ["pending"], "it stays open and says the font is on its way");
    pump(&mut app);
    assert_eq!(app.ui.status, "", "the line about the failure goes");
    let second = take().remove(0);
    // The first fetch's failure again, late: nothing shows as failed.
    assert_eq!(FontDb::global().settle(&first, Err("HTTP 503".into())), Settled::Stale);
    pump(&mut app);
    assert_eq!(rows(&app), ["pending"]);

    // The open dialog follows a failure without opening again.
    fail(&mut app, &second);
    pump(&mut app);
    assert_eq!((rows(&app), app.ui.pending_fonts.len()), (vec![json!("failed")], 0));

    try_again(&mut app);
    let third = take().remove(0);
    assert_eq!(FontDb::global().settle(&third, Ok(regular)), Settled::Added(1));
    pump(&mut app);
    assert!(!is_open::<MissingFontsDialog>(&app), "nothing is missing");
}

#[test]
fn try_again_on_a_font_that_arrived_meanwhile_leaves_no_empty_dialog() {
    if !in_own_process("dialogs::missing_fonts::host_fonts::tests::try_again_on_a_font_that_arrived_meanwhile_leaves_no_empty_dialog") {
        return;
    }
    let [regular, _] = give_index();
    let mut app = app_for(&folder("host-arrived"));
    document(&mut app, FAMILY, "Regular");
    let face = take().remove(0);
    fail(&mut app, &face);
    pump(&mut app);
    assert_eq!(rows(&app), ["failed"]);
    assert!(FontDb::global().retry_host_face(FAMILY, "Regular"));
    assert_eq!(FontDb::global().settle(&take()[0], Ok(regular)), Settled::Added(1));
    try_again(&mut app);
    assert!(!is_open::<MissingFontsDialog>(&app));
    pump(&mut app);
    assert_eq!(app.ui.status, "", "nothing failed");
}

#[test]
fn a_new_set_of_indexes_updates_the_rows() {
    if !in_own_process("dialogs::missing_fonts::host_fonts::tests::a_new_set_of_indexes_updates_the_rows") {
        return;
    }
    give_index();
    let mut app = app_for(&folder("host-new-set"));
    document(&mut app, FAMILY, "Regular");
    let face = take().remove(0);
    fail(&mut app, &face);
    pump(&mut app);
    assert_eq!(rows(&app), ["failed"]);
    FontDb::global().set_host_indexes(vec![]).unwrap();
    pump(&mut app);
    assert_eq!(rows(&app), [Value::Null], "still missing, and no host has it now");
}

/// Only the documents set in the face that failed are asked about, by any spelling of its family.
#[test]
fn a_failed_host_font_brings_the_dialogs_of_the_documents_set_in_it() {
    if !in_own_process("dialogs::missing_fonts::host_fonts::tests::a_failed_host_font_brings_the_dialogs_of_the_documents_set_in_it") {
        return;
    }
    give_index();
    let mut app = app_for(&folder("host-documents"));
    let regular = document(&mut app, "aa host family", "Regular");
    document(&mut app, FAMILY, "Bold");
    let asked = take();
    assert_eq!(asked.iter().map(|face| face.file.weight).collect::<Vec<_>>(), [400, 700]);
    fail(&mut app, &asked[0]);
    assert_eq!(app.ui.pending_fonts, [regular]);
}

/// Close and Find Fonts last: another font of the document that fails doesn't open its dialog again.
/// One the person asked for again does.
#[test]
fn a_closed_dialog_opens_again_only_for_a_font_asked_for_again() {
    if !in_own_process("dialogs::missing_fonts::host_fonts::tests::a_closed_dialog_opens_again_only_for_a_font_asked_for_again") {
        return;
    }
    for find in [true, false] {
        give_index();
        let mut app = app_for(&folder("host-closed"));
        let uid = document(&mut app, FAMILY, "Regular");
        app.run("text.create", json!({"x": 10, "y": 80, "text": "Type", "font": FAMILY, "style": "Bold"})).unwrap();
        let asked = take();
        assert_eq!(asked.len(), 2);
        fail(&mut app, &asked[0]);
        pump(&mut app);
        assert!(is_open::<MissingFontsDialog>(&app));
        let state = app.dialogs().unwrap().with(|h| h.get::<MissingFontsDialog>().map(|d| d.state.clone())).unwrap();
        if find {
            super::super::close_open(&mut app);
            settle(&mut app, Answer { act: Act::Find, state });
        } else {
            answer_cancel(&mut app);
        }
        fail(&mut app, &asked[1]);
        assert!(app.ui.pending_fonts.is_empty(), "closed (Find Fonts: {find})");
        if find {
            continue;
        }

        app.run("ui.missingFontsDialog", json!({})).unwrap();
        try_again(&mut app);
        answer_cancel(&mut app);
        fail(&mut app, &take()[0]);
        assert_eq!(app.ui.pending_fonts, [uid], "the person asked for this one");
    }
}

/// On the web a document whose host font failed before it opened gets the dialog too; one that
/// misses other fonts gets the status line alone.
#[test]
fn a_document_opened_on_the_web_after_its_font_failed_gets_the_dialog() {
    if !in_own_process("dialogs::missing_fonts::host_fonts::tests::a_document_opened_on_the_web_after_its_font_failed_gets_the_dialog") {
        return;
    }
    give_index();
    let mut app = app_for(&folder("host-web"));
    document(&mut app, FAMILY, "Regular");
    fail(&mut app, &take()[0]);
    app.ui.pending_fonts.clear();
    document(&mut app, "No Such Font Family", "Regular");
    super::super::after_open_on_web(&mut app);
    assert!(app.ui.pending_fonts.is_empty());
    let uid = document(&mut app, FAMILY, "Regular");
    super::super::after_open_on_web(&mut app);
    assert_eq!(app.ui.pending_fonts, [uid]);
}

/// The line about a failed font goes only while it is the one showing.
#[test]
fn a_retry_leaves_a_later_status_line() {
    if !in_own_process("dialogs::missing_fonts::host_fonts::tests::a_retry_leaves_a_later_status_line") {
        return;
    }
    give_index();
    let mut app = app_for(&folder("host-status"));
    document(&mut app, FAMILY, "Regular");
    fail(&mut app, &take()[0]);
    pump(&mut app);
    assert!(app.ui.status.contains("HTTP 503"), "it stays while the font is failed: {}", app.ui.status);
    // Some messages are written without counting in `status_sets`.
    app.ui.status = "Something else".into();
    assert!(FontDb::global().retry_host_face(FAMILY, "Regular"));
    pump(&mut app);
    assert_eq!(app.ui.status, "Something else");
}

/// The status line is kept in English, whatever the language: the status bar translates it as it
/// draws it, also after a language switch.
#[test]
fn the_line_about_a_failed_font_is_kept_in_english() {
    if !in_own_process("dialogs::missing_fonts::host_fonts::tests::the_line_about_a_failed_font_is_kept_in_english") {
        return;
    }
    give_index();
    let mut app = app_for(&folder("host-english"));
    document(&mut app, FAMILY, "Regular");
    let face = take().remove(0);
    let wrong = FontDb::global().settle(&face, Ok(b"another file".to_vec()));
    let Settled::Refused(wrong) = wrong else { panic!("refused") };
    for (why, reason) in [(wrong, "(it isn't the file its font list names: "), (Refusal::Fetch("HTTP 503".into()), "(HTTP 503)")] {
        crate::i18n::in_language(crate::i18n::Lang::PSEUDO, || app.host_fonts_refused(&[(face.clone(), why)]));
        let line = &app.ui.status;
        assert!(line.starts_with("Aa Host Family Regular couldn't be loaded (") && line.contains(reason), "{line}");
        assert!(line.ends_with("): its text shows in another font"), "{line}");
    }
}

/// A dialog open for other fonts lists a host's font of its document that fails meanwhile.
#[test]
fn an_open_dialog_of_other_fonts_lists_a_host_font_that_fails() {
    if !in_own_process("dialogs::missing_fonts::host_fonts::tests::an_open_dialog_of_other_fonts_lists_a_host_font_that_fails") {
        return;
    }
    give_index();
    let mut app = app_for(&folder("host-others"));
    document(&mut app, "No Such Font Family", "Regular");
    app.run("ui.missingFontsDialog", json!({})).unwrap();
    assert_eq!(rows(&app), [Value::Null]);
    app.run("text.create", json!({"x": 10, "y": 80, "text": "Type", "font": FAMILY})).unwrap();
    let face = take().remove(0);
    fail(&mut app, &face);
    pump(&mut app);
    assert_eq!(rows(&app), [json!("failed"), Value::Null]);
    assert!(app.ui.pending_fonts.is_empty(), "its dialog is open already");
}

/// One line names all the fonts that failed in a frame, and keeps those an open document still misses:
/// not one that another source gave, nor one whose document closed.
#[test]
fn the_line_about_failed_fonts_names_those_still_missing() {
    if !in_own_process("dialogs::missing_fonts::host_fonts::tests::the_line_about_failed_fonts_names_those_still_missing") {
        return;
    }
    let [regular, _] = give_index();
    let mut app = app_for(&folder("host-line"));
    document(&mut app, FAMILY, "Regular");
    document(&mut app, FAMILY, "Bold");
    let line = |style: &str| format!("{FAMILY} {style} couldn't be loaded (HTTP 503): its text shows in another font");
    fail_together(&mut app, &take());
    pump(&mut app);
    assert_eq!(app.ui.status, format!("{}; {}", line("Regular"), line("Bold")));
    assert_eq!(app.status_parts(), [line("Regular"), line("Bold")], "each is translated on its own");
    FontDb::global().add_font(regular);
    pump(&mut app);
    assert_eq!(app.ui.status, line("Bold"));
    app.session.execute("file.close", &json!({"index": 1})).unwrap();
    pump(&mut app);
    assert_eq!(app.ui.status, "", "no open document misses it");
}

/// A font that another source gave while the host's was fetched is not missing when that fetch fails.
#[test]
fn a_failed_font_that_another_source_gave_says_nothing() {
    if !in_own_process("dialogs::missing_fonts::host_fonts::tests::a_failed_font_that_another_source_gave_says_nothing") {
        return;
    }
    let [regular, _] = give_index();
    let mut app = app_for(&folder("host-other-source"));
    document(&mut app, FAMILY, "Regular");
    let face = take().remove(0);
    FontDb::global().add_font(regular);
    let before = app.ui.status.clone();
    fail(&mut app, &face);
    assert_eq!((app.ui.status.as_str(), app.ui.pending_fonts.len()), (before.as_str(), 0));
}

/// A font that fails when no open document lists it, its type undone or only in placed art, is named
/// all the same, until another source gives it.
#[test]
fn a_failed_font_no_document_lists_is_named() {
    if !in_own_process("dialogs::missing_fonts::host_fonts::tests::a_failed_font_no_document_lists_is_named") {
        return;
    }
    let [regular, bold] = give_index();
    let mut app = app_for(&folder("host-unlisted"));
    document(&mut app, FAMILY, "Regular");
    let face = take().remove(0);
    app.run("edit.undo", json!({})).unwrap();
    assert!(missing_fonts(&app.session.active().unwrap().doc).is_empty(), "the undo took the type away");
    fail(&mut app, &face);
    pump(&mut app);
    FontDb::global().add_font(bold);
    pump(&mut app);
    assert!(app.ui.status.contains("couldn't be loaded (HTTP 503)"), "{}", app.ui.status);
    assert!(app.ui.pending_fonts.is_empty(), "no document has a dialog to open");
    FontDb::global().add_font(regular);
    pump(&mut app);
    assert_eq!(app.ui.status, "");
}

/// While an edit is under way the line follows the fonts, but not what the edit does to the document.
#[test]
fn the_line_follows_fonts_during_an_edit() {
    if !in_own_process("dialogs::missing_fonts::host_fonts::tests::the_line_follows_fonts_during_an_edit") {
        return;
    }
    let [regular, _] = give_index();
    let mut app = app_for(&folder("host-editing"));
    document(&mut app, FAMILY, "Regular");
    document(&mut app, FAMILY, "Bold");
    fail_together(&mut app, &take());
    pump(&mut app);
    let bold = app.status_parts().remove(1);
    // An edit that takes the Bold type away for now, as a preview does.
    app.session.begin_interaction("Preview").unwrap();
    app.session.active_mut().unwrap().doc = app.session.documents()[0].doc.clone();
    FontDb::global().add_font(regular);
    follow_notice(&mut app);
    assert_eq!(app.ui.status, bold, "Regular came from another source");
    assert!(FontDb::global().retry_host_face(FAMILY, "Bold"));
    follow_notice(&mut app);
    assert!(app.session.active().unwrap().interaction.is_some(), "still in the edit");
    assert_eq!(app.ui.status, "");
}

/// Try Again counts for the font, by whatever spelling the document names it when it fails.
#[test]
fn try_again_counts_for_another_spelling_of_the_font() {
    if !in_own_process("dialogs::missing_fonts::host_fonts::tests::try_again_counts_for_another_spelling_of_the_font") {
        return;
    }
    give_index();
    let mut app = app_for(&folder("host-spelling"));
    let uid = document(&mut app, &FAMILY.to_lowercase(), "Regular");
    let face = take().remove(0);
    app.ui.pending_fonts.clear();
    app.host_font_failures.dismissed.insert(uid);
    app.host_font_failures.retried.insert((uid, FAMILY.into(), "Regular".into()));
    fail(&mut app, &face);
    assert_eq!(app.ui.pending_fonts, [uid]);
}

/// A font that fails while a preview hides its type still brings its document's dialog.
#[test]
fn a_font_that_fails_during_a_preview_brings_the_dialog() {
    if !in_own_process("dialogs::missing_fonts::host_fonts::tests::a_font_that_fails_during_a_preview_brings_the_dialog") {
        return;
    }
    give_index();
    let mut app = app_for(&folder("host-preview"));
    document(&mut app, "No Such Font Family", "Regular");
    let uid = document(&mut app, FAMILY, "Regular");
    let face = take().remove(0);
    app.ui.pending_fonts.clear();
    app.session.begin_interaction("Preview").unwrap();
    app.session.active_mut().unwrap().doc = app.session.documents()[0].doc.clone();
    fail(&mut app, &face);
    assert_eq!(app.ui.pending_fonts, [uid]);
}

/// A refusal that new indexes replaced before the shell handed it over says nothing.
#[test]
fn a_replaced_refusal_says_nothing() {
    if !in_own_process("dialogs::missing_fonts::host_fonts::tests::a_replaced_refusal_says_nothing") {
        return;
    }
    give_index();
    let mut app = app_for(&folder("host-replaced"));
    document(&mut app, FAMILY, "Regular");
    let face = take().remove(0);
    let Settled::Refused(why) = FontDb::global().settle(&face, Err("HTTP 503".into())) else { panic!("refused") };
    give_index();
    let before = app.ui.status.clone();
    app.host_fonts_refused(&[(face, why)]);
    assert_eq!(app.ui.status, before);
}

/// With no document open, no type shows in another font.
#[test]
fn a_font_that_fails_with_no_document_open_says_nothing() {
    if !in_own_process("dialogs::missing_fonts::host_fonts::tests::a_font_that_fails_with_no_document_open_says_nothing") {
        return;
    }
    give_index();
    let mut app = app_for(&folder("host-closed"));
    document(&mut app, FAMILY, "Regular");
    let face = take().remove(0);
    app.session.execute("file.close", &json!({})).unwrap();
    let before = app.ui.status.clone();
    fail(&mut app, &face);
    assert_eq!(app.ui.status, before);
}

/// Try Again for one font doesn't open the dialog the person closed when only another is missing.
#[test]
fn try_again_for_a_font_given_since_opens_no_closed_dialog() {
    if !in_own_process("dialogs::missing_fonts::host_fonts::tests::try_again_for_a_font_given_since_opens_no_closed_dialog") {
        return;
    }
    let [regular, _] = give_index();
    let mut app = app_for(&folder("host-other-font"));
    let uid = document(&mut app, FAMILY, "Regular");
    app.run("text.create", json!({"x": 10, "y": 80, "text": "Type", "font": FAMILY, "style": "Bold"})).unwrap();
    let faces = take();
    app.host_font_failures.dismissed.insert(uid);
    app.host_font_failures.retried.insert((uid, FAMILY.into(), "Regular".into()));
    FontDb::global().add_font(regular);
    fail_together(&mut app, &faces);
    assert!(app.ui.pending_fonts.is_empty(), "{:?}", app.ui.pending_fonts);
}

/// Try Again counts until the font fails, also when that failure says nothing.
#[test]
fn a_silent_failure_ends_what_try_again_asked() {
    if !in_own_process("dialogs::missing_fonts::host_fonts::tests::a_silent_failure_ends_what_try_again_asked") {
        return;
    }
    let [regular, _] = give_index();
    let mut app = app_for(&folder("host-silent"));
    let uid = document(&mut app, FAMILY, "Regular");
    let face = take().remove(0);
    app.host_font_failures.retried.insert((uid, FAMILY.into(), "Regular".into()));
    FontDb::global().add_font(regular);
    fail(&mut app, &face);
    assert!(app.host_font_failures.retried.is_empty());
}

#[test]
fn rows_whose_names_join_alike_have_buttons_of_their_own() {
    let [a, b] = [("Roboto", "Condensed Bold"), ("Roboto Condensed", "Bold")].map(|(family, style)| json!({"family": family, "style": style}));
    assert_ne!(retry_id(&a), retry_id(&b));
}
