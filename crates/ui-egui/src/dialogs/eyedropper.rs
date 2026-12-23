//! Eyedropper Options (double-click the Eyedropper tool): the raster sample size, whether to skip
//! locked layers, and the Picks Up / Applies trees of attributes. OK runs `eyedropper.setOptions`
//! to save the preferences.
//!
//! Fields: `sampleSize` (1, 3 or 5), `ignoreLockedLayers`, `pickUp` and `apply` (`{appearance: {transparency, fill:
//! {color, transparency, overprint}, stroke: {color, transparency, overprint, weight, cap, join,
//! miter, dash}}, character, paragraph}`, each leaf a bool).

use craft::behavior::{ColumnWidth, Mixed};
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, Outcome as _, Props as _, Show as _, ShowContainer as _};
use craft::ui::controls::disclosure::Disclosure;
use craft::ui::display::Text;
use craft::ui::layout::{CellAlign, empty_cell};
use craft::ui::layout_components::Grid;
use craft::ui::patterns::form_dialogs::{CustomContext, DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use craft::ui::runtime::env::Label;
use craft::ui::style::TypeRole;
use serde_json::{Value, json};

use super::{form, host};
use crate::VectorcraftApp;

/// The dialog kind of Eyedropper Options.
pub const KIND: &str = "eyedropperOptions";

/// The raster sample sizes: (pixels square, label).
const SAMPLE_SIZES: [(u64, &str); 3] = [(1, "Point Sample"), (3, "3 x 3 Average"), (5, "5 x 5 Average")];

/// The rows of a Picks Up / Applies tree: (JSON pointer into the tree, label, depth).
const TREE: &[(&str, &str, u8)] = &[
    ("/appearance", "Appearance", 0),
    ("/appearance/transparency", "Transparency", 1),
    ("/appearance/fill", "Focal Fill", 1),
    ("/appearance/fill/color", "Color", 2),
    ("/appearance/fill/transparency", "Transparency", 2),
    ("/appearance/fill/overprint", "Overprint", 2),
    ("/appearance/stroke", "Focal Stroke", 1),
    ("/appearance/stroke/color", "Color", 2),
    ("/appearance/stroke/transparency", "Transparency", 2),
    ("/appearance/stroke/overprint", "Overprint", 2),
    ("/appearance/stroke/weight", "Weight", 2),
    ("/appearance/stroke/cap", "Cap", 2),
    ("/appearance/stroke/join", "Join", 2),
    ("/appearance/stroke/miter", "Miter Limit", 2),
    ("/appearance/stroke/dash", "Dash Pattern", 2),
    ("/character", "Character Style", 0),
    ("/paragraph", "Paragraph Style", 0),
];

/// The rows: the raster sample size, whether to skip locked layers, and the two trees.
fn params() -> Vec<Param> {
    let sizes = SAMPLE_SIZES.iter().map(|(n, label)| (n.to_string(), Label::from(tl!(label)))).collect();
    vec![
        Param::new("sampleSize", tl!("Raster Sample Size:"), ParamKind::choice(sizes, Some("1".into()))),
        Param::new("ignoreLockedLayers", tl!("Ignore Locked Layers"), ParamKind::bool(false)),
        Param::custom("trees", "", trees).companions(["pickUp", "apply", "__pickUpOpen", "__applyOpen"]).full_width(),
    ]
}

/// Open the dialog with the current options.
pub fn open(app: &mut VectorcraftApp) {
    let opened = app.ui_ctx.clone().and_then(|ctx| {
        let (dialog, ok) = dialog(app, &ctx);
        host::open_held(app, dialog, ok)
    });
    if opened.is_none() {
        app.status(tl!("No window to show the dialog in.").to_string());
    }
}

/// The dialog with the current options, and what its OK runs.
pub(crate) fn dialog(app: &VectorcraftApp, ctx: &egui::Context) -> (HostedParamDialog, host::HeldOk<ParamResult>) {
    let params = params();
    let mut options = json!(app.session.prefs.eyedropper);
    if let Some(size) = options.get("sampleSize").and_then(Value::as_u64) {
        options["sampleSize"] = json!(size.to_string());
    }
    let fields = options.as_object().map(|m| form::fields_of(&params, m)).unwrap_or_default();
    let shown = params.clone();
    let ok = move |app: &mut VectorcraftApp, result: &ParamResult| {
        let mut values = form::json_of(&params, &result.fields);
        // The command takes the size as a number.
        if let Some(size) = values.get("sampleSize").and_then(Value::as_str).and_then(|s| s.parse::<u64>().ok()) {
            values.insert("sampleSize".into(), json!(size));
        }
        app.run("eyedropper.setOptions", Value::Object(values)).map(|_| ())
    };
    let dialog =
        HostedParamDialog::new(ctx, KIND, fields, move |f| ParamDialog::new(KIND, tl!("Eyedropper Options"), shown.clone()).values(Bind::bound(f)));
    (dialog, Box::new(ok))
}

/// Reuse the dialog's option rows in a narrow tool-options panel. The two trees stack
/// vertically and their disclosure state belongs to the panel, rather than the preferences.
pub(crate) fn inline(ui: &mut egui::Ui, app: &mut VectorcraftApp) {
    use craft::ui::patterns::form_dialogs::ParamRows;
    let mut rows = params();
    if let Some(row) = rows.iter_mut().find(|row| row.key == "trees") {
        *row = Param::custom("trees", "", stacked_trees).companions(["pickUp", "apply", "__pickUpOpen", "__applyOpen"]).full_width();
    }
    let original = json!(app.session.prefs.eyedropper);
    let mut values = original.as_object().cloned().unwrap_or_default();
    if let Some(size) = values.get("sampleSize").and_then(Value::as_u64) {
        values.insert("sampleSize".into(), json!(size.to_string()));
    }
    let mut fields = form::fields_of(&rows, &values);
    let open_keys = ["__pickUpOpen", "__applyOpen"];
    for key in open_keys {
        let id = ui.make_persistent_id(key);
        if let Some(value) = ui.ctx().data(|data| data.get_temp::<[bool; 3]>(id)) {
            fields.set(key, FieldValue::Json(json!(value)));
        }
    }
    ParamRows::new(tl!("Eyedropper Options"), &rows, Bind::bound(&mut fields)).show(ui);
    if !craft::ui::runtime::measure::effect(ui.ctx(), "eyedropper tool options") {
        return;
    }
    for key in open_keys {
        if let Some(FieldValue::Json(value)) = fields.get(key)
            && let Ok(open) = serde_json::from_value::<[bool; 3]>(value.clone())
        {
            let id = ui.make_persistent_id(key);
            ui.ctx().data_mut(|data| data.insert_temp(id, open));
        }
    }

    let mut changed = form::json_of(&rows, &fields);
    if let Some(size) = changed.get("sampleSize").and_then(Value::as_str).and_then(|s| s.parse::<u64>().ok()) {
        changed.insert("sampleSize".into(), json!(size));
    }
    changed.retain(|key, value| original.get(key) != Some(value));
    if !changed.is_empty()
        && let Err(error) = app.run("eyedropper.setOptions", Value::Object(changed))
    {
        app.status(error.to_string());
    }
}

fn stacked_trees(ui: &mut egui::Ui, fields: &mut DialogFields, _: &mut CustomContext) -> egui::Response {
    form::stacked(ui, fields, |ui, fields| {
        option_tree(ui, fields, "pickUp", "__pickUpOpen", tl!("Eyedropper Picks Up:"));
        option_tree(ui, fields, "apply", "__applyOpen", tl!("Eyedropper Applies:"));
    })
}

/// A flag or a branch of flags: `Some(on)` when every flag under it is `on`, `None` when mixed.
fn state(v: &Value) -> Option<bool> {
    match v {
        Value::Bool(b) => Some(*b),
        Value::Object(o) => {
            let mut s = o.values().map(state);
            let first = s.next()??;
            s.all(|x| x == Some(first)).then_some(first)
        }
        _ => Some(false),
    }
}

/// Set every flag under `v` to `on`.
fn set_all(v: &mut Value, on: bool) {
    match v {
        Value::Object(o) => o.values_mut().for_each(|c| set_all(c, on)),
        _ => *v = Value::Bool(on),
    }
}

const OPEN_GROUPS: &[&str] = &["/appearance", "/appearance/fill", "/appearance/stroke"];

/// Each tree has its own disclosure state for this dialog instance.
fn trees(ui: &mut egui::Ui, fields: &mut DialogFields, _: &mut CustomContext) -> egui::Response {
    const COLUMNS: &[ColumnWidth] = &[ColumnWidth::fill(1.0), ColumnWidth::fill(1.0)];
    Grid::new(COLUMNS)
        .cells(CellAlign::Top)
        .fill_width()
        .show(ui, |ui, _| {
            option_tree(ui, fields, "pickUp", "__pickUpOpen", tl!("Eyedropper Picks Up:"));
            option_tree(ui, fields, "apply", "__applyOpen", tl!("Eyedropper Applies:"));
        })
        .output
}

fn option_tree(ui: &mut egui::Ui, fields: &mut DialogFields, key: &str, open_key: &str, title: &'static str) {
    const ROW_COLUMNS: &[ColumnWidth] = &[ColumnWidth::Fixed(16.0), ColumnWidth::fill(1.0)];
    form::stacked(ui, fields, |ui, fields| {
        Text::new(title).role(TypeRole::BodyStrong).show(ui);
        let Some(FieldValue::Json(mut value)) = fields.get(key).cloned() else { return };
        let mut expanded = match fields.get(open_key) {
            Some(FieldValue::Json(value)) => serde_json::from_value::<[bool; 3]>(value.clone()).unwrap_or([false, true, true]),
            _ => [false, true, true],
        };
        let before = expanded;
        let direction = title.trim_end_matches([':', '：']);
        let mut changed = false;
        for &(path, label, depth) in TREE {
            let in_fill = path.starts_with("/appearance/fill/");
            let in_stroke = path.starts_with("/appearance/stroke/");
            if depth > 0 && (!expanded[0] || in_fill && !expanded[1] || in_stroke && !expanded[2]) {
                continue;
            }
            let Some(node) = value.pointer_mut(path) else { continue };
            let group = OPEN_GROUPS.iter().position(|&group| group == path);
            let label = tl!(label);
            Grid::new(ROW_COLUMNS).indent(depth).fill_width().show(ui, |ui, _| {
                if let Some(index) = group {
                    let output = Disclosure::new(Bind::given(expanded[index])).id_salt((key, path, "disclosure")).show(ui);
                    output.response().clone().accessible_name(format!("{label} {}, {direction}", tl!("Options")));
                    if let Some(&open) = output.value() {
                        expanded[index] = open;
                    }
                } else {
                    empty_cell(ui);
                }
                let name = if in_fill {
                    format!("{label}, {}, {direction}", tl!("Focal Fill"))
                } else if in_stroke {
                    format!("{label}, {}, {direction}", tl!("Focal Stroke"))
                } else {
                    format!("{label}, {direction}")
                };
                changed |= option_checkbox(ui, node, (key, path), label, name);
            });
        }
        if changed {
            fields.set(key, FieldValue::Json(value));
        }
        if expanded != before {
            fields.set(open_key, FieldValue::Json(json!(expanded)));
        }
    });
}

fn option_checkbox(ui: &mut egui::Ui, node: &mut Value, key: (&str, &str), label: &'static str, name: String) -> bool {
    let shown = state(node).map_or(Mixed::Mixed, Mixed::Same);
    let output = Checkbox::new(Bind::given(shown)).label(label).id_salt(key).show(ui);
    output.response().clone().accessible_name(name);
    if let Some(&on) = output.value() {
        set_all(node, on);
        true
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests_rectangular_grid::{field_of, set_of, try_confirm};
    use super::*;
    use vectorcraft_engine::Session;

    #[test]
    fn the_dialog_opens_the_trees_independently_and_paints_complete_labels() {
        use egui_kittest::kittest::Queryable;

        let app = VectorcraftApp::new(Session::new(), Default::default());
        let mut ready = false;
        let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(480.0, 740.0)).build_ui_state(
            move |ui, app: &mut VectorcraftApp| {
                if !std::mem::replace(&mut ready, true) {
                    crate::testing::install(ui.ctx());
                    app.adopt_context(ui.ctx());
                    return;
                }
                if let Some(dialogs) = app.dialogs() {
                    dialogs.with(|host| host.run(ui));
                }
                host::pump(app, ui.ctx());
            },
            app,
        );
        h.run_steps(2);
        open(h.state_mut());
        h.run_steps(3);

        let labels = |shapes: &[egui::epaint::ClippedShape], name: &str| -> Vec<egui::Rect> {
            crate::tests::labels::painted_shapes(shapes)
                .into_iter()
                .filter_map(|(shape, transform, clip)| {
                    let egui::Shape::Text(text) = shape else { return None };
                    if text.galley.text() != name {
                        return None;
                    }
                    let bounds = transform * text.galley.rect.translate(text.pos.to_vec2());
                    assert!(bounds.left() >= clip.left() - 1.0 && bounds.right() <= clip.right() + 1.0, "{name} is clipped horizontally");
                    Some(bounds)
                })
                .collect()
        };
        assert!(labels(&h.output().shapes, "Dash Pattern").is_empty(), "Appearance starts closed");
        assert_eq!(labels(&h.output().shapes, "Character Style").len(), 2);

        h.get_by_label("Appearance Options, Eyedropper Picks Up").click();
        h.run_steps(2);
        let dash = labels(&h.output().shapes, "Dash Pattern");
        assert_eq!(dash.len(), 1, "only Picks Up opened");
        let picks_up = labels(&h.output().shapes, "Eyedropper Picks Up:")[0];
        let applies = labels(&h.output().shapes, "Eyedropper Applies:")[0];
        assert!((picks_up.top() - applies.top()).abs() < 1.0, "both headings stay aligned when only one tree expands");
        assert_eq!(labels(&h.output().shapes, "Miter Limit").len(), 1);
        assert!(dash[0].left() > labels(&h.output().shapes, "Focal Stroke")[0].left());

        h.get_by_label("Appearance Options, Eyedropper Applies").click();
        h.run_steps(2);
        assert_eq!(labels(&h.output().shapes, "Dash Pattern").len(), 2);
        h.get_by_label("Focal Stroke Options, Eyedropper Applies").click();
        h.run_steps(2);
        assert_eq!(labels(&h.output().shapes, "Dash Pattern").len(), 1, "only the Applies stroke group closed");

        h.get_by_label("Focal Stroke, Eyedropper Applies").click();
        h.run_steps(2);
        let dash_name = "Dash Pattern, Focal Stroke, Eyedropper Picks Up";
        let dash_in_view = |shapes: &[egui::epaint::ClippedShape], point: egui::Pos2| {
            // The checkbox sits left of its label, so the label's own clip cannot hold the checkbox's point: the label must be
            // painted whole inside its clip (so the dialog's viewport has not cut it off) on the checkbox's row.
            crate::tests::labels::painted_shapes(shapes).into_iter().any(|(shape, transform, clip)| {
                let egui::Shape::Text(text) = shape else { return false };
                let bounds = transform * text.galley.rect.translate(text.pos.to_vec2());
                text.galley.text() == "Dash Pattern"
                    && clip.y_range().contains(point.y)
                    && bounds.left() >= clip.left() - 1.0
                    && bounds.right() <= clip.right() + 1.0
                    && bounds.top() >= clip.top() - 1.0
                    && bounds.bottom() <= clip.bottom() + 1.0
            })
        };
        if !dash_in_view(&h.output().shapes, h.get_by_label(dash_name).rect().center()) {
            h.get_by_label("Focal Stroke, Eyedropper Picks Up").hover();
            h.event(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -96.0),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
                source: egui::MouseWheelSource::Unknown,
            });
            h.run_steps(8);
        }
        let dash = h.get_by_label(dash_name);
        assert!(dash_in_view(&h.output().shapes, dash.rect().center()), "the Picks Up dash checkbox is in the dialog viewport");
        dash.click();
        h.run_steps(2);
        let pickup = field_of(h.state(), KIND, "pickUp");
        assert_eq!(pickup.pointer("/appearance/stroke/dash").and_then(Value::as_bool), Some(false));
        h.get_by_label("OK").click();
        h.run_steps(3);
        let saved = h.state().session.prefs.eyedropper;
        assert!(!saved.apply.appearance.stroke.dash && !saved.apply.appearance.stroke.color);
        assert!(!saved.pick_up.appearance.stroke.dash && saved.pick_up.appearance.stroke.color);

        open(h.state_mut());
        h.run_steps(2);
        assert!(labels(&h.output().shapes, "Dash Pattern").is_empty());
        h.get_by_label("Appearance Options, Eyedropper Applies").click();
        h.run_steps(2);
        h.get_by_label("Focal Stroke, Eyedropper Applies").click();
        h.run_steps(2);
        h.get_by_label("Cancel").click();
        h.run_steps(3);
        assert_eq!(h.state().session.prefs.eyedropper, saved);
    }

    #[test]
    fn the_trees_set_the_options() {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        open(&mut app);
        // A branch's box sets the flags under it; a mixed branch shows a dash.
        let mut apply = field_of(&app, KIND, "apply");
        set_all(apply.pointer_mut("/appearance/stroke").unwrap(), false);
        assert_eq!(state(&apply["appearance"]["stroke"]), Some(false));
        assert_eq!(state(&apply["appearance"]), None);
        set_of(&mut app, KIND, "apply", apply).unwrap();
        set_of(&mut app, KIND, "sampleSize", json!("5")).unwrap();
        assert_eq!(field_of(&app, KIND, "ignoreLockedLayers"), json!(false));
        set_of(&mut app, KIND, "ignoreLockedLayers", json!(true)).unwrap();
        try_confirm(&mut app, KIND).unwrap();
        let o = app.session.prefs.eyedropper;
        assert!(o.ignore_locked_layers);
        assert_eq!(
            (o.sample_size, o.apply.appearance.stroke.dash, o.apply.appearance.fill.color, o.pick_up.appearance.stroke.dash),
            (5, false, true, true)
        );
    }
}
