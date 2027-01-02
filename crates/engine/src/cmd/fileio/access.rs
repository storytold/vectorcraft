use super::{EngineError, Result, Session, Value, bad, json};
use vectorcraft_doc::source::SourceError;
use vectorcraft_plugins::import::{self, Mode};

// ---------- the file system (none on the web, where commands take and return bytes) ----------
//
// Every path a command reads or writes goes through these, which check it against the automation
// roots in force ([`crate::file_access`]): a path outside them is an error (`file_stamp` and
// `file_created`: no file), as is any path once roots are in force without its kind of access.

/// `path` checked for reading against the automation roots in force.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn may_read(path: &(impl AsRef<std::path::Path> + ?Sized)) -> Result<()> {
    #[cfg(test)]
    touch(path.as_ref());
    crate::file_access::check_read(path).map_err(EngineError::Other)
}

/// Paths read while [`touched`] runs, on any thread (the SVG importer reads on one of its own).
#[cfg(test)]
static TOUCHED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

#[cfg(test)]
static RECORDING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[cfg(test)]
fn touch(path: &std::path::Path) {
    if RECORDING.load(std::sync::atomic::Ordering::SeqCst) > 0 {
        TOUCHED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(path.to_string_lossy().into_owned());
    }
}

/// Run `f` and list the paths read through this module meanwhile (by any test running then).
#[cfg(test)]
pub(crate) fn touched<T>(f: impl FnOnce() -> T) -> (T, Vec<String>) {
    use std::sync::atomic::Ordering::SeqCst;
    let start = TOUCHED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).len();
    RECORDING.fetch_add(1, SeqCst);
    let out = f();
    RECORDING.fetch_sub(1, SeqCst);
    let seen = TOUCHED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(start..).unwrap_or_default().to_vec();
    (out, seen)
}

/// May a reply to the request being served name `path`, a file or folder the client did not give?
/// Always without roots in force; with them, only inside the read roots ([`crate::file_access::check_read`]).
pub(crate) fn shown(path: &str) -> bool {
    crate::file_access::check_read(path).is_ok()
}

/// `path` as a reply to the request being served names it: whole when [`shown`], else its file name,
/// after the last `/` or `\` whichever platform wrote it (empty for a path that ends in no name, such
/// as `..` or a folder ending in a separator).
pub(crate) fn shown_path(path: &str) -> std::borrow::Cow<'_, str> {
    shown_link(path, None)
}

/// A link's `stored` path as a reply to the request being served names it: whole when the file it
/// names (`resolved`, else `stored` itself) is [`shown`], else its file name as [`shown_path`] gives it.
pub(crate) fn shown_link<'a>(stored: &'a str, resolved: Option<&str>) -> std::borrow::Cow<'a, str> {
    if shown(resolved.unwrap_or(stored)) {
        return std::borrow::Cow::Borrowed(stored);
    }
    let name = stored.rsplit(vectorcraft_doc::links::path_separators(stored)).next().unwrap_or_default();
    std::borrow::Cow::Borrowed(if matches!(name, "." | "..") { "" } else { name })
}

/// What an error names a file or folder outside the read roots by when [`shown_path`] gives no
/// name for it, or gives one that is not valid text.
pub(crate) const UNNAMED: &str = "a file or folder outside the read roots";

/// An error about `path`, a file or folder the client did not give, as the request being served
/// may see it: where the message names `path` ([`naming_in_message`]), it names it as
/// [`shown_path`] does, or as [`UNNAMED`] when that is empty or holds a replacement character. The
/// roots the message names and the reason stay whole. Unchanged when `path` is [`shown`].
pub(crate) fn naming_in_error(e: EngineError, path: &str) -> EngineError {
    if path.is_empty() || shown(path) {
        return e;
    }
    naming_as(e, path, &error_name(path))
}

/// What an error names `path` by when it is outside the read roots: [`shown_path`], or
/// [`UNNAMED`] when that is empty or holds a replacement character.
pub(crate) fn error_name(path: &str) -> String {
    let name = shown_path(path);
    if name.is_empty() || name.contains('\u{FFFD}') { UNNAMED.to_string() } else { name.into_owned() }
}

/// [`naming_in_error`] with `path` named `name`, whether or not it is [`shown`] (a name worked out
/// earlier, for the request that prepared the work).
pub(crate) fn naming_as(e: EngineError, path: &str, name: &str) -> EngineError {
    match e {
        EngineError::Other(msg) => EngineError::Other(naming_in_message(&msg, path, name)),
        EngineError::BadParams { cmd, msg } => EngineError::BadParams { cmd, msg: naming_in_message(&msg, path, name) },
        EngineError::ReadOnlyLocation(msg) => EngineError::ReadOnlyLocation(naming_in_message(&msg, path, name)),
        e => e,
    }
}

/// [`naming_in_error`] for `real`, the real path of an open file that the read check refused
/// ([`crate::file_access::check_read_real`]): the message names it by its file name, or as
/// [`UNNAMED`] when that is not valid text, without looking the path up again.
#[cfg(any(unix, windows))]
pub(crate) fn naming_refused(e: EngineError, real: &std::path::Path) -> EngineError {
    let name = real.file_name().and_then(|n| n.to_str()).unwrap_or(UNNAMED);
    naming_as(e, &real.display().to_string(), name)
}

/// `msg` with `path` given as `name` where it begins a path the message is about: at the start of
/// `msg` (`<path>: <reason>`), after a `: ` (`... outside the write root <root>: <path>`) or after
/// `cannot resolve `, followed by the end, a separator, a `:` or a space. A root the message names
/// stays whole, even one inside `path`.
pub(crate) fn naming_in_message(msg: &str, path: &str, name: &str) -> String {
    const BEFORE: [&str; 2] = [": ", "cannot resolve "];
    let mut out = String::with_capacity(msg.len());
    let mut rest = msg;
    loop {
        if let Some(after) = rest.strip_prefix(path)
            && after.chars().next().is_none_or(|c| matches!(c, '/' | '\\' | ':' | ' '))
        {
            out.push_str(name);
            rest = after;
        }
        let Some((i, len)) = BEFORE.iter().filter_map(|b| rest.find(b).map(|i| (i, b.len()))).min() else { break };
        out.push_str(&rest[..i + len]);
        rest = &rest[i + len..];
    }
    out.push_str(rest);
    out
}

/// The error for a file that would name a JavaScript file the document links outside the read roots.
pub(crate) const SCRIPT_OUTSIDE: &str = "a linked JavaScript file is outside the read roots";

/// `cmd` may write `st`'s document in format `format` (a format id) with options `p` (presets
/// written out): always, unless read roots are in force, the document links a JavaScript file
/// outside them (`svg_scripts`, a relative path taken from the document's folder; a URL is not
/// checked) and the file names it ([`names_linked_scripts`], with the artboards `p` picks counted
/// in `st`'s document): an SVG's `<script>` element, or the native document that a native file, a
/// `.ai` file, an EPS file or a PDF with Preserve Editing carries. The error names no file or folder.
pub fn check_linked_scripts(cmd: &str, format: &str, st: &crate::DocState, p: &Value) -> Result<()> {
    check_scripts_of(cmd, &st.doc, st.path.as_deref(), || names_linked_scripts(cmd, format, p, st.doc.artboards.len()))
}

/// `doc`, saved at `doc_path`, may be written by `cmd` in a file that names its linked JavaScript
/// files when `names` says so: as [`check_linked_scripts`] allows it.
pub(crate) fn check_scripts_of(cmd: &str, doc: &vectorcraft_doc::Document, doc_path: Option<&str>, names: impl FnOnce() -> bool) -> Result<()> {
    if crate::file_access::current().is_none() || !doc.svg_scripts.iter().any(|f| crate::cmd::links::script_hidden(f, doc_path)) || !names() {
        return Ok(());
    }
    Err(bad(cmd, SCRIPT_OUTSIDE))
}

/// Does a file of a document with `artboards` artboards, written in format `format` with options
/// `p`, name the JavaScript files the document links? SVG, SVGZ, native files, native templates,
/// EPS files and the files of an exporter plug-in's format (`plugin.<id>`, whose plug-in is given
/// the native document's JSON) always do. A `.ai` or `.ait` file does unless it is a legacy version 7 `.ai` file or `p`
/// picks only some of the artboards; a PDF does with Preserve Editing on (as its preset, standard and
/// options leave it) unless `p` picks only some of the artboards. Neither a `.ai` file nor a PDF
/// does when `useArtboards` is false in `p` (one page, the bounds of the art). Options the encoder
/// refuses count as naming them.
pub(crate) fn names_linked_scripts(cmd: &str, format: &str, p: &Value, artboards: usize) -> bool {
    use serde::Deserialize;
    let every_artboard = || {
        let pick = if p.is_object() { super::ArtboardPick::deserialize(p).ok() } else { Some(super::ArtboardPick::default()) };
        pick.and_then(|pick| pick.resolve(artboards).ok()).is_none_or(|v| v.is_none_or(|v| v.iter().copied().eq(0..artboards)))
    };
    let art_page = || super::encode::use_artboards(cmd, p).is_ok_and(|u| u == Some(false));
    match format {
        "svg" | "svgz" | "vectorcraft" | "template" | "eps" => true,
        _ if vectorcraft_plugins::export::plugin_id(format).is_some() => true,
        "ai" | "ait" => {
            let legacy = super::format(format).is_some_and(|f| super::legacy_ai::wanted(cmd, f, p).unwrap_or(false));
            !legacy && !(format == "ai" && art_page()) && every_artboard()
        }
        "pdf" => {
            let editing = super::pdf::settings(cmd, p).ok().is_none_or(|s| s.preserve_editing);
            editing && !art_page() && every_artboard()
        }
        _ => false,
    }
}

/// The error for a file that would name a linked image's file outside the read roots.
pub(crate) const IMAGE_OUTSIDE: &str = "a linked image file is outside the read roots";

/// `cmd` may write `d`, the document an output of `st` writes (all of it, or the objects it
/// exports), in format `format` (a format id) with options `p`: always, unless read roots are in
/// force and the file would name a linked image's file outside them (a relative path taken from
/// `st`'s folder; a URL is not checked). In any format but SVG and SVGZ, the file names them when it
/// carries the native document ([`check_native_images`]). An `<image>` names the
/// file with SVG Options › Images set to Link, and with Embed when the document holds no pixels for
/// the image, for the images of the art each file draws (with chosen artboards, the art over each
/// one; hidden layers and objects only with `hiddenLayers`, template layers and the opacity-mask
/// and symbol editing layers never, opacity masks not with SVG Tiny 1.2, and objects with effects
/// SVG has no filters for as the images the file draws of them), of the art the file draws for each
/// placed document, and of the symbols, patterns and brushes that art uses, a placed document's art
/// with the brushes of its own file; with
/// Preserve Editing Capabilities, the native document the file carries names every linked file, the relative paths kept of them
/// and each data set's image. The error names no file or folder.
pub fn check_linked_images(cmd: &str, format: &str, st: &crate::DocState, d: &vectorcraft_doc::Document, p: &Value) -> Result<()> {
    check_images_in(cmd, format, d, crate::cmd::links::LinkBase::of(st), p)
}

/// The live source projection links images and includes visible editing layers.
pub(crate) fn check_svg_source_images(cmd: &str, st: &crate::DocState) -> Result<()> {
    use crate::cmd::links::{LinkBase, svg_names_hidden_image};
    if svg_names_hidden_image(&st.doc, LinkBase::of(st), true, false, false) {
        return Err(bad(cmd, IMAGE_OUTSIDE));
    }
    Ok(())
}

