//! File → Export → Export As…: the format and Use Artboards (All or a range: one file per
//! artboard, after a central file of the whole document for EPS with two or more when art shows,
//! or one page each in a PDF); without artboards the export covers the visible art. OK
//! picks the file, then the format's options dialog follows (PNG/JPEG/WebP/JPEG XL/PNG-8/GIF Options, SVG
//! Options, Text Export Options, DXF Options, DWG Options, EPS Options, HP-GL Options, and Save
//! PDF), else the file is written. The formats are listed by name, those of
//! installed exporter plug-ins among them. A plug-in's format writes the whole document (from
//! Export Selection, the selection), and one with parameters asks for them before writing
//! (`plugin::open_export`). Export Selection ([`export_selection`]) takes the same route after its
//! save panel, and every format then writes the selection alone, cropped to it.

use std::sync::LazyLock;
pub(crate) use vectorcraft_ui_dialogs::export_as::Scope;

use craft::ui::contract::{Bind, Show as _};
use craft::ui::dialog::DialogHost;
use craft::ui::display::{Shade, Text};
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind, set_param_field};
use craft::ui::runtime::env::Label;
use craft::ui::style::TypeRole;
use serde_json::{Value, json};
use vectorcraft_engine::DocState;
use vectorcraft_engine::cmd::fileio::{self, ArtboardPick, Format};
use vectorcraft_engine::cmd::links::LinkBase;

use super::export_host::{self, After, Export};
use super::{dxf_options, eps_options, form, hpgl_options, plugin, png_options, save_pdf, svg_options, text_export};
use crate::{VectorcraftApp, io};

/// The dialog's key.
pub(super) const KIND: &str = "exportAs";

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct LastExport {
    pub(crate) format: String,
    pub(crate) use_artboards: bool,
    #[serde(skip)]
    pub(crate) written: u64,
}

/// Attach the Export As origin to this call only. Async work copies the scope when scheduled.
pub(crate) fn scoped<T>(app: &mut VectorcraftApp, scope: Option<Scope>, run: impl FnOnce(&mut VectorcraftApp) -> T) -> T {
    let previous = std::mem::replace(&mut app.export_as_scope, scope);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(app)));
    app.export_as_scope = previous;
    result.unwrap_or_else(|error| std::panic::resume_unwind(error))
}

/// Run `write`, and number it when it belongs to Export As (`scope`). The number is taken as the write starts, on the
/// thread that writes, so the successful write that started last is the one [`remember`] keeps and no write waits for another.
pub(crate) fn record_write<T, E>(scope: Option<Scope>, write: impl FnOnce() -> Result<T, E>) -> Result<(T, Option<u64>), E> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let sequence = scope.map(|_| NEXT.fetch_add(1, Ordering::Relaxed));
    write().map(|written| (written, sequence))
}

pub(crate) fn remember(app: &mut VectorcraftApp, scope: Option<Scope>, format: &str, written: u64) {
    if let Some(Scope { use_artboards, .. }) = scope
        && app.ui.export_as_last.as_ref().is_none_or(|last| last.written < written)
    {
        app.ui.export_as_last = Some(LastExport { format: format.into(), use_artboards, written });
    }
}

/// The built-in formats Export As writes in this build (the native format and `.ai` are Save As's).
static BUILT_IN: LazyLock<Vec<&'static Format>> =
    LazyLock::new(|| fileio::written_formats().filter(|f| !matches!(f.id, "vectorcraft" | "ai")).collect());

/// The formats Export As writes, by name: the built-in ones and those of the installed exporter plug-ins.
pub(super) fn formats() -> Vec<&'static Format> {
    let mut all: Vec<&'static Format> = BUILT_IN.iter().copied().chain(fileio::plugin_formats().into_iter().filter(|f| f.write)).collect();
    all.sort_by_cached_key(|f| fileio::label_sort_key(f.label));
    all
}

