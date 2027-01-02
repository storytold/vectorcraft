//! The Import PDF dialog: opening or placing a multi-page or password-protected PDF (or `.ai`)
//! asks which pages (a preview with page navigation), the box to crop to and the password.
//!
//! [`ImportPdfDialog`] is a host dialog. Locked, it shows the framework's password question; once
//! the file reads, it shows the pages form. `ui.inspect` lists the values. Use `ui.dialog.set` to edit
//! writable fields. The fields include `mode` (`open` | `place`), `name`, `path?`, `pageCount`, `page` (the
//! page shown, and the one placed; 1-based), `allPages`, `range` (the pages picked, as "1-3, 5")
//! and `linkPages` (open: Import PDF Pages as Links, for a file read from a path and opened
//! without a password; `null` until it is checked or cleared, when it follows the pages picked: on
//! for All, off for a range; picking the other of All and Range sets it back to `null`; `linksOn`
//! is the effective flag, `__linkable` is false for a file `linkPages` does not take, such as one
//! over its size limit, and on the web, which can't read a linked page's file again), `cropTo`
//! (when opening, it starts on `trim` for a file with editing data, else `crop`; OK names the box
//! only when it differs from the box it started on, so a file with the starting box opens as it
//! does without the dialog), `textAs` (`text` | `outlines`; it starts
//! from the `pdfTextAs` preference for a PDF (`__pdf`; Editable for a `.ai` or `.ait` file and for a
//! PDF that carries an editor's copy of its art or a VectorCraft document, known once the file is
//! unlocked or, when it is left on disk, once a page of it has been read), or from the `textAs` a place gives (`__textAsGiven`), or, for a PDF, from the
//! `textAsDefault` a place gives, and OK keeps a PDF's choice there only when it was
//! changed in the dialog or with `ui.dialog.set` (`__textAsPicked`); a linked place shows the
//! file's own text, so placing linked leaves it as it is, and Outlines clears Import PDF Pages as
//! Links), and `password`.
//! `previewed` and `previewError` are read-only. `previewed` says whether the preview for the page, box, text,
//! and password in use has finished. `previewError` gives the reason that preview has no picture, or `null`.
//! `__locked` is set until the password is accepted: OK then unlocks the file, and with
//! `__passwordOnly` (Place with Show Import Options off) places its first page at once. `__place`
//! keeps the other `file.place` params (Link, Template, `at`…). The dialog owns the file's bytes, or
//! leaves a large file to place on disk, of which each preview reads the parts of its page. If no
//! parts can be left out for that page, the preview reads the whole file. An encrypted file or one
//! whose pages cannot be counted is read whole before the dialog opens. With
//! `path` set to another file, OK reads that one, inside the roots of the caller that set it, and
//! unlocks it if the dialog is locked. A `linkPages` or `textAs` that was set then applies to that
//! file, also when the file the dialog read does not take the links or shows that Text choice already.
//!
//! OK is held: the dialog files its values, the pump unlocks, opens or places the file and answers,
//! and a refusal keeps the dialog open with the reason. An OK that only unlocked a file is accepted
//! too, and the dialog goes on to its pages.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};

// PLAN: `IconId` / `Revision` / `dialog_id` / `HeldAnswer` paths below are assumed.
use craft::behavior::{ColumnWidth, IconId};
use craft::pages::range::{format_pages, parse_pages};
use craft::pages::ui::range::PageRangeField;
use craft::ui::buttons::IconButton;
use craft::ui::choice::{Checkbox, Radio, RadioGroup};
use craft::ui::contract::{Bind, Entry, Politeness, Props as _, Show as _, ShowContainer as _, announce, clicked};
use craft::ui::dialog::{DialogId, DialogResult, DialogStack, HeldAnswer, HeldOk, StackDialog, dialog_id};
use craft::ui::display::{Picture, PictureSize, Shade, Text};
use craft::ui::form::Field;
use craft::ui::layout::CellAlign;
use craft::ui::layout_components::{Grid, Row, Stack};
use craft::ui::list::ThumbSize;
use craft::ui::patterns::form_dialogs::{FormDialog, PasswordFields, PasswordWords};
use craft::ui::pickers::Select;
use craft::ui::primitives::textures::Revision;
use craft::ui::runtime::env::{Env, Label};
use craft::ui::sections::{DialogRole, FooterButton};
use craft::ui::text::NumberField;
use serde_json::{Value, json};
use vectorcraft_doc::source::Source;
use vectorcraft_engine::cmd::fileio::{self, FileBytes};
use vectorcraft_engine::file_access::{ScopeHandle, check_read};
use vectorcraft_pdf::{Choice, CropTo, PdfError, TextAs};

use super::import_opens::Held;
use crate::VectorcraftApp;
use crate::background::{JobReply, WORKER_STOPPED};
use crate::ink_retry::KeptPicture;
use crate::io;
use crate::placing::ReadOrigin;

pub(super) const KIND: &str = "importPdf";

/// The preview with the page navigation, and the choices beside it or, in a narrow window, under it.
const BESIDE: [ColumnWidth; 2] = [ColumnWidth::Content; 2];

/// The longest side of the rendered page preview, in points; the picture shows it at its token size.
const PREVIEW_PX: f64 = 200.0;
/// Names the page previews among the pictures the app keeps.
const PREVIEWS: &str = "pdf-preview";

/// The file the dialog asks about.
#[derive(Debug, Default)]
struct DialogFile {
    /// Its bytes, or, for a large file being placed, the file on disk.
    held: Held,
    /// Unique per file the dialog opened (keys its preview).
    token: u64,
    /// What the file was when it was read or opened, for a file being placed. A file being opened has its
    /// stamp in [`crate::opening::Opening::read_stamps`].
    origin: ReadOrigin,
    /// For a file on disk, what the reads of its pages told so far.
    read: Mutex<PageRead>,
}

/// What a [`DialogFile`] keeps of the reads of a file on disk.
#[derive(Debug, Default)]
struct PageRead {
    /// The page read last (0-based) with the bytes it was read from.
    page: Option<(usize, Arc<Vec<u8>>)>,
    /// Whether the file carries an editor's copy of its art or a VectorCraft document
    /// ([`fileio::carries_copy`]), or why its page couldn't be read. `Ok(true)` also marks bytes
    /// rejected by the full PDF reader. `None` until a read has ended.
    carries_copy: Option<Result<bool, String>>,
}

impl DialogFile {
    /// The file `held` that was `origin` when it was read or opened, with a token of its own.
    fn new(held: Held, origin: ReadOrigin) -> Arc<Self> {
        Arc::new(Self { held, token: next_token(), origin, read: Mutex::default() })
    }

    /// Locked only to look or to note something, never during a read.
    fn read(&self) -> MutexGuard<'_, PageRead> {
        self.read.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A token for a file a dialog asks about, unlike that of any other file asked about.
pub(super) fn next_token() -> u64 {
    static TOKEN: AtomicU64 = AtomicU64::new(0);
    TOKEN.fetch_add(1, Ordering::Relaxed)
}

/// Equal by token: a token names one file's bytes, so a dialog's values compare without reading them.
impl PartialEq for DialogFile {
    fn eq(&self, other: &Self) -> bool {
        self.token == other.token
    }
}

/// The file `file.place` params name ([`place_source`]).
pub(super) struct PlaceSource {
    pub(super) name: String,
    pub(super) bytes: Arc<Vec<u8>>,
    pub(super) path: Option<String>,
    /// What the file at `path` was when it was read.
    pub(super) origin: ReadOrigin,
}

/// The file `file.place` params `p` name when it is one `wanted` takes by its extension (a path,
/// read as [`crate::placing::read_to_ask`] reads it) or given as `dataBase64`.
pub(super) fn place_source(app: &VectorcraftApp, p: &Value, wanted: impl Fn(&str) -> bool) -> Option<PlaceSource> {
    let s = |k: &str| p.get(k).and_then(Value::as_str);
    match (s("path"), s("dataBase64")) {
        (Some(path), _) if wanted(&fileio::extension(path)) => {
            let (bytes, origin) = crate::placing::read_to_ask(app, path).ok()?;
            Some(PlaceSource { name: path.to_string(), bytes, path: Some(path.to_string()), origin })
        }
        (None, Some(b64)) => {
            let bytes = fileio::share_file(vectorcraft_format::base64_decode(b64)?);
            Some(PlaceSource { name: s("name").unwrap_or("Untitled").to_string(), bytes, path: None, origin: ReadOrigin::default() })
        }
        _ => None,
    }
}

/// The `file.place` params besides the file and `taken` (kept by an import dialog for its OK).
pub(super) fn other_place_params(p: &Value, taken: &[&str]) -> Value {
    let rest =
        p.as_object().into_iter().flatten().filter(|(k, _)| !matches!(k.as_str(), "path" | "name" | "dataBase64") && !taken.contains(&k.as_str()));
    Value::Object(rest.map(|(k, v)| (k.clone(), v.clone())).collect())
}

/// `place` naming the dialog's file again: its `path`, or its `name` and `bytes`.
pub(super) fn with_file(place: &Value, path: Option<&str>, name: &str, bytes: &[u8]) -> Value {
    let mut p = if place.is_object() { place.clone() } else { json!({}) };
    match path {
        Some(path) => p["path"] = json!(path),
        None => {
            p["name"] = json!(name);
            p["dataBase64"] = json!(vectorcraft_format::base64_encode(bytes));
        }
    }
    p
}

/// `doc`'s first artboard rendered on white for a preview picture, its longer side [`PREVIEW_PX`] points, with pure
/// CMYK black as the canvas shows it; `None` for a document without an artboard.
pub(super) fn render_preview(
    app: &mut VectorcraftApp,
    ctx: &egui::Context,
    doc: &vectorcraft_engine::doc::Document,
) -> Option<Arc<egui::ColorImage>> {
    render_page_preview(&mut app.canvas.renderer, ctx.pixels_per_point(), doc, &page_look())
}

/// How the preview of a page asked for now is drawn.
fn page_look() -> vectorcraft_render::RenderOptions {
    vectorcraft_render::RenderOptions::for_region_preview(true)
}

fn render_page_preview(
    renderer: &mut vectorcraft_render::Renderer,
    pixels_per_point: f32,
    doc: &vectorcraft_engine::doc::Document,
    look: &vectorcraft_render::RenderOptions,
) -> Option<Arc<egui::ColorImage>> {
    let region = doc.artboards.first()?.rect;
    let scale = preview_scale(region, pixels_per_point);
    let img = renderer.render_region_with_words(doc, region, scale, look);
    Some(Arc::new(crate::canvas::color_image_owned(img)))
}

pub(super) fn preview_scale(region: craft_geom::Rect, pixels_per_point: f32) -> f64 {
    PREVIEW_PX * f64::from(pixels_per_point) / region.width().max(region.height()).max(1.0)
}

/// What the caller that set the dialog's `path` may read.
#[derive(Clone)]
struct PathScope(ScopeHandle);

impl PartialEq for PathScope {
    fn eq(&self, other: &Self) -> bool {
        self.0.same(&other.0)
    }
}

/// Everything the dialog asks and shows: the form's value, and what an OK needs to open or place the file.
#[derive(Clone, Default, PartialEq)]
struct State {
    /// Place mode: the `file.place` params besides the file. `None` opens.
    place: Option<Value>,
    name: String,
    path: Option<String>,
    /// The scope `path` was set in with `ui.dialog.set`.
    path_scope: Option<PathScope>,
    /// The scope `file`'s own path was set in, for a file that took the place of the one the dialog
    /// opened with ([`unlock_other`]).
    file_scope: Option<PathScope>,
    /// The path `file` was read from.
    read_path: Option<String>,
    open_in_background: bool,
    file: Arc<DialogFile>,
    page_count: usize,
    /// The page shown (1-based).
    page: usize,
    all_pages: bool,
    /// The pages picked under Range (0-based, as the range field reports them); empty opens every page.
    pages: Vec<usize>,
    link_pages: Option<bool>,
    crop: CropTo,
    /// The box Crop To started on ([`opening_crop`] when opening). OK names the box only when
    /// it differs from this box.
    start_crop: CropTo,
    text_as: TextAs,
    pdf: bool,
    ai_default: bool,
    ai_preference: bool,
    password: String,
    locked: bool,
    password_only: bool,
    linkable: bool,
    text_as_given: bool,
    /// The Text choice was changed in the dialog or with `ui.dialog.set`: OK keeps it in the
    /// `pdfTextAs` preference. Picking or setting the one already shown does not count.
    text_as_picked: bool,
    /// The Text choice was set with `ui.dialog.set`, also to the one shown: it stays when the file is
    /// unlocked, and the file `path` is set to takes it.
    text_as_set: bool,
}

impl State {
    /// The page shown (1-based, within the file).
    fn page(&self) -> usize {
        self.page.max(1).min(self.page_count.max(1))
    }

    /// The path set in the dialog when it is not the one `file` was read from: OK reads the file there.
    fn other_path(&self) -> Option<&str> {
        self.path.as_deref().filter(|_| self.path != self.read_path)
    }

    /// The scope the file whose path was set in `named` is used in: the caller's, with the roots a place
    /// keeps from its cursor ([`crate::place::asked_scope`]), narrowed to what the caller that set the path
    /// may read. That caller may have had roots that the person choosing OK does not.
    fn scope_of(&self, app: &VectorcraftApp, named: Option<&PathScope>) -> ScopeHandle {
        let caller = self.place.as_ref().map_or_else(ScopeHandle::capture, |p| crate::place::asked_scope(app, p));
        match named.cloned() {
            Some(PathScope(named)) => caller.run(|| named.within_current()),
            None => caller,
        }
    }

    /// The scope `file` is shown in.
    fn shown_scope(&self, app: &VectorcraftApp) -> ScopeHandle {
        self.scope_of(app, self.file_scope.as_ref())
    }

