//! View → Perspective Grid → Define Grid: `perspective.grid.get` reads the grid (the model, the
//! Define Grid fields and the station point) and `perspective.grid.define` sets it from those
//! fields. The model and the camera maths live in `vectorcraft_tools::distort::perspective`.
//!
//! Presets: the built-in views (generated in code, fitted to the first artboard, protected) and
//! the user's, saved with the preferences ([`crate::Prefs::perspective_presets`]) as Define Grid
//! fields; `perspective.grid.preset` applies one, `perspective.presets.*` manage them.
//!
//! View options (Lock Grid, Lock Station Point, Snap to Grid, Show Rulers) are view state on
//! the grid: they toggle without an undo step, as Show Grid does. So is the point Automatic Plane
//! Positioning holds the active plane through (`perspective.plane.infer`).

use std::collections::HashMap;

use craft_geom::{Point, Rect, Vec2};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use vectorcraft_doc::{Document, NodeId};
use vectorcraft_tools::distort::perspective::Plane;
use vectorcraft_tools::distort::perspective::define::{BUILTINS, LETTER, first_artboard, folded_name, is_builtin, place_of_name};
use vectorcraft_tools::distort::perspective::infer::{HIT_PX, InferSource};
use vectorcraft_tools::distort::perspective::widget::{PlaneTargets, WidgetCorner, WidgetHit, WidgetPlace};
use vectorcraft_tools::distort::perspective::{GridDefinition, MAX_DEPTH, PerspectiveGrid};
use vectorcraft_tools::{PointerEvent, PointerKind, ToolKey};

