//! File → Print: the Print dialog, over `craft::print::ui::HostedPrint`. The print preset and the
//! printer on top, then the sections General, Marks and Bleed, Output, Graphics, Color Management,
//! Advanced, Printer Options (the chosen printer's driver options: tray, media type…) and Summary, with a preview of the printed page: the arrows step through the pages,
//! dragging the art moves its placement on the paper.
//!
//! The values are the print settings (`print.setup`'s; automation reads a section as an object such as
//! `marks`), and agents fill the dialog with `ui.dialog.set`, a row at a time by its dotted key (`marks.trim`). The printer, the copies and the like live in the
//! framework's `Settings`. Print (OK) keeps the settings with the document (`print.setup`) and
//! prints them (`file.print`); Done only keeps them. The preview, the inks and the Summary come
//! from `print.preview`: the dialog lays nothing out itself. OK is held until the pump has run the
//! checks, so a refused print leaves the dialog open with the reason.
//!
//! The same dialog edits a preset (`open_preset`, from Edit → Print Presets): a name instead of
//! the preset and printer, and OK saves the preset.

// PLAN: assumed import paths for the framework facade (`craft_ui`) and the `HostedPrint` builders
// (`layout`, `mode`, `header`, `check_name`, `held_ok`, `take_ok`, `answer_ok`, `take_setup`,
// `set_presets`, `set_message`, `set_sheet(Option<_>)`, `set_field`, `sheet_index`); export-w7 writes them.
use std::sync::{Arc, LazyLock, mpsc};

use craft::behavior::{ColumnWidth, EditEvent, EditEvents, IconId, Mixed};
use craft::print::ui::{
    Destination, DriverControls, HostedPrint, PrintAnswer, PrintFinish, PrintLayout, PrintMode, PrintSection, PrintSheet, Printer, State,
};
use craft::ui::buttons::ToggleButton;
use craft::ui::choice::Checkbox;
use craft::ui::contract::Entry;
use craft::ui::contract::{Bind, Politeness, Props as _, Show as _, ShowContainer as _, announce};
use craft::ui::dialog::{DialogId, StackDialog as _};
use craft::ui::display::{Shade, Text};
use craft::ui::form::Field;
use craft::ui::layout::empty_cell;
use craft::ui::layout_components::{Grid, Stack};
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, Param, ParamKind};
use craft::ui::patterns::presets::{NamedPresetEvent, PresetError, PresetRow};
use craft::ui::pickers::Select;
use craft::ui::pickers::{Anchor9, ReferencePoint, ReferencePointLook};
use craft::ui::primitives::IconSpec;
use craft::ui::runtime::env::{LengthUnits, UnitKind, WordRows};
use craft::ui::shell::WindowDialogs;
use craft::ui::text::{LinkMode, LinkedFields, NumberField, SelectableText};
use craft_geom::Rect as DRect;
use serde_json::{Map, Value, json};
use vectorcraft_color::cms::Intent;
use vectorcraft_engine::cmd::print::PAPER;
use vectorcraft_engine::cmd::printpresets::DEFAULT_PRESET;
use vectorcraft_pdf::{
    Choice, Emulsion, FontDownload, Media, Orientation, Origin, OutputMode, PrintArtboards, PrintImage, PrintLayers, PrintOverprints, PrintScaling,
    PrintSettings,
};

use super::form;
use crate::panels::separations::intent_label;
use crate::print::{Paper, Papers, PrinterOption};
use crate::{VectorcraftApp, graphics};

pub(crate) const SECTIONS: [&str; 8] =
    ["General", "Marks and Bleed", "Output", "Graphics", "Color Management", "Advanced", "Printer Options", "Summary"];

/// The settings' printer driver options (keyword → choice), one JSON object.
const PRINTER_OPTIONS: &str = "printerOptions";
/// The chosen printer's driver options as the Printer Options section lists them (the pump fills it).
const OFFERED: &str = "__printerOptions";

/// The default print settings as JSON: what a field an agent left out reads as.
static DEFAULTS: LazyLock<Value> = LazyLock::new(|| serde_json::to_value(PrintSettings::default()).unwrap_or_default());

/// The rows of every section: the keys `form::fields_of` and `form::json_of` map by.
static KEYS: LazyLock<Vec<Param>> = LazyLock::new(|| {
    sections(&Lists::default(), LengthUnits::new(UnitKind::Points, UnitKind::Points, 72.0)).into_iter().flat_map(|s| s.params).collect()
});

/// Set when the Print Tiling tool placed the pages (`tileOrigin`): the placement is ignored.
const PLACED: &str = "tileOrigin.placed";

/// The fields that aren't print settings.
const NOT_SETTINGS: [&str; 1] = ["directPdf"];

/// The Printer list's entries besides the system's printers; `PDF_FILE` is the destination that
/// saves the job as a PDF.
const DEFAULT_PRINTER: &str = "Default Printer";
const PDF_FILE: &str = "PDF File";

/// The Printer Profile entry for no conversion.
const SAME_AS_SOURCE: &str = "Same As Source";
/// The flattener Preset entry for transparency printed as it is.
const KEEP_TRANSPARENCY: &str = "None (keep transparency)";

/// The longest side, in pixels, of the picture of the art in the preview.
const ART_PX: f64 = 1024.0;

/// The nine points of the Placement picker, in `Origin::ALL`'s order.
const ANCHORS: [Anchor9; 9] = [
    Anchor9::TopLeft,
    Anchor9::Top,
    Anchor9::TopRight,
    Anchor9::Left,
    Anchor9::Centre,
    Anchor9::Right,
    Anchor9::BottomLeft,
    Anchor9::Bottom,
    Anchor9::BottomRight,
];

/// The Print dialog the app has open (`app.print_dialog`).
// PLAN: hub-w1 adds the field `print_dialog: dialogs::print::PrintDialogs` to the app; hub-w2 adds `print::pump` to `dialogs::host::pump`.
#[derive(Default)]
pub(crate) struct PrintDialogs {
    open: Option<Open>,
}

/// What the pump keeps of the open dialog: what the answer needs after the framework has answered, and the
/// texture and preview the dialog shows until the document or the settings change.
struct Open {
    id: DialogId,
    mode: PrintMode,
    document: Option<u64>,
    /// The preset the settings were loaded from last (the Print Preset row's selection).
    preset: String,
    /// The saved preset the editor edits (empty: a new one).
    editing: String,
    /// The picture of the art, with what it was made for.
    art: Option<(ArtKey, egui::TextureHandle)>,
    /// `print.preview` of the settings and document it was run for.
    preview: Option<(Stamp, Arc<Result<Value, String>>)>,
    /// The printer row's driver controls, as the dialog was last given them.
    driver: DriverControls,
    /// The printer whose driver options the Printer Options section lists (`None`: none yet).
    listed: Option<String>,
    options_pending: Option<String>,
    /// The driver options read so far, by printer: reading them runs the system's tools.
    offered: std::collections::HashMap<String, Vec<PrinterOption>>,
    /// The printer the Media list was made for, and the paper sizes its driver offers (while its lookup runs, the sizes
    /// of the printer before it).
    papers: (String, Vec<Paper>),
    /// Whether the chosen printer still has a lookup running.
    papers_pending: bool,
    /// The ids of the Size choices the dialog was last given.
    media: Vec<String>,
    /// The printer discovery still running on a background job. The dialog takes its list once it has arrived, so
    /// PDF File stays available while the system's printers are looked up.
    discovery: Option<mpsc::Receiver<Vec<Printer>>>,
}

/// The document (uid, revision) and the settings a cached preview belongs to.
type Stamp = (String, (u64, u64));

/// The document (uid, revision), layers, area and size a picture of the art was made for.
type ArtKey = (u64, u64, PrintLayers, [u64; 4], u32);

/// What the pump took from the dialog this pass.
struct Drained {
    /// The printer row's driver controls for the printer chosen.
    driver: DriverControls,
    refresh: bool,
    /// The preset editor's name.
    name: String,
    setup: Option<String>,
    moves: EditEvents<egui::Pos2>,
    events: Vec<NamedPresetEvent<String>>,
    ok: Option<PrintAnswer>,
    settings: Value,
    sheet: usize,
    /// The printer chosen (empty: the default printer or PDF File).
    printer: String,
}

/// The lists the rows offer that the app holds (the profiles, the flattener presets, the printer's papers).
#[derive(Default)]
struct Lists {
    profiles: Vec<String>,
    flatteners: Vec<String>,
    /// The Size choices: the printer's paper sizes, or the dialog's own papers when it offers none.
    media: Vec<(String, String)>,
}

impl Lists {
    fn of(app: &VectorcraftApp, papers: &[Paper], media: &str) -> Self {
        Self {
            profiles: vectorcraft_color::cms::profiles().iter().map(|p| p.name.clone()).collect(),
            flatteners: app.session.flattener_presets().iter().map(|p| p.name.clone()).collect(),
            media: media_choices(papers, media),
        }
    }
}

/// The prefix of a Size choice that is one of the printer's own paper sizes (`printer:CR80`).
const PRINTER_PAPER: &str = "printer:";

/// The dialog's own papers, as (id, label).
fn own_media() -> Vec<(String, String)> {
    Media::IDS.iter().zip(Media::LABELS).map(|(i, l)| (i.to_string(), tl!(*l).to_string())).collect()
}

/// The Size choices for a printer whose driver offers `papers`, with `current` (the row's choice) kept when it is one of
/// the dialog's own papers. A paper the dialog has itself, by size, keeps the dialog's id (so `letter` stays `letter`)
/// under the driver's name; the others are `printer:<keyword>`. Custom is always offered. No papers: the dialog's own
/// list.
fn media_choices(papers: &[Paper], current: &str) -> Vec<(String, String)> {
    let mut out = if papers.is_empty() {
        own_media()
    } else {
        let mut out: Vec<(String, String)> = Vec::new();
        for p in papers {
            let id = own_media_choice(p, papers).map_or_else(|| format!("{PRINTER_PAPER}{}", p.key), |m| m.id().to_string());
            if out.iter().all(|(i, _)| *i != id) {
                out.push((id, p.label.clone()));
            }
        }
        out.push((Media::Custom.id().to_string(), tl!(Media::Custom.label()).to_string()));
        out
    };
    if !current.is_empty() && !current.starts_with(PRINTER_PAPER) && out.iter().all(|(i, _)| i != current) {
        // A built-in paper the printer doesn't list stays chosen until it is changed.
        let label = Media::from_name(current).map_or_else(|| current.trim_start_matches(PRINTER_PAPER).to_string(), |m| tl!(m.label()).to_string());
        out.push((current.to_string(), label));
    }
    out
}

