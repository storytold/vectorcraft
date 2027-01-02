//! File → Export → Save for Web (Legacy) (`saveForWeb`, Ctrl/Cmd+Alt+Shift+S): the framework's
//! hosted Save for Web dialog ([`HostedSaveForWeb`]) over the engine's web export.
//!
//! The dialog owns its settings and draws; this module answers what it asks for, once per frame
//! ([`pump`]): the encoded pictures of its panes ([`webexport::render`] and
//! [`webexport::preview_image`], decoded back, so the previews are what Save writes), the colour
//! table edits ([`color_table`]), the preset list (`webExport.presets.*`), Optimize to File Size…
//! (`webExport.optimizeToFileSize`), Preview in Browser (`file.saveForWeb.browser`) and the path
//! of Save…. Output Settings… opens [`output_settings`]. Save… remembers the settings and writes the
//! files (`file.saveForWeb`); Done only remembers them (`webExport.settings`).

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};
use vectorcraft_doc::Document;
use vectorcraft_engine::cmd::fileio;
use vectorcraft_engine::cmd::webexport::{self, Optimized, PageView, WebOutput, WebRender, WebSettings};
use vectorcraft_engine::file_access::{ScopeHandle, check_write};
use vectorcraft_render::effects::stroke::{trim_key, with_trim_inner_lobes};
use vectorcraft_render::encode::quantize::Reduction;

use craft::behavior::PixelSize;
use craft::host::{PickKind, PickRequest, Picked};
use craft::theme::Srgba;
use craft::ui::dialog::{DialogHost, DialogId, DialogResult, HeldOk, StackDialog, dialog_id};
use craft::ui::patterns::form_dialogs::{
    BrowserPreview, ColorTable, ColorTableEdit, ColorTableEvent, HostedSaveForWeb, OptimizeAnswer, OptimizeRequest, OptimizeScope, OptimizeStart,
    PALETTE_COLOR_KEY, SaveForWebOptions, SaveForWebResult, WantedVariant, WebDocument, WebFormat, WebPreset, WebPresetEvent, WebSlice, WebSlices,
    WebVariant,
};
use craft::ui::primitives::{Revision, TextureStore, TextureStoreOptions};
use craft::ui::runtime::requests::PathRequest;
use egui::load::SizedTexture;

use super::preview_folders;
use super::row_color::stored_text;
use crate::file_asks::{self, Owner};
use crate::ink_retry::KeptPicture;
use crate::{VectorcraftApp, io};

pub(super) use vectorcraft_ui_dialogs::save_for_web::color_table;
pub(crate) mod output_settings;
mod slice_sizes;

pub const KIND: &str = "saveForWeb";
/// The warning of a browser preview, whose page is in a temporary folder.
const BACKGROUND_BESIDE_PAGE: &str = "the preview does not show the background image: its path starts at the saved page's folder";
const WRONG_DOCUMENT: &str = "Save for Web belongs to the document that opened the dialog.";
/// Names the renderings among the pictures the app keeps.
const RENDERINGS: &str = "save-for-web";

/// What the open dialog's pump keeps between frames: data keyed by its inputs, never UI state.
#[derive(Default)]
pub(crate) struct WebExport {
    document: Option<(u64, u64)>,
    opening: Arc<()>,
    /// The save panel's answer, and whether the panel approved replacing the file there.
    panel: Option<(PathBuf, bool)>,
    /// The file access scope of what asked for the save in progress: the dialog closes at a later pass, which may have
    /// another one.
    scope: Option<ScopeHandle>,
    /// Whether the dialog was given its path, which closes it at the next pass.
    answered: bool,
    /// The file access scope of an automation confirm of Output Settings, whose OK runs at a later pass.
    output_scope: Option<ScopeHandle>,
    /// The rendering of the art before optimisation, with the key its panes and measurements go by: its
    /// [`render_key`] and a number that no other rendering has.
    render: Option<(String, Result<Arc<WebRender>, String>)>,
    /// What `render` was last made for.
    rendered: Option<Rendered>,
    /// The preferences last used to refresh the dialog's panes.
    look: Look,
    /// The Page View the dialog's panes were last refreshed for: a page's repeated background leaves the slices out.
    page_view: PageView,
    /// The dialog's options the Original pane's picture was last made for.
    options: Option<SaveForWebOptions>,
    /// The last pane requests, used to refresh the pictures when those preferences or the document change.
    variants: Vec<WantedVariant>,
    /// The Original pane's picture, `None` while the dialog has not been given the current rendering's.
    original: Option<SizedTexture>,
    /// The last Optimize to File Size result with the art it measured ([`art_key`]) and a
    /// `lacksImage` flag that records whether memory ran short for a CMYK image in the measurement.
    optimized: Option<Value>,
    /// The engine's `colorTable` value: the edits the colour table's buttons made.
    table: Value,
    /// The matte of the settings that the dialog last took: those it opened with, a picked preset's or those of Optimize
    /// to File Size.
    matte: Option<String>,
    /// The presets the dialog lists, as they were when it got the list.
    presets: Vec<ListedPreset>,
    /// The art ([`art_key`]) at the last pass.
    art: Option<String>,
    /// The sizes of the slice files for the panes.
    slice_sizes: slice_sizes::SliceSizes,
}

/// What the dialog's entry for a preset lacks: its color table and its matte as the engine has them.
struct ListedPreset {
    name: String,
    table: Value,
    matte: String,
}

/// What the kept rendering was last made for.
#[derive(Clone)]
struct Rendered {
    /// Its [`render_key`].
    key: String,
    settings: WebSettings,
    /// Which making of it was the last ([`KeptPicture::tries`]).
    tries: u64,
}

/// What an image's pixels depend on besides the document and the export settings.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Look {
    /// The stroke trimming key.
    trim: u64,
    /// Appearance of Black › Printing / Exporting is Output All Blacks as Rich Black.
    rich_black: bool,
}

impl Look {
    fn of(app: &VectorcraftApp) -> Self {
        Self { trim: trim_key(), rich_black: app.session.prefs.black_output == "rich" }
    }
}

/// The key of the Original pane's texture in the pump's [`TextureStore`]; the panes use their index.
const ORIGINAL: usize = usize::MAX;

/// The pump's textures: one per pane and the original.
fn textures(ctx: &egui::Context) -> TextureStore<usize> {
    let nearest = egui::TextureOptions { magnification: egui::TextureFilter::Nearest, ..egui::TextureOptions::LINEAR };
    TextureStore::in_context(ctx, "save-for-web", TextureStoreOptions::frames().filter(nearest))
}

/// The engine's reduction for a colour-table choice of the dialog (which offers six of them).
fn reduction_of(table: ColorTable) -> Reduction {
    match table {
        ColorTable::Perceptual => Reduction::Perceptual,
        ColorTable::Selective => Reduction::Selective,
        ColorTable::Restrictive => Reduction::Web,
        ColorTable::BlackWhite => Reduction::BlackWhite,
        ColorTable::Grayscale => Reduction::Gray,
        // Exact, and a table the engine has no reduction of its own for, take the adaptive palette.
        _ => Reduction::Adaptive,
    }
}

/// The dialog's colour-table choice for an engine reduction.
fn table_of(reduction: Reduction) -> ColorTable {
    match reduction {
        Reduction::Perceptual => ColorTable::Perceptual,
        Reduction::Selective => ColorTable::Selective,
        Reduction::Adaptive => ColorTable::Adaptive,
        Reduction::Web => ColorTable::Restrictive,
        Reduction::BlackWhite => ColorTable::BlackWhite,
        Reduction::Gray => ColorTable::Grayscale,
    }
}

