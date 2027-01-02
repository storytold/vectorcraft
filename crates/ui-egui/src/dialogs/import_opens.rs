//! The import options File › Open asks for before some files open: Import PDF, DXF Import Options,
//! Text Import Options and PSD Import Options. Each dialog has one key, and opening it again replaces
//! the one shown with the file it asks about, so a file that comes while one of them is open waits
//! until it closes. A DWG drawing converted off the UI thread asks after the files that wait here
//! when its conversion ends ([`crate::opening::poll`]).

use std::sync::Arc;

use craft::ui::dialog::DialogId;
use serde_json::Value;
use vectorcraft_doc::source::{self, Source};
use vectorcraft_engine::cmd::fileio::{self, FileBytes, OpenFile};
use vectorcraft_engine::file_access::ScopeHandle;

use super::{dxf_import, host, import_pdf, psd_import, text_import};
use crate::graphics::context_tag;
use crate::{VectorcraftApp, file_asks, io};

/// The dialogs that ask for import options.
const KINDS: [&str; 4] = [import_pdf::KIND, dxf_import::KIND, text_import::KIND, psd_import::KIND];

/// How many full input buffers may wait behind an import options dialog.
const WAITING_MEMORY: usize = 256 << 20;

/// The files File › Open asks import options for.
#[derive(Debug, Default)]
pub(crate) struct ImportOpens {
    /// The files whose dialog waits for another one to close, the next one to ask about first.
    waiting: Vec<Waiting>,
    /// The file that was asked about last.
    asked: Option<Asked>,
}

impl ImportOpens {
    /// Whether no file waits for its dialog.
    pub(crate) fn is_empty(&self) -> bool {
        self.waiting.is_empty()
    }

    fn queued_bytes_fit(&self, bytes: usize, limit: usize) -> bool {
        self.waiting
            .iter()
            .filter_map(|w| match &w.file {
                Held::Bytes(bytes) => Some(bytes.capacity()),
                Held::OnDisk(_) => None,
            })
            .try_fold(bytes, |used, held| used.checked_add(held).filter(|&total| total <= limit))
            .is_some_and(|total| total <= limit)
    }

    /// Drops the files that wait for their dialog and returns the path of each, `None` for one without.
    /// The file the open dialog asks about is left to its answer.
    pub(crate) fn cancel_waiting(&mut self) -> Vec<Option<String>> {
        std::mem::take(&mut self.waiting).into_iter().map(|w| w.path).collect()
    }

    /// How many files wait for their dialog.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.waiting.len()
    }
}

/// A file that waits for its dialog, with what the request to open it came with.
#[derive(Debug)]
struct Waiting {
    name: String,
    file: Held,
    path: Option<String>,
    /// `document.open`'s params.
    params: Value,
    /// The file access the request had.
    scope: ScopeHandle,
    /// Automation asked, as [`file_asks::as_automated`] takes it.
    automated: bool,
    /// Its read stays in the background ([`crate::opening::hide_all`]).
    background: bool,
}

/// What is kept of a file that waits for its dialog, or that an open dialog asks about.
#[derive(Clone, Debug)]
pub(crate) enum Held {
    /// All its bytes.
    Bytes(Arc<Vec<u8>>),
    /// The open file, left on disk.
    OnDisk(Arc<OpenFile>),
}

impl Held {
    /// The file, for a reader that takes parts of it.
    pub(crate) fn source(&self) -> Source<'_> {
        match self {
            Self::Bytes(bytes) => Source::Shared(bytes),
            Self::OnDisk(file) => Source::File(file),
        }
    }

    /// All the bytes of the file. One on disk is read whole.
    pub(super) fn bytes(&self) -> Result<Arc<Vec<u8>>, String> {
        match self.source().whole().map_err(|e| e.to_string())? {
            Source::Shared(bytes) => Ok(Arc::clone(bytes)),
            whole => Ok(Arc::new(whole.head().to_vec())),
        }
    }
}

impl Default for Held {
    fn default() -> Self {
        Self::Bytes(Arc::default())
    }
}

/// The path of a file that was asked about, `None` for one without, and the opening of the dialog that asks.
#[derive(Debug)]
struct Asked {
    path: Option<String>,
    /// The egui context whose dialog host shows the dialog ([`context_tag`]): each host numbers its
    /// openings from the start.
    context: u64,
    dialog: DialogId,
    serial: u64,
}

