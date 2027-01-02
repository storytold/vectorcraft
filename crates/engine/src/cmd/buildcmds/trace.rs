use std::collections::HashMap;

use vectorcraft_color::Swatch;
use vectorcraft_color::cms::{Cms, CmykLut, IccProfile, Intent, Model, lab};
use vectorcraft_doc::cmyk::{Inks, TooLarge};
use vectorcraft_doc::depth::compound_as_path;
use vectorcraft_doc::text::{MAX_TAKEN_WRAP, wrap_outline_units};
use vectorcraft_doc::{ImageBlob, ImageObject, WidthProfile, source_icc};
pub(crate) use vectorcraft_flatten::art::is_trace_group;

use super::{
    Appearance, AppearanceItem, Arc, Beside, Color, Document, EngineError, LineCap, LineJoin, LiveShape, Node, NodeId, NodeKind, Paint, Point, Rect,
    Result, Session, StrokeLayer, TRACE_NAME, TraceView, Value, bad, fill_only, ids_json, json, root_ids, shape_node, switch_or, tr,
};
use crate::cmd::edit::check_named_editable;
use crate::cmd::textwrap_results::{WRAPS_DROPPED, warn_dropped};

#[cfg(test)]
thread_local! {
    static BOX_TESTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static CANDIDATE_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static CMYK_DECODES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static CMYK_FITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static SHOWN_TABLE_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static SHOWN_RGBA_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static SHOWN_SCRATCH_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static SHOWN_PIXELS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static TRACED_SEPARATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static TRACES_ON_THIS_THREAD: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Whether object `id` of `d` is the source image an Image Trace object keeps as its first child.
pub(crate) fn is_trace_source(d: &Document, id: NodeId) -> bool {
    d.parent_of(id).and_then(|g| d.node(g)).is_some_and(|g| is_trace_group(g) && g.children().and_then(|c| c.first()).is_some_and(|f| f.id == id))
}

/// The name of the clip group that holds an Abutting trace's seam fills (see [`tr::seam_fills`]).
const SEAM_FILLS_NAME: &str = "Seam Fills";

/// The warning of a trace whose seam fills are left out because the image is nested too deep for
/// their group.
const SEAMS_TOO_DEEP: &str =
    "The image is nested too deep for its tracing to have seam fills, so thin lines of the background can show where two colors meet.";

/// The warning when the anchor limit prevents making seam fills ([`seams_within`]). When the
/// budget prevents checking for shared edges, two eligible paths are enough to warn.
const SEAMS_OVER_LIMIT: &str =
    "The tracing has too many anchor points for seam fills. If colors in it touch, thin lines of the background can show between them.";

/// Whether `n` can be a trace's seam fills group: a clip group named as one, or a clip group whose
/// members after the clipping path are all stroked paths without fills, or all filled paths
/// without strokes (the strokes' outlines, on a stretched image), so that it is still found after
/// it is renamed or its strokes are edited. (Auto Grouping groups are not clip groups.) Traces made
/// before the seam fills were clipped hold a group without a clip: one named as seam fills, or one
/// of stroked paths without fills. (Auto Grouping groups hold filled paths.)
pub(crate) fn is_seam_fills(n: &Node) -> bool {
    let path = |m: &Arc<Node>| matches!(m.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
    let stroke_only = |m: &Arc<Node>| path(m) && m.appearance.fill_paint() == Paint::None && m.appearance.stroke_paint() != Paint::None;
    let fill_only = |m: &Arc<Node>| path(m) && m.appearance.fill_paint() != Paint::None && m.appearance.stroke_paint() == Paint::None;
    let named = n.name.as_deref() == Some(SEAM_FILLS_NAME);
    match &n.kind {
        NodeKind::Group { clip: true, children } => {
            named
                || vectorcraft_doc::split_clipping_path(children)
                    .is_some_and(|(_, mut members)| members.clone().next().is_some() && (members.clone().all(stroke_only) || members.all(fill_only)))
        }
        NodeKind::Group { clip: false, children } => named || (!children.is_empty() && children.iter().all(stroke_only)),
        _ => false,
    }
}

const LIVE_PATHFINDER_BY_COLOR: &str = "byColor can't regroup a trace with a live Pathfinder effect: expand without byColor";

/// The `view` param ([`TraceView`] id), if given.
fn view_param(cmd: &str, p: &Value) -> Result<Option<TraceView>> {
    let Some(v) = p.get("view").filter(|v| !v.is_null()) else { return Ok(None) };
    let ids = || TraceView::ALL.map(TraceView::id).join(", ");
    v.as_str().and_then(TraceView::from_id).map(Some).ok_or_else(|| bad(cmd, format!("view must be one of {}", ids())))
}

/// The `split` param (the Split view's divider, 0 to 1), if given. A null divider is an error, as
/// any other value that is not such a number is; only an omitted one keeps the divider.
fn split_param(cmd: &str, p: &Value) -> Result<Option<f64>> {
    let Some(v) = p.get("split") else { return Ok(None) };
    v.as_f64().filter(|f| (0.0..=1.0).contains(f)).map(Some).ok_or_else(|| bad(cmd, "split must be a number from 0 to 1"))
}

/// A saved Image Trace preset ([`crate::Prefs::trace_presets`]): a name and its settings.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TracePreset {
    pub name: String,
    #[serde(default)]
    pub params: tr::TraceParams,
}

/// A change to the saved tracing presets: `imageTrace.presets.save` saved `name` (made it,
/// changed its settings, or renamed it from `renamed_from`), or `imageTrace.presets.delete`
/// deleted it. `revision` is [`Session::trace_presets_revision`] after the change.
#[derive(Clone, Debug, PartialEq)]
pub struct TracePresetChange {
    pub revision: u64,
    pub name: String,
    pub renamed_from: Option<String>,
    pub deleted: bool,
}

/// The revision of the saved tracing presets and their latest changes ([`TracePresetChange`]).
#[derive(Default)]
pub(crate) struct TracePresetChanges {
    revision: u64,
    /// Every change the commands made in this session, oldest first, so a panel that was closed
    /// meanwhile still follows a rename (one record for each save or delete).
    changes: Vec<TracePresetChange>,
}

impl TracePresetChanges {
    /// A change the commands made: a new revision that records it.
    fn note(&mut self, mut change: TracePresetChange) {
        self.revision += 1;
        change.revision = self.revision;
        self.changes.push(change);
    }

    /// A change made by replacing the preferences: a new revision with no record.
    pub(crate) fn replaced(&mut self) {
        self.revision += 1;
    }

    /// Drop the records of the changes made after `revision`, which were taken back. The revision
    /// itself never goes down.
    pub(crate) fn forget_since(&mut self, revision: u64) {
        self.changes.retain(|c| c.revision <= revision);
    }
}

impl Session {
    /// Samples Ignore Color in the source image's pixel space, using the same colors Image Trace
    /// traces: display sRGB through the chosen CMYK profile for readable CMYK inks within the
    /// canvas dimension limit, display sRGB through the gray or RGB profile of an image that
    /// embeds one ([`TaggedSource`]), decoded RGB
    /// otherwise. A trace group samples its source image. Transparent pixels and coordinates that
    /// are not finite have no sample, and neither does a CMYK image whose inks there isn't enough
    /// memory for ([`Self::try_trace_ignore_sample`]).
    pub fn trace_ignore_sample(&self, id: NodeId, pixel: Point) -> Option<[u8; 3]> {
        self.try_trace_ignore_sample(id, pixel).ok().flatten()
    }

    /// [`Self::trace_ignore_sample`], with an error when there isn't enough memory for the inks of a
    /// CMYK image: its decoded RGB is not what is traced.
    pub fn try_trace_ignore_sample(&self, id: NodeId, pixel: Point) -> std::result::Result<Option<[u8; 3]>, TooLarge> {
        let Some((d, node, blob, object)) = self.trace_source_image(id) else { return Ok(None) };
        let decoded = if pixel.is_finite() { blob.sample_object_with_profile(pixel.x, pixel.y, object, 1) } else { None };
        let Some((mut sample, icc, model)) = decoded.filter(|(sample, ..)| sample[3] != 0) else { return Ok(None) };
        if cmyk_canvas_size(blob)
            && let Some(inks) = blob.sample_straight_cmyk_object(pixel.x, pixel.y, object, 1)?
        {
            let source = CmykSource::new(d, node, blob, false);
            return Ok(Some(source.sample_shown(inks)));
        }
        let gray = model == vectorcraft_color::cms::ProfileKind::Gray;
        if !blob.is_cmyk()
            && let Some(profile) = TaggedSource::new(d).converted_from(icc.as_deref().map(Vec::as_slice), gray)
        {
            // Without a transform the sample stays as decoded, as the traced pixels do.
            let _converted = source_icc::rgba_in_srgb(std::slice::from_mut(&mut sample), &profile, gray, &mut source_icc::Scratch::default());
        }
        let [r, g, b, _] = sample;
        Ok(Some([r, g, b]))
    }

    /// The image that image or trace group `id` of the active document traces: the document, the
    /// image object, its file and its size in pixels.
    fn trace_source_image(&self, id: NodeId) -> Option<(&Document, &Node, &ImageBlob, (u32, u32))> {
        let d: &Document = &self.active()?.doc;
        let node = d.node(id)?;
        let node: &Node = if is_trace_group(node) { node.children()?.first()? } else { node };
        let NodeKind::Image(image) = &node.kind else { return None };
        Some((d, node, d.images.get(&image.key)?, (image.width, image.height)))
    }

    /// A number that grows each time the saved tracing presets change: saved, renamed or deleted
    /// by `imageTrace.presets.save` and `.delete`, or replaced with the preferences
    /// ([`Session::apply_prefs`]). A list read at one revision holds until the number changes.
    pub fn trace_presets_revision(&self) -> u64 {
        self.trace_preset_changes.revision
    }

    /// The changes `imageTrace.presets.save` and `.delete` made after `revision`, oldest first.
    pub fn trace_preset_changes_since(&self, revision: u64) -> impl Iterator<Item = &TracePresetChange> {
        let changes = &self.trace_preset_changes.changes;
        let from = changes.partition_point(|c| c.revision <= revision);
        changes.get(from..).unwrap_or_default().iter()
    }

    /// The saved tracing preset `name`, any case.
    pub fn trace_preset(&self, name: &str) -> Option<&TracePreset> {
        self.prefs.trace_presets.iter().find(|q| q.name.eq_ignore_ascii_case(name.trim()))
    }

    /// The index of the saved tracing preset `name`.
    fn trace_preset_index(&self, name: &str) -> Option<usize> {
        self.prefs.trace_presets.iter().position(|q| q.name.eq_ignore_ascii_case(name.trim()))
    }

    /// Whether `name` is a built-in preset's, "Custom" (changed settings, as the panel and a traced
    /// object show them), or a saved preset's other than the one at `except`.
    pub fn trace_preset_taken(&self, name: &str, except: Option<usize>) -> bool {
        tr::preset(name).is_some() || name.trim().eq_ignore_ascii_case("Custom") || self.trace_preset_index(name).is_some_and(|i| Some(i) != except)
    }

    /// The first free "Tracing Preset N": the name a new tracing preset gets.
    pub fn new_trace_preset_name(&self) -> String {
        (1..).map(|i| format!("Tracing Preset {i}")).find(|n| !self.trace_preset_taken(n, None)).unwrap_or_default()
    }
}

pub(super) fn trace_presets_save(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "imageTrace.presets.save";
    // A name or preset of the wrong type is an error, not dropped: dropping it would save other
    // settings, or under another name.
    let new_name = opt_str(C, p, "newName")?;
    let preset = opt_str(C, p, "preset")?;
    let name = match opt_str(C, p, "name")?.map(str::trim) {
        Some("") => return Err(bad(C, "`name` is empty")),
        Some(n) => n.to_string(),
        None => s.new_trace_preset_name(),
    };
    if tr::preset(&name).is_some() {
        return Err(bad(C, format!("`{name}` is a built-in preset and can't change: save it under another name")));
    }
    if name.eq_ignore_ascii_case("Custom") {
        return Err(bad(C, "`Custom` stands for changed settings: save the preset under another name"));
    }
    let at = s.trace_preset_index(&name);
    // The saved preset's name as it was saved.
    let old = at.and_then(|i| s.prefs.trace_presets.get(i)).map(|q| q.name.clone());
    if old.is_none() && new_name.is_some() {
        return Err(bad(C, format!("no saved preset named `{name}` to rename")));
    }
    if old.is_none() && s.prefs.trace_presets.len() >= TRACE_PRESET_MAX_COUNT {
        return Err(bad(C, format!("{TRACE_PRESET_MAX_COUNT} tracing presets are saved, the most there can be: delete one first")));
    }
    // A saved preset changes from its own settings unless `preset` says where to start.
    let mut q = p.clone();
    if let (Some(old), Some(o), None) = (&old, q.as_object_mut(), preset) {
        o.insert("preset".into(), json!(old));
    }
    let params = trace_params(s, C, &q)?;
    let name = match new_name.map(str::trim) {
        Some("") => return Err(bad(C, "`newName` is empty")),
        Some(n) if s.trace_preset_taken(n, at) => return Err(bad(C, format!("a preset named `{n}` exists"))),
        Some(n) => n.to_string(),
        None => old.clone().unwrap_or(name),
    };
    let json_params = serde_json::to_value(&params).map_err(|e| EngineError::Other(e.to_string()))?;
    let preset = TracePreset { name: name.clone(), params };
    match at.and_then(|i| s.prefs.trace_presets.get_mut(i)) {
        Some(slot) => *slot = preset,
        None => s.prefs.trace_presets.push(preset),
    }
    let renamed_from = old.as_ref().filter(|o| **o != name).cloned();
    s.trace_preset_changes.note(TracePresetChange { revision: 0, name: name.clone(), renamed_from: renamed_from.clone(), deleted: false });
    Ok(json!({"name": name, "params": json_params, "created": old.is_none(), "renamedFrom": renamed_from}))
}

pub(super) fn trace_presets_delete(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "imageTrace.presets.delete";
    let name = opt_str(C, p, "name")?.ok_or_else(|| bad(C, "missing `name`"))?;
    if tr::preset(name).is_some() {
        return Err(bad(C, format!("`{name}` is a built-in preset and stays")));
    }
    let i = s.trace_preset_index(name).ok_or_else(|| bad(C, format!("no saved preset named `{name}`")))?;
    let deleted = s.prefs.trace_presets.remove(i).name;
    s.trace_preset_changes.note(TracePresetChange { revision: 0, name: deleted.clone(), renamed_from: None, deleted: true });
    Ok(json!({ "deleted": deleted }))
}

/// The `format` of a tracing presets file, also its extension.
pub const TRACE_PRESET_FORMAT: &str = "vctracepresets";

/// The extensions of tracing presets files (opening one imports it).
pub const TRACE_PRESET_EXTS: &[&str] = &[TRACE_PRESET_FORMAT];

/// The `version` `imageTrace.presets.export` writes; `imageTrace.presets.import` reads files of
/// this version and earlier ones.
const TRACE_PRESET_VERSION: u64 = 1;

/// The largest tracing presets file `imageTrace.presets.import` reads.
pub const TRACE_PRESET_MAX_BYTES: usize = 4 << 20;

/// The most presets one tracing presets file may hold, and the most tracing presets that can be
/// saved (so every saved preset fits in one exported file).
const TRACE_PRESET_MAX_COUNT: usize = 1000;

pub(super) fn trace_presets_export(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "imageTrace.presets.export";
    let presets: Vec<&TracePreset> = match p.get("names").filter(|v| !v.is_null()) {
        Some(Value::Array(names)) => {
            let mut out: Vec<&TracePreset> = vec![];
            for n in names {
                let n = n.as_str().ok_or_else(|| bad(C, "`names` must hold preset names"))?;
                if tr::preset(n).is_some() {
                    return Err(bad(C, format!("`{n}` is a built-in preset: only saved presets are exported")));
                }
                let q = s.trace_preset(n).ok_or_else(|| bad(C, format!("no saved preset named `{n}`")))?;
                if !out.iter().any(|o| o.name == q.name) {
                    out.push(q);
                }
            }
            out
        }
        Some(_) => return Err(bad(C, "`names` must be an array of preset names")),
        None => s.prefs.trace_presets.iter().collect(),
    };
    if presets.is_empty() {
        return Err(bad(C, "no saved tracing presets to export"));
    }
    // A file is written only when `imageTrace.presets.import` can read it back.
    let count = presets.len();
    if count > TRACE_PRESET_MAX_COUNT {
        return Err(bad(C, format!("{count} presets are more than one file holds ({TRACE_PRESET_MAX_COUNT}): export fewer with `names`")));
    }
    let rows: Vec<Value> = presets.iter().map(|q| json!({"name": q.name, "params": q.params})).collect();
    let file = json!({"format": TRACE_PRESET_FORMAT, "version": TRACE_PRESET_VERSION, "presets": rows});
    let text = serde_json::to_string_pretty(&file).map_err(|e| EngineError::Other(e.to_string()))?;
    if text.len() > TRACE_PRESET_MAX_BYTES {
        return Err(bad(C, format!("the file would be larger than {} MiB: export fewer with `names`", TRACE_PRESET_MAX_BYTES >> 20)));
    }
    match opt_str(C, p, "path")? {
        Some(path) => {
            crate::cmd::fileio::write_data_file(s, path, text.as_bytes(), C)?;
            Ok(json!({"path": path, "count": count}))
        }
        None => Ok(json!({"data": text, "count": count})),
    }
}

/// The bytes of the tracing presets file `p` names (`path`, `data` or `dataBase64`), at most
/// [`TRACE_PRESET_MAX_BYTES`] of them.
fn trace_preset_file(c: &str, p: &Value) -> Result<Vec<u8>> {
    let too_big = || bad(c, format!("the file is larger than {} MiB", TRACE_PRESET_MAX_BYTES >> 20));
    let bytes = match (opt_str(c, p, "path")?, opt_str(c, p, "data")?, opt_str(c, p, "dataBase64")?) {
        (Some(path), ..) => crate::cmd::fileio::read_file_head(path, TRACE_PRESET_MAX_BYTES + 1)?,
        (None, Some(text), _) => {
            if text.len() > TRACE_PRESET_MAX_BYTES {
                return Err(too_big());
            }
            text.as_bytes().to_vec()
        }
        (None, None, Some(b64)) => {
            if vectorcraft_format::base64_decoded_len(b64) > TRACE_PRESET_MAX_BYTES as u64 {
                return Err(too_big());
            }
            vectorcraft_format::base64_decode(b64).ok_or_else(|| bad(c, "bad dataBase64"))?
        }
        _ => return Err(bad(c, "give `path`, `data` or `dataBase64`")),
    };
    if bytes.len() > TRACE_PRESET_MAX_BYTES {
        return Err(too_big());
    }
    Ok(bytes)
}

pub(super) fn trace_presets_import(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "imageTrace.presets.import";
    let replace = switch_or(p, "replace", false, C)?;
    let bytes = trace_preset_file(C, p)?;
    let not_file = |why: String| bad(C, format!("not a tracing presets file: {why}"));
    let file: Value = serde_json::from_slice(&bytes).map_err(|e| not_file(e.to_string()))?;
    if file["format"] != TRACE_PRESET_FORMAT {
        return Err(not_file(format!("format `{}`", file["format"].as_str().unwrap_or_default())));
    }
    match file["version"].as_u64() {
        Some(v) if (1..=TRACE_PRESET_VERSION).contains(&v) => {}
        Some(v) => return Err(bad(C, format!("the file's version {v} is newer than this version of VectorCraft reads ({TRACE_PRESET_VERSION})"))),
        None => return Err(not_file("no `version`".into())),
    }
    let rows = file["presets"].as_array().ok_or_else(|| not_file("no `presets` list".into()))?;
    if rows.len() > TRACE_PRESET_MAX_COUNT {
        return Err(bad(C, format!("the file holds {} presets, more than {TRACE_PRESET_MAX_COUNT}", rows.len())));
    }
    // Every preset is checked before any is saved, so a file with a fault changes nothing.
    let mut presets: Vec<TracePreset> = Vec::with_capacity(rows.len());
    for (i, row) in rows.iter().enumerate() {
        let name = row["name"].as_str().map(str::trim).unwrap_or_default();
        if name.is_empty() {
            return Err(bad(C, format!("preset {} has no name", i + 1)));
        }
        if tr::preset(name).is_some() || name.eq_ignore_ascii_case("Custom") {
            return Err(bad(C, format!("`{name}` is the name of a built-in preset: rename it in the file")));
        }
        if presets.iter().any(|q| q.name.eq_ignore_ascii_case(name)) {
            return Err(bad(C, format!("the file holds two presets named `{name}`")));
        }
        let params = match row.get("params").filter(|v| v.is_object()) {
            Some(params) => trace_params(s, C, &json!({"preset": "Default", "params": params})).map_err(|e| match e {
                EngineError::BadParams { msg, .. } => bad(C, format!("`{name}`: {msg}")),
                e => e,
            })?,
            None => return Err(bad(C, format!("`{name}` has no `params`"))),
        };
        presets.push(TracePreset { name: name.to_string(), params });
    }
    // `names` limits the import to those presets of the file, every one of which must be in it.
    if let Some(names) = p.get("names").filter(|v| !v.is_null()) {
        let names = names.as_array().ok_or_else(|| bad(C, "`names` must be an array of preset names"))?;
        if names.is_empty() {
            return Err(bad(C, "`names` is empty: give at least one preset name, or leave `names` out"));
        }
        let mut wanted: Vec<&str> = Vec::with_capacity(names.len());
        for n in names {
            let n = n.as_str().map(str::trim).ok_or_else(|| bad(C, "`names` must hold preset names"))?;
            if !presets.iter().any(|q| q.name.eq_ignore_ascii_case(n)) {
                return Err(bad(C, format!("the file holds no preset named `{n}`")));
            }
            wanted.push(n);
        }
        presets.retain(|q| wanted.iter().any(|n| q.name.eq_ignore_ascii_case(n)));
    }
    let added = presets.iter().filter(|q| s.trace_preset_index(&q.name).is_none()).count();
    if s.prefs.trace_presets.len() + added > TRACE_PRESET_MAX_COUNT {
        return Err(bad(
            C,
            format!("the file's {added} new presets would make more than {TRACE_PRESET_MAX_COUNT} saved tracing presets: delete some first"),
        ));
    }
    let (mut imported, mut replaced, mut skipped) = (vec![], vec![], vec![]);
    for preset in presets {
        let name = preset.name.clone();
        match s.trace_preset_index(&name) {
            Some(i) if replace => {
                let Some(slot) = s.prefs.trace_presets.get_mut(i) else { continue };
                // The saved preset keeps its name as it was saved.
                let kept = slot.name.clone();
                *slot = TracePreset { name: kept.clone(), params: preset.params };
                s.trace_preset_changes.note(TracePresetChange { revision: 0, name: kept.clone(), renamed_from: None, deleted: false });
                replaced.push(kept);
            }
            Some(_) => skipped.push(name),
            None => {
                s.prefs.trace_presets.push(preset);
                s.trace_preset_changes.note(TracePresetChange { revision: 0, name: name.clone(), renamed_from: None, deleted: false });
                imported.push(name);
            }
        }
    }
    Ok(json!({"imported": imported, "replaced": replaced, "skipped": skipped}))
}

/// The string `key` of `p` (`None` when it is missing or null); any other type is an error of
/// command `c`.
fn opt_str<'a>(c: &str, p: &'a Value, key: &str) -> Result<Option<&'a str>> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(v)) => Ok(Some(v)),
        Some(_) => Err(bad(c, format!("`{key}` must be a string"))),
    }
}

/// A setting that some test builds before 0.28.0 wrote into documents, presets and recorded actions. It has no effect, and
/// settings that hold it are read as if they did not.
pub const REMOVED_TRACE_SETTING: &str = "enlarge";

/// The parameters command `c` traces with: the preset's (built-in, else the `savedPreset`
/// settings a journal entry records, else saved), with `params` over them.
fn trace_params(s: &Session, c: &str, p: &Value) -> Result<tr::TraceParams> {
    let name = opt_str(c, p, "preset")?.unwrap_or("Default");
    let enhanced = switch_or(p, "enhanced", false, c)?;
    let recorded = match p.get("savedPreset").filter(|v| !v.is_null()) {
        Some(v) => Some(serde_json::from_value::<tr::TraceParams>(v.clone()).map_err(|e| bad(c, format!("savedPreset: {e}")))?),
        None => None,
    };
    // (A preset without an enhanced version, a saved one too, is traced as it is.)
    let base = enhanced.then(|| tr::enhanced_preset(name)).flatten().or_else(|| tr::preset(name));
    let base = base.or(recorded).or_else(|| s.trace_preset(name).map(|q| q.params.clone()));
    let base = base.ok_or_else(|| bad(c, format!("unknown preset `{name}`: not a built-in or saved preset (see imageTrace.presets)")))?;
    let params: tr::TraceParams = match p.get("params").filter(|v| !v.is_null()) {
        None => base,
        Some(over) => {
            let mut v = serde_json::to_value(&base).map_err(|e| EngineError::Other(e.to_string()))?;
            let (Some(o), Some(src)) = (v.as_object_mut(), over.as_object()) else { return Err(bad(c, "params must be an object")) };
            let given = || src.iter().filter(|(k, _)| *k != REMOVED_TRACE_SETTING);
            // A key that isn't one of the settings is an error, with the nearest setting.
            if let Some((key, _)) = given().find(|(k, _)| !o.contains_key(k.as_str())) {
                return Err(crate::cmd::params::unknown(c, key, &o.keys().map(String::as_str).collect::<Vec<_>>()));
            }
            for (k, val) in given() {
                o.insert(k.clone(), val.clone());
            }
            serde_json::from_value(v).map_err(|e| bad(c, e.to_string()))?
        }
    };
    // (Recorded and saved settings are checked too.)
    if !params.fills && !params.strokes {
        return Err(bad(c, "Create needs fills, strokes or both"));
    }
    if !(params.stroke_width.is_finite() && params.stroke_width > 0.0) {
        return Err(bad(c, "strokeWidth must be a positive number of pixels"));
    }
    // A color group is refused unless the trace uses it: Color mode with Document Library and the
    // document's swatches.
    if params.color_group.as_deref().is_some_and(|g| !g.is_empty()) {
        if params.palette != tr::Palette::DocumentLibrary {
            return Err(bad(c, "`colorGroup` needs `palette: \"documentLibrary\"`"));
        }
        if params.library != crate::cmd::swatchlib::DOCUMENT_SWATCHES {
            return Err(bad(c, "`colorGroup` needs `library: \"document\"`"));
        }
        if params.mode != tr::Mode::Color {
            return Err(bad(c, "`colorGroup` needs `mode: \"color\"`"));
        }
    }
    Ok(params)
}

/// Document swatch `w`'s displayed solid color and unlinked trace paint. A tint uses its tinted
/// color; a Lab spot color uses its CMYK equivalent when the Spot Colors options use CMYK values.
fn trace_swatch_paint(d: &Document, w: &Swatch) -> Option<(Color, Paint)> {
    let linked = d.swatch_link(&w.name).and_then(|(base, tint)| d.tint_paint(&base, tint));
    let color = linked.as_ref().and_then(Paint::color).or_else(|| w.paint.color())?;
    Some((color, Paint::solid(color)))
}

/// Document Library with `colorGroup`: the solid colors of the active document's color group
/// `name` (so named exactly, else ignoring case), each with its unlinked paint ([`trace_swatch_paint`]).
/// Errors name command `c`. ([`trace_params`] has checked that the library is the document's
/// swatches.)
fn trace_group_colors(c: &str, s: &Session, name: &str) -> Result<Vec<(Color, Paint)>> {
    let d = &s.doc()?.doc;
    let groups = &d.swatch_groups;
    let lower = name.to_lowercase();
    let group = groups
        .iter()
        .find(|g| g.name == name)
        .or_else(|| groups.iter().find(|g| g.name.to_lowercase() == lower))
        .ok_or_else(|| bad(c, format!("no color group `{name}` in the document (see swatch.list)")))?;
    Ok(group.swatches.iter().filter_map(|w| trace_swatch_paint(d, w)).collect())
}

