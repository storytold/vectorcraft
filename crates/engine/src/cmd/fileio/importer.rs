//! `document.open` and `file.place` of the files importer plug-ins read
//! ([`vectorcraft_plugins::import`]).
//!
//! A file opens with an importer when `importer` names one (its format id, `plugin.<id>`), which
//! must list the file's extension, or when no built-in format reads the file, by its content or by
//! its extension, and an importer lists its extension (the one whose id sorts first, when several
//! do). FreeHand yields to an eligible importer when only the extension matches.
//! A built-in format that can't read a damaged file reports its own error: the file is not
//! handed to an importer instead. File › Place uses an importer by the same rules, among the
//! importers whose manifests set `place` ([`named_for_place`], [`for_place`]).
//!
//! The importer is given the file's bytes, at most [`import::MAX_INPUT_BYTES`] of them: a file
//! named by `path` that only an importer can read is read no further than that. An importer whose
//! manifest sets `readsParts` reads the ranges it needs of a file that `document.open` or `file.place`
//! leaves on disk, of any size ([`takes_parts`], [`place_in_parts`]). Its objects become
//! a new document whose artboard is their bounds (or, to place, the art of one group), and nothing
//! opens or is placed when the importer fails, declines, is cancelled or returns objects that don't
//! pass the checks a filter's output does.
//! An importer at plug-in API level 4 may also return editable type, embedded or linked images, nested
//! layers and artboards (its manifest's `outputKinds`): the artboards it returns replace the one
//! around the art of a new document, and File › Place leaves them out.

use std::sync::Arc;

use craft_geom::{Point, Rect};
use serde_json::Value;
use vectorcraft_doc::{CharStyle, Document, ImageObject, LAYER_COLORS, LayerColor, MAX_COORD, Node, NodeId, NodeKind, TextObject};
use vectorcraft_plugins::import::{ImportObject, Mode};
use vectorcraft_plugins::{Manifest, Plugin, export, import, objects};

use super::super::place::PlacedFile;
use super::super::{Result, bad, bool_or, str_param};
use super::load::{Loaded, Source, detect, file_name};
use super::reader::Source as FileSource;
use super::{Format, OpenFile, err, extension, file_stem, format};
use crate::EngineError;

const C: &str = "document.open";

/// The importer command `cmd`'s params `p` name (`importer`), if any; a value that isn't a string
/// is an error.
fn named<'a>(p: &'a Value, cmd: &str) -> Result<Option<&'a str>> {
    match p.get("importer").filter(|v| !v.is_null()) {
        None => Ok(None),
        Some(v) => v.as_str().map(Some).ok_or_else(|| bad(cmd, "`importer` must be a plug-in format id (see document.formats)")),
    }
}

/// Checks that importer `m` lists the extension of the file `name`: else command `cmd`'s error,
/// which names the extensions it lists.
fn check_extension(cmd: &str, m: &Manifest, name: &str) -> Result<()> {
    if m.extensions.contains(&extension(name)) {
        return Ok(());
    }
    let shown = vectorcraft_plugins::permissions::display_text(&m.name, vectorcraft_plugins::permissions::MAX_SHOWN_NAME);
    let exts: Vec<String> = m.extensions.iter().map(|e| format!(".{e}")).collect();
    Err(bad(cmd, format!("“{shown}” opens {} files, not `{}`", exts.join(", "), file_name(name))))
}

/// The importer that opens the file `name` holding `bytes` with `document.open`'s params `p`: the
/// one `importer` names, which must list the file's extension; else, when no built-in format reads
/// the file and it is no text, RTF or Word file by its extension, the first installed importer
/// that lists its extension; else `None`.
pub(super) fn pick(name: &str, bytes: &[u8], p: &Value) -> Result<Option<Arc<Plugin>>> {
    if let Some(id) = named(p, C)? {
        let plugin = import::named(id).map_err(|e| bad(C, e.to_string()))?;
        check_extension(C, plugin.manifest(), name)?;
        return Ok(Some(plugin));
    }
    if built_in(detect(name, bytes), bytes) || super::TEXT_DOCUMENT_EXTS.contains(&extension(name).as_str()) {
        return Ok(None);
    }
    Ok(import::for_extension(&extension(name)).into_iter().next())
}