/// File › Open of the file `name` holding `file` (read from `path`) with `document.open`'s params
/// `p` asks for its import options first (true) when it is a PDF with several pages or a password, a
/// drawing, a text file or a layered PSD file that `p` gives no options for: OK then opens it. While
/// another file's import options are open the file waits its turn ([`open_next`]), and so does a text
/// file while any modal dialog or popup is open; a panel in an icon column's flyout does not count
/// ([`VectorcraftApp::dialog_has_keys`]). A shared file is held without a copy unless its buffer has
/// much spare room at the end ([`FileBytes::to_shared`]).
pub(crate) fn offer<'a>(app: &mut VectorcraftApp, name: &str, file: impl Into<FileBytes<'a>>, path: Option<&str>, p: &Value) -> Result<bool, String> {
    offer_with_limit(app, name, file.into(), path, p, WAITING_MEMORY)
}

fn offer_with_limit(app: &mut VectorcraftApp, name: &str, file: FileBytes<'_>, path: Option<&str>, p: &Value, limit: usize) -> Result<bool, String> {
    let bytes = file.bytes();
    let text = text_import::asks(app, name, bytes, p);
    let at_once = app.import_opens.is_empty() && !asking(app) && !(text && app.dialog_has_keys());
    if at_once && matches!(file, FileBytes::Shared(_)) {
        return Ok(ask(app, name, file, path, p));
    }
    let asks = text
        || import_pdf::asks_to_open(name, file)
        || dxf_import::asks(name, bytes)
        || (!gives_layers(p) && psd_import::asks(Source::Borrowed(bytes)));
    if asks && at_once {
        // Copied here, where a file without the memory for its copy is refused and does not open without its options.
        let shared = file.try_shared(name).map_err(|e| e.to_string())?;
        return Ok(ask(app, name, (&shared).into(), path, p));
    }
    if asks {
        wait_for_bytes(app, name, file, path, p, limit)?;
    }
    Ok(asks)
}

/// The bytes of the file `name` for a dialog to hold, as [`FileBytes::try_shared`] gives them. A shared file without the
/// memory for a smaller copy is held as it is; `None` for a borrowed one.
pub(super) fn held_bytes(name: &str, file: FileBytes<'_>) -> Option<Arc<Vec<u8>>> {
    match (file.try_shared(name), file) {
        (Ok(bytes), _) => Some(bytes),
        (Err(_), FileBytes::Shared(bytes)) => Some(Arc::clone(bytes)),
        (Err(_), FileBytes::Borrowed(_)) => None,
    }
}

/// Check the waiting budget before copying or retaining another full-file buffer. A file whose copy has no
/// room in memory is refused ([`FileBytes::try_shared`]).
fn wait_for_bytes(app: &mut VectorcraftApp, name: &str, file: FileBytes<'_>, path: Option<&str>, p: &Value, limit: usize) -> Result<(), String> {
    let len = file.bytes().len();
    let full = || tl!("Too many file bytes are waiting for import options. Finish an import and open the file again.").to_string();
    if !app.import_opens.queued_bytes_fit(len, limit) {
        return Err(full());
    }
    if file.copies_to_shared() && source::free_memory().is_some() {
        source::need_memory(len as u64).map_err(|e| e.to_string())?;
    }
    let shared = file.try_shared(name).map_err(|e| e.to_string())?;
    if shared.capacity() > len && !app.import_opens.queued_bytes_fit(shared.capacity(), limit) {
        return Err(full());
    }
    wait(app, name, Held::Bytes(shared), path, p);
    Ok(())
}

/// [`offer`] of `file`, opened at `path` and left on disk for its reader ([`fileio::opens_in_parts`]):
/// only a PSD file, a drawing and a text file ask, and not when `p` names an importer to read it. A file
/// without a question is given back.
pub(crate) fn offer_on_disk(app: &mut VectorcraftApp, path: &str, file: OpenFile, p: &Value) -> Option<OpenFile> {
    if p.get("importer").is_some_and(|importer| !importer.is_null()) {
        return Some(file);
    }
    let text = text_import::asks(app, path, file.head(), p);
    if app.import_opens.is_empty() && !asking(app) && !(text && app.dialog_has_keys()) {
        let file = Arc::new(file);
        // The dialog holds the file it asks about.
        return if ask_on_disk(app, path, &file, p) { None } else { Arc::into_inner(file) };
    }
    // A drawing that can't be read has no question once its turn comes, and opening it says why.
    if !text && !dxf_import::is_drawing(path, file.head()) && (gives_layers(p) || !psd_import::asks(Source::File(&file))) {
        return Some(file);
    }
    wait(app, path, Held::OnDisk(Arc::new(file)), Some(path), p);
    None
}

