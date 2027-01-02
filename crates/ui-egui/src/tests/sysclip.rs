//! The system clipboard's formats through a headless fake service (M4.57): what Copy publishes,
//! what Paste takes from other apps (bitmaps, PDF, text), the Paste menu and keyboard paste.

use std::sync::{Arc, Mutex};

use craft::platform::clipboard::{ClipboardError, CopyPart, EventClipboard, Flavor, RGBA8};
use craft_geom::Point;
use serde_json::json;
use vectorcraft_doc::{Node, NodeKind};
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::clipboard::Clipboard as InternalClipboard;
use vectorcraft_engine::cmd::clipboard::{AICB, EMF, Flavour, OBJECTS, PDF, PNG, PRIVATE, SVG, TEXT};

use crate::sysclip::{SystemPaste, UNREADABLE};
pub(crate) use crate::testing::clipboard::*;
use crate::{Services, VectorcraftApp, background};

/// How many times the app asked the fake clipboard's `has`.
pub(super) fn has_calls(board: &Arc<Mutex<Board>>) -> usize {
    board.lock().unwrap().has_calls
}

/// Another app copies `flavours` right before the app's next read of text alone.
pub(super) fn copy_before_next_text_read(board: &Arc<Mutex<Board>>, flavours: Vec<(&'static str, Vec<u8>)>) {
    let flavours = flavours.into_iter().map(|(mime, data)| Flavour { mime, data }).collect();
    board.lock().unwrap().copy_before_text_read = Some(flavours);
}

/// The other apps' formats and the text are read only when the work of a deferred read runs.
pub(super) fn defer_public_reads(board: &Arc<Mutex<Board>>) {
    board.lock().unwrap().defer_public_reads = true;
}

/// Another app opens the clipboard once the app has read its text: asking for `mimes` is then busy.
pub(super) fn busy_after_text_read(board: &Arc<Mutex<Board>>, mimes: &'static [&'static str]) {
    board.lock().unwrap().busy_after_text_read = Some(mimes);
}

/// Another app copies `flavours` right after the app's next read that gives data of type `mime`.
pub(super) fn copy_after_read_of(board: &Arc<Mutex<Board>>, mime: &'static str, flavours: Vec<(&'static str, Vec<u8>)>) {
    let flavours = flavours.into_iter().map(|(mime, data)| Flavour { mime, data }).collect();
    board.lock().unwrap().copy_after_type = Some((mime, flavours));
}

/// With `defer`, the reads the app prepares for later give what the clipboard holds as they run.
pub(super) fn defer_reads(board: &Arc<Mutex<Board>>, defer: bool) {
    board.lock().unwrap().defer_reads = defer;
}

#[test]
fn copy_publishes_pdf_to_the_service_only_with_the_preference_on() {
    let (mut app, board) = app();
    copy_rect(&mut app);
    assert_eq!(written(&board), [PRIVATE, OBJECTS, SVG, PNG, TEXT]);
    assert!(String::from_utf8_lossy(&board.lock().unwrap().flavours.iter().find(|f| f.mime == TEXT).unwrap().data).contains("<svg"));
    run(&mut app, "prefs.set", json!({"key": "copyAsPdf", "value": true}));
    run(&mut app, "edit.cut", json!({}));
    assert_eq!(written(&board), [PRIVATE, OBJECTS, SVG, PDF, PNG, TEXT]);
    assert!(board.lock().unwrap().flavours[3].data.starts_with(b"%PDF"));
    // Nothing goes through egui's text output when the service is there.
    assert!(app.clipboard_out.is_none());
}

#[test]
fn a_copy_offers_vectorcraft_and_craft_objects_first_and_pastes_its_snapshot_without_a_read() {
    let (mut app, board) = app();
    copy_rect(&mut app);
    background::wait_all(&mut app);
    assert_eq!(written(&board)[..3], [PRIVATE, OBJECTS, SVG]);
    let copied = app.session.clipboard.clone();
    board.lock().unwrap().reads.clear();
    app.adopt_system_clipboard().unwrap();
    assert_eq!(app.session.clipboard, copied);
    assert!(board.lock().unwrap().reads.is_empty(), "no read of the system clipboard");
}

#[test]
fn a_copy_from_another_vectorcraft_process_pastes_from_its_private_flavour() {
    let (mut app, board) = app();
    copy_rect(&mut app);
    background::wait_all(&mut app);
    let copied = app.session.clipboard.clone();
    // The same formats, written by another process: the snapshot is not this one's.
    let formats = board.lock().unwrap().flavours.iter().map(|f| (f.mime, f.data.clone())).collect();
    copy_elsewhere(&board, formats);
    // Read off the UI thread, as a Paste the user gives reads it.
    let make = app.adopt_system_clipboard_or_defer(true).unwrap().expect("read off the UI thread");
    let (Ok(Some(SystemPaste::Copy(copy))), _) = make() else { panic!("not a copy") };
    assert_eq!(*copy.clip, copied);
    assert!(copy.report.is_empty(), "{:?}", copy.report.dropped());
}

#[test]
fn a_copy_on_offer_that_doesnt_decode_with_nothing_else_fails_the_paste() {
    let (mut app, board) = app();
    copy_rect(&mut app);
    background::wait_all(&mut app);
    let copied = app.session.clipboard.clone();
    copy_elsewhere(&board, vec![(OBJECTS, b"not a bundle".to_vec())]);
    let make = app.adopt_system_clipboard_or_defer(true).unwrap().expect("read off the UI thread");
    assert_eq!(make().0.err().as_deref(), Some(UNREADABLE), "off the UI thread");
    assert_eq!(app.adopt_system_clipboard().err().map(|e| e.ends_with(UNREADABLE)), Some(true), "at once");
    assert_eq!(app.session.clipboard, copied);
}

/// A craft-objects copy with nothing VectorCraft can paste gives way to the SVG beside it, read off
/// the UI thread and at once.
#[test]
fn a_craft_objects_copy_with_nothing_to_paste_gives_way_to_the_svg() {
    let (mut app, board) = app();
    let empty = InternalClipboard::default().to_objects_bundle().unwrap();
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="#ff0000"/></svg>"##;
    copy_elsewhere(&board, vec![(OBJECTS, empty), (SVG, svg.as_bytes().to_vec())]);
    let make = app.adopt_system_clipboard_or_defer(true).unwrap().expect("read off the UI thread");
    let (Ok(Some(SystemPaste::Flavour(f))), _) = make() else { panic!("not the SVG") };
    assert_eq!(f.mime, SVG);
    app.adopt_system_clipboard().unwrap();
    assert!(app.session.clipboard.has_art(), "at once");
}