/// The dialog's own paper of the size of `p`, either way up, to within half a point.
fn own_media_of(p: &Paper) -> Option<Media> {
    let (w, h) = (p.width.min(p.height), p.width.max(p.height));
    Media::ALL.iter().copied().find(|m| m.size().is_some_and(|(mw, mh)| (mw.min(mh) - w).abs() <= 0.5 && (mw.max(mh) - h).abs() <= 0.5))
}

/// [`own_media_of`] `p`, unless another of `papers` with a different size matches the same size: both then stay
/// the printer's own papers.
fn own_media_choice(p: &Paper, papers: &[Paper]) -> Option<Media> {
    let own = own_media_of(p)?;
    (!papers.iter().any(|q| own_media_of(q) == Some(own) && (q.width, q.height) != (p.width, p.height))).then_some(own)
}

/// The printer's paper the Size row names (`printer:CR80`), when it is one of `papers`.
fn printer_paper<'a>(fields: &DialogFields, papers: &'a [Paper]) -> Option<&'a Paper> {
    let key = fields.text("media")?.strip_prefix(PRINTER_PAPER)?;
    papers.iter().find(|p| p.key == key)
}

/// The driver's keyword for the paper the Size row names, for the job to ask the queue for: the printer's own paper
/// (`printer:CR80`), or the driver's paper of the size of one of the dialog's own papers (`letter` on a driver that lists
/// `Letter`). `None` when the driver lists no such paper, or names it with characters a keyword can't hold.
fn driver_paper_key<'a>(fields: &DialogFields, papers: &'a [Paper]) -> Option<&'a str> {
    let paper = printer_paper(fields, papers).or_else(|| {
        let own = Media::from_name(fields.text("media")?).filter(|m| *m != Media::Custom)?;
        papers.iter().find(|p| own_media_of(p) == Some(own))
    })?;
    crate::print::is_paper_keyword(&paper.key).then_some(paper.key.as_str())
}

/// Whether two papers have the same Width and Height, to within half a point.
fn same_size(a: &Paper, b: &Paper) -> bool {
    (a.width - b.width).abs() <= 0.5 && (a.height - b.height).abs() <= 0.5
}

/// The paper of `papers` with the name and size of `old`. A Windows paper's key is its name, or its name and size when
/// the printer lists that name at more than one size, so one printer's key can differ from another's for the same paper.
fn same_paper<'a>(old: &Paper, papers: &'a [Paper]) -> Option<&'a Paper> {
    let name = |p: &Paper| p.key.split('\t').next().unwrap_or_default().to_string();
    papers.iter().find(|p| name(p) == name(old) && same_size(old, p))
}

/// The print settings of `fields`, with Width and Height at the size of the printer's paper the Size row names.
fn settings_with_paper(fields: &DialogFields, papers: &[Paper]) -> Value {
    let mut out = settings(fields);
    if let Some(paper) = printer_paper(fields, papers) {
        out["width"] = json!(paper.width);
        out["height"] = json!(paper.height);
    }
    out
}

/// The paper sizes the driver of `printer` offers (none for preset editing, the default printer and PDF File). `fresh`
/// starts a new lookup: the dialog opened or the printer changed.
fn papers_of(app: &mut VectorcraftApp, mode: PrintMode, printer: &str, fresh: bool) -> (Vec<Paper>, bool) {
    if mode == PrintMode::PresetEditor || printer.is_empty() || printer == PDF_FILE {
        return (Vec::new(), false);
    }
    match app.services.print.as_mut().map(|s| s.papers(printer, fresh)) {
        Some(Papers::Ready(papers)) => (papers, false),
        Some(Papers::Pending) => (Vec::new(), true),
        None => (Vec::new(), false),
    }
}

/// The printer `destination` names, empty for none.
fn printer_of(destination: &Destination) -> String {
    match destination {
        Destination::Printer(name) => name.clone(),
        _ => String::new(),
    }
}

/// Open the Print dialog on the document's print settings and the system's default printer.
pub fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    let st = app.session.active().ok_or("no document")?;
    // The settings saved with the document, every field filled in (if never set up: the defaults on the paper printed
    // or kept last).
    let saved: PrintSettings = match &st.doc.print_setup {
        Some(v) => serde_json::from_value(v.clone()).unwrap_or_default(),
        None => last_paper(&app.session.prefs.last_print_paper),
    };
    // The saved preset these settings are, if any (else [Default], shown as [Custom] if they differ).
    let preset = app.session.prefs.print_presets.iter().find(|p| p.settings == saved).map_or(DEFAULT_PRESET, |p| p.name.as_str()).to_string();
    let fields = fields_of(&saved)?;
    let document = st.uid;
    start(app, PrintMode::Print, Some(document), fields, preset, Default::default())
}

/// The default print settings on the paper `print.setup` kept last (`kept`); the defaults alone when it is empty or
/// no longer reads (an older or edited preferences file).
fn last_paper(kept: &Map<String, Value>) -> PrintSettings {
    let mut v = serde_json::to_value(PrintSettings::default()).unwrap_or_default();
    if let Some(fields) = v.as_object_mut() {
        fields.extend(kept.iter().filter(|(k, _)| PAPER.contains(&k.as_str())).map(|(k, x)| (k.clone(), x.clone())));
    }
    serde_json::from_value::<PrintSettings>(v).ok().filter(|set| set.check().is_ok()).unwrap_or_default()
}

/// Open the preset editor on the saved preset `name`, or on a new preset starting from `preset`
/// (default: [Default]).
pub fn open_preset(app: &mut VectorcraftApp, params: &Value) -> Result<Value, String> {
    let s = |k: &str| params.get(k).and_then(Value::as_str);
    let (base, name, editing) = match s("name") {
        Some(name) => {
            let p = app.session.prefs.print_presets.iter().find(|p| p.name.eq_ignore_ascii_case(name.trim()));
            let p = p.ok_or_else(|| format!("no saved print preset named `{name}` ({DEFAULT_PRESET} is protected: start a new one from it)"))?;
            (p.name.clone(), p.name.clone(), p.name.clone())
        }
        None => (s("preset").unwrap_or(DEFAULT_PRESET).to_string(), app.session.new_print_preset_name(), String::new()),
    };
    let set = app.session.print_preset_settings(&base).ok_or_else(|| format!("no print preset named `{base}`"))?;
    start(app, PrintMode::PresetEditor, None, fields_of(&set)?, base, (editing, name))
}

/// Host the dialog over the settings `fields`; the preset editor edits the saved preset `editing` (empty: a new one)
/// and starts on the name `name`.
fn start(
    app: &mut VectorcraftApp,
    mode: PrintMode,
    document: Option<u64>,
    fields: DialogFields,
    preset: String,
    (editing, name): (String, String),
) -> Result<Value, String> {
    let dialogs = app.dialogs().ok_or("no window to show the dialog in")?;
    let ctx = app.ui_ctx.clone().ok_or("no window to show the dialog in")?;
    let background = shared_printers(app).is_some();
    let (printers, service) = if background { (listed(Vec::new(), true), true) } else { destinations(app) };
    let mut state = State::default();
    state.settings.destination = Destination::Printer(
        printers.iter().find(|p| p.default).or(printers.first().filter(|_| service)).map_or_else(|| PDF_FILE.to_string(), |p| p.name.clone()),
    );
    state.printers = printers;
    let mut header = if service && cfg!(windows) {
        vec![
            Param::new("directPdf", tl!("Send PDF directly (bypass driver)"), ParamKind::bool(false))
                .tooltip(tl!("Writes the print-ready PDF to the printer's TCP/IP RAW port, for PCL-only drivers that change the custom page size.")),
        ]
    } else {
        vec![]
    };
    header.push(Param::custom("__discovery", "", |ui, fields, _| {
        let text = if fields.bool("__discovery") == Some(true) { tl!("Finding printers. PDF File and Done are available.") } else { "" };
        Text::new(text).show(ui)
    }));
    let taken: Vec<String> = taken_names(app);
    let named = editing.clone();
    let driver = driver(has_setup(app), &state.settings.destination);
    let printer = printer_of(&state.settings.destination);
    let (papers, papers_pending) = papers_of(app, mode, &printer, true);
    if papers_pending {
        ctx.request_repaint();
    }
    let media = fields.text("media").map(str::to_string).unwrap_or_default();
    let lists = Lists::of(app, &papers, &media);
    let media: Vec<String> = lists.media.iter().map(|(i, _)| i.clone()).collect();
    let mut hosted = HostedPrint::new(state, fields, sections(&lists, crate::canvas::rulers::general_lengths(app)))
        .mode(mode)
        .layout(PrintLayout::Sections)
        .driver(driver)
        .header(header)
        .json_form(|fields, out| out.extend(nested(form::json_of(&KEYS, fields))))
        .check_name(move |name: &str| refusal(&taken, &named, name).map(|_| PresetError::NameTaken))
        .held_ok();
    let discovery = (background && mode == PrintMode::Print).then(|| discover(app));
    if discovery.is_some() {
        hosted.set_settings_valid(false);
        hosted.set_field("__discovery", true.into());
    }
    // The name row is the dialog's own.
    if mode == PrintMode::PresetEditor {
        hosted.set_json_field(&ctx, "name", json!(name))?;
    }
    let id = dialogs.with(|h| h.open(hosted));
    app.print_dialog.open = Some(Open {
        id,
        mode,
        document,
        preset,
        editing,
        art: None,
        preview: None,
        driver,
        papers: (printer, papers),
        papers_pending,
        media,
        discovery,
        listed: None,
        options_pending: None,
        offered: Default::default(),
    });
    Ok(Value::Null)
}

/// The settings as dialog fields: a section's settings (`output: {mode}`) under the rows' dotted keys
/// (`output.mode`).
pub(super) fn fields_of(set: &PrintSettings) -> Result<DialogFields, String> {
    match serde_json::to_value(set).map_err(|e| e.to_string())? {
        Value::Object(mut map) => {
            // The driver options stay one object: their keywords are the printer's, not rows of the dialog.
            let options = map.remove(PRINTER_OPTIONS).unwrap_or_else(|| json!({}));
            let mut flat = Map::new();
            flatten_into("", map, &mut flat);
            let mut fields = form::fields_of(&KEYS, &flat);
            fields.set(PRINTER_OPTIONS, FieldValue::Json(options));
            Ok(fields)
        }
        _ => Err("print settings are not an object".into()),
    }
}

