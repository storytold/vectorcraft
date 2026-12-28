//! Tool plug-ins: a plug-in of kind `tool` is a tool in the toolbar. The host hands it each press,
//! drag, release and step key made on the canvas while the tool is chosen, and it answers with
//! guides to show and, when its manifest lists `doc.write`, with the objects to add or change or a
//! transform of the selection.
//!
//! A tool never runs a host command. What it returns is what a filter returns
//! ([`crate::objects`]): new paths, and changes to the ones it was given. The host previews the
//! objects while the button is held and keeps the ones of the release as one undo step. It does the
//! same with a [`Transform`], which it applies to the whole selection as the built-in transform
//! tools do, groups and objects a tool is not given included.
//!
//! A plug-in still keeps nothing between runs: each event runs a fresh instance. The host keeps the
//! tool's `state` (at most [`MAX_STATE`] bytes of JSON) and hands it back with the next event. It
//! runs a tool only for an event, never to draw a frame. A run gets a small budget of its own
//! ([`limits`]), since the user waits for each answer. These limits are the host's own choice.
//!
//! A tool whose manifest lists `ui.hover` also gets the pointer while no button is held
//! ([`EventKind::Hover`]), with a smaller budget still ([`hover_limits`]). It answers those events
//! with guides and state only.

use std::collections::HashSet;
use std::sync::Arc;

use craft_geom::{Affine, Point};
use serde_json::{Map, Value, json};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind, Selection};

use crate::generate::strict;
use crate::objects::{MAX_COORD, OutObject, check_point, declined, decode_value, out_err, printable};
use crate::permissions::{Permission, TRANSFORM_API};
use crate::{Error, Kind, Limits, Plugin, Result};

mod selected;

pub use selected::{MAX_SELECTION_ANCHORS, MAX_SELECTION_OBJECTS, SelectedArt};

/// The toolbar groups a tool may join, each by the id of its first tool. The groups of the
/// selection, artboard, hand and zoom tools are not among them.
pub const GROUPS: &[&str] = &[
    "pen",
    "curvature",
    "type",
    "lineSegment",
    "rectangle",
    "circle",
    "paintbrush",
    "shaper",
    "eraser",
    "rotate",
    "scale",
    "width",
    "freeTransform",
    "shapeBuilder",
    "perspectiveGrid",
    "mesh",
    "gradient",
    "eyedropper",
    "blend",
    "dimension",
    "symbolSprayer",
    "columnGraph",
];

/// The icons a tool may have, from the app's icon set; the first is a tool's that names none.
pub const ICONS: &[&str] = &[
    "wrench", "brush", "circle", "compass", "diamond", "droplet", "flag", "flame", "gauge", "grid", "network", "pencil", "pentagon", "ruler", "scan",
    "sparkles", "spline", "square", "stamp", "star", "target", "triangle", "wand", "zigzag",
];

/// The pointers a tool may show; the first is a tool's that names none.
pub const CURSORS: &[&str] = &["crosshair", "arrow", "pen", "move"];

/// Instructions one event may use, besides [`FUEL_PER_BYTE`] for each byte of input: the module's
/// start function, `vc_alloc` and `vc_run` share them.
pub const FUEL: u64 = 20_000_000;

/// Instructions one event may use for each byte of its input.
pub const FUEL_PER_BYTE: u64 = 200;

/// Wall-clock budget of one event, in milliseconds.
pub const WALL_TIME_MS: u64 = 200;

/// Instructions one hover event may use, instead of [`FUEL`]; [`FUEL_PER_BYTE`] comes on top.
pub const HOVER_FUEL: u64 = 5_000_000;

/// Wall-clock budget of one hover event, in milliseconds, instead of [`WALL_TIME_MS`].
pub const HOVER_WALL_TIME_MS: u64 = 50;

/// Cap on a tool's linear memory, in bytes.
pub const MAX_MEMORY: usize = 64 << 20;

/// Largest answer to one event, in bytes of JSON.
pub const MAX_OUTPUT: usize = 1 << 20;

/// Largest state a tool keeps between its events, in bytes of JSON.
pub const MAX_STATE: usize = 64 << 10;

/// Largest parameters a tool keeps as its options, in bytes of JSON.
pub const MAX_PARAMS_BYTES: usize = 64 << 10;

/// How many times the selection tolerance an object's box, or an anchor of the selection, may be
/// from the press or the pointer and still be given to the tool.
pub const REACH: f64 = 8.0;

/// The smallest determinant, up to its sign, of a [`Transform`]'s matrix: one below it flattens the
/// art, which no later transform brings back.
const MIN_DETERMINANT: f64 = 1e-12;

/// Most objects near the pointer one event is given.
pub const MAX_INPUT_OBJECTS: usize = 64;

/// Most bytes of JSON those objects take together; one that doesn't fit is left out.
pub const MAX_INPUT_OBJECT_BYTES: usize = 64 << 10;

/// Most objects of one event written only to be left out as too large. The ones under them are left
/// out unwritten, so that a crowded place doesn't hold up the pointer.
const MAX_TOO_LARGE_OBJECTS: usize = 16;

/// The fewest bytes an anchor point takes in an object's JSON: an object with more anchors than
/// fit at this size is left out without being written.
const MIN_ANCHOR_BYTES: usize = 8;

/// Most objects one answer holds.
pub const MAX_OUTPUT_OBJECTS: usize = 1_000;

/// Most guides one answer shows.
pub const MAX_GUIDES: usize = 256;

/// Most points the guides of one answer have together.
pub const MAX_GUIDE_POINTS: usize = 10_000;

/// Failed gestures and hover events in a row after which a tool isn't run again until it is chosen
/// again.
pub const MAX_FAILURES: u32 = 3;

/// The keys a tool's output may have.
const OUTPUT_KEYS: &[&str] = &["objects", "transform", "guides", "state", "error"];

