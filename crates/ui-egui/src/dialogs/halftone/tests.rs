use serde_json::json;
use vectorcraft_engine::Session;

use super::*;
use crate::VectorcraftApp;
use crate::dialogs::form::fields_of;
use crate::tests::panel_harness::Panel;
use craft::ui::dialog::DialogId;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, ParamKind};
use serde_json::Value;

const REVERTED: &str = "The document was reverted. Reopen this dialog to continue.";

/// A panel over a saved drawing of one black ellipse, with Vector Halftone open on it. The
/// directory holds the saved file.
fn open_on_a_saved_drawing(tag: &str) -> (Panel, vectorcraft_testkit::TempDir) {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("shape.ellipse", json!({"x": 50, "y": 50, "width": 120, "height": 100})).unwrap();
    // Gray, so every setting changes the dots: solid black gives solid art.
    app.run("paint.setFill", json!({"color": "#808080"})).unwrap();
    let dir = vectorcraft_testkit::TempDir::new(tag);
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    open_dialog(&mut panel);
    (panel, dir)
}

fn open_dialog(panel: &mut Panel) {
    crate::menus::invoke(&mut panel.app(), CMD, json!({}));
    panel.frame();
    panel.frame();
    assert!(panel.app().effect_dialogs.halftone.is_some(), "Vector Halftone is open");
}

fn id(panel: &Panel) -> DialogId {
    panel.app().effect_dialogs.halftone.as_ref().map(|o| o.id).expect("Vector Halftone is open")
}

/// Sets a field as a control client would, then runs two frames.
fn set(panel: &mut Panel, field: &str, value: Value) {
    let (id, ctx) = (id(panel), panel.ctx().clone());
    let host = panel.app().dialogs().unwrap();
    host.with(|h| h.set_json_field(&ctx, id, field, value)).unwrap();
    panel.frame();
    panel.frame();
}

/// Reverts the drawing to its saved copy and selects the restored ellipse again; returns the
/// restored document and its undo depth.
fn revert_and_reselect(panel: &mut Panel) -> (std::sync::Arc<vectorcraft_doc::Document>, usize) {
    let mut app = panel.app();
    app.run("file.revert", json!({"confirmed": true})).unwrap();
    app.run("select.all", json!({})).unwrap();
    let st = app.session.doc().unwrap();
    (st.doc.clone(), st.history.undo.len())
}

fn doc(panel: &Panel) -> std::sync::Arc<vectorcraft_doc::Document> {
    panel.app().session.doc().unwrap().doc.clone()
}

fn undo_steps(panel: &Panel) -> usize {
    panel.app().session.doc().unwrap().history.undo.len()
}

/// Asserts that the held OK was refused for the revert and the dialog is still open.
fn assert_refused_for_the_revert(panel: &Panel) {
    let id = id(panel);
    let held = panel.app().dialogs().unwrap().with(|h| h.held_state(id));
    assert!(
        matches!(&held, Some(craft::ui::dialog::HeldOk::Refused(reason)) if reason.as_str() == REVERTED),
        "OK is refused for the revert, the held state is {held:?}"
    );
    assert!(panel.app().any_dialog_open(), "the dialog stays open with the refusal");
}