/// [`check_linked_images`] for `d`, a document whose links are looked for from `base` (the
/// objects on the clipboard, looked for from the document they came from).
pub(crate) fn check_images_in(cmd: &str, format: &str, d: &vectorcraft_doc::Document, base: crate::cmd::links::LinkBase, p: &Value) -> Result<()> {
    if crate::file_access::current().is_none() {
        return Ok(());
    }
    if !matches!(format, "svg" | "svgz") {
        return check_native_images(cmd, format, d, base, p);
    }
    // Options that don't read as the encoder's choices count as Link, Preserve Editing, hidden
    // layers kept and SVG 1.1: the encoder refuses them anyway.
    let (link, preserve, hidden, tiny) = match super::svg::options_map(p) {
        Ok(m) => {
            let on = |k: &str| m.get(k).is_some_and(|v| v.as_bool() != Some(false));
            let tiny = m.get("profile").and_then(Value::as_str) == Some("tiny12");
            (m.get("images").is_some_and(|v| v.as_str() != Some("embed")), on("preserveEditing"), on("hiddenLayers"), tiny)
        }
        Err(_) => (true, true, true, false),
    };
    // The opacity-mask and symbol editing layers are never written.
    let d = &*d.without_edit_modes();
    let names = |d: &vectorcraft_doc::Document| crate::cmd::links::svg_names_hidden_image(d, base, link, hidden, tiny);
    // The SVG draws the objects with effects it has no filters for as images of them, as the
    // encoder and the clipboard prepare them. Its flattening of a deep document runs on a deep thread, or is refused.
    let drawing_names = || -> std::result::Result<bool, crate::EngineError> {
        use super::export::HiddenArtwork;
        let written = if hidden { HiddenArtwork::Included } else { HiddenArtwork::Omitted };
        let _written = crate::cmd::rasterfx::WrittenHidden::enter(written);
        let (flat, ..) = crate::cmd::rasterfx::on_deep_stack_refusing(d, || crate::cmd::rasterfx::flatten_pixel_effects_for(d, !tiny))
            .map_err(crate::EngineError::Other)?;
        let d = flat.as_ref().unwrap_or(d);
        Ok(names(d) && super::svg::drawn(d, p).is_none_or(|files| files.iter().any(|f| names(f))))
    };
    if preserve && crate::cmd::links::names_hidden_file(d, base) || names(d) && drawing_names()? {
        return Err(bad(cmd, IMAGE_OUTSIDE));
    }
    Ok(())
}

/// `cmd` may write `d` in format `format` (a format id other than SVG and SVGZ) with options `p`:
/// always, unless read roots are in force, the file carries the native document (a native file or
/// template, an EPS file, a `.ai` or `.ait` file, a PDF with Preserve Editing or an exporter
/// plug-in's file, as
/// [`names_linked_scripts`] counts them with `d`'s artboards) and that document names a file
/// outside them ([`crate::cmd::links::names_hidden_file`]: a linked image or placed file, the
/// relative path kept of one taken from `base`, a data set's image, or stored brushes that can't be
/// read), or the file also holds the art of placed documents ([`copies_art`]) and a linked image in
/// that art lies outside them. The error names no file or folder.
pub(crate) fn check_native_images(
    cmd: &str,
    format: &str,
    d: &vectorcraft_doc::Document,
    base: crate::cmd::links::LinkBase,
    p: &Value,
) -> Result<()> {
    let carried =
        crate::file_access::current().is_some() && !matches!(format, "svg" | "svgz") && names_linked_scripts(cmd, format, p, d.artboards.len());
    if carried && carried_names_hidden_file(format, copies_art(cmd, format, p), d, base) { Err(bad(cmd, IMAGE_OUTSIDE)) } else { Ok(()) }
}

/// Does a file in `format` that carries the native document of `d`, and with `copied` the art of its
/// placed documents too ([`copies_art`]), name a file outside the read roots
/// ([`check_native_images`])?
pub(crate) fn carried_names_hidden_file(format: &str, copied: bool, d: &vectorcraft_doc::Document, base: crate::cmd::links::LinkBase) -> bool {
    use crate::cmd::links::{names_hidden_file, placed_art_names_hidden_image, placed_groups_name_hidden_image};

    let art_names = || {
        // The opacity-mask and symbol editing layers are never written.
        let d = &*d.without_edit_modes();
        match format {
            "vectorcraft" | "template" => placed_groups_name_hidden_image(d, base),
            // A PDF has that copy only when art lies outside its artboards.
            "pdf" => super::pdf::has_pasteboard_art(d) && placed_art_names_hidden_image(d, base),
            _ => placed_art_names_hidden_image(d, base),
        }
    };
    names_hidden_file(d, base) || copied && art_names()
}

/// Can a file in `format` with options `p` that carries the native document
/// ([`names_linked_scripts`]) also hold the art of placed documents with the files of the linked
/// images in it? A native file or template does in a version without placed documents, and a copy of
/// the art for other apps does: a `.ai` or `.ait` file has one unless its `editingData` is off or its
/// form is an older version's, which embeds the images, an EPS file has one with `editableEps`, and a
/// PDF can have one. Options the encoder refuses count as holding it.
pub(crate) fn copies_art(cmd: &str, format: &str, p: &Value) -> bool {
    match format {
        "vectorcraft" | "template" => {
            p.get("version").and_then(Value::as_u64).is_some_and(|version| version < u64::from(vectorcraft_format::PLACED_SINCE))
        }
        "ai" | "ait" => {
            let version = super::format(format).and_then(|f| super::legacy_ai::editing_version(cmd, f, p).ok());
            p.get("editingData").and_then(Value::as_bool) != Some(false) && version.is_none_or(|v| v.number().is_none())
        }
        "eps" => p.get("editableEps").is_some_and(|v| !v.is_null() && v.as_bool() != Some(false)),
        "pdf" => true,
        _ => false,
    }
}

/// `doc` as a file written for the request being served carries it: without an Export for Screens
/// `folder` outside the read roots ([`super::screens::leave_out_unreadable_settings_folder`]). The
/// open document keeps it.
pub(crate) fn with_readable_settings_folder(doc: &vectorcraft_doc::Document) -> std::borrow::Cow<'_, vectorcraft_doc::Document> {
    let settings = super::screens::leave_out_unreadable_settings_folder(doc.export_settings.clone());
    if settings.len() == doc.export_settings.len() {
        return std::borrow::Cow::Borrowed(doc);
    }
    let mut kept = doc.clone();
    kept.export_settings = settings;
    std::borrow::Cow::Owned(kept)
}

/// `doc` as a native file holds it: [`with_readable_settings_folder`], the previews of its placed
/// documents in its color settings ([`crate::cmd::place::document::with_current_previews`]) and, unless
/// the file keeps its linked images whole (`include_linked`), with a preview for each way its objects
/// show a linked image ([`crate::cmd::links::with_previews_apart`]).
pub(super) fn for_native_file(doc: &vectorcraft_doc::Document, include_linked: bool) -> std::borrow::Cow<'_, vectorcraft_doc::Document> {
    use std::borrow::Cow;
    let previews: fn(&vectorcraft_doc::Document) -> Cow<'_, vectorcraft_doc::Document> =
        if include_linked { crate::cmd::place::document::with_current_previews } else { crate::cmd::links::with_previews_apart };
    match with_readable_settings_folder(doc) {
        Cow::Borrowed(doc) => previews(doc),
        Cow::Owned(kept) => {
            let apart = match previews(&kept) {
                Cow::Borrowed(_) => None,
                Cow::Owned(apart) => Some(apart),
            };
            Cow::Owned(apart.unwrap_or(kept))
        }
    }
}

/// `path` checked for writing against the automation roots in force.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn may_write(path: &(impl AsRef<std::path::Path> + ?Sized)) -> Result<()> {
    crate::file_access::check_write(path).map_err(EngineError::Other)
}

/// [`may_write`], and an error when something other than a regular file is at `path` (a folder):
/// the check each file of a set gets before the first of them is written.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn may_write_file(path: &str) -> Result<()> {
    may_write(path)?;
    match std::fs::metadata(path) {
        Ok(m) if !m.is_file() => Err(EngineError::Other(format!("{path}: not a file"))),
        _ => Ok(()),
    }
}

/// The most a file read during a script command holds, the limit an importer reads.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const SCRIPT_OPEN_MAX_BYTES: usize = vectorcraft_plugins::import::MAX_INPUT_BYTES;
/// The error of a file past [`SCRIPT_OPEN_MAX_BYTES`].
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const SCRIPT_OPEN_TOO_LARGE: &str = "file exceeds 128 MiB";

thread_local! {
    static READ_LIMIT: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

pub(crate) const READ_TOO_LARGE: &str = "File exceeds scoped read limit";

pub(crate) fn with_read_limit<T>(max: usize, f: impl FnOnce() -> T) -> T {
    struct Restore(Option<usize>);
    impl Drop for Restore {
        fn drop(&mut self) {
            READ_LIMIT.with(|limit| limit.set(self.0));
        }
    }
    let _restore = Restore(READ_LIMIT.with(|limit| limit.replace(Some(limit.get().map_or(max, |outer| outer.min(max))))));
    f()
}

/// The limit [`with_read_limit`] set on the calling thread, to set on a thread that reads for it.
pub(crate) fn read_limit() -> Option<usize> {
    READ_LIMIT.with(std::cell::Cell::get)
}

/// Sets the limit that [`read_limit`] gives on the calling thread, for the work of an export that another
/// thread does for it.
pub(crate) fn set_read_limit(limit: Option<usize>) {
    READ_LIMIT.with(|current| current.set(limit));
}

#[cfg(all(test, not(target_arch = "wasm32")))]
thread_local! {
    /// The paths [`read_file`] has read on this thread, in order.
    pub(crate) static FILES_READ: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Check a document prefix that already exceeds the FreeHand input limit.
/// ZIP-based CDR needs the directory at the end of the stream. Its local header
/// rules out a FreeHand drawing even if the name ends in .fh11 or .ft11.
pub fn check_document_prefix(name: &str, prefix: &[u8]) -> std::io::Result<()> {
    document_prefix_limit(name, prefix, None).map(drop)
}

/// After the FreeHand probe, an extension-only match may continue up to the
/// eligible plug-in's limit. Templates and libraries do not use plug-ins.
pub fn document_prefix_limit(name: &str, prefix: &[u8], mode: Option<Mode>) -> std::io::Result<Option<usize>> {
    if prefix.starts_with(b"PK\x03\x04") || super::load::detect_prefix(name, prefix).is_none_or(|f| f.id != "freehand") {
        return Ok(None);
    }
    if !vectorcraft_freehand::is_freehand(prefix) && mode.is_some_and(|mode| super::importer::handles_extension(name, mode)) {
        return Ok(Some(import::MAX_INPUT_BYTES));
    }
    Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "the FreeHand file is larger than can be read"))
}

/// The input limit of importer plug-ins, when one lists the extension of `name` and the limit is
/// below `limit`. A file that only the plug-in can read is not read past it.
pub fn importer_probe(name: &str, limit: usize, mode: Option<Mode>) -> Option<usize> {
    (import::MAX_INPUT_BYTES < limit && mode.is_some_and(|mode| super::importer::handles_extension(name, mode))).then_some(import::MAX_INPUT_BYTES)
}

/// The input limit of importer plug-ins, when one lists the extension of `name` and the limit is
/// above `limit`, as it is on 32-bit builds: how far a file past `limit` that isn't a FreeHand
/// drawing ([`document_prefix_limit`]) may be read for the plug-in.
pub fn importer_reach(name: &str, limit: usize, mode: Option<Mode>) -> Option<usize> {
    (import::MAX_INPUT_BYTES > limit && mode.is_some_and(|mode| super::importer::handles_extension(name, mode))).then_some(import::MAX_INPUT_BYTES)
}

/// Whether the document that starts with `prefix`, already past its importer's limit, is one that
/// only the importer can read.
pub fn past_importer_limit(name: &str, prefix: &[u8], mode: Option<Mode>) -> bool {
    if prefix.len() <= import::MAX_INPUT_BYTES || !mode.is_some_and(|mode| super::importer::handles_extension(name, mode)) {
        return false;
    }
    match document_prefix_limit(name, prefix, mode) {
        Ok(Some(max)) => prefix.len() > max,
        // What a ZIP file holds is known only at its end.
        Ok(None) => {
            let text = super::TEXT_DOCUMENT_EXTS.contains(&super::extension(name).as_str());
            !text && !prefix.starts_with(b"PK\x03\x04") && super::load::detect_prefix(name, prefix).is_none()
        }
        Err(_) => false,
    }
}

/// Check a command's inline document before allocating its full decoded size.
/// Stop at the first complete base64 group that could take it over the limit.
pub(crate) fn check_document_data(name: &str, data: &str, limit: usize) -> Result<()> {
    check_document_data_for(name, data, limit, None)
}