/// Whether `document.open`'s params `p` may open the file `name` with an importer that reads its file in
/// parts (its manifest's `readsParts`), going by the name alone.
pub(super) fn may_take_parts(name: &str, p: &Value) -> bool {
    // Linked pages are read by the built-in reader, whatever importer is named.
    if p.get("linkPages").and_then(Value::as_bool) == Some(true) {
        return false;
    }
    let plugin = match named(p, C) {
        Ok(Some(id)) => import::named(id).ok(),
        Ok(None) => import::for_extension(&extension(name)).into_iter().next(),
        Err(_) => None,
    };
    plugin.is_some_and(|plugin| plugin.manifest().reads_parts)
}

/// Whether the file `name` of `len` bytes, which starts with `head`, opens with `document.open`'s
/// params `p` through an importer that reads its file in parts, so the file can stay on disk. Without
/// `importer`, a file doesn't when its bytes past `head` may show a built-in format ([`undecided`]).
pub(super) fn takes_parts(name: &str, head: &[u8], len: u64, p: &Value) -> bool {
    may_take_parts(name, p)
        && (matches!(named(p, C), Ok(Some(_))) || !undecided(name, head, len))
        && pick(name, head, p).is_ok_and(|plugin| plugin.is_some_and(|plugin| plugin.manifest().reads_parts))
}

/// Whether the bytes past the first ones, `head`, of the file `name` of `len` bytes may show a built-in
/// format. One of at most [`import::MAX_INPUT_BYTES`] is read whole to look for it, as for an importer
/// that is handed the whole file. A larger file may be a ZIP archive with its directory at the end,
/// a FreeHand drawing with a late header, a legacy CDR drawing starting with `WL` with records
/// that end past the first 64 KiB, or an HP-GL plot after a printer prolog of that length.
fn undecided(name: &str, head: &[u8], len: u64) -> bool {
    let freehand = || head.starts_with(&[0x1C]) || detect(name, head).is_some_and(|f| f.id == "freehand");
    len > head.len() as u64
        && (len <= import::MAX_INPUT_BYTES as u64
            || head.starts_with(b"PK\x03\x04")
            || head.starts_with(b"WL")
            || vectorcraft_cad::hpgl::ends_in_prolog(head)
            || freehand())
}

/// An extension alone is a weak FreeHand match. Decide before decoding so a damaged
/// file with a signature never gets handed to a plug-in after a reader error.
pub(crate) fn built_in(format: Option<&Format>, bytes: &[u8]) -> bool {
    format.is_some_and(|f| super::reads(f) && (f.id != "freehand" || vectorcraft_freehand::is_freehand(bytes)))
}

/// Whether an installed importer can handle an extension-only FreeHand match.
pub(super) fn handles_extension(name: &str, mode: Mode) -> bool {
    let ext = extension(name);
    match mode {
        Mode::Import => !import::for_extension(&ext).is_empty(),
        Mode::Place => !import::placing(&ext).is_empty(),
    }
}

/// The importer `file.place`'s params `p` name (`importer`) for the file `name`, which must set
/// `place` in its manifest and list the file's extension (errors of command `cmd`); `None` when `p`
/// names none.
pub(crate) fn named_for_place(name: &str, p: &Value, cmd: &str) -> Result<Option<Arc<Plugin>>> {
    let Some(id) = named(p, cmd)? else { return Ok(None) };
    let plugin = import::named(id).map_err(|e| bad(cmd, e.to_string()))?;
    let m = plugin.manifest();
    if !m.place {
        return Err(match import::not_placing(m) {
            vectorcraft_plugins::Error::Params(why) => bad(cmd, why),
            e => bad(cmd, e.to_string()),
        });
    }
    check_extension(cmd, m, name)?;
    Ok(Some(plugin))
}

/// The importer File › Place uses for the file `name` when no built-in format reads it: the first
/// installed importer, by plug-in id, whose manifest sets `place` and that lists its extension.
pub(crate) fn for_place(name: &str) -> Option<Arc<Plugin>> {
    import::placing(&extension(name)).into_iter().next()
}

/// Whether an importer may read a file of extension `ext` for `mode` when none is named: no
/// built-in format reads the extension (nor as text, RTF or Word) and an importer that reads for
/// `mode` lists it.
fn importer_reads(ext: &str, mode: Mode) -> bool {
    super::readable_format(ext).is_none()
        && match mode {
            Mode::Import => !super::TEXT_DOCUMENT_EXTS.contains(&ext) && !import::for_extension(ext).is_empty(),
            Mode::Place => !super::place_exts().contains(&ext) && !import::placing(ext).is_empty(),
        }
}

/// The error of the file `name`, past [`import::MAX_INPUT_BYTES`], which an importer would read
/// for `mode`.
fn too_large(name: &str, mode: Mode) -> EngineError {
    match mode {
        Mode::Import => err(format!("can't open `{}`: {}", file_name(name), import::too_large())),
        Mode::Place => failed(Mode::Place, name, import::too_large()),
    }
}