use super::distortcmds::{grid_kept, grid_of, silent, store_grid};
use super::{
    CommandSpec, EngineError, Result, Session, always, bad, bool_or, cmd, fileio, finite_numbers, has_doc, number_or, str_param, switch_or,
    unique_name_from,
};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "perspective.grid.get",
            "Perspective Grid",
            [],
            None,
            "{} → {grid: the model (as perspective.grid.set takes it), define: the Define Grid fields (as perspective.grid.define takes them; name is the preset only while the grid still has its fields, else \"\" for custom: dragging the horizon, a vanishing point or the station point makes it custom, moving a plane does not), station: {x, y, distance} (the viewer: centre of vision on the horizon, distance to the picture plane, pt), defined: false while the document uses the default grid, unreadable?: why the grid that the document stores can't be read; the rest is then the default grid, perspective.grid.define and perspective.grid.preset replace the stored one, and other grid commands are refused. perspective.presets.save is refused only when it needs fields from the unreadable grid}",
            has_doc,
            grid_get
        ),
        cmd!(
            "perspective.grid.define",
            "Define Perspective Grid",
            [],
            None,
            "{name?: preset name (\"\" = custom), kind?: 1|2|3, units?: unit name (points, pixels, inches, centimeters, millimeters…), scale?: [artboard, real world], gridline?: gridline every, angle?: viewing angle (0–90°), distance?: viewing distance, horizonHeight?: above the ground level, thirdVp?: [x right, y up] from the centre of vision (3-point), leftColor?, rightColor?, groundColor?: \"#rrggbb\", opacity?: 0–100} lengths are real-world lengths in `units` at `scale`; missing fields keep the grid's (see perspective.grid.get define). Only what changes changes: a new type, angle or distance moves the vanishing points around the station point. One undo step → the new define fields",
            has_doc,
            grid_define
        ),
        cmd!(
            query "perspective.presets.list",
            "Perspective Grid Presets",
            [],
            None,
            "{} → {presets: [{builtIn, name, kind, …the perspective.grid.define fields}]} the built-in views (fitted to the first artboard, protected) first, then the saved presets",
            always,
            presets_list
        ),
        cmd!(
            query "perspective.presets.save",
            "Save Perspective Grid Preset",
            [],
            None,
            "{name?: (default: a new \"Perspective Preset N\"), newName?: rename it, preset?: the preset to start from (default: the saved preset `name`, else the document's grid), …the fields of perspective.grid.define (over it)} create or change a saved preset (Save Grid as Preset: just `name`); built-in ones are protected → {name, created, definition}",
            always,
            presets_save
        ),
        cmd!(
            query "perspective.presets.delete",
            "Delete Perspective Grid Preset",
            [],
            None,
            "{name} delete a saved preset (built-in ones stay) → {deleted: name}",
            always,
            presets_delete
        ),
        cmd!(
            query "perspective.presets.export",
            "Export Perspective Grid Presets",
            [],
            None,
            "{names?: [preset names, built-in ones too] (default: every saved preset), path?} write the presets as a .vcperspective file (JSON; at most 1,000 presets, each with a name of at most 4,000 bytes, and 8 MB) → {path, count}; without path → {data: the file's text, count}",
            always,
            presets_export
        ),
        cmd!(
            query "perspective.presets.import",
            "Import Perspective Grid Presets",
            [],
            None,
            "{path? | data?: file text | dataBase64?, names?: [names of presets in the file] (an exact match first, then one in any case, then one without a built-in view's brackets; default: every preset), replace?: false (replace saved presets of the same names; else imported ones whose name is taken get a number)} add the presets of a .vcperspective file (as perspective.presets.export writes; at most 1,000 presets and 8 MB) to the saved ones → {imported: [names]}",
            always,
            presets_import
        ),
        cmd!(
            query "perspective.widget.options",
            "Perspective Grid Options",
            [],
            None,
            "{show?: bool, position?: topLeft|topRight|bottomLeft|bottomRight, anchorPoint?: bool, gridlineIntersection?: bool} the Plane Switching Widget: shown or not, and the corner of the document window it stays in; Automatic Plane Positioning: whether it takes a point from an anchor point of art in perspective and from a gridline intersection (both on by default; see perspective.plane.infer). Kept with the preferences; no params reads them → {show, position, anchorPoint, gridlineIntersection}",
            always,
            widget_options
        ),
        cmd!(
            "perspective.plane.infer",
            "Automatic Plane Positioning",
            [],
            None,
            "{at?: [x, y], tolerance?: pt around `at` (default 6), anchorPoint?: bool, gridlineIntersection?: bool (what `at` can find; default: as perspective.widget.options sets them), clear?: bool} with `at` on an anchor point of shown art in perspective, or on a gridline intersection of a plane that shows, the active plane moves through that point for now and the other planes hide (the Perspective Selection tool: Shift held over one with no button down). An anchor point within reach wins over an intersection, and perspective.widget.options turns either off. Making another plane active (perspective.plane.set) brings that plane through the same point. The plane goes back to its place when an object is drawn on it or attached to it (perspective.draw, perspective.attach, an object brought into perspective by perspective.move or perspective.transform; a drag keeps it held until the drag is committed, and a point found while a panel's preview is open stays held once the preview is kept), when a plane is moved (perspective.plane.move, perspective.plane.matchObject), when the grid hides or no plane is active, when the file is opened again, and with `clear` (Escape with the Perspective Selection tool). View state: not an undo step; no params reads it → {active, plane, offset: where the active plane is, point?: [x, y, z] in the grid's frame, source?: anchor|gridline (what `at` found; absent when nothing was within reach)}",
            has_doc,
            plane_infer
        ),
        cmd!(
            "perspective.grid.lock",
            "Lock Grid",
            [],
            None,
            "{on?: bool} (no param toggles) View › Perspective Grid › Lock Grid: the grid's widgets can't be dragged (the Plane Switching Widget still works). View state: not an undo step → {on}",
            has_doc,
            lock
        ),
        cmd!(
            "perspective.grid.lockStation",
            "Lock Station Point",
            [],
            None,
            "{on?: bool} (no param toggles) dragging one vanishing point moves the other around the station point (the viewing angle turns, the viewer stays). View state: not an undo step → {on}",
            has_doc,
            lock_station
        ),
        cmd!(
            "perspective.grid.snap",
            "Snap to Grid",
            [],
            None,
            "{on?: bool} (no param toggles) art drawn or moved in perspective lands on gridlines within a quarter cell (on by default). View state: not an undo step → {on}",
            has_doc,
            snap
        ),
        cmd!(
            "perspective.grid.rulers",
            "Show Rulers",
            [],
            None,
            "{on?: bool} (no param toggles) a ruler up the line where the planes meet, in the grid's units at its scale. View state: not an undo step → {on}",
            has_doc,
            rulers
        ),
    ]
}

/// The `format` of a perspective grid presets file, also its extension.
pub const PRESET_FORMAT: &str = "vcperspective";

/// The extensions of perspective grid presets files (opening one imports it).
pub const PRESET_EXTS: &[&str] = &[PRESET_FORMAT];

/// The most presets in one file, and the most a script's import may leave saved, not counting
/// those saved in the app while the script runs.
pub(crate) const MAX_IMPORT: usize = 1000;

/// The largest presets file.
pub(crate) const MAX_FILE_BYTES: usize = 8 << 20;

/// The longest preset name, within the 4,096 bytes a script may name a preset with.
const MAX_NAME_BYTES: usize = 4000;

/// What `perspective.presets.export` writes and `perspective.presets.import` reads.
#[derive(Serialize, Deserialize)]
struct PresetFile {
    format: String,
    #[serde(default)]
    presets: Vec<Value>,
}

impl Session {
    /// The artboard presets are fitted to: the active document's first (a Letter page without).
    fn preset_artboard(&self) -> Rect {
        self.active().map_or(LETTER, |d| first_artboard(&d.doc))
    }

