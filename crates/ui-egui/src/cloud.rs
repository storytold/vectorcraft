//! VectorCraft's half of Open and Save against cloud storage.
//!
//! The pages themselves are `craft_ui::cloud`. Every Craft app offers the same ones. What is here
//! is what only VectorCraft can answer. A document is a drawing. These extensions and these
//! content types are what that means, and both come from the engine's own format table
//! ([`vectorcraft_engine::cmd::fileio::FORMATS`]). Bytes become a drawing through the same
//! `document.open` File › Open uses, and go back through the same encoders `document.export` uses.
//! The words are the ones [`crate::i18n`] has.
//!
//! VectorCraft holds no provider credential and speaks no provider protocol. Every call goes to
//! the one service the host configured. That service is where a provider is chosen and where
//! permissions are decided. One storage provider replaces another without a line changing here.
//!
//! Nothing in this file opens a socket either. The transport half is a [`CloudBackend`] the host
//! application supplies (see `apps/vectorcraft/src/cloud.rs`). Every service call blocks. A
//! blocking read of a forty megabyte drawing inside a frame would freeze the window for seconds.
//! So the pages state a [`Job`], the host runs it on a worker thread, and the answer arrives on a
//! channel that [`pump`] drains on a later frame.

use std::collections::HashMap;
use std::sync::Arc;

// Re-exported so a host application, and a test, can name these types without depending on the
// crates they come from.
pub use craft_cloud::{Capability, Entry, EntryKind};
pub use craft_ui::cloud::{
    Account, Busy, CloudApp, CloudBackend, CloudFiles, Conflict, CopyFormat, Destination, DocumentKind, Event, Fault, Folder, Job, Link, Origin,
    Post, Source, UNAVAILABLE, available, browse, can_converse, conflict_modal, destination_name, has_target, link, load_shared, open_entry,
    open_page, origin, parent_of, prefers_cloud, progress, pump, reload_active, save, save_as, save_page, share_button, shares, sign_in, sign_out,
    start, submit, who, work_together,
};
use egui::{Color32, FontFamily, Painter, Rect, Ui};
use serde_json::{Value as Json, json};
use vectorcraft_doc::Document;
use vectorcraft_engine::cmd::fileio::{self, Format};

use crate::VectorcraftApp;

/// Content types VectorCraft opens, matched against the start of what the provider said.
///
/// Read beside the extension because neither is reliable alone. A WebDAV server hands back
/// `application/octet-stream` for a perfectly good `.svg`, and a file exported by a web
/// application often has a correct content type and no extension at all. `image/svg+xml` is the
/// registered type for SVG, compressed or not, and the one a provider that knows the format sends.
///
/// Every entry is the `mime` of a row of [`fileio::FORMATS`] that VectorCraft reads, in that
/// table's order and without repeats. `application/json` is the one readable type left out, and
/// `the_content_types_are_the_readable_half_of_the_format_table` holds this list to exactly that.
/// A native drawing and a native template are JSON, so the table says so, but their own
/// extensions are in [`fileio::OPEN_EXTS`] and a name already offers them. Reading the type too
/// would offer every JSON file in somebody's storage as a drawing, and every one of them would
/// fail to open.
const MIMES: [&str; 23] = [
    "image/svg+xml",
    "application/pdf",
    "image/png",
    "image/jpeg",
    "image/gif",
    "image/webp",
    "image/tiff",
    "image/bmp",
    "image/vnd.dxf",
    "application/postscript",
    "image/emf",
    "image/wmf",
    "application/vnd.hp-hpgl",
    "image/x-tga",
    "image/x-psd",
    "application/x-affinity",
    "image/x-psb",
    "image/x-pcx",
    "image/x-pixar",
    "image/jp2",
    "image/heic",
    "image/jxl",
    "image/x-pict",
];

/// The readable content type this list leaves out, and the reason, in one place so the test and
/// the comment above cannot drift apart.
#[allow(dead_code)] // referenced only from unit tests in this module
const MIME_LEFT_OUT: &str = "application/json";