/// When a paste report drops tables, the status bar names them with the human-readable label "Tables".
#[test]
fn a_craft_objects_paste_names_a_table_in_words() {
    use vectorcraft_engine::cmd::clipboard::{Feature, Report};
    let (mut app, _) = app();
    let mut report = Report::default();
    report.drop_feature(Feature::Table);
    report.drop_feature(Feature::MergedCells);
    app.adopt_copy(InternalClipboard::default(), &report);
    assert_eq!(app.ui.status, "Pasted without 2 features: Tables");
    assert_eq!(crate::sysclip::feature_label(&Feature::MergedCells), "Merged cells");
}

/// A VectorCraft object part that pasted as its drawn copy is named in words, not as unknown.
#[test]
fn a_known_dropped_requirement_shows_its_label() {
    use crate::sysclip::feature_label;
    use vectorcraft_engine::cmd::clipboard::Feature;
    assert_eq!(feature_label(&Feature::Other("vectorcraft_effects".into())), "Effects");
    assert_eq!(feature_label(&Feature::Other("vectorcraft_contour_gradient".into())), "Contour gradients");
    assert_eq!(feature_label(&Feature::Other("vectorcraft_arrowhead_subpath".into())), "Arrowhead subpaths");
}

/// A feature the payload names but this version doesn't know shows its name, without control
/// characters.
#[test]
fn an_unknown_dropped_feature_shows_its_name_without_control_characters() {
    use vectorcraft_engine::cmd::clipboard::Feature;
    assert_eq!(crate::sysclip::feature_label(&Feature::Other("outer\u{7}_glow\n".into())), "Unknown feature: outer_glow");
}

/// The clipboard leaves VectorCraft's copy and the objects out of a Copy when they are over its
/// limit and writes the rest; a copy whose parts all make nothing leaves the clipboard as it was.
#[test]
fn a_copy_leaves_out_its_own_formats_over_the_clipboards_limit_and_writes_the_rest() {
    use craft::platform::clipboard::{ClipCopy, Clipboard, ClipboardLimits, MemoryClipboard, Written};
    crate::sysclip::register_formats();
    let (mut app, _) = app();
    copy_rect(&mut app);
    let clip = Arc::new(app.session.clipboard.clone());
    let mut limits = ClipboardLimits::DEFAULT;
    limits.app_bytes = 64;
    let mut cb = Clipboard::new(MemoryClipboard::default()).limits(limits);
    // The registered path format also observes this limit on Windows.
    let notes = Arc::default();
    let (parts, _) = crate::sysclip::rendered(crate::sysclip::copy_parts(&clip, true, false, cfg!(windows), &notes), &notes);
    assert_eq!(cb.copy(ClipCopy::new(parts)), Ok(Written::Written));
    let held: Vec<_> = [PRIVATE, OBJECTS, SVG, AICB, PNG, TEXT].into_iter().filter(|mime| cb.has(&[mime])).collect();
    assert_eq!(held, [SVG, PNG, TEXT]);
    assert_eq!(cb.has(&[EMF]), cfg!(windows));

    let (parts, _) = crate::sysclip::rendered(vec![CopyPart::later(SVG, || None)], &notes);
    assert_eq!(cb.copy(ClipCopy::new(parts)), Err(ClipboardError::NoFormat));
    assert!(cb.has(&[SVG, PNG, TEXT]), "the clipboard keeps the earlier copy");
}

/// Copy notes why it goes without VectorCraft's own copy and without the objects for other Craft
/// apps, once when the reason is the same, and notes nothing when it makes both.
#[test]
fn a_copy_notes_why_its_own_formats_are_left_out() {
    let (mut app, _) = app();
    copy_rect(&mut app);
    let mut clip = app.session.clipboard.clone();
    let noted = |clip: &InternalClipboard| {
        let notes = Arc::default();
        let parts = crate::sysclip::copy_parts(&Arc::new(clip.clone()), false, false, false, &notes).into_iter().take(2).collect();
        let (parts, _) = crate::sysclip::rendered(parts, &notes);
        let made: Vec<bool> = parts.iter().map(|part| matches!(part, CopyPart::Now(_))).collect();
        (made, crate::sysclip::CopyNotes::take(&notes))
    };
    assert_eq!(noted(&clip), (vec![true, true], vec![]));
    clip.shared_mask_objects = 250_001;
    let note = clip.mask_note().unwrap();
    assert_eq!(noted(&clip), (vec![false, false], vec![note]));
}

#[test]
fn craft_objects_paste_before_svg_and_give_way_to_it_when_they_dont_decode() {
    let (mut source, _) = app();
    copy_rect(&mut source);
    let objects = source.session.clipboard.to_objects_bundle().unwrap();
    for (bundle, from_objects) in [(objects, true), (b"not a bundle".to_vec(), false)] {
        let (mut app, board) = app();
        copy_elsewhere(&board, vec![(OBJECTS, bundle), (SVG, closed_paths_svg().into_bytes())]);
        // Read off the UI thread, as a Paste the user gives reads it.
        let make = app.adopt_system_clipboard_or_defer(true).unwrap().expect("read off the UI thread");
        let (read, _) = make();
        let copy = matches!(read, Ok(Some(crate::sysclip::SystemPaste::Copy(..))));
        let svg = matches!(&read, Ok(Some(crate::sysclip::SystemPaste::Flavour(f))) if f.mime == SVG);
        assert_eq!((copy, svg), (from_objects, !from_objects));
    }
}

