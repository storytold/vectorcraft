use std::borrow::Cow;
use std::ops::Range;

use super::access::write_file;
use super::screens::MAX_WRITTEN_STEM;
use super::{Encoded, EngineError, Result, Session, Value, json};

/// `name` with each character that a file name does not take from a name in the drawing as `instead`. It
/// keeps letters, digits and the characters in `others`. It keeps a combining mark (an accent, a vowel sign
/// or a virama) that follows a letter, a digit or another kept mark, and a zero-width joiner or non-joiner
/// with a letter or mark on each side. A vowel sign that Unicode counts as alphabetic is a letter here, also
/// at the start of a name. What it returns stays the same when it is given to it again.
pub(crate) fn name_characters(name: &str, others: &str, instead: &str) -> String {
    use unicode_normalization::char::is_combining_mark;
    let mut kept = String::with_capacity(name.len());
    let mut in_word = false;
    let mut chars = name.chars().peekable();
    while let Some(c) = chars.next() {
        let joins = matches!(c, '\u{200C}' | '\u{200D}') && chars.peek().is_some_and(|&next| next.is_alphanumeric() || is_combining_mark(next));
        in_word = c.is_alphanumeric() || (in_word && (joins || is_combining_mark(c)));
        if in_word || others.contains(c) {
            kept.push(c);
        } else {
            kept.push_str(instead);
        }
    }
    kept
}

/// The characters of `name` within its first [`MAX_WRITTEN_STEM`] bytes, for a name in the drawing that
/// [`name_characters`] made a file name's. A joiner whose next letter is cut off goes too.
pub(crate) fn short_name(name: &str) -> &str {
    name[..name.floor_char_boundary(MAX_WRITTEN_STEM)].trim_end_matches(['\u{200C}', '\u{200D}'])
}

/// File-name parts for artboards `boards` of `doc`: the artboard's name with unsafe characters as
/// `-`, `Artboard-N` when unnamed, and `-2`, `-3`… after a name already used (compared without
/// case: `Icon` and `icon` are one file on most desktop file systems).
pub fn artboard_file_names(doc: &vectorcraft_doc::Document, boards: &[usize]) -> Vec<String> {
    unique_file_names(artboard_names(doc, boards))
}

/// [`artboard_file_names`] with the dots of a name kept (`example.artboard`), for Export for Screens,
/// which puts every stem through `safe_file_name` after this (trailing periods, device names).
pub(crate) fn artboard_file_names_keeping_dots(doc: &vectorcraft_doc::Document, boards: &[usize]) -> Vec<String> {
    unique_file_names_keeping_dots(artboard_names(doc, boards))
}

/// Each of `boards`' name, with the file name to use when it has none.
fn artboard_names<'a>(doc: &'a vectorcraft_doc::Document, boards: &'a [usize]) -> impl Iterator<Item = (&'a str, String)> {
    boards.iter().map(|&b| (doc.artboards.get(b).map_or("", |a| a.name.as_str()), format!("Artboard-{}", b + 1)))
}

/// File-name parts for `(name, fallback)` pairs (artboards, assets): the name with unsafe
/// characters as `-`, the fallback when it is empty, and `-2`, `-3`… after a name already used
/// (compared without case).
fn unique_file_names<'a>(names: impl IntoIterator<Item = (&'a str, String)>) -> Vec<String> {
    distinct_names(names.into_iter().map(|(name, fallback)| {
        let base = name_characters(name, "-_", "-");
        if base.is_empty() { fallback } else { short_name(&base).to_string() }
    }))
}

/// [`unique_file_names`] keeping `.` in a name (an artboard called `example.artboard` exports as
/// `example.artboard.png`, #6143). A name of only dots (`.` and `..` name other folders) takes the
/// fallback, and leading dots are dashes (`.draft` would be a hidden file); the caller still runs
/// each stem through `safe_file_name`, which drops trailing periods and guards Windows device names.
pub(crate) fn unique_file_names_keeping_dots<'a>(names: impl IntoIterator<Item = (&'a str, String)>) -> Vec<String> {
    distinct_names(names.into_iter().map(|(name, fallback)| {
        let base = name_characters(name, "-_.", "-");
        if base.trim_matches('.').is_empty() {
            return fallback;
        }
        let base = short_name(&base);
        // A leading dot would hide the file or folder on Unix-like systems: it is a dash, as before.
        let rest = base.trim_start_matches('.');
        format!("{}{rest}", "-".repeat(base.len() - rest.len()))
    }))
}

