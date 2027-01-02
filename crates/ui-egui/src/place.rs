//! File → Place in the app: picking the files, the Place dialog's options, files dropped on the
//! window, the loaded place cursor and the Control bar's image details. The engine places
//! (`file.place`, `file.place.queue`); this gathers the files and options.

use std::cell::RefCell;
use std::sync::{Arc, Mutex};
pub use vectorcraft_ui_dialogs::place::PlaceOptions;

use craft::behavior::CanvasView;
use craft::behavior::{Input, Metrics, Sense};
use craft::host::{PickRequest, Picked};
use craft::ui::buttons::{Button, Link};
use craft::ui::contract::DropOperation;
use craft::ui::contract::{Common, Component, Cx, MeasureCx, Pointer as _, Props, Role, Show as _, ShowContainer as _, Trigger, clicked};
use craft::ui::display::{Badge, Picture, PictureSize, Shade, Text};
use craft::ui::layout_components::Row;
use craft::ui::list::{ThumbAspect, ThumbSize};
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::popover::WholeWindow;
use craft::ui::primitives::textures::Revision;
use craft::ui::runtime::drag::{DropMark, DropTarget as FilesTarget, OsFile, OsFiles, WindowDropTarget};
use craft::ui::style::{ComponentStyle, StyleCx};
use craft_geom::Point;
use egui::{Response, Vec2};
use serde_json::{Value, json};
use vectorcraft_doc::NodeKind;
use vectorcraft_engine::cmd::fileio;
use vectorcraft_engine::file_access::{self, ScopeHandle};

use crate::dialogs::import_opens::Held;
use crate::file_asks::Owner;
use crate::font_studio::import_fonts;
use crate::placing::{GivenFile, ReadOrigin};
use crate::{VectorcraftApp, io};

/// The loaded place cursor's thumbnail size (px on the longer side).
const THUMB: u32 = 64;

/// A file dropped on a canvas that arrived asynchronously (web, where the bytes are read after the
/// drop).
pub struct PlaceArrival {
    pub name: String,
    pub bytes: Vec<u8>,
    pub drop: DropAt,
}

pub type PlaceInbox = Arc<Mutex<Vec<PlaceArrival>>>;

/// A font dropped on Create Font, by its row in the list of its import.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FontRow(pub(crate) u64);

/// What a browser does with a dropped file before it reads it ([`VectorcraftApp::font_drop`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontDrop {
    /// Create Font does not take the file. It goes where [`VectorcraftApp::drop_target`] says.
    Other,
    /// Create Font shows why it does not take the font, which is not read.
    Refused,
    /// The font is listed in this row, which waits for its bytes in a [`FontInbox`].
    Reads(FontRow),
}

/// The fonts dropped on Create Font that a browser has read, each `None` when it could not be read.
pub type FontInbox = Arc<Mutex<Vec<(FontRow, Option<Vec<u8>>)>>>;

/// Where files dropped on a canvas land: document `doc` ([`vectorcraft_engine::DocState::uid`]) at
/// `at` (document coordinates), embedded when Shift was held. The document is kept because the web
/// reads dropped files asynchronously: another document may have become active when they arrive.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DropAt {
    pub doc: u64,
    /// The document's [`vectorcraft_engine::DocState::reverts`] at the drop: files that arrive
    /// after File → Revert threw that content away are not placed.
    pub reverts: u64,
    pub at: Point,
    pub embed: bool,
}

/// Where a file dropped on the window goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DropTarget {
    /// The canvas of the document it was dropped on.
    Place(DropAt),
    /// Opened as File → Open opens it: no document is open, the drop missed the canvas (the tab
    /// bar), it is a document dropped where the platform doesn't say, or it is a library, a presets
    /// file, a plug-in or a shortcut set.
    Open,
}

/// Where a dropped file landed, as far as the platform says.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DropSpot {
    /// On the active canvas, at this document point.
    Canvas(Point),
    /// On a tiled canvas, identified by its document uid and point.
    TiledCanvas { doc: u64, at: Point },
    /// Off the canvas: a panel, the tab bar, a dialog.
    Elsewhere,
    /// The platform gives no place (floating panel windows, desktop drags without a position).
    Unknown,
}

/// Does a file named `name` open as a document of its own (vector art: native, SVG, PDF, `.ai`,
/// EPS, DXF, metafiles) rather than being a picture or text to place?
pub fn is_document(name: &str) -> bool {
    fileio::format_for_name(name).is_some_and(|f| f.read && !f.raster)
}

/// The app's Place state (not saved with the preferences).
#[derive(Default)]
pub struct PlaceState {
    /// Web: the bytes of the files picked for the Place dialog, by selection token.
    pub(crate) picked: Vec<(String, Vec<u8>)>,
    /// The loaded cursor's thumbnails by original queue entry, with names for display.
    thumbs: Vec<(String, Thumb)>,
    /// The Control bar's `image.info`, for (document uid, revision, image id).
    info: Option<((u64, u64, u64), Value)>,
    /// The Place dialog's lines about its files while they are read off the UI thread: the
    /// dialog's files, and the lines once they are read.
    reading_lines: Option<(Value, std::sync::mpsc::Receiver<Vec<String>>)>,
    /// The destination canvas limit and General unit used for the current dialog's dimensions, even after the
    /// worker completed.
    line_key: Option<(f64, vectorcraft_doc::Unit)>,
    /// The files of the loaded place cursor ask for their import options when clicked or dragged
    /// (the Place dialog loaded it with Show Import Options on).
    queue_asks: bool,
    /// The size a click places each original queue entry at, including entries without a size.
    queue_sizes: Vec<Option<(f64, f64)>>,
    /// Whether each original queue entry is an encrypted PDF, which asks for its password.
    queue_locked: Vec<bool>,
    /// The engine's count of cursor loads ([`vectorcraft_engine::Session::place_queue_loads`]) when
    /// `queue_asks`, `queue_sizes` and `queue_locked` were set: a later load (`tool.setOption`, a
    /// script) clears them.
    queue_load: u64,
    /// The import options dialog a click of the cursor opened (the token in its params'
    /// [`ASKED`]), with the automation roots the cursor was loaded in: its OK, pressed outside any
    /// roots, places the file within them. Cleared when the cursor is loaded again.
    asked: Option<(u64, std::sync::Arc<vectorcraft_engine::file_access::AutomationRoots>)>,
    /// The size the loaded cursor's thumbnail and count took when last shown, which places them on the side of the
    /// pointer where they fit ([`cursor_overlay`]).
    cursor_size: Vec2,
}

/// The `file.place` param that ties an import options dialog's OK to the click of the place cursor
/// that opened it ([`PlaceState::asked`]); hidden from the dialog's fields and removed before the
/// file is placed.
const ASKED: &str = "__placeCursorAsk";

/// The `file.place` param that keeps where a file dropped on a canvas goes (`{doc, reverts}`, as
/// [`DropAt`]) through the import options dialog the drop opened, so its OK places the file in that
/// document; hidden from the dialog's fields and removed before the file is placed.
const DROPPED: &str = "__dropTarget";

/// Normal Place import options wait for their opening drawing. Canvas drops already name their destination.
pub(crate) fn import_options_drawing(app: &VectorcraftApp, params: &Value) -> Option<u64> {
    app.session.active().filter(|_| params.get(DROPPED).is_none()).map(|st| st.uid)
}

pub(crate) fn check_import_options_drawing(app: &VectorcraftApp, drawing: Option<u64>) -> Result<(), String> {
    if drawing.is_some_and(|drawing| app.session.active().is_none_or(|st| st.uid != drawing)) {
        return Err(tl!("Return to the original drawing to place the file").into());
    }
    Ok(())
}

/// The `file.place` param that holds the import options a Shift-click of the place cursor set
/// aside ([`set_aside_import_options`]): the file is placed with them when no import options dialog
/// opens for it. Removed before any dialog opens.
const SET_ASIDE: &str = "__placeCursorOptions";

/// A place cursor thumbnail, decoded when the cursor is loaded.
struct Thumb {
    source_index: usize,
    image: std::sync::Arc<egui::ColorImage>,
}

impl PlaceState {
    /// The names of the files the loaded cursor has thumbnails of.
    #[cfg(test)]
    pub(crate) fn thumbnails(&self) -> Vec<&str> {
        self.thumbs.iter().map(|(n, _)| n.as_str()).collect()
    }

    /// The current entry's thumbnail, even after earlier entries with the same name are removed.
    pub(crate) fn cursor_thumbnail(&self, options: &Value) -> Option<(usize, &egui::ColorImage)> {
        let source_index = usize::try_from(options["sourceIndex"].as_u64()?).ok()?;
        let (_, thumb) = self.thumbs.iter().find(|(_, thumb)| thumb.source_index == source_index)?;
        Some((source_index, thumb.image.as_ref()))
    }
}

/// Run engine command `id` itself (past the UI's handling of the same id); an error shows in the
/// status bar.
fn engine(app: &mut VectorcraftApp, id: &str, p: &Value) -> Result<Value, String> {
    let r = app.session.execute(id, p).map_err(|e| e.to_string());
    app.sync_views();
    if let Err(e) = &r {
        app.status(e.clone());
    }
    r
}

// ---------- File → Place… ----------

/// File → Place… (`file.place`): with a file (`path` or `name` + `dataBase64`), place it, centred
/// in the view unless `at`, `rect` or `replace` say otherwise (a text file without `text` options,
/// a DXF drawing without `dxf` options, a PSD file embedded without `layers` (when the user places
/// it) and a PDF with several pages or a password and no `page` ask for them first, unless
/// `showImportOptions: false` places them with the options confirmed last); with `paths`, the
/// Place dialog for them; with neither, pick the files first. The file is read and placed at once
/// (MCP, scripts).
pub fn run(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    place_file(app, p, Read::AtOnce)
}

/// [`run`] for a file the user places (the Place dialog's OK, [`io::place_bytes`], the OK of the
/// import options Place asks for): on the desktop the file is read off the UI thread
/// ([`crate::placing::start`]), and the result is then `{background: true, status}`.
pub fn run_for_user(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    place_file(app, p, Read::ForUser { dropped: false })
}