    /// The scope OK runs in: that of the file at [`Self::other_path`], else of `file`, narrowed to what a
    /// caller that set `path` to the same path again may read.
    fn ok_scope(&self, app: &VectorcraftApp) -> ScopeHandle {
        let named = self.scope_of(app, self.path_scope.as_ref());
        if self.other_path().is_some() { named } else { self.shown_scope(app).run(|| named.within_current()) }
    }

    /// The Text choice given with the place, or picked or set in the dialog. `None` for one only shown:
    /// it was for the file the dialog read, so the file at [`Self::other_path`] takes its own default.
    fn chosen_text_as(&self) -> Option<TextAs> {
        (self.text_as_given || self.text_as_picked || self.text_as_set).then_some(self.text_as)
    }

    fn password(&self) -> Option<String> {
        Some(self.password.clone()).filter(|p| !p.is_empty())
    }

    /// A place that links the page: from a path, with Link on, without a password (`file.place`
    /// embeds a page read with a password) and without a `textAs` given with the place (`__textAsGiven`:
    /// the Text choice then decides, and Outlines embeds the page). A linked page shows the file's own
    /// text, so the Text choice does not apply to it.
    fn places_linked(&self) -> bool {
        self.place.as_ref().is_some_and(|p| p.get("link").and_then(Value::as_bool) != Some(false))
            && self.path.is_some()
            && self.password().is_none()
            && !self.text_as_given
    }

    /// Can the file's pages open linked: it was read from a path (a linked page is read from its
    /// file again), `document.open`'s `linkPages` takes its size, and it opens without a password
    /// (`linkPages` refuses one).
    fn file_can_link(&self) -> bool {
        self.path.is_some() && self.linkable && self.password().is_none()
    }

    /// Can the pages open linked: [`file_can_link`](Self::file_can_link), with the text kept editable
    /// (`linkPages` refuses `textAs: outlines`).
    fn can_link(&self) -> bool {
        self.file_can_link() && self.text_as == TextAs::Text
    }

    /// Import PDF Pages as Links as checked or cleared, or, when it is `null`, as the pages picked
    /// default it: on for All, off for a range.
    fn link_pages(&self) -> bool {
        self.link_pages.unwrap_or(self.all_pages)
    }

    /// Import PDF Pages as Links is checked, and can be.
    fn links_on(&self) -> bool {
        self.link_pages() && self.can_link()
    }

    /// Picks All (true) or Range. A change of pick sets Import PDF Pages as Links back to that pick's
    /// default; picking the one already picked keeps the box as it is.
    fn pick_all_pages(&mut self, all: bool) {
        if self.all_pages != all {
            self.all_pages = all;
            self.link_pages = None;
        }
    }

    /// Reads the file with the typed password. `Ok(true)` when the file has pages to pick; `Ok(false)` when OK
    /// goes straight on to open or place it.
    fn unlock(&mut self) -> Result<bool, String> {
        let opened = vectorcraft_pdf::open_shared_pdf(&self.file.held.bytes()?, self.password().as_deref()).map_err(|e| e.to_string())?;
        Ok(self.unlocked(&opened))
    }

    /// Replaces the locked file with the file at the path set in the dialog and keeps its read scope.
    fn replace_file(&mut self, app: &VectorcraftApp, path: String, held: Held, origin: ReadOrigin) {
        self.linkable = can_link_pages(app, &path, held.source());
        self.file = DialogFile::new(held, origin);
        self.name.clone_from(&path);
        self.read_path = Some(path);
        self.file_scope = self.path_scope.take();
        self.locked = false;
    }

    /// The bytes that page `page` (0-based) of the file is read from with `opts`: of a file on disk, the parts
    /// that the page needs where they can be told apart. Those of the page read last are kept for its other
    /// previews.
    fn page_bytes(&self, page: usize, opts: &fileio::LoadOptions) -> Result<Arc<Vec<u8>>, String> {
        let file = match &self.file.held {
            Held::Bytes(bytes) => return Ok(Arc::clone(bytes)),
            Held::OnDisk(file) => file,
        };
        let kept = self.file.read().page.take().filter(|(read, _)| *read == page);
        let bytes = match kept {
            Some((_, bytes)) => Source::File(file).finish().map(|()| bytes).map_err(|e| e.to_string()),
            None => vectorcraft_engine::cmd::place::pdf_page_bytes(&self.name, file, page, opts).map_err(|e| e.to_string()),
        };
        // Bytes rejected by the full PDF reader do not use the plain PDF Text preference.
        let carries_copy = |bytes: &Arc<Vec<u8>>| FileBytes::from(bytes).open_pdf(None).map_or(true, |opened| fileio::carries_copy(&opened));
        let copy = self.copy_unknown().then(|| bytes.as_ref().map(carries_copy).map_err(String::clone));
        let mut read = self.file.read();
        if copy.is_some() {
            read.carries_copy = copy;
        }
        read.page = bytes.as_ref().ok().map(|bytes| (page, Arc::clone(bytes)));
        drop(read);
        bytes
    }

    /// Whether the file is a PDF on disk of which no page has been read, so that it may carry an editor's copy
    /// of its art or a VectorCraft document.
    fn copy_unknown(&self) -> bool {
        self.pdf && matches!(self.file.held, Held::OnDisk(_)) && !matches!(self.file.read().carries_copy, Some(Ok(_)))
    }

    /// Takes in what the read of a page told of a PDF on disk ([`PageRead::carries_copy`]).
    fn note_copy(&mut self) {
        if self.pdf && matches!(self.file.read().carries_copy, Some(Ok(true))) {
            self.leave_text_preference();
        }
    }

    /// Whether OK needs to find out what the dialog's file carries. A pick can update the preference even
    /// when placing another file. Displayed Outlines can change to Editable for the dialog's own file.
    fn needs_copy(&self) -> bool {
        let depends = !self.places_linked() && (self.text_as_picked || (self.other_path().is_none() && self.text_as == TextAs::Outlines));
        depends && self.copy_unknown()
    }

    /// Reads a page of the dialog's file when no preview has told what it carries and OK needs to know.
    /// A read failure refuses placement of that file. When another file is placed, the Text preference is left alone.
    fn settle_text_as(&mut self) -> Result<(), String> {
        if self.needs_copy() {
            let known = self.file.read().carries_copy.clone();
            let read = known.transpose().and_then(|_| self.page_bytes(self.page().saturating_sub(1), &fileio::LoadOptions::default()));
            if let Err(why) = read {
                if self.other_path().is_none() {
                    return Err(why);
                }
                self.pdf = false;
            }
        }
        self.note_copy();
        Ok(())
    }

    /// The file carries an editor's copy of its art or a VectorCraft document: the Import PDF Text As
    /// preference does not apply to it, so a choice the preference started goes back to Editable.
    fn leave_text_preference(&mut self) {
        self.pdf = false;
        self.ai_default = false;
        if self.chosen_text_as().is_none() {
            self.text_as = TextAs::Text;
        }
    }

    /// Takes in the file, read as `opened`: whether it has pages to pick ([`Self::unlock`]).
    fn unlocked(&mut self, opened: &vectorcraft_pdf::Opened) -> bool {
        self.locked = false;
        self.page_count = opened.page_count();
        if (self.pdf || self.ai_default && self.place.is_none()) && fileio::carries_copy(opened) {
            self.leave_text_preference();
        }
        if self.place.is_none() {
            let editor_document = fileio::detect(&self.name, self.file.held.source().head()).is_some_and(|f| matches!(f.id, "ai" | "ait"));
            let start_crop = opening_crop(Some(opened), editor_document);
            if self.crop == self.start_crop {
                self.crop = start_crop;
            }
            self.start_crop = start_crop;
        }
        self.page_count > 1 && !self.password_only
    }

    /// Starts the Text choice for a file of format id `format`, read as `opened` (`None`: it is locked, is
    /// left on disk or can't be read as a PDF); a choice made ([`Self::chosen_text_as`]) stays.
    ///
    /// The Import PDF Text As preference is for PDFs that carry neither an editor's copy of their art nor a
    /// VectorCraft document: a `.ai` or `.ait` file, and such a PDF, start from Editable, as they open
    /// or are placed without the dialog. An encrypted file is told apart once it is unlocked
    /// ([`Self::unlocked`]), and one on disk once a page of it has been read ([`Self::note_copy`]).
    fn start_text_as(&mut self, app: &VectorcraftApp, format: &str, opened: Option<&vectorcraft_pdf::Opened>) {
        let copy = opened.is_some_and(fileio::carries_copy);
        let place = self.place.as_ref();
        let given = |k: &str| place.and_then(|p| p.get(k));
        self.pdf = format == "pdf" && !copy;
        self.ai_preference =
            format == "ai" && given("textAsDefaultForAi").map_or(app.session.prefs.pdf_text_as_for_ai, |value| value.as_bool().unwrap_or(false));
        self.ai_default = self.ai_preference && (place.is_some() || !copy);
        if self.chosen_text_as().is_some() {
            return;
        }
        // Without `textAs`, a `textAsDefault` the place gives starts the choice for a PDF in place
        // of the preference, as `file.place` reads it.
        let default = given("textAsDefault").and_then(Value::as_str).filter(|id| is_text_as(id)).map(text_as_of);
        self.text_as = if self.pdf || self.ai_default { default.unwrap_or_else(|| preferred_text_as(app)) } else { TextAs::Text };
    }

    /// The Text choice the preview renders with (a linked place: as editable text).
    fn preview_text_as(&self) -> TextAs {
        if self.places_linked() { TextAs::Text } else { self.text_as }
    }

    /// A place's implicit AI text choice applies only to imported PDF artwork.
    fn preview_uses_default(&self) -> bool {
        self.ai_preference && self.place.is_some() && self.chosen_text_as().is_none()
    }

    /// The revision of the preview of what is shown: the page, its crop and text, the password it is read with, and
    /// what pictures show besides the document ([`crate::panels::picture_key`]).
    fn preview_revision(&self) -> Revision {
        let read = (self.page(), self.crop.id(), self.preview_text_as().id(), self.preview_uses_default(), &self.password);
        Revision::of(&(read, crate::panels::picture_key()))
    }

    fn to_json(&self) -> Value {
        let mut fields = json!({
            "mode": if self.place.is_some() { "place" } else { "open" },
            "name": self.name,
            "pageCount": self.page_count,
            "page": self.page(),
            "allPages": self.all_pages,
            "range": format_pages(&self.pages),
            "linkPages": self.link_pages,
            "linksOn": self.links_on(),
            "cropTo": self.crop.id(),
            "textAs": self.text_as.id(),
            "password": self.password,
            "__pdf": self.pdf,
            "__locked": self.locked,
            "__passwordOnly": self.password_only,
            "__linkable": self.linkable,
            "__textAsGiven": self.text_as_given,
            "__textAsPicked": self.text_as_picked,
        });
        if let Some(path) = &self.path {
            fields["path"] = json!(path);
        }
        if let Some(place) = &self.place {
            fields["__place"] = place.clone();
        }
        fields
    }

    /// Sets the field as the user editing that control would, or the file's path as automation does; the `__` fields
    /// and the file's name are not editable.
    fn set_field(&mut self, field: &str, value: Value) -> Result<(), String> {
        let text = || value.as_str().ok_or_else(|| format!("{field} takes text"));
        match field {
            "page" => {
                let n = value.as_f64().ok_or("page takes a number")?;
                self.page = (n.max(1.0) as usize).min(self.page_count.max(1));
            }
            "allPages" => self.pick_all_pages(value.as_bool().ok_or("allPages takes true or false")?),
            "range" => {
                let text = text()?;
                self.pages = if text.trim().is_empty() { Vec::new() } else { parse_pages(text, self.page_count).map_err(|e| e.to_string())? };
            }
            "linkPages" => self.link_pages = if value.is_null() { None } else { Some(value.as_bool().ok_or("linkPages takes true, false or null")?) },
            "cropTo" => {
                let text = text()?;
                let i = CropTo::IDS.iter().position(|id| *id == text).ok_or("cropTo is not a crop box")?;
                self.crop = CropTo::ALL.get(i).copied().unwrap_or_default();
            }
            "textAs" => {
                let id = text()?;
                if !is_text_as(id) {
                    return Err("textAs is not a text choice".into());
                }
                // A pick that changes the choice, as the dropdown counts one.
                let picked = text_as_of(id);
                self.text_as_picked |= picked != self.text_as;
                self.text_as_set = true;
                self.text_as = picked;
            }
            "password" => self.password = text()?.to_string(),
            // OK reads the file then named inside the roots of this caller and of the one that gives it
            // ([`Self::ok_scope`]). A path outside this caller's is refused at once.
            "path" => {
                let path = text()?;
                check_read(path)?;
                self.path = Some(path.to_string());
                self.path_scope = Some(PathScope(ScopeHandle::capture()));
            }
            _ => return Err(format!("no field {field}")),
        }
        Ok(())
    }
}

/// The picture of a page, or why it has none.
type PagePreview = Result<Arc<egui::ColorImage>, String>;

/// The Import PDF dialog on the host.
pub(super) struct ImportPdfDialog {
    id: DialogId,
    s: State,
    /// Stores the preview for a page, crop, text and password revision. A page that could not be
    /// read on the first attempt is not requested again. A preview that lacks an image is retried,
    /// including after a failed retry.
    preview: Option<(Revision, PagePreview)>,
    /// Which generation of the page preview was last attempted ([`KeptPicture::tries`]).
    made: u64,
    /// Which generation produced the stored preview.
    shown: u64,
    /// Which making the preview asked for last is.
    asked: u64,
    /// One preview at a time. Page changes coalesce while the worker finishes.
    pending_preview: Option<(Revision, mpsc::Receiver<PagePreview>)>,
    /// The preview whose reason the dialog shows and has announced.
    announced: Option<Revision>,
    /// The password being edited, kept out of dialog inspection until submitted.
    password_input: String,
    /// The OK the pump has not answered.
    held: HeldAnswer<State>,
    /// The accepted OK only unlocked the file: the dialog goes on to its pages instead of closing.
    asks_pages: bool,
    /// The files that wait their turn ([`crate::opening::files_wait`]) can be canceled without
    /// confirming this one.
    cancel_batch_available: bool,
    cancel_batch: bool,
}

impl ImportPdfDialog {
    fn new(s: State, cancel_batch_available: bool) -> Self {
        let password_input = s.password.clone();
        ImportPdfDialog {
            id: dialog_id(KIND),
            s,
            preview: None,
            made: 0,
            shown: 0,
            asked: 0,
            pending_preview: None,
            announced: None,
            password_input,
            held: HeldAnswer::new(),
            asks_pages: false,
            cancel_batch_available,
            cancel_batch: false,
        }
    }