/// The start of `data` up to the first complete group that takes it past `limit` bytes, when the
/// data is that long.
fn decode_past(data: &str, limit: usize) -> Result<Option<Vec<u8>>> {
    let groups = limit / 3 + 1;
    if data.len() / 4 < groups {
        return Ok(None);
    }
    let mut symbols = data.bytes().enumerate().filter(|(_, b)| !b.is_ascii_whitespace());
    let Some((last, _)) = symbols.nth(groups * 4 - 1) else { return Ok(None) };
    let prefix = data.get(..=last).and_then(vectorcraft_format::base64_decode);
    prefix.map(Some).ok_or_else(|| EngineError::Other("bad base64".into()))
}

pub(super) fn check_document_data_for(name: &str, data: &str, limit: usize, mode: Option<Mode>) -> Result<()> {
    check_document_data_memory(data, WHOLE_STEP)?;
    if let Some(max) = importer_probe(name, limit, mode)
        && decode_past(data, max)?.is_some_and(|prefix| past_importer_limit(name, &prefix, mode))
    {
        return Err(EngineError::Other(import::too_large().to_string()));
    }
    let Some(prefix) = decode_past(data, limit)? else { return Ok(()) };
    if prefix.len() > limit
        && let Some(max) = document_prefix_limit(name, &prefix, mode).map_err(|e| EngineError::Other(e.to_string()))?
        && vectorcraft_format::base64_decoded_len(data) > max as u64
    {
        return Err(EngineError::Other(import::too_large().to_string()));
    }
    Ok(())
}

/// Read from one open handle. Stop after the first excess byte for FreeHand,
/// otherwise keep the prefix and continue on the same stream.
pub fn read_document_stream(name: &str, stream: impl std::io::Read, limit: usize) -> std::io::Result<Vec<u8>> {
    read_document_stream_for(name, stream, limit, None)
}

/// How much of a file can be read whole before checking free memory.
const WHOLE_STEP: usize = 512 << 20;

fn check_document_data_memory(data: &str, step: usize) -> Result<()> {
    use vectorcraft_doc::source::{free_memory, need_memory};
    if data.len() / 4 * 3 > step && free_memory().is_some() {
        let decoded = vectorcraft_format::base64_decoded_len(data);
        if decoded > step as u64 {
            need_memory(decoded)?;
        }
    }
    Ok(())
}

/// Reads up to `step` bytes before checking memory. Then grows by an eighth of the bytes held,
/// with a minimum of `step / 8` and one byte. Checks the full new capacity while the old one is live.
fn read_rest(mut stream: impl std::io::Read, bytes: &mut Vec<u8>, step: usize) -> std::io::Result<()> {
    use std::io::Read;
    use vectorcraft_doc::source::{SourceError, free_memory, need_memory};
    let full = |e: String| std::io::Error::new(std::io::ErrorKind::OutOfMemory, e);
    // Free memory that can no longer be read during the read is an error too.
    let known = free_memory().is_some();
    loop {
        let read = if bytes.len() < step {
            step - bytes.len()
        } else {
            // A file that ends here needs no more memory.
            let mut next = Vec::new();
            if stream.by_ref().take(1).read_to_end(&mut next)? == 0 {
                return Ok(());
            }
            let more = (bytes.len() / 8).max(step / 8).max(1);
            if bytes.capacity() - bytes.len() < more {
                if known {
                    need_memory((bytes.len() as u64).saturating_add(more as u64)).map_err(|e| full(e.to_string()))?;
                }
                bytes.try_reserve_exact(more).map_err(|_| full(SourceError::Memory.to_string()))?;
            }
            bytes.append(&mut next);
            more - 1
        };
        if stream.by_ref().take(read as u64).read_to_end(bytes)? < read {
            return Ok(());
        }
    }
}

/// Use the same open stream for the probe and any bounded importer continuation.
pub fn read_document_stream_for(name: &str, mut stream: impl std::io::Read, limit: usize, mode: Option<Mode>) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    if let Some(max) = importer_probe(name, limit, mode) {
        stream.by_ref().take(max as u64 + 1).read_to_end(&mut bytes)?;
        if past_importer_limit(name, &bytes, mode) {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, import::too_large().to_string()));
        }
    }
    let left = (limit as u64).saturating_add(1).saturating_sub(bytes.len() as u64);
    read_rest(stream.by_ref().take(left), &mut bytes, WHOLE_STEP)?;
    if bytes.len() > limit {
        let cap = document_prefix_limit(name, &bytes, mode)?;
        if let Some(max) = cap.or_else(|| importer_reach(name, limit, mode)) {
            stream.by_ref().take((max + 1).saturating_sub(bytes.len()) as u64).read_to_end(&mut bytes)?;
            if bytes.len() <= max {
                return Ok(bytes);
            }
            if cap.is_some() || past_importer_limit(name, &bytes, mode) {
                return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, import::too_large().to_string()));
            }
        }
        read_rest(stream, &mut bytes, WHOLE_STEP)?;
    }
    Ok(bytes)
}

#[cfg(target_arch = "wasm32")]
pub(crate) use read_file as read_document_file;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn read_document_file(path: &str) -> Result<Vec<u8>> {
    read_file_with(path, true, None)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn read_file(path: &str) -> Result<Vec<u8>> {
    read_file_with(path, false, None)
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn read_file_with(path: &str, document: bool, mode: Option<Mode>) -> Result<Vec<u8>> {
    use std::io::Read;
    may_read(path)?;
    #[cfg(test)]
    FILES_READ.with(|r| r.borrow_mut().push(path.to_string()));
    // A device or pipe may never end: only a regular file is read to its end.
    if !std::fs::metadata(path).map_err(|e| EngineError::Other(format!("{path}: {e}")))?.is_file() {
        return Err(EngineError::Other(format!("{path}: not a file")));
    }
    // A script command reads at most `SCRIPT_OPEN_MAX_BYTES`, and a scoped limit
    // (`with_read_limit`) at most its own count, whichever is smaller.
    let script = crate::file_access::in_script_command().then_some(SCRIPT_OPEN_MAX_BYTES);
    let scoped = READ_LIMIT.with(std::cell::Cell::get);
    let cap = [script, scoped].into_iter().flatten().min();
    if !document && cap.is_none() {
        return std::fs::read(path).map_err(|e| EngineError::Other(format!("{path}: {e}")));
    }
    let too_large = |bytes: u64| {
        if script.is_some_and(|max| bytes > max as u64) {
            Some(EngineError::Other(format!("{path}: {SCRIPT_OPEN_TOO_LARGE}")))
        } else if scoped.is_some_and(|max| bytes > max as u64) {
            Some(EngineError::Other(READ_TOO_LARGE.into()))
        } else {
            None
        }
    };
    let file = std::fs::File::open(path).map_err(|e| EngineError::Other(format!("{path}: {e}")))?;
    let meta = file.metadata().map_err(|e| EngineError::Other(format!("{path}: {e}")))?;
    if !meta.is_file() {
        return Err(EngineError::Other(format!("{path}: not a file")));
    }
    if let Some(e) = too_large(meta.len()) {
        return Err(e);
    }
    let mut stream = file.take(cap.map_or(u64::MAX, |n| (n as u64).saturating_add(1)));
    // A read that stops before the limits of FreeHand drawings and importers needs no probe for them.
    let limit = super::freehand_input_limit();
    let bytes = if document && cap.is_none_or(|n| n > limit.min(import::MAX_INPUT_BYTES)) {
        read_document_stream_for(path, stream, limit, mode).map_err(|e| EngineError::Other(format!("{path}: {e}")))?
    } else {
        // One more than the file holds, so the read that finds its end doesn't grow the buffer.
        let mut bytes = Vec::new();
        let space = usize::try_from(meta.len()).unwrap_or(usize::MAX).saturating_add(1);
        bytes.try_reserve_exact(space).map_err(|_| EngineError::Other(format!("{path}: {}", vectorcraft_doc::source::SourceError::Memory)))?;
        stream.read_to_end(&mut bytes).map_err(|e| EngineError::Other(format!("{path}: {e}")))?;
        bytes
    };
    match too_large(bytes.len() as u64) {
        Some(e) => Err(e),
        None => Ok(bytes),
    }
}

/// The document file at `path`, opened to be read in parts. `None` when it may not be read, can't be
/// opened or is past the command's read limit. [`read_document_file`] reports those errors.
/// Cancellation or a change detected during the read returns an error directly.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn open_document_file(path: &str) -> Result<Option<super::reader::OpenFile>> {
    use vectorcraft_doc::source::{OpenFile, SourceError};

    // Asked before the first bytes are read, and again of the file that was opened.
    let allowed = may_read(path).is_ok() && std::fs::metadata(path).is_ok_and(|meta| hash_read_allowed(meta.len()));
    if !allowed {
        return Ok(None);
    }
    match OpenFile::open(std::path::Path::new(path)) {
        Ok(file) => Ok(Some(file).filter(|file| hash_read_allowed(file.len()))),
        Err(e @ (SourceError::Cancelled | SourceError::Changed)) => Err(e.into()),
        Err(_) => Ok(None),
    }
}

/// No file: the browser hands the bytes of a file over.
#[cfg(target_arch = "wasm32")]
pub(super) fn open_document_file(_: &str) -> Result<Option<super::reader::OpenFile>> {
    Ok(None)
}

/// The drawing at `path` that an external reference names, opened to be read in parts. `None` when it
/// may not be read or there is no such file. Any other failure to open it, or a change meanwhile, is an error.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn open_xref(path: &str) -> std::result::Result<Option<super::reader::OpenFile>, SourceError> {
    if may_read(path).is_err() {
        return Ok(None);
    }
    if_there(super::reader::OpenFile::open(std::path::Path::new(path)))
}

/// The file `opened`; `None` when it did not open because there is none at its path or it may not be read.
#[cfg(not(target_arch = "wasm32"))]
fn if_there(opened: std::result::Result<super::reader::OpenFile, SourceError>) -> std::result::Result<Option<super::reader::OpenFile>, SourceError> {
    use std::io::ErrorKind::{InvalidInput, NotADirectory, NotFound, PermissionDenied};
    match opened {
        // `InvalidInput` is a folder, a device or a path that can't name a file.
        Err(SourceError::Io(e)) if matches!(e.kind(), NotFound | PermissionDenied | InvalidInput | NotADirectory) => Ok(None),
        opened => opened.map(Some),
    }
}

/// No file: the browser has no folder to find a drawing in.
#[cfg(target_arch = "wasm32")]
pub(super) fn open_xref(_: &str) -> std::result::Result<Option<super::reader::OpenFile>, SourceError> {
    Ok(None)
}

/// Whether a streamed fingerprint fits the active command's read budget.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn hash_read_allowed(size: u64) -> bool {
    let script = crate::file_access::in_script_command().then_some(SCRIPT_OPEN_MAX_BYTES);
    let scoped = READ_LIMIT.with(std::cell::Cell::get);
    [script, scoped].into_iter().flatten().all(|cap| size <= cap as u64)
}

/// The hash of exactly `size` bytes from a permitted regular file.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn hash_file(path: &str, size: u64) -> Option<String> {
    let meta = file_metadata(path)?;
    if meta.len() != size {
        return None;
    }
    hash_file_from_metadata(path, &meta)
}

/// Hash the regular file identified by an earlier metadata read. Check the read limit and
/// confirm the path and open handle still identify that file before accepting the fingerprint.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn hash_file_from_metadata(path: &str, before: &std::fs::Metadata) -> Option<String> {
    let size = before.len();
    if !before.is_file() || !hash_read_allowed(size) {
        return None;
    }
    let file = std::fs::File::open(path).ok()?;
    if !same_hash_source(before, &file.metadata().ok()?) {
        return None;
    }
    let (hash, read) = vectorcraft_doc::links::hash_reader_within(&file, size).ok()?;
    if read != size || !same_hash_source(before, &file.metadata().ok()?) || !same_hash_source(before, &file_metadata(path)?) {
        return None;
    }
    // The metadata names the file itself on Unix alone.
    #[cfg(windows)]
    if vectorcraft_doc::source::open_file_id(&file) != vectorcraft_doc::source::file_id(std::path::Path::new(path)) {
        return None;
    }
    Some(hash)
}