/// [`run_for_user`] for the OK of import options that showed `file`, which was `origin` when it was read from
/// `path`: the bytes the dialog holds are placed, not the file as it is on disk now. A file the dialog left
/// on disk is an error when it changed since. The link and the journal keep the path.
/// An error when the caller may not read the file the bytes came from ([`crate::placing::check_given`]),
/// or the file `path` leads to now.
/// Without `path`, `p` alone names the file: by its bytes, or by the path the dialog's was changed to.
pub(crate) fn run_from_dialog(app: &mut VectorcraftApp, p: &Value, path: Option<&str>, file: Held, origin: &ReadOrigin) -> Result<(), String> {
    app.placing.bytes_next = path.map(|path| GivenFile { path: path.to_string(), file, origin: origin.clone() });
    let r = run_for_user(app, p).map(|_| ());
    app.placing.bytes_next = None;
    r
}

/// The scope [`place_file`] places in for the OK of the import options asked for with the params `p`: the
/// caller's own, or, when it has no roots, the roots of the place cursor whose click asked ([`ASKED`]).
pub(crate) fn asked_scope(app: &VectorcraftApp, p: &Value) -> ScopeHandle {
    let token = p.get(ASKED).and_then(Value::as_u64);
    match &app.place.asked {
        Some((asked, roots)) if token == Some(*asked) && file_access::current().is_none() => file_access::confine(Some(roots), ScopeHandle::capture),
        _ => ScopeHandle::capture(),
    }
}

/// How [`place_file`] and [`queue_files`] read files: at once, or for the user, off the UI thread
/// where they can ([`crate::placing::available`]); `dropped` when the file was dropped on the canvas.
#[derive(Clone, Copy)]
enum Read {
    AtOnce,
    ForUser { dropped: bool },
}

fn place_file(app: &mut VectorcraftApp, p: &Value, mut read: Read) -> Result<Value, String> {
    // A file dropped on a canvas, and the OK of the import options its drop asked for, go to the
    // document it was dropped on, which becomes active again; not when that document has closed or
    // been reverted since.
    if let Some(target) = p.get(DROPPED) {
        let field = |k: &str| target.get(k).and_then(Value::as_u64);
        let Some(i) = app.session.documents().iter().position(|st| Some(st.uid) == field("doc")) else {
            return Err("the document it was dropped on was closed".into());
        };
        if app.session.documents().get(i).is_some_and(|st| Some(st.reverts) != field("reverts")) {
            return Err("the document it was dropped on was reverted".into());
        }
        app.session.set_active(i);
        if let Read::ForUser { .. } = read {
            read = Read::ForUser { dropped: true };
        }
    }
    within_asked_roots(app, p, |app| place_file_in(app, p, read))
}

/// Runs `run` for the OK of the import options asked for with the params `p`. When a click of the
/// place cursor asked for them ([`ASKED`]), it runs within the roots the cursor was loaded in, or
/// within the caller's own when it has some; an error once that cursor is no longer loaded.
pub(crate) fn within_asked_roots<T>(
    app: &mut VectorcraftApp,
    p: &Value,
    run: impl FnOnce(&mut VectorcraftApp) -> Result<T, String>,
) -> Result<T, String> {
    let Some(token) = p.get(ASKED) else { return run(app) };
    forget_older_queue(app);
    let Some(roots) = app.place.asked.as_ref().filter(|(t, _)| Some(*t) == token.as_u64()).map(|(_, r)| r.clone()) else {
        return Err("the place cursor that asked for these import options is no longer loaded".into());
    };
    if vectorcraft_engine::file_access::current().is_some() {
        return run(app);
    }
    vectorcraft_engine::file_access::confine(Some(&roots), || run(app))
}

/// Reads `file.place`'s `paths` as a list of strings. Returns `None` for a missing or null value and an error for other types.
fn given_paths(p: &Value) -> Result<Option<Vec<String>>, String> {
    let list = match p.get("paths") {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::Array(list)) => list,
        Some(_) => return Err("`paths` must be a list".into()),
    };
    let paths: Option<Vec<String>> = list.iter().map(|path| path.as_str().map(str::to_owned)).collect();
    paths.map(Some).ok_or_else(|| "paths must be strings".into())
}

/// The `file.place` params that the engine's command does not take: the files that the Place dialog lists, and what the app
/// keeps for the OK of an import options dialog.
const APP_PARAMS: [&str; 4] = ["paths", ASKED, DROPPED, SET_ASIDE];

/// The params `p` of `file.place` without those that only the app takes ([`APP_PARAMS`]).
pub(crate) fn engine_params(p: &Value) -> Value {
    let mut p = p.clone();
    if let Some(given) = p.as_object_mut() {
        given.retain(|key, _| !APP_PARAMS.contains(&key.as_str()));
    }
    p
}

/// Whether `file.place` takes `key`, in the app or in the engine.
fn takes_key(key: &str) -> bool {
    let doc = vectorcraft_engine::find_command("file.place").map(|spec| spec.params);
    APP_PARAMS.contains(&key) || doc.is_none_or(|doc| vectorcraft_engine::cmd::params::takes_key(doc, key))
}

/// Refuses a key of `p` that `file.place` takes neither in the app nor in the engine, before a dialog opens. A saved step
/// that is played is not refused. [`place_file_in`] leaves such a key out of it.
fn check_place_keys(app: &VectorcraftApp, p: &Value) -> Result<(), String> {
    let Some(spec) = vectorcraft_engine::find_command("file.place").filter(|_| !app.session.replaying()) else { return Ok(()) };
    let given = p.as_object().into_iter().flat_map(|given| given.keys()).filter(|key| !APP_PARAMS.contains(&key.as_str()));
    let keys: Value = given.map(|key| (key.clone(), Value::Null)).collect();
    vectorcraft_engine::check_keys(spec.id, spec.params, &keys).map_err(|e| e.to_string())
}

fn place_file_in(app: &mut VectorcraftApp, p: &Value, read: Read) -> Result<Value, String> {
    crate::placing::check_given(app)?;
    check_place_keys(app, p)?;
    let show = match p.get("showImportOptions") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => return Err("`showImportOptions` must be true or false".into()),
    };
    let ask = show.unwrap_or(true);
    let paths = given_paths(p)?;
    // A saved step with both places the one file.
    if paths.is_some() && !app.session.replaying() && ["path", "dataBase64"].iter().any(|key| p.get(key).is_some_and(|v| !v.is_null())) {
        return Err("give one file (`path` or `dataBase64`) or `paths`, not both".into());
    }
    let mut p = p.clone();
    let mut set_aside = None;
    if let Some(o) = p.as_object_mut() {
        // The OK of an import options dialog places the file when the saved step that opened it has been played. Its
        // params are then checked as those of any other run. A null Crop To box of a saved step is one left out.
        if app.session.replaying() {
            o.retain(|key, value| takes_key(key) && !(value.is_null() && matches!(key.as_str(), "crop" | "cropTo")));
        }
        o.remove("showImportOptions");
        // The engine's `file.place` takes one file.
        o.remove("paths");
        set_aside = o.remove(SET_ASIDE);
    }
    // A file placed with an importer plug-in `importer` names goes to that importer, without the
    // import options of a built-in format that reads its extension.
    let builtin = p.get("importer").is_none_or(Value::is_null);
    if !ask && builtin {
        // Placed with the options confirmed last for the format.
        if p.get("text").is_none() && crate::dialogs::text_import::is_text(&p) {
            p["text"] = crate::dialogs::text_import::last_options(app);
        }
        if let Some(dxf) = crate::dialogs::dxf_import::last_options(app, &p) {
            p["dxf"] = dxf;
        }
        crate::dialogs::psd_import::last_options(app, &mut p);
    }
    if builtin && p.get("text").is_none() && crate::dialogs::text_import::is_text(&p) {
        return Ok(crate::dialogs::text_import::open(app, &p));
    }
    // Beside a list of files, a null `path` or `dataBase64` is one left out.
    let left_out = |key: &str| p.get(key).is_none_or(|v| v.is_null() && paths.is_some());
    if left_out("path") && left_out("dataBase64") {
        let Some(paths) = paths else { return Ok(pick(app, &p)) };
        let files: Vec<Value> = paths.into_iter().map(|path| with_importer(json!({ "path": path }), &p)).collect();
        if files.is_empty() {
            return Err("paths: give at least one file".into());
        }
        open_dialog(app, files, show);
        return Ok(Value::Null);
    }
    // A PDF with several pages or a password asks for the page, box and password first; with
    // Show Import Options off, or with a `page` given, only an encrypted one asks, for its password.
    let offered = builtin && ((ask && crate::dialogs::import_pdf::offer_place(app, &p)) || crate::dialogs::import_pdf::offer_place_password(app, &p));
    if offered {
        return Ok(Value::Null);
    }
    // A DWG drawing the user places is converted off the UI thread before its import options open.
    if builtin
        && ask
        && matches!(read, Read::ForUser { .. })
        && crate::placing::available(app)
        && crate::dialogs::dxf_import::convert_place_in_background(app, &p)
    {
        return Ok(Value::Null);
    }
    // A DXF drawing asks for its import options.
    if builtin && ask && crate::dialogs::dxf_import::offer_place(app, &p) {
        return Ok(json!({ "dialog": crate::dialogs::dxf_import::KIND }));
    }
    // A PSD file with several layers or with slices that the user embeds asks for its import
    // options. A place run as a command (MCP, scripts) places at once and takes `layers` and
    // `importSlices` itself.
    if builtin && ask && matches!(read, Read::ForUser { .. }) && crate::dialogs::psd_import::offer_place(app, &p) {
        return Ok(json!({ "dialog": crate::dialogs::psd_import::KIND }));
    }
    if let (Some(Value::Object(kept)), Some(o)) = (set_aside, p.as_object_mut()) {
        for (k, v) in kept {
            o.entry(k).or_insert(v);
        }
    }
    default_at(app, &mut p);
    if let Some(o) = p.as_object_mut() {
        o.remove(ASKED);
        o.remove(DROPPED);
    }
    // An embedded PDF without `textAs` takes the `pdfTextAs` preference, placed by the user or run
    // as a command.
    crate::dialogs::import_pdf::place_with_preferred_text_as(app, &mut p);
    match read {
        Read::ForUser { dropped } if crate::placing::available(app) => {
            let r = crate::placing::start(app, &p, dropped);
            if let Err(e) = &r {
                app.status(e.clone());
            }
            r
        }
        _ => match crate::placing::given_file(app, &p) {
            // A file placed through its import options places the bytes the dialog showed.
            Some(file) => {
                // The edit the tool computes on another thread comes first; when it fails, nothing
                // is placed, as `file.place` run as a command does.
                let r = app.session.finish_tool_edit();
                let failed = r.as_ref().err().map(ToString::to_string);
                crate::canvas::apply_requests(app, r);
                if let Some(e) = failed {
                    return Err(e);
                }
                let job = app.session.prepare_place(&p).and_then(|job| file.given_to(job).read());
                let r = job.and_then(|read| app.session.place_read(read)).map_err(|e| e.to_string());
                app.sync_views();
                match &r {
                    Err(e) => app.status(e.clone()),
                    // As a place read off the UI thread shows them ([`crate::placing`]).
                    Ok(v) => crate::placing::Placed::of(app, v).report(app),
                }
                r
            }
            None => {
                let r = engine(app, "file.place", &p);
                // A file the user places shows its warnings, as one read off the UI thread does.
                if let (Read::ForUser { .. }, Ok(v)) = (read, &r) {
                    crate::placing::Placed::of(app, v).report(app);
                }
                r
            }
        },
    }
}