/// The dialog's options for the engine's settings `s`, over the dialog's defaults for what the engine has no setting
/// of. A width or a height given alone keeps the proportions of `natural`, the image at 100%. The engine's
/// `colorTable` is the host's edited table ([`WebExport::table`]); the dialog's colour-table choice is the engine's
/// reduction.
pub(super) fn options_of(s: &WebSettings, natural: Option<PixelSize>) -> SaveForWebOptions {
    let mut v = serde_json::to_value(SaveForWebOptions::default()).unwrap_or(Value::Null);
    if let (Some(o), Value::Object(engine)) = (v.as_object_mut(), s.to_json()) {
        for (key, value) in engine {
            if o.contains_key(&key) {
                o.insert(key, value);
            }
        }
        o.insert("colorTable".into(), serde_json::to_value(table_of(s.reduction)).unwrap_or(Value::Null));
        // The dialog names JPEG `jpeg` and holds the matte as RGB; it has no None matte, which shows as white.
        if s.format == webexport::WebFormat::Jpg {
            o.insert("format".into(), json!("jpeg"));
        }
        o.insert("matte".into(), json!(s.matte_rgb().ok().flatten().unwrap_or([255; 3])));
        o.insert("convertSrgb".into(), json!(s.convert_to_srgb));
        o.insert("percent".into(), json!(s.percent.unwrap_or(100.0)));
        if s.metadata == webexport::WebMetadata::Contact {
            o.insert("metadata".into(), json!("copyrightAndContact"));
        }
        // The dialog has no choice for one image, so No Slices opens on All Slices.
        // shortcut: the selected slices are the document's in the engine; the dialog starts with none picked.
        let slices = match s.slices {
            webexport::SliceScope::All | webexport::SliceScope::None => json!("all"),
            webexport::SliceScope::User => json!("user"),
            webexport::SliceScope::Selected => json!({"selected": []}),
        };
        o.insert("slices".into(), slices);
        o.insert("html".into(), json!(s.output == WebOutput::Html));
        let scaled = |side: u32, from: u32, to: u32| ((f64::from(side) * f64::from(to) / f64::from(from.max(1))).round() as u32).max(1);
        let size = match (s.width, s.height, natural) {
            (Some(width), Some(height), _) => Some((width, height)),
            (Some(width), None, Some(n)) => Some((width, scaled(width, n.width, n.height))),
            (None, Some(height), Some(n)) => Some((scaled(height, n.height, n.width), height)),
            _ => None,
        };
        o.insert("size".into(), size.map_or(Value::Null, |(width, height)| json!({"width": width, "height": height})));
    }
    serde_json::from_value(v).unwrap_or_default()
}

/// The engine's matte text for the display color `rgb` of the dialog: `matte` while it gives the files that color, else
/// `#rrggbb` in the working RGB space.
fn matte_text(matte: Option<&str>, rgb: [u8; 3]) -> String {
    if let Some(matte) = matte {
        let settings = WebSettings { matte: matte.to_owned(), ..WebSettings::default() };
        if settings.matte_rgb() == Ok(Some(rgb)) {
            return settings.matte;
        }
    }
    stored_text(rgb.map(|v| f32::from(v) / 255.0))
}

/// The engine's settings JSON for the dialog's `options`, the `matte` of the settings they came from, the edited colour
/// `table` and an optional `path`: what `webExport.settings`, `document.exportForWeb` and `file.saveForWeb` read.
fn settings_of(matte: Option<&str>, options: &SaveForWebOptions, table: &Value, path: Option<&str>) -> Value {
    let mut v = serde_json::to_value(options).unwrap_or(Value::Null);
    if let Some(o) = v.as_object_mut() {
        o.insert("matte".into(), json!(matte_text(matte, options.matte)));
        o.remove("colorTable");
        o.insert("reduction".into(), json!(reduction_of(options.color_table).id()));
        if !table.is_null() {
            o.insert("colorTable".into(), table.clone());
        }
        // The keys the engine names its own way (see `options_of`).
        o.insert("convertToSrgb".into(), json!(options.convert_srgb));
        if o.get("metadata").and_then(Value::as_str) == Some("copyrightAndContact") {
            o.insert("metadata".into(), json!("contact"));
        }
        let slices = match &options.slices {
            WebSlices::All => "all",
            WebSlices::User => "user",
            _ => "selected",
        };
        o.insert("slices".into(), json!(slices));
        o.insert("output".into(), json!(if options.html { "html" } else { "images" }));
        let size = options.size;
        o.insert("width".into(), json!(size.map(|s| s.width)));
        o.insert("height".into(), json!(size.map(|s| s.height)));
        o.insert("percent".into(), if size.is_some() { Value::Null } else { json!(options.percent) });
        if let Some(p) = path {
            o.insert("path".into(), json!(p));
        }
    }
    v
}

/// The settings of the open dialog ([`settings_of`]) for what writes, measures or shows the files
/// ([`with_output_settings`]).
fn export_of(app: &VectorcraftApp, options: &SaveForWebOptions, table: &Value) -> Value {
    with_output_settings(app, settings_of(app.web_export.matte.as_deref(), options, table, None))
}

/// The engine's settings JSON `settings` with the output settings that Output Settings… remembers.
fn with_output_settings(app: &VectorcraftApp, mut settings: Value) -> Value {
    if let Some(o) = settings.as_object_mut() {
        o.insert("outputSettings".into(), json!(app.session.last_web_settings().output_settings));
    }
    settings
}

/// Uses forward slashes for Windows path separators.
fn export_path(path: &str) -> String {
    if cfg!(windows) { path.replace('\\', "/") } else { path.to_string() }
}

/// Refuses an automation confirm that saves to a path the request may not write, or a page with a background image it may
/// not see. The app answers Save for Web and Output Settings at a later pass, within the request's file access scope,
/// which this keeps ([`WebExport::scope`]).
pub(crate) fn check_confirm(app: &mut VectorcraftApp, host: &mut DialogHost, params: &Value) -> Result<(), String> {
    let Ok(id) = craft::automation::dialogs::dialog_id(host, params) else { return Ok(()) };
    if id == dialog_id(output_settings::KIND) && host.held_state(id) != Some(HeldOk::Waiting) {
        app.web_export.output_scope = Some(ScopeHandle::capture());
    }
    let Some(dialog) = host.get_mut_by_id::<HostedSaveForWeb>(id) else { return Ok(()) };
    // The framework refuses a second OK while the first waits, whose scope stays.
    if dialog.held_state() == Some(HeldOk::Waiting) {
        return Ok(());
    }
    let fields = dialog.json_fields().unwrap_or_default();
    let choice = params.get("choice").unwrap_or(&fields["choice"]);
    if choice != "done" {
        let path = fields["path"].as_str().map(export_path);
        if let Some(path) = &path {
            check_write(path)?;
        }
        if dialog.current().html {
            app.session.last_web_settings().output_settings.check_page_background(path.as_deref())?;
        }
    }
    app.web_export.scope = Some(ScopeHandle::capture());
    Ok(())
}