    /// Every perspective grid preset: the built-in views, then the saved ones.
    pub fn perspective_presets(&self) -> Vec<GridDefinition> {
        let ab = self.preset_artboard();
        let builtins = BUILTINS.iter().filter_map(|b| PerspectiveGrid::builtin(b.0, ab)).map(|g| g.definition());
        builtins.chain(self.prefs.perspective_presets.iter().cloned()).collect()
    }

    /// The preset `name` (any case): a built-in view or a saved one.
    pub fn perspective_preset(&self, name: &str) -> Option<GridDefinition> {
        match PerspectiveGrid::builtin(name, self.preset_artboard()) {
            Some(g) => Some(g.definition()),
            None => self.persp_saved_index(name).and_then(|i| self.prefs.perspective_presets.get(i)).cloned(),
        }
    }

    /// The grid preset `name` makes on `ab`: a built-in view, or a saved preset's fields over the
    /// normal view of its type.
    pub fn perspective_preset_grid(&self, name: &str, ab: Rect) -> Option<PerspectiveGrid> {
        if let Some(g) = PerspectiveGrid::builtin(name, ab) {
            return Some(g);
        }
        let def = self.perspective_preset(name)?;
        PerspectiveGrid::normal(def.kind, ab).with_definition(&def).ok()
    }

    /// The first free "Perspective Preset N": the name a new preset gets.
    pub fn new_perspective_preset_name(&self) -> String {
        (1..).map(|i| format!("Perspective Preset {i}")).find(|n| !self.persp_preset_taken(n, None)).unwrap_or_default()
    }

    /// The index of the saved preset `name`: an exact match first, then one in any case.
    fn persp_saved_index(&self, name: &str) -> Option<usize> {
        place_of_name(self.prefs.perspective_presets.iter().map(|q| q.name.as_str()), name.trim())
    }

    /// Whether `name` is a built-in view's or a saved preset's other than the one at `except`.
    fn persp_preset_taken(&self, name: &str, except: Option<usize>) -> bool {
        is_builtin(name) || self.persp_saved_index(name).is_some_and(|i| Some(i) != except)
    }

    /// The name of the first preset among `candidates` whose fields `def` has ("" for none).
    fn preset_named(&self, def: &GridDefinition, candidates: &[&str]) -> String {
        candidates
            .iter()
            .filter(|n| !n.is_empty())
            .find_map(|n| self.perspective_preset(n).filter(|p| p.same(def)))
            .map(|p| p.name)
            .unwrap_or_default()
    }
}

/// What `perspective.grid.get` reports for `g`.
pub(crate) fn grid_info(doc: &vectorcraft_doc::Document, g: &PerspectiveGrid) -> Value {
    let st = g.station();
    let mut info = json!({
        "grid": g.definition_json(),
        "define": g.definition(),
        "station": {"x": st.x, "y": g.horizon, "distance": st.distance},
        "defined": PerspectiveGrid::from_doc(doc).is_some(),
    });
    if let Some(cause) = PerspectiveGrid::unreadable(doc) {
        info["unreadable"] = json!(cause);
    }
    info
}

fn grid_get(s: &mut Session, _: &Value) -> Result<Value> {
    let doc = &s.doc()?.doc;
    let g = PerspectiveGrid::effective(doc);
    let mut info = grid_info(doc, &g);
    // The grid is its preset only while it has the preset's fields: a station point or vanishing
    // point dragged since makes it a custom grid.
    let def = g.definition();
    info["define"]["name"] = json!(s.preset_named(&def, &[&def.name]));
    Ok(info)
}

fn grid_define(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "perspective.grid.define";
    // Define Grid starts from the default grid when the stored one can't be read, and replaces that one.
    let doc = &s.doc()?.doc;
    let (old, replaces) = (PerspectiveGrid::effective(doc), PerspectiveGrid::unreadable(doc).is_some());
    let def: GridDefinition = old.definition().merged(p).map_err(|e| bad(C, e))?;
    let mut g = old.with_definition(&def).map_err(|e| bad(C, e))?;
    // The grid is the preset it was given or came from while it has that preset's fields.
    g.name = s.preset_named(&g.definition(), &[&def.name, &old.name]);
    if g != old || replaces {
        s.edit("Define Perspective Grid", |d, _| {
            store_grid(d, &g);
            Ok(())
        })?;
    }
    Ok(json!(g.definition()))
}

