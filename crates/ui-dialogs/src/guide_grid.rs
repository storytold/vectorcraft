//! View → Guides → Guide Grid: ruler guides at the sides of columns and rows inside margins, on the
//! artboard or around the selected art (`guide.grid`), previewed live on the canvas. The presets row
//! saves the settings, and renames or deletes a saved preset (`guide.gridPresets.save`,
//! `guide.gridPresets.delete`).
//!
//! Fields: `preset`, `area` (`artboard` or `selection`), `scope` (`artboard` or `canvas`), `replace`,
//! `columnsBy` and `rowsBy` (`none`, `count`, `size` or `both`), `gutters` (`length` or `units`), and
//! the settings of `guide.grid` under their own keys (lengths in pt).

use craft::ui::contract::Bind;
use craft::ui::dialog::DialogId;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use craft::ui::patterns::presets::{NamedPresetEvent, PresetRow};
use craft::ui::runtime::env::{Label, LengthUnits, UnitKind};
use serde_json::{Map, Value, json};
use vectorcraft_engine::cmd::guide_grid::{Cells, GuideGrid, GuideGridPreset, MAX_CELLS, MAX_UNITS, default_artboard, is_builtin};

use super::host::{HeldOptions, open_held_with};
use super::preview::LivePreview;
use crate::VectorcraftApp;

/// The command the dialog runs.
pub const CMD: &str = vectorcraft_engine::cmd::guide_grid::COMMAND;
/// Why OK is refused after the document was reverted.
pub const REVERTED: &str = tl_later!("The document was reverted. Reopen this dialog to continue.");

/// The name of the preview's interaction.
const LABEL: &str = "Guide Grid";

/// Whether the gutters are set in grid units, kept for the rows that show with it ([`by_units`]).
const UNITS: &str = "__units";

/// The settings that are lengths and always sent.
const MARGINS: [&str; 4] = ["marginTop", "marginBottom", "marginLeft", "marginRight"];

/// The keys of the settings of the columns, and of the rows.
const COLUMNS: Keys = Keys { by: "columnsBy", count: "columns", size: "columnWidth", gutter: "columnGutter", align: "alignColumns" };
const ROWS: Keys = Keys { by: "rowsBy", count: "rows", size: "rowHeight", gutter: "rowGutter", align: "alignRows" };

/// The fields of the columns or the rows.
struct Keys {
    by: &'static str,
    count: &'static str,
    size: &'static str,
    gutter: &'static str,
    align: &'static str,
}

/// An open Guide Grid.
pub struct Open {
    /// The dialog on the host.
    pub id: DialogId,
    preview: LivePreview,
    /// Whether Lock Guides blocks the current replacement preview.
    replacement_locked: bool,
    /// Whether opening the dialog temporarily showed hidden guides.
    restore_hidden_guides: bool,
    /// The opening document's uid and revert count.
    document: (u64, u64),
    /// The id of the artboard that was active when the dialog opened: the preview and OK use it.
    artboard: Option<u32>,
    /// The UI language and saved preferences used to build the preset list.
    listed: Option<(crate::i18n::Lang, Vec<GuideGridPreset>)>,
}

impl Open {
    /// Keeps the guide visibility chosen while the dialog is open.
    pub fn keep_guide_visibility(&mut self) {
        self.restore_hidden_guides = false;
    }

    /// Whether guides that the user had hidden show only while the dialog is open.
    pub fn shows_hidden_guides(&self) -> bool {
        self.restore_hidden_guides
    }

    fn cancel(self, app: &mut VectorcraftApp) {
        self.preview.cancel(app);
        if self.restore_hidden_guides {
            app.set_guides_visible(false);
        }
    }

    /// Why OK is refused while the opening document is not the active one, after a revert too.
    fn check_document(&self, app: &VectorcraftApp) -> Result<(), String> {
        match app.session().active().map(|doc| (doc.uid, doc.reverts)) {
            Some(now) if now == self.document => Ok(()),
            Some((uid, _)) if uid == self.document.0 => Err(tl!(REVERTED).into()),
            _ => Err(tl!("Return to the document where Guide Grid was opened").into()),
        }
    }