/// What a VectorCraft document is, as a cloud file list needs to know.
///
/// The extensions are the engine's own [`fileio::OPEN_EXTS`], which is what File › Open reads and
/// what the desktop file picker offers. A second list here would drift from that one.
pub const DRAWING: DocumentKind =
    DocumentKind { extensions: fileio::OPEN_EXTS, mimes: &MIMES, noun: "drawing", default_extension: vectorcraft_format::EXTENSION };

/// The drawing snapshot each save in flight encoded.
///
/// Only VectorCraft knows what a version of a drawing is. The pages hold none of these. A save
/// that lands clears the modified flag for exactly the version that reached the server. An edit
/// made while the bytes were on the wire stays unsaved.
pub type Sent = HashMap<u64, Arc<Document>>;

/// Whether VectorCraft can open this entry.
pub fn opens(entry: &Entry) -> bool {
    craft_ui::cloud::opens(entry, DRAWING)
}

/// A typed name as a drawing file name. Any folder separators are dropped and a missing extension
/// becomes `.vectorcraft`.
pub fn drawing_name(typed: &str) -> String {
    craft_ui::cloud::document_name(typed, DRAWING)
}

/// The whole of the cloud state, for the control channel and for tests.
pub fn status(app: &VectorcraftApp) -> Json {
    craft_ui::cloud::report(app)
}

/// The Save a Copy formats the Share menu offers under the share itself.
///
/// The formats a drawing can become a file of its own as ([`fileio::SAVE_FORMATS`]), which is the
/// set File › Save a Copy offers. Writing a raster image is an export, which is a different
/// gesture with a dialog of its own.
pub fn copies() -> Vec<CopyFormat> {
    fileio::SAVE_FORMATS
        .iter()
        .filter_map(|id| fileio::format(id))
        .map(|f| CopyFormat::new(f.id, format!("{} (.{})…", f.label, f.extensions.first().copied().unwrap_or_default())))
        .collect()
}

/// Where the cloud service is, as the environment names it.
///
/// Read from the environment and compiled in nowhere, because the service is deployment-specific
/// and a desktop binary must not carry one. The host application reads the same list, so the badge
/// names the deployment the worker actually reaches.
pub fn base_url() -> Option<String> {
    ["VECTORCRAFT_CLOUD_URL", "CRAFT_CLOUD_URL"]
        .into_iter()
        .filter_map(|key| std::env::var(key).ok())
        .map(|value| value.trim().trim_end_matches('/').to_owned())
        .find(|value| !value.is_empty())
}

/// The host part of that address, for the account menu's first line.
///
/// Somebody with an account on two deployments needs to know which one a drawing is about to land
/// in.
fn service_host() -> String {
    base_url().map(|value| value.trim_start_matches("https://").trim_start_matches("http://").to_owned()).unwrap_or_default()
}