/// After File > Revert the draft does not preview on the restored drawing, OK is refused and
/// changes nothing, and Cancel changes nothing; reopened, the dialog applies again.
#[test]
fn vector_halftone_refuses_its_draft_after_file_revert() {
    let (mut panel, _dir) = open_on_a_saved_drawing("halftone-revert");
    set(&mut panel, "frequency", json!(25));
    assert!(previewing(&*panel.app()), "the draft previews before the revert");

    let (restored, undo) = revert_and_reselect(&mut panel);
    panel.frame();
    panel.frame();
    assert_eq!(doc(&panel), restored, "Preview must leave the restored drawing unchanged");
    set(&mut panel, "frequency", json!(30));
    assert_eq!(doc(&panel), restored, "Preview must leave the restored drawing unchanged after an edit");
    assert!(!panel.app().session.in_interaction(), "no preview runs on the restored drawing");

    panel.click("OK");
    panel.frame();
    assert_eq!(doc(&panel), restored, "OK must leave the restored drawing unchanged");
    assert_eq!(undo_steps(&panel), undo, "OK must record no undo step");
    assert!(panel.app().effect_dialogs.halftone.is_some(), "the dialog stays open");
    assert_refused_for_the_revert(&panel);

    panel.click("Cancel");
    panel.frame();
    assert!(panel.app().effect_dialogs.halftone.is_none(), "Cancel closes the dialog");
    assert_eq!(doc(&panel), restored, "Cancel must leave the restored drawing unchanged");

    open_dialog(&mut panel);
    assert!(previewing(&*panel.app()), "the reopened dialog previews on the restored drawing");
    panel.click("OK");
    panel.frame();
    assert!(panel.app().effect_dialogs.halftone.is_none(), "the reopened dialog applies");
    assert_ne!(doc(&panel), restored, "the reopened dialog changes the restored drawing");
    assert_eq!(undo_steps(&panel), undo + 1, "the reopened dialog's OK is one undo step");
}

/// A named style sends no Shape or Angle, so the style's own apply; Custom sends both.
#[test]
fn a_named_style_hides_shape_and_angle() {
    for (style, shown) in [("custom", true), ("gridDots", false), ("gridSquaresAngle", false)] {
        let mut values = fields();
        values["style"] = json!(style);
        let rows = screen_params(false, &DialogFields::new());
        let f = fields_of(&rows, values.as_object().unwrap());
        let sent = command_params(&f);
        assert_eq!(sent.get("style"), Some(&json!(style)));
        assert_eq!((sent.contains_key("shape"), sent.contains_key("angle")), (shown, shown), "{style}: {sent:?}");
    }
}

#[test]
fn style_picker_selects_stored_styles_in_any_case() {
    for (style, label) in [("GRIDDOTS", "Grid Dots"), ("CUSTOM", "Custom"), ("gridchainsangle", "Grid Chains Angle")] {
        let mut values = fields();
        values["style"] = json!(style);
        let mut values = values.as_object().unwrap().clone();
        canonical_choices(&mut values);
        let f = fields_of(&screen_params(false, &DialogFields::new()), &values);
        let rows = screen_params(false, &f);
        let row = rows.iter().find(|p| p.key == "style").unwrap();
        let ParamKind::Choice { options, .. } = &row.kind else { panic!("Style is not a choice") };
        let ids: Vec<&str> = options.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(ids, styles().iter().map(|(id, _)| *id).collect::<Vec<_>>(), "{style}: the choice ids stay as the dialog accepts them");
        let selected = options.iter().find(|(id, _)| Some(id.as_str()) == f.text("style"));
        assert_eq!(selected.map(|(_, label)| label.as_str()), Some(label), "{style}");
    }
}

/// A stored style matches Custom in any letter case, as the effect reads it, so Shape and
/// Angle stay on screen and OK sends both.
#[test]
fn custom_style_in_any_case_keeps_shape_and_angle() {
    let mut values = fields();
    values["style"] = json!("CUSTOM");
    let f = fields_of(&screen_params(false, &DialogFields::new()), values.as_object().unwrap());
    let rows = screen_params(false, &f);
    let shown = |k: &str| rows.iter().any(|p| p.key == k);
    assert!(shown("shape") && shown("angle"), "Shape and Angle rows are hidden");
    let sent = command_params(&f);
    assert!(sent.contains_key("shape") && sent.contains_key("angle"), "{sent:?}");
}