/// Is `f` an exporter plug-in's format?
fn from_plugin(f: &Format) -> bool {
    vectorcraft_plugins::export::by_format(f.id).is_some()
}

/// The chosen format if Export As lists it. An absent field defaults to PNG.
fn chosen(fields: &DialogFields) -> Option<&'static Format> {
    let id = if fields.contains("format") { fields.text("format")? } else { "png" };
    formats().into_iter().find(|f| f.id == id)
}

/// Whether the artboard choice is All; the radio's ids are `true` and `false`.
fn is_all(fields: &DialogFields) -> bool {
    fields.bool("all").or_else(|| fields.text("all").map(|t| t == "true")).unwrap_or(true)
}

/// The rows, from the formats installed now.
fn params() -> Vec<Param> {
    let all = formats();
    let choices = all.iter().map(|f| (f.id, f.label));
    // An exporter plug-in writes the whole document: Use Artboards is not its to apply.
    let artboard_formats: Vec<&str> = all.iter().filter(|f| !from_plugin(f)).map(|f| f.id).collect();
    vec![
        Param::new(
            "format",
            tl!("Format:"),
            ParamKind::choice(choices.map(|(id, label)| (id.to_string(), Label::from(label))).collect(), Some("png".into())),
        ),
        Param::new("useArtboards", tl!("Use Artboards"), ParamKind::bool(false)).enabled_when_in("format", artboard_formats.iter().copied()),
        Param::new(
            "all",
            tl!("Artboards"),
            ParamKind::radio(vec![("true".into(), Label::from(tl!("All"))), ("false".into(), Label::from(tl!("Range:")))], Some("true".into())),
        )
        .enabled_when_in("format", artboard_formats.iter().copied())
        .enabled_when("useArtboards", true),
        Param::new("range", tl!("Range:"), ParamKind::text(""))
            .hide_caption()
            .hint("1-3, 5")
            .enabled_when_in("format", artboard_formats)
            .enabled_when("useArtboards", true)
            .enabled_when("all", "false"),
    ]
}

/// The line under the rows: what the export writes.
fn summary(fields: &DialogFields) -> String {
    let Some(f) = chosen(fields) else { return String::new() };
    let whole = from_plugin(f);
    let use_artboards = fields.bool("useArtboards").unwrap_or(false) && !whole;
    match (use_artboards, f.id) {
        _ if whole => tl!("The plug-in writes the whole document.").to_string(),
        (true, "pdf") => tl!("One page per artboard.").to_string(),
        (true, _) => crate::i18n::fmt(tl!("One file per artboard: <name>-<artboard>.{ext}"), &[("ext", f.extensions[0])]),
        (false, _) => tl!("The bounds of the visible art.").to_string(),
    }
}

/// Open the dialog on `format` (an id or extension). The params may preset `useArtboards` and `range`.
/// The last successful Export As supplies omitted choices, which default to PNG and Use Artboards off.
/// Wait for plug-ins still loading when they may supply the requested or remembered format.
/// An unlisted remembered format falls back to PNG. An unlisted requested format returns an error
/// before the dialog opens. Other failures appear in the status bar.
pub fn open(app: &mut VectorcraftApp, format: Option<&str>, p: &Value) -> Result<(), String> {
    let initial_format = format.or_else(|| app.ui.export_as_last.as_ref().map(|last| last.format.as_str()));
    let built_in = |id: &str| fileio::format(id).is_some_and(|f| fileio::FORMATS.iter().any(|b| b.id == f.id));
    if initial_format.is_some_and(|id| !built_in(id) && listed(id).is_none()) {
        app.session.finish_plugin_loads();
    }
    let format = format.map(asked_format).transpose()?;
    if let Err(e) = open_dialog(app, format, p) {
        app.status(e);
    }
    Ok(())
}

/// The format Export As lists under `id` (an id or extension).
fn listed(id: &str) -> Option<&'static Format> {
    let f = fileio::format(id)?;
    formats().into_iter().find(|g| g.id == f.id)
}

