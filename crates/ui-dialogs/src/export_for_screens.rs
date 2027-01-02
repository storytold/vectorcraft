//! File → Export → Export for Screens: on the left the Artboards and
//! Assets tabs (thumbnails with checkboxes, in a grid or a list), Clear Selection and file naming;
//! on the right Select (All, a range or Full Document, Include Bleed, Include Artboard Fill), the destination (folder
//! picker, Export to the Document's Folder, Open Location after Export, Create Sub-folders by scale or by format; the
//! web downloads instead), Export PDFs As (one file of every artboard or a file each), and the format rows
//! ([`screen_formats::rows`]: scale, suffix, format, the iOS and Android rows, the format presets
//! and Format Settings); below, More Options, how many items are selected and how many files the export writes.
//! It opens on the settings the document last exported with, and for those the document doesn't have on the ones the
//! window was last accepted with, which the preferences keep (`Prefs::last_screen_export`; not the chosen artboards or
//! assets), except that while the Artboard tool is in use the artboards it has selected are the ones chosen. The tab,
//! the view and Export to the Document's Folder are those of the last accepted window in every document.
//! On the desktop with Background Export on, the files are encoded and written on the background thread (`background`)
//! after the dialog closes. More Options opens and closes the extended options of [`screen_extended`]; the preference
//! `exportForScreensExtended` keeps whether they are open.
//!
//! The dialog lives on the window's dialog host. Its `show` gets no app, so [`pump`] gives it what
//! it shows from the app (the document, the artboard thumbnails, the presets) and runs what it asks
//! for (a preset pick, an artboard or asset rename, opening or closing the extended options, the export on OK).
//!
//! The Assets tab lists the 3D assets too, marked 3D with their mesh format. OK writes the checked ones as mesh files
//! (`assets.export3D`) beside the other assets' pictures; the format rows are off while only 3D assets are checked.
//!
//! With More Options, the Layers tab lists the visible layers and sublayers with art on them, and OK writes a file of
//! each checked one, named after it. On the Assets and Layers tabs All Assets or All Layers, which checks every item or
//! none, and Use Artboard Size, which gives each file the size of the artboard its art is on, take the place of Select.
//!
//! `document.exportForScreens` also supports the selection and custom counter settings in scripts.
//!
//! Fields (`ui.dialog.set`): `tab` (artboards|assets|layers), `select` (all|range|full), `range`,
//! `boards` ([bool] per artboard), `assets` ([asset id] checked on the Assets tab), `layers` ([layer id] checked on the
//! Layers tab), `includeBleed`, `includeArtboardFill`, `artboardSize` (Use Artboard Size),
//! `folder`, `documentFolder` (the files go to the folder of the document in place of `folder`, when the document has
//! one: [`Session::document_export_folder`](vectorcraft_engine::Session::document_export_folder)), `openLocation`,
//! `subfolders`, `subfolderBy` (scale|format), `folders` (none|rows|format|item|itemFormat),
//! `pdfs` (single|multiple),
//! `prefix`, `name` (filename pattern), `counterStart` (the counter's first value, a whole number from 0 to
//! 999999; Start at in the extended options), `preset` (""|mobile|density: where the rows came from), `formats` (rows of
//! `document.exportForScreens` with size as text in `scale`), `settings` (writable screen format ids mapped to objects
//! or null), `view` (grid|list), `exportPreset` (the format preset applied last, "" for none);
//! `__settings` names the format whose Format Settings show ("" when closed), `__savePreset` is the
//! name being typed to save a preset (absent when not saving). A value a field cannot hold is refused.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::sync::{Arc, OnceLock};

use craft::behavior::{ColumnKey, ColumnWidth, DisplayOrder, GesturePhase, IconId, ItemSource, Mixed, Selection};
use craft::host::PickRequest;
use craft::theme::Srgba;
use craft::ui::buttons::{Button, ToggleButton};
use craft::ui::choice::{Checkbox, Radio, RadioGroup, Segmented};
use craft::ui::contract::{
    Bind, CollectionEvent, ColumnSpec, Entry, Gap, LeastWidth, Pad, Politeness, Props as _, Show as _, ShowCollection as _, ShowContainer as _,
    Sizing, SpaceAction, SweepApply, SweepStep, ToggleColumn, announce,
};
use craft::ui::dialog::{DialogId, DialogResult, DialogStack, DrawnColors, FieldRefusal, HeldAnswer, HeldOk, StackDialog, dialog_id};
use craft::ui::display::{Shade, Text};
use craft::ui::form::{Field, FieldGroup};
use craft::ui::layout::CellAlign;
use craft::ui::layout_components::{Grid, Row, Stack};
use craft::ui::list::{List, ListRow, ThumbAspect, ThumbSize, ToggleCell, ToggleState};
use craft::ui::patterns::form_dialogs::{FormDialog, PathRow};
use craft::ui::primitives::{ContentPainterCx, fit_rect};
use craft::ui::runtime::env::Label;
use craft::ui::runtime::focus::{FocusRequest, Initial};
use craft::ui::runtime::measure;
use craft::ui::runtime::requests::ColorRequest;
use craft::ui::style::SurfaceKind;
use craft::ui::tabs::{Tab, TabKind, TabStrip};
use craft::ui::text::TextField;
use craft::ui::tile_grid::{Tile, TileGrid, TilePartEvent};
use egui::{Context, TextureHandle, Ui};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use vectorcraft_doc::{Document, ExportAsset, Node, NodeId};
use vectorcraft_engine::cmd::FlattenerPreset;
use vectorcraft_engine::cmd::fileio::{self, ArtboardPick, pdf};
use vectorcraft_engine::cmd::links::LinkPaths;
use vectorcraft_engine::cmd::params::{drop_unread_format_settings, drop_unread_row_options};
use vectorcraft_pdf::PdfPreset;

use super::screen_extended;
use super::screen_formats::{self, PresetPick, settings_formats};
use super::{drawing_options, png_options, svg_options};
use crate::caches::{ArtboardThumbsCache, ArtboardsKey};
use crate::panels::asset_export;
use crate::{VectorcraftApp, io};

/// The dialog's key on the host.
pub const KIND: &str = "exportForScreens";

/// The tabs, by their `tab` value.
const TABS: [&str; 3] = ["artboards", "assets", "layers"];

/// The fields `ui.dialog.set` takes and `ui.inspect` lists; the other `__` keys are the dialog's own.
const SETTABLE: [&str; 26] = [
    "tab",
    "view",
    "boards",
    "select",
    "range",
    "folder",
    "documentFolder",
    "openLocation",
    "subfolders",
    "subfolderBy",
    "folders",
    "pdfs",
    "prefix",
    "name",
    "counterStart",
    "preset",
    "formats",
    "settings",
    "includeBleed",
    "includeArtboardFill",
    "artboardSize",
    "assets",
    "layers",
    "exportPreset",
    "__settings",
    "__savePreset",
];

/// Naming settings that may already be present in a document or export preset.
pub(crate) const NAMING_KEYS: [&str; 4] = ["name", "counterStart", "counterPer", "date"];

/// Where a pass keeps whether More Options was turned on or off, for [`pump`] to set the preference. It is in the
/// context's memory because the host drops a dialog that closes in the pass of the press before the pump runs.
const EXTENDED_PICKED: &str = "vectorcraft.export-for-screens.extended-picked";

/// The items pane and the options pane, which stands under the items where the two do not fit beside each other. Each is
/// as wide as its content: a column that shares the room squeezes a pane too wide for its share and does not stack.
const PANES: &[ColumnWidth] = &[ColumnWidth::Content; 2];

/// The check column of the list view, its name column and, with 3D assets, their mesh formats.
const CHECK: ColumnKey = ColumnKey::new("check");
const NAME: ColumnKey = ColumnKey::new("name");
const MESH: ColumnKey = ColumnKey::new("mesh");
/// How many items the list view and the grid view hold before they scroll, and how tall they are with fewer: a
/// missing item counts a control row, so the pane stays about as tall as the options column's first sections with
/// one artboard. The framework counts a grid's items, not its rows of tiles.
const LIST_ROWS: u16 = 9;
const GRID_ITEMS: u16 = 4;

/// The longest side of an artboard thumbnail, in pixels.
const THUMB_PX: u32 = 92;

/// The text of `key` in `fields`, "" when it has none.
fn text<'a>(fields: &'a Map<String, Value>, key: &str) -> &'a str {
    fields.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// The flag `key` in `fields`, false when it has none.
fn flag(fields: &Map<String, Value>, key: &str) -> bool {
    fields.get(key).and_then(Value::as_bool).unwrap_or_default()
}

/// The active document.
fn active_doc(app: &VectorcraftApp) -> Option<&Document> {
    app.session().active().map(|st| &*st.doc)
}

/// The format rows of export settings `saved` (`document.exportSettings`), sizes shown as text:
/// the saved rows, else the saved preset's, else one PNG at 1x; and that preset.
pub fn saved_rows(saved: &Map<String, Value>) -> (Vec<Value>, Option<&str>) {
    let get = |k: &str| saved.get(k).filter(|v| !v.is_null());
    let preset = get("preset").and_then(Value::as_str).filter(|p| fileio::screen_preset_rows(p).is_some());
    let rows = match (get("formats").and_then(Value::as_array), preset) {
        (Some(rows), _) if rows.iter().any(Value::is_object) => rows.iter().filter(|r| r.is_object()).map(editable_row).collect(),
        (_, Some(p)) => fileio::screen_preset_rows(p).unwrap_or_default(),
        _ => vec![json!({"format": "png", "scale": "1x", "suffix": ""})],
    };
    (rows, preset)
}

/// Open the dialog on its Assets tab with `checked` assets checked (every asset when `None`).
pub fn open_assets(app: &mut VectorcraftApp, checked: Option<&[u64]>) {
    open(app);
    // The list scrolls to the first checked asset it shows: new assets land at its end.
    let first = active_doc(app).and_then(|doc| checked?.iter().copied().find(|id| doc.asset(*id).is_some()));
    let Some(dialogs) = app.dialogs() else { return };
    dialogs.with(|host| {
        let Some(d) = host.get_mut_by_id::<ExportForScreensDialog>(dialog_id(KIND)) else { return };
        d.fields.insert("tab".into(), json!("assets"));
        if let Some(c) = checked {
            d.fields.insert("assets".into(), json!(c));
        }
        if let Some(first) = first {
            d.fields.insert("__scrollTo".into(), json!(first));
        }
    });
}

/// Turns off the preset applied in the open dialog when it is `gone`, and keeps the dialog's settings.
pub fn drop_preset(app: &VectorcraftApp, gone: impl Fn(&str) -> bool) {
    let Some(dialogs) = app.dialogs() else { return };
    dialogs.with(|host| {
        let Some(d) = host.get_mut_by_id::<ExportForScreensDialog>(dialog_id(KIND)) else { return };
        let applied = text(&d.fields, "exportPreset");
        if !applied.is_empty() && gone(applied) {
            d.fields.insert("exportPreset".into(), json!(""));
        }
    });
}

/// The tab the dialog opens on: the one of the last accepted window, and Artboards in a document without assets
/// (`assets`) or layers (`layers`, also false without More Options) for it, or while the Artboard tool chooses the
/// artboards (`artboard_tool`).
fn first_tab(last: &Map<String, Value>, assets: bool, layers: bool, artboard_tool: bool) -> &'static str {
    match text(last, "tab") {
        _ if artboard_tool => "artboards",
        "assets" if assets => "assets",
        "layers" if layers => "layers",
        _ => "artboards",
    }
}

/// Whether the dialog with `fields` exports artboards: neither the Assets nor the Layers tab is shown.
fn on_artboards(fields: &Map<String, Value>) -> bool {
    !matches!(text(fields, "tab"), "assets" | "layers")
}

/// A layer the Layers tab lists.
struct LayerRow {
    id: u64,
    /// Its name, after those of the layers it is in.
    caption: String,
    /// Not a sublayer.
    top: bool,
}

/// The layers of `doc` that the Layers tab lists, in the order of the Layers panel: those that show and hold art that
/// shows, in them or in a sublayer. Hidden and template layers write no file. The files of links are looked for from
/// `links`.
fn layer_rows(doc: &Document, links: &LinkPaths) -> Vec<LayerRow> {
    let mut rows = visible_layers(doc);
    let ids: Vec<NodeId> = rows.iter().map(|row| NodeId(row.id)).collect();
    let drawn = fileio::screen_layers_with_art(doc, &ids, links.base());
    rows.retain(|row| drawn.contains(&NodeId(row.id)));
    rows
}

/// The layers and sublayers of `doc` that are neither hidden nor template layers, also those without art.
fn visible_layers(doc: &Document) -> Vec<LayerRow> {
    fn walk(layers: &[Arc<Node>], parent: Option<&str>, rows: &mut Vec<LayerRow>) {
        for layer in layers.iter().rev().filter(|n| n.is_layer() && n.visible && !n.is_template()) {
            let name = layer.display_name();
            let caption = parent.map_or(name.clone(), |parent| format!("{parent} / {name}"));
            rows.push(LayerRow { id: layer.id.0, caption: caption.clone(), top: parent.is_none() });
            walk(layer.children().map_or(&[], Vec::as_slice), Some(&caption), rows);
        }
    }
    let mut rows = vec![];
    walk(&doc.layers, None, &mut rows);
    rows
}

