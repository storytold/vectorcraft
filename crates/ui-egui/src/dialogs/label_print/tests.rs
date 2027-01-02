//! Tests for File › Print Label…: opened from the menu, driven through the dialog host by field key.

use std::io::Read as _;
use std::net::{TcpListener, TcpStream};

use craft::ui::dialog::DialogHost;
use vectorcraft_engine::Session;

use super::*;

/// One app frame: the pumps run and the dialogs draw.
fn frame(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx().clone().unwrap();
    crate::testing::app_frame(app, &ctx, egui::RawInput::default());
}

fn with<R>(app: &VectorcraftApp, f: impl FnOnce(&mut DialogHost) -> R) -> R {
    app.dialogs().unwrap().with(f)
}

/// Sets `key` without a frame, as one of several fields of a request.
fn put(app: &VectorcraftApp, key: &str, value: Value) {
    let ctx = app.ui_ctx().clone().unwrap();
    with(app, |h| h.set_json_field(&ctx, dialog_id(KIND), key, value)).unwrap();
}

fn set(app: &mut VectorcraftApp, key: &str, value: Value) {
    put(app, key, value);
    frame(app);
}

fn fields(app: &VectorcraftApp) -> DialogFields {
    fields_of(app).expect("Print Label is open")
}

fn reply(app: &VectorcraftApp, key: &str) -> Value {
    match fields(app).get(key) {
        Some(FieldValue::Json(v)) => v.clone(),
        other => panic!("{key} is {other:?}"),
    }
}

/// Confirms (Done) or cancels the dialog and lets the app follow.
fn end(app: &mut VectorcraftApp, confirmed: bool) {
    let ctx = app.ui_ctx().clone().unwrap();
    with(app, |h| {
        if confirmed {
            h.confirm_by_id(&ctx, dialog_id(KIND));
        } else {
            h.cancel_by_id(&ctx, dialog_id(KIND));
        }
    });
    frame(app);
    frame(app);
}

fn reopen(app: &mut VectorcraftApp) {
    crate::menus::invoke(app, "ui.labelPrintDialog", json!({}));
    frame(app);
}

/// A page of 72 × 72 pt with a square on it, selected, and Print Label opened from the File menu.
fn opened() -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 72, "height": 72})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 36, "height": 18})).unwrap();
    reopen(&mut app);
    app
}

/// The job that Dry Run describes for the dialog's fields, as the printer gets it.
fn job(app: &mut VectorcraftApp) -> Vec<u8> {
    let mut p = params(&fields(app));
    p["data"] = json!(true);
    let dry = app.run("labelPrint.dryRun", p).unwrap();
    vectorcraft_format::base64_decode(dry["dataBase64"].as_str().unwrap()).unwrap()
}

/// The connection the running send makes to `listener`. A send that ends without connecting fails
/// the test with its result instead of leaving it waiting.
fn accept_send(app: &VectorcraftApp, listener: &TcpListener) -> TcpStream {
    listener.set_nonblocking(true).unwrap();
    let accept = || match listener.accept() {
        Ok((printer, _)) => {
            printer.set_nonblocking(false).unwrap();
            Some(printer)
        }
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => None,
        Err(e) => panic!("{e}"),
    };
    let mut printer = None;
    vectorcraft_testkit::wait_until("the send to connect or to end", || {
        printer = accept();
        let sending = app.label_print.open.as_ref().and_then(|o| o.sending.as_ref());
        printer.is_some() || sending.is_none_or(|s| s.thread.as_ref().is_none_or(std::thread::JoinHandle::is_finished))
    });
    printer.or_else(accept).unwrap_or_else(|| panic!("no send connected: {:?}", fields(app).get(SENT)))
}

/// A printer at the dialog's address.
fn listening(app: &mut VectorcraftApp) -> TcpListener {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    set(app, "address", json!(listener.local_addr().unwrap().to_string()));
    listener
}

