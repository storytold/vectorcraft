//! The Control bar's options of the tools whose settings are otherwise in a dialog, a panel or the preferences: the two or
//! three that change most often, then a button that opens all of them ([`super::open_settings`]). A narrow bar leaves
//! them out with the other tools' menus, before the controls of the selected objects.

use std::ops::RangeInclusive;

use craft::behavior::Mixed;
use craft::ui::buttons::Button;
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, Entry, Props as _, Show as _, ShowContainer as _, SideLabel};
use craft::ui::display::Divider;
use craft::ui::form::Field;
use craft::ui::layout_components::Row;
use craft::ui::pickers::Select;
use craft::ui::runtime::commands::CommandRef;
use craft::ui::runtime::env::{Env, LengthUnits, UnitKind};
use craft::ui::text::NumberField;
use egui::Ui;
use serde_json::{Map, Value, json};
use vectorcraft_tools::addons::{anchor_eraser, extend_path};
use vectorcraft_tools::builder::SHAPE_BUILDER_MAX_GAP;
use vectorcraft_tools::distort::liquify::LiquifyKind;
use vectorcraft_tools::settings::SYMBOLISM;

use crate::VectorcraftApp;
use crate::addons::pathtools::EXTEND_MODES;
use crate::canvas::rulers::general_lengths;
use crate::chrome::rank;
use crate::dialogs::{blend_options, freehand, tool_options};
use crate::panels::properties::{EditTarget, ToolDraft, range_message, show_number, track_number_draft};

/// How the bar shows a setting.
#[derive(Clone, Debug)]
enum Kind {
    /// A length kept in points and shown in the General unit.
    Length(RangeInclusive<f64>),
    /// A number, with a unit when it has one.
    Number(Option<UnitKind>, RangeInclusive<f64>),
    /// A whole number.
    Whole(RangeInclusive<f64>),
    /// A fraction shown as a whole percentage.
    Fraction(RangeInclusive<f64>),
    /// The Fidelity of a freehand tool.
    Fidelity,
    /// A switch.
    Switch,
    /// One of several (value, label) choices.
    Choice(&'static [(&'static str, &'static str)]),
}

/// One setting of a tool: its key where it is kept ([`stored`]), its English label and how it shows.
#[derive(Clone, Debug)]
struct Setting {
    key: &'static str,
    label: &'static str,
    kind: Kind,
    /// The switch that has to be on for the setting to count; it is dimmed without it.
    needs: Option<&'static str>,
    /// The switch that dims the setting while it is on.
    unless: Option<&'static str>,
}

impl Setting {
    fn new(key: &'static str, label: &'static str, kind: Kind) -> Self {
        Setting { key, label, kind, needs: None, unless: None }
    }

    fn switch(key: &'static str, label: &'static str) -> Self {
        Self::new(key, label, Kind::Switch)
    }

    fn needs(self, key: &'static str) -> Self {
        Setting { needs: Some(key), ..self }
    }

    fn unless(self, key: &'static str) -> Self {
        Setting { unless: Some(key), ..self }
    }

    fn enabled(&self, values: &Value) -> bool {
        let on = |key: &str| values[key].as_bool().unwrap_or(false);
        self.needs.is_none_or(on) && !self.unless.is_some_and(on)
    }