/// The keys a [`Transform`] may have.
const TRANSFORM_KEYS: &[&str] = &["matrix", "copy"];

/// The keys an object of a tool's output may have: the ones an object it is given has, `bounds`,
/// `selected` (which change nothing) included, and the ones only an output has.
const OBJECT_KEYS: &[&str] =
    &["id", "type", "name", "path", "fillRule", "fills", "strokes", "effects", "opacity", "guide", "locked", "bounds", "selected"];

/// The keys a guide may have.
const GUIDE_KEYS: &[&str] = &["points", "closed", "dashed"];

/// What happened on the canvas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventKind {
    /// The button was pressed.
    Down,
    /// The pointer moved with the button held, or a modifier key changed.
    Drag,
    /// The button was released: the objects of the answer are kept.
    Up,
    /// An arrow key was pressed with the button held ([`Gesture::steps`]).
    Key,
    /// A double click, after the press and the release of its second click: the objects of the
    /// answer are kept.
    DoubleClick,
    /// The pointer moved with no button held, or a modifier key or the view changed under it: only
    /// for a tool with the permission `ui.hover`.
    Hover,
    /// After a [`Hover`](EventKind::Hover), the pointer left the canvas or moved over it with a popup open.
    /// Carries the last hover's position, modifiers and tolerance.
    HoverEnd,
}

impl EventKind {
    /// Whether it comes with no button held: it is part of no gesture, and its answer has no
    /// objects.
    pub fn hovers(self) -> bool {
        matches!(self, EventKind::Hover | EventKind::HoverEnd)
    }

    /// Its name in the input's `event.type`.
    pub fn name(self) -> &'static str {
        match self {
            EventKind::Down => "down",
            EventKind::Drag => "drag",
            EventKind::Up => "up",
            EventKind::Key => "key",
            EventKind::DoubleClick => "doubleClick",
            EventKind::Hover => "hover",
            EventKind::HoverEnd => "hoverEnd",
        }
    }
}

/// The gesture an event is part of, as it is now, or the pointer of a hover event. Positions are in
/// document points, y down.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gesture {
    pub kind: EventKind,
    /// Where the button was pressed; for a hover event [`Gesture::pos`].
    pub press: Point,
    /// Where the pointer is.
    pub pos: Point,
    pub shift: bool,
    /// Alt, or Option on macOS.
    pub alt: bool,
    /// Ctrl, or Command on macOS.
    pub cmd: bool,
    /// The pen's pressure, 0 to 1 (1 for a mouse).
    pub pressure: f64,
    /// Arrow keys pressed since the press: right less left, and up less down.
    pub steps: [i32; 2],
    /// How near the pointer counts as on something, in document points: the selection tolerance
    /// at the current zoom.
    pub tolerance: f64,
    /// Whether the pointer has moved past the tolerance since the press.
    pub moved: bool,
}

impl Gesture {
    /// The input's `event`. A hover event has no `press`, `pressure`, `steps` and `moved`.
    pub fn to_json(&self) -> Value {
        let modifiers = json!({"shift": self.shift, "alt": self.alt, "cmd": self.cmd});
        if self.kind.hovers() {
            return json!({"type": self.kind.name(), "pos": [self.pos.x, self.pos.y], "modifiers": modifiers, "tolerance": self.tolerance});
        }
        json!({
            "type": self.kind.name(),
            "press": [self.press.x, self.press.y],
            "pos": [self.pos.x, self.pos.y],
            "modifiers": modifiers,
            "pressure": self.pressure,
            "steps": self.steps,
            "tolerance": self.tolerance,
            "moved": self.moved,
        })
    }
}

/// What a tool is given with an event.
pub struct Given<'a> {
    pub gesture: Gesture,
    /// What it kept at its last event (`null` before it keeps anything).
    pub state: &'a Value,
    /// Its parameters ([`resolve`]d).
    pub params: &'a Map<String, Value>,
    /// The document as it was at the press (for a hover event, as it is) and the objects near the
    /// pointer in paint order, which a tool with `doc.read` is given.
    pub objects: Option<(&'a Document, &'a [NodeId])>,
    /// The document's selection at that time, whose picked anchors and segments the objects come
    /// with.
    pub selection: Option<&'a Selection>,
    /// The selection as a whole at that time, which a tool with `doc.read` is given at API level
    /// [`TRANSFORM_API`].
    pub selected: Option<&'a SelectedArt>,
}

/// What a tool does to the whole selection as it was at the press.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transform {
    /// The affine map from the selection at the press to its new position, in document points with y down.
    pub matrix: Affine,
    /// Transform a copy and leave the selected objects as they are.
    pub copy: bool,
}

impl Transform {
    /// Whether it only slants the art along one line. The built-in tools keep the angle of the
    /// bounding box in such a transform and turn the box with the art in any other.
    pub fn shears(&self) -> bool {
        let near = |a: f64, b: f64| (a - b).abs() <= 1e-9;
        let [a, b, c, d, ..] = self.matrix.as_coeffs();
        let turns = near(a, d) && near(b, -c);
        near(a + d, 2.0) && near(a * d - b * c, 1.0) && !turns
    }
}

/// One line a tool shows on the canvas until its next answer or the end of its gesture.
#[derive(Clone, Debug, PartialEq)]
pub struct Guide {
    /// At least two points.
    pub points: Vec<Point>,
    pub closed: bool,
    pub dashed: bool,
}

/// What a tool answered, checked.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Answer {
    /// The objects to add or change, as the tool wrote them: JSON that [`decode_objects`]
    /// takes.
    pub objects: Vec<Value>,
    /// The ids of the objects among them that were in the document.
    pub ids: Vec<NodeId>,
    /// What to do to the selection. A transform requires an empty object list.
    pub transform: Option<Transform>,
    pub guides: Vec<Guide>,
    /// What it keeps until its next event: `None` keeps what it kept, `Some(null)` forgets it.
    pub state: Option<Value>,
    /// The ids of the objects the event's input held.
    pub handed: Vec<NodeId>,
}