/// The error of the file `name`, which importer `e` couldn't read for `mode`.
fn failed(mode: Mode, name: &str, e: impl std::fmt::Display) -> EngineError {
    match mode {
        Mode::Import => err(format!("can't open `{}`: {e}", file_name(name))),
        Mode::Place => err(format!("can't place `{}`: {e}", file_name(name))),
    }
}

/// How much of a file [`detect`] is given: more than its content checks read.
pub(crate) const SNIFF_BYTES: usize = 64 << 10;

/// Refuses `document.open`'s `dataBase64` in `p` before it is decoded when it holds a file past
/// [`import::MAX_INPUT_BYTES`] that only an importer reads, by the rule of `read_path`.
pub(super) fn check_data(p: &Value) -> Result<()> {
    check_data_for(p, Mode::Import, C)
}

/// [`check_data`] for `mode` and command `cmd`: `file.place`'s params with [`Mode::Place`].
fn check_data_for(p: &Value, mode: Mode, cmd: &str) -> Result<()> {
    let Some(b64) = str_param(p, "dataBase64") else {
        return Ok(());
    };
    let name = crate::cmd::text_or_null(p, "name", cmd)?.unwrap_or("Untitled");
    let explicit = named(p, cmd)?.is_some();
    // Check the importer ceiling before the larger FreeHand probe decodes any
    // data. Only a built-in signature can override an automatic importer's limit.
    if (explicit || importer_reads(&extension(name), mode)) && vectorcraft_format::base64_decoded_len(b64) > import::MAX_INPUT_BYTES as u64 {
        if explicit {
            return Err(too_large(name, mode));
        }
        let start: Vec<u8> = b64.bytes().filter(|b| !b.is_ascii_whitespace()).take(SNIFF_BYTES / 3 * 4).collect();
        let head = std::str::from_utf8(&start).ok().and_then(vectorcraft_format::base64_decode);
        if !head.is_some_and(|head| detect(name, &head).is_some_and(super::formats::reads)) {
            return Err(too_large(name, mode));
        }
    }
    if !explicit {
        super::access::check_document_data_for(name, b64, super::freehand_input_limit(), Some(mode))?;
    }
    Ok(())
}

/// The file at `path` for `document.open`'s params `p`. A file that only an importer reads (one
/// `importer` names, or an extension no built-in format reads that an importer lists) is read up
/// to [`import::MAX_INPUT_BYTES`]: past that, it is an error, unless the start of the file shows a
/// built-in format and no importer was named, which is read whole as any other file is. A file past
/// the limit that isn't read whole is reported from its size: with `importer` named, before any of
/// it is read, and otherwise after the start of it is read to look for a built-in format.
pub(super) fn read_path(path: &str, p: &Value) -> Result<Vec<u8>> {
    read_path_for(path, p, Mode::Import, C)
}

/// [`read_path`] for `mode` and command `cmd`: `file.place`'s params with [`Mode::Place`].
#[cfg(not(target_arch = "wasm32"))]
fn read_path_for(path: &str, p: &Value, mode: Mode, cmd: &str) -> Result<Vec<u8>> {
    let explicit = named(p, cmd)?.is_some();
    if explicit {
        return read_for_importer(path, mode);
    }
    if mode == Mode::Place {
        crate::cmd::place::document::check_placed_file(path, cmd)?;
    }
    if !importer_reads(&extension(path), mode) {
        return super::access::read_file_with(path, true, Some(mode));
    }
    let head = super::read_file_head(path, SNIFF_BYTES)?;
    if head.len() < SNIFF_BYTES {
        return Ok(head);
    }
    if super::detects_readable(path, &head) {
        return super::read_document_file(path);
    }
    read_for_importer(path, mode)
}

/// The file at `path` for an importer: refused from its size, before any of it is read, when it is
/// past [`import::MAX_INPUT_BYTES`].
#[cfg(not(target_arch = "wasm32"))]
fn read_for_importer(path: &str, mode: Mode) -> Result<Vec<u8>> {
    super::may_read(path)?;
    let meta = std::fs::metadata(path).map_err(|e| EngineError::Other(format!("{path}: {e}")))?;
    if meta.is_file() && meta.len() > import::MAX_INPUT_BYTES as u64 {
        return Err(too_large(path, mode));
    }
    // The file can grow after the size is read; anything but a regular file is refused here.
    let file = super::read_file_head(path, import::MAX_INPUT_BYTES + 1)?;
    if file.len() > import::MAX_INPUT_BYTES {
        return Err(too_large(path, mode));
    }
    Ok(file)
}