    /// The label without its colon: the form adds it.
    fn caption(&self) -> String {
        tl!(self.label).trim_end_matches([':', '：', ' ', '\u{a0}']).to_owned()
    }
}

/// The settings `tool` shows in the bar over its current `values`, in the bar's order.
fn settings(app: &VectorcraftApp, tool: &str, values: &Value) -> Vec<Setting> {
    use Kind::{Choice, Fidelity, Fraction, Length, Number, Whole};
    const SAMPLE_SIZES: &[(&str, &str)] = &[("1", "Point Sample"), ("3", "3 x 3 Average"), ("5", "5 x 5 Average")];
    let points = |least: f64, most: f64| Number(Some(UnitKind::Points), least..=most);
    if LiquifyKind::parse(tool).is_some() {
        return vec![
            Setting::new("width", "Width", Length(0.5..=10_000.0)),
            Setting::new("height", "Height", Length(0.5..=10_000.0)),
            Setting::new("intensity", "Intensity", Fraction(0.0..=100.0)).unless("usePressure"),
        ];
    }
    if SYMBOLISM.contains(&tool) {
        let mut shown = vec![Setting::new("diameter", "Diameter", Length(2.0..=2000.0))];
        // The Symbol Sprayer has no intensity.
        if tool != "symbolSprayer" {
            shown.push(Setting::new("intensity", "Intensity", Number(None, 1.0..=10.0)));
        }
        return shown;
    }
    match tool {
        "pencil" | "paintbrush" => {
            let fill = if tool == "paintbrush" { "Fill new brush strokes" } else { "Fill new strokes" };
            vec![Setting::new("fidelity", "Fidelity", Fidelity), Setting::switch("fill", fill), Setting::switch("keepSelected", "Keep selected")]
        }
        "smooth" => vec![
            Setting::new("fidelity", "Fidelity", Fidelity),
            Setting::new("smoothness", "Smoothness:", Number(Some(UnitKind::Percent), 0.0..=100.0)),
        ],
        "blobBrush" | "eraser" => {
            // An eraser of no roundness would erase nothing.
            let least = if tool == "eraser" { 1.0 } else { 0.0 };
            vec![
                Setting::new("size", "Size:", points(0.1, 1000.0)),
                Setting::new("angle", "Angle:", Number(Some(UnitKind::Degrees), -180.0..=180.0)),
                Setting::new("roundness", "Roundness:", Number(Some(UnitKind::Percent), least..=100.0)),
            ]
        }
        anchor_eraser::ID => {
            let ((least, most), (low, high)) = (anchor_eraser::SIZE_RANGE, anchor_eraser::TOLERANCE_RANGE);
            vec![
                Setting::new("size", "Size", Number(Some(UnitKind::Pixels), least..=most)),
                Setting::new("tolerance", "Tolerance", Number(None, low..=high)),
            ]
        }
        extend_path::ID => vec![Setting::new("mode", "Mode", Choice(&EXTEND_MODES))],
        "arc" => vec![Setting::new("slope", "Slope:", Number(None, -100.0..=100.0)), Setting::switch("join", "Join to Open Path Ends")],
        "lineSegment" => vec![Setting::switch("join", "Join to Open Path Ends")],
        "shapeBuilder" | "fillArea" => vec![
            Setting::switch("gapDetection", "Gap Detection"),
            Setting::new("gapLength", "Gap Length", points(0.0, SHAPE_BUILDER_MAX_GAP)).needs("gapDetection"),
        ],
        "livePaintBucket" => vec![Setting::switch("paintFills", "Paint Fills"), Setting::switch("paintStrokes", "Paint Strokes")],
        "livePaintSelection" => vec![Setting::switch("selectFills", "Select Fills"), Setting::switch("selectStrokes", "Select Strokes")],
        "eyedropper" => vec![Setting::new("sampleSize", "Raster Sample Size:", Choice(SAMPLE_SIZES))],
        "magicWand" => {
            let most = crate::panels::magic_wand::color_max(app);
            vec![Setting::switch("fillColor", "Fill Color"), Setting::new("fillTolerance", "Tolerance:", Number(None, 0.0..=most)).needs("fillColor")]
        }
        // The Scale tool's two preferences, which its dialog and the Transform panel also show.
        "scale" => vec![Setting::switch("scaleStrokes", "Scale Strokes & Effects"), Setting::switch("scaleCorners", "Scale Corners")],
        // The options of new blends. A selected blend has its own, which the settings button opens.
        "blend" if !values.is_null() => {
            let mut shown = vec![Setting::new("spacing", "Spacing:", Choice(&blend_options::SPACING))];
            match values["spacing"].as_str() {
                Some("steps") => shown.push(Setting::new("steps", "Steps:", Whole(1.0..=1000.0))),
                Some("distance") => shown.push(Setting::new("distance", "Distance:", Length(0.001..=f64::MAX))),
                _ => {}
            }
            shown
        }
        _ => Vec::new(),
    }
}

/// The current settings of `tool` by the keys of [`settings`].
fn stored(app: &mut VectorcraftApp, tool: &str) -> Value {
    match tool {
        "magicWand" => crate::panels::magic_wand::options(app),
        // The choice's values are text.
        "eyedropper" => json!({ "sampleSize": app.session.prefs.eyedropper.sample_size.to_string() }),
        "scale" => json!({ "scaleStrokes": app.session.prefs.scale_strokes, "scaleCorners": app.session.prefs.scale_corners }),
        // A selected blend has its own options, not those of new blends.
        "blend" if blend_selected(app) => Value::Null,
        "blend" => blend_options::defaults(app),
        _ => app.session.tool_options_of(tool),
    }
}

/// Whether a blend is selected, looked up once per (document uid, revision).
fn blend_selected(app: &mut VectorcraftApp) -> bool {
    let Some(key) = app.session.active().map(|st| (st.uid, st.revision)) else { return false };
    if let Some((kept, selected)) = app.canvas.blend_selected
        && kept == key
    {
        return selected;
    }
    let selected = app.session.has_selected_blend();
    app.canvas.blend_selected = Some((key, selected));
    selected
}

/// Sets `tool`'s setting `key` where [`stored`] reads it.
fn store(app: &mut VectorcraftApp, tool: &str, key: &str, value: Value) -> Result<(), String> {
    match tool {
        "magicWand" => app.run("magicWand.set", json!({ key: value })).map(|_| ()),
        "eyedropper" => {
            let size: u64 = value.as_str().and_then(|size| size.parse().ok()).ok_or_else(|| format!("`{key}` must be a sample size"))?;
            app.run("eyedropper.setOptions", json!({ key: size })).map(|_| ())
        }
        "scale" => app.run("prefs.set", json!({ "key": key, "value": value })).map(|_| ()),
        "blend" => blend_options::save_defaults(app, tool, Map::from_iter([(key.to_owned(), value)])),
        _ => tool_options::set_options(app, tool, Map::from_iter([(key.to_owned(), value)])),
    }
}

/// Reports a refused setting write in the status bar.
fn save(app: &mut VectorcraftApp, tool: &str, key: &str, value: Value) {
    if let Err(why) = store(app, tool, key, value) {
        app.status(why);
    }
}

/// Saves a draft on the canvas press if the bar still shows the same setting.
pub(crate) fn commit_bar_tool_draft(app: &mut VectorcraftApp) {
    let Some(draft) = app.ui.properties_panel.bar_tool_draft.take() else { return };
    let Some(value) = draft.value else { return };
    if !app.ui.control_bar || !crate::chrome::group_on(app, "toolOptions") {
        return;
    }
    let tool = app.session.tool_id();
    let values = stored(app, tool);
    if draft.matches_bar(&EditTarget::of(app), &values)
        && settings(app, tool, &values).iter().any(|setting| setting.key == draft.key && setting.enabled(&values))
    {
        save(app, tool, draft.key, json!(value));
    }
}

/// The number field of `setting`, which shows `shown` in the unit the option has in the dialog.
fn number_field(setting: &Setting, tool: &str, shown: Option<f64>, lengths: LengthUnits) -> Option<NumberField<'static>> {
    let caption = setting.caption();
    let given = Bind::given(shown);
    Some(match &setting.kind {
        Kind::Length(range) => NumberField::length(caption, given, lengths).range(range.clone()),
        Kind::Number(unit, range) => {
            let field = NumberField::new(caption, given).range(range.clone());
            match unit {
                Some(unit) => field.unit_kind(*unit),
                None => field,
            }
        }
        Kind::Whole(range) => NumberField::new(caption, given).range(range.clone()).whole_steps().whole_only(true),
        Kind::Fraction(range) => NumberField::new(caption, given).unit_kind(UnitKind::Percent).range(range.clone()).whole_steps().commit_decimals(0),
        Kind::Fidelity => freehand::fidelity_number(shown, tool),
        Kind::Switch | Kind::Choice(_) => return None,
    })
}