/// The layer rows indexed for the dialog's shelf.
fn layer_items(doc: &Document, links: &LinkPaths) -> Items<u64> {
    Items::new(layer_rows(doc, links).into_iter().map(|row| (row.id, row.caption)).collect())
}

/// Open the dialog on the settings the active document last exported with, those the window was last
/// accepted with for the ones it doesn't have (else one PNG row at 1x, into the Desktop, with Create
/// Sub-folders on), every asset and every layer that is not a sublayer checked. While the Artboard tool is in use, the artboards it has
/// selected (the rows the Artboards panel highlights) are the ones chosen instead.
pub fn open(app: &mut VectorcraftApp) {
    let (n, assets) = active_doc(app).map(|doc| (doc.artboards.len(), doc.assets.iter().map(|a| a.id).collect::<Vec<_>>())).unwrap_or_default();
    let saved = app.session().screen_export_settings();
    let last = app.session().prefs.last_screen_export.clone();
    let get = |k: &str| saved.get(k).filter(|v| !v.is_null());
    let flag = |k: &str, default: bool| get(k).and_then(Value::as_bool).unwrap_or(default);
    // The artboards are those the Artboard tool has selected while it is in use, else Full
    // Document, a range (or a list of them), else all.
    let picked = (app.session().tool_id() == "artboard").then(|| crate::panels::artboards::picked(app, n));
    let extended = app.session().prefs.export_for_screens_extended;
    // No layer is measured before the Layers tab shows. The tab and the export leave out those without art.
    let layers = active_doc(app).map(visible_layers).unwrap_or_default();
    let layers: Vec<u64> = layers.iter().filter(|row| row.top).map(|row| row.id).collect();
    let tab = first_tab(&last, !assets.is_empty(), extended && !layers.is_empty(), picked.is_some());
    let full = picked.is_none() && flag("fullDocument", false);
    let chosen = picked.or_else(|| ArtboardPick::deserialize(&Value::Object(saved.clone())).ok().and_then(|p| p.resolve(n).ok().flatten()));
    let select = match (full, &chosen) {
        (true, _) => "full",
        (false, Some(c)) if c.len() < n => "range",
        _ => "all",
    };
    let boards: Vec<bool> = (0..n).map(|i| chosen.as_ref().is_none_or(|c| c.contains(&i))).collect();
    let (rows, preset) = saved_rows(&saved);
    // Every format's settings: its defaults, then the saved ones.
    let mut settings = Map::new();
    for (id, _) in settings_formats() {
        settings.insert(id.into(), Value::Object(saved_options(app, &saved, id)));
    }
    // After an export to the document's folder the document remembers that one, and the window the one its row had. A
    // document that remembers another folder keeps it.
    let doc_folder = app.session().document_export_folder();
    let own = get("folder").and_then(Value::as_str);
    let row = last.get("folder").and_then(Value::as_str).filter(|_| self::flag(&last, "documentFolder") && own == doc_folder.as_deref());
    let folder = [row, own].into_iter().flatten().find(|f| !f.is_empty());
    let folder = folder.map(str::to_string).or_else(fileio::export_folder);
    // Create Sub-folders is on until an export turns it off; a folder per format is the saved
    // `folders: "format"`, any other sorting a folder per scale.
    let folders = get("folders").and_then(Value::as_str);
    let subfolders = match folders {
        // An export reads empty folders as none.
        Some("none" | "") => false,
        Some(_) => true,
        None => flag("subfolders", saved.is_empty() || preset.is_some()),
    };
    let fields = json!({
        "tab": tab,
        "select": select,
        "range": range_text(&boards),
        "boards": boards,
        "assets": assets,
        "layers": layers,
        "includeBleed": flag("includeBleed", false),
        "includeArtboardFill": flag("includeArtboardFill", true),
        "artboardSize": flag("artboardSize", false),
        "folder": folder.unwrap_or_default(),
        "documentFolder": self::flag(&last, "documentFolder"),
        "openLocation": flag("openLocation", true),
        "subfolders": subfolders,
        "subfolderBy": if folders == Some("format") { "format" } else { "scale" },
        "__itemFolders": folders.filter(|f| matches!(*f, "item" | "itemFormat")).unwrap_or_default(),
        "pdfs": if get("pdfs").and_then(Value::as_str) == Some("single") { "single" } else { "multiple" },
        "prefix": get("prefix").and_then(Value::as_str).unwrap_or_default(),
        "name": get("name").and_then(Value::as_str).unwrap_or_default(),
        "preset": preset.unwrap_or_default(),
        "formats": rows,
        "settings": settings,
        "view": if text(&last, "view") == "list" { "list" } else { "grid" },
        "__settings": "",
        "exportPreset": "",
    });
    let Value::Object(mut fields) = fields else { return };
    for key in NAMING_KEYS.into_iter().filter(|&key| key != "name") {
        if let Some(value) = get(key) {
            match fileio::validate_screen_naming(&json!({(key): value})) {
                Ok(()) => {
                    fields.insert(key.into(), value.clone());
                }
                Err(error) => *app.status_text_mut() = error.to_string(),
            }
        }
    }
    let Some(ctx) = app.ui_ctx() else { return };
    let (doc, thumbs) = document_view(app, &ctx);
    let dialog = ExportForScreensDialog {
        fields,
        doc,
        doc_path: app.session().active().and_then(|st| st.path.clone()),
        doc_folder,
        web: io::is_web(app),
        thumbs: RefCell::new(thumbs),
        presets: export_presets(app),
        pdf_presets: pdf::presets(app.session()),
        files: None,
        files_computed_at: None,
        mesh_files: 0,
        mesh_counts: MeshCounts::default(),
        pending: None,
        focus_preset_name: false,
        renaming_in: None,
        tab_shown: None,
        items_view_rect: None,
        items_focus: None,
        rename: None,
        leads: Default::default(),
        held: HeldAnswer::new(),
        color_request: None,
        coloring: None,
        drawn_colors: None,
        extended,
        example: None,
        example_fields: None,
        example_settings: None,
        example_path: None,
        example_document: None,
        example_export_inputs: None,
        example_uses_clock: false,
        example_uses_profiles: false,
        example_time: None,
        example_computed_at: None,
        example_changed: false,
        bulk_picked: false,
        announce_counts: false,
        in_use: None,
        #[cfg(any(test, feature = "testing"))]
        example_computations: 0,
    };
    if let Some(dialogs) = app.dialogs() {
        dialogs.with(|host| host.open(dialog));
    }
}

/// The options format `id` starts with in Format Settings: the raster options dialogs' defaults
/// (without image maps, a map being another file, and without quality but WebP's: JPEG rows choose
/// their quality), the SVG Options' first-use ones (without artboards and images: a linked image is
/// another file), the default PDF preset, or the defaults of DXF Options, DWG Options and HP-GL Options.
fn defaults(app: &VectorcraftApp, id: &str) -> Map<String, Value> {
    let mut o = match (id, fileio::format(id)) {
        ("svg", _) => svg_options::first_use(),
        ("pdf", _) => Map::from_iter([("preset".to_string(), json!(vectorcraft_pdf::default_preset_name(vectorcraft_pdf::APP)))]),
        ("dxf" | "dwg", _) => drawing_options::dxf_defaults(id == "dwg"),
        ("hpgl", _) => drawing_options::hpgl_defaults(),
        (_, Some(f)) => png_options::defaults(app, f),
        _ => Map::new(),
    };
    for k in ["imageMap", "useArtboards", "images"] {
        o.remove(k);
    }
    if id != "webp" {
        o.remove("quality");
    }
    o
}

/// The format's defaults with the document's saved choices overlaid.
pub fn saved_options(app: &VectorcraftApp, saved: &Map<String, Value>, id: &str) -> Map<String, Value> {
    let mut options = defaults(app, id);
    // TIFF's new defaults must not mask an existing shared anti-aliasing choice.
    if id == "tiff"
        && let Some(aa) = saved.get("antiAlias")
    {
        options.insert("antiAlias".into(), aa.clone());
    }
    if let Some(o) = saved.get("settings").and_then(|v| v.get(id)).and_then(Value::as_object) {
        let mut o = o.clone();
        drop_unread_format_settings(id, &mut o);
        fileio::dxf::merge_format_settings(id, &mut options, &o);
    }
    options
}

/// Export settings `settings` (as `document.exportSettings` or a preset holds them) without the
/// keys the export no longer reads in its rows, those it doesn't use in its per-format settings (a
/// resolution or size, which the rows set), and settings for a format it doesn't write.
pub fn drop_unread_screen_settings(settings: &mut Map<String, Value>) {
    if let Some(rows) = settings.get_mut("formats").and_then(Value::as_array_mut) {
        rows.iter_mut().filter_map(Value::as_object_mut).for_each(drop_unread_row_options);
    }
    if let Some(all) = settings.get_mut("settings").and_then(Value::as_object_mut) {
        let formats = vectorcraft_engine::cmd::params::screen_formats();
        all.retain(|id, _| formats.contains(&id.as_str()));
        for (id, options) in all.iter_mut() {
            if let Some(options) = options.as_object_mut() {
                drop_unread_format_settings(id, options);
            }
        }
    }
}

/// A row with its size as the text the Scale field shows (`2x`, `100w`, `100h`, `72ppi`), without
/// the keys the export no longer reads.
pub(crate) fn editable_row(row: &Value) -> Value {
    let num = |k: &str| row.get(k).and_then(Value::as_f64);
    let text = match (num("width"), num("height"), num("ppi"), row.get("scale")) {
        (Some(w), ..) => format!("{w}w"),
        (_, Some(h), ..) => format!("{h}h"),
        (_, _, Some(p), _) => format!("{p}ppi"),
        (.., Some(Value::String(s))) => s.clone(),
        (.., Some(v)) => format!("{}x", v.as_f64().unwrap_or(1.0)),
        _ => "1x".into(),
    };
    let mut r = row.clone();
    if let Some(o) = r.as_object_mut() {
        drop_unread_row_options(o);
        for k in ["width", "height", "ppi"] {
            o.remove(k);
        }
        o.insert("scale".into(), json!(text));
    }
    r
}

/// The checked artboards as a 1-based range (`1-3, 5`).
pub fn range_text(boards: &[bool]) -> String {
    let mut parts = vec![];
    let mut start = None;
    // A false past the end closes the last run.
    for (i, on) in boards.iter().copied().chain([false]).enumerate() {
        match (on, start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                parts.push(if i - 1 > s { format!("{}-{i}", s + 1) } else { i.to_string() });
                start = None;
            }
            _ => {}
        }
    }
    parts.join(", ")
}

/// The export presets: `[{name, builtIn, settings}]` (built-in first).
pub fn export_presets(app: &mut VectorcraftApp) -> Value {
    app.run("document.exportPresets.list", json!({})).ok().and_then(|r| r.get("presets").cloned()).unwrap_or_else(|| json!([]))
}

/// What OK runs: the params of `assets.export3D` for the checked 3D assets, and those of `document.exportForScreens`
/// for everything else. At least one is there.
#[derive(Debug)]
pub struct Exports {
    /// The params of `assets.export3D`.
    pub meshes: Option<Value>,
    /// The params of `document.exportForScreens`.
    pub pictures: Option<Value>,
}

/// The exports the dialog's `fields` describe, both to the same folder (the web: no folder, one ZIP each for several
/// files).
pub fn params(app: &VectorcraftApp, fields: &Map<String, Value>) -> Result<Exports, String> {
    let doc = active_doc(app);
    let shown = app.session().active().filter(|_| text(fields, "tab") == "layers");
    let layers = shown.map(|st| layer_items(&st.doc, &LinkPaths::of(st)));
    let Chosen { pictures, meshes, .. } = selection_params(doc, fields, layers.as_ref())?;
    let folder = if io::is_web(app) {
        None
    } else {
        let folder = document_folder(app, fields).unwrap_or_else(|| text(fields, "folder").trim().to_string());
        if folder.is_empty() {
            return Err("choose a folder to export to".into());
        }
        Some((folder, flag(fields, "openLocation")))
    };
    let folder = folder.as_ref().map(|(folder, open_location)| (folder.as_str(), *open_location));
    let pictures = pictures.map(|mut p| {
        if let Some((folder, open_location)) = folder {
            p.insert("folder".into(), json!(folder));
            p.insert("openLocation".into(), json!(open_location));
        } else {
            let files = file_count(app.session(), &p);
            p.insert("zip".into(), json!(files > 1));
        }
        Value::Object(p)
    });
    let meshes = doc.filter(|_| !meshes.is_empty()).map(|doc| asset_export::mesh_params(doc, &meshes, folder));
    Ok(Exports { meshes, pictures })
}

/// The folder the files go to in place of `folder`: the active document's, while `fields` have Export to the Document's
/// Folder on and it has one.
fn document_folder(app: &VectorcraftApp, fields: &Map<String, Value>) -> Option<String> {
    flag(fields, "documentFolder").then(|| app.session().document_export_folder()).flatten()
}

