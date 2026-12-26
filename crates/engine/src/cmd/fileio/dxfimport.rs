//! Opening and placing DXF and DWG drawings: the `dxf` options `document.open` and `file.place` read
//! (layout, scale or fit, lineweights, centring, merged layers, the files of external references)
//! and `document.dxfInfo` (layouts, layers, units, external references) for the DXF Import Options
//! dialog. The drawings external references name are read from disk ([`read_xref`]).

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{Value, json};
use vectorcraft_cad::{ImportOptions, XrefFile, Xrefs};
use vectorcraft_doc::{Document, Unit};

use super::super::{CommandSpec, Result, Session, always, bad, cmd};
use super::{document_path, err, file_stamp, read_file_head, source};

pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        query "document.dxfInfo",
        "DXF Info",
        [],
        None,
        "{path} or {name?, dataBase64} what a DXF or DWG drawing holds → {version (2018, R12…; a DWG's is that of the DXF it converts to), units (its drawing unit: Millimeters, Inches, Unitless…), layouts: [\"Model\", paper layouts…], layers: [name…], xrefs: [{name, path (as stored), found (the file found at its stored path as document.open looks for it, or null; the file is not read and xrefPaths is not applied, so an import can still leave it out), checked (false past the first 256 references with a stored path: found is null because the file was not looked for, not because it is missing)}] (its external references and overlays), unit, scale (the default ratio: 1 unit = scale drawing units, the drawing at 1:1)}",
        always,
        dxf_info
    )]
}

/// The `dxf` params, as they come.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Params {
    layout: Option<String>,
    fit: Option<bool>,
    fit_to: Option<[f64; 2]>,
    unit: Option<String>,
    scale: Option<f64>,
    scale_lineweights: Option<bool>,
    center: Option<bool>,
    merge_layers: Option<bool>,
    xref_paths: Option<BTreeMap<String, String>>,
}

/// The DXF import options in `p` (the `dxf` object of `document.open` and `file.place`).
pub fn options(cmd: &str, p: Option<&Value>) -> Result<ImportOptions> {
    let d = ImportOptions::default();
    let Some(p) = p.filter(|v| !v.is_null()) else { return Ok(d) };
    if !p.is_object() {
        return Err(bad(cmd, "dxf must be an object of DXF import options"));
    }
    let q = Params::deserialize(p).map_err(|e| bad(cmd, format!("dxf: {e}")))?;
    let unit = match q.unit.as_deref() {
        None => None,
        Some(u) => Some(Unit::named(u).ok_or_else(|| bad(cmd, format!("dxf unit `{u}`: a unit such as mm, cm, in or pt")))?),
    };
    if let Some(s) = q.scale
        && !(s.is_finite() && vectorcraft_cad::SCALE_RANGE.contains(&s))
    {
        return Err(bad(cmd, format!("dxf scale must be a positive number up to {}, not {s}", vectorcraft_cad::SCALE_RANGE.end())));
    }
    let fit_to = match q.fit_to {
        None => d.fit_to,
        Some([w, h]) if w > 0.0 && h > 0.0 && w.max(h) <= crate::MAX_COORD => (w, h),
        Some(_) => return Err(bad(cmd, "dxf fitTo must be [width, height], positive")),
    };
    let given = q.xref_paths.unwrap_or_default();
    if let Some((name, _)) = given.iter().find(|(n, p)| n.trim().is_empty() || p.trim().is_empty()) {
        return Err(bad(cmd, format!("dxf xrefPaths: `{name}` must name an external reference and give a file's path")));
    }
    // A relative path is taken from the working folder, as the path of the file opened is.
    let xref_paths: Vec<(String, String)> = given.into_iter().map(|(n, p)| (n, super::absolute_path(&p))).collect();
    // Reference names match in any case, so two names that differ only in case must give one file.
    // On Windows `\` and `/` both separate folders, so they spell the same file. `.` segments and
    // repeated separators before the file name are dropped from a local path; a network, device or
    // verbatim path (starting `//` or `\\`) is compared as written. The folders named must
    // otherwise be spelled alike, since nested references are looked for from the folder the path
    // names.
    let spelled = |p: &str| {
        let p = if cfg!(windows) { p.replace('\\', "/") } else { p.to_string() };
        if p.starts_with("//") {
            return p;
        }
        let lead = if p.starts_with('/') { "/" } else { "" };
        let segments: Vec<&str> = p.split('/').collect();
        let last = segments.len().saturating_sub(1);
        // A trailing `/` or `/.` asks for a folder, so it is kept.
        let kept = |(i, s): &(usize, &str)| *i == last || !(s.is_empty() || *s == ".");
        let parts: Vec<&str> = segments.into_iter().enumerate().filter(kept).map(|(_, s)| s).collect();
        format!("{lead}{}", parts.join("/"))
    };
    let mut by_name: BTreeMap<String, String> = BTreeMap::new();
    for (name, path) in &xref_paths {
        let path = spelled(path);
        if let Some(other) = by_name.insert(name.to_uppercase(), path.clone())
            && other != path
        {
            return Err(bad(cmd, format!("dxf xrefPaths: `{name}` names a reference another entry gives a different file")));
        }
    }
    Ok(ImportOptions {
        layout: q.layout.filter(|l| !l.trim().is_empty()),
        fit: q.fit.unwrap_or(d.fit),
        fit_to,
        unit,
        scale: q.scale,
        scale_lineweights: q.scale_lineweights.unwrap_or(d.scale_lineweights),
        center: q.center.unwrap_or(d.center),
        merge_layers: q.merge_layers.unwrap_or(d.merge_layers),
        xref_paths,
    })
}