/// `names` with `-2`, `-3`… after a name already used (compared without case, as
/// [`super::screens::fold`] compares them).
pub(super) fn distinct_names(names: impl IntoIterator<Item = String>) -> Vec<String> {
    distinct_names_by(names, super::screens::fold)
}

/// `names` with `-2`, `-3`… after a name already used, two names matching when `key` gives the same
/// key for them.
pub(super) fn distinct_names_by(names: impl IntoIterator<Item = String>, key: impl Fn(&str) -> String) -> Vec<String> {
    let mut taken = std::collections::HashSet::new();
    // The next number to try for each base: a name repeated many times doesn't search the numbers
    // taken before it.
    let mut next: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    names
        .into_iter()
        .map(|base| {
            let mut name = base.clone();
            while !taken.insert(key(&name)) {
                let n = next.entry(key(&base)).or_insert(1);
                *n += 1;
                name = format!("{base}-{n}");
            }
            name
        })
        .collect()
}

/// Bytes of files that are always kept, whatever the computer's memory.
const REPLY_BYTES: u64 = 1 << 28;

/// An error when a raster export's `files` don't fit in this computer's memory beside a reply that
/// holds them as base64, and the first of several twice ([`write_encoded`]).
pub(super) fn check_encoded_reply(enc: &Encoded) -> Result<()> {
    let again = enc.files.first().filter(|_| enc.files.len() > 1).map_or(0, |(_, bytes)| bytes.len() as u64);
    check_reply(enc.files.iter().map(|(_, bytes)| bytes.len() as u64).sum(), again)
}

/// An error when `files` bytes of files don't fit in this computer's memory beside a reply that
/// holds them as base64, `again` bytes of them twice.
pub(super) fn check_reply(files: u64, again: u64) -> Result<()> {
    if files <= REPLY_BYTES {
        return Ok(());
    }
    reply_fits(files, again, vectorcraft_render::installed_memory())
}

/// An error when `files` bytes kept to pack into one ZIP file, the largest of them `largest` bytes,
/// don't fit in this computer's memory beside the ZIP.
pub(super) fn check_zip(files: u64, largest: u64) -> Result<()> {
    if files <= REPLY_BYTES {
        return Ok(());
    }
    zip_fits(files, largest, vectorcraft_render::installed_memory())
}

/// [`check_zip`] on a computer with `memory` bytes, three quarters of which may be used. A file is
/// packed on its own before it joins the ZIP. Where the memory isn't known, every size is allowed.
fn zip_fits(files: u64, largest: u64, memory: Option<u64>) -> Result<()> {
    if files <= REPLY_BYTES || memory.is_none_or(|m| 2 * files + largest <= m / 4 * 3) {
        return Ok(());
    }
    Err(EngineError::Other(format!("the files are {} MB, too large to pack into a ZIP on this computer: export them without one", files / 1_000_000)))
}

/// [`check_reply`] on a computer with `memory` bytes, three quarters of which may be used. The reply
/// is written out once more as text. Where the memory isn't known, every reply is allowed.
fn reply_fits(files: u64, again: u64, memory: Option<u64>) -> Result<()> {
    let base64 = (files + again).div_ceil(3) * 4;
    if files <= REPLY_BYTES || memory.is_none_or(|m| files + 2 * base64 <= m / 4 * 3) {
        return Ok(());
    }
    Err(EngineError::Other(format!("the export is {} MB, too large to return in a reply on this computer: export it to a file", files / 1_000_000)))
}