/// A Document Library color, its decoded matching key and the unlinked paint used for traced paths.
struct LibraryColor {
    /// The swatch's color, converted to a display key on the worker when CMYK inks are read.
    color: Color,
    /// The swatch's RGB key from [`Color::to_rgba8`] through the document's color settings, used
    /// when tracing decoded RGB.
    decoded: [u8; 3],
    /// The swatch's own solid paint, with its color model kept and its link removed.
    paint: Paint,
}

/// Document Library in Color mode: prepare each color, its decoded RGB key and its unlinked
/// paint. `params.swatches` holds decoded keys; the worker makes display keys with the same
/// table it converts CMYK pixels with. No image decoding or display table is needed here.
/// Errors name command `c`.
fn trace_library(c: &str, s: &Session, params: &mut tr::TraceParams) -> Result<Vec<LibraryColor>> {
    if params.mode != tr::Mode::Color || params.palette != tr::Palette::DocumentLibrary {
        return Ok(vec![]);
    }
    let group = params.color_group.as_deref().filter(|g| !g.is_empty());
    let key = group.unwrap_or(params.library.as_str());
    let missing = || bad(c, format!("no swatch library `{key}` (see swatch.library.list; \"document\": the document's swatches)"));
    let resolve = || -> Result<Vec<LibraryColor>> {
        let colors: Vec<(Color, Paint)> = match group {
            Some(name) => trace_group_colors(c, s, name)?,
            None if key == crate::cmd::swatchlib::DOCUMENT_SWATCHES => {
                let d = &s.active().ok_or_else(missing)?.doc;
                d.swatches_iter().filter_map(|w| trace_swatch_paint(d, w)).collect()
            }
            None => crate::cmd::swatchlib::library_colors(s, key).ok_or_else(missing)?.into_iter().map(|c| (c, Paint::solid(c))).collect(),
        };
        if colors.is_empty() {
            return Err(bad(c, format!("`{key}` has no colours")));
        }
        Ok(colors
            .into_iter()
            .map(|(color, paint)| {
                let [r, g, b, _] = color.to_rgba8(1.0);
                LibraryColor { color, decoded: [r, g, b], paint }
            })
            .collect())
    };
    // Linked swatches resolve and the keys are made through the document's own color settings,
    // not the process-wide active settings, which another document can change meanwhile.
    let library = match s.active() {
        Some(st) => vectorcraft_color::cms::with_active(crate::cmd::colormgmt::doc_cms(&st.doc), resolve)?,
        None => resolve()?,
    };
    params.swatches = library.iter().map(|l| l.decoded).collect();
    Ok(library)
}

/// The most anchor points an Image Trace may make, a guard for memory: a trace past it is refused
/// with advice instead (#525). A trace keeps about 90 bytes an anchor in the document (measured on
/// code-drawn photos of 2000 × 2000 to 6000 × 4000 pixels), so 8,000,000 anchors are about
/// 0.7 GB, with a peak of about 1 GB while tracing: a 4000 × 3000 photo at Limited 64 colors,
/// Paths 90, Corners 25 and Noise 4 makes about 1.9 million, and even at Paths 100, Noise 1 and
/// every tone about 7.9 million. On the web, where a page has at most 4 GB of memory, the limit
/// stays at 2,000,000.
#[cfg(not(target_arch = "wasm32"))]
pub const MAX_TRACE_ANCHORS: usize = 8_000_000;

/// The most anchor points an Image Trace may make on the web (see the native limit).
#[cfg(target_arch = "wasm32")]
pub const MAX_TRACE_ANCHORS: usize = 2_000_000;

/// The live shape for a shape the tracer found (in the image's pixels), placed in the document by `xf`.
fn traced_shape(shape: tr::TracedShape, xf: craft_geom::Affine) -> LiveShape {
    use craft_geom::Affine;
    let about = |c: Point, deg: f64| Affine::translate(c.to_vec2()) * Affine::rotate(deg.to_radians());
    let mut live = match shape {
        tr::TracedShape::Rectangle { center, width, height, radius, rotation } => LiveShape::Rectangle {
            w: width,
            h: height,
            radii: [radius; 4],
            kinds: Default::default(),
            radii_relative: false,
            xf: about(center, rotation) * Affine::translate((-width / 2.0, -height / 2.0)),
        },
        tr::TracedShape::Ellipse { center, rx, ry, rotation } => LiveShape::Ellipse {
            w: 2.0 * rx,
            h: 2.0 * ry,
            pie: (0.0, 360.0),
            xf: about(center, rotation) * Affine::translate((-rx, -ry)),
            anchors: 4,
        },
        tr::TracedShape::Polygon { center, radius, sides, rotation } => {
            LiveShape::Polygon { radius, sides, xf: about(center, rotation), radii: vec![], kinds: vec![], radii_relative: false }
        }
    };
    // (Whether the move changed the shape's own numbers does not matter: its path is made from them next.)
    let _ = live.transform(xf);
    live
}

/// The gradient fill for a linear gradient the tracer found (in the image's pixels), placed in the
/// document by `xf`, each stop's traced color stored as `color` stores it ([`traced_color`]).
fn traced_gradient(g: &tr::TracedGradient, xf: craft_geom::Affine, color: &dyn Fn([u8; 3]) -> Color) -> Paint {
    use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop};
    let stops = g.stops.iter().map(|&(at, c)| GradientStop::new(at as f32, color(c))).collect();
    let mut paint = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
    paint.geom = Some(GradientGeom { start: xf * g.start, end: xf * g.end, aspect: 1.0, focal: None });
    Paint::Gradient(Box::new(paint))
}

/// The color a trace fills with for traced display sRGB `rgb`. In a CMYK document (`to`),
/// use the image's own inks when `inks` holds them, else separate sRGB directly into the
/// document's CMYK. In an RGB document, `display` converts the shown colors of a CMYK image, or
/// of one that shows through the profile it embeds, into the document's RGB; other images retain
/// their decoded RGB samples.
fn traced_color(to: Option<&crate::cmd::paint::StoreIn>, display: Option<&Cms>, inks: &HashMap<[u8; 3], [u8; 4]>, rgb: [u8; 3]) -> Color {
    if let (Some(_), Some(&[c, m, y, k])) = (to, inks.get(&rgb)) {
        return Color::cmyk(f32::from(c) / 255.0, f32::from(m) / 255.0, f32::from(y) / 255.0, f32::from(k) / 255.0);
    }
    if let Some(to) = to {
        #[cfg(test)]
        TRACED_SEPARATIONS.with(|n| n.set(n.get() + 1));
        let cms = to.cms();
        let [c, m, y, k] = cms.srgb_to_cmyk(rgb.map(|v| f32::from(v) / 255.0), cms.settings().intent);
        return Color::cmyk(c, m, y, k);
    }
    match display {
        Some(cms) => {
            let [r, g, b] = cms.srgb_to_rgb(rgb.map(|v| f32::from(v) / 255.0));
            Color::rgb(r, g, b)
        }
        None => Color::rgb8(rgb[0], rgb[1], rgb[2]),
    }
}

/// Auto Grouping: `nodes` (one per traced path, bottom-most first) with each path that has others
/// inside it (`parents`, as the tracer gives them) in a group with them, in the order they had:
/// abutting paths painted in another order would show a seam where they meet. If no path has a
/// parent, returns each node in an `Arc` in its original order and `false`.
///
/// The groups go at most `levels` levels deep, their paths included: a path on the last level gets
/// no group of its own, and the paths inside it join the group around it. The contours of a compound
/// path are a level deeper than it, so one on the last level becomes one path with the same contours
/// ([`compound_as_path`]). Also returns whether any path joins the group around it because of the
/// depth limit.
fn grouped(d: &mut Document, nodes: Vec<Node>, parents: &[Option<usize>], levels: usize) -> (Vec<Arc<Node>>, bool) {
    let on_level = |mut node: Node, level: usize| {
        if level >= levels {
            compound_as_path(&mut node);
        }
        Arc::new(node)
    };
    if !parents.iter().any(Option::is_some) {
        return (nodes.into_iter().map(|node| on_level(node, 1)).collect(), false);
    }
    let n = nodes.len();
    let mut inside: Vec<Vec<usize>> = vec![vec![]; n];
    let mut roots = vec![];
    for i in 0..n {
        match parents.get(i).copied().flatten().and_then(|p| inside.get_mut(p).filter(|_| p != i)) {
            Some(of) => of.push(i),
            None => roots.push(i),
        }
    }
    // Each path, its level and the path whose group it is in. Outermost first, so that backwards
    // each path comes after those inside it.
    let mut order: Vec<(usize, usize, Option<usize>)> = roots.iter().map(|&i| (i, 1, None)).collect();
    let mut merged = false;
    let mut at = 0;
    while let Some(&(i, level, around)) = order.get(at) {
        at += 1;
        if level < levels {
            order.extend(inside.get(i).into_iter().flatten().map(|&c| (c, level + 1, Some(i))));
            continue;
        }
        let deeper = inside.get_mut(i).map(std::mem::take).unwrap_or_default();
        merged |= !deeper.is_empty();
        order.extend(deeper.iter().map(|&c| (c, level, around)));
        match around.and_then(|p| inside.get_mut(p)) {
            Some(of) => of.extend(deeper),
            None => roots.extend(deeper),
        }
    }
    roots.sort_unstable();
    let mut nodes: Vec<Option<Node>> = nodes.into_iter().map(Some).collect();
    let mut built: Vec<Option<Arc<Node>>> = vec![None; n];
    for &(i, level, _) in order.iter().rev() {
        let Some(node) = nodes.get_mut(i).and_then(Option::take) else { continue };
        let mut within: Vec<(usize, Arc<Node>)> = inside.get(i).into_iter().flatten().filter_map(|&c| Some((c, built.get_mut(c)?.take()?))).collect();
        let made = if within.is_empty() {
            on_level(node, level)
        } else {
            within.push((i, on_level(node, level + 1)));
            within.sort_by_key(|m| m.0);
            Arc::new(Node::group(d.alloc_id(), within.into_iter().map(|m| m.1).collect()))
        };
        if let Some(slot) = built.get_mut(i) {
            *slot = Some(made);
        }
    }
    // (Paths that are inside each other in a ring are reached from no root: the tracer makes none,
    // and they are kept all the same.)
    let ring = nodes.into_iter().flatten().map(Arc::new).collect::<Vec<_>>();
    (roots.iter().filter_map(|&r| built.get_mut(r)?.take()).chain(ring).collect(), merged)
}

/// How many levels of objects fit inside the object `target` ([`vectorcraft_doc::MAX_DEPTH`]),
/// wherever its tracing goes. The art on the layer of an opacity mask being edited is also in the
/// masked object, where it is as much deeper as that object is deeper than the layer. Global Edit
/// gives a tracing in a group to the matching groups too, which can be deeper.
fn levels_below(st: &crate::DocState, target: NodeId) -> usize {
    let d = &st.doc;
    let up = d.ancestry(target).unwrap_or_default();
    let mut depth = up.len() + crate::cmd::globaledit::copies_deeper_by(st, &up);
    if let Some(edit) = d.mask_edit.filter(|edit| up.first() == Some(&edit.layer)) {
        let masked = d.ancestry(edit.object).map_or(0, |up| up.len());
        let parts = d.children(Some(edit.layer)).map_or(0, |art| art.iter().filter(|n| !n.is_ruler_guide()).count());
        // The mask holds one object as it is, and several in a group.
        depth += masked.saturating_sub(1) + usize::from(parts != 1);
    }
    vectorcraft_doc::MAX_DEPTH.saturating_sub(depth)
}

/// The `byColor` param of an Expand (false when not given).
fn by_color_param(cmd: &str, p: &Value) -> Result<bool> {
    match p.get("byColor").filter(|v| !v.is_null()) {
        Some(v) => v.as_bool().ok_or_else(|| bad(cmd, "byColor must be true or false")),
        None => Ok(false),
    }
}

/// Expand by color: an expanded trace's `items` (bottom-most first) in a group for each paint, a
/// stroked line counted by its stroke. A solid color's group is named by the swatch it links to (a
/// tint with its percentage); an unlinked solid is grouped by its exact color components and
/// named `#rrggbb`, so two groups can share a name. Gradient fills share one group, "Gradients". The
/// groups stack in the order of the lowest item in each, and each keeps its items' order. When the
/// paths meet, an item joins its paint's last group only if no item of a later group meets it
/// (by the boxes of everything they paint, effects included, within one point); otherwise it
/// starts another group of that paint, which keeps the stacking order of those items. Items
/// farther apart can still share antialiased pixels at small view or raster-export scales, so
/// their edge pixels may change. The seam fills' group, when it is the lowest item, stays as it is,
/// under every other group; above another item it is refused. Any other group among `items` (Auto
/// Grouping) is refused.
fn color_groups(cmd: &str, d: &mut Document, items: Vec<Arc<Node>>) -> Result<Vec<Arc<Node>>> {
    use std::collections::{BTreeMap, HashMap};
    use std::ops::Bound::{Excluded, Unbounded};
    use vectorcraft_color::tint_percent;
    // The seam fills come first, under every path: kept there, they move under nothing.
    let mut items = items;
    let seams: Vec<Arc<Node>> = if items.first().is_some_and(|n| is_seam_fills(n)) { items.drain(..1).collect() } else { vec![] };
    // Grouped by the paint: unlinked (its exact color components), linked (the swatch and its
    // exact tint), a gradient, or another paint (its label). Unlinked solids are named #rrggbb,
    // so two groups can share a name; a swatch may also be named as a color's #rrggbb or "Gradients".
    // The #rrggbb goes through the document's own color settings, not the process-wide active ones.
    let doc_cms = crate::cmd::colormgmt::doc_cms(d);
    #[derive(PartialEq, Eq, Hash)]
    enum PaintKey {
        Solid([u32; 5]),
        Linked(String, u32),
        Gradient,
        Other(String),
    }
    struct Run {
        name: String,
        members: Vec<Arc<Node>>,
    }
    // Boxes closer than a point count as overlapping: their antialiased edges can share pixels.
    let meet = |a: &Rect, b: &Rect| {
        #[cfg(test)]
        BOX_TESTS.with(|n| n.set(n.get() + 1));
        let b = b.inflate(1.0, 1.0);
        a.x0 < b.x1 && b.x0 < a.x1 && a.y0 < b.y1 && b.y0 < a.y1
    };
    // Choose a cell size from the painted extent and path count. A box over more than eight cells
    // across but at most eight down (a stripe) is indexed by its rows, one the other way round by
    // its columns, and one over more than eight both ways stays in a separate list, keeping the
    // index bounded even when a path covers most of the document.
    let items: Vec<_> = items
        .into_iter()
        .map(|item| {
            let bounds = vectorcraft_render::painted_bounds(d, &item);
            (item, bounds)
        })
        .collect();
    let extent = items.iter().filter_map(|(_, b)| *b).reduce(|a, b| a.union(b));
    let cell_size = extent.map_or(1.0, |r| ((r.x1 - r.x0).abs() * (r.y1 - r.y0).abs() / items.len().max(1) as f64).sqrt().max(1.0));
    // The first and last column and row of the cells `r` covers; `None` when it isn't finite.
    let span = |r: Rect| -> Option<(i64, i64, i64, i64)> {
        let coord = |v: f64| (v / cell_size).floor() as i64;
        [r.x0, r.y0, r.x1, r.y1].iter().all(|v| v.is_finite()).then(|| (coord(r.x0), coord(r.y0), coord(r.x1), coord(r.y1)))
    };
    let count = |first: i64, last: i64| i128::from(last) - i128::from(first) + 1;
    // A box over more cells than this is checked against every box.
    const MAX_CELLS: i128 = 1024;
    let mut groups: Vec<Run> = vec![];
    let mut latest: HashMap<PaintKey, usize> = HashMap::new();
    // An item can join an earlier group, so insertion order is not group-index order. Index
    // boxes by group to skip older groups without scanning their entries.
    let mut spatial: HashMap<(i64, i64), BTreeMap<usize, Vec<Rect>>> = HashMap::new();
    let mut rows: HashMap<i64, BTreeMap<usize, Vec<Rect>>> = HashMap::new();
    let mut columns: HashMap<i64, BTreeMap<usize, Vec<Rect>>> = HashMap::new();
    let mut large: BTreeMap<usize, Vec<Rect>> = BTreeMap::new();
    let mut all_boxes: BTreeMap<usize, Vec<Rect>> = BTreeMap::new();
    for (item, bounds) in items {
        if is_seam_fills(&item) {
            return Err(bad(cmd, "byColor needs the seam fills' group under every path: move it to the bottom or delete it"));
        }
        if matches!(item.kind, NodeKind::Group { .. }) {
            return Err(bad(cmd, "byColor can't split Auto Grouping groups: trace without Auto Grouping"));
        }
        let paint = match item.appearance.fill_paint() {
            Paint::None => item.appearance.stroke_paint(),
            fill => fill,
        };
        let (key, name) = match &paint {
            Paint::Solid { swatch: Some(n), tint, .. } => {
                let percent = tint_percent(*tint);
                let name = if *tint < 1.0 { format!("{n} {percent}%") } else { n.clone() };
                (PaintKey::Linked(n.clone(), tint.to_bits()), name)
            }
            Paint::Solid { color, .. } => {
                (PaintKey::Solid(color.key()), vectorcraft_color::cms::with_active(Arc::clone(&doc_cms), || color.to_hex()))
            }
            Paint::Gradient(_) => (PaintKey::Gradient, "Gradients".to_string()),
            other => (PaintKey::Other(other.label()), other.label()),
        };
        // Joining an earlier group moves the item under every later group's items.
        let hidden_by_later = |at: usize| {
            bounds.is_some_and(|b| {
                let overlaps_later = |boxes: &BTreeMap<usize, Vec<Rect>>| {
                    boxes.range((Excluded(at), Unbounded)).rev().any(|(_, group_boxes)| {
                        group_boxes.iter().rev().any(|box_bounds| {
                            #[cfg(test)]
                            CANDIDATE_VISITS.with(|n| n.set(n.get() + 1));
                            meet(box_bounds, &b)
                        })
                    })
                };
                match span(b) {
                    Some((x0, y0, x1, y1)) if count(x0, x1) * count(y0, y1) <= MAX_CELLS => {
                        (y0..=y1).flat_map(|y| (x0..=x1).map(move |x| (x, y))).filter_map(|c| spatial.get(&c)).any(overlaps_later)
                            || (y0..=y1).filter_map(|y| rows.get(&y)).any(overlaps_later)
                            || (x0..=x1).filter_map(|x| columns.get(&x)).any(overlaps_later)
                            || overlaps_later(&large)
                    }
                    _ => overlaps_later(&all_boxes),
                }
            })
        };
        let at = latest.get(&key).copied().filter(|&at| !hidden_by_later(at));
        let mut started = Run { name, members: vec![] };
        let joins = at.and_then(|at| groups.get_mut(at));
        let new = joins.is_none();
        let g = joins.unwrap_or(&mut started);
        g.members.push(item);
        if new {
            groups.push(started);
            latest.insert(key, groups.len() - 1);
        }
        if let Some(b) = bounds {
            let index = if new { groups.len() - 1 } else { at.unwrap_or_default() };
            all_boxes.entry(index).or_default().push(b);
            match span(b.inflate(1.0, 1.0)) {
                Some((x0, y0, x1, y1)) if count(x0, x1) <= 8 && count(y0, y1) <= 8 => {
                    for place in (y0..=y1).flat_map(|y| (x0..=x1).map(move |x| (x, y))) {
                        spatial.entry(place).or_default().entry(index).or_default().push(b);
                    }
                }
                Some((_, y0, _, y1)) if count(y0, y1) <= 8 => {
                    for y in y0..=y1 {
                        rows.entry(y).or_default().entry(index).or_default().push(b);
                    }
                }
                Some((x0, _, x1, _)) if count(x0, x1) <= 8 => {
                    for x in x0..=x1 {
                        columns.entry(x).or_default().entry(index).or_default().push(b);
                    }
                }
                _ => large.entry(index).or_default().push(b),
            }
        }
    }
    let groups: Vec<Arc<Node>> = groups
        .into_iter()
        .map(|run| {
            let mut g = Node::group(d.alloc_id(), run.members);
            g.name = Some(run.name);
            Arc::new(g)
        })
        .collect();
    Ok(seams.into_iter().chain(groups).collect())
}

/// What a trace depends on: the document it is made in and the content it was reverted to, the
/// object traced (an image, or an Image Trace object traced again), its image, the image's encoded
/// bytes, and the settings it is traced with. The tracer makes the same paths of the same inputs,
/// so a trace made away from the command ([`TraceRun`]) stands in for the command's own in the same
/// document until File › Revert replaces its content.
#[derive(Clone, Debug, PartialEq)]
struct TraceInputs {
    /// The [`DocState::uid`](crate::DocState::uid) of the document traced in. A trace made in one
    /// document never stands in for one in another, however alike their images and settings.
    doc: u64,
    /// The document's [`DocState::reverts`](crate::DocState::reverts) when the trace was prepared.
    /// A trace prepared before File › Revert never stands in for one after it, even when the
    /// restored image, pixels, object and settings are the same.
    reverts: u64,
    target: NodeId,
    image: Box<ImageObject>,
    /// The settings traced with, as JSON.
    params: Value,
    /// Document Library: decoded RGB keys, which the JSON leaves out
    /// ([`tr::TraceParams::swatches`]).
    swatches: Vec<[u8; 3]>,
    /// Document Library colors, converted to display keys on the worker when CMYK inks are read or
    /// the pixels are converted from the image's profile, and to the document's RGB numbers when the
    /// pixels hold those.
    colors: Vec<Color>,
    /// The encoded image the tracer decodes: the blob under the image's key, shared with the
    /// document. Two blobs are equal when they are the same allocation or hold the same bytes.
    bytes: Arc<Vec<u8>>,
    /// A CMYK image: its inks and the color settings it shows through ([`CmykSource`]); `None`
    /// for other images.
    cmyk: Option<CmykSource>,
    /// Another image: the color settings that decide whether its pixels are converted from the
    /// profile it embeds.
    tagged: Option<TaggedSource>,
}

/// The color settings a gray or RGB image is traced with. One that embeds a profile is traced as
/// it shows, converted from the profile to sRGB as the canvas draws it. Numbers already in the
/// document's RGB color space stay as they are in an RGB document, which stores them unchanged.
#[derive(Clone)]
struct TaggedSource {
    /// The document's color settings ([`crate::cmd::colormgmt::doc_cms`]).
    cms: Arc<Cms>,
    /// Loaded-profile revision, so reloading a profile invalidates otherwise equal settings.
    profiles_generation: u64,
    /// The document is RGB.
    rgb: bool,
}

impl TaggedSource {
    fn new(d: &Document) -> Self {
        // The revision is read first, so a profile replaced while the settings resolve makes this stale.
        let profiles_generation = vectorcraft_color::cms::profiles_generation();
        Self { cms: crate::cmd::colormgmt::doc_cms(d), profiles_generation, rgb: d.color_mode == vectorcraft_doc::ColorMode::Rgb }
    }

    /// The profile that samples with embedded profile `icc` are converted from to sRGB; `None` for
    /// samples traced as they are decoded.
    fn converted_from(&self, icc: Option<&[u8]>, gray: bool) -> Option<IccProfile> {
        source_icc::source_profile(icc, !gray).filter(|p| gray || !self.rgb || !self.cms.uses_rgb_icc(p))
    }

    /// Whether samples with embedded profile `icc` are, once converted, display sRGB numbers that
    /// differ from the document's own RGB: an sRGB image in a document of another RGB color space is
    /// traced as decoded and still takes the document's numbers for the colors it shows.
    fn shows_srgb(&self, icc: Option<&[u8]>, gray: bool) -> bool {
        !self.cms.rgb_is_srgb() && source_icc::sample_profile(icc, !gray).is_some_and(|p| gray || !self.rgb || !self.cms.uses_rgb_icc(&p))
    }

    /// The image `bytes` decoded, converted where [`TaggedSource::converted_from`] gives a profile,
    /// and fitted within the tracer's pixel limit; and what its numbers are. They are display sRGB
    /// when it was converted, or when [`TaggedSource::shows_srgb`] says so. Asks `steps` before each
    /// run of pixels whether to go on.
    fn raster(&self, bytes: &[u8], steps: &dyn Fn(u64, u64) -> bool) -> Result<(tr::Raster, Numbers)> {
        const RUN: usize = 4096;
        let (mut raster, icc, layout) = tr::Raster::decode_source_with_profile(bytes).map_err(|e| EngineError::Other(e.to_string()))?;
        let gray = matches!(layout, craft_image_codecs::ChannelLayout::Gray | craft_image_codecs::ChannelLayout::GrayA);
        let mut converted = false;
        if let Some(profile) = self.converted_from(icc.as_deref(), gray) {
            let mut scratch = source_icc::Scratch::default();
            for run in raster.rgba.as_chunks_mut::<4>().0.chunks_mut(RUN) {
                if !steps(0, 0) {
                    return Err(EngineError::Cancelled);
                }
                // A failed conversion fails on the first run, before any pixel changed.
                converted = source_icc::rgba_in_srgb(run, &profile, gray, &mut scratch).is_some();
                if !converted {
                    break;
                }
            }
        }
        if u64::from(raster.width) * u64::from(raster.height) > tr::MAX_PIXELS {
            raster = tr::Raster::fitted(&raster, tr::MAX_PIXELS);
        }
        let numbers = if converted || self.shows_srgb(icc.as_deref(), gray) {
            Numbers::Srgb
        } else if !gray && self.rgb && source_icc::sample_profile(icc.as_deref(), true).is_some_and(|p| self.cms.uses_rgb_icc(&p)) {
            Numbers::Working
        } else {
            Numbers::Decoded
        };
        Ok((raster, numbers))
    }

    /// The key that library color `color` is matched by in pixels of `numbers`: the color it shows,
    /// or the numbers it has in the document's RGB color space. `None` for pixels traced as they are
    /// decoded, which match [`LibraryColor::decoded`].
    fn key(&self, numbers: Numbers, color: &Color) -> Option<[u8; 3]> {
        let key = match numbers {
            Numbers::Decoded => return None,
            Numbers::Srgb => self.cms.display_rgb(color),
            // With the intent the canvas shows both the image and the swatch with.
            Numbers::Working => {
                let Color::Rgb { r, g, b } = self.cms.convert(color, Model::Rgb, Intent::RelativeColorimetric) else { return None };
                [r, g, b]
            }
        };
        Some(key.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8))
    }
}

/// What the numbers of a gray or RGB image's traced pixels are ([`TaggedSource::raster`]).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Numbers {
    /// As decoded: no pixel was converted, and the document's RGB is sRGB or the image has no
    /// usable profile.
    Decoded,
    /// Display sRGB, which differs from the document's own RGB or was converted from a profile.
    Srgb,
    /// The document's own RGB color space, which is not sRGB.
    Working,
}

impl PartialEq for TaggedSource {
    fn eq(&self, other: &Self) -> bool {
        self.cms.settings() == other.cms.settings() && self.profiles_generation == other.profiles_generation && self.rgb == other.rgb
    }
}

impl std::fmt::Debug for TaggedSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TaggedSource").field("rgb", &self.rgb).finish_non_exhaustive()
    }
}

