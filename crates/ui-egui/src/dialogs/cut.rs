//! File › Cut…: sets up a vinyl cutter or pen plotter job for the selected paths and shows its
//! toolpaths on the media as the fields change.
//!
//! Fields: `machine` (a `cut.machines` id), `language`, `tool`, `toolSpeed`, `toolForce`,
//! `bladeOffset` and `toolDepth` (each shown only where the machine's language sets it, the depth
//! only for a tool with a depth range; unset, the machine sets it), `passes`, `overcut` (mm), `origin` (`corner` | `center`), `positionX` and `positionY`
//! (mm from the media's top-left corner), `scale` (%), `rotation` (degrees), `mirrorHorizontal`,
//! `mirrorVertical`, `copies`, `columns` (unset: one row), `spacing` (mm), `mediaWidth` and
//! `mediaLength` (mm; unset: the machine's), and `path` (set by automation: the file OK writes
//! without asking). The `preview` row draws `cut.preview`'s toolpaths, which
//! [`pump`] runs again whenever the fields, the selection or the document change, and shows the
//! program text of the last Dry Run.
//!
//! OK (Export Cut File) asks where to save and runs `cut.export`; Dry Run (`ui.cutDryRun`) runs
//! `cut.dryRun`; Send stays disabled. OK and Dry Run remember the settings in the preferences, each
//! machine's tool settings under its id, and choosing a machine loads its tool settings.

use std::sync::{Arc, Weak};

use craft::theme::variant::Tone;
use craft::ui::contract::{Bind, Politeness, Scroll, Show as _, ShowContainer as _};
use craft::ui::dialog::dialog_id;
use craft::ui::display::{Picture, PictureSize, Text};
use craft::ui::layout_components::Stack;
use craft::ui::list::{ThumbAspect, ThumbSize};
use craft::ui::notices::{Notice, NoticeLayout};
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use craft::ui::primitives::{ContentPainterCx, StrokeWidth};
use craft::ui::runtime::env::Label;
use craft::ui::sections::{DialogRole, FooterButton};
use craft::ui::text::SelectableText;
use egui::{Color32, Rect, Stroke, pos2};
use serde_json::{Map, Value, json};
use vectorcraft_doc::Selection;
use vectorcraft_engine::cmd::fileio;

use super::dxf_options::{check_param, choice_param};
use super::form;
use super::host::open_held;
use crate::{VectorcraftApp, io};

/// The dialog kind of Cut.
pub const KIND: &str = "cut";

/// The footer action of Dry Run.
const DRY_RUN: &str = "dryRun";
/// The footer action of Send, which stays disabled.
const SEND: &str = "send";

/// The field the preview row reads: `cut.preview`'s reply for the fields as they stand.
const PREVIEW: &str = "__preview";
/// Why `cut.preview` refused the fields.
const ERROR: &str = "__error";
/// The last Dry Run's reply.
const TRANSCRIPT: &str = "__transcript";
/// The file OK writes without asking, when automation sets it.
const PATH: &str = "path";

/// The fields each machine keeps for itself in the preferences.
const TOOL_KEYS: [&str; 10] =
    ["language", "tool", "toolSpeed", "toolForce", "bladeOffset", "toolDepth", "passes", "overcut", "mediaWidth", "mediaLength"];

/// The program lines the dialog shows of a Dry Run.
const SHOWN_LINES: usize = 500;

/// The toolpaths whose start points the cut order lists.
const ORDER_SHOWN: usize = 12;

/// The machine used when none was used before: the first of `cut.machines`.
const FIRST_USE: &str = "generic-hpgl";

/// The time estimate's speed, mm per second: `cut.preview`'s default.
const ESTIMATE_SPEED: &str = "100";

/// The preview's media, white like paper.
const MEDIA_PAPER: Color32 = Color32::WHITE;
/// The media's edges, a mid gray on the paper.
const MEDIA_EDGE: Color32 = Color32::from_gray(160);
/// The head-up moves, a light gray under the cuts.
const TRAVEL_INK: Color32 = Color32::from_gray(190);
/// The first path cut, blue: the paths shade to [`LAST_CUT`] in cut order.
const FIRST_CUT: Color32 = Color32::from_rgb(20, 90, 200);
/// The last path cut, red.
const LAST_CUT: Color32 = Color32::from_rgb(210, 40, 40);

/// A machine as `cut.machines` lists it.
#[derive(Clone, Debug, Default)]
struct MachineRow {
    id: String,
    name: String,
    languages: Vec<String>,
    tools: Vec<String>,
    speed: Option<(f64, f64)>,
    force: Option<(f64, f64)>,
    media_width: Option<f64>,
    notes: String,
    verified: bool,
}

/// A language as `cut.machines` lists it.
#[derive(Clone, Debug, Default)]
struct LanguageRow {
    id: String,
    name: String,
    extension: String,
    speed: bool,
    force: bool,
    blade_offset: bool,
    depth: bool,
}