/// Write an export's files for the destination `path` → `{path, bytes, files?, linked?, …extra}`
/// (`files`: every file when there are several; `linked`: the images it links to); with no path
/// → the same with `dataBase64` and `{name, dataBase64}` rows, named after `name`. Every path is
/// checked against the file access in force before the first file is written, so a path that
/// check refuses writes none of them, and so does a read-only file among them
/// ([`super::refuse_read_only`]) or another program's version of the document's own file
/// ([`super::own_file::may_replace`]). The writer makes the same checks for an export of one file. A write
/// that fails after them leaves the files written before it, and so does the refusal of a path that has come
/// to lead to a file in `lossy` (as in [`super::access::write_export_file`]).
pub(super) fn write_encoded(
    path: Option<&str>,
    name: &str,
    doc: &vectorcraft_doc::Document,
    enc: &Encoded,
    extra: Value,
    lossy: Option<(&super::LossySource, &str)>,
) -> Result<Value> {
    // The files of several artboards are named after it.
    path.map_or(Ok(()), super::refuse_folder_path)?;
    let files = enc.named(doc, path.unwrap_or(name));
    let (main, linked) = files.split_at(enc.files.len());
    let row = |(name, bytes): &(String, Cow<[u8]>)| match path {
        Some(_) => json!(name),
        None => json!({ "name": name, "dataBase64": vectorcraft_format::base64_encode(bytes) }),
    };
    if path.is_some() {
        let linked_at = enc.files.len()..enc.files.len() + enc.linked.len();
        let writes = planned_writes(&files, linked_at, lossy)?;
        #[cfg(not(target_arch = "wasm32"))]
        if files.len() > 1 {
            for &(p, bytes, linked, _) in &writes {
                let check = || super::access::may_write_file(p);
                let checked = if linked { write_image_again(p, bytes, check) } else { check() };
                checked?;
                super::access::refuse_read_only(p)?;
                // A path that leads to that file now is compared as that file until it is written.
                super::own_file::may_replace(p)?;
            }
            // No file is at the path itself when each has an artboard's name.
            path.map_or(Ok(()), super::refuse_folder)?;
            distinct_write_targets(files.iter().map(|(p, _)| p.as_str()))?;
            portal_grants_only(path.unwrap_or(name), files.iter().map(|(p, _)| p.as_str()))?;
        }
        // After the check above, which names two files of the export that are one file.
        if let Some((source, cmd)) = lossy {
            let by_name = source.clone().writing(None);
            writes.iter().try_for_each(|&(path, _, _, main)| super::check_drawing_kept(if main { source } else { &by_name }, [path], cmd))?;
        }
        commit_writes(writes, lossy)?;
    }
    let Some((first, bytes)) = main.first() else { return Err(EngineError::Other("the export wrote no file".into())) };
    let mut out = match path {
        Some(_) => json!({ "path": first, "bytes": bytes.len() }),
        None => json!({ "dataBase64": vectorcraft_format::base64_encode(bytes), "bytes": bytes.len() }),
    };
    if main.len() > 1 {
        out["files"] = main.iter().map(row).collect();
    }
    if !linked.is_empty() {
        out["linked"] = linked.iter().map(row).collect();
    }
    Ok(merge(out, extra))
}

/// A file an export writes: its path and bytes, whether it is a linked image, and whether it has the
/// format of the export.
type PlannedWrite<'a> = (&'a str, &'a [u8], bool, bool);

/// Choose the writes once and check their losses before any file is written. A linked image
/// whose file already holds its bytes stays out of the write list.
fn planned_writes<'a>(
    files: &'a [(String, Cow<[u8]>)],
    linked_at: Range<usize>,
    lossy: Option<(&super::LossySource, &str)>,
) -> Result<Vec<PlannedWrite<'a>>> {
    let writes: Vec<_> = files
        .iter()
        .enumerate()
        .map(|(i, (path, bytes))| (path.as_str(), bytes.as_ref(), linked_at.contains(&i), i < linked_at.start))
        .filter(|&(path, bytes, linked, _)| !linked || !holds_bytes(path, bytes))
        .collect();
    if let Some((source, cmd)) = lossy {
        super::check_losses_kept(source, writes.iter().map(|&(path, _, _, _)| path), cmd)?;
    }
    Ok(writes)
}

/// Write only the planned files, checking for a changed destination at each write.
fn commit_writes(writes: Vec<PlannedWrite<'_>>, lossy: Option<(&super::LossySource, &str)>) -> Result<()> {
    let by_name = lossy.map(|(source, cmd)| (source.clone().writing(None), cmd));
    for (path, bytes, linked, main) in writes {
        let lossy = if main { lossy } else { by_name.as_ref().map(|(source, cmd)| (source, *cmd)) };
        let write = || super::access::write_export_file(path, bytes, None, lossy);
        if linked {
            write_image_again(path, bytes, write)?;
            note_image(path, bytes);
        } else {
            write()?;
        }
    }
    Ok(())
}