/// Import a DXF or DWG drawing, the one at `path` when it has one → the document and import notes.
/// Its external references draw the drawings found by [`read_xref`].
pub(super) fn import(bytes: &[u8], o: &ImportOptions, path: Option<&str>) -> Result<(Document, Vec<String>)> {
    let r = import_drawing(bytes, o, path).map_err(err)?;
    Ok((r.document, r.warnings))
}

/// [`vectorcraft_cad::import_with`] of the drawing at `path` (when it has one; a path relative to
/// the working folder is made absolute), its external references read by [`read_xref`] and
/// [`read_given_xref`].
pub fn import_drawing(bytes: &[u8], o: &ImportOptions, path: Option<&str>) -> std::result::Result<vectorcraft_cad::Imported, String> {
    let path = path.map(super::absolute_path);
    vectorcraft_cad::import_with(bytes, o, &Xrefs { path: path.as_deref(), read: &read_xref, given: &read_given_xref, identity: &file_identity })
}

/// The most bytes of DXF the referenced DWG conversions a preview keeps may hold together
/// ([`import_drawing_held`]).
pub const MAX_HELD_BYTES: usize = 512 << 20;

/// A drawing imported for a preview, the referenced DWG conversions kept for the dialog's later
/// reads, and why Open and Place refuse the drawing with these options, when they do: a drawing
/// that can't come in at a set scale is fitted instead, so a preview still shows its art and
/// references.
pub type PreviewDrawing = (vectorcraft_cad::Imported, Vec<vectorcraft_cad::dwg::Held>, Option<String>);

/// Import a preview, keeping referenced DWG conversions for the dialog's later reads, up to
/// [`MAX_HELD_BYTES`] of DXF: Open or Place converts the others again.
pub fn import_drawing_held(bytes: &[u8], o: &ImportOptions, path: Option<&str>) -> std::result::Result<PreviewDrawing, String> {
    import_drawing_held_within(bytes, o, path, MAX_HELD_BYTES)
}