/// What `cut.machines` lists, read once when the dialog opens.
#[derive(Debug, Default)]
struct Catalog {
    machines: Vec<MachineRow>,
    languages: Vec<LanguageRow>,
    /// Tool ids and names.
    tools: Vec<(String, String)>,
    /// Tool ids and the blade depths each takes, for the tools whose depth the machine sets.
    depths: Vec<(String, (f64, f64))>,
}

impl Catalog {
    fn read(reply: &Value) -> Self {
        let text = |v: &Value, k: &str| v[k].as_str().unwrap_or_default().to_string();
        let ids = |v: &Value| v.as_array().map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
        let range = |v: &Value| Some((v.get(0)?.as_f64()?, v.get(1)?.as_f64()?));
        let rows = |k: &str| reply[k].as_array().cloned().unwrap_or_default();
        Self {
            machines: rows("machines")
                .iter()
                .map(|m| MachineRow {
                    id: text(m, "id"),
                    name: text(m, "name"),
                    languages: ids(&m["languages"]),
                    tools: ids(&m["tools"]),
                    speed: range(&m["speed"]),
                    force: range(&m["force"]),
                    media_width: m["mediaWidth"].as_f64(),
                    notes: text(m, "notes"),
                    verified: m["verified"].as_bool().unwrap_or(false),
                })
                .collect(),
            languages: rows("languages")
                .iter()
                .map(|l| LanguageRow {
                    id: text(l, "id"),
                    name: text(l, "name"),
                    extension: text(l, "extension"),
                    speed: l["setsSpeed"].as_bool().unwrap_or(false),
                    force: l["setsForce"].as_bool().unwrap_or(false),
                    blade_offset: l["setsBladeOffset"].as_bool().unwrap_or(false),
                    depth: l["setsDepth"].as_bool().unwrap_or(false),
                })
                .collect(),
            tools: rows("tools").iter().map(|t| (text(t, "id"), text(t, "name"))).collect(),
            depths: rows("tools").iter().filter_map(|t| Some((text(t, "id"), range(&t["depth"])?))).collect(),
        }
    }

    /// The blade depths the tool `fields` choose takes in `language`; `None` when the program sets
    /// no depth for it.
    fn depth(&self, machine: &MachineRow, language: &LanguageRow, fields: &DialogFields) -> Option<(f64, f64)> {
        let tool = chosen_tool(machine, fields)?;
        if !language.depth {
            return None;
        }
        self.depths.iter().find(|(id, _)| id == tool).map(|(_, r)| *r)
    }

    /// The machine `fields` choose, else the first.
    fn machine(&self, fields: &DialogFields) -> Option<&MachineRow> {
        let id = fields.text("machine");
        self.machines.iter().find(|m| Some(m.id.as_str()) == id).or_else(|| self.machines.first())
    }

    /// The language `fields` choose when `machine` reads it, else the machine's first.
    fn language(&self, machine: &MachineRow, fields: &DialogFields) -> Option<&LanguageRow> {
        let id = fields.text("language").filter(|id| machine.languages.iter().any(|l| l == id)).or(machine.languages.first().map(String::as_str));
        self.languages.iter().find(|l| Some(l.id.as_str()) == id)
    }

    /// Whether `fields` choose a pen.
    fn pen(&self, fields: &DialogFields) -> bool {
        fields.text("tool") == Some("pen")
    }
}

/// The tool `fields` choose when `machine` holds it, else the machine's first.
fn chosen_tool<'a>(machine: &'a MachineRow, fields: &'a DialogFields) -> Option<&'a str> {
    fields.text("tool").filter(|t| machine.tools.iter().any(|m| m == t)).or(machine.tools.first().map(String::as_str))
}

/// What a preview or a Dry Run is made from: the params, the document's identity and the selection.
struct Made {
    /// The params of `cut.preview` or `cut.dryRun`.
    params: Value,
    /// The active document; held weakly so that its allocation is not reused for another document while compared.
    document: Weak<vectorcraft_doc::Document>,
    /// The selection.
    selection: Selection,
}

impl PartialEq for Made {
    fn eq(&self, other: &Self) -> bool {
        self.params == other.params && Weak::ptr_eq(&self.document, &other.document) && self.selection == other.selection
    }
}

/// What `params` are made from in the active document now.
fn preview_key(app: &VectorcraftApp, params: &Value) -> Option<Made> {
    let st = app.session.active()?;
    Some(Made { params: params.clone(), document: Arc::downgrade(&st.doc), selection: st.selection.clone() })
}

/// The open Cut dialog: what its preview and Dry Run were last made from, and the machine its fields were set up
/// for.
pub(crate) struct Open {
    catalog: Arc<Catalog>,
    /// What the shown preview was made from.
    shown: Option<Made>,
    /// What the shown Dry Run was made from.
    transcript: Option<Made>,
    /// The machine whose tool settings the fields hold.
    machine: Option<String>,
}