#[test]
fn only_recognized_presets_hide_shape_and_angle() {
    for style in [None, Some("custom"), Some("CUSTOM"), Some(""), Some("unknown"), Some("GRIDDOTS")] {
        let mut values = fields().as_object().unwrap().clone();
        values.remove("style");
        if let Some(style) = style {
            values.insert("style".into(), json!(style));
        }
        values.insert("shape".into(), json!("diamond"));
        values.insert("angle".into(), json!(23));
        let f = fields_of(&screen_params(false, &DialogFields::new()), &values);
        let shown = style != Some("GRIDDOTS");
        for live in [false, true] {
            let rows = screen_params(live, &f);
            for key in ["shape", "angle"] {
                assert_eq!(rows.iter().any(|p| p.key == key), shown, "{style:?}, live={live}, {key}");
            }
        }
        let sent = command_params(&f);
        for key in ["shape", "angle"] {
            assert_eq!(sent.get(key), if shown { values.get(key) } else { None }, "{style:?}, {key}");
        }
    }
}

/// A panel over a drawing of one unstroked ellipse filled with `fill`.
fn ellipse_filled(fill: &str) -> Panel {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("shape.ellipse", json!({"x": 50, "y": 50, "width": 120, "height": 100})).unwrap();
    app.run("paint.setFill", json!({"color": fill})).unwrap();
    app.run("paint.setStroke", json!({"none": true})).unwrap();
    Panel::new(app, crate::tests::picks::dialogs)
}

/// Cancel leaves an edit that a command previews in the dialog's interaction as it is, after a
/// preview that showed (black art) and after one that failed (white art). A halftone with other
/// values from outside the dialog is not the dialog's preview either.
#[test]
fn vector_halftone_cancel_leaves_an_edit_that_replaced_its_preview() {
    let fill_green = ("paint.setFill", json!({"color": "#00a000"}));
    let coarse = (CMD, json!({"frequency": 7}));
    for (fill, shows, (cmd, params)) in [("#000000", true, fill_green.clone()), ("#ffffff", false, fill_green), ("#000000", true, coarse)] {
        let case = format!("{fill} art, then {cmd}");
        let mut panel = ellipse_filled(fill);
        let undo = undo_steps(&panel);
        open_dialog(&mut panel);
        assert!(panel.app().session.in_interaction(), "{case}: the dialog's preview began an interaction");
        assert_eq!(previewing(&*panel.app()), shows, "{case}");
        panel.app().session.preview(cmd, &params).unwrap();
        assert!(!previewing(&*panel.app()), "{case}: the other edit's art is not the dialog's preview");
        let edited = doc(&panel);

        panel.click("Cancel");
        panel.frame();
        assert!(panel.app().effect_dialogs.halftone.is_none(), "{case}: Cancel closes the dialog");
        assert!(panel.app().session.in_interaction(), "{case}: Cancel ended the other edit");
        assert_eq!(doc(&panel), edited, "{case}: Cancel rolled the other edit back");
        panel.app().session.commit_interaction().unwrap();
        assert_eq!(undo_steps(&panel), undo + 1, "{case}: the other edit is one undo step");
    }
}

/// Cancel after a failed preview ends the dialog's interaction, so a later edit is an undo step
/// of its own instead of joining the canceled dialog's interaction.
#[test]
fn vector_halftone_cancel_after_a_failed_preview_ends_its_interaction() {
    let mut panel = ellipse_filled("#ffffff");
    let (before, undo) = (doc(&panel), undo_steps(&panel));
    open_dialog(&mut panel);
    assert!(panel.app().session.in_interaction(), "the dialog's preview began an interaction");
    assert!(!previewing(&*panel.app()), "the preview of art too light for any dots fails");
    assert!(panel.app().ui.status.contains("too light for any dots"), "the preview failed for the light art: {}", panel.app().ui.status);

    panel.click("Cancel");
    panel.frame();
    assert!(panel.app().effect_dialogs.halftone.is_none(), "Cancel closes the dialog");
    assert!(!panel.app().session.in_interaction(), "Cancel ends the dialog's interaction");
    assert_eq!(doc(&panel), before, "Cancel leaves the drawing unchanged");

    panel.app().run("object.move", json!({"dx": 5, "dy": 0})).unwrap();
    assert!(!panel.app().session.in_interaction(), "the later edit does not run inside an interaction");
    assert_eq!(undo_steps(&panel), undo + 1, "the later edit is one undo step of its own");
}

