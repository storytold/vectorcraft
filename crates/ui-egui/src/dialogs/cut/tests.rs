//! Tests for File › Cut…: opened from the menu, driven through the dialog host by field key.

use craft::quit::CloseAnswer;
use craft::ui::dialog::{DialogHost, HostedUnsavedChangesDialog};
use vectorcraft_engine::Session;

use super::*;
use crate::testing::background::Gate;

include!("../../tests/support/dialogs/cut/tests.rs");

fn fields(app: &VectorcraftApp) -> DialogFields {
    fields_of(app).expect("Cut is open")
}

fn reply(app: &VectorcraftApp, key: &str) -> Value {
    match fields(app).get(key) {
        Some(FieldValue::Json(v)) => v.clone(),
        other => panic!("{key} is {other:?}"),
    }
}

#[test]
fn the_preview_follows_the_fields_and_the_selection() {
    let mut app = opened();
    assert!(is_open(&app));
    let first = reply(&app, PREVIEW);
    assert_eq!(first["pathCount"], 1);
    // More copies: more paths cut, further along the media.
    set(&mut app, "copies", json!(3));
    let copies = reply(&app, PREVIEW);
    assert_eq!(copies["pathCount"], 3);
    assert!(copies["bounds"][2].as_f64().unwrap() > first["bounds"][2].as_f64().unwrap(), "{copies}");
    // A new object, selected in place of the square: the preview cuts it alone.
    app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 36, "height": 36})).unwrap();
    frame(&mut app);
    assert_eq!(reply(&app, PREVIEW)["pathCount"], 3);
    // A change of the selection alone makes the preview again.
    app.run("select.all", json!({})).unwrap();
    frame(&mut app);
    assert_eq!(reply(&app, PREVIEW)["pathCount"], 6);
}

#[test]
fn the_cut_preview_reports_a_media_length_without_a_width() {
    let mut app = opened();
    set(&mut app, "mediaLength", json!(100.0));
    let preview = reply(&app, PREVIEW);

    assert!(preview["mediaWidth"].is_null(), "{preview}");
    assert_eq!(preview["mediaLength"], 100.0);
    assert_eq!(media_summary(&preview), "Media: 100 mm long.");
}

#[test]
fn a_refused_setting_shows_why_and_ok_keeps_the_dialog_open() {
    let mut app = opened();
    let dir = vectorcraft_testkit::TempDir::new("cut-dialog-refused");
    let file = dir.join("never.plt");
    set(&mut app, PATH, json!(file.to_string_lossy()));
    // Left of the media's corner.
    set(&mut app, "positionX", json!(-50.0));
    assert!(fields(&app).text(ERROR).is_some_and(|e| e.contains("left of")), "{:?}", fields(&app).text(ERROR));
    assert!(fields(&app).get(PREVIEW).is_none());
    confirm(&mut app);
    assert!(is_open(&app));
    assert!(!file.exists());
    // Back on the media, the reason goes and the preview returns.
    set(&mut app, "positionX", json!(5.0));
    assert!(fields(&app).text(ERROR).is_none());
    assert_eq!(reply(&app, PREVIEW)["pathCount"], 1);
}

#[test]
fn ok_writes_the_cut_file_and_remembers_the_settings() {
    let mut app = opened();
    let dir = vectorcraft_testkit::TempDir::new("cut-dialog-export");
    let file = dir.join("square.gpgl");
    set(&mut app, "machine", json!("generic-gpgl"));
    set(&mut app, "toolSpeed", json!(4));
    set(&mut app, "copies", json!(2));
    set(&mut app, PATH, json!(file.to_string_lossy()));
    confirm(&mut app);
    assert!(!is_open(&app));
    let written = std::fs::read(&file).unwrap();
    // GP-GL with the speed set, two copies of the square.
    assert!(written.starts_with(b"!4\x03"), "{:?}", String::from_utf8_lossy(&written));
    assert_eq!(written.iter().filter(|&&b| b == b'M').count(), 3, "two squares and the park");
    // Opened again: the machine, its speed and the copies are back.
    crate::menus::invoke(&mut app, "ui.cutDialog", json!({}));
    frame(&mut app);
    let f = fields(&app);
    assert_eq!(f.text("machine"), Some("generic-gpgl"));
    assert_eq!(f.int("toolSpeed"), Some(4));
    assert_eq!(f.int("copies"), Some(2));
    assert!(f.get(PATH).is_none());
}

#[test]
fn an_encoding_warning_reaches_the_status_line() {
    let mut app = opened();
    let dir = vectorcraft_testkit::TempDir::new("cut-dialog-warning");
    let file = dir.join("far.plt");
    // HP-GL measures y up from the bottom of 1,000 mm of media: past what older devices read.
    set(&mut app, "mediaLength", json!(1000.0));
    set(&mut app, PATH, json!(file.to_string_lossy()));
    confirm(&mut app);
    assert!(file.exists());
    assert!(app.ui.status.contains("older HP-GL devices"), "{}", app.ui.status);
}

#[test]
fn choosing_a_machine_loads_its_tool_settings() {
    let mut app = opened();
    set(&mut app, "machine", json!("silhouette-cameo-4"));
    let f = fields(&app);
    // The machine's own language and first tool.
    assert_eq!(f.text("language"), Some("silhouetteCameo4"));
    assert_eq!(f.text("tool"), Some("autoblade"));
    set(&mut app, "toolForce", json!(12));
    let dry = app.run("ui.cutDryRun", json!({})).unwrap();
    assert!(dry["transcript"].as_array().unwrap().iter().any(|l| l == "FX12,1"), "{dry}");
    assert_eq!(reply(&app, TRANSCRIPT)["lines"], dry["lines"]);
    // Another machine brings its own settings; the force it does not take goes.
    set(&mut app, "machine", json!("generic-hpgl"));
    let f = fields(&app);
    assert_eq!(f.text("language"), Some("hpgl"));
    assert!(f.get("toolForce").is_none());
    assert!(f.get(TRANSCRIPT).is_none(), "the program shown was for the other settings");
    // Back on the first machine, the force its Dry Run remembered returns.
    set(&mut app, "machine", json!("silhouette-cameo-4"));
    assert_eq!(fields(&app).int("toolForce"), Some(12));
    // A program made for another selection is not shown.
    app.run("ui.cutDryRun", json!({})).unwrap();
    frame(&mut app);
    assert!(fields(&app).get(TRANSCRIPT).is_some());
    app.run("select.none", json!({})).unwrap();
    frame(&mut app);
    assert!(fields(&app).get(TRANSCRIPT).is_none());
}

#[test]
fn fractional_values_for_whole_number_cut_settings_are_refused() {
    let dir = vectorcraft_testkit::TempDir::new("cut-dialog-fractional-tool");
    for key in ["toolCondition", "toolAcceleration", "toolForce", "toolSpeed", "toolDepth", "columns"] {
        let mut app = opened();
        if key == "toolDepth" {
            set(&mut app, "machine", json!("silhouette-cameo-4"));
            set(&mut app, "toolDepth", json!(6));
        } else {
            set(&mut app, "machine", json!("graphtec-ce8000-60"));
            set(&mut app, "language", json!("gpgl"));
            set(&mut app, "toolForce", json!(15));
            set(&mut app, "toolAcceleration", json!(2));
            set(&mut app, "toolCondition", json!(4));
        }
        app.run("ui.cutDryRun", json!({})).unwrap();
        let file = dir.join(format!("{key}.gpgl"));
        set(&mut app, PATH, json!(file.to_string_lossy()));
        set(&mut app, key, json!(2.5));
        let error = app.run("ui.cutDryRun", json!({})).unwrap_err();
        assert!(error.contains(key) && error.contains("whole number"), "{error}");
        assert!(fields(&app).text(ERROR).is_some_and(|e| e.contains(key) && e.contains("whole number")), "{:?}", fields(&app).text(ERROR));
        assert!(fields(&app).get(PREVIEW).is_none());
        confirm(&mut app);
        assert!(is_open(&app));
        assert!(!file.exists());
    }
}

#[test]
fn the_blade_depth_goes_out_only_for_a_blade_the_machine_adjusts() {
    let mut app = opened();
    set(&mut app, "machine", json!("silhouette-cameo-4"));
    set(&mut app, "toolDepth", json!(6));
    let sends_depth = |app: &mut VectorcraftApp| {
        let dry = app.run("ui.cutDryRun", json!({})).unwrap();
        dry["transcript"].as_array().unwrap().iter().any(|l| l.as_str().is_some_and(|l| l.starts_with("TF")))
    };
    let dry = app.run("ui.cutDryRun", json!({})).unwrap();
    assert!(dry["transcript"].as_array().unwrap().iter().any(|l| l == "TF6,1"), "{dry}");
    // A ratchet blade is set by hand: the depth the field still holds is not sent.
    set(&mut app, "tool", json!("ratchet"));
    assert!(!sends_depth(&mut app));
    assert!(fields(&app).text(ERROR).is_none());
    // The older dialect sets no depth either.
    set(&mut app, "machine", json!("silhouette-cameo-2"));
    assert!(!sends_depth(&mut app));
}

#[test]
fn a_machine_with_no_program_shows_why() {
    let mut app = opened();
    set(&mut app, "machine", json!("silhouette-curio-2"));
    assert!(
        fields(&app).text(ERROR).is_some_and(|e| e.contains("no program is written for the Silhouette Curio 2")),
        "{:?}",
        fields(&app).text(ERROR)
    );
    assert!(fields(&app).get(PREVIEW).is_none());
}

#[test]
fn a_direct_dry_run_loads_a_newly_chosen_machine_first() {
    let mut app = opened();
    set(&mut app, "machine", json!("silhouette-cameo-4"));
    set(&mut app, "toolForce", json!(12));
    app.run("ui.cutDryRun", json!({})).unwrap();
    set(&mut app, "machine", json!("silhouette-cameo-4-plus"));
    set(&mut app, "toolForce", json!(3));
    app.run("ui.cutDryRun", json!({})).unwrap();
    set(&mut app, "machine", json!("silhouette-cameo-4"));
    assert_eq!(fields(&app).int("toolForce"), Some(12));
    // Another machine chosen and Dry Run before the next frame: the program and the remembered force are that machine's.
    put(&mut app, "machine", json!("silhouette-cameo-4-plus"));
    let dry = app.run("ui.cutDryRun", json!({})).unwrap();
    assert!(dry["transcript"].as_array().unwrap().iter().any(|l| l == "FX3,1"), "{dry}");
    assert_eq!(app.ui.cut["presets"]["silhouette-cameo-4-plus"]["toolForce"], 3);
    assert_eq!(app.ui.cut["presets"]["silhouette-cameo-4"]["toolForce"], 12);
}

#[test]
fn a_machine_chosen_before_the_first_frame_loads_its_tool_settings() {
    let mut app = app();
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 72, "height": 72})).unwrap();
    app.ui.cut = json!({"machine": "generic-hpgl", "presets": {"generic-gpgl": {"passes": 3}}});
    crate::menus::invoke(&mut app, "ui.cutDialog", json!({}));
    put(&mut app, "machine", json!("generic-gpgl"));
    app.run("ui.cutDryRun", json!({})).unwrap();
    assert_eq!(fields(&app).int("passes"), Some(3));
    assert_eq!(app.ui.cut["presets"]["generic-gpgl"]["passes"], 3);
}

#[test]
fn a_tool_setting_given_with_a_machine_is_kept_at_the_value_it_had() {
    let mut app = app();
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 72, "height": 72})).unwrap();
    app.ui.cut = json!({"machine": "generic-hpgl", "presets": {"generic-hpgl": {"passes": 2}, "generic-gpgl": {"passes": 3}}});
    crate::menus::invoke(&mut app, "ui.cutDialog", json!({}));
    frame(&mut app);
    assert_eq!(fields(&app).int("passes"), Some(2));
    // The machine and the passes the dialog already holds, in one request: the passes given win.
    put(&mut app, "machine", json!("generic-gpgl"));
    put(&mut app, "passes", json!(2));
    frame(&mut app);
    assert_eq!(fields(&app).int("passes"), Some(2));
    // The machine alone, in a later request, brings its own passes.
    set(&mut app, "machine", json!("generic-hpgl"));
    set(&mut app, "machine", json!("generic-gpgl"));
    assert_eq!(fields(&app).int("passes"), Some(3));
}

#[test]
fn a_tool_setting_from_an_earlier_request_does_not_hold_the_next_machine_s_value() {
    let mut app = app();
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 72, "height": 72})).unwrap();
    app.ui.cut = json!({"machine": "generic-hpgl", "presets": {"generic-hpgl": {"passes": 2}, "generic-gpgl": {"passes": 3}}});
    crate::menus::invoke(&mut app, "ui.cutDialog", json!({}));
    frame(&mut app);
    let ctx = app.ui_ctx.clone().unwrap();
    let request = |app: &mut VectorcraftApp, key: &str, value: Value| {
        let (req, _) = craft::automation::ControlRequest::new("ui.dialog.set", json!({"fields": [{"field": key, "value": value}]}));
        let craft::automation::Reply::Done(reply) = crate::control::handle(app, &ctx, &req) else { panic!("expected an immediate reply") };
        assert_eq!(reply["ok"], true, "{reply}");
    };
    // Two requests before the next frame: the passes the dialog already holds, then the machine alone.
    request(&mut app, "passes", json!(2));
    request(&mut app, "machine", json!("generic-gpgl"));
    frame(&mut app);
    assert_eq!(fields(&app).int("passes"), Some(3));
}

#[test]
fn ok_with_a_machine_chosen_in_the_same_request_uses_that_machine_s_tool_settings() {
    let dir = vectorcraft_testkit::TempDir::new("cut-dialog-machine-ok");
    for (speed, want) in [(None, &b"!4\x03"[..]), (Some(6), &b"!6\x03"[..])] {
        let mut app = app();
        app.ui.cut = json!({"machine": "generic-hpgl", "presets": {"generic-gpgl": {"toolSpeed": 4}}});
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 72, "height": 72})).unwrap();
        crate::menus::invoke(&mut app, "ui.cutDialog", json!({}));
        frame(&mut app);
        let file = dir.join(format!("square-{speed:?}.gpgl"));
        // The machine, a speed given with it or not, and OK, before a frame runs.
        put(&mut app, "machine", json!("generic-gpgl"));
        if let Some(speed) = speed {
            put(&mut app, "toolSpeed", json!(speed));
        }
        put(&mut app, PATH, json!(file.to_string_lossy()));
        confirm(&mut app);
        let written = std::fs::read(&file).unwrap();
        assert!(written.starts_with(want), "{speed:?}: {:?}", String::from_utf8_lossy(&written));
        assert_eq!(app.ui.cut["presets"]["generic-gpgl"]["toolSpeed"], speed.unwrap_or(4));
        assert!(app.ui.cut["presets"]["generic-hpgl"].get("toolSpeed").is_none(), "{}", app.ui.cut);
    }
}

#[test]
fn a_speed_set_with_a_machine_is_kept_even_when_it_equals_the_speed_before() {
    for (speed, want) in [(Some(4), 4), (None, 6)] {
        let mut app = app();
        app.ui.cut = json!({"machine": "generic-gpgl", "presets": {
            "generic-gpgl": {"toolSpeed": 4},
            "graphtec-ce8000-60": {"toolSpeed": 6},
        }});
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 72, "height": 72})).unwrap();
        crate::menus::invoke(&mut app, "ui.cutDialog", json!({}));
        frame(&mut app);
        assert_eq!(fields(&app).int("toolSpeed"), Some(4));
        // One request chooses the CE8000-60 and, or not, gives the speed the field already holds.
        let mut list = vec![json!({"field": "machine", "value": "graphtec-ce8000-60"})];
        if let Some(speed) = speed {
            list.push(json!({"field": "toolSpeed", "value": speed}));
        }
        let ctx = app.ui_ctx.clone().unwrap();
        let (req, _) = craft::automation::ControlRequest::new("ui.dialog.set", json!({"fields": list}));
        let craft::automation::Reply::Done(r) = crate::control::handle(&mut app, &ctx, &req) else { panic!("ui.dialog.set answered later") };
        assert_eq!(r["ok"], true, "{r}");
        app.run("ui.cutDryRun", json!({})).unwrap();
        assert_eq!(fields(&app).int("toolSpeed"), Some(want), "{speed:?}");
        assert_eq!(app.ui.cut["presets"]["graphtec-ce8000-60"]["toolSpeed"], want, "{speed:?}");
    }
}

