//! Eyedropper Options (double-click the Eyedropper tool): the raster sample size and the Picks Up /
//! Applies trees of attributes. OK runs `eyedropper.setOptions` (the options live in the
//! preferences). Reset puts the defaults back in the fields.
//!
//! Fields: `sampleSize` (1, 3 or 5), `pickUp` and `apply` (`{appearance: {transparency, fill:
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
use vectorcraft_engine::EyedropperOptions;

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

/// The fields that hold which branches of the two trees are open.
const OPEN_KEYS: [&str; 2] = ["__pickUpOpen", "__applyOpen"];

/// The rows: the sample size (its option ids are the sizes as text) and the two trees.
fn params() -> Vec<Param> {
    let sizes = SAMPLE_SIZES.iter().map(|(n, label)| (n.to_string(), Label::from(tl!(label)))).collect();
    vec![
        Param::new("sampleSize", tl!("Raster Sample Size:"), ParamKind::choice(sizes, Some("1".into()))),
        Param::custom("trees", "", trees).companions(["pickUp", "apply", "__pickUpOpen", "__applyOpen"]).full_width(),
    ]
}

/// Open the dialog with the current options.
pub fn open(app: &mut VectorcraftApp) {
    let opened = app.ui_ctx().and_then(|ctx| {
        let (dialog, ok) = dialog(app, &ctx);
        host::open_held(app, dialog, ok)
    });
    if opened.is_none() {
        app.status(tl!("No window to show the dialog in.").to_string());
    }
}

/// `options` as the rows `params` hold them.
fn fields_of(params: &[Param], options: &EyedropperOptions) -> DialogFields {
    let mut options = json!(options);
    if let Some(size) = options.get("sampleSize").and_then(Value::as_u64) {
        options["sampleSize"] = json!(size.to_string());
    }
    options.as_object().map(|m| form::fields_of(params, m)).unwrap_or_default()
}

/// The dialog with the current options, and what its OK runs.
pub fn dialog(app: &VectorcraftApp, ctx: &egui::Context) -> (HostedParamDialog, host::HeldOk<ParamResult>) {
    let params = params();
    let fields = fields_of(&params, &app.session().prefs.eyedropper);
    let defaults = fields_of(&params, &EyedropperOptions::default());
    let shown = params.clone();
    let ok = move |app: &mut VectorcraftApp, result: &ParamResult| {
        let mut values = form::json_of(&params, &result.fields);
        // The command takes the size as a number.
        if let Some(size) = values.get("sampleSize").and_then(Value::as_str).and_then(|s| s.parse::<u64>().ok()) {
            values.insert("sampleSize".into(), json!(size));
        }
        app.run("eyedropper.setOptions", Value::Object(values)).map(|_| ())
    };
    let dialog = HostedParamDialog::new(ctx, KIND, fields, move |f| {
        // Reset leaves the branches of the trees open or closed as they are.
        let mut back = defaults.clone();
        for key in OPEN_KEYS {
            if let Some(open) = f.get(key) {
                back.set(key, open.clone());
            }
        }
        ParamDialog::new(KIND, tl!("Eyedropper Options"), shown.clone()).values(Bind::bound(f)).reset_to(back).reset_button(true)
    });
    (dialog, Box::new(ok))
}

/// Reuse the dialog's option rows in a narrow tool-options panel. The two trees stack
/// vertically and their disclosure state belongs to the panel, rather than the preferences.
pub fn inline(ui: &mut egui::Ui, app: &mut VectorcraftApp) {
    use craft::ui::patterns::form_dialogs::ParamRows;
    let mut rows = params();
    if let Some(row) = rows.iter_mut().find(|row| row.key == "trees") {
        *row = Param::custom("trees", "", stacked_trees).companions(["pickUp", "apply", "__pickUpOpen", "__applyOpen"]).full_width();
    }
    let original = json!(app.session().prefs.eyedropper);
    let mut values = original.as_object().cloned().unwrap_or_default();
    if let Some(size) = values.get("sampleSize").and_then(Value::as_u64) {
        values.insert("sampleSize".into(), json!(size.to_string()));
    }
    let mut fields = form::fields_of(&rows, &values);
    for key in OPEN_KEYS {
        let id = ui.make_persistent_id(key);
        if let Some(value) = ui.ctx().data(|data| data.get_temp::<[bool; 3]>(id)) {
            fields.set(key, FieldValue::Json(json!(value)));
        }
    }
    ParamRows::new(tl!("Eyedropper Options"), &rows, Bind::bound(&mut fields)).show(ui);
    if !craft::ui::runtime::measure::effect(ui.ctx(), "eyedropper tool options") {
        return;
    }
    for key in OPEN_KEYS {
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
                    name_control(output.response(), format!("{label} {}, {direction}", tl!("Options")));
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

/// Gives `shown`'s node in the accessibility tree the name `name`. A measuring run makes no node for a control, and a
/// node made there for the name would stand outside the group that shows the control.
fn name_control(shown: &egui::Response, name: String) {
    if shown.ctx.has_accesskit_node(shown.id) {
        shown.clone().accessible_name(name);
    }
}

fn option_checkbox(ui: &mut egui::Ui, node: &mut Value, key: (&str, &str), label: &'static str, name: String) -> bool {
    let shown = state(node).map_or(Mixed::Mixed, Mixed::Same);
    let output = Checkbox::new(Bind::given(shown)).label(label).id_salt(key).show(ui);
    name_control(output.response(), name);
    if let Some(&on) = output.value() {
        set_all(node, on);
        true
    } else {
        false
    }
}

/// What the interface's tests read of this module.
#[cfg(any(test, feature = "testing"))]
pub mod testing {
    use super::Value;

    /// `set_all` of this module.
    pub fn set_all(v: &mut Value, on: bool) {
        super::set_all(v, on)
    }

    /// `state` of this module.
    pub fn state(v: &Value) -> Option<bool> {
        super::state(v)
    }
}