/// Whether a field of [`SETTABLE`] accepts the given JSON value before applying it: a value of the field's type and, for a
/// field with a list of values, one of them. `settings` maps writable screen format ids to objects or null.
/// `counterStart`, `folders` and the preset name of `exportPreset` are checked where they are applied.
fn accepts_field_value(field: &str, value: &Value) -> bool {
    match field {
        "tab" => value.as_str().is_some_and(|tab| TABS.contains(&tab)),
        "view" => matches!(value.as_str(), Some("grid" | "list")),
        "select" => matches!(value.as_str(), Some("all" | "range" | "full")),
        "subfolderBy" => matches!(value.as_str(), Some("scale" | "format")),
        "pdfs" => matches!(value.as_str(), Some("single" | "multiple")),
        "preset" => value.as_str().is_some_and(|id| id.is_empty() || fileio::screen_preset_rows(id).is_some()),
        "__settings" => value.as_str().is_some_and(|id| id.is_empty() || settings_formats().any(|(format, _)| format == id)),
        "range" | "folder" | "prefix" | "name" | "exportPreset" | "__savePreset" => value.is_string(),
        "openLocation" | "documentFolder" | "subfolders" | "includeBleed" | "includeArtboardFill" | "artboardSize" => value.is_boolean(),
        "boards" => value.as_array().is_some_and(|boards| boards.iter().all(Value::is_boolean)),
        "assets" | "layers" => value.as_array().is_some_and(|ids| ids.iter().all(Value::is_u64)),
        "formats" => value.as_array().is_some_and(|rows| rows.iter().all(is_format_row)),
        // A preset can hold null for a format, which stands for no settings.
        "settings" => value.as_object().is_some_and(|settings| {
            let formats = vectorcraft_engine::cmd::params::screen_formats();
            settings.iter().all(|(id, options)| formats.contains(&id.as_str()) && (options.is_object() || options.is_null()))
        }),
        _ => true,
    }
}

/// Whether `row` is a dialog format row. `format`, `scale`, `suffix` and `folder` accept text, null or omission.
/// `width`, `height` and `ppi` must be null or omitted. The export checks the size text and the format's own options.
fn is_format_row(row: &Value) -> bool {
    let text_or_null = |key: &str| row.get(key).is_none_or(|value| value.is_null() || value.is_string());
    let null_or_absent = |key: &str| row.get(key).is_none_or(Value::is_null);
    row.is_object()
        && ["format", "scale", "suffix", "folder"].into_iter().all(text_or_null)
        && ["width", "height", "ppi"].into_iter().all(null_or_absent)
}

/// Runs the exports the dialog's `fields` describe, and keeps its choices for the next window. After 3D assets alone the
/// document remembers the folder and Open Location, and its other export settings, which do not apply to a mesh file,
/// stay as they were.
fn export(app: &mut VectorcraftApp, fields: &Map<String, Value>) -> Result<(), String> {
    let Exports { meshes, pictures } = params(app, fields)?;
    let kept = kept_choices(app, fields, pictures.is_some());
    if let (Some(meshes), None, false) = (&meshes, &pictures, io::is_web(app)) {
        io::export::export_screen_meshes(app, meshes.clone()).map(drop)?;
    } else {
        asset_export::write_assets(app, meshes, pictures.map(|p| ("document.exportForScreens", p)))?;
    }
    app.session_mut().keep_screen_export(kept);
    Ok(())
}

/// The choices of `fields` that the next window opens on ([`Session::keep_screen_export`]): not which artboards, assets or
/// layers are chosen, and those of the picture files only with `pictures`.
///
/// [`Session::keep_screen_export`]: vectorcraft_engine::Session::keep_screen_export
fn kept_choices(app: &VectorcraftApp, fields: &Map<String, Value>, pictures: bool) -> Map<String, Value> {
    let mut keys = vec!["tab", "view"];
    if !io::is_web(app) {
        keys.extend(["documentFolder", "openLocation"]);
        // The folder in the row, also when the files went to the document's.
        if !text(fields, "folder").trim().is_empty() {
            keys.push("folder");
        }
    }
    if pictures {
        keys.extend(["includeBleed", "includeArtboardFill", "artboardSize", "pdfs", "prefix", "formats", "settings"]);
        keys.extend(NAMING_KEYS);
    }
    let mut kept: Map<String, Value> = keys.into_iter().filter_map(|key| Some((key.to_string(), fields.get(key)?.clone()))).collect();
    if pictures {
        let folders = folders(fields);
        kept.insert("folders".into(), json!(folders));
        kept.insert("subfolders".into(), json!(folders == "rows"));
    }
    kept
}

/// How many picture files an export with the settings `p` ([`Chosen::pictures`]) writes: the files the
/// export itself names, so rows that make the same file count once (0 when it would refuse them).
fn file_count(session: &vectorcraft_engine::Session, p: &Map<String, Value>) -> usize {
    fileio::screen_file_names(session, &Value::Object(p.clone())).map_or(0, |files| files.len())
}

/// What the dialog's fields choose to export.
struct Chosen {
    /// The `document.exportForScreens` params without the destination (what is exported, at which sizes, and how the
    /// files are named and sorted); `None` with 3D assets alone.
    pictures: Option<Map<String, Value>>,
    /// The checked 3D assets, in panel order.
    meshes: Vec<u64>,
    /// How many artboards, assets or layers are chosen.
    pieces: usize,
}

/// The artboards that `fields` choose of `n`, written into the params `p` → how many files each row writes.
fn choose_artboards(n: usize, fields: &Map<String, Value>, p: &mut Map<String, Value>) -> Result<usize, String> {
    match text(fields, "select") {
        "full" => {
            p.insert("fullDocument".into(), json!(true));
            Ok(1)
        }
        "range" => {
            let range = text(fields, "range");
            // A bad range keeps the dialog open.
            let chosen = ArtboardPick { range: Some(range.to_string()), ..Default::default() }.resolve(n)?.unwrap_or_default();
            if chosen.is_empty() {
                return Err("check an artboard to export".into());
            }
            p.insert("range".into(), json!(range));
            Ok(chosen.len())
        }
        _ => Ok(n),
    }
}

/// What `fields` choose to export of `doc`, or why they choose nothing that can be exported. The format rows only
/// matter to pictures.
fn selection_params(doc: Option<&Document>, fields: &Map<String, Value>, layers: Option<&Items<u64>>) -> Result<Chosen, String> {
    let n = doc.map_or(0, |doc| doc.artboards.len());
    // What each row writes a file of: the checked assets that are not 3D, the checked layers, else the artboards.
    let tab = text(fields, "tab");
    let (meshes, checked) = match doc {
        Some(doc) if tab == "assets" => asset_export::split_3d(doc, checked_assets(Some(doc), fields)),
        _ => Default::default(),
    };
    if checked.is_empty() && !meshes.is_empty() {
        return Ok(Chosen { pictures: None, pieces: meshes.len(), meshes });
    }
    let rows = fields.get("formats").and_then(Value::as_array).cloned().unwrap_or_default();
    if rows.is_empty() {
        return Err("add a format to export".into());
    }
    let mut p = Map::new();
    let pieces = match tab {
        "assets" if checked.is_empty() => return Err("check an asset to export".into()),
        "assets" => {
            let count = checked.len() + meshes.len();
            p.insert("assets".into(), json!(checked));
            count
        }
        "layers" => {
            let layers = checked_layers(layers, fields);
            if layers.is_empty() {
                return Err("check a layer to export".into());
            }
            let count = layers.len();
            p.insert("layers".into(), json!(layers));
            count
        }
        _ => choose_artboards(n, fields, &mut p)?,
    };
    // Export PDFs As › Single file: every chosen artboard in one PDF per PDF row.
    let single = on_artboards(fields) && text(fields, "select") != "full" && text(fields, "pdfs") == "single";
    p.insert("includeBleed".into(), json!(flag(fields, "includeBleed")));
    p.insert("includeArtboardFill".into(), json!(flag(fields, "includeArtboardFill")));
    p.insert("artboardSize".into(), json!(flag(fields, "artboardSize")));
    let folders = folders(fields);
    // Create Sub-folders, as the Asset Export panel (which shares these settings) names it.
    p.insert("subfolders".into(), json!(folders == "rows"));
    p.insert("folders".into(), json!(folders));
    p.insert("pdfs".into(), json!(if single { "single" } else { "multiple" }));
    p.insert("prefix".into(), json!(text(fields, "prefix")));
    for key in NAMING_KEYS {
        if let Some(value) = fields.get(key) {
            p.insert(key.into(), value.clone());
        }
    }
    p.insert("formats".into(), Value::Array(rows));
    p.insert("settings".into(), fields.get("settings").cloned().unwrap_or(json!({})));
    Ok(Chosen { pictures: Some(p), meshes, pieces })
}

/// Whether format row `row` writes a PDF.
fn is_pdf_row(row: &Value) -> bool {
    row["format"].as_str().and_then(fileio::format).is_some_and(|f| f.id == "pdf")
}

/// The `folders` the dialog's sub-folder controls give: `none`, `format`, or a folder per scale
/// (`rows`), or the `item` or `itemFormat` of an applied preset (`__itemFolders`) while the
/// controls have not changed.
pub(crate) fn folders(fields: &Map<String, Value>) -> &'static str {
    match (flag(fields, "subfolders"), text(fields, "subfolderBy")) {
        (false, _) => "none",
        (true, "format") => "format",
        (true, _) => match text(fields, "__itemFolders") {
            "item" => "item",
            "itemFormat" => "itemFormat",
            _ => "rows",
        },
    }
}

/// Whether the Format Settings of a format show in place of the export options.
fn settings_shown(fields: &Map<String, Value>) -> bool {
    let wanted = text(fields, "__settings");
    settings_formats().any(|(id, _)| id == wanted)
}

/// Whether the export settings contain a PDF row.
fn has_pdf_row(settings: &Map<String, Value>) -> bool {
    settings.get("formats").and_then(Value::as_array).is_some_and(|rows| rows.iter().any(is_pdf_row))
}

/// Export PDFs As applies to artboards (not Full Document) with a PDF row.
fn pdfs_enabled(fields: &Map<String, Value>) -> bool {
    on_artboards(fields) && has_pdf_row(fields) && text(fields, "select") != "full"
}

/// How many artboards, assets or layers are chosen.
fn picked(doc: Option<&Document>, fields: &Map<String, Value>, layers: Option<&Items<u64>>) -> usize {
    match (selection_params(doc, fields, layers), text(fields, "tab")) {
        (Ok(chosen), _) => chosen.pieces,
        (Err(_), "assets") => checked_assets(doc, fields).len(),
        (Err(_), "layers") => checked_layers(layers, fields).len(),
        (Err(_), _) => 0,
    }
}

/// What the Assets tab says without assets.
fn no_assets() -> &'static str {
    tl!("No assets to export. Collect artwork in the Asset Export panel.")
}

/// What the Layers tab says without layers that show art.
fn no_layers() -> &'static str {
    tl!("No visible layers with art to export.")
}

/// Clear Selection: no artboard of `n` (or, on the Assets or Layers tab, no asset or layer) is checked.
fn clear_selection(n: usize, fields: &mut Map<String, Value>) {
    if on_artboards(fields) {
        fields.insert("boards".into(), json!(vec![false; n]));
        set_select(fields, "range");
        fields.insert("range".into(), json!(""));
    } else {
        let tab = text(fields, "tab").to_string();
        fields.insert(tab, json!([]));
    }
}

fn set_select(fields: &mut Map<String, Value>, select: &str) {
    fields.insert("select".into(), json!(select));
}

/// Checks the artboards of `on`: Select becomes All when each one is on, else Range with their numbers.
fn check_boards(fields: &mut Map<String, Value>, on: &[bool]) {
    set_select(fields, if on.iter().all(|b| *b) { "all" } else { "range" });
    fields.insert("range".into(), json!(range_text(on)));
    fields.insert("boards".into(), json!(on));
}

/// Picks `select` for `n` artboards; All checks them all.
fn pick_select(fields: &mut Map<String, Value>, n: usize, select: &str) {
    if select == "all" {
        check_boards(fields, &vec![true; n]);
    }
    set_select(fields, select);
}

/// Keeps `range` as typed and checks the artboards it names among `n`. A range that names none of them, or that does
/// not read, leaves the checks for OK to refuse the range.
fn type_range(fields: &mut Map<String, Value>, n: usize, range: &str) {
    if let Ok(Some(chosen)) = (ArtboardPick { range: Some(range.to_owned()), ..Default::default() }).resolve(n) {
        fields.insert("boards".into(), json!((0..n).map(|i| chosen.contains(&i)).collect::<Vec<_>>()));
    }
    fields.insert("range".into(), json!(range));
}

/// The checked artboards, one per artboard of `n` (all checked when the field is short).
fn boards(n: usize, fields: &Map<String, Value>) -> Vec<bool> {
    let mut boards: Vec<bool> =
        fields.get("boards").and_then(Value::as_array).map(|a| a.iter().map(|b| b.as_bool().unwrap_or(false)).collect()).unwrap_or_default();
    boards.resize(n, true);
    boards
}

/// The ids that field `key` lists.
fn listed(fields: &Map<String, Value>, key: &str) -> HashSet<u64> {
    fields.get(key).and_then(Value::as_array).map(|ids| ids.iter().filter_map(Value::as_u64).collect()).unwrap_or_default()
}

/// The checked assets, 3D ones included, that are still in the document, in panel order.
fn checked_assets(doc: Option<&Document>, fields: &Map<String, Value>) -> Vec<u64> {
    let on = listed(fields, "assets");
    doc.map(|doc| doc.assets.iter().map(|a| a.id).filter(|id| on.contains(id)).collect()).unwrap_or_default()
}