/// `map`'s values into `out` under dotted keys below `prefix`: every object is opened up, Scale's too (its row keeps
/// `scale.width`, `scale.height` and `scale.linked`).
fn flatten_into(prefix: &str, map: Map<String, Value>, out: &mut Map<String, Value>) {
    for (k, v) in map {
        let key = if prefix.is_empty() { k } else { format!("{prefix}.{k}") };
        match v {
            Value::Object(inner) => flatten_into(&key, inner, out),
            v => {
                out.insert(key, v);
            }
        }
    }
}

/// `flat`'s dotted keys (`output.mode`) as nested objects (`output: {mode}`), as the print settings have them.
fn nested(flat: Map<String, Value>) -> Map<String, Value> {
    let mut out = Map::new();
    for (key, v) in flat {
        insert_at(&mut out, &key.split('.').collect::<Vec<_>>(), v);
    }
    out
}

/// `v` into `map` at the key path `path`, making the objects on the way.
fn insert_at(map: &mut Map<String, Value>, path: &[&str], v: Value) {
    match path {
        [] => {}
        [last] => {
            map.insert((*last).to_string(), v);
        }
        [first, rest @ ..] => {
            let slot = map.entry(*first).or_insert_with(|| Value::Object(Map::new()));
            if !slot.is_object() {
                *slot = Value::Object(Map::new());
            }
            if let Value::Object(next) = slot {
                insert_at(next, rest, v);
            }
        }
    }
}

/// The Printer list: the system's printers, the system's default printer by itself when the service names none,
/// and PDF File last; and whether there is a print service.
fn destinations(app: &mut VectorcraftApp) -> (Vec<Printer>, bool) {
    let service = app.services.print.is_some();
    let list: Vec<Printer> = app.services.print.as_mut().map(|s| s.printers()).unwrap_or_default();
    (listed(list, service), service)
}

/// The Printer list of the system's printers `list`: the default printer by itself when a print `service` names none,
/// and PDF File last.
fn listed(mut list: Vec<Printer>, service: bool) -> Vec<Printer> {
    if service && list.is_empty() {
        list.push(Printer::new("").label(tl!(DEFAULT_PRINTER)));
    }
    list.push(Printer::new(PDF_FILE).label(tl!(PDF_FILE)));
    list
}

/// The print service's background printer discovery, if it has one.
fn shared_printers(app: &VectorcraftApp) -> Option<crate::print::SharedPrintersFn> {
    app.services.print.as_ref().and_then(|s| s.shared_printers())
}

/// The Printer list for the dialog to take ([`HostedPrint::listen`]): found on a background job when the print service
/// has a background discovery, otherwise listed here.
fn discover(app: &mut VectorcraftApp) -> mpsc::Receiver<Vec<Printer>> {
    let (tx, rx) = mpsc::channel();
    match shared_printers(app) {
        Some(find) => {
            let ctx = app.ui_ctx.clone();
            app.jobs().spawn(
                "printer-discovery",
                Box::new(move || {
                    // The dialog may have closed and dropped the receiver; nothing waits for the list then.
                    let _ = tx.send(listed(find(), true));
                    if let Some(ctx) = ctx {
                        ctx.request_repaint();
                    }
                }),
            );
        }
        None => {
            // The receiver is held by the dialog, so the send cannot fail.
            let _ = tx.send(destinations(app).0);
        }
    }
    rx
}

/// Whether the print service can open a printer's settings (`print.printerSetup`).
fn has_setup(app: &VectorcraftApp) -> bool {
    app.services.print.as_ref().is_some_and(|s| s.has_setup())
}

/// The printer row's Setup…: shown when the print service can open printer settings (`setup`) and `destination`
/// is a printer.
fn driver(setup: bool, destination: &Destination) -> DriverControls {
    let printer = matches!(destination, Destination::Printer(name) if name != PDF_FILE);
    if setup && printer { DriverControls::Page } else { DriverControls::None }
}

/// The names a new preset may not take: [Default] and the saved presets.
fn taken_names(app: &VectorcraftApp) -> Vec<String> {
    std::iter::once(DEFAULT_PRESET.to_string()).chain(app.session.prefs.print_presets.iter().map(|p| p.name.clone())).collect()
}

/// Why the preset editor may not save under `name` (a new preset, `editing` empty, may not take a taken name).
fn refusal(taken: &[String], editing: &str, name: &str) -> Option<String> {
    let name = name.trim();
    (editing.is_empty() && taken.iter().any(|t| t.eq_ignore_ascii_case(name))).then(|| format!("a preset named `{name}` exists"))
}

/// The print settings the fields stand for (`print.setup`'s `settings`).
pub(super) fn settings(fields: &DialogFields) -> Value {
    let mut p = form::json_of(&KEYS, fields);
    for k in NOT_SETTINGS {
        p.remove(k);
    }
    // A printer's own paper prints as a custom size: the pump keeps Width and Height at its size.
    if p.get("media").and_then(Value::as_str).is_some_and(|m| m.starts_with(PRINTER_PAPER)) {
        p.insert("media".into(), json!(Media::Custom.id()));
    }
    let options = p.remove(PRINTER_OPTIONS);
    let mut out = nested(p);
    // None chosen is no object, as the settings write it.
    if let Some(options) = options.filter(|o| o.as_object().is_some_and(|o| !o.is_empty())) {
        out.insert(PRINTER_OPTIONS.into(), options);
    }
    Value::Object(out)
}

/// The words that title File › Print "Print" while the Print dialog is open in Print mode, for the window's shell to
/// show its dialogs under. The framework titles a dialog in sections "Print Settings". Temporary: this is removed, and
/// the dialog is titled with `HostedPrint::title`, once the craft-libs pin includes storytold/craft-libs#4891.
pub(crate) fn title_words(app: &VectorcraftApp) -> Option<WordRows> {
    app.print_dialog.open.as_ref().filter(|open| open.mode == PrintMode::Print)?;
    let title = craft::i18n::Word::keyed("printDialog.title", "Print Settings");
    Some(WordRows::new().row(title, tl!("Print")))
}

/// The work of the open dialog, once per frame: the printer list, Setup…, the preview, the placement the preview was
/// dragged to, the presets and OK.
pub(crate) fn pump(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let Some(mut open) = app.print_dialog.open.take() else { return };
    let Some(dialogs) = app.dialogs() else {
        app.print_dialog.open = Some(open);
        return;
    };
    if serve(app, ctx, &dialogs, &mut open) {
        app.print_dialog.open = Some(open);
    }
}

/// Run `f` on the open dialog.
fn on<R>(dialogs: &WindowDialogs, f: impl FnOnce(&mut HostedPrint) -> R) -> Option<R> {
    dialogs.with(|h| h.get_mut::<HostedPrint>().map(f))
}

pub(crate) fn prepare_confirm(app: &VectorcraftApp, host: &mut craft::ui::dialog::DialogHost, id: DialogId) {
    if let Some(open) = &app.print_dialog.open
        && open.id == id
        && let Some(p) = host.get_mut::<HostedPrint>()
    {
        discovery_valid(p, open.mode, open.discovery.is_some());
    }
}

/// Enables Print unless the dialog prints to a printer while the printer list is still being looked up.
fn discovery_valid(p: &mut HostedPrint, mode: PrintMode, pending: bool) {
    let physical = matches!(&p.state().settings.destination, Destination::Printer(name) if name != PDF_FILE);
    p.set_settings_valid(mode != PrintMode::Print || !(pending || p.state().discovering()) || !physical);
}