/// `perspective.grid.preset`: reset the grid to a preset fitted to the first artboard (shown;
/// the attached objects stay attached).
pub(crate) fn grid_preset(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "perspective.grid.preset";
    let name = match (super::recorded_text(p, "name", C)?, super::recorded_index(p, "kind", C)?) {
        (Some(n), _) => n.to_string(),
        (None, Some(k @ 1..=3)) => PerspectiveGrid::normal(k as u8, LETTER).name,
        _ => return Err(bad(C, "kind must be 1, 2 or 3, or give a preset `name` (see perspective.presets.list)")),
    };
    // A stored grid that can't be read gives no view options to keep, and the preset replaces it.
    let old = PerspectiveGrid::effective(&s.doc()?.doc);
    let ab = s.doc()?.doc.artboards.first().map(|a| a.rect).ok_or_else(|| EngineError::Other("no artboard".into()))?;
    let g = s.perspective_preset_grid(&name, ab).ok_or_else(|| bad(C, format!("no perspective grid preset named `{name}`")))?;
    // The objects stay attached and the view options stay as they were, and so does a plane held
    // by Automatic Plane Positioning while the new grid can hold it.
    let mut g = PerspectiveGrid {
        attached: old.attached,
        locked: old.locked,
        lock_station: old.lock_station,
        snap: old.snap,
        rulers: old.rulers,
        inferred: old.inferred,
        ..g
    };
    g.keep_positioning_valid();
    // When the document holds this grid already, apart from whether it shows and its active plane,
    // the preset only sets those two, without an undo step (as perspective.grid.show and
    // perspective.plane.set do).
    let view = PerspectiveGrid { visible: old.visible, plane: old.plane, inferred: old.inferred, ..g.clone() };
    if !grid_kept(&s.doc()?.doc, &view) {
        s.edit("Perspective Grid Preset", |d, _| {
            store_grid(d, &g);
            Ok(())
        })?;
    } else if (old.visible, old.plane, old.inferred) != (g.visible, g.plane, g.inferred) {
        silent(s, |cur| {
            cur.visible = g.visible;
            cur.plane = g.plane;
            cur.inferred = g.inferred;
        })?;
    }
    Ok(g.definition_json())
}

fn presets_list(s: &mut Session, _: &Value) -> Result<Value> {
    let rows: Vec<Value> = s
        .perspective_presets()
        .into_iter()
        .map(|d| {
            let mut v = json!(d);
            v["builtIn"] = json!(is_builtin(&d.name));
            v
        })
        .collect();
    Ok(json!({ "presets": rows }))
}

/// The fields that a new preset with the params `p` starts from: those of the active document's grid, or the
/// default ones without a document. A grid that can't be read is an error, unless `p` gives every field.
fn document_definition(s: &Session, p: &Value) -> Result<GridDefinition> {
    let Some(st) = s.active() else { return Ok(GridDefinition::default()) };
    let default = GridDefinition::default();
    let fields = json!(default);
    let given = |key: &String| key == "name" || p.get(key).is_some();
    match grid_of(&st.doc) {
        Ok(g) => Ok(g.definition()),
        Err(_) if fields.as_object().is_some_and(|fields| fields.keys().all(given)) => Ok(default),
        Err(e) => Err(e),
    }
}

fn presets_save(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "perspective.presets.save";
    let name = match super::recorded_text(p, "name", C)?.map(str::trim) {
        Some("") => return Err(bad(C, "`name` is empty")),
        Some(n) => n.to_string(),
        None => s.new_perspective_preset_name(),
    };
    if is_builtin(&name) {
        return Err(bad(C, format!("`{name}` is a built-in preset and can't change: save it under another name")));
    }
    let at = s.persp_saved_index(&name);
    let saved = at.and_then(|i| s.prefs.perspective_presets.get(i)).cloned();
    // A saved preset changes from its own fields unless `preset` says where to start.
    let base = match (super::recorded_text(p, "preset", C)?, &saved) {
        (Some(b), _) => {
            s.perspective_preset(b).ok_or_else(|| bad(C, format!("no perspective grid preset named `{b}` (see perspective.presets.list)")))?
        }
        (None, Some(old)) => old.clone(),
        (None, None) => document_definition(s, p)?,
    };
    let mut def = base.merged(p).map_err(|e| bad(C, e))?;
    def.name = match super::recorded_text(p, "newName", C)?.map(str::trim) {
        Some("") => return Err(bad(C, "`newName` is empty")),
        Some(n) if s.persp_preset_taken(n, at) => return Err(bad(C, format!("a preset named `{n}` exists"))),
        Some(n) => n.to_string(),
        None => saved.map_or(name, |old| old.name),
    };
    check_name(&def.name, C)?;
    let r = json!({ "name": def.name, "created": at.is_none(), "definition": def });
    match at.and_then(|i| s.prefs.perspective_presets.get_mut(i)) {
        Some(slot) => *slot = def,
        None => s.prefs.perspective_presets.push(def),
    }
    Ok(r)
}

fn presets_delete(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "perspective.presets.delete";
    let name = str_param(p, "name").ok_or_else(|| bad(C, "missing `name`"))?;
    if is_builtin(name) {
        return Err(bad(C, format!("`{name}` is a built-in preset and stays")));
    }
    let i = s.persp_saved_index(name).ok_or_else(|| bad(C, format!("no saved preset named `{name}`")))?;
    Ok(json!({ "deleted": s.prefs.perspective_presets.remove(i).name }))
}