/// Settings whose job is larger than the system holds for a printer that reads nothing, so that a
/// send of it is still running.
fn large_job(app: &mut VectorcraftApp) {
    for (key, value) in
        [("language", json!("escpos")), ("dpi", json!(300.0)), ("width", json!(100.0)), ("length", json!(100.0)), ("copies", json!(150))]
    {
        put(app, key, value);
    }
    frame(app);
}

/// Waits for the send of a dialog that has closed to end, and lets the app read its result.
fn wait_for_closing(app: &mut VectorcraftApp) {
    let thread = app.label_print.closing.as_mut().and_then(|s| s.thread.take());
    thread.expect("a send that is ending").join().unwrap();
    frame(app);
    assert!(app.label_print.closing.is_none());
}

fn sends(app: &VectorcraftApp) -> bool {
    app.label_print.open.as_ref().is_some_and(|o| o.sending.is_some())
}

#[test]
fn the_preview_follows_the_fields_the_selection_and_the_document() {
    let mut app = opened();
    let size = |app: &VectorcraftApp| (reply(app, PREVIEW)["width"].clone(), reply(app, PREVIEW)["length"].clone());
    assert_eq!(size(&app), (json!(400), json!(400)));
    set(&mut app, "width", json!(25.0));
    assert_eq!(size(&app), (json!(200), json!(200)));
    // The selection is twice as wide as it is high.
    set(&mut app, "source", json!("selection"));
    assert_eq!(size(&app).0, 200);
    let length = size(&app).1.as_u64().unwrap();
    assert!((95..110).contains(&length), "{length}");
    app.run("select.none", json!({})).unwrap();
    frame(&mut app);
    assert!(fields(&app).text(ERROR).is_some(), "nothing is selected");
    assert!(fields(&app).get(PREVIEW).is_none());
    set(&mut app, "source", json!("artboard"));
    assert!(fields(&app).text(ERROR).is_none());
    // An edit changes the dots, and a page without art is shown as blank.
    let picture = |app: &VectorcraftApp| app.label_print.open.as_ref().unwrap().shown.lock().unwrap().picture.clone().unwrap();
    let before = picture(&app);
    app.run("select.all", json!({})).unwrap();
    app.run("edit.clear", json!({})).unwrap();
    frame(&mut app);
    let after = picture(&app);
    assert!(after.0 > before.0, "the picture has a new number");
    assert!(before.1.pixels.contains(&Color32::BLACK));
    assert!(!after.1.pixels.is_empty() && after.1.pixels.iter().all(|p| *p == Color32::WHITE));
    assert_eq!(reply(&app, PREVIEW)["blank"], true);
}

#[test]
fn a_refused_setting_is_shown_and_rows_follow_the_language() {
    let mut app = opened();
    let shown = |app: &VectorcraftApp, key: &str| {
        let open = app.label_print.open.as_ref().unwrap();
        rows(&open.shown, &fields(app)).iter().find(|r| r.key == key).unwrap_or_else(|| panic!("a {key} row")).shown
    };
    set(&mut app, "size", json!("actual"));
    set(&mut app, "width", json!(20.0));
    assert!(fields(&app).text(ERROR).is_some_and(|e| e.contains("does not fit")), "{:?}", fields(&app).text(ERROR));
    assert!(app.run("ui.labelPrintDryRun", json!({})).is_err());
    set(&mut app, "width", json!(50.0));
    assert_eq!(fields(&app).text(ERROR), None);

    for (key, value) in [("darkness", json!(9)), ("stock", json!("gap"))] {
        set(&mut app, key, value);
    }
    for (language, darkness, stock, gap) in [("tspl", true, true, true), ("zpl", true, true, false), ("escpos", false, false, false)] {
        set(&mut app, "language", json!(language));
        let rows = (shown(&app, "darkness"), shown(&app, "stock"), shown(&app, "gap"));
        assert_eq!(rows, (darkness, stock, gap), "{language}");
        // A setting whose row is hidden is not sent to the engine.
        let p = params(&fields(&app));
        assert_eq!((p.get("darkness").is_some(), p.get("stock").is_some(), p.get("gap").is_some()), rows, "{language}: {p}");
        assert_eq!(fields(&app).text(ERROR), None, "{language}");
    }
}