/// The installed tool with plug-in id `id`. A plug-in of another kind, and one that isn't
/// installed, are errors that say so.
pub fn named(id: &str) -> Result<Arc<Plugin>> {
    let plugin = crate::registry::get(id).ok_or_else(|| Error::NotFound(id.into()))?;
    match plugin.manifest().kind {
        Kind::Tool => Ok(plugin),
        _ => Err(not_tool(plugin.manifest())),
    }
}

/// The error of plug-in `m`, which is not a tool, asked to act as one.
fn not_tool(m: &crate::Manifest) -> Error {
    Error::Params(format!("`{}` is a plug-in of kind `{}`, not a tool", m.id, m.kind.name()))
}

/// What each event of a tool may use, of the host's `limits`: never more than they give.
pub(crate) fn limits(limits: &Limits) -> Limits {
    Limits {
        max_memory_bytes: limits.max_memory_bytes.min(MAX_MEMORY),
        max_output_bytes: limits.max_output_bytes.min(MAX_OUTPUT),
        fuel_base: limits.fuel_base.min(FUEL),
        fuel_per_byte: limits.fuel_per_byte.min(FUEL_PER_BYTE),
        wall_time_ms: limits.wall_time_ms.min(WALL_TIME_MS),
        ..limits.clone()
    }
}

/// What each hover event of a tool may use, of the tool's `limits`: never more than they give.
fn hover_limits(limits: &Limits) -> Limits {
    Limits { fuel_base: limits.fuel_base.min(HOVER_FUEL), wall_time_ms: limits.wall_time_ms.min(HOVER_WALL_TIME_MS), ..limits.clone() }
}

/// The options of tool `plugin` with `params` set over the `saved` ones: `params` is checked
/// strictly (a name the manifest doesn't declare, `null`, a value of the wrong type and a number
/// outside its range are errors), the saved values it still declares fill in the rest, brought into range,
/// and the others take their defaults.
pub fn resolve(plugin: &Plugin, saved: &Map<String, Value>, params: &Value) -> Result<Map<String, Value>> {
    let m = plugin.manifest();
    if m.kind != Kind::Tool {
        return Err(not_tool(m));
    }
    let Value::Object(given) = params else { return Err(Error::Params("plug-in parameters must be a JSON object".into())) };
    strict(m, given)?;
    if let Some((k, _)) = given.iter().find(|(_, v)| v.is_null()) {
        return Err(Error::Params(format!("`{k}` must have a value; leave it out to keep the one it has")));
    }
    let mut merged: Map<String, Value> =
        saved.iter().filter(|(k, _)| m.params.iter().any(|(name, _)| name == *k)).map(|(k, v)| (k.clone(), v.clone())).collect();
    merged.extend(given.iter().map(|(k, v)| (k.clone(), v.clone())));
    let resolved = m.resolve_params(&Value::Object(merged))?;
    if serde_json::to_vec(&resolved).map_or(usize::MAX, |b| b.len()) > MAX_PARAMS_BYTES {
        return Err(Error::Params(format!("the parameters are larger than the {MAX_PARAMS_BYTES} bytes a tool keeps")));
    }
    Ok(resolved)
}

/// Runs tool `plugin` on the event `given` describes → its answer, checked: objects or a transform
/// only with `doc.write`, objects in the form and range a filter's are. A hover event needs
/// `ui.hover`, runs within [`hover_limits`] and is answered with neither.
pub fn run(plugin: &Plugin, given: &Given) -> Result<Answer> {
    let m = plugin.manifest();
    if m.kind != Kind::Tool {
        return Err(not_tool(m));
    }
    let permissions = m.permissions();
    let hovers = given.gesture.kind.hovers();
    if hovers && !permissions.contains(&Permission::UiHover) {
        return Err(Error::Params(format!("`{}` doesn't have the permission `ui.hover`", m.id)));
    }
    let mut params = Value::Object(given.params.clone());
    params["_context"] = json!({"mode": "tool"});
    let params = serde_json::to_vec(&params).map_err(|e| Error::Params(e.to_string()))?;
    let reads = permissions.contains(&Permission::DocRead);
    let selected = given.selected.filter(|_| reads && m.api >= TRANSFORM_API);
    let (input, handed) = input(given, given.objects.filter(|_| reads), selected)?;
    let output = if hovers { plugin.run_limited(&input, &params, &hover_limits(plugin.limits())) } else { plugin.run(&input, &params) };
    let answer = Answer { handed, ..decode(&output?)? };
    check_edits(&answer, m.api, hovers, permissions.contains(&Permission::DocWrite))?;
    Ok(answer)
}

/// Refuses the objects or the transform of `answer` when the event has no button held (`hovers`) or
/// the plug-in may not change the document (`writes`), and a transform below [`TRANSFORM_API`].
fn check_edits(answer: &Answer, api: u32, hovers: bool, writes: bool) -> Result<()> {
    let key = match (answer.objects.is_empty(), answer.transform) {
        (false, _) => "objects",
        (true, Some(_)) => "transform",
        (true, None) => return Ok(()),
    };
    if hovers {
        return Err(Error::Output(format!("the tool returned `{key}` with no button held; a hover event takes `guides` and `state`")));
    }
    if !writes {
        return Err(Error::Output(format!("the tool returned `{key}` without the permission `doc.write`")));
    }
    if answer.transform.is_some() && api < TRANSFORM_API {
        return Err(Error::Output(format!("`transform` needs plug-in API level {TRANSFORM_API}: give `api` {TRANSFORM_API}")));
    }
    Ok(())
}