/// A CMYK image traced as it shows: its inks through the CMYK profile the canvas draws them
/// through ([`CmykSource::shown_cms`], [`shown_raster`]), not the RGB its file decodes to without
/// a profile, within the canvas dimension limit. The worker converts library colors with the
/// same display table as the pixels.
#[derive(Clone)]
struct CmykSource {
    blob: ImageBlob,
    /// The document's color settings ([`crate::cmd::colormgmt::doc_cms`]).
    cms: Arc<Cms>,
    /// Loaded-profile revision, so reloading a profile invalidates otherwise equal settings.
    profiles_generation: u64,
    /// The image object shows its inks through the CMYK profile its file embeds
    /// ([`vectorcraft_doc::NodeExtras::embedded_profile`]), in an RGB document.
    embedded: bool,
    /// The document is CMYK and the trace is in Color mode: each traced color can keep the image's
    /// own closest shown inks ([`nearest_inks`]).
    keep_inks: bool,
}

/// The canvas display pixmap stores each dimension in 16 bits (`render::ink::inks_pixmap`).
fn cmyk_canvas_size(blob: &ImageBlob) -> bool {
    blob.header_size().is_some_and(|(w, h)| u16::try_from(w).is_ok() && u16::try_from(h).is_ok())
}

impl CmykSource {
    /// An image's CMYK trace settings, shared by tracing and Ignore Color sampling.
    fn new(d: &Document, node: &Node, blob: &ImageBlob, keep_inks: bool) -> Self {
        let mut source = Self::with_cms(node, blob, keep_inks, || crate::cmd::colormgmt::doc_cms(d));
        // The canvas shows every image's inks through a CMYK document's own profile.
        source.embedded = source.embedded && d.color_mode != vectorcraft_doc::ColorMode::Cmyk;
        source
    }

    /// Capture the profile revision before resolving a transform, so a replacement during
    /// resolution makes this snapshot stale at handoff and in the sampler cache.
    fn with_cms(node: &Node, blob: &ImageBlob, keep_inks: bool, resolve: impl FnOnce() -> Arc<Cms>) -> Self {
        Self {
            blob: blob.clone(),
            profiles_generation: vectorcraft_color::cms::profiles_generation(),
            cms: resolve(),
            embedded: node.extras().embedded_profile,
            keep_inks,
        }
    }

    /// Samples through a single cached display table per thread. The document context is cached
    /// by settings and loaded-profile revision, which survive tab switches but change on reload.
    /// Embedded profile bytes also form part of the key, since `shown_cms` creates a fresh context.
    fn sample_shown(&self, inks: [u8; 4]) -> [u8; 3] {
        let icc = self.embedded.then(|| self.blob.cmyk_icc_profile()).flatten();
        SAMPLED_INKS.with(|kept| {
            let mut kept = kept.borrow_mut();
            if let Some(cached) =
                kept.as_ref().filter(|c| c.cms.settings() == self.cms.settings() && c.profiles_generation == self.profiles_generation && c.icc == icc)
            {
                return cached.shown.rgb8(inks);
            }
            let (cms, _) = self.shown_cms();
            let shown = ShownInks::new(&cms);
            let rgb = shown.rgb8(inks);
            *kept = Some(SampledInks { cms: Arc::clone(&self.cms), profiles_generation: self.profiles_generation, icc, shown });
            rgb
        })
    }

    /// The color settings the canvas shows the image's inks through: with
    /// [`CmykSource::embedded`], the document's settings with the CMYK profile the image embeds
    /// when it has a usable one; otherwise the document's settings. The flag is `true` when the
    /// embedded profile is used.
    fn shown_cms(&self) -> (Arc<Cms>, bool) {
        let own = self.embedded.then(|| self.blob.cmyk_icc_profile()).flatten().and_then(|icc| self.cms.with_cmyk_icc(&icc).ok());
        match own {
            Some(own) => (Arc::new(own), true),
            None => (Arc::clone(&self.cms), false),
        }
    }
}

impl PartialEq for CmykSource {
    fn eq(&self, other: &Self) -> bool {
        self.blob == other.blob
            && self.cms.settings() == other.cms.settings()
            && self.profiles_generation == other.profiles_generation
            && self.embedded == other.embedded
            && self.keep_inks == other.keep_inks
    }
}

impl std::fmt::Debug for CmykSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CmykSource")
            .field("blob", &self.blob)
            .field("embedded", &self.embedded)
            .field("keep_inks", &self.keep_inks)
            .finish_non_exhaustive()
    }
}

/// The last Ignore Color sample's settings and table, bounded to one table on each thread.
struct SampledInks {
    cms: Arc<Cms>,
    profiles_generation: u64,
    icc: Option<Vec<u8>>,
    shown: ShownInks,
}

thread_local! {
    /// Reuse the expensive CMYK display table across sampler clicks with the same settings.
    static SAMPLED_INKS: std::cell::RefCell<Option<SampledInks>> = const { std::cell::RefCell::new(None) };
}

/// The display sRGB that ink amounts show as through color settings `cms`: the canvas's
/// interpolated CMYK display table, with only the resulting RGB rounded to 8 bits.
struct ShownInks(CmykLut);

impl ShownInks {
    fn new(cms: &Cms) -> Self {
        #[cfg(test)]
        SHOWN_TABLE_BUILDS.with(|n| n.set(n.get() + 1));
        Self(CmykLut::build(|inks| {
            let [x, y, z] = lab::lab_to_xyz(cms.cmyk_display_lab(inks));
            [x, y, z, 0.0]
        }))
    }

    /// Match CMYK colors through the raster's display table, preserving fractional inks;
    /// other models use the shown color settings.
    fn color_rgb8(&self, cms: &Cms, color: &Color) -> [u8; 3] {
        match *color {
            Color::Cmyk { c, m, y, k } => self.inks_rgb8([c, m, y, k].map(|v| v.clamp(0.0, 1.0))),
            _ => cms.display_rgb(color).map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8),
        }
    }

    fn rgb8(&self, inks: [u8; 4]) -> [u8; 3] {
        self.inks_rgb8(inks.map(|v| f32::from(v) / 255.0))
    }

    /// Convert ink amounts in 0..=1 through the display table, rounding only the RGB result.
    fn inks_rgb8(&self, inks: [f32; 4]) -> [u8; 3] {
        let [x, y, z, _] = self.0.apply(inks);
        lab::xyz_to_srgb([x, y, z]).map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
    }
}

/// Maximum distinct ink amounts retained for matching; more varied images use document color
/// conversion instead. This bounds both the histogram and the matching grid independently of pixels.
const MAX_MATCH_INKS: usize = 65_536;

/// The shown raster and bounded matching counts, with whether the ink limit forced separation.
struct ShownRaster {
    raster: tr::Raster,
    counts: HashMap<[u8; 4], u32>,
    exceeded: bool,
}

/// The raster that CMYK `inks` with optional `alpha` show as through `shown`, fitted within `max_pixels`, and,
/// with `count`, how many source pixels hold each ink amount, up to `cap` distinct amounts.
/// Above it the counts are discarded and traced colors use document conversion. Runs of one
/// ink amount convert once. Polls `steps` every 256 pixels and stops when it refuses more work.
/// Fully transparent pixels do not contribute matching inks. Reduction weights colors by alpha.
/// Reduction keeps at most 24 KiB of color sums, independent of image width; images that fit skip them.
fn shown_raster(
    inks: &Inks,
    alpha: Option<&[u8]>,
    shown: &ShownInks,
    mut count: bool,
    cap: usize,
    max_pixels: u64,
    steps: &dyn Fn(u64, u64) -> bool,
) -> Result<ShownRaster> {
    let (width, height) = tr::fit_size(inks.width, inks.height, max_pixels);
    let mut exceeded = false;
    let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
    #[cfg(test)]
    SHOWN_RGBA_BYTES.with(|n| n.set(n.get().max(rgba.capacity())));
    let mut counts: HashMap<[u8; 4], u32> = HashMap::new();
    let mut last: Option<([u8; 4], [u8; 3])> = None;
    let mut convert = |i: usize, p: [u8; 4], a: u8| -> Result<[u8; 3]> {
        if i.is_multiple_of(256) && !steps(0, 0) {
            return Err(EngineError::Cancelled);
        }
        #[cfg(test)]
        SHOWN_PIXELS.with(|n| n.set(n.get() + 1));
        let rgb = match last {
            Some((k, v)) if k == p => v,
            _ => {
                let v = shown.rgb8(p);
                last = Some((p, v));
                v
            }
        };
        if count && a != 0 {
            if !counts.contains_key(&p) && counts.len() == cap {
                counts = HashMap::new();
                count = false;
                exceeded = true;
            } else {
                *counts.entry(p).or_default() += 1;
            }
        }
        Ok(rgb)
    };
    let pixels = inks.data.as_chunks::<4>().0;
    if (width, height) == (inks.width, inks.height) {
        for (i, &p) in pixels.iter().enumerate() {
            let a = alpha.map_or(255, |alpha| alpha[i]);
            let [r, g, b] = convert(i, p, a)?;
            rgba.extend_from_slice(&[r, g, b, a]);
        }
    } else {
        // The same whole-pixel spans as box_reduced: every source pixel belongs to one output pixel.
        let boundary = |i: u32, n: u32, of: u32| (u64::from(i) * u64::from(of) / u64::from(n)) as usize;
        const COLUMNS: usize = 24 * 1024 / std::mem::size_of::<[u64; 7]>();
        let mut sums = vec![[0u64; 7]; (width as usize).min(COLUMNS)];
        #[cfg(test)]
        SHOWN_SCRATCH_BYTES.with(|n| n.set(n.get().max(sums.capacity() * std::mem::size_of::<[u64; 7]>())));
        let mut i = 0usize;
        for ty in 0..height {
            let rows = boundary(ty, height, inks.height)..boundary(ty + 1, height, inks.height);
            for start in (0..width as usize).step_by(COLUMNS) {
                let len = sums.len().min(width as usize - start);
                let sums = &mut sums[..len];
                sums.fill([0; 7]);
                for sy in rows.clone() {
                    for (dx, sum) in sums.iter_mut().enumerate() {
                        let tx = (start + dx) as u32;
                        let cols = boundary(tx, width, inks.width)..boundary(tx + 1, width, inks.width);
                        for sx in cols {
                            let at = sy * inks.width as usize + sx;
                            let a = u64::from(alpha.map_or(255, |alpha| alpha[at]));
                            let rgb = convert(i, pixels[at], a as u8)?;
                            i += 1;
                            for (k, v) in rgb.into_iter().enumerate() {
                                sum[k] += u64::from(v) * a;
                                sum[4 + k] += u64::from(v);
                            }
                            sum[3] += a;
                        }
                    }
                }
                for (dx, sum) in sums.iter().enumerate() {
                    let tx = (start + dx) as u32;
                    let cols = boundary(tx + 1, width, inks.width) - boundary(tx, width, inks.width);
                    let n = (rows.len() * cols) as u64;
                    let mean = |v: u64, n: u64| ((v + n / 2) / n) as u8;
                    let rgb: [u8; 3] = std::array::from_fn(|k| if sum[3] == 0 { mean(sum[4 + k], n) } else { mean(sum[k], sum[3]) });
                    rgba.extend_from_slice(&[rgb[0], rgb[1], rgb[2], mean(sum[3], n)]);
                }
            }
        }
    }
    let raster = tr::Raster::new(width, height, rgba).map_err(|e| EngineError::Other(e.to_string()))?;
    Ok(ShownRaster { raster, counts, exceeded })
}

/// Every display color a trace fills or strokes with: its paths' and seam fills' colors and the
/// stops of their gradients.
fn traced_colors<'a>(res: &'a tr::TraceResult, seams: Option<&'a tr::SeamFills>) -> impl Iterator<Item = [u8; 3]> + 'a {
    res.paths.iter().chain(seams.into_iter().flat_map(|f| &f.strokes)).flat_map(|tp| {
        let stops = tp.gradient.iter().flat_map(|g| g.stops.iter().map(|&(_, c)| c));
        std::iter::once(tp.color).chain(stops)
    })
}

/// For each of `wanted` (traced display colors), the ink amounts among `counts` (an image's inks
/// and how many pixels hold each) whose display color through `shown` is closest to it; at equal
/// distance, the inks more pixels hold, then the lower ink amounts. The display colors are kept in
/// a grid of 16 × 16 × 16 cells, searched outwards from the wanted color's cell until no closer
/// one can remain.
fn nearest_inks(
    counts: HashMap<[u8; 4], u32>,
    shown: &ShownInks,
    wanted: impl IntoIterator<Item = [u8; 3]>,
    steps: &dyn Fn(u64, u64) -> bool,
) -> Result<HashMap<[u8; 3], [u8; 4]>> {
    nearest_held(counts.into_iter().map(|(ink, n)| (shown.rgb8(ink), ink, n)), wanted, steps)
}

/// [`nearest_inks`] of `held`: each ink amount's display color, the ink amount and how many
/// pixels hold it.
fn nearest_held(
    held: impl IntoIterator<Item = ([u8; 3], [u8; 4], u32)>,
    wanted: impl IntoIterator<Item = [u8; 3]>,
    steps: &dyn Fn(u64, u64) -> bool,
) -> Result<HashMap<[u8; 3], [u8; 4]>> {
    let mut work = 0u64;
    let mut poll = || {
        let check = work.is_multiple_of(256);
        work += 1;
        if check && !steps(0, 0) { Err(EngineError::Cancelled) } else { Ok(()) }
    };
    const CELLS: usize = 16;
    /// An ink amount's display color, the ink amount and how many pixels hold it.
    type Held = ([u8; 3], [u8; 4], u32);
    let cell = |c: [u8; 3]| c.map(|v| usize::from(v) >> 4);
    let mut grid: Vec<Vec<Held>> = vec![vec![]; CELLS * CELLS * CELLS];
    for (rgb, ink, n) in held {
        poll()?;
        let [r, g, b] = cell(rgb);
        grid[(r * CELLS + g) * CELLS + b].push((rgb, ink, n));
    }
    let mut out = HashMap::new();
    for want in wanted {
        poll()?;
        if out.contains_key(&want) {
            continue;
        }
        let at = cell(want);
        let dist = |rgb: [u8; 3]| (0..3).map(|k| (i32::from(rgb[k]) - i32::from(want[k])).pow(2)).sum::<i32>();
        // (distance, fewer pixels last, ink amounts): the smallest wins.
        let mut best: Option<(i32, std::cmp::Reverse<u32>, [u8; 4])> = None;
        for ring in 0..CELLS {
            let span = |a: usize| a.saturating_sub(ring)..=(a + ring).min(CELLS - 1);
            for r in span(at[0]) {
                for g in span(at[1]) {
                    for b in span(at[2]) {
                        poll()?;
                        if [r, g, b].iter().zip(at).all(|(&v, a)| v.abs_diff(a) < ring) {
                            continue;
                        }
                        for &(rgb, ink, n) in &grid[(r * CELLS + g) * CELLS + b] {
                            poll()?;
                            let key = (dist(rgb), std::cmp::Reverse(n), ink);
                            if best.is_none_or(|b| key < b) {
                                best = Some(key);
                            }
                        }
                    }
                }
            }
            // A color in a cell `ring + 1` cells away is at least `16 * ring + 1` away on one channel,
            // so it can only tie or beat a best that is not closer than that.
            let past = 16 * i32::try_from(ring).unwrap_or(i32::MAX) + 1;
            if best.is_some_and(|(d, ..)| d < past * past) {
                break;
            }
        }
        if let Some((_, _, ink)) = best {
            out.insert(want, ink);
        }
    }
    Ok(out)
}

/// What `imageTrace.make` and `imageTrace.makeAndExpand` take from the session before they trace.
struct Prepared {
    inputs: TraceInputs,
    trace: tr::TraceParams,
    view: Option<TraceView>,
    /// The settings asked for, which the Image Trace object keeps.
    params_json: Value,
    preset_label: String,
    library: Vec<LibraryColor>,
}

/// The object `imageTrace.make` would trace, without preparing settings or reading image bytes.
pub fn image_trace_target(s: &Session, p: &Value) -> Result<NodeId> {
    target_image(s, "imageTrace.make", p).map(|(target, _)| target)
}

fn target_image(s: &Session, c: &str, p: &Value) -> Result<(NodeId, Box<ImageObject>)> {
    let roots = root_ids(s, p)?;
    let d = &s.doc()?.doc;
    // The source image an Image Trace object keeps is traced through that object, so it is never
    // the object traced, and naming only such images is an error.
    let source = |r: &NodeId| is_trace_source(d, *r);
    roots
        .iter()
        .filter(|r| !source(r))
        .find_map(|r| {
            let n = d.node(*r)?;
            match &n.kind {
                NodeKind::Image(i) => Some((*r, i.clone())),
                _ if is_trace_group(n) => match &n.children()?.first()?.kind {
                    NodeKind::Image(i) => Some((*r, i.clone())),
                    _ => None,
                },
                _ => None,
            }
        })
        .ok_or_else(|| match roots.iter().find(|r| source(r)) {
            Some(r) => bad(c, format!("object {} is the source image of an Image Trace object: trace that object", r.0)),
            None => bad(c, "select an image (or an Image Trace group)"),
        })
}

/// What command `c` with params `p` traces, and how, from the session: everything but the trace.
fn prepare(s: &Session, c: &str, p: &Value) -> Result<Prepared> {
    let mut params = trace_params(s, c, p)?;
    let view = view_param(c, p)?;
    let by_color = c == "imageTrace.makeAndExpand" && by_color_param(c, p)?;
    if by_color && params.auto_grouping {
        return Err(bad(c, "byColor can't split Auto Grouping groups: trace without Auto Grouping"));
    }
    let params_json = serde_json::to_value(&params).map_err(|e| EngineError::Other(e.to_string()))?;
    // The preset's name if the parameters are exactly that preset's or its enhanced version's (a
    // saved preset's under its saved name), else "Custom".
    let named = crate::cmd::recorded_text(p, "preset", c)?.unwrap_or("Default");
    let is = |b: Option<tr::TraceParams>| b.and_then(|b| serde_json::to_value(&b).ok()).as_ref() == Some(&params_json);
    let saved = s.trace_preset(named).filter(|q| tr::preset(named).is_none() && is(Some(q.params.clone()))).map(|q| q.name.clone());
    let preset_label = match saved {
        Some(name) => name,
        None if is(tr::preset(named)) || is(tr::enhanced_preset(named)) => named.to_string(),
        None => "Custom".to_string(),
    };
    // The image (inside a trace group, or selected directly).
    let (target, image) = target_image(s, c, p)?;
    // The traced shapes are placed by the image's transform, which a distortion overrides: the
    // command stops before any pixels are read.
    let distorted = s.doc()?.doc.node(target).is_some_and(|n| {
        n.is_distorted_image() || (is_trace_group(n) && n.children().and_then(|c| c.first()).is_some_and(|i| i.is_distorted_image()))
    });
    if distorted {
        return Err(crate::cmd::xform::distorted_image_error(c, target));
    }
    if by_color && s.doc()?.doc.node(target).is_some_and(vectorcraft_render::effects::has_pathfinder) {
        return Err(bad(c, LIVE_PATHFINDER_BY_COLOR));
    }
    let blob = s.doc()?.doc.images.get(&image.key).ok_or_else(|| EngineError::Other(format!("image data `{}` is missing", image.key)))?;
    let bytes = Arc::clone(&blob.bytes);
    let d = &s.doc()?.doc;
    // The image object itself: the target, or the first child of the trace group it is.
    let image_node = d.node(target).and_then(|n| if matches!(n.kind, NodeKind::Image(_)) { Some(n) } else { n.children()?.first().map(|c| &**c) });
    let cmyk = image_node
        .filter(|_| blob.is_cmyk())
        .map(|node| CmykSource::new(d, node, blob, d.color_mode == vectorcraft_doc::ColorMode::Cmyk && params.mode == tr::Mode::Color));
    let tagged = (!blob.is_cmyk()).then(|| TaggedSource::new(d));
    let library = trace_library(c, s, &mut params)?;
    let traced_with = serde_json::to_value(&params).map_err(|e| EngineError::Other(e.to_string()))?;
    let st = s.doc()?;
    let inputs = TraceInputs {
        doc: st.uid,
        reverts: st.reverts,
        target,
        image,
        params: traced_with,
        swatches: params.swatches.clone(),
        colors: library.iter().map(|l| l.color).collect(),
        bytes,
        cmyk,
        tagged,
    };
    Ok(Prepared { inputs, trace: params, view, params_json, preset_label, library })
}

/// What a trace made of an image: the size in pixels it was decoded at, the paths, and their seam
/// fills, if any ([`seams_within`]).
pub struct Traced {
    inputs: TraceInputs,
    raster: (u32, u32),
    res: tr::TraceResult,
    /// The matching keys used by the trace, in Document Library order, for paint lookup.
    swatches: Vec<[u8; 3]>,
    seams: Option<tr::SeamFills>,
    /// A CMYK image traced in Color mode in a CMYK document: each traced color's own inks
    /// ([`nearest_inks`]). Empty otherwise.
    inks: HashMap<[u8; 3], [u8; 4]>,
    /// The traced colors are display sRGB: a CMYK image traced as its inks show
    /// ([`shown_raster`]), or one traced in the colors its embedded profile shows
    /// ([`TaggedSource::raster`]). Otherwise they are the image's own RGB samples.
    display: bool,
    /// Source-ink matching exceeded `ink_cap`; warn only if an output paint needs conversion.
    exceeded_ink_cap: bool,
    /// The matching limit used for this trace, retained for the warning on a handed-in trace.
    ink_cap: usize,
    /// Warnings from decoding the source and making the seam fills, returned by Make even for a
    /// handed-in trace.
    warnings: Vec<String>,
}

impl Traced {
    /// Hand it to the next run of its command with the same inputs ([`TraceRun::params`]) in the
    /// document it was made in, which applies it as one undo step instead of tracing again. Any
    /// other trace drops it and traces again, a trace in another document included, and so does
    /// the command after File › Revert replaced the document's content.
    pub fn hand_in(self, s: &mut Session) {
        s.trace_hand_off = Some(self);
    }
}

/// Decode the image bytes of `inputs` and trace them with `params`, telling `steps` how far it has
/// got ([`tr::trace_watched`]); [`EngineError::Cancelled`] once `steps` answers `false`.
fn trace_now(inputs: &TraceInputs, params: &tr::TraceParams, steps: &(dyn Fn(u64, u64) -> bool + Sync)) -> Result<Traced> {
    trace_with_ink_cap(inputs, params, MAX_MATCH_INKS, steps)
}

/// Trace with at most `cap` distinct source inks retained for matching ([`trace_now`]).
fn trace_with_ink_cap(inputs: &TraceInputs, params: &tr::TraceParams, cap: usize, steps: &(dyn Fn(u64, u64) -> bool + Sync)) -> Result<Traced> {
    trace_with_limits(inputs, params, cap, tr::MAX_SOURCE_PIXELS, tr::MAX_PIXELS, MAX_TRACE_ANCHORS, steps)
}

/// Trace with CMYK source and fitted pixel limits, as [`tr::Raster::decode_to_fit`] uses for RGB,
/// and with at most `max_anchors` anchors in the paths and their seam fills together.
fn trace_with_limits(
    inputs: &TraceInputs,
    params: &tr::TraceParams,
    cap: usize,
    max_source: u64,
    max_pixels: u64,
    max_anchors: usize,
    steps: &(dyn Fn(u64, u64) -> bool + Sync),
) -> Result<Traced> {
    #[cfg(test)]
    TRACES_ON_THIS_THREAD.with(|n| n.set(n.get() + 1));
    // A CMYK image is traced as its inks show on the canvas ([`CmykSource::shown_cms`]), with the
    // same source and fitted pixel limits as decoded RGB (the paths are scaled back). Inks shown
    // through an embedded profile do not mean the same colors in the document's CMYK, so the
    // traced colors are then converted ([`traced_color`]) rather than kept as the image's inks.
    let mut params = std::borrow::Cow::Borrowed(params);
    let shown = if let Some(c) = &inputs.cmyk {
        if !steps(0, 0) {
            return Err(EngineError::Cancelled);
        }
        if let Some((width, height)) = c.blob.header_size()
            && u64::from(width) * u64::from(height) > max_source
        {
            let e = tr::TraceError::TooLarge { width, height, max: max_source >> 20 };
            return Err(EngineError::Other(e.to_string()));
        }
        #[cfg(test)]
        CMYK_DECODES.with(|n| n.set(n.get() + 1));
        let decoded = if cmyk_canvas_size(&c.blob) {
            match vectorcraft_doc::cmyk::extra_samples_tiff_inks(&c.blob.bytes).map_err(|e| EngineError::Other(e.into()))? {
                Some((inks, alpha)) => Some((inks, Some(alpha))),
                None => c.blob.try_cmyk().map_err(|e| EngineError::Other(e.to_string()))?.map(|inks| (inks, None)),
            }
        } else {
            None
        };
        if let Some((inks, alpha)) = decoded {
            let pixels = u64::from(inks.width) * u64::from(inks.height);
            if pixels > max_source {
                let e = tr::TraceError::TooLarge { width: inks.width, height: inks.height, max: max_source >> 20 };
                return Err(EngineError::Other(e.to_string()));
            }
            // Refuse cancellation before building the display table or allocating/fitting RGBA.
            if !steps(0, 0) {
                return Err(EngineError::Cancelled);
            }
            let (cms, embedded) = c.shown_cms();
            let shown = ShownInks::new(&cms);
            params.to_mut().swatches = inputs.colors.iter().map(|color| shown.color_rgb8(&cms, color)).collect();
            // Without gradients, every library-palette paint comes from a swatch, not source inks.
            let count = c.keep_inks && !embedded && (params.palette != tr::Palette::DocumentLibrary || params.gradients);
            let raster = shown_raster(&inks, alpha.as_deref(), &shown, count, cap, max_pixels, steps)?;
            // Matching counts exclude fully transparent source pixels; RGBA storage is fitted to the trace limit.
            drop(inks);
            if pixels > max_pixels {
                if !steps(0, 0) {
                    return Err(EngineError::Cancelled);
                }
                #[cfg(test)]
                CMYK_FITS.with(|n| n.set(n.get() + 1));
            }
            Some((raster, shown))
        } else {
            None
        }
    } else {
        None
    };
    let mut warnings = Vec::new();
    if inputs.cmyk.is_some() && shown.is_none() {
        warnings.push(
            if inputs.cmyk.as_ref().is_some_and(|c| !cmyk_canvas_size(&c.blob)) {
                "The CMYK image exceeds the canvas profile display dimension limit; Image Trace used decoded RGB to match the canvas."
            } else {
                "The CMYK image's inks could not be read; Image Trace used decoded RGB instead, so colors may differ from the canvas."
            }
            .into(),
        );
    }
    let exceeded_ink_cap = shown.as_ref().is_some_and(|(raster, _)| raster.exceeded);
    let (raster, counts, shown, tagged_srgb) = match (shown, &inputs.tagged) {
        (Some((raster, shown)), _) => (raster.raster, raster.counts, Some(shown), false),
        (None, Some(tagged)) => {
            let (raster, numbers) = tagged.raster(&inputs.bytes, steps)?;
            if let Some(keys) = inputs.colors.iter().map(|color| tagged.key(numbers, color)).collect::<Option<Vec<_>>>() {
                params.to_mut().swatches = keys;
            }
            (raster, HashMap::new(), None, numbers == Numbers::Srgb)
        }
        (None, None) => (tr::Raster::decode_to_fit(&inputs.bytes).map_err(|e| EngineError::Other(e.to_string()))?, HashMap::new(), None, false),
    };
    if !steps(0, 0) {
        return Err(EngineError::Cancelled);
    }
    let res = tr::trace_watched(&raster, &params, max_anchors, steps).map_err(|e| match e {
        tr::TraceError::Cancelled => EngineError::Cancelled,
        e => EngineError::Other(e.to_string()),
    })?;
    if !steps(0, 0) {
        return Err(EngineError::Cancelled);
    }
    let size = (raster.width, raster.height);
    let outlined = seam_unit(inputs.image.xf, raster_xf(&inputs.image, size)).is_none();
    let (seams, left_out) = seams_within(&res, &params, size, max_anchors, outlined, steps)?;
    warnings.extend(left_out.map(String::from));
    let inks = match &shown {
        Some(shown) if !counts.is_empty() => nearest_inks(counts, shown, traced_colors(&res, seams.as_ref()), steps)?,
        _ => HashMap::new(),
    };
    let display = shown.is_some() || tagged_srgb;
    let swatches = params.swatches.clone();
    Ok(Traced { inputs: inputs.clone(), raster: size, res, swatches, seams, inks, display, exceeded_ink_cap, ink_cap: cap, warnings })
}

