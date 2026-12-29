//! Copy, paste and reuse Repeater geometry without replacing the repeated artwork.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use vectorcraft_doc::repeater::RepeaterGrid;
use vectorcraft_doc::{NodeId, NodeKind, RepeatKind};

use super::super::{CommandSpec, Result, Session, bad, cmd, has_doc, str_param};
use super::sources::{read, target};
use super::{
    FIRST_CHOICE, boundary_distortion, first_choice, fit_hex_cell, last, layouts_valid, replacing, sample_backdrop, saved_region,
    validate_containing, validate_template_sources,
};

const COPY: &str = "object.repeater.geometry.copy";
const PASTE: &str = "object.repeater.geometry.paste";
const SAVE: &str = "object.repeater.geometry.save";
const LIST: &str = "object.repeater.geometry.list";
const APPLY: &str = "object.repeater.geometry.apply";
const FORMAT: &str = "vectorcraft.repeater.geometry";

pub(super) fn specs() -> [CommandSpec; 5] {
    [
        cmd!(
            query "object.repeater.geometry.copy",
            "Copy Repeater Geometry",
            [],
            None,
            "{id?: Repeater} copy its geometry into the session clipboard; refused from outside a script, or a plug-in that calls commands, while it runs → {format, geometry}",
            has_doc,
            copy
        ),
        cmd!(
            "object.repeater.geometry.paste",
            "Paste Repeater Geometry",
            [],
            None,
            "{id?: Repeater, data?: {format, geometry} (otherwise the session clipboard), resizeChangesCountDefault?: bool (as object.repeater.options's)} apply copied geometry in one undo step; no undo step when nothing changes → {changed}",
            has_doc,
            paste
        ),
        cmd!(
            "object.repeater.geometry.save",
            "Save Repeater Geometry",
            [],
            None,
            "{id?: Repeater, name, scope?: style|preset (style by default)} save its geometry as a reusable style in the drawing or a preset in preferences; a command.batch that fails takes back either one → {name}",
            has_doc,
            save
        ),
        cmd!(
            query "object.repeater.geometry.list",
            "List Repeater Geometry",
            [],
            None,
            "{scope?: style|preset} → {names: [name…]} for stored geometry styles or presets",
            has_doc,
            list
        ),
        cmd!(
            "object.repeater.geometry.apply",
            "Apply Repeater Geometry",
            [],
            None,
            "{id?: Repeater, name?: saved geometry name, scope?: style|preset, data?: {format, geometry} (recorded geometry, overrides name lookup), resizeChangesCountDefault?: bool (as object.repeater.options's)} apply a saved geometry in one undo step; no undo step when nothing changes → {changed}",
            has_doc,
            apply
        ),
    ]
}

#[derive(Clone, Copy)]
enum Store {
    Style,
    Preset,
}

impl Store {
    fn param(params: &Value, command: &str) -> Result<Self> {
        match params.get("scope") {
            None => Ok(Self::Style),
            Some(Value::String(scope)) if scope == "style" => Ok(Self::Style),
            Some(Value::String(scope)) if scope == "preset" => Ok(Self::Preset),
            _ => Err(bad(command, "scope must be style or preset")),
        }
    }

    fn entries(self, session: &Session) -> Result<&BTreeMap<String, RepeaterGrid>> {
        match self {
            Self::Style => Ok(&session.doc()?.doc.repeater_styles),
            Self::Preset => Ok(&session.prefs.repeater_presets),
        }
    }
}

fn name<'a>(params: &'a Value, command: &str) -> Result<&'a str> {
    str_param(params, "name").map(str::trim).filter(|name| !name.is_empty()).ok_or_else(|| bad(command, "name must be a nonempty string"))
}

fn current(s: &Session, id: NodeId, command: &str) -> Result<RepeaterGrid> {
    match read(&s.doc()?.doc, id, command)?.kind {
        RepeatKind::Repeater(geometry) => Ok(copied(*geometry)),
        _ => Err(bad(command, "the Repeater no longer exists")),
    }
}

/// `geometry` as Copy Repeater Geometry copies it: without the turn of the Repeater's guide art,
/// its backdrop sample and its boundary's distortion and region, which come from its own art.
pub(super) fn copied(mut geometry: RepeaterGrid) -> RepeaterGrid {
    geometry.guide_art_angle = 0.0;
    geometry.backdrop.sample = None;
    geometry.boundary_distortion = None;
    geometry.boundary_region = None;
    geometry
}

/// The geometry packet that Copy Repeater Geometry returns and `data` takes.
pub(super) fn geometry_packet(geometry: &RepeaterGrid) -> Value {
    json!({ "format": FORMAT, "geometry": geometry })
}

fn copy(s: &mut Session, params: &Value) -> Result<Value> {
    let geometry = current(s, target(s, params, COPY)?, COPY)?;
    let packet = geometry_packet(&geometry);
    s.repeater_geometry_clipboard = Some(Box::new(geometry));
    Ok(packet)
}

fn paste(s: &mut Session, params: &Value) -> Result<Value> {
    let geometry = match params.get("data") {
        Some(packet) => packet_geometry(packet, PASTE)?,
        None => s.repeater_geometry_clipboard.as_deref().cloned().ok_or_else(|| bad(PASTE, "copy Repeater geometry first"))?,
    };
    apply_geometry(s, params, geometry, PASTE)
}