/// Keeps the file `name` with what its request came with until its turn ([`open_next`]).
fn wait(app: &mut VectorcraftApp, name: &str, file: Held, path: Option<&str>, p: &Value) {
    let waiting = Waiting {
        name: name.to_string(),
        file,
        path: path.map(str::to_string),
        params: p.clone(),
        scope: ScopeHandle::capture(),
        automated: app.automation_asked(),
        background: app.opening.queued_in_background,
    };
    app.import_opens.waiting.push(waiting);
}

/// Asks about the next file that waits, once no modal dialog or popup is open (a panel in an icon
/// column's flyout does not count). A file that no longer has a question opens, a failure is
/// reported, and the next one comes.
pub(crate) fn open_next(app: &mut VectorcraftApp) {
    while !app.import_opens.is_empty() && !app.dialog_has_keys() {
        let Waiting { name, file, path, params, scope, automated, background } = app.import_opens.waiting.remove(0);
        let previous = std::mem::replace(&mut app.opening.queued_in_background, background);
        scope.run(|| {
            file_asks::as_automated(app, automated, |app| {
                let asks = match &file {
                    Held::Bytes(bytes) => ask(app, &name, bytes.into(), path.as_deref(), &params),
                    Held::OnDisk(file) => ask_on_disk(app, &name, file, &params),
                };
                if asks {
                    return;
                }
                let opened = match &file {
                    Held::Bytes(bytes) => io::open_document(app, &name, bytes, path, &params),
                    Held::OnDisk(file) => io::open_document_on_disk(app, &name, file, &params),
                };
                if let Err(e) = opened {
                    io::report_open_error(app, &fileio::file_name(&name), &e);
                }
            });
        });
        app.opening.queued_in_background = previous;
    }
}

/// Whether a file read from a path that `same` matches waits for its dialog, or is the one the open
/// dialog asks about.
pub(crate) fn waits_for(app: &VectorcraftApp, same: impl Fn(&str) -> bool) -> bool {
    let asked = asked_now(app).and_then(|a| a.path.as_deref());
    app.import_opens.waiting.iter().filter_map(|w| w.path.as_deref()).chain(asked).any(same)
}

/// The file whose dialog is open.
fn asked_now(app: &VectorcraftApp) -> Option<&Asked> {
    let context = app.ui_ctx.as_ref().map(context_tag);
    let open = |a: &&Asked| context == Some(a.context) && app.dialogs().is_some_and(|d| d.with(|h| h.open_serial(a.dialog)) == Some(a.serial));
    app.import_opens.asked.as_ref().filter(open)
}

/// Whether one of the files asks for its import options now, so that [`waits_for`] tells of each file whether it is
/// still opening.
pub(crate) fn one_asks(app: &VectorcraftApp) -> bool {
    asked_now(app).is_some()
}

/// Whether the open dialog asks about a file read from a path that `same` matches.
pub(crate) fn asks_about(app: &VectorcraftApp, same: impl Fn(&str) -> bool) -> bool {
    asked_now(app).and_then(|a| a.path.as_deref()).is_some_and(same)
}

/// Notes that the dialog opened last asks about the file read from `path`, or about one without a path.
pub(super) fn note_asked(app: &mut VectorcraftApp, path: Option<&str>) {
    let asked = host::top_dialog(app).and_then(|dialog| {
        let serial = app.dialogs()?.with(|h| h.open_serial(dialog))?;
        Some(Asked { path: path.map(str::to_string), context: context_tag(app.ui_ctx.as_ref()?), dialog, serial })
    });
    app.import_opens.asked = asked;
}

/// Opens the import options of the file; false when it has none to ask for.
fn ask(app: &mut VectorcraftApp, name: &str, file: FileBytes<'_>, path: Option<&str>, p: &Value) -> bool {
    let owned = || path.map(str::to_string);
    let asks = import_pdf::offer(app, name, file, owned(), None)
        || dxf_import::offer(app, name, file, owned(), None)
        || text_import::offer_open(app, name, file, owned(), p)
        || (!gives_layers(p) && psd_import::offer(app, name, file, owned(), None));
    if asks {
        note_asked(app, path);
    }
    asks
}