/// Compare the path, open handle and post-read state so an in-progress rewrite cannot become a fingerprint.
#[cfg(not(target_arch = "wasm32"))]
fn same_hash_source(before: &std::fs::Metadata, after: &std::fs::Metadata) -> bool {
    if !after.is_file() || before.len() != after.len() || before.modified().ok() != after.modified().ok() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        (before.dev(), before.ino(), before.ctime(), before.ctime_nsec()) == (after.dev(), after.ino(), after.ctime(), after.ctime_nsec())
    }
    #[cfg(not(unix))]
    {
        before.created().ok() == after.created().ok()
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn hash_file(_: &str, _: u64) -> Option<String> {
    None
}

/// How many bytes [`file_sha256`] and [`same_contents`] hold of a file at a time.
#[cfg(not(target_arch = "wasm32"))]
const COMPARED_AT_ONCE: usize = 1 << 16;

/// Whether the file at `path` can be opened, is still `size` bytes long and is within the command's read
/// limit.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn can_read(path: &str, size: u64) -> bool {
    hash_read_allowed(size) && read_file_head(path, 0).is_ok() && file_stamp(path).is_some_and(|(now, _)| now == size)
}

/// No file: the browser has none on disk.
#[cfg(target_arch = "wasm32")]
pub(crate) fn can_read(_: &str, _: u64) -> bool {
    false
}

/// Whether the open `file` and the one at `path` are still the file whose metadata was `before`.
#[cfg(not(target_arch = "wasm32"))]
fn still_the_file(before: &std::fs::Metadata, file: &std::fs::File, path: &(impl AsRef<std::path::Path> + ?Sized)) -> bool {
    [file.metadata().ok(), file_metadata(path)].iter().flatten().filter(|now| same_hash_source(before, now)).count() == 2
}

/// The SHA-256 of the file at `path`, which is not held whole. `None` when it isn't a regular file, is
/// larger than the command's read limit, changes while it is read or can't be read.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn file_sha256(path: &(impl AsRef<std::path::Path> + ?Sized)) -> Option<[u8; 32]> {
    use sha2::Digest as _;
    use std::io::Read as _;

    may_read(path).ok()?;
    let before = std::fs::metadata(path).ok().filter(std::fs::Metadata::is_file)?;
    let size = before.len();
    if !hash_read_allowed(size) {
        return None;
    }
    let mut file = std::fs::File::open(path).ok()?.take(size.saturating_add(1));
    let mut part = vec![0; COMPARED_AT_ONCE];
    let mut sha = sha2::Sha256::new();
    let mut read = 0;
    loop {
        match file.read(&mut part) {
            Ok(0) => {
                let same = read == size && still_the_file(&before, file.get_ref(), path);
                return same.then(|| sha.finalize().into());
            }
            Ok(n) => {
                sha.update(part.get(..n)?);
                read += n as u64;
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
}

/// No file: the browser has none on disk.
#[cfg(target_arch = "wasm32")]
pub(crate) fn file_sha256(_: &(impl AsRef<std::path::Path> + ?Sized)) -> Option<[u8; 32]> {
    None
}

/// Whether the file at `path` is a regular file with the contents of `held`. Neither is held whole for
/// it. `false` when the file at `path` can't be read or changes meanwhile. An error when `held` can't
/// be read or changed, once a file of its size was found at `path`.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn same_contents(path: &str, held: vectorcraft_doc::source::Source<'_>) -> Result<bool> {
    use std::io::Read as _;
    use vectorcraft_doc::source::SourceError;

    if may_read(path).is_err() {
        return Ok(false);
    }
    let Some(before) = std::fs::metadata(path).ok().filter(|meta| meta.is_file() && meta.len() == held.len()) else { return Ok(false) };
    let Ok(mut file) = std::fs::File::open(path) else { return Ok(false) };
    let mut held_bytes = held.reader(0);
    let (mut there, mut here) = (vec![0; COMPARED_AT_ONCE], vec![0; COMPARED_AT_ONCE]);
    let (mut left, mut same) = (held.len(), true);
    while same && left > 0 {
        let n = usize::try_from(left).unwrap_or(usize::MAX).min(COMPARED_AT_ONCE);
        there.truncate(n);
        here.truncate(n);
        held_bytes.read_exact(&mut here).map_err(SourceError::from)?;
        same = file.read_exact(&mut there).is_ok() && there == here;
        left -= n as u64;
    }
    // Contents compared while `held` was written to are those of neither of its versions.
    held.finish()?;
    Ok(same && still_the_file(&before, &file, path))
}

/// No file: the browser has none on disk.
#[cfg(target_arch = "wasm32")]
pub(crate) fn same_contents(_: &str, _: vectorcraft_doc::source::Source<'_>) -> Result<bool> {
    Ok(false)
}

/// The first `max` bytes of the file at `path` (all of it when it is shorter), in a buffer without spare
/// room. Anything but a regular file (a folder, a pipe, a device) is refused, also through a link.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn read_file_head(path: &str, max: usize) -> Result<Vec<u8>> {
    read_opened_head(path, max, |_| ()).map(|(bytes, ())| bytes)
}

/// [`read_file_head`] with the stamp that the open file had before any of it was read ([`source_stamp`]).
/// By the end of the read, another file can be at the path.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn read_file_head_stamped(path: &str, max: usize) -> Result<(Vec<u8>, Option<crate::SourceStamp>)> {
    read_opened_head(path, max, open_file_stamp)
}

/// [`read_file_head`] with what `opened` gives for the open file before any of it is read.
#[cfg(not(target_arch = "wasm32"))]
fn read_opened_head<T>(path: &str, max: usize, opened: impl FnOnce(&std::fs::File) -> T) -> Result<(Vec<u8>, T)> {
    use std::io::Read;
    may_read(path)?;
    let metadata = std::fs::metadata(path).map_err(|e| EngineError::Other(format!("{path}: {e}")))?;
    if !metadata.is_file() {
        return Err(EngineError::Other(format!("{path}: not a file")));
    }
    // Reading grows the buffer only when the file is longer than its size says.
    let len = usize::try_from(metadata.len()).map_or(max, |len| len.min(max));
    let mut out = vec![];
    out.try_reserve_exact(len).map_err(|_| EngineError::Other(format!("{path}: {}", SourceError::Memory)))?;
    let file = std::fs::File::open(path).map_err(|e| EngineError::Other(format!("{path}: {e}")))?;
    let stamp = opened(&file);
    file.take(max as u64).read_to_end(&mut out).map_err(|e| EngineError::Other(format!("{path}: {e}")))?;
    Ok((out, stamp))
}

/// Writes the file at `path`, which a command's params name, unless a read-only file is there
/// ([`check_writable`]).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn write_file(path: &str, bytes: &[u8]) -> Result<()> {
    let writable = |now: &str| check_writable(path, now);
    write_bytes(path, bytes, || writable(path), writable).map_err(|failed| failed.error)
}

/// What a write that failed left at its path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub(crate) enum Left {
    /// The file as it was, or none where there was none.
    Unchanged,
    /// The new content, whole: only the folder could not be flushed afterwards.
    Written,
    /// A part of the new content or, on Windows, no file where there was one. The error names where the
    /// whole content is kept, and the file as it was.
    Damaged,
}

/// A failed [`write_file_leaving`].
pub(crate) struct WriteFailed {
    pub(crate) left: Left,
    pub(crate) error: EngineError,
}

impl From<EngineError> for WriteFailed {
    fn from(error: EngineError) -> Self {
        WriteFailed { left: Left::Unchanged, error }
    }
}

/// Whether a write may replace the file at the path that it gets. The writer asks right before it does
/// ([`write_checked`]), and an error leaves the file as it is.
pub(crate) type Replaceable<'a> = &'a dyn Fn(&str) -> Result<()>;

/// Writes a file of the app's own folders, with what a failed write left at `path`. It does not look whether
/// the file there is read-only. `replaceable` is for a file that another program can change meanwhile.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn write_file_leaving(path: &str, bytes: &[u8], replaceable: Option<Replaceable<'_>>) -> std::result::Result<(), WriteFailed> {
    write_bytes(path, bytes, || Ok(()), |now| replaceable.map_or(Ok(()), |replaceable| replaceable(now)))
}

/// Writes `bytes` to the file at `path`, with what a failed write left there. `writable` is asked before the
/// write starts, and `replaceable` as [`Replaceable`] is.
#[cfg(not(target_arch = "wasm32"))]
fn write_bytes(
    path: &str,
    bytes: &[u8],
    writable: impl FnOnce() -> Result<()>,
    replaceable: impl Fn(&str) -> Result<()>,
) -> std::result::Result<(), WriteFailed> {
    // Work that stops early for a cancel can leave a truncated result: none of it is written.
    vectorcraft_doc::cancel::check().map_err(EngineError::from)?;
    may_write(path)?;
    writable()?;
    let own = super::own_file::may_replace(path)?;
    #[cfg(test)]
    if let Some(Some(left)) = WRITES_LEAVE.with(|w| w.borrow_mut().pop_front()) {
        let there = match left {
            Left::Unchanged => None,
            Left::Written => Some(bytes),
            Left::Damaged => bytes.get(..bytes.len() / 2),
        };
        if let Some(there) = there {
            std::fs::write(path, there).map_err(|e| write_error(path, e))?;
        }
        return Err(WriteFailed { left, error: EngineError::Other(format!("{path}: the write left {left:?}")) });
    }
    // Never a half-written file: see [`vectorcraft_format::write_atomic`].
    let (mut metadata, copied) = (None, std::cell::Cell::new(None));
    let written = write_checked(
        path,
        (own, &copied),
        |now| own_unchanged(path, now, own).and_then(|()| replaceable(now)),
        |f| {
            std::io::Write::write_all(f, bytes)?;
            if own {
                metadata = f.metadata().ok();
            }
            Ok(())
        },
    );
    if written.as_ref().map_or_else(vectorcraft_format::put_in_place, |()| true)
        && let Some(metadata) = copied.take().or(metadata)
        && own
    {
        super::own_file::replaced(path, &metadata_of_written(metadata, path), <sha2::Sha256 as sha2::Digest>::digest(bytes).into());
    }
    written.map_err(|e| {
        let left = match &e {
            e if vectorcraft_format::put_in_place(e) => Left::Written,
            e if vectorcraft_format::overwrite_cut_short(e) => Left::Damaged,
            _ => Left::Unchanged,
        };
        WriteFailed { left, error: write_error(path, e) }
    })
}

#[cfg(all(test, not(target_arch = "wasm32")))]
thread_local! {
    /// What the next writes of [`write_file_leaving`] on this thread fail with, one entry a write.
    /// `None` writes as usual.
    pub(crate) static WRITES_LEAVE: std::cell::RefCell<std::collections::VecDeque<Option<Left>>> = const { std::cell::RefCell::new(std::collections::VecDeque::new()) };
    /// The folders of files written on this thread don't answer [`folder_flushed`].
    pub(crate) static FOLDERS_SILENT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Flushes the folder of the file just written at `path`. A write is not held up by a folder that
/// does not answer in time ([`vectorcraft_format::sync_parent`]); here that is an error.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn folder_flushed(path: &str) -> Result<()> {
    let flushed = vectorcraft_format::parent_flushed(std::path::Path::new(path)).map_err(|e| write_error(path, e))?;
    #[cfg(test)]
    let flushed = flushed && !FOLDERS_SILENT.get();
    if !flushed {
        return Err(EngineError::Other(format!("{path}: The file was written. Its folder could not be flushed: it did not answer in time")));
    }
    Ok(())
}