/// Whether the file at `path` holds `bytes` already: a plain file of their size that is not
/// read-only (a read-only file is refused as a write target), which the file access in force lets
/// this read, holding them. A file of another size is not read.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn holds_bytes(path: &str, bytes: &[u8]) -> bool {
    if super::may_read(path).is_err() {
        return false;
    }
    let same_size =
        std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file() && !meta.permissions().readonly() && meta.len() == bytes.len() as u64);
    same_size && std::fs::read(path).is_ok_and(|held| held == bytes)
}

/// Whether the file at `path` holds `bytes` already: never on the web, which writes no files.
#[cfg(target_arch = "wasm32")]
pub(super) fn holds_bytes(_: &str, _: &[u8]) -> bool {
    false
}

/// Records the completed write of an image that an SVG, DXF or DWG file links to for
/// [`write_image_again`].
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn note_image(path: &str, bytes: &[u8]) {
    crate::file_access::note_contents(path, bytes);
}

/// Notes nothing on the web, which writes no files.
#[cfg(target_arch = "wasm32")]
pub(super) fn note_image(_: &str, _: &[u8]) {}

/// Runs `f` with the write-again flag set when the file at `path` can be written, has the size of
/// `bytes`, cannot be read, and the batch's last noted write to it is of `bytes`.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn write_image_again<T>(path: &str, bytes: &[u8], f: impl FnOnce() -> T) -> T {
    let again = crate::file_access::check_write_unguarded(path).is_ok()
        && std::fs::metadata(path).is_ok_and(|meta| meta.len() == bytes.len() as u64)
        && (super::may_read(path).is_err() || std::fs::File::open(path).is_err())
        && crate::file_access::wrote_contents(path, bytes);
    crate::file_access::writing_again(again, f)
}

/// Runs `f` on the web, which writes no files.
#[cfg(target_arch = "wasm32")]
pub(super) fn write_image_again<T>(_: &str, _: &[u8], f: impl FnOnce() -> T) -> T {
    f()
}

/// An error when two of `paths` are the same file. A link that leads nowhere is compared by the file
/// its write creates; another path whose real path cannot be found (a folder that may not be read)
/// is compared as written, and its write then reports its own error. Two names in one folder that
/// differ only in letter case or in their Unicode normalization are treated as the same file on every volume.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn distinct_write_targets<'a>(paths: impl IntoIterator<Item = &'a str>) -> Result<()> {
    let mut targets = std::collections::HashSet::new();
    for path in paths {
        let real = crate::file_access::resolve(path)
            .ok()
            .or_else(|| dangling_target(path))
            .or_else(|| std::path::absolute(path).ok())
            .unwrap_or_else(|| std::path::PathBuf::from(path));
        let key = match (real.parent(), real.file_name().and_then(|n| n.to_str())) {
            (Some(dir), Some(name)) => dir.join(super::screens::fold(name)),
            _ => real,
        };
        if !targets.insert(key) {
            return Err(EngineError::Other("output destinations resolve to the same file".into()));
        }
    }
    Ok(())
}

/// Whether `path` is a file in a folder of the document portal (`/run/user/<uid>/doc/<id>/<name>`
/// or `/run/flatpak/doc/<id>/<name>`), where the save panel's answers point in a Flatpak sandbox.
/// The portal puts only the name the panel answered into the folder picked in it: a file written
/// there under another name is written without an error, and the folder gets only a hidden
/// `.xdp-` file in its place. Empty and `.` components are ignored, so `/run/user/1000/doc/a1b2/./poster.png`
/// is the same file as `/run/user/1000/doc/a1b2/poster.png`; a path that ends in `/` or `/.` names a folder,
/// and a path with a `..` component anywhere, the document's folder or the file included, is not recognized.
pub fn in_document_portal(path: &str) -> bool {
    if path.ends_with('/') || path.ends_with("/.") || path.split('/').any(|c| c == "..") {
        return false;
    }
    let path = without_dot_components(path);
    let path = path.as_str();
    let rest = path.strip_prefix("/run/flatpak/doc/").or_else(|| {
        let (uid, rest) = path.strip_prefix("/run/user/")?.split_once('/')?;
        if uid.is_empty() || !uid.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        rest.strip_prefix("doc/")
    });
    rest.and_then(|r| r.split_once('/')).is_some_and(|(id, name)| !id.is_empty() && !name.is_empty() && !name.contains('/'))
}