/// The document `file.place` puts a file in with the params `p`: the one it was dropped on
/// ([`DROPPED`]), else the active one.
pub(crate) fn target_doc<'a>(app: &'a VectorcraftApp, p: &Value) -> Option<&'a vectorcraft_doc::Document> {
    let st = match p.get(DROPPED) {
        Some(target) => app.session.documents().iter().find(|st| Some(st.uid) == target.get("doc").and_then(Value::as_u64)),
        None => app.session.active(),
    };
    st.map(|st| &*st.doc)
}

/// Places at the center of the view when `p` names no place of its own.
pub(crate) fn default_at(app: &VectorcraftApp, p: &mut Value) {
    if ["at", "rect", "replace"].iter().all(|k| p.get(k).is_none())
        && let Some(v) = app.view()
    {
        p["at"] = json!([v.center.x, v.center.y]);
    }
}

/// Pick files to place: the Place dialog opens with them (on the web once they arrive), placed with
/// the importer plug-in and parameters `p` names ([`with_importer`]). Returns what
/// [`crate::file_asks::ask`] returns.
fn pick(app: &mut VectorcraftApp, p: &Value) -> Value {
    let request =
        fileio::place_dialog_filters().fold(PickRequest::open_many("place"), |request, (name, extensions)| request.filter(name, extensions));
    let with = with_importer(json!({}), p);
    // The web answers with the files' contents instead of paths.
    crate::file_asks::ask(app, request, Owner::Document, move |app, picked| {
        let files = match picked {
            Picked::Paths(paths) => {
                app.place.picked.clear();
                paths.into_iter().map(|path| with_importer(json!({ "path": path.to_string_lossy() }), &with)).collect()
            }
            Picked::Contents(files) => {
                // A replacement selection owns a new set of source bytes.
                app.place.picked.clear();
                files
                    .into_iter()
                    .map(|(name, bytes)| {
                        static SOURCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
                        let source = SOURCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed).to_string();
                        let entry = with_importer(json!({ "name": name, "__pickedSource": source }), &with);
                        app.place.picked.push((source, bytes));
                        entry
                    })
                    .collect()
            }
            // Only an open's answers carry files.
            _ => return Ok(Value::Null),
        };
        open_dialog(app, files, None);
        Ok(Value::Null)
    })
}

/// The params of `file.place` that name an importer plug-in and its parameters: a Place dialog file
/// entry carries them, and its file is read and placed with them.
const IMPORTER_KEYS: [&str; 2] = ["importer", "params"];

/// Place dialog file entry `file` with the importer plug-in and parameters `p` names
/// ([`IMPORTER_KEYS`]).
fn with_importer(mut file: Value, p: &Value) -> Value {
    for k in IMPORTER_KEYS {
        if let Some(v) = p.get(k).filter(|v| !v.is_null()) {
            file[k] = v.clone();
        }
    }
    file
}

/// The Place dialog for `files` (`{path}`, or `{name}` with the bytes in [`PlaceState`]), with Show
/// Import Options set to `show` when given, else as last chosen.
fn open_dialog(app: &mut VectorcraftApp, files: Vec<Value>, show: Option<bool>) {
    let Some(dialogs) = app.dialogs() else { return };
    let key = line_key(app);
    let info = lines(app, &files, key);
    let one_object = app.session.active().is_some_and(|d| d.selection.objects.len() == 1);
    let linked: Vec<bool> = files.iter().map(|f| is_document_file(app, f)).collect();
    let options =
        PlaceOptions { link: app.ui.place_link, template: false, replace: false, show_import_options: show.unwrap_or(app.ui.place_import_options) };
    let replace_enabled = files.len() == 1 && one_object;
    let dialog = crate::dialogs::place::PlaceDialog::new(files, info, options, replace_enabled, linked.contains(&true), linked.contains(&false));
    dialogs.with(|host| host.open(dialog));
}

/// The Place dialog's per-frame work: its lines once they are read off the UI thread, and its OK.
/// An error from placing shows in the status bar, as the dialog is closed by then.
// PLAN: the sheet puts `fill_lines` in the dialog's own show; the dialog has no `app`, so the pump fills it.
pub(crate) fn pump(app: &mut VectorcraftApp, ctx: &egui::Context) {
    use crate::dialogs::place::PlaceDialog;
    use craft::ui::dialog::DialogResult;
    let Some(dialogs) = app.dialogs() else { return };
    let (reading, answer, current_open) = dialogs.with(|host| {
        let reading = host.get_mut::<PlaceDialog>().is_some_and(|d| fill_lines(app, &d.files, &mut d.info));
        let answer = host.take::<PlaceDialog>();
        (reading, answer, host.is_open::<PlaceDialog>())
    });
    if reading {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
    // Place answers only after closing. Replacing an open Place leaves its Cancel while the new
    // dialog is open; that retired selection must not clear the current selection's cache.
    if current_open {
        return;
    }
    match answer {
        Some(DialogResult::Ok((files, options))) => {
            if let Err(e) = confirm(app, files, options) {
                app.status(e);
            }
        }
        Some(_) => {
            app.place.reading_lines = None;
            app.place.line_key = None;
            app.place.picked.clear();
        }
        None => {}
    }
}

/// Is dialog file entry `file` a document Link places as one locked object: a VectorCraft document,
/// or a PDF, `.ai`, EPS or PostScript file on disk? A DCS file (an EPS file naming its
/// plates) is placed as a linked image instead. Where the platform reads part of a file, only the
/// file's start is read; a file longer than that is taken to be at least as long as its binary EPS
/// header says, and one whose header can't be told from it counts as a document. A file that names
/// an importer plug-in is none of these, and none of it is read here.
fn is_document_file(app: &VectorcraftApp, file: &Value) -> bool {
    use vectorcraft_engine::cmd::place::{DCS_HEAD_BYTES, head_is_dcs};
    if file.get("importer").is_some() {
        return false;
    }
    let Some(path) = file.get("path").and_then(Value::as_str) else { return false };
    let native = ["vectorcraft", vectorcraft_format::LEGACY_EXTENSION, "vctemplate"];
    // The file's start, and the file's length when that is all of it.
    let bytes = || match (&app.services.read_head, &app.services.read) {
        (Some(read_head), _) => read_head(path, DCS_HEAD_BYTES + 1).ok().map(|mut b| {
            let whole = b.len() <= DCS_HEAD_BYTES;
            b.truncate(DCS_HEAD_BYTES);
            let size = if whole { b.len() as u64 } else { u64::MAX };
            (b, size)
        }),
        (None, Some(read)) => read(path).ok().map(|b| {
            let size = b.len() as u64;
            (b, size)
        }),
        (None, None) => None,
    };
    let dcs = |(b, size): &(Vec<u8>, u64)| {
        let head = b.get(..DCS_HEAD_BYTES).unwrap_or(b);
        vectorcraft_pdf::is_postscript(head) && head_is_dcs(head, *size).unwrap_or(false)
    };
    match fileio::extension(path).as_str() {
        e if native.contains(&e) => true,
        "pdf" | "ai" | "ait" => bytes().is_none_or(|b| !dcs(&b)),
        "eps" | "epsf" | "ps" => bytes().is_some_and(|b| vectorcraft_pdf::is_postscript(&b.0) && !dcs(&b)),
        _ => false,
    }
}

/// The engine params naming `file` (a dialog file entry), with the importer plug-in and parameters
/// it carries ([`IMPORTER_KEYS`]).
fn source(app: &VectorcraftApp, file: &Value) -> Option<Value> {
    if let Some(path) = file.get("path").and_then(Value::as_str) {
        return Some(with_importer(json!({ "path": path }), file));
    }
    let name = file.get("name").and_then(Value::as_str)?;
    // The selection token is UI bookkeeping; only the original name and bytes reach the engine.
    let source = file.get("__pickedSource").and_then(Value::as_str).unwrap_or(name);
    let bytes = app.place.picked.iter().find(|(n, _)| n == source).map(|(_, b)| b)?;
    Some(with_importer(json!({ "name": name, "dataBase64": vectorcraft_format::base64_encode(bytes) }), file))
}

/// The canvas limit and General unit used to read and format the Place dialog's dimensions.
fn line_key(app: &VectorcraftApp) -> (f64, vectorcraft_doc::Unit) {
    (app.session.active().map_or(vectorcraft_engine::MAX_COORD, |st| st.doc.coord_limit()), app.session.general_unit())
}

/// The Place dialog's line about each of `files`, read at once, or where the files the user places
/// are read off the UI thread ([`crate::placing::available`]) on a thread of its own: the lines are
/// then empty until [`fill_lines`] shows them.
fn lines(app: &mut VectorcraftApp, files: &[Value], (limit, units): (f64, vectorcraft_doc::Unit)) -> Vec<String> {
    app.place.line_key = Some((limit, units));
    app.place.reading_lines = None;
    if crate::placing::available(app) {
        let sources: Vec<Option<Value>> = files.iter().map(|f| source(app, f)).collect();
        let (tx, read) = std::sync::mpsc::channel();
        // The automation roots in force here are in force there.
        let scope = vectorcraft_engine::file_access::ScopeHandle::capture();
        // Room for files that hold others, each read inside the one around it.
        let spawned = std::thread::Builder::new().name("vectorcraft-place-info".into()).stack_size(8 << 20).spawn(move || {
            let lines: Vec<String> = scope.run(|| {
                sources
                    .iter()
                    .map(|p| match p {
                        None => "not found".to_string(),
                        Some(p) => line(
                            vectorcraft_engine::guard::catch_panic(|| {
                                vectorcraft_engine::cmd::place::read_info_with_limit(p, limit).map_err(|e| e.to_string())
                            })
                            .unwrap_or_else(|msg| Err(format!("internal error: {msg} (please report this bug)"))),
                            units,
                        ),
                    })
                    .collect()
            });
            // The app may have quit meanwhile: nothing to hand them to.
            let _ = tx.send(lines);
        });
        if spawned.is_ok() {
            app.place.reading_lines = Some((json!(files), read));
            return vec![String::new(); files.len()];
        }
    }
    files.iter().map(|f| summary(app, f, units)).collect()
}

/// The open Place dialog's lines `info` about its `files` once they have been read off the UI
/// thread ([`lines`]) → whether they are still being read.
pub(crate) fn fill_lines(app: &mut VectorcraftApp, files: &[Value], info: &mut Vec<String>) -> bool {
    let key = line_key(app);
    if app.place.line_key.is_some_and(|previous| previous != key) {
        *info = lines(app, files, key);
    }
    let Some((read_files, read)) = &app.place.reading_lines else { return false };
    if *read_files != json!(files) {
        return false;
    }
    match read.try_recv() {
        Ok(lines) => {
            *info = lines;
            app.place.reading_lines = None;
            false
        }
        Err(std::sync::mpsc::TryRecvError::Empty) => true,
        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
            app.place.reading_lines = None;
            false
        }
    }
}