/// Commit an engine export with replacement checks. A name taken during encoding is returned
/// to the caller for confirmation; an approved existing destination may be replaced, unless it has
/// come to lead to a file in `lossy` (a [`super::lossy_source`] and the command) since the command
/// checked its files.
pub(crate) fn write_export_file(
    path: &str,
    bytes: &[u8],
    check: Option<&super::ReplaceCheck>,
    lossy: Option<(&super::LossySource, &str)>,
) -> Result<bool> {
    let write_file = |path: &str, bytes: &[u8]| {
        if let Some((source, cmd)) = lossy {
            super::check_files_not_lossy_overwrite(source, [path], cmd)?;
        }
        write_file(path, bytes)
    };
    let Some(check) = check else {
        write_file(path, bytes)?;
        return Ok(true);
    };
    #[cfg(not(target_arch = "wasm32"))]
    {
        may_write(path)?;
        match write_new_file_with(path, |f| std::io::Write::write_all(f, bytes)) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                if check(path) {
                    return Ok(false);
                }
                write_file(path, bytes)?;
                Ok(true)
            }
            Err(error) => Err(write_error(path, error)),
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        if check(path) {
            return Ok(false);
        }
        write_file(path, bytes)?;
        Ok(true)
    }
}

/// [`vectorcraft_format::write_atomic_with`] for `path`, which [`may_write`] allowed. While writes
/// are checked ([`crate::file_access::writes_checked`]), the folder that receives the file is
/// checked again as it is opened, and the file goes into that open folder
/// ([`vectorcraft_format::write_atomic_checked`]): a folder on the path that is replaced after the
/// check does not redirect the write. A file put in place is given to the thread's write record
/// ([`crate::file_access::with_write_record`]). A name noted as free ([`super::expect_new`]) is only
/// created: a file there by now is kept, and the write after that refusal replaces it, unless the
/// caller asks about the file first ([`super::asking_if_taken`]). `replaceable` is asked just before
/// the writer replaces the file, for `path` and for the file's path in the opened folder, which can
/// have moved since. A folder that moved to a path that is not UTF-8 text gets no file. While writes
/// are not checked `replaceable` is asked for `path` only. `own` says that `path` leads or led to the
/// document's own file ([`super::own_file::may_replace`]). `copied` gets the metadata of the file when the
/// content was copied into it.
#[cfg(not(target_arch = "wasm32"))]
fn write_checked(
    path: &str,
    (own, copied): (bool, &std::cell::Cell<Option<std::fs::Metadata>>),
    replaceable: impl Fn(&str) -> Result<()>,
    fill: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>,
) -> std::io::Result<()> {
    if super::expects_new(path) {
        return create_checked(path, |f| fill(f).and_then(|()| replaceable(path).map_err(std::io::Error::other))).map_err(|e| {
            if !vectorcraft_format::name_taken(&e) {
                return e;
            }
            super::new_names::refuse_taken(path);
            std::io::Error::new(e.kind(), super::new_names::NAME_TAKEN)
        });
    }
    let (named, path) = (path, std::path::Path::new(path));
    let committed = std::cell::RefCell::new(None::<std::path::PathBuf>);
    let check = || {
        // The folder can be back at `path` after a move, which `committed` does not tell.
        let opened = committed.borrow().clone();
        let asked = replaceable(named).and_then(|()| match opened.as_deref().filter(|opened| *opened != path) {
            None => Ok(()),
            Some(opened) => match opened.to_str() {
                Some(opened) => replaceable(opened),
                None if leads_to(named, opened) => Ok(()),
                None => Err(EngineError::Other("the folder moved while the file was written".into())),
            },
        });
        asked.map_err(std::io::Error::other)
    };
    let before_replace = super::own_file::BeforeReplace { check, own, copied };
    let written = if !crate::file_access::writes_checked() {
        vectorcraft_format::write_atomic_with_check(path, fill, before_replace)
    } else {
        let allowed = |opened: &std::path::Path| {
            *committed.borrow_mut() = Some(opened.to_path_buf());
            // On Unix `opened` is the open folder's real path with the file's name: compared as it is,
            // without looking the folder up again. Elsewhere it is `path` itself.
            #[cfg(unix)]
            let checked = crate::file_access::check_write_real(opened);
            #[cfg(not(unix))]
            let checked = crate::file_access::check_write_unrecorded(opened);
            checked.map_err(std::io::Error::other)
        };
        vectorcraft_format::write_atomic_checked_with(path, fill, allowed, before_replace)
    };
    note_in_place(committed.into_inner().as_deref().unwrap_or(path), &written);
    written
}

/// Whether `path`, with its links followed, is `real`, or would be once a file is there. A path that may
/// not be written is not.
#[cfg(not(target_arch = "wasm32"))]
fn leads_to(path: &str, real: &std::path::Path) -> bool {
    if crate::file_access::check_write_unrecorded(path).is_err() {
        return false;
    }
    // A name alone has no folder to follow.
    let Ok(path) = std::path::absolute(path) else { return false };
    let followed = path.canonicalize().or_else(|_| {
        let (folder, name) = path.parent().zip(path.file_name()).ok_or(std::io::ErrorKind::NotFound)?;
        Ok::<_, std::io::Error>(folder.canonicalize()?.join(name))
    });
    followed.is_ok_and(|followed| followed == real)
}

/// Gives `path`, where a write put its file (the path its last check was given, when writes are
/// checked), to the thread's write record ([`crate::file_access::with_write_record`]) when the write
/// that ended with `written` put the file in place, also when only flushing its folder failed
/// afterwards ([`vectorcraft_format::put_in_place`]). A write that failed while it overwrote the file
/// ([`vectorcraft_format::overwrite_cut_short`]) is not given to the record, but the contents noted
/// for the file are forgotten.
#[cfg(not(target_arch = "wasm32"))]
fn note_in_place(path: &std::path::Path, written: &std::io::Result<()>) {
    if written.as_ref().map_or_else(vectorcraft_format::put_in_place, |()| true) {
        crate::file_access::note_written(path);
    } else if written.as_ref().is_err_and(vectorcraft_format::overwrite_cut_short) {
        crate::file_access::forget_overwritten(path);
    }
}

/// An own file (`own`) at `path`, which is at `now`, is compared again with the version that the write may
/// replace ([`super::own_file::unchanged_at`]).
#[cfg(not(target_arch = "wasm32"))]
fn own_unchanged(path: &str, now: &str, own: bool) -> Result<()> {
    if own { super::own_file::unchanged_at(path, now) } else { Ok(()) }
}

/// Preserves cancellation, changed-file and read-only file errors. Other errors include the path and
/// reason.
#[cfg(not(target_arch = "wasm32"))]
fn write_error(path: &str, error: std::io::Error) -> EngineError {
    if error.get_ref().is_some_and(|e| e.is::<vectorcraft_doc::cancel::Cancelled>()) {
        return EngineError::Cancelled;
    }
    match error.get_ref().and_then(|e| e.downcast_ref::<EngineError>()) {
        Some(EngineError::ChangedOnDisk) => EngineError::ChangedOnDisk,
        // [`refuse_read_only`]'s message has the path.
        Some(EngineError::ReadOnlyLocation(why)) => EngineError::ReadOnlyLocation(why.clone()),
        _ => EngineError::Other(format!("{path}: {error}")),
    }
}

/// Whether the limits in force allow `path` to be read ([`crate::file_access::check_read`]).
#[cfg(not(target_arch = "wasm32"))]
fn readable(path: &std::path::Path) -> bool {
    crate::file_access::check_read(path).is_ok()
}

/// `why` the file at `path` could not be opened, with the copies that a save cut short left of a file of
/// that name ([`vectorcraft_format::copies_left_by_a_save`]): the file itself can be cut short or
/// missing then. Nothing is looked at when `path` may not be read, and only copies that may be read are
/// named.
#[cfg(not(target_arch = "wasm32"))]
pub fn naming_copies_left(path: &str, why: String) -> String {
    const MOST: usize = 4;
    let path = std::path::Path::new(path);
    if !readable(path) {
        return why;
    }
    let copies = vectorcraft_format::copies_left_by_a_save(path, readable);
    let named: Vec<_> = copies.iter().filter_map(|copy| copy.to_str()).take(MOST).collect();
    if named.is_empty() {
        return why;
    }
    format!("{why}. A save that was cut short left these copies of a file with this name: {}", named.join(", "))
}

#[cfg(target_arch = "wasm32")]
pub fn naming_copies_left(_: &str, why: String) -> String {
    why
}

/// [`naming_copies_left`] for `error`. A canceled open and other typed errors stay as they are.
pub(super) fn naming_kept_copies(path: Option<&str>, error: EngineError) -> EngineError {
    match (path, error) {
        (Some(path), EngineError::Other(why)) => EngineError::Other(naming_copies_left(path, why)),
        (_, error) => error,
    }
}

/// [`write_file`] with what `fill` writes into the file (an export streamed into it).
#[cfg(not(target_arch = "wasm32"))]
pub fn write_file_with(path: &str, fill: &mut dyn FnMut(&mut dyn std::io::Write) -> std::io::Result<()>) -> Result<()> {
    vectorcraft_doc::cancel::check()?;
    may_write(path)?;
    check_writable(path, path)?;
    let own = super::own_file::may_replace(path)?;
    let mut hash = <sha2::Sha256 as sha2::Digest>::new();
    let (mut metadata, copied) = (None, std::cell::Cell::new(None));
    let written = write_checked(
        path,
        (own, &copied),
        |now| check_writable(path, now).and_then(|()| own_unchanged(path, now, own)),
        |f| {
            if own {
                fill(&mut super::save::Hashed { inner: f, hash: &mut hash })?;
                metadata = f.metadata().ok();
                Ok(())
            } else {
                fill(f)
            }
        },
    );
    if written.as_ref().map_or_else(vectorcraft_format::put_in_place, |()| true)
        && let Some(metadata) = copied.take().or(metadata)
        && own
    {
        super::own_file::replaced(path, &metadata_of_written(metadata, path), sha2::Digest::finalize(hash).into());
    }
    written.map_err(|e| write_error(path, e))
}

/// The save commands' writer: a location that the file system refuses is a typed error
/// ([`EngineError::ReadOnlyLocation`]). The other writers give that error for a read-only file alone. An
/// automation-root refusal is never reclassified.
pub fn write_save_file(path: &str, bytes: &[u8]) -> Result<()> {
    write_save_file_with(path, &mut |w| w.write_all(bytes))
}

/// [`write_save_file`] for a streamed save. Under [`super::comparing_own_file`] it records what it wrote.
#[cfg(not(target_arch = "wasm32"))]
pub fn write_save_file_with(path: &str, fill: &mut dyn FnMut(&mut dyn std::io::Write) -> std::io::Result<()>) -> Result<()> {
    if !super::own_file::may_replace(path)? {
        return write_save_file_noted(path, fill, &mut None);
    }
    let (mut hash, mut metadata) = (<sha2::Sha256 as sha2::Digest>::new(), None);
    let written = write_save_file_noted(path, &mut |w| fill(&mut super::save::Hashed { inner: w, hash: &mut hash }), &mut metadata);
    if let Some(metadata) = metadata {
        super::own_file::replaced(path, &metadata, sha2::Digest::finalize(hash).into());
    }
    written
}

/// An [`EngineError::ReadOnlyLocation`] when the file at `path` is read-only. The atomic writers put a
/// new file at the path, which the folder allows for a read-only file too. The writers of saves and exports
/// ask this themselves: a caller that writes several files asks it about all of them before the first one.
#[cfg(not(target_arch = "wasm32"))]
pub fn refuse_read_only(path: &str) -> Result<()> {
    refuse_read_only_at(path, path)
}

/// The web replaces no files.
#[cfg(target_arch = "wasm32")]
pub fn refuse_read_only(_: &str) -> Result<()> {
    Ok(())
}

/// [`refuse_read_only`] for the file of `path` that is at `now`. The error names `path`.
#[cfg(not(target_arch = "wasm32"))]
fn refuse_read_only_at(path: &str, now: &str) -> Result<()> {
    crate::file_access::check_write_unguarded(now).map_err(EngineError::Other)?;
    refuse_read_only_file(path, std::path::Path::new(now))
}

/// [`refuse_read_only_at`] for a caller that has checked the access to `now`.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn refuse_read_only_file(path: &str, now: &std::path::Path) -> Result<()> {
    if now.metadata().is_ok_and(|m| m.is_file() && m.permissions().readonly()) {
        return Err(save_write_error(path, std::io::Error::from(std::io::ErrorKind::PermissionDenied)));
    }
    Ok(())
}