/// [`listed`] for a format asked for by name: an error that says why when Export As doesn't list it.
fn asked_format(id: &str) -> Result<&'static Format, String> {
    let f = fileio::writable_format(Some(id), None)?;
    listed(f.id).ok_or_else(|| format!("Export As doesn't list {}: save it with file.saveAs, or pass a `path` to file.exportAs", f.label))
}

fn open_dialog(app: &mut VectorcraftApp, format: Option<&'static Format>, p: &Value) -> Result<(), String> {
    let ctx = app.ui_ctx.clone().ok_or("no window")?;
    let source = app.session.active();
    let document = source.map(|source| (source.uid, source.reverts));
    let n = source.map_or(0, |source| source.doc.artboards.len());
    let previous = app.ui.export_as_last.as_ref();
    // The format used last may belong to a plug-in that has been removed.
    let format = format.or_else(|| previous.and_then(|last| listed(&last.format))).map_or("png", |f| f.id);
    let range = p.get("range").and_then(Value::as_str);
    let initial = json!({
        "format": format,
        "useArtboards": p.get("useArtboards").and_then(Value::as_bool).or_else(|| previous.map(|last| last.use_artboards)).unwrap_or(false),
        "all": range.is_none(),
        "range": range.map_or_else(|| if n > 1 { format!("1-{n}") } else { "1".into() }, str::to_string),
    });
    let mut fields = form::fields_of(&params(), &initial.as_object().cloned().unwrap_or_default());
    let raster = app.session.prefs.export_as_raster_options && source.is_some();
    let sizes = if raster {
        let defaults: serde_json::Map<String, Value> = BUILT_IN
            .iter()
            .filter(|format| format.raster)
            .map(|format| (format.id.into(), Value::Object(png_options::defaults(app, format))))
            .collect();
        fields.set("__rasterDefaults", FieldValue::Json(Value::Object(defaults)));
        reset_raster_fields(&mut fields);
        source.map(RasterSizes::for_document)
    } else {
        None
    };
    let dialog = HostedParamDialog::new(&ctx, KIND, fields, move |fields| {
        let rows = dialog_rows(fields, sizes.as_ref());
        ParamDialog::new(KIND, tl!("Export As"), rows)
            .values(Bind::bound(fields))
            .below(|ui, fields| {
                Text::new(summary(fields)).role(TypeRole::Caption).shade(Shade::Muted).show(ui);
            })
            .ok_label(Label::from("Export…"))
    });
    export_host::open(app, Export::As { document }, false, dialog).map(|_| ()).ok_or_else(|| "no window".into())
}

/// Size estimates come from the artwork and artboards that opened the modal form.
struct RasterSizes {
    artwork: Option<[f64; 2]>,
    artboards: Vec<[f64; 2]>,
}

impl RasterSizes {
    fn for_document(st: &DocState) -> Self {
        let size = |rect: craft_geom::Rect| [rect.width(), rect.height()];
        Self {
            artwork: fileio::output_art_bounds(&st.doc, "png", LinkBase::of(st)).map(size),
            artboards: st.doc.artboards.iter().map(|artboard| size(artboard.rect)).collect(),
        }
    }

    fn selected(&self, fields: &DialogFields) -> Option<[f64; 2]> {
        if !fields.bool("useArtboards").unwrap_or(false) {
            return self.artwork;
        }
        if is_all(fields) {
            return match self.artboards.as_slice() {
                [size] => Some(*size),
                _ => None,
            };
        }
        let pick = ArtboardPick { range: fields.text("range").map(str::to_owned), ..Default::default() };
        self.artboards.get(pick.one(self.artboards.len()).ok()?).copied()
    }
}

fn raster_format(fields: &DialogFields) -> Option<&'static Format> {
    BUILT_IN.iter().copied().find(|format| format.raster && Some(format.id) == fields.text("format"))
}