#[test]
fn a_speed_set_in_an_earlier_request_holds_only_while_the_machine_stays_the_same() {
    let ce = json!({"field": "machine", "value": "graphtec-ce8000-60"});
    let speed = json!({"field": "toolSpeed", "value": 4});
    // The first request gives the speed the field holds or another, alone or with the CE8000-60; the
    // second, with no frame between, only chooses the CE8000-60. The speed holds only when the second
    // request chooses the machine the first one did.
    let other = json!({"field": "toolSpeed", "value": 5});
    for (first, want) in [(json!([speed]), 6), (json!([other]), 6), (json!([ce, speed]), 4)] {
        let mut app = app();
        app.ui.cut = json!({"machine": "generic-gpgl", "presets": {
            "generic-gpgl": {"toolSpeed": 4},
            "graphtec-ce8000-60": {"toolSpeed": 6},
        }});
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 72, "height": 72})).unwrap();
        crate::menus::invoke(&mut app, "ui.cutDialog", json!({}));
        frame(&mut app);
        assert_eq!(fields(&app).int("toolSpeed"), Some(4));
        let ctx = app.ui_ctx.clone().unwrap();
        for list in [first.clone(), json!([ce])] {
            let (req, _) = craft::automation::ControlRequest::new("ui.dialog.set", json!({"fields": list}));
            let craft::automation::Reply::Done(r) = crate::control::handle(&mut app, &ctx, &req) else { panic!("ui.dialog.set answered later") };
            assert_eq!(r["ok"], true, "{r}");
        }
        app.run("ui.cutDryRun", json!({})).unwrap();
        assert_eq!(fields(&app).int("toolSpeed"), Some(want), "{first}");
        assert_eq!(app.ui.cut["presets"]["graphtec-ce8000-60"]["toolSpeed"], want, "{first}");
    }
}

#[test]
fn switching_away_and_back_between_frames_reloads_the_final_machine_preset() {
    for condition in [None, Some(3), Some(6)] {
        let mut app = app();
        app.ui.cut = json!({"machine": "graphtec-ce8000-60", "presets": {
            "graphtec-ce8000-60": {"language": "gpgl", "toolCondition": 4, "toolSpeed": 4},
            "graphtec-ce8000-130": {"language": "gpgl", "toolCondition": 2, "toolSpeed": 6},
        }});
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 72, "height": 72})).unwrap();
        crate::menus::invoke(&mut app, "ui.cutDialog", json!({}));
        frame(&mut app);
        assert_eq!(fields(&app).int("toolCondition"), Some(4));
        let mut last = vec![json!({"field": "machine", "value": "graphtec-ce8000-60"})];
        if let Some(condition) = condition {
            last.push(json!({"field": "toolCondition", "value": condition}));
        }
        let first = json!([
            {"field": "machine", "value": "graphtec-ce8000-130"},
            {"field": "toolCondition", "value": 6},
            {"field": "toolSpeed", "value": 25},
        ]);
        let ctx = app.ui_ctx.clone().unwrap();
        for list in [first, json!(last)] {
            let (req, _) = craft::automation::ControlRequest::new("ui.dialog.set", json!({"fields": list}));
            let craft::automation::Reply::Done(r) = crate::control::handle(&mut app, &ctx, &req) else { panic!("ui.dialog.set answered later") };
            assert_eq!(r["ok"], true, "{r}");
        }
        frame(&mut app);
        app.run("ui.cutDryRun", json!({})).unwrap();
        assert_eq!(fields(&app).int("toolCondition"), Some(condition.unwrap_or(4)), "{condition:?}");
        assert_eq!(fields(&app).int("toolSpeed"), Some(4));
        assert_eq!(app.ui.cut["presets"]["graphtec-ce8000-60"]["toolCondition"], condition.unwrap_or(4));
        assert_eq!(app.ui.cut["presets"]["graphtec-ce8000-60"]["toolSpeed"], 4);
    }
}

#[test]
fn a_failed_send_says_at_least_how_much_of_the_job_had_gone_out() {
    let failed = json!({"ok": false, "message": "the cutter stopped answering", "sent": 512, "total": 2048});
    assert_eq!(
        partial_text(&failed).as_deref(),
        Some("At least 512 of 2048 bytes had gone out before the send failed; the cutter may still cut what it received.")
    );
    assert_eq!(partial_text(&json!({"ok": false, "message": "refused", "sent": 0, "total": 2048})), None);
}

#[test]
fn a_send_failure_warns_only_after_a_program_write_was_attempted() {
    use std::io;
    use vectorcraft_cut::send::{Control, Port, Receipt, send};

    struct FailedWrite {
        drain: bool,
        delivered: usize,
    }
    impl Port for &mut FailedWrite {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.delivered += if self.drain { bytes.len() } else { 1 };
            Err(io::Error::other(if self.drain { "drain failed" } else { "write failed after one byte" }))
        }
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Ok(0)
        }
        fn finish(&mut self) -> io::Result<Option<Receipt>> {
            Ok(Some(Receipt::Written))
        }
        fn close(&mut self) {}
    }

    for (cancel_during_open, drain) in [(true, false), (false, false), (false, true)] {
        let mut app = opened();
        let catalog = Arc::clone(&app.cut_dialog.as_ref().unwrap().catalog);
        let p = params(&catalog, &fields(&app));
        let (plan, program) = vectorcraft_engine::cmd::cutjob::program(&app.session, &p).unwrap();
        let control = Arc::new(Control::default());
        let mut port = FailedWrite { drain, delivered: 0 };
        let result = send(
            || {
                if cancel_during_open {
                    control.cancel();
                }
                Ok(&mut port)
            },
            plan.language,
            &program,
            &control,
        );
        assert!(result.is_err());
        assert_eq!(port.delivered > 0, !cancel_during_open);
        assert_eq!(control.progress().0, 0);
        let (tell, done) = mpsc::channel();
        let sending = Sending { control, done, thread: None, warnings: Vec::new(), file: None, to: None };
        let closing = closed_while_sending(&sending);
        assert_eq!(closing.contains("The cutter may still cut what it received."), !cancel_during_open, "{closing}");
        tell.send(result).unwrap();
        app.cut_dialog.as_mut().unwrap().sending = Some(sending);
        show_sending(&mut app);
        let failed = reply(&app, SENT);
        assert_eq!(failed["ok"], false);
        assert_eq!(failed["sent"], 0);
        let warning = partial_text(&failed);
        if cancel_during_open {
            assert_eq!(failed["message"], "sending was canceled");
            assert_eq!(warning, None, "no program bytes were written: {failed}");
        } else {
            assert!(warning.is_some_and(|text| text.contains("may have received") && text.contains("may still cut")), "{failed}");
        }
    }
    assert_eq!(partial_text(&json!({"ok": false, "stage": "opening", "sent": 0, "total": 2048})), None);
}

#[test]
fn closing_the_last_document_clears_the_preview_and_the_dry_run() {
    let mut app = opened();
    app.run("ui.cutDryRun", json!({})).unwrap();
    frame(&mut app);
    assert!(fields(&app).get(PREVIEW).is_some());
    assert!(fields(&app).get(TRANSCRIPT).is_some());
    assert!(app.session.close_document(0));
    frame(&mut app);
    assert!(fields(&app).get(PREVIEW).is_none());
    assert!(fields(&app).get(TRANSCRIPT).is_none());
}

#[test]
fn closing_the_last_document_clears_its_preview_error() {
    let mut app = opened();
    app.run("select.none", json!({})).unwrap();
    frame(&mut app);
    assert!(fields(&app).text(ERROR).is_some_and(|error| error.contains("nothing to cut")));

    assert!(app.session.close_document(0));
    frame(&mut app);
    assert!(fields(&app).text(ERROR).is_none(), "the error belonged to the drawing that closed");
    assert!(app.run("ui.cutDryRun", json!({})).unwrap_err().contains("no document"));
}

#[test]
fn a_dry_run_for_settings_changed_back_is_not_shown_beside_the_preview() {
    let mut app = opened();
    assert_eq!(reply(&app, PREVIEW)["pathCount"], 1);
    // Dry Run for two copies, then one copy again before the next frame: the preview shown is still
    // the current one, and the two-copy program goes.
    put(&mut app, "copies", json!(2));
    app.run("ui.cutDryRun", json!({})).unwrap();
    assert!(fields(&app).get(TRANSCRIPT).is_some());
    put(&mut app, "copies", json!(1));
    frame(&mut app);
    assert_eq!(reply(&app, PREVIEW)["pathCount"], 1);
    assert!(fields(&app).get(TRANSCRIPT).is_none());
}

#[test]
fn ok_does_not_write_over_the_file_a_lossy_open_read() {
    let mut app = opened();
    let dir = vectorcraft_testkit::TempDir::new("cut-dialog-lossy");
    let file = dir.join("source.plt");
    std::fs::write(&file, b"original").unwrap();
    let path = file.to_string_lossy().to_string();
    // As if reading the file had left out text it can't read yet.
    let st = app.session.doc_mut().unwrap();
    st.imported_from = Some(path.clone());
    st.import_losses = vec!["hidden type".into()];
    set(&mut app, PATH, json!(path));
    confirm(&mut app);
    assert!(is_open(&app));
    assert_eq!(std::fs::read(&file).unwrap(), b"original");
    // Another file is written.
    let other = dir.join("copy.plt");
    set(&mut app, PATH, json!(other.to_string_lossy()));
    confirm(&mut app);
    assert!(!is_open(&app));
    assert!(other.exists());
}

/// A document read from `source.plt` with losses, and the bytes OK would write for it now.
fn lossy_source(app: &mut VectorcraftApp, dir: &vectorcraft_testkit::TempDir) -> (std::path::PathBuf, Vec<u8>) {
    let file = dir.join("source.plt");
    std::fs::write(&file, b"original").unwrap();
    let st = app.session.doc_mut().unwrap();
    st.imported_from = Some(file.to_string_lossy().to_string());
    st.import_losses = vec!["hidden type".into()];
    let catalog = Arc::clone(&app.cut_dialog.as_ref().unwrap().catalog);
    let p = params(&catalog, &fields(app));
    let exported = app.run("cut.export", p).unwrap();
    (file, vectorcraft_format::base64_decode(exported["dataBase64"].as_str().unwrap()).unwrap())
}

/// The open replace question.
fn question(app: &VectorcraftApp) -> craft::ui::dialog::DialogId {
    with(app, |h| h.open_dialogs())
        .into_iter()
        .find(|d| d.key.as_deref() == Some(crate::dialogs::confirm::KIND))
        .expect("the replace question is asked")
        .id
}

#[test]
fn the_replace_question_s_ok_writes_the_program_made_before_the_selection_changed() {
    let mut app = opened();
    let dir = vectorcraft_testkit::TempDir::new("cut-dialog-lossy-selection");
    let (file, expected) = lossy_source(&mut app, &dir);
    let picked = file.to_string_lossy().to_string();
    super::super::tests_export::save_panel(&mut app, move |_| Some(picked.clone()));
    confirm(&mut app);
    super::super::tests_export::answer_saves(&mut app);
    frame(&mut app);
    let asked = question(&app);
    // Another object becomes the selection while the question is open.
    app.run("shape.rectangle", json!({"x": 100, "y": 150, "width": 30, "height": 20})).unwrap();
    crate::tests_picks::answer_dialog(&mut app, asked, &[], true);
    assert_eq!(std::fs::read(&file).unwrap(), expected);
}

/// A file that only the writer finds at the picked name is kept until the replace question's OK.
#[test]
fn ok_asks_about_a_file_that_only_its_writer_finds() {
    for proceed in [false, true] {
        let mut app = opened();
        let dir = vectorcraft_testkit::TempDir::new("cut-dialog-writer");
        let file = dir.join("late.plt");
        std::fs::write(&file, b"another program's file").unwrap();
        // The file is not there yet when the save panel's answer is checked.
        app.services.exists = Some(Arc::new(|_: &str| false));
        app.services.write = Some(Box::new(|p: &str, b: &[u8]| fileio::write_file_with(p, &mut |w| w.write_all(b)).map_err(|e| e.to_string())));
        let picked = file.to_string_lossy().to_string();
        super::super::tests_export::save_panel(&mut app, move |_| Some(picked.clone()));
        confirm(&mut app);
        super::super::tests_export::answer_saves(&mut app);
        assert_eq!(crate::tests_picks::replace_asked(&app).as_deref(), Some("late.plt"), "{}", app.ui.status);
        assert_eq!(std::fs::read(&file).unwrap(), b"another program's file");
        crate::tests_picks::answer_replace(&mut app, proceed);
        frame(&mut app);
        assert_eq!(std::fs::read(&file).unwrap() == b"another program's file", !proceed);
    }
}

#[test]
fn the_replace_question_checks_the_document_the_program_was_made_from() {
    let mut app = opened();
    let dir = vectorcraft_testkit::TempDir::new("cut-dialog-lossy-other-document");
    let (file, expected) = lossy_source(&mut app, &dir);
    // Picked without its extension, which the save adds: the file is there, so the save asks
    // whether to replace it first.
    let picked = dir.join("source").to_string_lossy().to_string();
    let there = file.to_string_lossy().to_string();
    app.services.exists = Some(Arc::new(move |p: &str| p == there));
    super::super::tests_export::save_panel(&mut app, move |_| Some(picked.clone()));
    confirm(&mut app);
    super::super::tests_export::answer_saves(&mut app);
    assert_eq!(crate::tests_picks::replace_asked(&app).as_deref(), Some("source.plt"));
    // Another document, read without losses, is active when that question is answered.
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    crate::tests_picks::answer_replace(&mut app, true);
    frame(&mut app);
    assert_eq!(std::fs::read(&file).unwrap(), b"original");
    let asked = question(&app);
    crate::tests_picks::answer_dialog(&mut app, asked, &[], true);
    assert_eq!(std::fs::read(&file).unwrap(), expected);
}