/// Screening shows in both dialogs, Minimum Dot only with Hybrid, and OK sends both to the
/// command.
#[test]
fn minimum_dot_shows_with_hybrid_screening() {
    for (screening, min_dot_shown) in [("am", false), ("hybrid", true)] {
        let mut values = fields();
        values["screening"] = json!(screening);
        values["minDot"] = json!(15);
        let f = fields_of(&screen_params(false, &DialogFields::new()), values.as_object().unwrap());
        for live in [false, true] {
            let rows = screen_params(live, &f);
            assert!(rows.iter().any(|p| p.key == "screening"), "{screening}, live={live}");
            let min_dot = rows.iter().find(|p| p.key == "minDot").expect("a Minimum Dot row");
            assert_eq!(min_dot.visible(&f), min_dot_shown, "{screening}, live={live}");
        }
        let sent = command_params(&f);
        assert_eq!(sent.get("screening"), Some(&json!(screening)));
        if min_dot_shown {
            assert_eq!(sent.get("minDot").and_then(Value::as_f64), Some(15.0));
        }
    }
    // A stored screening in another letter case, which the effect takes, selects its choice
    // and shows Minimum Dot.
    let mut values = fields().as_object().unwrap().clone();
    values.insert("screening".into(), json!("HYBRID"));
    canonical_choices(&mut values);
    let f = fields_of(&screen_params(true, &DialogFields::new()), &values);
    assert_eq!(f.text("screening"), Some("hybrid"));
    assert!(screen_params(true, &f).iter().any(|p| p.key == "minDot" && p.visible(&f)));
}

/// Scattered screening shows Spread and Seed in place of Style, Shape and Angle in both dialogs,
/// in any letter case of a stored value, and OK sends its settings; back on AM, the rows return.
#[test]
fn scattered_screening_shows_its_own_settings() {
    for (screening, scattered) in [("am", false), ("scattered", true), ("SCATTERED", true)] {
        let mut values = fields();
        values["screening"] = json!(screening);
        values["spread"] = json!(80);
        values["seed"] = json!(7);
        let mut values = values.as_object().unwrap().clone();
        canonical_choices(&mut values);
        let f = fields_of(&screen_params(false, &DialogFields::new()), &values);
        for live in [false, true] {
            let rows = screen_params(live, &f);
            let shown = |key: &str| rows.iter().any(|p| p.key == key && p.visible(&f));
            for key in ["spread", "seed"] {
                assert_eq!(shown(key), scattered, "{key}, {screening}, live={live}");
            }
            for key in ["style", "shape", "angle"] {
                assert_eq!(shown(key), !scattered, "{key}, {screening}, live={live}");
            }
            assert!(shown("frequency") && shown("screening"), "{screening}, live={live}");
        }
        let sent = command_params(&f);
        assert_eq!((sent["spread"].as_f64(), sent["seed"].as_u64()), (Some(80.0), Some(7)), "{sent:?}");
    }
}