/// Whether Export As with the values `fields` writes CMYK colors through the raster options it shows. `None` when it
/// shows none.
pub(super) fn inline_cmyk(fields: &DialogFields) -> Option<bool> {
    raster_format(fields).filter(|_| fields.contains("__rasterDefaults"))?;
    Some(fields.text("colorModel").is_some_and(|model| model.eq_ignore_ascii_case("cmyk")))
}

fn reset_raster_fields(fields: &mut DialogFields) {
    let Some(FieldValue::Json(Value::Object(defaults))) = fields.get("__rasterDefaults").cloned() else { return };
    for key in defaults.values().filter_map(Value::as_object).flat_map(|values| values.keys()) {
        fields.remove(key);
    }
    fields.remove("ppi");
    fields.remove("__otherPpi");
    let Some(format) = raster_format(fields) else { return };
    let Some(initial) = defaults.get(format.id).and_then(Value::as_object) else { return };
    let rows = png_options::raster_params(format.id, false, None);
    for (key, value) in form::fields_of(&rows, initial).iter() {
        fields.set(key, value.clone());
    }
    fields.set("ppi", 72.0);
}

fn dialog_rows(fields: &mut DialogFields, sizes: Option<&RasterSizes>) -> Vec<Param> {
    let mut rows = params();
    if fields.contains("__rasterDefaults") {
        if let Some(format_row) = rows.first_mut() {
            *format_row = format_row.clone().on_change(reset_raster_fields);
        }
        if let Some(format) = raster_format(fields) {
            png_options::normalize(format.id, fields);
            rows.push(Param::section(tl!("Format Options")));
            rows.extend(png_options::raster_rows(format.id, false, sizes.and_then(|size| size.selected(fields)), fields));
        }
    }
    rows
}

/// Sets a batch against the rows each edit leaves behind. The generic host checks an entire batch
/// against its opening row schema, which cannot describe a format selected partway through it.
pub(crate) fn set_inline_batch(host: &mut DialogHost, request: &Value) -> Option<Result<Value, String>> {
    if !request.as_object()?.keys().all(|k| matches!(k.as_str(), "dialog" | "fields")) {
        return None;
    }
    let list = request.get("fields")?.as_array()?;
    if list.len() < 2 || list.len() > craft::automation::dialogs::MAX_DIALOG_FIELDS {
        return None;
    }
    let id = craft::automation::dialogs::dialog_id(host, request).ok()?;
    let dialog = host.get_mut_by_id::<HostedParamDialog>(id)?;
    let before = dialog.fields().clone();
    if !before.contains("__rasterDefaults") {
        return None;
    }
    let read = |item: &Value| Some((item.get("field")?.as_str()?.to_owned(), item.get("value").cloned().unwrap_or(Value::Null)));
    let edits = list.iter().map(read).collect::<Option<Vec<_>>>()?;
    let mut staged = before.clone();
    let mut named = std::collections::HashSet::with_capacity(edits.len());
    for (field, value) in edits {
        let rows = dialog_rows(&mut staged, None);
        if let Err(error) = set_param_field(&rows, &mut staged, &field, value) {
            return Some(Err(error));
        }
        named.insert(field);
    }
    // A named field replaces its on-screen draft even when its stored value is unchanged.
    let removed: std::collections::HashSet<_> =
        before.iter().map(|(key, _)| key).chain(named.iter().map(String::as_str)).filter(|key| !staged.contains(key)).collect();
    for key in removed {
        dialog.clear_field(key);
    }
    for (key, value) in staged.iter().filter(|(key, value)| named.contains(*key) || before.get(key) != Some(*value)) {
        dialog.set_field(key, value.clone());
    }
    Some(Ok(Value::Null))
}