/// [`import_drawing_held`], keeping conversions of at most `budget` bytes of DXF together.
pub(super) fn import_drawing_held_within(
    bytes: &[u8],
    o: &ImportOptions,
    path: Option<&str>,
    budget: usize,
) -> std::result::Result<PreviewDrawing, String> {
    let held = std::cell::RefCell::new(HeldConversions::default());
    let keep = |file: XrefFile| {
        if let XrefFile::Read { bytes, .. } = &file
            && vectorcraft_cad::dwg::is_dwg(bytes)
        {
            held.borrow_mut().found(bytes);
            if let Ok(conversion) = vectorcraft_cad::dwg::hold(bytes) {
                held.borrow_mut().add(bytes, conversion, budget);
            }
        }
        file
    };
    let path = path.map(super::absolute_path);
    let xrefs = Xrefs {
        path: path.as_deref(),
        read: &|stored, from, max| keep(read_xref(stored, from, max)),
        given: &|path, max| keep(read_given_xref(path, max)),
        identity: &file_identity,
    };
    let (imported, refused) = vectorcraft_cad::import_or_fitted(bytes, o, &xrefs)?;
    Ok((imported, held.into_inner().kept, refused))
}

/// The referenced DWG conversions a preview import holds.
#[derive(Default)]
pub(super) struct HeldConversions {
    /// Conversions kept for the dialog's later reads, within the budget.
    pub kept: Vec<vectorcraft_cad::dwg::Held>,
    /// How many bytes of DXF `kept` holds.
    charged: usize,
    /// The hash and length of the DWG bytes of each of `kept`.
    kept_keys: Vec<(u64, usize)>,
    /// The last conversion past the budget, by a hash and the length of its DWG bytes. The import
    /// reads each drawing right after it is found, so this is held only until another DWG drawing
    /// is found ([`HeldConversions::found`]).
    pub reading: Option<((u64, usize), vectorcraft_cad::dwg::Held)>,
}

/// A hash and the length of `bytes`.
fn bytes_key(bytes: &[u8]) -> (u64, usize) {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut h);
    (h.finish(), bytes.len())
}

impl HeldConversions {
    /// The import found a DWG drawing of `bytes`: the last conversion past the budget is let go
    /// before another drawing is converted, and kept for the same drawing or one `kept` holds,
    /// which needs no conversion.
    pub fn found(&mut self, bytes: &[u8]) {
        let Some((key, _)) = &self.reading else { return };
        let found = bytes_key(bytes);
        if *key != found && !self.kept_keys.contains(&found) {
            self.reading = None;
        }
    }

    /// Hold `conversion` of `bytes`: in `kept` while `budget` bytes of DXF allow it, else until
    /// another drawing is found.
    pub fn add(&mut self, bytes: &[u8], conversion: vectorcraft_cad::dwg::Held, budget: usize) {
        // A drawing referenced again shares the conversion already kept: it is charged once.
        if self.kept.iter().any(|h| h.same(&conversion)) {
            return;
        }
        let total = self.charged.saturating_add(conversion.dxf_len());
        if total <= budget {
            self.charged = total;
            self.kept.push(conversion);
            self.kept_keys.push(bytes_key(bytes));
        } else {
            self.reading = Some((bytes_key(bytes), conversion));
        }
    }
}

/// The identity of the file at `path`: on Unix its device and inode, so every name of one file
/// (a hard link included) gives the same identity; elsewhere the path with links and `..` resolved.
/// `path` itself when the file can't be looked up.
fn file_identity(path: &str) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let Ok(m) = std::fs::metadata(path) {
            return format!("file:{}:{}", m.dev(), m.ino());
        }
    }
    std::fs::canonicalize(path).ok().and_then(|p| p.into_os_string().into_string().ok()).unwrap_or_else(|| path.to_string())
}

/// The paths an external reference's `stored` path is looked for at, in order: as stored (a
/// relative one from the folder of the drawing at `from`), with `\` read as a folder separator, and
/// its file name alone in that folder.
fn candidates(stored: &str) -> Vec<String> {
    let mut out = vec![stored.to_string()];
    let slashed = stored.replace('\\', "/");
    if slashed != stored {
        out.push(slashed.clone());
    }
    if let Some(name) = slashed.rsplit('/').next().filter(|n| !n.is_empty() && *n != slashed) {
        out.push(name.to_string());
    }
    out
}