/// With CMYK screens both dialogs show each ink's Show and Angle rows, Scattered leaves the
/// angles out, and OK sends them; Mono hides them.
#[test]
fn cmyk_screens_show_each_inks_rows() {
    let keys = ["cyanVisible", "cyanAngle", "magentaVisible", "magentaAngle", "yellowVisible", "yellowAngle", "blackVisible", "blackAngle"];
    for (mode, screening) in [("mono", "am"), ("cmyk", "am"), ("cmyk", "scattered")] {
        let mut values = fields();
        values["mode"] = json!(mode);
        values["screening"] = json!(screening);
        values["magentaAngle"] = json!(12);
        values["yellowVisible"] = json!(false);
        let f = fields_of(&screen_params(false, &DialogFields::new()), values.as_object().unwrap());
        for live in [false, true] {
            let rows = screen_params(live, &f);
            for key in keys {
                let want = mode == "cmyk" && !(screening == "scattered" && key.ends_with("Angle"));
                assert_eq!(rows.iter().any(|p| p.key == key && p.visible(&f)), want, "{key}, {mode}, {screening}, live={live}");
            }
        }
        if mode == "cmyk" && screening == "am" {
            let sent = command_params(&f);
            assert_eq!((sent["magentaAngle"].as_f64(), sent["yellowVisible"].as_bool()), (Some(12.0), Some(false)), "{sent:?}");
        }
    }
    // A stored mode in another letter case, which the effect reads as CMYK, shows the ink rows.
    let mut values = fields().as_object().unwrap().clone();
    values.insert("mode".into(), json!("CmYk"));
    canonical_choices(&mut values);
    let f = fields_of(&screen_params(true, &DialogFields::new()), &values);
    assert_eq!(f.text("mode"), Some("cmyk"));
    assert!(screen_params(true, &f).iter().any(|p| p.key == "cyanVisible" && p.visible(&f)));
    // A stored CMYK effect with every ink hidden draws all four, so every Show row is on; with
    // one ink shown, or with Mono screens, the stored values stay.
    let shows = ["cyanVisible", "magentaVisible", "yellowVisible", "blackVisible"];
    for (mode, shown, want) in [("CMYK", None, true), ("cmyk", Some("blackVisible"), false), ("mono", None, false)] {
        let mut values = fields().as_object().unwrap().clone();
        values.insert("mode".into(), json!(mode));
        for key in shows {
            values.insert(key.into(), json!(shown == Some(key)));
        }
        canonical_choices(&mut values);
        for key in shows {
            assert_eq!(values[key].as_bool(), Some(want || shown == Some(key)), "{key}, {mode}");
        }
    }
}

/// Hiding an ink in the open dialog previews without its dots, and OK keeps them as one undo
/// step.
#[test]
fn hiding_an_ink_previews_and_applies_it() {
    let (mut panel, _dir) = open_on_a_saved_drawing("halftone-inks");
    let undo = undo_steps(&panel);
    set(&mut panel, "mode", json!("cmyk"));
    let all = doc(&panel);
    set(&mut panel, "blackVisible", json!(false));
    assert_ne!(doc(&panel), all, "the preview leaves out the black dots");
    panel.click("OK");
    panel.frame();
    assert!(panel.app().effect_dialogs.halftone.is_none(), "OK applies");
    assert_eq!(undo_steps(&panel), undo + 1);
}

/// Picking Scattered in the open dialog previews scattered dots, and OK keeps them as one undo
/// step.
#[test]
fn picking_scattered_previews_and_applies_it() {
    let (mut panel, _dir) = open_on_a_saved_drawing("halftone-scattered");
    let undo = undo_steps(&panel);
    let am = doc(&panel);
    set(&mut panel, "screening", json!("scattered"));
    let preview = doc(&panel);
    assert_ne!(preview, am, "the preview changes");
    set(&mut panel, "seed", json!(3));
    assert_ne!(doc(&panel), preview, "the seed moves the dots");
    panel.click("OK");
    panel.frame();
    assert!(panel.app().effect_dialogs.halftone.is_none(), "OK applies");
    assert_eq!(undo_steps(&panel), undo + 1);
}

/// The open dialog's values.
fn shown(panel: &Panel) -> DialogFields {
    let id = id(panel);
    panel.app().dialogs().unwrap().with(|h| h.get_by_id::<HostedParamDialog>(id).map(|d| d.fields().clone())).expect("Vector Halftone is open")
}