/// Pixel space of a `size` raster decoded from `img` → the image object's pixel space → document.
fn raster_xf(img: &ImageObject, size: (u32, u32)) -> craft_geom::Affine {
    let sx = img.width.max(1) as f64 / size.0.max(1) as f64;
    let sy = img.height.max(1) as f64 / size.1.max(1) as f64;
    img.xf * craft_geom::Affine::scale_non_uniform(sx, sy)
}

/// Whether `xf` scales every direction alike (turning and mirroring allowed): its axes keep equal
/// lengths and stay at right angles.
fn scales_alike(xf: craft_geom::Affine) -> bool {
    let [a, b, c, d, _, _] = xf.as_coeffs();
    let (across, down) = (a * a + b * b, c * c + d * d);
    let t = across + down;
    t.is_finite() && t > 0.0 && (across - down).abs() <= 1e-9 * t && (a * c + b * d).abs() <= 1e-9 * t
}

/// The smallest length that `xf` scales a unit vector to (its smaller singular value): the
/// difference of the lengths of its turning part and its stretching part.
fn least_scale(xf: craft_geom::Affine) -> f64 {
    let [a, b, c, d, _, _] = xf.as_coeffs();
    let turning = ((a + d) / 2.0).hypot((b - c) / 2.0);
    let stretching = ((a - d) / 2.0).hypot((b + c) / 2.0);
    (turning - stretching).abs()
}

/// Document units per raster pixel for the seam fills' strokes when the image object's transform
/// `img_xf` scales every direction alike: the smaller scale of the raster-to-document transform
/// `xf`, so that a stroke 1.5 pixels wide covers at most 0.75 pixels on each side of its edge at
/// any angle. (A raster decoded scaled down to fit can be scaled a little differently across and
/// down, as each side is rounded.) `None` when `img_xf` stretches one direction more than another
/// or is degenerate, where a stroke of any one width would cover more pixels across some edges
/// than across others.
fn seam_unit(img_xf: craft_geom::Affine, xf: craft_geom::Affine) -> Option<f64> {
    let least = least_scale(xf);
    (scales_alike(img_xf) && least.is_finite() && least > 0.0).then_some(least)
}

/// The seam fills of `res`, traced with `params` from a `size` raster ([`tr::seam_fills`]), while
/// the paths, the seam fills and their clip together stay within `max` anchors. With `outlined`,
/// each stroke is replaced by a filled path, its outline in raster pixels ([`outline_seams`]),
/// for an image stretched more one way than another ([`seam_unit`]). The strokes have at most as
/// many anchors as the paths and the clip at most [`SEAM_CLIP_ANCHORS`], so a trace whose paths
/// have more than half of `max` less four gets none. Outlines, which have more anchors, are
/// counted as each is made, and none is made when [`SEAM_OUTLINE_ANCHORS`] times the strokes'
/// anchors would not fit, or once those made so far no longer fit. Returns [`SEAMS_OVER_LIMIT`]
/// when the budget prevents checking for seams between eligible paths or making their outlines.
/// Returns [`EngineError::Cancelled`] when `steps` returns `false`.
fn seams_within(
    res: &tr::TraceResult,
    params: &tr::TraceParams,
    size: (u32, u32),
    max: usize,
    outlined: bool,
    steps: &(dyn Fn(u64, u64) -> bool + Sync),
) -> Result<(Option<tr::SeamFills>, Option<&'static str>)> {
    if res.anchor_count().saturating_mul(2).saturating_add(SEAM_CLIP_ANCHORS) > max {
        return Ok((None, tr::can_have_seam_fills(&res.paths, params).then_some(SEAMS_OVER_LIMIT)));
    }
    let Some(mut seams) = tr::seam_fills(&res.paths, params, size) else { return Ok((None, None)) };
    if outlined {
        let strokes = seams.strokes.iter().map(|tp| tp.path.anchor_count()).sum::<usize>();
        let estimate = strokes.saturating_mul(SEAM_OUTLINE_ANCHORS).saturating_add(SEAM_CLIP_ANCHORS);
        if res.anchor_count().saturating_add(estimate) > max {
            return Ok((None, Some(SEAMS_OVER_LIMIT)));
        }
        let budget = max.saturating_sub(res.anchor_count()).saturating_sub(SEAM_CLIP_ANCHORS);
        if !outline_seams(&mut seams.strokes, budget, steps)? {
            return Ok((None, Some(SEAMS_OVER_LIMIT)));
        }
        seams.strokes.retain(|tp| !tp.path.is_empty());
        if seams.strokes.is_empty() {
            return Ok((None, None));
        }
    }
    Ok((Some(seams), None))
}

/// The most anchors the seam fills' clip has: the image's box cut to the box of the traced paths
/// ([`within_box`]), four corners and at most four more where the image is turned.
const SEAM_CLIP_ANCHORS: usize = 8;

/// How many seam strokes [`outline_seams`] outlines between asking whether to go on.
const SEAM_OUTLINE_STEP: usize = 64;

/// Outline each of `strokes` ([`outlined_seam`]) while the outlines' anchors stay within `budget`,
/// asking `steps` every [`SEAM_OUTLINE_STEP`] strokes whether to go on → whether every outline
/// fits (it stops at the first that does not), or [`EngineError::Cancelled`] once `steps`
/// answers `false`.
fn outline_seams(strokes: &mut [tr::TracedPath], budget: usize, steps: &(dyn Fn(u64, u64) -> bool + Sync)) -> Result<bool> {
    let mut total = 0usize;
    for (i, tp) in strokes.iter_mut().enumerate() {
        if i % SEAM_OUTLINE_STEP == 0 && !steps(0, 0) {
            return Err(EngineError::Cancelled);
        }
        outlined_seam(tp);
        total = total.saturating_add(tp.path.anchor_count());
        if total > budget {
            return Ok(false);
        }
    }
    Ok(true)
}

/// About how many anchors a seam stroke's outline ([`outlined_seam`]) has for each anchor of the
/// stroke: both sides of each segment and a round join at each anchor. Curves can take more.
const SEAM_OUTLINE_ANCHORS: usize = 6;

/// Replace a seam stroke `tp` by the area it covers, as a filled path in the same raster pixels:
/// butt caps and round joins, as the strokes have.
fn outlined_seam(tp: &mut tr::TracedPath) {
    if let Some(width) = tp.stroke.take() {
        tp.path = craft_pathops::outline_stroke(&tp.path, width, craft_pathops::Cap::Butt, craft_pathops::Join::Round, 4.0);
    }
}

/// How far (raster pixels) a side of a traced stroke's width profile may stray from the width traced.
const PROFILE_SLACK: f64 = 0.15;

/// The width profile of the traced stroke `tp` (`None` for one width), with few enough points to
/// edit. `xf` takes raster pixels to the document. Unless it scales `alike` in every direction,
/// some parts of the path grow more than others, and the widths keep their places on it.
fn traced_profile(tp: &tr::TracedPath, xf: craft_geom::Affine, alike: bool) -> Result<Option<WidthProfile>> {
    let Some(width) = tp.stroke.filter(|_| !tp.widths.is_empty()) else { return Ok(None) };
    let places = if alike { vec![] } else { tp.path.subpaths.first().map(|sp| moved_places(sp, xf)).unwrap_or_default() };
    let place = |t: f64| {
        let i = places.partition_point(|p| p.0 < t);
        match (i.checked_sub(1).and_then(|i| places.get(i)), places.get(i)) {
            (Some(&(a, x)), Some(&(b, y))) if b > a => x + (y - x) * (t - a) / (b - a),
            // The ends stay where they are.
            _ => t,
        }
    };
    let sides: Vec<_> = tp.widths.iter().map(|&(t, factor)| (place(t), factor, factor)).collect();
    // Half of a stroke's width is on each side of its path.
    crate::cmd::addons::sparse_profile(&sides, PROFILE_SLACK / (width / 2.0)).map(Some)
}

/// Points along `sp`, each by its share of the path's length before and after `xf`.
fn moved_places(sp: &craft_geom::SubPath, xf: craft_geom::Affine) -> Vec<(f64, f64)> {
    use craft_geom::ParamCurve;
    /// Enough for a traced curve, which turns less than half way round.
    const STEPS: usize = 32;
    let (mut before, mut after) = (0.0, 0.0);
    let mut places = vec![(0.0, 0.0)];
    for i in 0..sp.segment_count() {
        let c = sp.segment(i);
        let mut last = c.p0;
        for k in 1..=STEPS {
            let p = c.eval(k as f64 / STEPS as f64);
            before += last.distance(p);
            after += (xf * last).distance(xf * p);
            last = p;
            places.push((before, after));
        }
    }
    if !(before > 0.0 && after > 0.0 && before.is_finite() && after.is_finite()) {
        return vec![];
    }
    for p in &mut places {
        *p = (p.0 / before, p.1 / after);
    }
    places
}

/// An Image Trace made away from its command, off the UI thread (#3098). [`TraceRun::prepare`]
/// takes what `imageTrace.make` or `imageTrace.makeAndExpand` traces from the session, checked as
/// the command checks it; [`TraceRun::run`] decodes and traces the image without the session, on
/// any thread; [`Traced::hand_in`] gives the result to the command.
pub struct TraceRun {
    command: &'static str,
    params: Value,
    prepared: Prepared,
}

impl TraceRun {
    /// The trace `command` (`imageTrace.make` or `imageTrace.makeAndExpand`) with params `p` makes
    /// in the active document.
    pub fn prepare(s: &Session, command: &str, p: &Value) -> Result<TraceRun> {
        let command = match command {
            "imageTrace.make" => "imageTrace.make",
            "imageTrace.makeAndExpand" => "imageTrace.makeAndExpand",
            other => return Err(EngineError::Other(format!("`{other}` doesn't trace an image"))),
        };
        let prepared = prepare(s, command, p)?;
        check_named_editable(s, p, &[prepared.inputs.target], command)?;
        // The object traced is named, so the command applies the trace to it whatever is
        // selected by then.
        let mut params = if p.is_object() { p.clone() } else { json!({}) };
        if let Some(o) = params.as_object_mut() {
            o.remove("ids");
            o.insert("id".into(), json!(prepared.inputs.target.0));
        }
        Ok(TraceRun { command, params, prepared })
    }

    /// `imageTrace.make` or `imageTrace.makeAndExpand`.
    pub fn command(&self) -> &'static str {
        self.command
    }

    /// The command's params that apply this trace: those it was prepared with, the object traced
    /// in `id`.
    pub fn params(&self) -> &Value {
        &self.params
    }

    /// The object it traces: an image, or an Image Trace object traced again.
    pub fn target(&self) -> NodeId {
        self.prepared.inputs.target
    }

    /// The size in pixels of the image it traces.
    pub fn image_size(&self) -> (u32, u32) {
        (self.prepared.inputs.image.width, self.prepared.inputs.image.height)
    }

    /// Does it still apply: would the command trace the same object, image, pixels and settings
    /// now, in the document it was prepared in, with no File › Revert since?
    pub fn current(&self, s: &Session) -> bool {
        prepare(s, self.command, &self.params).is_ok_and(|now| now.inputs == self.prepared.inputs)
    }

    /// Has File › Revert replaced the content of the document it was prepared in since then? False
    /// when that document is no longer open.
    pub fn reverted(&self, s: &Session) -> bool {
        let TraceInputs { doc, reverts, .. } = self.prepared.inputs;
        s.documents().iter().any(|st| st.uid == doc && st.reverts != reverts)
    }

    /// Decode and trace the image, telling `steps` how far it has got → what it traced, or why it
    /// failed or stopped ([`EngineError::Cancelled`] once `steps` answers `false`). It touches no
    /// document, so it can run on any thread.
    pub fn run(&self, steps: &(dyn Fn(u64, u64) -> bool + Sync)) -> Result<Traced> {
        trace_now(&self.prepared.inputs, &self.prepared.trace, steps)
    }

    /// How many images this thread has decoded and traced so far.
    #[cfg(test)]
    pub(crate) fn traces_on_this_thread() -> usize {
        TRACES_ON_THIS_THREAD.with(std::cell::Cell::get)
    }
}

/// Put `tracing` in place of `target`, an image or its earlier tracing. The paths can cover less than the
/// image, so the envelopes around them keep the boxes that they map from.
fn put_tracing(d: &mut Document, target: NodeId, mut tracing: Node) -> Result<()> {
    let (parent, index, _) = d.position(target).ok_or(EngineError::NoNode(target))?;
    crate::cmd::object::mark_replacement(d, &[target], &mut tracing);
    d.keep_envelope_sources(&[target], |d| -> Result<()> {
        d.remove(target)?;
        d.insert(parent, index, tracing)?;
        Ok(())
    })
}

/// Apply a trace, looking up library paints with the very keys the worker matched against.
pub(super) fn trace_make(s: &mut Session, p: &Value, expand: bool) -> Result<Value> {
    let c = if expand { "imageTrace.makeAndExpand" } else { "imageTrace.make" };
    let handed_in = s.trace_hand_off.take();
    let Prepared { inputs, trace, view, params_json, preset_label, library } = prepare(s, c, p)?;
    // A trace handed in names its object, which may have been hidden or locked while it ran.
    check_named_editable(s, p, &[inputs.target], c)?;
    let group_by_color = expand && by_color_param(c, p)?;
    // A saved preset's settings join the journal entry, so a replay traces as this run did after
    // the preset is changed, renamed or deleted.
    let named = crate::cmd::recorded_text(p, "preset", c)?.unwrap_or("Default");
    if let Some(q) = s.trace_preset(named).filter(|_| tr::preset(named).is_none()) {
        let recorded = serde_json::to_value(&q.params).map_err(|e| EngineError::Other(e.to_string()))?;
        s.note_journal("savedPreset", recorded);
    }
    // A trace handed in for these very inputs ([`TraceRun`]), else one made now. A script's trace
    // stops when the script is asked to stop.
    let stop = s.script_in_run.then(|| s.script_interrupt());
    let Traced { raster, res, swatches, seams: seam_fills, inks, display, exceeded_ink_cap, ink_cap, mut warnings, .. } = match handed_in {
        Some(traced) if traced.inputs == inputs => traced,
        _ => trace_now(&inputs, &trace, &|_, _| stop.as_ref().is_none_or(|i| !i.is_set()))?,
    };
    let TraceInputs { target, image: img, .. } = inputs;
    warnings.extend(keep_warnings(&trace, &res));
    warnings.extend(trace_warnings((img.width, img.height), raster, res.worked_at));
    let xf = raster_xf(&img, raster);
    // Document units per raster pixel (stroke widths).
    let unit = xf.determinant().abs().sqrt();
    // Seam fills: strokes when the image is scaled alike in every direction; on an image stretched
    // more one way, the trace outlined them in raster pixels ([`seams_within`]).
    let seam_unit = seam_unit(img.xf, xf);
    let (npaths, anchors, colors) = (res.paths.len(), res.anchor_count(), res.palette.len());
    let label = if expand { "Image Trace (Make and Expand)" } else { "Image Trace" };
    // A library color fills with the swatch's own paint (its model kept), unlinked.
    // Keep the first swatch that traces as a given color. Build the lookup once per trace.
    let mut by_color: HashMap<[u8; 3], &Paint> = HashMap::new();
    for (key, color) in swatches.into_iter().zip(&library) {
        by_color.entry(key).or_insert(&color.paint);
    }
    let doc = &s.doc()?.doc;
    let store = crate::cmd::paint::StoreIn::document(doc);
    let display = display.then(|| crate::cmd::colormgmt::doc_cms(doc));
    // Paths, seam fills and gradient stops share palette colors: separate each only once.
    let converted = std::cell::RefCell::new(HashMap::new());
    let color = |rgb: [u8; 3]| *converted.borrow_mut().entry(rgb).or_insert_with(|| traced_color(store.as_ref(), display.as_deref(), &inks, rgb));
    // A stop asked for after the trace's last check, or while a handed-in trace is applied, does
    // not commit the trace.
    if stop.as_ref().is_some_and(|i| i.is_set()) {
        return Err(EngineError::Cancelled);
    }
    let levels = levels_below(s.doc()?, target);
    let (id, notes) = s.edit(label, |d, sel| {
        // What the tracing has no room for.
        let mut notes: Vec<String> = vec![];
        let mut src = d.node(target).cloned().ok_or(EngineError::NoNode(target))?;
        let mut image = if is_trace_group(&src) {
            src.children()
                .and_then(|c| c.first())
                .map(|c| (**c).clone())
                .ok_or_else(|| EngineError::Other("Image Trace: the traced image is missing".into()))?
        } else {
            src.clone()
        };
        image.visible = true;
        let mut children: Vec<Arc<Node>> = vec![];
        if !expand {
            let mut hidden = image.clone();
            hidden.visible = false;
            hidden.extras_mut().wrap = None;
            children.push(Arc::new(hidden));
        }
        let paint_of = |tp: &tr::TracedPath| {
            // Gradients: a path the tracer found to be a linear gradient is filled with it.
            tp.gradient.as_ref().map_or_else(
                || by_color.get(&tp.color).map_or_else(|| Paint::solid(color(tp.color)), |paint| (*paint).clone()),
                |g| traced_gradient(g, xf, &color),
            )
        };
        // The members of a group are a level deeper than the paths beside it.
        if seam_fills.is_some() && levels < 2 {
            notes.push(SEAMS_TOO_DEEP.into());
        }
        let seam_fills = seam_fills.as_ref().filter(|_| levels > 1);
        // Abutting: the seam fills, in a clip group of their own under every path, clipped to the
        // image's box within the traced paths' box: strokes, or on an image stretched more one
        // way, their outlines filled.
        let seam_member = |mut n: Node| {
            if levels == 2 {
                compound_as_path(&mut n);
            }
            Arc::new(n)
        };
        let strokes: Vec<Arc<Node>> = seam_fills
            .into_iter()
            .flat_map(|f| &f.strokes)
            .filter_map(|tp| {
                let outline = match (tp.stroke, seam_unit) {
                    (Some(width), Some(u)) => {
                        let mut n = shape_node(d, tp.path.transformed(xf), None);
                        n.appearance = Appearance {
                            items: vec![AppearanceItem::Stroke(StrokeLayer {
                                cap: LineCap::Butt,
                                join: LineJoin::Round,
                                ..StrokeLayer::new(paint_of(tp), width * u)
                            })],
                            ..Default::default()
                        }
                        .into();
                        return Some(seam_member(n));
                    }
                    // The trace leaves strokes only for an image scaled alike in every direction,
                    // with these same inputs; a stroke is left out here rather than outlined
                    // outside the anchor limit.
                    (Some(_), None) => return None,
                    (None, _) => tp.path.clone(),
                };
                if outline.is_empty() {
                    return None;
                }
                let mut n = shape_node(d, outline.transformed(xf), None);
                n.appearance = fill_only(paint_of(tp)).into();
                Some(seam_member(n))
            })
            .collect();
        let mut traced = Vec::with_capacity(res.paths.len());
        for tp in res.paths {
            let paint = paint_of(&tp);
            let profile = traced_profile(&tp, xf, seam_unit.is_some())?;
            let path = tp.path.transformed(xf);
            let mut n = shape_node(d, path, None);
            // Shapes: a path the tracer found to be a shape is that live shape.
            if let (Some(shape), NodeKind::Path { path, live, .. }) = (tp.shape, &mut n.kind) {
                let shape = traced_shape(shape, xf);
                *path = shape.to_path();
                *live = Some(Box::new(shape));
            }
            n.appearance = match tp.stroke {
                // Traced lines: round corners, and ends round or square as the tracer found them.
                Some(width) => Appearance {
                    items: vec![AppearanceItem::Stroke(StrokeLayer {
                        cap: if tp.square_caps { LineCap::Square } else { LineCap::Round },
                        join: LineJoin::Round,
                        profile,
                        ..StrokeLayer::new(paint, width * unit)
                    })],
                    ..Default::default()
                }
                .into(),
                None => fill_only(paint).into(),
            };
            traced.push(n);
        }
        // The seam fills' clip is the image's box cut to the box of the traced paths, so the group
        // stays within the box the paths measure.
        let art = traced.iter().filter_map(Node::geometric_bounds).reduce(|a, b| a.union(b));
        if let (Some(f), Some(art)) = (seam_fills.filter(|_| !strokes.is_empty()), art) {
            let corners: Vec<Point> = f.clip.subpaths.iter().flat_map(|sp| sp.anchors.iter().map(|a| xf * a.p)).collect();
            let inside = within_box(&corners, art);
            if inside.len() >= 3 {
                let mut clip = shape_node(d, craft_geom::PathData::single(craft_geom::SubPath::polyline(&inside, true)), None);
                if let NodeKind::Path { clipping, .. } = &mut clip.kind {
                    *clipping = true;
                }
                let members = std::iter::once(Arc::new(clip)).chain(strokes).collect();
                let mut g = Node::new(d.alloc_id(), NodeKind::Group { children: members, clip: true });
                g.name = Some(SEAM_FILLS_NAME.into());
                children.push(Arc::new(g));
            }
        }
        // The groups of Expand by color go around the paths.
        let (traced, merged) = grouped(d, traced, &res.parents, levels.saturating_sub(usize::from(group_by_color)));
        children.extend(traced);
        if merged {
            notes.push(vectorcraft_doc::depth::merged_note());
        }
        if group_by_color {
            children = color_groups(c, d, children)?;
        }
        let gid = d.alloc_id();
        let mut g = Node::group(gid, children);
        g.name = if expand { None } else { Some(TRACE_NAME.into()) };
        // A tracing too large for the text wrap leaves it on the hidden image, for Release to give
        // back and for a smaller tracing of it to take.
        let wrapped = if src.extras().wrap.is_some() { &src } else { &image };
        // Tracing again a tracing that is already without the options removes none of them.
        let had_wrap = expand || src.extras().wrap.is_some();
        let wrap_left = g.take_text_wrap(wrapped);
        if wrap_left && had_wrap {
            notes.push(WRAPS_DROPPED.into());
        }
        if !expand
            && g.extras().wrap.is_none()
            && let Some(hidden) = g.children_mut().and_then(|c| c.first_mut())
        {
            // An image's outline is within the limit.
            let _ = Arc::make_mut(hidden).take_text_wrap(wrapped);
        }
        // Tracing again keeps the tracing's note, tags and URL, including when expanding.
        // Without expansion, it also keeps the tracing's other object settings.
        if is_trace_group(&src) {
            // The attributes move from `src`, this edit's own copy of the tracing, without another copy.
            if src.extras().attrs.is_some() {
                g.extras_mut().attrs = src.extras_mut().attrs.take();
            }
            if !expand {
                g.visible = src.visible;
                g.locked = src.locked;
                g.opacity = src.opacity;
                g.blend = src.blend;
                g.isolate = src.isolate;
                g.knockout = src.knockout;
                g.knockout_shape = src.knockout_shape;
                g.appearance = src.appearance.clone();
            }
        }
        if !expand {
            // Tracing again keeps the object's view unless another is asked for, and the Split
            // view's divider.
            let view = view.unwrap_or_else(|| src.trace_view());
            let mut t = json!({
                "preset": preset_label, "params": params_json, "view": view.id(),
                "info": { "paths": npaths, "anchors": anchors, "colors": colors }
            });
            if let Some(split) = src.extras().trace.as_deref().and_then(|t| t.get("split")).filter(|v| !v.is_null()) {
                t["split"] = split.clone();
            }
            g.extras_mut().trace = Some(Box::new(t));
            // For Expand, which warns only about options that the limit left on the hidden image.
            g.set_trace_wrap_left(wrap_left);
            // Records the objects this trace made: every object in the tracing.
            let mut made = vec![];
            g.walk(&mut |n| made.push(n.id));
            g.set_trace_made(&vectorcraft_doc::TraceMade::of(made.into_iter().filter(|i| *i != gid)));
        }
        put_tracing(d, target, g)?;
        sel.set([gid]);
        Ok((gid, notes))
    })?;
    warnings.extend(notes);
    if exceeded_ink_cap && !converted.borrow().is_empty() {
        let mut limit = ink_cap.to_string();
        for at in (1..limit.len()).rev().skip(2).step_by(3) {
            limit.insert(at, ',');
        }
        warnings.push(format!(
            "The image has more than {limit} different ink mixes: its traced colors were separated through the document's CMYK profile \
             rather than taken from the image's own inks."
        ));
    }
    Ok(json!({ "id": id.0, "paths": npaths, "anchors": anchors, "colors": colors, "warnings": warnings }))
}

/// The part of the convex polygon `poly` inside `r`, as a polygon with at most four more corners
/// than `poly` (each side of `r` cuts at most one corner off and adds two); empty when none of it
/// is inside.
fn within_box(poly: &[Point], r: Rect) -> Vec<Point> {
    let sides: [&dyn Fn(Point) -> f64; 4] = [&|p| p.x - r.x0, &|p| r.x1 - p.x, &|p| p.y - r.y0, &|p| r.y1 - p.y];
    let mut out = poly.to_vec();
    for side in sides {
        let corners = std::mem::take(&mut out);
        for (k, &p) in corners.iter().enumerate() {
            let Some(&q) = corners.get((k + 1) % corners.len()) else { continue };
            let (dp, dq) = (side(p), side(q));
            if dp >= 0.0 {
                out.push(p);
            }
            if (dp > 0.0 && dq < 0.0) || (dp < 0.0 && dq > 0.0) {
                out.push(p + (q - p) * (dp / (dp - dq)));
            }
        }
    }
    out
}

/// Images larger than this on a side are traced, but more slowly: the trace says so.
pub const LARGE_TRACE_SIDE: u32 = 1500;

/// What a trace of an image of `size` pixels, traced at `traced` pixels, tells the user: that
/// Flat Logo averaged it down to `worked` pixels first, or else that a large image takes longer
/// (the public documentation's warning for images over 1500 px) and that one over the tracer's
/// [`tr::MAX_PIXELS`] was traced scaled down.
pub(crate) fn trace_warnings(size: (u32, u32), traced: (u32, u32), worked: Option<(u32, u32)>) -> Vec<String> {
    let mut out = vec![];
    if worked.is_none() && size.0.max(size.1) > LARGE_TRACE_SIDE {
        out.push(format!(
            "The image is {} × {} pixels, more than {LARGE_TRACE_SIDE} on a side: it is traced, but more slowly. A lower-fidelity preset or a smaller copy of the image traces faster.",
            size.0, size.1
        ));
    }
    if let Some(worked) = worked {
        out.push(format!("Flat Logo traced the image at {} × {} pixels, averaged down from {} × {}.", worked.0, worked.1, size.0, size.1));
    } else if u64::from(traced.0) * u64::from(traced.1) < u64::from(size.0) * u64::from(size.1) {
        out.push(format!(
            "The image was traced at {} × {} pixels, scaled down from {} × {} ({} megapixels at most).",
            traced.0,
            traced.1,
            size.0,
            size.1,
            tr::MAX_PIXELS >> 20
        ));
    }
    out
}