/// `path` with its empty and `.` components left out (`/run//doc/./a` becomes `/run/doc/a`), which
/// name the same file. `..` components are kept: a link before one changes the folder it leads to.
fn without_dot_components(path: &str) -> String {
    let parts: Vec<&str> = path.split('/').filter(|c| !c.is_empty() && *c != ".").collect();
    format!("{}{}", if path.starts_with('/') { "/" } else { "" }, parts.join("/"))
}

/// An error when `path`, the file an export was asked to write, is in a folder of the document
/// portal ([`in_document_portal`]) and `paths`, the files the export writes for it, name another
/// file there: the portal keeps none of those. A spelling of `path` with other empty or `.`
/// components counts as `path`. Checked before any file is written.
pub fn portal_grants_only<'a>(path: &str, paths: impl IntoIterator<Item = &'a str>) -> Result<()> {
    if !in_document_portal(path) {
        return Ok(());
    }
    let granted = without_dot_components(path);
    let others = paths.into_iter().filter(|p| without_dot_components(p) != granted).count();
    if others == 0 {
        return Ok(());
    }
    let name = path.rsplit('/').next().unwrap_or(path);
    if others == 1 {
        return Err(EngineError::Other(format!(
            "{path}: the file chooser lets the app write only “{name}” in this folder, and this export writes {others} other file \
             with it (a file per artboard, linked images, an image map or a web page's images): change the options so that the \
             export writes only “{name}”; for a file per artboard, Export for Screens writes into a folder"
        )));
    }
    Err(EngineError::Other(format!(
        "{path}: the file chooser lets the app write only “{name}” in this folder, and this export writes {others} other files \
         with it (a file per artboard, linked images, an image map or a web page's images): change the options so that the \
         export writes only “{name}”; for a file per artboard, Export for Screens writes into a folder"
    )))
}

/// Whether a file an export is about to write may not be replaced without asking
/// ([`Session::replace_check`]); callable from any thread.
pub type ReplaceCheck = std::sync::Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// The files among `paths`, those an export is about to write, that `check` says to ask about. A
/// path outside the automation roots in force is not one of them: writing it is refused.
pub fn replaced<'a>(check: Option<&ReplaceCheck>, paths: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let Some(check) = check else { return Vec::new() };
    let may_write = |p: &str| crate::file_access::check_write_unrecorded(p).is_ok();
    paths.into_iter().filter(|p| may_write(p) && check(p)).map(str::to_string).collect()
}

/// The reply of an export that writes nothing because it would replace `files`.
pub(crate) fn replaces_reply(files: &[String]) -> Value {
    json!({ "replaces": files })
}

/// The file a write to `path` creates when `path` is a link (or a chain of at most 40 links) that
/// leads to a file that does not exist yet.
#[cfg(not(target_arch = "wasm32"))]
fn dangling_target(path: &str) -> Option<std::path::PathBuf> {
    let mut at = std::path::PathBuf::from(path);
    let mut followed = false;
    for _ in 0..40 {
        if !std::fs::symlink_metadata(&at).is_ok_and(|m| m.file_type().is_symlink()) {
            break;
        }
        let next = std::fs::read_link(&at).ok()?;
        at = match at.parent() {
            Some(parent) if next.is_relative() => parent.join(next),
            _ => next,
        };
        followed = true;
    }
    if !followed {
        return None;
    }
    // Resolved as the primary destination is; a name that is not UTF-8 keeps its bytes, with its
    // folder's links followed.
    match at.to_str() {
        Some(text) => crate::file_access::resolve(text).ok(),
        None => {
            let folder = std::fs::canonicalize(at.parent()?).ok()?;
            Some(folder.join(at.file_name()?))
        }
    }
    .or_else(|| std::path::absolute(&at).ok())
}