/// The format a save should be written in, for a destination the provider named.
///
/// The name is the first answer: its extension is what the file claims to be, and it is what the
/// user typed when they typed one. A provider that issued no extension at all still says what the
/// thing is, so the content type is the second. Both cases are common, and a file exported by a
/// web application usually has a correct content type and a bare name.
///
/// A destination this application cannot write is refused by name, with the extensions it can
/// write. Encoding a drawing as `.vectorcraft` under the name `poster.eps` would hand somebody a
/// file nothing opens, and nothing would tell them. A refusal a person can act on is better.
fn format_for(into: Destination<'_>) -> Result<&'static Format, String> {
    let extension = into.extension();
    if !extension.is_empty() {
        return match fileio::format_for_name(into.name) {
            Some(f) if f.write => Ok(f),
            Some(f) => Err(cannot_write(&format!("VectorCraft reads {} files but cannot write one", f.label))),
            None => Err(cannot_write(&format!("VectorCraft does not write a .{extension}"))),
        };
    }
    let mime = into.mime.ok_or_else(|| cannot_write("that name carries no extension"))?;
    let mime = mime.split(';').next().unwrap_or(mime).trim().to_ascii_lowercase();
    // The first writable row with that type. The table's order is the answer a bare name wants:
    // `application/pdf` is a PDF before it is a PDF-compatible `.ai`, and `image/svg+xml` is a
    // plain SVG before it is a compressed one.
    fileio::FORMATS.iter().find(|f| f.write && f.mime == mime).ok_or_else(|| cannot_write(&format!("VectorCraft does not write {mime}")))
}

/// A refusal that says what went wrong and which extensions are available instead.
fn cannot_write(why: &str) -> String {
    let writable: Vec<String> = fileio::export_extensions().iter().map(|e| format!(".{e}")).collect();
    format!("{why}. VectorCraft writes {}", writable.join(", "))
}

impl CloudApp for VectorcraftApp {
    fn cloud(&self) -> &CloudFiles {
        &self.cloud
    }

    fn cloud_mut(&mut self) -> &mut CloudFiles {
        &mut self.cloud
    }

    fn kind(&self) -> DocumentKind {
        DRAWING
    }

    fn active(&self) -> Option<u64> {
        self.session.active().map(|d| d.uid)
    }

    fn title(&self, uid: u64) -> String {
        self.session.documents().iter().find(|d| d.uid == uid).map(|d| d.title()).unwrap_or_default()
    }

    fn open_bytes(&mut self, name: &str, bytes: Vec<u8>) -> Result<Option<u64>, String> {
        // The ordinary open path, with no file on this computer behind it: a cloud drawing holds a
        // provider handle instead of a path, and Save goes back through that handle.
        let answer = crate::io::open_bytes(self, name, &bytes, None)?;
        // A PDF of several pages asks which to take, and a DXF asks about units. Those answer with
        // a dialog rather than a document, and nothing is said about the bytes yet.
        if answer.is_null() {
            return Ok(None);
        }
        Ok(self.session.active().map(|d| d.uid))
    }

    fn encode(&mut self, uid: u64, into: Destination<'_>) -> Result<Vec<u8>, String> {
        let format = format_for(into)?;
        let doc = self.session.documents().iter().find(|d| d.uid == uid).ok_or("no drawing open")?;
        let snapshot = doc.doc.clone();
        // The options this drawing was last saved with, where it is going back out as the format
        // it already is. One opened from the cloud as an SVG keeps its SVG Options; one going out
        // as something else takes that format's own defaults.
        let options = if doc.format == format.id { Json::Object(doc.save_options.clone()) } else { json!({}) };
        // A native file compresses as Use Compression says, as every other save of one does.
        let options = fileio::with_compression_pref(&self.session.prefs, &options);
        let bytes = fileio::encode(&snapshot, format.id, &options).map_err(|e| e.to_string())?;
        self.cloud_sent.insert(uid, snapshot);
        Ok(bytes)
    }

    fn close(&mut self, uid: u64) {
        if let Some(index) = self.session.documents().iter().position(|d| d.uid == uid) {
            self.session.close_document(index);
        }
    }

    fn mark_saved(&mut self, uid: u64) {
        let Some(snapshot) = self.cloud_sent.remove(&uid) else { return };
        if let Some(doc) = self.session.document_mut(uid) {
            doc.mark_saved_as(&snapshot);
        }
    }

    fn drop_pending(&mut self, uid: u64) {
        self.cloud_sent.remove(&uid);
    }

    fn ready_to_save(&mut self) -> bool {
        // A native file keeps the view it was saved with, and the user may have moved it since.
        // The desktop Save does the same before it writes.
        crate::io::remember_view(self);
        true
    }

    fn sharing(&mut self) -> &mut craft_ui::share::ShareDialog {
        &mut self.share
    }

    fn presence(&mut self) -> &mut craft_ui::presence::PresenceBar {
        &mut self.presence
    }

    fn paint_icon(&self, painter: &Painter, rect: Rect, kind: EntryKind, colour: Color32) {
        let icon = if kind == EntryKind::Folder { "dc-folder" } else { "file-plus" };
        crate::icons::paint_with(painter, icon, rect, colour);
    }

    fn open_url(&self, url: &str) {
        // A shared borrow is all a paint call has, and the host's own opener is `FnMut`. So the URL
        // waits in the queue the frame drains on its way out ([`VectorcraftApp::open_queued_urls`]).
        self.queue_url(url);
    }

    fn say(&mut self, text: String) {
        // Something the user has to see: the dialog a failed open already uses. The text arrives
        // translated, because the pages compose their sentences and pass them through `tr`.
        crate::dialogs::confirm::tell(self, &text, "");
    }

    fn toast(&mut self, text: String) {
        // The status bar, which is where this application says what just happened. The line is
        // already in the interface language, so `i18n::msg` leaves it alone when it is drawn.
        self.ui.status = text;
    }

    fn app_name(&self) -> &str {
        "VectorCraft"
    }

    fn tr(&self, text: &str) -> String {
        crate::i18n::t(text).to_owned()
    }

    fn service(&self) -> String {
        service_host()
    }

    fn save_note(&self) -> Option<String> {
        Some(self.tr("A name with no extension is saved as a VectorCraft drawing (.vectorcraft)."))
    }

    fn style(&self, ui: &Ui) -> craft_ui::cloud::CloudStyle {
        // `crate::theme`'s flat token struct was replaced by `Env::of(ui).tokens`'s structured
        // colour tree (`color.surface.*`, `color.ink.*`, ...) in a rework this branch predates and
        // does not reach into here. Plain egui visuals stand in: this page never draws in a
        // shipped build (`available` is always false until a host connects a service), so the
        // exact shade carries no visible risk.
        let v = ui.visuals();
        craft_ui::cloud::CloudStyle {
            surface: v.widgets.noninteractive.bg_fill,
            border: v.widgets.noninteractive.bg_stroke.color,
            text: v.text_color(),
            dim: v.weak_text_color(),
            hover: v.widgets.hovered.bg_fill,
            soft: v.selection.bg_fill,
            family: FontFamily::Proportional,
            bold: crate::theme::semibold(13.0).family,
        }
    }
}

/// Window menu and control channel: open the Share dialog for the active drawing.
pub fn open_share(app: &mut VectorcraftApp) -> Result<Json, String> {
    if !available(app) {
        return Err(UNAVAILABLE.to_owned());
    }
    if !app.share.available() {
        return Err("sharing is not available from this service".to_owned());
    }
    let Some(uid) = app.session.active().map(|d| d.uid) else {
        return Err("no drawing open".to_owned());
    };
    let (id, title) = match origin(app) {
        Some(origin) => (origin.entry.id.clone(), origin.entry.name.clone()),
        None => (String::new(), app.title(uid)),
    };
    app.share.open(id, title);
    app.share_open_epoch = app.share_open_epoch.wrapping_add(1);
    app.sharing_doc_uid = Some(uid);
    app.share_was_open = true;
    Ok(json!({"share": true}))
}

/// Save As for the document Share opened on, not whichever tab is active when the request lands.
pub(crate) fn share_save_as(app: &mut VectorcraftApp, uid: u64, folder: &str, name: &str) -> Result<Json, String> {
    let name = drawing_name(name);
    if name.is_empty() {
        return Err("type a file name".to_owned());
    }
    if !app.session.documents().iter().any(|d| d.uid == uid) {
        return Err("no drawing open".to_owned());
    }
    if app.cloud().busy.is_some() {
        return Err("a cloud transfer is already running".to_owned());
    }
    let bytes = app.encode(uid, Destination::new(&name))?;
    let size = bytes.len();
    let answer = json!({"saving": name.clone(), "folder": folder, "bytes": size});
    let cloud = app.cloud_mut();
    cloud.status = None;
    cloud.busy = Some(Busy::Saving { name: name.clone(), bytes: size });
    submit(app, Job::Create { uid, folder: folder.to_owned(), name, bytes });
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_extensions_are_the_ones_file_open_reads() {
        assert_eq!(DRAWING.extensions, fileio::OPEN_EXTS, "one list of readable extensions, and it is the engine's");
        assert!(DRAWING.extensions.contains(&"svg"), "vector art is SVG before it is anything else");
        assert!(DRAWING.extensions.contains(&vectorcraft_format::EXTENSION));
        assert!(DRAWING.extensions.contains(&vectorcraft_format::LEGACY_EXTENSION), "files from before the rename still open");
    }

    #[test]
    fn the_content_types_are_the_readable_half_of_the_format_table() {
        let mut want: Vec<&str> = Vec::new();
        for f in fileio::FORMATS.iter().filter(|f| f.read) {
            if f.mime != MIME_LEFT_OUT && !want.contains(&f.mime) {
                want.push(f.mime);
            }
        }
        assert_eq!(MIMES.to_vec(), want, "every content type a readable format declares, bar the one named above");
        assert!(MIMES.contains(&"image/svg+xml"), "the registered type for SVG, which is what a provider sends");
        assert!(!MIMES.contains(&MIME_LEFT_OUT), "or every JSON file would be offered as a drawing");
        assert!(fileio::FORMATS.iter().any(|f| f.read && f.mime == MIME_LEFT_OUT), "the type left out is a real readable one");
    }

    #[test]
    fn a_name_decides_the_format_and_a_bare_name_asks_the_content_type() {
        let id = |name: &str, mime: Option<&str>| format_for(Destination { name, mime }).map(|f| f.id);
        assert_eq!(id("Poster.svg", None), Ok("svg"));
        assert_eq!(id("Poster.SVGZ", None), Ok("svgz"), "an extension in any case");
        assert_eq!(id("Poster.vectorcraft", None), Ok("vectorcraft"));
        assert_eq!(id("Poster.drawcraft", None), Ok("vectorcraft"), "the former extension still names the native format");
        assert_eq!(id("Poster.pdf", None), Ok("pdf"));
        // The name wins over the type, because the name is what somebody will double-click.
        assert_eq!(id("Poster.svg", Some("application/pdf")), Ok("svg"));
        // No extension at all, and a type that says what the thing is.
        assert_eq!(id("exported", Some("image/svg+xml")), Ok("svg"));
        assert_eq!(id("exported", Some("image/svg+xml; charset=utf-8")), Ok("svg"), "a type with a parameter on it");
        assert_eq!(id("exported", Some("application/pdf")), Ok("pdf"), "a PDF before a PDF-compatible .ai");
    }

    #[test]
    fn a_destination_this_app_cannot_write_is_refused_by_name() {
        let refused = |name: &str, mime: Option<&str>| format_for(Destination { name, mime }).err().unwrap_or_default();
        // PSB is read and never written.
        let psb = refused("Art.psb", None);
        assert!(psb.contains("cannot write one"), "{psb}");
        assert!(psb.contains(".svg") && psb.contains(".pdf"), "and it names what is available instead: {psb}");
        let unknown = refused("Art.wibble", None);
        assert!(unknown.contains(".wibble"), "{unknown}");
        // A bare name with nothing to go on cannot be guessed at.
        let bare = refused("exported", None);
        assert!(bare.contains("no extension"), "{bare}");
        let foreign = refused("exported", Some("application/octet-stream"));
        assert!(foreign.contains("application/octet-stream"), "{foreign}");
    }

    #[test]
    fn a_typed_name_becomes_a_drawing_name() {
        assert_eq!(drawing_name(" Poster "), "Poster.vectorcraft");
        assert_eq!(drawing_name("Poster.svg"), "Poster.svg");
        assert_eq!(drawing_name("Poster.v2"), "Poster.v2.vectorcraft", "an unknown suffix is part of the name");
        assert_eq!(drawing_name("/a/b/Poster"), "Poster.vectorcraft", "a pasted path cannot become a folder");
        assert_eq!(drawing_name("   "), "");
    }

    #[test]
    fn the_share_menu_offers_the_formats_a_drawing_can_be_saved_as() {
        let copies = copies();
        let ids: Vec<&str> = copies.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, fileio::SAVE_FORMATS, "the same set File › Save a Copy offers, in the same order");
        assert!(copies.iter().all(|c| c.label.contains('.')), "each label names the extension it writes");
    }

    /// F11 (adversarial review, PR 2011): with the real contract wired, a landed `Event::Saved`
    /// clears the dirty flag and records where the drawing now is, and a `Fault::Conflict` opens
    /// the conflict modal instead of being treated as an ordinary refusal. Both are
    /// `craft_ui::cloud::pump`'s own handling of `Event::Saved`; the tests below prove
    /// VectorCraft's `CloudApp` methods (`encode`, `mark_saved`, `drop_pending`) carry it through
    /// correctly, by echoing the `uid` each job names back in the answer.
    ///
    /// `pump` opens the conflict modal only for a document that already has a recorded origin
    /// (`app.cloud().origins`): a conflict on a drawing's very first save, before it has one, has
    /// nothing to show a conflict modal about and is said as an ordinary message instead. So the
    /// conflict test below answers the first save and only then conflicts the second.
    struct MockBackend {
        calls: std::sync::atomic::AtomicUsize,
        conflict_after: usize,
    }

    impl MockBackend {
        /// Every save succeeds.
        fn saved() -> MockBackend {
            MockBackend { calls: std::sync::atomic::AtomicUsize::new(0), conflict_after: usize::MAX }
        }

        /// The first `conflict_after` saves succeed; every one after that conflicts.
        fn conflicts_after(conflict_after: usize) -> MockBackend {
            MockBackend { calls: std::sync::atomic::AtomicUsize::new(0), conflict_after }
        }
    }

    impl CloudBackend for MockBackend {
        fn submit(&self, job: Job, post: Post) {
            match job {
                Job::Account => {
                    post.send(Event::Account(Ok(Account { display: "mock@example.test".into(), capabilities: vec![], provider_linked: true })))
                }
                Job::List(path) => post.send(Event::Listed { path, entries: Ok(vec![]) }),
                Job::Write { uid, .. } | Job::Create { uid, .. } => {
                    let call = self.calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let entry = if call < self.conflict_after { Ok(mock_entry("demo.vectorcraft")) } else { Err(Fault::Conflict) };
                    post.send(Event::Saved { uid, entry });
                }
                _ => {}
            }
        }
    }

    fn mock_entry(name: &str) -> Entry {
        Entry {
            id: "mock-id".into(),
            room: "mock-room".into(),
            name: name.to_owned(),
            path: String::new(),
            kind: EntryKind::File,
            size: Some(0),
            modified: None,
            mime: None,
            etag: Some("1".into()),
            writable: true,
            shared_by: None,
        }
    }

    /// Draws one shape into a fresh document, so there is an edit to be undone by a landed save
    /// and kept by a refused one.
    fn dirty_document(app: &mut VectorcraftApp) -> u64 {
        app.run("file.new", serde_json::json!({})).unwrap();
        app.run("shape.rectangle", serde_json::json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
        let uid = app.session.active().expect("a document is open").uid;
        assert!(app.session.active().unwrap().is_dirty(), "the shape just drawn is unsaved");
        uid
    }

    #[test]
    fn a_landed_save_clears_dirty_and_records_the_origin() {
        let ctx = egui::Context::default();
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
        app.cloud.connect(MockBackend::saved());
        let uid = dirty_document(&mut app);
        save_as(&mut app, "/", "demo").expect("a connected backend with an open drawing accepts the save");
        crate::cloud::pump(&mut app, &ctx);
        assert!(!app.session.active().unwrap().is_dirty(), "a landed save clears the dirty flag");
        assert!(app.cloud().origins.contains_key(&uid), "and records where the drawing now is");
    }

    #[test]
    fn a_conflicted_overwrite_opens_the_conflict_modal_and_keeps_the_edit() {
        let ctx = egui::Context::default();
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
        // The first save lands, giving the drawing the origin a later conflict has to show.
        app.cloud.connect(MockBackend::conflicts_after(1));
        dirty_document(&mut app);
        save_as(&mut app, "/", "demo").expect("a connected backend with an open drawing accepts the save");
        crate::cloud::pump(&mut app, &ctx);
        assert!(app.cloud().conflict.is_none(), "the first save landed; nothing to conflict yet");
        assert!(!app.session.active().unwrap().is_dirty());

        // Edit again, then Save (an overwrite this time, now that the drawing has an origin): the
        // mock refuses with a conflict.
        app.run("shape.rectangle", serde_json::json!({"x": 70, "y": 70, "width": 20, "height": 20})).unwrap();
        assert!(app.session.active().unwrap().is_dirty());
        save(&mut app).expect("a connected backend with a cloud origin accepts the save");
        crate::cloud::pump(&mut app, &ctx);
        assert!(app.cloud().conflict.is_some(), "a conflicted save opens the conflict modal, not an ordinary refusal");
        assert!(app.session.active().unwrap().is_dirty(), "a refused save never clears the dirty flag");
    }
}
