//! Tangent Circle in the interface: its dialog (the diameter, with two shapes selected, and which
//! circle to draw, or all), which previews the circles on the canvas and runs
//! `addon.pathtools.tangentCircle` on OK.

use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind};
use serde_json::{Value, json};

use crate::VectorcraftApp;
use crate::addons::dialogs::{self, Spec};
use crate::canvas::rulers::general_lengths;

/// The command.
pub const COMMAND: &str = "addon.pathtools.tangentCircle";
/// The radius the command takes (pt).
const RADII: std::ops::RangeInclusive<f64> = 0.01..=1e6;
/// The most circles the command lists.
const MAX_CIRCLES: u64 = 64;
/// The diameter the dialog opens on (pt).
const DIAMETER: f64 = 72.0;

/// How the dialog's values reach the command; the preview's answer says how many circles were found.
pub(crate) static SPEC: Spec = Spec { command: COMMAND, params, found: Some(found), pin_opening_artboard: false };

/// The circle number the choice holds (an option id): 0 is every circle, `k` the k-th, counted from 1.
fn circle(fields: &DialogFields) -> u64 {
    fields.text("circle").and_then(|id| id.parse().ok()).unwrap_or(0)
}

/// The command's parameters: the radius only with two shapes.
fn params(fields: &DialogFields) -> Value {
    let mut p = json!({ "circle": circle(fields) });
    if fields.bool("twoShapes").unwrap_or(false) {
        p["radius"] = json!(fields.number("diameter").unwrap_or(DIAMETER) / 2.0);
    }
    p
}

/// Takes the preview's answer into the dialog: the circles found, which the Circle choice lists. A preview that
/// failed found none, so the choice goes back to All.
fn found(dialog: &mut HostedParamDialog, answer: Result<&Value, &str>) {
    match answer {
        Ok(result) => dialog.set_field("found", FieldValue::Int(result["found"].as_i64().unwrap_or(0))),
        Err(_) => {
            dialog.set_field("found", FieldValue::Int(0));
            dialog.set_field("circle", FieldValue::Text("0".into()));
        }
    }
}