/// The check of a writer that replaces the file of `path`, which is at `now`: [`refuse_read_only_at`], except for
/// a name noted as free. One taken since it was picked keeps its own refusal ([`write_checked`]).
#[cfg(not(target_arch = "wasm32"))]
fn check_writable(path: &str, now: &str) -> Result<()> {
    if super::expects_new(path) { Ok(()) } else { refuse_read_only_at(path, now) }
}

/// Writes a save's file, unless a read-only file is at `path`. Records the metadata of the file put
/// in place, including when flushing its folder fails.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn write_save_file_noted(
    path: &str,
    fill: &mut dyn FnMut(&mut dyn std::io::Write) -> std::io::Result<()>,
    metadata: &mut Option<std::fs::Metadata>,
) -> Result<()> {
    vectorcraft_doc::cancel::check()?;
    may_write(path)?;
    check_writable(path, path)?;
    let own = super::own_file::may_replace(path)?;
    let (mut staged, copied) = (None, std::cell::Cell::new(None));
    let written = write_checked(
        path,
        (own, &copied),
        |now| check_writable(path, now).and_then(|()| own_unchanged(path, now, own)),
        |f| {
            fill(f)?;
            staged = f.metadata().ok();
            Ok(())
        },
    );
    if written.as_ref().map_or_else(vectorcraft_format::put_in_place, |()| true) {
        *metadata = copied.take().or(staged).map(|w| metadata_of_written(w, path));
    }
    written.map_err(|e| save_write_error(path, e))?;
    let writable = |file: &std::path::Path| crate::file_access::check_write_unrecorded(file).is_ok();
    vectorcraft_format::remove_unfinished(std::path::Path::new(path), readable, writable);
    Ok(())
}

/// The metadata of the file at `path` when it is the file that had the metadata `written` before it
/// was put in place (which changes its change time on Unix), otherwise `written`: a file another
/// app put there since is never taken for the one written.
#[cfg(not(target_arch = "wasm32"))]
fn metadata_of_written(written: std::fs::Metadata, path: &str) -> std::fs::Metadata {
    let same = |now: &std::fs::Metadata| {
        #[cfg(unix)]
        let same_file = {
            use std::os::unix::fs::MetadataExt as _;
            (now.dev(), now.ino()) == (written.dev(), written.ino())
        };
        #[cfg(not(unix))]
        let same_file = now.is_file();
        same_file && now.len() == written.len() && now.modified().ok() == written.modified().ok()
    };
    std::fs::metadata(path).ok().filter(same).unwrap_or(written)
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn save_write_error(path: &str, error: std::io::Error) -> EngineError {
    if !vectorcraft_format::read_only_location(&error) {
        return write_error(path, error);
    }
    EngineError::ReadOnlyLocation(format!("{path}: {error}"))
}

#[cfg(target_arch = "wasm32")]
pub fn write_save_file_with(path: &str, fill: &mut dyn FnMut(&mut dyn std::io::Write) -> std::io::Result<()>) -> Result<()> {
    write_file_with(path, fill)
}

#[cfg(target_arch = "wasm32")]
pub(super) fn write_save_file_noted(
    path: &str,
    fill: &mut dyn FnMut(&mut dyn std::io::Write) -> std::io::Result<()>,
    _: &mut Option<std::fs::Metadata>,
) -> Result<()> {
    write_file_with(path, fill)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn create_dir(path: &(impl AsRef<std::path::Path> + ?Sized)) -> Result<()> {
    may_write(path)?;
    let path = path.as_ref();
    std::fs::create_dir_all(path).map_err(|e| EngineError::Other(format!("{}: {e}", path.display())))
}

/// [`create_dir`], and whether this call made the folder itself in an existing one. `false` for a
/// folder that was there already or whose parent folder was missing too.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn create_dir_noted(path: &str) -> Result<bool> {
    may_write(path)?;
    let made = std::fs::create_dir(path).is_ok();
    create_dir(path)?;
    Ok(made)
}

/// Write `bytes` to a new file at `path`. A file already at `path` is an error and is never
/// replaced. When the write fails part way, the file it started is removed.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn write_new_file(path: &str, bytes: &[u8]) -> Result<()> {
    write_new_file_with(path, |f| std::io::Write::write_all(f, bytes)).map_err(|e| write_error(path, e))
}

/// Create a complete new file without replacing an existing destination. Uses the same
/// open-directory confinement checks as the replacing writer and preserves `AlreadyExists`. A
/// file put in place is given to the thread's write record ([`crate::file_access::with_write_record`]).
#[cfg(not(target_arch = "wasm32"))]
pub fn write_new_file_with(path: &str, fill: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>) -> std::io::Result<()> {
    crate::file_access::check_write(path).map_err(std::io::Error::other)?;
    create_checked(path, fill)
}

/// [`write_new_file_with`] for `path`, which [`may_write`] allowed. A file put in place settles its
/// name ([`super::settle_new`]).
#[cfg(not(target_arch = "wasm32"))]
fn create_checked(path: &str, fill: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>) -> std::io::Result<()> {
    let name = path;
    let path = std::path::Path::new(path);
    let committed = std::cell::RefCell::new(None);
    let written = if !crate::file_access::writes_checked() {
        vectorcraft_format::write_new_with(path, fill)
    } else {
        vectorcraft_format::write_new_checked(path, fill, |opened| {
            *committed.borrow_mut() = Some(opened.to_path_buf());
            #[cfg(unix)]
            let checked = crate::file_access::check_write_real(opened);
            #[cfg(not(unix))]
            let checked = crate::file_access::check_write_unrecorded(opened);
            checked.map_err(std::io::Error::other)
        })
    };
    note_in_place(committed.into_inner().as_deref().unwrap_or(path), &written);
    if written.as_ref().map_or_else(vectorcraft_format::put_in_place, |()| true) {
        super::settle_new(name);
    }
    written
}

/// The highest number [`copy_new`] gives a copy's name (`Name 99.png`).
#[cfg(not(target_arch = "wasm32"))]
const MAX_COPY_NUMBER: u32 = 99;

/// Where [`copy_new`] put a file.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) enum Placed {
    /// Copied to this new file.
    Copied(std::path::PathBuf),
    /// Kept as this file, which holds the same contents.
    Kept(std::path::PathBuf),
}

/// Copies the file `from` into `dir` without replacing an existing file. It tries `Name.ext`,
/// then `Name 2.ext` through `Name 99.ext`. When `may_look` allows a lookup, it keeps a file
/// that `same` recognizes by its path and metadata. A metadata error other than `NotFound`
/// counts as a taken name. It calls `create` when the lookup finds no entry or `may_look` is
/// false. On `AlreadyExists` it tries the next name, and it returns any other creation error.
/// It returns `None` when it runs out of names.
///
/// Because it can be called without a lookup, `create` must check that the path may be written
/// and fail with `AlreadyExists` when an entry is already there.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn copy_new(
    from: &std::path::Path,
    dir: &std::path::Path,
    may_look: impl Fn(&std::path::Path) -> bool,
    create: impl Fn(&std::path::Path) -> std::io::Result<()>,
    same: impl Fn(&std::path::Path, &std::fs::Metadata) -> bool,
) -> std::io::Result<Option<Placed>> {
    use std::io::ErrorKind;
    let (Some(name), Some(stem)) = (from.file_name(), from.file_stem()) else { return Err(ErrorKind::InvalidInput.into()) };
    let ext = from.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    for n in 1..=MAX_COPY_NUMBER {
        let to = if n == 1 { dir.join(name) } else { dir.join(format!("{} {n}{ext}", stem.to_string_lossy())) };
        if may_look(&to) {
            match std::fs::symlink_metadata(&to) {
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Ok(m) if m.is_file() && same(&to, &m) => return Ok(Some(Placed::Kept(to))),
                _ => continue,
            }
        }
        match create(&to) {
            Ok(()) => return Ok(Some(Placed::Copied(to))),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Ok(None)
}

/// The most entries `file.list` returns.
const LIST_MAX: usize = 5000;

pub(super) fn file_list(_: &mut Session, p: &Value) -> Result<Value> {
    let path = p.get("path").and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or_else(|| bad("file.list", "missing `path`"))?;
    let (entries, truncated) = list_dir(path, LIST_MAX)?;
    Ok(json!({ "path": absolute_path(path), "entries": entries, "truncated": truncated }))
}

/// The entries of folder `path`, sorted by name: at most `max`, and whether there were more. A
/// link isn't followed: its target may lie outside the automation roots.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn list_dir(path: &str, max: usize) -> Result<(Vec<Value>, bool)> {
    may_read(path)?;
    let dir = std::fs::read_dir(path).map_err(|e| EngineError::Other(format!("{path}: {e}")))?;
    let mut entries: Vec<(String, Value)> = vec![];
    let mut truncated = false;
    for e in dir.flatten() {
        if entries.len() == max {
            truncated = true;
            break;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        let Ok(t) = e.file_type() else { continue };
        let entry = if t.is_symlink() {
            json!({ "name": name, "kind": "link" })
        } else if t.is_dir() {
            json!({ "name": name, "kind": "folder" })
        } else {
            json!({ "name": name, "kind": "file", "size": e.metadata().map(|m| m.len()).ok() })
        };
        entries.push((name, entry));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    Ok((entries.into_iter().map(|(_, v)| v).collect(), truncated))
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn list_dir(_: &str, _: usize) -> Result<(Vec<Value>, bool)> {
    Err(EngineError::Other("no file system here".into()))
}

/// A file's size (bytes) and modification time (ms since the Unix epoch, when the file system
/// keeps one); `None` when there is no file at `path` (or automation may not read it).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn file_stamp(path: &str) -> Option<(u64, Option<u64>)> {
    let m = file_metadata(path).filter(std::fs::Metadata::is_file)?;
    let modified = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64);
    Some((m.len(), modified))
}

/// [`file_stamp`] with the modification time as the file system gives it, for a file a document was
/// converted from ([`crate::SourceFile::stamp_of`]).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn source_stamp(path: &(impl AsRef<std::path::Path> + ?Sized)) -> Option<crate::SourceStamp> {
    source_stamp_from(&file_metadata(path)?, || vectorcraft_doc::source::file_id(path.as_ref()))
}

/// [`source_stamp`] of an open file.
#[cfg(not(target_arch = "wasm32"))]
fn open_file_stamp(file: &std::fs::File) -> Option<crate::SourceStamp> {
    source_stamp_from(&file.metadata().ok()?, || vectorcraft_doc::source::open_file_id(file))
}

/// The stamp of the regular file with `metadata`. `id` gives the number of the file, which a stamp has on
/// Windows.
#[cfg(not(target_arch = "wasm32"))]
fn source_stamp_from(metadata: &std::fs::Metadata, id: impl FnOnce() -> Option<vectorcraft_doc::source::FileId>) -> Option<crate::SourceStamp> {
    if !metadata.is_file() {
        return None;
    }
    let stamp = crate::SourceStamp::of(metadata);
    let file = cfg!(windows).then(id).flatten();
    // Links keep the modification time in milliseconds since the Unix epoch.
    let ms = stamp.modified.and_then(|(before, since)| (!before).then_some(since.as_millis() as u64));
    Some(crate::SourceStamp { link_time: crate::cmd::links::settled(ms), file, ..stamp })
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn source_stamp(_: &(impl AsRef<std::path::Path> + ?Sized)) -> Option<crate::SourceStamp> {
    None
}

/// When the file at `path` was created (ms since the Unix epoch), when the file system keeps it
/// (and automation may read it).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn file_created(path: &str) -> Option<u64> {
    let t = file_metadata(path)?.created().ok()?;
    t.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_millis() as u64)
}

/// The file system's metadata of `path`, following links (when automation may read it).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn file_metadata(path: &(impl AsRef<std::path::Path> + ?Sized)) -> Option<std::fs::Metadata> {
    may_read(path).ok()?;
    std::fs::metadata(path).ok()
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn file_created(_: &str) -> Option<u64> {
    None
}

/// `path` made absolute against the working directory (as given when absolute already, or when
/// that fails).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn absolute_path(path: &str) -> String {
    absolute_path_of(std::path::Path::new(path)).to_string_lossy().into_owned()
}