#[test]
fn the_replace_question_still_asks_after_the_document_the_program_was_made_from_closes() {
    let mut app = opened();
    let dir = vectorcraft_testkit::TempDir::new("cut-dialog-lossy-closed-document");
    let (file, expected) = lossy_source(&mut app, &dir);
    let picked = dir.join("source").to_string_lossy().to_string();
    let there = file.to_string_lossy().to_string();
    app.services.exists = Some(Arc::new(move |p: &str| p == there));
    super::super::tests_export::save_panel(&mut app, move |_| Some(picked.clone()));
    confirm(&mut app);
    super::super::tests_export::answer_saves(&mut app);
    assert_eq!(crate::tests_picks::replace_asked(&app).as_deref(), Some("source.plt"));
    // The document the program was made from closes while that question is open.
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.session.execute("file.close", &json!({"index": 0})).unwrap();
    crate::tests_picks::answer_replace(&mut app, true);
    frame(&mut app);
    assert_eq!(std::fs::read(&file).unwrap(), b"original");
    let asked = question(&app);
    crate::tests_picks::answer_dialog(&mut app, asked, &[], true);
    assert_eq!(std::fs::read(&file).unwrap(), expected);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_file_or_device_name_is_sent_to_as_typed() {
    let mut f = DialogFields::from_pairs([("connection", "file"), ("devicePath", "job.plt ")]);
    assert_eq!(connection(&Catalog::default(), &f), Ok(vectorcraft_cut::device::Connection::File { path: "job.plt ".into() }));
    f.set("devicePath", "  ");
    assert_eq!(connection(&Catalog::default(), &f), Err("enter the file or device to send the job to".to_string()));
}

#[cfg(any(target_os = "linux", target_os = "android", target_os = "macos", target_os = "windows", target_os = "freebsd"))]
#[test]
fn send_with_no_usb_cutter_chosen_goes_to_the_cutter_of_the_machine() {
    use vectorcraft_cut::device::Connection;
    let catalog = Catalog::read(&Session::new().execute("cut.machines", &json!({})).unwrap());
    let usb = |machine: Option<&str>| Connection::Usb { location: None, machine: machine.map(str::to_string) };
    let mut f = DialogFields::from_pairs([("connection", "usb"), ("usbDevice", "first"), ("machine", "roland-gx-24")]);
    assert_eq!(connection(&catalog, &f), Ok(usb(Some("roland-gx-24"))));
    // With no machine chosen, the job is written for the first machine, and Send looks for its cutter.
    f.remove("machine");
    assert_eq!(connection(&catalog, &f), Ok(usb(Some("generic-hpgl"))));
    // A chosen cutter is sent to as it is.
    f.set("usbDevice", "1-7");
    assert_eq!(connection(&catalog, &f), Ok(Connection::Usb { location: Some("1-7".to_string()), machine: Some("generic-hpgl".to_string()) }));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn usb_is_offered_and_taken_by_default_only_where_the_build_sends_to_usb() {
    let usb = vectorcraft_cut::device::USB;
    assert_eq!(usb, cfg!(any(target_os = "linux", target_os = "android", target_os = "macos", target_os = "windows", target_os = "freebsd")));
    let default = if usb { "usb" } else { "serial" };
    let none = DialogFields::from_pairs([("devicePath", "job.plt")]);
    assert_eq!(connection_kind(&none), default);
    // A saved choice of USB is kept, and refused by a build without USB until another is chosen.
    let saved = DialogFields::from_pairs([("connection", "usb")]);
    assert_eq!(connection_kind(&saved), "usb");
    let sent = if usb {
        Ok(vectorcraft_cut::device::Connection::Usb { location: None, machine: None })
    } else {
        Err("USB cutters are not available on this system: choose another connection".to_string())
    };
    assert_eq!(connection(&Catalog::default(), &saved), sent);
    let network = DialogFields::from_pairs([("connection", "network")]);
    assert_eq!(connection_kind(&network), "network");
    let rows = connection_rows(&Catalog::default(), &none);
    let kinds = rows.iter().find(|r| r.key == "connection").map(|r| match &r.kind {
        ParamKind::Choice { options, .. } => options.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(),
        other => panic!("the connection row is not a choice: {other:?}"),
    });
    let expected: &[&str] = if usb { &["usb", "serial", "network", "file"] } else { &["serial", "network", "file"] };
    assert_eq!(kinds.as_deref(), Some(expected));
    let rows = connection_rows(&Catalog::default(), &saved);
    let choice = rows.iter().find(|r| r.key == "connection").unwrap();
    let ParamKind::Choice { options, .. } = &choice.kind else { panic!("the connection row is not a choice") };
    let label = options.iter().find(|(id, _)| id == "usb").map(|(_, label)| label.as_str());
    assert_eq!(label, Some(if usb { "USB" } else { "USB (unavailable)" }));
    let rows = connection_rows(&Catalog::default(), &network);
    let choice = rows.iter().find(|r| r.key == "connection").unwrap();
    let ParamKind::Choice { options, .. } = &choice.kind else { panic!("the connection row is not a choice") };
    assert_eq!(options.iter().any(|(id, _)| id == "usb"), usb);
}

#[test]
fn the_cut_order_is_listed_as_text_by_start_point() {
    assert_eq!(cut_order(&json!({"mediaPaths": []})), None);
    let two = json!({"mediaPaths": [[[5.0, 0.4], [9.0, 0.4]], [[0.0, 12.5], [3.0, 12.5]]]});
    assert_eq!(cut_order(&two).as_deref(), Some("Cut order, by start point in mm: 1 (5, 0.4); 2 (0, 12.5)."));
    let many: Vec<Value> = (0..ORDER_SHOWN + 3).map(|i| json!([[i, 0], [i, 1]])).collect();
    let text = cut_order(&json!({ "mediaPaths": many })).unwrap();
    assert!(text.contains(&format!("; {ORDER_SHOWN} ({}, 0).", ORDER_SHOWN - 1)), "{text}");
    assert!(text.ends_with(" 3 more paths follow."), "{text}");
}

/// Cut opened over a 72 pt square in a fixture, so that footer buttons can be clicked.
fn clickable() -> (std::rc::Rc<std::cell::RefCell<VectorcraftApp>>, craft::ui::testing::Fixture) {
    use craft::ui::testing::Fixture;
    use std::cell::RefCell;
    use std::rc::Rc;

    let app = Rc::new(RefCell::new(app()));
    let shown = Rc::clone(&app);
    let mut fixture = Fixture::new(move |ui| {
        let mut app = shown.borrow_mut();
        let dialogs = app.dialogs().unwrap();
        dialogs.with(|host| host.run(ui));
        pump(&mut app, ui.ctx());
    });
    fixture.room(egui::vec2(1000.0, 1200.0));
    let ctx = fixture.ctx().clone();
    {
        let mut app = app.borrow_mut();
        app.ui_ctx = Some(ctx);
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 72, "height": 72})).unwrap();
        crate::menus::invoke(&mut app, "ui.cutDialog", json!({}));
    }
    fixture.settle();
    (app, fixture)
}

/// Clicks the footer button labeled `label`.
fn click(fixture: &mut craft::ui::testing::Fixture, label: &str) {
    let at = fixture.by_label(label).unwrap_or_else(|| panic!("the {label} button")).center();
    let button = |pressed: bool| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    fixture.frame(vec![egui::Event::PointerMoved(at)]).frame(vec![button(true)]).frame(vec![button(false)]);
}

/// The connection the running send makes to `listener`. A send that ends without connecting fails
/// the test with its result instead of leaving it waiting.
fn accept_send(app: &VectorcraftApp, listener: &std::net::TcpListener) -> std::net::TcpStream {
    listener.set_nonblocking(true).unwrap();
    let accept = || match listener.accept() {
        Ok((cutter, _)) => {
            cutter.set_nonblocking(false).unwrap();
            Some(cutter)
        }
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => None,
        Err(e) => panic!("{e}"),
    };
    let mut cutter = None;
    vectorcraft_testkit::wait_until("the send to connect or to end", || {
        cutter = accept();
        // A send the dialog shows as ended, or whose thread has returned, may have connected just
        // before it ended.
        let sending = app.cut_dialog.as_ref().and_then(|o| o.sending.as_ref());
        cutter.is_some() || sending.is_none_or(|s| s.thread.as_ref().is_none_or(std::thread::JoinHandle::is_finished))
    });
    cutter.or_else(accept).unwrap_or_else(|| panic!("no send connected: {:?}", fields_of(app).and_then(|f| f.get(SENT).cloned())))
}

#[test]
fn cancel_send_is_disabled_only_while_closing_the_connection() {
    let mut fields = DialogFields::new();
    assert!(send_button(&fields).1.is_enabled());
    for stage in ["opening", "waiting", "findingMarks", "sending", CONFIRMING, STOPPING, CLOSING] {
        fields.set(SENDING, FieldValue::Json(json!({"stage": stage, "sent": 0, "total": 20})));
        assert_eq!(send_button(&fields).1.is_enabled(), stage != CLOSING, "{stage}");
    }
}

#[test]
fn the_send_footer_keeps_focus_as_its_action_changes() {
    use craft::ui::testing::focus::AccessActionKind;

    let (app, mut fixture) = clickable();
    let send = fixture.by_label("Send").unwrap();
    fixture.access(AccessActionKind::Focus, &send).settle();
    assert_eq!(fixture.platform_tree().focused_key(), send.node);

    // Keep the send in a write until both keyboard presses have been handled.
    let release = held_send(&mut app.borrow_mut());
    fixture.settle();
    let cancel = fixture.by_label("Cancel Send").unwrap();
    assert_eq!(fixture.platform_tree().focused_key(), cancel.node);
    fixture.key(egui::Key::Space, egui::Modifiers::NONE).settle();
    assert!(app.borrow().cut_dialog.as_ref().unwrap().sending.as_ref().unwrap().control.canceled());

    let stop = fixture.by_label("Stop Waiting").unwrap();
    assert_eq!(fixture.platform_tree().focused_key(), stop.node);
    fixture.key(egui::Key::Space, egui::Modifiers::NONE).settle();
    drop(release);
    wait_for_send(&mut app.borrow_mut());
    fixture.settle();
    assert_eq!(reply(&app.borrow(), SENT)["end"], "missing", "Stop Waiting abandons the end of the job");
    let send = fixture.by_label("Send").unwrap();
    assert_eq!(fixture.platform_tree().focused_key(), send.node);
}

#[test]
fn a_press_that_began_on_stop_waiting_does_not_send_the_job_again() {
    let (app, mut fixture) = clickable();
    let release = hold_confirmation(&mut app.borrow_mut());
    fixture.settle();
    let at = fixture.by_label("Stop Waiting").unwrap().center();
    let button = |pressed: bool| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    fixture.frame(vec![egui::Event::PointerMoved(at)]).frame(vec![button(true)]);
    drop(release);
    wait_for_send(&mut app.borrow_mut());
    fixture.settle();
    assert!(fixture.by_label("Send").is_some(), "the job ended while the pointer was down");
    let ctx = fixture.ctx().clone();
    assert!(pressed_on_other(&ctx, SEND));
    fixture.frame(vec![button(false)]);
    assert!(app.borrow().cut_dialog.as_ref().unwrap().sending.is_none());
    assert_eq!(reply(&app.borrow(), SENT)["ok"], true, "the job's result stays");
    fixture.settle();
    assert!(!pressed_on_other(&ctx, SEND), "the next press counts again");
}

/// A send of the open dialog to 192.168.1.20 that is in the middle of its job. The cutter takes
/// nothing more until the returned sender is dropped or sent to.
fn held_send(app: &mut VectorcraftApp) -> mpsc::Sender<()> {
    use std::io;
    use vectorcraft_cut::send::{Control, Port, Receipt, send};

    struct Held {
        writes: u32,
        began: mpsc::Sender<()>,
        go_on: mpsc::Receiver<()>,
    }
    impl Port for Held {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.writes += 1;
            if self.writes == 1 {
                return Ok(10);
            }
            if self.writes == 2 {
                let _ = self.began.send(());
                let _ = self.go_on.recv();
                return Ok(0);
            }
            Ok(bytes.len())
        }
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Ok(0)
        }
        fn finish(&mut self) -> io::Result<Option<Receipt>> {
            Ok(Some(Receipt::Written))
        }
        fn close(&mut self) {}
    }

    let catalog = Arc::clone(&app.cut_dialog.as_ref().unwrap().catalog);
    let p = params(&catalog, &fields(app));
    let (plan, program) = vectorcraft_engine::cmd::cutjob::program(&app.session, &p).unwrap();
    let control = Arc::new(Control::default());
    let ((began, has_begun), (release, go_on), (tell, done)) = (mpsc::channel(), mpsc::channel(), mpsc::channel());
    let shared = Arc::clone(&control);
    let worker = std::thread::spawn(move || {
        let sent = send(|| Ok(Held { writes: 0, began, go_on }), plan.language, &program, &shared);
        let _ = tell.send(sent);
    });
    let to = Some("192.168.1.20".to_string());
    app.cut_dialog.as_mut().unwrap().sending = Some(Sending { control, done, thread: Some(worker), warnings: Vec::new(), file: None, to });
    has_begun.recv().unwrap();
    release
}

/// How a canceled send of [`held_send`] is told once the cutter has taken the end of the job.
const HELD_ENDED: &str = "Sending to 192.168.1.20 stopped: sending was canceled. The blade lifts when the plotter reaches the end of what it received. To stop the cut, use the plotter's own panel.";

fn wait_for_left(app: &VectorcraftApp) {
    vectorcraft_testkit::wait_until("the send to end", || !left_running(app));
}

#[test]
fn a_send_still_running_when_cut_closes_tells_how_it_ended() {
    let mut app = opened();
    let release = held_send(&mut app);
    reopen(&mut app);
    assert!(app.ui.status.starts_with("Closing Cut stopped the send after 10 of "), "{}", app.ui.status);
    assert!(app.ui.status.ends_with("The cutter may still cut what it received."), "{}", app.ui.status);
    assert_eq!(fields(&app).text(EARLIER), Some("192.168.1.20"), "Cut names the send that still runs");
    drop(release);
    wait_for_left(&app);
    frame(&mut app);
    frame(&mut app);
    assert_eq!(app.ui.status, HELD_ENDED);
    assert_eq!(fields(&app).text(EARLIER), None);
}

/// A send of the open dialog to 192.0.2.1 that opens its connection. The opening fails once the
/// returned sender is dropped.
fn opening_send(app: &mut VectorcraftApp) -> mpsc::Sender<()> {
    use std::io;
    use vectorcraft_cut::send::{Control, Port, send};

    let catalog = Arc::clone(&app.cut_dialog.as_ref().unwrap().catalog);
    let (plan, program) = vectorcraft_engine::cmd::cutjob::program(&app.session, &params(&catalog, &fields(app))).unwrap();
    let control = Arc::new(Control::default());
    let shared = Arc::clone(&control);
    let ((opening, is_opening), (release, hold), (tell, done)) = (mpsc::channel(), mpsc::channel::<()>(), mpsc::channel());
    let worker = std::thread::spawn(move || {
        let result = send::<Box<dyn Port>>(
            || {
                opening.send(()).unwrap();
                let _ = hold.recv();
                Err(io::Error::new(io::ErrorKind::TimedOut, "the plotter did not answer"))
            },
            plan.language,
            &program,
            &shared,
        );
        let _ = tell.send(result);
    });
    app.cut_dialog.as_mut().unwrap().sending =
        Some(Sending { control, done, thread: Some(worker), warnings: Vec::new(), file: None, to: Some("192.0.2.1".into()) });
    is_opening.recv().unwrap();
    release
}

#[test]
fn an_opening_that_fails_after_cut_closes_ends_as_canceled() {
    let mut app = opened();
    let release = opening_send(&mut app);
    let ctx = app.ui_ctx.clone().unwrap();
    with(&app, |h| h.cancel_by_id(&ctx, dialog_id(KIND)));
    frame(&mut app);
    assert!(!is_open(&app));
    assert!(left_running(&app));
    let closed = app.ui.status.clone();
    assert!(closed.starts_with("Closing Cut stopped the send after 0 of "), "{closed}");
    drop(release);
    wait_for_left(&app);
    frame(&mut app);
    assert_eq!(app.ui.status, closed, "closing Cut canceled the send, so its opening did not fail");
    assert!(app.left_cut_send.is_none(), "the send is no longer followed");
    assert_eq!(require_canceled_worker_finished(&mut app), Ok(()), "another send can start");
}

#[test]
fn an_opening_that_failed_before_cut_closes_is_reported() {
    let mut app = opened();
    drop(opening_send(&mut app));
    wait_for_send(&mut app);
    // Cut closes before a frame has shown the failure.
    let ctx = app.ui_ctx.clone().unwrap();
    with(&app, |h| h.cancel_by_id(&ctx, dialog_id(KIND)));
    frame(&mut app);
    assert!(!is_open(&app));
    assert_eq!(app.ui.status, "Sending to 192.0.2.1 stopped: could not open the connection: the plotter did not answer");
    assert!(app.left_cut_send.is_none());
}

/// Cut opened over a saved document with a square, and the gate that holds the files written next.
fn opened_over_saved() -> (VectorcraftApp, Gate) {
    let (mut app, _) = crate::testing::background::app(Gate::default());
    app.services.write_shared = Some(Arc::new(|_: &str, _: &[u8]| Ok(())));
    app.now_override = Some(0.0);
    frame(&mut app);
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 72, "height": 72})).unwrap();
    app.run("file.save", json!({"path": "/docs/cut.vectorcraft"})).unwrap();
    crate::background::wait_all(&mut app);
    frame(&mut app);
    assert!(!crate::unsaved::any_dirty(&app), "the document is saved: {}", app.ui.status);
    let held = Gate::default();
    let gate = held.clone();
    app.services.write_shared = Some(Arc::new(move |_: &str, _: &[u8]| {
        gate.wait();
        Ok(())
    }));
    crate::menus::invoke(&mut app, "ui.cutDialog", json!({}));
    frame(&mut app);
    (app, held)
}