/// Open on the document's active artboard, keeping the other remembered settings.
pub fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    let active = app.session.active().ok_or("no document")?;
    let document = (active.uid, active.reverts);
    let host = app.dialogs().ok_or("no window")?;
    let ctx = app.ui_ctx.clone().ok_or("no window")?;
    // Settle a completed opening while its settings and source are still available.
    if let Some(DialogResult::Ok(result)) = host.with(|dialog| dialog.take::<HostedSaveForWeb>()) {
        finish(app, result);
    }
    let s = remembered(app);
    app.web_export = WebExport {
        document: Some(document),
        look: Look::of(app),
        table: serde_json::to_value(&s.color_table).unwrap_or_default(),
        matte: Some(s.matte.clone()),
        ..WebExport::default()
    };
    let (name, artboards) = {
        let st = app.session.active().ok_or("no document")?;
        (st.doc.title.clone(), st.doc.artboards.iter().map(|a| a.name.clone()).collect::<Vec<_>>())
    };
    let slices = web_slices(app);
    // The dialog sizes the output against the image at 100%.
    let natural = WebSettings { width: None, height: None, percent: None, ..s.clone() };
    let (size, original) = match render_for(app, &natural) {
        Ok((key, r)) => {
            let texture = original_texture(&ctx, &key, &r);
            app.web_export.original = Some(texture);
            (PixelSize::new(r.width, r.height), texture)
        }
        // The panes show why the rendering failed; the Original pane has nothing to show.
        Err(_) => {
            let blank = egui::ColorImage::from_rgba_unmultiplied([1, 1], &[0; 4]);
            (PixelSize::new(1, 1), textures(&ctx).put(&ctx, ORIGINAL, Revision::of(&"blank"), blank).sized())
        }
    };
    let mut dialog = HostedSaveForWeb::new(name, size, original)
        .document(WebDocument::vector_with_artboard_fill(artboards))
        .formats(vec![WebFormat::Gif, WebFormat::Jpeg, WebFormat::Png8, WebFormat::Png24])
        .color_tables(vec![
            ColorTable::Perceptual,
            ColorTable::Selective,
            ColorTable::Adaptive,
            ColorTable::Restrictive,
            ColorTable::BlackWhite,
            ColorTable::Grayscale,
        ])
        .options(options_of(&s, Some(size)))
        .presets(dialog_presets(app))
        .optimize()
        .output_settings()
        .browser_preview(if io::is_web(app) { BrowserPreview::Unavailable(tl!("Needs the desktop app").into()) } else { BrowserPreview::Available });
    if !slices.is_empty() {
        dialog = dialog.slices(slices);
    }
    if io::is_web(app) {
        dialog = dialog.ok_label(tl!("Download"));
    }
    host.with(|h| h.open(dialog));
    Ok(Value::Null)
}

/// The active document's slices as Save cuts them ([`vectorcraft_render::encode::output_slice_layout`]).
/// Like the image, they are those of the document laid out in the fonts now
/// ([`vectorcraft_engine::Session::with_layout_now`]).
fn web_slices(app: &mut VectorcraftApp) -> Vec<WebSlice> {
    let areas = app
        .session
        .with_layout_now(|session| session.active().map(|st| vectorcraft_render::encode::output_slice_layout(&st.doc)).unwrap_or_default());
    areas
        .iter()
        .map(|a| {
            let rect = egui::Rect::from_min_max(egui::pos2(a.rect.x0 as f32, a.rect.y0 as f32), egui::pos2(a.rect.x1 as f32, a.rect.y1 as f32));
            WebSlice::new(a.number as u32, rect)
        })
        .collect()
}

/// The remembered settings (the defaults when none are remembered) on the document's active
/// artboard; no artboard when the document has none.
fn remembered(app: &VectorcraftApp) -> WebSettings {
    let n = app.session.active().map_or(0, |st| st.doc.artboards.len());
    let mut s = app.session.last_web_settings();
    s.artboard = Some(crate::panels::artboards::selected(app, n)).filter(|a| *a < n);
    s
}

/// The saved presets and the built-in ones as the dialog lists them; the built-in ones come first. What the dialog's
/// presets lack is kept beside them ([`WebExport::presets`]).
fn dialog_presets(app: &mut VectorcraftApp) -> Vec<WebPreset> {
    let all = app.session.web_presets();
    let listed = |p: &webexport::WebPreset| ListedPreset {
        name: p.name.clone(),
        table: serde_json::to_value(&p.settings.color_table).unwrap_or_default(),
        matte: p.settings.matte.clone(),
    };
    app.web_export.presets = all.iter().map(listed).collect();
    let built_in = all.len().saturating_sub(app.session.prefs.web_export_presets.len());
    all.iter()
        .enumerate()
        .map(|(i, p)| {
            let mut preset = WebPreset::new(p.name.clone(), options_of(&p.settings, None));
            preset.built_in = i < built_in;
            preset
        })
        .collect()
}

/// `file.saveForWeb` with settings: write the files (`path`, else a picked file: the page with HTML
/// output, else the image); the web downloads them. The status bar shows the export's warnings as
/// [`io::report_saved`] shows a save's notes. A recorded step keeps the `richBlack` used.
pub(crate) fn save(app: &mut VectorcraftApp, p: Value) -> Result<Value, String> {
    // Bad settings never open a save panel.
    let s = app.session.web_settings(&p)?;
    let mut p = fileio::with_black_output(&app.session, "file.saveForWeb", &p).map_err(|e| e.to_string())?;
    let path = p.get("path").and_then(Value::as_str).map(str::to_string);
    if path.is_none() && io::is_web(app) {
        let r = app.run("document.exportForWeb", p)?;
        let mut names = vec![];
        for f in r["files"].as_array().into_iter().flatten() {
            let (Some(name), Some(data)) = (f["name"].as_str(), f["dataBase64"].as_str()) else { continue };
            let bytes = vectorcraft_format::base64_decode(data).ok_or("the export returned unreadable data")?;
            io::write_to(&mut app.services, name, &bytes)?;
            names.push(json!(name));
        }
        match names.first().and_then(Value::as_str).filter(|_| has_warnings(&r)) {
            Some(first) => io::report_saved(app, first, &r),
            None => app.status(crate::i18n::msg_n(names.len() as u64, "Downloaded {n} file", "Downloaded {n} files", &[])),
        }
        return Ok(json!({ "files": names, "bytes": r["bytes"], "warnings": r["warnings"] }));
    }
    let ext = if s.output == WebOutput::Html { "html" } else { s.format.ext() };
    let picked = path.is_none();
    io::target_path(app, path, ext, move |app, path| {
        if let Some(o) = p.as_object_mut() {
            o.insert("path".into(), json!(path));
        }
        // Nobody was asked about a file at a name that was free when it was picked.
        let approved = picked && !fileio::expects_new(&path) && app.services.exists.as_ref().is_some_and(|exists| exists(&path));
        write(app, p, path, if picked { Destination::Panel { approved } } else { Destination::Given })
    })
}

/// Where the path of an export comes from.
#[derive(Clone, Copy)]
enum Destination {
    /// The request named it, or it is in a folder picked for it: nobody was asked about a file there.
    Given,
    /// The save panel's answer; `approved` when the panel asked about replacing the file there.
    Panel { approved: bool },
}