/// Whether Cut is open.
pub(crate) fn is_open(app: &VectorcraftApp) -> bool {
    app.cut_dialog.is_some() && app.dialogs().is_some_and(|d| d.with(|h| h.get_by_id::<HostedParamDialog>(dialog_id(KIND)).is_some()))
}

/// A row of choices over `(id, label)` pairs whose labels are translated.
fn choices(key: &str, label: &'static str, rows: impl IntoIterator<Item = (String, String)>) -> Param {
    let options = rows.into_iter().map(|(id, name)| (id, Label::from(tl!(name.as_str()).to_string()))).collect();
    Param::new(key, label, ParamKind::choice(options, None))
}

/// A number row from `min` to `max`.
fn number(key: &str, label: &'static str, default: f64, (min, max): (f64, f64), decimals: u32) -> Param {
    Param::number(key, label, default, 1.0, decimals).bounds(Some(min), Some(max))
}

/// A whole-number row that a check box switches on: unset, the key is left out.
fn optional(key: &str, label: &'static str, (min, max): (f64, f64), initial: f64, decimals: u32) -> Param {
    Param::new(key, label, ParamKind::optional_number(min, max, None, initial, decimals))
}

/// The rows, for the machine and language `fields` choose.
fn rows(catalog: &Arc<Catalog>, fields: &DialogFields) -> Vec<Param> {
    let machine = catalog.machine(fields).cloned().unwrap_or_default();
    let language = catalog.language(&machine, fields).cloned().unwrap_or_default();
    let names = |ids: &[String], all: &[(String, String)]| -> Vec<(String, String)> {
        ids.iter().map(|id| (id.clone(), all.iter().find(|(a, _)| a == id).map_or_else(|| id.clone(), |(_, n)| n.clone()))).collect()
    };
    let languages: Vec<(String, String)> = catalog.languages.iter().map(|l| (l.id.clone(), l.name.clone())).collect();
    let speed = machine.speed.filter(|_| language.speed);
    let force = machine.force.filter(|_| language.force);
    let depth = catalog.depth(&machine, &language, fields);
    let pen = catalog.pen(fields);
    let shown_preview = Arc::clone(catalog);
    vec![
        Param::new(
            "machine",
            tl!("Machine:"),
            ParamKind::choice(catalog.machines.iter().map(|m| (m.id.clone(), Label::from(m.name.clone()))).collect(), Some(FIRST_USE.to_string())),
        ),
        choices("language", tl!("Language:"), names(&machine.languages, &languages)),
        choices("tool", tl!("Tool:"), names(&machine.tools, &catalog.tools)),
        optional("toolSpeed", tl!("Speed:"), speed.unwrap_or((1.0, 255.0)), speed.map_or(1.0, |r| r.0), 0).shown(speed.is_some()),
        optional("toolForce", tl!("Force:"), force.unwrap_or((1.0, 255.0)), force.map_or(1.0, |r| r.0), 0).shown(force.is_some()),
        optional("bladeOffset", tl!("Blade Offset (mm):"), (0.0, 2.0), 0.9, 2).shown(language.blade_offset && !pen),
        optional("toolDepth", tl!("Blade Depth:"), depth.unwrap_or((1.0, 10.0)), depth.map_or(1.0, |r| r.0), 0).shown(depth.is_some()),
        Param::new("passes", tl!("Passes:"), ParamKind::int(Some(1), Some(10), 1)),
        number("overcut", tl!("Overcut (mm):"), 0.0, (0.0, 2.0), 2),
        Param::section(tl!("Layout")),
        choice_param("origin", tl!("Place By:"), [("corner", "Top-Left Corner"), ("center", "Center")]),
        number("positionX", tl!("X (mm):"), 0.0, (-100_000.0, 100_000.0), 2),
        number("positionY", tl!("Y (mm):"), 0.0, (-100_000.0, 100_000.0), 2).tooltip(if language.id == "hpgl" {
            tl!("Y places the cut down from the media's top edge. HP-GL writes Y up from the media's bottom edge when Media Length is set, else from the cut's bottom edge, so without Media Length Y does not move the cut in the file.")
        } else {
            tl!("Distance from the media's top edge.")
        }),
        number("scale", tl!("Scale (%):"), 100.0, (1.0, 10_000.0), 1),
        Param::new("rotation", tl!("Rotation:"), ParamKind::angle_in(-360.0, 360.0, 0.0, 1)),
        check_param("mirrorHorizontal", tl!("Mirror Horizontally")),
        check_param("mirrorVertical", tl!("Mirror Vertically")),
        Param::new("copies", tl!("Copies:"), ParamKind::int(Some(1), Some(1000), 1)),
        optional("columns", tl!("Copies per Row:"), (1.0, 1000.0), 2.0, 0),
        number("spacing", tl!("Spacing (mm):"), 5.0, (0.0, 10_000.0), 2),
        Param::section(tl!("Media")),
        optional("mediaWidth", tl!("Media Width (mm):"), (1.0, 100_000.0), machine.media_width.unwrap_or(300.0), 1),
        optional("mediaLength", tl!("Media Length (mm):"), (1.0, 100_000.0), 1000.0, 1),
        Param::custom("preview", tl!("Preview:"), move |ui, fields, _| preview_ui(ui, fields, &shown_preview))
            .companions([PREVIEW, ERROR, TRANSCRIPT, PATH])
            .full_width(),
    ]
}

