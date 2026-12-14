//! Eyedropper Options (double-click the Eyedropper tool): the raster sample size and the Picks Up /
//! Applies trees of attributes. OK runs `eyedropper.setOptions` (the options live in the
//! preferences).
//!
//! Fields: `sampleSize` (1, 3 or 5), `pickUp` and `apply` (`{appearance: {transparency, fill:
//! {color, transparency, overprint}, stroke: {color, transparency, overprint, weight, cap, join,
//! miter, dash}}, character, paragraph}`, each leaf a bool).

use craft::behavior::{ColumnWidth, Mixed};
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, Outcome as _, Props as _, Show as _, ShowContainer as _};
use craft::ui::display::Text;
use craft::ui::layout::RowAlign;
use craft::ui::layout_components::{Grid, Row};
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

/// The rows: the sample size (its option ids are the sizes as text) and the two trees.
fn params() -> Vec<Param> {
    let sizes = SAMPLE_SIZES.iter().map(|(n, label)| (n.to_string(), Label::from(tl!(label)))).collect();
    vec![
        Param::new("sampleSize", tl!("Raster Sample Size:"), ParamKind::choice(sizes, Some("1".into()))),
        Param::custom("trees", "", trees).companions(["pickUp", "apply"]).full_width(),
    ]
}

/// Open the dialog with the current options.
pub fn open(app: &mut VectorcraftApp) {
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
    let opened = app.ui_ctx.clone().and_then(|ctx| {
        let dialog = HostedParamDialog::new(&ctx, KIND, fields, move |f| {
            ParamDialog::new(KIND, tl!("Eyedropper Options"), shown.clone()).values(Bind::bound(f))
        });
        host::open_held(app, dialog, ok)
    });
    if opened.is_none() {
        app.status(tl!("No window to show the dialog in.").to_string());
    }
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

/// The two trees share one indented label per row, with independent pick-up and apply controls.
fn trees(ui: &mut egui::Ui, fields: &mut DialogFields, _: &mut CustomContext) -> egui::Response {
    const COLUMNS: &[ColumnWidth] = &[ColumnWidth::fill(1.2), ColumnWidth::fill(1.0), ColumnWidth::fill(1.0)];
    let keys = ["pickUp", "apply"];
    let titles = [tl!("Eyedropper Picks Up:"), tl!("Eyedropper Applies:")];
    let mut values = keys.map(|key| match fields.get(key) {
        Some(FieldValue::Json(value)) => value.clone(),
        _ => Value::Null,
    });
    let mut changed = [false; 2];
    let shown = Grid::new(COLUMNS).fill_width().show(ui, |ui, _| {
        Text::new(tl!("Attributes")).role(TypeRole::BodyStrong).show(ui);
        for title in titles {
            Row::new().fill_width().align(RowAlign::Center).show(ui, |ui, _| {
                Text::new(title).role(TypeRole::BodyStrong).show(ui);
            });
        }
        for &(path, label, depth) in TREE {
            let label = tl!(label);
            Row::new().indent(depth).fill_width().show(ui, |ui, _| {
                Text::new(label).role(if depth == 0 { TypeRole::BodyStrong } else { TypeRole::Body }).show(ui);
            });
            for i in 0..keys.len() {
                Row::new().fill_width().align(RowAlign::Center).show(ui, |ui, _| {
                    if let Some(node) = values[i].pointer_mut(path) {
                        changed[i] |= option_checkbox(ui, node, (keys[i], path), titles[i], label);
                    }
                });
            }
        }
    });
    for ((key, value), changed) in keys.into_iter().zip(values).zip(changed) {
        if changed {
            fields.set(key, FieldValue::Json(value));
        }
    }
    shown.output
}

fn option_checkbox(ui: &mut egui::Ui, node: &mut Value, key: (&str, &str), title: &str, label: &str) -> bool {
    let shown = state(node).map_or(Mixed::Mixed, Mixed::Same);
    let output = Checkbox::new(Bind::given(shown)).id_salt(key).show(ui);
    let group = match key.1 {
        path if path.starts_with("/appearance/fill/") => tl!("Focal Fill"),
        path if path.starts_with("/appearance/stroke/") => tl!("Focal Stroke"),
        _ => "",
    };
    let name = if group.is_empty() { format!("{title} {label}") } else { format!("{title} {group} {label}") };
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
    fn the_dialog_paints_complete_aligned_rows_and_keeps_each_column_independent() {
        use egui_kittest::kittest::{NodeT, Queryable};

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

        let labels = |name: &str| -> Vec<egui::Rect> {
            h.output()
                .shapes
                .iter()
                .filter_map(|clipped| {
                    let egui::Shape::Text(text) = &clipped.shape else { return None };
                    if text.galley.text() != name {
                        return None;
                    }
                    let bounds = text.galley.rect.translate(text.pos.to_vec2());
                    assert!(clipped.clip_rect.expand(1.0).contains_rect(bounds), "{name} is clipped");
                    Some(bounds)
                })
                .collect()
        };
        let dash = labels("Dash Pattern");
        assert_eq!(dash.len(), 1, "the two settings share one complete label");
        assert_eq!(labels("Miter Limit").len(), 1);
        assert_eq!(labels("Transparency").len(), 3);
        assert!(dash[0].left() > labels("Focal Stroke")[0].left(), "subordinate attributes are indented");

        h.get_by_label("Eyedropper Applies: Focal Stroke").click();
        h.run_steps(2);
        h.get_by_label("Eyedropper Picks Up: Focal Stroke Dash Pattern").click();
        h.run_steps(2);
        h.get_by_label("OK").click();
        h.run_steps(3);
        let saved = h.state().session.prefs.eyedropper;
        assert!(!saved.apply.appearance.stroke.dash && !saved.apply.appearance.stroke.color);
        assert!(!saved.pick_up.appearance.stroke.dash && saved.pick_up.appearance.stroke.color);

        open(h.state_mut());
        h.run_steps(2);
        h.get_by_label("Eyedropper Applies: Focal Stroke").click();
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
        try_confirm(&mut app, KIND).unwrap();
        let o = app.session.prefs.eyedropper;
        assert_eq!(
            (o.sample_size, o.apply.appearance.stroke.dash, o.apply.appearance.fill.color, o.pick_up.appearance.stroke.dash),
            (5, false, true, true)
        );
    }
}