/// Another app can take long to hand over its text, so Copy and Cut do not read it on a host whose clipboard counts its
/// changes. Without the counter they read it to tell a later copy.
#[test]
fn copy_and_cut_read_no_text_beside_a_change_counter() {
    for command in ["edit.copy", "edit.cut"] {
        for counted in [true, false] {
            let (mut app, board) = app();
            run(&mut app, "shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 40}));
            if !counted {
                app.services.clipboard_changes = None;
            }
            copy_elsewhere(&board, vec![(TEXT, b"foo".to_vec())]);
            run(&mut app, command, json!({}));
            background::wait_all(&mut app);
            let board = board.lock().unwrap();
            assert!(board.ours, "{command}: the formats are written");
            assert_eq!(board.text_reads == 0, counted, "{command}: {} reads", board.text_reads);
        }
    }
}

#[test]
fn a_direct_editor_copy_replaces_a_failed_art_copy_with_identical_system_text() {
    for next_tick in [false, true] {
        let (mut app, board) = app();
        paste_closed_paths(&mut app, &board);
        copy_elsewhere(&board, vec![(TEXT, b"foo".to_vec())]);
        refuse_writes(&board, true);
        run(&mut app, "edit.copy", json!({}));
        background::wait_all(&mut app);
        refuse_writes(&board, false);
        assert_ne!(app.written_clipboard_text().as_deref(), Some("foo"), "failed art copy substitutes its own text");
        let ctx = egui::Context::default();
        crate::sysclip::editor_copy_published(&ctx);
        if next_tick {
            app.tick(&ctx);
        } else {
            app.drop_formats_after_egui_copy(&ctx);
        }
        assert_eq!(app.written_clipboard_text().as_deref(), Some("foo"), "direct Cut owns the same text bytes");
    }
}

/// A stroke wider than the diameter of its circle loses its inner lobe when
/// trimming is on. The deferred encoder must see the choice at Copy time.
#[test]
fn ai3_clipboard_checks_the_actual_stroke_and_keeps_the_copy_time_trim_setting() {
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, NodeId};
    use vectorcraft_render::effects::stroke::{loses_inner_lobe, with_trim_inner_lobes};

    let circle = shapes::ellipse(Rect::new(-30.0, -30.0, 30.0, 30.0));
    let appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 150.0);
    assert!(loses_inner_lobe(&circle.to_bezpath(), appearance.stroke().unwrap()));
    let mut clip = InternalClipboard::default();
    clip.nodes.push(Node::path(NodeId(1), circle, appearance));
    let mut clip = Arc::new(clip);
    let rendered = |clip: &Arc<InternalClipboard>, copy_trim, worker_trim| {
        let parts = with_trim_inner_lobes(copy_trim, || crate::sysclip::copy_parts(clip, false, false, true, &Arc::default()));
        with_trim_inner_lobes(worker_trim, || {
            parts.into_iter().find_map(|part| match part {
                CopyPart::Later { mime, render } if mime == AICB => render(),
                _ => None,
            })
        })
    };
    assert!(rendered(&clip, true, false).is_none(), "a trimmed curve is not offered");
    assert!(rendered(&clip, false, true).is_some(), "an earlier copy still carries the untrimmed curve");
    Arc::make_mut(&mut clip).nodes[0].appearance.stroke_mut().unwrap().width = 1.0;
    assert!(rendered(&clip, true, true).is_some(), "a thin stroke has no lobe to trim");
}

/// Objects that share too large an opacity mask get no formats: a Copy of them empties the system
/// clipboard, so Paste does not take what another app copied before, and the status bar says why.
/// Type still offers its text.
#[test]
fn a_copy_that_shares_too_large_an_opacity_mask_offers_only_the_text_of_type() {
    let (mut app, board) = app();
    copy_rect(&mut app);
    copy_elsewhere(&board, vec![(PNG, blue_png())]);
    app.session.clipboard.shared_mask_objects = 250_001;
    let note = app.session.clipboard.mask_note().unwrap();
    app.publish_clipboard(false);
    background::wait_all(&mut app);
    assert_eq!(written(&board), Vec::<&str>::new());
    assert_eq!(app.ui.status, format!("Copied with 1 note: {note}"));
    let refused = app.run("edit.paste", json!({})).unwrap_err();
    assert!(refused.contains("would hold too many objects"), "{refused}");

    let words = run(&mut app, "text.create", json!({"x": 20, "y": 200, "text": "Words"}))["id"].clone();
    run(&mut app, "select.set", json!({"ids": [words]}));
    run(&mut app, "edit.copy", json!({}));
    app.session.clipboard.shared_mask_objects = 250_001;
    app.status("Ready");
    app.publish_clipboard(false);
    background::wait_all(&mut app);
    assert_eq!(written(&board), [TEXT]);
    assert_eq!(app.ui.status, format!("Copied with 1 note: {note}"));
}

/// When the system clipboard cannot be emptied for a Copy that has no formats, Paste takes that copy and leaves the text
/// that another app copied before. Once that app copies again, Paste takes the new text.
#[test]
fn a_copy_without_formats_is_pasted_when_the_clipboard_cannot_be_emptied() {
    let (mut app, board) = app();
    copy_rect(&mut app);
    copy_elsewhere(&board, vec![(TEXT, b"Old".to_vec())]);
    app.session.clipboard.shared_mask_objects = 250_001;
    refuse_writes(&board, true);
    app.publish_clipboard(false);
    background::wait_all(&mut app);
    refuse_writes(&board, false);
    assert_eq!(written(&board), [TEXT], "the other app's text is still there");
    let refused = app.run("edit.paste", json!({})).unwrap_err();
    assert!(refused.contains("would hold too many objects"), "{refused}");

    copy_elsewhere(&board, vec![(TEXT, b"New".to_vec())]);
    run(&mut app, "edit.paste", json!({}));
    let NodeKind::Text(text) = &pasted(&app)[0].kind else { panic!("the other app's new text") };
    assert_eq!(text.plain_text(), "New");
}

/// Where the clipboard is read only inside a paste event, type that shares too large an opacity mask
/// offers its text in place of the SVG, and the status bar says why.
#[test]
fn on_the_web_type_that_shares_too_large_an_opacity_mask_offers_its_text() {
    let sent = Arc::new(Mutex::new(Vec::<Flavor>::new()));
    let out = sent.clone();
    let clipboard = EventClipboard::new(
        || 0,
        move |flavors| {
            out.lock().unwrap().extend_from_slice(flavors);
            Ok(0)
        },
    );
    let mut app = VectorcraftApp::new(Session::new(), Services { clipboard: Some(Box::new(clipboard)), ..Default::default() });
    run(&mut app, "file.new", json!({"width": 400, "height": 300}));
    let words = run(&mut app, "text.create", json!({"x": 20, "y": 200, "text": "Words"}))["id"].clone();
    run(&mut app, "select.set", json!({"ids": [words]}));
    run(&mut app, "edit.copy", json!({}));
    app.session.clipboard.shared_mask_objects = 250_001;
    let note = app.session.clipboard.mask_note().unwrap();
    sent.lock().unwrap().clear();
    app.publish_clipboard(false);
    let sent: Vec<(String, Vec<u8>)> = sent.lock().unwrap().iter().map(|f| (f.mime.to_string(), f.data.clone())).collect();
    assert_eq!(sent, [(TEXT.to_string(), b"Words".to_vec())]);
    assert_eq!(app.ui.status, format!("Copied with 1 note: {note}"));
}

/// The status bar names how many notes a Copy's or Cut's formats have and the first of them, and
/// keeps them all, in order, for the message's hover. Without notes it keeps its message.
#[test]
fn copy_notes_are_counted_and_kept_in_order() {
    let (mut app, _) = app();
    let notes: Vec<String> = ["first", "second", "third"].map(String::from).to_vec();
    for (cut, said) in [(false, "Copied"), (true, "Cut")] {
        crate::sysclip::show_copy_notes(&mut app, cut, notes.clone());
        let status = format!("{said} with 3 notes: first");
        assert_eq!(app.ui.status, status);
        assert_eq!(app.ui.status_notes, Some((status, notes.clone())));
    }
    app.status("Ready");
    app.ui.status_notes = None;
    crate::sysclip::show_copy_notes(&mut app, false, vec![]);
    assert_eq!((app.ui.status.as_str(), &app.ui.status_notes), ("Ready", &None));
}