/// Changes the document under the open dialog.
fn edit(app: &mut VectorcraftApp) {
    app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 36, "height": 36})).unwrap();
    frame(app);
    assert!(crate::unsaved::any_dirty(app));
}

/// Whether the send of the open dialog was canceled; `None` when Cut has no send of its own.
fn open_send_canceled(app: &VectorcraftApp) -> Option<bool> {
    Some(app.cut_dialog.as_ref()?.sending.as_ref()?.control.canceled())
}

#[test]
fn a_quit_cancels_the_send_only_once_no_question_is_left() {
    for choice in [CloseAnswer::Cancel, CloseAnswer::DontSave, CloseAnswer::Save] {
        let (mut app, held) = opened_over_saved();
        edit(&mut app);
        let release = held_send(&mut app);
        assert_eq!(crate::unsaved::close_all(&mut app, "quit").unwrap(), json!({"pending": crate::unsaved::KIND}));
        frame(&mut app);
        assert_eq!(open_send_canceled(&app), Some(false), "{choice:?}: the question is open");

        let ctx = app.ui_ctx.clone().unwrap();
        with(&app, |h| {
            h.get_mut::<HostedUnsavedChangesDialog>().expect("the question").set_answer(choice);
            assert!(h.confirm::<HostedUnsavedChangesDialog>(&ctx));
        });
        frame(&mut app);
        frame(&mut app);
        if choice == CloseAnswer::Cancel {
            assert_eq!(open_send_canceled(&app), Some(false));
            assert!(is_open(&app) && app.closing.is_none() && !app.close_waits.any(), "the app stays as it was");
            drop(release);
            wait_for_send(&mut app);
            frame(&mut app);
            assert_eq!(reply(&app, SENT)["ok"], true, "the whole job went out");
            continue;
        }
        if choice == CloseAnswer::Save {
            assert_eq!(open_send_canceled(&app), Some(false), "the file is still being written");
            held.open();
            crate::background::wait_all(&mut app);
            frame(&mut app);
            frame(&mut app);
        }
        assert!(app.cut_dialog.is_none(), "{choice:?}: Cut closes: {}", app.ui.status);
        assert!(app.left_cut_send.as_ref().expect("the quit waits for the plotter").control.canceled(), "{choice:?}");
        assert!(!app.quits(), "{choice:?}");
        drop(release);
        wait_for_left(&app);
        frame(&mut app);
        assert!(app.quits(), "{choice:?}: {}", app.ui.status);
    }
}

#[test]
fn quit_without_waiting_for_a_file_cancels_the_send() {
    use craft::ui::dialog::PromptChoice;
    use vectorcraft_engine::cmd::recovery::MemoryStore;

    let (mut app, held) = opened_over_saved();
    app.session.recovery.set_store(Arc::new(MemoryStore::default()));
    edit(&mut app);
    let release = held_send(&mut app);
    assert_eq!(app.run("file.save", json!({"path": "/docs/again.vectorcraft"})).unwrap()["background"], true);
    assert_eq!(crate::unsaved::close_all(&mut app, "quit").unwrap(), json!({"pending": "saving"}));
    app.now_override = Some(2.0 * crate::export_progress::DELAY);
    frame(&mut app);
    assert_eq!(open_send_canceled(&app), Some(false), "a question can still follow the save");

    let paragraphs = with(&app, |h| h.get_mut::<crate::unsaved::WaitPrompt>().expect("the prompt is open").0.shown_paragraphs(&app.host));
    assert!(paragraphs.iter().any(|text| text.contains("the blade may still be down")), "{paragraphs:?}");
    let ctx = app.ui_ctx.clone().unwrap();
    with(&app, |h| {
        h.get_mut::<crate::unsaved::WaitPrompt>().expect("the prompt shows over Cut").0.set_choice(PromptChoice::Alternate);
        assert!(h.confirm::<crate::unsaved::WaitPrompt>(&ctx));
    });
    frame(&mut app);
    assert!(app.close_waits.quit_now(), "{}", app.ui.status);
    assert!(app.left_cut_send.as_ref().expect("Cut closed").control.canceled());
    held.open();
    drop(release);
    wait_for_left(&app);
}

#[test]
fn quitting_after_answering_save_warns_about_the_blade() {
    let (mut app, held) = opened_over_saved();
    edit(&mut app);
    let release = held_send(&mut app);
    assert_eq!(crate::unsaved::close_all(&mut app, "quit").unwrap(), json!({"pending": crate::unsaved::KIND}));
    frame(&mut app);

    let ctx = app.ui_ctx.clone().unwrap();
    with(&app, |h| {
        h.get_mut::<HostedUnsavedChangesDialog>().expect("the question is open").set_answer(CloseAnswer::Save);
        assert!(h.confirm::<HostedUnsavedChangesDialog>(&ctx));
    });
    frame(&mut app);
    app.now_override = Some(2.0 * crate::export_progress::DELAY);
    frame(&mut app);
    assert_eq!(open_send_canceled(&app), Some(false), "the send continues while the document is being saved");
    let paragraphs = with(&app, |h| h.get_mut::<crate::unsaved::WaitPrompt>().expect("the prompt is open").0.shown_paragraphs(&app.host));

    held.open();
    drop(release);
    assert!(paragraphs.iter().any(|text| text.contains("files are written")), "{paragraphs:?}");
    assert!(paragraphs.iter().any(|text| text.contains("the blade may still be down")), "{paragraphs:?}");
}

#[test]
fn a_window_that_cannot_ask_closes_after_the_send_while_a_script_runs() {
    let (mut app, _held) = opened_over_saved();
    let release = held_send(&mut app);
    app.session.script_frames = true;
    app.run("script.run", json!({"source": "$.writeln('running')", "name": "during-cut.js"})).unwrap();
    app.close_without_questions();
    let ctx = app.ui_ctx.clone().unwrap();
    // Only the waiting closes are pumped: a whole frame would also run the script to its end.
    crate::unsaved::pump_waiting(&mut app, &ctx);
    assert!(app.close_waits.unseen() && !app.close_waits.quit_now(), "the plotter takes the end of the job");
    drop(release);
    wait_for_left(&app);
    assert!(app.session.script_running());
    crate::unsaved::pump_waiting(&mut app, &ctx);
    assert!(app.close_waits.quit_now(), "the script does not hold the close");
    assert!(app.session.script_abandon());
}

#[test]
fn a_panel_result_that_export_closes_cut_over_reaches_the_status_line() {
    const RESULT: &str = "192.0.2.7: The settings were sent. The plotter has not confirmed them.";
    // Media of 1,000 mm gives the export a warning of its own.
    for (shown_before, media) in [(false, None), (false, Some(1000.0)), (true, None)] {
        let mut app = opened();
        let dir = vectorcraft_testkit::TempDir::new("cut-export-panel-result");
        let file = dir.join("job.plt");
        if let Some(length) = media {
            set(&mut app, "mediaLength", json!(length));
        }
        set(&mut app, PATH, json!(file.to_string_lossy()));
        let (tell, done) = mpsc::channel();
        let target = ("gcc-jaguar-v-61".to_string(), vectorcraft_cut::device::Connection::Network { address: "192.0.2.7".into() });
        let job = PanelJob { action: PANEL_WRITE, target, control: Arc::default(), done, thread: None };
        let earlier = EarlierPanel { job, to: "192.0.2.7".into() };
        set_field(&app, EARLIER_PANEL, Some(earlier.running_state()));
        app.left_cut_panel = Some(earlier);
        frame(&mut app);
        assert_eq!(reply(&app, EARLIER_PANEL)["running"], PANEL_WRITE);

        tell.send(Ok(PanelDone::Wrote(vectorcraft_cut::send::Receipt::Unconfirmed))).unwrap();
        if shown_before {
            frame(&mut app);
            assert_eq!(reply(&app, EARLIER_PANEL)["confirmed"], false);
        }
        confirm(&mut app);
        assert!(!is_open(&app) && file.exists());
        let status = &app.ui.status;
        assert_eq!(status.contains(RESULT), !shown_before, "{status}");
        assert_eq!(status.contains("older HP-GL devices"), media.is_some(), "{status}");
    }
}

#[test]
fn quit_cancels_the_send_and_waits_for_its_end() {
    let (mut app, _held) = opened_over_saved();
    let release = held_send(&mut app);
    assert!(crate::unsaved::quit_waits(&mut app));
    assert!(app.cut_dialog.is_none(), "Cut closes, so that the quit can go on");
    assert!(app.left_cut_send.as_ref().unwrap().control.canceled());
    drop(release);
    wait_for_left(&app);
    frame(&mut app);
    assert!(!app.close_waits.any(), "the quit went on");
    assert!(app.left_cut_send.is_none());
}

/// Pauses the cutter in its second finish call. The worker has published Confirming by then.
fn hold_confirmation(app: &mut VectorcraftApp) -> mpsc::Sender<()> {
    use std::io;
    use vectorcraft_cut::send::{Control, Port, Receipt, send};

    struct Silent {
        polls: u32,
        waiting: mpsc::Sender<()>,
        release: mpsc::Receiver<()>,
    }
    impl Port for Silent {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            Ok(bytes.len())
        }
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Ok(0)
        }
        fn finish(&mut self) -> io::Result<Option<Receipt>> {
            self.polls += 1;
            match self.polls {
                1 => Ok(None),
                2 => {
                    let _ = self.waiting.send(());
                    let _ = self.release.recv();
                    Ok(None)
                }
                _ => Ok(Some(Receipt::Confirmed)),
            }
        }
        fn close(&mut self) {}
    }

    let catalog = Arc::clone(&app.cut_dialog.as_ref().unwrap().catalog);
    let (plan, program) = vectorcraft_engine::cmd::cutjob::program(&app.session, &params(&catalog, &fields(app))).unwrap();
    let control = Arc::new(Control::default());
    let ((waiting, is_waiting), (let_go, release), (tell, done)) = (mpsc::channel(), mpsc::channel(), mpsc::channel());
    let shared = Arc::clone(&control);
    let worker = std::thread::spawn(move || {
        let sent = send(|| Ok(Silent { polls: 0, waiting, release }), plan.language, &program, &shared);
        let _ = tell.send(sent);
    });
    app.cut_dialog.as_mut().unwrap().sending = Some(Sending { control, done, thread: Some(worker), warnings: Vec::new(), file: None, to: None });
    is_waiting.recv().unwrap();
    let_go
}

#[test]
fn stop_waiting_ends_a_send_whose_cutter_does_not_take_the_end() {
    let mut app = opened();
    let release = hold_confirmation(&mut app);
    show_sending(&mut app);
    assert_eq!(reply(&app, SENDING)["stage"], CONFIRMING);
    let (action, _) = send_button(&fields(&app));
    send_pressed(&mut app, action);
    drop(release);
    wait_for_send(&mut app);
    show_sending(&mut app);
    let sent = reply(&app, SENT);
    assert_eq!((&sent["ok"], &sent["confirmed"]), (&json!(true), &json!(false)), "{sent}");
    assert!(sent_text(&sent).ends_with("The blade may still be down. Lift it on the plotter before the next job."), "{sent}");
}

#[test]
fn cancel_send_drawn_before_confirmation_lets_the_cutter_take_the_end() {
    let (app, mut fixture) = clickable();
    set_field(&app.borrow(), SENDING, Some(FieldValue::Json(json!({"stage": "sending"}))));
    fixture.settle();
    let at = fixture.by_label("Cancel Send").unwrap().center();
    let button = |pressed: bool| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    fixture.frame(vec![egui::Event::PointerMoved(at)]).frame(vec![button(true)]);
    // The cutter has the whole job by the frame that reads the click.
    let release = hold_confirmation(&mut app.borrow_mut());
    fixture.frame(vec![button(false)]);
    assert!(app.borrow().cut_dialog.as_ref().unwrap().sending.as_ref().unwrap().control.canceled(), "the click was read");
    assert_eq!(reply(&app.borrow(), SENDING)["stage"], CONFIRMING);
    drop(release);
    wait_for_send(&mut app.borrow_mut());
    fixture.settle();
    let sent = reply(&app.borrow(), SENT);
    assert_eq!(sent["ok"], true, "{sent}");
    assert_ne!(sent["confirmed"], false, "{sent}");
}

#[test]
fn a_connection_that_automation_changes_is_named_until_the_person_changes_it() {
    for key in ["address", "machine"] {
        let mut app = opened();
        set_address(&mut app, "10.0.0.1");
        assert_eq!(fields(&app).text(CHANGED), None, "the person chose it");
        app.ui.answering_control = true;
        if key == "address" {
            put(&mut app, key, json!("10.0.0.9"));
        } else {
            put(&mut app, key, json!("generic-gpgl"));
        }
        sync(&mut app);
        app.ui.answering_control = false;
        frame(&mut app);
        frame(&mut app);
        let named = fields(&app).text(CHANGED).map(str::to_string);
        assert!(named.is_some(), "{key}");
        if key == "address" {
            assert_eq!(named.as_deref(), Some("10.0.0.9"));
        }
        set_address(&mut app, "10.0.0.2");
        assert_eq!(fields(&app).text(CHANGED), None, "{key}: the person chose the address");
    }
}

#[test]
fn automation_sets_the_file_and_none_of_what_the_dialog_tells() {
    let app = opened();
    let ctx = app.ui_ctx.clone().unwrap();
    let set = |key: &str, value: Value| with(&app, |h| h.set_json_field(&ctx, dialog_id(KIND), key, value));
    set(PATH, json!("job.plt")).unwrap();
    assert_eq!(fields(&app).text(PATH), Some("job.plt"));
    assert!(set(PATH, json!(3)).is_err());
    for (key, value) in [(CHANGED, json!("")), (SENDING, json!({"stage": "sending"})), (SENT, json!({"ok": true})), (EARLIER, json!("10.0.0.1"))] {
        assert!(set(key, value).is_err(), "{key}");
        assert!(fields(&app).get(key).is_none(), "{key}");
    }
}

#[test]
fn an_automated_destination_change_is_a_live_warning() {
    let (app, mut fixture) = clickable();
    put(&mut app.borrow_mut(), "connection", json!("network"));
    put(&mut app.borrow_mut(), "address", json!("10.0.0.1"));
    fixture.settle();
    fixture.key(egui::Key::Tab, egui::Modifiers::NONE).settle();
    {
        let mut app = app.borrow_mut();
        app.ui.answering_control = true;
        put(&mut app, "address", json!("10.0.0.9"));
        sync(&mut app);
        app.ui.answering_control = false;
    }
    fixture.settle();
    let warning = "The connection was changed by automation: 10.0.0.9.";
    let tree = fixture.platform_tree();
    assert!(
        tree.update().nodes.iter().any(|(id, node)| {
            id.0 != tree.focused_key().raw() && node.label() == Some(warning) && node.live() == Some(egui::accesskit::Live::Polite)
        }),
        "{warning} should be announced without moving focus to it"
    );
}

#[test]
fn the_warning_to_lift_the_blade_is_live() {
    let (app, mut fixture) = clickable();
    let ended = json!({"ok": false, "message": "sending was canceled", "sent": 512, "total": 2048, "end": "missing"});
    let warning = partial_text(&ended).unwrap();
    set_field(&app.borrow(), SENT, Some(FieldValue::Json(ended)));
    fixture.settle();
    let tree = fixture.platform_tree();
    assert!(
        tree.update().nodes.iter().any(|(_, node)| { node.label() == Some(warning.as_str()) && node.live() == Some(egui::accesskit::Live::Polite) }),
        "{warning}"
    );
}