/// Writes the export `p` to its `path` and beside it, asking first whether to replace existing output files
/// except the file confirmed by the save panel ([`io::ReplaceAsk`]). When the save panel answered in the document
/// portal, which takes only the name it answered, and the export writes another file, a folder is asked for first
/// ([`ask_folder`]).
fn write(app: &mut VectorcraftApp, p: Value, path: String, destination: Destination) -> Result<Value, String> {
    let p = fileio::with_black_output(&app.session, "document.exportForWeb", &p).map_err(|e| e.to_string())?;
    let folders = app.session.web_settings(&p)?.written_folders(&path);
    let mut batch = io::export::OutputBatch::before_encoding(app, &folders);
    let approved = matches!(destination, Destination::Panel { approved: true });
    let asking = io::ReplaceAsk::for_params(app, if approved { &path } else { "" }, &p);
    let at = app.session.journal.len();
    let snapshot = crate::panels::actions::WriteSnapshot::capture(app);
    let prepared = app.session.prepare_web_export(&p);
    app.session.take_back_journaled(at, "document.exportForWeb");
    let prepared = prepared.map_err(|e| e.to_string())?;
    if let Err(refused) = fileio::portal_grants_only(&path, prepared.files.iter().map(|(target, _, _)| target.as_str())) {
        return match destination {
            Destination::Panel { .. } if file_asks::can(app, PickKind::Folder) => Ok(ask_folder(app, p, &path)),
            _ => Err(refused.to_string()),
        };
    }
    let step = crate::panels::actions::WrittenStep::new(app, "document.exportForWeb", p, snapshot)?;
    batch.check_own_file(prepared.files.iter().map(|(target, _, _)| target.as_str()))?;
    for (target, bytes, format) in prepared.files {
        // As with the engine export, only companion images need a child directory.
        if target != path
            && let Some(parent) = std::path::Path::new(&target).parent()
        {
            vectorcraft_engine::file_access::check_write(&target)?;
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        batch.push_in_format(&target, &bytes, Some(format))?;
    }
    let r = prepared.reply;
    batch.write(
        app,
        asking,
        Box::new(move |app| {
            let n = r["files"].as_array().map_or(0, Vec::len);
            if n > 1 && !has_warnings(&r) {
                app.status(format!("Saved {n} files beside {path}"));
            } else {
                // One slice's image is in the images folder, not at the picked path.
                io::report_saved(app, r["path"].as_str().unwrap_or(&path), &r);
            }
            step.journal(app);
            Ok(r)
        }),
    )
}

/// Asks for a folder and writes the export there using the file name from the save panel.
/// Cancel writes nothing. Picker failures appear in the status bar.
fn ask_folder(app: &mut VectorcraftApp, mut p: Value, path: &str) -> Value {
    let name = fileio::file_name(path);
    app.status(format!("The file chooser can only save “{name}”: choose a folder for all the files of this export"));
    let request = PickRequest::folder("export").title(crate::i18n::t("Choose a folder"));
    file_asks::ask(app, request, Owner::Document, move |app, picked| {
        if let Picked::Failed(error) = picked {
            return Err(error);
        }
        let folder = picked.first_path().ok_or("cancelled")?;
        let path = folder.join(&name);
        let path = export_path(path.to_str().ok_or("The folder's path is not Unicode text: choose another folder")?);
        p["path"] = json!(path);
        write(app, p, path, Destination::Given)
    })
}

/// Whether an export's reply `r` has warnings (an image that couldn't be decoded):
/// [`io::report_saved`] shows them in the status bar as a save's notes.
fn has_warnings(r: &Value) -> bool {
    r["warnings"].as_array().is_some_and(|w| !w.is_empty())
}

/// `file.saveForWeb.browser`: the HTML page and its images in a new temporary folder, opened in the
/// default browser (desktop). When the export has warnings, the status bar shows them as
/// [`io::report_saved`] shows a save's notes.
pub(crate) fn browser_preview(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    if io::is_web(app) {
        return Err("Preview in Browser needs the desktop app (the web downloads files instead)".into());
    }
    app.refuse_automation("file.saveForWeb.browser")?;
    let stem = app.session.active().map(|st| st.title_file_stem()).ok_or("no document")?;
    let dir = temp_folder()?;
    let path = format!("{dir}/{}.html", preview_folders::preview_name(&stem));
    let mut q = if p.is_object() { p.clone() } else { json!({}) };
    if let Some(o) = q.as_object_mut() {
        o.insert("path".into(), json!(path));
        o.insert("output".into(), json!("html"));
    }
    let beside_page = app.session.web_settings(&q).is_ok_and(|s| s.output_settings.background_beside_page());
    let mut r = app.run("document.exportForWeb", q).inspect_err(|_| preview_folders::remove_preview_folder(&dir))?;
    if beside_page && let Some(warnings) = r["warnings"].as_array_mut() {
        warnings.push(json!(BACKGROUND_BESIDE_PAGE));
    }
    app.open_url(&io::file_url(&path));
    if has_warnings(&r) {
        io::report_saved(app, &path, &r);
    }
    Ok(json!({ "path": path, "warnings": r["warnings"] }))
}

/// The folder a browser preview goes to: a new one for each preview, in the system's temporary
/// folder ([`preview_folders::temp_folder_under`]).
fn temp_folder() -> Result<String, String> {
    preview_folders::temp_folder_under(preview_folders::ROOT)
}

/// What the rendering for `s` depends on: the active document, its revision, `look`, the settings that
/// change the image's pixels and the fonts now, while the document can't be laid out in them. Settings
/// without a percent are at 100%.
fn render_key(app: &VectorcraftApp, s: &WebSettings, look: Look) -> Option<String> {
    let st = app.session.active()?;
    Some(format!(
        "{}:{}:{look:?}:{:?}:{:?}:{:?}:{}:{}:{:?}:{}:{:?}:{:?}",
        st.uid,
        st.revision,
        s.width,
        s.height,
        s.percent.unwrap_or(100.0),
        s.anti_alias.id(),
        s.clip_to_artboard,
        s.artboard,
        s.include_artboard_fill,
        (!s.clip_to_artboard && !s.without_slices()).then_some(s.slices),
        app.session.fonts_not_laid_out_in()
    ))
}

/// The last Optimize to File Size result while the art (from [`art_key`]) is the art it measured.
/// That the settings are the ones it found is the dialog's rule.
pub(super) fn optimized_result<'a>(optimized: &'a Option<Value>, art: &str) -> Option<&'a Value> {
    optimized.as_ref().filter(|r| r["art"] == json!(art))
}

/// Drops the Optimize to File Size result, if there is one, here and in the dialog's result line.
fn forget_optimized(app: &mut VectorcraftApp, host: &craft::ui::shell::WindowDialogs) {
    if app.web_export.optimized.take().is_some() {
        on_dialog(host, HostedSaveForWeb::forget_optimized);
    }
}

/// The active document, its revision, selected objects, slices, targeted layer slice, [`Look`] and the
/// fonts now, while it can't be laid out in them, for an Optimize to File Size result and the panes'
/// refresh. The selection decides the slices Save writes with `slices: selected` and the slice Current
/// Slice measures, and a selection made on the canvas, with the Slice Selection tool or in the Layers
/// panel leaves the revision as it is.
pub(super) fn art_key(app: &VectorcraftApp) -> String {
    let fonts = app.session.fonts_not_laid_out_in();
    let layer = app.session.targeted_layer_slice();
    app.session.active().map_or_else(String::new, |st| {
        format!("{}:{}:{:?}:{:?}:{:?}:{layer:?}:{fonts:?}", st.uid, st.revision, Look::of(app), st.selection.objects, st.selection.slices)
    })
}