#[cfg(target_arch = "wasm32")]
fn read_path_for(path: &str, _: &Value, _: Mode, _: &str) -> Result<Vec<u8>> {
    super::read_file(path)
}

/// The file that `path` of `file.place`'s params `p` names, left on disk for its reader to take parts of it.
///
/// A file of more than [`MAX_HELD_DRAWING`] bytes is left there when File › Open leaves it there
/// ([`page_opens_in_parts`]), whatever its format, or when the importer that places it sets
/// `readsParts` ([`for_place_in_parts`]). A VectorCraft document placed as an editable copy (`link` false)
/// is left there at any size.
///
/// `None` for any other file, which [`place_bytes`] reads. That includes a linked document
/// ([`crate::cmd::place::placed_as_link`], which `link_pdf` is for): it holds its whole file.
pub(crate) fn place_in_parts(p: &Value, cmd: &str, link_pdf: bool) -> Result<Option<OpenFile>> {
    use crate::cmd::place::placed_as_link;
    let Some(path) = str_param(p, "path") else { return Ok(None) };
    let copy = !bool_or(p, "link", true);
    // Only a large file is left on disk whatever `link` says.
    if !copy && super::file_stamp(path).is_none_or(|(size, _)| size <= MAX_HELD_DRAWING) {
        return Ok(None);
    }
    let by_importer = named(p, cmd)?.is_some();
    // Placing the file reports what is wrong with the importer.
    if by_importer && !named_for_place(path, p, cmd).is_ok_and(|plugin| plugin.is_some_and(|plugin| plugin.manifest().reads_parts)) {
        return Ok(None);
    }
    let Some(file) = super::access::open_document_file(path)? else { return Ok(None) };
    let (head, large) = (file.head(), file.len() > MAX_HELD_DRAWING);
    // `file.place` holds all of a linked document, so one without the room for it isn't queued or described.
    if !by_importer && placed_as_link(path, head, p, cmd, true) {
        crate::cmd::place::document::check_size(&file_name(path), file.len(), cmd)?;
    }
    let on_disk = if by_importer {
        large
    } else if large {
        !placed_as_link(path, head, p, cmd, link_pdf) && (for_place_in_parts(path, head, file.len()).is_some() || page_opens_in_parts(path, &file)?)
    } else {
        copy && copies_in_parts(path, head)
    };
    Ok(on_disk.then_some(file))
}

/// Whether File › Open of one page of `file`, named `name`, or of the whole file when it has no pages to
/// choose from, leaves it on disk ([`super::opens_in_parts`]). A file that only bytes past the first ones
/// tell ([`super::load::past_head`]) is left there too, unless an importer places files of its extension.
fn page_opens_in_parts(name: &str, file: &OpenFile) -> Result<bool> {
    let head = file.head();
    if super::opens_in_parts(name, head, &Value::Null) || super::opens_in_parts(name, head, &serde_json::json!({"page": 1})) {
        return Ok(true);
    }
    // An importer that places files of this extension has a size limit of its own.
    let other = importer_reads(&extension(name), Mode::Place) || crate::cmd::place::opens_as_text(name, head);
    Ok(!other && super::load::past_head(name, file)?.is_some())
}

/// Whether the file `name`, which starts with `head`, is a VectorCraft document whose reader takes parts of
/// it. The name alone doesn't tell one from a zipped `.cdr` drawing, whose directory is at its end.
fn copies_in_parts(name: &str, head: &[u8]) -> bool {
    use crate::cmd::place::{document::is_native, opens_as_text};
    super::load::read_in_parts(name, head).is_some() && is_native(name, head) && !opens_as_text(name, head)
}

/// The importer that places the file `name` of `len` bytes, which starts with `head`, when none is named, when
/// it reads its file in parts (its manifest's `readsParts`) and `head` shows that no built-in format reads
/// the file ([`undecided`]).
pub(crate) fn for_place_in_parts(name: &str, head: &[u8], len: u64) -> Option<Arc<Plugin>> {
    if undecided(name, head, len) || built_in(detect(name, head), head) || crate::cmd::place::opens_as_text(name, head) {
        return None;
    }
    for_place(name).filter(|plugin| plugin.manifest().reads_parts)
}