    /// The preview to render next: the revision of the shown page, crop and text and of the password the page is
    /// read with, when the stored one differs.
    fn wanted_preview(&self) -> Option<Revision> {
        if self.s.locked {
            return None;
        }
        let revision = self.s.preview_revision();
        (self.preview.as_ref().map(|(shown, _)| *shown) != Some(revision)).then_some(revision)
    }

    /// The preview to make now: the one to render next ([`Self::wanted_preview`]), or the one shown when it is to be made
    /// again because it lacks a CMYK image ([`crate::ink_retry`]).
    fn next_preview(&mut self, ctx: &egui::Context) -> Option<Revision> {
        if self.s.locked {
            return None;
        }
        let revision = self.s.preview_revision();
        let tries = kept_preview(ctx, &self.s, revision).tries();
        if self.made == tries && self.wanted_preview().is_none() {
            return None;
        }
        self.asked = tries;
        Some(revision)
    }

    /// Stores the preview of `revision`, which was asked for last. A page whose picture is shown keeps it when making it
    /// again fails.
    fn set_preview(&mut self, revision: Revision, preview: PagePreview) {
        self.made = self.asked;
        let shown = self.preview.as_ref().is_some_and(|(shown, picture)| *shown == revision && picture.is_ok());
        if !shown || preview.is_ok() {
            self.preview = Some((revision, preview));
            self.shown = self.asked;
        }
    }

    /// The stored image and the revision used to display it.
    fn shown_picture(&self) -> Option<(Revision, Arc<egui::ColorImage>)> {
        let (revision, preview) = self.preview.as_ref()?;
        Some((Revision::of(&(*revision, self.shown)), preview.as_ref().ok()?.clone()))
    }

    /// The result of the preview job once it ended, when the dialog still shows what the job rendered. A job
    /// that ended without a result gives a reason.
    fn take_arrived_preview(&mut self) -> Option<(Revision, PagePreview)> {
        let (revision, pending) = self.pending_preview.as_ref()?;
        let preview = match pending.try_recv() {
            Ok(preview) => preview,
            Err(mpsc::TryRecvError::Disconnected) => Err(WORKER_STOPPED.into()),
            Err(mpsc::TryRecvError::Empty) => return None,
        };
        let revision = *revision;
        self.pending_preview = None;
        (!self.s.locked && self.s.preview_revision() == revision).then_some((revision, preview))
    }

    /// Whether the preview is that of the page, crop and text shown.
    fn previewed(&self) -> bool {
        !self.s.locked && self.wanted_preview().is_none()
    }

    /// Why the page shown has no picture.
    fn preview_error(&self) -> Option<&str> {
        let (_, preview) = self.preview.as_ref().filter(|_| self.previewed())?;
        preview.as_ref().err().map(String::as_str)
    }

    /// Announces `why`, the preview's reason the dialog shows now, once for each time it starts to show: it
    /// shows away from the control being used.
    fn announce_reason(&mut self, ctx: &egui::Context, why: Option<&str>) {
        if craft::ui::runtime::measure::active(ctx) {
            return;
        }
        let shown = self.preview.as_ref().filter(|_| why.is_some()).map(|(revision, _)| *revision);
        if let Some(why) = why.filter(|_| self.announced != shown) {
            announce(ctx, why, Politeness::Polite);
        }
        self.announced = shown;
    }

    /// The OK the pump has to judge, once. Where files are read off the UI thread, one that needs what the
    /// file carries ([`State::needs_copy`]) is kept until the preview's read has ended.
    fn take_ok(&mut self) -> Option<State> {
        let reads = crate::opening::available() && (self.pending_preview.is_some() || self.wanted_preview().is_some());
        if reads && self.s.needs_copy() {
            return None;
        }
        self.held.take()
    }

    /// Takes the values `s` of the file the pump unlocked for the held OK, which the OK then stands for.
    fn take_unlocked(&mut self, s: State) {
        self.held.file(s.clone());
        self.held.take();
        self.s = s;
    }

    /// The pump's answer to the held OK.
    fn answer_ok(&mut self, answer: Result<Next, Label>) {
        self.asks_pages = answer == Ok(Next::Pages);
        self.held.answer(answer.map(|_| ()));
    }

    /// Goes on to the pages once an accepted OK has only unlocked the file; whether it did.
    fn turn_to_pages(&mut self) -> bool {
        let turns = std::mem::take(&mut self.asks_pages);
        if turns {
            self.held.withdraw();
        }
        turns
    }

    /// Holds the values for the pump to unlock, open or place the file. Retries a failed preview when OK needs its read.
    fn ok(&mut self) {
        if self.s.locked {
            self.s.password.clone_from(&self.password_input);
            self.password_input.clear();
        }
        if self.s.needs_copy() {
            let mut read = self.s.file.read();
            if matches!(read.carries_copy, Some(Err(_))) {
                read.carries_copy = None;
                self.preview = None;
            }
        }
        self.held.file(self.s.clone());
    }

    fn show_locked(&mut self, ui: &mut egui::Ui) -> Option<DialogResult<()>> {
        let file_name = fileio::file_name(self.s.other_path().unwrap_or(&self.s.name));
        let env = Env::of(ui);
        let words = env.words::<PasswordWords>();
        let message = words.open_message.fill(&[("name", file_name.as_str())]);
        let error = self.held.refusal().map(|(reason, _)| reason.clone());
        let waiting = self.held.is_waiting();
        let extra = self.cancel_batch_available.then(|| FooterButton::new(tl!("Cancel Opening"), DialogRole::Other).stays_open(true));
        let out = FormDialog::new(words.open_title.clone(), Bind::bound(&mut self.password_input))
            .ok_label(words.open.clone())
            .ok_enabled(!waiting)
            .accept_stays_open(true)
            .alt_resets(false)
            .extra_buttons(extra)
            .shaped(|dialog| dialog.title_icon(IconId::new("lock")))
            .show(ui, |ui, _, password| {
                Text::new(message.clone()).show(ui);
                PasswordFields::new(words.password.clone(), Bind::bound(password)).bare(true).error(error.clone()).show(ui).valid
            });
        if out.closed.is_some() {
            return Some(DialogResult::Cancel);
        }
        match out.picked {
            Some(0) if !waiting => self.ok(),
            Some(2) => self.cancel_batch = true,
            _ => {}
        }
        None
    }

    fn show_pages(&mut self, ui: &mut egui::Ui) -> Option<DialogResult<()>> {
        let title = if self.s.place.is_some() { tl!("Place PDF") } else { tl!("Import PDF") };
        let refusal = self.held.refusal().map(|(reason, _)| reason.clone());
        let refused = refusal.is_some();
        let failed = self.preview.as_ref().and_then(|(revision, preview)| {
            let why = preview.as_ref().err()?;
            Some((*revision, Label::from(crate::i18n::msg(why))))
        });
        // The answer to an OK takes the place of the preview's reason, which holds only for what it was made of.
        let reason = |s: &State| {
            let why = || failed.as_ref().filter(|(revision, _)| *revision == s.preview_revision()).map(|(_, why)| why.clone());
            refusal.clone().or_else(why)
        };
        let preview = self.shown_picture();
        let token = self.s.file.token;
        let waiting = self.held.is_waiting();
        let before = waiting.then(|| self.s.clone());
        let extra = self.cancel_batch_available.then(|| FooterButton::new(tl!("Cancel Opening"), DialogRole::Other).stays_open(true));
        let out = FormDialog::new(title, Bind::bound(&mut self.s))
            .ok_enabled(!waiting)
            .accept_stays_open(true)
            .alt_resets(false)
            .extra_buttons(extra)
            .show(ui, |ui, _, s| {
                pages_body(ui, s, preview.as_ref(), token, reason);
                true
            });
        if before.is_some_and(|before| before != self.s) {
            self.held.withdraw();
        }
        // A page picked in this frame has no reason yet.
        let why = self.preview_error().filter(|_| !refused).map(crate::i18n::msg);
        self.announce_reason(ui.ctx(), why.as_deref());
        if self.held.refusal().is_some_and(|(_, refused)| *refused != self.s) {
            self.held.clear_refusal();
        }
        if out.picked == Some(2) {
            self.cancel_batch = true;
        }
        if out.closed.is_some() {
            return Some(DialogResult::Cancel);
        }
        if out.picked == Some(0) && !waiting {
            self.ok();
        }
        None
    }
}

impl StackDialog for ImportPdfDialog {
    type Result = ();

    fn id(&self) -> DialogId {
        self.id
    }

    fn key(&self) -> Option<&str> {
        Some(KIND)
    }

    fn show(&mut self, ui: &mut egui::Ui, _: &DialogStack) -> Option<DialogResult<()>> {
        if !self.turn_to_pages() && self.held.finish().is_some() {
            return Some(DialogResult::Ok(()));
        }
        if self.s.locked { self.show_locked(ui) } else { self.show_pages(ui) }
    }

    fn confirm(&mut self, _: &egui::Context) -> Option<()> {
        if self.turn_to_pages() {
            return None;
        }
        if self.held.finish().is_some() {
            return Some(());
        }
        if !self.held.is_waiting() {
            self.ok();
        }
        None
    }

    fn held_state(&self) -> Option<HeldOk> {
        self.held.state()
    }

    fn json_fields(&self) -> Option<Value> {
        let mut fields = self.s.to_json();
        fields["previewed"] = json!(self.previewed());
        fields["previewError"] = json!(self.preview_error());
        Some(fields)
    }

    super::batch::sets_all_or_none!(s, password_input);