/// Reopened, the dialog shows the values of its last OK that applied, Keep Original and the
/// rows a named style and CMYK hid (Shape, Angle, Color) included (#11930).
#[test]
fn vector_halftone_opens_with_the_last_applied_values() {
    let (mut panel, _dir) = open_on_a_saved_drawing("halftone-remember");
    assert_eq!(shown(&panel).number("frequency"), Some(20.0), "the first dialog opens at the default");
    for (field, value) in [
        ("frequency", json!(33)),
        ("shape", json!("diamond")),
        ("angle", json!(30)),
        ("color", json!([1.0, 0.0, 0.0])),
        ("keepOriginal", json!(true)),
        ("mode", json!("cmyk")),
        ("style", json!("gridDots")),
    ] {
        set(&mut panel, field, value);
    }
    let rows = screen_params(false, &shown(&panel));
    assert!(!rows.iter().any(|p| ["shape", "angle", "color"].contains(&p.key.as_str())), "the style and CMYK hide the rows");
    let undo = undo_steps(&panel);
    panel.click("OK");
    panel.frame();
    assert!(panel.app().effect_dialogs.halftone.is_none(), "OK applied");
    assert_eq!(undo_steps(&panel), undo + 1);

    open_dialog(&mut panel);
    let f = shown(&panel);
    assert_eq!(
        (f.number("frequency"), f.bool("keepOriginal"), f.text("mode"), f.text("style")),
        (Some(33.0), Some(true), Some("cmyk"), Some("gridDots"))
    );
    set(&mut panel, "mode", json!("mono"));
    set(&mut panel, "style", json!("custom"));
    let sent = command_params(&shown(&panel));
    assert_eq!(
        (sent.get("color"), sent.get("shape"), sent.get("angle").and_then(Value::as_f64)),
        (Some(&json!("#ff0000")), Some(&json!("diamond")), Some(30.0)),
        "back in Custom and Mono, the hidden rows show their values: {sent:?}"
    );
}

/// Cancel, an OK the revert refused and an OK whose command failed keep the values of the last
/// OK that applied.
#[test]
fn vector_halftone_keeps_nothing_from_cancel_or_a_failed_ok() {
    let (mut panel, _dir) = open_on_a_saved_drawing("halftone-remember-cancel");
    set(&mut panel, "frequency", json!(40));
    panel.click("Cancel");
    panel.frame();
    open_dialog(&mut panel);
    assert_eq!(shown(&panel).number("frequency"), Some(20.0), "Cancel keeps nothing");

    set(&mut panel, "frequency", json!(25));
    panel.click("OK");
    panel.frame();
    assert!(panel.app().effect_dialogs.halftone.is_none(), "OK applied");
    panel.app().run("file.save", json!({})).unwrap();

    open_dialog(&mut panel);
    set(&mut panel, "frequency", json!(50));
    revert_and_reselect(&mut panel);
    panel.frame();
    panel.click("OK");
    panel.frame();
    assert_refused_for_the_revert(&panel);
    panel.click("Cancel");
    panel.frame();
    open_dialog(&mut panel);
    assert_eq!(shown(&panel).number("frequency"), Some(25.0), "a refused OK keeps the last applied values");

    // With Preview off and nothing selected, the command itself fails at OK.
    set(&mut panel, "preview", json!(false));
    set(&mut panel, "frequency", json!(60));
    panel.app().run("select.none", json!({})).unwrap();
    panel.click("OK");
    panel.frame();
    assert!(panel.app().effect_dialogs.halftone.is_some(), "the failed OK leaves the dialog open");
    panel.click("Cancel");
    panel.frame();
    panel.app().run("select.all", json!({})).unwrap();
    open_dialog(&mut panel);
    assert_eq!(shown(&panel).number("frequency"), Some(25.0), "a failed OK keeps the last applied values");
}

/// With Preview off, OK after File > Revert is refused and leaves the restored drawing as it is.
#[test]
fn vector_halftone_without_preview_refuses_ok_after_file_revert() {
    let (mut panel, _dir) = open_on_a_saved_drawing("halftone-revert-no-preview");
    set(&mut panel, "preview", json!(false));
    set(&mut panel, "frequency", json!(25));
    assert!(!panel.app().session.in_interaction(), "nothing previews with Preview off");
    // With Preview off the drawing has no unsaved change to revert yet.
    panel.app().run("object.move", json!({"dx": 5, "dy": 0})).unwrap();

    let (restored, undo) = revert_and_reselect(&mut panel);
    panel.frame();
    panel.click("OK");
    panel.frame();
    assert_eq!(doc(&panel), restored, "OK must leave the restored drawing unchanged");
    assert_eq!(undo_steps(&panel), undo, "OK must record no undo step");
    assert_refused_for_the_revert(&panel);
}