impl Session {
    /// Whether Copy Repeater Geometry has put geometry in the session clipboard for Paste Repeater Geometry.
    pub fn has_repeater_geometry(&self) -> bool {
        self.repeater_geometry_clipboard.is_some()
    }
}

/// Check the copied geometry format and deserialize its geometry as a Repeater grid.
pub(super) fn packet_geometry(packet: &Value, command: &str) -> Result<RepeaterGrid> {
    if packet["format"] != FORMAT {
        return Err(bad(command, "data must contain copied Repeater geometry"));
    }
    serde_json::from_value(packet["geometry"].clone()).map_err(|_| bad(command, "invalid Repeater geometry"))
}

fn apply_geometry(s: &mut Session, params: &Value, geometry: RepeaterGrid, command: &str) -> Result<Value> {
    let packet = geometry_packet(&geometry);
    let result = set_geometry(s, target(s, params, command)?, geometry, params, command)?;
    if params.get("data").is_none() {
        s.note_journal("data", packet);
    }
    Ok(result)
}

fn save(s: &mut Session, params: &Value) -> Result<Value> {
    let name = name(params, SAVE)?.to_owned();
    let geometry = current(s, target(s, params, SAVE)?, SAVE)?;
    let store = Store::param(params, SAVE)?;
    if store.entries(s)?.get(&name) != Some(&geometry) {
        match store {
            Store::Preset => {
                s.prefs.repeater_presets.insert(name.clone(), geometry);
            }
            Store::Style => {
                s.edit("Save Repeater Geometry Style", |doc, _| {
                    doc.repeater_styles.insert(name.clone(), geometry);
                    Ok(())
                })?;
            }
        }
    }
    Ok(json!({ "name": name }))
}

fn list(s: &mut Session, params: &Value) -> Result<Value> {
    let names: Vec<_> = Store::param(params, LIST)?.entries(s)?.keys().collect();
    Ok(json!({ "names": names }))
}

fn apply(s: &mut Session, params: &Value) -> Result<Value> {
    let geometry = match params.get("data") {
        Some(packet) => packet_geometry(packet, APPLY)?,
        None => {
            let name = name(params, APPLY)?;
            Store::param(params, APPLY)?.entries(s)?.get(name).cloned().ok_or_else(|| bad(APPLY, "no geometry with that name"))?
        }
    };
    apply_geometry(s, params, geometry, APPLY)
}

fn set_geometry(s: &mut Session, id: NodeId, mut geometry: RepeaterGrid, params: &Value, command: &str) -> Result<Value> {
    let first = first_choice(s, params, command)?;
    let doc = &s.doc()?.doc;
    if !doc.is_editable(id) {
        return Err(bad(command, "the Repeater is hidden or locked"));
    }
    let mut spec = read(doc, id, command)?;
    let RepeatKind::Repeater(target) = &spec.kind else { return Err(bad(command, "the Repeater no longer exists")) };
    // Geometry replacement leaves the target's source artwork in its current orientation.
    geometry.guide_art_angle = target.guide_art_angle;
    // Geometry copied from a Repeater without a Resize Changes Copy Count option leaves the target's as it is.
    geometry.resize_changes_count = geometry.resize_changes_count.or(target.resize_changes_count);
    let undecided = geometry.resize_changes_count.is_none();
    fit_hex_cell(&spec, &mut geometry, doc, command)?;
    // A boundary without live effects keeps the distortion the target stored, as a refresh does.
    geometry.boundary_distortion = spec.boundary().and_then(|boundary| boundary_distortion(boundary)).or_else(|| target.boundary_distortion.clone());
    geometry.boundary_region = target.boundary_region.clone().or_else(|| saved_region(doc, spec.boundary(), target));
    geometry.backdrop.sample = match spec.boundary().filter(|_| geometry.needs_backdrop()) {
        Some(boundary) => sample_backdrop(doc, boundary)?.map(std::sync::Arc::new),
        None => None,
    };
    let kind = RepeatKind::Repeater(Box::new(geometry));
    let changed = spec.kind != kind;
    spec.kind = kind;
    validate_template_sources(&spec, doc, command)?;
    if !changed {
        return Ok(json!({ "changed": false }));
    }
    let noted = first.filter(|_| undecided);
    if let RepeatKind::Repeater(geometry) = &mut spec.kind
        && undecided
    {
        geometry.resize_changes_count = first;
    }
    let staged = replacing(doc, id, &spec);
    validate_containing(doc, &staged, &[id], command)?;
    if !layouts_valid(&staged, &[id]) {
        return Err(bad(command, "the geometry exceeds the Repeater layout limits"));
    }
    if let Some(on) = noted {
        s.note_journal(FIRST_CHOICE, json!(on));
    }
    let changed = s.edit("Set Repeater Geometry", |doc, _| {
        let node = doc.node_mut(id).ok_or_else(|| bad(command, "the Repeater no longer exists"))?;
        node.kind = NodeKind::Repeat(spec);
        Ok(json!({ "changed": true }))
    })?;
    last::remember(s, last::of(s, &[id]));
    Ok(changed)
}