/// The input of an event, `{"event", "state"}`, and the ids of the objects in it. With `objects` it
/// also has `objects`, the topmost of them that fit [`MAX_INPUT_OBJECTS`] and
/// [`MAX_INPUT_OBJECT_BYTES`] in paint order, and `objectsOmitted`, true when any was left out.
/// Picked anchors and segments never keep an object out: when they would, no object has any and the
/// input has `selectedOmitted`. With `selected` it has `selection` ([`SelectedArt`]), whose ids
/// aren't among the ones returned: the tool can't change those objects one by one.
fn input(given: &Given, objects: Option<(&Document, &[NodeId])>, selected: Option<&SelectedArt>) -> Result<(Vec<u8>, Vec<NodeId>)> {
    let mut input = json!({"event": given.gesture.to_json(), "state": given.state});
    if let Some(selected) = selected {
        input["selection"] = selected.to_json(&given.gesture);
    }
    let mut handed: Vec<NodeId> = Vec::new();
    if let Some((doc, ids)) = objects {
        let mut list = InputObjects::within_limits(doc, ids, given.selection);
        if list.omitted && given.selection.is_some_and(|s| !s.anchors.is_empty() || !s.segments.is_empty()) {
            let without = InputObjects::within_limits(doc, ids, None);
            // With more room, more objects are written and found too large, which can end the search sooner.
            if without.ids != list.ids && without.ids.len() >= list.ids.len() {
                list = without;
                input["selectedOmitted"] = Value::Bool(true);
            }
        }
        input["objects"] = Value::Array(list.objects);
        input["objectsOmitted"] = Value::Bool(list.omitted);
        handed = list.ids;
    }
    Ok((serde_json::to_vec(&input).map_err(|e| Error::Params(e.to_string()))?, handed))
}

/// The objects of an event's input.
struct InputObjects {
    /// As [`crate::objects::encode_picked`] gives them, in paint order.
    objects: Vec<Value>,
    /// Their ids, the topmost first.
    ids: Vec<NodeId>,
    /// Was any left out?
    omitted: bool,
}

impl InputObjects {
    /// The topmost of `ids` that fit the limits, with what `selection` has picked on them.
    fn within_limits(doc: &Document, ids: &[NodeId], selection: Option<&Selection>) -> InputObjects {
        let mut list = InputObjects { objects: Vec::new(), ids: Vec::new(), omitted: false };
        let mut left = MAX_INPUT_OBJECT_BYTES;
        let mut too_large = 0usize;
        for n in ids.iter().rev().filter_map(|id| doc.node(*id)) {
            if list.objects.len() >= MAX_INPUT_OBJECTS || too_large >= MAX_TOO_LARGE_OBJECTS {
                list.omitted = true;
                break;
            }
            let fits = anchors_within(n, left / MIN_ANCHOR_BYTES);
            let Some(o) = fits.then(|| crate::objects::encode_picked(n, selection)).flatten() else {
                list.omitted |= !fits;
                continue;
            };
            let size = serde_json::to_vec(&o).map_or(usize::MAX, |b| b.len()).saturating_add(1);
            if size > left {
                too_large += 1;
                list.omitted = true;
                continue;
            }
            left -= size;
            list.objects.push(o);
            list.ids.push(n.id);
        }
        list.objects.reverse();
        list
    }
}

/// Does path or compound path `n` have at most `most` anchor points?
fn anchors_within(n: &Node, most: usize) -> bool {
    fn count(n: &Node, left: &mut Option<usize>) {
        let Some(l) = *left else { return };
        match &n.kind {
            NodeKind::Path { path, .. } => *left = l.checked_sub(path.anchor_count()),
            NodeKind::Compound { children, .. } => children.iter().for_each(|c| count(c, left)),
            _ => {}
        }
    }
    let mut left = Some(most);
    count(n, &mut left);
    left.is_some()
}

/// A tool's output: `{"objects"?: [...] or "transform"?: {"matrix": [a, b, c, d, e, f], "copy"?},
/// "guides"?: [{"points": [[x, y], …], "closed"?, "dashed"?}], "state"?: …}`, or `{"error": "…"}` to
/// stop the gesture with a message for the user. A key the host doesn't read is refused.
pub fn decode(bytes: &[u8]) -> Result<Answer> {
    let mut v: Value = serde_json::from_slice(bytes).map_err(|e| Error::Output(format!("not JSON: {e}")))?;
    if let Some(e) = declined(&v) {
        return Err(e);
    }
    let Some(o) = v.as_object() else { return Err(Error::Output("expected a JSON object".into())) };
    if let Some(key) = o.keys().find(|k| !OUTPUT_KEYS.contains(&k.as_str())) {
        return Err(Error::Output(format!("a tool returns `objects`, `transform`, `guides` and `state`, not `{}`", printable(&json!(key), 64))));
    }
    let ids = if v.get("objects").is_some_and(|o| !o.is_null()) {
        // The limit comes first, so that a list past it isn't read.
        if v.get("objects").and_then(Value::as_array).is_some_and(|l| l.len() > MAX_OUTPUT_OBJECTS) {
            return Err(Error::Output(format!("at most {MAX_OUTPUT_OBJECTS} `objects`")));
        }
        let objects = decode_objects(&v)?;
        let mut ids: Vec<NodeId> = Vec::new();
        let mut seen: HashSet<NodeId> = HashSet::new();
        for (i, o) in objects.iter().enumerate() {
            match o.id {
                Some(id) if !seen.insert(id) => return Err(out_err(&format!("objects[{i}]"), format!("{} is listed twice", id.0))),
                Some(id) => ids.push(id),
                None if o.path.is_none() => return Err(out_err(&format!("objects[{i}]"), "a new object needs a `path`")),
                None => {}
            }
        }
        ids
    } else {
        Vec::new()
    };
    let transform = transform(v.get("transform"))?;
    if transform.is_some() && v.get("objects").and_then(Value::as_array).is_some_and(|l| !l.is_empty()) {
        return Err(Error::Output("a tool returns `objects` or a `transform`, not both".into()));
    }
    let guides = guides(v.get("guides"))?;
    let state = match v.get_mut("state").map(Value::take) {
        None => None,
        Some(s) => {
            let size = serde_json::to_vec(&s).map_or(usize::MAX, |b| b.len());
            if size > MAX_STATE {
                return Err(Error::Output(format!("`state` is {size} bytes of JSON; at most {MAX_STATE}")));
            }
            Some(s)
        }
    };
    let objects = match v.get_mut("objects").map(Value::take) {
        Some(Value::Array(list)) => list,
        _ => Vec::new(),
    };
    Ok(Answer { objects, ids, transform, guides, state, handed: Vec::new() })
}