/// The rendering for `s`, made when [`render_key`] differs from the kept one's.
fn render_for(app: &mut VectorcraftApp, s: &WebSettings) -> Result<(String, Arc<WebRender>), String> {
    let key = render_key(app, s, Look::of(app)).ok_or("no document")?;
    if app.web_export.rendered.as_ref().is_none_or(|kept| kept.key != key) {
        let (render, rendered) = render_now(app, s, key);
        keep_rendering(app, render, rendered);
    }
    match &app.web_export.render {
        Some((key, Ok(r))) => Ok((key.clone(), r.clone())),
        Some((_, Err(e))) => Err(e.clone()),
        None => Err("nothing to preview".into()),
    }
}

/// Renders what `s` exports of the active document, to keep by `key`, and notes whether the rendering lacks a CMYK image
/// for want of memory for its inks ([`render_again`]).
fn render_now(app: &mut VectorcraftApp, s: &WebSettings, key: String) -> (Result<Arc<WebRender>, String>, Rendered) {
    let (look, ctx) = (Look::of(app), app.ui_ctx.clone());
    let mut render = || {
        app.session.with_layout_now(|session| {
            let st = session.active().ok_or("no document")?;
            with_trim_inner_lobes(look.trim & 1 != 0, || webexport::render(&st.doc, s, look.rich_black))
        })
    };
    let (render, tries) = match &ctx {
        Some(ctx) => {
            let kept = KeptPicture::new(ctx, RENDERINGS, &key);
            (kept.try_draw_slow(render), kept.tries())
        }
        None => (render(), 0),
    };
    (render.map(Arc::new), Rendered { key, settings: s.clone(), tries })
}

/// Keeps `render`, made as `rendered` says. The Original pane's picture is then stale ([`WebExport::original`]).
fn keep_rendering(app: &mut VectorcraftApp, render: Result<Arc<WebRender>, String>, rendered: Rendered) {
    static TOKEN: AtomicU64 = AtomicU64::new(0);
    let token = TOKEN.fetch_add(1, Ordering::Relaxed);
    app.web_export.render = Some((format!("{}:{token}", rendered.key), render));
    app.web_export.rendered = Some(rendered);
    app.web_export.original = None;
}

/// Retries the kept rendering when it lacks a CMYK image and is due ([`crate::ink_retry`]).
/// Returns whether its pixels changed. The panes take changed pixels, and a size result measured
/// without an image for want of memory is dropped. After a failed retry the kept rendering stays
/// and is retried after another wait.
fn render_again(app: &mut VectorcraftApp, ctx: &egui::Context, host: &craft::ui::shell::WindowDialogs) -> bool {
    let (Some((_, Ok(shown))), Some(last)) = (&app.web_export.render, &app.web_export.rendered) else { return false };
    if KeptPicture::new(ctx, RENDERINGS, &last.key).tries() == last.tries {
        return false;
    }
    let (shown, last) = (shown.clone(), last.clone());
    let (render, rendered) = render_now(app, &last.settings, last.key);
    let differs = render.as_ref().is_ok_and(|render| render.rgba != shown.rgba);
    if differs {
        keep_rendering(app, render, rendered);
        if app.web_export.optimized.as_ref().is_some_and(|result| result["lacksImage"].as_bool() == Some(true)) {
            forget_optimized(app, host);
        }
    } else {
        app.web_export.rendered = Some(rendered);
    }
    differs
}

/// The Original pane's picture of the rendering `r` made under `key`.
fn original_texture(ctx: &egui::Context, key: &str, r: &WebRender) -> SizedTexture {
    let image = egui::ColorImage::from_rgba_unmultiplied([r.width as usize, r.height as usize], &r.rgba);
    textures(ctx).get_or_put(ctx, ORIGINAL, Revision::of(&key), move || image).sized()
}

/// The optimised image for `s`: the file Save writes, with the colour table of an indexed format.
fn encoded(app: &mut VectorcraftApp, s: &WebSettings) -> Result<Optimized, String> {
    let (_, r) = render_for(app, s)?;
    let st = app.session.active().ok_or("no document")?;
    webexport::preview_image(&st.doc, &r.rgba, r.width, r.height, s)
}

/// The pane of `wanted`: `s`'s optimised image decoded back, as a picture of the pump's textures.
fn optimise(ctx: &egui::Context, doc: &Document, r: &WebRender, key: &str, s: &WebSettings, wanted: &WantedVariant) -> WebVariant {
    let (index, revision) = (wanted.index, wanted.request.revision);
    let decoded = webexport::preview_image(doc, &r.rgba, r.width, r.height, s).and_then(|o| webexport::decode(&o).map(|d| (o, d)));
    let (o, (px, w, h)) = match decoded {
        Ok(d) => d,
        Err(e) => return WebVariant::failed(index, revision, e),
    };
    let image = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &px);
    let texture = textures(ctx).get_or_put(ctx, index, Revision::of(&(key, s.to_json().to_string())), move || image);
    let variant = WebVariant::new(index, revision, texture.sized(), o.bytes.len() as u64);
    if s.format.palette() {
        variant.colors(u16::try_from(o.colors.len()).unwrap_or(256)).palette(o.colors.iter().map(|c| c.source).collect())
    } else {
        variant
    }
}

/// Everything the open dialog asked for in its last pass.
struct Asked {
    id: DialogId,
    options: SaveForWebOptions,
    tables: Vec<ColorTableEvent>,
    presets: Vec<WebPresetEvent>,
    optimize_open: bool,
    optimize: Option<OptimizeRequest>,
    browser: bool,
    output_settings: bool,
    path: Option<PathRequest>,
}

impl Asked {
    /// Takes the requests, so a second pass of the frame finds none.
    fn take(d: &mut HostedSaveForWeb) -> Self {
        Self {
            id: d.id(),
            options: d.current().clone(),
            tables: d.take_table_events(),
            presets: d.take_preset_events(),
            optimize_open: d.take_optimize_open(),
            optimize: d.take_optimize_request(),
            browser: d.take_browser_preview(),
            output_settings: d.take_output_settings(),
            path: d.pick_path(),
        }
    }
}

/// Runs `f` on the open Save for Web dialog; `None` when none is open.
fn on_dialog<R>(host: &craft::ui::shell::WindowDialogs, f: impl FnOnce(&mut HostedSaveForWeb) -> R) -> Option<R> {
    host.with(|h| h.get_mut::<HostedSaveForWeb>().map(f))
}

/// The number of encoded panes shown in the dialog's current view.
fn visible_panes(host: &craft::ui::shell::WindowDialogs) -> usize {
    on_dialog(host, |d| match d.json_fields().as_ref().and_then(|fields| fields["view"].as_str()) {
        Some("fourUp") => 3,
        Some("optimized" | "twoUp") => 1,
        _ => 0,
    })
    .unwrap_or_default()
}

fn document_problem(app: &VectorcraftApp) -> Option<&'static str> {
    match (app.web_export.document, app.session.active()) {
        (Some((uid, reverts)), Some(active)) if uid == active.uid => {
            (reverts != active.reverts).then(|| tl!("The document was reverted. Reopen this dialog to continue."))
        }
        _ => Some(tl!(WRONG_DOCUMENT)),
    }
}