fn presets_export(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "perspective.presets.export";
    let presets = match names_param(p, C)? {
        Some(names) => {
            let find = |n: &&str| s.perspective_preset(n).ok_or_else(|| bad(C, format!("no perspective grid preset named `{n}`")));
            names.iter().map(find).collect::<Result<Vec<_>>>()?
        }
        None => s.prefs.perspective_presets.clone(),
    };
    if presets.is_empty() {
        return Err(bad(C, "no saved presets to export (name built-in ones in `names`)"));
    }
    // A file an import would refuse is not written.
    let count = presets.len();
    if count > MAX_IMPORT {
        return Err(bad(C, format!("more than {MAX_IMPORT} presets: export some of them with `names`")));
    }
    for d in &presets {
        check_name(&d.name, C)?;
        d.validate().map_err(|e| bad(C, format!("`{}`: {e}", d.name)))?;
    }
    let presets = presets.iter().map(|d| json!(d)).collect();
    let text = serde_json::to_string_pretty(&PresetFile { format: PRESET_FORMAT.into(), presets }).map_err(|e| bad(C, e.to_string()))?;
    if text.len() > MAX_FILE_BYTES {
        return Err(too_large(C));
    }
    match super::text_or_null(p, "path", C)? {
        Some(path) => {
            fileio::write_data_file(s, path, text.as_bytes(), C)?;
            Ok(json!({"path": path, "count": count}))
        }
        None => Ok(json!({"data": text, "count": count})),
    }
}

/// The preset names `p` gives in `names`; `None` when it is left out or null.
fn names_param<'a>(p: &'a Value, cmd: &str) -> Result<Option<Vec<&'a str>>> {
    match p.get("names") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => {
            let names = v.as_array().and_then(|a| a.iter().map(Value::as_str).collect::<Option<Vec<_>>>());
            names.map(Some).ok_or_else(|| bad(cmd, "`names` must be an array of preset names"))
        }
    }
}

/// The name a file's preset `name` is saved under while that name is free. A built-in view comes
/// in as a saved copy without the brackets ("2P-Normal View"): the built-in one stays.
fn import_name(name: &str) -> &str {
    let name = name.trim().trim_start_matches('[').trim_end_matches(']').trim();
    if name.is_empty() { "Perspective Preset" } else { name }
}

/// Refuses a preset name longer than [`MAX_NAME_BYTES`].
fn check_name(name: &str, cmd: &str) -> Result<()> {
    if name.len() > MAX_NAME_BYTES {
        return Err(bad(cmd, format!("a preset's name is longer than {MAX_NAME_BYTES} bytes")));
    }
    Ok(())
}

fn too_large(cmd: &str) -> EngineError {
    bad(cmd, format!("the file is larger than {} MB", MAX_FILE_BYTES >> 20))
}

/// `base`, or `base` with a number when `taken` claims it ([`unique_name_from`]). The end of a long
/// `base` is left out to keep the numbered name within [`MAX_NAME_BYTES`].
fn free_name(base: &str, next: &mut HashMap<String, usize>, taken: impl Fn(&str) -> bool) -> String {
    if !taken(base) {
        return base.to_string();
    }
    let cut = base.get(..base.floor_char_boundary(MAX_NAME_BYTES - 8)).unwrap_or(base).trim_end();
    unique_name_from(cut, next, folded_name, |n| n == cut || taken(n))
}

/// The places of preset names, for looking up many: the first place of each name as it is and in any case.
#[derive(Default)]
struct NamePlaces {
    exact: HashMap<String, usize>,
    folded: HashMap<String, usize>,
}

impl NamePlaces {
    fn new<'a>(names: impl Iterator<Item = &'a str>) -> Self {
        let mut places = Self::default();
        for (at, name) in names.enumerate() {
            places.add(name, at);
        }
        places
    }

    fn add(&mut self, name: &str, at: usize) {
        self.exact.entry(name.to_string()).or_insert(at);
        self.folded.entry(folded_name(name)).or_insert(at);
    }

    /// The first place of `name`: an exact match first, then one in any case.
    fn find(&self, name: &str) -> Option<usize> {
        self.exact.get(name).copied().or_else(|| self.find_any_case(name))
    }

    fn find_any_case(&self, name: &str) -> Option<usize> {
        self.folded.get(&folded_name(name)).copied()
    }

    /// Whether a new saved preset can't have `name`: a built-in view or one of these has it in any case.
    fn taken(&self, name: &str) -> bool {
        is_builtin(name) || self.find_any_case(name).is_some()
    }
}