/// The `transform` of a tool's output: a matrix in range that can be undone, and whether to
/// transform a copy.
fn transform(v: Option<&Value>) -> Result<Option<Transform>> {
    let bad = |why: String| Err(out_err("transform", why));
    let o = match v {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::Object(o)) => o,
        Some(_) => return bad("expected {\"matrix\": [a, b, c, d, e, f]}".into()),
    };
    if let Some(key) = o.keys().find(|k| !TRANSFORM_KEYS.contains(&k.as_str())) {
        return bad(format!("a transform has `matrix` and `copy`, not `{}`", printable(&json!(key), 64)));
    }
    let Some([a, b, c, d, e, f]) = o.get("matrix").and_then(|m| serde_json::from_value::<[f64; 6]>(m.clone()).ok()) else {
        return bad("`matrix` must be six numbers, [a, b, c, d, e, f]".into());
    };
    if ![a, b, c, d, e, f].iter().all(|n| n.is_finite() && n.abs() <= MAX_COORD) {
        return bad(format!("`matrix` is out of range (limit ±{MAX_COORD})"));
    }
    if (a * d - b * c).abs() < MIN_DETERMINANT {
        return bad(format!("`matrix` flattens the selection; its determinant must be at least {MIN_DETERMINANT:e}, up to its sign"));
    }
    let copy = match o.get("copy") {
        None => false,
        Some(Value::Bool(copy)) => *copy,
        Some(_) => return bad("`copy` must be true or false".into()),
    };
    Ok(Some(Transform { matrix: Affine::new([a, b, c, d, e, f]), copy }))
}

/// The `objects` of `v`, a tool's output or the params of the command that applies one: read as a
/// filter's are, and refused when one has a key that isn't among [`OBJECT_KEYS`].
pub fn decode_objects(v: &Value) -> Result<Vec<OutObject>> {
    for (i, o) in v.get("objects").and_then(Value::as_array).into_iter().flatten().enumerate() {
        if let Some(key) = o.as_object().and_then(|o| o.keys().find(|k| !OBJECT_KEYS.contains(&k.as_str()))) {
            return Err(out_err(&format!("objects[{i}]"), format!("an object has no `{}`", printable(&json!(key), 64))));
        }
    }
    decode_value(v)
}