/// Unit tests: waits until the open Place dialog's lines have been read, and leaves them for
/// [`fill_lines`].
#[cfg(test)]
pub(crate) fn wait_lines(app: &mut VectorcraftApp) {
    let Some((_, read)) = &mut app.place.reading_lines else { return };
    let (tx, rx) = std::sync::mpsc::channel();
    // A read that stopped without lines leaves the new channel closed too.
    if let Ok(lines) = read.recv() {
        let _ = tx.send(lines);
    }
    *read = rx;
}

/// One line about `file` for the Place dialog, read at once ([`line`]).
fn summary(app: &mut VectorcraftApp, file: &Value, units: vectorcraft_doc::Unit) -> String {
    let Some(p) = source(app, file) else { return "not found".into() };
    line(app.session.execute("file.place.info", &p).map_err(|e| e.to_string()), units)
}

/// One line for the Place dialog from `file.place.info`'s reply `i` ("300 × 150 px, 300 ppi, RGB
/// (1 in × 0.5 in)"), or why the file can't be placed.
fn line(i: Result<Value, String>, units: vectorcraft_doc::Unit) -> String {
    let i = match i {
        Ok(i) => i,
        Err(e) => return e,
    };
    let size = format!("{} × {}", units.format(i["width"].as_f64().unwrap_or(0.0)), units.format(i["height"].as_f64().unwrap_or(0.0)));
    match (i["pixelWidth"].as_u64(), i["pixelHeight"].as_u64()) {
        (Some(w), Some(h)) => {
            let ppi = i["ppi"][0].as_f64().unwrap_or(72.0);
            let ppi = crate::i18n::fmt(tl!("{n} ppi"), &[("n", &fmt_ppi(ppi))]);
            format!("{w} × {h} px, {ppi}, {} ({size})", i["colorMode"].as_str().unwrap_or("RGB"))
        }
        _ => format!("{} ({size})", i["format"].as_str().unwrap_or_default().to_uppercase()),
    }
}

/// A resolution as the Control bar and the Place dialog show it ("300", "299.5").
fn fmt_ppi(v: f64) -> String {
    let s = format!("{v:.1}");
    s.strip_suffix(".0").map(str::to_string).unwrap_or(s)
}

/// Place (the dialog's OK): one file is placed centred in the view (or replaces the selection);
/// several load the place cursor. With Show Import Options on, each file that has import options
/// asks for them before it is placed (the cursor's files when clicked or dragged); off, each is
/// placed with the options confirmed last for its format.
pub fn confirm(app: &mut VectorcraftApp, files: Vec<Value>, options: PlaceOptions) -> Result<Value, String> {
    let sources: Vec<Value> = files.iter().filter_map(|f| source(app, f)).collect();
    if sources.is_empty() {
        return Err("no files to place".into());
    }
    let PlaceOptions { link, template, replace, show_import_options: ask } = options;
    app.ui.place_link = link;
    app.ui.place_import_options = ask;
    app.place.reading_lines = None;
    app.place.line_key = None;
    let r = match &sources[..] {
        [one] => {
            let mut p = one.clone();
            p["link"] = json!(link);
            p["template"] = json!(template);
            p["showImportOptions"] = json!(ask);
            if replace {
                p["replace"] = json!(true);
            }
            run_for_user(app, &p)
        }
        many => {
            let paths: Vec<&Value> = many.iter().filter_map(|s| s.get("path")).collect();
            let files: Vec<&Value> = many.iter().filter(|s| s.get("path").is_none()).collect();
            // The files of one dialog come from one `file.place`, with one importer plug-in and its
            // parameters, if any.
            let mut q = with_importer(json!({ "paths": paths, "files": files, "link": link, "template": template }), &many[0]);
            if !ask {
                // Each text file, DXF drawing and embedded PSD file in the cursor takes the options
                // confirmed last.
                q["text"] = crate::dialogs::text_import::last_options(app);
                q["dxf"] = crate::dialogs::dxf_import::remembered(app);
                if !link || paths.is_empty() {
                    // Files from bytes have no file to link to; they may carry the dialog's Link.
                    q["link"] = json!(false);
                    crate::dialogs::psd_import::queue_options(app, &mut q);
                }
            }
            queue_files(app, &q, Read::ForUser { dropped: false }, ask)
        }
    };
    app.place.picked.clear();
    r
}

// ---------- the place cursor ----------

/// `file.place.queue` with thumbnails for the cursor (unless `thumbnail` is given), the files read
/// at once (MCP, scripts).
pub fn queue(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    queue_files(app, p, Read::AtOnce, false)
}

/// `file.place.queue` with `p`; `asks`: the cursor's files ask for their import options when placed.
fn queue_files(app: &mut VectorcraftApp, p: &Value, read: Read, asks: bool) -> Result<Value, String> {
    let mut p = p.clone();
    if p.get("thumbnail").is_none() {
        p["thumbnail"] = json!(THUMB);
    }
    if matches!(read, Read::ForUser { .. }) && crate::placing::available(app) {
        let r = crate::placing::start_queue(app, &p, asks);
        if let Err(e) = &r {
            app.status(e.clone());
        }
        return r;
    }
    let r = engine(app, "file.place.queue", &p)?;
    show_thumbnails(app, &r, asks);
    if matches!(read, Read::ForUser { .. }) {
        report_thumbnails(app, &r);
    }
    Ok(r)
}

/// Say in the status bar what the thumbnails of `file.place.queue`'s reply `r` lack: the first
/// file's warning with its name and how many there are, and all of them in the status bar's hover.
/// Without warnings the status bar stays as it is.
pub(crate) fn report_thumbnails(app: &mut VectorcraftApp, r: &Value) {
    let files = r["files"].as_array().into_iter().flatten();
    let notes: Vec<String> = files
        .flat_map(|f| {
            let name = f["name"].as_str().unwrap_or_default();
            crate::placing::warnings(f).into_iter().map(move |w| format!("{name}: {w}"))
        })
        .collect();
    let Some(first) = notes.first() else { return };
    let status = crate::i18n::msg_n(
        notes.len() as u64,
        "Loaded the place cursor with {n} note on its thumbnails: {first}",
        "Loaded the place cursor with {n} notes on its thumbnails: {first}",
        &[("first", first)],
    );
    crate::io::show_with_notes(app, status, notes);
}

/// The file a click or drag of the place cursor places (`file.place` with `p`, its `rect` set):
/// read off the UI thread where the files the user places are ([`crate::placing::start`]), else at
/// once. When the Place dialog loaded the cursor with Show Import Options on, a file that has
/// import options asks for them first (Cancel leaves it unplaced); otherwise only an encrypted PDF
/// asks, for its password. A Shift-click (`showImportOptions: true`) asks for them however the
/// cursor was loaded. An error shows in the status bar.
pub(crate) fn place_from_cursor(app: &mut VectorcraftApp, p: &Value) {
    // Read within the automation roots of whoever loaded the cursor, even on a click of the person
    // at the keyboard: an agent's queue reaches no file it wasn't given.
    let roots = app.session.place_queue_roots();
    forget_older_queue(app);
    let locked = is_locked(app, p);
    // A Shift-click asks for the file's import options whatever the cursor was loaded with.
    let shift_click = p.get("showImportOptions") == Some(&Value::Bool(true));
    let ask = app.place.queue_asks || locked || shift_click;
    let mut p = if ask { clicked_at_full_size(app, p) } else { p.clone() };
    vectorcraft_engine::cmd::place::drop_undeclared_cursor_params(&mut p);
    vectorcraft_engine::cmd::place::hpgl_cursor_click_at_full_size(&mut p);
    if let Some(params) = p.as_object_mut() {
        for key in [vectorcraft_tools::place::SOURCE_INDEX, vectorcraft_tools::place::CLICK, vectorcraft_tools::place::FORMAT] {
            params.remove(key);
        }
    }
    vectorcraft_engine::file_access::confine(roots.as_ref(), || {
        if ask {
            if shift_click {
                set_aside_import_options(&mut p);
            } else if !app.place.queue_asks {
                // Only its password is asked for, as File › Place with Show Import Options off.
                p["showImportOptions"] = json!(false);
            }
            // The import options it may ask for keep the token, and their OK places within the
            // same roots ([`place_file`]).
            app.place.asked = roots.clone().map(|r| {
                static TOKEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
                let token = TOKEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                p[ASKED] = json!(token);
                (token, r)
            });
            // Placing shows its own errors in the status bar.
            let _ = place_file(app, &p, Read::ForUser { dropped: false });
        } else {
            // An embedded PDF takes the `pdfTextAs` preference, as one placed from the Place dialog.
            crate::dialogs::import_pdf::place_with_preferred_text_as(app, &mut p);
            if crate::placing::available(app) {
                if let Err(e) = crate::placing::start(app, &p, false) {
                    app.status(e);
                }
            } else if let Ok(r) = engine(app, "file.place", &p) {
                crate::placing::Placed::of(app, &r).report(app);
            }
        }
    });
}