fn require_source(app: &VectorcraftApp, document: Option<(u64, u64)>) -> Result<(), String> {
    let (uid, reverts) = document.ok_or_else(|| tl_later!("Open Export As from the drawing you want to export").to_owned())?;
    let source =
        app.session.active().filter(|source| source.uid == uid).ok_or_else(|| tl_later!("Return to the original drawing to export it").to_owned())?;
    if source.reverts != reverts {
        return Err(tl_later!("The document was reverted. Reopen this dialog to continue.").into());
    }
    Ok(())
}

/// Check the chosen format, the artboard range, and whether there is anything to export.
/// An error keeps the dialog open. On success, the save panel opens after this dialog closes,
/// then the format's options open or the file is written.
pub(super) fn confirm(app: &mut VectorcraftApp, document: Option<(u64, u64)>, fields: &DialogFields) -> Result<After, String> {
    require_source(app, document)?;
    let f = chosen(fields).ok_or_else(|| tl_later!("This plug-in is no longer installed.").to_owned())?;
    let plugin = vectorcraft_plugins::export::by_format(f.id);
    let use_artboards = fields.bool("useArtboards").unwrap_or(false) && plugin.is_none();
    let all = is_all(fields);
    let range = fields.text("range").unwrap_or_default().to_string();
    let range = if all { "all".to_string() } else { range };
    let suggested_artboard = if use_artboards && (!all || f.raster) {
        // A bad range keeps the dialog open. A raster export fixes the artboard choice here;
        // when it writes one file the engine keeps the chosen path, so suggest its suffix.
        let n = app.session.active().map_or(0, |s| s.doc.artboards.len());
        let boards = ArtboardPick { range: Some(range.clone()), ..Default::default() }.resolve(n)?;
        match boards.as_deref() {
            Some([i]) if f.raster => Some(*i),
            _ => None,
        }
    } else {
        None
    };
    // Nothing to export keeps the dialog open too (before the save dialog, not after it). An
    // exporter plug-in decides for itself what it can write.
    if !use_artboards
        && plugin.is_none()
        && app.session.active().is_some_and(|s| vectorcraft_engine::cmd::fileio::export_art_bounds(&s.doc, f.id).is_none())
    {
        return Err("nothing to export: the document has no visible art (or turn on Use Artboards)".into());
    }
    let raster = raster_format(fields).filter(|_| fields.contains("__rasterDefaults")).map(|format| {
        let mut options = fields.clone();
        png_options::normalize(format.id, &mut options);
        for key in ["format", "useArtboards", "all", "range"] {
            options.remove(key);
        }
        let mut params = png_options::export_params(format.id, &options);
        params["useArtboards"] = json!(use_artboards);
        if use_artboards {
            params["range"] = json!(range);
        }
        params
    });
    let pages = Pages { use_artboards, all, range, selection: false };
    Ok(Some(Box::new(move |app| {
        require_source(app, document)?;
        io::export_path(app, None, f, suggested_artboard, move |app, path| {
            require_source(app, document)?;
            let scope = Scope::new(&*app, use_artboards);
            scoped(app, Some(scope), |app| {
                if let Some(params) = raster {
                    io::export(app, Some(f.id), Some(path), &params)
                } else {
                    options_or_write(app, f, plugin, path, pages)
                }
            })
        })
    })))
}

/// `params` of an options dialog for [`io::export`]: with [`io::EXPORT_SELECTION`] when
/// Export Selection opened the dialog (`selection`).
pub(super) fn exported(selection: bool, mut params: Value) -> Value {
    if selection && let Some(o) = params.as_object_mut() {
        o.insert(io::EXPORT_SELECTION.into(), json!(true));
    }
    params
}