/// After a Copy whose formats could not be written, another app's copy of the same text the clipboard
/// held is noticed by the clipboard's change counter: Paste and a paste into text take it, not the art
/// copied here. Without a counter the text alone can't tell it.
#[test]
fn a_refused_copy_is_replaced_by_the_same_text_copied_again() {
    for (counter, paste) in [(true, "canvas"), (true, "text"), (false, "text")] {
        let (mut app, board) = app();
        copy_elsewhere(&board, vec![(TEXT, b"Old".to_vec())]);
        refuse_writes(&board, true);
        if !counter {
            app.services.clipboard_changes = None;
        }
        copy_rect(&mut app);
        background::wait_all(&mut app);
        refuse_writes(&board, false);
        let kept = app.field_paste_text().unwrap();
        assert_ne!(kept.as_deref(), Some("Old"), "nothing was copied since");

        copy_elsewhere(&board, vec![(TEXT, b"Old".to_vec())]);
        let taken = match paste {
            "canvas" => {
                run(&mut app, "edit.paste", json!({}));
                let NodeKind::Text(t) = &pasted(&app)[0].kind else { panic!("the copied art, not the clipboard's text") };
                Some(t.plain_text())
            }
            _ => app.field_paste_text().unwrap(),
        };
        assert_eq!(taken, if counter { Some("Old".to_owned()) } else { kept }, "counter {counter}, {paste}");
    }
}

/// The same copy of the older text, made after a paste has checked the change counter and before it reads the
/// clipboard's text, is noticed too: Paste and a paste into text take it, not the art copied here.
#[test]
fn a_refused_copy_is_replaced_by_the_same_text_copied_during_a_paste() {
    for paste in ["canvas", "text"] {
        let (mut app, board) = app();
        copy_elsewhere(&board, vec![(TEXT, b"Old".to_vec())]);
        refuse_writes(&board, true);
        copy_rect(&mut app);
        background::wait_all(&mut app);
        refuse_writes(&board, false);
        board.lock().unwrap().copy_before_text_read = Some(vec![Flavour { mime: TEXT, data: b"Old".to_vec() }]);
        let taken = if paste == "canvas" {
            run(&mut app, "edit.paste", json!({}));
            let NodeKind::Text(t) = &pasted(&app)[0].kind else { panic!("the copied art, not the clipboard's text") };
            t.plain_text()
        } else {
            app.field_paste_text().unwrap().unwrap()
        };
        assert!(board.lock().unwrap().copy_before_text_read.is_none(), "{paste}: the other app copied during the paste");
        assert_eq!(taken, "Old", "{paste}");
    }
}

/// After a Copy whose write emptied the clipboard and failed, a paste while another app holds the clipboard open takes
/// nothing and says why: that read does not show whether the clipboard still holds what the failed write left. The copy
/// is kept, so the same paste once the clipboard is free takes it.
#[test]
fn a_busy_clipboard_is_not_the_one_a_failed_write_emptied() {
    const BUSY: &str = "Couldn't paste from the clipboard: another app is using the clipboard. Try pasting again.";
    for paste in ["text", "canvas"] {
        let (mut app, board) = app();
        copy_elsewhere(&board, vec![(TEXT, b"Old".to_vec())]);
        fail_writes_after_emptying(&board, false);
        copy_rect(&mut app);
        background::wait_all(&mut app);
        let objects = count(&app);

        board.lock().unwrap().busy_text_probe = true;
        let error = match paste {
            "text" => app.field_paste_text().map_err(|e| format!("Couldn't paste from the clipboard: {e}")).map(drop),
            _ => app.adopt_system_clipboard(),
        };
        assert_eq!(error, Err(BUSY.to_owned()), "{paste}");

        board.lock().unwrap().busy_text_probe = false;
        match paste {
            "text" => assert!(app.field_paste_text().unwrap().is_some_and(|text| text.contains("<svg")), "the kept copy's text"),
            _ => {
                run(&mut app, "edit.paste", json!({}));
                assert_eq!(count(&app), objects + 1, "the kept copy");
            }
        }
    }
}

/// The text a paste event brought into text while another app holds the clipboard open, after a Copy whose formats could
/// not be written: the text the clipboard held when the write failed is not pasted, and the status bar says why; once
/// the clipboard is free, the copy's text takes its place. Other text is another app's copy and goes in.
#[test]
fn a_paste_event_into_text_keeps_a_failed_copy_while_the_clipboard_is_busy() {
    const BUSY: &str = "Couldn't paste from the clipboard: another app is using the clipboard. Try pasting again.";
    for delivered in ["Old", "New"] {
        let (mut app, board) = app();
        copy_elsewhere(&board, vec![(TEXT, b"Old".to_vec())]);
        refuse_writes(&board, true);
        let copied = run(&mut app, "text.create", json!({"x": 20, "y": 250, "text": "Copied"}))["id"].clone();
        run(&mut app, "select.set", json!({"ids": [copied]}));
        run(&mut app, "edit.copy", json!({}));
        background::wait_all(&mut app);
        let text = run(&mut app, "text.create", json!({"x": 20, "y": 60, "text": "Own: ", "size": 12}))["id"].as_u64().unwrap();
        let v = app.view_info();
        app.session.select_tool("type", v).unwrap();
        app.session.set_tool_option("textSelection", &json!({"id": text, "start": 5, "end": 5}));
        // A context without the framework's input stage: the paste events stay in egui's input, as for a field egui draws.
        let ctx = egui::Context::default();
        let pasted = |app: &mut VectorcraftApp| {
            let mut pasted = vec![];
            let mut out = ctx.run_ui(egui::RawInput { events: vec![egui::Event::Paste(delivered.into())], ..Default::default() }, |ui| {
                app.write_formats_before_text_input(ui.ctx());
                pasted = ui.input(|i| i.events.iter().filter_map(|e| if let egui::Event::Paste(t) = e { Some(t.clone()) } else { None }).collect());
            });
            out.textures_delta.clear();
            pasted
        };

        board.lock().unwrap().busy_text_probe = true;
        app.status("");
        let busy = if delivered == "Old" { (vec![], BUSY) } else { (vec!["New".to_owned()], "") };
        assert_eq!((pasted(&mut app), app.ui.status.as_str()), busy, "busy, {delivered}");

        board.lock().unwrap().busy_text_probe = false;
        let free = if delivered == "Old" { "Copied" } else { "New" };
        assert_eq!(pasted(&mut app), [free], "free, {delivered}");
    }
}

