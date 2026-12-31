//! Symbolism Tools Options (double-click a Symbolism tool): the brush the eight tools share, which
//! lasts across tool switches and is saved with the preferences. OK sets it with
//! `tool.setOption {tool, values}`, and gives a new Symbol Set Density to the selected symbol sets
//! with `symbol.setDensity`. Reset puts the defaults back in the fields.
//!
//! Fields: `tool` (the tool whose options show; the Tool row changes it); `diameter` (points),
//! `intensity` and `density` (Symbol Set Density), 1–10; `usePressure`; `method` (`userDefined`,
//! `average` or `random`); `showBrush`; `sprayScrunch`, `spraySize`, `spraySpin`, `sprayScreen`,
//! `sprayStain` and `sprayStyle` (Symbol Sprayer, each `average` or `userDefined`); `proportional`
//! and `affectsDensity` (Symbol Sizer).

use std::sync::{Arc, Weak};

use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use craft::ui::runtime::env::{Label, LengthUnits};
use craft::ui::value_drag::SliderScale;
use serde_json::{Value, json};
use vectorcraft_doc::{Node, NodeId};
use vectorcraft_tools::settings::SYMBOLISM;

use super::{form, host, tool_options};
use crate::VectorcraftApp;

/// The dialog kind of the Symbolism Tools Options.
pub const KIND: &str = "symbolismOptions";

/// The numbers the dialog edits.
const NUMBERS: [&str; 3] = ["diameter", "intensity", "density"];

/// The checkboxes the dialog edits.
const SWITCHES: [&str; 4] = ["usePressure", "showBrush", "proportional", "affectsDensity"];

/// The Symbol Sprayer options.
const SPRAY: [&str; 6] = ["sprayScrunch", "spraySize", "spraySpin", "sprayScreen", "sprayStain", "sprayStyle"];

/// The tools other than the ones in `without`.
fn tools_but(without: &[&str]) -> Vec<&'static str> {
    SYMBOLISM.iter().copied().filter(|t| !without.contains(t)).collect()
}

/// The rows of the dialog. The Symbol Sprayer uses neither Intensity nor pen pressure, and it and
/// the Symbol Shifter have no Method.
pub fn params(lengths: LengthUnits) -> Vec<Param> {
    let tools = SYMBOLISM.iter().filter_map(|id| Some((id.to_string(), Label::from(tl!(vectorcraft_tools::tool_info(id)?.label))))).collect();
    let modes = || vec![("average".to_string(), Label::from(tl!("Average"))), ("userDefined".to_string(), Label::from(tl!("User Defined")))];
    let methods = vec![
        ("userDefined".to_string(), Label::from(tl!("User Defined"))),
        ("average".to_string(), Label::from(tl!("Average"))),
        ("random".to_string(), Label::from(tl!("Random"))),
    ];
    let not_sprayer = tools_but(&["symbolSprayer"]);
    let range = |key: &str, label: &'static str| Param::new(key, label, ParamKind::range(1.0, 10.0, 5.0, SliderScale::Linear));
    let mut rows = vec![
        Param::new("tool", tl!("Tool:"), ParamKind::choice(tools, None)),
        Param::number("diameter", tl!("Diameter:"), 80.0, 1.0, 0).length(lengths),
        range("intensity", tl!("Intensity:")).enabled_when_in("tool", not_sprayer.clone()),
        Param::new("usePressure", tl!("Use Pressure Pen"), ParamKind::bool(false)).enabled_when_in("tool", not_sprayer),
        range("density", tl!("Symbol Set Density:")),
        Param::new("method", tl!("Method:"), ParamKind::choice(methods, Some("userDefined".into())))
            .enabled_when_in("tool", tools_but(&["symbolSprayer", "symbolShifter"])),
        Param::section(tl!("Symbol Sprayer Options")).visible_when("tool", "symbolSprayer"),
    ];
    let labels = [tl!("Scrunch:"), tl!("Size:"), tl!("Spin:"), tl!("Screen:"), tl!("Stain:"), tl!("Style:")];
    rows.extend(
        SPRAY
            .iter()
            .zip(labels)
            .map(|(key, label)| Param::new(*key, label, ParamKind::choice(modes(), Some("average".into()))).visible_when("tool", "symbolSprayer")),
    );
    rows.extend([
        Param::section(tl!("Symbol Sizer Options")).visible_when("tool", "symbolSizer"),
        Param::new("proportional", tl!("Proportional Resizing"), ParamKind::bool(true)).visible_when("tool", "symbolSizer"),
        Param::new("affectsDensity", tl!("Resizing Affects Density"), ParamKind::bool(false)).visible_when("tool", "symbolSizer"),
        Param::new("showBrush", tl!("Show Brush Size and Intensity"), ParamKind::bool(true)),
    ]);
    rows
}