    fn set_json_field(&mut self, _: &egui::Context, field: &str, value: Value) -> Result<(), String> {
        // The held OK stands for the values it was given with.
        if self.held.is_waiting() {
            return Err("the dialog's OK waits for the app's answer".into());
        }
        self.s.set_field(field, value)?;
        if field == "password" {
            self.password_input.clone_from(&self.s.password);
        }
        Ok(())
    }
}

/// The pages form: the preview and page navigation, and the choices beside them, or under them where the window is too
/// narrow for both. `reason`, why OK was refused or the page has no picture, shows under the choices. It is asked for
/// after the controls, so that it is that of the page they picked.
fn pages_body(
    ui: &mut egui::Ui,
    s: &mut State,
    preview: Option<&(Revision, Arc<egui::ColorImage>)>,
    token: u64,
    reason: impl Fn(&State) -> Option<Label>,
) {
    let count = s.page_count;
    let current = s.page();
    Grid::new(&BESIDE).cells(CellAlign::Top).show(ui, |ui, _| {
        Stack::new().show(ui, |ui, _| {
            if let Some((revision, image)) = preview {
                let image = || (**image).clone();
                Picture::new(tl!("Page preview"), token, image).revision(*revision).extent(PictureSize::Thumb(ThumbSize::Large)).show(ui);
            }
            let mut to = None;
            Row::new().show(ui, |ui, _| {
                let first = nav(ui, "chevrons-left", tl!("First Page"), 1, current > 1);
                let previous = nav(ui, "chevron-left", tl!("Previous Page"), current.saturating_sub(1).max(1), current > 1);
                let typed = NumberField::new(tl!("Page"), Bind::given(Some(current as f64))).range(1.0..=count.max(1) as f64).show(ui);
                Text::new(crate::i18n::fmt(tl!("of {count}"), &[("count", &count.to_string())])).shade(Shade::Muted).show(ui);
                let next = nav(ui, "chevron-right", tl!("Next Page"), (current + 1).min(count), current < count);
                let last = nav(ui, "chevrons-right", tl!("Last Page"), count, current < count);
                to = first.or(previous).or(next).or(last).or(typed.edit.events.landed().copied().flatten().map(|v| v as usize));
            });
            if let Some(page) = to {
                s.page = page.clamp(1, count.max(1));
            }
        });
        Stack::new().show(ui, |ui, _| {
            let crops: Vec<Entry<CropTo>> = CropTo::ALL.iter().map(|crop| Entry::new(*crop, crate::i18n::page_box_name(*crop))).collect();
            Field::new(tl!("Crop To")).show(ui, |ui, _| Select::new(tl!("Crop To"), Bind::bound(&mut s.crop), &crops).show(ui));
            let linked = s.places_linked();
            let texts = [Entry::new(TextAs::Text, tl!("Editable")), Entry::new(TextAs::Outlines, tl!("Outlines"))];
            let was = s.text_as;
            Field::new(tl!("Text")).show(ui, |ui, _| Select::new(tl!("Text"), Bind::bound(&mut s.text_as), &texts).enabled(!linked).show(ui));
            if s.text_as != was {
                s.text_as_picked = true;
            }
            // Outlines alone dims the box too.
            let open = s.place.is_none();
            if linked || (open && s.text_as == TextAs::Outlines && s.file_can_link()) {
                Text::new(tl!("Linked pages show the file's own text.")).shade(Shade::Muted).show(ui);
            }
            if open {
                pick_pages(ui, s, count, current);
            }
            if let Some(reason) = reason(s) {
                Text::new(reason).show(ui);
            }
        });
    });
}

/// One page navigation button; the page it goes to when pressed.
fn nav(ui: &mut egui::Ui, icon: &'static str, label: &'static str, to: usize, enabled: bool) -> Option<usize> {
    clicked(&IconButton::new(IconId::new(icon)).label(label).enabled(enabled).show(ui)).then_some(to)
}

/// The All / Range choice, the range field and Import PDF pages as links.
fn pick_pages(ui: &mut egui::Ui, s: &mut State, count: usize, current: usize) {
    let mut all = s.all_pages;
    RadioGroup::new(tl!("Pages"), Bind::bound(&mut all)).show(ui, |ui, _| {
        Stack::new().show(ui, |ui, _| {
            Radio::new(true).label(tl!("All")).show(ui);
            Radio::new(false).label(tl!("Range:")).show(ui);
        });
    });
    if all != s.all_pages {
        s.pick_all_pages(all);
    }
    if let Some(pages) = PageRangeField::new(tl!("Range:"), &s.pages, count, current.saturating_sub(1)).show(ui).picked {
        s.pages = pages;
        s.pick_all_pages(false);
    }
    let on = s.links_on();
    let linked = Checkbox::new(Bind::given(on)).label(tl!("Import PDF pages as links")).enabled(s.can_link()).show(ui);
    if let Some(checked) = linked.value().copied() {
        s.link_pages = Some(checked);
    }
}

/// Whether the pages of the file `name` (`file`) can open linked. A linked page is read from its file
/// again, which the web can't do.
fn can_link_pages(app: &VectorcraftApp, name: &str, file: Source<'_>) -> bool {
    fileio::pages_can_link(name, file) && !io::is_web(app)
}

/// The box Crop To starts on, using the same default as `document.open`. A file awaiting its
/// password starts on Crop Box until its editing data can be inspected.
fn opening_crop(opened: Option<&vectorcraft_pdf::Opened>, editor_document: bool) -> CropTo {
    opened.map_or_else(CropTo::default, |opened| fileio::LoadOptions::default().page_crop(opened, editor_document))
}

/// What the dialog asks about a file: its pages, or its password when it is locked.
struct Question {
    /// The format id: `pdf`, `ai` or `ait`.
    format: &'static str,
    /// The file as it was read; `None` while it is locked, and for one left on disk.
    opened: Option<vectorcraft_pdf::Opened>,
    /// The number of pages; 0 while the file is locked.
    pages: usize,
    locked: bool,
}

/// Whether the file `opened`, of format id `format`, opens as the document it carries when no pages are
/// picked. A file carrying its VectorCraft document (a saved .ai, or a PDF saved with Preserve Editing)
/// opens as that document, every artboard and layer. So does a .ai or .ait with its editing data, which
/// holds them all (#6135); a PDF with editing data opens as its pages. With `crop_box` (Crop To set to
/// Crop Box by hand), the VectorCraft document is not opened.
fn opens_as_document(format: &str, opened: &vectorcraft_pdf::Opened, crop_box: bool) -> bool {
    (!crop_box && opened.editing().is_some()) || (format != "pdf" && opened.has_illustrator_data())
}

/// The question [`offer`] asks about `file`, to place the file (`placing`) or to open it; `None`
/// when there is none.
fn question(name: &str, file: FileBytes<'_>, placing: bool) -> Option<Question> {
    let format = pdf_format(name, file.bytes())?;
    // Placing still asks about a file that opens as a document, since a place takes one page. The file is
    // read once for both checks.
    let opened = file.open_pdf(None);
    if !placing && opened.as_ref().is_ok_and(|o| opens_as_document(format, o, false)) {
        return None;
    }
    let (pages, locked) = match opened.as_ref().map(vectorcraft_pdf::Opened::page_count) {
        Ok(count) if count > 1 => (count, false),
        Err(PdfError::NeedsPassword) => (0, true),
        _ => return None,
    };
    Some(Question { format, opened: opened.ok(), pages, locked })
}

/// Whether [`offer`] asks about `file` to open it.
pub(super) fn asks_to_open(name: &str, file: FileBytes<'_>) -> bool {
    question(name, file, false).is_some()
}

/// Open `file` (or place it with the `file.place` params `place`) through the dialog when the
/// file is a PDF (or `.ai`/`.ait`) with several pages or a password; false when there's nothing to
/// ask (the caller goes on), including, when opening, a file that carries its VectorCraft document
/// and a `.ai`/`.ait` with its editing data. A shared file is held without a copy unless its buffer
/// has much spare room at the end ([`FileBytes::to_shared`]).
pub fn offer<'a>(app: &mut VectorcraftApp, name: &str, file: impl Into<FileBytes<'a>>, path: Option<String>, place: Option<&Value>) -> bool {
    offer_with(app, name, file.into(), (path, ReadOrigin::default()), place, false)
}

/// [`offer`] of a file at `path` that was `origin` when it was read; `password_only` asks only
/// for the password (Place with Show Import Options off).
fn offer_with(
    app: &mut VectorcraftApp,
    name: &str,
    file: FileBytes<'_>,
    from: (Option<String>, ReadOrigin),
    place: Option<&Value>,
    password_only: bool,
) -> bool {
    question(name, file, place.is_some()).is_some_and(|question| ask(app, name, question, Held::Bytes(file.to_shared()), from, place, password_only))
}

/// Opens the dialog with `question` about the file `name` (`held`), as [`offer_with`] does.
fn ask(
    app: &mut VectorcraftApp,
    name: &str,
    question: Question,
    held: Held,
    (path, origin): (Option<String>, ReadOrigin),
    place: Option<&Value>,
    password_only: bool,
) -> bool {
    let Question { format, opened, pages, locked } = question;
    let crop = if place.is_none() { opening_crop(opened.as_ref(), format != "pdf") } else { CropTo::default() };
    let Some(dialogs) = app.dialogs() else { return false };
    let mut state = State {
        place: None,
        name: name.to_string(),
        read_path: path.clone(),
        path,
        path_scope: None,
        open_in_background: place.is_none() && app.opening.queued_in_background,
        linkable: can_link_pages(app, name, held.source()),
        file: DialogFile::new(held, origin),
        page_count: pages,
        page: 1,
        all_pages: true,
        pages: Vec::new(),
        link_pages: None,
        crop,
        start_crop: crop,
        locked,
        password_only: password_only && place.is_some(),
        // The Text choice and what it starts from follow in `start_text_as`.
        ..Default::default()
    };
    if let Some(p) = place {
        // A `textAs` the place gives starts the Text choice; one that isn't a choice stays with
        // the other params, for `file.place` to refuse.
        let given = p.get("textAs").and_then(Value::as_str).filter(|id| is_text_as(id));
        if let Some(id) = given {
            state.text_as = text_as_of(id);
            state.text_as_given = true;
        }
        let taken: &[&str] = if given.is_some() { &["page", "crop", "password", "textAs"] } else { &["page", "crop", "password"] };
        let mut rest = other_place_params(p, taken);
        // Asked only for the password: a `page` and `crop` given are placed as given, for `file.place` to check.
        if password_only {
            for k in ["page", "crop"] {
                if let Some(v) = p.get(k) {
                    rest[k] = v.clone();
                }
            }
        }
        state.place = Some(rest);
    }
    state.start_text_as(app, format, opened.as_ref());
    let cancel_batch_available = state.place.is_none() && crate::opening::files_wait(app);
    dialogs.with(|host| host.open(ImportPdfDialog::new(state, cancel_batch_available)));
    true
}

fn is_pdf_place_extension(ext: &str) -> bool {
    matches!(ext, "pdf" | "ai" | "ait")
}

/// A large PDF to place that is left on disk.
struct PlaceOnDisk {
    path: String,
    file: Held,
    /// What the file was when it was opened.
    origin: ReadOrigin,
    /// Its format id.
    format: &'static str,
    pages: usize,
}

/// The large unencrypted PDF that `file.place`'s params `p` name, left on disk, when its page tree can be read.
fn place_on_disk(app: &VectorcraftApp, p: &Value) -> Option<PlaceOnDisk> {
    p.get("path").and_then(Value::as_str).filter(|path| is_pdf_place_extension(&fileio::extension(path)))?;
    let (path, file, origin) = crate::placing::on_disk_to_ask(app, p, |_, head| head.starts_with(b"%PDF-"))?;
    let source = file.source();
    let format = pdf_format(&path, source.head())?;
    let pages = vectorcraft_pdf::page_count(source).ok()?;
    source.finish().ok()?;
    Some(PlaceOnDisk { path, file, origin, format, pages: pages? })
}

/// `file.place` with params `p` asks first (true) when they name a PDF (`.pdf`, `.ai`, `.ait`)
/// with several pages or a password and no `page`. A large file stays on disk while the dialog asks.
/// An invalid `password` goes to `file.place` for validation.
pub fn offer_place(app: &mut VectorcraftApp, p: &Value) -> bool {
    if p.get("page").is_some() || p.get("password").is_some_and(|v| !v.is_null() && !v.is_string()) {
        return false;
    }
    if let Some(PlaceOnDisk { path, file, origin, format, pages }) = place_on_disk(app, p) {
        let question = Question { format, opened: None, pages, locked: false };
        return pages > 1 && ask(app, &path, question, file, (Some(path.clone()), origin), Some(p), false);
    }
    let Some(PlaceSource { name, bytes, path, origin }) = place_source(app, p, is_pdf_place_extension) else { return false };
    offer_with(app, &name, (&bytes).into(), (path, origin), Some(p), false)
}

/// Whether the `file.place` params `p` give a password. `file.place` reads an empty or null
/// `password` as none; a value that isn't text counts as given, for `file.place` to refuse.
fn gives_password(p: &Value) -> bool {
    p.get("password").is_some_and(|v| !v.is_null() && v.as_str() != Some(""))
}

/// [`offer_place`] when Show Import Options is off: asks (true) only for the password of an
/// encrypted PDF given no password (see [`gives_password`]), which nothing else opens, and places
/// its first page (or `page`) and crop box once it is unlocked; any other PDF is placed that way
/// without asking.
pub fn offer_place_password(app: &mut VectorcraftApp, p: &Value) -> bool {
    // A `page` that isn't a page number is left for `file.place` to refuse.
    if gives_password(p) || p.get("page").is_some_and(|v| v.as_u64().is_none_or(|n| n == 0)) {
        return false;
    }
    let path = p.get("path").and_then(Value::as_str);
    if app.placing.bytes_next.as_ref().is_some_and(|given| path == Some(given.path.as_str()) && matches!(given.file, Held::OnDisk(_))) {
        return false;
    }
    if place_on_disk(app, p).is_some() {
        return false;
    }
    let Some(PlaceSource { name, bytes, path, origin }) = place_source(app, p, is_pdf_place_extension) else { return false };
    if !matches!(vectorcraft_pdf::open_shared_pdf(&bytes, None).map(|_| ()), Err(PdfError::NeedsPassword)) {
        return false;
    }
    offer_with(app, &name, (&bytes).into(), (path, origin), Some(p), true)
}

/// Do the params `p` give `textAs` or `textAsDefault` (null counts as not given)? A value given,
/// valid or not, goes to the command as it is.
fn gives_text_choice(p: &Value) -> bool {
    ["textAs", "textAsDefault"].iter().any(|k| p.get(*k).is_some_and(|v| !v.is_null()))
}

/// Is `id` a `textAs` choice (any case)?
fn is_text_as(id: &str) -> bool {
    TextAs::IDS.iter().any(|i| i.eq_ignore_ascii_case(id))
}

/// The `textAs` choice `id` (any case); anything else is editable text.
fn text_as_of(id: &str) -> TextAs {
    TextAs::ALL.iter().zip(TextAs::IDS).find(|(_, i)| i.eq_ignore_ascii_case(id)).map(|(t, _)| *t).unwrap_or_default()
}

/// What a PDF's text becomes when an open or place from the app does not say: the `pdfTextAs`
/// preference.
pub(crate) fn preferred_text_as(app: &VectorcraftApp) -> TextAs {
    text_as_of(&app.session.prefs.pdf_text_as)
}

/// The `document.open` options `p` with the `pdfTextAs` preference as their `textAsDefault` when it
/// is Outlines and `p` gives neither `textAs` nor `textAsDefault`. `document.open` decides as it
/// reads the file whether it applies ([`fileio::LoadOptions::text_as_for`]): a PDF without an
/// editor's copy of its art or a VectorCraft document whose pages don't open as links. Options that
/// aren't an object are left for `document.open` to refuse.
pub(crate) fn with_preferred_text_as(app: &VectorcraftApp, mut p: Value) -> Value {
    let options = p.is_object() || p.is_null();
    if app.session.prefs.pdf_text_as_for_ai && p.get("textAsDefault").is_some_and(|value| !value.is_null()) && p.get("textAsDefaultForAi").is_none() {
        p["textAsDefaultForAi"] = json!(true);
    }
    if gives_text_choice(&p) || !options || preferred_text_as(app) == TextAs::Text {
        return p;
    }
    if !p.is_object() {
        p = json!({});
    }
    p["textAsDefault"] = json!(TextAs::Outlines.id());
    if app.session.prefs.pdf_text_as_for_ai && p.get("textAsDefaultForAi").is_none() {
        p["textAsDefaultForAi"] = json!(true);
    }
    p
}