/// The params of `cut.preview`, `cut.dryRun` and `cut.export` for `fields`: a tool setting the
/// machine's language does not set is left out.
fn params(catalog: &Catalog, fields: &DialogFields) -> Value {
    let machine = catalog.machine(fields).cloned().unwrap_or_default();
    let language = catalog.language(&machine, fields).cloned().unwrap_or_default();
    let tool = chosen_tool(&machine, fields);
    let depth = catalog.depth(&machine, &language, fields);
    let mut p = Map::new();
    p.insert("machine".into(), json!(machine.id));
    // A machine with no language: `cut.preview` refuses the job and says why.
    if !language.id.is_empty() {
        p.insert("language".into(), json!(language.id));
    }
    if let Some(tool) = tool {
        p.insert("tool".into(), json!(tool));
    }
    let whole = |k: &str| fields.number(k).map(|n| json!(n.round() as i64));
    let shown = [
        ("toolSpeed", language.speed && machine.speed.is_some()),
        ("toolForce", language.force && machine.force.is_some()),
        ("toolDepth", depth.is_some()),
        ("columns", true),
    ];
    for (key, on) in shown {
        if let Some(v) = whole(key).filter(|_| on) {
            p.insert(key.into(), v);
        }
    }
    if language.blade_offset
        && tool != Some("pen")
        && let Some(v) = fields.number("bladeOffset")
    {
        p.insert("bladeOffset".into(), json!(v));
    }
    p.insert("passes".into(), json!(fields.int("passes").unwrap_or(1)));
    p.insert("copies".into(), json!(fields.int("copies").unwrap_or(1)));
    for (key, default) in [("overcut", 0.0), ("spacing", 5.0), ("rotation", 0.0)] {
        p.insert(key.into(), json!(fields.number(key).unwrap_or(default)));
    }
    p.insert("origin".into(), json!(fields.text("origin").unwrap_or("corner")));
    p.insert("position".into(), json!([fields.number("positionX").unwrap_or(0.0), fields.number("positionY").unwrap_or(0.0)]));
    p.insert("scale".into(), json!(fields.number("scale").unwrap_or(100.0) / 100.0));
    for key in ["mirrorHorizontal", "mirrorVertical"] {
        p.insert(key.into(), json!(fields.bool(key).unwrap_or(false)));
    }
    for key in ["mediaWidth", "mediaLength"] {
        if let Some(v) = fields.number(key) {
            p.insert(key.into(), json!(v));
        }
    }
    Value::Object(p)
}

/// The fields Cut opens with: the last settings, over the tool settings of their machine.
fn opening(app: &VectorcraftApp, catalog: &Arc<Catalog>) -> DialogFields {
    let saved = app.ui.cut.as_object().cloned().unwrap_or_default();
    let machine =
        saved.get("machine").and_then(Value::as_str).filter(|id| catalog.machines.iter().any(|m| m.id == *id)).unwrap_or(FIRST_USE).to_string();
    let machine = machine.as_str();
    let mut json: Map<String, Value> = saved.into_iter().filter(|(k, _)| k != "presets" && !TOOL_KEYS.contains(&k.as_str())).collect();
    json.insert("machine".into(), json!(machine));
    json.extend(preset(app, catalog, machine));
    let probe = DialogFields::from_pairs([("machine", machine)]);
    form::fields_of(&rows(catalog, &probe), &json)
}

/// The tool settings remembered for `machine`, with its first language and tool where none are.
fn preset(app: &VectorcraftApp, catalog: &Catalog, machine: &str) -> Map<String, Value> {
    let mut out = app.ui.cut["presets"][machine].as_object().cloned().unwrap_or_default();
    out.retain(|k, _| TOOL_KEYS.contains(&k.as_str()));
    if let Some(m) = catalog.machines.iter().find(|m| m.id == machine) {
        for (key, first) in [("language", m.languages.first()), ("tool", m.tools.first())] {
            if let Some(first) = first {
                out.entry(key).or_insert_with(|| json!(first));
            }
        }
    }
    out.entry("passes").or_insert(json!(1));
    out.entry("overcut").or_insert(json!(0.0));
    out
}