/// What a trace with Keep Colors tells the user: that nothing was traced because no color the
/// trace found matches a listed one, because Ignore Color left out the ones that match, or because
/// the ones that match produce no paths; each listed color that matches none of them; and that Flat
/// Logo mode does not use the list.
pub(crate) fn keep_warnings(params: &tr::TraceParams, res: &tr::TraceResult) -> Vec<String> {
    if params.keep_colors.is_empty() {
        return vec![];
    }
    if params.mode == tr::Mode::Logo {
        return vec!["Flat Logo mode does not use keepColors: it traces the colors named in logoColors, or the colors it finds.".to_string()];
    }
    if res.paths.is_empty() && res.keep_unmatched.len() == params.keep_colors.len() {
        return vec![format!("Nothing was traced: none of the colors the trace found matches keepColors ({}).", params.keep_colors.join(", "))];
    }
    let mut out = vec![];
    if res.paths.is_empty() && res.keep_ignored {
        out.push("Nothing was traced: Ignore Color leaves out every area of the colors keepColors lists.".to_string());
    } else if res.paths.is_empty() {
        out.push("Nothing was traced: the colors that match keepColors produce no paths.".to_string());
    }
    out.extend(res.keep_unmatched.iter().map(|c| format!("keepColors: none of the colors the trace found matches {c}, so nothing of it is traced.")));
    out
}

fn trace_targets(s: &Session, p: &Value) -> Result<Vec<NodeId>> {
    let d = &s.doc()?.doc;
    let v: Vec<NodeId> = root_ids(s, p)?.into_iter().filter(|i| d.node(*i).is_some_and(is_trace_group)).collect();
    if v.is_empty() {
        return Err(EngineError::Other("select an Image Trace object".into()));
    }
    Ok(v)
}

pub(super) fn trace_set_view(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "imageTrace.setView";
    let view = view_param(C, p)?.ok_or_else(|| bad(C, "view is required"))?;
    let split = split_param(C, p)?;
    let targets = trace_targets(s, p)?;
    check_named_editable(s, p, &targets, C)?;
    let d = &s.doc()?.doc;
    let result = |d: &vectorcraft_doc::Document| {
        let mut r = json!({ "ids": ids_json(&targets), "view": view.id() });
        if view == TraceView::Split
            && let Some(n) = targets.first().and_then(|g| d.node(*g))
        {
            r["split"] = json!(split.unwrap_or_else(|| n.trace_split()));
        }
        r
    };
    if targets.iter().all(|g| d.node(*g).is_some_and(|n| n.trace_view() == view && split.is_none_or(|f| n.trace_split() == f))) {
        return Ok(result(d));
    }
    s.edit("Image Trace View", |d, _| {
        // A view that shows the source image counts it in the box of the tracing.
        d.keep_envelope_sources(&targets, |d| -> Result<()> {
            for g in &targets {
                let n = d.node_mut(*g).ok_or(EngineError::NoNode(*g))?;
                if n.extras_if_any().and_then(|e| e.trace.as_deref()).is_none_or(|t| !t.is_object()) {
                    n.extras_mut().trace = Some(Box::new(json!({ "preset": "Custom" })));
                }
                if let Some(t) = n.extras_if_any().and_then(|e| e.trace.as_deref_mut()).and_then(Value::as_object_mut) {
                    t.insert("view".into(), json!(view.id()));
                    if let Some(f) = split {
                        t.insert("split".into(), json!(f));
                    }
                }
            }
            Ok(())
        })
    })?;
    Ok(result(&s.doc()?.doc))
}

pub(super) fn trace_release(s: &mut Session, p: &Value) -> Result<Value> {
    let targets = trace_targets(s, p)?;
    check_named_editable(s, p, &targets, "imageTrace.release")?;
    let ids = s.edit_keeping_template_sources("Release Image Trace", &targets, |d, sel| {
        let mut out = vec![];
        d.keep_envelope_sources(&targets, |d| -> Result<()> {
            let mut released = Beside::replacing(d, &targets);
            for g in &targets {
                let n = d.node(*g).cloned().ok_or(EngineError::NoNode(*g))?;
                let mut img = (**n.children().and_then(|c| c.first()).ok_or(EngineError::NoNode(*g))?).clone();
                img.visible = true;
                crate::cmd::object::mark_replacement(d, &[*g], &mut img);
                // An image's outline is within the limit.
                let _ = img.take_text_wrap(&n);
                out.push(img.id);
                released.put(d, *g, vec![img])?;
            }
            released.finish(d)
        })?;
        sel.set(out.iter().copied());
        Ok(out)
    })?;
    Ok(json!({ "ids": ids_json(&ids) }))
}

pub(super) fn trace_expand(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "imageTrace.expand";
    let by_color = by_color_param(C, p)?;
    let targets = trace_targets(s, p)?;
    check_named_editable(s, p, &targets, C)?;
    if by_color {
        // A trace made with Auto Grouping is refused even when none of its paths were grouped.
        let d = &s.doc()?.doc;
        let grouped = |n: &Node| n.extras().trace.as_deref().and_then(|t| t.pointer("/params/autoGrouping")).and_then(Value::as_bool) == Some(true);
        if targets.iter().any(|g| d.node(*g).is_some_and(grouped)) {
            return Err(bad(C, "byColor can't split Auto Grouping groups: trace without Auto Grouping"));
        }
        if targets.iter().any(|g| d.node(*g).is_some_and(vectorcraft_render::effects::has_pathfinder)) {
            return Err(bad(C, LIVE_PATHFINDER_BY_COLOR));
        }
    }
    // The levels that are left for the paths of each trace, which only the color groups need.
    let st = s.doc()?;
    let below: Vec<usize> = targets.iter().map(|g| if by_color { levels_below(st, *g) } else { 0 }).collect();
    let wrap_dropped = s.edit_keeping_template_sources("Expand Image Trace", &targets, |d, sel| {
        let mut wrap_dropped = false;
        // A view that shows the source image counts it in the box of the trace.
        d.keep_envelope_sources(&targets, |d| -> Result<()> {
            for (g, &levels) in targets.iter().zip(&below) {
                let n = d.node_mut(*g).ok_or(EngineError::NoNode(*g))?;
                n.name = None;
                let wrap_left = n.trace_wrap_left();
                n.extras_mut().trace = None;
                let has_wrap = n.extras().wrap.is_some();
                if let Some(ch) = n.children_mut() {
                    let source_has_wrap = ch.first().is_some_and(|c| c.extras().wrap.is_some());
                    let source = ch.first().map(|c| c.id);
                    ch.retain(|c| Some(c.id) != source);
                    // Warn about the options that the limit left on the source, also when the paths were
                    // simplified since, but not about ones the source was given later. A tracing that does
                    // not record which they are is measured.
                    wrap_dropped |= !has_wrap && source_has_wrap && wrap_left.unwrap_or_else(|| wrap_outline_units(n) > MAX_TAKEN_WRAP);
                }
                if by_color {
                    let mut items = d.node(*g).and_then(Node::children).cloned().unwrap_or_default();
                    // In the group of its color a path is a level deeper, and the contours of one with a hole are
                    // another level below it.
                    if levels < 3 {
                        for item in &mut items {
                            compound_as_path(Arc::make_mut(item));
                        }
                    }
                    // The paths may have been moved or reshaped since the trace was made, so any trace's
                    // paths are taken to overlap.
                    let groups = color_groups(C, d, items)?;
                    if let Some(ch) = d.node_mut(*g).and_then(Node::children_mut) {
                        *ch = groups;
                    }
                }
            }
            Ok(())
        })?;
        sel.set(targets.iter().copied());
        Ok(wrap_dropped)
    })?;
    let mut reply = json!({ "ids": ids_json(&targets) });
    warn_dropped(&mut reply, wrap_dropped);
    Ok(reply)
}

#[cfg(test)]
mod auto_group_tests {
    use super::*;

    /// What [`grouped`] makes of one path for each of `parents`: each path as its index, and each
    /// group as its members in parentheses. Also whether any path joined the group around it.
    fn nesting(parents: &[Option<usize>], levels: usize) -> (String, bool) {
        fn write(items: &[Arc<Node>]) -> String {
            items.iter().map(|n| n.children().map_or_else(|| n.name.clone().unwrap_or_default(), |members| format!("({})", write(members)))).collect()
        }
        let mut d = Document::new(100.0, 100.0);
        let nodes = (0..parents.len())
            .map(|i| {
                let mut n = Node::path(d.alloc_id(), craft_geom::PathData::default(), Appearance::default());
                n.name = Some(i.to_string());
                n
            })
            .collect();
        let (items, merged) = grouped(&mut d, nodes, parents, levels);
        (write(&items), merged)
    }

    /// A path whose group would go below the last level gets none, and the paths inside it join the
    /// group around it in the order of their indices.
    #[test]
    fn groups_stop_at_the_last_level() {
        // Five paths, each inside the one before.
        let chain = [None, Some(0), Some(1), Some(2), Some(3)];
        // Two outer paths, 2 and 5. Paths 0 and 1 are inside 2 and 6 inside 0; 3 is inside 5 and 4 inside 3.
        let branches = [Some(2), Some(2), None, Some(5), Some(3), None, Some(0)];
        let cases: [(&[Option<usize>], usize, &str, bool); _] = [
            (&chain, 6, "(0(1(2(34))))", false),
            (&chain, 5, "(0(1(2(34))))", false),
            (&chain, 4, "(0(1(234)))", true),
            (&chain, 3, "(0(1234))", true),
            (&chain, 2, "(01234)", true),
            (&chain, 1, "01234", true),
            (&branches, 3, "((06)12)((34)5)", false),
            (&branches, 2, "(0126)(345)", true),
            (&branches, 1, "0123456", true),
            (&[None, None, None], 1, "012", false),
            (&[], 1, "", false),
        ];
        for (parents, levels, made, merged) in cases {
            assert_eq!(nesting(parents, levels), (made.to_string(), merged), "{parents:?} on {levels} levels");
        }
    }

    /// A path with a hole is a compound path, and its contours are a level deeper than it. On the last
    /// level it is one path with both contours, so nothing goes below that level.
    #[test]
    fn a_path_with_a_hole_on_the_last_level_is_one_path() {
        fn deepest(items: &[Arc<Node>]) -> usize {
            items.iter().map(|n| 1 + n.children().map_or(0, |members| deepest(members))).max().unwrap_or(0)
        }
        let square = |from: f64, to: f64| {
            craft_geom::SubPath::polyline(&[Point::new(from, from), Point::new(to, from), Point::new(to, to), Point::new(from, to)], true)
        };
        // Three paths, each inside the one before, and two beside each other.
        let (chain, apart) = ([None, Some(0), Some(1)], [None, None]);
        let cases: [(&[Option<usize>], usize, usize, usize); _] =
            [(&chain, 4, 3, 4), (&chain, 3, 1, 3), (&chain, 2, 0, 2), (&chain, 1, 0, 1), (&apart, 2, 2, 2), (&apart, 1, 0, 1)];
        for (parents, levels, compounds, deep) in cases {
            let mut d = Document::new(100.0, 100.0);
            let nodes =
                parents.iter().map(|_| shape_node(&mut d, craft_geom::PathData::new(vec![square(0.0, 9.0), square(3.0, 6.0)]), None)).collect();
            let (items, _) = grouped(&mut d, nodes, parents, levels);
            let (mut found, mut contours) = (0, 0);
            for item in &items {
                item.walk(&mut |n| {
                    found += usize::from(matches!(n.kind, NodeKind::Compound { .. }));
                    contours += n.path_data().map_or(0, |path| path.subpaths.len());
                });
            }
            assert_eq!((found, deepest(&items), contours), (compounds, deep, 2 * parents.len()), "{parents:?} on {levels} levels");
        }
    }
}

#[cfg(test)]
mod color_group_tests {
    use super::*;
    use craft_geom::{PathData, SubPath};

    fn area(d: &mut Document, x0: f64, y0: f64, x1: f64, y1: f64, color: Color) -> Arc<Node> {
        let path = PathData::single(SubPath::polyline(&[Point::new(x0, y0), Point::new(x1, y0), Point::new(x1, y1), Point::new(x0, y1)], true));
        Arc::new(Node::path(d.alloc_id(), path, fill_only(Paint::solid(color))))
    }

    /// Different CMYK inks stay in separate groups even when their display hex names match.
    #[test]
    fn color_groups_distinguish_cmyk_inks_with_the_same_hex() {
        let mut d = Document::new(100.0, 100.0);
        // Names go through the document's settings, whatever another test makes active.
        let doc_cms = crate::cmd::colormgmt::doc_cms(&d);
        let hex = |c: &Color| vectorcraft_color::cms::with_active(Arc::clone(&doc_cms), || c.to_hex());
        let a = Color::cmyk(0.2, 0.4, 0.6, 0.1);
        let b = (1_u32..=64)
            .map(|step| Color::cmyk(0.2 + step as f32 * 0.000001, 0.4, 0.6, 0.1))
            .find(|color| hex(color) == hex(&a) && color.key() != a.key())
            .expect("nearby distinct CMYK inks with the same display hex");
        assert_eq!(hex(&a), hex(&b));
        assert_ne!(a.key(), b.key());

        let items = vec![area(&mut d, 0.0, 0.0, 10.0, 10.0, a), area(&mut d, 20.0, 0.0, 30.0, 10.0, b), area(&mut d, 40.0, 0.0, 50.0, 10.0, a)];
        let original: Vec<_> = items.iter().map(|n| n.id).collect();
        let groups = color_groups("imageTrace.makeAndExpand", &mut d, items).unwrap();
        assert_eq!(groups.len(), 2);
        assert!(groups.iter().all(|g| g.name.as_deref() == Some(hex(&a).as_str())));
        let members: Vec<Vec<_>> = groups.iter().map(|g| g.children().unwrap().iter().map(|n| n.id).collect()).collect();
        assert_eq!(members, vec![vec![original[0], original[2]], vec![original[1]]]);
    }

    #[test]
    fn abutting_color_groups_preserve_order_at_shared_edges() {
        let mut d = Document::new(100.0, 100.0);
        let a = Color::rgb(1.0, 0.0, 0.0);
        let b = Color::rgb(0.0, 0.0, 1.0);
        let items = vec![area(&mut d, 0.0, 0.0, 20.0, 20.0, a), area(&mut d, 20.0, 0.0, 40.0, 20.0, b), area(&mut d, 40.0, 0.0, 60.0, 20.0, a)];
        let original: Vec<_> = items.iter().map(|n| n.id).collect();
        let groups = color_groups("imageTrace.makeAndExpand", &mut d, items).unwrap();
        let actual: Vec<_> = groups.iter().flat_map(|g| g.children().unwrap().iter().map(|n| n.id)).collect();
        assert_eq!(actual, original, "shared-edge paths changed stacking order");
    }

    #[test]
    fn dense_color_groups_use_bounded_box_tests() {
        let mut d = Document::new(200.0, 200.0);
        let a = Color::rgb(1.0, 0.0, 0.0);
        let b = Color::rgb(0.0, 0.0, 1.0);
        let items = (0..4000)
            .map(|i| {
                if i % 2 == 0 {
                    let x = 100.0 + (i % 40) as f64 * 0.01;
                    area(&mut d, x, 100.0, x + 0.1, 100.1, a)
                } else {
                    let x = if i % 4 == 1 { 0.0 } else { 198.0 };
                    area(&mut d, x, x, x + 2.0, x + 2.0, b)
                }
            })
            .collect();
        BOX_TESTS.with(|n| n.set(0));
        let groups = color_groups("imageTrace.makeAndExpand", &mut d, items).unwrap();
        let tests = BOX_TESTS.with(std::cell::Cell::get);
        assert_eq!(groups.iter().map(|g| g.children().map_or(0, Vec::len)).sum::<usize>(), 4000);
        assert!(tests < 4000 * 32, "{tests} box tests for 4000 paths");
    }

    #[test]
    fn overlapping_alternating_colors_visit_bounded_candidates() {
        const COUNT: usize = 3000;
        let mut d = Document::new(100.0, 100.0);
        let colors = [Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0)];
        let items = (0..COUNT).map(|i| area(&mut d, 10.0, 10.0, 20.0, 20.0, colors[i % 2])).collect();
        CANDIDATE_VISITS.with(|n| n.set(0));
        let groups = color_groups("imageTrace.makeAndExpand", &mut d, items).unwrap();
        let visits = CANDIDATE_VISITS.with(std::cell::Cell::get);
        assert_eq!(groups.len(), COUNT);
        assert!(visits < COUNT * 16, "{visits} candidate visits for {COUNT} paths");
    }

    #[test]
    fn separate_stripes_of_alternating_colors_visit_bounded_candidates() {
        const COUNT: usize = 2000;
        let mut d = Document::new(1000.0, 4000.0);
        let colors = [Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0)];
        for tall in [false, true] {
            let items = (0..COUNT)
                .map(|i| {
                    let at = i as f64 * 2.0;
                    if tall { area(&mut d, at, 0.0, at + 0.5, 1000.0, colors[i % 2]) } else { area(&mut d, 0.0, at, 1000.0, at + 0.5, colors[i % 2]) }
                })
                .collect();
            CANDIDATE_VISITS.with(|n| n.set(0));
            let groups = color_groups("imageTrace.makeAndExpand", &mut d, items).unwrap();
            let visits = CANDIDATE_VISITS.with(std::cell::Cell::get);
            assert_eq!(groups.len(), 2, "tall {tall}");
            assert!(visits < COUNT * 32, "tall {tall}: {visits} candidate visits for {COUNT} stripes");
        }
    }

    #[test]
    fn spatial_color_groups_match_simple_scan() {
        let colors = [Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0), Color::rgb(0.0, 1.0, 0.0)];
        for layout in 0..6 {
            let mut d = Document::new(200.0, 200.0);
            let items: Vec<_> = (0..90)
                .map(|i| {
                    let x = match layout {
                        0 => i as f64 * 2.0,
                        1 => (i % 10) as f64 * 5.0,
                        2 => (i % 7) as f64 * 3.0,
                        3 => (i % 13) as f64 * 9.0,
                        4 => (i % 4) as f64 * 10.0,
                        _ => i as f64 * 1.5,
                    };
                    let y = match layout {
                        0 => 0.0,
                        1 => (i / 10) as f64 * 5.0,
                        2 => (i / 7) as f64 * 3.0,
                        3 => (i / 13) as f64 * 9.0,
                        4 => i as f64 * 1.5,
                        _ => (i % 4) as f64 * 10.0,
                    };
                    // Layouts 4 and 5: wide and tall stripes, some meeting their neighbors.
                    let (w, h) = match layout {
                        4 => (150.0, 1.0),
                        5 => (1.0, 150.0),
                        _ => (3.0, 3.0),
                    };
                    area(&mut d, x, y, x + w, y + h, colors[i % 3])
                })
                .collect();
            let mut expected: Vec<(String, Vec<(NodeId, Rect)>)> = vec![];
            for item in &items {
                let key = item.appearance.fill_paint().color().unwrap().to_hex();
                let bounds = vectorcraft_render::painted_bounds(&d, item).unwrap();
                let previous = expected.iter().rposition(|(k, _)| *k == key);
                let can_join = previous.filter(|&at| {
                    !expected.iter().skip(at + 1).any(|(_, boxes)| {
                        boxes.iter().any(|(_, m)| {
                            let b = bounds.inflate(1.0, 1.0);
                            m.x0 < b.x1 && b.x0 < m.x1 && m.y0 < b.y1 && b.y0 < m.y1
                        })
                    })
                });
                match can_join.and_then(|at| expected.get_mut(at)) {
                    Some((_, members)) => members.push((item.id, bounds)),
                    None => expected.push((key, vec![(item.id, bounds)])),
                }
            }
            let actual = color_groups("imageTrace.makeAndExpand", &mut d, items).unwrap();
            let actual: Vec<Vec<_>> = actual.iter().map(|g| g.children().unwrap().iter().map(|n| n.id).collect()).collect();
            let expected: Vec<Vec<_>> = expected.into_iter().map(|(_, members)| members.into_iter().map(|(id, _)| id).collect()).collect();
            assert_eq!(actual, expected, "layout {layout}");
        }
    }

    #[test]
    fn an_abutting_gradient_stays_above_the_solid_area_it_borders() {
        use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
        let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
        let ramp = || Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops.clone()))));
        let mut d = Document::new(100.0, 100.0);
        let mut area = |x0: f64, x1: f64, paint: Paint| {
            let path =
                PathData::single(SubPath::polyline(&[Point::new(x0, 0.0), Point::new(x1, 0.0), Point::new(x1, 60.0), Point::new(x0, 60.0)], true));
            Arc::new(Node::path(d.alloc_id(), path, fill_only(paint)))
        };
        // A gradient, a solid area beside it and a second gradient beside that, bottom to top.
        let items = vec![area(0.0, 50.0, ramp()), area(50.0, 80.0, Paint::solid(Color::rgb(0.2, 0.6, 0.2))), area(80.0, 100.0, ramp())];
        let groups = color_groups("imageTrace.makeAndExpand", &mut d, items).unwrap();
        let names: Vec<_> = groups.iter().map(|g| g.name.clone().unwrap_or_default()).collect();
        assert_eq!(names, ["Gradients", "#339933", "Gradients"]);
    }

    /// A group of unlinked solids is named by its color through the document's settings,
    /// whatever settings are active on the thread that groups the paths.
    #[test]
    fn color_group_names_use_the_document_settings_not_the_active_ones() {
        use vectorcraft_color::cms;
        let green = Color::rgb(0.2, 0.6, 0.2);
        let mut d = Document::new(100.0, 100.0);
        let doc_cms = crate::cmd::colormgmt::doc_cms(&d);
        let wide = Arc::new(cms::Cms::new(&cms::ColorSettings { rgb: cms::WIDE_GAMUT_RGB.into(), ..doc_cms.settings().clone() }).unwrap());
        let expected = cms::with_active(doc_cms, || green.to_hex());
        assert_ne!(cms::with_active(Arc::clone(&wide), || green.to_hex()), expected, "the fixture needs settings that show the color differently");
        let items = vec![area(&mut d, 0.0, 0.0, 10.0, 10.0, green)];
        let groups = cms::with_active(wide, || color_groups("imageTrace.makeAndExpand", &mut d, items)).unwrap();
        let names: Vec<_> = groups.iter().map(|g| g.name.clone().unwrap_or_default()).collect();
        assert_eq!(names, [expected]);
    }
}

#[cfg(test)]
mod trace_limit_tests {
    use super::{
        MAX_TRACE_ANCHORS, SEAM_CLIP_ANCHORS, SEAM_OUTLINE_ANCHORS, SEAMS_OVER_LIMIT, keep_warnings, outline_seams, seams_within, trace_warnings,
    };
    use vectorcraft_trace as tr;

    #[test]
    fn seam_fills_count_against_the_anchor_limit() {
        // Two colors side by side, the edge between them anti-aliased: one seam fill along it.
        let img = tr::Raster::from_fn(24, 16, |x, _| {
            let share = (10.4 - f64::from(x)).clamp(0.0, 1.0);
            let mix = |a: f64, b: f64| (a * share + b * (1.0 - share)).round() as u8;
            [mix(200.0, 30.0), mix(40.0, 90.0), mix(50.0, 200.0), 255]
        });
        let params = tr::TraceParams { mode: tr::Mode::Color, colors: 2, method: tr::Method::Abutting, ..tr::TraceParams::default() };
        let res = tr::trace(&img, &params);
        let all = tr::seam_fills(&res.paths, &params, (24, 16));
        assert!(all.is_some(), "{res:?}");
        let anchors = res.anchor_count();
        assert!(anchors + all.as_ref().map_or(0, tr::SeamFills::anchor_count) <= 2 * anchors + SEAM_CLIP_ANCHORS);
        let go = |_: u64, _: u64| true;
        // Twice the paths' anchors and the clip's eight at most leave room for any seam fills.
        assert_eq!(seams_within(&res, &params, (24, 16), 2 * anchors + SEAM_CLIP_ANCHORS, false, &go).unwrap(), (all.clone(), None));
        // One anchor short of that: none, with a warning.
        let short = 2 * anchors + SEAM_CLIP_ANCHORS - 1;
        assert_eq!(seams_within(&res, &params, (24, 16), short, false, &go).unwrap(), (None, Some(SEAMS_OVER_LIMIT)));
        // Overlapping makes no seam fills, so the limit leaves none out.
        let overlapping = tr::TraceParams { method: tr::Method::Overlapping, ..params.clone() };
        assert_eq!(seams_within(&res, &overlapping, (24, 16), short, false, &go).unwrap(), (None, None));
        let single = tr::TraceResult { paths: res.paths.iter().take(1).cloned().collect(), ..res.clone() };
        let stroked =
            tr::TraceResult { paths: res.paths.iter().cloned().map(|p| tr::TracedPath { stroke: Some(1.0), ..p }).collect(), ..res.clone() };
        for without_seams in [single, stroked] {
            let short = 2 * without_seams.anchor_count() + SEAM_CLIP_ANCHORS - 1;
            assert_eq!(seams_within(&without_seams, &params, (24, 16), short, false, &go).unwrap(), (None, None));
        }
        // Outlined, the seam fills are filled paths, within SEAM_OUTLINE_ANCHORS of the strokes'
        // anchors each.
        let strokes = |f: &tr::SeamFills| f.strokes.iter().map(|tp| tp.path.anchor_count()).sum::<usize>();
        let outlined = seams_within(&res, &params, (24, 16), MAX_TRACE_ANCHORS, true, &go).unwrap().0.unwrap();
        assert!(!outlined.strokes.is_empty(), "{res:?}");
        assert_eq!(outlined.strokes.len(), all.as_ref().unwrap().strokes.len(), "one outline for each seam fill: {outlined:?}");
        assert!(outlined.strokes.iter().all(|tp| tp.stroke.is_none() && !tp.path.is_empty()), "{outlined:?}");
        let n = strokes(all.as_ref().unwrap());
        assert!(strokes(&outlined) <= SEAM_OUTLINE_ANCHORS * n, "{} outline anchors, {n} stroke anchors", strokes(&outlined));
        // A staircase edge: the outline's round joins give it more anchors than the paths have. The
        // outlines are made only when SEAM_OUTLINE_ANCHORS times the strokes' anchors fit.
        let img = tr::Raster::from_fn(32, 32, |x, y| if x < y / 4 * 4 + 4 { [200, 40, 50, 255] } else { [30, 90, 200, 255] });
        let params = tr::TraceParams { corners: 100.0, ..params };
        let res = tr::trace(&img, &params);
        let anchors = res.anchor_count();
        let all = tr::seam_fills(&res.paths, &params, (32, 32)).unwrap();
        let n = strokes(&all);
        let outlined = seams_within(&res, &params, (32, 32), MAX_TRACE_ANCHORS, true, &go).unwrap().0.unwrap();
        assert!(strokes(&outlined) > anchors, "{} outline anchors, {anchors} in the paths", strokes(&outlined));
        assert!(strokes(&outlined) <= SEAM_OUTLINE_ANCHORS * n, "{} outline anchors, {n} stroke anchors", strokes(&outlined));
        let fits = anchors + SEAM_OUTLINE_ANCHORS * n + SEAM_CLIP_ANCHORS;
        assert!(fits > 2 * anchors + SEAM_CLIP_ANCHORS, "{fits}, {anchors} in the paths");
        assert_eq!(seams_within(&res, &params, (32, 32), fits, true, &go).unwrap(), (Some(outlined.clone()), None));
        assert_eq!(seams_within(&res, &params, (32, 32), fits - 1, true, &go).unwrap(), (None, Some(SEAMS_OVER_LIMIT)));
        assert_eq!(seams_within(&res, &params, (32, 32), fits - 1, false, &go).unwrap(), (Some(all.clone()), None));
        // The outlines are counted as each is made: they stop at the first one past the budget, so
        // outlines with more anchors than the estimate allows are refused too.
        let need = strokes(&outlined);
        assert!(outline_seams(&mut all.strokes.clone(), need, &go).unwrap());
        assert!(!outline_seams(&mut all.strokes.clone(), need - 1, &go).unwrap());
        // Canceled while outlining: the run stops.
        let stop = |_: u64, _: u64| false;
        assert!(matches!(seams_within(&res, &params, (32, 32), MAX_TRACE_ANCHORS, true, &stop), Err(super::EngineError::Cancelled)));
        assert!(matches!(outline_seams(&mut all.strokes.clone(), need, &stop), Err(super::EngineError::Cancelled)));
    }