/// The factor between the stored option and the number its field shows.
fn shown_per_stored(kind: &Kind) -> f64 {
    if matches!(kind, Kind::Fraction(_)) { 100.0 } else { 1.0 }
}

struct NumberEdits {
    target: EditTarget,
    draft: Option<ToolDraft>,
    range_status: Option<String>,
}

/// Draws `setting` over its current `values` and returns the value it was given, if any.
fn setting_field(ui: &mut Ui, tool: &str, setting: &Setting, values: &Value, edits: &mut NumberEdits, lengths: LengthUnits) -> Option<Value> {
    let enabled = setting.enabled(values);
    let caption = setting.caption();
    let now = &values[setting.key];
    match &setting.kind {
        Kind::Switch => {
            let on = now.as_bool().unwrap_or(false);
            Checkbox::new(Bind::given(on)).label(caption).id_salt(("cb-tool", setting.key)).enabled(enabled).show(ui).value().map(|on| json!(on))
        }
        Kind::Choice(choices) => {
            let entries: Vec<Entry<&'static str>> = choices.iter().map(|&(value, label)| Entry::new(value, tl!(label))).collect();
            let current = now.as_str().and_then(|now| choices.iter().map(|choice| choice.0).find(|value| *value == now));
            let picked = Field::new(caption.clone()).id_salt(("cb-tool", setting.key)).show(ui, |ui, _| {
                Select::new(caption.clone(), Bind::given(current.map_or(Mixed::Mixed, Mixed::Same)), &entries)
                    .enabled(enabled)
                    .show(ui)
                    .events
                    .committed()
                    .copied()
            });
            picked.inner.flatten().map(|value| json!(value))
        }
        Kind::Length(_) | Kind::Number(..) | Kind::Whole(_) | Kind::Fraction(_) | Kind::Fidelity => {
            let factor = shown_per_stored(&setting.kind);
            let number = now.as_f64();
            let shown = if factor == 1.0 { number } else { number.map(|number| (number * factor).round()) };
            let mut set = None;
            Field::new(caption).id_salt(("cb-tool", setting.key)).side(SideLabel::new().scrub(true)).show(ui, |ui, _| {
                let Some(field) = number_field(setting, tool, shown, lengths) else { return };
                // An unfinished value goes when the tool, the document or the setting itself changes under the field.
                let target = (edits.target.fields_id(), setting.key, enabled, number.map(f64::to_bits));
                let field = field.enabled(enabled).scrub_by_label().edit_target(target);
                let (out, text) = show_number(ui, field, &mut edits.range_status);
                if let Some(alert) = &out.live_out_of_range {
                    edits.range_status = Some(range_message(alert, &Env::of(ui)));
                }
                if enabled {
                    track_number_draft(&mut edits.draft, edits.target, setting.key, number, shown, (&out, text), |value| value / factor);
                }
                if let Some(value) = out.edit.events.committed().copied().flatten() {
                    set = Some(value / factor);
                }
            });
            set.filter(|set| number != Some(*set)).map(|set| json!(set))
        }
    }
}