/// [`ask`] about `file`, opened at `path` and left on disk.
fn ask_on_disk(app: &mut VectorcraftApp, path: &str, file: &Arc<OpenFile>, p: &Value) -> bool {
    let asks = dxf_import::offer_on_disk(app, path, file)
        || text_import::offer_open_on_disk(app, path, file, p)
        || (!gives_layers(p) && psd_import::offer_on_disk(app, path, file));
    if asks {
        note_asked(app, Some(path));
    }
    asks
}

/// Whether `p` says how a PSD file's layers come in, which leaves nothing to ask about it.
fn gives_layers(p: &Value) -> bool {
    p.get("layers").is_some()
}

/// Whether one of the dialogs is open.
fn asking(app: &VectorcraftApp) -> bool {
    let Some(dialogs) = app.dialogs() else { return false };
    dialogs.with(|h| h.open_dialogs().iter().any(|open| open.key.as_deref().is_some_and(|key| KINDS.contains(&key))))
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use vectorcraft_testkit::pdf::{PdfPage, pdf};

    use super::super::text_import::test_support as dialog;
    use super::*;

    /// A PDF with a page of each of the `widths`.
    fn pages(widths: &[f64]) -> Vec<u8> {
        let pages: Vec<PdfPage> = widths.iter().map(|w| PdfPage::new(*w, 50.0, "")).collect();
        pdf(&pages, None)
    }

    /// The page hands over `files`, all in one pass.
    fn send(app: &mut VectorcraftApp, files: &[(&str, &[u8])]) {
        let page = crate::services::Inbox::default();
        app.services.page_inbox = Some(page.clone());
        page.lock().unwrap().extend(files.iter().map(|(name, bytes)| ((*name).to_string(), bytes.to_vec())));
        app.drain_inbox();
    }

    fn cancel(app: &mut VectorcraftApp, kind: &str) {
        dialog::cancel(app, kind);
        open_next(app);
    }

    fn confirm(app: &mut VectorcraftApp, kind: &str) {
        dialog::confirm(app, kind).unwrap();
        open_next(app);
    }

    fn widths(app: &VectorcraftApp) -> Vec<Vec<f64>> {
        app.session.documents().iter().map(|st| st.doc.artboards.iter().map(|a| a.rect.width()).collect()).collect()
    }

    #[test]
    fn two_pdfs_the_page_sends_ask_for_their_pages_in_turn() {
        let mut app = dialog::app();
        send(&mut app, &[("one.pdf", &pages(&[100.0, 200.0])), ("two.pdf", &pages(&[300.0, 400.0]))]);
        assert_eq!(dialog::fields(&app, import_pdf::KIND)["name"], "one.pdf", "the second file leaves the first one's dialog open");
        dialog::set(&app, import_pdf::KIND, "allPages", json!(false));
        dialog::set(&app, import_pdf::KIND, "range", json!("2"));
        confirm(&mut app, import_pdf::KIND);
        let fields = dialog::fields(&app, import_pdf::KIND);
        assert_eq!((&fields["name"], &fields["allPages"]), (&json!("two.pdf"), &json!(true)), "the second file asks with its own choices");
        confirm(&mut app, import_pdf::KIND);
        assert_eq!(widths(&app), [vec![200.0], vec![300.0, 400.0]]);
        assert!(app.import_opens.is_empty() && !asking(&app));
    }

    #[test]
    fn queued_import_options_limit_the_bytes_waiting_in_memory() {
        let mut app = dialog::app();
        let first = pages(&[100.0, 200.0]);
        let second = pages(&[300.0, 400.0]);
        let limit = second.len();
        let p = json!({});
        assert!(offer(&mut app, "first.pdf", &first, None, &p).unwrap());
        assert!(offer_with_limit(&mut app, "second.pdf", (&second).into(), None, &p, limit).unwrap());
        assert_eq!(
            offer_with_limit(&mut app, "extra.pdf", (&second).into(), None, &p, limit).unwrap_err(),
            "Too many file bytes are waiting for import options. Finish an import and open the file again.",
        );
        assert_eq!(dialog::fields(&app, import_pdf::KIND)["name"], "first.pdf");
        cancel(&mut app, import_pdf::KIND);
        assert_eq!(dialog::fields(&app, import_pdf::KIND)["name"], "second.pdf");
        assert!(offer_with_limit(&mut app, "retry.pdf", (&second).into(), None, &p, limit).unwrap());
        cancel(&mut app, import_pdf::KIND);
        assert_eq!(dialog::fields(&app, import_pdf::KIND)["name"], "retry.pdf");
        confirm(&mut app, import_pdf::KIND);
        assert_eq!(widths(&app), [vec![300.0, 400.0]]);
    }

    /// Each kind of dialog keeps a second file of its kind until the first one is answered, and a
    /// file without a question opens meanwhile.
    #[test]
    fn a_second_file_asks_after_the_first_one_is_canceled() {
        let files = [
            (import_pdf::KIND, "a.pdf", pages(&[100.0, 200.0])),
            (dxf_import::KIND, "a.dxf", dxf_import::tests::drawing()),
            (psd_import::KIND, "a.psd", psd_import::tests::layered()),
        ];
        for (kind, name, bytes) in &files {
            let mut app = dialog::app();
            send(&mut app, &[(name, bytes), (name, bytes), ("single.pdf", &pages(&[70.0]))]);
            assert_eq!(widths(&app), [[70.0]], "{kind}: the file without a question opens");
            assert_eq!(app.import_opens.len(), 1, "{kind}");
            cancel(&mut app, kind);
            assert!(dialog::is_open(&app, kind), "{kind}: the second file asks");
            confirm(&mut app, kind);
            assert_eq!(app.session.documents().len(), 2, "{kind}: the second file opens");
        }
    }

    /// The dialog that asks about a shared file, and the wait for that dialog, hold the file itself.
    #[test]
    fn a_shared_file_is_held_without_a_copy_until_its_answer() {
        let files = [
            (import_pdf::KIND, "a.pdf", pages(&[100.0, 200.0])),
            (dxf_import::KIND, "a.dxf", dxf_import::tests::drawing()),
            (psd_import::KIND, "a.psd", psd_import::tests::layered()),
            (text_import::KIND, "a.txt", b"one two".to_vec()),
        ];
        for (kind, name, bytes) in files {
            let mut app = dialog::app();
            let bytes = fileio::share_file(bytes);
            assert!(offer(&mut app, name, &bytes, None, &json!({})).unwrap());
            assert!(dialog::is_open(&app, kind));
            assert_eq!(Arc::strong_count(&bytes), 2, "{kind}: the dialog holds the file");
            assert!(offer(&mut app, name, &bytes, None, &json!({})).unwrap());
            assert_eq!(app.import_opens.len(), 1, "{kind}");
            assert_eq!(Arc::strong_count(&bytes), 3, "{kind}: so does the second one, which waits");
        }
    }

    /// Layered PSD files on disk ask in turn, and OK opens from disk. One without a question opens
    /// at once. A file changed during its dialog keeps the dialog. A replacement in the queue
    /// opens neither import options nor a document.
    #[test]
    fn psd_files_left_on_disk_ask_in_turn_and_open_from_there() {
        let dir = vectorcraft_testkit::TempDir::new("import-opens-on-disk");
        let write = |name: &str, bytes: &[u8]| {
            let path = dir.join(name);
            std::fs::write(&path, bytes).unwrap();
            path.to_string_lossy().into_owned()
        };
        let layered = psd_import::tests::sliced(&psd_import::tests::layered());
        let (one, two) = (write("one.psd", &layered), write("two.psd", &layered));
        let three = write("three.psd", &layered);
        let mut app = dialog::app();
        app.services.read = Some(Box::new(|_| panic!("the file is read in parts")));
        app.services.open_source = Some(Box::new(|p| OpenFile::open(std::path::Path::new(p))));
        assert_eq!(io::open_file(&mut app, &one, true).unwrap(), Value::Null);
        assert_eq!(io::open_file(&mut app, &two, false).unwrap(), Value::Null);
        assert_eq!(io::open_file(&mut app, &three, false).unwrap(), Value::Null);
        assert_eq!((app.session.documents().len(), app.import_opens.len()), (0, 2));
        std::fs::rename(&three, dir.join("original-three.psd")).unwrap();
        write("three.psd", b"another file");
        assert_eq!(dialog::fields(&app, psd_import::KIND)["hasSlices"], true);
        confirm(&mut app, psd_import::KIND);
        let doc = &app.session.doc().unwrap().doc;
        assert_eq!((doc.layers.len(), doc.slices.len()), (2, 1));
        assert_eq!(app.session.doc().unwrap().links_from.as_deref(), Some(one.as_str()));

        assert!(dialog::is_open(&app, psd_import::KIND), "the second file asks");
        dialog::set(&app, psd_import::KIND, "convert", json!("flatten"));
        std::fs::write(&two, b"another file").unwrap();
        let changed = vectorcraft_doc::source::SourceError::Changed.to_string();
        assert_eq!(dialog::confirm(&mut app, psd_import::KIND).unwrap_err(), changed);
        assert!(dialog::is_open(&app, psd_import::KIND));
        cancel(&mut app, psd_import::KIND);
        assert!(!dialog::is_open(&app, psd_import::KIND));
        assert_eq!((app.session.documents().len(), app.import_opens.len()), (1, 0));
        let message = crate::dialogs::confirm::MESSAGE;
        assert!(dialog::is_open(&app, message));
        dialog::cancel(&app, message);

        // One RGB pixel without layers.
        let flat = write("flat.psd", b"8BPS\0\x01\0\0\0\0\0\0\0\x03\0\0\0\x01\0\0\0\x01\0\x08\0\x03\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x0a\x14\x1e");
        io::open_file(&mut app, &flat, false).unwrap();
        assert!(!dialog::is_open(&app, psd_import::KIND));
        assert_eq!(app.session.documents().len(), 2);
        assert_eq!(app.session.doc().unwrap().links_from.as_deref(), Some(flat.as_str()));
    }

    /// The reader of a drawing takes it from disk in parts, but File › Open still asks for its options.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_drawing_on_disk_asks_before_it_opens() {
        let folder = vectorcraft_testkit::TempDir::new("drawing-asks");
        let path = folder.join("a.dxf").to_string_lossy().into_owned();
        std::fs::write(&path, dxf_import::tests::drawing()).unwrap();
        assert!(fileio::opens_in_parts(&path, &dxf_import::tests::drawing(), &Value::Null));
        for background in [false, true] {
            let mut app = dialog::app();
            app.services.open_source = Some(Box::new(|path| fileio::OpenFile::open(std::path::Path::new(path))));
            app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
            io::open_file(&mut app, &path, background).unwrap();
            assert!(dialog::is_open(&app, dxf_import::KIND), "in the background: {background}");
            assert_eq!(app.session.documents().len(), 0);
        }
    }

    #[test]
    fn files_of_different_kinds_ask_in_the_order_they_came() {
        let mut app = dialog::app();
        let (drawing, layered) = (dxf_import::tests::drawing(), psd_import::tests::layered());
        send(&mut app, &[("a.pdf", &pages(&[100.0, 200.0])), ("b.txt", b"one two"), ("c.psd", &layered), ("d.dxf", &drawing)]);
        for kind in [import_pdf::KIND, text_import::KIND, psd_import::KIND, dxf_import::KIND] {
            let open: Vec<_> = KINDS.into_iter().filter(|k| dialog::is_open(&app, k)).collect();
            assert_eq!(open, [kind]);
            cancel(&mut app, kind);
        }
        assert!(app.import_opens.is_empty() && !asking(&app));
    }

    /// A file being placed keeps its dialog when another file of its kind opens.
    #[test]
    fn a_file_opened_while_another_is_placed_waits() {
        let mut app = dialog::app();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        let placed = vectorcraft_format::base64_encode(&pages(&[100.0, 200.0]));
        app.run("file.place", json!({"name": "placed.pdf", "dataBase64": placed})).unwrap();
        io::open_bytes(&mut app, "opened.pdf", &pages(&[300.0, 400.0]), None).unwrap();
        assert_eq!(dialog::fields(&app, import_pdf::KIND)["name"], "placed.pdf");
        cancel(&mut app, import_pdf::KIND);
        assert_eq!(dialog::fields(&app, import_pdf::KIND)["name"], "opened.pdf");
    }

    /// Opening a path again while its dialog is open, or while it waits for it, asks once; after
    /// Cancel it asks again.
    #[test]
    fn a_path_opened_again_before_its_answer_asks_once() {
        let mut app = dialog::app();
        let bytes = pages(&[100.0, 200.0]);
        app.services.read = Some(Box::new(move |_: &str| Ok(bytes.clone())));
        for path in ["/art/one.pdf", "/art/one.pdf", "/art/two.pdf", "/art/two.pdf", "/art/one.pdf"] {
            io::open_path(&mut app, path).unwrap();
        }
        assert_eq!(app.import_opens.len(), 1, "only the second path waits");
        cancel(&mut app, import_pdf::KIND);
        assert_eq!(dialog::fields(&app, import_pdf::KIND)["name"], "/art/two.pdf");
        cancel(&mut app, import_pdf::KIND);
        assert!(!asking(&app));
        io::open_path(&mut app, "/art/two.pdf").unwrap();
        assert!(asking(&app), "a canceled file can be opened again");
    }

    /// The dialogs of a new graphics context are numbered from the start, so one of them can have the
    /// number of the dialog that asked about a file before.
    #[test]
    fn a_path_asked_about_in_an_old_graphics_context_can_be_opened_again() {
        let mut app = dialog::app();
        let bytes = pages(&[100.0, 200.0]);
        let placed = vectorcraft_format::base64_encode(&bytes);
        app.services.read = Some(Box::new(move |_: &str| Ok(bytes.clone())));
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        io::open_path(&mut app, "/art/one.pdf").unwrap();
        let shown = |app: &VectorcraftApp| {
            let dialog = host::top_dialog(app).expect("a dialog is open");
            (dialog, app.dialogs().unwrap().with(|h| h.open_serial(dialog)))
        };
        let before = shown(&app);
        app.adopt_context(&crate::testing::ui_context());
        app.run("file.place", json!({"name": "placed.pdf", "dataBase64": placed})).unwrap();
        assert_eq!(shown(&app), before, "the new dialog has the old one's number");
        for _ in 0..2 {
            io::open_path(&mut app, "/art/one.pdf").unwrap();
        }
        assert_eq!(app.import_opens.len(), 1, "the file waits for the place, once");
        cancel(&mut app, import_pdf::KIND);
        assert_eq!(dialog::fields(&app, import_pdf::KIND)["name"], "/art/one.pdf");
        io::open_path(&mut app, "/art/one.pdf").unwrap();
        assert!(app.import_opens.is_empty(), "its dialog is open");
    }

    /// Cancel Opening drops the files that wait and leaves the open dialog to its own answer.
    #[test]
    fn cancel_opening_drops_the_files_that_wait() {
        let mut app = dialog::app();
        let two = pages(&[100.0, 200.0]);
        send(&mut app, &[("a.pdf", &two)]);
        assert!(!crate::menus::enabled(&app, "file.cancelOpen"), "nothing waits behind the first file");
        send(&mut app, &[("b.pdf", &two), ("c.txt", b"one two")]);
        assert!(crate::menus::enabled(&app, "file.cancelOpen"));
        assert_eq!(app.run("file.cancelOpen", json!({})).unwrap()["cancelled"], 2);
        assert!(!crate::menus::enabled(&app, "file.cancelOpen"));
        confirm(&mut app, import_pdf::KIND);
        assert_eq!(widths(&app), [[100.0, 200.0]], "only the first file opens");
        assert!(!asking(&app));
    }

    /// A file whose read goes on in the background keeps doing so after it waited, and the next
    /// file does not take that over.
    #[test]
    fn a_waiting_pdf_keeps_its_background_read() {
        crate::opening::tests::with_threads(|| {
            let mut app = dialog::app();
            let bytes = pages(&[100.0, 200.0]);
            for (path, background) in [("/art/one.pdf", false), ("/art/two.pdf", true), ("/art/three.pdf", false)] {
                app.opening.queued_in_background = background;
                io::open_bytes(&mut app, path, &bytes, Some(path.to_string())).unwrap();
            }
            app.opening.queued_in_background = false;
            cancel(&mut app, import_pdf::KIND);
            confirm(&mut app, import_pdf::KIND);
            confirm(&mut app, import_pdf::KIND);
            let reads: Vec<_> = app.opening.pending.iter().map(|p| (p.path.as_str(), p.hidden)).collect();
            assert_eq!(reads, [("/art/two.pdf", true), ("/art/three.pdf", false)]);
        });
    }
}