    #[test]
    fn within_box_cuts_a_turned_box_to_a_box() {
        use craft_geom::{Point, Rect};
        // A square turned by 45° in a smaller box: each side cuts a corner off, 8 corners.
        let diamond = [Point::new(0.0, -10.0), Point::new(10.0, 0.0), Point::new(0.0, 10.0), Point::new(-10.0, 0.0)];
        let cut = super::within_box(&diamond, Rect::new(-6.0, -6.0, 6.0, 6.0));
        assert_eq!(cut.len(), 8, "{cut:?}");
        assert!(cut.iter().all(|p| p.x.abs() <= 6.0 + 1e-12 && p.y.abs() <= 6.0 + 1e-12 && p.x.abs() + p.y.abs() <= 10.0 + 1e-12), "{cut:?}");
        // A corner on a side is kept once.
        let square = [Point::new(0.0, 0.0), Point::new(4.0, 0.0), Point::new(4.0, 4.0), Point::new(0.0, 4.0)];
        assert_eq!(super::within_box(&square, Rect::new(0.0, 0.0, 4.0, 4.0)), square.to_vec());
        assert_eq!(super::within_box(&square, Rect::new(1.0, 0.0, 4.0, 4.0)).len(), 4);
        assert!(super::within_box(&square, Rect::new(5.0, 5.0, 6.0, 6.0)).is_empty());
    }

    #[test]
    fn seams_are_strokes_only_where_the_image_is_scaled_alike_every_way() {
        use super::seam_unit;
        use craft_geom::Affine;
        assert_eq!(seam_unit(Affine::scale(2.0), Affine::scale(2.0)), Some(2.0));
        assert_eq!(seam_unit(Affine::new([-2.0, 0.0, 0.0, 2.0, 5.0, 7.0]), Affine::new([-2.0, 0.0, 0.0, 2.0, 5.0, 7.0])), Some(2.0));
        // Turned and scaled alike at any angle, rounding included.
        for k in [0.5, 1.0, 3.0, 17.0] {
            for i in 0..2000 {
                let xf = Affine::rotate(f64::from(i) * std::f64::consts::TAU / 2000.0) * Affine::scale(k);
                let unit = seam_unit(xf, xf);
                assert!(unit.is_some_and(|u| (u - k).abs() < 1e-9 * k), "{unit:?} at step {i}, scale {k}");
            }
        }
        let xf = Affine::rotate(0.0496) * Affine::scale(0.5);
        assert!(seam_unit(xf, xf).is_some());
        // A raster decoded scaled down to fit (10000 × 7000 pixels as 9791 × 6853) of an image placed
        // at 2×: strokes, at the smaller scale.
        let (sx, sy) = (10000.0 / 9791.0, 7000.0 / 6853.0);
        let unit = seam_unit(Affine::scale(2.0), Affine::scale(2.0) * Affine::scale_non_uniform(sx, sy)).unwrap();
        assert!((unit - 2.0 * f64::min(sx, sy)).abs() < 1e-12, "{unit}");
        assert_eq!(seam_unit(Affine::scale_non_uniform(20.0, 1.0), Affine::scale_non_uniform(20.0, 1.0)), None);
        assert_eq!(seam_unit(Affine::skew(0.5, 0.0), Affine::skew(0.5, 0.0)), None);
        assert_eq!(seam_unit(Affine::scale_non_uniform(1.0, 0.0), Affine::scale_non_uniform(1.0, 0.0)), None);
        assert_eq!(seam_unit(Affine::scale(0.0), Affine::scale(0.0)), None);
    }

    #[test]
    fn keep_warnings_name_matched_colors_that_produce_no_paths() {
        let params = tr::TraceParams { keep_colors: vec!["#ff0000".into()], ..tr::TraceParams::default() };
        // A listed color was traced, and produced no paths: the palette lists no color without paths.
        let traced = tr::TraceResult::default();
        let none = vec!["Nothing was traced: the colors that match keepColors produce no paths.".to_string()];
        assert_eq!(keep_warnings(&params, &traced), none);
        // With Ignore Color, too: Ignore Color did not leave that color out.
        let ignoring = tr::TraceParams { ignore_white: true, ..params.clone() };
        assert_eq!(keep_warnings(&ignoring, &traced), none);
        // Ignore Color left out every color that matches: none was traced.
        assert_eq!(
            keep_warnings(&ignoring, &tr::TraceResult { keep_ignored: true, ..tr::TraceResult::default() }),
            vec!["Nothing was traced: Ignore Color leaves out every area of the colors keepColors lists.".to_string()]
        );
    }

    #[test]
    fn trace_warnings_name_a_large_or_scaled_down_image() {
        assert!(trace_warnings((1500, 1500), (1500, 1500), None).is_empty());
        assert_eq!(trace_warnings((1501, 10), (1501, 10), None).len(), 1);
        let w = trace_warnings((16000, 12000), (9459, 7094), None);
        assert_eq!(w.len(), 2, "{w:?}");
        assert!(w[0].contains("16000 × 12000") && w[1].contains("9459 × 7094") && w[1].contains("64 megapixels"), "{w:?}");
        // Flat Logo's own working size is named instead of the megapixel limit.
        let w = trace_warnings((1025, 1025), (1025, 1025), Some((513, 513)));
        assert_eq!(w, ["Flat Logo traced the image at 513 × 513 pixels, averaged down from 1025 × 1025."]);
        // Flat Logo traces a large image at its reduced size, so it gives no slow-trace warning.
        let w = trace_warnings((1600, 1600), (1600, 1600), Some((800, 800)));
        assert_eq!(w, ["Flat Logo traced the image at 800 × 800 pixels, averaged down from 1600 × 1600."]);
        let w = trace_warnings((16000, 12000), (9459, 7094), Some((946, 710)));
        assert_eq!(w, ["Flat Logo traced the image at 946 × 710 pixels, averaged down from 16000 × 12000."]);
    }

    // A 4000 × 3000 photo at Limited 64 colors, Paths 90, Corners 25 and Noise 4 makes about
    // 1.9 million anchors, which must fit; the limit still guards memory (about 90 bytes an anchor). Checked when the tests build.
    const _: () = assert!(MAX_TRACE_ANCHORS >= 2_000_000 && MAX_TRACE_ANCHORS <= 16_000_000);
}

#[cfg(test)]
mod cmyk_tests {
    use super::*;

    include!("../../tests/support/cmd/buildcmds/trace/cmyk_tests.rs");

    /// The two halves of [`halves`].
    const HALVES: [[u8; 4]; 2] = [[200, 40, 90, 255], [40, 90, 200, 255]];