/// [`absolute_path`] of a path that may not be valid text.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn absolute_path_of(path: &std::path::Path) -> std::path::PathBuf {
    if path.is_absolute() {
        return path.to_path_buf();
    }
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// The file to open for `stored`, a path or `file:` URL stored in a document (a linked file, an
/// SVG image's href), or why it is not followed. `document` is the path of the document it is
/// stored in, when it has one: a relative path is taken from its folder. Only files on this
/// computer, or on the network share the document is on, are followed (see `craft_docpath`); a
/// path that is still relative (no document) is refused, as the working directory isn't the
/// document's choice. On Windows, a document on a mapped drive is on the share behind the drive
/// ([`share_path`]): a path refused as on another computer is checked again against the
/// document's path on that share. A path on a drive mapped to a network share other than the
/// document's ([`drive_share_path`]) is refused as on another computer. Every stored path
/// reaches the file system through this.
pub(crate) fn document_path(stored: &str, document: Option<&str>) -> std::result::Result<String, craft_docpath::Refused> {
    document_path_on(stored, document, share_path, drive_share_path)
}

/// [`document_path`], with `share` giving a document's path on the network share behind its drive.
pub(crate) fn document_path_with(
    stored: &str,
    document: Option<&str>,
    share: impl FnOnce(&str) -> Option<String>,
) -> std::result::Result<String, craft_docpath::Refused> {
    use craft_docpath::Refused;
    let document = document.map(absolute_path);
    let resolve = |document: Option<&str>| craft_docpath::resolve_absolute(stored, document.map(std::path::Path::new));
    let path = match resolve(document.as_deref()) {
        Err(Refused::Network) => {
            let share = document.as_deref().and_then(share).ok_or(Refused::Network)?;
            resolve(Some(share.as_str()))?
        }
        path => path?,
    };
    path.into_os_string().into_string().map_err(|_| Refused::Invalid)
}

