use super::access::write_file;
use super::{Encoded, EngineError, Result, Session, Value, json};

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
        let base: String = name.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '-' }).collect();
        if base.is_empty() { fallback } else { base }
    }))
}

/// [`unique_file_names`] keeping `.` in a name (an artboard called `example.artboard` exports as
/// `example.artboard.png`, #6143). A name of only dots (`.` and `..` name other folders) takes the
/// fallback, and leading dots are dashes (`.draft` would be a hidden file); the caller still runs
/// each stem through `safe_file_name`, which drops trailing periods and guards Windows device names.
pub(crate) fn unique_file_names_keeping_dots<'a>(names: impl IntoIterator<Item = (&'a str, String)>) -> Vec<String> {
    distinct_names(names.into_iter().map(|(name, fallback)| {
        let base: String = name.chars().map(|c| if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '-' }).collect();
        if base.trim_matches('.').is_empty() {
            return fallback;
        }
        // A leading dot would hide the file or folder on Unix-like systems: it is a dash, as before.
        let rest = base.trim_start_matches('.');
        format!("{}{rest}", "-".repeat(base.len() - rest.len()))
    }))
}

/// `names` with `-2`, `-3`… after a name already used (compared without case).
pub(super) fn distinct_names(names: impl IntoIterator<Item = String>) -> Vec<String> {
    distinct_names_by(names, str::to_lowercase)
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

/// Write an export's files for the destination `path` → `{path, bytes, files?, linked?, …extra}`
/// (`files`: every file when there are several; `linked`: the images it links to); with no path
/// → the same with `dataBase64` and `{name, dataBase64}` rows, named after `name`. Every path is
/// checked against the file access in force before the first file is written, so a path that
/// check refuses writes none of them. A write that fails after that check leaves the files
/// written before it.
pub(super) fn write_encoded(path: Option<&str>, name: &str, doc: &vectorcraft_doc::Document, enc: &Encoded, extra: Value) -> Result<Value> {
    let files = enc.named(doc, path.unwrap_or(name));
    let (main, linked) = files.split_at(enc.files.len());
    let row = |(name, bytes): &(String, std::borrow::Cow<[u8]>)| match path {
        Some(_) => json!(name),
        None => json!({ "name": name, "dataBase64": vectorcraft_format::base64_encode(bytes) }),
    };
    if path.is_some() {
        #[cfg(not(target_arch = "wasm32"))]
        if files.len() > 1 {
            for (p, _) in &files {
                super::access::may_write_file(p)?;
                if std::fs::metadata(p).is_ok_and(|meta| meta.permissions().readonly()) {
                    return Err(super::access::save_write_error(p, std::io::Error::from(std::io::ErrorKind::PermissionDenied)));
                }
            }
            distinct_write_targets(files.iter().map(|(p, _)| p.as_str()))?;
        }
        for (p, bytes) in &files {
            write_file(p, bytes)?;
        }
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

/// An error when two of `paths` are the same file. A link that leads nowhere is compared by the file
/// its write creates; another path whose real path cannot be found (a folder that may not be read)
/// is compared as written, and its write then reports its own error.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn distinct_write_targets<'a>(paths: impl IntoIterator<Item = &'a str>) -> Result<()> {
    // Files that exist are compared by their real paths. A file a write would create is also
    // compared with every other destination by `target_key`.
    let mut exact = std::collections::HashSet::new();
    let mut folded: std::collections::HashMap<std::path::PathBuf, bool> = std::collections::HashMap::new();
    for path in paths {
        let real = crate::file_access::resolve(path)
            .ok()
            .or_else(|| dangling_target(path))
            .or_else(|| std::path::absolute(path).ok())
            .unwrap_or_else(|| std::path::PathBuf::from(path));
        let exists = std::fs::symlink_metadata(&real).is_ok();
        let same_new_file = match folded.insert(target_key(real.clone(), FOLD_CASE), exists) {
            Some(other_exists) => !(exists && other_exists),
            None => false,
        };
        if !exact.insert(real) || same_new_file {
            return Err(EngineError::Other("output destinations resolve to the same file".into()));
        }
    }
    Ok(())
}

/// Whether file names ignore letter case: Windows and macOS file systems do by default, so `A.png`
/// and `a.png` name one file there. Files that already exist are compared by their real paths, so a
/// case-sensitive folder's `A.png` and `a.png` stay two files.
#[cfg(not(target_arch = "wasm32"))]
const FOLD_CASE: bool = cfg!(any(windows, target_os = "macos"));

/// `real` as compared with the other destinations: in lowercase when `fold_case`.
#[cfg(not(target_arch = "wasm32"))]
fn target_key(real: std::path::PathBuf, fold_case: bool) -> std::path::PathBuf {
    if fold_case { std::path::PathBuf::from(real.to_string_lossy().to_lowercase()) } else { real }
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

#[cfg(all(test, not(target_arch = "wasm32")))]
mod case_tests {
    use std::path::PathBuf;

    #[test]
    fn names_that_differ_only_in_case_are_the_same_file_where_case_is_ignored() {
        let key = |p: &str, fold| super::target_key(PathBuf::from(p), fold);
        assert_eq!(key("/out/Out.png", true), key("/out/out.png", true), "one file where case is ignored");
        assert_ne!(key("/out/Out.png", false), key("/out/out.png", false), "two files where case counts");
    }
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
pub(crate) fn with_black_output(s: &Session, p: &Value) -> Value {
    if s.prefs.black_output == "rich" { merge(p.clone(), json!({ "richBlack": true })) } else { p.clone() }
}

/// A file name for bytes handed back without a path: the document's title with `ext`.
pub(crate) fn default_name(doc: &vectorcraft_doc::Document, ext: &str) -> String {
    let stem = std::path::Path::new(&doc.title).file_stem().map(|s| s.to_string_lossy().into_owned()).filter(|s| !s.is_empty());
    format!("{}.{ext}", stem.as_deref().unwrap_or("Untitled"))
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