/// The `file.place` params `p`, placed by the user or as a command, get the `pdfTextAs` preference
/// as their `textAsDefault` when it is Outlines and they give neither `textAs` nor `textAsDefault`.
/// `file.place` decides as it reads the file whether it applies: a PDF (by its content) placed
/// embedded that carries no editor's copy of its art or VectorCraft document. A linked page shows
/// the file's own text and stays linked.
pub(crate) fn place_with_preferred_text_as(app: &VectorcraftApp, p: &mut Value) {
    if app.session.prefs.pdf_text_as_for_ai && p.get("textAsDefault").is_some_and(|value| !value.is_null()) && p.get("textAsDefaultForAi").is_none() {
        p["textAsDefaultForAi"] = json!(true);
    }
    if gives_text_choice(p) || preferred_text_as(app) == TextAs::Text {
        return;
    }
    if let Some(o) = p.as_object_mut() {
        o.insert("textAsDefault".into(), json!(TextAs::Outlines.id()));
        if app.session.prefs.pdf_text_as_for_ai {
            o.entry("textAsDefaultForAi").or_insert(json!(true));
        }
    }
}

/// Keeps the Text choice OK confirmed in the `pdfTextAs` preference.
fn keep_text_as(app: &mut VectorcraftApp, text_as: TextAs) {
    if preferred_text_as(app) != text_as {
        // The open or place has already happened; a preference that can't be written only means
        // the next dialog starts from the old choice.
        let _ = app.run("prefs.set", json!({"key": "pdfTextAs", "value": text_as.id()}));
    }
}

/// What an accepted OK does with the dialog.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Next {
    /// The file opened or was placed: the dialog closes.
    Close,
    /// The file is unlocked: the dialog asks for its pages.
    Pages,
}

/// Judges the held OK `s`: unlocks a locked file, which `s` then holds, and opens or places the file
/// unless its pages are asked for first. A file to open that `path` was set to is unlocked as it
/// opens ([`confirm`]).
fn judge(app: &mut VectorcraftApp, s: &mut State) -> Result<Next, String> {
    if s.locked {
        let asks_pages = match (s.other_path().map(str::to_string), s.place.clone()) {
            (None, _) => s.unlock()?,
            (Some(path), Some(place)) => unlock_other(app, s, &place, path)?,
            (Some(_), None) => false,
        };
        if asks_pages {
            return Ok(Next::Pages);
        }
    }
    s.settle_text_as()?;
    confirm(app, s).map(|()| Next::Close)
}

/// Opens the file at `path` in place of the locked file and returns whether it has pages to pick
/// ([`State::unlock`]). A large unencrypted file of format `pdf` with a page count stays on disk.
/// Other files are read whole, with the typed password if needed, so `.ai` and `.ait` placeholder
/// pages can be checked first. `s` keeps its file when the replacement can't be read or unlocked
/// or has only placeholder pages and unreadable editing data.
fn unlock_other(app: &mut VectorcraftApp, s: &mut State, place: &Value, path: String) -> Result<bool, String> {
    if !is_pdf_place_extension(&fileio::extension(&path)) {
        return Err(NOT_A_PDF.into());
    }
    let read = crate::place::within_asked_roots(app, place, |app| {
        vectorcraft_engine::file_access::check_read(&path)?;
        let params = json!({"path": path, "importer": place.get("importer")});
        if let Some(PlaceOnDisk { path, file, origin, format: "pdf", pages }) = place_on_disk(app, &params) {
            s.replace_file(app, path, file, origin);
            s.page_count = pages;
            s.password.clear();
            s.start_text_as(app, "pdf", None);
            return Ok(None);
        }
        if let Some(read_head) = &app.services.read_head {
            let head = read_head(&path, FORMAT_HEAD)?;
            // The format check can fall back to the extension.
            let has_header = vectorcraft_pdf::is_postscript(&head) || head.windows(4).any(|bytes| bytes == b"%PDF");
            if !has_header || pdf_format(&path, &head).is_none() {
                return Err(NOT_A_PDF.into());
            }
        }
        crate::placing::read_to_ask(app, &path).map(Some)
    })?;
    let Some((bytes, origin)) = read else { return Ok(s.page_count > 1 && !s.password_only) };
    let format = pdf_format(&path, &bytes).ok_or(NOT_A_PDF)?;
    let mut password = s.password.clone();
    let opened = match vectorcraft_pdf::open_shared_pdf(&bytes, None) {
        Err(PdfError::NeedsPassword) => Some(vectorcraft_pdf::open_shared_pdf(&bytes, s.password().as_deref()).map_err(|e| e.to_string())?),
        // The file needs no password, and one given would embed its page. A PostScript `.ai` file has
        // no pages to pick.
        opened @ (Ok(_) | Err(PdfError::PostScript)) => {
            password.clear();
            opened.ok()
        }
        Err(e) => return Err(e.to_string()),
    };
    // One page that can be placed is enough: a page that can't is refused when it is picked.
    if let Some(opened) = &opened
        && !fileio::any_page_holds_art(&bytes, opened)
    {
        let options = fileio::LoadOptions { password: Some(password.clone()).filter(|p| !p.is_empty()), ..Default::default() };
        fileio::check_opens_placeholder(&path, &bytes, opened, &options).map_err(|e| e.to_string())?;
    }
    s.replace_file(app, path, Held::Bytes(bytes), origin);
    s.password = password;
    s.start_text_as(app, format, opened.as_ref());
    Ok(opened.is_some_and(|opened| s.unlocked(&opened)))
}

/// The format id of the file `bytes` named `name` when it is a PDF, `.ai` or `.ait` file.
fn pdf_format(name: &str, bytes: &[u8]) -> Option<&'static str> {
    fileio::detect(name, bytes).map(|f| f.id).filter(|id| matches!(*id, "pdf" | "ai" | "ait"))
}

/// Maximum bytes to scan for a PDF or PostScript header.
const FORMAT_HEAD: usize = 4096;

/// The refusal of a file that is not a PDF or `.ai` file.
pub(super) const NOT_A_PDF: &str = "the file is not a PDF or .ai file";

/// How `document.open` opens the file the dialog's `path` was set to.
#[derive(Debug, Default, PartialEq)]
struct OtherFile {
    /// Its pages open linked.
    links: bool,
    /// It is a PDF the `pdfTextAs` preference applies to, as [`State::pdf`] tells of the file the dialog read.
    plain_pdf: bool,
}

/// Checks that `document.open` with `p` opens `bytes`, the file of format id `format` that the dialog's
/// `path` was set to, and how. Its pages open linked when `linkPages` was set and the password and the Text
/// choice set in the dialog allow it, whatever the file the dialog read takes; while `linkPages` is `null`, as
/// [`State::links_on`] shows. They don't when it opens as the document it carries, when one of the pages picked
/// has no art to link, or when the PDF text preference makes its text outlines and `linkPages` is `null`.
fn check_other(app: &VectorcraftApp, s: &State, path: &str, format: &str, bytes: &Arc<Vec<u8>>, p: &Value) -> Result<OtherFile, String> {
    // A range selects PDF pages even when the file carries editing data.
    let range = p["pages"].as_str();
    let pages_of = |count: usize| range.map(|range| parse_pages(range, count)).transpose().map_err(|e| e.to_string());
    let options = || fileio::LoadOptions::from_params("document.open", p).map_err(|e| e.to_string());
    let opened = match vectorcraft_pdf::open_shared_pdf(bytes, s.password().as_deref()) {
        Ok(opened) => opened,
        // PostScript artwork opens whole, as one page.
        Err(PdfError::PostScript) if format != "pdf" => return pages_of(1).map(|_| OtherFile::default()),
        Err(e @ (PdfError::NeedsPassword | PdfError::WrongPassword)) => return Err(e.to_string()),
        // The PDF part is damaged: the file opens only from editing data that reads.
        Err(e) => {
            return fileio::check_opens_without_pdf_part(bytes, &options()?, e).map(|()| OtherFile::default()).map_err(|e| e.to_string());
        }
    };
    let pages = pages_of(opened.page_count())?;
    fileio::check_opens_placeholder(path, bytes, &opened, &options()?).map_err(|e| e.to_string())?;
    let copy = fileio::carries_copy(&opened);
    let text_as = s.chosen_text_as();
    let asks_links = match s.link_pages {
        Some(on) => on && s.password().is_none() && text_as != Some(TextAs::Outlines),
        None => {
            let default = fileio::LoadOptions {
                text_as_default: Some(preferred_text_as(app)),
                text_as_default_for_ai: app.session.prefs.pdf_text_as_for_ai,
                ..Default::default()
            };
            s.links_on() && text_as.unwrap_or_else(|| default.text_as_for(format, copy)) == TextAs::Text
        }
    };
    let as_document = range.is_none() && opens_as_document(format, &opened, p["cropTo"] == CropTo::Crop.id());
    let links =
        asks_links && !as_document && can_link_pages(app, path, Source::Shared(bytes)) && fileio::pages_hold_art(bytes, &opened, pages.as_deref());
    Ok(OtherFile { links, plain_pdf: format == "pdf" && !copy })
}

/// OK: open the pages or place the page the held values name. Opening keeps the Text choice only
/// after the document opens, including any profile question and remaining background read.
fn confirm(app: &mut VectorcraftApp, s: &State) -> Result<(), String> {
    // Asked only for the password, the dialog showed no Text choice to keep; the choice for a `.ai`
    // or `.ait` file, or a PDF with an editor's copy of its art, is not kept for PDFs, and neither
    // is one the user didn't pick (a place's `textAs`, or the preference it started from).
    let keepable = !s.places_linked() && !s.password_only && s.text_as_picked;
    // Another file that opens is told apart by [`check_other`].
    let mut keeps = keepable && s.pdf;
    let r = if let Some(place) = &s.place {
        // A file on disk has a path.
        let mut p = with_file(place, s.path.as_deref(), &s.name, s.file.held.source().head());
        // Asked only for the password: a `page` and `crop` given with the file stand.
        let [page_given, crop_given] = ["page", "crop"].map(|k| s.password_only && p.get(k).is_some());
        if !page_given {
            p["page"] = json!(s.page());
        }
        if !crop_given {
            p["crop"] = json!(s.crop.id());
        }
        if let Some(pw) = s.password() {
            p["password"] = json!(pw);
        }
        // A `textAs` left with the other params is one `file.place` refuses; null leaves it out. Another file takes
        // its own default from `file.place` unless a choice was made ([`State::chosen_text_as`]).
        let own_file = s.other_path().is_none();
        let sends_text = !s.places_linked() && p.get("textAs").is_none_or(Value::is_null);
        if sends_text && (s.chosen_text_as().is_some() || (own_file && !s.ai_preference)) {
            p["textAs"] = json!(s.text_as.id());
        } else if sends_text && own_file {
            // The displayed default belongs to this dialog, even if the preference changes before OK.
            if p.get("textAsDefault").is_none_or(Value::is_null) {
                p["textAsDefault"] = json!(s.text_as.id());
            }
            p["textAsDefaultForAi"] = json!(true);
        }
        let path = s.path.as_deref().filter(|_| s.other_path().is_none());
        if path.is_some() {
            // Checks that the file on disk still matches the one the dialog showed.
            s.file.held.source().finish().map_err(|e| e.to_string())?;
        }
        crate::place::run_from_dialog(app, &p, path, s.file.held.clone(), &s.file.origin)
    } else {
        let other_path = s.other_path();
        let mut p = json!({});
        if s.chosen_text_as().is_some() || (other_path.is_none() && !s.ai_preference) {
            p["textAs"] = json!(s.text_as.id());
        } else if other_path.is_none() {
            // Keep the displayed default on both the synchronous and background paths.
            // In particular, an unlocked editing copy may have reset the choice to Editable.
            p["textAsDefault"] = json!(s.text_as.id());
            p["textAsDefaultForAi"] = json!(true);
        }
        if let Some(pw) = s.password() {
            p["password"] = json!(pw);
        }
        // A box left as it starts ([`opening_crop`]) is not named: a file with editing data then
        // opens on its trim boxes, from its editing layers where it can, as without the dialog.
        if s.crop != s.start_crop {
            p["cropTo"] = json!(s.crop.id());
        }
        // An empty range under Range opens every page.
        if !s.all_pages && !s.pages.is_empty() {
            p["pages"] = json!(format_pages(&s.pages));
        }
        let (mut name, mut file, mut links) = (s.name.as_str(), s.file.held.bytes()?, s.links_on());
        if let Some(path) = other_path {
            // Linked pages make another document than the one a tab converted from the file holds, so with links
            // set, that tab comes to the front only once the file is found to open without them, or not at all.
            let mut asked = p.clone();
            if s.link_pages == Some(true) {
                asked["linkPages"] = json!(true);
            }
            let other = io::read_other(app, path, &asked).and_then(|bytes| {
                let Some(bytes) = bytes else { return Ok(None) };
                let format = pdf_format(path, &bytes).ok_or(NOT_A_PDF)?;
                Ok(Some((check_other(app, s, path, format, &bytes, &p)?, bytes)))
            });
            let settled = matches!(&other, Ok(file) if file.as_ref().is_none_or(|(other, _)| other.links));
            if asked != p && !settled && check_read(path).is_ok() && io::show_open(app, path, &p)? {
                return Ok(());
            }
            let Some((other, bytes)) = other? else { return Ok(()) };
            (links, keeps) = (other.links, keepable && other.plain_pdf);
            (name, file) = (path, bytes);
        }
        if links {
            p["linkPages"] = json!(true);
        }
        let text_as = s.text_as;
        let then = move |app: &mut VectorcraftApp| {
            if keeps {
                keep_text_as(app, text_as);
            }
        };
        if crate::opening::available()
            && let Some(path) = s.path.as_deref()
        {
            if other_path.is_some() {
                p = with_preferred_text_as(app, p);
            }
            crate::opening::start_then(app, path, file, p, s.open_in_background, then);
            return Ok(());
        }
        return io::open_document_then(app, name, (&file).into(), s.path.clone(), &p, Some(Box::new(then))).map(|_| ());
    };
    if r.is_ok() && keeps {
        keep_text_as(app, s.text_as);
    }
    r
}