    /// The `guide.grid` parameters the fields hold, on the artboard the dialog opened on. An error
    /// when the grid needs that artboard and it was deleted.
    fn params(&self, app: &VectorcraftApp, f: &DialogFields) -> Result<Value, String> {
        let (area, scope) = (f.text("area").unwrap_or("artboard"), f.text("scope").unwrap_or("artboard"));
        let mut p = settings(f);
        p.insert("area".into(), json!(area));
        p.insert("scope".into(), json!(scope));
        p.insert("replace".into(), json!(f.bool("replace").unwrap_or(false)));
        if (area, scope) != ("selection", "canvas") {
            let board = app.session().active().and_then(|doc| doc.doc.artboards.iter().position(|a| Some(a.id) == self.artboard));
            if let Some(i) = board {
                p.insert("artboard".into(), json!(i));
            } else if self.artboard.is_some() {
                return Err(tl!("The artboard Guide Grid was opened on was deleted. Reopen this dialog to continue.").into());
            }
        }
        Ok(Value::Object(p))
    }
}

/// Rolls back the preview of an open dialog and drops its record.
fn cancel_open(app: &mut VectorcraftApp) {
    if let Some(open) = app.open_dialogs_mut().guide_grid.take() {
        open.cancel(app);
    }
}

fn choice(key: &str, label: &'static str, options: &[(&str, &'static str)]) -> Param {
    let first = options.first().map(|(id, _)| (*id).to_string());
    Param::new(key, label, ParamKind::choice(options.iter().map(|(id, shown)| ((*id).to_string(), Label::from(*shown))).collect(), first))
}

/// Whether the fields `f` set the gutters in grid units: chosen, and neither the columns nor the
/// rows have a size of their own.
fn by_units(f: &DialogFields) -> bool {
    f.text("gutters") == Some("units") && [COLUMNS, ROWS].iter().all(|keys| !matches!(f.text(keys.by), Some("size" | "both")))
}

/// Shows the gutter fields that apply. A size of the columns or rows puts Set Gutters In back to Lengths.
fn follow_units(f: &mut DialogFields) {
    let on = by_units(f);
    if !on {
        f.set("gutters", text("length"));
    }
    f.set(UNITS, FieldValue::Bool(on));
}

/// The rows of the columns or the rows: how they are set, then what that needs.
fn cells(keys: &Keys, lengths: LengthUnits, [by, size_way, count, size, align]: [&'static str; 5], places: [(&str, &'static str); 3]) -> [Param; 4] {
    [
        choice(keys.by, by, &[("none", tl!("None")), ("count", tl!("By Number")), ("size", size_way), ("both", tl!("By Number and Size"))])
            .on_change(follow_units),
        Param::new(keys.count, count, ParamKind::int(Some(1), i64::try_from(MAX_CELLS).ok(), 3))
            .visible_when_in(keys.by, ["count", "both"].map(text)),
        Param::number(keys.size, size, 72.0, 1.0, 4).length(lengths).visible_when_in(keys.by, ["size", "both"].map(text)),
        choice(keys.align, align, &places).visible_when_in(keys.by, ["size", "both"].map(text)),
    ]
}

fn text(value: &str) -> FieldValue {
    FieldValue::Text(value.into())
}

fn rows(lengths: LengthUnits) -> Vec<Param> {
    let length = |key: &str, label: &'static str| Param::number(key, label, 0.0, 1.0, 4).bounds(Some(0.0), None).length(lengths);
    let units = |key: &str, label: &'static str, least: i64, default: i64| {
        Param::new(key, label, ParamKind::int(Some(least), i64::try_from(MAX_UNITS).ok(), default)).visible_when(UNITS, true)
    };
    let mut rows = vec![
        // The guides of a grid on the selection cross the canvas unless the artboard is chosen after it.
        choice("area", tl!("Place On"), &[("artboard", tl!("Artboard")), ("selection", tl!("Selection"))]).on_change(|fields| {
            let scope = if fields.text("area") == Some("selection") { "canvas" } else { "artboard" };
            fields.set("scope", text(scope));
        }),
        choice("scope", tl!("Guides Cross"), &[("artboard", tl!("Artboard")), ("canvas", tl!("Canvas"))]),
        Param::section(tl!("Columns and Rows")),
    ];
    let columns = [tl!("Make Columns"), tl!("By Width"), tl!("Columns"), tl!("Column Width"), tl!("Align Columns")];
    rows.extend(cells(&COLUMNS, lengths, columns, [("left", tl!("Left")), ("center", tl!("Center")), ("right", tl!("Right"))]));
    let across = [tl!("Make Rows"), tl!("By Height"), tl!("Rows"), tl!("Row Height"), tl!("Align Rows")];
    rows.extend(cells(&ROWS, lengths, across, [("top", tl!("Top")), ("center", tl!("Center")), ("bottom", tl!("Bottom"))]));
    rows.extend([
        choice("gutters", tl!("Set Gutters In"), &[("length", tl!("Lengths")), ("units", tl!("Grid Units"))])
            .enabled_when_in(COLUMNS.by, ["none", "count"].map(text))
            .enabled_when_in(ROWS.by, ["none", "count"].map(text))
            .on_change(follow_units),
        length(COLUMNS.gutter, tl!("Column Gutter")).visible_when(UNITS, false),
        length(ROWS.gutter, tl!("Row Gutter")).visible_when(UNITS, false).beside_previous(),
        units("gridUnits", tl!("Units Across and Down"), 1, 58),
        units("gutterUnits", tl!("Units per Gutter"), 0, 2).beside_previous(),
        Param::section(tl!("Margins")),
        length("marginTop", tl!("Top Margin")),
        length("marginBottom", tl!("Bottom Margin")).beside_previous(),
        length("marginLeft", tl!("Left Margin")),
        length("marginRight", tl!("Right Margin")).beside_previous(),
        Param::separator("options"),
        Param::new("replace", tl!("Replace Existing Guides"), ParamKind::bool(false)),
    ]);
    rows
}