/// The checked layers that the Layers tab lists for the document as it is, in the tab's order.
fn checked_layers(layers: Option<&Items<u64>>, fields: &Map<String, Value>) -> Vec<u64> {
    let on = listed(fields, "layers");
    layers.into_iter().flat_map(|items| &items.rows).map(|(id, _)| *id).filter(|id| on.contains(id)).collect()
}

/// Renames the artboard with id `board` to `text` (trimmed); an empty or unchanged name does nothing.
fn rename_artboard(app: &mut VectorcraftApp, board: u32, text: &str) {
    let name = text.trim();
    let Some(index) = active_doc(app).and_then(|doc| doc.artboards.iter().position(|a| a.id == board && a.name != name)) else { return };
    if !name.is_empty()
        && let Err(err) = app.run("artboard.rename", json!({"indices": [index], "name": name}))
    {
        app.status(err);
    }
}

/// Renames the asset with id `asset` to `text` (trimmed); an empty or unchanged name does nothing.
fn rename_asset(app: &mut VectorcraftApp, asset: u64, text: &str) {
    let name = text.trim();
    let changed = active_doc(app).and_then(|doc| doc.assets.iter().find(|a| a.id == asset)).is_some_and(|a| a.name != name);
    if changed
        && !name.is_empty()
        && let Err(err) = app.run("assets.rename", json!({"asset": asset, "name": name}))
    {
        app.status(err);
    }
}

/// What a committed name in the left pane renames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Renamed {
    /// The artboard with this id.
    Artboard(u32),
    /// The asset with this id.
    Asset(u64),
}

/// What the artboard thumbnails of document `uid` at `revision` are kept under now: the two with the stroke trimming key
/// and what pictures show besides the document ([`crate::panels::picture_key`]).
pub fn artboards_key(uid: u64, revision: u64) -> ArtboardsKey {
    (uid, revision, vectorcraft_render::effects::stroke::trim_key(), crate::panels::picture_key())
}

/// A small rendering of artboard `i`, kept under [`artboards_key`].
pub fn artboard_thumb(app: &mut VectorcraftApp, ctx: &Context, i: usize) -> Option<TextureHandle> {
    let st = app.session().active()?;
    let (uid, revision, doc) = (st.uid, st.revision, Arc::clone(&st.doc));
    cached_artboard_thumb(&doc, (uid, revision), ctx, i, app.canvas_artboard_thumbs_mut())
}

/// The picture of artboard `i` of `doc`, whose uid and revision are `drawing`, kept in `cache` while its
/// [`artboards_key`] stays the same. One without a CMYK image, for want of memory for its inks, is made again while it
/// is asked for ([`crate::ink_retry`]).
pub fn cached_artboard_thumb(
    doc: &Document,
    drawing: (u64, u64),
    ctx: &Context,
    i: usize,
    cache: &mut Option<ArtboardThumbsCache>,
) -> Option<TextureHandle> {
    use vectorcraft_render::effects::stroke::with_trim_inner_lobes;

    let key = artboards_key(drawing.0, drawing.1);
    let trim = key.2;
    let rect = doc.artboards.get(i)?.rect;
    let memo = cache.get_or_insert_with(|| (key, Vec::new()));
    if memo.0 != key {
        *memo = (key, Vec::new());
    }
    memo.1.resize(doc.artboards.len(), None);
    let kept = crate::ink_retry::KeptPicture::new(ctx, "artboard-thumbs", (key, i));
    let tries = kept.tries();
    if let Some((made, tex)) = memo.1.get(i).cloned().flatten()
        && made == tries
    {
        return Some(tex);
    }
    let image = kept.draw_slow(|| with_trim_inner_lobes(trim & 1 != 0, || crate::graphics::region_image(doc, rect, THUMB_PX)));
    let tex = ctx.load_texture(format!("ab-thumb-{i}"), image, egui::TextureOptions::LINEAR);
    if let Some(slot) = memo.1.get_mut(i) {
        *slot = Some((tries, tex.clone()));
    }
    Some(tex)
}

/// The active document as the dialog shows it (with its uid and revision) and its artboards'
/// thumbnails.
fn document_view(app: &mut VectorcraftApp, ctx: &Context) -> (Option<Shown>, Option<ArtboardThumbsCache>) {
    let Some(st) = app.session().active() else { return (None, None) };
    let shown = Shown {
        key: artboards_key(st.uid, st.revision),
        reverts: st.reverts,
        doc: Arc::clone(&st.doc),
        links: LinkPaths::of(st),
        artboards: OnceLock::new(),
        assets: OnceLock::new(),
        layers: OnceLock::new(),
    };
    for i in 0..shown.doc.artboards.len() {
        let _ = artboard_thumb(app, ctx, i);
    }
    (Some(shown), app.canvas_artboard_thumbs_mut().clone())
}

/// The document the dialog shows, as the pump last gave it.
struct Shown {
    /// What its thumbnails are kept under ([`artboards_key`]).
    key: ArtboardsKey,
    /// Which contents of this tab were shown; File Revert preserves its uid.
    reverts: u64,
    doc: Arc<Document>,
    /// Where the files of its links are looked for from.
    links: LinkPaths,
    /// Display names and key indexes, built only when their tab is shown. They belong to this document snapshot.
    artboards: OnceLock<Items<u64>>,
    assets: OnceLock<Items<u64>>,
    layers: OnceLock<Items<u64>>,
}

impl Shown {
    /// The Layers tab's items, shared with its export selection.
    fn layers(&self) -> &Items<u64> {
        self.layers.get_or_init(|| layer_items(&self.doc, &self.links))
    }
}

/// The saved presets, plug-in registry revision, and profile catalog generation that affect how
/// `screen_first_file` and `screen_file_names` resolve rows.
struct ExampleExportInputs {
    pdf_presets: Vec<PdfPreset>,
    flattener_presets: Vec<FlattenerPreset>,
    screen_export_presets: Vec<fileio::ScreenExportPreset>,
    plugin_revision: u64,
    profiles_generation: u64,
}

impl ExampleExportInputs {
    /// The inputs as `session` has them now.
    fn of(session: &vectorcraft_engine::Session) -> Self {
        let prefs = &session.prefs;
        Self {
            pdf_presets: prefs.pdf_presets.clone(),
            flattener_presets: prefs.flattener_presets.clone(),
            screen_export_presets: prefs.screen_export_presets.clone(),
            plugin_revision: vectorcraft_plugins::registry::revision(),
            profiles_generation: vectorcraft_color::cms::profiles_generation(),
        }
    }

    /// Whether `session` has these inputs now (compared in place, without copying its presets).
    fn current(&self, session: &vectorcraft_engine::Session) -> bool {
        let prefs = &session.prefs;
        self.plugin_revision == vectorcraft_plugins::registry::revision()
            && self.profiles_generation == vectorcraft_color::cms::profiles_generation()
            && self.pdf_presets == prefs.pdf_presets
            && self.flattener_presets == prefs.flattener_presets
            && self.screen_export_presets == prefs.screen_export_presets
    }
}

/// The export settings ([`Chosen::pictures`], `None` while they choose no picture to export), the
/// active document's uid and revision, and the export inputs a file count was made from.
struct FileCountInputs {
    settings: Option<Map<String, Value>>,
    document: Option<(u64, u64)>,
    exports: ExampleExportInputs,
}

/// Export for Screens on the window's dialog host. OK files the fields; [`pump`] runs the export
/// and refuses OK with the reason when it fails, so the dialog stays open on the same fields.
pub struct ExportForScreensDialog {
    fields: Map<String, Value>,
    /// The active document, from the pump.
    doc: Option<Shown>,
    /// The file of the document `doc_folder` was looked up for.
    doc_path: Option<String>,
    /// The folder Export to the Document's Folder exports to, from the pump; `None` for a document that has none.
    doc_folder: Option<String>,
    /// The web build: the files download.
    web: bool,
    /// The artboards' thumbnails, from the pump. One that is to be made again is made where it shows.
    thumbs: RefCell<Option<ArtboardThumbsCache>>,
    /// The format presets (`[{name, builtIn, settings}]`), from the pump.
    presets: Value,
    /// The PDF preset names Format Settings offers, from the pump.
    pdf_presets: Vec<String>,
    /// How many picture files the export writes ([`file_count`]), from the pump, with what it was counted from.
    files: Option<(FileCountInputs, usize)>,
    /// The egui input time of the last count. If counting fails for settings with a PDF row,
    /// the pump waits at least a second before retrying the same inputs.
    files_computed_at: Option<f64>,
    /// How many mesh files the checked 3D assets write, from the pump.
    mesh_files: usize,
    /// The mesh files each 3D asset counted so far writes.
    mesh_counts: MeshCounts,
    /// What the format presets menu asked for, for the pump to run.
    pending: Option<PresetPick>,
    /// Whether the preset's Name field should take keyboard focus when it next appears.
    focus_preset_name: bool,
    /// The document an artboard or asset rename began in, while it runs.
    renaming_in: Option<(u64, u64)>,
    /// The tab the last pass showed (its index in [`TABS`]); `None` before the first pass.
    tab_shown: Option<usize>,
    /// The bounds of the grid or list the last pass showed.
    items_view_rect: Option<egui::Rect>,
    /// The focused shelf widget, including an item or rename editor scrolled out of view.
    items_focus: Option<egui::Id>,
    /// A committed artboard or asset name: ((document uid, reverts), what it names, name), for the pump to run.
    rename: Option<((u64, u64), Renamed, String)>,
    /// The lead and anchor of the Artboards and the Assets view, by tab.
    leads: [Selection<u64>; TABS.len()],
    held: HeldAnswer<Map<String, Value>>,
    /// A color swatch press in Format Settings waiting for the app's color picker, with the format it is for.
    color_request: Option<(&'static str, ColorRequest)>,
    /// The format the open color picker answers.
    coloring: Option<&'static str>,
    /// The color each Format Settings swatch draws in place of its own, for a format that writes CMYK.
    drawn_colors: Option<DrawnColors>,
    /// The preference `exportForScreensExtended`, from the pump: the extended options show.
    extended: bool,
    /// The first picture file the export writes, for the extended options' example ("" while the settings
    /// choose no picture to export), from the pump; `None` before the pump first made it.
    example: Option<String>,
    /// The dialog fields from which `example_settings` was made.
    example_fields: Option<Map<String, Value>>,
    /// The export settings and file count `example` was made from (`None` while they choose no picture to export).
    example_settings: Option<(Map<String, Value>, usize)>,
    /// The active document's saved path when the example was made.
    example_path: Option<String>,
    /// The active document's uid and revision when the example was made.
    example_document: Option<(u64, u64)>,
    /// The export inputs when the example was made.
    example_export_inputs: Option<ExampleExportInputs>,
    /// The settings name the date or time and leave it to the export clock.
    example_uses_clock: bool,
    /// A PDF row can resolve an ICC profile from the installed catalog.
    example_uses_profiles: bool,
    /// The export clock's reading when a pattern used it.
    example_time: Option<i64>,
    /// The egui input time of the last computation. After one second, the next pass checks for untracked changes.
    example_computed_at: Option<f64>,
    /// The example changed since the last pass, for the next pass to announce.
    example_changed: bool,
    /// Clear Selection, Select, All Assets or All Layers was used since the pump last counted.
    bulk_picked: bool,
    /// The pump has counted what a bulk pick chose, for the next pass to announce.
    announce_counts: bool,
    /// The line of the closed More Options' choices that the last pass showed, announced when it changes.
    in_use: Option<String>,
    /// How many times the example file name was made.
    #[cfg(any(test, feature = "testing"))]
    pub example_computations: usize,
}

/// How many mesh files 3D assets write. Counting can build an asset's mesh and draw its textures, so the counts stay until
/// the art or a document setting changes: renaming an asset or an artboard in the dialog counts nothing again, and neither
/// do new export settings.
#[derive(Default)]
pub struct MeshCounts {
    /// The document the counts were last checked against, with its uid and revision.
    document: Option<((u64, u64), Arc<Document>)>,
    /// Each counted asset, as it was then, with its files.
    assets: HashMap<u64, (ExportAsset, usize)>,
    /// How many assets had their files counted.
    #[cfg(any(test, feature = "testing"))]
    pub counted: usize,
}

impl MeshCounts {
    /// How many files the 3D assets `ids` of `doc`, at `document`, write together.
    pub fn files(&mut self, document: (u64, u64), doc: &Arc<Document>, ids: Vec<u64>) -> usize {
        if self.document.as_ref().is_none_or(|(at, _)| *at != document) {
            if self.document.as_ref().is_none_or(|((uid, _), was)| *uid != document.0 || !Self::draws_alike(was, doc)) {
                self.assets.clear();
            }
            self.document = Some((document, doc.clone()));
        }
        let ids: HashSet<u64> = ids.into_iter().collect();
        let mut files = 0;
        for a in doc.assets.iter().filter(|a| ids.contains(&a.id)) {
            files += match self.assets.get(&a.id) {
                Some((counted, n)) if counted.nodes == a.nodes && counted.format_3d == a.format_3d => *n,
                _ => {
                    #[cfg(any(test, feature = "testing"))]
                    {
                        self.counted += 1;
                    }
                    let n = vectorcraft_engine::cmd::mesh_file_count(doc, a).unwrap_or(0);
                    self.assets.insert(a.id, (a.clone(), n));
                    n
                }
            };
        }
        files
    }