/// The active tool's settings in the Control bar and the button that opens the rest, for the tools
/// [`super::control_bar_options`] has no options of their own for. A tool without settings shows nothing.
pub(super) fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    let tool = app.session.tool_id();
    let values = stored(app, tool);
    let shown = settings(app, tool, &values);
    let opens_settings = super::has_settings(tool);
    if shown.is_empty() && !opens_settings {
        return;
    }
    let lengths = general_lengths(app);
    let target = EditTarget::of(app);
    let draft = app.ui.properties_panel.bar_tool_draft.take().filter(|draft| draft.matches_bar(&target, &values));
    let mut edits = NumberEdits { target, draft, range_status: None };
    let status_sets = app.ui.status_sets;
    let row = || Row::new().fit_rank(rank::TOOL_MENU);
    row().show(ui, |ui, _| {
        Divider::vertical().show(ui);
    });
    for setting in &shown {
        let mut set = None;
        row().show(ui, |ui, _| {
            if let Some(value) = setting_field(ui, tool, setting, &values, &mut edits, lengths) {
                set = Some(value);
            }
        });
        if let Some(value) = set {
            save(app, tool, setting.key, value);
        }
    }
    app.ui.properties_panel.bar_tool_draft = edits.draft;
    if let Some(message) = edits.range_status
        && app.ui.status_sets == status_sets
    {
        app.status(message);
    }
    if opens_settings {
        row().show(ui, |ui, _| {
            Button::command(CommandRef::with_params("tool.settings", json!({ "tool": tool }))).label(tool_options::settings_entry(tool)).show(ui);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_canvas_press_saves_gap_length_only_while_its_field_is_available() {
        use craft::ui::contract::Role;
        use egui::{Key, Modifiers, pos2, vec2};

        use crate::tests::panel_harness::Panel;

        for (change, expected) in [
            (None, 17.0),
            (Some(("window.control.options", json!({"group": "toolOptions", "visible": false}))), 3.0),
            (Some(("tool.setOption", json!({"key": "gapDetection", "value": false}))), 3.0),
        ] {
            let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
            app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
            app.run("tool.select", json!({"tool": "shapeBuilder"})).unwrap();
            app.run("tool.setOption", json!({"values": {"gapDetection": true, "gapLength": 3}})).unwrap();
            app.ui.control_bar = true;
            let mut panel = Panel::new(app, |app, ui| {
                let canvas_press = ui.input(|input| input.pointer.primary_pressed() && input.pointer.interact_pos().is_some_and(|pos| pos.y > 150.0));
                if canvas_press {
                    // Run the canvas press handler before a bar pass can retire the field.
                    crate::panels::properties::commit_tool_draft_on_press(app, ui);
                } else {
                    show(app, ui);
                }
            });
            panel.room(vec2(2200.0, 300.0));
            panel.click_role("Gap Length", Role::SPIN_BUTTON);
            panel.key(Key::A, Modifiers::COMMAND);
            panel.type_text("17 pt");
            {
                let mut app = panel.app();
                if let Some((command, params)) = &change {
                    app.run(command, params.clone()).unwrap();
                }
                assert_eq!(app.session.tool_options()["gapLength"].as_f64(), Some(3.0));
                let draft = app.ui.properties_panel.bar_tool_draft.as_ref().unwrap();
                assert_eq!((draft.key, draft.value), ("gapLength", Some(17.0)));
            }
            panel.press_at_next_frame(pos2(80.0, 200.0));
            assert_eq!(panel.app().session.tool_options()["gapLength"].as_f64(), Some(expected), "{change:?}");
            panel.release();
        }
    }

    /// Every setting is one its tool keeps, so a field cannot show a blank for a misspelled key.
    #[test]
    fn every_setting_is_kept_by_its_tool() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        for (tool, count) in [
            ("warp", 3),
            ("symbolSprayer", 1),
            ("symbolShifter", 2),
            ("pencil", 3),
            ("paintbrush", 3),
            ("smooth", 2),
            ("blobBrush", 3),
            ("eraser", 3),
            (anchor_eraser::ID, 2),
            (extend_path::ID, 1),
            ("arc", 2),
            ("lineSegment", 1),
            ("shapeBuilder", 2),
            ("fillArea", 2),
            ("livePaintBucket", 2),
            ("livePaintSelection", 2),
            ("eyedropper", 1),
            ("magicWand", 2),
            ("scale", 2),
            ("blend", 1),
        ] {
            let values = stored(&mut app, tool);
            let shown = settings(&app, tool, &values);
            assert_eq!(shown.len(), count, "{tool}");
            for setting in shown {
                for key in [Some(setting.key), setting.needs, setting.unless].into_iter().flatten() {
                    assert!(!values[key].is_null(), "{tool} keeps no {key}: {values}");
                }
            }
        }
    }
}