/// Three columns with gutters on the artboard: the fields a new dialog starts with.
fn fields() -> DialogFields {
    let columns = Cells { count: Some(3), gutter: 12.0, ..Cells::default() };
    let mut fields = grid_fields(&GuideGrid { columns, ..GuideGrid::default() });
    for (key, value) in [
        ("area", text("artboard")),
        ("scope", text("artboard")),
        ("replace", FieldValue::Bool(false)),
        (ROWS.count, FieldValue::Int(3)),
        (COLUMNS.size, FieldValue::Number(72.0)),
        (ROWS.size, FieldValue::Number(72.0)),
        ("gridUnits", FieldValue::Int(58)),
        ("gutterUnits", FieldValue::Int(2)),
    ] {
        fields.set(key, value);
    }
    fields
}

/// The fields that `grid` sets.
fn grid_fields(grid: &GuideGrid) -> DialogFields {
    let mut fields = DialogFields::new();
    for (keys, cells) in [(COLUMNS, grid.columns), (ROWS, grid.rows)] {
        let count = cells.count.filter(|n| *n > 0);
        let by = match (count, cells.size) {
            (None, None) => "none",
            (Some(_), None) => "count",
            (None, Some(_)) => "size",
            (Some(_), Some(_)) => "both",
        };
        fields.set(keys.by, text(by));
        if let Some(n) = count.and_then(|n| i64::try_from(n).ok()) {
            fields.set(keys.count, FieldValue::Int(n));
        }
    }
    let whole = |n: Option<usize>| n.and_then(|n| i64::try_from(n).ok());
    for (key, n) in [("gridUnits", whole(grid.grid_units)), ("gutterUnits", whole(grid.gutter_units.or(grid.grid_units.map(|_| 0))))] {
        if let Some(n) = n {
            fields.set(key, FieldValue::Int(n));
        }
    }
    fields.set("gutters", text(if grid.grid_units.is_some() { "units" } else { "length" }));
    let params = grid.params();
    for key in [COLUMNS.size, ROWS.size, COLUMNS.gutter, ROWS.gutter].into_iter().chain(MARGINS) {
        if let Some(v) = params.get(key).and_then(Value::as_f64) {
            fields.set(key, FieldValue::Number(v));
        }
    }
    for key in [COLUMNS.align, ROWS.align] {
        if let Some(v) = params.get(key).and_then(Value::as_str) {
            fields.set(key, text(v));
        }
    }
    follow_units(&mut fields);
    fields
}

/// The settings of `guide.grid` the fields hold: those a preset keeps.
fn settings(f: &DialogFields) -> Map<String, Value> {
    let mut p = Map::new();
    let whole = |key: &str| json!(f.int(key).or_else(|| f.number(key).map(|n| n as i64)).unwrap_or(0));
    let length = |key: &str| json!(f.number(key).unwrap_or(0.0));
    let units = by_units(f);
    for keys in [COLUMNS, ROWS] {
        let by = f.text(keys.by).unwrap_or("none");
        if matches!(by, "count" | "both") {
            p.insert(keys.count.into(), whole(keys.count));
        }
        if matches!(by, "size" | "both") {
            p.insert(keys.size.into(), length(keys.size));
            p.insert(keys.align.into(), json!(f.text(keys.align)));
        }
        if !units {
            p.insert(keys.gutter.into(), length(keys.gutter));
        }
    }
    if units {
        p.insert("gridUnits".into(), whole("gridUnits"));
        p.insert("gutterUnits".into(), whole("gutterUnits"));
    }
    for key in MARGINS {
        p.insert(key.into(), length(key));
    }
    p
}