/// The presets of a file, `presets`, that `names` name, each once. A name finds the first preset
/// that has it exactly, else the first that has it in any case, else the first that has it without
/// a built-in view's brackets.
fn chosen(presets: &[GridDefinition], names: &[&str], cmd: &str) -> Result<Vec<GridDefinition>> {
    if names.is_empty() {
        return Err(bad(cmd, "`names` is empty"));
    }
    let written = NamePlaces::new(presets.iter().map(|q| q.name.trim()));
    let bare = NamePlaces::new(presets.iter().map(|q| import_name(&q.name)));
    let find = |n: &str| written.find(n).or_else(|| bare.find_any_case(import_name(n)));
    let mut at = vec![];
    for n in names {
        let i = find(n.trim()).filter(|_| !n.trim().is_empty());
        let i = i.ok_or_else(|| bad(cmd, format!("the file has no perspective grid preset named `{n}`")))?;
        if !at.contains(&i) {
            at.push(i);
        }
    }
    Ok(at.into_iter().filter_map(|i| presets.get(i).cloned()).collect())
}

/// Adds the presets a script run imported, those in `run` after the ones it started with (`start`),
/// to `current`, the saved presets, which the app may have changed while the run went on. A name
/// that was taken meanwhile gets a number.
pub(crate) fn merge_run_presets(start: &[GridDefinition], run: &[GridDefinition], current: &mut Vec<GridDefinition>) {
    let Some(added) = run.strip_prefix(start) else {
        *current = run.to_vec();
        return;
    };
    let mut places = NamePlaces::new(current.iter().map(|q| q.name.as_str()));
    let mut next = HashMap::new();
    for preset in added {
        let name = free_name(&preset.name, &mut next, |n| places.taken(n));
        places.add(&name, current.len());
        current.push(GridDefinition { name, ..preset.clone() });
    }
}

fn presets_import(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "perspective.presets.import";
    let bytes = match (str_param(p, "path"), str_param(p, "data"), str_param(p, "dataBase64")) {
        (Some(path), ..) => fileio::with_read_limit(MAX_FILE_BYTES, || fileio::read_file(path))
            .map_err(|e| if e.to_string() == fileio::READ_TOO_LARGE { too_large(C) } else { e })?,
        (None, Some(text), _) if text.len() > MAX_FILE_BYTES => return Err(too_large(C)),
        (None, Some(text), _) => text.as_bytes().to_vec(),
        (None, None, Some(b64)) if vectorcraft_format::base64_decoded_len(b64) > MAX_FILE_BYTES as u64 => return Err(too_large(C)),
        (None, None, Some(b64)) => vectorcraft_format::base64_decode(b64).ok_or_else(|| bad(C, "bad dataBase64"))?,
        _ => return Err(bad(C, "give `path`, `data` or `dataBase64`")),
    };
    let names = names_param(p, C)?;
    let file: PresetFile = serde_json::from_slice(&bytes).map_err(|e| bad(C, format!("not a perspective grid presets file: {e}")))?;
    if file.format != PRESET_FORMAT {
        return Err(bad(C, format!("not a perspective grid presets file (format `{}`)", file.format)));
    }
    if file.presets.len() > MAX_IMPORT {
        return Err(bad(C, format!("more than {MAX_IMPORT} presets")));
    }
    // Every preset is checked as Define Grid checks its fields before any is added.
    let base = GridDefinition::default();
    let check = |v: &Value| {
        if !v.is_object() {
            return Err(bad(C, "not a perspective grid presets file: a preset is not an object"));
        }
        check_name(v["name"].as_str().unwrap_or_default(), C)?;
        base.merged(v).map_err(|e| bad(C, format!("`{}`: {e}", v["name"].as_str().unwrap_or("?"))))
    };
    let mut presets = file.presets.iter().map(check).collect::<Result<Vec<_>>>()?;
    let replace = switch_or(p, "replace", false, C)?;
    if let Some(names) = names {
        presets = chosen(&presets, &names, C)?;
    }
    let saved = &mut s.prefs.perspective_presets;
    let mut places = NamePlaces::new(saved.iter().map(|q| q.name.as_str()));
    let mut imported = vec![];
    let mut next = HashMap::new();
    for mut preset in presets {
        let base = import_name(&preset.name).to_string();
        match places.find(&base).filter(|_| replace).and_then(|i| saved.get_mut(i)) {
            Some(slot) => {
                preset.name = slot.name.clone();
                imported.push(preset.name.clone());
                *slot = preset;
            }
            None => {
                preset.name = free_name(&base, &mut next, |n| places.taken(n));
                places.add(&preset.name, saved.len());
                imported.push(preset.name.clone());
                saved.push(preset);
            }
        }
    }
    Ok(json!({ "imported": imported }))
}