/// Move the import options the place cursor's file `p` was loaded with for its format (`text`,
/// `dxf`, a PDF's `page` and `crop`, a PSD file's `layers`, `hiddenLayers` and `importSlices`) to
/// [`SET_ASIDE`], so that a Shift-click opens its import options dialog; a file whose dialog does
/// not open is placed with them.
fn set_aside_import_options(p: &mut Value) {
    let ext = p.get("path").or_else(|| p.get("name")).and_then(Value::as_str).map(fileio::extension).unwrap_or_default();
    let keys: &[&str] = match ext.as_str() {
        "pdf" | "ai" | "ait" => &["page", "crop"],
        e if crate::dialogs::dxf_import::is_drawing_ext(e) => &["dxf"],
        "psd" | "pdd" | "psb" => &["layers", "hiddenLayers", "importSlices"],
        _ if crate::dialogs::text_import::is_text(p) => &["text"],
        _ => &[],
    };
    let Some(o) = p.as_object_mut() else { return };
    let kept: serde_json::Map<String, Value> = keys.iter().filter_map(|k| Some((k.to_string(), o.remove(*k)?))).collect();
    if !kept.is_empty() {
        o.insert(SET_ASIDE.into(), Value::Object(kept));
    }
}

/// The cursor was loaded again since [`show_thumbnails`] (`tool.setOption` with a `queue`, a
/// script): its files no longer ask for their import options, and their queued sizes are unknown.
fn forget_older_queue(app: &mut VectorcraftApp) {
    if app.place.queue_load != app.session.place_queue_loads() {
        app.place.queue_asks = false;
        app.place.queue_sizes.clear();
        app.place.queue_locked.clear();
        app.place.asked = None;
    }
}

/// Does `p` (a cursor click's `file.place` params) name a file the cursor holds as an encrypted PDF?
fn is_locked(app: &VectorcraftApp, p: &Value) -> bool {
    source_index(p).and_then(|index| app.place.queue_locked.get(index)).copied().unwrap_or(false)
}

fn source_index(p: &Value) -> Option<usize> {
    usize::try_from(p.get(vectorcraft_tools::place::SOURCE_INDEX)?.as_u64()?).ok()
}

/// The params of a cursor click (`rect` at the file's queued size) on a PDF, DXF or DWG file, whose
/// import options may change its size (another page, another scale): placed as its options place
/// it at the click (`at`, the center of the box the click gave), as File › Place of that one file
/// places it, instead of fitted into the box of the first page or the default scale. The cursor
/// marks clicks explicitly: a deliberate drag keeps its `rect`, even at exactly the queued size.
fn clicked_at_full_size(app: &VectorcraftApp, p: &Value) -> Value {
    let mut p = p.clone();
    if p.get(vectorcraft_tools::place::CLICK) != Some(&Value::Bool(true)) {
        return p;
    }
    let Some(name) = p.get("path").or_else(|| p.get("name")).and_then(Value::as_str).map(fileio::file_name) else { return p };
    let ext = fileio::extension(&name);
    if !matches!(ext.as_str(), "pdf" | "ai" | "ait") && !crate::dialogs::dxf_import::is_drawing_ext(&ext) {
        return p;
    }
    let r: Vec<f64> = p.get("rect").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_f64).collect()).unwrap_or_default();
    let [x, y, w, h] = r[..] else { return p };
    let queued = source_index(&p)
        .and_then(|index| app.place.queue_sizes.get(index))
        .copied()
        .flatten()
        .is_some_and(|(qw, qh)| (qw - w).abs() < 1e-6 && (qh - h).abs() < 1e-6);
    if queued && let Some(o) = p.as_object_mut() {
        o.remove("rect");
        o.insert("at".into(), json!([x + w / 2.0, y + h / 2.0]));
    }
    p
}

/// The cursor's thumbnails and its files' sizes from `file.place.queue`'s reply `r` once the cursor
/// is loaded; `asks`: its files ask for their import options when placed. The cursor places into the active document,
/// so a Home screen that covers it closes.
pub(crate) fn show_thumbnails(app: &mut VectorcraftApp, r: &Value, asks: bool) {
    app.ui.home = None;
    app.place.queue_load = app.session.place_queue_loads();
    app.place.queue_asks = asks;
    app.place.asked = None;
    app.place.queue_sizes = r["files"].as_array().into_iter().flatten().map(|f| Some((f["width"].as_f64()?, f["height"].as_f64()?))).collect();
    app.place.queue_locked = r["files"].as_array().into_iter().flatten().map(|f| f["needsPassword"] == true).collect();
    app.place.thumbs = r["files"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .filter_map(|(source_index, f)| {
            let png = vectorcraft_format::base64_decode(f["thumbnailBase64"].as_str()?)?;
            let img = craft_image_codecs::decode_as(craft_image_codecs::Format::Png, &png).ok()?;
            let color = egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], &img.to_rgba8());
            Some((f["name"].as_str()?.to_string(), Thumb { source_index, image: std::sync::Arc::new(color) }))
        })
        .collect();
}

/// The loaded place cursor beside the pointer at `pointer`, `offset` from it, over `ui` (the canvas
/// `canvas`): the current file's thumbnail and, for a load of more than one file, the files left of
/// the load (`remaining/total`, `1/3` for the last of three). An empty cursor shows nothing. A
/// thumbnail is named by its place in the cursor's list, which [`show_thumbnails`] replaces only
/// together with a new load number.
pub(crate) fn cursor_overlay(app: &mut VectorcraftApp, ui: &mut egui::Ui, pointer: egui::Pos2, canvas: egui::Rect, offset: Vec2) {
    let size = app.place.cursor_size;
    let shown = show_cursor(app, ui, beside(pointer, offset, size, canvas)).unwrap_or(Vec2::ZERO);
    // The first frame of a new size placed it by the old one.
    if shown != size {
        app.place.cursor_size = shown;
        ui.ctx().request_repaint();
    }
}

/// Where a box of `size` goes beside the pointer at `pointer` in `canvas`: `offset` below and to its
/// right, on an axis where that passes the canvas's edge `offset` above or to its left instead, and
/// inside the canvas where it fits on neither side.
fn beside(pointer: egui::Pos2, offset: Vec2, size: Vec2, canvas: egui::Rect) -> egui::Pos2 {
    let axis = |at: f32, offset: f32, len: f32, min: f32, max: f32| {
        let after = at + offset;
        let start = if after + len > max { at - offset - len } else { after };
        start.min(max - len).max(min)
    };
    egui::pos2(axis(pointer.x, offset.x, size.x, canvas.min.x, canvas.max.x), axis(pointer.y, offset.y, size.y, canvas.min.y, canvas.max.y))
}

/// [`cursor_overlay`]'s thumbnail and count with their top-left corner at `at`, and the size they
/// took; `None` for an empty cursor.
fn show_cursor(app: &VectorcraftApp, ui: &mut egui::Ui, at: egui::Pos2) -> Option<Vec2> {
    let opts = app.session.tool_options();
    let count = opts["count"].as_u64().unwrap_or(0);
    if count == 0 {
        return None;
    }
    let total = opts["total"].as_u64().unwrap_or(count).max(count);
    let name = opts["name"].as_str().unwrap_or_default();
    let found = (app.place.queue_load == app.session.place_queue_loads()).then(|| app.place.cursor_thumbnail(&opts)).flatten();
    let revision = Revision::new(app.place.queue_load);
    let room = egui::Rect::from_min_max(at, ui.clip_rect().max.max(at));
    // A child `Ui`: the overlay takes no room in the canvas's layout.
    let ui = &mut ui.new_child(egui::UiBuilder::new().id_salt("place-cursor").max_rect(room));
    match found {
        Some((key, image)) => {
            let side = |n: usize| u16::try_from(n.max(1)).unwrap_or(u16::MAX);
            let [w, h] = image.size;
            Picture::new(name.to_string(), key as u64, || image.clone())
                .revision(revision)
                .aspect(ThumbAspect::new(side(w), side(h)))
                .extent(PictureSize::Thumb(ThumbSize::Medium))
                .show(ui);
        }
        None => {
            Text::new(name.to_string()).shade(Shade::Muted).show(ui);
        }
    }
    if total > 1 {
        Badge::new(format!("{count}/{total}")).show(ui);
    }
    Some(ui.min_rect().size())
}

// ---------- drops ----------

