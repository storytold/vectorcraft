//! Object → Vector Halftone: the dot shape, the screen frequency and angle, mono (in one colour)
//! or CMYK screens, Invert, Clip to Art and Keep Original, previewed live on the canvas; OK keeps
//! the preview as one undo step (`object.vectorHalftone`).
//!
//! Fields: `style`, `shape`, `frequency`, `angle`, `mode`, `color`, `invert`, `clip`, `screening`, `minDot`, `keepOriginal` (the
//! command's parameters). The live effect's dialog shows the same rows but Keep Original
//! ([`screen_params`]).

use craft::ui::contract::Bind;
use craft::ui::dialog::DialogId;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use craft::ui::runtime::env::{Label, UnitKind};
use craft::ui::value_drag::SliderScale;
use serde_json::{Value, json};
use vectorcraft_effects::addons::halftone::{MIN_DOT_DEFAULT, MIN_DOT_RANGE};

use super::form::{fields_of, json_of};
use super::host::{HeldOptions, open_held_with};
use super::preview::LivePreview;
use crate::VectorcraftApp;

/// The command Vector Halftone runs, and the key of its dialog.
pub(crate) const CMD: &str = "object.vectorHalftone";

/// The open Object › Vector Halftone dialog and its live preview.
pub(crate) struct Open {
    /// The dialog's id on the host.
    pub id: DialogId,
    /// The drawing whose art the dialog previews and changes: its uid and revert count.
    document: (u64, u64),
    /// The temporary dots the dialog shows while it previews.
    pub preview: LivePreview,
}

/// The dialog's fields as it opens: the command's defaults.
pub fn fields() -> Value {
    json!({"style": "custom", "shape": "circle", "frequency": 20, "angle": 45, "mode": "mono", "color": "#000000", "invert": false, "clip": true, "screening": "am", "minDot": MIN_DOT_DEFAULT, "keepOriginal": false})
}

/// Opens with the defaults underneath the saved values that still fit the dialog's rows.
fn opening_fields(saved: &Value) -> DialogFields {
    let rows = screen_params(false, &DialogFields::new());
    let defaults = fields();
    let mut initial = fields_of(&rows, defaults.as_object().unwrap_or(&Default::default()));
    if let Some(saved) = saved.as_object() {
        let mut saved = saved.clone();
        canonical_choices(&mut saved);
        let saved = fields_of(&rows, &saved);
        for row in &rows {
            if let Some(value) = saved.get(&row.key).filter(|value| row.kind.fits(value)) {
                initial.set(row.key.as_str(), value.clone());
            }
        }
    }
    initial
}

/// Keeps only the dialog's options, including ones temporarily hidden by a choice such as CMYK.
fn remembered_options(fields: &DialogFields) -> Value {
    let rows = screen_params(false, &DialogFields::new());
    let mut options = json_of(&rows, fields);
    options.retain(|key, _| rows.iter().any(|row| row.key == *key));
    Value::Object(options)
}

/// The Style picker's choices, their ids and labels: Custom, then the effect's named styles
/// ([`vectorcraft_effects::addons::halftone::STYLES`]) in their order.
fn styles() -> Vec<(&'static str, &'static str)> {
    std::iter::once(("custom", "Custom")).chain(vectorcraft_effects::addons::halftone::STYLES.iter().map(|&(id, label, ..)| (id, label))).collect()
}

/// The Screening picker's choices, their ids and labels.
const SCREENINGS: [(&str, &str); 2] = [("am", "AM"), ("hybrid", "Hybrid")];

/// Spells a stored `style` and `screening` as their pickers' ids, matched in any letter case as
/// the effect reads them, so the pickers show them selected, the rows that depend on them show,
/// and the choice ids stay the ones the dialog accepts.
pub(crate) fn canonical_choices(values: &mut serde_json::Map<String, Value>) {
    for (key, ids) in [("style", styles().into_iter().map(|(id, _)| id).collect::<Vec<_>>()), ("screening", SCREENINGS.map(|(id, _)| id).to_vec())] {
        let Some(stored) = values.get(key).and_then(Value::as_str) else { continue };
        if let Some(id) = ids.into_iter().find(|id| id.eq_ignore_ascii_case(stored)) {
            values.insert(key.into(), json!(id));
        }
    }
}