    /// Whether `doc` holds the art of `was` and everything that can change how it draws: all but the assets and the
    /// artboards, which the dialog renames, and the export settings, which an export remembers.
    fn draws_alike(was: &Document, doc: &Document) -> bool {
        let mut updated = was.clone();
        updated.assets.clone_from(&doc.assets);
        updated.artboards.clone_from(&doc.artboards);
        updated.export_settings.clone_from(&doc.export_settings);
        was.layers.len() == doc.layers.len()
            && was.layers.iter().zip(&doc.layers).all(|(a, b)| Arc::ptr_eq(a, b))
            && updated.same_outside_layers(doc)
            && was.symbols.iter().zip(&doc.symbols).all(|(a, b)| a.dynamic == b.dynamic)
    }
}

impl ExportForScreensDialog {
    /// The cached layer rows when the settings choose the Layers tab.
    fn layers_for(&self, fields: &Map<String, Value>) -> Option<&Items<u64>> {
        self.doc.as_ref().filter(|_| text(fields, "tab") == "layers").map(Shown::layers)
    }

    /// Whether the format whose Format Settings show writes CMYK colors.
    pub fn settings_write_cmyk(&self) -> bool {
        screen_formats::settings_write_cmyk(&self.fields)
    }

    /// Looks up the folder Export to the Document's Folder exports to again when the document has another file: a save
    /// that finishes while the dialog is open gives it one without an edit.
    fn update_document_folder(&mut self, session: &vectorcraft_engine::Session) {
        let path = session.active().and_then(|st| st.path.as_deref());
        if self.doc_path.as_deref() != path {
            self.doc_path = path.map(str::to_string);
            self.doc_folder = session.document_export_folder();
        }
    }

    /// Counts the files the export writes when the export settings, the document or the export
    /// inputs changed since the last count, and shows the new count. If counting fails for settings
    /// with a PDF row, requests a repaint after a second and retries when at least a second has passed.
    /// A 3D asset's mesh files are counted again only when [`MeshCounts`] says so (0 when its textures can't be drawn).
    fn update_file_count(&mut self, session: &vectorcraft_engine::Session, ctx: &Context) {
        let active = session.active();
        let (settings, meshes) = selection_params(active.map(|st| &*st.doc), &self.fields, self.layers_for(&self.fields))
            .map_or((None, vec![]), |chosen| (chosen.pictures, chosen.meshes));
        let document = active.map(|st| (st.uid, st.revision));
        let mesh_files = active.map_or(0, |st| self.mesh_counts.files((st.uid, st.revision), &st.doc, meshes));
        if self.mesh_files != mesh_files {
            self.mesh_files = mesh_files;
            ctx.request_repaint();
        }
        let uses_profiles = settings.as_ref().is_some_and(has_pdf_row);
        let now = ctx.input(|i| i.time);
        let expired = uses_profiles && self.file_count() == 0 && self.files_computed_at.is_none_or(|last| now - last >= 1.0);
        let counted = |c: &FileCountInputs| c.settings == settings && c.document == document && c.exports.current(session);
        if expired || self.files.as_ref().is_none_or(|(c, _)| !counted(c)) {
            let files = settings.as_ref().map_or(0, |p| file_count(session, p));
            let inputs = FileCountInputs { settings, document, exports: ExampleExportInputs::of(session) };
            if self.files.as_ref().is_none_or(|(_, before)| *before != files) {
                ctx.request_repaint();
            }
            self.files = Some((inputs, files));
            self.files_computed_at = Some(now);
        }
        if uses_profiles && self.file_count() == 0 {
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        }
    }

    /// Has the next pass announce the counts of a bulk pick, which the pump has just updated.
    fn settle_bulk_pick(&mut self, ctx: &Context) {
        if std::mem::take(&mut self.bulk_picked) {
            self.announce_counts = true;
            ctx.request_repaint();
        }
    }

    /// How many picture files the export writes, as the pump last counted them (0 before it first did).
    fn file_count(&self) -> usize {
        self.files.as_ref().map_or(0, |(_, files)| *files)
    }

    /// Refreshes the example when the settings, document, presets, plug-ins, profile catalog, or
    /// filename clock change. Once a second has passed since the last computation, the next pass
    /// also refreshes the example to pick up untracked changes such as installed ICC profiles.
    fn update_example(&mut self, session: &vectorcraft_engine::Session, ctx: &Context) {
        let active = session.active();
        let document = active.map(|st| (st.uid, st.revision));
        let path = active.and_then(|st| st.path.as_deref());
        let document_changed = self.example_document != document;
        let fields_changed = self.example_fields.as_ref() != Some(&self.fields);
        let (settings_changed, previous_settings) = if document_changed || fields_changed {
            let chosen = selection_params(active.map(|st| &*st.doc), &self.fields, self.layers_for(&self.fields)).ok();
            let settings = chosen.and_then(|chosen| chosen.pictures).map(|p| (p, self.file_count()));
            let changed = self.example_settings != settings;
            let previous = std::mem::replace(&mut self.example_settings, settings);
            self.example_uses_clock = self
                .example_settings
                .as_ref()
                .is_some_and(|(p, _)| p.get("date").is_none_or(Value::is_null) && fileio::screen_name_uses_clock(text(p, "name")));
            self.example_uses_profiles = self.example_settings.as_ref().is_some_and(|(p, _)| has_pdf_row(p));
            (changed, previous)
        } else {
            (false, None)
        };
        if fields_changed {
            self.example_fields = Some(self.fields.clone());
        }
        if self.example_uses_clock || self.example_uses_profiles {
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        }
        let time = if self.example_uses_clock { fileio::screen_naming_time(session) } else { None };
        let prefs = &session.prefs;
        let plugin_revision = vectorcraft_plugins::registry::revision();
        let profiles_generation = vectorcraft_color::cms::profiles_generation();
        let export_inputs_changed = self.example_export_inputs.as_ref().is_none_or(|saved| {
            saved.plugin_revision != plugin_revision
                || saved.profiles_generation != profiles_generation
                || saved.pdf_presets != prefs.pdf_presets
                || saved.flattener_presets != prefs.flattener_presets
                || saved.screen_export_presets != prefs.screen_export_presets
        });
        if export_inputs_changed {
            self.example_export_inputs = Some(ExampleExportInputs {
                pdf_presets: prefs.pdf_presets.clone(),
                flattener_presets: prefs.flattener_presets.clone(),
                screen_export_presets: prefs.screen_export_presets.clone(),
                plugin_revision,
                profiles_generation,
            });
        }
        let inputs_changed = settings_changed || self.example_path.as_deref() != path || document_changed || export_inputs_changed;
        let clock_changed = self.example_time != time;
        let now = ctx.input(|i| i.time);
        let expired = self.example_computed_at.is_none_or(|last| now - last >= 1.0);
        if !inputs_changed && !clock_changed && !expired {
            return;
        }

        #[cfg(any(test, feature = "testing"))]
        {
            self.example_computations += 1;
        }
        // The file count as it is now: an export input change can change it without the settings.
        let settings = self.example_settings.clone().map(|(p, _)| (Value::Object(p), self.file_count()));
        let first_file = |settings: Option<&(Value, usize)>, time| {
            let Some((p, files)) = settings else { return String::new() };
            let name = fileio::screen_first_file_at(session, p, time).unwrap_or_default();
            if self.web && *files == 1 { name.rsplit('/').next().unwrap_or(&name).to_owned() } else { name }
        };
        let example = first_file(settings.as_ref(), time);
        self.example_computed_at = Some(now);
        // Announce a changed name after a tracked input change or when a refresh finds an untracked change.
        // The first example and filename clock changes alone are silent.
        if self.example.as_deref().unwrap_or_default() != example {
            if let Some(previous) = self.example.as_deref().filter(|_| !example.is_empty()) {
                self.example_changed |= if clock_changed
                    && inputs_changed
                    && let Some(previous_time) = self.example_time
                {
                    // Compare the new settings at the previous reading with the old name. If the settings changed,
                    // also compare the old settings at the current reading with the new name.
                    #[cfg(any(test, feature = "testing"))]
                    {
                        self.example_computations += 1;
                    }
                    if first_file(settings.as_ref(), Some(previous_time)) != previous {
                        true
                    } else if settings_changed {
                        #[cfg(any(test, feature = "testing"))]
                        {
                            self.example_computations += 1;
                        }
                        first_file(previous_settings.map(|(p, files)| (Value::Object(p), files)).as_ref(), time) != example
                    } else {
                        false
                    }
                } else {
                    inputs_changed || !clock_changed
                };
            }
            ctx.request_repaint();
        }
        (self.example, self.example_path, self.example_document, self.example_time) = (Some(example), path.map(str::to_owned), document, time);
    }

    /// Sets `boards`, `select` or `range` from outside the dialog, and the other two with it. `boards` takes one flag for
    /// each artboard. A range set while Select is All turns it to Range, whose text the export reads.
    fn set_boards_field(&mut self, field: &str, value: &Value) -> Result<(), String> {
        let n = self.doc.as_ref().map_or(0, |s| s.doc.artboards.len());
        let fields = &mut self.fields;
        match value {
            Value::Array(on) if on.len() != n => {
                return Err(format!("{}: it takes one true or false for each of the {n} artboards", FieldRefusal::Rejects(value).message(field)));
            }
            Value::Array(on) => check_boards(fields, &on.iter().map(|b| b.as_bool().unwrap_or(false)).collect::<Vec<_>>()),
            Value::String(select) if field == "select" => pick_select(fields, n, select),
            Value::String(range) => {
                type_range(fields, n, range);
                if text(fields, "select") == "all" && *range != range_text(&vec![true; n]) {
                    set_select(fields, "range");
                }
            }
            _ => return Err(FieldRefusal::Rejects(value).message(field)),
        }
        Ok(())
    }

    /// The saved and built-in format presets.
    fn preset_rows(&self) -> &[Value] {
        self.presets.as_array().map_or(&[], Vec::as_slice)
    }

    /// The left pane: the tabs, item selection, the view switch and file naming.
    fn items_pane(&mut self, ui: &mut Ui, fields: &mut Map<String, Value>) {
        let tab = TABS.iter().position(|k| *k == text(fields, "tab")).unwrap_or(0);
        // A tab set from the fields (`ui.dialog.set`) while the keyboard focus is on the grid or list of the tab shown
        // last (an item or its rename editor) takes away the editor or the item: the tab strip takes the keyboard focus,
        // so the next Enter goes to the strip and not to Export or Download. Focus that has already moved out of the
        // grid or list stays where it is.
        let interrupted = self.tab_shown.is_some_and(|shown| shown != tab)
            && ui.ctx().memory(|m| m.focused()).is_some_and(|id| {
                self.items_focus == Some(id)
                    || self.items_view_rect.is_some_and(|rect| ui.ctx().read_response(id).is_some_and(|r| rect.contains(r.rect.center())))
            });
        item_tabs(ui, fields, interrupted, self.extended);
        self.tab_shown = TABS.iter().position(|k| *k == text(fields, "tab")).or(Some(0));
        self.items_view_rect = None;
        match text(fields, "tab") {
            "assets" => self.asset_items(ui, fields),
            "layers" => self.layer_items(ui, fields),
            _ => self.artboard_items(ui, fields),
        }
        let names_off = self.only_3d(fields).then(asset_export::only_3d_names_reason);
        Row::new().wrap(true).show(ui, |ui, _| {
            let views = [
                Entry::new("grid".to_string(), tl!("Grid View")).icon(IconId::new("layout-grid")),
                Entry::new("list".to_string(), tl!("List View")).icon(IconId::new("dc-list-view")),
            ];
            let mut view = if text(fields, "view") == "list" { "list" } else { "grid" }.to_string();
            Segmented::new(tl!("View"), Bind::bound(&mut view), &views).show(ui);
            if view != text(fields, "view") {
                fields.insert("view".into(), json!(view));
            }
            if Button::new(tl!("Clear Selection")).show(ui).clicked() {
                clear_selection(self.doc.as_ref().map_or(0, |s| s.doc.artboards.len()), fields);
                self.bulk_picked = true;
            }
            let label = tl!("Prefix:");
            Field::new(label).sizing(Sizing::Content).enabled(names_off.is_none()).show(ui, |ui, _| {
                let prefix = text(fields, "prefix").to_string();
                let field = TextField::new(label, Bind::given(prefix.clone())).id_salt("efs-prefix");
                if let Some(p) = screen_formats::off_for(field, names_off).show(ui).value().filter(|p| **p != prefix) {
                    fields.insert("prefix".into(), json!(p));
                }
            });
        });
        let label = tl!("Filename Pattern");
        Field::new(label).sizing(Sizing::Content).enabled(names_off.is_none()).show(ui, |ui, _| {
            let pattern = text(fields, "name").to_owned();
            let field = TextField::new(label, Bind::given(pattern.clone())).id_salt("efs-name").placeholder("<name>-####");
            let edited = screen_formats::off_for(field, names_off).show(ui);
            if let Some(pattern) = edited.value().filter(|value| **value != pattern) {
                fields.insert("name".into(), json!(pattern));
            }
        });
        if self.extended {
            // A measuring run announces nothing, so it leaves the change for the run that draws.
            let changed = !measure::active(ui.ctx()) && std::mem::take(&mut self.example_changed);
            screen_extended::naming_row(ui, fields, self.example.as_deref().unwrap_or_default(), changed, names_off);
        }
    }