impl VectorcraftApp {
    /// Where file `name` dropped at `spot` goes: onto the canvas of the open document (Shift
    /// embeds it), else opened. Where the platform doesn't say ([`DropSpot::Unknown`]), a document
    /// opens as a tab of its own and a picture or text is placed in the middle of the view. A
    /// library, a presets file, a plug-in, a shortcut set, a script or a file only an importer
    /// plug-in reads opens wherever it is dropped, as File → Open opens it ([`io::opens_as`],
    /// [`fileio::opens_with_importer`]). A font opens too while Create Font shows, which adds it to
    /// its import.
    pub fn drop_target(&self, name: &str, spot: DropSpot, shift: bool) -> DropTarget {
        if io::opens_as(name).is_some() || fileio::opens_with_importer(name) || import_fonts::takes(self, name) {
            return DropTarget::Open;
        }
        let (st, at) = match spot {
            DropSpot::Canvas(at) => (self.view().and(self.session.active()), at),
            DropSpot::TiledCanvas { doc, at } => (self.session.documents().iter().find(|st| st.uid == doc), at),
            DropSpot::Unknown if !is_document(name) => {
                let Some(view) = self.view() else { return DropTarget::Open };
                (self.session.active(), view.center)
            }
            _ => return DropTarget::Open,
        };
        st.map_or(DropTarget::Open, |st| DropTarget::Place(DropAt { doc: st.uid, reverts: st.reverts, at, embed: shift }))
    }

    /// Where a drop at `pos` on the window lands, for a host that follows its file drags itself (the
    /// web's): on the canvas shown under the pointer, else elsewhere; without a position, unknown.
    pub fn drop_spot(&self, pos: Option<egui::Pos2>) -> DropSpot {
        let Some(pos) = pos else { return DropSpot::Unknown };
        if let Some(view) = self.canvas_view().filter(|view| view.rect.contains(pos)) {
            return DropSpot::Canvas(view.to_doc(pos));
        }
        crate::canvas::panes::file_drop_at(self, pos).map_or(DropSpot::Elsewhere, |(doc, at)| DropSpot::TiledCanvas { doc, at })
    }
}

/// A file drop that includes artwork for this canvas.
pub struct CanvasDrop {
    files: Vec<OsFile>,
    at: Point,
    doc: Option<u64>,
}

/// The canvas accepts a file drop when [`VectorcraftApp::drop_target`] would place any member and
/// outlines the canvas while it hovers. The drop router places or opens each member of the batch.
/// A file hovering without a name is also eligible until its name arrives.
pub struct CanvasFiles<'a> {
    app: &'a VectorcraftApp,
    rect: egui::Rect,
    view: &'a CanvasView,
    doc: Option<u64>,
}

impl<'a> CanvasFiles<'a> {
    /// The target over `rect`, showing the document through `view` (`doc` names a non-active pane
    /// or floating document window's document; `None` targets the active canvas).
    pub fn new(app: &'a VectorcraftApp, rect: egui::Rect, view: &'a CanvasView, doc: Option<u64>) -> Self {
        CanvasFiles { app, rect, view, doc }
    }
}

impl FilesTarget<OsFiles> for CanvasFiles<'_> {
    type Drop = CanvasDrop;

    fn accept(&self, payload: &OsFiles, at: egui::Pos2, _op: DropOperation) -> Option<CanvasDrop> {
        let doc = self.view.to_doc(at);
        let at = Point::new(doc.x, doc.y);
        let spot = match self.doc {
            Some(uid) => DropSpot::TiledCanvas { doc: uid, at },
            None => DropSpot::Canvas(at),
        };
        let accepts =
            payload.files.iter().any(|file| file.name.is_empty() || matches!(self.app.drop_target(&file.name, spot, false), DropTarget::Place(_)));
        accepts.then(|| CanvasDrop { files: payload.files.clone(), at, doc: self.doc })
    }

    fn mark(&self, _: &CanvasDrop) -> DropMark {
        DropMark::region(self.rect)
    }

    // Files dropped under an alert are placed too, as production placed them.
    fn under_modal(&self) -> bool {
        true
    }
}

/// Route the whole canvas drop. Shift embeds its placed artwork.
// PLAN: `DropOperation` has no Shift, so the held modifiers of the drop's frame are read here.
pub fn canvas_drop(app: &mut VectorcraftApp, ctx: &egui::Context, dropped: CanvasDrop) {
    let shift = ctx.input(|i| i.modifiers.shift);
    let spot = match dropped.doc {
        Some(doc) => DropSpot::TiledCanvas { doc, at: dropped.at },
        None => DropSpot::Canvas(dropped.at),
    };
    os_drop(app, dropped.files, spot, shift);
}

/// Files the OS dropped at `spot`, each placed or opened as [`VectorcraftApp::drop_target`] says for it, Shift held
/// when `shift`.
pub(crate) fn os_drop(app: &mut VectorcraftApp, files: Vec<OsFile>, spot: DropSpot, shift: bool) {
    let files = files
        .into_iter()
        .filter_map(|f| {
            let path = f.path.map(|p| p.to_string_lossy().into_owned());
            // A file the platform gave neither a path nor bytes for (the web reads them after the drop) has nothing to
            // open or place.
            let bytes = match (&path, f.bytes) {
                (None, Some(bytes)) => bytes.to_vec(),
                (None, None) => return None,
                (Some(_), _) => vec![],
            };
            // Bytes with no name, as a backend may give them: their format decides, so an SVG opens as a document and
            // a raster image is placed.
            if f.name.is_empty() {
                let name = "dropped".to_owned();
                let target = if fileio::detect(&name, &bytes).is_none_or(|format| !format.raster) {
                    DropTarget::Open
                } else {
                    app.drop_target(&name, spot, shift)
                };
                return Some((target, (name, path, bytes)));
            }
            Some((app.drop_target(&f.name, spot, shift), (f.name, path, bytes)))
        })
        .collect();
    drop_files(app, files);
}

/// The style of the window's file catcher: it paints nothing of its own.
#[derive(Clone, Debug, PartialEq, ComponentStyle)]
#[non_exhaustive]
pub struct WindowFilesStyle {
    #[style(metrics)]
    metrics: Metrics,
}

/// The catcher of the files the OS drops on the app's window where no canvas takes them.
#[derive(Component, Props)]
pub(crate) struct WindowFiles<'a> {
    #[common]
    common: Common,
    out: &'a RefCell<Option<OsFiles>>,
}

impl Component for WindowFiles<'_> {
    const ROLE: Role = Role::None;
    const PARTS: bool = false;
    const STOPS: bool = false;
    const INPUT: Input = Input::Display;
    const SHOWS_LABEL: bool = false;
    const OVERLAYS: bool = false;
    type Style = WindowFilesStyle;
    type Output = Response;

    fn style(_: &StyleCx<'_>, _: WindowFilesStyleKey) -> WindowFilesStyle {
        WindowFilesStyle { metrics: Metrics::new() }
    }

    fn measure(&mut self, _: &MeasureCx<'_, Self>) -> Vec2 {
        Vec2::ZERO
    }

    fn sense(&self) -> Sense {
        Sense::empty()
    }

    fn update(&mut self, cx: &mut Cx<'_, Self>) {
        *self.out.borrow_mut() = cx.window_drop_target::<OsFiles, _>(&UnderAlerts(WholeWindow::new(cx.rect)));
    }

    fn finish(self, cx: Cx<'_, Self>) -> Response {
        cx.response.clone()
    }
}

/// The whole window as the target of files dropped off every canvas, under an alert too, as production opened them.
struct UnderAlerts(WholeWindow);

impl WindowDropTarget<OsFiles> for UnderAlerts {
    type Drop = OsFiles;

    fn accept(&self, payload: &OsFiles, op: DropOperation) -> Option<OsFiles> {
        self.0.accept(payload, op)
    }

    fn mark(&self, drop: &OsFiles) -> DropMark {
        self.0.mark(drop)
    }

    fn under_modal(&self) -> bool {
        true
    }
}

/// Records which viewport last saw OS hovered or dropped files and reports whether the running
/// viewport should register its `OsFiles` target this pass. A viewport with raw OS files always
/// claims ownership immediately (so real drops on `ROOT` are never skipped), while a viewport
/// without raw OS files yields when another viewport owns the active OS drop.
pub(crate) fn os_drop_for_viewport(app: &mut VectorcraftApp, ctx: &egui::Context) -> bool {
    let vp = ctx.viewport_id();
    let has_raw = ctx.input(|i| !i.raw.hovered_files.is_empty() || !i.raw.dropped_files.is_empty());
    if has_raw {
        app.canvas.windows.os_drop_viewport = Some(vp);
        return true;
    }
    app.canvas.windows.os_drop_viewport.is_none_or(|owner| owner == vp)
}

/// Opens the files dropped on the window off every canvas, as a drop on a panel or the tab bar does
/// ([`DropSpot::Elsewhere`]); a canvas's own target takes the files it places.
pub(crate) fn window_files(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    if !os_drop_for_viewport(app, ui.ctx()) {
        return;
    }
    let out = RefCell::new(None);
    WindowFiles { common: Common::new(), out: &out }.id_salt("window-files").show_at(ui, ui.max_rect());
    if let Some(dropped) = out.take() {
        app.canvas.windows.os_drop_viewport = None;
        let shift = ui.ctx().input(|i| i.modifiers.shift);
        os_drop(app, dropped.files, DropSpot::Elsewhere, shift);
    }
}

/// A file dropped on the window: its name, path (when it has one) and bytes.
pub type DropFile = (String, Option<String>, Vec<u8>);

/// Files dropped on the window, each placed on a canvas or opened (and added to Open Recent
/// Files) as its target says: the placed ones first, so the last document opened is the one
/// shown. A file for a canvas goes to the document it was dropped on, which becomes active again;
/// it isn't placed when that document has closed or been reverted since, and neither is it by the
/// OK of an import options dialog the drop opened ([`DROPPED`]).
pub fn drop_files(app: &mut VectorcraftApp, mut files: Vec<(DropTarget, DropFile)>) {
    files.sort_by_key(|(target, _)| *target == DropTarget::Open);
    for (target, (name, path, bytes)) in files {
        if target == DropTarget::Open && import_fonts::takes(app, &name) {
            import_fonts::add_file(app, name, path, bytes);
            continue;
        }
        let r = match target {
            DropTarget::Place(DropAt { doc, reverts, at, embed }) => {
                let mut p = match &path {
                    Some(path) => json!({ "path": path }),
                    None => json!({ "name": name, "dataBase64": vectorcraft_format::base64_encode(&bytes) }),
                };
                p["at"] = json!([at.x, at.y]);
                p["link"] = json!(!embed);
                p[DROPPED] = json!({ "doc": doc, "reverts": reverts });
                place_file(app, &p, Read::ForUser { dropped: true }).map(|_| ())
            }
            DropTarget::Open => match path.as_deref() {
                Some(path) if app.services.read.is_some() => io::open_path(app, path).map(|_| ()),
                _ => io::open_bytes(app, &name, &fileio::share_file(bytes), path.clone()).map(|_| {
                    if let Some(path) = path.as_ref().filter(|_| io::caller_notes_recent(&name)) {
                        io::note_recent(app, path);
                    }
                }),
            },
        };
        match r {
            Err(e) if target == DropTarget::Open => io::report_open_error(app, &name, &e),
            Err(e) => app.status(format!("Couldn't place {name}: {e}")),
            Ok(()) => {}
        }
    }
}

