//! Perspective Grid Options (double-click the Perspective Grid tool): whether the Plane Switching
//! Widget shows and which corner of the window it sits in, and what Automatic Plane Positioning
//! takes a point from. OK runs `perspective.widget.options` (the options live in the preferences).
//!
//! Fields: `show` (bool), `position` (`topLeft`, `topRight`, `bottomLeft`, `bottomRight`),
//! `anchorPoint` (bool) and `gridlineIntersection` (bool).

use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use serde_json::{Value, json};
use vectorcraft_tools::distort::perspective::widget::WidgetCorner;

use super::form;
use super::host::{HeldOk, open_held};
use crate::VectorcraftApp;

/// The dialog kind of Perspective Grid Options.
pub const KIND: &str = "perspectiveGridOptions";

/// The command OK runs.
const CMD: &str = "perspective.widget.options";

/// The dialog's rows; the position row is off while the widget is hidden.
fn params() -> Vec<Param> {
    let corners = WidgetCorner::ALL.iter().map(|c| (c.id().to_string(), c.label().into())).collect();
    vec![
        Param::new("show", tl!("Show Active Plane Widget"), ParamKind::bool(true)),
        Param::new("position", tl!("Widget Position:"), ParamKind::choice(corners, None)).enabled_when("show", true),
        Param::section(tl!("Automatic Plane Positioning")),
        Param::new("anchorPoint", tl!("Anchor Point of Perspective Artwork"), ParamKind::bool(true)),
        Param::new("gridlineIntersection", tl!("Intersection of Gridlines"), ParamKind::bool(true)),
    ]
}

fn build(fields: &mut DialogFields) -> ParamDialog<'_> {
    ParamDialog::new(KIND, tl!("Perspective Grid Options"), params()).values(Bind::bound(fields))
}

/// Open the dialog with the current options.
pub fn open(app: &mut VectorcraftApp) {
    let Some(ctx) = app.ui_ctx.clone() else {
        app.status("no window".to_string());
        return;
    };
    let Some((dialog, ok)) = dialog(app, &ctx) else { return };
    if open_held(app, dialog, ok).is_none() {
        app.status("no window".to_string());
    }
}

/// The dialog with the current options, and what its OK runs.
pub(crate) fn dialog(app: &VectorcraftApp, ctx: &egui::Context) -> Option<(HostedParamDialog, HeldOk<ParamResult>)> {
    let Value::Object(map) = json!(app.session.prefs.perspective_widget) else { return None };
    let dialog = HostedParamDialog::new(ctx, KIND, form::fields_of(&params(), &map), build);
    // A refusal keeps the dialog open with the reason under its rows.
    let ok = |app: &mut VectorcraftApp, r: &ParamResult| app.run(CMD, Value::Object(form::json_of(&params(), &r.fields))).map(|_| ());
    Some((dialog, Box::new(ok)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{panel_harness::Panel, picks::dialogs};
    use craft::ui::contract::Role;
    use vectorcraft_engine::Session;

    fn open_options(panel: &mut Panel) {
        panel.app().run("tool.options", json!({"tool": "perspectiveGrid"})).unwrap();
        panel.frame();
    }

    #[test]
    fn perspective_grid_options_show_and_apply_widget_preferences() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.prefs.perspective_widget.position = WidgetCorner::BottomRight;
        let mut panel = Panel::new(app, dialogs);
        open_options(&mut panel);

        assert_eq!(panel.value_role("Widget Position", Role::COMBO_BOX).as_deref(), Some("Bottom Right"));
        panel.click_role("Widget Position", Role::COMBO_BOX);
        panel.click("Top Right");
        panel.click("Intersection of Gridlines");
        panel.click("OK");
        let saved = panel.app().session.prefs.perspective_widget;
        assert_eq!(saved.position, WidgetCorner::TopRight);
        assert!(!saved.gridline_intersection);

        open_options(&mut panel);
        assert_eq!(panel.value_role("Widget Position", Role::COMBO_BOX).as_deref(), Some("Top Right"));
        panel.click("Show Active Plane Widget");
        panel.click("Cancel");
        assert_eq!(panel.app().session.prefs.perspective_widget, saved);
    }

    /// The text of docs/control-protocol.md that the next test sends.
    const CONTROL_OPTIONS: [&str; 3] = [
        "`perspectiveGridOptions` (fields `show`, `position`: `topLeft`, `topRight`, `bottomLeft`, `bottomRight`",
        "taking input only while `show` is true",
        "Automatic Plane Positioning's `anchorPoint` and `gridlineIntersection`, each true or false",
    ];

    /// Perspective Grid Options answered with the requests docs/control-protocol.md gives, sent through the control
    /// channel: the dialog lists `show`, `position`, `anchorPoint` and `gridlineIntersection`, `position` takes a corner
    /// name only while `show` is true, and OK saves the four.
    #[test]
    fn the_documented_perspective_grid_options_fields_are_the_ones_it_lists() {
        crate::testing::assert_documented("docs/control-protocol.md", include_str!("../../../../docs/control-protocol.md"), &CONTROL_OPTIONS);
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.session.prefs.perspective_widget.show = false;
        app.session.prefs.perspective_widget.anchor_point = true;
        app.session.prefs.perspective_widget.gridline_intersection = false;
        app.session.prefs.perspective_widget.position = WidgetCorner::BottomLeft;
        app.run("tool.options", json!({"tool": "perspectiveGrid"})).unwrap();
        let ctx = app.ui_ctx.clone().unwrap();
        let listed = crate::control::inspect(&app, &ctx)["dialogs"].as_array().and_then(|d| d.last().cloned()).expect("the dialog is listed");
        assert_eq!(listed["key"], "perspectiveGridOptions", "{listed}");
        let mut fields: Vec<&str> = listed["fields"].as_object().expect("fields").keys().map(String::as_str).collect();
        fields.sort_unstable();
        assert_eq!(fields, ["anchorPoint", "gridlineIntersection", "position", "show"], "{listed}");
        let r = crate::testing::control_reply(&mut app, "ui.dialog.set", json!({"field": "position", "value": "topRight"}));
        assert_eq!(r["ok"], false, "`position` takes no input while `show` is false: {r}");
        let r = crate::testing::control_reply(&mut app, "ui.dialog.set", json!({"field": "show", "value": true}));
        assert_eq!(r["ok"], true, "{r}");
        let r = crate::testing::control_reply(&mut app, "ui.dialog.set", json!({"field": "position", "value": 2}));
        assert_eq!(r["ok"], false, "`position` takes a corner name, not an index: {r}");
        for (method, params) in [
            ("ui.dialog.set", json!({"field": "position", "value": "topRight"})),
            ("ui.dialog.set", json!({"field": "anchorPoint", "value": false})),
            ("ui.dialog.set", json!({"field": "gridlineIntersection", "value": true})),
            ("ui.dialog.confirm", json!({})),
        ] {
            let r = crate::testing::control_reply(&mut app, method, params.clone());
            assert_eq!(r["ok"], true, "{method} {params} is refused: {r}");
        }
        let saved = app.session.prefs.perspective_widget;
        assert_eq!(
            (saved.show, saved.position, saved.anchor_point, saved.gridline_intersection),
            (true, WidgetCorner::TopRight, false, true),
            "OK saves the four fields"
        );
    }
}