/// Opens Guide Grid on the active document and its active artboard.
pub fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    let ctx = app.ui_ctx().ok_or("no window")?;
    let (document, artboard) = app.session().active().map(|doc| ((doc.uid, doc.reverts), default_artboard(doc))).ok_or("no document is open")?;
    cancel_open(app);
    let lengths = LengthUnits::new(UnitKind::Points, super::rearrange_artboards::length_kind(app.session().general_unit()), 72.0);
    let lengths = crate::fields::bare_points(lengths, app.session().prefs.numbers_without_units_are_points);
    let canvas = crate::doc_windows::current(app).map(crate::canvas::canvas_id);
    let dialog = HostedParamDialog::command(&ctx, CMD, fields(), move |fields| {
        let dialog = ParamDialog::command(CMD, tl!("Guide Grid"), rows(lengths)).previews(true).values(Bind::bound(fields));
        match canvas {
            Some(canvas) => dialog.canvas(canvas),
            None => dialog,
        }
    });
    let held = HeldOptions { cancel: Some(Box::new(cancel_open)), ..Default::default() };
    let id = open_held_with(app, dialog, ok, held).ok_or("no window")?;
    let restore_hidden_guides = !app.set_guides_visible(true);
    app.open_dialogs_mut().guide_grid =
        Some(Open { id, preview: LivePreview::default(), replacement_locked: false, restore_hidden_guides, document, artboard, listed: None });
    Ok(json!({ "dialog": CMD }))
}

/// OK: adds the guides as one undo step. A refusal keeps the dialog open with its reason.
fn ok(app: &mut VectorcraftApp, result: &ParamResult) -> Result<(), String> {
    let mut open = app.open_dialogs_mut().guide_grid.take().ok_or("the dialog is closed")?;
    let params = open.check_document(app).and_then(|()| open.params(app, &result.fields));
    let done = params.and_then(|params| std::mem::take(&mut open.preview).commit(app, CMD, params).map(|_| ()));
    if let Err(why) = &done {
        app.status(why.clone());
        app.open_dialogs_mut().guide_grid = Some(open);
    }
    done
}

/// The name the list shows for the preset `name`: a built-in one's in the interface's language.
fn shown_name(name: &str) -> String {
    match name {
        "Rule of Thirds" => tl!("Rule of Thirds").into(),
        "2 Columns" => tl!("2 Columns").into(),
        "3 Columns" => tl!("3 Columns").into(),
        "12 Columns" => tl!("12 Columns").into(),
        _ => name.into(),
    }
}

/// Gives the dialog `id` the session's guide grid presets.
fn list_presets(app: &VectorcraftApp, host: &mut craft::ui::dialog::DialogHost, id: DialogId) {
    if let Some(d) = host.get_mut_by_id::<HostedParamDialog>(id) {
        let presets = app.session().guide_grid_presets();
        let rows = presets.iter().map(|p| PresetRow::item(p.name.clone(), shown_name(&p.name), 0)).collect();
        let built_in = presets.iter().filter(|p| is_builtin(&p.name)).map(|p| p.name.clone()).collect();
        d.set_presets(rows, presets.iter().map(|p| (p.name.clone(), grid_fields(&p.grid))).collect(), built_in);
    }
}