/// A choice's options from `(id, label)` pairs, the labels translated.
pub(super) fn options<I: AsRef<str>>(list: &[(I, &str)]) -> Vec<(String, Label)> {
    list.iter().map(|(id, label)| (id.as_ref().to_string(), Label::from(tl!(label).to_owned()))).collect()
}

/// The rows Object › Vector Halftone and the live effect (Effect › Color Effects › Vector
/// Halftone…, `live`) share: the dot shape, the screen frequency and angle, mono or CMYK screens,
/// the dot colour (or, with the effect's `fromArt`, the art's), Invert and Clip to Art. Object ›
/// Vector Halftone adds Keep Original. The Color row depends on two values, so the rows are built
/// from `fields`.
pub(crate) fn screen_params(live: bool, fields: &DialogFields) -> Vec<Param> {
    let shapes = [
        ("circle", "Circle"),
        ("ellipse", "Ellipse"),
        ("square", "Square"),
        ("diamond", "Diamond"),
        ("line", "Line"),
        ("euclidean", "Euclidean"),
        ("elliptical", "Elliptical"),
        ("merging", "Merging"),
    ];
    let styles = styles();
    let custom = !named_style(fields);
    let mut rows = vec![Param::new("style", tl!("Style"), ParamKind::choice(options(&styles), Some("custom".into())))];
    if custom {
        rows.push(Param::new("shape", tl!("Shape"), ParamKind::choice(options(&shapes), Some("circle".into()))));
    }
    rows.push(Param::new("frequency", tl!("Frequency"), ParamKind::range(1.0, 150.0, 20.0, SliderScale::Linear)).unit(UnitKind::LinesPerInch));
    if custom {
        rows.push(Param::new("angle", tl!("Angle"), ParamKind::range(-90.0, 90.0, 45.0, SliderScale::Linear)).unit(UnitKind::Degrees));
    }
    rows.push(Param::new("mode", tl!("Screens"), ParamKind::choice(options(&[("mono", "Mono"), ("cmyk", "CMYK")]), Some("mono".into()))));
    if live {
        rows.push(Param::new("fromArt", tl!("Dot Color from Art"), ParamKind::bool(false)).visible_when("mode", "mono"));
    }
    let from_art = live && fields.bool("fromArt").unwrap_or(false);
    if fields.text("mode") != Some("cmyk") && !from_art {
        rows.push(Param::new("color", tl!("Color"), ParamKind::color(Some([0.0; 3]))));
    }
    rows.push(Param::new("invert", tl!("Invert"), ParamKind::bool(false)));
    rows.push(Param::new("clip", tl!("Clip to Art"), ParamKind::bool(true)));
    rows.push(Param::new("screening", tl!("Screening"), ParamKind::choice(options(&SCREENINGS), Some("am".into()))));
    rows.push(
        Param::new(
            "minDot",
            tl!("Minimum Dot"),
            ParamKind::range(*MIN_DOT_RANGE.start(), *MIN_DOT_RANGE.end(), MIN_DOT_DEFAULT, SliderScale::Linear),
        )
        .decimals(0)
        .unit(UnitKind::Percent)
        .visible_when("screening", "hybrid"),
    );
    if !live {
        rows.push(Param::new("keepOriginal", tl!("Keep Original"), ParamKind::bool(false)));
    }
    rows
}