/// Opens Tangent Circle's dialog on a diameter of 72 pt and every circle.
pub(crate) fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    // The preview selects the circles it draws, so count the selection once. Three shapes determine the diameter.
    let two = app.session.active().is_some_and(|st| st.selection.objects.len() == 2);
    let fields = DialogFields::from_pairs([
        ("diameter", FieldValue::Number(DIAMETER)),
        ("circle", FieldValue::Text("0".into())),
        ("twoShapes", FieldValue::Bool(two)),
        ("found", FieldValue::Int(0)),
    ]);
    let lengths = general_lengths(app);
    dialogs::open(app, &SPEC, fields, move |fields| {
        // The command lists at most 64 circles; the choice never holds more.
        let listed = u64::try_from(fields.int("found").unwrap_or(0)).unwrap_or(0).min(MAX_CIRCLES).max(circle(fields).min(MAX_CIRCLES));
        let options =
            std::iter::once(("0".to_string(), tl!("All").into())).chain((1..=listed).map(|n| (n.to_string(), n.to_string().into()))).collect();
        let rows = vec![
            Param::number("diameter", tl!("Diameter:"), DIAMETER, 1.0, 2)
                .length(lengths)
                .bounds(Some(2.0 * RADII.start()), Some(2.0 * RADII.end()))
                .enabled_when("twoShapes", FieldValue::Bool(true)),
            Param::new("circle", tl!("Circle:"), ParamKind::choice(options, Some("0".into()))),
        ];
        ParamDialog::new(COMMAND, tl!("Tangent Circle"), rows).values(Bind::bound(fields)).previews(true)
    })
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};
    use vectorcraft_engine::Session;

    use crate::addons::dialogs::tests::{cancel, confirm, ctx, dialog_id, frame, read, set};
    use crate::{VectorcraftApp, menus};

    fn circle(app: &mut VectorcraftApp, cx: f64, cy: f64, r: f64) -> u64 {
        app.run("shape.ellipse", json!({"x": cx - r, "y": cy - r, "width": 2.0 * r, "height": 2.0 * r})).unwrap()["id"].as_u64().unwrap()
    }

    #[test]
    fn actual_diameter_and_circle_edits_control_preview_cancel_and_ok() {
        use crate::tests::panel_harness::Panel;
        use craft::ui::contract::Role;
        use craft::ui::patterns::form_dialogs::HostedParamDialog;

        fn app() -> VectorcraftApp {
            let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
            app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
            let a = circle(&mut app, 100.0, 100.0, 10.0);
            let b = circle(&mut app, 130.0, 100.0, 10.0);
            app.run("select.set", json!({"ids": [a, b]})).unwrap();
            app
        }

        fn draw(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
            if let Some(dialogs) = app.dialogs() {
                dialogs.with(|host| host.run(ui));
            }
            crate::dialogs::host::pump(app, ui.ctx());
        }

        fn previewing(app: &VectorcraftApp) -> bool {
            let id = dialog_id(app);
            app.dialogs().unwrap().with(|host| host.get_by_id::<HostedParamDialog>(id).unwrap().is_previewing())
        }

        fn count(app: &VectorcraftApp) -> usize {
            app.session.active().unwrap().doc.layers[0].children().unwrap().len()
        }

        fn last_bounds(app: &VectorcraftApp) -> craft_geom::Rect {
            app.session.active().unwrap().doc.layers[0].children().unwrap().last().unwrap().geometric_bounds().unwrap()
        }

        let mut expected = app();
        expected.run(super::COMMAND, json!({"radius": 20, "circle": 2})).unwrap();
        let expected = last_bounds(&expected);

        for cancel in [true, false] {
            let app = app();
            let original = app.session.active().unwrap().doc.clone();
            let selection = app.session.active().unwrap().selection.clone();
            let undo = app.session.active().unwrap().history.undo.len();
            let mut panel = Panel::new(app, draw);
            panel.room(egui::vec2(800.0, 600.0));
            crate::addons::dialogs::tests::open_item(&mut panel.app(), "Path Precision Tools", "Tangent Circle…");
            panel.frame();
            let id = dialog_id(&panel.app());
            assert!(previewing(&panel.app()), "the hosted dialog starts with Preview on");
            assert_eq!(count(&panel.app()), 10);
            panel.click_role("Preview", Role::CHECK_BOX);
            assert!(!previewing(&panel.app()));
            assert_eq!(panel.app().session.active().unwrap().doc, original);
            panel.click_role("Diameter", Role::SPIN_BUTTON);
            panel.key(egui::Key::A, egui::Modifiers::COMMAND);
            panel.type_text("40 pt");
            panel.key(egui::Key::Tab, egui::Modifiers::NONE);
            assert_eq!(read(&panel.app(), id, |fields| fields.number("diameter")), Some(40.0));
            assert_eq!(count(&panel.app()), 2, "editing with Preview off keeps the originals");
            panel.click_role("Preview", Role::CHECK_BOX);
            assert!(previewing(&panel.app()));
            assert_eq!(count(&panel.app()), 8);
            assert_eq!(read(&panel.app(), id, |fields| fields.int("found")), Some(6));
            panel.click("Circle");
            panel.click("2");
            assert_eq!(read(&panel.app(), id, |fields| fields.text("circle").map(str::to_owned)), Some("2".into()));
            assert_eq!(count(&panel.app()), 3);
            let actual = last_bounds(&panel.app());
            assert!((actual.x0 - expected.x0).abs() < 1e-6 && (actual.y0 - expected.y0).abs() < 1e-6);
            assert!((actual.x1 - expected.x1).abs() < 1e-6 && (actual.y1 - expected.y1).abs() < 1e-6);
            assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);
            panel.click(if cancel { "Cancel" } else { "OK" });
            assert!(panel.app().dialogs().unwrap().with(|host| host.open_dialogs().is_empty()));
            assert!(!panel.app().session.in_interaction());
            if cancel {
                let app = panel.app();
                let state = app.session.active().unwrap();
                assert_eq!(state.doc, original);
                assert_eq!(state.selection, selection);
                assert_eq!(state.history.undo.len(), undo);
            } else {
                assert_eq!(count(&panel.app()), 3);
                assert_eq!(last_bounds(&panel.app()), actual);
                assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo + 1);
                panel.app().run("edit.undo", json!({})).unwrap();
                assert_eq!(panel.app().session.active().unwrap().doc, original);
            }
        }
    }

    #[test]
    fn tangent_circle_previews_picks_one_cancels_and_runs_on_ok() {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        let a = circle(&mut app, 100.0, 100.0, 10.0);
        let b = circle(&mut app, 130.0, 100.0, 10.0);
        app.run("select.set", json!({"ids": [a, b]})).unwrap();
        menus::invoke(&mut app, super::COMMAND, Value::Null);
        let dialog = dialog_id(&app);
        let count = |app: &VectorcraftApp| app.session.doc().unwrap().doc.layers[0].children().unwrap().len();
        // Preview starts at the same size as before (radius 36), with all eight circles listed.
        frame(&mut app);
        assert_eq!(read(&app, dialog, |f| f.number("diameter")), Some(72.0));
        assert_eq!(count(&app), 10, "previewed on opening: {}", app.ui.status);
        assert_eq!(read(&app, dialog, |f| f.int("found")), Some(8));
        set(&app, dialog, "diameter", json!(40));
        frame(&mut app);
        // Six circles of radius 20 touch both: all previewed.
        assert_eq!(count(&app), 8, "previewed: {}", app.ui.status);
        assert_eq!(read(&app, dialog, |f| f.int("found")), Some(6));
        set(&app, dialog, "circle", json!("2"));
        frame(&mut app);
        assert_eq!(count(&app), 3, "one previewed");
        // A pick past the circles found is refused: the choice holds only the circles it lists.
        let past = json!(u64::MAX.to_string());
        assert!(app.dialogs().unwrap().with(|h| h.set_json_field(&ctx(&app), dialog, "circle", past)).is_err());
        // A 4 pt diameter cannot reach across the 10 pt gap, so the choice goes back to All.
        set(&app, dialog, "diameter", json!(4));
        frame(&mut app);
        assert_eq!(
            read(&app, dialog, |f| (f.int("found"), f.text("circle").map(str::to_string))),
            (Some(0), Some("0".to_string())),
            "{}",
            app.ui.status
        );
        cancel(&app, dialog);
        frame(&mut app);
        assert_eq!(count(&app), 2, "rolled back");
        app.run("select.set", json!({"ids": [a, b]})).unwrap();
        menus::invoke(&mut app, super::COMMAND, Value::Null);
        let dialog = dialog_id(&app);
        let n = app.session.doc().unwrap().history.undo.len();
        set(&app, dialog, "diameter", json!(10));
        assert!(confirm(&app, dialog), "OK is on");
        frame(&mut app);
        assert_eq!(app.session.doc().unwrap().history.undo.len(), n + 1);
        // A 10 pt diameter fits the gap exactly.
        assert_eq!(count(&app), 3);
    }
}