/// `a` with the fields of `b`.
pub(crate) fn merge(mut a: Value, b: Value) -> Value {
    if let (Some(a), Value::Object(b)) = (a.as_object_mut(), b) {
        a.extend(b);
    }
    a
}

/// Appearance of Black › Printing / Exporting (#394): Output All Blacks as Rich Black makes RGB
/// raster exports draw pure CMYK black as RGB black (`richBlack` on the encoder params).
pub fn with_black_output(s: &Session, cmd: &str, p: &Value) -> Result<Value> {
    let rich = crate::cmd::switch_or(p, "richBlack", s.prefs.black_output == "rich", cmd)?;
    Ok(merge(p.clone(), json!({ "richBlack": rich })))
}

/// A file name for bytes handed back without a path: `stem`, the name the document's title gives a
/// file ([`crate::DocState::title_file_stem`]), with `ext`, or `Untitled` for one that is empty or
/// only periods.
pub(crate) fn default_name(stem: &str, ext: &str) -> String {
    format!("{}.{ext}", if stem.trim_matches('.').is_empty() { "Untitled" } else { stem })
}

/// Write `bytes` to `path` → `{path, bytes, …extra}`; with no path → `{dataBase64, bytes, …extra}`.
pub(crate) fn write_or_return(path: Option<&str>, bytes: &[u8], extra: Value) -> Result<Value> {
    let out = match path {
        Some(path) => {
            write_file(path, bytes)?;
            json!({ "path": path, "bytes": bytes.len() })
        }
        None => json!({ "dataBase64": vectorcraft_format::base64_encode(bytes), "bytes": bytes.len() }),
    };
    Ok(merge(out, extra))
}