/// The most bytes of a file that Place, and the import options that Open and Place ask for, hold in memory
/// (64 MiB) when its reader takes parts of it: a larger one stays on disk. A larger text file stays there too
/// until the options that Open asks for are confirmed. Open also holds no more than this of a drawing or a
/// Word file read in parts, to decode it again when its inks became RGB.
pub const MAX_HELD_DRAWING: u64 = if cfg!(test) { 64 << 10 } else { 64 << 20 };

/// Whether `format` is the id of a DXF or DWG drawing's format.
pub(crate) fn is_drawing(format: &str) -> bool {
    format == "dxf" || super::reads_as_dwg(format)
}

/// The bytes of the file `path` of `file.place`'s params `p` names, as [`place_source`] reads them for
/// command `cmd`, so placement can reuse the read. `None` without a `path`.
pub(crate) fn place_bytes(p: &Value, cmd: &str) -> Result<Option<Arc<Vec<u8>>>> {
    str_param(p, "path").map(|path| read_path_for(path, p, Mode::Place, cmd).map(super::share_file)).transpose()
}

/// The file `file.place`'s params `p` name, as [`super::source`] reads it for command `cmd`, except
/// that a file an importer would place (one `importer` names, or an extension no built-in format
/// reads that an importer which places its files lists) is read, or decoded, only when it is at
/// most [`import::MAX_INPUT_BYTES`] long. `given`: the bytes of the file `path` names, read already,
/// which are shared instead of reading the path again (by the same size rule).
pub(crate) fn place_source<'a>(p: &'a Value, cmd: &str, given: Option<&Arc<Vec<u8>>>) -> Result<PlaceSource<'a>> {
    match str_param(p, "path") {
        Some(path) => {
            let bytes = match given {
                Some(bytes) => {
                    // The roots in force now still apply to the path, though it is not read again.
                    #[cfg(not(target_arch = "wasm32"))]
                    super::may_read(path)?;
                    let explicit = named(p, cmd)?.is_some();
                    if bytes.len() > import::MAX_INPUT_BYTES {
                        let format = detect(path, bytes.get(..SNIFF_BYTES).unwrap_or(bytes));
                        let plugin_only = format.is_none() && importer_reads(&extension(path), Mode::Place);
                        let extension_only = format.is_some_and(|f| f.id == "freehand")
                            && handles_extension(path, Mode::Place)
                            && !built_in(detect(path, bytes), bytes);
                        if explicit || plugin_only || extension_only {
                            return Err(too_large(path, Mode::Place));
                        }
                    }
                    Arc::clone(bytes)
                }
                None => super::share_file(read_path_for(path, p, Mode::Place, cmd)?),
            };
            Ok(PlaceSource { name: path, bytes, path: Some(path) })
        }
        None => {
            check_data_for(p, Mode::Place, cmd)?;
            let Source { name, bytes, path } = super::source(p, cmd)?;
            Ok(PlaceSource { name, bytes: super::share_file(bytes), path })
        }
    }
}

/// The file [`place_source`] gives, with shared ownership of its bytes during placement.
pub(crate) struct PlaceSource<'a> {
    pub name: &'a str,
    pub bytes: Arc<Vec<u8>>,
    pub path: Option<&'a str>,
}