/// The preview of the page and boxes `s` shows, drawn with `look` ([`page_look`]), or why the page can't be read. The
/// links of a file to place are resolved from the path it was read from, also after `path` names another file. A
/// placed `.ai` or `.ait` file shows no white behind its art.
fn preview_image(
    renderer: &mut vectorcraft_render::Renderer,
    pixels_per_point: f32,
    look: &vectorcraft_render::RenderOptions,
    s: &State,
) -> PagePreview {
    let use_default = s.preview_uses_default();
    let text_as = s.preview_text_as();
    let opts = fileio::LoadOptions {
        crop: s.crop,
        password: s.password(),
        text_as: if use_default { TextAs::Text } else { text_as },
        text_as_default: use_default.then_some(text_as),
        text_as_default_for_ai: use_default,
        ..Default::default()
    };
    let page = s.page().saturating_sub(1);
    let bytes = s.page_bytes(page, &opts)?;
    let doc = if s.place.is_some() {
        vectorcraft_engine::cmd::place::pdf_preview_document(&s.name, &bytes, s.read_path.as_deref(), page, &opts)
    } else {
        fileio::shared_page_document(&bytes, page, &opts).map(|(doc, _)| doc)
    }
    .map_err(|e| e.to_string())?;
    let illustrator_place = s.place.is_some() && fileio::detect(&s.name, &bytes).is_some_and(|format| matches!(format.id, "ai" | "ait"));
    let background = if illustrator_place { None } else { look.background };
    let look = vectorcraft_render::RenderOptions { background, ..look.clone() };
    render_page_preview(renderer, pixels_per_point, &doc, &look).ok_or_else(|| "the document has no artboards".into())
}

/// Goes on to the pages of a PDF whose OK was accepted for unlocking it ([`Next::Pages`]). Called once the accepted OK is
/// reported to the `ui.dialog.confirm` that gave it, so the next request reaches the dialog.
pub(crate) fn turn_to_pages(app: &VectorcraftApp) {
    if let Some(dialogs) = app.dialogs() {
        dialogs.with(|host| host.get_mut::<ImportPdfDialog>().map(ImportPdfDialog::turn_to_pages));
    }
}

/// The host pump: judges the OK the dialog holds (unlocking, opening or placing the file; a refusal keeps the dialog
/// open with the reason) and renders the preview the dialog wants.
pub(crate) fn pump(app: &mut VectorcraftApp, ctx: &egui::Context) {
    // PLAN: wg.A17's `open_held` / `HoldsOk` are not visible; the dialog's own `take_ok` / `answer_ok` through the
    // host stand in for them.
    let Some(dialogs) = app.dialogs() else { return };
    let cancel_batch = dialogs.with(|host| {
        let Some(dialog) = host.get_mut::<ImportPdfDialog>() else { return false };
        dialog.cancel_batch_available = dialog.s.place.is_none() && crate::opening::files_wait(app);
        std::mem::take(&mut dialog.cancel_batch)
    });
    if cancel_batch {
        // A file confirmed earlier may still be read: it opens.
        crate::opening::cancel_unanswered(app);
        dialogs.with(|host| {
            host.cancel_by_id(ctx, dialog_id(KIND));
        });
        return;
    }
    if let Some(held) = dialogs.with(|host| host.get_mut::<ImportPdfDialog>().and_then(ImportPdfDialog::take_ok)) {
        let mut s = held.clone();
        let answer = held.ok_scope(app).run(|| judge(app, &mut s)).map_err(Label::from);
        dialogs.with(|host| {
            if let Some(dialog) = host.get_mut::<ImportPdfDialog>() {
                // Keep the unlocked state only when there are pages to show, even if opening or placing failed.
                if s != held && s.page_count > 0 {
                    dialog.take_unlocked(s);
                }
                dialog.answer_ok(answer);
            }
        });
        ctx.request_repaint();
        return;
    }
    if let Some((revision, preview)) = dialogs.with(|host| host.get_mut::<ImportPdfDialog>().and_then(ImportPdfDialog::take_arrived_preview)) {
        show_preview(app, ctx, revision, preview);
    }
    let wanted = dialogs.with(|host| {
        let dialog = host.get_mut::<ImportPdfDialog>().filter(|dialog| dialog.pending_preview.is_none())?;
        Some((dialog.next_preview(ctx)?, dialog.s.clone()))
    });
    let Some((revision, state)) = wanted else { return };
    let scope = state.shown_scope(app);
    let kept = kept_preview(ctx, &state, revision);
    let draw = preview_job(state, scope, ctx.pixels_per_point());
    if crate::opening::available() {
        let (sender, pending) = mpsc::channel();
        dialogs.with(|host| {
            if let Some(dialog) = host.get_mut::<ImportPdfDialog>() {
                dialog.pending_preview = Some((revision, pending));
            }
        });
        let (job, reply) = (kept.job(), JobReply::new(sender, Some(ctx.clone())));
        app.jobs().spawn("vectorcraft-pdf-preview", Box::new(move || reply.send(job.try_make(draw))));
    } else {
        show_preview(app, ctx, revision, kept.try_draw_slow(draw));
    }
}

/// The job that draws the preview of the page and boxes `state` shows, in `scope`, with the pure black and the color
/// settings in force now.
fn preview_job(state: State, scope: ScopeHandle, pixels_per_point: f32) -> impl FnOnce() -> PagePreview + Send + 'static {
    let (look, cms) = (page_look(), vectorcraft_color::cms::active());
    move || {
        let preview = |renderer: &mut vectorcraft_render::Renderer| preview_image(renderer, pixels_per_point, &look, &state);
        scope.run(|| vectorcraft_color::cms::with_active(cms, || guarded_preview(&state, preview)))
    }
}

/// The picture of the page `s` shows, at the dialog's `revision` of it. Without a CMYK image, for want of memory for its
/// inks, it is made again while the dialog shows it.
fn kept_preview<'a>(ctx: &'a egui::Context, s: &State, revision: Revision) -> KeptPicture<'a> {
    KeptPicture::new(ctx, PREVIEWS, (s.file.token, revision))
}

/// The preview `render` makes for `s` with a renderer of its own. A panic gives the reason Open or Place
/// reports for one.
fn guarded_preview(s: &State, render: impl FnOnce(&mut vectorcraft_render::Renderer) -> PagePreview) -> PagePreview {
    vectorcraft_engine::guard::catch_panic(|| render(&mut vectorcraft_render::Renderer::new())).unwrap_or_else(|msg| {
        let cmd = if s.place.is_some() { "file.place" } else { "document.open" };
        Err(vectorcraft_engine::EngineError::Internal { cmd: cmd.into(), msg }.to_string())
    })
}

/// Hands the dialog the preview of `revision`, which the next frame shows, and what its read told of the file.
fn show_preview(app: &VectorcraftApp, ctx: &egui::Context, revision: Revision, preview: PagePreview) {
    let Some(dialogs) = app.dialogs() else { return };
    dialogs.with(|host| {
        if let Some(dialog) = host.get_mut::<ImportPdfDialog>() {
            // A stopped or panicking job can leave the first read unset. A waiting OK uses the preview's error.
            if let Err(why) = &preview
                && dialog.s.copy_unknown()
            {
                dialog.s.file.read().carries_copy.get_or_insert_with(|| Err(why.clone()));
            }
            dialog.set_preview(revision, preview);
            let before = dialog.s.text_as;
            dialog.s.note_copy();
            if before != dialog.s.text_as {
                let message = format!("{} {}", crate::i18n::colon(tl!("Text")), tl!("Editable"));
                announce(ctx, message, Politeness::Polite);
            }
        }
    });
    ctx.request_repaint();
}

/// Tests for the PDF dialog and the large PDF fixture shared with other dialog tests.
#[cfg(test)]
pub(super) mod tests {
    #[cfg(not(target_arch = "wasm32"))]
    use super::super::text_import::test_support as host;
    use super::*;
    #[cfg(not(target_arch = "wasm32"))]
    use std::sync::atomic::AtomicBool;
    use vectorcraft_engine::Session;

    #[test]
    fn ai_preview_distinguishes_default_and_explicit_outlines() {
        let state = State { place: Some(json!({"link": false})), text_as: TextAs::Outlines, ai_preference: true, ..Default::default() };
        let mut dialog = ImportPdfDialog::new(state, false);
        let implicit = dialog.wanted_preview().unwrap();
        dialog.set_preview(implicit, Err("the page is damaged".into()));
        assert!(dialog.wanted_preview().is_none());
        dialog.s.text_as_picked = true;
        assert_ne!(dialog.wanted_preview(), Some(implicit));
        assert!(dialog.wanted_preview().is_some());
    }

    /// The fields of a locked dialog, which has no page to preview, give no preview.
    #[test]
    fn a_locked_dialog_has_no_preview() {
        let mut dialog = ImportPdfDialog::new(State { locked: true, ..Default::default() }, false);
        let previewed = |dialog: &ImportPdfDialog| dialog.json_fields().unwrap()["previewed"].clone();
        assert_eq!(previewed(&dialog), json!(false));
        dialog.s.locked = false;
        let wanted = dialog.wanted_preview().unwrap();
        assert_eq!(previewed(&dialog), json!(false));
        dialog.set_preview(wanted, Err("the page is damaged".into()));
        assert_eq!(previewed(&dialog), json!(true));
    }

    /// The result of a preview job for a page no longer shown is dropped, and a job that ended without a
    /// result gives a reason.
    #[test]
    fn a_preview_that_arrives_counts_only_for_the_page_shown() {
        let mut dialog = ImportPdfDialog::new(State { page: 1, page_count: 2, ..Default::default() }, false);
        let first = dialog.wanted_preview().unwrap();
        let (sender, pending) = mpsc::channel();
        dialog.pending_preview = Some((first, pending));
        assert!(dialog.take_arrived_preview().is_none() && dialog.pending_preview.is_some(), "the job is still running");
        dialog.s.page = 2;
        sender.send(Err("the page is damaged".into())).unwrap();
        assert!(dialog.take_arrived_preview().is_none() && dialog.pending_preview.is_none(), "page 1 is no longer shown");
        let second = dialog.wanted_preview().unwrap();
        let (sender, pending) = mpsc::channel();
        dialog.pending_preview = Some((second, pending));
        drop(sender);
        assert_eq!(dialog.take_arrived_preview(), Some((second, Err(WORKER_STOPPED.to_string()))));
    }

    /// A successful retry replaces the page's picture and its revision. A failed retry keeps both.
    #[test]
    fn a_picture_made_again_replaces_the_one_shown() {
        let mut dialog = ImportPdfDialog::new(State { page_count: 1, ..Default::default() }, false);
        let page = dialog.wanted_preview().unwrap();
        let picture = |color| Arc::new(egui::ColorImage::filled([2, 2], color));
        dialog.set_preview(page, Ok(picture(egui::Color32::WHITE)));
        let (first, _) = dialog.shown_picture().unwrap();
        let again = picture(egui::Color32::RED);
        let mut retry = |tries, made| {
            dialog.asked = tries;
            let (sender, pending) = mpsc::channel();
            dialog.pending_preview = Some((page, pending));
            sender.send(made).unwrap();
            let (revision, preview) = dialog.take_arrived_preview().expect("the page is still shown");
            dialog.set_preview(revision, preview);
            assert_eq!(dialog.preview, Some((page, Ok(again.clone()))));
            assert_eq!(dialog.made, tries);
            dialog.shown_picture().unwrap()
        };
        let (retried, image) = retry(1, Ok(again.clone()));
        assert_ne!(retried, first);
        assert_eq!(image, again);
        assert_eq!(retry(2, Err("the page is damaged".to_string())), (retried, again.clone()));
        assert_eq!(dialog.preview_error(), None);
    }