/// Answers the open dialog once per frame: its result when it closed, else its requests.
/// Colour requests (the matte, a palette cell) are routed by the host-wide colour picker routing;
/// a palette cell's pick is applied to the table by [`take_palette_pick`].
pub(crate) fn pump(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let Some(host) = app.dialogs() else { return };
    match host.with(|h| h.take::<HostedSaveForWeb>()) {
        Some(DialogResult::Ok(result)) => return finish(app, result),
        Some(_) if on_dialog(&host, |_| ()).is_none() => {
            app.web_export = WebExport::default();
            return;
        }
        _ => {}
    }
    let Some(asked) = on_dialog(&host, Asked::take) else { return };
    // The save was canceled or refused: the next one has its own scope.
    if !app.web_export.answered && on_dialog(&host, |d| !matches!(d.held_state(), Some(HeldOk::Waiting | HeldOk::Accepted))) == Some(true) {
        app.web_export.scope = None;
    }
    output_settings::pump(app);
    // The output settings are remembered for every document, so a switched document does not refuse them.
    if asked.output_settings {
        output_settings::open(app, asked.id);
    }
    if let Some(reason) = document_problem(app) {
        let restore = asked.tables.iter().any(|event| replaces_table(&event.edit));
        if restore {
            let before = app.web_export.table.clone();
            replace_table(app, &asked.tables);
            if app.web_export.table != before {
                forget_optimized(app, &host);
                if asked.tables.iter().any(|event| matches!(event.edit, ColorTableEdit::Preset(_))) {
                    clear_color_selection(ctx, &host, asked.id);
                }
            }
            let marks = color_table::marks(&app.web_export.table);
            on_dialog(&host, |dialog| dialog.set_marks(marks));
        }
        let requested = asked.path.is_some()
            || asked.browser
            || asked.optimize_open
            || asked.optimize.is_some()
            || asked.tables.iter().any(|event| !replaces_table(&event.edit));
        update_presets(app, &host, asked.presets, restore);
        if requested {
            on_dialog(&host, HostedSaveForWeb::cancel_requests);
            app.status(reason);
        }
        return;
    }
    // The framework keeps the result line while the settings are the ones it found; the art is the app's.
    let art = art_key(app);
    let page_view = app.session.last_web_settings().output_settings.page_view;
    let page_changed = std::mem::replace(&mut app.web_export.page_view, page_view) != page_view;
    // The page view decides which images a save writes, so a result measured for another one no longer holds.
    if page_changed || optimized_result(&app.web_export.optimized, &art).is_none() {
        forget_optimized(app, &host);
    }
    if !asked.tables.is_empty() {
        let before = app.web_export.table.clone();
        edit_table(app, ctx, &host, &asked);
        if app.web_export.table != before {
            forget_optimized(app, &host);
        }
    }
    let marks = color_table::marks(&app.web_export.table);
    on_dialog(&host, |d| d.set_marks(marks));
    update_presets(app, &host, asked.presets, !asked.tables.is_empty());
    if asked.optimize_open {
        let bytes = optimize_start(app, &asked.options);
        on_dialog(&host, |d| d.answer_optimize_start(bytes));
    }
    if let Some(req) = &asked.optimize {
        let answer = run_optimize(app, req);
        on_dialog(&host, |d| d.answer_optimize(answer.map_err(Into::into)));
    }
    if asked.browser {
        let p = export_of(app, &asked.options, &app.web_export.table);
        if let Err(e) = browser_preview(app, &p) {
            app.status(e);
        }
    }
    if let Some(req) = asked.path {
        ask_path(app, &host, asked.id, req, &asked.options);
    }
    let wanted = on_dialog(&host, HostedSaveForWeb::wanted_variants).unwrap_or_default();
    let look = Look::of(app);
    let art_changed = art_changed(app, art);
    let look_changed = std::mem::replace(&mut app.web_export.look, look) != look || page_changed || art_changed || render_again(app, ctx, &host);
    let has_requests = !wanted.is_empty();
    if has_requests {
        answer_variants(app, ctx, &host, &wanted);
        app.web_export.variants = wanted;
    } else if look_changed {
        let visible = visible_panes(&host);
        let variants: Vec<_> = app.web_export.variants.iter().filter(|w| w.index < visible).cloned().collect();
        answer_variants(app, ctx, &host, &variants);
    }
    // After the new encodes, which drop the measurements for the ones before.
    slice_sizes::answer(app, ctx, &host);
    // The Original view asks for no encodes, so its picture follows the options themselves.
    let options_changed = app.web_export.options.as_ref() != Some(&asked.options);
    if look_changed || options_changed {
        let p = export_of(app, &asked.options, &app.web_export.table);
        if let Ok(s) = app.session.web_settings(&p) {
            let _ = render_for(app, &s);
        }
        app.web_export.options = Some(asked.options);
    }
    if has_requests || look_changed || options_changed {
        answer_original(app, ctx, &host);
    }
}

/// The encodes the dialog wants, as pictures.
fn answer_variants(app: &mut VectorcraftApp, ctx: &egui::Context, host: &craft::ui::shell::WindowDialogs, wanted: &[WantedVariant]) {
    slice_sizes::drop_all(app);
    let table = app.web_export.table.clone();
    let answers: Vec<WebVariant> = wanted.iter().filter_map(|w| answer_variant(app, ctx, w, &table)).collect();
    on_dialog(host, |d| answers.into_iter().for_each(|v| d.set_variant(v)));
}

/// The encode `w` as a picture. `None` while a pane that has shown no size waits for that of its slice files
/// ([`slice_sizes`]).
fn answer_variant(app: &mut VectorcraftApp, ctx: &egui::Context, w: &WantedVariant, table: &Value) -> Option<WebVariant> {
    let (index, revision) = (w.index, w.request.revision);
    let settings = app.session.web_settings(&export_of(app, &w.request.options, table));
    let rendered = settings.and_then(|s| render_for(app, &s).map(|(key, r)| (s, key, r)));
    let (s, key, r) = match rendered {
        Ok(rendered) => rendered,
        Err(e) => return Some(WebVariant::failed(index, revision, e)),
    };
    let Some(st) = app.session.active() else { return Some(WebVariant::failed(index, revision, "no document")) };
    let variant = optimise(ctx, &st.doc, &r, &key, &s, w);
    if variant.picture.is_err() {
        return Some(variant);
    }
    slice_sizes::with_size(app, variant, &key, &r, s)
}

/// Whether the document or its selection, which `art` ([`art_key`]) stands for, changed since the last pass. A change
/// made while the dialog is open changes the files Save writes.
fn art_changed(app: &mut VectorcraftApp, art: String) -> bool {
    let changed = app.web_export.art.as_ref().is_some_and(|before| *before != art);
    app.web_export.art = Some(art);
    changed
}

/// Send the Original pane's picture when its rendering is new.
fn answer_original(app: &mut VectorcraftApp, ctx: &egui::Context, host: &craft::ui::shell::WindowDialogs) {
    let fresh = match (&app.web_export.original, &app.web_export.render) {
        (None, Some((key, Ok(r)))) => Some(original_texture(ctx, key, r)),
        _ => None,
    };
    if let Some(texture) = fresh {
        app.web_export.original = Some(texture);
        on_dialog(host, |d| d.set_original(texture));
    }
}

/// Whether `edit` replaces the color table whatever the document shows: Restore Generated Table and a picked preset.
fn replaces_table(edit: &ColorTableEdit) -> bool {
    matches!(edit, ColorTableEdit::Restore | ColorTableEdit::Preset(_))
}