/// A paste key into type whose editor has the keys, while a Copy's formats are being written: the paste waits for them
/// and types their text, not the older text its event brought.
#[test]
fn a_paste_key_into_edited_type_waits_for_the_formats() {
    let (mut app, board) = app_with_worker();
    copy_elsewhere(&board, vec![(TEXT, b"Old".to_vec())]);
    let copied = run(&mut app, "text.create", json!({"x": 20, "y": 250, "text": "Copied"}))["id"].clone();
    let text = run(&mut app, "text.create", json!({"x": 20, "y": 60, "text": "Own: ", "size": 12}))["id"].as_u64().unwrap();
    let ctx = crate::testing::ui_context();
    edit_type(&mut app, &ctx, text);

    let hold = hold_worker(&mut app, "");
    app.select_tool("selection");
    run(&mut app, "select.set", json!({"ids": [copied]}));
    run(&mut app, "edit.copy", json!({}));
    assert!(app.clipboard_publishing.is_pending());
    drop(hold);
    // The raw input alone: the rest of a frame waits for the formats too, after the editor has read the paste.
    let mut raw = egui::RawInput { events: vec![egui::Event::Paste("Old".into())], ..Default::default() };
    app.raw_input(&ctx, &mut raw);
    assert_eq!(raw.events, [egui::Event::Paste("Copied".into())]);
    assert!(!app.clipboard_publishing.is_pending(), "the formats are written");
}

/// The flavour Paste reads from the system clipboard, at once or (`defer`) through the work that
/// finishes the read off the UI thread.
pub(super) fn system_read(app: &mut VectorcraftApp, defer: bool) -> Result<Option<Flavour>, String> {
    match app.adopt_system_clipboard_or_defer(defer)? {
        Some(make) => make().0.map(|f| f.map(SystemPaste::into_flavour)),
        None => Ok(None),
    }
}

/// When the clipboard changes between the original address and a usable bitmap, Paste rejects
/// the substitution. If the later copy has no bitmap, Paste keeps the captured address.
#[test]
fn a_copy_between_a_pictures_address_and_its_bitmap_pastes_nothing() {
    let url = b"https://example.com/images/cat.png".to_vec();
    let screenshot = vec![Flavour { mime: PNG, data: blue_png() }];
    let words_and_picture = vec![Flavour { mime: TEXT, data: b"New words".to_vec() }, Flavour { mime: PNG, data: blue_png() }];
    let other_address = vec![Flavour { mime: TEXT, data: b"https://example.com/dog.png".to_vec() }, Flavour { mime: PNG, data: blue_png() }];
    for counter in [true, false] {
        for (copied, text_names_picture) in [(&screenshot, false), (&words_and_picture, false), (&other_address, true)] {
            for (before_bitmap, defer) in [(true, false), (true, true), (false, false), (false, true)] {
                let (mut app, board) = app();
                if !counter {
                    app.services.clipboard_changes = None;
                }
                copy_elsewhere(&board, vec![(TEXT, url.clone()), (PNG, blue_png())]);
                {
                    let mut b = board.lock().unwrap();
                    if before_bitmap {
                        b.copy_before_bitmap_read = Some((*copied).clone());
                    } else {
                        b.copy_after_first_read = Some((*copied).clone());
                    }
                }
                let at = format!("counter {counter}, defer {defer}, before the bitmap {before_bitmap}, {} formats", copied.len());
                let result = system_read(&mut app, defer);
                if defer && !before_bitmap && !text_names_picture {
                    // The follow-up probe sees the new offer and schedules no bitmap read.
                    let address = result.expect(&at).expect("the original address");
                    assert_eq!((address.mime, address.data), (TEXT, url.clone()), "{at}");
                    continue;
                }
                let err = result.expect_err(&at);
                assert!(err.ends_with("the system clipboard changed. Try pasting again."), "{at}: {err}");
                assert!(app.session.clipboard.is_empty(), "{at}");
            }
        }
    }
    // With a counter, a copy of the same address made before the picture is asked for is a copy too.
    for defer in [false, true] {
        let (mut app, board) = app();
        copy_elsewhere(&board, vec![(TEXT, url.clone()), (PNG, blue_png())]);
        board.lock().unwrap().copy_after_first_read = Some(vec![Flavour { mime: TEXT, data: url.clone() }, Flavour { mime: PNG, data: blue_png() }]);
        let err = system_read(&mut app, defer).expect_err("the copy of the same address");
        assert!(err.ends_with("Try pasting again."), "defer {defer}: {err}");
        assert!(app.session.clipboard.is_empty(), "defer {defer}");
    }
    for defer in [false, true] {
        let (mut app, board) = app();
        copy_elsewhere(&board, vec![(TEXT, url.clone()), (PNG, blue_png())]);
        board.lock().unwrap().copy_before_bitmap_read = Some(vec![Flavour { mime: TEXT, data: b"New words".to_vec() }]);
        if let Some(flavour) = system_read(&mut app, defer).unwrap() {
            app.adopt_flavour(&flavour, None).unwrap();
        }
        app.session.execute("edit.paste", &json!({})).unwrap();
        let NodeKind::Text(text) = &pasted(&app)[0].kind else { panic!("the address should paste as text") };
        assert_eq!(text.plain_text().as_bytes(), url);
    }
    // The Paste command reports it in the status bar and pastes nothing.
    for counter in [true, false] {
        let (mut app, board) = app();
        if !counter {
            app.services.clipboard_changes = None;
        }
        copy_elsewhere(&board, vec![(TEXT, url.clone()), (PNG, blue_png())]);
        board.lock().unwrap().copy_before_bitmap_read = Some(words_and_picture.clone());
        assert!(app.run("edit.paste", json!({})).is_err(), "counter {counter}");
        assert!(app.ui.status.ends_with("Try pasting again."), "counter {counter}: {}", app.ui.status);
        assert_eq!(count(&app), 0, "counter {counter}");
    }
}