/// Toggle (or set, with `on`) a view option of the grid for the command `cmd`.
fn view_option(s: &mut Session, p: &Value, cmd: &str, field: fn(&mut PerspectiveGrid) -> &mut bool) -> Result<Value> {
    // A missing or null `on` toggles the option.
    let want = match p.get("on") {
        None | Some(Value::Null) => None,
        Some(_) => Some(switch_or(p, "on", false, cmd)?),
    };
    let mut g = silent(s, |g| {
        let f = field(g);
        *f = want.unwrap_or(!*f);
    })?;
    Ok(json!({ "on": *field(&mut g) }))
}

fn lock(s: &mut Session, p: &Value) -> Result<Value> {
    view_option(s, p, "perspective.grid.lock", |g| &mut g.locked)
}

fn lock_station(s: &mut Session, p: &Value) -> Result<Value> {
    view_option(s, p, "perspective.grid.lockStation", |g| &mut g.lock_station)
}

fn snap(s: &mut Session, p: &Value) -> Result<Value> {
    view_option(s, p, "perspective.grid.snap", |g| &mut g.snap)
}

fn rulers(s: &mut Session, p: &Value) -> Result<Value> {
    view_option(s, p, "perspective.grid.rulers", |g| &mut g.rulers)
}

/// Snap to Grid for a move of `ids` from page point `from` to `to` (unless `p` says `snap: false`):
/// the plane and depth of the first one and the plane-space correction that lands the edge of the
/// joint bounds of the objects on that plane, each measured at its own depth, nearer a gridline on it.
/// `g` is the grid of `doc`.
pub(crate) fn snap_fix(doc: &Document, g: &PerspectiveGrid, ids: &[NodeId], p: &Value, (from, to): (Point, Point)) -> Option<(Plane, f64, Vec2)> {
    if !bool_or(p, "snap", g.snap) {
        return None;
    }
    let (plane, depth, b) = g.plane_bounds(doc, ids)?;
    let dv = g.plane_delta(plane, depth, from, to)?;
    Some((plane, depth, g.snap_offset(b, dv) - dv))
}

fn widget_options(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "perspective.widget.options";
    let mut o = s.prefs.perspective_widget;
    if let Some(v) = p.get("show") {
        o.show = v.as_bool().ok_or_else(|| bad(C, "show must be true or false"))?;
    }
    if let Some(v) = p.get("position") {
        o.position =
            v.as_str().and_then(WidgetCorner::parse).ok_or_else(|| bad(C, "position must be topLeft, topRight, bottomLeft or bottomRight"))?;
    }
    if let Some(v) = p.get("anchorPoint") {
        o.anchor_point = v.as_bool().ok_or_else(|| bad(C, "anchorPoint must be true or false"))?;
    }
    if let Some(v) = p.get("gridlineIntersection") {
        o.gridline_intersection = v.as_bool().ok_or_else(|| bad(C, "gridlineIntersection must be true or false"))?;
    }
    s.prefs.perspective_widget = o;
    Ok(json!(o))
}

/// What `perspective.plane.infer` reports for `g`.
fn infer_info(g: &PerspectiveGrid, source: Option<InferSource>) -> Value {
    let active = g.inferred.is_some() && g.plane != Plane::None;
    let mut v = json!({ "active": active, "plane": g.plane.id(), "offset": g.offset(g.plane) });
    if let Some(at) = g.inferred.filter(|_| active) {
        v["point"] = json!(at);
    }
    if let Some(source) = source {
        v["source"] = json!(source.id());
    }
    v
}