#[test]
fn print_label_sends_the_dry_run_s_job_and_remembers_the_printer() {
    let mut app = opened();
    let before = Arc::clone(&app.session.active().unwrap().doc);
    let listener = listening(&mut app);
    set(&mut app, "dpi", json!(300.0));
    let expected = job(&mut app);
    send_pressed(&mut app);
    let mut printer = accept_send(&app, &listener);
    let mut got = Vec::new();
    printer.read_to_end(&mut got).unwrap();
    drop(printer);
    assert_eq!(got, expected);
    wait_for_send(&mut app);
    frame(&mut app);
    assert!(!sends(&app));
    assert!(fields(&app).get(SENDING).is_none());
    let address = listener.local_addr().unwrap().to_string();
    assert_eq!(reply(&app, SENT), json!({"ok": true, "to": address, "bytes": expected.len(), "confirmed": true}));
    // The printer is kept on this computer and not in the document.
    assert!(Arc::ptr_eq(&before, &app.session.active().unwrap().doc));
    assert_eq!(app.ui.label_print["printers"][0]["address"], json!(address));
    assert_eq!(fields(&app).text("printer"), Some(&*format!("network:{address}")));
    end(&mut app, true);
    reopen(&mut app);
    assert_eq!((fields(&app).text("address"), fields(&app).number("dpi")), (Some(&*address), Some(300.0)));
}

#[test]
fn print_label_sends_the_label_shown_when_a_linked_file_has_changed_since() {
    let dir = vectorcraft_testkit::TempDir::new("label-linked-file");
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    // The document holds only the preview of its linked picture, so each drawing reads the file.
    let source = crate::dialogs::tests_print::reopen_linked_print_preview(&mut app, &dir);
    reopen(&mut app);
    let listener = listening(&mut app);
    let shown = job(&mut app);
    // The dark picture becomes white but for its left half.
    let halves = image::RgbaImage::from_fn(600, 300, |x, _| image::Rgba(if x < 300 { [180, 20, 40, 255] } else { [255; 4] }));
    halves.save(&source).unwrap();
    assert_ne!(job(&mut app), shown, "a label drawn now has other dots");
    send_pressed(&mut app);
    let mut printer = accept_send(&app, &listener);
    let mut got = Vec::new();
    printer.read_to_end(&mut got).unwrap();
    drop(printer);
    assert!(got == shown, "the label sent is not the one shown");
    wait_for_send(&mut app);
}

#[test]
fn choosing_a_printer_loads_its_settings_but_for_the_fields_named_with_it() {
    let mut app = opened();
    app.ui.label_print = json!({"printers": [
        {"id": "network:10.0.0.5", "connection": "network", "address": "10.0.0.5", "language": "zpl", "dpi": 300.0, "width": 100.0, "length": 50.0},
        {"id": "serial:COM3", "connection": "serial", "serialPort": "COM3", "baud": 9600, "flow": "none", "language": "escpos", "dpi": 203.0, "width": 48.0},
    ]});
    end(&mut app, false);
    reopen(&mut app);
    set(&mut app, "printer", json!("network:10.0.0.5"));
    let f = fields(&app);
    assert_eq!(
        (f.text("address"), f.text("language"), f.number("dpi"), f.number("length")),
        (Some("10.0.0.5"), Some("zpl"), Some(300.0), Some(50.0))
    );
    // The width comes with the printer in one request, so it stays; a length that the printer has
    // not is unset.
    put(&app, "printer", json!("serial:COM3"));
    put(&app, "width", json!(40.0));
    frame(&mut app);
    let f = fields(&app);
    assert_eq!((f.text("connection"), f.text("serialPort"), f.int("baud"), f.text("flow")), (Some("serial"), Some("COM3"), Some(9600), Some("none")));
    assert_eq!((f.text("language"), f.number("width"), f.number("length")), (Some("escpos"), Some(40.0), None));
    // Another address is another printer.
    set(&mut app, "connection", json!("network"));
    assert_eq!(fields(&app).text("printer"), Some(NEW));
    assert_eq!(fields(&app).text("language"), Some("escpos"));
}