/// An earlier deferred transfer can occupy the text reader. A completed paste that only offers
/// a picture address still uses that text when no bitmap can replace it.
#[test]
fn an_address_without_a_usable_bitmap_survives_a_busy_text_probe() {
    let address = "https://example.com/cat.png";
    let mut cut_short = [3u32.to_le_bytes(), 2u32.to_le_bytes()].concat();
    cut_short.extend_from_slice(&[255; 20]);
    for defer in [false, true] {
        for bitmap in [None, Some(cut_short.clone())] {
            let (mut app, board) = app();
            app.services.clipboard_changes = None;
            let mut formats = vec![(TEXT, address.as_bytes().to_vec())];
            if let Some(bitmap) = bitmap {
                formats.push((RGBA8, bitmap));
            }
            copy_elsewhere(&board, formats);
            {
                let mut b = board.lock().unwrap();
                b.busy_text_probe = true;
                b.omit_bitmap_observation = true;
            }
            if let Some(flavour) = system_read(&mut app, defer).unwrap() {
                app.adopt_flavour(&flavour, None).unwrap();
            }
            app.session.execute("edit.paste", &json!({})).unwrap();
            let NodeKind::Text(text) = &pasted(&app)[0].kind else { panic!("the address should paste as text") };
            assert_eq!(text.plain_text(), address);
        }
    }
}

/// A paste read off the UI thread reads a picture address once when the clipboard has no bitmap
/// to take its place, and pastes the address.
#[test]
fn an_address_without_a_bitmap_is_read_once() {
    let address = b"https://example.com/cat.png";
    let (mut app, board) = app();
    app.services.clipboard_changes = None;
    copy_elsewhere(&board, vec![(TEXT, address.to_vec())]);
    let pasted = system_read(&mut app, true).unwrap().expect("the address");
    assert_eq!((pasted.mime, pasted.data), (TEXT, address.to_vec()));
    assert_eq!(board.lock().unwrap().text_reads, 1);
}

/// A queued bitmap transfer can start after a subsequent copy. Check the text only after
/// the worker returns the bitmap, and stop if that check cannot establish a match.
#[test]
fn a_queued_bitmap_checks_the_text_after_the_transfer() {
    let address = b"https://example.com/cat.png";
    for (name, copied, fail) in [
        ("unchanged", None, false),
        ("same address", Some(address.as_slice()), false),
        ("changed address", Some(b"https://example.com/dog.png".as_slice()), false),
        ("missing text", Some(b"".as_slice()), false),
        ("failed reread", None, true),
        ("missing observation", None, false),
    ] {
        let (mut app, board) = app();
        app.services.clipboard_changes = None;
        {
            let mut b = board.lock().unwrap();
            b.defer_bitmap_read = true;
            b.fail_bitmap_observation = fail;
            b.omit_bitmap_observation = name == "missing observation";
        }
        copy_elsewhere(&board, vec![(TEXT, address.to_vec()), (PNG, blue_png())]);
        let work = app.adopt_system_clipboard_or_defer(true).unwrap().expect("queued paste");
        if let Some(text) = copied {
            let mut formats = vec![(PNG, blue_png())];
            if !text.is_empty() {
                formats.push((TEXT, text.to_vec()));
            }
            copy_elsewhere(&board, formats);
        }
        let result = work().0.map(|f| f.map(SystemPaste::into_flavour));
        match name {
            "changed address" | "missing text" => {
                assert_eq!(result.unwrap_err(), crate::sysclip::ClipboardReadError::OfferChanged.to_string(), "{name}");
                assert!(app.session.clipboard.is_empty());
            }
            "failed reread" | "missing observation" => {
                assert_eq!(result.unwrap_err(), crate::sysclip::UNREADABLE);
                assert!(app.session.clipboard.is_empty());
            }
            _ => {
                assert_eq!(result.unwrap().expect("matching picture").mime, RGBA8, "{name}");
            }
        }
    }
}

/// An app that supplies the picture only when Paste asks for it moves the change counter without
/// copying anything new, so the picture still pastes.
#[test]
fn a_picture_supplied_when_asked_for_still_pastes() {
    for defer in [false, true] {
        let (mut app, board) = app();
        copy_elsewhere(&board, vec![(TEXT, b"https://example.com/cat.png".to_vec()), (PNG, blue_png())]);
        board.lock().unwrap().render_on_bitmap_read = true;
        if let Some(f) = system_read(&mut app, defer).unwrap_or_else(|e| panic!("defer {defer}: {e}")) {
            let (mime, read) = crate::sysclip::read_bitmap(f);
            app.adopt_image_read(mime, None, read).unwrap();
        }
        app.session.execute("edit.paste", &json!({})).unwrap();
        assert!(matches!(pasted(&app)[0].kind, NodeKind::Image(_)), "defer {defer}: {:?}", pasted(&app)[0].kind);
    }
    // Through the Paste command too.
    let (mut app, board) = app();
    copy_elsewhere(&board, vec![(TEXT, b"https://example.com/cat.png".to_vec()), (PNG, blue_png())]);
    board.lock().unwrap().render_on_bitmap_read = true;
    run(&mut app, "edit.paste", json!({}));
    assert!(matches!(pasted(&app)[0].kind, NodeKind::Image(_)), "{:?}", pasted(&app)[0].kind);
}

/// An invalid paste parameter is refused before the internal clipboard is replaced. The next paste
/// still takes what the other app copied.
#[test]
fn a_refused_paste_leaves_the_internal_clipboard() {
    let (mut app, board) = app();
    copy_elsewhere(&board, vec![(PNG, blue_png())]);
    for cmd in ["edit.paste", "edit.pasteWithoutFormatting"] {
        for (params, named) in [
            (json!({"center": [1, 2, 3]}), "`center` must be [x, y]"),
            (json!({"artboardsAt": "here"}), "`artboardsAt` must be [x, y]"),
            (json!({"dx": "7"}), "`dx` must be a number"),
            (json!({"dy": "7"}), "`dy` must be a number"),
        ] {
            let error = app.run(cmd, params.clone()).unwrap_err();
            assert!(error.starts_with(&format!("invalid parameters for `{cmd}`:")), "{cmd} {params}: {error}");
            assert!(error.contains(named), "{cmd} {params}: {error}");
            assert!(app.session.clipboard.is_empty(), "{cmd} {params}");
        }
    }
    for cmd in ["edit.paste", "edit.pasteWithoutFormatting", "edit.pasteInFront", "edit.pasteInBack", "edit.pasteInPlace", "edit.pasteOnAllArtboards"]
    {
        for (params, named) in [
            (json!({"swatchConflict": "replace"}), "swatchConflict must be \"merge\" or \"add\""),
            (json!({"profileMismatch": "replace"}), "`profileMismatch` must be one of"),
        ] {
            let error = app.run(cmd, params.clone()).unwrap_err();
            assert!(error.contains(named), "{cmd} {params}: {error}");
            assert!(app.session.clipboard.is_empty(), "{cmd} {params}");
        }
    }
    run(&mut app, "edit.paste", json!({}));
    assert!(matches!(pasted(&app)[0].kind, NodeKind::Image(_)), "{:?}", pasted(&app)[0].kind);
}