/// The file an external reference's `stored` path names, found from the drawing at `from` (a path
/// relative to the working folder is made absolute) as the import finds it ([`read_xref`]).
pub fn find_xref(stored: &str, from: Option<&str>) -> Option<String> {
    let from = from.map(super::absolute_path);
    locate(stored, from.as_deref()).map(|(path, _)| path)
}

/// The file an external reference's `stored` path names, found from the drawing at `from`
/// ([`candidates`]), and its size.
fn locate(stored: &str, from: Option<&str>) -> Option<(String, u64)> {
    candidates(stored).into_iter().find_map(|c| {
        let path = document_path(&c, from).ok()?;
        let (size, _) = file_stamp(&path)?;
        Some((path, size))
    })
}

/// The drawing an external reference's `stored` path names, found from the drawing at `from`, when
/// it holds at most `max` bytes ([`vectorcraft_cad::Xrefs::read`]).
pub fn read_xref(stored: &str, from: Option<&str>, max: u64) -> XrefFile {
    let Some((path, size)) = locate(stored, from) else { return XrefFile::NotFound };
    read_found(path, size, max)
}

/// The drawing at `path`, a path the user gave for an external reference, when it holds at most
/// `max` bytes ([`vectorcraft_cad::Xrefs::given`]). It is read as a file the user opens is: the
/// rules for paths stored in drawings don't apply.
pub fn read_given_xref(path: &str, max: u64) -> XrefFile {
    let Some((size, _)) = file_stamp(path) else { return XrefFile::NotFound };
    read_found(path.to_string(), size, max)
}

/// The file at `path`, `size` bytes, when it holds at most `max` bytes.
fn read_found(path: String, size: u64, max: u64) -> XrefFile {
    if size > max {
        return XrefFile::TooLarge { path };
    }
    // The file can grow after it is measured: at most one byte past `max` is read.
    let limit = usize::try_from(max).unwrap_or(usize::MAX).saturating_add(1);
    match read_file_head(&path, limit) {
        Ok(bytes) if bytes.len() as u64 > max => XrefFile::TooLarge { path },
        Ok(bytes) => XrefFile::Read { path, bytes },
        Err(_) => XrefFile::NotFound,
    }
}

/// A note for each linked image of a DXF, DWG or FreeHand drawing whose file is missing (the `missing` rows
/// of [`crate::cmd::links::resolve`]): it shows a placeholder.
pub(crate) fn missing_image_notes(missing: &[Value]) -> Vec<String> {
    missing
        .iter()
        .filter_map(|row| row["name"].as_str())
        .map(|name| format!("linked image '{name}' wasn't found: a placeholder keeps its place until it is relinked"))
        .collect()
}

const INFO: &str = "document.dxfInfo";

fn dxf_info(_: &mut Session, p: &Value) -> Result<Value> {
    let src = source(p, INFO)?;
    let i = vectorcraft_cad::info(&src.bytes).map_err(err)?;
    // As many references are looked for as an import looks for; the rest are listed unchecked.
    let mut lookups = 0usize;
    let xrefs: Vec<Value> = i
        .xrefs
        .iter()
        .map(|x| {
            if x.path.is_empty() {
                return json!({"name": x.name, "path": x.path, "found": null, "checked": true});
            }
            if lookups >= vectorcraft_cad::MAX_XREF_LOOKUPS {
                return json!({"name": x.name, "path": x.path, "found": null, "checked": false});
            }
            lookups += 1;
            json!({"name": x.name, "path": x.path, "found": find_xref(&x.path, src.path), "checked": true})
        })
        .collect();
    Ok(json!({
        "version": i.version,
        "units": i.units,
        "layouts": i.layouts,
        "layers": i.layers,
        "xrefs": xrefs,
        "unit": i.unit.label(),
        "scale": i.scale,
    }))
}