/// [`write_or_return`] after checking source losses and checking the drawing against the
/// formats of the write and the target name.
pub(crate) fn write_kept_or_return(path: Option<&str>, bytes: &[u8], extra: Value, lossy: Option<&super::LossySource>, cmd: &str) -> Result<Value> {
    if let (Some(path), Some(source)) = (path, lossy) {
        super::check_files_not_lossy_overwrite(source, [path], cmd)?;
    }
    write_or_return(path, bytes, extra)
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    /// Names with combining marks and joiners, and what they are in a file name.
    const WORDS: &[(&str, &str)] = &[
        ("हिन्दी", "हिन्दी"),
        ("தமிழ்", "தமிழ்"),
        ("ไทยที่นี่", "ไทยที่นี่"),
        ("e\u{301}te\u{301}", "e\u{301}te\u{301}"),
        // A keycap is a digit with a variation selector and an enclosing mark.
        ("1\u{FE0F}\u{20E3}", "1\u{FE0F}\u{20E3}"),
        // A non-joiner and a joiner between letters, the latter after a virama.
        ("می\u{200C}خواهم", "می\u{200C}خواهم"),
        ("क्\u{200D}ष", "क्\u{200D}ष"),
        // At an end, doubled or beside another character they join nothing.
        ("\u{200D}a\u{200C}", "-a-"),
        ("a\u{200D}\u{200D}b", "a--b"),
        ("a\u{200C} b\u{200D}/c", "a--b--c"),
        // A mark without a letter before it.
        ("\u{301}a/\u{301}b", "-a--b"),
        // A vowel sign that Unicode counts as alphabetic.
        ("\u{93F}a/\u{93F}b", "\u{93F}a-\u{93F}b"),
        ("🖤\u{FE0F}\u{200D}🔥", "----"),
        ("a\\b:c\u{0}d\u{7F}e\u{202E}f", "a-b-c-d-e-f"),
    ];

    #[test]
    fn a_file_name_keeps_the_marks_and_joiners_of_its_letters() {
        for &(name, file) in WORDS {
            assert_eq!(name_characters(name, "-_", "-"), file, "{name:?}");
            assert_eq!(name_characters(file, "-_", "-"), file, "{name:?} again");
            assert_eq!(unique_file_names([(name, String::new())]), [file], "{name:?}");
            assert_eq!(unique_file_names_keeping_dots([(name, String::new())]), [file], "{name:?}");
        }
        assert_eq!(name_characters("a b\u{301}.c", ".", ""), "ab\u{301}.c");
    }

    /// Many file systems take 255 bytes for a name, its extension and number included.
    #[test]
    fn a_long_name_is_cut_before_it_is_numbered() {
        let accents = |count: usize| "e\u{301}".repeat(count);
        let (long, file) = (accents(100), format!("{}e", accents(66)));
        assert_eq!((short_name(&long), file.len()), (file.as_str(), 199));
        let other = format!("{long}x");
        let names = || [&long, &other].map(|name| (name.as_str(), String::new()));
        let numbered = [file.clone(), format!("{file}-2")];
        assert_eq!(unique_file_names(names()), numbered);
        assert_eq!(unique_file_names_keeping_dots(names()), numbered);
        let whole = "a".repeat(200);
        assert_eq!(short_name(&whole), whole);
        let joined = format!("{}\u{200D}b", "a".repeat(197));
        assert_eq!(short_name(&joined), "a".repeat(197), "a joiner at the end joins nothing");
    }

    /// The composed and the decomposed spelling of a name are one name to some file systems.
    #[test]
    fn two_spellings_of_one_name_are_numbered() {
        let names = ["\u{e9}", "e\u{301}", "E\u{301}", "e"].map(|name| (name, String::new()));
        assert_eq!(unique_file_names(names), ["\u{e9}", "e\u{301}-2", "E\u{301}-3", "e"]);
    }

    #[test]
    fn a_linked_image_skipped_in_preflight_stays_out_of_the_writes() {
        let dir = vectorcraft_testkit::TempDir::new("export-linked-write-list");
        let path = |name: &str| dir.join(name).to_str().unwrap().to_string();
        let main = path("poster.svg");
        let image = path("image.png");
        std::fs::write(&image, b"image").unwrap();
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 40, "height": 40})).unwrap();
        let st = s.doc_mut().unwrap();
        st.imported_from = Some(image.clone());
        st.import_losses = vec!["hidden art".into()];
        let source = super::super::lossy_source(st, &json!({})).unwrap();
        let lossy = Some((&source, "document.export"));
        let files = [(main.clone(), Cow::Borrowed(&b"export"[..])), (image.clone(), Cow::Borrowed(&b"image"[..]))];

        let writes = planned_writes(&files, 1..2, lossy).unwrap();
        std::fs::write(&image, b"later").unwrap();
        assert!(planned_writes(&files, 1..2, lossy).is_err());
        assert!(!std::path::Path::new(&main).exists());
        commit_writes(writes, lossy).unwrap();
        assert_eq!(std::fs::read(&main).unwrap(), b"export");
        assert_eq!(std::fs::read(&image).unwrap(), b"later");
    }

    #[test]
    fn write_image_again_requires_an_unreadable_file_of_the_noted_bytes() {
        use crate::file_access::{AutomationRoots, confine, is_writing_again, with_written_contents};

        let dir = vectorcraft_testkit::TempDir::new("write-image-again");
        let (file, other) = (dir.join("image.png"), dir.join("other.png"));
        let (path, never_noted) = (file.to_str().unwrap(), other.to_str().unwrap());
        let bytes = b"image";
        let roots = AutomationRoots::new(&[], &[file.parent().unwrap()]).unwrap();
        let other_root = dir.join("allowed");
        std::fs::create_dir(&other_root).unwrap();
        let other_roots = AutomationRoots::new(&[], &[&other_root]).unwrap();
        with_written_contents(|| {
            std::fs::write(path, bytes).unwrap();
            std::fs::write(never_noted, bytes).unwrap();
            note_image(path, bytes);
            confine(roots.as_ref(), || {
                assert!(write_image_again(path, bytes, is_writing_again));
                assert!(!write_image_again(path, b"other", is_writing_again), "other bytes of the same length");
                assert!(!write_image_again(never_noted, bytes, is_writing_again), "a file the batch did not note");
            });
            assert!(!write_image_again(path, bytes, is_writing_again), "a file it can read");
            confine(other_roots.as_ref(), || {
                assert!(!write_image_again(path, bytes, is_writing_again), "a file outside the write root");
            });
            std::fs::write(path, b"different length").unwrap();
            confine(roots.as_ref(), || assert!(!write_image_again(path, bytes, is_writing_again), "a file of another length"));
        });
    }

    /// A file whose permissions let this process write it but not read it counts as unreadable
    /// with no roots in force.
    #[cfg(unix)]
    #[test]
    fn write_image_again_takes_a_file_the_system_does_not_let_it_read() {
        use std::os::unix::fs::PermissionsExt as _;

        use crate::file_access::{is_writing_again, with_written_contents};

        let dir = vectorcraft_testkit::TempDir::new("write-image-again-mode");
        let file = dir.join("image.png");
        let path = file.to_str().unwrap();
        let bytes = b"image";
        std::fs::write(path, bytes).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o200)).unwrap();
        // Root reads any file.
        if std::fs::File::open(path).is_ok() {
            return;
        }
        with_written_contents(|| {
            assert!(!write_image_again(path, bytes, is_writing_again), "not noted yet");
            note_image(path, bytes);
            assert!(write_image_again(path, bytes, is_writing_again));
        });
    }

    fn folder(tag: &str) -> std::io::Result<std::path::PathBuf> {
        let d = std::env::temp_dir().join(format!("vc-export-names-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d)?;
        Ok(d)
    }

    /// A reply holds base64 copies beside the files, so files that fit in the memory can be too
    /// large to return.
    #[test]
    fn files_too_large_to_return_or_zip_are_refused() {
        const GIB: u64 = 1 << 30;
        let file = 3 * GIB / 2;
        assert!(reply_fits(file, 0, Some(8 * GIB)).is_ok());
        let e = reply_fits(file, file, Some(8 * GIB)).unwrap_err().to_string();
        assert!(e.contains("export it to a file"), "{e}");
        assert!(reply_fits(2 * file, file, Some(32 * GIB)).is_ok());
        assert!(reply_fits(2 * file, file, None).is_ok(), "unknown memory");
        assert!(reply_fits(1 << 20, 0, Some(1 << 20)).is_ok(), "a small file is always returned");
        // The files, the ZIP and the packed copy of one file.
        assert!(zip_fits(2 * GIB, GIB, Some(8 * GIB)).is_ok());
        assert!(zip_fits(3 * GIB, GIB, Some(8 * GIB)).unwrap_err().to_string().contains("ZIP"));
        assert!(zip_fits(3 * GIB, GIB, None).is_ok(), "unknown memory");
        assert!(zip_fits(1 << 20, 1 << 20, Some(1 << 20)).is_ok(), "small files are always packed");
    }

    #[test]
    fn names_differing_only_in_case_are_one_file() {
        let d = folder("case").unwrap();
        let s = |n: &str| d.join(n).to_str().unwrap().to_string();
        assert!(distinct_write_targets([s("a.svg").as_str(), s("A.svg").as_str()]).is_err());
        assert!(distinct_write_targets([s("ας.svg").as_str(), s("ΑΣ.svg").as_str()]).is_err(), "a final sigma");
        assert!(distinct_write_targets([s("S.svg").as_str(), s("ſ.svg").as_str()]).is_err(), "a long s");
        assert_eq!(distinct_names(["ας".to_string(), "ασ".to_string()]), ["ας", "ασ-2"]);
        assert!(distinct_write_targets([s("a.svg").as_str(), s("b.svg").as_str()]).is_ok());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn a_dangling_link_to_a_case_variant_of_another_destination_is_the_same_file() {
        let d = folder("link").unwrap();
        std::os::unix::fs::symlink("A.svg", d.join("side.svg")).unwrap();
        let (a, side) = (d.join("a.svg"), d.join("side.svg"));
        assert!(distinct_write_targets([a.to_str().unwrap(), side.to_str().unwrap()]).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// A destination compared by its resolved parent, including parents not yet created.
/// File names follow export folding ([`super::screens::fold`]); resolved parent identities keep their case.
pub fn export_destination_key(path: &str) -> std::path::PathBuf {
    #[cfg(not(target_arch = "wasm32"))]
    let path = crate::file_access::resolve(path)
        .ok()
        .or_else(|| dangling_target(path))
        .or_else(|| std::path::absolute(path).ok())
        .unwrap_or_else(|| std::path::PathBuf::from(path));
    #[cfg(target_arch = "wasm32")]
    let path = std::path::PathBuf::from(path);
    match (path.parent(), path.file_name().and_then(|n| n.to_str())) {
        (Some(dir), Some(name)) => dir.join(super::screens::fold(name)),
        _ => path,
    }
}