#[test]
fn a_send_that_waits_says_for_what_and_a_canceled_one_whether_the_blade_lifts() {
    let waiting = |stage: &str, to: Value| waiting_text(&json!({"stage": stage, "to": to}));
    assert!(waiting("sending", Value::Null).ends_with("Cancel Send stops sending; the plotter still cuts what it has received."));
    assert!(waiting(CONFIRMING, json!("10.0.0.1")).starts_with("All bytes were sent to 10.0.0.1. "));
    assert!(waiting(CONFIRMING, Value::Null).starts_with("All bytes were sent. "));
    assert!(waiting(STOPPING, Value::Null).ends_with("the blade may still be down."));
    let missing = partial_text(&json!({"ok": false, "sent": 512, "total": 2048, "end": "missing"})).unwrap();
    assert!(missing.starts_with("At least 512 of 2048 bytes") && missing.ends_with("Lift it on the plotter before the next job."), "{missing}");
}

#[test]
fn send_writes_the_exported_program_to_a_network_cutter_and_reports_it() {
    use std::io::Read as _;

    let (app, mut fixture) = clickable();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let ctx = fixture.ctx().clone();
    let set = |key: &str, value: Value| with(&app.borrow(), |h| h.set_json_field(&ctx, dialog_id(KIND), key, value)).unwrap();
    set("machine", json!("generic-gpgl"));
    set("connection", json!("network"));
    let address = listener.local_addr().unwrap().to_string();
    set("address", json!(address));
    fixture.settle();
    let expected = {
        let mut app = app.borrow_mut();
        let catalog = Arc::clone(&app.cut_dialog.as_ref().unwrap().catalog);
        let p = params(&catalog, &fields(&app));
        let exported = app.run("cut.export", p).unwrap();
        vectorcraft_format::base64_decode(exported["dataBase64"].as_str().unwrap()).unwrap()
    };
    click(&mut fixture, "Send");
    let mut cutter = accept_send(&app.borrow(), &listener);
    let mut got = Vec::new();
    // The read ends once the job has ended, which is what runs it on some machines.
    cutter.read_to_end(&mut got).unwrap();
    assert_eq!(got, expected);
    // The cutter closes its side, which confirms the job.
    drop(cutter);
    wait_for_send(&mut app.borrow_mut());
    fixture.settle();
    let f = fields(&app.borrow());
    assert!(f.get(SENDING).is_none());
    let sent = json!({"ok": true, "bytes": expected.len(), "to": address, "warnings": []});
    assert_eq!(f.get(SENT), Some(&FieldValue::Json(sent)));
    assert!(fixture.by_label("Send").is_some(), "the button is Send again once the job is sent");
    // The connection is remembered with the machine's other settings.
    assert_eq!(app.borrow().ui.cut["presets"]["generic-gpgl"]["connection"], "network");
}

/// Sets the machine's network address, as the person does.
fn set_address(app: &mut VectorcraftApp, address: &str) {
    set(app, "connection", json!("network"));
    set(app, "address", json!(address));
}

/// The address the open dialog sends to, or `None` when it sends over another connection.
fn sends_to(app: &VectorcraftApp) -> Option<String> {
    let f = fields(app);
    f.text("connection").filter(|kind| *kind == "network").and_then(|_| f.text("address")).map(str::to_string)
}

/// Closes Cut and opens it again.
fn reopen(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx.clone().unwrap();
    with(app, |h| h.cancel_by_id(&ctx, dialog_id(KIND)));
    frame(app);
    frame(app);
    assert!(!is_open(app));
    crate::menus::invoke(app, "ui.cutDialog", json!({}));
    frame(app);
}

#[test]
fn each_machine_keeps_its_own_connection() {
    let mut app = opened();
    assert_eq!(fields(&app).text("machine"), Some("generic-hpgl"));
    set_address(&mut app, "10.0.0.1");
    dry_run(&mut app).unwrap();
    set(&mut app, "machine", json!("generic-gpgl"));
    assert_eq!(sends_to(&app), None, "the other machine has no connection yet");
    set_address(&mut app, "10.0.0.2");
    dry_run(&mut app).unwrap();
    for reopened in [false, true] {
        if reopened {
            reopen(&mut app);
            assert_eq!(fields(&app).text("machine"), Some("generic-gpgl"));
        }
        assert_eq!(sends_to(&app).as_deref(), Some("10.0.0.2"), "{reopened}");
        set(&mut app, "machine", json!("generic-hpgl"));
        assert_eq!(sends_to(&app).as_deref(), Some("10.0.0.1"), "{reopened}");
        set(&mut app, "machine", json!("generic-gpgl"));
    }
    // An address given together with the machine is kept.
    put(&mut app, "machine", json!("generic-hpgl"));
    put(&mut app, "address", json!("10.0.0.3"));
    frame(&mut app);
    assert_eq!(sends_to(&app).as_deref(), Some("10.0.0.3"));
}

#[test]
fn a_connection_saved_for_all_machines_goes_to_the_machine_saved_with_it() {
    let mut app = app();
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 72, "height": 72})).unwrap();
    app.ui.cut = json!({
        "machine": "generic-gpgl", "copies": 2, "connection": "network", "address": "10.0.0.1", "baud": 19200,
        "presets": {"generic-gpgl": {"toolSpeed": 4}, "generic-hpgl": {"passes": 2}},
    });
    crate::menus::invoke(&mut app, "ui.cutDialog", json!({}));
    frame(&mut app);
    assert_eq!(sends_to(&app).as_deref(), Some("10.0.0.1"));
    assert_eq!((fields(&app).int("toolSpeed"), fields(&app).int("copies")), (Some(4), Some(2)));
    set(&mut app, "machine", json!("generic-hpgl"));
    assert_eq!(sends_to(&app), None, "no other machine takes it over");
    assert_ne!(fields(&app).text("address"), Some("10.0.0.1"));
    assert_eq!(fields(&app).int("baud"), Some(DEFAULT_BAUD));
    // Settings remembered for another machine keep the connection with the first one.
    dry_run(&mut app).unwrap();
    for key in CONNECTION_KEYS {
        assert!(app.ui.cut.get(key).is_none(), "{key}: {}", app.ui.cut);
    }
    let kept = &app.ui.cut["presets"]["generic-gpgl"];
    assert_eq!(*kept, json!({"toolSpeed": 4, "connection": "network", "address": "10.0.0.1", "baud": 19200}));
    assert_eq!(app.ui.cut["presets"]["generic-hpgl"]["passes"], 2);

    // A machine with a connection of its own keeps it.
    app.ui.cut = json!({
        "machine": "generic-gpgl", "connection": "network", "address": "10.0.0.1",
        "presets": {"generic-gpgl": {"connection": "serial"}},
    });
    reopen(&mut app);
    assert_eq!(fields(&app).text("connection"), Some("serial"));
    assert_ne!(fields(&app).text("address"), Some("10.0.0.1"));
}

#[test]
fn automation_s_dry_run_and_export_keep_the_connection_saved_before() {
    let dir = vectorcraft_testkit::TempDir::new("cut-automation-connection");
    for export in [false, true] {
        for saved in [Some("10.0.0.1"), None] {
            let mut app = opened();
            if let Some(address) = saved {
                set_address(&mut app, address);
                dry_run(&mut app).unwrap();
            }
            let before = app.ui.cut["presets"]["generic-hpgl"].clone();
            // As while a control or MCP request is answered.
            app.ui.answering_control = true;
            set_address(&mut app, "10.0.0.9");
            set(&mut app, "copies", json!(3));
            if export {
                let file = dir.join(format!("job-{}.plt", saved.is_some()));
                set(&mut app, PATH, json!(file.to_string_lossy()));
                let (catalog, given) = (Arc::clone(&app.cut_dialog.as_ref().unwrap().catalog), fields(&app));
                super::confirm(&mut app, &catalog, &given).unwrap();
            } else {
                dry_run(&mut app).unwrap();
            }
            app.ui.answering_control = false;
            assert_eq!(app.ui.cut["copies"], 3, "{export} {saved:?}: the other settings are remembered");
            let after = &app.ui.cut["presets"]["generic-hpgl"];
            for key in CONNECTION_KEYS {
                assert_eq!(after.get(key), before.get(key), "{export} {saved:?}: {key}");
            }
            reopen(&mut app);
            assert_eq!(sends_to(&app).as_deref(), saved, "{export}: where the person's next Send goes");
        }
    }
}