/// Applies the `events` that [`replaces_table`] names, in order. A preset's table takes the place of the whole table, and
/// its matte that of the matte.
fn replace_table(app: &mut VectorcraftApp, events: &[ColorTableEvent]) {
    for event in events {
        match &event.edit {
            ColorTableEdit::Restore => color_table::restore(&mut app.web_export.table),
            ColorTableEdit::Preset(name) => {
                let WebExport { table, matte, presets, .. } = &mut app.web_export;
                if let Some(preset) = presets.iter().find(|preset| preset.name == *name) {
                    *table = preset.table.clone();
                    *matte = Some(preset.matte.clone());
                }
            }
            _ => {}
        }
    }
}

/// Applies the color table edits the dialog filed. A Delete, and a preset with another table, clear the dialog's color
/// selection, which names cells by their place.
fn edit_table(app: &mut VectorcraftApp, ctx: &egui::Context, host: &craft::ui::shell::WindowDialogs, asked: &Asked) {
    let applied = apply_table_events(app, &asked.options, &asked.tables);
    if applied.moves_cells {
        clear_color_selection(ctx, host, asked.id);
    }
    if let Some(reason) = applied.refused {
        app.status(reason);
    }
}

/// Selects no cell of the color table in the dialog `id`.
fn clear_color_selection(ctx: &egui::Context, host: &craft::ui::shell::WindowDialogs, id: DialogId) {
    host.with(|h| h.set_json_field(ctx, id, "colorSelection", json!([])).ok());
}

/// What [`apply_table_events`] did.
#[derive(Default)]
struct AppliedEdits {
    /// Whether a color was deleted or a preset brought another table.
    moves_cells: bool,
    /// Why the last refused edit was refused.
    refused: Option<String>,
}

/// Applies `events` in order to the color table of a dialog with `options`. An edit of selected colors reads the
/// palette that the table shows once the last event before it that [`replaces_table`] names has been applied. A refused
/// edit does not stop the ones after it.
fn apply_table_events(app: &mut VectorcraftApp, options: &SaveForWebOptions, events: &[ColorTableEvent]) -> AppliedEdits {
    let mut shown: Option<Vec<[u8; 3]>> = None;
    let mut applied = AppliedEdits::default();
    for event in events {
        if replaces_table(&event.edit) {
            let before = app.web_export.table.clone();
            replace_table(app, std::slice::from_ref(event));
            applied.moves_cells |= matches!(event.edit, ColorTableEdit::Preset(_)) && app.web_export.table != before;
            shown = None;
            continue;
        }
        let colors = match shown.take().map_or_else(|| shown_colors(app, options), Ok) {
            Ok(colors) => colors,
            Err(e) => {
                applied.refused = Some(e);
                continue;
            }
        };
        match color_table::apply(&mut app.web_export.table, &event.edit, &event.colors, &colors) {
            Ok(()) => applied.moves_cells |= matches!(event.edit, ColorTableEdit::Delete),
            Err(e) => applied.refused = Some(e),
        }
        shown = Some(colors);
    }
    applied
}

/// The source colours of the palette the dialog's settings `options` show, with the table as it stands.
fn shown_colors(app: &mut VectorcraftApp, options: &SaveForWebOptions) -> Result<Vec<[u8; 3]>, String> {
    let settings = app.session.web_settings(&export_of(app, options, &app.web_export.table))?;
    Ok(encoded(app, &settings)?.colors.iter().map(|c| c.source).collect())
}

/// The Color Picker's OK for the colour table cell `key` of the open dialog `parent`: the cell's colour `from`
/// is shifted to `to` in the table at once, so Done or Save in the dialog's next pass keeps the shift. A colour
/// the palette no longer shows is not shifted, and a refused shift shows in the status line. `false` when
/// `parent` is not Save for Web or `key` is not its palette, and the picker answers the row instead.
pub(crate) fn take_palette_pick(app: &mut VectorcraftApp, parent: DialogId, key: &str, from: Srgba, to: Srgba) -> bool {
    let Some(host) = app.dialogs() else { return false };
    if key != PALETTE_COLOR_KEY {
        return false;
    }
    let Some(options) = host.with(|h| h.get_mut_by_id::<HostedSaveForWeb>(parent).map(|d| d.current().clone())) else {
        return false;
    };
    if let Some(reason) = document_problem(app) {
        app.status(reason);
        return true;
    }
    let rgb = |c: Srgba| {
        let [r, g, b, _] = c.to_rgba().0;
        [r, g, b]
    };
    let edit = ColorTableEdit::Shift(rgb(to));
    let before = app.web_export.table.clone();
    let shifted = shown_colors(app, &options).and_then(|shown| color_table::apply(&mut app.web_export.table, &edit, &[rgb(from)], &shown));
    if let Err(e) = shifted {
        app.status(e);
    }
    if app.web_export.table != before {
        forget_optimized(app, &host);
    }
    true
}

/// Runs what the preset list asked for and shows a failure in the status line.
fn update_presets(app: &mut VectorcraftApp, host: &craft::ui::shell::WindowDialogs, events: Vec<WebPresetEvent>, table_changed: bool) {
    let refresh = table_changed || !events.is_empty();
    for event in events {
        let r = match event {
            WebPresetEvent::Saved(p) => {
                let mut v = export_of(app, &p.options, &app.web_export.table);
                v["name"] = json!(p.name);
                app.run("webExport.presets.save", v)
            }
            // The reference app's list has no rename: it is a save under the new name and a delete of the old.
            WebPresetEvent::Renamed { from, to, .. } => rename_preset(app, &from, &to),
            WebPresetEvent::Deleted(name) => app.run("webExport.presets.delete", json!({ "name": name })),
            _ => continue,
        };
        if let Err(e) = r {
            app.status(e);
        }
    }
    if refresh {
        let presets = dialog_presets(app);
        on_dialog(host, |d| d.set_presets(presets));
    }
}

/// Saves the preset `from` under `to`, then deletes `from`.
fn rename_preset(app: &mut VectorcraftApp, from: &str, to: &str) -> Result<Value, String> {
    let preset = app.session.web_presets().into_iter().find(|p| p.name == from).ok_or_else(|| format!("no preset named {from}"))?;
    let mut v = preset.settings.to_json();
    v["name"] = json!(to);
    app.run("webExport.presets.save", v)?;
    app.run("webExport.presets.delete", json!({ "name": from }))
}

/// Whether the active document has slices.
fn has_slices(app: &VectorcraftApp) -> bool {
    app.session.active().is_some_and(|st| !st.doc.slice_ids().is_empty())
}

/// The `webExport.optimizeToFileSize` params: `options`, the desired size and, with slices, what it covers.
fn optimize_params(app: &VectorcraftApp, options: &SaveForWebOptions, desired_k: f64, start: Option<&str>, scope: &str) -> Value {
    let mut p = export_of(app, options, &app.web_export.table);
    if let Some(o) = p.as_object_mut() {
        o.insert("desiredK".into(), json!(desired_k));
        if let Some(start) = start {
            o.insert("startWith".into(), json!(start));
        }
        if has_slices(app) {
            o.insert("use".into(), json!(scope));
        }
    }
    p
}