/// Open Cut for the selected paths.
pub fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    if app.session.active().is_none() {
        return Err("no document".into());
    }
    let reply = app.session.execute("cut.machines", &json!({})).map_err(|e| e.to_string())?;
    let catalog = Arc::new(Catalog::read(&reply));
    let fields = opening(app, &catalog);
    // The machine whose tool settings the fields opened with: choosing another before the first
    // frame still loads that machine's settings.
    let machine = catalog.machine(&fields).map(|m| m.id.clone());
    let ctx = app.ui_ctx.clone().ok_or("no window")?;
    let rows_catalog = Arc::clone(&catalog);
    let dialog = HostedParamDialog::new(&ctx, KIND, fields, move |fields| {
        let send = FooterButton::new(tl!("Send"), DialogRole::Other)
            .enabled(false)
            .disabled_reason(tl!("Sending to a cutter is not available yet: export the cut file instead."))
            .stays_open(true);
        ParamDialog::new(KIND, tl!("Cut"), rows(&rows_catalog, fields))
            .values(Bind::bound(fields))
            .ok_label(tl!("Export Cut File").into())
            .extra_buttons(vec![(DRY_RUN.into(), FooterButton::new(tl!("Dry Run"), DialogRole::Other).stays_open(true)), (SEND.into(), send)])
    });
    let ok_catalog = Arc::clone(&catalog);
    if open_held(app, dialog, move |app, result: &ParamResult| confirm(app, &ok_catalog, &result.fields)).is_none() {
        return Err("no window".into());
    }
    app.cut_dialog = Some(Open { catalog, shown: None, transcript: None, machine });
    Ok(Value::Null)
}

/// Remembers the settings of `fields`: the machine and layout, and the tool settings under the machine.
fn remember(app: &mut VectorcraftApp, catalog: &Arc<Catalog>, fields: &DialogFields) {
    let mut json = form::json_of(&rows(catalog, fields), fields);
    json.remove(PATH);
    let Some(machine) = json.get("machine").and_then(Value::as_str).map(str::to_string) else { return };
    let mut saved = app.ui.cut.as_object().cloned().unwrap_or_default();
    let mut presets = saved.remove("presets").and_then(|p| p.as_object().cloned()).unwrap_or_default();
    let (tools, layout): (Map<String, Value>, Map<String, Value>) = json.into_iter().partition(|(k, _)| TOOL_KEYS.contains(&k.as_str()));
    presets.insert(machine, Value::Object(tools));
    let mut out = layout;
    out.insert("presets".into(), Value::Object(presets));
    app.ui.cut = Value::Object(out);
}