#[test]
fn a_replayed_paste_accepts_centers_from_saved_steps() {
    for center in [json!([80, 90, 3]), json!(null)] {
        let (mut app, board) = app();
        copy_elsewhere(&board, vec![(PNG, blue_png())]);
        app.replay("edit.paste", json!({"center": center})).unwrap();
        assert!(matches!(pasted(&app)[0].kind, NodeKind::Image(_)));
    }
}

/// Without a view to center on, what another app copied is centered on the first artboard.
#[test]
fn a_copy_adopted_without_a_view_is_centered_on_the_artboard() {
    let (mut app, _) = app();
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg"><rect width="10" height="20"/></svg>"#.to_vec();
    app.adopt_flavour(&Flavour { mime: SVG, data: svg }, None).unwrap();
    app.session.execute("edit.pasteInPlace", &json!({})).unwrap();
    let art = pasted(&app)[0].geometric_bounds().unwrap().center();
    let artboard = app.session.active().unwrap().doc.artboards[0].rect.center();
    assert!(art.distance(artboard) < 1e-6, "{art:?} {artboard:?}");
}

/// A paste whose bitmap is read off the UI thread takes the pixels the clipboard gives as they are:
/// it encodes them once for the document and decodes nothing, before or after the paste.
#[test]
fn a_bitmap_read_off_the_ui_thread_is_not_decoded_again() {
    let (mut app, board) = app();
    let img = image::RgbaImage::from_fn(3, 2, |x, y| image::Rgba([(x * 80) as u8, (y * 120) as u8, 200, 255 - x as u8]));
    let mut png = vec![];
    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    copy_elsewhere(&board, vec![(TEXT, b"https://example.com/images/cat.png".to_vec()), (PNG, png)]);
    let make = app.adopt_system_clipboard_or_defer(true).unwrap().expect("the picture is read later");
    let before = vectorcraft_doc::decode::decodes();
    let (mime, read) = crate::sysclip::read_bitmap(make().0.unwrap().expect("a picture").into_flavour());
    app.adopt_image_read(mime, Some([250.0, 180.0]), read).unwrap();
    // The paste the read was for, of the internal clipboard the read loaded.
    app.session.execute("edit.paste", &json!({})).unwrap();
    assert_eq!(vectorcraft_doc::decode::decodes() - before, 0, "the pixels were decoded again");
    let NodeKind::Image(im) = &pasted(&app)[0].kind else { panic!("not an image: {:?}", pasted(&app)[0].kind) };
    assert_eq!((im.width, im.height), (3, 2));
    let blob = &app.session.active().unwrap().doc.images[&im.key];
    assert_eq!(image::load_from_memory(&blob.bytes).unwrap().to_rgba8(), img, "the document keeps the copied pixels");
    // The first draw paints the image from the pixels the read kept.
    let center = im.xf * Point::new(1.5, 1.0);
    let decodes = vectorcraft_render::image_decodes();
    let doc = &app.session.active().unwrap().doc;
    let opts = vectorcraft_render::RenderOptions::default();
    let r = vectorcraft_render::Renderer::new().render(doc, 800, 800, craft_geom::Affine::IDENTITY, &opts);
    assert_eq!(vectorcraft_render::image_decodes(), decodes, "the first draw decoded the pasted image");
    assert!(r.pixel(center.x as u32, center.y as u32)[3] > 0, "the pasted image is drawn at {center:?}");
}

/// A raw bitmap read off the UI thread whose pixels don't fill its size is not taken: the text
/// beside it is pasted instead.
#[test]
fn a_cut_short_bitmap_read_off_the_ui_thread_gives_way_to_its_text() {
    let (mut app, board) = app();
    assert!(RGBA8.starts_with("image/"), "the fake clipboard finds a raw bitmap as any bitmap");
    // 3 by 2 pixels need 24 bytes after the header; 20 are there.
    let mut raw = [3u32.to_le_bytes(), 2u32.to_le_bytes()].concat();
    raw.extend_from_slice(&[255; 20]);
    copy_elsewhere(&board, vec![(TEXT, b"https://example.com/images/cat.png".to_vec()), (RGBA8, raw.clone())]);
    let make = app.adopt_system_clipboard_or_defer(true).unwrap().expect("the picture is read later");
    let f = make().0.unwrap().expect("the text").into_flavour();
    assert_eq!((f.mime, f.data.as_slice()), (TEXT, &b"https://example.com/images/cat.png"[..]));
    // With no text beside it, the bitmap is read and its error reported, not dropped.
    copy_elsewhere(&board, vec![(RGBA8, raw)]);
    let make = app.adopt_system_clipboard_or_defer(true).unwrap().expect("the picture is read later");
    let (_, read) = crate::sysclip::read_bitmap(make().0.unwrap().expect("the bitmap").into_flavour());
    assert_eq!(read.err().as_deref(), Some("the copied bitmap is cut short"));
}

/// A raw bitmap read off the UI thread with no width or no height is not taken: the text beside
/// it is pasted instead.
#[test]
fn an_empty_bitmap_read_off_the_ui_thread_gives_way_to_its_text() {
    let (mut app, board) = app();
    for (w, h) in [(0u32, 2u32), (3, 0)] {
        let raw = [w.to_le_bytes(), h.to_le_bytes()].concat();
        copy_elsewhere(&board, vec![(TEXT, b"https://example.com/images/cat.png".to_vec()), (RGBA8, raw)]);
        let make = app.adopt_system_clipboard_or_defer(true).unwrap().expect("the picture is read later");
        let f = make().0.unwrap().expect("the text").into_flavour();
        assert_eq!((f.mime, f.data.as_slice()), (TEXT, &b"https://example.com/images/cat.png"[..]), "{w} by {h}");
    }
}

/// A raw bitmap read off the UI thread with bytes past its pixels pastes its pixels.
#[test]
fn a_padded_bitmap_read_off_the_ui_thread_pastes_its_pixels() {
    let (mut app, board) = app();
    // 3 by 2 pixels need 24 bytes after the header; 28 are there.
    let mut raw = [3u32.to_le_bytes(), 2u32.to_le_bytes()].concat();
    raw.extend_from_slice(&[255; 28]);
    copy_elsewhere(&board, vec![(TEXT, b"https://example.com/images/cat.png".to_vec()), (RGBA8, raw)]);
    let make = app.adopt_system_clipboard_or_defer(true).unwrap().expect("the picture is read later");
    let (mime, read) = crate::sysclip::read_bitmap(make().0.unwrap().expect("the bitmap").into_flavour());
    app.adopt_image_read(mime, Some([250.0, 180.0]), read).unwrap();
    app.session.execute("edit.paste", &json!({})).unwrap();
    let NodeKind::Image(im) = &pasted(&app)[0].kind else { panic!("not an image: {:?}", pasted(&app)[0].kind) };
    assert_eq!((im.width, im.height), (3, 2));
}