/// The size Optimize to File Size… starts at, in bytes: what the current settings give what Use
/// measures, the image slices' files together when there are slices, else the image's file.
fn optimize_start(app: &mut VectorcraftApp, options: &SaveForWebOptions) -> Option<u64> {
    if has_slices(app) {
        let p = optimize_params(app, options, webexport::MAX_DESIRED_K, None, "allSlices");
        let r = app.run("webExport.optimizeToFileSize", p).ok()?;
        return r["achieved"].as_bool().filter(|a| *a).and_then(|_| r["bytes"].as_u64());
    }
    let s = app.session.web_settings(&export_of(app, options, &app.web_export.table)).ok()?;
    encoded(app, &s).ok().map(|o| o.bytes.len() as u64)
}

/// Runs `webExport.optimizeToFileSize` for the dialog's request. The settings it finds replace the
/// dialog's. The result records the art it measured and whether memory ran short for a CMYK image
/// in the measurement, under `lacksImage`.
fn run_optimize(app: &mut VectorcraftApp, req: &OptimizeRequest) -> Result<OptimizeAnswer, String> {
    let start = match req.start {
        OptimizeStart::Auto => "auto",
        _ => "current",
    };
    let scope = match req.scope {
        OptimizeScope::EachSlice => "eachSlice",
        OptimizeScope::CurrentSlice => "currentSlice",
        _ => "allSlices",
    };
    let p = optimize_params(app, &req.options, req.desired_k, Some(start), scope);
    let before = vectorcraft_render::decode_failures();
    let r = app.run("webExport.optimizeToFileSize", p)?;
    let lacks_image = vectorcraft_render::DecodeFailures::since(before).no_memory_for_inks();
    let found = app.session.web_settings(&r["settings"])?;
    app.web_export.table = serde_json::to_value(&found.color_table).unwrap_or_default();
    app.web_export.matte = Some(found.matte.clone());
    app.web_export.optimized = Some(json!({
        "settings": r["settings"], "bytes": r["bytes"], "targetBytes": r["targetBytes"],
        "achieved": r["achieved"], "art": art_key(app), "lacksImage": lacks_image,
    }));
    let natural = WebSettings { width: None, height: None, percent: None, ..found.clone() };
    let natural = render_for(app, &natural).ok().map(|(_, r)| PixelSize::new(r.width, r.height));
    let notes = io::notes_of(&r);
    if let Some(first) = notes.first() {
        io::show_with_notes(app, first.clone(), notes);
    }
    Ok(OptimizeAnswer::new(
        Some(options_of(&found, natural)),
        r["bytes"].as_u64().unwrap_or(0),
        r["targetBytes"].as_u64().unwrap_or(0),
        r["achieved"] == json!(true),
    ))
}

/// Answers Save…'s request for a path. Bad settings never open a save panel; the web downloads, so
/// the suggested name stands in for the path.
fn ask_path(app: &mut VectorcraftApp, host: &craft::ui::shell::WindowDialogs, id: DialogId, req: PathRequest, options: &SaveForWebOptions) {
    // An automation confirm that asks for the path has set its own.
    app.web_export.scope.get_or_insert_with(ScopeHandle::capture);
    let WebExport { table, matte, .. } = &app.web_export;
    let settings = match app.session.web_settings(&settings_of(matte.as_deref(), options, table, None)) {
        Ok(s) => s,
        Err(e) => {
            on_dialog(host, HostedSaveForWeb::cancel_requests);
            return app.status(e);
        }
    };
    let key = req.key.clone();
    if io::is_web(app) {
        return answer_path(app, id, &key, PathBuf::from(req.file_name.unwrap_or_default()));
    }
    let ext = if settings.output == WebOutput::Html { "html" } else { settings.format.ext() };
    let mut pick = PickRequest::save("export").suggested_extension(ext);
    if let Some(name) = &req.file_name {
        pick = pick.file_name(name.clone());
    }
    for f in &req.filters {
        let extensions: Vec<&str> = f.extensions.iter().map(String::as_str).collect();
        pick = pick.filter(f.name.clone(), &extensions);
    }
    // A cancelled panel has no path.
    let opening = app.web_export.opening.clone();
    file_asks::ask(app, pick, Owner::Free, move |app, picked| {
        if !Arc::ptr_eq(&opening, &app.web_export.opening) {
            return Ok(Value::Null);
        }
        if let Some(reason) = document_problem(app) {
            if let Some(host) = app.dialogs() {
                on_dialog(&host, HostedSaveForWeb::cancel_requests);
            }
            app.status(reason);
            return Ok(Value::Null);
        }
        match picked.first_path() {
            Some(path) => answer_path(app, id, &key, path),
            None => {
                if let Some(host) = app.dialogs() {
                    on_dialog(&host, HostedSaveForWeb::cancel_requests);
                }
            }
        }
        Ok(Value::Null)
    });
}

/// Gives the dialog `id` the path its request `key` asked for.
fn answer_path(app: &mut VectorcraftApp, id: DialogId, key: &str, path: PathBuf) {
    // The panel asked about a file that was there when it closed.
    let approved = !io::is_web(app)
        && !app.file_asks.unasked()
        && path.to_str().is_some_and(|path| app.services.exists.as_ref().is_some_and(|exists| exists(path)));
    app.web_export.panel = Some((path.clone(), approved));
    if let Some(host) = app.dialogs() {
        app.web_export.answered = host.with(|h| h.get_mut_by_id::<HostedSaveForWeb>(id).map(|d| d.answer_path(key, path))).is_some();
    }
}

/// The dialog closed with Save… or Done: [`finish_in_scope`] in the file access scope of what asked for it.
fn finish(app: &mut VectorcraftApp, result: SaveForWebResult) {
    match app.web_export.scope.take() {
        Some(scope) => scope.run(|| finish_in_scope(app, result)),
        None => finish_in_scope(app, result),
    }
}

/// The settings are remembered, and with a path the files are written. Failures show in the status line; the dialog has
/// closed. A refused color table edit is one of them: nothing is remembered or written without it.
fn finish_in_scope(app: &mut VectorcraftApp, result: SaveForWebResult) {
    let mut problem = document_problem(app).map(str::to_owned);
    // The edits that no pass took before the dialog closed. The other document has none of the selected colors.
    if problem.is_some() {
        replace_table(app, &result.table_events);
        problem = problem.filter(|_| result.path.is_some());
    } else {
        problem = apply_table_events(app, &result.options, &result.table_events).refused;
    }
    let WebExport { table, matte, panel, .. } = std::mem::take(&mut app.web_export);
    if let Some(reason) = problem {
        return app.status(reason);
    }
    // The remembered output settings stay as they are: a request may not see their background image.
    let settings = settings_of(matte.as_deref(), &result.options, &table, None);
    if let Err(e) = app.run("webExport.settings", settings.clone()) {
        return app.status(e);
    }
    let Some(path) = result.path else { return };
    let mut p = with_output_settings(app, settings);
    let result = if io::is_web(app) {
        // The web downloads, so the name the panel stood in for is no path.
        save(app, p)
    } else {
        let destination = panel.filter(|(answer, _)| *answer == path).map_or(Destination::Given, |(_, approved)| Destination::Panel { approved });
        let Some(path) = path.to_str() else { return app.status("Choose a Unicode file name.") };
        let path = export_path(path);
        p["path"] = json!(path);
        write(app, p, path, destination)
    };
    if let Err(e) = result {
        app.status(e);
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_output;
#[cfg(test)]
mod tests_table;