fn plane_infer(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "perspective.plane.infer";
    let clear = switch_or(p, "clear", false, C)?;
    let at = match p.get("at") {
        None | Some(Value::Null) => None,
        Some(v) => Some(finite_numbers(v).map(|[x, y]| Point::new(x, y)).ok_or_else(|| bad(C, "`at` must be [x, y]"))?),
    };
    let tol = number_or(p, "tolerance", HIT_PX, C)?;
    if !(tol.is_finite() && (0.0..=MAX_DEPTH).contains(&tol)) {
        return Err(bad(C, "tolerance must be 0 or more"));
    }
    if clear && at.is_some() {
        return Err(bad(C, "give `at` or `clear`, not both"));
    }
    let preferred = s.prefs.perspective_widget.targets();
    let targets = PlaneTargets {
        anchors: switch_or(p, "anchorPoint", preferred.anchors, C)?,
        gridlines: switch_or(p, "gridlineIntersection", preferred.gridlines, C)?,
    };
    // The options are preferences, which a replay can find changed.
    if at.is_some() && s.notes_preferences() {
        s.note_journal("anchorPoint", targets.anchors.into());
        s.note_journal("gridlineIntersection", targets.gridlines.into());
    }
    let doc = &s.doc()?.doc;
    if let Some(cause) = PerspectiveGrid::unreadable(doc) {
        return Err(EngineError::Other(cause));
    }
    let g = PerspectiveGrid::current(doc);
    let mut source = None;
    let next = match at {
        _ if clear => None,
        None => g.inferred,
        Some(at) => {
            if !g.visible {
                return Err(EngineError::Other("the perspective grid is hidden".into()));
            }
            if g.plane == Plane::None {
                return Err(EngineError::Other("no active perspective plane".into()));
            }
            if !targets.any() {
                return Err(EngineError::Other(
                    "Automatic Plane Positioning is off: turn on anchorPoint or gridlineIntersection (perspective.widget.options)".into(),
                ));
            }
            match g.infer_at(doc, at, tol, targets) {
                Some((found, point)) => {
                    source = Some(found);
                    Some(point)
                }
                None => g.inferred,
            }
        }
    };
    // A plane through the point stays in front of the viewer.
    if next != g.inferred && next.is_some() {
        PerspectiveGrid { inferred: next, ..g.clone() }.validate().map_err(|e| bad(C, e))?;
    }
    // A point found while a panel's preview is open starts a new hold, even at the point already
    // held: keeping the preview leaves it held. A canvas drag is set aside while this runs
    // ([`Session::outside_interaction`]) and draws its object when it is committed, after the
    // inference, so that commit still ends the hold.
    if source.is_some()
        && let Some(it) = &mut s.doc_mut()?.interaction
    {
        it.plane_placed = None;
    }
    if next == g.inferred {
        return Ok(infer_info(&g, source));
    }
    let g = silent(s, |g| g.inferred = next)?;
    Ok(infer_info(&g, source))
}

/// An object was drawn on, or attached to, `plane`: when Automatic Plane Positioning holds that
/// plane, it goes back to its place as view state, not an undo step (a plane it doesn't hold
/// leaves it as it is). In a drag that happens once the drag is committed
/// ([`Session::commit_interaction`]), so the plane stays put while the object is drawn.
pub(crate) fn plane_positioning_used(s: &mut Session, plane: Plane) -> Result<()> {
    let st = s.doc_mut()?;
    let g = grid_of(&st.doc)?;
    if g.inferred.is_none() || g.plane != plane {
        return Ok(());
    }
    if let Some(it) = &mut st.interaction {
        it.plane_placed = g.inferred;
        return Ok(());
    }
    silent(s, |g| g.inferred = None)?;
    Ok(())
}

impl Session {
    /// The control of the shown Plane Switching Widget at `p`.
    pub(crate) fn plane_widget_hit(&self, p: Point, view: crate::ViewInfo) -> Option<WidgetHit> {
        let w = self.prefs.perspective_widget;
        let st = self.active().filter(|_| w.show)?;
        let g = PerspectiveGrid::current(&st.doc);
        if !g.visible {
            return None;
        }
        let place = WidgetPlace { screen: view.screen.as_ref(), corner: w.position };
        g.widget_hit_at(&st.doc, 1.0 / view.zoom.max(1e-9), place, p)
    }

    /// The Plane Switching Widget's part of a pointer event: a press on it picks the plane, and a
    /// press on its Hide Grid button hides the grid (the drag and release go nowhere); None when
    /// the event isn't the widget's.
    pub(crate) fn plane_widget_pointer(&mut self, ev: &PointerEvent, view: crate::ViewInfo) -> Option<Result<Vec<crate::UiRequest>>> {
        match ev.kind {
            PointerKind::Down => {
                // A press on the widget whose release never came is over.
                self.plane_widget_press = false;
                let hit = self.plane_widget_hit(ev.pos, view)?;
                // The tool sees neither this press nor its release.
                let released = self.release_lost_press(view);
                self.tool_press_elsewhere();
                self.pointer_held = true;
                self.plane_widget_press = true;
                let r = match hit {
                    WidgetHit::Plane(plane) => self.execute("perspective.plane.set", &json!({ "plane": plane.id() })),
                    WidgetHit::HideGrid => self.execute("perspective.grid.show", &json!({ "visible": false })),
                };
                Some(r.and(released))
            }
            PointerKind::Drag if self.plane_widget_press => Some(Ok(vec![])),
            PointerKind::Up if std::mem::take(&mut self.plane_widget_press) => Some(Ok(vec![])),
            _ => None,
        }
    }

    /// The plane digit key `key` picks while the grid is shown: 1 left, 2 horizontal (ground),
    /// 3 right, 4 none.
    pub(crate) fn plane_key(&self, key: ToolKey) -> Option<Plane> {
        let plane = match key {
            ToolKey::Digit(1) => Plane::Left,
            ToolKey::Digit(2) => Plane::Ground,
            ToolKey::Digit(3) => Plane::Right,
            ToolKey::Digit(4) => Plane::None,
            _ => return None,
        };
        PerspectiveGrid::current(&self.active()?.doc).visible.then_some(plane)
    }
}