/// Opens Object › Vector Halftone, previewing from its first frame.
pub(crate) fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    let ctx = app.ui_ctx.clone().ok_or("no window")?;
    let document = app.session.active().map(|doc| (doc.uid, doc.reverts)).ok_or("no document")?;
    let initial = opening_fields(&app.ui.vector_halftone_options);
    let canvas = crate::doc_windows::current(app).map(crate::canvas::canvas_id);
    let dialog = HostedParamDialog::command(&ctx, CMD, initial, move |fields| {
        let rows = screen_params(false, fields);
        let dialog = ParamDialog::command(CMD, tl!("Vector Halftone"), rows).previews(true).values(Bind::bound(fields));
        match canvas {
            Some(canvas) => dialog.canvas(canvas),
            None => dialog,
        }
    });
    let ok = |app: &mut VectorcraftApp, result: &ParamResult| {
        let open = app.effect_dialogs.halftone.as_ref().ok_or("the dialog is closed")?;
        if !open.in_source(app) {
            let why = if open.reverted(app) {
                tl!("The document was reverted. Reopen this dialog to continue.")
            } else {
                tl!("Return to the original drawing to apply Vector Halftone")
            };
            return Err(why.into());
        }
        let params = Value::Object(command_params(&result.fields));
        let mut open = app.effect_dialogs.halftone.take().ok_or("the dialog is closed")?;
        let done = std::mem::take(&mut open.preview).commit(app, CMD, params);
        if done.is_err() {
            app.effect_dialogs.halftone = Some(open);
        } else {
            app.ui.vector_halftone_options = remembered_options(&result.fields);
        }
        done.map(|_| ())
    };
    let cancel: Box<dyn FnOnce(&mut VectorcraftApp)> = Box::new(|app| {
        if let Some(open) = app.effect_dialogs.halftone.take()
            && open.in_source(app)
            && owns_preview(app)
        {
            open.preview.cancel(app);
        }
    });
    let id = open_held_with(app, dialog, ok, HeldOptions { cancel: Some(cancel), ..Default::default() }).ok_or("no window")?;
    app.effect_dialogs.halftone = Some(Open { id, document, preview: LivePreview::default() });
    Ok(Value::Null)
}

/// The command's parameters from the dialog's fields. With a named style, the stored Shape and
/// Angle are left out so that the style's own shape and angle apply.
pub(crate) fn command_params(fields: &DialogFields) -> serde_json::Map<String, Value> {
    let mut params = json_of(&screen_params(false, fields), fields);
    if named_style(fields) {
        params.remove("shape");
        params.remove("angle");
    }
    params
}

/// Whether the stored style is a named one, which sets the shape and the angle; Custom, no style
/// and a style this build does not know keep the stored Shape and Angle, so their rows show.
fn named_style(fields: &DialogFields) -> bool {
    matches!(fields.text("style").and_then(vectorcraft_effects::addons::halftone::style), Some(Some(_)))
}

/// Runs or ends the open dialog's preview for this frame.
pub(crate) fn pump(app: &mut VectorcraftApp, _ctx: &egui::Context) {
    let Some(mut open) = app.effect_dialogs.halftone.take() else { return };
    if !open.in_source(app) {
        open.preview = LivePreview::default();
        app.effect_dialogs.halftone = Some(open);
        return;
    }
    let shown = app.dialogs().and_then(|host| {
        host.with(|h| {
            h.get_by_id::<HostedParamDialog>(open.id).map(|d| {
                let params = command_params(d.fields());
                (d.is_previewing(), Value::Object(params))
            })
        })
    });
    if let Some((on, params)) = shown {
        // `run` reports a failed preview on the status line itself.
        let _ = open.preview.run(app, on, "Vector Halftone", CMD, &params);
    }
    app.effect_dialogs.halftone = Some(open);
}

/// Whether the open Object → Vector Halftone dialog is showing its temporary dot group.
pub(crate) fn previewing(app: &VectorcraftApp) -> bool {
    let Some(open) = app.effect_dialogs.halftone.as_ref() else { return false };
    open.in_source(app)
        && owns_preview(app)
        && app.dialogs().is_some_and(|host| host.with(|h| h.get_by_id::<HostedParamDialog>(open.id).is_some_and(HostedParamDialog::is_previewing)))
}

impl Open {
    fn in_source(&self, app: &VectorcraftApp) -> bool {
        app.session.active().is_some_and(|doc| (doc.uid, doc.reverts) == self.document)
    }

    /// Whether the active drawing is the opening one, reverted since the dialog opened.
    fn reverted(&self, app: &VectorcraftApp) -> bool {
        let (uid, reverts) = self.document;
        app.session.active().is_some_and(|doc| doc.uid == uid && doc.reverts != reverts)
    }
}