#[test]
fn automation_s_dry_run_for_another_machine_keeps_the_machine_cut_opens_with() {
    for saved in [true, false] {
        let mut app = opened();
        if saved {
            set_address(&mut app, "10.0.0.1");
            dry_run(&mut app).unwrap();
        }
        app.ui.answering_control = true;
        set(&mut app, "machine", json!("generic-gpgl"));
        set(&mut app, "passes", json!(3));
        dry_run(&mut app).unwrap();
        app.ui.answering_control = false;
        assert_eq!(app.ui.cut["presets"]["generic-gpgl"]["passes"], 3, "{saved}");
        reopen(&mut app);
        assert_eq!(fields(&app).text("machine"), Some("generic-hpgl"), "{saved}");
        assert_eq!(sends_to(&app).as_deref(), saved.then_some("10.0.0.1"), "{saved}");
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", target_os = "freebsd"))]
#[test]
fn a_remembered_usb_cutter_is_chosen_only_while_it_is_listed_at_its_location() {
    let mut app = opened();
    let listing = |usb: &[(&str, &str)]| {
        let mut catalog = Catalog::read(&Session::new().execute("cut.machines", &json!({})).unwrap());
        catalog.usb = usb.iter().map(|(at, name)| UsbCutter { at: at.to_string(), name: name.to_string(), serial: None }).collect();
        Arc::new(catalog)
    };
    let chosen = |app: &VectorcraftApp, usb: &[(&str, &str)]| preset(app, &listing(usb), "generic-hpgl")["usbDevice"].clone();
    let mut given = fields(&app);
    given.set("connection", "usb");
    given.set("usbDevice", "1-7");
    remember(&mut app, &listing(&[("1-7", "A (USB 1-7)")]), &given);
    for (usb, expected) in [
        (&[("1-7", "A (USB 1-7)")][..], "1-7"),
        (&[("1-7", "B (USB 1-7)")], FIRST_CUTTER),
        (&[("1-8", "A (USB 1-8)")], FIRST_CUTTER),
        (&[], FIRST_CUTTER),
    ] {
        assert_eq!(chosen(&app, usb), expected, "{usb:?}");
    }
    // A location saved without the cutter's name does not tell which cutter it was.
    app.ui.cut = json!({"machine": "generic-hpgl", "connection": "usb", "usbDevice": "1-7"});
    assert_eq!(chosen(&app, &[("1-7", "A (USB 1-7)")]), FIRST_CUTTER);
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", target_os = "freebsd"))]
fn usb_serial_listing(usb: &[(&str, Option<&str>)]) -> Arc<Catalog> {
    let mut catalog = Catalog::read(&Session::new().execute("cut.machines", &json!({})).unwrap());
    catalog.usb =
        usb.iter().map(|(at, serial)| UsbCutter { at: (*at).into(), name: format!("A (USB {at})"), serial: serial.map(str::to_string) }).collect();
    Arc::new(catalog)
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", target_os = "freebsd"))]
#[test]
fn a_remembered_usb_cutter_is_told_from_another_of_its_model_by_its_serial_number() {
    let mut app = opened();
    // Each row is a location and a serial number; all the cutters are of one model.
    let listing = usb_serial_listing;
    let chosen = |app: &VectorcraftApp, usb: &[(&str, Option<&str>)]| preset(app, &listing(usb), "generic-hpgl")["usbDevice"].clone();
    let mut given = fields(&app);
    given.set("connection", "usb");
    given.set("usbDevice", "1-7");
    remember(&mut app, &listing(&[("1-7", Some("S1")), ("1-8", Some("S2"))]), &given);
    assert_eq!(app.ui.cut["presets"]["generic-hpgl"][USB_SERIAL], "S1");
    for (usb, expected) in [
        (&[("1-7", Some("S1")), ("1-8", Some("S2"))][..], "1-7"),
        // Plugged in the other way around, and into another place.
        (&[("1-7", Some("S2")), ("1-8", Some("S1"))], "1-8"),
        (&[("2-3", Some("S1"))], "2-3"),
        // Another cutter, or one that does not tell, is at the location.
        (&[("1-7", Some("S2"))], MISSING_CUTTER),
        (&[("1-7", None)], MISSING_CUTTER),
        (&[], MISSING_CUTTER),
        // Two that report the same number are told apart by their location.
        (&[("1-6", Some("S1")), ("1-7", Some("S1"))], "1-7"),
        (&[("1-5", Some("S1")), ("1-6", Some("S1"))], MISSING_CUTTER),
    ] {
        assert_eq!(chosen(&app, usb), expected, "{usb:?}");
    }
    // A job does not go to the other cutter, and the missing one stays remembered.
    let other = listing(&[("1-7", Some("S2"))]);
    let mut missing = given.clone();
    missing.set("usbDevice", MISSING_CUTTER);
    assert_eq!(connection(&other, &missing), Err(CUTTER_IS_MISSING.to_string()));
    let before = app.ui.cut["presets"]["generic-hpgl"].clone();
    remember(&mut app, &other, &missing);
    let kept = &app.ui.cut["presets"]["generic-hpgl"];
    for key in ["usbDevice", USB_NAME, USB_SERIAL] {
        assert_eq!(kept[key], before[key], "{key}");
    }
    for (device, offered) in [(FIRST_CUTTER, false), (MISSING_CUTTER, true)] {
        missing.set("usbDevice", device);
        let row = connection_row(&other, &missing, "usbDevice").unwrap();
        let ParamKind::Choice { options, .. } = &row.kind else { panic!("a choice") };
        assert_eq!(options.iter().any(|(id, _)| id == MISSING_CUTTER), offered, "{device}");
    }
    // While automation acts, the cutter remembered for the person stays, with its serial number.
    given.set("usbDevice", "1-8");
    app.ui.answering_control = true;
    remember(&mut app, &listing(&[("1-7", Some("S1")), ("1-8", Some("S2"))]), &given);
    app.ui.answering_control = false;
    let kept = &app.ui.cut["presets"]["generic-hpgl"];
    assert_eq!((&kept["usbDevice"], &kept[USB_SERIAL]), (&json!("1-7"), &json!("S1")));
    // A cutter saved with no serial number keeps the rule of its name and location.
    app.ui.cut = json!({"machine": "generic-hpgl", "presets": {"generic-hpgl": {"connection": "usb", "usbDevice": "1-7", "usbName": "A (USB 1-7)"}}});
    assert_eq!(chosen(&app, &[("1-7", Some("S1"))]), "1-7");
    // A cutter without one that is chosen next leaves no number behind.
    given.set("usbDevice", "1-7");
    remember(&mut app, &listing(&[("1-7", None)]), &given);
    let kept = &app.ui.cut["presets"]["generic-hpgl"];
    assert_eq!((&kept["usbDevice"], kept.get(USB_SERIAL)), (&json!("1-7"), None));
    // A number that another connected cutter reports too tells the cutter only together with its location.
    remember(&mut app, &listing(&[("1-7", Some("S1")), ("1-8", Some("S1"))]), &given);
    for (usb, expected) in
        [(&[("1-7", Some("S1"))][..], "1-7"), (&[("1-8", Some("S1"))], MISSING_CUTTER), (&[("1-7", Some("S3")), ("1-9", Some("S1"))], MISSING_CUTTER)]
    {
        assert_eq!(chosen(&app, usb), expected, "{usb:?}");
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", target_os = "freebsd"))]
#[test]
fn saving_a_usb_cutter_again_keeps_its_shared_serial_ambiguous() {
    let mut app = opened();
    let mut given = fields(&app);
    given.set("connection", "usb");
    given.set("usbDevice", "1-7");
    remember(&mut app, &usb_serial_listing(&[("1-7", Some("S1")), ("1-8", Some("S1"))]), &given);

    let alone = usb_serial_listing(&[("1-7", Some("S1"))]);
    let reopened = opening(&app, &alone);
    assert_eq!(reopened.text("usbDevice"), Some("1-7"));
    remember(&mut app, &alone, &reopened);

    let other = usb_serial_listing(&[("2-3", Some("S1"))]);
    assert_eq!(opening(&app, &other).text("usbDevice"), Some(MISSING_CUTTER));

    // A different serial number can still be matched when its cutter moves.
    remember(&mut app, &usb_serial_listing(&[("1-7", Some("S2"))]), &given);
    let moved = usb_serial_listing(&[("2-3", Some("S2"))]);
    assert_eq!(opening(&app, &moved).text("usbDevice"), Some("2-3"));
}

/// The row `key` of the connection that `fields` choose, when it is shown.
#[cfg(not(target_arch = "wasm32"))]
fn connection_row(catalog: &Catalog, fields: &DialogFields, key: &str) -> Option<Param> {
    connection_rows(catalog, fields).into_iter().find(|row| row.key == key && row.shown)
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn the_network_port_of_the_machine_is_told_only_for_a_network_connection() {
    let catalog = Catalog::read(&Session::new().execute("cut.machines", &json!({})).unwrap());
    let note = |machine: &str, kind: &str| {
        let fields = DialogFields::from_pairs([("machine", machine), ("connection", kind)]);
        connection_row(&catalog, &fields, "networkNote").map(|row| match row.kind {
            ParamKind::ReadOnlyText { text, .. } => text.as_str().to_string(),
            other => panic!("the note is not a text: {other:?}"),
        })
    };
    let raw = note("summa-s2-75", "network").unwrap();
    assert!(raw.starts_with("This machine takes jobs on port 9100. To see the cutter's address"), "{raw}");
    for machine in ["graphtec-ce8000-40", "graphtec-fc8600-60", "gcc-jaguar-vi-61"] {
        let told = note(machine, "network").unwrap();
        assert!(told.starts_with("This machine has a network port.") && !told.contains("9100"), "{machine}: {told}");
    }
    assert_eq!(note("generic-hpgl", "network"), None, "no port is documented");
    for kind in ["usb", "serial", "file"] {
        assert_eq!(note("summa-s2-75", kind), None, "{kind}");
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn the_flow_control_chosen_is_used_and_remembered_for_the_machine() {
    use vectorcraft_cut::device::{Connection, Flow};

    let serial = |flow| Ok(Connection::Serial { path: "COM3".into(), baud: 9600, flow });
    let mut given = DialogFields::from_pairs([("connection", "serial"), ("serialPort", "COM3")]);
    assert_eq!(connection(&Catalog::default(), &given), serial(Flow::None), "settings saved without it");
    for (id, flow) in [("none", Flow::None), ("software", Flow::Software), ("hardware", Flow::Hardware)] {
        given.set("flow", id);
        assert_eq!(connection(&Catalog::default(), &given), serial(flow), "{id}");
    }
    given.set("flow", "dtr");
    assert_eq!(connection(&Catalog::default(), &given), Err("unknown flow control \"dtr\"".to_string()));
    // A saved value of another type is no missing value.
    for key in ["flow", "baud"] {
        let mut wrong = DialogFields::from_pairs([("connection", "serial"), ("serialPort", "COM3")]);
        wrong.set(key, FieldValue::Bool(true));
        assert!(connection(&Catalog::default(), &wrong).is_err(), "{key}");
    }

    let mut app = opened();
    assert_eq!(fields(&app).text("flow"), Some("none"));
    set(&mut app, "connection", json!("serial"));
    set(&mut app, "flow", json!("software"));
    dry_run(&mut app).unwrap();
    set(&mut app, "machine", json!("generic-gpgl"));
    assert_eq!(fields(&app).text("flow"), Some("none"), "the other machine has its own");
    // What automation chooses is not kept.
    set(&mut app, "machine", json!("generic-hpgl"));
    app.ui.answering_control = true;
    set(&mut app, "flow", json!("hardware"));
    dry_run(&mut app).unwrap();
    app.ui.answering_control = false;
    reopen(&mut app);
    assert_eq!((fields(&app).text("connection"), fields(&app).text("flow")), (Some("serial"), Some("software")));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn the_flatpak_app_offers_no_serial_port_and_says_why() {
    let given = DialogFields::from_pairs([("connection", "serial"), ("serialPort", "/dev/ttyS0")]);
    for flatpak in [false, true] {
        let catalog = Catalog { flatpak, ..Catalog::default() };
        let choice = connection_row(&catalog, &given, "connection").unwrap();
        assert_eq!(choice.option_enabled("serial"), !flatpak);
        assert!(choice.option_enabled("network") && choice.option_enabled("file"), "{flatpak}");
        let port = connection_row(&catalog, &given, "serialPort").unwrap();
        assert_eq!(port.enabled(&given), !flatpak);
        for key in ["baud", "flow"] {
            assert_eq!(connection_row(&catalog, &given, key).is_some(), !flatpak, "{key}");
        }
        let sent = connection(&catalog, &given);
        assert_eq!(sent.as_ref().err().map(String::as_str), flatpak.then_some(SERIAL_IN_FLATPAK), "{sent:?}");
    }
}

#[test]
fn a_send_names_its_destination_and_says_when_the_cutter_takes_nothing() {
    use std::io;
    use vectorcraft_cut::send::{Control, Port, Receipt, STALLED_WRITES, send};

    /// Takes nothing. The write after the send is called stalled tells so and waits to be let go.
    struct Paused {
        writes: u32,
        stalled: mpsc::Sender<()>,
        go_on: mpsc::Receiver<()>,
    }
    impl Port for Paused {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            self.writes += 1;
            if self.writes > STALLED_WRITES {
                let _ = self.stalled.send(());
                let _ = self.go_on.recv();
            }
            Ok(0)
        }
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Ok(0)
        }
        fn finish(&mut self) -> io::Result<Option<Receipt>> {
            Ok(Some(Receipt::Written))
        }
        fn close(&mut self) {}
    }

    let mut app = opened();
    let catalog = Arc::clone(&app.cut_dialog.as_ref().unwrap().catalog);
    let p = params(&catalog, &fields(&app));
    let (plan, program) = vectorcraft_engine::cmd::cutjob::program(&app.session, &p).unwrap();
    let total = program.to_stream().len();
    let control = Arc::new(Control::default());
    let ((stalled, is_stalled), (let_go, go_on), (tell, done)) = (mpsc::channel(), mpsc::channel(), mpsc::channel());
    let shared = Arc::clone(&control);
    let worker = std::thread::spawn(move || {
        let sent = send(|| Ok(Paused { writes: 0, stalled, go_on }), plan.language, &program, &shared);
        let _ = tell.send(sent);
    });
    let to = Some("192.168.1.20".to_string());
    app.cut_dialog.as_mut().unwrap().sending = Some(Sending { control, done, thread: Some(worker), warnings: Vec::new(), file: None, to });
    is_stalled.recv().unwrap();
    show_sending(&mut app);
    assert_eq!(reply(&app, SENDING), json!({"stage": "sending", "sent": 0, "total": total, "stalled": true, "to": "192.168.1.20"}));
    // Cancel Send: the cutter still takes nothing.
    send_pressed(&mut app, CANCEL_SEND);
    drop(let_go);
    wait_for_send(&mut app);
    show_sending(&mut app);
    let canceled = reply(&app, SENT);
    assert_eq!((&canceled["ok"], &canceled["message"]), (&json!(false), &json!("sending was canceled")));
    assert_eq!(failed_text(&canceled), "Sending to 192.168.1.20 stopped: sending was canceled");
}

#[test]
fn the_progress_and_the_result_of_a_send_name_the_cutter() {
    assert_eq!(sending_text(Some("10.0.0.1"), 512, 2048), "Sending to 10.0.0.1: 512 of 2048 bytes.");
    assert_eq!(sending_text(None, 512, 2048), "Sending: 512 of 2048 bytes.");
    for (sent, text) in [
        (json!({"bytes": 12, "to": "10.0.0.1"}), "Sent 12 bytes to 10.0.0.1."),
        (
            json!({"bytes": 12, "to": "10.0.0.1", "confirmed": false}),
            "Sent 12 bytes to 10.0.0.1. The plotter has not confirmed that it took all of them.",
        ),
        (json!({"bytes": 12, "to": "/dev/ttyUSB0"}), "Sent 12 bytes to /dev/ttyUSB0."),
    ] {
        assert_eq!(sent_text(&sent), text);
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_destination_is_named_by_its_address_port_or_usb_device() {
    use vectorcraft_cut::device::{Connection, Flow};

    let cutter = UsbCutter { at: "1-7".into(), name: "Cutter (USB 1-7)".into(), serial: None };
    let catalog = Catalog { usb: vec![cutter], ..Catalog::default() };
    let usb = |location: Option<&str>| Connection::Usb { location: location.map(str::to_string), machine: None };
    for (connection, name) in [
        (Connection::Network { address: "10.0.0.1:9100".into() }, Some("10.0.0.1:9100")),
        (Connection::Serial { path: "/dev/ttyUSB0".into(), baud: 9600, flow: Flow::None }, Some("/dev/ttyUSB0")),
        (usb(Some("1-7")), Some("Cutter (USB 1-7)")),
        (usb(Some("2-1")), Some("2-1")),
        (usb(None), None),
        (Connection::File { path: "job.plt".into() }, None),
    ] {
        assert_eq!(destination(&catalog, &connection).as_deref(), name, "{connection:?}");
    }
}

#[test]
fn send_reports_a_missing_value_or_a_connection_that_fails() {
    let (app, mut fixture) = clickable();
    let ctx = fixture.ctx().clone();
    let set = |key: &str, value: Value| with(&app.borrow(), |h| h.set_json_field(&ctx, dialog_id(KIND), key, value)).unwrap();
    let sent = |app: &VectorcraftApp| match fields(app).get(SENT) {
        Some(FieldValue::Json(v)) => v.clone(),
        other => panic!("{other:?}"),
    };
    set("connection", json!("file"));
    fixture.settle();
    click(&mut fixture, "Send");
    fixture.settle();
    let missing = sent(&app.borrow());
    assert_eq!(missing["ok"], false);
    assert!(missing["message"].as_str().is_some_and(|m| m.contains("file or device")), "{missing}");
    assert!(app.borrow().cut_dialog.as_ref().unwrap().sending.is_none(), "nothing was started");
    // A port nothing listens on refuses the connection.
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = closed.local_addr().unwrap().to_string();
    drop(closed);
    set("connection", json!("network"));
    set("address", json!(address));
    fixture.settle();
    click(&mut fixture, "Send");
    wait_for_send(&mut app.borrow_mut());
    fixture.settle();
    let refused = sent(&app.borrow());
    assert_eq!(refused["ok"], false);
    assert!(refused["message"].as_str().is_some_and(|m| m.contains("could not open the connection")), "{refused}");
    // The failure keeps how far the send got: nothing went out.
    assert_eq!(refused["sent"], 0, "{refused}");
    assert!(refused["total"].as_u64().is_some(), "{refused}");
    assert_eq!(partial_text(&refused), None);
    // The file the document was read from, when reading it left things out, is not written over.
    let dir = vectorcraft_testkit::TempDir::new("cut-send-lossy-source");
    let source = dir.join("art.eps");
    std::fs::write(&source, b"%!PS").unwrap();
    {
        let mut app = app.borrow_mut();
        let st = app.session.doc_mut().unwrap();
        st.imported_from = Some(source.to_string_lossy().into_owned());
        st.import_losses = vec!["hidden text".into()];
    }
    set("connection", json!("file"));
    set("devicePath", json!(source.to_string_lossy()));
    fixture.settle();
    click(&mut fixture, "Send");
    fixture.settle();
    let lossy = sent(&app.borrow());
    assert_eq!(lossy["ok"], false);
    assert!(lossy["message"].as_str().is_some_and(|m| m.contains("read from")), "{lossy}");
    assert!(app.borrow().cut_dialog.as_ref().unwrap().sending.is_none(), "nothing was started");
    assert_eq!(std::fs::read(&source).unwrap(), b"%!PS");
}

#[test]
fn send_does_not_write_a_file_outside_the_folders_automation_may_write() {
    use vectorcraft_engine::file_access;

    let mut app = opened();
    let (inside, outside) = (vectorcraft_testkit::TempDir::new("cut-send-root-in"), vectorcraft_testkit::TempDir::new("cut-send-root-out"));
    let roots = file_access::AutomationRoots::new(&[inside.as_path()], &[inside.as_path()]).unwrap();
    let target = outside.join("job.plt");
    set(&mut app, "connection", json!("file"));
    set(&mut app, "devicePath", json!(target.to_string_lossy()));
    let started = file_access::confine(roots.as_ref(), || start_send(&mut app));
    wait_for_send(&mut app);
    assert!(started.is_err(), "the send started");
    assert!(app.cut_dialog.as_ref().unwrap().sending.is_none(), "nothing was started");
    assert!(!target.exists());
}

/// The Send worker refuses a link created after planning, even when the destination is named PDF.
#[test]
fn send_refuses_a_late_link_to_the_drawing() {
    use vectorcraft_cut::device::Connection;
    use vectorcraft_cut::send::{Control, SendError, send};

    const REPLACES_DRAWING: &str = "would replace the drawing with another format";
    const ORIGINAL: &[u8] = b"the open drawing";

    for (losses, refusal) in [(vec![], REPLACES_DRAWING), (vec!["hidden layers".to_string()], "hidden layers")] {
        let mut app = opened();
        let dir = vectorcraft_testkit::TempDir::new("cut-send-drawing");
        let (drawing, target) = (dir.join("drawing.pdf"), dir.join("job.pdf"));
        std::fs::write(&drawing, ORIGINAL).unwrap();
        let st = app.session.doc_mut().unwrap();
        st.imported_from = Some(drawing.to_string_lossy().into_owned());
        st.import_losses = losses;
        let (plan, program) = vectorcraft_engine::cmd::cutjob::program(&app.session, &json!({})).unwrap();
        let source = fileio::lossy_source(app.session.doc().unwrap(), &json!({}));
        std::fs::hard_link(&drawing, &target).unwrap();

        let connection = Connection::File { path: target };
        let control = Control::default();
        let sent = send(|| open_send_connection(&connection, source, plan.language, &control), plan.language, &program, &control);
        assert!(matches!(sent, Err(SendError::Open(ref e)) if e.to_string().contains(refusal)), "{refusal}: {sent:?}");
        assert_eq!(std::fs::read(&drawing).unwrap(), ORIGINAL, "{refusal}");
    }
}

/// Finding the document's files can wait for a folder that does not answer, so the press starts the
/// send, and the send's own thread refuses a link to one of them.
#[test]
fn a_link_to_the_drawing_is_refused_by_the_send_s_own_thread() {
    const ORIGINAL: &[u8] = b"the open drawing";

    for (losses, refusal) in [(vec![], "would replace the drawing with another format"), (vec!["hidden layers".to_string()], "hidden layers")] {
        let mut app = opened();
        let dir = vectorcraft_testkit::TempDir::new("cut-send-linked-drawing");
        let (drawing, target) = (dir.join("drawing.pdf"), dir.join("job.plt"));
        std::fs::write(&drawing, ORIGINAL).unwrap();
        std::fs::hard_link(&drawing, &target).unwrap();
        let st = app.session.doc_mut().unwrap();
        st.imported_from = Some(drawing.to_string_lossy().into_owned());
        st.import_losses = losses;
        set(&mut app, "connection", json!("file"));
        set(&mut app, "devicePath", json!(target.to_string_lossy()));
        assert_eq!(start_send(&mut app), Ok(()), "{refusal}");
        wait_for_send(&mut app);
        frame(&mut app);
        let sent = reply(&app, SENT);
        assert_eq!(sent["ok"], false, "{sent}");
        assert!(sent["message"].as_str().is_some_and(|m| m.contains(refusal)), "{sent}");
        assert_eq!(std::fs::read(&drawing).unwrap(), ORIGINAL, "{refusal}");
    }
}

#[test]
fn send_pressed_by_automation_starts_nothing_and_the_person_s_press_writes_the_file() {
    let mut app = opened();
    let dir = vectorcraft_testkit::TempDir::new("cut-send-by-person");
    let target = dir.join("job.plt");
    set(&mut app, "connection", json!("file"));
    set(&mut app, "devicePath", json!(target.to_string_lossy()));
    // As while a control or MCP request is answered.
    app.ui.answering_control = true;
    send_pressed(&mut app, SEND);
    app.ui.answering_control = false;
    assert!(app.cut_dialog.as_ref().unwrap().sending.is_none(), "nothing was started");
    assert_eq!(reply(&app, SENT)["message"], SEND_BY_PERSON);
    assert!(!target.exists());
    send_pressed(&mut app, SEND);
    wait_for_send(&mut app);
    frame(&mut app);
    let sent = reply(&app, SENT);
    assert_eq!(sent["ok"], true, "{sent}");
    assert!(!std::fs::read(&target).unwrap().is_empty());
    // A file or device is not reported as the cutter.
    assert_eq!(sent["file"], json!(target.to_string_lossy()));
    assert_eq!(sent_text(&sent), format!("Wrote {} bytes to {}.", sent["bytes"], target.to_string_lossy()));
    assert_eq!(sent_text(&json!({"ok": true, "bytes": 12})), "Sent 12 bytes to the cutter.");
}

#[test]
fn a_send_that_needs_registration_replies_leaves_file_destinations_alone() {
    let mut app = app();
    app.run("file.new", json!({"width": 600, "height": 600})).unwrap();
    app.run("shape.rectangle", json!({"x": 140, "y": 170, "width": 28, "height": 28})).unwrap();
    app.run("cut.marks", json!({"system": "silhouette"})).unwrap();
    crate::menus::invoke(&mut app, "ui.cutDialog", json!({}));
    frame(&mut app);
    set(&mut app, "machine", json!("silhouette-cameo-4"));
    set(&mut app, "connection", json!("file"));

    let dir = vectorcraft_testkit::TempDir::new("cut-send-marks-file");
    let existing = dir.join("previous-cut.gpgl");
    let missing = dir.join("new-cut.gpgl");
    let previous = b"the previous cut file";
    std::fs::write(&existing, previous).unwrap();
    for path in [&existing, &missing] {
        set(&mut app, "devicePath", json!(path.to_string_lossy()));
        send_pressed(&mut app, SEND);
        wait_for_send(&mut app);
        frame(&mut app);
        let sent = reply(&app, SENT);
        assert_eq!(sent["ok"], false, "{sent}");
        assert_eq!(sent["message"], vectorcraft_cut::send::SendError::NoReplies.to_string(), "{sent}");
    }
    assert_eq!(std::fs::read(&existing).unwrap(), previous);
    assert!(!missing.exists(), "a refused Send created an empty cut file");

    let export = dir.join("export.gpgl");
    set(&mut app, PATH, json!(export.to_string_lossy()));
    confirm(&mut app);
    assert!(!std::fs::read(&export).unwrap().is_empty(), "Export Cut File still writes the marked program");
}

#[test]
fn ok_waits_while_a_send_runs_and_closing_cut_reports_how_far_the_send_got() {
    use std::io::Read as _;

    let mut app = opened();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    // A Silhouette machine is asked for its status, which this cutter never answers.
    set(&mut app, "machine", json!("silhouette-cameo-4"));
    set(&mut app, "connection", json!("network"));
    set(&mut app, "address", json!(listener.local_addr().unwrap().to_string()));
    send_pressed(&mut app, SEND);
    // The handshake: the send has connected and initialized the machine. A send that stops closes
    // the connection, which ends the read.
    let mut cutter = accept_send(&app, &listener);
    let mut init = [0u8; 2];
    cutter.read_exact(&mut init).expect("the send initialized the machine");
    let dir = vectorcraft_testkit::TempDir::new("cut-export-while-sending");
    let file = dir.join("job.studio");
    set(&mut app, PATH, json!(file.to_string_lossy()));
    confirm(&mut app);
    assert!(is_open(&app), "OK is refused while the send runs");
    assert!(!file.exists());
    assert!(app.cut_dialog.as_ref().unwrap().sending.is_some(), "the send still runs");
    let ctx = app.ui_ctx.clone().unwrap();
    with(&app, |h| h.cancel_by_id(&ctx, dialog_id(KIND)));
    frame(&mut app);
    frame(&mut app);
    assert!(!is_open(&app));
    assert!(app.ui.status.starts_with("Closing Cut stopped the send after 0 of "), "{}", app.ui.status);
    assert!(!app.ui.status.contains("may still cut"), "{}", app.ui.status);
}

#[test]
fn exporting_a_cut_file_waits_for_a_pending_panel_request() {
    let mut app = opened();
    let dir = vectorcraft_testkit::TempDir::new("cut-export-while-panel-pending");
    let file = dir.join("job.plt");
    set(&mut app, PATH, json!(file.to_string_lossy()));
    set(&mut app, "machine", json!("gcc-jaguar-v-61"));
    set(&mut app, "connection", json!("network"));
    set(&mut app, "address", json!("127.0.0.1:1234"));
    let target = ("gcc-jaguar-v-61".into(), connection(&app.cut_dialog.as_ref().unwrap().catalog, &fields(&app)).unwrap());
    let (send, done) = mpsc::channel();
    let control = Arc::new(vectorcraft_cut::send::Control::default());
    app.cut_dialog.as_mut().unwrap().panel = Some(PanelJob { action: PANEL_WRITE, target, control: control.clone(), done, thread: None });
    set_field(&app, PANEL, Some(FieldValue::Json(json!({"running": PANEL_WRITE}))));

    confirm(&mut app);
    assert!(is_open(&app), "export waits for the cutter panel request");
    assert!(!file.exists());
    assert!(!control.canceled(), "the pending panel request is kept");
    send.send(Ok(PanelDone::Wrote(vectorcraft_cut::send::Receipt::Written))).unwrap();
    frame(&mut app);
    assert_eq!(reply(&app, PANEL)["ok"], true);

    confirm(&mut app);
    assert!(!is_open(&app));
    assert!(!std::fs::read(&file).unwrap().is_empty(), "the file is written once the request completes");
}

#[test]
fn opening_cut_again_while_a_send_runs_keeps_the_send() {
    use std::io::Read as _;

    let mut app = opened();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    // A Silhouette machine is asked for its status, which this cutter never answers.
    set(&mut app, "machine", json!("silhouette-cameo-4"));
    set(&mut app, "connection", json!("network"));
    set(&mut app, "address", json!(listener.local_addr().unwrap().to_string()));
    send_pressed(&mut app, SEND);
    let mut cutter = accept_send(&app, &listener);
    let mut init = [0u8; 2];
    cutter.read_exact(&mut init).expect("the send initialized the machine");
    let control = Arc::clone(&app.cut_dialog.as_ref().unwrap().sending.as_ref().unwrap().control);
    crate::menus::invoke(&mut app, "ui.cutDialog", json!({}));
    frame(&mut app);
    assert!(is_open(&app));
    assert!(app.cut_dialog.as_ref().unwrap().sending.is_some(), "the send still runs");
    assert!(!control.canceled());
    assert!(fields(&app).get(SENDING).is_some(), "the dialog still shows the send");
    let ctx = app.ui_ctx.clone().unwrap();
    with(&app, |h| h.cancel_by_id(&ctx, dialog_id(KIND)));
    frame(&mut app);
    frame(&mut app);
    assert!(control.canceled());
}

#[test]
fn the_cut_preview_rejects_rounding_past_the_media_edge() {
    use craft::ui::testing::Fixture;
    use std::cell::RefCell;
    use std::rc::Rc;

    let app = Rc::new(RefCell::new(app()));
    let shown = Rc::clone(&app);
    let mut fixture = Fixture::new(move |ui| {
        let mut app = shown.borrow_mut();
        let dialogs = app.dialogs().unwrap();
        dialogs.with(|host| host.run(ui));
        pump(&mut app, ui.ctx());
    });
    fixture.room(egui::vec2(1000.0, 900.0));
    let ctx = fixture.ctx().clone();
    {
        let mut app = app.borrow_mut();
        app.ui_ctx = Some(ctx.clone());
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 72, "height": 72})).unwrap();
        crate::menus::invoke(&mut app, "ui.cutDialog", json!({}));
    }
    fixture.settle();
    let set = |key: &str, value: Value| with(&app.borrow(), |h| h.set_json_field(&ctx, dialog_id(KIND), key, value)).unwrap();
    // The 25.4 mm square ends 25.42 mm across, on the media's edge: HP-GL writes 1,017 units (25.425 mm), past it.
    set("mediaWidth", json!(25.45));
    set("positionX", json!(0.02));
    fixture.settle();
    assert!(fields(&app.borrow()).text(ERROR).is_none(), "{:?}", fields(&app.borrow()).text(ERROR));
    assert!(fields(&app.borrow()).get(PREVIEW).is_some());
    set("mediaWidth", json!(25.42));
    fixture.settle();
    let error = fields(&app.borrow()).text(ERROR).map(str::to_string);
    assert!(error.as_deref().is_some_and(|e| e.contains("past the media's width")), "{error:?}");
    assert!(fields(&app.borrow()).get(PREVIEW).is_none());

    set("mediaWidth", json!(25.45));
    fixture.settle();
    assert!(fields(&app.borrow()).text(ERROR).is_none());
    assert!(fields(&app.borrow()).get(PREVIEW).is_some());
    // Changing the width and clicking Dry Run in the same frame leaves the refusal visible.
    let at = fixture.by_label("Dry Run").expect("the Dry Run button").center();
    let button = |pressed: bool| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    fixture.frame(vec![egui::Event::PointerMoved(at)]).frame(vec![button(true)]);
    set("mediaWidth", json!(25.42));
    fixture.frame(vec![button(false)]).settle();
    let error = fields(&app.borrow()).text(ERROR).map(str::to_string);
    assert!(error.as_deref().is_some_and(|e| e.contains("past the media's width")), "{error:?}");
    assert!(fields(&app.borrow()).get(PREVIEW).is_none());
    assert!(fields(&app.borrow()).get(TRANSCRIPT).is_none());
}

#[test]
fn a_marked_preview_is_drawn_and_listed_where_it_lies_on_the_paper() {
    // A cut 50 mm across and 60 mm down the paper, measured from the first mark 10 mm in from its corner; the
    // Silhouette travel starts at the mark.
    let preview = json!({
        "mediaPaths": [[[40.0, 50.0], [50.0, 50.0]]],
        "mediaTravel": [[[0.0, 0.0], [40.0, 50.0]]],
        "bounds": [40.0, 50.0, 50.0, 60.0],
        "mediaWidth": 300.0,
        "mediaLength": 1000.0,
        "registration": {"system": "silhouette", "origin": [10.0, 10.0], "width": 190.0, "length": 200.0},
    });
    let (paths, travel) = on_paper(&preview);
    assert_eq!(paths[0][0], (50.0, 60.0));
    assert_eq!(travel[0], [(10.0, 10.0), (50.0, 60.0)]);
    // The paper reaches past the cut's bottom edge on the paper.
    let (_, length) = media_extent_mm(&preview, &travel);
    assert!(length > 70.0, "{length}");
    assert_eq!(cut_order(&preview).as_deref(), Some("Cut order, by start point in mm: 1 (50, 60)."));
    // Without marks the reply already measures from the paper's corner.
    let plain = json!({"mediaPaths": [[[40.0, 50.0], [50.0, 50.0]]], "mediaTravel": [], "bounds": [40.0, 50.0, 50.0, 60.0]});
    assert_eq!(on_paper(&plain).0[0][0], (40.0, 50.0));
}

#[test]
fn the_preview_media_reaches_the_travel_from_hp_gl_s_origin() {
    // A 25 mm cut near the top of 1,000 mm media: HP-GL's travel starts at the media's bottom.
    let preview = json!({"bounds": [0.0, 0.0, 25.0, 25.0], "mediaWidth": 300.0, "mediaLength": 1000.0});
    let travel = [[(0.0, 1000.0), (0.0, 0.0)]];
    assert_eq!(media_extent_mm(&preview, &travel), (300.0, 1000.0));
    // Without travel past the cut, the media ends a margin below it.
    let (_, length) = media_extent_mm(&preview, &[]);
    assert!((length - 27.5).abs() < 1e-9, "{length}");
}

/// Reads one query, up to its CR LF, from a fake cutter's side of the connection.
fn query(cutter: &mut std::net::TcpStream) -> Vec<u8> {
    use std::io::Read as _;
    let mut got = Vec::new();
    let mut byte = [0u8];
    while !got.ends_with(b"\r\n") {
        if cutter.read(&mut byte).unwrap() == 0 {
            break;
        }
        got.push(byte[0]);
    }
    got
}

/// Cut over a GCC machine, set to send to `listener`.
fn gcc_over_network(listener: &std::net::TcpListener) -> (std::rc::Rc<std::cell::RefCell<VectorcraftApp>>, craft::ui::testing::Fixture) {
    let (app, mut fixture) = clickable();
    let ctx = fixture.ctx().clone();
    let set = |key: &str, value: Value| with(&app.borrow(), |h| h.set_json_field(&ctx, dialog_id(KIND), key, value)).unwrap();
    set("machine", json!("gcc-jaguar-v-61"));
    set("connection", json!("network"));
    set("address", json!(listener.local_addr().unwrap().to_string()));
    fixture.settle();
    (app, fixture)
}

#[test]
fn the_cutter_panel_rows_show_for_a_gcc_machine_only() {
    let (app, mut fixture) = clickable();
    assert!(fixture.by_label("Read Panel Settings").is_none(), "the first machine is not a GCC one");
    let ctx = fixture.ctx().clone();
    with(&app.borrow(), |h| h.set_json_field(&ctx, dialog_id(KIND), "machine", json!("gcc-rx-ii-61"))).unwrap();
    fixture.settle();
    assert!(fixture.by_label("Read Panel Settings").is_some());
    assert!(fixture.by_label("Write Panel Settings").is_some());
}

#[test]
fn read_panel_settings_fills_the_rows_with_what_the_cutter_reports() {
    use std::io::Write as _;

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let (app, mut fixture) = gcc_over_network(&listener);
    let cutter = std::thread::spawn(move || {
        let (mut cutter, _) = listener.accept().unwrap();
        let mut asked = Vec::new();
        for reply in [&b"0,1,Jaguar V 61\r\n"[..], b"1,30,120,500,3,1,0,0\r\n", b"0,0,40000,24400\r\n"] {
            asked.push(query(&mut cutter));
            cutter.write_all(reply).unwrap();
        }
        asked
    });
    click(&mut fixture, "Read Panel Settings");
    wait_for_panel(&mut app.borrow_mut());
    fixture.settle();
    let asked = cutter.join().unwrap();
    assert_eq!(asked, [b"\x1b.R4:\r\n".to_vec(), b"\x1b.R1:\r\n".to_vec(), b"OH;\r\n".to_vec()]);
    let f = fields(&app.borrow());
    assert_eq!(f.text("panelBladeOffset"), Some("500"));
    assert_eq!(f.number("panelForce"), Some(120.0));
    assert_eq!((f.number("panelQuality"), f.number("panelSmoothing"), f.number("panelAutoUnroll")), (Some(3.0), Some(1.0), Some(0.0)));
    let state = reply(&app.borrow(), PANEL);
    assert_eq!(state["ok"], true, "{state}");
    assert_eq!(panel_text(&state), "Read the panel settings of the Jaguar V 61. Media loaded: 610 × 1000 mm.");
    assert!(fixture.by_label("Read Panel Settings").is_some(), "the buttons are back once the read ends");
}

#[test]
fn a_finished_panel_read_does_not_fill_rows_for_a_new_connection() {
    let mut app = opened();
    set(&mut app, "machine", json!("gcc-jaguar-v-61"));
    set(&mut app, "connection", json!("network"));
    set(&mut app, "address", json!("127.0.0.1:1234"));
    let old = vectorcraft_cut::device::Connection::Network { address: "127.0.0.1:4321".into() };
    let (send, done) = mpsc::channel();
    let conditions = vectorcraft_cut::gcc::parse_conditions(b"1,30,120,500,3,1,0,0\r\n").unwrap();
    send.send(Ok(PanelDone::Read(vectorcraft_cut::panel::Report { conditions, model: None, media: None, unread: vec![] }))).unwrap();
    app.cut_dialog.as_mut().unwrap().panel =
        Some(PanelJob { action: PANEL_READ, target: ("gcc-jaguar-v-61".into(), old), control: Arc::default(), done, thread: None });
    set_field(&app, PANEL, Some(FieldValue::Json(json!({"running": PANEL_READ}))));
    frame(&mut app);
    assert!(app.cut_dialog.as_ref().unwrap().panel.is_none(), "the old request has finished");
    assert!(fields(&app).number("panelForce").is_none(), "the previous cutter reported 120 g");
    assert!(fields(&app).get(PANEL).is_none(), "the previous cutter's result is no longer shown");
}

#[test]
fn write_panel_settings_sends_the_rows_and_they_are_not_remembered() {
    use std::io::Read as _;
    use vectorcraft_cut::gcc::{BladeOffset, PanelSettings, Series, panel_settings};

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let (app, mut fixture) = gcc_over_network(&listener);
    let ctx = fixture.ctx().clone();
    let set = |key: &str, value: Value| with(&app.borrow(), |h| h.set_json_field(&ctx, dialog_id(KIND), key, value)).unwrap();
    set("panelBladeOffset", json!("250"));
    set("panelForce", json!(150));
    set("panelSmoothing", json!(1));
    fixture.settle();
    let cutter = std::thread::spawn(move || {
        let (mut cutter, _) = listener.accept().unwrap();
        let mut got = Vec::new();
        cutter.read_to_end(&mut got).unwrap();
        got
    });
    click(&mut fixture, "Write Panel Settings");
    wait_for_panel(&mut app.borrow_mut());
    fixture.settle();
    let expected = PanelSettings { blade_offset: Some(BladeOffset::Mm0_25), force_g: Some(150), smoothing: Some(1), ..PanelSettings::default() };
    assert_eq!(cutter.join().unwrap(), panel_settings(Series::JaguarV, &expected).unwrap());
    let state = reply(&app.borrow(), PANEL);
    assert_eq!(state["ok"], true, "{state}");
    assert_eq!(panel_text(&state), "Wrote the panel settings to the cutter.");
    // A Dry Run remembers the settings; the panel's are left out.
    click(&mut fixture, "Dry Run");
    fixture.settle();
    let saved = app.borrow().ui.cut.to_string();
    assert!(!saved.contains("panel"), "{saved}");
}

#[test]
fn a_panel_request_is_refused_before_anything_is_opened() {
    let mut app = opened();
    let refused = |app: &mut VectorcraftApp, action| {
        panel_pressed(app, action);
        assert!(app.cut_dialog.as_ref().unwrap().panel.is_none(), "nothing was started");
        reply(app, PANEL)["message"].as_str().unwrap_or_default().to_string()
    };
    assert!(refused(&mut app, PANEL_READ).contains("GCC machine"));
    set(&mut app, "machine", json!("gcc-expert-ii-24"));
    set(&mut app, "connection", json!("file"));
    set(&mut app, "devicePath", json!("unused.plt"));
    assert!(refused(&mut app, PANEL_READ).contains("not a file"));
    // Nothing set is nothing to write, and 400 g is past the Expert II's 350 g.
    set(&mut app, "connection", json!("network"));
    set(&mut app, "address", json!("127.0.0.1:1"));
    assert_eq!(refused(&mut app, PANEL_WRITE), "no panel setting to write");
    // Inject out-of-range form state to exercise the request validation beyond the widget's range check.
    set_field(&app, "panelForce", Some(FieldValue::Number(400.0)));
    assert!(refused(&mut app, PANEL_WRITE).contains("400 g"));
    set_field(&app, "panelForce", Some(FieldValue::Number(12.5)));
    assert!(refused(&mut app, PANEL_WRITE).contains("whole number"));
    // As while a control or MCP request is answered.
    set(&mut app, "panelForce", json!(100));
    app.ui.answering_control = true;
    assert_eq!(refused(&mut app, PANEL_WRITE), PANEL_BY_PERSON);
    app.ui.answering_control = false;
}

#[test]
fn send_waits_while_the_panel_is_being_read() {
    use std::sync::mpsc;

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let (app, mut fixture) = gcc_over_network(&listener);
    let (asked, release) = (mpsc::channel(), mpsc::channel::<()>());
    let (tell_asked, hold) = (asked.0, release.1);
    let cutter = std::thread::spawn(move || {
        let (mut cutter, _) = listener.accept().unwrap();
        tell_asked.send(query(&mut cutter)).unwrap();
        // Held until the test has pressed Send; closing then ends the read with no answer.
        let _ = hold.recv();
    });
    click(&mut fixture, "Read Panel Settings");
    // The handshake: the read has connected and asked its first question.
    assert_eq!(asked.1.recv().unwrap(), b"\x1b.R4:\r\n");
    send_pressed(&mut app.borrow_mut(), SEND);
    assert!(app.borrow().cut_dialog.as_ref().unwrap().sending.is_none(), "no send was started");
    assert_eq!(reply(&app.borrow(), SENT)["message"], SEND_WHILE_PANEL);
    drop(release.0);
    cutter.join().unwrap();
    wait_for_panel(&mut app.borrow_mut());
    fixture.settle();
    let state = reply(&app.borrow(), PANEL);
    assert_eq!(state["ok"], false, "{state}");
    assert_eq!(state["message"], "the cutter did not answer the model name query");
}

/// Supplies a completed read without a physical connection.
fn completed_panel_read(app: &mut VectorcraftApp) {
    let f = fields(app);
    let target = (f.text("machine").unwrap().to_string(), connection(&app.cut_dialog.as_ref().unwrap().catalog, &f).unwrap());
    let (send, done) = mpsc::channel();
    let conditions = vectorcraft_cut::gcc::parse_conditions(b"1,30,120,500,3,1,0,0\r\n").unwrap();
    send.send(Ok(PanelDone::Read(vectorcraft_cut::panel::Report { conditions, model: None, media: None, unread: vec![] }))).unwrap();
    app.cut_dialog.as_mut().unwrap().panel = Some(PanelJob { action: PANEL_READ, target, control: Arc::default(), done, thread: None });
    show_panel(app);
    assert_eq!(fields(app).number("panelForce"), Some(120.0));
}

#[test]
fn changing_the_panel_target_clears_completed_values_before_write() {
    for (key, value) in [
        ("machine", json!("gcc-rx-ii-61")),
        ("machine", json!("generic-hpgl")),
        ("address", json!("127.0.0.1:4321")),
        ("address", json!("")),
        ("connection", json!("serial")),
        ("serialPort", json!("/dev/other")),
        ("baud", json!(19200)),
        ("flow", json!("software")),
        ("usbDevice", json!("other")),
        ("devicePath", json!("other.plt")),
    ] {
        let mut app = opened();
        set(&mut app, "machine", json!("gcc-jaguar-v-61"));
        set(&mut app, "connection", json!("network"));
        set(&mut app, "address", json!("127.0.0.1:1234"));
        completed_panel_read(&mut app);
        // Unrelated edits and another frame preserve values for the same target.
        set(&mut app, "copies", json!(2));
        assert_eq!(fields(&app).number("panelForce"), Some(120.0));
        if matches!(key, "serialPort" | "baud" | "flow" | "usbDevice" | "devicePath") {
            // Seed inactive connection fields directly; their rows reject input while hidden.
            let value = match value.as_str() {
                Some(text) => FieldValue::Text(text.to_string()),
                None => FieldValue::Number(value.as_f64().unwrap()),
            };
            set_field(&app, key, Some(value));
        } else {
            put(&mut app, key, value);
        }
        // A button action may arrive before the next frame.
        assert!(start_panel(&mut app, PANEL_WRITE).is_err(), "{key}: stale settings must not start a write");
        for panel_key in PANEL_KEYS {
            assert!(fields(&app).get(panel_key).is_none(), "{key}: {panel_key}");
        }
        assert!(fields(&app).get(PANEL).is_none(), "{key}: old result");
    }
}

#[test]
fn opening_cut_again_while_a_panel_request_runs_keeps_the_request() {
    let mut app = opened();
    set(&mut app, "machine", json!("gcc-jaguar-v-61"));
    set(&mut app, "connection", json!("network"));
    set(&mut app, "address", json!("127.0.0.1:1234"));
    let target = ("gcc-jaguar-v-61".into(), connection(&app.cut_dialog.as_ref().unwrap().catalog, &fields(&app)).unwrap());
    let (send, done) = mpsc::channel();
    let control = Arc::new(vectorcraft_cut::send::Control::default());
    app.cut_dialog.as_mut().unwrap().panel = Some(PanelJob { action: PANEL_WRITE, target, control: control.clone(), done, thread: None });
    set_field(&app, PANEL, Some(FieldValue::Json(json!({"running": PANEL_WRITE}))));

    crate::menus::invoke(&mut app, "ui.cutDialog", json!({}));
    frame(&mut app);
    assert!(is_open(&app));
    assert!(!control.canceled(), "reopening Cut keeps the pending panel request");
    assert_eq!(reply(&app, PANEL)["running"], PANEL_WRITE);
    send.send(Ok(PanelDone::Wrote(vectorcraft_cut::send::Receipt::Unconfirmed))).unwrap();
    frame(&mut app);
    let state = reply(&app, PANEL);
    assert_eq!(state, json!({"ok": true, "action": PANEL_WRITE, "confirmed": false}));
    assert_eq!(panel_text(&state), "The settings were sent. The plotter has not confirmed them.");
    assert_eq!(panel_text(&json!({"action": PANEL_WRITE})), "Wrote the panel settings to the cutter.");
}

#[test]
fn reconnecting_a_cutter_waits_for_the_canceled_panel_worker() {
    let mut app = opened();
    let first = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let replacement = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    set(&mut app, "machine", json!("gcc-jaguar-v-61"));
    set(&mut app, "connection", json!("network"));
    set(&mut app, "address", json!(first.local_addr().unwrap().to_string()));
    let target = ("gcc-jaguar-v-61".into(), connection(&app.cut_dialog.as_ref().unwrap().catalog, &fields(&app)).unwrap());
    let (release, hold) = mpsc::channel();
    let (_reply, done) = mpsc::channel();
    let control = Arc::new(vectorcraft_cut::send::Control::default());
    let worker = std::thread::spawn(move || {
        let _ = hold.recv();
    });
    app.cut_dialog.as_mut().unwrap().panel = Some(PanelJob { action: PANEL_READ, target, control: Arc::clone(&control), done, thread: Some(worker) });

    set(&mut app, "address", json!(replacement.local_addr().unwrap().to_string()));
    assert!(control.canceled(), "changing the address still cancels the old request");
    assert!(start_panel(&mut app, PANEL_READ).is_err(), "the previous worker still holds its connection");
    assert!(app.cut_dialog.as_ref().unwrap().panel.is_none());
    release.send(()).unwrap();
}

#[test]
fn changing_the_panel_target_cancels_pending_replies_even_when_changed_back() {
    let mut app = opened();
    set(&mut app, "machine", json!("gcc-jaguar-v-61"));
    set(&mut app, "connection", json!("network"));
    set(&mut app, "address", json!("127.0.0.1:1234"));
    let target = ("gcc-jaguar-v-61".into(), connection(&app.cut_dialog.as_ref().unwrap().catalog, &fields(&app)).unwrap());
    let (send, done) = mpsc::channel();
    let control = Arc::new(vectorcraft_cut::send::Control::default());
    app.cut_dialog.as_mut().unwrap().panel = Some(PanelJob { action: PANEL_READ, target, control: control.clone(), done, thread: None });
    set_field(&app, PANEL, Some(FieldValue::Json(json!({"running": PANEL_READ}))));
    set(&mut app, "address", json!(""));
    assert!(control.canceled());
    assert!(send.send(Err("old request failed".into())).is_err(), "old reply receiver was dropped");
    set(&mut app, "address", json!("127.0.0.1:1234"));
    assert!(fields(&app).get(PANEL).is_none());
    assert!(fields(&app).number("panelForce").is_none());
}

#[test]
fn an_earlier_panel_write_keeps_its_destination_stop_control_and_result() {
    use std::io::Read as _;

    for change in ["address", "machine", "close"] {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let destination = listener.local_addr().unwrap().to_string();
        let (app, mut fixture) = gcc_over_network(&listener);
        put(&mut app.borrow_mut(), "panelForce", json!(150));
        fixture.settle();
        let (sent, received) = mpsc::channel();
        std::thread::spawn(move || {
            let (mut cutter, _) = listener.accept().unwrap();
            // Receiving EOF shows that the write is finishing. Keep the cutter's side open.
            let mut settings = Vec::new();
            cutter.read_to_end(&mut settings).unwrap();
            let _ = sent.send((cutter, settings));
        });
        click(&mut fixture, "Write Panel Settings");
        let (_cutter, settings) = received.recv().unwrap();
        assert!(!settings.is_empty());

        match change {
            "address" => put(&mut app.borrow_mut(), "address", json!("192.0.2.2")),
            "machine" => put(&mut app.borrow_mut(), "machine", json!("generic-hpgl")),
            _ => {
                let ctx = fixture.ctx().clone();
                with(&app.borrow(), |h| h.cancel_by_id(&ctx, dialog_id(KIND)));
                fixture.settle();
                assert!(!is_open(&app.borrow()));
                open(&mut app.borrow_mut()).unwrap();
            }
        }
        fixture.settle();
        assert!(fields(&app.borrow()).get(PANEL).is_none(), "{change}");
        assert!(fields(&app.borrow()).number("panelForce").is_none(), "{change}");
        let state = reply(&app.borrow(), EARLIER_PANEL);
        assert_eq!(state["running"], PANEL_WRITE, "{change}");
        assert_eq!(state["to"], destination, "{change}");

        click(&mut fixture, "Stop Waiting");
        wait_for_left(&app.borrow());
        fixture.settle();
        let state = reply(&app.borrow(), EARLIER_PANEL);
        assert_eq!(state["confirmed"], false, "{change}: {state}");
        assert_eq!(state["to"], destination, "{change}: {state}");
        assert!(fixture.by_label("Stop Waiting").is_none(), "{change}");
    }
}

#[test]
fn a_closed_cut_waits_for_its_canceled_send_before_using_the_same_file() {
    let mut app = opened();
    let dir = vectorcraft_testkit::TempDir::new("cut-reopen-canceled-send");
    let file = dir.join("job.plt");
    let control = Arc::new(vectorcraft_cut::send::Control::default());
    let (release, hold) = mpsc::channel();
    let (reply, done) = mpsc::channel();
    // Represent a transport operation that is waiting for the device even after Cancel.
    let worker = std::thread::spawn(move || {
        let _ = hold.recv();
        let _ = reply.send(Err(SendError::Canceled));
    });
    app.cut_dialog.as_mut().unwrap().sending = Some(Sending {
        control: Arc::clone(&control),
        done,
        thread: Some(worker),
        warnings: vec![],
        file: Some(file.to_string_lossy().into_owned()),
        to: None,
    });
    let ctx = app.ui_ctx.clone().unwrap();
    with(&app, |h| h.cancel_by_id(&ctx, dialog_id(KIND)));
    frame(&mut app);
    assert!(!is_open(&app));
    assert!(control.canceled(), "closing still requests cancellation");

    crate::menus::invoke(&mut app, "ui.cutDialog", json!({}));
    frame(&mut app);
    assert!(is_open(&app), "Cut can reopen while the worker drains");
    set(&mut app, PATH, json!(file.to_string_lossy()));
    confirm(&mut app);
    assert!(!file.exists(), "export reached a destination still owned by the canceled send");
    assert!(is_open(&app));

    set(&mut app, "connection", json!("file"));
    set(&mut app, "devicePath", json!(file.to_string_lossy()));
    assert!(start_send(&mut app).is_err(), "a second send reached a destination still owned by the canceled send");
    assert!(app.cut_dialog.as_ref().unwrap().sending.is_none());
    release.send(()).unwrap();
    vectorcraft_testkit::wait_until("the canceled worker to end", || app.canceled_cut_worker.as_ref().is_none_or(|worker| worker.is_finished()));
    confirm(&mut app);
    assert!(!std::fs::read(&file).unwrap().is_empty(), "export proceeds after the canceled worker finishes");
}