    /// The artboards, each with its checkbox, number and name; checking them picks them as the range
    /// (all of them: All). Disabled with Full Document. A name committed in the rename editor goes to
    /// the pump with the document it was typed in.
    fn artboard_items(&mut self, ui: &mut Ui, fields: &mut Map<String, Value>) {
        let Some(shown) = &self.doc else { return };
        let doc = &shown.doc;
        let mut on = boards(doc.artboards.len(), fields);
        let items = shown.artboards.get_or_init(|| Items::new(doc.artboards.iter().map(|a| (u64::from(a.id), a.name.clone())).collect()));
        let caption = |at: usize| format!("{}  {}", at + 1, items.rows.get(at).map_or("", |(_, name)| name.as_str()));
        let (drawing, thumbs) = ((shown.key.0, shown.key.1), &self.thumbs);
        // The artboard keeps its proportions, centered in the tile or the row's thumbnail.
        let paint = |at: usize, cx: &ContentPainterCx, rect: egui::Rect| match cached_artboard_thumb(
            doc,
            drawing,
            cx.painter.ctx(),
            at,
            &mut thumbs.borrow_mut(),
        ) {
            Some(tex) => {
                cx.picture(tex.id(), fit_rect(rect, tex.size_vec2()), egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), 0.0)
            }
            None => {
                cx.painter.rect_filled(rect, 0.0, egui::Color32::WHITE);
            }
        };
        let checked = |at: usize| on.get(at).copied().unwrap_or(false);
        let shelf = Shelf {
            tab: "artboards",
            items,
            enabled: text(fields, "select") != "full",
            rename: true,
            reveal: None,
            caption: &caption,
            checked: &checked,
            mesh: None,
            empty: None,
            paint: &paint,
        };
        let picks = shelf.show(ui, text(fields, "view") == "list", &mut self.leads[0], &mut self.items_focus);
        self.items_view_rect = picks.view_rect;
        for key in picks.toggled {
            if let Some(b) = items.index_of(&key).and_then(|at| on.get_mut(at)) {
                *b ^= true;
            }
        }
        if picks.rename_began {
            self.renaming_in = Some((shown.key.0, shown.reverts));
        }
        // The name goes to the document the rename began in.
        if let Some((key, name)) = picks.renamed
            && let Ok(board) = u32::try_from(key)
        {
            self.rename = Some((self.renaming_in.take().unwrap_or((shown.key.0, shown.reverts)), Renamed::Artboard(board), name));
        }
        if on != boards(doc.artboards.len(), fields) {
            check_boards(fields, &on);
        }
    }

    /// The Assets tab: each asset's thumbnail with its checkbox and name, a 3D asset's marked 3D with its mesh
    /// format; a note without assets. A name committed in the rename editor goes to the pump with the document it was
    /// typed in, as an artboard's does.
    fn asset_items(&mut self, ui: &mut Ui, fields: &mut Map<String, Value>) {
        let Some(shown) = &self.doc else { return };
        let (key, reverts, doc) = (shown.key, shown.reverts, &*shown.doc);
        let mut on = checked_assets(Some(doc), fields);
        let checked_ids: HashSet<_> = on.iter().copied().collect();
        let items = shown.assets.get_or_init(|| Items::new(doc.assets.iter().map(|a| (a.id, a.name.clone())).collect()));
        let caption = |at: usize| items.rows.get(at).map(|(_, name)| name.clone()).unwrap_or_default();
        let paint = |at: usize, cx: &ContentPainterCx, rect: egui::Rect| {
            if let Some(a) = doc.assets.get(at) {
                crate::panels::asset_export::paint_thumb(&cx.painter, (key.0, key.1), &shown.doc, a, rect);
            }
        };
        let checked = |at: usize| items.rows.get(at).is_some_and(|(id, _)| checked_ids.contains(id));
        let mesh: &dyn Fn(usize) -> Option<&'static str> = &|at| doc.assets.get(at).and_then(|a| a.format_3d.as_deref()).map(fileio::format_3d_label);
        let shelf = Shelf {
            tab: "assets",
            items,
            enabled: true,
            rename: true,
            reveal: fields.get("__scrollTo").and_then(Value::as_u64).filter(|id| items.index_of(id).is_some()),
            caption: &caption,
            checked: &checked,
            mesh: doc.assets.iter().any(|a| a.format_3d.is_some()).then_some(mesh),
            empty: Some(no_assets()),
            paint: &paint,
        };
        let picks = shelf.show(ui, text(fields, "view") == "list", &mut self.leads[1], &mut self.items_focus);
        self.items_view_rect = picks.view_rect;
        if picks.rename_began {
            self.renaming_in = Some((key.0, reverts));
        }
        if let Some((id, name)) = picks.renamed {
            self.rename = Some((self.renaming_in.take().unwrap_or((key.0, reverts)), Renamed::Asset(id), name));
        }
        let toggled = !picks.toggled.is_empty();
        for id in picks.toggled {
            if on.contains(&id) {
                on.retain(|a| *a != id);
            } else {
                on.push(id);
            }
        }
        // The grid reveals the asset once; the request is then spent.
        fields.remove("__scrollTo");
        if toggled && on != checked_assets(Some(doc), fields) {
            fields.insert("assets".into(), json!(on));
        }
    }

    /// The Layers tab: each layer's art with its checkbox and name, a sublayer's after the names of the layers it is in; a
    /// note without layers that show art. The Layers panel renames them.
    fn layer_items(&mut self, ui: &mut Ui, fields: &mut Map<String, Value>) {
        let Some(shown) = &self.doc else { return };
        let (key, doc) = (shown.key, &shown.doc);
        let items = shown.layers();
        let mut on = listed(fields, "layers");
        let caption = |at: usize| items.rows.get(at).map(|(_, name)| name.clone()).unwrap_or_default();
        let paint = |at: usize, cx: &ContentPainterCx, rect: egui::Rect| {
            if let Some((id, name)) = items.rows.get(at) {
                // The picture of an asset of the layer. Its id counts down from the last one, away from those of the assets,
                // whose pictures are kept beside it.
                let art = ExportAsset { id: u64::MAX - id, name: name.clone(), nodes: vec![NodeId(*id)], format_3d: None };
                asset_export::paint_thumb(&cx.painter, (key.0, key.1), doc, &art, rect);
            }
        };
        let picks = {
            let checked = |at: usize| items.rows.get(at).is_some_and(|(id, _)| on.contains(id));
            let shelf = Shelf {
                tab: "layers",
                items,
                enabled: true,
                rename: false,
                reveal: None,
                caption: &caption,
                checked: &checked,
                mesh: None,
                empty: Some(no_layers()),
                paint: &paint,
            };
            shelf.show(ui, text(fields, "view") == "list", &mut self.leads[2], &mut self.items_focus)
        };
        self.items_view_rect = picks.view_rect;
        if picks.toggled.is_empty() {
            return;
        }
        for id in picks.toggled {
            if !on.remove(&id) {
                on.insert(id);
            }
        }
        let on: Vec<u64> = items.rows.iter().map(|(id, _)| *id).filter(|id| on.contains(id)).collect();
        fields.insert("layers".into(), json!(on));
    }

    /// Whether the Assets tab would export 3D assets alone: every checked asset is one or, with nothing checked, every
    /// asset listed. The settings of pictures (format rows, names and sub-folders) then apply to nothing and are off.
    fn only_3d(&self, fields: &Map<String, Value>) -> bool {
        let doc = self.doc.as_ref().map(|s| &*s.doc).filter(|_| text(fields, "tab") == "assets");
        doc.is_some_and(|doc| asset_export::only_3d(doc, &checked_assets(Some(doc), fields)))
    }

    /// The right column: Select, Export to, Export PDFs As, the format rows and Save Preset's name; or
    /// the Format Settings while `__settings` names a format. The settings close when only 3D assets are left checked.
    fn options_pane(&mut self, ui: &mut Ui, fields: &mut Map<String, Value>) {
        let only_3d = self.only_3d(fields);
        if only_3d && !text(fields, "__settings").is_empty() {
            fields.insert("__settings".into(), json!(""));
        }
        // Save Preset… shows the name's row from the next pass on: this pass measured the pane without it, and would
        // cut the row off.
        let naming = fields.contains_key("__savePreset");
        // The labeled rows share one label column, and the check boxes among them start where the controls do.
        let labeled = || FieldGroup::new(tl!("Export Settings"));
        if settings_shown(fields) {
            labeled().show(ui, |ui, _| {
                let picking = screen_formats::settings(ui, fields, &self.pdf_presets, self.drawn_colors.as_ref());
                // A second pass of the frame has no press: only a request replaces what the first pass asked for.
                if picking.is_some() {
                    self.color_request = picking;
                }
            });
        } else if self.extended {
            labeled().show(ui, |ui, _| {
                self.place_options(ui, fields, only_3d);
                self.format_options(ui, fields, only_3d, naming);
            });
        } else {
            // Without the Folders list no row of Export to has a label beside it: its check boxes and Scale and Format
            // stay at the pane's edge.
            self.place_options(ui, fields, only_3d);
            labeled().show(ui, |ui, _| self.format_options(ui, fields, only_3d, naming));
        }
        if !naming && fields.contains_key("__savePreset") {
            ui.ctx().request_repaint();
        }
    }

    /// All Assets, or All Layers on the Layers tab: checked while every item of the tab is, mixed while only some are, and
    /// disabled without items. A click checks every item or, when all of them are checked, none.
    fn check_all(&mut self, ui: &mut Ui, fields: &mut Map<String, Value>) {
        let doc = self.doc.as_ref().map(|s| &*s.doc);
        let (key, label, all, checked, empty) = if text(fields, "tab") == "layers" {
            let layers = self.layers_for(fields);
            let all: Vec<u64> = layers.into_iter().flat_map(|items| &items.rows).map(|(id, _)| *id).collect();
            ("layers", tl!("All Layers"), all, checked_layers(layers, fields).len(), no_layers())
        } else {
            let all = doc.map(|doc| doc.assets.iter().map(|a| a.id).collect()).unwrap_or_default();
            ("assets", tl!("All Assets"), all, checked_assets(doc, fields).len(), no_assets())
        };
        let state = if checked > 0 && checked < all.len() { Mixed::Mixed } else { Mixed::Same(checked > 0) };
        // A drag across check boxes sets those of one group: a group of its own leaves Use Artboard Size out of this one's.
        Stack::new().toggle_sweep().show(ui, |ui, _| {
            let check = Checkbox::new(Bind::given(state)).label(label);
            let out = screen_formats::off_for(check, all.is_empty().then_some(empty)).show(ui);
            if let Some(&on) = out.events.committed() {
                fields.insert(key.into(), if on { json!(all) } else { json!([]) });
                self.bulk_picked = true;
            }
        });
    }

    /// Export Preset (with More Options), Select (for artboards) or All Assets or All Layers with Use Artboard Size, and
    /// Export to. Use Artboard Size and the sub-folder controls are disabled while `only_3d`: only 3D assets are checked.
    fn place_options(&mut self, ui: &mut Ui, fields: &mut Map<String, Value>, only_3d: bool) {
        let extended = self.extended;
        if extended {
            let presets = self.presets.as_array().map_or(&[][..], Vec::as_slice);
            if let Some(pick) = screen_extended::export_preset_row(ui, fields, presets, &mut self.focus_preset_name) {
                self.pending = Some(pick);
            }
        }
        if on_artboards(fields) {
            let n = self.doc.as_ref().map_or(0, |s| s.doc.artboards.len());
            let before = text(fields, "select").to_owned();
            crate::panels::section(tl!("Select:")).show(ui, |ui, _| select_options(ui, fields, n));
            self.bulk_picked |= text(fields, "select") != before;
        } else {
            self.check_all(ui, fields);
            let off = only_3d.then(asset_export::only_3d_reason);
            if let Some(on) = screen_formats::artboard_size_check(ui, flag(fields, "artboardSize"), off) {
                fields.insert("artboardSize".into(), json!(on));
            }
        }
        let (web, doc_folder) = (self.web, self.doc_folder.as_deref());
        let off = only_3d.then(asset_export::only_3d_names_reason);
        crate::panels::section(tl!("Export to:")).show(ui, |ui, _| destination(ui, fields, web, doc_folder, extended, off));
    }

    /// Export PDFs As, the Preset list (with More Options), the format rows and, while `naming`, Save Preset's name. The
    /// Preset list and the format rows are disabled while `only_3d`: only 3D assets are checked.
    fn format_options(&mut self, ui: &mut Ui, fields: &mut Map<String, Value>, only_3d: bool, naming: bool) {
        let off = only_3d.then(asset_export::only_3d_reason);
        pdf_mode(ui, fields);
        if self.extended {
            screen_extended::platform_row(ui, fields, off);
        }
        let presets = self.presets.as_array().map_or(&[][..], Vec::as_slice);
        let mut picked = None;
        let mut menu = |ui: &mut Ui, fields: &mut Map<String, Value>| {
            if let Some(pick) = screen_formats::preset_menu_of(presets, ui, fields) {
                picked = Some(pick);
            }
        };
        screen_formats::rows(ui, fields, Some(&mut menu), off);
        let saved = if naming { screen_formats::save_preset_row(ui, fields, &mut self.focus_preset_name) } else { None };
        if let Some(pick) = picked.or(saved) {
            self.pending = Some(pick);
        }
    }
}