/// Files that arrived to be placed on a canvas (web, where the bytes are read after the drop).
pub fn drain(app: &mut VectorcraftApp) {
    let arrived: Vec<PlaceArrival> =
        app.services.place_inbox.as_ref().map(|q| std::mem::take(&mut *q.lock().unwrap_or_else(|e| e.into_inner()))).unwrap_or_default();
    for a in arrived {
        drop_files(app, vec![(DropTarget::Place(a.drop), (a.name, None, a.bytes))]);
    }
}

// ---------- the Control bar ----------

/// `image.info` of the one selected image, fetched again only when it changes (the Control bar's
/// and the Properties panel's image details).
pub fn selected_image_info(app: &mut VectorcraftApp) -> Option<&Value> {
    selected_info(app, |k| matches!(k, NodeKind::Image(_)), "image.info", false)
}

/// This function caches the `links.info {metadataOnly: true}` reply for the one selected placed document.
/// Placed documents include PDF and `.ai` pages, EPS files and linked VectorCraft documents.
/// The Control bar and Properties reuse the reply until the document, its revision or the selected
/// object changes.
pub fn selected_placed_info(app: &mut VectorcraftApp) -> Option<&Value> {
    selected_info(app, |k| matches!(k, NodeKind::PlacedDocument(_)), "links.info", true)
}

/// The reply of `command` for the one selected object when its kind is `wanted`, kept until the
/// document, its revision or the selected object changes.
fn selected_info<'a>(app: &'a mut VectorcraftApp, wanted: fn(&NodeKind) -> bool, command: &str, metadata_only: bool) -> Option<&'a Value> {
    let st = app.session.active()?;
    let key = match &st.selection.objects[..] {
        [id] if st.doc.node(*id).is_some_and(|n| wanted(&n.kind)) => (st.uid, st.revision, id.0),
        _ => return None,
    };
    if app.place.info.as_ref().is_none_or(|(k, _)| *k != key) {
        let mut params = json!({ "id": key.2 });
        if metadata_only {
            params["metadataOnly"] = json!(true);
        }
        let info = app.session.execute(command, &params).unwrap_or_default();
        app.place.info = Some((key, info));
    }
    app.place.info.as_ref().map(|(_, i)| i)
}

/// A placed document's file name, and its format and page (`links.info` `i`).
pub fn placed_summary(i: &Value) -> (String, String) {
    let name = i["fileName"].as_str().or_else(|| i["name"].as_str()).unwrap_or_default().to_string();
    let format = i["format"].as_str().unwrap_or_default();
    let details = match i["page"].as_u64() {
        Some(page) => format!("{format}   {}: {page}", tl!("Page")),
        None => format.to_string(),
    };
    (name, details)
}

/// The one selected image or placed document, as the Control bar and the Properties panel show it.
pub(crate) struct SelectedFile {
    /// Its object id.
    pub(crate) id: u64,
    /// Its file name ([`image_summary`], [`placed_summary`]).
    pub(crate) name: String,
    /// Its color mode and resolution, or its format and page.
    pub(crate) details: String,
    /// Whether it is linked to its file (a placed document always is).
    pub(crate) linked: bool,
    /// Whether it is a placed document.
    pub(crate) document: bool,
}

impl SelectedFile {
    /// The link actions that apply to it ([`LinkAction::shown`]).
    pub(crate) fn actions(&self, app: &VectorcraftApp) -> &'static [LinkAction] {
        LinkAction::shown(self.linked, !self.document && is_dcs_image(app, self.id))
    }

    pub(crate) fn can_replace(&self, app: &VectorcraftApp) -> bool {
        crate::file_asks::can(app, craft::host::PickKind::Open) && (!self.document || app.files_host().files().can_pick())
    }
}

pub(crate) fn object_link(node: &vectorcraft_doc::Node) -> Option<&vectorcraft_doc::LinkInfo> {
    match &node.kind {
        NodeKind::Image(im) => im.link.as_ref(),
        NodeKind::PlacedDocument(doc) => Some(&doc.link),
        _ => None,
    }
}

pub(crate) fn can_edit_original(app: &VectorcraftApp, id: u64) -> bool {
    app.session
        .active()
        .and_then(|st| st.doc.node(vectorcraft_doc::NodeId(id)))
        .and_then(object_link)
        .is_some_and(|link| crate::addons::select::link_status::available(app, link))
}

pub(crate) fn selection_can_edit_original(app: &VectorcraftApp) -> bool {
    crate::addons::select::link_status::selection_original_available(app)
}

pub(crate) fn selected_original_link(st: &vectorcraft_engine::DocState) -> Option<&vectorcraft_doc::LinkInfo> {
    let mut links = st.selection.objects.iter().copied().filter_map(|id| Some((id, object_link(st.doc.node(id)?)?)));
    let first = links.next()?;
    let Some(second) = links.next() else { return Some(first.1) };
    [first, second].into_iter().chain(links).max_by_key(|(id, _)| st.doc.index_path(*id)).map(|(_, link)| link)
}

/// The one selected image or placed document ([`selected_image_info`], [`selected_placed_info`]).
pub(crate) fn selected_file(app: &mut VectorcraftApp) -> Option<SelectedFile> {
    if let Some(i) = selected_image_info(app) {
        let (name, details) = image_summary(i);
        return Some(SelectedFile { id: i["id"].as_u64()?, name, details, linked: i["linked"] == true, document: false });
    }
    let i = selected_placed_info(app)?;
    let (name, details) = placed_summary(i);
    Some(SelectedFile { id: i["id"].as_u64()?, name, details, linked: true, document: true })
}

/// An image's file name, and its colour mode and effective resolution (`image.info` `i`).
pub fn image_summary(i: &Value) -> (String, String) {
    let name = i["link"].as_str().map(fileio::file_name).or_else(|| i["name"].as_str().map(str::to_string)).unwrap_or_default();
    let ppi = i["ppi"].as_array().and_then(|a| a.first()).and_then(Value::as_f64).unwrap_or(0.0);
    (name, format!("{}   PPI: {}", i["colorMode"].as_str().unwrap_or("RGB"), fmt_ppi(ppi)))
}

/// The link actions of an image: what each surface that shows them (the Control bar, Properties)
/// lists, so the labels and effects are in one place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LinkAction {
    /// Embed a linked image or placed document.
    Embed,
    /// Open a linked image's or placed document's file in its editor.
    EditOriginal,
    /// Unembed an embedded image into a file.
    Unembed,
}

impl LinkAction {
    pub(crate) fn enabled(self, app: &VectorcraftApp, id: u64) -> bool {
        self != Self::EditOriginal || can_edit_original(app, id)
    }

    /// The actions that apply to an image or a placed document, `linked` or embedded. An image
    /// placed from a DCS file (`dcs`) stays linked, as `links.embed` refuses it, so it has no Embed.
    pub(crate) fn shown(linked: bool, dcs: bool) -> &'static [LinkAction] {
        match (linked, dcs) {
            (true, false) => &[LinkAction::Embed, LinkAction::EditOriginal],
            (true, true) => &[LinkAction::EditOriginal],
            (false, _) => &[LinkAction::Unembed],
        }
    }

    /// The action's label in the interface language.
    pub(crate) fn label(self) -> &'static str {
        match self {
            LinkAction::Embed => tl!("Embed"),
            LinkAction::EditOriginal => tl!("Edit Original"),
            LinkAction::Unembed => tl!("Unembed…"),
        }
    }

    /// Runs the action for image or placed document `id`, named `name`.
    pub(crate) fn run(self, app: &mut VectorcraftApp, id: u64, name: &str) {
        match self {
            LinkAction::Embed => crate::panels::links::embed_images(app, vec![id]),
            LinkAction::EditOriginal => crate::menus::invoke(app, "links.editOriginal", json!({ "id": id })),
            LinkAction::Unembed => {
                let done = crate::panels::links::unembed(app, id, name);
                crate::panels::links::say_failure(app, done);
            }
        }
    }
}

/// Is image `id` of the active document placed from a DCS file (its pixels hold plates), which
/// `links.embed` refuses?
pub(crate) fn is_dcs_image(app: &VectorcraftApp, id: u64) -> bool {
    let Some(st) = app.session.active() else { return false };
    let Some(NodeKind::Image(im)) = st.doc.node(vectorcraft_doc::NodeId(id)).map(|n| &n.kind) else { return false };
    im.link.is_some() && st.doc.images.get(&im.key).is_some_and(|b| b.is_separated() && !b.is_psd_separated())
}

/// Several selected objects that are all images or placed documents: the ids of the linked ones
/// that can be embedded and of the embedded images, in selection order. Images placed from DCS
/// files are in neither.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SeveralImages {
    /// The linked images, except those placed from DCS files, and the placed documents.
    pub(crate) linked: Vec<u64>,
    /// The embedded images.
    pub(crate) embedded: Vec<u64>,
}