/// Each frame: lists the presets, previews the dialog's values on the opening document while Preview
/// is on, and runs the preset edits of the list.
pub fn pump(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let Some(mut open) = app.open_dialogs_mut().guide_grid.take() else { return };
    let id = open.id;
    if !app.session().documents().iter().any(|doc| doc.uid == open.document.0) {
        if let Some(dialogs) = app.dialogs() {
            dialogs.with(|host| host.cancel_by_id(ctx, id));
        }
        open.cancel(app);
        return;
    }
    let language = crate::i18n::current();
    let saved = &app.session().prefs.guide_grid_presets;
    if open.listed.as_ref().is_none_or(|(lang, listed)| *lang != language || listed != saved) {
        open.listed = Some((language, saved.clone()));
        if let Some(dialogs) = app.dialogs() {
            dialogs.with(|host| list_presets(app, host, id));
        }
    }
    let read = |host: &mut craft::ui::dialog::DialogHost| {
        host.get_mut_by_id::<HostedParamDialog>(id).map(|d| (d.is_previewing(), d.fields().clone(), d.take_preset_events()))
    };
    let seen = app.dialogs().and_then(|dialogs| dialogs.with(read));
    if let Some((on, fields, _)) = &seen
        && open.check_document(app).is_ok()
    {
        let replacement_locked = fields.bool("replace") == Some(true) && app.session().guides_locked();
        if std::mem::replace(&mut open.replacement_locked, replacement_locked) != replacement_locked {
            open.preview.invalidate();
        }
        // A grid whose artboard is gone has no preview; OK says why it is refused.
        let (on, params) = open.params(app, fields).map_or((false, Value::Null), |p| (*on, p));
        // The answer is the preview's own; a refusal reaches the status bar inside `run`.
        let _ = open.preview.run(app, on, LABEL, CMD, &params);
        open.preview.keep_outside_edits(app);
    }
    app.open_dialogs_mut().guide_grid = Some(open);
    let Some((_, fields, events)) = seen else { return };
    for event in events {
        match event {
            // The command would change the preset of that name.
            NamedPresetEvent::Create { name, .. } if app.session().has_guide_grid_preset(&name) => {
                app.status(tl!("A preset with that name exists."));
            }
            NamedPresetEvent::Create { name, .. } => {
                let mut p = settings(&fields);
                p.insert("name".into(), json!(name));
                if let Some(saved) = edit(app, id, "guide.gridPresets.save", Value::Object(p)).and_then(|r| r["name"].as_str().map(String::from))
                    && let Some(dialogs) = app.dialogs()
                {
                    // A dialog that closed meanwhile has nothing to select in.
                    let _ = dialogs.with(|host| host.set_json_field(ctx, id, "preset", json!(saved)));
                }
            }
            NamedPresetEvent::Rename { key, text, .. } => {
                edit(app, id, "guide.gridPresets.save", json!({"name": key, "newName": text}));
            }
            NamedPresetEvent::Delete(name) => {
                edit(app, id, "guide.gridPresets.delete", json!({"name": name}));
            }
            _ => {}
        }
    }
}

/// Runs the preset command `command` and lists the presets it leaves in the dialog `id` → its answer;
/// a refusal goes to the status bar.
fn edit(app: &mut VectorcraftApp, id: DialogId, command: &str, params: Value) -> Option<Value> {
    match app.run(command, params) {
        Ok(answer) => {
            if let Some(dialogs) = app.dialogs() {
                dialogs.with(|host| list_presets(app, host, id));
            }
            Some(answer)
        }
        Err(why) => {
            app.status(why);
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every built-in preset and one of sizes come back from the dialog's fields with the settings
    /// they have.
    #[test]
    fn the_fields_keep_the_settings_of_each_kind_of_grid() {
        let mut presets = vectorcraft_engine::Session::new().guide_grid_presets();
        assert!(!presets.is_empty());
        let size = Cells { size: Some(40.0), gutter: 6.0, align: vectorcraft_engine::cmd::guide_grid::Align::End, ..Cells::default() };
        let sized = GuideGrid { columns: size, rows: Cells { count: Some(2), ..size }, margin_left: 9.0, ..GuideGrid::default() };
        presets.push(GuideGridPreset { name: "Sizes".into(), grid: sized });
        for GuideGridPreset { name, grid } in presets {
            let sent = settings(&grid_fields(&grid));
            let mut kept = grid.params();
            for (keys, cells) in [(COLUMNS, grid.columns), (ROWS, grid.rows)] {
                if cells.size.is_none() {
                    kept.remove(keys.align);
                }
                if cells.count == Some(0) {
                    kept.remove(keys.count);
                }
            }
            assert_eq!(sent, kept, "{name}");
        }
    }

    #[test]
    fn a_size_turns_grid_units_off() {
        let mut f = fields();
        f.set("gutters", text("units"));
        assert!(settings(&f).contains_key("gridUnits"));
        f.set(COLUMNS.by, text("size"));
        let sent = settings(&f);
        assert!(!sent.contains_key("gridUnits") && sent.contains_key(COLUMNS.gutter), "{sent:?}");
        follow_units(&mut f);
        assert_eq!((f.text("gutters"), f.bool(UNITS)), (Some("length"), Some(false)));
    }
}