/// What the grid or the list of the left pane reported.
#[derive(Default)]
struct Picks {
    /// The items whose check flipped.
    toggled: Vec<u64>,
    /// A rename began.
    rename_began: bool,
    /// The bounds of the grid or list shown in this pass.
    view_rect: Option<egui::Rect>,
    /// A committed rename: the item and the name typed.
    renamed: Option<(u64, String)>,
}

/// The items of the left pane, as the grid or the list shows them: each with its picture
/// (`paint`), caption and check box, by display position.
#[derive(Clone, Copy)]
struct Shelf<'a> {
    /// The tab the items are on (its `tab` value): the grid and the list of each tab keep their own rename editor and
    /// scroll position.
    tab: &'static str,
    items: &'a Items<u64>,
    enabled: bool,
    /// The items can be renamed here.
    rename: bool,
    /// The item to scroll to.
    reveal: Option<u64>,
    caption: &'a dyn Fn(usize) -> String,
    checked: &'a dyn Fn(usize) -> bool,
    /// The mesh format of a 3D item, with items that can be 3D.
    mesh: Option<&'a dyn Fn(usize) -> Option<&'static str>>,
    /// What it says without items.
    empty: Option<&'static str>,
    paint: &'a dyn Fn(usize, &ContentPainterCx, egui::Rect),
}

impl Shelf<'_> {
    /// Shows the items as a list of rows (`list`) or a grid of tiles in a sunken frame, with the checked items
    /// selected → what the user did to them. `lead` holds the selection's lead and anchor from pass to pass; its
    /// items are the checked ones.
    fn show(self, ui: &mut Ui, list: bool, lead: &mut Selection<u64>, focus: &mut Option<egui::Id>) -> Picks {
        let Shelf { tab, items, enabled, rename, reveal, caption, checked, mesh, empty, paint } = self;
        let mesh_of = |at: usize| mesh.and_then(|mesh| mesh(at));
        let mut picks = Picks::default();
        let at = |key: &u64| items.index_of(key).unwrap_or(usize::MAX);
        let state = |at: usize| if checked(at) { ToggleState::On } else { ToggleState::Off };
        let mut selection = Selection::new((0..items.len()).filter(|at| checked(*at)).map(|at| items.key(at)).collect(), lead.lead, lead.anchor);
        let view_rect = if list {
            let mut columns =
                vec![ColumnSpec::toggle(CHECK, Label::Empty, ToggleColumn::default()), ColumnSpec::new(NAME, Label::Empty, ColumnWidth::fill(1.0))];
            if mesh.is_some() {
                columns.push(ColumnSpec::new(MESH, Label::Empty, ColumnWidth::Content));
            }
            let mut view = List::<u64>::new(tl!("Export for Screens"))
                .id_salt(("efs-items", tab, "list"))
                .surface(SurfaceKind::Sunken)
                .pad(Pad::Control)
                .header(false)
                .space(SpaceAction::ToggleCell)
                .columns(columns)
                .rename(rename)
                .rename_column(NAME)
                .enabled(enabled)
                .min_rows(LIST_ROWS)
                .max_rows(LIST_ROWS)
                .selection(Bind::bound(&mut selection));
            if let Some(empty) = empty {
                view = view.empty(empty);
            }
            let out = view.show_items(ui, items, &mut |key, icx| {
                let at = at(key);
                let name = caption(at);
                let row = ListRow::new(name.clone())
                    .cells(icx.cells())
                    .toggle(ToggleCell::check(CHECK, state(at), name))
                    .thumb(ThumbSize::Medium, move |cx, rect| paint(at, cx, rect));
                match mesh_of(at) {
                    Some(format) => row.cell(MESH, format!("3D {format}")),
                    None => row,
                }
            });
            for event in out.events {
                match event {
                    CollectionEvent::Toggle(edit) => {
                        if let Some(SweepStep::Flip(toggle)) = SweepApply::default().feed(&edit) {
                            picks.toggled.push(toggle.key);
                        }
                    }
                    other => picks.rename(&other),
                }
            }
            out.response.rect
        } else {
            let mut grid = TileGrid::<u64>::new(tl!("Export for Screens"))
                .id_salt(("efs-items", tab, "grid"))
                .surface(SurfaceKind::Sunken)
                .pad(Pad::Control)
                .checks(true)
                .rename(rename)
                .label_double_click_rename(rename)
                .enabled(enabled)
                .min_rows(GRID_ITEMS)
                .max_rows(GRID_ITEMS)
                .selection(Bind::bound(&mut selection));
            if let Some(key) = reveal {
                grid = grid.reveal(key);
            }
            // Every tile keeps the line a 3D asset's format takes, so the tiles stay the same height.
            if mesh.is_some() {
                grid = grid.detail_line();
            }
            if let Some(empty) = empty {
                grid = grid.empty(empty);
            }
            let out = grid.show_items(ui, items, &mut |key, _| {
                let at = at(key);
                let tile = Tile::new(caption(at)).check(state(at)).thumb(ThumbAspect::SQUARE, move |cx, rect| paint(at, cx, rect));
                match mesh_of(at) {
                    Some(format) => tile.badge(asset_export::badge_3d()).detail(format),
                    None => tile,
                }
            });
            for event in out.response.events {
                match event {
                    CollectionEvent::Item(key, TilePartEvent::Check { .. }) => picks.toggled.push(key),
                    other => picks.rename(&other),
                }
            }
            out.response.response.rect
        };
        picks.view_rect = Some(view_rect);
        *focus = ui.ctx().memory(|m| m.focused()).filter(|id| {
            *focus == Some(*id) || picks.rename_began || ui.ctx().read_response(*id).is_some_and(|r| view_rect.contains(r.rect.center()))
        });
        // A click picks the item it lands on as the lead; the checks alone say which items are selected.
        (lead.lead, lead.anchor) = (selection.lead, selection.anchor);
        // Space on a selected item flips that item first and then the other selected items to the same value. The
        // selection here is every checked item, so only the first item's flips are kept.
        if let Some(&first) = picks.toggled.first() {
            picks.toggled.retain(|key| *key == first);
        }
        picks
    }
}

impl Picks {
    /// Takes what a rename `event` says: that it began, or the item and the name it committed.
    fn rename<E>(&mut self, event: &CollectionEvent<u64, E>) {
        let CollectionEvent::Rename(edit) = event else { return };
        match edit.phase() {
            Some(GesturePhase::Begin) => self.rename_began = true,
            Some(GesturePhase::Commit) | None => {
                if let Some(rename) = edit.value() {
                    self.renamed = Some((rename.key, rename.name.clone()));
                }
            }
            _ => {}
        }
    }
}

/// Select: All or a Range (which checks the artboards it names), Include Bleed, Include Artboard
/// Fill and Full Document, for `n` artboards.
fn select_options(ui: &mut Ui, fields: &mut Map<String, Value>, n: usize) {
    let before = text(fields, "select").to_string();
    let mut select = before.clone();
    let mut range = None;
    RadioGroup::new(tl!("Select:"), Bind::bound(&mut select)).show(ui, |ui, _| {
        Stack::new().show(ui, |ui, _| {
            Row::new().show(ui, |ui, _| {
                Radio::new("all".to_string()).label(tl!("All")).show(ui);
                Radio::new("range".to_string()).label(tl!("Range:")).show(ui);
                let shown = text(fields, "range").to_string();
                let typed = TextField::new(tl!("Range:"), Bind::given(shown.clone())).id_salt("efs-range").enabled(before == "range").show(ui);
                range = typed.value().filter(|r| **r != shown).cloned();
            });
            Row::new().show(ui, |ui, _| {
                check(ui, fields, "includeBleed", tl!("Include Bleed"), None);
                check(ui, fields, "includeArtboardFill", tl!("Include Artboard Fill"), None);
            });
            Radio::new("full".to_string()).label(tl!("Full Document")).show(ui);
        });
    });
    if select != before {
        pick_select(fields, n, &select);
    }
    if let Some(range) = range {
        type_range(fields, n, &range);
    }
}

/// A check box over flag `key`, disabled for the reason in `off`.
fn check(ui: &mut Ui, fields: &mut Map<String, Value>, key: &str, label: &'static str, off: Option<&'static str>) {
    let mut on = flag(fields, key);
    screen_formats::off_for(Checkbox::new(Bind::bound(&mut on)).label(label), off).show(ui);
    if on != flag(fields, key) {
        fields.insert(key.into(), json!(on));
    }
}

/// The folder the files go to (typed or picked) and Export to the Document's Folder, which shows the document's folder
/// `doc_folder` in the disabled row; the row stays the user's in a document without one.
fn export_folder_row(ui: &mut Ui, fields: &mut Map<String, Value>, doc_folder: Option<&str>) {
    let own = doc_folder.filter(|_| flag(fields, "documentFolder"));
    let mut folder = own.unwrap_or_else(|| text(fields, "folder")).to_string();
    let row = PathRow::new(tl!("Export to:"), Bind::bound(&mut folder)).pick(PickRequest::folder("export-for-screens"));
    let row = ui.add_enabled_ui(own.is_none(), |ui| row.show(ui)).inner;
    let changed = row.picked.or_else(|| own.is_none().then_some(folder));
    if let Some(folder) = changed.filter(|folder| folder != text(fields, "folder")) {
        fields.insert("folder".into(), json!(folder));
    }
    let mut on = flag(fields, "documentFolder");
    Checkbox::new(Bind::bound(&mut on))
        .label(tl!("Export to the Document's Folder"))
        .tooltip(tl!(
            "Exports to the folder the document is saved in. A document that was never saved, or was opened from a temporary or cloud storage folder, exports to the folder above."
        ))
        .show(ui);
    if on != flag(fields, "documentFolder") {
        fields.insert("documentFolder".into(), json!(on));
    }
}

/// Export to: the folder with Export to the Document's Folder ([`export_folder_row`]), Open Location after Export, and
/// Create Sub-folders, a folder per scale or per format; the web downloads instead. With the `extended` options, the
/// Folders list of every folder mode takes the place of Create Sub-folders. With `off` the sub-folder
/// controls are disabled for that reason.
fn destination(ui: &mut Ui, fields: &mut Map<String, Value>, web: bool, doc_folder: Option<&str>, extended: bool, off: Option<&'static str>) {
    if web {
        Text::new(tl!("Your browser downloads the files (several as one .zip).")).shade(Shade::Muted).show(ui);
    } else {
        export_folder_row(ui, fields, doc_folder);
        check(ui, fields, "openLocation", tl!("Open Location after Export"), None);
    }
    if extended {
        screen_extended::folders_row(ui, fields, off);
        return;
    }
    let before = (flag(fields, "subfolders"), text(fields, "subfolderBy").to_string());
    check(ui, fields, "subfolders", tl!("Create Sub-folders"), off);
    // The item folders of More Options are neither Scale nor Format: neither is selected, and a click on either one
    // replaces them.
    let shown = match folders(fields) {
        "item" | "itemFormat" => "",
        _ if before.1 == "format" => "format",
        _ => "scale",
    };
    let mut by = shown.to_string();
    let choice = RadioGroup::new(tl!("Create Sub-folders"), Bind::bound(&mut by)).enabled(flag(fields, "subfolders"));
    screen_formats::off_for(choice, off).show(ui, |ui, _| {
        Row::new().show(ui, |ui, _| {
            Radio::new("scale".to_string()).label(tl!("Scale")).show(ui);
            Radio::new("format".to_string()).label(tl!("Format")).show(ui);
        });
    });
    let picked = by != shown;
    if by != before.1 && !by.is_empty() {
        fields.insert("subfolderBy".into(), json!(by));
    }
    // A change to the sub-folder controls replaces an applied preset's item folders.
    if picked || flag(fields, "subfolders") != before.0 {
        fields.remove("__itemFolders");
    }
}

/// Export PDFs As: one file of every chosen artboard, or a file each.
fn pdf_mode(ui: &mut Ui, fields: &mut Map<String, Value>) {
    let on = pdfs_enabled(fields);
    let mut pdfs = if text(fields, "pdfs") == "single" { "single" } else { "multiple" }.to_string();
    Field::new(tl!("Export PDFs As:")).enabled(on).show(ui, |ui, _| {
        RadioGroup::new(tl!("Export PDFs As:"), Bind::bound(&mut pdfs)).enabled(on).show(ui, |ui, _| {
            Row::new().show(ui, |ui, _| {
                Radio::new("single".to_string()).label(tl!("Single File")).show(ui);
                Radio::new("multiple".to_string()).label(tl!("Multiple Files")).show(ui);
            });
        });
    });
    if pdfs != text(fields, "pdfs") {
        fields.insert("pdfs".into(), json!(pdfs));
    }
}

impl StackDialog for ExportForScreensDialog {
    type Result = Map<String, Value>;

    fn id(&self) -> DialogId {
        dialog_id(KIND)
    }

    fn key(&self) -> Option<&str> {
        Some(KIND)
    }