    /// A PDF of two pages, the first with a CMYK photo of one `ink` that the import keeps as its JPEG.
    #[cfg(not(target_arch = "wasm32"))]
    fn photo_pdf(ink: [u8; 4]) -> Vec<u8> {
        use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, encode};
        use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with};
        let image = Image::from_u8(16, 16, ChannelLayout::Cmyk, ink.repeat(16 * 16)).unwrap();
        let options = EncodeOptions { jpeg_quality: 100, embed_icc: false, embed_metadata: false, ..Default::default() };
        let jpeg = encode(&image, Format::Jpeg, &options).unwrap();
        // Objects are given as text, so the photo's stream is filled in afterward.
        let (length, filler) = (jpeg.len(), "~".repeat(jpeg.len()));
        let space = "/ColorSpace /DeviceCMYK /BitsPerComponent 8 /Filter /DCTDecode /Decode [1 0 1 0 1 0 1 0]";
        let photo = format!("<< /Type /XObject /Subtype /Image /Width 16 /Height 16 {space} /Length {length} >>\nstream\n{filler}\nendstream");
        let page = PdfPage {
            resources: format!("/XObject << /Im {} 0 R >>", first_extra(2)),
            ..PdfPage::new(100.0, 100.0, "q 50 0 0 50 10 40 cm /Im Do Q")
        };
        let mut file = pdf_with(&[page, PdfPage::new(100.0, 100.0, "")], &[&photo], None);
        let at = file.windows(length).position(|bytes| bytes == filler.as_bytes()).expect("the photo's stream");
        file[at..at + length].copy_from_slice(&jpeg);
        file
    }

    /// Runs each job at once, or drops it while the flag is set, as when no thread starts for it.
    #[cfg(not(target_arch = "wasm32"))]
    struct Stoppable(Arc<AtomicBool>);

    #[cfg(not(target_arch = "wasm32"))]
    impl craft::host::Jobs for Stoppable {
        /// Runs the job immediately when the stop flag is clear.
        fn spawn(&self, _name: &str, job: Box<dyn FnOnce() + Send>) {
            if !self.0.load(Ordering::Relaxed) {
                job();
            }
        }
    }

    /// A page's picture that lacks a CMYK image, for want of memory for its inks, is made again while the dialog shows it,
    /// by a job and without one, also after a job that never ran. It stays once it has the image.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_page_without_an_image_is_made_again() {
        use vectorcraft_doc::cmyk::with_image_room;

        // A plug-in that another test installs or removes would make the picture again.
        let _steady = vectorcraft_plugins::steady::steady_plugins();
        // The picture the dialog has at this hour.
        let shown = |app: &mut VectorcraftApp, jobs: bool, hour: u32| {
            let ctx = app.ui_ctx.clone().unwrap();
            let raw = egui::RawInput { time: Some(f64::from(hour) * 3600.0), ..Default::default() };
            crate::testing::part_frame(app, &ctx, raw, |_, _| {});
            // The second pump takes in what a job made in the first.
            for _ in 0..2 {
                if jobs {
                    crate::opening::tests::with_threads(|| pump(app, &ctx));
                } else {
                    pump(app, &ctx);
                }
            }
            app.dialogs().unwrap().with(|dialogs| {
                let dialog = dialogs.get_mut::<ImportPdfDialog>().unwrap();
                let Some((_, Ok(picture))) = &dialog.preview else { panic!("the page has a picture") };
                picture.clone()
            })
        };
        for (jobs, ink) in [(false, [0, 171, 43, 67]), (true, [0, 169, 37, 61])] {
            let mut app = host::app();
            let stopped = Arc::new(AtomicBool::new(false));
            if jobs {
                crate::testing::background::with_jobs(&mut app, Arc::new(Stoppable(stopped.clone())));
            }
            app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
            let p = json!({"name": "photo.pdf", "dataBase64": vectorcraft_format::base64_encode(&photo_pdf(ink)), "link": false});
            crate::place::run_for_user(&mut app, &p).unwrap();
            let without = with_image_room(1, || {
                let first = shown(&mut app, jobs, 1);
                assert!(Arc::ptr_eq(&shown(&mut app, jobs, 1), &first), "the picture is kept for a while, jobs: {jobs}");
                let again = shown(&mut app, jobs, 2);
                assert!(!Arc::ptr_eq(&again, &first) && again == first, "it is made again without the image, jobs: {jobs}");
                again
            });
            if jobs {
                stopped.store(true, Ordering::Relaxed);
                assert!(Arc::ptr_eq(&shown(&mut app, jobs, 3), &without), "it stays when its job never runs");
                stopped.store(false, Ordering::Relaxed);
            }
            let with = shown(&mut app, jobs, 4);
            assert!(with != without, "it is made again with the image, jobs: {jobs}");
            assert!(Arc::ptr_eq(&shown(&mut app, jobs, 5), &with), "which stays, jobs: {jobs}");
        }
    }

    /// The preview of a page shows pure CMYK black as the canvas does, and its colors as in the color settings in force
    /// when it was asked for.
    #[test]
    fn the_preview_follows_the_black_on_screen() {
        use craft::ui::primitives::textures::{LoadFailure, LoadedPicture, ThumbRender};
        use vectorcraft_testkit::pdf::{PdfPage, pdf};

        use crate::testing::black_on_screen;

        if !crate::testing::in_own_process("dialogs::import_pdf::tests::the_preview_follows_the_black_on_screen") {
            return;
        }
        let page = |name: &str, content: &str| {
            let bytes = pdf(&[PdfPage::new(100.0, 100.0, content)], None);
            let file = DialogFile::new(Held::Bytes(Arc::new(bytes)), ReadOrigin::default());
            State { name: name.into(), file, page_count: 1, ..Default::default() }
        };
        let ask = |state: &State| {
            let draw = preview_job(state.clone(), ScopeHandle::capture(), 1.0);
            ThumbRender::Later(Box::new(move |_| draw().map(|image| LoadedPicture::Image(Arc::unwrap_or_clone(image))).map_err(LoadFailure::Message)))
        };
        let black = page("black.pdf", "0 0 0 1 k 0 0 100 100 re f");
        black_on_screen::assert_followed(|| (black.preview_revision(), ask(&black)));
        let cyan = page("cyan.pdf", "1 0 0 0 k 0 0 100 100 re f");
        black_on_screen::assert_colors_kept(|_| ask(&cyan));
    }

    /// A password set after the preview failed asks for the page again.
    #[test]
    fn another_password_asks_for_the_preview_again() {
        let mut dialog = ImportPdfDialog::new(State { page_count: 2, password: "wrong".into(), ..Default::default() }, false);
        let wanted = dialog.wanted_preview().unwrap();
        dialog.set_preview(wanted, Err("the password is wrong".into()));
        assert_eq!(dialog.preview_error(), Some("the password is wrong"));
        dialog.set_json_field(&egui::Context::default(), "password", json!("right")).unwrap();
        assert!(!dialog.previewed());
        assert_eq!(dialog.preview_error(), None);
    }

    /// Two pages of 100 and 200 by 100 pt, each with a line of type and an image, over
    /// [`crate::placing::MAX_HELD`]. With `one_image`, both pages draw the same one, so that no part of the
    /// file can be left out of a read.
    #[cfg(not(target_arch = "wasm32"))]
    pub(in crate::dialogs) fn large_pdf(one_image: bool, editors_copy: bool) -> Vec<u8> {
        use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with};
        const SIDE: usize = 700;
        let font = first_extra(2);
        let page = |width: f64, image: usize| PdfPage {
            resources: format!("/Font << /F1 {font} 0 R >> /XObject << /Im {image} 0 R >>"),
            entries: if editors_copy {
                "/PieceInfo << /Illustrator << /Private << /AIPDFPrivateData1 7 /NumBlock 1 >> >> >>".into()
            } else {
                String::new()
            },
            ..PdfPage::new(width, 100.0, "q 50 0 0 50 10 40 cm /Im Do Q BT /F1 20 Tf 1 0 0 1 10 10 Tm (AB) Tj ET")
        };
        let length = SIDE * SIDE * 3;
        let image = |fill: &str| {
            let dict = format!(
                "<< /Type /XObject /Subtype /Image /Width {SIDE} /Height {SIDE} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Length {length} >>"
            );
            format!("{dict}\nstream\n{}\nendstream", fill.repeat(length))
        };
        let pages = [page(100.0, font + 1), page(200.0, if one_image { font + 1 } else { font + 2 })];
        let type1 = "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>";
        let mut extra = vec![type1.to_string(), image("a")];
        extra.extend((!one_image).then(|| image("b")));
        let extra: Vec<&str> = extra.iter().map(String::as_str).collect();
        pdf_with(&pages, &extra, None)
    }

    /// An app whose Place asks about the file with `bytes` at `path`, embedded, with the `pdfTextAs` preference
    /// `text_as`. Reading the file by its path fails the test.
    #[cfg(not(target_arch = "wasm32"))]
    fn placing_from_disk(path: &std::path::Path, bytes: &[u8], text_as: &str) -> VectorcraftApp {
        assert!(bytes.len() as u64 > crate::placing::MAX_HELD);
        std::fs::write(path, bytes).unwrap();
        let mut app = host::app();
        app.services.read = Some(Box::new(|_| panic!("the file is left on disk")));
        app.services.open_source = Some(Box::new(|p| fileio::OpenFile::open(std::path::Path::new(p))));
        app.session.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        app.run("prefs.set", json!({"key": "pdfTextAs", "value": text_as})).unwrap();
        crate::place::run_for_user(&mut app, &json!({"path": path.to_string_lossy(), "link": false})).unwrap();
        assert!(host::is_open(&app, KIND));
        app
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn pump_once(app: &mut VectorcraftApp) {
        let ctx = app.ui_ctx.clone().unwrap();
        pump(app, &ctx);
    }

    /// The size of the picture shown, and whether the dialog holds all of the file.
    #[cfg(not(target_arch = "wasm32"))]
    pub(in crate::dialogs) fn shown(app: &VectorcraftApp) -> ([usize; 2], bool) {
        app.dialogs().unwrap().with(|dialogs| {
            let dialog = dialogs.get_mut::<ImportPdfDialog>().unwrap();
            let Some((_, Ok(picture))) = &dialog.preview else { panic!("the page has a picture") };
            let whole = match &dialog.s.file.held {
                Held::Bytes(_) => true,
                Held::OnDisk(file) => file.is_held_whole(),
            };
            (picture.size, whole)
        })
    }

    /// A large PDF to place is read page by page from disk, and whole only when a page has no parts to read.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_large_pdf_to_place_stays_on_disk_while_its_pages_are_shown() {
        let dir = vectorcraft_testkit::TempDir::new("import-pdf-on-disk");
        for one_image in [false, true] {
            let mut app = placing_from_disk(&dir.join("two.pdf"), &large_pdf(one_image, false), "text");
            assert_eq!(host::fields(&app, KIND)["pageCount"], 2);
            pump_once(&mut app);
            let ([width, height], whole) = shown(&app);
            assert_eq!((width, whole), (height, one_image), "page 1, one image: {one_image}");
            host::set(&app, KIND, "page", json!(2));
            pump_once(&mut app);
            let ([width, height], whole) = shown(&app);
            assert!(width > height, "page 2 is wide: {width} by {height}");
            assert_eq!(whole, one_image);
            assert_eq!(host::fields(&app, KIND)["previewed"], true);
            // Another box of the same page needs no other read.
            let read = |app: &VectorcraftApp| {
                let dialogs = app.dialogs().unwrap();
                dialogs.with(|host| host.get_mut::<ImportPdfDialog>().unwrap().s.file.read().page.clone()).expect("a page was read")
            };
            let (page, bytes) = read(&app);
            host::set(&app, KIND, "cropTo", json!("media"));
            pump_once(&mut app);
            assert_eq!(host::fields(&app, KIND)["previewed"], true);
            let again = read(&app);
            assert_eq!((page, again.0), (1, 1));
            assert!(Arc::ptr_eq(&bytes, &again.1), "one image: {one_image}");
            app.services.open_source = Some(Box::new(|_| panic!("confirmation uses the file the dialog holds")));
            host::confirm(&mut app, KIND).unwrap();
            let st = app.session.doc().unwrap();
            let [id] = st.selection.objects[..] else { panic!("one object is placed") };
            assert_eq!(st.doc.node(id).unwrap().geometric_bounds().unwrap().width(), 200.0, "page 2");
        }
    }

    /// Whether a PDF on disk carries an editor's copy of its art is known once a page is read: the Text choice
    /// that the preference started then goes back to Editable, also when OK comes before the first preview.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_large_pdf_with_an_editors_copy_leaves_the_text_preference() {
        use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with};

        let dir = vectorcraft_testkit::TempDir::new("import-pdf-copy-on-disk");
        let type_objects = |app: &VectorcraftApp| {
            let mut n = 0;
            app.session.active().unwrap().doc.walk(|node| n += usize::from(matches!(node.kind, vectorcraft_engine::doc::NodeKind::Text(_))));
            n
        };
        for copy in [false, true] {
            let bytes = large_pdf(false, copy);
            for previewed in [false, true] {
                let mut app = placing_from_disk(&dir.join("two.pdf"), &bytes, "outlines");
                assert_eq!(host::fields(&app, KIND)["textAs"], "outlines", "not known yet");
                if previewed {
                    pump_once(&mut app);
                    let fields = host::fields(&app, KIND);
                    let expected = if copy { "text" } else { "outlines" };
                    assert_eq!((&fields["textAs"], &fields["__pdf"]), (&json!(expected), &json!(!copy)));
                }
                host::confirm(&mut app, KIND).unwrap();
                assert_eq!(type_objects(&app), usize::from(copy), "copy: {copy}, previewed: {previewed}");
                assert_eq!(app.session.prefs.pdf_text_as, "outlines");
            }
            // A choice picked for a file with a copy is not kept in the preference.
            let mut app = placing_from_disk(&dir.join("two.pdf"), &bytes, "text");
            host::set(&app, KIND, "textAs", json!("outlines"));
            host::confirm(&mut app, KIND).unwrap();
            assert_eq!(type_objects(&app), 0, "copy: {copy}");
            assert_eq!(app.session.prefs.pdf_text_as, if copy { "text" } else { "outlines" });
        }

        let original = dir.join("two.pdf");
        let other = dir.join("other.pdf");
        let page = PdfPage {
            resources: format!("/Font << /F1 {} 0 R >>", first_extra(1)),
            ..PdfPage::new(100.0, 100.0, "BT /F1 20 Tf 1 0 0 1 10 10 Tm (AB) Tj ET")
        };
        let small = pdf_with(&[page], &["<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"], None);
        std::fs::write(&other, &small).unwrap();
        let bytes = large_pdf(false, true);
        for changed in [false, true] {
            let mut app = placing_from_disk(&original, &bytes, "text");
            let path = other.to_string_lossy().into_owned();
            app.services.read = Some(Box::new(move |name| {
                assert_eq!(name, path.as_str());
                std::fs::read(name).map_err(|e| e.to_string())
            }));
            host::set(&app, KIND, "textAs", json!("outlines"));
            host::set(&app, KIND, "path", json!(other.to_string_lossy()));
            if changed {
                std::fs::write(&original, b"changed").unwrap();
            }
            assert_eq!(host::fields(&app, KIND)["previewed"], false);
            host::confirm(&mut app, KIND).unwrap();
            assert_eq!(app.session.doc().unwrap().selection.objects.len(), 1);
            assert_eq!(type_objects(&app), 0, "changed: {changed}");
            assert_eq!(app.session.prefs.pdf_text_as, "text", "changed: {changed}");
        }
    }

    /// Where files are read off the UI thread, an OK that needs to know whether the file carries an editor's copy
    /// of its art waits for the preview's read and reads nothing itself.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn ok_waits_for_the_first_read_of_a_large_pdf() {
        let dir = vectorcraft_testkit::TempDir::new("import-pdf-ok-waits");
        let bytes = large_pdf(false, true);
        crate::opening::tests::with_threads(|| {
            for (text_as, waits) in [("outlines", true), ("text", false)] {
                let mut app = placing_from_disk(&dir.join("two.pdf"), &bytes, text_as);
                let jobs = Arc::new(craft::host::InlineJobs);
                app.host = Arc::new(craft::host::Host::builder(app.host.app().clone()).i18n(crate::i18n::shared()).jobs(jobs).build());
                let id = dialog_id(KIND);
                let ctx = app.ui_ctx.clone().unwrap();
                let held = |app: &VectorcraftApp| app.dialogs().unwrap().with(|dialogs| dialogs.held_state(id));
                app.dialogs().unwrap().with(|dialogs| dialogs.confirm_by_id(&ctx, id));
                pump_once(&mut app);
                if waits {
                    assert_eq!(held(&app), Some(HeldOk::Waiting));
                    pump_once(&mut app);
                }
                assert_eq!(held(&app), Some(HeldOk::Accepted), "Text: {text_as}");
                assert_eq!(app.placing.pending.len(), 1);
            }
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn changing_the_page_with_ok_waiting_withdraws_it() {
        use egui::{Event, Modifiers, PointerButton, RawInput, Rect, accesskit::Role, pos2, vec2};

        let dir = vectorcraft_testkit::TempDir::new("import-pdf-ok-withdrawn");
        crate::opening::tests::with_threads(|| {
            let mut app = placing_from_disk(&dir.join("two.pdf"), &large_pdf(false, true), "outlines");
            let jobs = Arc::new(craft::host::InlineJobs);
            app.host = Arc::new(craft::host::Host::builder(app.host.app().clone()).i18n(crate::i18n::shared()).jobs(jobs).build());
            let id = dialog_id(KIND);
            let ctx = app.ui_ctx.clone().unwrap();
            let dialogs = app.dialogs().unwrap();
            dialogs.with(|host| host.confirm_by_id(&ctx, id));
            pump_once(&mut app);
            assert_eq!(dialogs.with(|host| host.held_state(id)), Some(HeldOk::Waiting));

            // Draw the dialog without pumping the preview result while the pointer clicks Next Page.
            let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 600.0));
            let frame = |app: &mut VectorcraftApp, events| {
                let raw = RawInput { events, screen_rect: Some(screen), focused: true, ..Default::default() };
                crate::testing::part_frame(app, &ctx, raw, |_, ui| dialogs.with(|host| host.run(ui)))
            };
            let bounds = (0..12)
                .find_map(|_| {
                    let update = frame(&mut app, vec![]).platform_output.accesskit_update?;
                    update.nodes.iter().find(|(_, node)| node.role() == Role::Button && node.label() == Some("Next Page"))?.1.bounds()
                })
                .expect("the Next Page button");
            let at = pos2(((bounds.x0 + bounds.x1) * 0.5) as f32, ((bounds.y0 + bounds.y1) * 0.5) as f32);
            frame(&mut app, vec![Event::PointerMoved(at)]);
            for pressed in [true, false] {
                frame(&mut app, vec![Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }]);
            }
            assert_eq!(host::fields(&app, KIND)["page"], 2);
            assert_eq!(dialogs.with(|host| host.held_state(id)), None);
            pump_once(&mut app);
            assert!(app.placing.pending.is_empty());
        });
    }

    /// A file that changes on disk while the dialog asks gives that as the preview's reason, and OK refuses it
    /// for that, also when another file that needs a password took its place.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_large_pdf_that_changes_while_the_dialog_asks_is_not_placed() {
        let dir = vectorcraft_testkit::TempDir::new("import-pdf-changed-on-disk");
        let path = dir.join("two.pdf");
        let changed = vectorcraft_doc::source::SourceError::Changed.to_string();
        let page = vectorcraft_testkit::pdf::PdfPage::new(100.0, 100.0, "0 g 0 0 10 10 re f");
        let locked = vectorcraft_testkit::pdf::pdf(&[page], Some("pw"));
        for text_as in ["text", "outlines"] {
            let mut app = placing_from_disk(&path, &large_pdf(false, false), text_as);
            let before = app.session.doc().unwrap().doc.node_count();
            std::fs::write(&path, &locked).unwrap();
            pump_once(&mut app);
            let reason = host::fields(&app, KIND)["previewError"].as_str().unwrap_or_default().to_string();
            assert!(reason.contains(&changed), "{reason}");
            let refused = host::confirm(&mut app, KIND).unwrap_err();
            assert!(refused.contains(&changed), "{refused}");
            assert_eq!(host::fields(&app, KIND)["__locked"], false, "the dialog still asks about the first file");
            assert_eq!(app.session.doc().unwrap().doc.node_count(), before);
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn changing_crop_on_a_shown_page_reports_a_file_change() {
        let dir = vectorcraft_testkit::TempDir::new("import-pdf-cached-page-changed");
        let path = dir.join("two.pdf");
        let mut app = placing_from_disk(&path, &large_pdf(false, false), "text");
        pump_once(&mut app);
        assert!(!shown(&app).1);

        std::fs::write(&path, b"changed").unwrap();
        host::set(&app, KIND, "cropTo", json!("media"));
        pump_once(&mut app);
        let fields = host::fields(&app, KIND);
        assert_eq!(fields["page"], 1);
        assert_eq!(fields["previewError"], vectorcraft_doc::source::SourceError::Changed.to_string());
    }

    #[test]
    fn a_preview_that_panics_gives_the_error_of_the_command() {
        for (place, cmd) in [(None, "document.open"), (Some(json!({})), "file.place")] {
            let why = guarded_preview(&State { place, ..Default::default() }, |_| panic!("the page failed")).unwrap_err();
            assert!(why.contains(cmd) && why.contains("the page failed"), "{why}");
        }
    }

    /// A refused batch does not count as picking what the text becomes.
    #[test]
    fn a_refused_batch_picks_no_text_choice() {
        let mut dialog = ImportPdfDialog::new(State { page_count: 1, ..Default::default() }, false);
        super::super::batch::refused(&mut dialog, &[("textAs", json!("outlines")), ("page", json!("two"))]);
        assert_eq!((dialog.s.text_as, dialog.s.text_as_picked), (TextAs::Text, false));
    }

    /// Links set in the dialog count for the file `path` was set to, also when the pages of the file the
    /// dialog read can't be linked. Without a set value, the file opens as the dialog showed.
    #[test]
    fn links_set_for_another_file_do_not_depend_on_the_file_read() {
        use vectorcraft_testkit::pdf::{PdfPage, pdf};
        let app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        let bytes = Arc::new(pdf(&[PdfPage::new(100.0, 100.0, "0 g 0 0 10 10 re f")], None));
        let links = |link_pages: Option<bool>, linkable: bool| {
            let (path, read_path) = (Some("other.pdf".into()), Some("read.pdf".into()));
            let s = State { path, read_path, link_pages, linkable, all_pages: true, ..Default::default() };
            check_other(&app, &s, "other.pdf", "pdf", &bytes, &json!({})).unwrap()
        };
        for (link_pages, linkable, linked) in [(Some(true), false, true), (None, false, false), (None, true, true), (Some(false), true, false)] {
            assert_eq!(links(link_pages, linkable), OtherFile { links: linked, plain_pdf: true }, "{link_pages:?}, first file linkable: {linkable}");
        }
    }

    #[test]
    fn editable_pdf_with_an_unresolved_attachment_starts_on_crop_box() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        session.execute("shape.rectangle", &json!({"x": 220, "y": 28, "width": 25, "height": 32})).unwrap();
        let doc = &session.active().unwrap().doc;
        let mut bytes = fileio::encode_all(doc, "pdf", &json!({"preserveEditing": true})).unwrap().files.remove(0).1;
        let attachment = bytes.windows(3).position(|w| w == b"/EF").unwrap();
        bytes[attachment..attachment + 3].copy_from_slice(b"/XX");
        let opened = vectorcraft_pdf::open_pdf(&bytes, None).unwrap();
        assert!(opened.has_illustrator_data() && opened.has_editing_file() && opened.editing().is_none());
        assert_eq!(opening_crop(Some(&opened), false), CropTo::Crop);
    }

    #[test]
    fn place_previews_the_selected_editable_ai_artboard() {
        let mut doc = vectorcraft_engine::doc::Document::new(100.0, 100.0);
        doc.artboards.push(vectorcraft_engine::doc::Artboard {
            id: 2,
            name: "Second artboard".into(),
            rect: craft_geom::Rect::new(150.0, 0.0, 250.0, 100.0),
            ..doc.artboards[0].clone()
        });
        doc.artboards[0].color = Some(vectorcraft_color::Color::rgb8(25, 200, 75));
        let mut session = Session::new();
        session.add_document(doc, None);
        for (x, width, color) in [(20, 60, "#e00000"), (170, 100, "#0000e0")] {
            session.execute("shape.rectangle", &json!({"x": x, "y": 20, "width": width, "height": 60})).unwrap();
            session.execute("paint.setFill", &json!({"color": color})).unwrap();
        }
        let doc = &session.active().unwrap().doc;
        let mut renderer = vectorcraft_render::Renderer::new();
        for compatible in [false, true] {
            let bytes = fileio::encode_all(doc, "ai", &json!({"pdfCompatible": compatible})).unwrap().files.remove(0).1;
            let mut state = State {
                place: Some(json!({"link": true})),
                name: "drawing.ai".into(),
                file: DialogFile::new(Held::Bytes(Arc::new(bytes)), ReadOrigin::default()),
                page_count: 2,
                crop: CropTo::Crop,
                ..Default::default()
            };
            for page in [1, 2] {
                state.page = page;
                let preview = preview_image(&mut renderer, 1.0, &page_look(), &state).expect("the artboard has a preview");
                let [width, height] = preview.size;
                let color = preview.pixels[(height / 2) * width + width / 2];
                let (major, minor) = if page == 1 { (color.r(), color.b()) } else { (color.b(), color.r()) };
                assert!(major > 180 && minor < 50 && color.g() < 50, "page {page}, compatibility {compatible}: {color:?}");
                let paper = preview.pixels[5 * width + 5];
                if page == 1 {
                    assert!(paper.r() < 80 && paper.g() > 160 && paper.b() < 90, "colored paper, compatibility {compatible}: {paper:?}");
                } else {
                    assert_eq!(paper.a(), 0, "unfilled Illustrator paper keeps its alpha, compatibility {compatible}: {paper:?}");
                }
            }
            if compatible {
                state.place = None;
                let preview = preview_image(&mut renderer, 1.0, &page_look(), &state).expect("the compatible artboard has an Open preview");
                assert_eq!(preview.pixels[5 * preview.size[0] + 5].a(), 255, "Open keeps the opaque preview backdrop");
            } else {
                state.crop = CropTo::Bounding;
                let preview = preview_image(&mut renderer, 1.0, &page_look(), &state).expect("the art bounds have a preview");
                let [width, height] = preview.size;
                assert!(width > height, "the preview uses the drawing's wide bounds, including its overhang: {width} by {height}");
            }
        }
    }

    /// The preview shows the file the dialog read, so its links are found in that file's folder while `path` names
    /// a file in another folder with a picture of the same name.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn the_preview_finds_links_beside_the_file_read_after_the_path_changes() {
        use vectorcraft_testkit::ai;
        let dir = vectorcraft_testkit::TempDir::new("import-pdf-preview-links");
        let place = "%AI5_BeginPlace\n[0.1 0 0 -0.1 20 80] 0 0 600 300 4 4 0\n(/no/such/folder/photo.png)`\n\
                     %AI26_BeginPlacedObjectPreview\n2 1 8 32 17 \x7f\x10\x10\x60\x7f\x10\x10\x60\n%AI26_EndPlacedObjectPreview\n\
                     ~\n%AI5_EndPlace\n";
        let data = ai::editing_data(200.0, 100.0, &ai::layer("Art", place));
        let bytes = ai::ai(data.as_bytes(), "BT /F1 12 Tf 10 50 Td (Saved without its PDF part) Tj ET");
        let [read, other] = [("read", [230, 0, 0, 255]), ("other", [0, 0, 230, 255])].map(|(folder, color)| {
            let folder = dir.join(folder);
            std::fs::create_dir(&folder).unwrap();
            image::RgbaImage::from_pixel(600, 300, image::Rgba(color)).save(folder.join("photo.png")).unwrap();
            folder.join("poster.ai").to_string_lossy().into_owned()
        });
        let mut state = State {
            place: Some(json!({"link": false})),
            name: read.clone(),
            read_path: Some(read.clone()),
            file: DialogFile::new(Held::Bytes(Arc::new(bytes)), ReadOrigin::default()),
            page_count: 1,
            crop: CropTo::Bounding,
            ..Default::default()
        };
        let mut renderer = vectorcraft_render::Renderer::new();
        for path in [read, other.clone()] {
            state.path = Some(path);
            let preview = preview_image(&mut renderer, 1.0, &page_look(), &state).expect("the art has a preview");
            let [width, height] = preview.size;
            let color = preview.pixels[(height / 2) * width + width / 2];
            assert!(color.r() > 180 && color.g() < 50 && color.b() < 50, "path {:?}: {color:?}", state.path);
        }
        state.read_path = None;
        state.path = Some(other);
        let preview = preview_image(&mut renderer, 1.0, &page_look(), &state).expect("the art has a preview without a read path");
        assert!(
            !preview.pixels.iter().any(|color| color.r() < 50 && color.g() < 50 && color.b() > 180),
            "the preview must not use the blue picture beside the other path"
        );
    }
}