fn owns_preview(app: &VectorcraftApp) -> bool {
    app.session.active().and_then(|st| st.interaction.as_ref()?.preview.as_ref()).is_some_and(|(cmd, _)| cmd == CMD)
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use vectorcraft_engine::Session;

    use super::*;
    use crate::tests::panel_harness::Panel;

    const REVERTED: &str = "The document was reverted. Reopen this dialog to continue.";

    /// A panel over a saved drawing of one black ellipse, with Vector Halftone open on it. The
    /// directory holds the saved file.
    fn open_on_a_saved_drawing(tag: &str) -> (Panel, vectorcraft_testkit::TempDir) {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        new_drawing(&mut app, 50);
        let dir = vectorcraft_testkit::TempDir::new(tag);
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        open_dialog(&mut panel);
        (panel, dir)
    }

    fn new_drawing(app: &mut VectorcraftApp, x: u32) {
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        app.run("shape.ellipse", json!({"x": x, "y": 50, "width": 120, "height": 100})).unwrap();
        app.run("paint.setFill", json!({"color": "#000000"})).unwrap();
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

    fn options_in_dialog(panel: &Panel) -> Value {
        let id = id(panel);
        panel.app().dialogs().unwrap().with(|host| {
            let fields = host.get_by_id::<HostedParamDialog>(id).unwrap().fields();
            Value::Object(command_params(fields))
        })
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

    #[test]
    fn vector_halftone_remembers_applied_options_across_undo_documents_and_restart() {
        use craft::settings::Settings;
        use craft::settings::document::{deserialize_sections, merge_into, new_document};

        let (mut panel, _dir) = open_on_a_saved_drawing("halftone-last-used");
        set(&mut panel, "preview", json!(false));
        let (original, undo) = (doc(&panel), undo_steps(&panel));
        let original_uid = panel.app().session.doc().unwrap().uid;
        let choices = [
            ("shape", json!("diamond")),
            ("frequency", json!(29)),
            ("angle", json!(23)),
            ("screening", json!("hybrid")),
            ("minDot", json!(15)),
            ("color", json!([0.2, 0.4, 0.6])),
            ("keepOriginal", json!(true)),
            ("preview", json!(true)),
        ]
        .map(|(key, value)| (key.to_owned(), value));
        let dialog = id(&panel);
        let host = panel.app().dialogs().unwrap();
        host.with(|host| host.set_json_fields(panel.ctx(), dialog, &choices)).unwrap();
        panel.frame();
        panel.frame();
        let confirmed = options_in_dialog(&panel);
        assert_eq!(confirmed["color"], json!("#336699"), "the dialog sends the chosen color with the command options");
        assert_ne!(doc(&panel), original, "the chosen options preview on this drawing");
        panel.click("OK");
        panel.frame();
        assert_eq!(undo_steps(&panel), undo + 1, "OK keeps the preview as one undo step");
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(doc(&panel), original, "Undo restores the original drawing");

        open_dialog(&mut panel);
        assert_eq!(options_in_dialog(&panel), confirmed, "Undo does not undo the remembered options");
        panel.click("Cancel");
        panel.frame();

        new_drawing(&mut panel.app(), 83);
        let other_original = doc(&panel);
        assert_ne!(panel.app().session.doc().unwrap().uid, original_uid);
        open_dialog(&mut panel);
        assert_eq!(options_in_dialog(&panel), confirmed, "the options also open on another drawing");
        assert_ne!(doc(&panel), other_original, "the preview uses the other drawing's selection");
        panel.click("Cancel");
        panel.frame();
        assert_eq!(doc(&panel), other_original, "Cancel rolls back only that drawing's preview");
        assert_eq!(panel.app().session.documents().iter().find(|doc| doc.uid == original_uid).unwrap().doc, original);

        let snapshot = crate::from_app(&panel.app());
        let mut stored = new_document(crate::AppSettings::SCHEMA_VERSION);
        merge_into(&mut stored, &snapshot).unwrap();
        let read = stored.to_string().parse().unwrap();
        let (restored, errors) = deserialize_sections::<crate::AppSettings>(&read);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(restored.ui.vector_halftone_options, confirmed, "the profile holds the command options only");
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.ui = restored.ui;
        new_drawing(&mut app, 91);
        let mut restarted = Panel::new(app, crate::tests::picks::dialogs);
        open_dialog(&mut restarted);
        assert_eq!(options_in_dialog(&restarted), confirmed, "the restored desktop profile opens with the same options");
    }

    #[test]
    fn vector_halftone_keeps_saved_display_color_in_wide_working_rgb() {
        use vectorcraft_color::{Color, cms};

        // The working color profile is shared by all tests in a process.
        const CHILD: &str = "VECTORCRAFT_TEST_HALFTONE_WIDE_WORKING_RGB";
        if std::env::var_os(CHILD).is_none() {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "dialogs::halftone::tests::vector_halftone_keeps_saved_display_color_in_wide_working_rgb", "--nocapture"])
                .env(CHILD, "1")
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success() && stdout.contains("test result: ok. 1 passed; 0 failed;"),
                "isolated Halftone color test failed:\n{stdout}\n{}",
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }
        cms::set_active(&cms::ColorSettings { rgb: cms::WIDE_GAMUT_RGB.into(), ..Default::default() }).unwrap();

        let display_hex = json!("#336699");
        let mut saved = json!({"color": display_hex});
        for _ in 0..2 {
            let reopened = opening_fields(&saved);
            assert_eq!(command_params(&reopened)["color"], display_hex, "reopening sends the original display color on Apply");
            saved = remembered_options(&reopened);
        }

        let working_color = Color::rgb8(0x33, 0x66, 0x99);
        let managed_display_hex = json!(working_color.to_hex());
        assert_ne!(managed_display_hex, display_hex, "this working color differs from the display color");
        let reopened = opening_fields(&json!({"color": working_color}));
        assert_eq!(command_params(&reopened)["color"], managed_display_hex, "working-space color objects still convert to display");
    }

    #[test]
    fn vector_halftone_cancel_and_refused_ok_keep_the_last_applied_options() {
        let (mut panel, _dir) = open_on_a_saved_drawing("halftone-options-refused");
        set(&mut panel, "frequency", json!(27));
        let confirmed = options_in_dialog(&panel);
        panel.click("OK");
        panel.frame();
        panel.app().run("edit.undo", json!({})).unwrap();

        open_dialog(&mut panel);
        let prior_preview = doc(&panel);
        set(&mut panel, "frequency", json!(37));
        assert_ne!(doc(&panel), prior_preview, "the canceled draft did preview its new options");
        panel.click("Cancel");
        panel.frame();
        open_dialog(&mut panel);
        assert_eq!(options_in_dialog(&panel), confirmed);

        set(&mut panel, "preview", json!(false));
        set(&mut panel, "frequency", json!(47));
        panel.app().run("select.none", json!({})).unwrap();
        let (before, undo) = (doc(&panel), undo_steps(&panel));
        panel.click("OK");
        panel.frame();
        let dialog = id(&panel);
        let held = panel.app().dialogs().unwrap().with(|host| host.held_state(dialog));
        assert!(matches!(held, Some(craft::ui::dialog::HeldOk::Refused(_))), "{held:?}");
        assert_eq!(doc(&panel), before, "the refused command changes no art");
        assert_eq!(undo_steps(&panel), undo, "the refused command adds no undo step");
        panel.click("Cancel");
        panel.frame();
        panel.app().run("select.all", json!({})).unwrap();
        open_dialog(&mut panel);
        assert_eq!(options_in_dialog(&panel), confirmed, "refused OK did not replace the saved options");
    }

    #[test]
    fn vector_halftone_overlays_only_valid_options_on_profile_defaults() {
        let old_profile: crate::AppSettings = serde_json::from_value(json!({"ui": {}})).unwrap();
        let mut expected = command_params(&opening_fields(&old_profile.ui.vector_halftone_options));
        let rows = screen_params(false, &DialogFields::new());
        let defaults = fields_of(&rows, fields().as_object().unwrap());
        assert_eq!(expected, command_params(&defaults), "a profile without halftone settings uses the original defaults");
        let partial =
            json!({"screening": "HYBRID", "minDot": 15, "frequency": 500, "shape": "obsolete", "clip": null, "preview": false, "ids": [17]});
        expected.insert("screening".into(), json!("hybrid"));
        expected.insert("minDot".into(), json!(15));
        assert_eq!(command_params(&opening_fields(&partial)), expected, "unknown and invalid entries cannot change the drawing options");
    }

    /// After File > Revert the draft does not preview on the restored drawing, OK is refused and
    /// changes nothing, and Cancel changes nothing; reopened, the dialog applies again.
    #[test]
    fn vector_halftone_refuses_its_draft_after_file_revert() {
        let (mut panel, _dir) = open_on_a_saved_drawing("halftone-revert");
        set(&mut panel, "frequency", json!(25));
        assert!(previewing(&panel.app()), "the draft previews before the revert");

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
        assert!(previewing(&panel.app()), "the reopened dialog previews on the restored drawing");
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
}