/// The `options` of Symbolism tool `tool` that the dialog edits, with the tool.
fn values_of(tool: &str, options: &Value) -> serde_json::Map<String, Value> {
    let keys = NUMBERS.iter().chain(&SWITCHES).chain(&SPRAY).chain(&["method"]);
    let mut values: serde_json::Map<String, Value> = keys.filter_map(|key| Some((key.to_string(), options.get(*key)?.clone()))).collect();
    values.insert("tool".into(), json!(tool));
    values
}

/// Open the options of Symbolism tool `tool` (one of `vectorcraft_tools::settings::SYMBOLISM`)
/// with their current values.
pub fn open(app: &mut VectorcraftApp, tool: &str) -> Value {
    let params = params(crate::lengths::general_lengths(app));
    let values = values_of(tool, &app.session().tool_options_of(tool));
    let density_was = values.get("density").and_then(Value::as_f64).map(|d| d.clamp(1.0, 10.0));
    let density = DensityTarget { value: density_was, document: app.session().active().map(|doc| (doc.uid, doc.reverts)), sets: selected_sets(app) };
    let fields = form::fields_of(&params, &values);
    let shown = params.clone();
    let ok = move |app: &mut VectorcraftApp, result: &ParamResult| {
        let mut values = form::json_of(&params, &result.fields);
        // A tool or a value `tool.setOption` refuses changes no density either: the values go through
        // both of its checks, the kinds and then each option's range, before the density changes.
        let tool = result.fields.text("tool").unwrap_or_default().to_string();
        values.remove("tool");
        if !SYMBOLISM.contains(&tool.as_str()) {
            return Err(format!("unknown tool `{tool}`"));
        }
        vectorcraft_tools::symbolism::check_options(&tool, &values)?;
        vectorcraft_tools::option_check::check_values(&vectorcraft_tools::symbolism::SymbolismTool::new(&tool), &values)?;
        if let Some(density) = app.ui_ctx().as_ref().and_then(|ctx| ctx.data(|d| d.get_temp::<DensityTarget>(density_id()))) {
            density.apply(app, &result.fields)?;
        }
        tool_options::set_options(app, &tool, values)
    };
    let opened = app.ui_ctx().and_then(|ctx| {
        let opened_on = tool.to_owned();
        let dialog = HostedParamDialog::new(&ctx, KIND, fields, move |f| {
            // Reset keeps the tool that the Tool row shows and gives the options that tool's defaults.
            let tool = f.text("tool").unwrap_or(&opened_on);
            let back = form::fields_of(&shown, &values_of(tool, &tool_options::default_options(tool)));
            ParamDialog::new(KIND, tl!("Symbolism Tools Options"), shown.clone()).values(Bind::bound(f)).reset_to(back).reset_button(true)
        });
        let id = host::open_held(app, dialog, ok)?;
        ctx.data_mut(|d| d.insert_temp(density_id(), density));
        Some(id)
    });
    if opened.is_none() {
        app.status(tl!("No window to show the dialog in.").to_string());
    }
    json!({ "dialog": KIND })
}

#[derive(Clone)]
struct DensityTarget {
    value: Option<f64>,
    document: Option<(u64, u64)>,
    sets: Vec<(NodeId, Weak<Node>)>,
}

fn density_id() -> egui::Id {
    egui::Id::unique((KIND, "density-target"))
}

impl DensityTarget {
    fn apply(&self, app: &mut VectorcraftApp, fields: &DialogFields) -> Result<(), String> {
        let Some(from) = self.value else { return Ok(()) };
        let to = fields.number("density").unwrap_or(from).clamp(1.0, 10.0);
        if from == to || self.sets.is_empty() {
            return Ok(());
        }
        let Some(doc) = app.session().active().filter(|doc| self.document.is_some_and(|(uid, _)| uid == doc.uid)) else {
            return Err(tl!("Return to the original drawing to change its symbol set density").into());
        };
        if self.document.is_none_or(|(_, reverts)| reverts != doc.reverts) {
            return Err(tl!("Reopen Symbolism Tools Options after reverting the drawing").into());
        }
        let sets: Vec<_> = {
            let editable = doc.doc.editable();
            self.sets
                .iter()
                .filter_map(|(id, original)| {
                    let same = doc.doc.node_arc(*id).is_some_and(|node| Arc::as_ptr(node) == original.as_ptr());
                    (same && editable(*id)).then_some(id.0)
                })
                .collect()
        };
        if !sets.is_empty() {
            app.run("symbol.setDensity", json!({ "from": from, "to": to, "ids": sets }))?;
        }
        Ok(())
    }
}

/// The selected editable sets as they exist now. Undo may reuse their IDs for newly created art.
pub fn selected_sets(app: &VectorcraftApp) -> Vec<(NodeId, Weak<Node>)> {
    let Some(st) = app.session().active() else { return vec![] };
    let editable = st.doc.editable();
    st.selection
        .objects
        .iter()
        .filter(|id| editable(**id))
        .filter_map(|id| {
            let node = st.doc.node_arc(*id)?;
            vectorcraft_engine::cmd::is_symbol_set(node).then(|| (*id, Arc::downgrade(node)))
        })
        .collect()
}