    /// Files the fields as OK does, and closes with them once `pump` exported them.
    fn confirm(&mut self, _: &Context) -> Option<Map<String, Value>> {
        if self.held.is_accepted() {
            return self.held.finish();
        }
        if self.held.is_waiting() || selection_params(self.doc.as_ref().map(|s| &*s.doc), &self.fields, self.layers_for(&self.fields)).is_err() {
            return None;
        }
        self.held.file(self.fields.clone());
        None
    }

    fn held_state(&self) -> Option<HeldOk> {
        self.held.state()
    }

    fn drawn_colors(&mut self, drawn: Option<DrawnColors>) {
        self.drawn_colors = drawn;
    }

    fn take_color_request(&mut self) -> Option<ColorRequest> {
        let (format, request) = self.color_request.take()?;
        self.coloring = Some(format);
        Some(request)
    }

    /// Writes the picked color into the settings of the format that asked, whichever format shows now.
    fn answer_color(&mut self, key: &str, color: Srgba) {
        if let Some(format) = self.coloring.take() {
            screen_formats::answer_color(&mut self.fields, format, key, color);
        }
    }

    fn json_fields(&self) -> Option<Value> {
        let mut fields: Map<_, _> = self.fields.iter().filter(|(k, _)| SETTABLE.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
        fields.insert("folders".into(), json!(folders(&self.fields)));
        Some(Value::Object(fields))
    }

    super::batch::sets_all_or_none!(fields);

    /// For `ui.dialog.set`: `exportPreset` applies the preset it names as the ☰ menu does, and an
    /// unknown name leaves the dialog as it was; `subfolders` and `subfolderBy` end an applied
    /// preset's item folders.
    fn set_json_field(&mut self, _: &Context, field: &str, value: Value) -> Result<(), String> {
        if !SETTABLE.contains(&field) {
            return Err(FieldRefusal::Unknown.message(field));
        }
        if !accepts_field_value(field, &value) {
            return Err(FieldRefusal::Rejects(&value).message(field));
        }
        if field == "counterStart" {
            let max = screen_extended::MAX_COUNTER_START;
            let Some(counter) = value.as_f64().map(super::form::typed_number).filter(|n| n.as_u64().is_some_and(|n| n <= max)) else {
                return Err(FieldRefusal::Rejects(&value).message(field));
            };
            self.fields.insert(field.into(), counter);
        } else if field == "folders" {
            if !value.as_str().is_some_and(|mode| screen_extended::set_folders(&mut self.fields, mode)) {
                return Err(FieldRefusal::Rejects(&value).message(field));
            }
        } else if field == "exportPreset" {
            let mut next = self.fields.clone();
            next.insert(field.into(), value);
            screen_formats::preset_set(self.preset_rows(), &mut next)?;
            self.fields = next;
        } else if matches!(field, "boards" | "select" | "range") {
            // The three describe one choice of artboards: each sets the others as its control does.
            self.set_boards_field(field, &value)?;
        } else {
            // A change to the sub-folder controls replaces an applied preset's item folders, as in the dialog.
            if matches!(field, "subfolders" | "subfolderBy") {
                self.fields.remove("__itemFolders");
            }
            self.fields.insert(field.into(), value);
        }
        Ok(())
    }

    fn show(&mut self, ui: &mut Ui, _: &DialogStack) -> Option<DialogResult<Map<String, Value>>> {
        let doc = self.doc.as_ref().map(|s| Arc::clone(&s.doc));
        let ok = match (self.web, text(&self.fields, "tab")) {
            (true, _) => tl!("Download"),
            (false, "assets") => tl!("Export Asset"),
            (false, "layers") => tl!("Export Layer"),
            (false, _) => tl!("Export Artboard"),
        };
        let chosen = selection_params(doc.as_deref(), &self.fields, self.layers_for(&self.fields)).err();
        let mut fields = std::mem::take(&mut self.fields);
        let mut held = std::mem::take(&mut self.held);
        let mut dialog =
            FormDialog::new(tl!("Export for Screens"), Bind::bound(&mut fields)).ok_label(ok).ok_enabled(chosen.is_none()).held(&mut held);
        if self.web {
            // Keep the first artboard visible when the web dialog opens in a short viewport.
            dialog = dialog.shaped(|surface| surface.initial_focus(Initial::First));
        }
        if let Some(reason) = chosen {
            dialog = dialog.ok_reason(reason);
        }
        let shown = dialog.show(ui, |ui, _, fields| {
            Grid::new(PANES).cells(CellAlign::Top).gap(Gap::Section).fill_width().show(ui, |ui, _| {
                Stack::new().show(ui, |ui, _| self.items_pane(ui, fields));
                // The options column is at least as wide as a dock column, so the Save Preset row stays above the file
                // count when the gaps between items and rows are wider.
                Stack::new().least_width(LeastWidth::DockColumn).show(ui, |ui, _| self.options_pane(ui, fields));
            });
            let picked = picked(doc.as_deref(), fields, self.layers_for(fields));
            let files = self.file_count() + self.mesh_files;
            let status = crate::i18n::fmt(
                tl!("Selected: {n}, Total number of files to export: {m}"),
                &[("n", &picked.to_string()), ("m", &files.to_string())],
            );
            // A measuring run announces nothing, so it leaves the counts for the run that draws. After another pick in this
            // pass the file count is still that of the last one.
            if !measure::active(ui.ctx()) && !self.bulk_picked && std::mem::take(&mut self.announce_counts) {
                announce(ui.ctx(), status.clone(), Politeness::Polite);
            }
            Row::new().wrap(true).show(ui, |ui, _| {
                let more = ToggleButton::new(tl!("More Options"), Bind::given(self.extended))
                    .icon(IconId::new("chevron_down"))
                    .on_icon(IconId::new("chevron_up"))
                    .tooltip(crate::prefs_dialog::moved::description("exportForScreensExtended"))
                    // The options it opens are not on the page of Format Settings.
                    .enabled(!settings_shown(fields))
                    .show(ui);
                // A second pass of the frame has no press: only a press replaces what the first pass asked for.
                if let Some(&on) = more.value() {
                    ui.ctx().data_mut(|data| data.insert_temp(egui::Id::unique(EXTENDED_PICKED), on));
                }
                Text::new(status.clone()).shade(Shade::Muted).show(ui);
            });
            let in_use = if self.extended { None } else { screen_extended::choices_in_use(fields) };
            if let Some(line) = &in_use {
                if self.in_use != in_use {
                    announce(ui.ctx(), line.clone(), Politeness::Polite);
                }
                Text::new(line.clone()).shade(Shade::Muted).show(ui);
            }
            self.in_use = in_use;
            selection_params(doc.as_deref(), fields, self.layers_for(fields)).is_ok()
        });
        self.fields = fields;
        self.held = held;
        match (shown.accepted, shown.closed) {
            (Some(fields), _) => Some(DialogResult::Ok(fields)),
            (None, Some(_)) => Some(DialogResult::Cancel),
            (None, None) => None,
        }
    }
}

/// Runs once a frame while the dialog is open: gives it the active document, its artboards'
/// thumbnails and the presets when they changed, applies a preset the ☰ menu or Save Preset picked,
/// renames an artboard whose name was committed in the document it was typed in, and exports the
/// fields OK filed (a failure refuses OK with its reason and the dialog stays open).
pub fn pump(app: &mut VectorcraftApp, ctx: &Context) {
    let Some(dialogs) = app.dialogs() else { return };
    let id = dialog_id(KIND);
    // The export ran when OK was filed: the closed dialog's answer is not read.
    let _ = dialogs.with(|host| host.take_by_id::<ExportForScreensDialog>(id));
    let key = app.session().active().map(|st| artboards_key(st.uid, st.revision));
    let contents = app.session().active().map(|st| (st.uid, st.reverts));
    let pdf_presets = pdf::presets(app.session());
    // Set before the dialog reads the preference below, so the options show in the next pass.
    if let Some(on) = ctx.data_mut(|data| data.remove_temp::<bool>(egui::Id::unique(EXTENDED_PICKED))) {
        if let Err(e) = crate::prefs_dialog::moved::set(app, "exportForScreensExtended", on) {
            app.status(e);
        }
        ctx.request_repaint();
    }
    let saved = &app.session().prefs.screen_export_presets;
    let extended = app.session().prefs.export_for_screens_extended;
    let Some((shown, shown_contents, pending, rename, filed)) = dialogs.with(|host| {
        let d = host.get_mut_by_id::<ExportForScreensDialog>(id)?;
        screen_formats::preset_list(&mut d.presets, saved);
        if d.pdf_presets != pdf_presets {
            d.pdf_presets = pdf_presets;
        }
        if d.extended != extended {
            d.extended = extended;
            ctx.request_repaint();
        }
        d.update_document_folder(app.session());
        Some((d.doc.as_ref().map(|s| s.key), d.doc.as_ref().map(|s| (s.key.0, s.reverts)), d.pending.take(), d.rename.take(), d.held.take()))
    }) else {
        return;
    };
    if shown != key {
        let (doc, thumbs) = document_view(app, ctx);
        dialogs.with(|host| {
            if let Some(d) = host.get_mut_by_id::<ExportForScreensDialog>(id) {
                (d.doc, d.thumbs) = (doc, RefCell::new(thumbs));
            }
        });
    }
    dialogs.with(|host| {
        if let Some(d) = host.get_mut_by_id::<ExportForScreensDialog>(id) {
            d.update_file_count(app.session(), ctx);
            d.settle_bulk_pick(ctx);
            if extended {
                d.update_example(app.session(), ctx);
            }
        }
    });
    if let Some(pick) = pending
        && let Some(mut fields) = dialogs.with(|host| host.get_mut_by_id::<ExportForScreensDialog>(id).map(|d| std::mem::take(&mut d.fields)))
    {
        screen_formats::preset_pick(app, &mut fields, pick);
        dialogs.with(|host| {
            if let Some(d) = host.get_mut_by_id::<ExportForScreensDialog>(id) {
                d.fields = fields;
            }
        });
    }
    // A name typed in another drawing or in content discarded by File Revert is dropped.
    if let Some((origin, renamed, name)) = rename
        && contents == Some(origin)
    {
        match renamed {
            Renamed::Artboard(board) => rename_artboard(app, board, &name),
            Renamed::Asset(asset) => rename_asset(app, asset, &name),
        }
    }
    if let Some(fields) = filed {
        // OK validated its selection against the loaded contents shown before refreshing.
        let answer = if shown_contents == contents {
            export(app, &fields).map_err(Label::from)
        } else {
            Err(Label::from(tl!("The active document changed. Review the export selection and try again.")))
        };
        dialogs.with(|host| {
            if let Some(d) = host.get_mut_by_id::<ExportForScreensDialog>(id) {
                d.held.answer(answer);
            }
        });
    }
}

/// The Artboards and Assets tabs, and Layers with `layers` or while it is the tab shown; a pick writes `tab`. The strip
/// takes the keyboard focus when `take_focus`.
pub fn item_tabs(ui: &mut Ui, fields: &mut Map<String, Value>, take_focus: bool, layers: bool) {
    let shown = TABS.iter().position(|k| *k == text(fields, "tab")).unwrap_or(0);
    let mut titles = vec![(0, tl!("Artboards").to_string()), (1, tl!("Assets").to_string())];
    if layers || shown == 2 {
        titles.push((2, tl!("Layers").to_string()));
    }
    let titles = Items::new(titles);
    let mut strip = TabStrip::new(tl!("Export for Screens")).id_salt("efs-tabs").kind(TabKind::Text).shown(shown).natural_height(true);
    if take_focus {
        strip = strip.request_focus(FocusRequest::Take);
    }
    let out = strip.show_items(ui, &titles, &mut |k, _| Tab::new(titles.name(*k)).id_salt(("efs-tab", *k)));
    if let Some(k) = crate::tab_picks::picked_tab(out, Some(&shown)).and_then(|k| TABS.get(k)) {
        fields.insert("tab".into(), json!(k));
    }
}

/// Items keyed by `K`, with their names, in display order.
struct Items<K> {
    rows: Vec<(K, String)>,
    by_key: HashMap<K, usize>,
}

impl<K: Copy + Eq + Hash> Items<K> {
    fn new(rows: Vec<(K, String)>) -> Self {
        let mut by_key = HashMap::with_capacity(rows.len());
        for (at, (key, _)) in rows.iter().enumerate() {
            by_key.entry(*key).or_insert(at);
        }
        Self { rows, by_key }
    }

    /// The name of the item `key`, "" when there is none.
    fn name(&self, key: K) -> String {
        self.by_key.get(&key).map(|&at| self.rows[at].1.clone()).unwrap_or_default()
    }
}

impl<K: Copy + Eq + Hash + Send + Sync + 'static> DisplayOrder<K> for Items<K> {
    fn len(&self) -> usize {
        self.rows.len()
    }

    fn key(&self, at: usize) -> K {
        self.rows[at].0
    }

    fn index_of(&self, key: &K) -> Option<usize> {
        self.by_key.get(key).copied()
    }

    fn text(&self, at: usize) -> Option<Cow<'_, str>> {
        self.rows.get(at).map(|(_, name)| Cow::Borrowed(name.as_str()))
    }
}

impl<K: Copy + Eq + Hash + Send + Sync + 'static> ItemSource<K> for Items<K> {}