/// What [`read`] gives: the importer's format, the new document, its objects' ids, the artboards
/// the importer returned and its warnings.
type Read = (&'static Format, Document, Vec<NodeId>, Vec<import::OutArtboard>, Vec<String>);

/// The file `name` (`file`) read by importer `plugin` for `mode` with command `cmd`'s params
/// `p` (`params`: the importer's own parameters) → the importer's format, a new document holding its
/// objects (on its first layer, or in the layers the importer returned), their ids, the artboards
/// the importer returned, and its warnings. A parameter that the importer does not declare is refused before it runs,
/// except in a saved step that plays ([`crate::cmd::params::check_plugin_params`]).
fn read(name: &str, file: FileSource<'_>, path: Option<&str>, plugin: &Plugin, p: &Value, cmd: &str, mode: Mode) -> Result<Read> {
    let m = plugin.manifest();
    let format = format(&export::format_id(&m.id)).filter(|f| f.read).ok_or_else(|| err(vectorcraft_plugins::Error::NotFound(m.id.clone())))?;
    let (ext, stem) = (extension(name), file_stem(name));
    let source = import::Source { extension: &ext, name: &stem };
    let params = p.get("params").cloned().unwrap_or(Value::Null);
    crate::cmd::params::check_plugin_params(cmd, "params.", &m.params, &params, &[])?;
    let imported = import::run_file(plugin, file, &params, source, mode);
    // What the importer made of a file that changed meanwhile may mix two versions of it.
    file.finish()?;
    let imported = imported.map_err(|e| match e {
        vectorcraft_plugins::Error::Cancelled => EngineError::Cancelled,
        vectorcraft_plugins::Error::Params(why) => bad(cmd, why),
        e => failed(mode, name, e),
    })?;
    let mut doc = Document::new(1.0, 1.0);
    let layer = doc.layers.first().map(|l| l.id);
    let art = crate::cmd::plugin::MappedArt::default();
    let admit = |d: &Document, fx: &[vectorcraft_doc::Effect], n: &vectorcraft_doc::Node| crate::cmd::plugin::admit_effects(cmd, &art, d, fx, n);
    let mut warnings = Vec::new();
    let (ids, artboards) = if imported.paths_only() {
        let paths = imported.objects.into_iter().filter_map(|o| if let ImportObject::Path(o) = o { Some(o) } else { None }).collect();
        (objects::apply_output(&mut doc, &[], paths, layer, &admit).map_err(|e| failed(mode, name, e))?, Vec::new())
    } else {
        let ids = build(&mut doc, imported.objects, imported.layers, path, &admit, &mut warnings).map_err(|e| failed(mode, name, e))?;
        (ids, imported.artboards)
    };
    warnings.splice(0..0, imported.warnings);
    Ok((format, doc, ids, artboards, warnings))
}

/// The file `src` read by importer `plugin` to place it, with `file.place`'s params
/// `p` (errors of command `cmd`) → the importer's format, the document holding its objects in its
/// layers, and its warnings; artboards the importer returned are left out. Importer `plugin`'s
/// manifest must set `place`.
pub(in crate::cmd) fn read_for_place(src: PlacedFile<'_>, plugin: &Plugin, p: &Value, cmd: &str) -> Result<(&'static Format, Document, Vec<String>)> {
    let (format, mut doc, _, _, mut warnings) = read(src.name, src.file, src.path, plugin, p, cmd, Mode::Place)?;
    let base = crate::cmd::links::LinkBase::file(src.path);
    let links = crate::cmd::links::resolve(&mut doc, base, false, false);
    vectorcraft_doc::cancel::check()?;
    // The relative paths belonged to the placed file. Saving rebases them to the destination.
    doc.update_links_where(|link| link.relative.is_some(), |link| link.relative = None);
    warnings.extend(links.missing.iter().filter_map(|row| row["name"].as_str()).map(|name| format!("Linked image '{name}' shows its preview.")));
    warnings.extend(links.warnings);
    Ok((format, doc, warnings))
}

/// The file `name` (`file`) read by importer `plugin` with `document.open`'s params `p`
/// (`params`: the importer's own parameters) into a new document, its artboard the bounds of what
/// the importer returned.
pub(super) fn load(name: &str, file: FileSource<'_>, path: Option<&str>, plugin: &Plugin, p: &Value) -> Result<Loaded> {
    let (format, mut doc, ids, artboards, warnings) = read(name, file, path, plugin, p, C, Mode::Import)?;
    if artboards.is_empty() {
        if let (Some(bounds), Some(board)) = (doc.bounds_of(&ids, true), doc.artboards.first_mut()) {
            board.rect = artboard_rect(bounds);
        }
        doc.recenter_canvas();
    } else {
        set_artboards(&mut doc, artboards);
    }
    doc.title = file_name(name);
    Ok(Loaded {
        visual_mismatch: false,
        doc,
        format,
        warnings,
        restored: false,
        converted: false,
        preview_only: false,
        eps_preview: false,
        editing_data: false,
        editor_copy: false,
        text_as: vectorcraft_pdf::TextAs::default(),
        native_pdf_compatible: None,
        native_has_preview: false,
        svg_physical_size: false,
        native_editable_eps: false,
        icc_left_out: false,
        image_profile: None,
        inks: None,
        layers_unread: false,
        svg_placeholders: vec![],
    })
}

/// Puts `objects`, what an importer at plug-in API level 4 returned, into `doc`, a new document of
/// one layer: in `layers`, bottom first, each holding the objects it lists in their order, or all in
/// that one layer when there are none. Paths are made as a filter's new ones are (their effects let
/// in by `admit`), type is laid out, and each image is stored in the document as a PNG of its
/// pixels. A warning for type whose font isn't there, or doesn't have its style, goes to `warnings`.
/// An object that reaches more than [`MAX_COORD`] from the origin is an error. Returns the objects'
/// ids in order.
fn build(
    doc: &mut Document,
    objects: Vec<ImportObject>,
    layers: Vec<import::OutLayer>,
    path: Option<&str>,
    admit: objects::AdmitEffects,
    warnings: &mut Vec<String>,
) -> std::result::Result<Vec<NodeId>, String> {
    let count = objects.len();
    let first = doc.layers.first().map(|l| (**l).clone());
    let first = first.unwrap_or_else(|| Node::layer(doc.alloc_id(), "Layer 1", LayerColor::Preset(0)));
    let mut members = Vec::with_capacity(count);
    let mut ids = Vec::with_capacity(count);
    let mut fonts = std::collections::BTreeSet::new();
    for (i, o) in objects.into_iter().enumerate() {
        let at = format!("objects[{i}]");
        let node = match o {
            ImportObject::Path(o) => objects::new_object(doc, o, &at, admit).map_err(|e| e.to_string())?,
            ImportObject::Type(t) => {
                let node = type_node(doc, t);
                if let NodeKind::Text(t) = &node.kind {
                    fonts.extend(t.runs.iter().flat_map(crate::cmd::fonts::run_fonts));
                }
                node
            }
            ImportObject::Image(im) => image_node(doc, im, path, warnings).map_err(|e| e.to_string())?,
        };
        if node.geometric_bounds().is_some_and(|b| ![b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.is_finite() && v.abs() <= MAX_COORD)) {
            return Err(format!("plug-in output: {at}: it reaches more than {MAX_COORD} pt from the origin"));
        }
        ids.push(node.id);
        members.push(Some(Arc::new(node)));
    }
    doc.layers = if layers.is_empty() {
        let mut layer = first;
        if let Some(children) = layer.children_mut() {
            *children = members.into_iter().flatten().collect();
        }
        vec![Arc::new(layer)]
    } else {
        layers.into_iter().enumerate().map(|(li, l)| build_layer(doc, l, li, &mut members)).collect::<std::result::Result<Vec<_>, _>>()?
    };
    if doc.too_deep(None) {
        return Err(format!("plug-in output: objects nested more than {} deep", vectorcraft_doc::MAX_DEPTH));
    }
    warnings.extend(crate::cmd::fonts::set_font_warnings(fonts));
    Ok(ids)
}

/// Assemble the validated layer tree, consuming each object at its one position.
fn build_layer(doc: &mut Document, l: import::OutLayer, index: usize, members: &mut [Option<Arc<Node>>]) -> std::result::Result<Arc<Node>, String> {
    let mut layer = Node::layer(doc.alloc_id(), &l.name, LayerColor::Preset((index % LAYER_COLORS.len()) as u8));
    layer.visible = l.visible;
    layer.locked = l.locked;
    let mut children = Vec::with_capacity(l.children.len());
    for (i, child) in l.children.into_iter().enumerate() {
        children.push(match child {
            import::OutLayerChild::Object(k) => {
                members.get_mut(k).and_then(Option::take).ok_or_else(|| format!("plug-in output: object {k} must be in exactly one layer"))?
            }
            import::OutLayerChild::Layer(child) => build_layer(doc, child, i, members)?,
        });
    }
    if let Some(c) = layer.children_mut() {
        *c = children;
    }
    Ok(Arc::new(layer))
}

/// Editable type `t` as a new node of `doc`, in [Normal Character Style] with the face, size and fill
/// `t` gives, laid out.
fn type_node(doc: &mut Document, t: import::OutType) -> Node {
    let mut style = crate::cmd::textstyles::normal_char_style(doc);
    style.font_version = None;
    style.font_axes.clear();
    style.font_family = t.font_family;
    match t.font_style {
        Some(s) => style.font_style = s,
        None => {
            style.font_style = CharStyle::default().font_style;
            crate::cmd::textedit::fit_font_style(&mut style);
        }
    }
    style.size = t.font_size;
    if let Some(fill) = t.fill {
        style.fill = fill;
    }
    let mut text = TextObject::point(Point::ZERO, &t.text, style);
    if let Some(rect) = t.frame {
        text.set_new_frame(craft_geom::shapes::rectangle(rect));
    } else if let Some(on_path) = t.on_path {
        text.kind = vectorcraft_doc::TextKind::OnPath { path: on_path.path, start: on_path.start, end: on_path.end };
    }
    text.xf = t.transform;
    text.para = crate::cmd::create::new_type_para();
    text.system_layout = doc.setup.system_layout;
    crate::cmd::typecmd::refresh_bounds(&mut text);
    let mut n = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
    n.name = t.name;
    n
}

/// Image `im` as a new node of `doc`, its PNG used as a preview when the source supplies a link.
fn image_node(doc: &mut Document, im: import::OutImage, source: Option<&str>, warnings: &mut Vec<String>) -> Result<Node> {
    let pixels = image::RgbaImage::from_raw(im.width, im.height, im.rgba).ok_or_else(|| err("the image's pixels don't match its size"))?;
    let stored = super::load::as_png(pixels, None, None)?;
    let link = im.linked_path.and_then(|path| {
        let source = source?;
        let resolved = match super::document_path(&path, Some(source)) {
            Ok(resolved) => resolved,
            Err(error) => {
                warnings.push(format!("Linked image path '{path}' was refused ({error}); the image shows its preview."));
                return None;
            }
        };
        Some(vectorcraft_doc::LinkInfo { relative: Some(path), ..vectorcraft_doc::LinkInfo::new(resolved) })
    });
    let mut blob = stored.blob;
    let key = if let Some(link) = &link {
        blob.proxy = Some(Arc::clone(&blob.bytes));
        format!("{}-{}", stored.key, vectorcraft_doc::links::hash_bytes(link.path.as_bytes()))
    } else {
        stored.key
    };
    let image = ImageObject {
        key: key.clone(),
        width: stored.width,
        height: stored.height,
        xf: im.transform,
        link,
        placement: Default::default(),
        pixels: None,
    };
    doc.images.insert(key, blob);
    let mut n = Node::new(doc.alloc_id(), NodeKind::Image(Box::new(image)));
    n.name = im.name;
    Ok(n)
}

/// Gives `doc` the artboards `boards` an importer returned, in order, in place of its one.
fn set_artboards(doc: &mut Document, boards: Vec<import::OutArtboard>) {
    let Some(template) = doc.artboards.first().cloned() else { return };
    doc.artboards =
        boards.into_iter().zip(1u32..).map(|(b, id)| vectorcraft_doc::Artboard { id, name: b.name, rect: b.rect, ..template.clone() }).collect();
    doc.recenter_canvas();
}

/// The artboard of art with bounds `r`: `r` within ±[`MAX_COORD`], at least 1 pt wide and high
/// about its center (the artboard of a single line or point). A side that would pass the edge
/// moves inward, so art at the edge keeps an artboard the document's edits accept.
fn artboard_rect(r: Rect) -> Rect {
    let side = |lo: f64, hi: f64| {
        let (lo, hi) = (lo.max(-MAX_COORD), hi.min(MAX_COORD));
        if hi - lo >= 1.0 {
            return (lo, hi);
        }
        let mid = ((lo + hi) / 2.0).clamp(-MAX_COORD + 0.5, MAX_COORD - 0.5);
        (mid - 0.5, mid + 0.5)
    };
    let ((x0, x1), (y0, y1)) = (side(r.x0, r.x1), side(r.y0, r.y1));
    Rect::new(x0, y0, x1, y1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn importer_image_preview_resolves_beside_the_source_file() {
        let dir = vectorcraft_testkit::TempDir::new("importer-linked-image");
        let source = dir.join("drawing.custom");
        let path = dir.join("mark.png");
        let original = image::RgbaImage::from_pixel(4, 4, image::Rgba([5, 90, 220, 255]));
        original.save(&path).unwrap();
        let make_image = || import::OutImage {
            width: 2,
            height: 1,
            rgba: vec![255; 8],
            linked_path: Some("mark.png".into()),
            transform: craft_geom::Affine::IDENTITY,
            name: None,
        };
        let mut doc = Document::new(20.0, 20.0);
        let fallback = image_node(&mut doc, make_image(), None, &mut Vec::new()).unwrap();
        let NodeKind::Image(fallback) = fallback.kind else { panic!("expected an image") };
        assert!(fallback.link.is_none());
        let source = source.to_str().unwrap();
        let node = image_node(&mut doc, make_image(), Some(source), &mut Vec::new()).unwrap();
        let layer = doc.layers[0].id;
        let id = doc.insert(Some(layer), 0, node).unwrap();
        let read = crate::cmd::links::resolve(&mut doc, crate::cmd::links::LinkBase::file(Some(source)), false, false);
        assert!(read.missing.is_empty());
        let NodeKind::Image(image) = &doc.node(id).unwrap().kind else { panic!("expected an image") };
        assert_eq!((image.width, image.height), (4, 4));
        assert!(!doc.images[&image.key].is_proxy());
        assert_eq!(doc.node(id).unwrap().geometric_bounds(), Some(Rect::new(0.0, 0.0, 2.0, 1.0)));
    }
}