impl SeveralImages {
    /// The selection as [`SeveralImages`], when two or more objects are selected and each is an
    /// image or a placed document.
    pub(crate) fn selected(app: &VectorcraftApp) -> Option<SeveralImages> {
        let st = app.session.active()?;
        if st.selection.objects.len() < 2 {
            return None;
        }
        let mut out = SeveralImages::default();
        for id in &st.selection.objects {
            let im = match &st.doc.node(*id)?.kind {
                NodeKind::Image(im) => im,
                NodeKind::PlacedDocument(_) => {
                    out.linked.push(id.0);
                    continue;
                }
                _ => return None,
            };
            match &im.link {
                None => out.embedded.push(id.0),
                Some(_) if st.doc.images.get(&im.key).is_some_and(|b| b.is_separated() && !b.is_psd_separated()) => {}
                Some(_) => out.linked.push(id.0),
            }
        }
        Some(out)
    }

    /// The actions that apply to these objects: Embed while one of them is a linked image not
    /// placed from a DCS file or a placed document, and Unembed… while one is an embedded image
    /// and they can be written out. Edit Original opens one file, so the surfaces offer it for one
    /// object only.
    pub(crate) fn shown(&self, app: &VectorcraftApp) -> Vec<LinkAction> {
        let mut shown = vec![];
        if !self.linked.is_empty() {
            shown.push(LinkAction::Embed);
        }
        if crate::panels::links::can_unembed(app, self.embedded.len()) {
            shown.push(LinkAction::Unembed);
        }
        shown
    }

    /// Runs `action` on these images: Embed embeds every linked one, and Unembed… writes every
    /// embedded one out, each in one undo step.
    pub(crate) fn run(&self, app: &mut VectorcraftApp, action: LinkAction) {
        match (action, &self.embedded[..]) {
            (LinkAction::Embed, _) => crate::panels::links::embed_images(app, self.linked.clone()),
            (LinkAction::EditOriginal, _) | (LinkAction::Unembed, []) => {}
            (LinkAction::Unembed, [one]) => {
                let info = app.session.execute("image.info", &json!({ "id": one })).unwrap_or_default();
                let (name, _) = image_summary(&info);
                let done = crate::panels::links::unembed(app, *one, &name);
                crate::panels::links::say_failure(app, done);
            }
            (LinkAction::Unembed, ids) => {
                let done = crate::panels::links::unembed_several(app, ids.to_vec());
                crate::panels::links::say_failure(app, done);
            }
        }
    }
}

/// The Control bar for several selected images or placed documents and nothing else: Embed and
/// Unembed… for them ([`SeveralImages::shown`]), each a ranked row.
fn control_bar_several(app: &mut VectorcraftApp, ui: &mut egui::Ui, images: &SeveralImages) {
    for action in images.shown(app) {
        Row::new().fit_rank(crate::chrome::rank::GROUP).show(ui, |ui, _| {
            if clicked(&Button::new(action.label().to_string()).show(ui)) {
                images.run(app, action);
            }
        });
    }
}

/// The Control bar for the one selected image: its file name, colour mode and effective
/// resolution, Embed or Unembed, Edit Original (a linked file), Image Trace, Mask, Crop Image and
/// Remove Background, each a ranked row that leaves a shrinking bar whole. While the Crop Image
/// tool is in use, the bar shows the file name, colour mode and resolution only, and the tool's
/// cropping options follow them. For the one selected placed document, the bar shows its file
/// name with the same menu, its format and page, Embed and Edit Original. For several selected
/// images or placed documents and nothing else, the bar shows their Embed and Unembed…
/// ([`SeveralImages`]). Whether one image or placed document is selected.
pub fn control_bar_details(app: &mut VectorcraftApp, ui: &mut egui::Ui) -> bool {
    use crate::chrome::rank;
    if let Some(images) = SeveralImages::selected(app) {
        control_bar_several(app, ui, &images);
        return false;
    }
    let Some(file) = selected_file(app) else { return false };
    let actions = file.actions(app);
    let can_replace = file.can_replace(app);
    let SelectedFile { id, name, details, linked, document } = file;
    // The file name is a link: its menu relinks (replaces) the image and reaches the Links
    // panel's other actions for it.
    Row::new().fit_rank(rank::GROUP).show(ui, |ui, _| {
        let link = Link::new(name.clone()).show(ui);
        Menu::new(name.clone()).opened_by(&link, Trigger::Press).show(ui, |ui, _| {
            if (!document || can_replace) && MenuItem::new(tl!("Replace…").to_string()).enabled(can_replace).show(ui).ran {
                crate::panels::links::replace(app, vec![id]);
            }
            // While the Home screen covers the document, its selection and view are not shown.
            let shown = !crate::menus::home_covers_document(app);
            if MenuItem::new(tl!("Go To Link").to_string()).enabled(shown).show(ui).ran {
                crate::panels::links::go_to(app, id);
            }
            if MenuItem::new(LinkAction::EditOriginal.label().to_string()).enabled(shown && can_edit_original(app, id)).show(ui).ran {
                LinkAction::EditOriginal.run(app, id, &name);
            }
            if MenuItem::new(tl!("Update Link").to_string()).enabled(linked).show(ui).ran {
                crate::panels::links::update(app, vec![id]);
            }
            if MenuItem::new(tl!("Placement Options…").to_string()).show(ui).ran {
                crate::menus::invoke(app, "ui.placementOptionsDialog", json!({ "ids": [id] }));
            }
        });
    });
    Row::new().fit_rank(rank::GROUP).show(ui, |ui, _| {
        Text::new(details.clone()).shade(Shade::Muted).show(ui);
    });
    if app.session.tool_id() == vectorcraft_tools::cropimage::ID {
        return true;
    }
    for action in actions {
        let at = if *action == LinkAction::EditOriginal { rank::DETAIL } else { rank::GROUP };
        Row::new().fit_rank(at).show(ui, |ui, _| {
            if clicked(&Button::new(action.label().to_string()).enabled(action.enabled(app, id)).show(ui)) {
                action.run(app, id, &name);
            }
        });
    }
    // Image Trace, the mask and the image edits take pixels, which a placed document has not.
    if document {
        return true;
    }
    Row::new().fit_rank(rank::GROUP).show(ui, |ui, _| crate::panels::image_trace::trace_button(app, ui));
    for (label, cmd) in [
        (tl!("Mask"), "object.maskImage"),
        (tl!("Crop Image"), "ui.cropImage"),
        (tl!("Concept to Vector"), crate::panels::concept_vector::OPEN),
        (tl!("Remove Background"), crate::addons::image::REMOVE_BACKGROUND),
    ] {
        Row::new().fit_rank(rank::GROUP).show(ui, |ui, _| {
            let enabled = cmd != crate::addons::image::REMOVE_BACKGROUND || crate::menus::enabled(app, cmd);
            if clicked(&Button::new(label.to_string()).enabled(enabled).show(ui)) {
                crate::menus::invoke(app, cmd, json!({}));
            }
        });
    }
    true
}

#[cfg(test)]
mod source_identity_tests {
    use super::*;

    /// Place shows the effective General unit for both completed and pending reads.
    #[test]
    fn place_dimensions_follow_the_effective_general_unit() {
        use vectorcraft_testkit::pdf::{PdfPage, pdf};
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
        app.run("file.new", json!({"units": "Points"})).unwrap();
        let bytes = pdf(&[PdfPage::new(72.0, 36.0, "0 g 0 0 10 10 re f")], None);
        app.place.picked.push(("size.pdf".into(), bytes));
        let files = [json!({"name": "size.pdf"})];
        let key = line_key(&app);
        let mut info = lines(&mut app, &files, key);
        assert_eq!(info, ["PDF (72 pt × 36 pt)"]);

        app.run("window.workspace.setOptions", json!({"general": "inches"})).unwrap();
        assert!(!fill_lines(&mut app, &files, &mut info));
        assert_eq!(info, ["PDF (1 in × 0.5 in)"]);

        app.placing.off_the_ui_thread = true;
        let key = line_key(&app);
        info = lines(&mut app, &files, key);
        assert_eq!(info, [""]);
        app.run("window.workspace.setOptions", json!({"general": "millimeters"})).unwrap();
        wait_lines(&mut app);
        fill_lines(&mut app, &files, &mut info);
        wait_lines(&mut app);
        assert!(!fill_lines(&mut app, &files, &mut info));
        assert_eq!(info, ["PDF (25.4 mm × 12.7 mm)"]);
    }

    /// The OK of import options that a click of the cursor asked for runs within the roots the cursor was loaded
    /// in, unless its caller has roots; another place's OK runs as its caller does.
    #[cfg(any(unix, windows))]
    #[test]
    fn asked_scope_keeps_the_cursors_roots() {
        use file_access::{AutomationRoots, check_read, confine};
        let dir = vectorcraft_testkit::TempDir::new("place-asked-scope");
        for folder in ["cursor", "caller"] {
            std::fs::create_dir_all(dir.join(folder)).unwrap();
        }
        let roots = |folder: &str| AutomationRoots::new(&[&dir.join(folder)], &[]).unwrap().unwrap();
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
        app.place.asked = Some((7, roots("cursor")));
        // Whether the cursor's folder and the caller's folder may be read in the scope for `p`.
        let reads =
            |p: &Value| asked_scope(&app, p).run(|| ["cursor", "caller"].map(|folder| check_read(&dir.join(folder).to_string_lossy()).is_ok()));
        assert_eq!(reads(&json!({ASKED: 7})), [true, false]);
        assert_eq!(reads(&json!({ASKED: 8})), [true, true]);
        assert_eq!(reads(&json!({})), [true, true]);
        assert_eq!(confine(Some(&roots("caller")), || reads(&json!({ASKED: 7}))), [false, true]);
    }

    #[test]
    fn same_named_pdf_sources_keep_independent_password_requirements() {
        use vectorcraft_testkit::pdf::{PdfPage, pdf};
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
        let pages = [PdfPage::new(100.0, 100.0, "0 g 0 0 10 10 re f")];
        let files =
            [None, Some("pw")].map(|password| json!({"name": "same.pdf", "dataBase64": vectorcraft_format::base64_encode(&pdf(&pages, password))}));
        app.run("file.new", json!({})).unwrap();
        app.run("file.place.queue", json!({"files": files, "link": false})).unwrap();
        assert!(!is_locked(&app, &json!({"name": "same.pdf", "__placeSourceIndex": 0})));
        assert!(is_locked(&app, &json!({"name": "same.pdf", "__placeSourceIndex": 1})));
    }
}