/// One pass of the pump over the open dialog; false once it has closed.
fn serve(app: &mut VectorcraftApp, ctx: &egui::Context, dialogs: &WindowDialogs, open: &mut Open) -> bool {
    // Setup… looks the printers up again on some systems, so the row shows it once the discovery has ended.
    let setup = has_setup(app) && open.discovery.is_none();
    let Some(mut d) = on(dialogs, |p| {
        // The printer row shows Setup… for the printer chosen, and none for PDF File.
        let driver = driver(setup, &p.state().settings.destination);
        p.set_driver(driver);
        Drained {
            driver,
            refresh: p.take_refresh(),
            name: p.preset_name().to_string(),
            // Setup… opens the settings of the printer chosen.
            setup: if p.take_setup() && driver != DriverControls::None {
                p.json_fields().and_then(|f| f["printer"].as_str().map(str::to_string))
            } else {
                None
            },
            moves: p.take_moves(),
            events: p.take_preset_events(),
            ok: p.take_ok(),
            settings: settings(p.fields_mut()),
            sheet: p.sheet_index(),
            printer: printer_of(&p.state().settings.destination),
        }
    }) else {
        // Closed: its answer was acted on when the OK was held.
        let _ = dialogs.with(|h| h.take_by_id::<HostedPrint>(open.id));
        return false;
    };
    for event in std::mem::take(&mut d.events) {
        apply_preset_event(app, dialogs, open, &mut d.settings, event);
    }
    // Another printer, or its driver's answer arriving: the Size list becomes the driver's paper sizes. A preset can
    // choose a size the list lacks, so the Size row is read after the preset events and the list is made again to
    // hold it.
    let mut media = on(dialogs, |p| p.fields().text("media").map(str::to_string)).flatten().unwrap_or_default();
    let printer_changed = d.printer != open.papers.0;
    let mut papers_changed = false;
    // The paper chosen from the previous list, read before the list is replaced.
    let chosen = on(dialogs, |p| printer_paper(p.fields(), &open.papers.1).cloned()).flatten();
    if printer_changed || open.papers_pending {
        let (papers, pending) = papers_of(app, open.mode, &d.printer, printer_changed);
        // The held answer still names a paper from the previous list.
        if let Some(answer) = &mut d.ok
            && let Some(paper) = printer_paper(&answer.fields, &open.papers.1)
            && (pending || !printer_paper(&answer.fields, &papers).is_some_and(|new| same_size(paper, new)))
        {
            answer.fields.set("width", paper.width);
            answer.fields.set("height", paper.height);
            answer.fields.set("media", Media::Custom.id());
        }
        // While the new printer's lookup runs, the Size list keeps the sizes before it, so the paper chosen keeps its
        // name and size until the driver answers.
        papers_changed = !pending;
        open.papers.0 = d.printer.clone();
        if !pending {
            open.papers.1 = papers;
        }
        open.papers_pending = pending;
    }
    if open.papers_pending {
        ctx.request_repaint();
    }
    // A paper the new printer doesn't list, or lists under the same keyword at another size, becomes a custom size of
    // the same Width and Height. One the new printer lists by the same name and size under another key keeps that
    // paper. One the new printer lists at the size of one of the dialog's own papers becomes that
    // paper, the choice the new list offers for it.
    if papers_changed
        && media.starts_with(PRINTER_PAPER)
        && let Some((id, s)) = on(dialogs, |p| {
            let fields = p.fields_mut();
            if let Some(new) = printer_paper(fields, &open.papers.1)
                && chosen.as_ref().is_none_or(|old| same_size(old, new))
            {
                let own = own_media_choice(new, &open.papers.1)?;
                fields.set("media", own.id());
                return Some((own.id().to_string(), settings(fields)));
            }
            // The new printer lists the same paper under another key: it stays chosen.
            // A built-in paper takes its place only the same way up, since the built-in paper prints at its own size.
            if let Some(new) = chosen.as_ref().and_then(|old| same_paper(old, &open.papers.1))
                && let Some(id) = match own_media_choice(new, &open.papers.1) {
                    None => Some(format!("{PRINTER_PAPER}{}", new.key)),
                    Some(own) => {
                        own.size().filter(|&(w, h)| (w - new.width).abs() <= 0.5 && (h - new.height).abs() <= 0.5).map(|_| own.id().to_string())
                    }
                }
            {
                fields.set("media", id.as_str());
                return Some((id, settings(fields)));
            }
            if let Some(paper) = &chosen {
                fields.set("width", paper.width);
                fields.set("height", paper.height);
            }
            fields.set("media", Media::Custom.id());
            Some((Media::Custom.id().to_string(), settings(fields)))
        })
        .flatten()
    {
        media = id;
        d.settings = s;
    }
    if papers_changed || (!media.is_empty() && !open.media.contains(&media)) {
        let lists = Lists::of(app, &open.papers.1, &media);
        open.media = lists.media.iter().map(|(i, _)| i.clone()).collect();
        let units = crate::canvas::rulers::general_lengths(app);
        on(dialogs, |p| p.set_sections(sections(&lists, units)));
        ctx.request_repaint();
    }
    // One of the printer's papers: Width and Height hold its size, which is what prints.
    let papers = &open.papers.1;
    if let Some(s) = on(dialogs, |p| {
        let fields = p.fields_mut();
        let paper = printer_paper(fields, papers)?;
        let size = (fields.number("width"), fields.number("height"));
        (size != (Some(paper.width), Some(paper.height))).then(|| {
            fields.set("width", paper.width);
            fields.set("height", paper.height);
            settings(fields)
        })
    })
    .flatten()
    {
        d.settings = s;
    }
    if open.mode == PrintMode::Print {
        let same = serde_json::from_value::<PrintSettings>(d.settings.clone())
            .ok()
            .is_some_and(|s| app.session.print_preset_settings(&open.preset) == Some(s));
        let held = same.then(|| open.preset.clone());
        let rows: Vec<PresetRow<String>> = std::iter::once(PresetRow::item(DEFAULT_PRESET.to_string(), tl!(DEFAULT_PRESET), 0))
            .chain(app.session.prefs.print_presets.iter().map(|p| PresetRow::item(p.name.clone(), p.name.clone(), 0)))
            .collect();
        on(dialogs, |p| p.set_presets(rows, held, vec![DEFAULT_PRESET.to_string()]));
    }
    if d.refresh {
        if open.discovery.is_none() {
            open.discovery = Some(discover(app));
        }
        announce(ctx, tl!("Finding printers. PDF File and Done are available."), Politeness::Polite);
    }
    if open.document.is_some_and(|document| app.session.active().is_none_or(|st| st.uid != document)) {
        let message = tl!("Return to the original drawing to print it");
        on(dialogs, |p| {
            p.set_sheet(None);
            p.set_message(Some(message.into()));
            if d.ok.is_some() {
                p.answer_ok(Err(message.into()));
            }
        });
        return true;
    }
    // The row was drawn this frame with the controls of the printer before: the next frame shows the new ones.
    if d.driver != open.driver {
        open.driver = d.driver;
        ctx.request_repaint();
    }
    let discovery_pending = open.discovery.is_some();
    if let Some(rx) = &open.discovery {
        let found = match rx.try_recv() {
            Ok(list) => Some(Some(list)),
            Err(mpsc::TryRecvError::Disconnected) => Some(None),
            Err(mpsc::TryRecvError::Empty) => None,
        };
        if let Some(list) = found {
            open.discovery = None;
            let (tx, rx) = mpsc::channel();
            // A discovery that stopped without a list leaves the default printer and PDF File.
            // The receiver is held by the dialog below, so the send cannot fail.
            let _ = tx.send(list.unwrap_or_else(|| listed(Vec::new(), true)));
            on(dialogs, |p| {
                p.listen(rx);
                p.state_mut().poll(ctx);
                let selected = match &p.state().settings.destination {
                    Destination::Printer(name) if name.is_empty() => tl!(DEFAULT_PRINTER).to_string(),
                    Destination::Printer(name) => name.clone(),
                    _ => tl!(PDF_FILE).to_string(),
                };
                let message = crate::i18n::fmt(tl!("Printers are ready. Selected printer: {printer}."), &[("printer", &selected)]);
                announce(ctx, message, Politeness::Polite);
            });
        }
    }
    if open.listed.as_ref() != Some(&d.printer) {
        list_printer_options(app, dialogs, open, &d.printer);
        if open.options_pending.as_ref() == Some(&d.printer) {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
    }
    if let Some(printer) = d.setup
        && let Err(e) = app.run("print.printerSetup", json!({ "printer": printer }))
    {
        app.status(e);
    }
    let doc = app.session.active().map_or((0, 0), |s| (s.uid, s.revision));
    let stamp = (d.settings.to_string(), doc);
    let changed = open.preview.as_ref().is_none_or(|(s, _)| *s != stamp);
    if changed {
        let r = app.session.execute("print.preview", &json!({ "settings": d.settings })).map_err(|e| e.to_string());
        open.preview = Some((stamp, Arc::new(r)));
    }
    let Some(pv) = open.preview.as_ref().map(|(_, p)| p.clone()) else { return true };
    let pv: &Result<Value, String> = &pv;
    let tiling = serde_json::from_value::<PrintScaling>(d.settings["scaling"].clone()).is_ok_and(PrintScaling::tiles);
    if let (Ok(v), false) = (pv, tiling)
        && let Some(sheet) = v["sheets"].as_array().and_then(|s| s.get(d.sheet.min(s.len().saturating_sub(1))))
    {
        for delta in drags(std::mem::take(&mut d.moves)) {
            on(dialogs, |p| move_placement(p.fields_mut(), sheet, delta));
        }
    }
    let has_doc = app.session.active().is_some();
    let sheet = pv.as_ref().ok().and_then(|v| print_sheet(app, open, v, d.sheet, &d.settings));
    let message = match pv {
        _ if sheet.is_some() => None,
        _ if !has_doc => Some(tl!("Open a document to preview its pages")),
        Ok(_) => Some(tl!("Nothing to print")),
        Err(_) => Some(tl!("Can't print these settings: see the Summary")),
    };
    on(dialogs, |p| {
        let pending = open.discovery.is_some() || p.state().discovering();
        p.set_sheet(sheet);
        discovery_valid(p, open.mode, pending);
        p.set_field("__discovery", pending.into());
        p.set_message(message.map(Into::into));
    });
    if changed {
        let inks = pv.as_ref().ok().and_then(|v| v.get("documentInks")).cloned().unwrap_or(Value::Null);
        let [pages, options, warnings] = summary_texts(pv, &d.settings, has_doc);
        on(dialogs, |p| {
            p.set_field("__summary.pages", pages.into());
            p.set_field("__summary.options", options.into());
            p.set_field("__summary.warnings", warnings.into());
            p.set_field("__inks", FieldValue::Json(inks));
            for (key, on) in bitmap_companions(&d.settings) {
                p.set_field(key, on.into());
            }
        });
    }
    // Physical printing waits until the dialog has applied the discovered list.
    if open.mode == PrintMode::Print
        && discovery_pending
        && d.ok.as_ref().is_some_and(|answer| {
            matches!(answer.finish, PrintFinish::Print) && matches!(&answer.settings.destination, Destination::Printer(name) if name != PDF_FILE)
        })
    {
        on(dialogs, HostedPrint::release_ok);
    } else if let Some(answer) = d.ok {
        let result = accept(app, open, &answer, &d.name);
        on(dialogs, |p| p.answer_ok(result.map_err(|e| crate::i18n::message(crate::i18n::current(), &e).into())));
    }
    true
}

/// List the driver options of `printer` ("" for PDF File: none) in the Printer Options section, and
/// take back the choices it doesn't have from the options it offers. Options it doesn't offer keep
/// their choices, for the printer they were made for (a preset's).
fn list_printer_options(app: &mut VectorcraftApp, dialogs: &WindowDialogs, open: &mut Open, printer: &str) {
    let offered = match (printer.is_empty() || printer == PDF_FILE, open.offered.get(printer)) {
        (true, _) => Vec::new(),
        (false, Some(known)) => known.clone(),
        (false, None) => {
            let fresh = open.options_pending.as_deref() != Some(printer);
            let read = app.services.print.as_mut().map(|s| s.poll_printer_options(printer, fresh));
            let read = match read {
                Some(crate::print::PrinterLookup::Pending) => {
                    if fresh {
                        open.listed = None;
                        open.options_pending = Some(printer.to_string());
                        on(dialogs, |p| p.set_field(OFFERED, FieldValue::Json(json!({"printer": printer, "pending": true}))));
                    }
                    return;
                }
                Some(crate::print::PrinterLookup::Ready(options)) => options,
                None => Vec::new(),
            };
            open.offered.insert(printer.to_string(), read.clone());
            read
        }
    };
    open.options_pending = None;
    open.listed = Some(printer.to_string());
    let list: Vec<Value> = offered.iter().map(crate::print::option_json).collect();
    on(dialogs, |p| {
        let mut chosen = match p.fields_mut().get(PRINTER_OPTIONS) {
            Some(FieldValue::Json(Value::Object(m))) => m.clone(),
            _ => Map::new(),
        };
        chosen.retain(|key, value| {
            offered
                .iter()
                .find(|o| o.key == *key)
                .is_none_or(|o| value.as_str().is_some_and(|v| v.is_empty() || o.choices.iter().any(|(c, _)| c == v)))
        });
        p.fields_mut().set(PRINTER_OPTIONS, FieldValue::Json(Value::Object(chosen)));
        p.set_field(OFFERED, FieldValue::Json(json!({ "printer": printer, "options": list })));
    });
}

/// The Printer Options section: a choice per driver option of the chosen printer (the pump lists them in
/// `__printerOptions`), under the driver's groups, each on the printer's own choice until another is picked.
fn printer_options_rows(ui: &mut egui::Ui, fields: &mut DialogFields, _: &mut craft::ui::patterns::form_dialogs::CustomContext) -> egui::Response {
    let listed = match fields.get(OFFERED) {
        Some(FieldValue::Json(v)) => v.clone(),
        _ => Value::Null,
    };
    let options = listed["options"].as_array().cloned().unwrap_or_default();
    if options.is_empty() {
        let text = if listed["pending"].as_bool() == Some(true) {
            tl!("Reading printer options…")
        } else if listed["printer"].as_str().is_none_or(str::is_empty) {
            tl!("Choose a printer to see its own options, such as the paper tray and the media type.")
        } else {
            tl!("This printer lists no options of its own here. Printer options are read from the printer's driver on macOS and Linux.")
        };
        return Text::new(text).shade(Shade::Muted).show(ui);
    }
    let mut chosen = match fields.get(PRINTER_OPTIONS) {
        Some(FieldValue::Json(Value::Object(m))) => m.clone(),
        _ => Map::new(),
    };
    let before = chosen.clone();
    // A full-width custom row is drawn in the form's `Row` (left to right): a `Stack` puts the options one under another.
    let response = Stack::new()
        .show(ui, |ui, _| {
            let mut group = "";
            for option in &options {
                let (Some(key), Some(label)) = (option["key"].as_str(), option["label"].as_str()) else { continue };
                let g = option["group"].as_str().unwrap_or_default();
                if g != group && !g.is_empty() {
                    Text::new(g.to_string()).shade(Shade::Muted).show(ui);
                }
                group = g;
                let choices = option["choices"].as_array().map(Vec::as_slice).unwrap_or_default();
                // The first entry, empty, leaves the option to the printer again (not sent with the job). An option
                // with an empty choice of its own, such as macOS's Auto Select tray, already has it.
                let own_default = choices.iter().any(|c| c["choice"].as_str() == Some(""));
                let entries: Vec<Entry<String>> = (!own_default)
                    .then(|| Entry::new(String::new(), tl!("Printer Default").to_string()))
                    .into_iter()
                    .chain(choices.iter().filter_map(|c| Some(Entry::new(c["choice"].as_str()?.to_string(), c["label"].as_str()?.to_string()))))
                    .collect();
                let current = chosen.get(key).and_then(Value::as_str).or(option["default"].as_str()).unwrap_or_default().to_string();
                let picked = Field::new(label.to_string())
                    .show(ui, |ui, _| {
                        Select::new(label.to_string(), Bind::given(current.clone()), &entries)
                            .id_salt(("printer-option", key))
                            .show(ui)
                            .events
                            .committed()
                            .cloned()
                    })
                    .inner
                    .flatten();
                if let Some(choice) = picked {
                    chosen.insert(key.to_string(), json!(choice));
                }
            }
        })
        .output;
    if chosen != before {
        fields.set(PRINTER_OPTIONS, FieldValue::Json(Value::Object(chosen)));
    }
    response
}

/// A preset the Print Preset row picked or named.
fn apply_preset_event(app: &mut VectorcraftApp, dialogs: &WindowDialogs, open: &mut Open, settings: &mut Value, event: NamedPresetEvent<String>) {
    match event {
        NamedPresetEvent::Apply(key) => {
            let loaded =
                app.session.print_preset_settings(&key).ok_or_else(|| format!("no print preset named `{key}`")).and_then(|set| fields_of(&set));
            match loaded {
                Ok(new) => {
                    if let Some(s) = on(dialogs, |p| {
                        for (k, v) in new.iter() {
                            p.fields_mut().set(k.to_string(), v.clone());
                        }
                        settings_of(p)
                    }) {
                        *settings = s;
                    }
                    open.preset = key;
                    // Its printer options are checked against the printer's again, as a changed printer's are.
                    open.listed = None;
                }
                Err(e) => app.status(e),
            }
        }
        NamedPresetEvent::Create { name, .. } => {
            // A printer's paper chosen this pass is saved at its size, which the dialog shows once the pump has run.
            let saved = on(dialogs, |p| settings_with_paper(p.fields(), &open.papers.1)).unwrap_or_else(|| settings.clone());
            match app.run("print.presets.save", json!({ "name": name, "preset": DEFAULT_PRESET, "settings": saved })) {
                Ok(r) => open.preset = r["name"].as_str().unwrap_or(&name).to_string(),
                Err(e) => app.status(e),
            }
        }
        // Rename and Delete are the Print Presets dialog's.
        _ => {}
    }
}

fn settings_of(p: &mut HostedPrint) -> Value {
    settings(p.fields_mut())
}

/// The committed moves of the preview's art, each as the paper points it moved by; a click that moved nothing is none.
fn drags(moves: EditEvents<egui::Pos2>) -> Vec<(f64, f64)> {
    moves
        .into_iter()
        // PLAN: assumed `EditEvents: IntoIterator`; a gesture folded into one `Set` is not matched here.
        .filter_map(|e| match e {
            EditEvent::Commit { before: Mixed::Same(from), after, .. } => Some((f64::from(after.x - from.x), f64::from(after.y - from.y))),
            _ => None,
        })
        .filter(|d| *d != (0.0, 0.0))
        .collect()
}

/// Print, or Done: keep the settings with the document (one undo step when they changed), then print them; settings
/// that can't print are refused, and the dialog stays open. The preset editor saves the preset under `name` instead.
fn accept(app: &mut VectorcraftApp, open: &Open, answer: &PrintAnswer, name: &str) -> Result<(), String> {
    // The answer holds the fields as they were when OK was pressed, which can be before the pump set a printer's
    // paper's size.
    let mut settings = settings_with_paper(&answer.fields, &open.papers.1);
    // The settings go over the saved ones key by key, so a driver option the dialog took back would come back from
    // them: it gets an empty choice instead, which leaves it to the printer.
    let saved: Vec<String> = match open.mode {
        PrintMode::PresetEditor if open.editing.is_empty() => vec![],
        PrintMode::PresetEditor => {
            app.session.print_preset_settings(&open.editing).map(|s| s.printer_options.into_keys().collect()).unwrap_or_default()
        }
        _ => app
            .session
            .active()
            .and_then(|d| d.doc.print_setup.as_ref())
            .and_then(|s| s.get(PRINTER_OPTIONS))
            .and_then(Value::as_object)
            .map(|o| o.keys().cloned().collect())
            .unwrap_or_default(),
    };
    clear_dropped(&mut settings, saved);
    if open.mode == PrintMode::PresetEditor {
        return save_preset(app, open, name, settings);
    }
    let (printer, to_file) = match &answer.settings.destination {
        Destination::Printer(name) if name != PDF_FILE => (name.as_str(), false),
        _ => ("", true),
    };
    let direct_pdf = answer.fields.bool("directPdf").unwrap_or(false);
    let applies_paper = !to_file && !direct_pdf && app.services.print.as_ref().is_some_and(|s| s.applies_paper());
    if matches!(answer.finish, PrintFinish::Print) && applies_paper && (open.papers_pending || open.papers.0 != printer) {
        return Err("The printer's paper sizes are still loading; try Print again in a moment.".into());
    }
    if matches!(answer.finish, PrintFinish::Print) && !to_file && open.options_pending.as_deref() == Some(printer) {
        return Err("The printer's options are still loading; try Print again in a moment.".into());
    }
    // Laid out first, so a bad range or overlap is refused before anything is kept.
    app.session.execute("print.preview", &json!({ "settings": settings })).map_err(|e| e.to_string())?;
    app.run("print.setup", json!({ "settings": settings }))?;
    match answer.finish {
        PrintFinish::Print => {
            let mut job = json!({ "settings": settings, "printer": printer, "toFile": to_file, "directPdf": direct_pdf });
            // `paper` is left out when there is none: `file.print` refuses a null one.
            if applies_paper && let Some(paper) = driver_paper_key(&answer.fields, &open.papers.1) {
                job["paper"] = json!(paper);
            }
            crate::print::run(app, &job).map(|_| ())
        }
        // Done only keeps the settings.
        _ => Ok(()),
    }
}

/// Gives each driver option in `saved` that `settings` leaves out an empty choice.
fn clear_dropped(settings: &mut Value, saved: Vec<String>) {
    let Some(out) = settings.as_object_mut() else { return };
    for key in saved {
        if let Some(chosen) = out.entry(PRINTER_OPTIONS).or_insert_with(|| json!({})).as_object_mut() {
            chosen.entry(key).or_insert_with(|| json!(""));
        }
    }
}

/// Save Preset (the preset editor's OK): `print.presets.save`, then back to Edit → Print Presets on it.
fn save_preset(app: &mut VectorcraftApp, open: &Open, name: &str, settings: Value) -> Result<(), String> {
    if let Some(why) = refusal(&taken_names(app), &open.editing, name) {
        return Err(why);
    }
    let p = if open.editing.is_empty() {
        json!({ "name": name, "preset": DEFAULT_PRESET, "settings": settings })
    } else {
        json!({ "name": open.editing, "newName": name, "settings": settings })
    };
    let r = app.run("print.presets.save", p)?;
    super::print_presets::open(app, r["name"].as_str());
    Ok(())
}

/// A `[x0, y0, x1, y1]` array as a rectangle.
fn rect_of(v: &Value) -> Option<DRect> {
    let n = |i: usize| v.get(i).and_then(Value::as_f64);
    Some(DRect::new(n(0)?, n(1)?, n(2)?, n(3)?))
}

fn egui_rect(r: &DRect) -> egui::Rect {
    egui::Rect::from_min_max(egui::pos2(r.x0 as f32, r.y0 as f32), egui::pos2(r.x1 as f32, r.y1 as f32))
}

/// The sheet the preview shows: sheet `index` (clamped to the pages there are) of the `print.preview` reply `pv`.
fn print_sheet(app: &mut VectorcraftApp, open: &mut Open, pv: &Value, index: usize, settings: &Value) -> Option<PrintSheet> {
    let sheets = pv["sheets"].as_array()?;
    let sheet = sheets.get(index.min(sheets.len().checked_sub(1)?))?;
    let paper = egui::vec2(sheet["width"].as_f64().unwrap_or(0.0) as f32, sheet["height"].as_f64().unwrap_or(0.0) as f32);
    if !(paper.x.is_finite() && paper.y.is_finite() && paper.x > 0.0 && paper.y > 0.0) {
        return None;
    }
    let coeffs: Vec<f64> = sheet["transform"].as_array()?.iter().filter_map(Value::as_f64).collect();
    let [a, b, c, d, e, f] = <[f64; 6]>::try_from(coeffs).ok()?;
    let area = rect_of(&sheet["area"])?;
    let at = |x: f64, y: f64| egui::pos2((a * x + c * y + e) as f32, (b * x + d * y + f) as f32);
    let image = egui::Rect::from_points(&[at(area.x0, area.y0), at(area.x1, area.y0), at(area.x1, area.y1), at(area.x0, area.y1)]);
    let layers = serde_json::from_value::<PrintLayers>(settings["printLayers"].clone()).unwrap_or(PrintLayers::VisiblePrintable);
    let texture = art_texture(app, open, layers, area)?;
    // With copies per sheet, `copies` holds each copy's artboard on the page.
    let copies: Vec<egui::Rect> =
        sheet["copies"].as_array().map(|a| a.iter().filter_map(rect_of).map(|r| egui_rect(&r)).collect()).unwrap_or_default();
    let count = copies.len().max(1);
    let outlines = if copies.is_empty() { rect_of(&sheet["trim"]).map(|r| egui_rect(&r)).into_iter().collect() } else { copies };
    let mut what = vec![];
    match sheet["artboard"].as_u64() {
        Some(a) => what.push(crate::i18n::fmt(tl!("Artboard {number}"), &[("number", &(a + 1).to_string())])),
        None => what.push(tl!("All the art").into()),
    }
    if let Some(tile) = sheet["tile"].as_u64() {
        what.push(crate::i18n::fmt(tl!("tile {number}"), &[("number", &tile.to_string())]));
    }
    if let Some(ink) = sheet["ink"].as_str() {
        what.push(ink.to_string());
    }
    let unit = app.session.general_unit();
    let scale = sheet["scale"].as_array().map(|s| s.iter().filter_map(Value::as_f64).collect::<Vec<_>>()).unwrap_or_default();
    let scale = match scale.as_slice() {
        [w, h] if (w - h).abs() < 1e-6 => format!("{}%", round2(*w)),
        [w, h] => format!("{}% × {}%", round2(*w), round2(*h)),
        _ => String::new(),
    };
    let size = format!("{} × {}", unit.number(f64::from(paper.x)), unit.format(f64::from(paper.y)));
    let readout = format!("{}\n{size} · {scale}", what.join(" · "));
    let mut out = PrintSheet::new(paper, image, egui::load::SizedTexture::new(texture.id(), texture.size_vec2()), readout.into())
        .count(count)
        .outlines(outlines);
    // The imageable area inside the device's margin.
    let margin = settings["margin"].as_f64().unwrap_or(0.0) as f32;
    if margin > 0.5 {
        out = out.printable(egui::Rect::from_min_max(egui::pos2(margin, margin), egui::pos2(paper.x - margin, paper.y - margin)));
    }
    Some(out)
}

/// Move the placement so the art of `sheet` moves `(dx, dy)` points on the page: the move turned
/// back onto the paper (the page may be turned or mirrored), at the art's scale.
pub(super) fn move_placement(fields: &mut DialogFields, sheet: &Value, (dx, dy): (f64, f64)) {
    let n = |k: &str, i: usize| sheet[k].get(i).and_then(Value::as_f64);
    let (Some(a), Some(b), Some(c), Some(e)) = (n("transform", 0), n("transform", 1), n("transform", 2), n("transform", 3)) else { return };
    let (Some(sx), Some(sy)) = (n("scale", 0), n("scale", 1)) else { return };
    let (sx, sy) = (sx / 100.0, sy / 100.0);
    if !(sx > 0.0 && sy > 0.0) {
        return;
    }
    // The transform's linear part is the page's turn times the scale, and the turn's inverse is
    // its transpose: the columns over the scale.
    let (px, py) = ((a * dx + b * dy) / sx, (c * dx + e * dy) / sy);
    let num = |fields: &DialogFields, k: &str| fields.number(k).unwrap_or(0.0);
    if fields.bool(PLACED) == Some(true) {
        // Pages the Print Tiling tool placed: their corner moves the other way over the art.
        let x = num(fields, "tileOrigin.x") - px / sx;
        let y = num(fields, "tileOrigin.y") - py / sy;
        fields.set("tileOrigin.x", round2(x));
        fields.set("tileOrigin.y", round2(y));
        return;
    }
    let x = num(fields, "placement.x") + px;
    let y = num(fields, "placement.y") + py;
    fields.set("placement.x", round2(x));
    fields.set("placement.y", round2(y));
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// The art of `area` as it prints (only the layers that print); kept until the document, the layers or the area change.
fn art_texture(app: &mut VectorcraftApp, open: &mut Open, layers: PrintLayers, area: DRect) -> Option<egui::TextureHandle> {
    let st = app.session.active()?;
    let key: ArtKey = (st.uid, st.revision, layers, [area.x0, area.y0, area.x1, area.y1].map(f64::to_bits), ART_PX as u32);
    if let Some((k, tex)) = &open.art
        && *k == key
    {
        return Some(tex.clone());
    }
    // The artboards' background colors print behind the art.
    let mut doc = st.doc.with_artboard_fills(0..st.doc.artboards.len()).unwrap_or_else(|| (*st.doc).clone());
    vectorcraft_pdf::keep_layers(&mut doc.layers, layers);
    let image = graphics::region_image(&doc, area, ART_PX as u32);
    let ctx = app.ui_ctx.clone()?;
    let tex = ctx.load_texture("print-preview-art", image, egui::TextureOptions::LINEAR);
    open.art = Some((key, tex.clone()));
    Some(tex)
}

// ---------- sections ----------

/// A select over the choices of `T`.
fn pick<T: Choice>(key: &str, label: &'static str) -> Param {
    Param::new(key, label, ParamKind::choice(T::IDS.iter().zip(T::LABELS).map(|(i, l)| (i.to_string(), tl!(*l).into())).collect(), None))
}

fn flag(key: &str, label: &'static str) -> Param {
    Param::new(key, label, ParamKind::bool(false))
}

fn note(key: &str, text: &'static str) -> Param {
    Param::read_only_text(key, "", text).full_width()
}

/// A length stored in points and shown in `units` (the document's General unit).
fn length(key: &str, label: &'static str, units: LengthUnits) -> Param {
    Param::number(key, label, 0.0, 1.0, 2).length(units)
}

/// The ids of the scalings that tile (`tiles`), or that don't.
fn scaling_ids(tiles: bool) -> Vec<&'static str> {
    // PLAN: assumed `PrintScaling::ALL`.
    PrintScaling::ALL.iter().filter(|s| s.tiles() == tiles).map(|s| s.id()).collect()
}

/// Set by the pump while Print as Bitmap is on for composite output: Advanced › Resolution takes input.
const BITMAP_ON: &str = "__bitmap.on";
/// Set by the pump while `advanced.bitmapResolution` is 0: the note on the raster effects resolution shows.
const BITMAP_AT_DOCUMENT: &str = "__bitmap.atDocument";

/// The values of [`BITMAP_ON`] and [`BITMAP_AT_DOCUMENT`] for the print settings `settings`.
fn bitmap_companions(settings: &Value) -> [(&'static str, bool); 2] {
    let composite = settings["output"]["mode"].as_str() != Some(OutputMode::Separations.id());
    let on = composite && settings["advanced"]["printAsBitmap"].as_bool() == Some(true);
    // 0, the default, leaves the resolution to the document.
    let at_document = settings["advanced"]["bitmapResolution"].as_f64().is_none_or(|ppi| ppi == 0.0);
    [(BITMAP_ON, on), (BITMAP_AT_DOCUMENT, at_document)]
}

/// A summary line that the pump fills (`key` is a `__` companion of the fields), selectable and named `label`.
fn shown(key: &'static str, label: &'static str) -> Param {
    Param::custom(key, "", move |ui, fields, _| SelectableText::new(label, fields.text(key).unwrap_or_default()).multiline().show(ui))
}

/// The sections of the dialog, with the rows of each; its lengths show in `units`.
fn sections(lists: &Lists, units: LengthUnits) -> Vec<PrintSection> {
    let tiles = scaling_ids(true);
    let flat = scaling_ids(false);
    let separations = OutputMode::Separations.id();
    let composite: Vec<&str> = OutputMode::IDS.iter().copied().filter(|i| *i != separations).collect();
    let scaling_on: Vec<&str> = tiles.iter().copied().chain([PrintScaling::Custom.id()]).collect();
    let counts: Vec<i64> = (2..=i64::from(vectorcraft_pdf::MAX_COPIES)).collect();
    let media = if lists.media.is_empty() { own_media() } else { lists.media.clone() };
    let artboards = vec![
        (PrintArtboards::All.id().to_string(), tl!("All").into()),
        (PrintArtboards::Range.id().to_string(), tl!("Range:").into()),
        (PrintArtboards::Ignore.id().to_string(), tl!("Ignore Artboards (all the art as one page)").into()),
    ];
    let general = vec![
        Param::new("copies", tl!("Copies:"), ParamKind::int(Some(1), Some(i64::from(vectorcraft_pdf::MAX_COPIES)), 1)),
        flag("collate", tl!("Collate")).enabled_when_in("copies", counts),
        flag("reverse", tl!("Reverse Order")),
        Param::new("artboards", tl!("Artboards"), ParamKind::radio(artboards, None)),
        Param::new("range", tl!("Range:"), ParamKind::text(""))
            .hint("1-3, 5")
            .enabled_when("artboards", PrintArtboards::Range.id())
            .under_option(PrintArtboards::Range.id()),
        flag("skipBlank", tl!("Skip Blank Artboards")).enabled_when_in("artboards", [PrintArtboards::All.id(), PrintArtboards::Range.id()]),
        Param::section(tl!("Media")),
        Param::new("media", tl!("Size:"), ParamKind::choice(media.into_iter().map(|(i, l)| (i, l.into())).collect(), None)),
        length("width", tl!("Width:"), units).enabled_when("media", "custom"),
        length("height", tl!("Height:"), units).enabled_when("media", "custom"),
        Param::section(tl!("Orientation")),
        flag("autoRotate", tl!("Auto-Rotate (turn the paper to each artboard)")),
        pick::<Orientation>("orientation", tl!("Orientation:")).enabled_when("autoRotate", false),
        flag("transverse", tl!("Transverse (the page a quarter turn on the paper)")),
        Param::section(tl!("Options")),
        pick::<PrintLayers>("printLayers", tl!("Print Layers:")),
        Param::custom("placement.origin", tl!("Placement:"), |ui, fields, _| {
            let at = fields.text("placement.origin").and_then(|id| Origin::ALL.iter().position(|o| o.id() == id)).unwrap_or(4);
            let mut anchor = ANCHORS.get(at).copied();
            let out = ReferencePoint::new(tl!("Placement"), Bind::bound(&mut anchor)).look(ReferencePointLook::Squares).show(ui);
            if let Some(i) = anchor.and_then(|a| ANCHORS.iter().position(|x| *x == a)).filter(|i| *i != at)
                && let Some(o) = Origin::ALL.get(i)
            {
                fields.set("placement.origin", o.id().to_string());
            }
            out.response
        })
        .enabled_when_in("scaling", flat.clone()),
        length("placement.x", "X:", units).enabled_when_in("scaling", flat.clone()),
        length("placement.y", "Y:", units).enabled_when_in("scaling", flat.clone()),
        flag(PLACED, tl!("The Print Tiling tool placed the pages (uncheck to place them with the placement again)")).visible_when(PLACED, true),
        length("tileOrigin.x", "X:", units).visible_when(PLACED, true),
        length("tileOrigin.y", "Y:", units).visible_when(PLACED, true),
        pick::<PrintScaling>("scaling", tl!("Scaling:")),
        Param::custom("scale", tl!("Scale:"), |ui, fields, _| {
            let mut parts = [Mixed::Same(fields.number("scale.width")), Mixed::Same(fields.number("scale.height"))];
            let mut linked = fields.bool("scale.linked").unwrap_or(false);
            let out = LinkedFields::<2>::new(tl!("Scale"), Bind::bound(&mut parts), Bind::bound(&mut linked))
                .mode(LinkMode::Equal)
                .range(1.0..=1000.0)
                .show(ui);
            for (key, part) in ["scale.width", "scale.height"].into_iter().zip(parts) {
                if let Mixed::Same(Some(v)) = part
                    && fields.number(key) != Some(v)
                {
                    fields.set(key, v);
                }
            }
            if fields.bool("scale.linked").unwrap_or(false) != linked {
                fields.set("scale.linked", linked);
            }
            out.edit.response
        })
        // A value set from outside: `scale` as `{width?, height?, linked?}`, or one of its parts.
        .on_set(|fields: &mut DialogFields, key: &str, value: Value| {
            let incoming = match (key.strip_prefix("scale."), value) {
                (None, Value::Object(parts)) => parts,
                (Some(part), value) => Map::from_iter([(part.to_string(), value)]),
                (None, _) => return Err("Scale takes {width, height, linked}".to_string()),
            };
            let current: Map<String, Value> = ["width", "height", "linked"]
                .into_iter()
                .filter_map(|k| {
                    let key = format!("scale.{k}");
                    let v = if k == "linked" { fields.bool(&key).map(Value::from) } else { fields.number(&key).map(Value::from) };
                    v.map(|v| (k.to_string(), v))
                })
                .collect();
            for (k, v) in merge_scale(&current, &incoming) {
                match v {
                    Value::Bool(b) => fields.set(format!("scale.{k}"), b),
                    Value::Number(n) => fields.set(format!("scale.{k}"), n.as_f64().unwrap_or(100.0)),
                    _ => {}
                }
            }
            Ok(())
        })
        .enabled_when_in("scaling", scaling_on),
        length("overlap", tl!("Overlap:"), units).enabled_when_in("scaling", tiles.clone()),
        Param::new("tileRange", tl!("Tile Range:"), ParamKind::text("")).enabled_when_in("scaling", tiles.clone()),
        note("tilesNote", tl!("Tiles are numbered across, then down; leave the range empty for every tile.")).visible_when_in("scaling", tiles),
        flag("copiesPerSheet", tl!("Copies per Sheet (as many as fit, in a grid)")).enabled_when_in("scaling", flat),
        length("gutter", tl!("Gutter:"), units).enabled_when("copiesPerSheet", true),
    ];
    let marks = marks_and_bleed(units);
    let output = vec![
        pick::<OutputMode>("output.mode", tl!("Mode:")),
        pick::<Emulsion>("output.emulsion", tl!("Emulsion:")),
        pick::<PrintImage>("output.image", tl!("Image:")),
        flag("output.spotsToProcess", tl!("Convert All Spot Colors to Process")).enabled_when("output.mode", separations),
        flag("output.overprintBlack", tl!("Overprint Black")).enabled_when("output.mode", separations),
        Param::section(tl!("Document Ink Options")),
        Param::custom("output.inks", "", ink_table),
    ];
    let graphics = vec![
        Param::section(tl!("Paths")),
        flag("graphics.autoFlatness", tl!("Automatic flatness")),
        Param::number("graphics.flatness", tl!("Flatness:"), 1.0, 0.1, 1)
            .bounds(Some(0.2), Some(100.0))
            .tooltip(tl!("0.2 (quality) to 100 (speed)"))
            .enabled_when("graphics.autoFlatness", false),
        Param::section(tl!("Fonts")),
        pick::<FontDownload>("graphics.fonts", tl!("Download:")),
    ];
    let profiles: Vec<(String, _)> =
        std::iter::once((String::new(), tl!(SAME_AS_SOURCE).into())).chain(lists.profiles.iter().map(|p| (p.clone(), p.clone().into()))).collect();
    let intents = Intent::ALL
        .iter()
        .map(|i| (serde_json::to_value(i).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default(), intent_label(*i).into()))
        .collect();
    let color = vec![
        Param::new("color.profile", tl!("Printer profile:"), ParamKind::choice(profiles, None)),
        note("profileNote", tl!("Composite colours are converted to it; separations separate with it when it is a CMYK profile.")),
        Param::new("color.intent", tl!("Rendering intent:"), ParamKind::choice(intents, None)),
        note("intentNote", tl!("How colours outside the press's gamut are separated.")),
        flag("color.preserveNumbers", tl!("Preserve CMYK Numbers")),
        note("preserveNote", tl!("CMYK colours print with their own values; off, they go through the colour settings too.")),
    ];
    let flatteners: Vec<(String, _)> = std::iter::once((String::new(), tl!(KEEP_TRANSPARENCY).into()))
        .chain(lists.flatteners.iter().map(|p| (p.clone(), p.clone().into())))
        .collect();
    let advanced = vec![
        Param::section(tl!("Printer")),
        length("margin", tl!("Unprintable margin:"), units),
        note("marginNote", tl!("The edge of the paper the printer can't reach: the art goes inside it, and the preview shows it dashed.")),
        flag("advanced.printAsBitmap", tl!("Print as Bitmap")).enabled_when_in("output.mode", composite.clone()),
        Param::number("advanced.bitmapResolution", tl!("Resolution:"), 0.0, 1.0, 0)
            .bounds(Some(0.0), Some(vectorcraft_pdf::MAX_BITMAP_RESOLUTION))
            .unit(UnitKind::PixelsPerInch)
            .enabled_when(BITMAP_ON, true),
        note("bitmapNote", tl!("Each page prints as one image, at the document's raster effects resolution.")).visible_when(BITMAP_AT_DOCUMENT, true),
        Param::section(tl!("Overprint and Transparency Flattener Options")),
        pick::<PrintOverprints>("advanced.overprints", tl!("Overprints:")).enabled_when_in("output.mode", composite),
        Param::new("advanced.flattenerPreset", tl!("Preset:"), ParamKind::choice(flatteners, None)),
        note(
            "flattenerNote",
            tl!(
                "Simulate prints overprints as Overprint Preview shows them; separations always keep them. A preset flattens transparency before printing (PostScript files always flatten it)."
            ),
        ),
    ];
    let printer = vec![
        Param::custom(PRINTER_OPTIONS, "", printer_options_rows)
            .opens_with(FieldValue::Json(json!({})))
            .full_width()
            // Set from outside: keyword → choice, as the settings keep them.
            .on_set(|fields: &mut DialogFields, key: &str, value: Value| match value {
                Value::Object(o) if o.values().all(Value::is_string) => {
                    fields.set(key, FieldValue::Json(Value::Object(o)));
                    Ok(())
                }
                _ => Err("Printer options take {keyword: choice}, such as {\"InputSlot\": \"Tray2\"}".to_string()),
            }),
        note(
            "printerOptionsNote",
            tl!("The printer's driver applies these with the job. Presets keep them; a printer that doesn't offer an option prints without it."),
        ),
    ];
    let summary = vec![
        Param::section(tl!("Pages")),
        shown("__summary.pages", tl!("Pages")),
        Param::section(tl!("Options")),
        shown("__summary.options", tl!("Options")),
        Param::section(tl!("Warnings")),
        shown("__summary.warnings", tl!("Warnings")),
    ];
    [general, marks, output, graphics, color, advanced, printer, summary]
        .into_iter()
        .zip(SECTIONS)
        .map(|(params, title)| PrintSection::new(tl!(title), params))
        .collect()
}

/// The Marks and Bleed rows, their lengths shown in `units`: no link between the bleed sides.
fn marks_and_bleed(units: LengthUnits) -> Vec<Param> {
    // PLAN: the marks' option rows follow the Save PDF dialog's `marks_and_bleeds` (export-w17 deletes it): the kinds, the weights and the bleed.
    let weights: Vec<(String, _)> = [0.125, 0.25, 0.5, 0.75, 1.0].iter().map(|w| (w.to_string(), format!("{w} pt").into())).collect();
    vec![
        Param::section(tl!("Marks")),
        flag("marks.trim", tl!("Trim Marks")),
        flag("marks.registration", tl!("Registration Marks")),
        flag("marks.colorBars", tl!("Color Bars")),
        flag("marks.pageInfo", tl!("Page Information")),
        pick::<vectorcraft_pdf::MarkKind>("marks.kind", tl!("Printer's Marks Type:")),
        Param::new("marks.weight", tl!("Trim Mark Weight:"), ParamKind::choice(weights, None)),
        length("marks.offset", tl!("Offset:"), units),
        Param::section(tl!("Bleeds")),
        flag("bleed.useDocument", tl!("Use document bleed settings")),
        length("bleed.top", tl!("Top:"), units).enabled_when("bleed.useDocument", false),
        length("bleed.bottom", tl!("Bottom:"), units).enabled_when("bleed.useDocument", false),
        length("bleed.left", tl!("Left:"), units).enabled_when("bleed.useDocument", false),
        length("bleed.right", tl!("Right:"), units).enabled_when("bleed.useDocument", false),
    ]
}

/// The Document Ink table: every ink of the document (the pump writes them into `__inks` from the preview), the spot
/// inks printing as process included. Nothing but a note unless the output is separations and there are inks.
fn ink_table(ui: &mut egui::Ui, fields: &mut DialogFields, _: &mut craft::ui::patterns::form_dialogs::CustomContext) -> egui::Response {
    let inks = match fields.get("__inks") {
        Some(FieldValue::Json(v)) => v.as_array().cloned().unwrap_or_default(),
        _ => Vec::new(),
    };
    if fields.text("output.mode") != Some(OutputMode::Separations.id()) || inks.is_empty() {
        return Text::new(tl!("Separations list the document's inks here: one page per ink that prints.")).shade(Shade::Muted).show(ui);
    }
    let all_spots = fields.bool("output.spotsToProcess") == Some(true);
    ui.scope(|ui| {
        Grid::new(&[ColumnWidth::Content; 5]).show(ui, |ui, _| {
            for head in [tl!("Print"), "", tl!("Ink"), tl!("Frequency"), tl!("Angle")] {
                if head.is_empty() {
                    empty_cell(ui);
                } else {
                    Text::new(head).shade(Shade::Muted).show(ui);
                }
            }
            for ink in &inks {
                let name = ink["name"].as_str().unwrap_or_default();
                let spot = ink["spot"] == true;
                // A spot ink printing as process has no plate: its plate options wait for it to print as a spot ink again.
                let process = ink["convertToProcess"] == true;
                // The row's label names the box, which the Ink column beside it shows.
                let on = ink["print"].as_bool().unwrap_or(true);
                let mut print = on;
                Checkbox::new(Bind::bound(&mut print)).label(name.to_string()).enabled(!process).id_salt(("print-ink", name)).show(ui);
                if print != on {
                    set_ink(fields, name, "print", json!(print));
                }
                match spot.then(|| ink_kind_button(ui, name, process, !all_spots)) {
                    Some(Some(on)) => set_ink(fields, name, "convertToProcess", json!(on)),
                    Some(None) => {}
                    None => empty_cell(ui),
                }
                Text::new(if spot { format!("{name} ({})", tl!("spot")) } else { name.to_string() }).show(ui);
                for (k, heading, unit) in [("frequency", tl!("Frequency"), tl!("lpi")), ("angle", tl!("Angle"), "°")] {
                    let v = ink[k].as_f64().unwrap_or(0.0);
                    let typed = NumberField::new(format!("{heading} {name}"), Bind::given(Some(v)))
                        .unit(unit)
                        .fixed_decimals(2)
                        .enabled(!process)
                        .id_salt(("print-ink", name, k))
                        .show(ui);
                    if let Some(Some(x)) = typed.edit.events.landed() {
                        set_ink(fields, name, k, json!(x));
                    }
                }
            }
        });
        Text::new(tl!("Frequencies and angles are the output device's to apply.")).shade(Shade::Muted).show(ui);
    })
    .response
}

/// The icon before spot ink `name`'s name: the spot icon while it prints as a spot ink, the four process inks while it
/// prints as process (`process`). A click switches it; dimmed (`enabled` off) while Convert All Spot Colors to Process
/// converts every spot ink. Whether it prints as process after a click.
fn ink_kind_button(ui: &mut egui::Ui, name: &str, process: bool, enabled: bool) -> Option<bool> {
    let label = if process {
        crate::i18n::fmt(tl!("Keep {name} as spot"), &[("name", name)])
    } else {
        crate::i18n::fmt(tl!("Convert {name} to process"), &[("name", name)])
    };
    ToggleButton::new(label, Bind::given(process))
        .icon(IconSpec::svg(IconId::new("dc-swatch-spot")))
        .on_icon(crate::panels::swatches::cmyk_glyph())
        .icon_only()
        .enabled(enabled)
        .id_salt(("print-ink-kind", name))
        .show(ui)
        .value()
        .copied()
}

/// Set option `key` of ink `name` in `output.inks` (the ink gets its own entry the first time).
fn set_ink(fields: &mut DialogFields, name: &str, key: &str, value: Value) {
    let mut inks = match fields.get("output.inks") {
        Some(FieldValue::Json(Value::Array(a))) => a.clone(),
        _ => Vec::new(),
    };
    match inks.iter_mut().find(|i| i["name"] == name) {
        Some(ink) => ink[key] = value,
        None => {
            let mut ink = json!({ "name": name, "print": true });
            ink[key] = value;
            inks.push(ink);
        }
    }
    fields.set("output.inks", FieldValue::Json(Value::Array(inks)));
}

/// The Scale object after a value was set from outside (`ui.dialog.set`), from the one it was: an object with W and H
/// apart and no `linked` turns the link off; a missing or `null` W, H or `linked` keeps the current value; with the
/// link on, a changed W (or H) gives its value to the other; both changed apart while linked is kept as sent, for
/// `print.preview` to refuse.
fn merge_scale(current: &Map<String, Value>, incoming: &Map<String, Value>) -> Map<String, Value> {
    let num = |m: &Map<String, Value>, k: &str| m.get(k).and_then(Value::as_f64);
    let mut out = current.clone();
    for k in ["width", "height", "linked"] {
        if let Some(v) = incoming.get(k).filter(|v| !v.is_null()) {
            out.insert(k.into(), v.clone());
        }
    }
    if incoming.get("linked").is_none() && num(incoming, "width").zip(num(incoming, "height")).is_some_and(|(w, h)| w != h) {
        out.insert("linked".into(), json!(false));
    }
    let (w, h) = (num(&out, "width"), num(&out, "height"));
    if out.get("linked") == Some(&json!(true)) && w != h {
        let (w_moved, h_moved) = (w != num(current, "width"), h != num(current, "height"));
        if w.is_none() || (!w_moved && h_moved) {
            if let Some(h) = h {
                out.insert("width".into(), json!(h));
            }
        } else if !(w_moved && h_moved)
            && let Some(w) = w
        {
            out.insert("height".into(), json!(w));
        } else if let (false, Some(w)) = (h_moved, w) {
            out.insert("height".into(), json!(w));
        }
    }
    out
}

/// The section an option is set in, and whether its first key is the section's own object
/// (`output.mode` → Output › Mode).
pub(super) fn section_of(option: &str) -> (usize, bool) {
    match option.split('.').next().unwrap_or_default() {
        "marks" | "bleed" => (1, false),
        "output" => (2, true),
        "graphics" => (3, true),
        "color" => (4, true),
        "margin" => (5, false),
        "advanced" => (5, true),
        "printerOptions" => (6, true),
        _ => (0, false),
    }
}

/// `output.mode` → "Output › Mode", `placement.x` → "General › Placement › X".
pub(super) fn option_label(option: &str) -> String {
    let (section, own) = section_of(option);
    let keys = option.split('.').skip(usize::from(own)).map(|k| form::humanize(k).trim_end_matches(':').to_string());
    std::iter::once(SECTIONS.get(section).copied().unwrap_or_default().to_string()).chain(keys).collect::<Vec<_>>().join(" › ")
}

/// Changed options (`{option, value}`) with their choices as the dialog names them, in the UI
/// language (`tileFull` → "Tile Full Pages").
pub(super) fn labelled(changed: &mut [Value]) {
    fn label<T: Choice>(id: &str) -> Option<&'static str> {
        T::IDS.iter().position(|i| *i == id).and_then(|i| T::LABELS.get(i)).map(|l| tl!(*l))
    }
    for c in changed {
        let Some(id) = c["value"].as_str() else { continue };
        let named = match c["option"].as_str().unwrap_or_default() {
            "artboards" => label::<PrintArtboards>(id),
            "media" => label::<Media>(id),
            "orientation" => label::<Orientation>(id),
            "printLayers" => label::<PrintLayers>(id),
            "placement.origin" => label::<Origin>(id),
            "scaling" => label::<PrintScaling>(id),
            "marks.kind" => label::<vectorcraft_pdf::MarkKind>(id),
            "output.mode" => label::<OutputMode>(id),
            "output.emulsion" => label::<Emulsion>(id),
            "output.image" => label::<PrintImage>(id),
            "graphics.fonts" => label::<FontDownload>(id),
            "advanced.overprints" => label::<PrintOverprints>(id),
            "color.intent" => serde_json::from_value::<Intent>(c["value"].clone()).ok().map(intent_label),
            _ => None,
        };
        if let Some(l) = named {
            c["value"] = json!(l);
        }
    }
}

/// A line per changed option (`{option, value}`, after [`labelled`]): "Section › Option: value".
pub(super) fn changed_lines(changed: &[Value]) -> Vec<String> {
    changed
        .iter()
        .map(|c| {
            let value = match &c["value"] {
                Value::Bool(b) => if *b { tl!("On") } else { tl!("Off") }.to_string(),
                Value::String(s) => s.clone(),
                Value::Object(m) => m.iter().map(|(k, v)| format!("{k} {}", v.as_str().unwrap_or_default())).collect::<Vec<_>>().join(", "),
                other => other.to_string(),
            };
            format!("{} {value}", crate::i18n::colon(&option_label(c["option"].as_str().unwrap_or_default())))
        })
        .collect()
}

/// The Summary's pages, options and warnings texts for the preview `pv` of `settings`.
fn summary_texts(pv: &Result<Value, String>, settings: &Value, has_doc: bool) -> [String; 3] {
    let lang = crate::i18n::current();
    let warn = |w: &str| format!("⚠ {}", crate::i18n::message(lang, w));
    let pages = match pv {
        Ok(v) => {
            let per_copy = v["sheets"].as_array().map_or(0, Vec::len);
            crate::i18n::fmt(tl!("{pages} in all, {count} per copy"), &[("pages", &v["pages"].to_string()), ("count", &per_copy.to_string())])
        }
        // A preset edited without a document has no pages to count.
        Err(_) if !has_doc => String::new(),
        Err(e) => warn(e),
    };
    let mut changed = vec![];
    vectorcraft_engine::cmd::fileio::pdf::changed("", settings, &DEFAULTS, &mut changed);
    changed.sort_by_key(|c| section_of(c["option"].as_str().unwrap_or_default()).0);
    labelled(&mut changed);
    let options = if changed.is_empty() { tl!("Every option is at its default.").to_string() } else { changed_lines(&changed).join("\n") };
    let warnings = match pv {
        Ok(v) => {
            let lines: Vec<String> = v["warnings"].as_array().into_iter().flatten().filter_map(Value::as_str).map(warn).collect();
            if lines.is_empty() { tl!("None.").to_string() } else { lines.join("\n") }
        }
        Err(_) => String::new(),
    };
    [pages, options, warnings]
}