/// OK: encodes the program with `cut.export`, remembers the settings and writes the program to a
/// file asked for in a save panel (the web downloads it). A refused setting keeps the dialog open.
fn confirm(app: &mut VectorcraftApp, catalog: &Arc<Catalog>, fields: &DialogFields) -> Result<(), String> {
    let mut p = params(catalog, fields);
    if let Some(path) = fields.text(PATH).filter(|p| !p.is_empty()) {
        // `io::run_to_file` writes the bytes itself, so `cut.export` never sees the path: the file the
        // document was read from, when reading it left things out, is refused here as `cut.export` refuses it.
        if let Some(losses) = app.session.active().and_then(|st| fileio::overwrite_losses(st, path, &p)) {
            let what = fileio::losses_summary(losses);
            return Err(format!(
                "{path} is the file this document was read from, and reading it left things out ({what}): writing over it would lose them for good. Write another file instead"
            ));
        }
        p["path"] = json!(path);
    }
    let machine = catalog.machine(fields).cloned().unwrap_or_default();
    let ext = catalog.language(&machine, fields).map_or_else(|| "plt".to_string(), |l| l.extension.clone());
    io::run_to_file(app, "cut.export", &ext, p, |app, path, mut reply| {
        // The encoding can add warnings the preview did not show: the status line reports them.
        let warnings: Vec<&str> = reply["warnings"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        if !warnings.is_empty() {
            app.status(warnings.join("; "));
        }
        reply["path"] = json!(path);
        Ok(reply)
    })?;
    remember(app, catalog, fields);
    Ok(())
}

/// The open dialog's fields.
fn fields_of(app: &VectorcraftApp) -> Option<DialogFields> {
    app.dialogs()?.with(|h| h.get_by_id::<HostedParamDialog>(dialog_id(KIND)).map(|d| d.fields().clone()))
}

/// Sets (or, for `None`, clears) the open dialog's `key`.
fn set_field(app: &VectorcraftApp, key: &str, value: Option<FieldValue>) {
    let Some(dialogs) = app.dialogs() else { return };
    dialogs.with(|h| {
        if let Some(d) = h.get_mut_by_id::<HostedParamDialog>(dialog_id(KIND)) {
            match value {
                Some(v) => d.set_field(key, v),
                None => d.clear_field(key),
            }
        }
    });
}

/// Dry Run: shows the program the open dialog's settings write, as text, and remembers the settings.
pub(crate) fn dry_run(app: &mut VectorcraftApp) -> Result<Value, String> {
    let catalog = app.cut_dialog.as_ref().map(|o| Arc::clone(&o.catalog)).ok_or("Cut is not open")?;
    let fields = fields_of(app).ok_or("Cut is not open")?;
    // A machine chosen since the last frame: its tool settings are loaded before they are remembered under it.
    let fields = sync_machine(app, fields);
    let p = params(&catalog, &fields);
    let reply = app.session.execute("cut.dryRun", &p).map_err(|e| e.to_string())?;
    remember(app, &catalog, &fields);
    set_field(app, TRANSCRIPT, Some(FieldValue::Json(reply.clone())));
    let made = preview_key(app, &p);
    if let Some(open) = app.cut_dialog.as_mut() {
        open.transcript = made;
    }
    Ok(reply)
}

/// Loads `machine`'s tool settings into the open dialog.
fn load_machine(app: &VectorcraftApp, catalog: &Arc<Catalog>, machine: &str) {
    let json = preset(app, catalog, machine);
    let probe = DialogFields::from_pairs([("machine", machine)]);
    let loaded = form::fields_of(&rows(catalog, &probe), &json);
    for key in TOOL_KEYS {
        set_field(app, key, loaded.get(key).cloned());
    }
}

/// Loads the tool settings of a machine chosen in `fields` since the last call into the open dialog
/// → the dialog's fields after that.
fn sync_machine(app: &mut VectorcraftApp, fields: DialogFields) -> DialogFields {
    let Some(open) = app.cut_dialog.as_ref() else { return fields };
    let catalog = Arc::clone(&open.catalog);
    let machine = catalog.machine(&fields).map(|m| m.id.clone());
    let chosen = machine != open.machine;
    if chosen && let Some(id) = &machine {
        load_machine(app, &catalog, id);
    }
    if let Some(open) = app.cut_dialog.as_mut() {
        open.machine = machine;
    }
    if chosen { fields_of(app).unwrap_or(fields) } else { fields }
}

/// Once per frame while Cut is open: answers Dry Run, loads a newly chosen machine's tool settings, and
/// runs `cut.preview` again when the fields, the selection or the document have changed.
pub(crate) fn pump(app: &mut VectorcraftApp, _ctx: &egui::Context) {
    let Some(open) = app.cut_dialog.take() else { return };
    let Some(dialogs) = app.dialogs() else { return };
    let Some(action) = dialogs.with(|h| h.get_mut_by_id::<HostedParamDialog>(dialog_id(KIND)).map(|d| d.take_action())) else {
        // The dialog closed.
        return;
    };
    let catalog = Arc::clone(&open.catalog);
    let Some(fields) = fields_of(app) else { return };
    app.cut_dialog = Some(open);
    let fields = sync_machine(app, fields);
    // A Dry Run refusal stays shown when the preview below is made again in the same frame.
    let mut refused = false;
    if action.as_deref() == Some(DRY_RUN)
        && let Err(e) = dry_run(app)
    {
        set_field(app, ERROR, Some(FieldValue::Text(e)));
        refused = true;
    }
    let p = params(&catalog, &fields);
    let Some(key) = preview_key(app, &p) else {
        // No document: what was shown belonged to the one that closed.
        if let Some(open) = app.cut_dialog.as_mut() {
            open.shown = None;
            open.transcript = None;
        }
        set_field(app, PREVIEW, None);
        set_field(app, TRANSCRIPT, None);
        return;
    };
    let Some(open) = app.cut_dialog.as_mut() else { return };
    // A program shown from other settings, art or selection is no longer the one OK would write, even
    // when the preview shown is still the current one.
    let stale = open.transcript.as_ref().is_some_and(|made| *made != key);
    if stale {
        open.transcript = None;
    }
    if open.shown.as_ref() == Some(&key) {
        if stale {
            set_field(app, TRANSCRIPT, None);
        }
        return;
    }
    open.shown = Some(key);
    match app.session.execute("cut.preview", &p) {
        Ok(reply) => {
            set_field(app, PREVIEW, Some(FieldValue::Json(reply)));
            if !refused {
                set_field(app, ERROR, None);
            }
        }
        Err(e) => {
            set_field(app, PREVIEW, None);
            set_field(app, ERROR, Some(FieldValue::Text(e.to_string())));
        }
    }
    if stale {
        set_field(app, TRANSCRIPT, None);
    }
}

/// A JSON number as text with at most `decimals` digits after the point.
fn shown(v: &Value, decimals: usize) -> String {
    let n = v.as_f64().unwrap_or(0.0);
    let text = format!("{n:.decimals$}");
    if text.contains('.') { text.trim_end_matches('0').trim_end_matches('.').to_string() } else { text }
}

/// The cut order of `cut.preview`'s reply `p` as text: where each of the first [`ORDER_SHOWN`] toolpaths starts on the
/// media, mm from the paper's top-left corner as the preview draws it, numbered in cut order, and how many more follow.
/// `None` without toolpaths.
fn cut_order(p: &Value) -> Option<String> {
    let paths = p["mediaPaths"].as_array().filter(|a| !a.is_empty())?;
    let (ox, oy) = media_origin_mm(p);
    let at = |v: &Value, offset: f64| shown(&json!(v.as_f64().unwrap_or(0.0) + offset), 1);
    let starts: Vec<String> =
        paths.iter().take(ORDER_SHOWN).enumerate().map(|(i, path)| format!("{} ({}, {})", i + 1, at(&path[0][0], ox), at(&path[0][1], oy))).collect();
    let mut order = crate::i18n::fmt(tl!("Cut order, by start point in mm: {starts}."), &[("starts", &starts.join("; "))]);
    if paths.len() > ORDER_SHOWN {
        order.push(' ');
        order.push_str(&crate::i18n::fmt(tl!("{n} more paths follow."), &[("n", &(paths.len() - ORDER_SHOWN).to_string())]));
    }
    Some(order)
}

/// The preview row: the toolpaths on the media, their cut order as text, the job's numbers, its warnings or the reason it is refused, the
/// machine's notes, and the last Dry Run's program.
fn preview_ui(ui: &mut egui::Ui, fields: &mut DialogFields, catalog: &Catalog) -> egui::Response {
    let preview = match fields.get(PREVIEW) {
        Some(FieldValue::Json(v)) => Some(v.clone()),
        _ => None,
    };
    let error = fields.text(ERROR).map(|e| crate::i18n::message(crate::i18n::current(), e));
    let transcript = match fields.get(TRANSCRIPT) {
        Some(FieldValue::Json(v)) => Some(v.clone()),
        _ => None,
    };
    let machine = catalog.machine(fields).cloned().unwrap_or_default();
    Stack::new()
        .show(ui, |ui, _| {
            if let Some(p) = &preview {
                let drawn = p.clone();
                Picture::painter(tl!("Toolpaths on the media"), ThumbAspect::new(4, 3), move |cx, rect| paint_toolpaths(cx, rect, &drawn))
                    .extent(PictureSize::Sample(ThumbSize::Large))
                    .show(ui);
                let minutes = p["seconds"].as_f64().unwrap_or(0.0) / 60.0;
                let summary = crate::i18n::fmt(
                    tl!("Paths: {paths}. Cut: {cut} mm. Travel: {travel} mm. About {minutes} min at {speed} mm/s."),
                    &[
                        ("paths", &p["pathCount"].to_string()),
                        ("cut", &shown(&p["cutLength"], 1)),
                        ("travel", &shown(&p["travelLength"], 1)),
                        ("minutes", &shown(&json!(minutes), 1)),
                        ("speed", ESTIMATE_SPEED),
                    ],
                );
                Text::new(summary).show(ui);
                if let Some(order) = cut_order(p) {
                    Text::new(order).show(ui);
                }
                let media = match (p["mediaWidth"].as_f64(), p["mediaLength"].as_f64()) {
                    (Some(w), Some(l)) => {
                        crate::i18n::fmt(tl!("Media: {width} × {length} mm."), &[("width", &shown(&json!(w), 1)), ("length", &shown(&json!(l), 1))])
                    }
                    (Some(w), None) => crate::i18n::fmt(tl!("Media: {width} mm wide."), &[("width", &shown(&json!(w), 1))]),
                    _ => tl!("No media size: the preview shows the cut's own box.").to_string(),
                };
                Text::new(media).show(ui);
                for warning in p["warnings"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                    Notice::new(Tone::Warn, crate::i18n::message(crate::i18n::current(), warning)).layout(NoticeLayout::Inline).show(ui);
                }
            }
            if let Some(e) = &error {
                Notice::new(Tone::Bad, e.clone()).layout(NoticeLayout::Inline).announce(Politeness::Assertive).show(ui);
            }
            if !machine.verified {
                Notice::new(Tone::Info, tl!("These machine settings have not been checked on the machine itself.").to_string())
                    .layout(NoticeLayout::Inline)
                    .show(ui);
            }
            if !machine.notes.is_empty() {
                Text::new(tl!(machine.notes.as_str()).to_string()).show(ui);
            }
            if let Some(t) = &transcript {
                let lines: Vec<&str> = t["transcript"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
                let total = t["lines"].as_u64().unwrap_or(lines.len() as u64);
                Text::new(crate::i18n::fmt(
                    tl!("Dry run: {lines} commands, {bytes} bytes. Nothing was sent."),
                    &[("lines", &total.to_string()), ("bytes", &t["bytes"].to_string())],
                ))
                .show(ui);
                // The encoding's own warnings, which the preview above does not have.
                let previewed = preview.as_ref().and_then(|p| p["warnings"].as_array().cloned()).unwrap_or_default();
                for warning in t["warnings"].as_array().into_iter().flatten().filter(|w| !previewed.contains(w)).filter_map(Value::as_str) {
                    Notice::new(Tone::Warn, crate::i18n::message(crate::i18n::current(), warning)).layout(NoticeLayout::Inline).show(ui);
                }
                let mut code = lines.iter().take(SHOWN_LINES).copied().collect::<Vec<_>>().join("\n");
                if total > SHOWN_LINES as u64 {
                    code.push('\n');
                    code.push_str(&crate::i18n::fmt(tl!("… {n} more lines"), &[("n", &(total - SHOWN_LINES as u64).to_string())]));
                }
                Stack::new().scroll(Scroll::vertical()).room_height(160.0).show(ui, |ui, _| {
                    SelectableText::new(tl!("Program"), &code).mono().multiline().show(ui);
                });
            }
        })
        .output
}

/// The toolpaths of `cut.preview`'s reply `p` in `rect`: the media (or the cut's box when the reply has no media
/// size) as paper with its edges, the head-up moves in gray, and the cuts shading from blue to red in cut order.
fn paint_toolpaths(cx: &ContentPainterCx, rect: Rect, p: &Value) {
    let (paths, travel) = on_paper(p);
    let (width, length) = media_extent_mm(p, &travel);
    let scale = (f64::from(rect.width()) / width).min(f64::from(rect.height()) / length);
    let (w, h) = ((width * scale) as f32, (length * scale) as f32);
    let paper = Rect::from_min_size(pos2(rect.center().x - w / 2.0, rect.center().y - h / 2.0), egui::vec2(w, h));
    let at = |(x, y): (f64, f64)| pos2(paper.left() + (x * scale) as f32, paper.top() + (y * scale) as f32);
    let thin = cx.stroke_width(StrokeWidth::Thin);
    let mut shapes = vec![
        egui::Shape::rect_filled(paper, 0.0, MEDIA_PAPER),
        egui::Shape::line_segment([paper.left_top(), paper.left_bottom()], Stroke::new(thin, MEDIA_EDGE)),
        egui::Shape::line_segment([paper.right_top(), paper.right_bottom()], Stroke::new(thin, MEDIA_EDGE)),
        egui::Shape::line_segment([paper.left_top(), paper.right_top()], Stroke::new(thin, MEDIA_EDGE)),
    ];
    shapes.extend(travel.iter().map(|[a, b]| egui::Shape::line_segment([at(*a), at(*b)], Stroke::new(thin, TRAVEL_INK))));
    let last = paths.len().saturating_sub(1).max(1) as f32;
    let medium = cx.stroke_width(StrokeWidth::Medium);
    for (i, path) in paths.iter().enumerate() {
        let ink = FIRST_CUT.lerp_to_gamma(LAST_CUT, i as f32 / last);
        shapes.push(egui::Shape::line(path.iter().copied().map(at).collect(), Stroke::new(medium, ink)));
    }
    cx.data_shapes(shapes);
}

/// Where the media coordinates of `cut.preview`'s reply `p` start on the paper, mm from its top-left corner: with
/// registration marks the reply measures from the first mark, else from the paper's corner.
fn media_origin_mm(p: &Value) -> (f64, f64) {
    let origin = &p["registration"]["origin"];
    (origin[0].as_f64().unwrap_or(0.0), origin[1].as_f64().unwrap_or(0.0))
}

/// A point on the paper, mm from its top-left corner.
type PaperMm = (f64, f64);

/// The toolpaths and head-up moves of `cut.preview`'s reply `p`, mm from the paper's top-left corner.
fn on_paper(p: &Value) -> (Vec<Vec<PaperMm>>, Vec<[PaperMm; 2]>) {
    let (ox, oy) = media_origin_mm(p);
    let point = |v: &Value| Some((v.get(0)?.as_f64()? + ox, v.get(1)?.as_f64()? + oy));
    let paths =
        p["mediaPaths"].as_array().into_iter().flatten().map(|path| path.as_array().into_iter().flatten().filter_map(point).collect()).collect();
    let travel = p["mediaTravel"].as_array().into_iter().flatten().filter_map(|m| Some([point(m.get(0)?)?, point(m.get(1)?)?])).collect();
    (paths, travel)
}

/// The media the preview draws, mm: across, the whole media's width; along the feed, the farthest
/// the cut or the head's travel (`travel`, on the paper: [`on_paper`]) reaches (HP-GL's travel starts at the media's
/// bottom), with a margin, up to the media's length.
fn media_extent_mm(p: &Value, travel: &[[(f64, f64); 2]]) -> (f64, f64) {
    let bounds = p["bounds"].as_array().map(|b| b.iter().filter_map(Value::as_f64).collect::<Vec<_>>()).unwrap_or_default();
    let (ox, oy) = media_origin_mm(p);
    let (right, bottom) = (bounds.get(2).copied().unwrap_or(1.0) + ox, bounds.get(3).copied().unwrap_or(1.0) + oy);
    let reach = travel.iter().flatten().map(|&(_, y)| y).fold(bottom, f64::max);
    let width = p["mediaWidth"].as_f64().unwrap_or(right).max(right).max(1.0);
    let length = (reach * 1.1).max(1.0).min(p["mediaLength"].as_f64().unwrap_or(f64::INFINITY).max(reach));
    (width, length)
}

#[cfg(test)]
mod tests;