/// [`document_path_with`], also refusing a path on a drive that is mapped to a network share other
/// than the document's (or, for a document on this computer or without a path, to any share) as
/// [`craft_docpath::Refused::Network`]. `drive_share` gives a path's path on the share behind its
/// drive (`Y:\art\x.png` on `\\server\other\art\x.png`), or `None` for a path on this computer. A
/// path on the document's own drive is not looked up. A document written `\\?\Z:\…` is looked up
/// on its share as `Z:\…` is.
pub(crate) fn document_path_on(
    stored: &str,
    document: Option<&str>,
    share: impl Fn(&str) -> Option<String>,
    drive_share: impl FnOnce(&str) -> Option<String>,
) -> std::result::Result<String, craft_docpath::Refused> {
    let share = |d: &str| share(d.strip_prefix(r"\\?\").filter(|d| drive_letter(d).is_some()).unwrap_or(d));
    let path = document_path_with(stored, document, share)?;
    let document = document.map(absolute_path);
    let Some(drive) = drive_letter(&path) else { return Ok(path) };
    if document.as_deref().and_then(drive_letter).is_some_and(|d| d.eq_ignore_ascii_case(&drive)) {
        return Ok(path);
    }
    let Some(on_share) = drive_share(&path) else { return Ok(path) };
    let home = document.map(|d| share(&d).unwrap_or(d));
    craft_docpath::resolve(&on_share, home.as_deref().map(std::path::Path::new))?;
    Ok(path)
}

/// The drive letter of an absolute path on a drive (`C:\…`, `C:/…` or `\\?\C:\…`).
fn drive_letter(path: &str) -> Option<char> {
    let mut chars = path.strip_prefix(r"\\?\").unwrap_or(path).chars();
    match (chars.next(), chars.next(), chars.next()) {
        (Some(l), Some(':'), Some('\\' | '/')) if l.is_ascii_alphabetic() => Some(l),
        _ => None,
    }
}

/// The path of `path` (on a drive, `Y:\art\x.png`) on the network share the drive is mapped to
/// (`\\server\other\art\x.png`), when the drive's root folder is on one and automation may read
/// `path`. The root folder's final path ([`std::fs::canonicalize`]) names the share.
#[cfg(windows)]
pub(crate) fn drive_share_path(path: &str) -> Option<String> {
    may_read(path).ok()?;
    drive_share_of(path, |root| std::fs::canonicalize(root).ok())
}

#[cfg(not(windows))]
pub(crate) fn drive_share_path(_: &str) -> Option<String> {
    None
}

/// The path of `path` on the network share its drive is mapped to, given `final_path`, which
/// returns the final path of the drive's root folder (`Y:\`): as [`share_of`] gives it for a
/// document, also for a path written `\\?\Y:\…`.
#[cfg(any(windows, test))]
pub(crate) fn drive_share_of(path: &str, final_path: impl FnOnce(&str) -> Option<std::path::PathBuf>) -> Option<String> {
    let path = path.strip_prefix(r"\\?\").unwrap_or(path);
    share_of(path, |folder| {
        let (root, rest) = (folder.get(..3)?, folder.get(3..)?);
        let root = final_path(root)?;
        let root = root.to_str()?.trim_end_matches('\\');
        Some(if rest.is_empty() { root.into() } else { format!(r"{root}\{rest}").into() })
    })
}

/// The path of `document` (on a drive, `Z:\jobs\doc.vectorcraft`) on the network share the drive is
/// mapped to (`\\server\share\jobs\doc.vectorcraft`), when its folder is on one and automation may
/// read the folder. The folder's final path ([`std::fs::canonicalize`]) names the share as
/// `\\?\UNC\server\share\…`.
#[cfg(windows)]
pub(crate) fn share_path(document: &str) -> Option<String> {
    share_of(document, |folder| {
        may_read(folder).ok()?;
        std::fs::canonicalize(folder).ok()
    })
}

#[cfg(not(windows))]
pub(crate) fn share_path(_: &str) -> Option<String> {
    None
}

/// The path of `document` on the network share its drive is mapped to, given `final_path`, which
/// returns the final path of a folder: `None` when `document` is not on a drive (`C:\` or `C:/`)
/// or `final_path` gives no share (`\\?\UNC\server\share\…`), such as a folder on a local volume.
#[cfg(any(windows, test))]
pub(crate) fn share_of(document: &str, final_path: impl FnOnce(&str) -> Option<std::path::PathBuf>) -> Option<String> {
    let mut chars = document.chars();
    if !matches!((chars.next(), chars.next(), chars.next()), (Some(l), Some(':'), Some('\\' | '/')) if l.is_ascii_alphabetic()) {
        return None;
    }
    // The drive's root folder keeps its separator (`Z:\`).
    let split = document.rfind(['\\', '/'])?;
    let (folder, name) = (document.get(..split.max(3))?, document.get(split + 1..)?);
    if name.is_empty() {
        return None;
    }
    let target = final_path(folder)?;
    let target = target.to_str()?;
    let unc = target.get(..8).filter(|p| p.eq_ignore_ascii_case(r"\\?\UNC\")).and(target.get(8..))?.trim_end_matches('\\');
    if unc.split('\\').filter(|c| !c.is_empty()).count() < 2 {
        return None;
    }
    Some(format!(r"\\{unc}\{name}"))
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn file_stamp(_: &str) -> Option<(u64, Option<u64>)> {
    None
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn absolute_path(path: &str) -> String {
    path.to_string()
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn absolute_path_of(path: &std::path::Path) -> std::path::PathBuf {
    path.to_path_buf()
}

#[cfg(target_arch = "wasm32")]
fn no_fs(path: &str) -> EngineError {
    EngineError::Other(format!("{path}: no file system here (pass dataBase64 to open; omit the path to get dataBase64)"))
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn read_file(path: &str) -> Result<Vec<u8>> {
    Err(no_fs(path))
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn read_file_head(path: &str, _: usize) -> Result<Vec<u8>> {
    Err(no_fs(path))
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn read_file_head_stamped(path: &str, _: usize) -> Result<(Vec<u8>, Option<crate::SourceStamp>)> {
    Err(no_fs(path))
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn write_file(path: &str, _: &[u8]) -> Result<()> {
    Err(no_fs(path))
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn write_file_leaving(path: &str, _: &[u8], _: Option<Replaceable<'_>>) -> std::result::Result<(), WriteFailed> {
    Err(no_fs(path).into())
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn folder_flushed(path: &str) -> Result<()> {
    Err(no_fs(path))
}

#[cfg(target_arch = "wasm32")]
pub fn write_file_with(path: &str, _: &mut dyn FnMut(&mut dyn std::io::Write) -> std::io::Result<()>) -> Result<()> {
    Err(no_fs(path))
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn create_dir(path: &(impl AsRef<std::path::Path> + ?Sized)) -> Result<()> {
    Err(no_fs(&path.as_ref().to_string_lossy()))
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn create_dir_noted(path: &str) -> Result<bool> {
    Err(no_fs(path))
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn write_new_file(path: &str, _: &[u8]) -> Result<()> {
    Err(no_fs(path))
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::file_access::{AutomationRoots, confine};

    #[test]
    fn only_a_reference_that_is_not_there_or_may_not_be_read_counts_as_not_found() {
        use std::io::{Error, ErrorKind};
        for kind in [ErrorKind::NotFound, ErrorKind::PermissionDenied] {
            assert!(matches!(if_there(Err(SourceError::Io(kind.into()))), Ok(None)), "{kind}");
        }
        assert_eq!(if_there(Err(SourceError::Io(Error::other("too many open files")))).unwrap_err().to_string(), "too many open files");
        assert!(matches!(if_there(Err(SourceError::Changed)), Err(SourceError::Changed)));
        let dir = vectorcraft_testkit::TempDir::new("access-no-reference");
        assert!(matches!(open_xref(dir.to_str().unwrap()), Ok(None)), "a folder");
        assert!(matches!(open_xref(dir.join("gone.dxf").to_str().unwrap()), Ok(None)));
    }

    #[test]
    fn inline_data_checks_free_memory_for_its_decoded_size() {
        use vectorcraft_doc::source::{SPARE_MEMORY, SourceError, with_free};
        let check = |free, step| with_free(Some(free), None, || check_document_data_memory("Y WJjZA==\n", step)).map_err(|e| e.to_string());
        assert_eq!(check(SPARE_MEMORY + 4, 3), Ok(()));
        assert_eq!(check(SPARE_MEMORY + 3, 3), Err(SourceError::Memory.to_string()));
        assert_eq!(check(0, 4), Ok(()));
    }

    /// The first growth and subsequent growth both check the full new capacity.
    #[test]
    fn a_file_read_whole_stops_when_the_memory_is_full() {
        use vectorcraft_doc::source::{SPARE_MEMORY, SourceError, with_free};
        let read = |free, step, held, capacity, rest: &[u8]| {
            with_free(Some(free), None, || {
                let mut bytes = Vec::with_capacity(capacity);
                bytes.resize(held, b'x');
                read_rest(rest, &mut bytes, step).map(|()| bytes).map_err(|e| e.to_string())
            })
        };
        assert_eq!(read(SPARE_MEMORY + 18, 16, 16, 16, b"ab").as_deref(), Ok(b"xxxxxxxxxxxxxxxxab".as_slice()));
        assert_eq!(read(SPARE_MEMORY + 17, 16, 16, 16, b"a"), Err(SourceError::Memory.to_string()));
        assert_eq!(read(SPARE_MEMORY + 36, 16, 32, 32, b"a").map(|bytes| bytes.len()), Ok(33));
        assert_eq!(read(SPARE_MEMORY + 35, 16, 32, 32, b"a"), Err(SourceError::Memory.to_string()));
        assert_eq!(read(SPARE_MEMORY + 5, 4, 4, 4, b"a").as_deref(), Ok(b"xxxxa".as_slice()));
        assert_eq!(read(0, 16, 16, 18, b"ab").as_deref(), Ok(b"xxxxxxxxxxxxxxxxab".as_slice()));
        assert_eq!(read(0, 16, 4, 16, b"abcdefghijkl").as_deref(), Ok(b"xxxxabcdefghijkl".as_slice()));
        assert_eq!(read(0, 16, 16, 16, b"").as_deref(), Ok(b"xxxxxxxxxxxxxxxx".as_slice()));
    }

    /// The start of a file, or all of it, is read into a buffer of its length.
    #[test]
    fn the_start_of_a_file_is_read_without_spare_room() {
        let dir = vectorcraft_testkit::TempDir::new("access-file-head");
        let path = dir.join("art.bin");
        std::fs::write(&path, [7_u8; 100]).unwrap();
        let read = |max| {
            let bytes = read_file_head(path.to_str().unwrap(), max).unwrap();
            (bytes.len(), bytes.capacity())
        };
        assert_eq!([read(1_000), read(100), read(50)], [(100, 100), (100, 100), (50, 50)]);
    }

    /// A file another app puts at the path as soon as a save is in place is not described as the
    /// file the save wrote.
    #[test]
    fn a_file_put_over_a_saved_one_is_not_taken_for_it() {
        let dir = std::env::temp_dir().join(format!("vc-access-noted-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.vectorcraft");
        let name = path.to_str().unwrap();
        let mut noted = None;
        write_save_file_noted(name, &mut |w| w.write_all(b"saved"), &mut noted).unwrap();
        let noted = noted.unwrap();
        let in_place = std::fs::metadata(&path).unwrap();
        let other = dir.join("b");
        std::fs::write(&other, b"another app's version").unwrap();
        std::fs::rename(&other, &path).unwrap();
        let later = metadata_of_written(noted.clone(), name);
        std::fs::remove_dir_all(&dir).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            let stamp = |m: &std::fs::Metadata| (m.ino(), m.len(), m.ctime(), m.ctime_nsec());
            assert_eq!(stamp(&noted), stamp(&in_place), "the save's metadata is that of the file in place");
        }
        assert_eq!(noted.len(), in_place.len());
        assert_eq!(later.len(), 5, "the other app's file is not taken for the saved one");
    }

    #[test]
    fn scoped_read_limit_bounds_reads_and_restores_the_previous_limit() {
        let path = std::env::temp_dir().join(format!("vc-access-read-limit-{}", std::process::id()));
        std::fs::write(&path, b"12345").unwrap();
        let path_text = path.to_str().unwrap();
        assert_eq!(read_file(path_text).unwrap(), b"12345");
        with_read_limit(5, || {
            assert_eq!(read_file(path_text).unwrap(), b"12345");
            with_read_limit(4, || {
                assert_eq!(read_file(path_text).unwrap_err().to_string(), READ_TOO_LARGE);
                with_read_limit(6, || assert!(read_file(path_text).is_err()));
            });
            assert_eq!(read_file(path_text).unwrap(), b"12345");
            std::fs::write(&path, b"123456").unwrap();
            assert_eq!(read_file(path_text).unwrap_err().to_string(), READ_TOO_LARGE);
        });
        assert_eq!(read_file(path_text).unwrap(), b"123456");
        let _ = std::panic::catch_unwind(|| with_read_limit(0, || panic!("test unwind")));
        assert_eq!(read_file(path_text).unwrap(), b"123456");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn writers_report_each_file_they_put_in_place() {
        let dir = std::env::temp_dir().join(format!("vc-access-write-record-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (same, new, checked) = (dir.join("same.bin"), dir.join("new.bin"), dir.join("checked.bin"));
        std::fs::write(&same, b"12345").unwrap();
        let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let record = seen.clone();
        crate::file_access::with_write_record(std::rc::Rc::new(move |path: &std::path::Path| record.borrow_mut().push(path.to_path_buf())), || {
            // The same bytes again: a file system with coarse times can show the file unchanged.
            write_file(same.to_str().unwrap(), b"12345").unwrap();
            write_new_file(new.to_str().unwrap(), b"x").unwrap();
            assert!(write_new_file(same.to_str().unwrap(), b"x").is_err());
            may_write(checked.to_str().unwrap()).unwrap();
        });
        write_file(checked.to_str().unwrap(), b"after").unwrap();
        assert_eq!(*seen.borrow(), [same, new]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A write that fails while it overwrites the file makes a batch forget the contents noted for the
    /// file, with and without a checked write. A write that fails before that, and a new-file write
    /// where a file is there, leave the file and its note as they were.
    #[test]
    fn a_write_cut_short_forgets_the_noted_contents() {
        use crate::file_access::{note_contents, with_written_contents, wrote_contents};

        let dir = vectorcraft_testkit::TempDir::new("access-failed-write");
        let file = dir.join("image.png");
        let path = file.to_str().unwrap();
        let roots = AutomationRoots::new(&[], &[dir.as_path()]).unwrap();
        // The writer's own error for a copy into the file that failed, given here by `fill`.
        let cut_short = || std::io::Error::other(vectorcraft_format::OverwriteError("the disk went away".into()));
        let fails = |error: std::io::Error| {
            let mut error = Some(error);
            let failed = write_file_with(path, &mut |_| Err(error.take().unwrap())).unwrap_err().to_string();
            assert!(failed.contains("the disk went away"), "{failed}");
        };
        let check = |checked: bool| {
            write_file(path, b"one").unwrap();
            note_contents(path, b"one");
            assert!(write_new_file(path, b"two").is_err(), "checked: {checked}");
            fails(std::io::Error::other("the disk went away"));
            assert!(wrote_contents(path, b"one"), "the file is as it was, checked: {checked}");
            fails(cut_short());
            assert!(!wrote_contents(path, b"one"), "the file was being overwritten, checked: {checked}");
        };
        with_written_contents(|| {
            check(false);
            confine(roots.as_ref(), || check(true));
        });
    }

    /// An error about a path the client did not give, under roots that don't let it be read: the
    /// path is named by its file name (after a `/` or a `\`), or as [`UNNAMED`] when it ends in no
    /// name or its name is not valid text, and every root and the reason stay whole. A path inside the
    /// read roots, and any path without roots in force, stay whole.
    #[test]
    fn an_error_names_a_path_outside_the_read_roots_by_its_name() {
        let base = std::env::temp_dir().join(format!("vc-access-naming-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (a, b, out) = (base.join("a"), base.join("b"), base.join("kept-out"));
        for f in [&a, &b, &out] {
            std::fs::create_dir_all(f).unwrap();
        }
        let text = |p: &std::path::Path| p.to_string_lossy().into_owned();
        let roots = AutomationRoots::new(&[a.as_path(), b.as_path()], &[a.as_path(), b.as_path()]).unwrap();
        let file = text(&out.join("doc.svg"));
        let raw = confine(roots.as_ref(), || crate::file_access::check_write(&file)).unwrap_err();
        let shown_root = |p: &std::path::Path| crate::cmd::findfiles::plain(std::fs::canonicalize(p).unwrap()).display().to_string();
        let (ra, rb) = (shown_root(&a), shown_root(&b));
        let named = |e: EngineError, path: &str| confine(roots.as_ref(), || naming_in_error(e, path)).to_string();

        assert_eq!(named(EngineError::Other(raw.clone()), &file), format!("automation path rejected: outside the write roots {ra}, {rb}: doc.svg"));
        let io = named(EngineError::Other(format!("{file}: disk full")), &file);
        assert_eq!(io, "doc.svg: disk full");
        let bad = named(EngineError::BadParams { cmd: "x".into(), msg: format!("{file}: not a file") }, &file);
        assert_eq!(bad, "invalid parameters for `x`: doc.svg: not a file");
        // A save refused by the file system keeps its type and its code.
        let read_only = confine(roots.as_ref(), || naming_in_error(EngineError::ReadOnlyLocation(format!("{file}: Permission denied")), &file));
        assert!(matches!(&read_only, EngineError::ReadOnlyLocation(_)));
        assert_eq!(read_only.to_string(), format!("{}: doc.svg: Permission denied", crate::READ_ONLY_LOCATION));
        // A Windows path written with `\`, a path that ends in no name and a name that isn't text.
        let win = r"C:\Users\me\secret\doc.svg";
        assert_eq!(named(EngineError::Other(format!("{win}: denied")), win), "doc.svg: denied");
        let folder = format!("{}/", text(&out));
        assert_eq!(named(EngineError::Other(format!("{folder}: denied")), &folder), format!("{UNNAMED}: denied"));
        let lossy = text(&out.join("bad\u{FFFD}.svg"));
        assert_eq!(named(EngineError::Other(format!("{lossy}: denied")), &lossy), format!("{UNNAMED}: denied"));
        // Readable, or nothing confined: whole.
        let inside = text(&a.join("x.svg"));
        assert_eq!(named(EngineError::Other(format!("{inside}: denied")), &inside), format!("{inside}: denied"));
        assert_eq!(naming_in_error(EngineError::Other(raw.clone()), &file).to_string(), raw);
        let _ = std::fs::remove_dir_all(base);
    }

    /// The second check of a checked write compares the open folder's real path as it is: a folder
    /// on that path replaced afterwards by a link into the write root does not make a place outside
    /// the root pass.
    #[cfg(unix)]
    #[test]
    fn a_checked_write_compares_the_open_folder_without_looking_it_up_again() {
        let base = std::fs::canonicalize(std::env::temp_dir()).unwrap().join(format!("vc-access-real-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (root, out) = (base.join("root"), base.join("out"));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(out.join("x")).unwrap();
        let real = out.join("x/doc.svg");
        std::fs::remove_dir(out.join("x")).unwrap();
        std::os::unix::fs::symlink(&root, out.join("x")).unwrap();
        let roots = AutomationRoots::new(&[], &[root.as_path()]).unwrap();
        assert_eq!(confine(roots.as_ref(), || crate::file_access::check_write_unrecorded(&real)), Ok(()), "looked up, it passes");
        let checked = confine(roots.as_ref(), || crate::file_access::check_write_real(&real));
        assert!(checked.is_err_and(|e| e.contains("outside the write root")));
        let _ = std::fs::remove_dir_all(base);
    }

    /// A refused real path is named by its file name without looking it up again: also when the path,
    /// looked up now, leads into the read root through a link put in place of a folder on it. A name
    /// that is not valid text is named as [`UNNAMED`].
    #[cfg(unix)]
    #[test]
    fn a_refused_real_path_is_named_by_its_name_without_looking_it_up_again() {
        use std::os::unix::ffi::OsStrExt;
        let base = std::fs::canonicalize(std::env::temp_dir()).unwrap().join(format!("vc-access-refused-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (root, out) = (base.join("root"), base.join("out"));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&out).unwrap();
        std::os::unix::fs::symlink(&root, out.join("x")).unwrap();
        let roots = AutomationRoots::new(&[root.as_path()], &[]).unwrap();
        let named = |real: &std::path::Path| {
            confine(roots.as_ref(), || {
                let refused = crate::file_access::check_read_real(real).unwrap_err();
                naming_refused(EngineError::Other(refused), real).to_string()
            })
        };
        let real = out.join("x").join("doc.wasm");
        assert!(confine(roots.as_ref(), || shown(&real.to_string_lossy())), "looked up, it is inside the root");
        let shown_root = crate::cmd::findfiles::plain(std::fs::canonicalize(&root).unwrap()).display().to_string();
        assert_eq!(named(&real), format!("automation path rejected: outside the read root {shown_root}: doc.wasm"));
        let lossy = out.join(std::ffi::OsStr::from_bytes(b"bad\xff.wasm"));
        assert_eq!(named(&lossy), format!("automation path rejected: outside the read root {shown_root}: {UNNAMED}"));
        let _ = std::fs::remove_dir_all(base);
    }

    /// A checked write through a link to a folder whose name is not valid UTF-8, inside the write
    /// root, is saved.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_checked_write_saves_into_a_folder_whose_name_is_not_text() {
        use std::os::unix::ffi::OsStrExt;
        let base = std::fs::canonicalize(std::env::temp_dir()).unwrap().join(format!("vc-access-bytes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let bytes = base.join(std::ffi::OsStr::from_bytes(b"folder-\xff"));
        std::fs::create_dir_all(&bytes).unwrap();
        std::os::unix::fs::symlink(&bytes, base.join("text")).unwrap();
        let roots = AutomationRoots::new(&[], &[base.as_path()]).unwrap();
        let path = base.join("text/doc.svg").to_string_lossy().into_owned();
        confine(roots.as_ref(), || write_file(&path, b"new")).unwrap();
        assert_eq!(std::fs::read(bytes.join("doc.svg")).unwrap(), b"new");
        let _ = std::fs::remove_dir_all(base);
    }
}