/// The `guides` of a tool's output.
fn guides(v: Option<&Value>) -> Result<Vec<Guide>> {
    let list = match v {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(list)) if list.len() <= MAX_GUIDES => list,
        Some(Value::Array(_)) => return Err(Error::Output(format!("at most {MAX_GUIDES} `guides`"))),
        Some(_) => return Err(Error::Output("`guides` must be a list".into())),
    };
    let mut total = 0usize;
    list.iter()
        .enumerate()
        .map(|(i, g)| {
            let at = format!("guides[{i}]");
            let Some(o) = g.as_object() else { return Err(out_err(&at, "expected {\"points\": [[x, y], …]}")) };
            if let Some(key) = o.keys().find(|k| !GUIDE_KEYS.contains(&k.as_str())) {
                return Err(out_err(&at, format!("a guide has `points`, `closed` and `dashed`, not `{}`", printable(&json!(key), 64))));
            }
            let Some(points) = o.get("points").and_then(Value::as_array).filter(|p| p.len() >= 2) else {
                return Err(out_err(&at, "`points` must be a list of at least 2 points"));
            };
            total = total.saturating_add(points.len());
            if total > MAX_GUIDE_POINTS {
                return Err(Error::Output(format!("`guides` have at most {MAX_GUIDE_POINTS} points together")));
            }
            let points = points
                .iter()
                .map(|p| {
                    let [x, y]: [f64; 2] = serde_json::from_value(p.clone()).map_err(|_| out_err(&at, "a point is [x, y]"))?;
                    let p = Point::new(x, y);
                    check_point(p, &at).map(|()| p)
                })
                .collect::<Result<Vec<Point>>>()?;
            let flag = |key: &str| match o.get(key) {
                None => Ok(false),
                Some(v) => v.as_bool().ok_or_else(|| out_err(&at, format!("`{key}` must be true or false"))),
            };
            Ok(Guide { points, closed: flag("closed")?, dashed: flag("dashed")? })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use craft_geom::PathData;
    use vectorcraft_doc::Appearance;

    use super::*;

    const SQUARE: &str = r#"{"path":{"subpaths":[{"closed":true,"anchors":[{"p":[0,0]},{"p":[10,0]},{"p":[10,10]}]}]}}"#;

    fn gesture(kind: EventKind) -> Gesture {
        Gesture {
            kind,
            press: Point::new(1.0, 2.0),
            pos: Point::new(30.0, 40.5),
            shift: true,
            alt: false,
            cmd: false,
            pressure: 0.5,
            steps: [2, -1],
            tolerance: 3.0,
            moved: true,
        }
    }

    /// A document of `n` squares side by side on one layer, and their ids in paint order.
    fn squares(n: usize, anchors: usize) -> (Document, Vec<NodeId>) {
        let mut doc = Document::new(100.0, 100.0);
        let layer = doc.default_layer();
        let ids = (0..n)
            .map(|i| {
                let points: Vec<Value> = (0..anchors).map(|a| json!({"p": [i as f64, a as f64]})).collect();
                let path: PathData = serde_json::from_value(json!({"subpaths": [{"closed": true, "anchors": points}]})).unwrap();
                let id = doc.alloc_id();
                doc.insert(layer, i, Node::path(id, path, Appearance::default())).unwrap()
            })
            .collect();
        (doc, ids)
    }

    /// The input with `objects`, whose ids are the ones [`input`] returns.
    fn input_of(objects: Option<(&Document, &[NodeId])>) -> Value {
        let given =
            Given { gesture: gesture(EventKind::Drag), state: &json!({"n": 1}), params: &Map::new(), objects: None, selection: None, selected: None };
        let (bytes, handed) = input(&given, objects, None).unwrap();
        let v: Value = serde_json::from_slice(&bytes).unwrap();
        let listed = v["objects"].as_array().into_iter().flatten().rev().map(|o| o["id"].as_u64().unwrap());
        assert_eq!(handed.iter().map(|id| id.0).collect::<Vec<_>>(), listed.collect::<Vec<_>>(), "topmost first");
        v
    }

    /// The input is what `docs/plugins.md` says: the gesture, the state and the objects near it.
    #[test]
    fn the_input_holds_the_gesture_the_state_and_the_objects() {
        let (doc, ids) = squares(2, 3);
        let unread = input_of(None);
        assert_eq!(unread.as_object().unwrap().keys().collect::<Vec<_>>(), ["event", "state"], "no object keys without `doc.read`");
        let v = input_of(Some((&doc, &ids)));
        assert_eq!(
            v["event"],
            json!({
                "type": "drag", "press": [1.0, 2.0], "pos": [30.0, 40.5], "modifiers": {"shift": true, "alt": false, "cmd": false},
                "pressure": 0.5, "steps": [2, -1], "tolerance": 3.0, "moved": true
            })
        );
        assert_eq!(v["state"], json!({"n": 1}));
        let listed: Vec<u64> = v["objects"].as_array().unwrap().iter().map(|o| o["id"].as_u64().unwrap()).collect();
        assert_eq!(listed, ids.iter().map(|i| i.0).collect::<Vec<_>>(), "paint order");
        assert_eq!(v["objectsOmitted"], json!(false));
        for (kind, name) in [(EventKind::Down, "down"), (EventKind::Up, "up"), (EventKind::Key, "key"), (EventKind::DoubleClick, "doubleClick")] {
            assert_eq!(gesture(kind).to_json()["type"], json!(name));
        }
    }

    /// A hover event is the pointer alone: nothing is pressed.
    #[test]
    fn a_hover_event_has_no_press() {
        for (kind, name) in [(EventKind::Hover, "hover"), (EventKind::HoverEnd, "hoverEnd")] {
            assert_eq!(
                gesture(kind).to_json(),
                json!({"type": name, "pos": [30.0, 40.5], "modifiers": {"shift": true, "alt": false, "cmd": false}, "tolerance": 3.0})
            );
        }
    }

    /// Past the limits the topmost objects stay, an object too large is left out, and the input
    /// says that some are missing.
    #[test]
    fn objects_past_the_limits_are_left_out() {
        let (doc, ids) = squares(MAX_INPUT_OBJECTS + 5, 3);
        let v = input_of(Some((&doc, &ids)));
        let listed: Vec<u64> = v["objects"].as_array().unwrap().iter().map(|o| o["id"].as_u64().unwrap()).collect();
        assert_eq!(listed, ids.iter().skip(5).map(|i| i.0).collect::<Vec<_>>(), "the topmost ones");
        assert_eq!(v["objectsOmitted"], json!(true));
        let (doc, ids) = squares(1, MAX_INPUT_OBJECT_BYTES / 10);
        let v = input_of(Some((&doc, &ids)));
        assert_eq!((&v["objects"], &v["objectsOmitted"]), (&json!([]), &json!(true)), "too large when written");
        assert!(!anchors_within(doc.node(ids[0]).unwrap(), 10), "counted without writing it");
    }

    /// An object under several that are too large is given, and one under many of them is not looked
    /// for.
    #[test]
    fn few_objects_are_written_to_be_left_out() {
        let (written, skipped) = (MAX_INPUT_OBJECT_BYTES / 10, MAX_INPUT_OBJECT_BYTES / MIN_ANCHOR_BYTES + 1);
        for (above, anchors, given) in
            [(MAX_TOO_LARGE_OBJECTS - 1, written, 1), (MAX_TOO_LARGE_OBJECTS, written, 0), (MAX_TOO_LARGE_OBJECTS, skipped, 1)]
        {
            let (mut doc, mut ids) = squares(above, anchors);
            let small = doc.alloc_id();
            let path: PathData = serde_json::from_value(json!({"subpaths": [{"closed": true, "anchors": [{"p": [0, 0]}, {"p": [9, 9]}]}]})).unwrap();
            let layer = doc.default_layer();
            ids.insert(0, doc.insert(layer, 0, Node::path(small, path, Appearance::default())).unwrap());
            let v = input_of(Some((&doc, &ids)));
            assert_eq!((v["objects"].as_array().unwrap().len(), &v["objectsOmitted"]), (given, &json!(true)), "under {above} of {anchors} anchors");
        }
    }

    /// Objects that fit only without the picks come without them and the input says so, whichever
    /// object they are on. Picks that keep no object out are given.
    #[test]
    fn picks_do_not_keep_an_object_out() {
        let (mut doc, ids) = squares(2, 3);
        let read = |doc: &Document, selection: &Selection| {
            let params = Map::new();
            let given = Given {
                gesture: gesture(EventKind::Drag),
                state: &Value::Null,
                params: &params,
                objects: None,
                selection: Some(selection),
                selected: None,
            };
            let (bytes, handed) = input(&given, Some((doc, &ids)), None).unwrap();
            assert_eq!(handed, [ids[1], ids[0]]);
            serde_json::from_slice::<Value>(&bytes).unwrap()
        };
        let mut selection = Selection::default();
        selection.set(ids.iter().copied());
        selection.anchors.insert(ids[1], [(0, 0), (0, 1), (0, 2)].into());
        let v = read(&doc, &selection);
        assert_eq!((&v["objects"][1]["selected"]["anchors"], v.get("selectedOmitted")), (&json!([[0, 0], [0, 1], [0, 2]]), None));
        // The lower object's name leaves room for the picks' first few bytes.
        doc.node_mut(ids[0]).unwrap().name = Some("x".into());
        let size: usize = ids.iter().map(|id| crate::objects::encode(doc.node(*id).unwrap()).unwrap().to_string().len() + 1).sum();
        doc.node_mut(ids[0]).unwrap().name = Some("x".repeat(MAX_INPUT_OBJECT_BYTES - size - 10));
        let v = read(&doc, &selection);
        assert_eq!((v["objects"][1].get("selected"), &v["selectedOmitted"], &v["objectsOmitted"]), (None, &json!(true), &json!(false)));
    }

    /// Picks stay when the input without them would have fewer objects: the room they leave lets
    /// objects that are too large be written, and enough of those end the search.
    #[test]
    fn picks_stay_when_leaving_them_out_loses_an_object() {
        let (few, few_ids) = squares(1, 3);
        let top = few.node(few_ids[0]).unwrap();
        let left = MAX_INPUT_OBJECT_BYTES - crate::objects::encode(top).unwrap().to_string().len() - 1;
        let (mut doc, mut ids) = squares(MAX_TOO_LARGE_OBJECTS, left / MIN_ANCHOR_BYTES - 1);
        let layer = doc.default_layer();
        for at in [0, MAX_TOO_LARGE_OBJECTS + 1] {
            let node = Node { id: doc.alloc_id(), ..top.clone() };
            ids.insert(at, doc.insert(layer, at, node).unwrap());
        }
        let mut selection = Selection::default();
        selection.set([ids[MAX_TOO_LARGE_OBJECTS + 1]]);
        selection.anchors.insert(ids[MAX_TOO_LARGE_OBJECTS + 1], [(0, 0), (0, 1), (0, 2)].into());
        let params = Map::new();
        let given = Given {
            gesture: gesture(EventKind::Drag),
            state: &Value::Null,
            params: &params,
            objects: None,
            selection: Some(&selection),
            selected: None,
        };
        let (bytes, handed) = input(&given, Some((&doc, &ids)), None).unwrap();
        assert_eq!(handed, [ids[MAX_TOO_LARGE_OBJECTS + 1], ids[0]]);
        assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap().get("selectedOmitted"), None);
    }

    /// An object handed back with its `selected` is one of the tool's answers.
    #[test]
    fn an_object_may_be_handed_back_with_its_picks() {
        let back = decode(br#"{"objects":[{"id":7,"selected":{"anchors":[[0,1]],"segments":[]}}]}"#).unwrap();
        assert_eq!(back.ids, [NodeId(7)]);
    }

    #[test]
    fn output_is_objects_guides_and_state_or_a_decline() {
        let new =
            decode(format!(r#"{{"objects":[{SQUARE}],"guides":[{{"points":[[0,0],[5,5]],"dashed":true}}],"state":{{"a":1}}}}"#).as_bytes()).unwrap();
        assert_eq!((new.objects.len(), new.ids.len()), (1, 0));
        assert_eq!(new.guides, [Guide { points: vec![Point::new(0.0, 0.0), Point::new(5.0, 5.0)], closed: false, dashed: true }]);
        assert_eq!(new.state, Some(json!({"a": 1})));
        assert_eq!(decode(b"{}").unwrap(), Answer::default(), "an event may change nothing");
        assert_eq!(decode(br#"{"objects":null,"guides":null,"state":null}"#).unwrap(), Answer { state: Some(Value::Null), ..Answer::default() });
        let changed = decode(br#"{"objects":[{"id":7,"opacity":0.5}]}"#).unwrap();
        assert_eq!(changed.ids, [NodeId(7)]);
        assert_eq!(decode(br#"{"error": "Draw\nlarger."}"#), Err(Error::Failed("Drawlarger.".into())));
    }

    /// A transform comes without objects, and `null` is none.
    #[test]
    fn output_may_be_a_transform_of_the_selection() {
        let moved = decode(br#"{"objects":[],"transform":{"matrix":[1,0,0,1,5,-7.5]}}"#).unwrap();
        assert_eq!(moved.transform, Some(Transform { matrix: Affine::translate((5.0, -7.5)), copy: false }));
        let copied = decode(br#"{"transform":{"matrix":[0,1,-1,0,0,0],"copy":true}}"#).unwrap();
        assert_eq!(copied.transform, Some(Transform { matrix: Affine::new([0.0, 1.0, -1.0, 0.0, 0.0, 0.0]), copy: true }));
        assert_eq!(decode(br#"{"transform":null}"#).unwrap(), Answer::default());
    }

    /// Only a slant along one line, in any direction, counts as a shear.
    #[test]
    fn a_shear_is_told_from_the_other_transforms() {
        let shears = |matrix: Affine| Transform { matrix, copy: false }.shears();
        let slant = Affine::new([1.0, 0.0, 0.5, 1.0, 30.0, 0.0]);
        let tilted = Affine::rotate(0.7) * slant * Affine::rotate(-0.7);
        assert!(shears(slant) && shears(tilted));
        for other in [
            Affine::translate((5.0, 5.0)),
            Affine::rotate(1e-6),
            Affine::rotate(1.0),
            Affine::scale_non_uniform(2.0, 0.5),
            Affine::scale_non_uniform(-1.0, 1.0),
            Affine::rotate(0.3) * slant,
        ] {
            assert!(!shears(other), "{other:?}");
        }
    }

    /// Only a tool that may change the document, at the level that has transforms, returns one, and
    /// only with the button held.
    #[test]
    fn a_transform_needs_the_button_the_permission_and_the_level() {
        let turn = decode(br#"{"transform":{"matrix":[1,0,0,1,5,0]}}"#).unwrap();
        assert_eq!(check_edits(&turn, TRANSFORM_API, false, true), Ok(()));
        for (api, hovers, writes, says) in [
            (TRANSFORM_API, true, true, "`transform` with no button held"),
            (TRANSFORM_API, false, false, "`transform` without the permission `doc.write`"),
            (TRANSFORM_API - 1, false, true, "API level 10"),
        ] {
            let e = check_edits(&turn, api, hovers, writes).unwrap_err().to_string();
            assert!(e.contains(says), "{e}");
        }
        assert_eq!(check_edits(&Answer::default(), 8, true, false), Ok(()), "guides alone are always taken");
    }

    /// Nothing a tool returns reaches the document or the canvas unchecked.
    #[test]
    fn bad_output_is_refused() {
        let many_objects = format!(r#"{{"objects":[{}]}}"#, vec![SQUARE; MAX_OUTPUT_OBJECTS + 1].join(","));
        let many_guides = json!({"guides": vec![json!({"points": [[0, 0], [1, 1]]}); MAX_GUIDES + 1]}).to_string();
        let many_points = json!({"guides": [{"points": vec![[0, 0]; MAX_GUIDE_POINTS + 1]}]}).to_string();
        let big_state = json!({"state": "x".repeat(MAX_STATE)}).to_string();
        for (bad, says) in [
            ("not json", "not JSON"),
            ("[]", "expected a JSON object"),
            ("null", "expected a JSON object"),
            (r#"{"commands":[{"command":"edit.selectAll"}]}"#, "not `commands`"),
            (r#"{"objects":[],"documentData":{}}"#, "not `documentData`"),
            (r#"{"objects":{}}"#, "objects"),
            (r#"{"objects":[1]}"#, "JSON object"),
            (r#"{"objects":[{"opacity":1}]}"#, "a new object needs a `path`"),
            (r#"{"objects":[{"id":7},{"id":8,"opactiy":0.5}]}"#, "objects[1]: an object has no `opactiy`"),
            (r#"{"objects":[{"id":7},{"id":7}]}"#, "7 is listed twice"),
            (r#"{"objects":[{"path":{"subpaths":[{"closed":false,"anchors":[{"p":[0,0]},{"p":[1e9,0]}]}]}}]}"#, "out of range"),
            (r#"{"guides":{}}"#, "`guides` must be a list"),
            (r#"{"guides":[{"points":[[0,0]]}]}"#, "at least 2 points"),
            (r#"{"guides":[{"points":[[0,0],[1]]}]}"#, "a point is [x, y]"),
            (r#"{"guides":[{"points":[[0,0],[1e9,0]]}]}"#, "out of range"),
            (r#"{"guides":[{"points":[[0,0],[1,1]],"color":"red"}]}"#, "not `color`"),
            (r#"{"guides":[{"points":[[0,0],[1,1]],"closed":1}]}"#, "`closed` must be true or false"),
            (r#"{"transform":[1,0,0,1,0,0]}"#, "transform: expected"),
            (r#"{"transform":{"copy":true}}"#, "`matrix` must be six numbers"),
            (r#"{"transform":{"matrix":[1,0,0,1,0]}}"#, "`matrix` must be six numbers"),
            (r#"{"transform":{"matrix":[1,0,0,1,0,null]}}"#, "`matrix` must be six numbers"),
            (r#"{"transform":{"matrix":[1,0,0,1,1e9,0]}}"#, "`matrix` is out of range"),
            (r#"{"transform":{"matrix":[1,2,2,4,0,0]}}"#, "`matrix` flattens"),
            (r#"{"transform":{"matrix":[1,0,0,1,0,0],"copy":1}}"#, "`copy` must be true or false"),
            (r#"{"transform":{"matrix":[1,0,0,1,0,0],"ids":[7]}}"#, "not `ids`"),
            (r#"{"objects":[{"id":7}],"transform":{"matrix":[1,0,0,1,0,0]}}"#, "not both"),
            (many_objects.as_str(), "at most 1000 `objects`"),
            (many_guides.as_str(), "at most 256 `guides`"),
            (many_points.as_str(), "at most 10000 points"),
            (big_state.as_str(), "`state` is"),
        ] {
            let e = decode(bad.as_bytes()).unwrap_err().to_string();
            assert!(e.contains(says), "{}: {e}", bad.chars().take(80).collect::<String>());
        }
    }

    /// A tool's budget is its own: never more than the host gives any run.
    #[test]
    fn a_tools_limits_are_small_and_never_raise_the_hosts() {
        let usual = limits(&Limits::default());
        assert_eq!((usual.fuel_base, usual.wall_time_ms, usual.max_memory_bytes), (FUEL, WALL_TIME_MS, MAX_MEMORY));
        assert_eq!(usual.max_output_bytes, MAX_OUTPUT);
        let tight =
            Limits { fuel_base: 10, wall_time_ms: 5, max_memory_bytes: 1 << 20, max_output_bytes: 100, fuel_per_byte: 1, ..Limits::default() };
        assert_eq!(limits(&tight), tight);
        let hover = hover_limits(&usual);
        assert_eq!(hover, Limits { fuel_base: HOVER_FUEL, wall_time_ms: HOVER_WALL_TIME_MS, ..usual });
        assert_eq!(hover_limits(&tight), tight);
    }
}