    /// A 40 × 20 image of two colors side by side, in the wide-gamut RGB profile it embeds.
    fn halves() -> craft_image_codecs::Image {
        let row = HALVES.map(|px| px.repeat(20)).concat();
        let icc = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::WIDE_GAMUT_RGB).unwrap().to_vec();
        craft_image_codecs::Image::from_u8(40, 20, craft_image_codecs::ChannelLayout::Rgba, row.repeat(20)).unwrap().with_icc(Some(icc))
    }

    fn png(img: &craft_image_codecs::Image) -> Vec<u8> {
        craft_image_codecs::encode(img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap()
    }

    /// An image in an embedded RGB profile is traced with the colors it shows, and Ignore Color
    /// samples those colors.
    #[test]
    fn an_image_with_a_profile_is_traced_in_the_colors_it_shows() {
        let img = halves();
        let shown = source_icc::shown_rgba8(&img);
        for cmyk in [false, true] {
            let mut s = session(cmyk);
            let id = place(&mut s, ImageBlob::png(png(&img)), 40, 20);
            let mut wanted = vec![];
            for (x, numbers) in [(10usize, HALVES[0]), (30, HALVES[1])] {
                let at = shown[x * 4..x * 4 + 3].to_vec();
                assert_ne!(at, numbers[..3]);
                assert_eq!(s.trace_ignore_sample(id, Point::new(x as f64, 10.0)).unwrap().to_vec(), at, "at {x}");
                wanted.push([at[0], at[1], at[2]]);
            }
            let prepared = prepare(&s, "imageTrace.make", &json!({"params": {"mode": "color", "palette": "limited", "colors": 2}})).unwrap();
            let traced = trace_now(&prepared.inputs, &prepared.trace, &|_, _| true).unwrap();
            assert!(traced.display, "display sRGB");
            for color in wanted {
                let near = |got: [u8; 3]| (0..3).all(|k| got[k].abs_diff(color[k]) <= 2);
                assert!(traced.res.paths.iter().any(|p| near(p.color)), "{color:?}");
            }
        }
    }

    /// A trace whose anchors leave no room for seam fills says so, and Make passes that on.
    #[test]
    fn make_warns_when_the_anchor_limit_leaves_the_seam_fills_out() {
        let mut s = session(false);
        place(&mut s, ImageBlob::png(png(&halves().with_icc(None))), 40, 20);
        let params = json!({"params": {"mode": "color", "palette": "limited", "colors": 2, "method": "abutting", "shapes": false}});
        let prepared = prepare(&s, "imageTrace.make", &params).unwrap();
        let trace = |max_anchors: usize| {
            trace_with_limits(&prepared.inputs, &prepared.trace, MAX_MATCH_INKS, tr::MAX_SOURCE_PIXELS, tr::MAX_PIXELS, max_anchors, &|_, _| true)
                .unwrap()
        };
        let all = trace(MAX_TRACE_ANCHORS);
        assert!(all.seams.is_some(), "{:?}", all.res);
        assert_eq!(all.warnings, Vec::<String>::new());
        let traced = trace(2 * all.res.anchor_count() + SEAM_CLIP_ANCHORS - 1);
        assert_eq!((&traced.res.paths, &traced.seams), (&all.res.paths, &None));
        traced.hand_in(&mut s);
        let reply = s.execute("imageTrace.make", &params).unwrap();
        assert_eq!(reply["warnings"], json!([SEAMS_OVER_LIMIT]));
    }

    /// Numbers in the document's own RGB color space are traced as they are in an RGB document,
    /// and a CMYK document separates the colors they show. Without a profile nothing is converted.
    #[test]
    fn numbers_in_the_working_rgb_space_are_traced_as_they_are() {
        use vectorcraft_color::cms;
        let wide = Arc::new(Cms::new(&cms::ColorSettings { rgb: cms::WIDE_GAMUT_RGB.into(), ..Default::default() }).unwrap());
        let source = |rgb: bool| TaggedSource { cms: Arc::clone(&wide), profiles_generation: 0, rgb };
        let img = halves();
        let numbers = img.to_rgba8();
        let shown = source_icc::shown_rgba8(&img);
        for (rgb, kind, want) in [(true, Numbers::Working, &numbers), (false, Numbers::Srgb, &shown)] {
            let (raster, got) = source(rgb).raster(&png(&img), &|_, _| true).unwrap();
            assert_eq!((got, &raster.rgba), (kind, want));
        }
        let plain = png(&img.with_icc(None));
        for rgb in [true, false] {
            let (raster, got) = source(rgb).raster(&plain, &|_, _| true).unwrap();
            assert_eq!((got, &raster.rgba), (Numbers::Decoded, &numbers));
        }
        assert!(matches!(source(false).raster(&png(&halves()), &|_, _| false), Err(EngineError::Cancelled)));
    }

    /// A CMYK library color has the numbers it shows as in the document's RGB profile, whatever the
    /// intent of the color settings is: absolute colorimetric would add the color of the paper.
    #[test]
    fn a_cmyk_library_color_has_the_numbers_it_shows_as() {
        use vectorcraft_color::cms;
        let settings = cms::ColorSettings { rgb: cms::WIDE_GAMUT_RGB.into(), intent: Intent::AbsoluteColorimetric, ..Default::default() };
        let cms = Arc::new(Cms::new(&settings).unwrap());
        let white = Color::cmyk(0.0, 0.0, 0.0, 0.0);
        assert_ne!(cms.cmyk_to_rgb([0.0; 4], Intent::AbsoluteColorimetric).map(|v| (v * 255.0).round()), [255.0; 3], "the paper has a color");
        let source = TaggedSource { cms, profiles_generation: 0, rgb: true };
        assert_eq!(source.key(Numbers::Working, &white), Some([255; 3]));
        assert_eq!(source.key(Numbers::Working, &Color::rgb8(20, 200, 60)), Some([20, 200, 60]));
        assert_eq!(source.key(Numbers::Decoded, &white), None);
    }

    /// A sampled source region is omitted with either the document's CMYK profile, in a CMYK
    /// document, or the embedded one, in an RGB document.
    fn ignored_sample(embedded: bool) {
        let mut s = session(!embedded);
        let icc = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::FOGRA52_CMYK).unwrap();
        let inks = three_inks().cmyk().unwrap();
        let blob = ImageBlob::cmyk_tiff_with_icc(&inks, Some(&icc)).unwrap();
        let id = place(&mut s, blob, 40, 20);
        s.edit("profile", |d, _| {
            d.node_mut(id).unwrap().extras_mut().embedded_profile = embedded;
            Ok(())
        })
        .unwrap();
        let sampled = s.trace_ignore_sample(id, Point::new(20.0, 10.0)).unwrap();
        let prepared = prepare(&s, "imageTrace.make", &json!({"params": {"mode": "color", "palette": "limited", "colors": 3}})).unwrap();
        let source = prepared.inputs.cmyk.as_ref().unwrap();
        let (cms, used_embedded) = source.shown_cms();
        assert_eq!(used_embedded, embedded);
        assert_eq!(sampled, ShownInks::new(&cms).rgb8([255, 0, 0, 0]));
        // Decoded cyan differs from the traced color, so the old sampler cannot pass this test.
        assert_ne!(sampled, [0, 255, 255]);
        let baseline = trace_now(&prepared.inputs, &prepared.trace, &|_, _| true).unwrap();
        let [r, g, b] = sampled;
        let ignored = prepare(
            &s,
            "imageTrace.make",
            &json!({"params": {
                "mode": "color", "palette": "limited", "colors": 3, "ignoreWhite": true, "ignoreColor": format!("#{r:02x}{g:02x}{b:02x}")
            }}),
        )
        .unwrap();
        let result = trace_now(&ignored.inputs, &ignored.trace, &|_, _| true).unwrap();
        assert!(baseline.res.paths.iter().any(|p| p.color == sampled));
        assert!(!result.res.paths.iter().any(|p| p.color == sampled));
        assert!(result.res.paths.len() < baseline.res.paths.len());
        assert!(!result.res.paths.is_empty(), "other regions remain");
    }

    #[test]
    fn sampling_ignore_color_matches_the_cmyk_trace_raster() {
        ignored_sample(false);
        ignored_sample(true);
    }

    /// Synthetic six-channel TIFF: four inks, an unused sample, then named alpha.
    fn alpha_tiff(width: u32, height: u32, associated: bool, data: &[u8]) -> ImageBlob {
        struct CmykExtraAlpha;
        impl tiff::encoder::colortype::ColorType for CmykExtraAlpha {
            type Inner = u8;
            const TIFF_VALUE: tiff::tags::PhotometricInterpretation = tiff::tags::PhotometricInterpretation::CMYK;
            const BITS_PER_SAMPLE: &'static [u16] = &[8; 6];
            const SAMPLE_FORMAT: &'static [tiff::tags::SampleFormat] = &[tiff::tags::SampleFormat::Uint; 6];
            fn horizontal_predict(row: &[u8], result: &mut Vec<u8>) {
                result.extend_from_slice(row);
            }
        }
        let mut file = std::io::Cursor::new(Vec::new());
        {
            let mut encoder = tiff::encoder::TiffEncoder::new(&mut file).unwrap();
            let mut image = encoder.new_image::<CmykExtraAlpha>(width, height).unwrap();
            image.encoder().write_tag(tiff::tags::Tag::ExtraSamples, &[0u16, if associated { 1 } else { 2 }][..]).unwrap();
            image.write_data(data).unwrap();
        }
        ImageBlob::new("image/tiff", file.into_inner())
    }

    #[test]
    fn ignore_samples_reject_transparent_cmyk_pixels() {
        let blob = alpha_tiff(3, 1, false, &[255, 0, 0, 0, 9, 0, 255, 0, 0, 0, 9, 128, 255, 0, 0, 0, 9, 255]);
        assert!(blob.cmyk().is_some(), "the fixture exercises ink sampling");
        let mut s = session(true);
        let id = place(&mut s, blob, 3, 1);
        assert_eq!(s.trace_ignore_sample(id, Point::new(0.0, 0.0)), None);
        let shown = ShownInks::new(&crate::cmd::colormgmt::doc_cms(&s.doc().unwrap().doc)).rgb8([255, 0, 0, 0]);
        for x in [1.0, 2.0] {
            assert_eq!(s.trace_ignore_sample(id, Point::new(x, 0.0)), Some(shown));
        }
        assert_eq!(s.trace_ignore_sample(id, Point::new(3.0, 0.0)), None);
    }

    /// Without the memory for its inks, a CMYK image gives no Ignore Color, rather than the RGB its
    /// decoder makes of the pixel.
    #[test]
    fn ignore_color_is_not_sampled_as_rgb_without_the_memory_for_the_inks() {
        use vectorcraft_doc::cmyk::with_image_room;
        let mut s = session(true);
        let blob = ImageBlob::cmyk_tiff(&Inks::new(2, 1, vec![255, 0, 0, 0, 0, 255, 0, 0]).unwrap()).unwrap();
        let id = place(&mut s, blob, 2, 1);
        let shown = ShownInks::new(&crate::cmd::colormgmt::doc_cms(&s.doc().unwrap().doc)).rgb8([255, 0, 0, 0]);
        assert_eq!(with_image_room(7, || s.trace_ignore_sample(id, Point::new(0.0, 0.0))), None);
        assert_eq!(with_image_room(7, || s.try_trace_ignore_sample(id, Point::new(0.0, 0.0))), Err(TooLarge));
        assert_eq!(with_image_room(7, || s.try_trace_ignore_sample(id, Point::new(2.0, 0.0))), Ok(None), "outside the image");
        assert_eq!(with_image_room(8, || s.trace_ignore_sample(id, Point::new(0.0, 0.0))), Some(shown));
    }

    #[test]
    fn cmyk_alpha_survives_tracing_reduction_and_ink_matching() {
        for associated in [false, true] {
            let mut s = session(true);
            let data: Vec<_> = (0..32 * 16).flat_map(|i| if i % 32 < 16 { [255, 0, 0, 0, 9, 0] } else { [0, 0, 0, 255, 9, 255] }).collect();
            let blob = alpha_tiff(32, 16, associated, &data);
            place(&mut s, blob, 32, 16);
            let prepared = prepare(
                &s,
                "imageTrace.make",
                &json!({"params": {
                    "mode": "color", "palette": "limited", "colors": 2, "noise": 1, "ignoreWhite": false
                }}),
            )
            .unwrap();
            for limit in [tr::MAX_PIXELS, 128] {
                let traced =
                    trace_with_limits(&prepared.inputs, &prepared.trace, MAX_MATCH_INKS, tr::MAX_SOURCE_PIXELS, limit, MAX_TRACE_ANCHORS, &|_, _| {
                        true
                    })
                    .unwrap();
                assert!(!traced.res.paths.is_empty(), "opaque black survives");
                assert!(!traced.inks.is_empty(), "opaque source inks are retained");
                assert!(traced.inks.values().all(|ink| *ink == [0, 0, 0, 255]), "clear cyan supplies neither paths nor matching inks");
                assert_eq!(traced.res.paths.len(), 1, "only the opaque region is traced");
            }
            let blob = alpha_tiff(3, 1, associated, &[255, 0, 0, 0, 9, 0, 0, 0, 0, 128, 9, 128, 0, 0, 0, 255, 9, 255]);
            let (inks, alpha) = vectorcraft_doc::cmyk::extra_samples_tiff_inks(&blob.bytes).unwrap().unwrap();
            assert_eq!(inks.data[7], if associated { 255 } else { 128 }, "associated inks are straightened");
            let sampled = blob.sample_straight_cmyk_object(1.0, 0.0, (3, 1), 1).unwrap().unwrap();
            assert_eq!(sampled, inks.data[4..8], "sampling uses the same straight inks");
            let shown = ShownInks::new(&crate::cmd::colormgmt::doc_cms(&s.doc().unwrap().doc));
            let sample_id = place(&mut s, blob, 3, 1);
            assert_eq!(s.trace_ignore_sample(sample_id, Point::new(1.0, 0.0)), Some(shown.rgb8(inks.data[4..8].try_into().unwrap())));
            let full = shown_raster(&inks, Some(&alpha), &shown, true, MAX_MATCH_INKS, tr::MAX_PIXELS, &|_, _| true).unwrap();
            assert_eq!(full.raster.rgba.as_chunks::<4>().0.iter().map(|p| p[3]).collect::<Vec<_>>(), alpha);
            let fitted = shown_raster(&inks, Some(&alpha), &shown, true, MAX_MATCH_INKS, 1, &|_, _| true).unwrap();
            assert_eq!(fitted.raster, tr::Raster::fitted(&full.raster, 1), "reduction weights colors by alpha");
            assert_eq!(fitted.counts, full.counts);
            assert!(!full.counts.contains_key(&[255, 0, 0, 0]));
            assert!(matches!(shown_raster(&inks, Some(&alpha), &shown, true, MAX_MATCH_INKS, 1, &|_, _| false), Err(EngineError::Cancelled)));
        }
        let blob = alpha_tiff(1, 1, false, &[0, 0, 0, 255, 9, 255]);
        let mut broken = blob.bytes.as_ref().clone();
        let ifd = u32::from_le_bytes(broken[4..8].try_into().unwrap()) as usize;
        let entries = u16::from_le_bytes(broken[ifd..ifd + 2].try_into().unwrap()) as usize;
        let offset = (0..entries).map(|i| ifd + 2 + i * 12).find(|&e| u16::from_le_bytes(broken[e..e + 2].try_into().unwrap()) == 273).unwrap();
        let missing = u32::try_from(broken.len()).unwrap() + 1024;
        broken[offset + 8..offset + 12].copy_from_slice(&missing.to_le_bytes());
        assert!(vectorcraft_doc::cmyk::extra_samples_tiff_inks(&broken).is_err(), "unreadable named alpha cannot silently become opaque");
        let mut s = session(true);
        place(&mut s, ImageBlob::new("image/tiff", broken), 1, 1);
        let prepared = prepare(&s, "imageTrace.make", &json!({})).unwrap();
        assert!(trace_now(&prepared.inputs, &prepared.trace, &|_, _| true).is_err(), "tracing also refuses unreadable alpha");
    }

    #[test]
    fn proof_setup_refusals_preserve_parent_registry_generation() {
        let before = vectorcraft_color::cms::profiles_generation();
        crate::tests::colormgmt::proof_setup_files_refuse_what_they_cannot_use();
        assert_eq!(vectorcraft_color::cms::profiles_generation(), before, "proof setup tests must not mutate the parent registry");
    }

    #[test]
    fn profile_replacement_preserves_parent_registry_generation() {
        let before = vectorcraft_color::cms::profiles_generation();
        profile_replacement_during_trace_snapshot_invalidates_its_transform();
        assert_eq!(vectorcraft_color::cms::profiles_generation(), before, "the replacement test must leave the parent registry unchanged");
    }

    #[test]
    fn profile_replacement_during_trace_snapshot_invalidates_its_transform() {
        // Registry replacements change the generation observed by every trace in this process.
        if !crate::tests::in_own_process("cmd::buildcmds::trace::cmyk_tests::profile_replacement_during_trace_snapshot_invalidates_its_transform") {
            return;
        }
        use vectorcraft_color::cms;
        let mut s = session(true);
        let id = place(&mut s, three_inks(), 40, 20);
        let d = &s.doc().unwrap().doc;
        let node = d.node(id).unwrap();
        let blob = d.images.get("img1").unwrap();
        let name = "Trace snapshot replacement test";
        let first = cms::icc_bytes(cms::FOGRA51_CMYK).unwrap();
        let second = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
        cms::register_icc(&first, Some(name.into())).unwrap();
        let settings = cms::ColorSettings { cmyk: name.into(), ..cms::ColorSettings::default() };
        let resolve = || Arc::new(Cms::new(&settings).unwrap());
        let stable = CmykSource::with_cms(node, blob, false, resolve);
        assert_eq!(stable, CmykSource::with_cms(node, blob, false, resolve));
        let raced = CmykSource::with_cms(node, blob, false, || {
            let old = resolve();
            cms::register_icc(&second, Some(name.into())).unwrap();
            old
        });
        let current = CmykSource::with_cms(node, blob, false, resolve);
        let ink = [0.8, 0.2, 0.1, 0.0];
        assert_ne!(raced.cms.cmyk_display_lab(ink), current.cms.cmyk_display_lab(ink));
        assert_ne!(raced, current, "a stale transform cannot match current inputs or the sampler cache");
        SAMPLED_INKS.with(|kept| *kept.borrow_mut() = None);
        assert_ne!(raced.sample_shown([204, 51, 26, 0]), current.sample_shown([204, 51, 26, 0]), "the sampler also rejects the stale table");
        assert_ne!(stable, current, "a completed replacement also invalidates old inputs");
        assert!(cms::unregister_icc(name));
    }

    #[test]
    fn ignore_samples_reuse_the_table_until_the_profile_changes() {
        use vectorcraft_color::cms;
        if !crate::tests::in_own_process("cmd::buildcmds::trace::cmyk_tests::ignore_samples_reuse_the_table_until_the_profile_changes") {
            return;
        }
        for embedded in [false, true] {
            SAMPLED_INKS.with(|kept| *kept.borrow_mut() = None);
            let mut s = session(!embedded);
            let inks = three_inks().cmyk().unwrap();
            let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
            let id = place(&mut s, ImageBlob::cmyk_tiff_with_icc(&inks, Some(&icc)).unwrap(), 40, 20);
            s.edit("profile", |d, _| {
                d.node_mut(id).unwrap().extras_mut().embedded_profile = embedded;
                Ok(())
            })
            .unwrap();
            let before = SHOWN_TABLE_BUILDS.with(std::cell::Cell::get);
            let first = s.trace_ignore_sample(id, Point::new(20.0, 10.0)).unwrap();
            let built = SHOWN_TABLE_BUILDS.with(std::cell::Cell::get);
            assert_eq!(built, before + 1);
            assert_eq!(s.trace_ignore_sample(id, Point::new(20.0, 10.0)), Some(first));
            assert_eq!(SHOWN_TABLE_BUILDS.with(std::cell::Cell::get), built, "another click reuses the table");
            if embedded {
                let icc = cms::icc_bytes(cms::FOGRA51_CMYK).unwrap();
                s.edit("image profile", |d, _| {
                    d.images.insert("img1".into(), ImageBlob::cmyk_tiff_with_icc(&inks, Some(&icc)).unwrap());
                    Ok(())
                })
                .unwrap();
            } else {
                s.execute("edit.assignProfile", &json!({"cmyk": cms::FOGRA52_CMYK})).unwrap();
            }
            let changed = s.trace_ignore_sample(id, Point::new(20.0, 10.0)).unwrap();
            assert_eq!(SHOWN_TABLE_BUILDS.with(std::cell::Cell::get), built + 1, "a different profile rebuilds the table");
            assert_ne!(changed, first, "the new profile changes the sampled display color");
        }
    }

    #[test]
    fn trace_inputs_and_ignore_samples_survive_a_tab_switch_but_not_a_profile_assignment() {
        use vectorcraft_color::cms;
        if !crate::tests::in_own_process(
            "cmd::buildcmds::trace::cmyk_tests::trace_inputs_and_ignore_samples_survive_a_tab_switch_but_not_a_profile_assignment",
        ) {
            return;
        }
        SAMPLED_INKS.with(|kept| *kept.borrow_mut() = None);
        let mut s = session(true);
        s.execute("edit.assignProfile", &json!({"cmyk": cms::FOGRA52_CMYK})).unwrap();
        let id = place(&mut s, three_inks(), 40, 20);
        let params = json!({"params": {"mode": "color", "palette": "limited", "colors": 3}});
        let before = prepare(&s, "imageTrace.make", &params).unwrap().inputs;
        let sample = s.trace_ignore_sample(id, Point::new(20.0, 10.0)).unwrap();
        let builds = SHOWN_TABLE_BUILDS.with(std::cell::Cell::get);
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        s.execute("edit.assignProfile", &json!({"cmyk": cms::FOGRA51_CMYK})).unwrap();
        assert_ne!(crate::cmd::colormgmt::doc_cms(&s.doc().unwrap().doc).settings(), before.cmyk.as_ref().unwrap().cms.settings());
        s.execute("document.activate", &json!({"index": 0})).unwrap();
        let after = prepare(&s, "imageTrace.make", &params).unwrap().inputs;
        assert_eq!(before, after, "an unchanged document still accepts the background trace");
        assert_eq!(s.trace_ignore_sample(id, Point::new(20.0, 10.0)), Some(sample));
        assert_eq!(SHOWN_TABLE_BUILDS.with(std::cell::Cell::get), builds, "returning to the tab reuses the sample table");
        s.execute("edit.assignProfile", &json!({"cmyk": cms::FOGRA51_CMYK})).unwrap();
        let assigned = prepare(&s, "imageTrace.make", &params).unwrap().inputs;
        assert_ne!(before, assigned, "a different CMYK profile invalidates the background trace");
        assert_ne!(s.trace_ignore_sample(id, Point::new(20.0, 10.0)), Some(sample));
        assert_eq!(SHOWN_TABLE_BUILDS.with(std::cell::Cell::get), builds + 1, "assigning a profile rebuilds the sample table");
    }

    /// A refusal before either expensive CMYK stage prevents display-table and raster work.
    #[test]
    fn cmyk_trace_cancels_before_decoding_inks_or_building_the_display_table() {
        let mut s = session(true);
        place(&mut s, three_inks(), 40, 20);
        let prepared = prepare(&s, "imageTrace.make", &json!({"params": {"mode": "color"}})).unwrap();
        for allowed in [0, 1] {
            let calls = std::sync::atomic::AtomicUsize::new(0);
            let builds = SHOWN_TABLE_BUILDS.with(std::cell::Cell::get);
            let pixels = SHOWN_PIXELS.with(std::cell::Cell::get);
            let result =
                trace_with_ink_cap(&prepared.inputs, &prepared.trace, 2, &|_, _| calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < allowed);
            assert!(matches!(result, Err(EngineError::Cancelled)));
            assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), allowed + 1, "stop at the refused stage");
            assert_eq!(SHOWN_TABLE_BUILDS.with(std::cell::Cell::get), builds, "no display table is built after cancellation");
            assert_eq!(SHOWN_PIXELS.with(std::cell::Cell::get), pixels, "no pixels are converted after cancellation");
        }
    }

    #[test]
    fn shown_raster_cancels_before_converting_the_whole_image() {
        let s = session(true);
        let shown = ShownInks::new(&crate::cmd::colormgmt::doc_cms(&s.doc().unwrap().doc));
        let inks = Inks::new(64, 32, vec![80; 64 * 32 * 4]).unwrap();
        let calls = std::cell::Cell::new(0);
        let before = SHOWN_PIXELS.with(std::cell::Cell::get);
        let result = shown_raster(&inks, None, &shown, true, MAX_MATCH_INKS, tr::MAX_PIXELS, &|_, _| {
            calls.set(calls.get() + 1);
            calls.get() < 2
        });
        assert!(matches!(result, Err(EngineError::Cancelled)));
        assert_eq!(calls.get(), 2, "a refusal after conversion has begun is polled");
        let converted = SHOWN_PIXELS.with(std::cell::Cell::get) - before;
        assert!(converted > 0 && converted < inks.data.len() / 4, "only {converted} pixels were converted");
    }

    /// A two-strip CMYK TIFF with the second strip beyond EOF: RGB decoding recovers the first
    /// strip, while ink decoding requires every sample. Optionally embeds the image's shown profile.
    fn truncated_strip_cmyk_tiff(inks: &Inks, icc: Option<&[u8]>) -> ImageBlob {
        let mut output = std::io::Cursor::new(Vec::new());
        {
            let mut encoder = tiff::encoder::TiffEncoder::new(&mut output).unwrap();
            let mut image = encoder.new_image::<tiff::encoder::colortype::CMYK8>(inks.width, inks.height).unwrap();
            if let Some(icc) = icc {
                image.encoder().write_tag(tiff::tags::Tag::Unknown(34675), icc).unwrap();
            }
            image.rows_per_strip(inks.height / 2).unwrap();
            image.write_data(&inks.data).unwrap();
        }
        let mut bytes = output.into_inner();
        assert_eq!(&bytes[..4], b"II*\0");
        let ifd = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
        let entries = u16::from_le_bytes(bytes[ifd..ifd + 2].try_into().unwrap()) as usize;
        let offsets = (0..entries).map(|i| ifd + 2 + i * 12).find(|&e| u16::from_le_bytes(bytes[e..e + 2].try_into().unwrap()) == 273).unwrap();
        assert_eq!(u32::from_le_bytes(bytes[offsets + 4..offsets + 8].try_into().unwrap()), 2, "two strips");
        let table = u32::from_le_bytes(bytes[offsets + 8..offsets + 12].try_into().unwrap()) as usize;
        // Keep the first strip and all directories intact, but put the second strip beyond EOF.
        // The RGB decoder recovers the first strip; both ink readers require all the samples.
        let missing = u32::try_from(bytes.len()).unwrap() + 1024;
        bytes[table + 4..table + 8].copy_from_slice(&missing.to_le_bytes());
        ImageBlob::new("image/tiff", bytes)
    }

    #[test]
    fn oversized_cmyk_dimensions_use_canvas_rgb_for_tracing_and_sampling() {
        for (w, h, profile_shown) in [(u16::MAX as u32, 1, true), (65536, 1, false), (1, 65536, false)] {
            let mut s = session(true);
            let inks = Inks::new(w, h, [255, 0, 0, 0].repeat((w * h) as usize)).unwrap();
            let blob = ImageBlob::cmyk_tiff(&inks).unwrap();
            let decoded = tr::Raster::decode_to_fit(&blob.bytes).unwrap();
            let id = place(&mut s, blob, w, h);
            let prepared = prepare(&s, "imageTrace.make", &json!({"params": {"mode": "color", "palette": "limited", "colors": 2}})).unwrap();
            assert!(matches!(trace_now(&prepared.inputs, &prepared.trace, &|_, _| false), Err(EngineError::Cancelled)));
            let traced = trace_now(&prepared.inputs, &prepared.trace, &|_, _| true).unwrap();
            assert_eq!(traced.display, profile_shown);
            assert!(!traced.res.paths.is_empty());
            let sampled = s.trace_ignore_sample(id, Point::new(0.0, 0.0)).unwrap();
            assert!(traced.res.paths.iter().all(|p| p.color == sampled));
            if profile_shown {
                assert_ne!(sampled, decoded.rgba[..3]);
                assert!(traced.warnings.is_empty());
            } else {
                assert_eq!(sampled, decoded.rgba[..3]);
                assert!(traced.inks.is_empty());
                assert_eq!(traced.warnings.len(), 1);
                assert!(traced.warnings[0].contains("dimension limit"));
                assert!(!traced.warnings[0].contains("could not be read"));
            }
        }
        let mut s = session(true);
        let blob = ImageBlob::cmyk_tiff(&Inks::new(65536, 1, [255, 0, 0, 0].repeat(65536)).unwrap()).unwrap();
        place(&mut s, blob, 65536, 1);
        let prepared = prepare(&s, "imageTrace.make", &json!({})).unwrap();
        assert!(
            trace_with_limits(&prepared.inputs, &prepared.trace, MAX_MATCH_INKS, 65535, 1024, MAX_TRACE_ANCHORS, &|_, _| true).is_err(),
            "source limit still applies before fallback"
        );
    }

    /// Unreadable inks fall back to RGB and retain the warning when a trace is handed in or remade.
    #[test]
    fn unreadable_cmyk_inks_warn_when_the_rgb_decoder_can_read_the_image() {
        let mut s = session(true);
        let blob = truncated_strip_cmyk_tiff(&three_inks().cmyk().unwrap(), None);
        assert!(blob.is_cmyk(), "the header still identifies CMYK");
        assert!(blob.cmyk().is_none(), "the inks cannot be read");
        assert!(tr::Raster::decode_to_fit(&blob.bytes).is_ok(), "the generic decoder still reads the image");
        place(&mut s, blob, 40, 20);
        let prepared = prepare(&s, "imageTrace.make", &json!({"params": {"mode": "color", "palette": "limited", "colors": 3}})).unwrap();
        let traced = trace_now(&prepared.inputs, &prepared.trace, &|_, _| true).unwrap();
        assert!(!traced.display);
        assert!(traced.inks.is_empty());
        let warnings = traced.warnings.clone();
        assert!(warnings.iter().any(|w| w.contains("CMYK") && w.contains("decoded RGB") && w.contains("canvas")), "{warnings:?}");
        s.trace_hand_off = Some(traced);
        let made = s.execute("imageTrace.make", &json!({"params": {"mode": "color", "palette": "limited", "colors": 3}})).unwrap();
        assert!(made["paths"].as_u64().unwrap() > 0);
        let returned = made["warnings"].as_array().unwrap();
        assert!(warnings.iter().all(|w| returned.contains(&json!(w))), "the handed-in trace returns its decode warning: {made}");
        let retraced = s.execute("imageTrace.make", &json!({})).unwrap();
        assert!(warnings.iter().all(|w| retraced["warnings"].as_array().unwrap().contains(&json!(w))), "{retraced}");
    }

    /// Making or expanding a tracing warns when its outline exceeds the limit and only the source
    /// image holds the text wrap options.
    #[test]
    fn a_tracing_past_the_outline_limit_warns_about_its_text_wrap() {
        let params = json!({"params": {"mode": "color", "palette": "limited", "colors": 3, "method": "overlapping"}});
        for past in [false, true] {
            for command in ["imageTrace.make", "imageTrace.makeAndExpand"] {
                let mut s = session(true);
                let id = place(&mut s, three_inks(), 40, 20);
                s.edit("Wrap", |d, _| {
                    d.node_mut(id).unwrap().extras_mut().wrap = Some(vectorcraft_doc::TextWrap::default());
                    Ok(())
                })
                .unwrap();
                let prepared = prepare(&s, command, &params).unwrap();
                let mut traced = trace_now(&prepared.inputs, &prepared.trace, &|_, _| true).unwrap();
                if past {
                    let path = traced.res.paths[0].clone();
                    let copies = vectorcraft_doc::text::MAX_TAKEN_WRAP / path.path.anchor_count() + 1;
                    traced.res.paths = vec![path; copies];
                    traced.res.parents.clear();
                }
                traced.hand_in(&mut s);
                let made = s.execute(command, &params).unwrap();
                let warned = made["warnings"].as_array().unwrap().iter().filter(|w| *w == WRAPS_DROPPED).count();
                assert_eq!(warned, usize::from(past), "{command} {past}: {made}");
                let wrap = |s: &Session| s.doc().unwrap().doc.node(NodeId(made["id"].as_u64().unwrap())).unwrap().extras().wrap;
                assert_eq!(wrap(&s).is_none(), past, "{command} {past}");
                if command == "imageTrace.make" {
                    let expanded = s.execute("imageTrace.expand", &json!({})).unwrap();
                    assert_eq!(expanded.get("warning").and_then(Value::as_str), past.then_some(WRAPS_DROPPED), "{past}");
                    assert_eq!(wrap(&s).is_none(), past, "{past}: expanded");
                }
            }
        }
    }

    #[test]
    fn expanding_a_small_tracing_with_wrap_on_its_source_does_not_warn() {
        let mut s = session(true);
        let source = place(&mut s, three_inks(), 40, 20);
        let params = json!({"params": {"mode": "color", "palette": "limited", "colors": 3, "method": "overlapping"}});
        let made = s.execute("imageTrace.make", &params).unwrap();
        let trace = made["id"].as_u64().unwrap();
        s.execute("object.textWrap.make", &json!({"ids": [source.0]})).unwrap();
        let d = &s.doc().unwrap().doc;
        assert!(d.node(source).unwrap().extras().wrap.is_some());
        assert!(d.node(NodeId(trace)).unwrap().extras().wrap.is_none());

        let expanded = s.execute("imageTrace.expand", &json!({"ids": [trace]})).unwrap();
        assert!(expanded.get("warning").is_none(), "{expanded}");
    }

    /// Expanding a tracing past the outline limit warns about the options that the limit leaves on its
    /// hidden image. It skips the warning when Make or Options sets replacement options on the image,
    /// including when Release first clears wrap from the image or the tracing. It warns about those
    /// too when tracing again leaves them on the image. Expand measures the outline when the tracing
    /// has no record of what the limit leaves on the image.
    #[test]
    fn expanding_a_large_tracing_warns_only_about_the_wrap_the_limit_left() {
        use vectorcraft_doc::{TextWrap, trace::TRACE_WRAP_LEFT};

        // Traces the image or the tracing `id` into art past the limit, and gives the tracing's id.
        let trace_past_limit = |s: &mut Session, id: u64| {
            let params = json!({"ids": [id], "params": {"mode": "color", "palette": "limited", "colors": 3, "method": "overlapping"}});
            let prepared = prepare(s, "imageTrace.make", &params).unwrap();
            let mut traced = trace_now(&prepared.inputs, &prepared.trace, &|_, _| true).unwrap();
            let path = traced.res.paths[0].clone();
            let copies = MAX_TAKEN_WRAP / path.path.anchor_count() + 1;
            traced.res.paths = vec![path; copies];
            traced.res.parents.clear();
            traced.hand_in(s);
            s.execute("imageTrace.make", &params).unwrap()["id"].as_u64().unwrap()
        };
        let make = "object.textWrap.make";
        let options = "object.textWrap.options";
        let release = "object.textWrap.release";
        let retrace = "imageTrace.make";
        let replacement = TextWrap { offset: 12.0, ..TextWrap::default() };
        // Whether the image has options before tracing, what sets the options after it (on the image or
        // on the tracing), whether the tracing records what the limit left, and whether Expand warns.
        for (before, steps, recorded, warns) in [
            (true, vec![], true, true),
            (true, vec![], false, true),
            (false, vec![(make, true)], true, false),
            (true, vec![(make, true)], true, false),
            (true, vec![(options, true)], true, false),
            (true, vec![(release, true), (make, true)], true, false),
            (true, vec![(release, false), (make, true)], true, false),
            (false, vec![(make, true), (retrace, false)], true, true),
        ] {
            let case = format!("before={before}, {steps:?}, recorded={recorded}");
            let mut s = session(true);
            let source = place(&mut s, three_inks(), 40, 20);
            if before {
                s.edit("Wrap", |d, _| {
                    d.node_mut(source).unwrap().extras_mut().wrap = Some(TextWrap::default());
                    Ok(())
                })
                .unwrap();
            }
            let mut trace = trace_past_limit(&mut s, source.0);
            let expected = if steps.is_empty() { TextWrap::default() } else { replacement };
            for (command, on_image) in steps {
                if command == retrace {
                    trace = trace_past_limit(&mut s, trace);
                    continue;
                }
                let id = if on_image { source.0 } else { trace };
                let params =
                    if command == make || command == options { json!({"ids": [id], "offset": replacement.offset}) } else { json!({"ids": [id]}) };
                s.execute(command, &params).unwrap();
            }
            if !recorded {
                s.edit("Forget", |d, _| {
                    d.node_mut(NodeId(trace)).unwrap().extras_mut().trace.as_deref_mut().unwrap().as_object_mut().unwrap().remove(TRACE_WRAP_LEFT);
                    Ok(())
                })
                .unwrap();
            }
            let wraps = [NodeId(trace), source].map(|id| s.doc().unwrap().doc.node(id).unwrap().extras().wrap);
            assert_eq!(wraps, [None, Some(expected)], "{case}: before Expand");

            let expanded = s.execute("imageTrace.expand", &json!({"ids": [trace]})).unwrap();
            assert_eq!(expanded.get("warning").and_then(Value::as_str), warns.then_some(WRAPS_DROPPED), "{case}");
            let art = s.doc().unwrap().doc.node(NodeId(trace)).cloned().unwrap();
            assert!(wrap_outline_units(&art) > MAX_TAKEN_WRAP, "{case}");
            assert_eq!(art.extras().wrap, None, "{case}");
        }
    }

    /// If CMYK inks cannot be read, library matching and expanded paints use decoded RGB keys,
    /// even when a different swatch shows closer through the image's embedded profile.
    #[test]
    fn unreadable_cmyk_inks_match_library_swatches_by_decoded_rgb() {
        use vectorcraft_color::cms;
        let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
        for handed_in in [false, true] {
            let mut s = session(false);
            let blue = Color::cmyk(128.0 / 255.0, 64.0 / 255.0, 0.0, 0.0);
            // Through the document's settings, as the keys are made, whatever another test makes active.
            let doc_cms = crate::cmd::colormgmt::doc_cms(&s.doc().unwrap().doc);
            let [r, g, b, _] = cms::with_active(doc_cms, || blue.to_rgba8(1.0));
            let inks = Inks::new(40, 20, [255 - r, 255 - g, 255 - b, 0].repeat(800)).unwrap();
            let blob = truncated_strip_cmyk_tiff(&inks, Some(&icc));
            assert!(blob.is_cmyk());
            assert!(blob.cmyk().is_none(), "the fixture must take the decoded RGB fallback");
            let decoded = tr::Raster::decode_to_fit(&blob.bytes).unwrap();
            assert_eq!(&decoded.rgba[..4], &[r, g, b, 255], "the recovered strip matches the blue swatch's RGB");
            // Missing strips retain zero CMYK samples, which decode as opaque white.
            let (recovered, padding) = decoded.rgba.split_at(40 * 10 * 4);
            assert!(recovered.as_chunks::<4>().0.iter().all(|p| *p == [r, g, b, 255]));
            assert!(padding.as_chunks::<4>().0.iter().all(|p| *p == [255; 4]), "padding: {:?}", &padding[..4]);
            let id = place(&mut s, blob, 40, 20);
            // An RGB decoy one level away matches the recovered color under display keys,
            // while the blue swatch alone has the exact decoded key. No inverse CMYK round-trip.
            let decoy = Color::rgb8(r.saturating_add(1), g, b);
            s.edit("trace swatches", |d, _| {
                d.node_mut(id).unwrap().extras_mut().embedded_profile = true;
                d.swatches.clear();
                d.swatches.extend([blue, decoy, Color::rgb8(255, 255, 255)].into_iter().enumerate().map(|(i, c)| Swatch {
                    name: format!("Trace {i}"),
                    paint: Paint::solid(c),
                    global: false,
                    spot: false,
                }));
                d.swatch_groups.clear();
                Ok(())
            })
            .unwrap();
            // A white swatch lets Ignore Color omit the zero-ink padding from the missing strip.
            let params = json!({
                "mode": "color", "palette": "documentLibrary", "library": "document", "gradients": false,
                "ignoreWhite": true, "ignoreColor": "#ffffff"
            });
            let prepared = prepare(&s, "imageTrace.makeAndExpand", &json!({"params": params})).unwrap();
            let [blue_key, decoy_key, _] = prepared.library.as_slice() else { panic!("three fixture swatches") };
            assert_eq!(blue_key.decoded, [r, g, b]);
            assert_ne!(blue_key.decoded, decoy_key.decoded);
            // Ask the tracer which swatch is closest under each key, using only the recovered color.
            let probe = tr::Raster::from_fn(40, 20, |_, _| [r, g, b, 255]);
            let (cms, _) = prepared.inputs.cmyk.as_ref().unwrap().shown_cms();
            let shown = ShownInks::new(&cms);
            let blue_shown = shown.color_rgb8(&cms, &blue_key.color);
            let decoy_shown = shown.color_rgb8(&cms, &decoy_key.color);
            for (swatches, closest) in [(vec![blue_shown, decoy_shown], decoy_shown), (vec![blue_key.decoded, decoy_key.decoded], blue_key.decoded)] {
                let check = tr::TraceParams { swatches, ..prepared.trace.clone() };
                let traced = tr::trace(&probe, &check);
                assert!(!traced.paths.is_empty());
                assert!(
                    traced.paths.iter().all(|p| p.color == closest),
                    "the fixture must choose different swatches under the two keys: expected {closest:?}, got {:?}",
                    traced.paths.iter().map(|p| p.color).collect::<Vec<_>>()
                );
            }
            if handed_in {
                let traced = trace_now(&prepared.inputs, &prepared.trace, &|_, _| true).unwrap();
                assert!(!traced.display);
                assert!(!traced.res.paths.is_empty());
                traced.hand_in(&mut s);
            }
            let traces = TRACES_ON_THIS_THREAD.with(std::cell::Cell::get);
            let fills = traced_fills(&mut s, params);
            if handed_in {
                assert_eq!(TRACES_ON_THIS_THREAD.with(std::cell::Cell::get), traces, "Make accepts the handed-in trace");
            }
            assert!(!fills.is_empty());
            assert!(fills.iter().all(|c| *c == blue), "handed_in={handed_in}: {fills:?}");
        }
    }

    /// Document Library keys for decoded RGB go through the document's color settings, whatever
    /// settings are active on the thread that prepares the trace.
    #[test]
    fn decoded_library_keys_use_the_document_settings_not_the_active_ones() {
        use vectorcraft_color::cms;
        let mut s = session(true);
        place(&mut s, three_inks(), 40, 20);
        let blue = Color::cmyk(128.0 / 255.0, 64.0 / 255.0, 0.0, 0.0);
        s.edit("trace swatches", |d, _| {
            d.swatches.clear();
            d.swatches.push(Swatch { name: "Trace blue".into(), paint: Paint::solid(blue), global: false, spot: false });
            d.swatch_groups.clear();
            Ok(())
        })
        .unwrap();
        let doc_cms = crate::cmd::colormgmt::doc_cms(&s.doc().unwrap().doc);
        let other = Arc::new(doc_cms.with_cmyk_icc(&cms::icc_bytes(cms::FOGRA51_CMYK).unwrap()).unwrap());
        let key = |c: Arc<cms::Cms>| {
            let [r, g, b, _] = cms::with_active(c, || blue.to_rgba8(1.0));
            [r, g, b]
        };
        let expected = key(doc_cms);
        assert_ne!(key(Arc::clone(&other)), expected, "the fixture needs settings that show the swatch differently");
        let params = json!({"params": {"mode": "color", "palette": "documentLibrary", "library": "document", "gradients": false}});
        let prepared = cms::with_active(other, || prepare(&s, "imageTrace.makeAndExpand", &params)).unwrap();
        let [library] = prepared.library.as_slice() else { panic!("one fixture swatch") };
        assert_eq!(library.decoded, expected);
        assert_eq!(prepared.trace.swatches, vec![expected]);
    }

    #[test]
    fn ink_matching_discards_counts_above_the_cap() {
        let s = session(true);
        let shown = ShownInks::new(&crate::cmd::colormgmt::doc_cms(&s.doc().unwrap().doc));
        let inks = Inks::new(4, 1, vec![0, 0, 0, 0, 0, 0, 0, 80, 0, 0, 0, 160, 0, 0, 0, 80]).unwrap();
        let ShownRaster { counts, exceeded, .. } = shown_raster(&inks, None, &shown, true, 3, tr::MAX_PIXELS, &|_, _| true).unwrap();
        assert!(!exceeded);
        assert_eq!(counts.len(), 3);
        assert_eq!(counts[&[0, 0, 0, 80]], 2);
        let ShownRaster { raster, counts, exceeded } = shown_raster(&inks, None, &shown, true, 2, tr::MAX_PIXELS, &|_, _| true).unwrap();
        assert!(exceeded);
        assert!(counts.is_empty(), "exceeding the cap disables matching for the rest of the raster");
        let found = nearest_inks(counts, &shown, [[128; 3]], &|_, _| true).unwrap();
        assert!(found.is_empty(), "no retained inks: traced_color uses document conversion");
        assert_eq!(raster.width, inks.width, "the raster still includes all regions");
        let d = &s.doc().unwrap().doc;
        let store = crate::cmd::paint::StoreIn::document(d);
        assert!(matches!(traced_color(store.as_ref(), Some(&crate::cmd::colormgmt::doc_cms(d)), &found, [128; 3]), Color::Cmyk { .. }));
    }

    #[test]
    fn exceeding_the_ink_cap_returns_a_warning_even_for_a_handed_in_trace() {
        let mut s = session(true);
        place(&mut s, three_inks(), 40, 20);
        let params = json!({"params": {"mode": "color", "palette": "limited", "colors": 3}});
        let prepared = prepare(&s, "imageTrace.make", &params).unwrap();
        let within = trace_with_ink_cap(&prepared.inputs, &prepared.trace, 3, &|_, _| true).unwrap();
        assert!(!within.exceeded_ink_cap);
        assert!(within.warnings.is_empty());
        assert!(!within.inks.is_empty());
        let traced = trace_with_ink_cap(&prepared.inputs, &prepared.trace, 2, &|_, _| true).unwrap();
        assert!(traced.inks.is_empty());
        assert!(!traced.res.paths.is_empty(), "separated colors still produce paths");
        assert!(traced.exceeded_ink_cap);
        traced.hand_in(&mut s);
        let made = s.execute("imageTrace.make", &params).unwrap();
        let warnings = made["warnings"].as_array().unwrap();
        assert_eq!(warnings.len(), 1);
        let warning = warnings[0].as_str().unwrap();
        assert!(
            warning.contains("more than 2 different ink mixes") && warning.contains("separated through the document's CMYK profile"),
            "{warning}"
        );
        // A non-Color trace never attempts to retain inks and must not warn about their count.
        let gray = prepare(&s, "imageTrace.make", &json!({"params": {"mode": "grayscale"}})).unwrap();
        let traced = trace_with_ink_cap(&gray.inputs, &gray.trace, 2, &|_, _| true).unwrap();
        assert!(!traced.exceeded_ink_cap);
        assert!(traced.warnings.is_empty());
        traced.hand_in(&mut s);
        let made = s.execute("imageTrace.make", &json!({"params": {"mode": "grayscale"}})).unwrap();
        assert!(made["warnings"].as_array().unwrap().iter().all(|w| !w.as_str().unwrap().contains("different ink mixes")), "{made}");
    }

    /// Swatch paints need no source-ink matching or separation, even past the source-ink cap.
    #[test]
    fn library_palette_past_the_ink_cap_does_not_warn_about_separation() {
        for library in ["document", "web-safe-216"] {
            let mut s = session(true);
            place(&mut s, three_inks(), 40, 20);
            let params = json!({"params": {"mode": "color", "palette": "documentLibrary", "library": library, "gradients": false}});
            let prepared = prepare(&s, "imageTrace.make", &params).unwrap();
            let traced = trace_with_ink_cap(&prepared.inputs, &prepared.trace, 2, &|_, _| true).unwrap();
            assert!(!traced.res.paths.is_empty(), "{library}: the trace still produces paths");
            assert!(!traced.exceeded_ink_cap, "{library}: swatch-only tracing skips ink counting");
            assert!(traced.warnings.is_empty(), "{library}: {:?}", traced.warnings);
            traced.hand_in(&mut s);
            let before = TRACED_SEPARATIONS.with(std::cell::Cell::get);
            let made = s.execute("imageTrace.make", &params).unwrap();
            assert!(made["paths"].as_u64().unwrap() > 0);
            assert!(made["warnings"].as_array().unwrap().iter().all(|w| !w.as_str().unwrap().contains("different ink mixes")), "{library}: {made}");
            assert_eq!(TRACED_SEPARATIONS.with(std::cell::Cell::get), before, "{library}: every paint comes from the library");
        }
    }

    /// Enabling gradient detection need not produce a gradient or any paint needing source inks.
    #[test]
    fn library_palette_with_gradients_but_only_swatch_paints_does_not_warn_about_separation() {
        let mut s = session(true);
        place(&mut s, three_inks(), 40, 20);
        let params = json!({"params": {"mode": "color", "palette": "documentLibrary", "library": "document", "gradients": true}});
        let prepared = prepare(&s, "imageTrace.make", &params).unwrap();
        let traced = trace_with_ink_cap(&prepared.inputs, &prepared.trace, 2, &|_, _| true).unwrap();
        assert!(traced.exceeded_ink_cap, "gradient detection retains inks until the cap is exceeded");
        assert!(traced.inks.is_empty());
        assert!(!traced.res.paths.is_empty(), "the trace still produces paths");
        let swatch_paint = |tp: &tr::TracedPath| tp.gradient.is_none() && traced.swatches.contains(&tp.color);
        assert!(traced.res.paths.iter().all(&swatch_paint), "every path uses a swatch");
        assert!(traced.seams.iter().flat_map(|f| &f.strokes).all(swatch_paint), "every seam uses a swatch");
        traced.hand_in(&mut s);
        let before = TRACED_SEPARATIONS.with(std::cell::Cell::get);
        let made = s.execute("imageTrace.make", &params).unwrap();
        assert!(made["paths"].as_u64().unwrap() > 0);
        assert!(made["warnings"].as_array().unwrap().iter().all(|w| !w.as_str().unwrap().contains("different ink mixes")), "{made}");
        assert_eq!(TRACED_SEPARATIONS.with(std::cell::Cell::get), before, "every output paint comes from a swatch");
    }

    #[test]
    fn ink_matching_can_be_cancelled_during_indexing_and_search() {
        let calls = std::cell::Cell::new(0);
        let held = std::iter::repeat_n(([0; 3], [0; 4], 1), 512);
        let result = nearest_held(held, [[255; 3]], &|_, _| {
            calls.set(calls.get() + 1);
            calls.get() < 2
        });
        assert!(matches!(result, Err(EngineError::Cancelled)));
        assert_eq!(calls.get(), 2, "cancellation during index construction");
        calls.set(0);
        let consumed = std::cell::Cell::new(0);
        let held = [([0; 3], [0; 4], 1)].into_iter().inspect(|_| consumed.set(consumed.get() + 1));
        let result = nearest_held(held, [[255; 3]], &|_, _| {
            calls.set(calls.get() + 1);
            calls.get() < 2
        });
        assert!(matches!(result, Err(EngineError::Cancelled)));
        assert_eq!(consumed.get(), 1, "the index was built before the search was cancelled");
        assert_eq!(calls.get(), 2);
    }

    #[test]
    fn applying_a_trace_separates_each_distinct_color_once_including_gradient_stops() {
        let mut s = session(true);
        let art = tr::Raster::from_fn(40, 40, |x, _| if x < 20 { [180, 90, 70, 255] } else { [255; 4] });
        place(&mut s, ImageBlob::new("image/png", art.encode_png()), 40, 40);
        let params = json!({"mode": "color", "palette": "limited", "colors": 2});
        let prepared = prepare(&s, "imageTrace.makeAndExpand", &json!({"params": params})).unwrap();
        let mut traced = trace_now(&prepared.inputs, &prepared.trace, &|_, _| true).unwrap();
        let paths = traced.res.paths.clone();
        assert!(!paths.is_empty());
        // Several paths share each solid color, and gradients reuse both solid and stop colors.
        for _ in 0..3 {
            traced.res.paths.extend(paths.clone());
        }
        for path in traced.res.paths.iter_mut().skip(paths.len()) {
            path.gradient = Some(tr::TracedGradient {
                start: Point::new(0.0, 0.0),
                end: Point::new(10.0, 0.0),
                stops: vec![(0.0, path.color), (0.5, [120, 130, 140]), (1.0, path.color)],
            });
        }
        let distinct = traced_colors(&traced.res, traced.seams.as_ref()).collect::<std::collections::HashSet<_>>().len();
        assert!(traced.res.paths.len() > distinct, "several paths share palette colors");
        traced.hand_in(&mut s);
        let before = TRACED_SEPARATIONS.with(std::cell::Cell::get);
        let result = s.execute("imageTrace.makeAndExpand", &json!({"params": params})).unwrap();
        assert!(result["paths"].as_u64().unwrap() > 0);
        assert_eq!(TRACED_SEPARATIONS.with(std::cell::Cell::get) - before, distinct, "each color separates once across paths and stops");
    }

    #[test]
    fn a_traced_gradient_takes_the_cmyk_documents_colors() {
        let s = session(true);
        let store = crate::cmd::paint::StoreIn::document(&s.doc().unwrap().doc);
        let inks = HashMap::new();
        let g = tr::TracedGradient { start: Point::new(0.0, 0.0), end: Point::new(10.0, 0.0), stops: vec![(0.0, [255, 0, 0]), (1.0, [0, 0, 255])] };
        let Paint::Gradient(paint) = traced_gradient(&g, craft_geom::Affine::IDENTITY, &|c| traced_color(store.as_ref(), None, &inks, c)) else {
            panic!("a traced gradient fills with a gradient");
        };
        let stops: Vec<Color> = paint.gradient.stops.iter().map(|s| s.color).collect();
        assert_eq!(stops.len(), 2);
        assert!(stops.iter().all(|c| matches!(c, Color::Cmyk { .. })), "{stops:?}");
        // In an RGB document the stops stay RGB.
        let rgb = session(false);
        assert!(crate::cmd::paint::StoreIn::document(&rgb.doc().unwrap().doc).is_none());
        assert_eq!(traced_color(None, None, &inks, [255, 0, 0]), Color::rgb8(255, 0, 0));
    }

    /// CMYK fitting bounds the traced raster, retains source inks and reports the reduction when
    /// Make applies the handed-in trace, with its paths scaled back into the placed image.
    #[test]
    fn a_cmyk_trace_fits_the_pixel_limit_and_make_warns_and_places_its_paths() {
        let mut s = session(true);
        let id = place(&mut s, three_inks(), 40, 20);
        let placed = craft_geom::Affine::translate((17.0, 23.0)) * craft_geom::Affine::scale_non_uniform(2.0, 3.0);
        s.edit("place image", |d, _| {
            let NodeKind::Image(image) = &mut d.node_mut(id).unwrap().kind else { panic!("the source is an image") };
            image.xf = placed;
            Ok(())
        })
        .unwrap();
        let params = json!({"params": {
            "mode": "color", "palette": "limited", "colors": 3, "noise": 1,
            "method": "overlapping", "shapes": false, "gradients": false, "autoGrouping": false
        }});
        let prepared = prepare(&s, "imageTrace.make", &params).unwrap();
        let full = trace_with_limits(&prepared.inputs, &prepared.trace, MAX_MATCH_INKS, 800, 800, MAX_TRACE_ANCHORS, &|_, _| true).unwrap();
        assert_eq!(full.raster, (40, 20), "an image at the fit limit keeps its dimensions");
        let before = SHOWN_PIXELS.with(std::cell::Cell::get);
        let traced = trace_with_limits(&prepared.inputs, &prepared.trace, MAX_MATCH_INKS, 800, 200, MAX_TRACE_ANCHORS, &|_, _| true).unwrap();
        assert!(u64::from(traced.raster.0) * u64::from(traced.raster.1) <= 200);
        assert!(traced.raster.0 < 40 && traced.raster.1 < 20);
        assert_eq!(SHOWN_PIXELS.with(std::cell::Cell::get) - before, 800, "all source pixels supply the ink counts");
        assert!(!traced.inks.is_empty());
        assert!(traced.inks.values().all(|ink| [[0, 0, 0, 255], [255, 0, 0, 0], [0, 0, 0, 0]].contains(ink)));
        assert!(!traced.res.paths.is_empty());
        let size = traced.raster;
        let xf = placed * craft_geom::Affine::scale_non_uniform(40.0 / f64::from(size.0), 20.0 / f64::from(size.1));
        let expected: Vec<_> = traced.res.paths.iter().map(|tp| tp.path.transformed(xf)).collect();
        traced.hand_in(&mut s);
        let before = TRACES_ON_THIS_THREAD.with(std::cell::Cell::get);
        let made = s.execute("imageTrace.make", &params).unwrap();
        assert_eq!(TRACES_ON_THIS_THREAD.with(std::cell::Cell::get), before, "Make applies the fitted trace");
        let warning = format!("traced at {} × {} pixels, scaled down from 40 × 20", size.0, size.1);
        assert!(made["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains(&warning)), "{made}");
        let group = s.doc().unwrap().doc.node(NodeId(made["id"].as_u64().unwrap())).unwrap();
        let mut paths = vec![];
        group.walk(&mut |n| {
            if let NodeKind::Path { path, .. } = &n.kind {
                paths.push(path.clone());
            }
        });
        assert_eq!(paths.len(), expected.len());
        assert!(expected.iter().all(|path| paths.contains(path)), "Make scales and places every fitted path");
    }

    /// Fitting converts every ink before averaging display colors, with only fitted-size RGBA storage.
    #[test]
    fn fitted_shown_raster_matches_full_conversion_without_source_sized_rgba() {
        let s = session(true);
        let shown = ShownInks::new(&crate::cmd::colormgmt::doc_cms(&s.doc().unwrap().doc));
        let palette = [[0, 0, 0, 255], [255, 0, 0, 0], [0, 200, 255, 0], [30, 30, 30, 60], [0, 0, 0, 0]];
        for (width, height) in [(17, 11), (29, 1), (1, 29)] {
            let data = (0..width * height).flat_map(|i| palette[((i / 3 + i / width) as usize) % palette.len()]).collect();
            let inks = Inks::new(width, height, data).unwrap();
            SHOWN_SCRATCH_BYTES.with(|n| n.set(0));
            let full = shown_raster(&inks, None, &shown, true, MAX_MATCH_INKS, u64::MAX, &|_, _| true).unwrap();
            assert_eq!(SHOWN_SCRATCH_BYTES.with(std::cell::Cell::get), 0, "images that fit allocate no downsampling scratch");
            for max_pixels in [1, 7, 23] {
                let expected = tr::Raster::fitted(&full.raster, max_pixels);
                SHOWN_RGBA_BYTES.with(|n| n.set(0));
                SHOWN_SCRATCH_BYTES.with(|n| n.set(0));
                let fitted = shown_raster(&inks, None, &shown, true, MAX_MATCH_INKS, max_pixels, &|_, _| true).unwrap();
                assert_eq!(fitted.raster, expected, "{width} × {height}, limit {max_pixels}");
                assert_eq!(fitted.counts, full.counts, "every source pixel contributes to matching");
                assert_eq!(fitted.exceeded, full.exceeded);
                let allocated = SHOWN_RGBA_BYTES.with(std::cell::Cell::get);
                assert_eq!(allocated, expected.rgba.len(), "only the fitted RGBA buffer is allocated");
                assert!(allocated < inks.data.len(), "no source-sized RGBA buffer");
                assert!(SHOWN_SCRATCH_BYTES.with(std::cell::Cell::get) > 0, "reduction allocates downsampling scratch");
            }
        }
    }

    #[test]
    fn fitted_shown_raster_bounds_wide_row_scratch_and_cancels() {
        let s = session(true);
        let shown = ShownInks::new(&crate::cmd::colormgmt::doc_cms(&s.doc().unwrap().doc));
        let inks = Inks::new(16_385, 2, (0..32_770u32).flat_map(|i| [i as u8, (i / 17) as u8, 0, 0]).collect()).unwrap();
        let full = shown_raster(&inks, None, &shown, true, MAX_MATCH_INKS, u64::MAX, &|_, _| true).unwrap();
        SHOWN_SCRATCH_BYTES.with(|n| n.set(0));
        let fitted = shown_raster(&inks, None, &shown, true, MAX_MATCH_INKS, 16_384, &|_, _| true).unwrap();
        assert_eq!(fitted.raster, tr::Raster::fitted(&full.raster, 16_384));
        assert_eq!(fitted.counts, full.counts);
        assert!(SHOWN_SCRATCH_BYTES.with(std::cell::Cell::get) <= 32 * 1024, "scratch stays bounded across wide rows");
        let calls = std::cell::Cell::new(0);
        let before = SHOWN_PIXELS.with(std::cell::Cell::get);
        let result = shown_raster(&inks, None, &shown, true, MAX_MATCH_INKS, 16_384, &|_, _| {
            calls.set(calls.get() + 1);
            calls.get() < 2
        });
        assert!(matches!(result, Err(EngineError::Cancelled)));
        let converted = SHOWN_PIXELS.with(std::cell::Cell::get) - before;
        assert!(converted > 0 && converted < inks.data.len() / 4);
    }

    /// CMYK sources over the decoder's source limit fail before decoding inks or building the shown RGBA raster.
    #[test]
    fn a_cmyk_trace_over_the_source_pixel_limit_returns_too_large_before_conversion() {
        let mut s = session(true);
        place(&mut s, three_inks(), 40, 20);
        let prepared = prepare(&s, "imageTrace.make", &json!({})).unwrap();
        let before = SHOWN_PIXELS.with(std::cell::Cell::get);
        let tables = SHOWN_TABLE_BUILDS.with(std::cell::Cell::get);
        let decodes = CMYK_DECODES.with(std::cell::Cell::get);
        let result = trace_with_limits(&prepared.inputs, &prepared.trace, MAX_MATCH_INKS, 799, 200, MAX_TRACE_ANCHORS, &|_, _| true);
        let Err(EngineError::Other(message)) = result else { panic!("a CMYK source over the limit must return the decoder's too-large error") };
        assert_eq!(message, tr::TraceError::TooLarge { width: 40, height: 20, max: 799 >> 20 }.to_string());
        assert_eq!(SHOWN_PIXELS.with(std::cell::Cell::get), before, "no shown pixels are allocated or converted");
        assert_eq!(SHOWN_TABLE_BUILDS.with(std::cell::Cell::get), tables, "no display table is needed");
        assert_eq!(CMYK_DECODES.with(std::cell::Cell::get), decodes, "no inks are decoded");
    }

    /// Cancellation after converting all source pixels stops before accepting the fitted shown raster.
    #[test]
    fn a_cmyk_trace_can_be_cancelled_before_fitting() {
        let mut s = session(true);
        place(&mut s, three_inks(), 40, 20);
        let prepared = prepare(&s, "imageTrace.make", &json!({})).unwrap();
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let before = SHOWN_PIXELS.with(std::cell::Cell::get);
        let fits = CMYK_FITS.with(std::cell::Cell::get);
        // Allow the two checks around decoding and the four conversion checks, one per 256 pixels.
        let allowed = 2 + 800_usize.div_ceil(256);
        let result = trace_with_limits(&prepared.inputs, &prepared.trace, MAX_MATCH_INKS, 800, 200, MAX_TRACE_ANCHORS, &|_, _| {
            calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < allowed
        });
        assert!(matches!(result, Err(EngineError::Cancelled)));
        assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), allowed + 1, "stop at the check before fitting");
        assert_eq!(SHOWN_PIXELS.with(std::cell::Cell::get) - before, 800, "all source pixels were converted before cancellation");
        assert_eq!(CMYK_FITS.with(std::cell::Cell::get), fits, "no raster is fitted after cancellation");
    }

    /// Fractional swatch inks can display differently even when they round to identical ink bytes.
    #[test]
    fn fractional_cmyk_swatches_keep_distinct_display_keys() {
        let s = session(true);
        let cms = crate::cmd::colormgmt::doc_cms(&s.doc().unwrap().doc);
        let shown = ShownInks::new(&cms);
        let amounts = [17u8, 49, 81, 113, 145, 177, 209, 241];
        let candidate = amounts.into_iter().find_map(|c| {
            amounts.into_iter().find_map(|m| {
                let low = [(f32::from(c) - 0.49) / 255.0, f32::from(m) / 255.0, 0.0, 0.0];
                let high = [(f32::from(c) + 0.49) / 255.0, f32::from(m) / 255.0, 0.0, 0.0];
                (shown.inks_rgb8(low) != shown.inks_rgb8(high)).then_some((low, high))
            })
        });
        assert!(candidate.is_some(), "the deterministic ink set must expose fractional display differences");
        let (low, high) = candidate.unwrap();
        assert_eq!(low.map(|v| (v * 255.0).round() as u8), high.map(|v| (v * 255.0).round() as u8));
        let color = |[c, m, y, k]: [f32; 4]| Color::cmyk(c, m, y, k);
        assert_ne!(shown.color_rgb8(&cms, &color(low)), shown.color_rgb8(&cms, &color(high)));
    }

    /// Identical raster and swatch inks must beat a later RGB swatch at the raster's display color,
    /// even when the interpolated display table rounds differently from direct color conversion.
    #[test]
    fn a_cmyk_library_swatch_matches_the_rasters_interpolated_key() {
        let mut s = session(true);
        let cms = crate::cmd::colormgmt::doc_cms(&s.doc().unwrap().doc);
        let shown = ShownInks::new(&cms);
        let amounts = [17, 49, 81, 113, 145, 177, 209, 241];
        let candidate = amounts.into_iter().find_map(|c| {
            amounts.into_iter().find_map(|m| {
                let ink = [c, m, 0, 0];
                let color = Color::cmyk(f32::from(c) / 255.0, f32::from(m) / 255.0, 0.0, 0.0);
                let raster = shown.rgb8(ink);
                let direct = cms.display_rgb(&color).map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
                (raster != direct).then_some((ink, color, raster))
            })
        });
        assert!(candidate.is_some(), "the deterministic ink set must expose interpolation rounding");
        let (ink, own, raster) = candidate.unwrap();
        let decoy = Color::rgb8(raster[0], raster[1], raster[2]);
        assert_eq!(shown.color_rgb8(&cms, &decoy), raster, "the later swatch has the exact displayed RGB key");
        let inks = Inks::new(40, 20, ink.repeat(800)).unwrap();
        place(&mut s, ImageBlob::cmyk_tiff_with_icc(&inks, None).unwrap(), 40, 20);
        s.edit("trace swatches", |d, _| {
            d.swatches.clear();
            d.swatches.extend([own, decoy].into_iter().enumerate().map(|(i, color)| Swatch {
                name: format!("Trace {i}"),
                paint: Paint::solid(color),
                global: false,
                spot: false,
            }));
            d.swatch_groups.clear();
            Ok(())
        })
        .unwrap();
        let params = json!({"mode": "color", "palette": "documentLibrary", "library": "document", "gradients": false});
        let fills = traced_fills(&mut s, params);
        assert!(!fills.is_empty());
        assert!(fills.iter().all(|color| *color == own), "the image's own inks win over the later RGB swatch: {fills:?}");
    }

    /// With the image shown through the CMYK profile it embeds, Document Library matches swatches
    /// by the colors they show as through that profile, and the path keeps the swatch's inks.
    #[test]
    fn a_cmyk_trace_library_matches_swatch_inks_through_the_embedded_profile() {
        use vectorcraft_color::cms;
        // A mid-tone blue well inside the gamut, so the decoy below round-trips accurately.
        let ink = [128, 64, 0, 0];
        let mut s = session(false);
        // The embedded profile differs from the document's, which the keys made with
        // [`Color::to_rgba8`] go through.
        let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
        let inks = Inks::new(40, 20, ink.repeat(800)).unwrap();
        let id = place(&mut s, ImageBlob::cmyk_tiff_with_icc(&inks, Some(&icc)).unwrap(), 40, 20);
        let shown_cms = Arc::new(crate::cmd::colormgmt::doc_cms(&s.doc().unwrap().doc).with_cmyk_icc(&icc).unwrap());
        let blue = Color::cmyk(128.0 / 255.0, 64.0 / 255.0, 0.0, 0.0);
        let shown = ShownInks::new(&shown_cms).rgb8(ink);
        // A decoy of other inks that shows as the region's color through the document's settings:
        // keys made without the embedded profile pick it, while through that profile it shows away
        // from the region and the blue swatch's own inks match it.
        let shown_f = shown.map(|v| f32::from(v) / 255.0);
        let working = crate::cmd::colormgmt::doc_cms(&s.doc().unwrap().doc);
        let [c, m, y, k] = working.srgb_to_cmyk(shown_f, working.settings().intent);
        let decoy = Color::cmyk(c, m, y, k);
        let plain = |c: &Color| {
            let [r, g, b, _] = cms::with_active(Arc::clone(&working), || c.to_rgba8(1.0));
            apart([r, g, b].map(|v| f32::from(v) / 255.0), shown_f)
        };
        assert!(plain(&decoy) < plain(&blue), "shown={shown:?} decoy={decoy:?}");
        assert!(apart(shown_cms.display_rgb(&decoy), shown_f) > 0.01);
        s.edit("trace swatches", |d, _| {
            d.node_mut(id).unwrap().extras_mut().embedded_profile = true;
            d.swatches.clear();
            d.swatches.extend([blue, decoy].into_iter().enumerate().map(|(i, c)| Swatch {
                name: format!("Trace {i}"),
                paint: Paint::solid(c),
                global: false,
                spot: false,
            }));
            d.swatch_groups.clear();
            Ok(())
        })
        .unwrap();
        let params = json!({"mode": "color", "palette": "documentLibrary", "library": "document", "gradients": false});
        let prepared = prepare(&s, "imageTrace.makeAndExpand", &json!({"params": params})).unwrap();
        let traced = trace_now(&prepared.inputs, &prepared.trace, &|_, _| true).unwrap();
        assert!(traced.display);
        assert!(!traced.res.paths.is_empty());
        traced.hand_in(&mut s);
        let fills = traced_fills(&mut s, params);
        assert!(!fills.is_empty());
        assert!(fills.iter().all(|c| *c == blue), "{fills:?}");
    }

    #[test]
    fn a_traced_gradient_of_a_cmyk_image_keeps_its_inks() {
        let s = session(true);
        let d = &s.doc().unwrap().doc;
        let shown = ShownInks::new(&crate::cmd::colormgmt::doc_cms(d));
        // An image of black ink alone in steps, and cyan.
        let counts: HashMap<[u8; 4], u32> = (0..=255u8).step_by(5).map(|k| ([0, 0, 0, k], 10)).chain([([255, 0, 0, 0], 10)]).collect();
        let path = |color: [u8; 3], gradient| tr::TracedPath {
            path: craft_geom::PathData::default(),
            color,
            pixels: 1,
            stroke: None,
            widths: vec![],
            shape: None,
            gradient,
            square_caps: false,
        };
        let ramp =
            tr::TracedGradient { start: Point::new(0.0, 0.0), end: Point::new(10.0, 0.0), stops: vec![(0.0, [70, 70, 70]), (1.0, [200, 200, 200])] };
        let res = tr::TraceResult { paths: vec![path([128, 128, 128], Some(ramp.clone()))], ..Default::default() };
        let inks = nearest_inks(counts, &shown, traced_colors(&res, None), &|_, _| true).unwrap();
        let store = crate::cmd::paint::StoreIn::document(d);
        let cms = crate::cmd::colormgmt::doc_cms(d);
        let Paint::Gradient(paint) = traced_gradient(&ramp, craft_geom::Affine::IDENTITY, &|c| traced_color(store.as_ref(), Some(&cms), &inks, c))
        else {
            panic!("a traced gradient fills with a gradient");
        };
        for stop in &paint.gradient.stops {
            assert!(matches!(stop.color, Color::Cmyk { c: 0.0, m: 0.0, y: 0.0, k } if k > 0.0), "{:?}", stop.color);
        }
    }

    #[test]
    fn a_traced_width_profile_keeps_its_places_on_a_stretched_image() {
        // Two sides of a square, narrowest at the corner.
        let mut path = craft_geom::BezPath::new();
        path.move_to((0.0, 0.0));
        path.line_to((100.0, 0.0));
        path.line_to((100.0, 100.0));
        let tp = tr::TracedPath {
            path: craft_geom::PathData::from_bezpath(&path),
            color: [0; 3],
            pixels: 1,
            stroke: Some(10.0),
            widths: vec![(0.0, 1.0), (0.5, 0.25), (1.0, 0.75)],
            shape: None,
            gradient: None,
            square_caps: false,
        };
        let narrowest = |xf: craft_geom::Affine, alike: bool| {
            let points = super::traced_profile(&tp, xf, alike).unwrap().unwrap().points;
            assert_eq!((points[0], points[points.len() - 1]), ((0.0, 1.0, 1.0), (1.0, 0.75, 0.75)));
            points.into_iter().min_by(|a, b| a.1.total_cmp(&b.1)).unwrap()
        };
        assert_eq!(narrowest(craft_geom::Affine::scale(2.0), true), (0.5, 0.25, 0.25));
        // The side three times as long takes three quarters of the path.
        let (t, left, right) = narrowest(craft_geom::Affine::scale_non_uniform(3.0, 1.0), false);
        assert!((t - 0.75).abs() < 1e-6 && left == 0.25 && right == 0.25, "{t} {left} {right}");
        // A stroke of one width has no profile.
        let even = tr::TracedPath { widths: vec![], ..tp.clone() };
        assert!(super::traced_profile(&even, craft_geom::Affine::IDENTITY, true).unwrap().is_none());
    }

    #[test]
    fn nearest_inks_finds_the_closest_shown_color_in_any_cell() {
        let s = session(true);
        let shown = ShownInks::new(&crate::cmd::colormgmt::doc_cms(&s.doc().unwrap().doc));
        let counts: HashMap<[u8; 4], u32> =
            [[0, 0, 0, 255], [255, 0, 0, 0], [0, 200, 255, 0], [30, 30, 30, 60], [0, 0, 0, 0]].into_iter().map(|k| (k, 1)).collect();
        let wanted = [[0, 0, 0], [255, 255, 255], [128, 128, 128], [255, 0, 0], [0, 255, 0], [40, 90, 200]];
        let found = nearest_inks(counts.clone(), &shown, wanted, &|_, _| true).unwrap();
        let d = |ink: [u8; 4], w: [u8; 3]| {
            let rgb = shown.rgb8(ink);
            (0..3).map(|k| (i32::from(rgb[k]) - i32::from(w[k])).pow(2)).sum::<i32>()
        };
        for w in wanted {
            let best = counts.keys().map(|&k| d(k, w)).min().unwrap();
            assert_eq!(d(found[&w], w), best, "{w:?} → {:?}", found[&w]);
        }
        // A shown color met exactly is its own ink.
        let k = shown.rgb8([0, 0, 0, 255]);
        assert_eq!(nearest_inks(counts, &shown, [k], &|_, _| true).unwrap()[&k], [0, 0, 0, 255]);
    }

    #[test]
    fn nearest_inks_breaks_a_tie_across_cells_by_pixel_count() {
        // 15 (cells hold 16 values) is 1 from 14 in its own cell and 1 from 16 in the next one,
        // which more pixels hold.
        let held = [([14, 0, 0], [0, 0, 0, 255], 1), ([16, 0, 0], [0, 255, 0, 0], 9)];
        assert_eq!(nearest_held(held, [[15, 0, 0]], &|_, _| true).unwrap()[&[15, 0, 0]], [0, 255, 0, 0]);
        // 31 is 17 from 14, one cell back, and from 48, two cells on.
        let held = [([14, 0, 0], [0, 0, 0, 255], 1), ([48, 0, 0], [0, 255, 0, 0], 9)];
        assert_eq!(nearest_held(held, [[31, 0, 0]], &|_, _| true).unwrap()[&[31, 0, 0]], [0, 255, 0, 0]);
    }
}