#[test]
fn only_the_printers_used_last_are_remembered() {
    let mut app = opened();
    for n in 0..=MAX_PRINTERS {
        set(&mut app, "address", json!(format!("10.0.0.{n}")));
        let fields = fields(&app);
        remember(&mut app, &fields, true);
    }
    // The first one again: it moves up and is not listed twice.
    set(&mut app, "address", json!("10.0.0.5"));
    let fields = fields(&app);
    remember(&mut app, &fields, true);
    let ids: Vec<String> = printer_names(&app).into_iter().map(|(_, name)| name).collect();
    assert_eq!(ids.len(), MAX_PRINTERS);
    assert_eq!(ids[..2], ["10.0.0.5", &*format!("10.0.0.{MAX_PRINTERS}")]);
    assert!(!ids.contains(&"10.0.0.0".to_string()), "{ids:?}");
    assert_eq!(ids.iter().filter(|id| *id == "10.0.0.5").count(), 1);
}

#[test]
fn a_press_by_automation_sends_nothing() {
    let mut app = opened();
    let listener = listening(&mut app);
    // As while a control or MCP request is answered.
    app.ui.answering_control = true;
    send_pressed(&mut app);
    app.ui.answering_control = false;
    assert!(!sends(&app), "nothing was started");
    assert_eq!(reply(&app, SENT)["message"], SEND_BY_PERSON);
    listener.set_nonblocking(true).unwrap();
    assert_eq!(listener.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
    assert!(app.ui.label_print.is_null(), "no printer is remembered");
    // What the dialog shows of a send cannot be made up.
    let ctx = app.ui_ctx().clone().unwrap();
    for key in [SENDING, SENT, PREVIEW, ERROR, TRANSCRIPT] {
        let refused = with(&app, |h| h.set_json_field(&ctx, dialog_id(KIND), key, json!({"ok": true})));
        assert!(refused.is_err(), "{key}: {refused:?}");
    }
    // No command sends a label either.
    let ids: Vec<&str> = vectorcraft_engine::command_specs().iter().map(|c| c.id).filter(|id| id.starts_with("labelPrint.")).collect();
    assert_eq!(ids, ["labelPrint.preview", "labelPrint.dryRun"]);
}

#[test]
fn automation_does_not_change_where_the_next_label_is_sent() {
    // Done and Dry Run by automation, after an address of its own, with and without a printer that
    // the person used before.
    let destination = |app: &VectorcraftApp| DESTINATION_KEYS.map(|key| app.ui.label_print["last"].get(key).cloned());
    let other_address = vec![("address", json!("10.9.9.9"))];
    let other_port = vec![("connection", json!("serial")), ("serialPort", json!("COM9")), ("baud", json!(9600)), ("flow", json!("none"))];
    for (before, done, entered) in
        [(None, false, &other_address), (None, true, &other_port), (Some("10.0.0.5"), false, &other_port), (Some("10.0.0.5"), true, &other_address)]
    {
        let mut app = opened();
        if let Some(address) = before {
            set(&mut app, "address", json!(address));
            end(&mut app, true);
            reopen(&mut app);
        }
        let kept = destination(&app);
        assert_eq!(kept[1], before.map(Value::from));
        app.ui.answering_control = true;
        for (key, value) in entered {
            // A frame after each, since a row takes a value only once it is shown.
            set(&mut app, key, value.clone());
        }
        put(&app, "width", json!(40.0));
        if done {
            end(&mut app, true);
        } else {
            app.run("ui.labelPrintDryRun", json!({})).unwrap();
        }
        app.ui.answering_control = false;
        assert_eq!(destination(&app), kept, "done: {done}, before: {before:?}");
        assert_eq!(app.ui.label_print["last"]["width"], 40.0, "the other settings are remembered");
    }
}

#[test]
fn a_missing_address_and_a_printer_that_is_off_are_reported() {
    let mut app = opened();
    send_pressed(&mut app);
    assert!(!sends(&app));
    assert_eq!(reply(&app, SENT), json!({"ok": false, "message": "enter the printer's network address"}));
    drop(listening(&mut app));
    send_pressed(&mut app);
    wait_for_send(&mut app);
    frame(&mut app);
    let refused = reply(&app, SENT);
    assert_eq!((&refused["ok"], &refused["started"], &refused["sent"]), (&json!(false), &json!(false), &json!(0)));
    assert!(refused["message"].as_str().is_some_and(|m| m.starts_with("could not connect to the printer")), "{refused}");
}

#[test]
fn a_running_send_can_be_canceled_and_keeps_the_dialog_open() {
    let mut app = opened();
    large_job(&mut app);
    let listener = listening(&mut app);
    send_pressed(&mut app);
    let mut printer = accept_send(&app, &listener);
    let mut start = [0u8; 2];
    printer.read_exact(&mut start).expect("the send began");
    assert_eq!(start, [0x1B, 0x40]);
    // Done and opening Print Label again leave the send alone.
    end(&mut app, true);
    reopen(&mut app);
    assert!(is_open(&app) && sends(&app));
    let control = Arc::clone(&app.label_print.open.as_ref().unwrap().sending.as_ref().unwrap().control);
    assert!(!control.canceled());
    // Cancel is for automation too.
    app.ui.answering_control = true;
    send_pressed(&mut app);
    app.ui.answering_control = false;
    assert!(control.canceled());
    let mut rest = Vec::new();
    printer.read_to_end(&mut rest).unwrap();
    drop(printer);
    wait_for_send(&mut app);
    frame(&mut app);
    let canceled = reply(&app, SENT);
    assert_eq!((&canceled["ok"], &canceled["message"]), (&json!(false), &json!("sending was canceled")));
    assert!(canceled["sent"].as_u64() < canceled["total"].as_u64(), "{canceled}");
    assert!(rest.ends_with(&[0x1B, 0x40]), "the printer is told to drop what it holds");
}

#[test]
fn closing_the_dialog_cancels_the_send_and_a_new_one_waits_for_it() {
    let mut app = opened();
    large_job(&mut app);
    let listener = listening(&mut app);
    send_pressed(&mut app);
    let mut printer = accept_send(&app, &listener);
    let control = Arc::clone(&app.label_print.open.as_ref().unwrap().sending.as_ref().unwrap().control);
    printer.read_exact(&mut [0]).expect("the send began");
    end(&mut app, false);
    assert!(!is_open(&app));
    assert!(control.canceled());
    assert_eq!(app.ui.status, "Closing Print Label canceled the label that was being sent.");
    std::io::copy(&mut printer, &mut std::io::sink()).unwrap();
    drop(printer);
    // Without a frame, which would show the message and take it out of the queue.
    let thread = app.label_print.closing.as_mut().and_then(|s| s.thread.take());
    thread.expect("a send that is ending").join().unwrap();
    app.session.take_toasts();
    follow_closing(&mut app);
    assert!(app.label_print.closing.is_none());
    let messages = |app: &mut VectorcraftApp| app.session.take_toasts().into_iter().map(|t| t.message).collect::<Vec<_>>();
    let part = format!("{}: {PART_RECEIVED}", listener.local_addr().unwrap());
    assert_eq!(app.ui.status, part, "a receipt printer has printed what it got");
    assert_eq!(messages(&mut app), [&*part], "also when the status bar is hidden");
    // A send that is still ending, for as long as the test says.
    let ending = |app: &mut VectorcraftApp| {
        let (tell, done) = mpsc::channel();
        app.label_print.closing = Some(Sending { control: Arc::default(), to: "10.0.0.5".into(), done, thread: None });
        tell
    };
    // A label that was canceled before anything went out needs no message.
    let tell = ending(&mut app);
    tell.send(Err(SendError::Canceled.to_string())).unwrap();
    follow_closing(&mut app);
    assert!(app.label_print.closing.is_none());
    assert_eq!(app.ui.status, part);
    assert!(messages(&mut app).is_empty());
    // Its printer could not be told to drop the label, which is said although the dialog has closed.
    let tell = ending(&mut app);
    tell.send(Err("turn it off and on".into())).unwrap();
    follow_closing(&mut app);
    assert_eq!(app.ui.status, "10.0.0.5: turn it off and on");
    assert_eq!(messages(&mut app), ["10.0.0.5: turn it off and on"], "also when the status bar is hidden");
    // Print Label opens with a send that is still ending, and starts no other one until it has.
    let tell = ending(&mut app);
    reopen(&mut app);
    assert_eq!(reply(&app, SENDING)["to"], "10.0.0.5");
    send_pressed(&mut app);
    tell.send(Err(SendError::Canceled.to_string())).unwrap();
    frame(&mut app);
    assert!(!sends(&app));
    assert_eq!(reply(&app, SENT)["message"], SendError::Canceled.to_string());
    send_pressed(&mut app);
    assert!(sends(&app), "{:?}", fields(&app).get(SENT));
    drop(accept_send(&app, &listener));
}

#[test]
fn closing_the_dialog_after_the_label_went_out_does_not_call_it_canceled() {
    let mut app = opened();
    let listener = listening(&mut app);
    let mut got = vec![0; job(&mut app).len()];
    send_pressed(&mut app);
    let mut printer = accept_send(&app, &listener);
    // The commands that print have arrived, and the printer keeps its side open.
    printer.read_exact(&mut got).unwrap();
    end(&mut app, false);
    let address = listener.local_addr().unwrap();
    assert_eq!(app.ui.status, format!("The label was sent to {address}. The printer may still be taking the end."));
    // Close the printer's side only after the sender has shut down its write side.
    assert_eq!(printer.read(&mut [0]).unwrap(), 0, "the printer sees the sender's EOF");
    drop(printer);
    wait_for_closing(&mut app);
    assert_eq!(app.ui.status, format!("Sent {} bytes to {address}.", got.len()));
}

#[test]
fn stop_waiting_ends_the_wait_for_a_printer_that_keeps_the_connection() {
    let mut app = opened();
    let listener = listening(&mut app);
    let mut got = vec![0; job(&mut app).len()];
    send_pressed(&mut app);
    let mut printer = accept_send(&app, &listener);
    printer.read_exact(&mut got).unwrap();
    frame(&mut app);
    assert_eq!(shown_stage(&fields(&app)), Some("closing"));
    // The button is Stop Waiting now.
    send_pressed(&mut app);
    wait_for_send(&mut app);
    frame(&mut app);
    let sent = reply(&app, SENT);
    assert_eq!((&sent["ok"], &sent["bytes"], &sent["confirmed"]), (&json!(true), &json!(got.len()), &json!(false)));
    drop(printer);
}

#[test]
fn automation_cannot_stop_the_wait_for_a_label_that_went_out() {
    let mut app = opened();
    let listener = listening(&mut app);
    let expected = job(&mut app);
    send_pressed(&mut app);
    let mut printer = accept_send(&app, &listener);
    let mut received = Vec::new();
    printer.read_to_end(&mut received).unwrap();
    assert_eq!(received, expected);
    frame(&mut app);
    assert_eq!(shown_stage(&fields(&app)), Some("closing"));

    app.ui.answering_control = true;
    send_pressed(&mut app);
    app.ui.answering_control = false;
    assert_eq!(app.ui.status, STOP_BY_PERSON);

    drop(printer);
    wait_for_send(&mut app);
    frame(&mut app);
    assert_eq!(reply(&app, SENT)["confirmed"], true);
}

#[test]
fn the_label_follows_the_active_artboard() {
    let mut app = opened();
    app.run("artboard.new", json!({"x": 200, "y": 0, "width": 144, "height": 72})).unwrap();
    for (index, length) in [(0, 400), (1, 200), (0, 400)] {
        app.run("view.goToArtboard", json!({ "index": index })).unwrap();
        frame(&mut app);
        assert_eq!(reply(&app, PREVIEW)["length"], length, "artboard {index}");
    }
}

#[test]
fn a_reopened_dialog_gives_its_picture_a_new_number() {
    let mut app = opened();
    let number = |app: &VectorcraftApp| app.label_print.open.as_ref().unwrap().shown.lock().unwrap().picture.as_ref().unwrap().0;
    let before = number(&app);
    end(&mut app, false);
    reopen(&mut app);
    assert!(number(&app) > before);
}

#[test]
fn a_dry_run_shows_the_commands_until_a_setting_changes() {
    let mut app = opened();
    let dry = app.run("ui.labelPrintDryRun", json!({})).unwrap();
    frame(&mut app);
    let commands = dry["transcript"].as_array().unwrap();
    assert_eq!(reply(&app, TRANSCRIPT), json!({"lines": commands.len(), "bytes": dry["bytes"], "transcript": commands}));
    assert_eq!(dry["transcript"][0], "SIZE 50 mm,50 mm");
    assert_eq!(app.ui.label_print["last"]["width"], 50.0, "the settings are remembered");
    set(&mut app, "copies", json!(4));
    assert!(fields(&app).get(TRANSCRIPT).is_none());
    end(&mut app, false);
    assert_eq!(app.run("ui.labelPrintDryRun", json!({})).unwrap_err(), "Print Label is not open");
}

#[test]
fn a_refused_dry_run_is_shown_until_a_setting_changes() {
    let mut app = opened();
    // An empty page has a preview, and its job is refused.
    app.run("select.all", json!({})).unwrap();
    app.run("edit.clear", json!({})).unwrap();
    let press = |app: &mut VectorcraftApp| {
        let p = label_params(app, &fields(app));
        let refused = dry_run(app).err();
        show_label(app, &p, refused);
    };
    press(&mut app);
    assert!(fields(&app).text(ERROR).is_some_and(|e| e.contains("the label is blank")), "{:?}", fields(&app).text(ERROR));
    frame(&mut app);
    assert!(fields(&app).text(ERROR).is_some(), "it stays while nothing changes");
    // The copies leave the picture as it is, and are another job.
    set(&mut app, "copies", json!(2));
    assert_eq!(fields(&app).text(ERROR), None);
}

#[test]
fn the_send_button_can_be_pressed_in_every_stage() {
    let mut fields = DialogFields::new();
    assert!(send_button(&fields).is_enabled());
    for stage in [Stage::Opening, Stage::Sending, Stage::Closing] {
        fields.set(SENDING, FieldValue::Json(json!({"stage": stage_id(stage), "to": "10.0.0.5", "sent": 0, "total": 20})));
        assert!(send_button(&fields).is_enabled(), "{stage:?}");
    }
    let [sent, canceled] = [false, true].map(|canceled| stage_text(&json!({"stage": "closing", "to": "10.0.0.5", "canceled": canceled})));
    assert!(sent.contains("10.0.0.5") && canceled.contains("10.0.0.5"), "{sent} {canceled}");
    assert_ne!(sent, canceled, "a canceled label is not said to be sent");
}

#[test]
fn a_long_label_is_shown_smaller_with_grays_for_mixed_dots() {
    use vectorcraft_label_print::{Gray, Layout, Turn, picture};
    let length = MAX_PREVIEW_SIDE + 2;
    // The top row is black, so the top pixels stand for two black and two white dots.
    let gray = (0..4 * length).map(|i| if i < 4 { 0 } else { 255 }).collect();
    let label = picture(&Gray::new(4, length, gray).unwrap(), &Layout { width: 4, length, scale: 1.0 }, Turn::None, 128);
    let image = dots_image(&label);
    assert_eq!(image.size, [2, length as usize / 2]);
    assert_eq!(image.pixels[..3], [Color32::from_gray(128), Color32::from_gray(128), Color32::WHITE]);
}