/// File › Export Selection (`document.exportSelection` without params): the save panel picks the
/// file and its format, then the format's options dialog follows as in Export As, else the file is
/// written. Each route writes the selected objects alone, cropped to them. Nothing selected to
/// export stops before the save panel. Selected objects that a clip hides can only be written as DXF, DWG,
/// WMF, PICT or CMX, or as text when they hold type, so another format stops after the save panel.
pub fn export_selection(app: &mut VectorcraftApp) -> Result<Value, String> {
    fn check(app: &VectorcraftApp, format: &str) -> Result<(), String> {
        let st = app.session.active().ok_or("no document")?;
        fileio::selection_doc(st, "document.exportSelection", format).map(|_| ()).map_err(|e| e.to_string())
    }
    // These formats write selected objects that every other one leaves out.
    check(app, "txt").or_else(|e| check(app, "dxf").map_err(|_| e))?;
    io::selection_path(app, |app, path| {
        let f = fileio::writable_format(None, Some(&path))?;
        check(app, f.id)?;
        let plugin = vectorcraft_plugins::export::by_format(f.id);
        let pages = Pages { use_artboards: false, all: true, range: String::new(), selection: true };
        options_or_write(app, f, plugin, path, pages)
    })
}

/// What an export writes: with `use_artboards` the artboards (`all`, else the 1-based `range`),
/// else the bounds of the visible art, or with `selection` the selection alone.
struct Pages {
    use_artboards: bool,
    all: bool,
    range: String,
    selection: bool,
}

/// After the save panel picked `path`: the options dialog of format `f` (or of its exporter
/// plug-in), else the file written.
fn options_or_write(
    app: &mut VectorcraftApp,
    f: &'static Format,
    plugin: Option<std::sync::Arc<vectorcraft_plugins::Plugin>>,
    path: String,
    pages: Pages,
) -> Result<Value, String> {
    let Pages { use_artboards, all, range, selection } = pages;
    match f.id {
        "svg" | "svgz" => {
            svg_options::open_with(app, svg_options::Mode::Export, Some(&path), selection);
            // Export Selection shows no artboard choice: the selection is one page.
            if !selection && let Some(id) = app.export_dialogs.last_id() {
                // Each row as the user sets it: All or Range holds its choice's id, and a greyed-out row takes nothing.
                let mut rows = vec![("useArtboards", json!(use_artboards))];
                if use_artboards {
                    rows.push(("allArtboards", json!(all.to_string())));
                    if !all {
                        rows.push(("range", json!(range)));
                    }
                }
                export_host::set_fields(app, id, &rows)?;
            }
            Ok(Value::Null)
        }
        // Save PDF writes the artboards as pages, or one page of the art's bounds or the selection.
        "pdf" if use_artboards => save_pdf::open_with(app, &json!({ "path": path, "range": (!all).then_some(range) }), selection),
        "pdf" => save_pdf::open_with(app, &json!({ "path": path, "useArtboards": false }), selection),
        "txt" => text_export::open(app, &path, selection).map(|()| Value::Null),
        _ => {
            let mut params = json!({ "format": f.id, "path": path });
            // A format that holds the whole document (a template) has no Use Artboards: the
            // export is not given the option, which its warnings would name as not used.
            if !selection && (plugin.is_some() || f.options.iter().any(|o| o.name == "useArtboards")) {
                params["useArtboards"] = json!(use_artboards);
                if use_artboards {
                    params["range"] = json!(range);
                }
            }
            let plugin = plugin.filter(|p| !p.manifest().params.is_empty());
            // A raster format's dialog is told about Export Selection by its record; the others read the param.
            let raster_dialog = plugin.is_none() && f.raster;
            if selection && !raster_dialog {
                params[io::EXPORT_SELECTION] = json!(true);
            }
            if let Some(plugin) = plugin {
                plugin::open_export(app, &plugin, params);
                return Ok(Value::Null);
            }
            if f.raster {
                png_options::open_with(app, f, params, selection);
                return Ok(Value::Null);
            }
            match f.id {
                "dxf" | "dwg" => dxf_options::open(app, &params),
                "eps" => eps_options::open(app, &params),
                "hpgl" => hpgl_options::open(app, &params),
                _ => return io::export(app, Some(f.id), Some(path), &params),
            }
            Ok(Value::Null)
        }
    }
}