#[test]
fn on_the_web_a_picture_the_host_read_from_a_paste_pastes() {
    // The web: the page's paste event carries the picture, egui's Paste event no text.
    let mut app = web_app();
    run(&mut app, "file.new", json!({"width": 400, "height": 300}));
    let v = app.view_mut().unwrap();
    (v.center, v.fitted) = (Point::new(250.0, 180.0), true);
    let ctx = crate::testing::ui_context();
    host_paste(&mut app, &ctx, Flavour { mime: PNG, data: blue_png() }, egui::Modifiers::COMMAND);
    let n = &pasted(&app)[0];
    let NodeKind::Image(im) = &n.kind else { panic!("not an image: {:?}", n.kind) };
    assert!(im.link.is_none() && (im.width, im.height) == (4, 2));
    assert!((n.geometric_bounds().unwrap().center() - Point::new(250.0, 180.0)).hypot() < 1e-6);
    // Cmd+Shift+V held: Paste in Place, where the picture was put (the view's centre) again.
    host_paste(&mut app, &ctx, Flavour { mime: PNG, data: blue_png() }, egui::Modifiers::COMMAND | egui::Modifiers::SHIFT);
    assert_eq!(count(&app), 2);
    // A picture that isn't one pastes nothing, the stale internal clipboard neither.
    host_paste(&mut app, &ctx, Flavour { mime: PNG, data: b"not a picture".to_vec() }, egui::Modifiers::COMMAND);
    assert_eq!(count(&app), 2);
    assert!(app.ui.status.starts_with("Couldn't paste"), "{}", app.ui.status);
    // A copied SVG file pastes as art.
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><rect width="10" height="10"/></svg>"#;
    host_paste(&mut app, &ctx, Flavour { mime: SVG, data: svg.as_bytes().to_vec() }, egui::Modifiers::COMMAND);
    assert!(matches!(pasted(&app)[0].kind, NodeKind::Path { .. }));
}

#[test]
fn on_the_web_a_paste_under_the_home_screen_leaves_the_covered_document_alone() {
    let mut app = web_app();
    run(&mut app, "file.new", json!({"width": 400, "height": 300}));
    run(&mut app, "app.home", json!({}));
    let ctx = crate::testing::ui_context();
    host_paste(&mut app, &ctx, Flavour { mime: PNG, data: blue_png() }, egui::Modifiers::COMMAND);
    assert_eq!(count(&app), 0, "nothing is pasted into the covered document");
    assert!(app.ui.home.is_some(), "the Home screen stays");
    // Back on the document, the same paste goes in.
    app.ui.home = None;
    host_paste(&mut app, &ctx, Flavour { mime: PNG, data: blue_png() }, egui::Modifiers::COMMAND);
    assert_eq!(count(&app), 1);
}

/// Pastes `f` as a web page does that reads its file at once.
pub(super) fn host_paste(app: &mut VectorcraftApp, ctx: &egui::Context, f: Flavour, held: egui::Modifiers) {
    app.note_paste_origin(ctx);
    app.paste_from_host(ctx, f, held, VectorcraftApp::paste_origin(ctx));
}

/// A picture pasted on the Home screen, with or without a document behind it, whose file is read once a document shows
/// pastes nothing: not into a document opened meanwhile, nor into the one the Home screen covered.
#[test]
fn on_the_web_a_paste_on_the_home_screen_read_later_pastes_nothing() {
    for covered in [false, true] {
        for opened in [false, true] {
            if !covered && !opened {
                continue;
            }
            let mut app = web_app();
            if covered {
                run(&mut app, "file.new", json!({"width": 400, "height": 300}));
            }
            run(&mut app, "app.home", json!({}));
            let ctx = crate::testing::ui_context();
            app.note_paste_origin(&ctx);
            let origin = VectorcraftApp::paste_origin(&ctx);
            if opened {
                run(&mut app, "file.new", json!({"width": 200, "height": 200}));
            }
            app.ui.home = None;
            app.paste_from_host(&ctx, Flavour { mime: PNG, data: blue_png() }, egui::Modifiers::COMMAND, origin);
            assert_eq!(count(&app), 0, "covered {covered}, opened {opened}");
        }
    }
}

/// A picture pasted in one document whose file is read once another document shows pastes nothing there, and the status
/// bar says so. Back in its own document, a late paste goes in.
#[test]
fn on_the_web_a_paste_read_after_another_document_shows_pastes_nothing_in_it() {
    let mut app = web_app();
    run(&mut app, "file.new", json!({"width": 400, "height": 300}));
    let ctx = crate::testing::ui_context();
    app.note_paste_origin(&ctx);
    let origin = VectorcraftApp::paste_origin(&ctx);
    run(&mut app, "file.new", json!({"width": 200, "height": 200}));
    let picture = || Flavour { mime: PNG, data: blue_png() };
    app.paste_from_host(&ctx, picture(), egui::Modifiers::COMMAND, origin);
    assert_eq!(count(&app), 0);
    assert_eq!(app.ui.status, "Couldn't paste: the document it was pasted in is no longer shown");
    app.session.set_active(0);
    app.paste_from_host(&ctx, picture(), egui::Modifiers::COMMAND, origin);
    assert_eq!(count(&app), 1);
}

/// A picture pasted while type is edited is not for the canvas, also when the edit ended before the page read the
/// file. A paste that comes after the edit goes in.
#[test]
fn on_the_web_a_paste_into_edited_type_read_after_the_edit_pastes_nothing() {
    let mut app = web_app();
    run(&mut app, "file.new", json!({"width": 400, "height": 300}));
    let text = run(&mut app, "text.create", json!({"x": 20, "y": 60, "text": "Type", "size": 12}))["id"].as_u64().unwrap();
    let ctx = crate::testing::ui_context();
    let view = app.view_info();
    app.session.select_tool("type", view).unwrap();
    app.session.set_tool_option("textSelection", &json!({"id": text, "start": 1, "end": 1}));
    assert!(app.session.tool_wants_text());
    app.note_paste_origin(&ctx);
    let origin = VectorcraftApp::paste_origin(&ctx);
    app.session.select_tool("selection", view).unwrap();
    assert!(!app.session.tool_wants_text());

    let picture = || Flavour { mime: PNG, data: blue_png() };
    app.paste_from_host(&ctx, picture(), egui::Modifiers::COMMAND, origin);
    assert_eq!(count(&app), 1, "only the type is there");
    host_paste(&mut app, &ctx, picture(), egui::Modifiers::COMMAND);
    assert_eq!(count(&app), 2);
}
