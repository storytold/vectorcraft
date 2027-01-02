//! Puppet Warp tool.
//!
//! With artwork selected the tool shows pins at once: the ones already placed on it, else
//! automatic pins at the centre and the end of each limb ([`default_pins`]). A click on the artwork
//! adds a pin and selects it; Shift-click adds pins to the selection (or takes them out); dragging
//! a pin moves every selected pin and warps the art; Alt-dragging near (not on) a selected pin
//! turns the art around it, and that pin keeps the turn; Delete/Backspace remove the selected pins.
//! A click off the mesh places nothing and says so. Escape during a drag cancels it: the art, its
//! pins and the selected pins go back to how the press found them.
//!
//! The pins live in the document ([`PuppetPins`]) with the rest shape they started from, so every
//! warp starts from that shape (dragging a pin back restores the original, warps don't stack) and
//! Undo/Redo take the pins back with the art. They stay while the same artwork is selected; a new
//! selection starts afresh. Every change runs `object.puppetWarp {rest: true, ids, pins, moved,
//! angles, expand}` (pins = rest positions, moved = where they are now): adding or deleting pins
//! at once, drags as a preview committed on release, each one undo step.
//!
//! Control bar (`tool.setOption`): `showMesh` (on by default), `expand` (Expand Mesh, points, 0
//! allowed) and `selectAllPins`.

use std::sync::{Arc, Mutex};

use craft_geom::{Affine, BezPath, Point, Rect, Shape};
use serde_json::{Value, json};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind, PuppetPin, PuppetPins, SymbolBoxes, SymbolState};

use super::arap::{self, Mesh, MeshOptions, default_pins};
use super::{BLUE, bounds_as_whole, collect_path, rect_corners, start_warp_corner_axes, warp_node};
use crate::{Action, Cursor, Mods, Overlay, PointerEvent, PointerKind, Tool, ToolContext, ToolKey};

/// Outlines and bounds of the given objects (what the mesh is built over).
pub fn mesh_input(doc: &Document, ids: &[NodeId]) -> Option<(Vec<BezPath>, Rect)> {
    let nodes: Vec<&Node> = ids.iter().map(|id| doc.node(*id)).collect::<Option<_>>()?;
    outlines_of(&nodes, &doc.symbol_boxes())
}

/// The outlines and bounds of `nodes`. An object that [`warp_node`] moves as a whole counts by the
/// box it is moved by ([`bounds_as_whole`]), and the paths it is made from do not. Without a path among
/// the others there are no outlines, so the mesh covers the whole bounds.
fn outlines_of(nodes: &[&Node], symbols: &SymbolBoxes) -> Option<(Vec<BezPath>, Rect)> {
    let MeshArt { points, mut paths, boxes, .. } = MeshArt::of(nodes.iter().copied(), symbols, true);
    let first = *points.first()?;
    let b = points.iter().fold(Rect::from_points(first, first), |r, p| r.union_pt(*p));
    if !paths.is_empty() {
        paths.extend(boxes.iter().map(|b| b.to_path(0.1)));
    }
    Some((paths, b))
}

/// What [`outlines_of`] gathers.
struct MeshArt<'a, 'd> {
    symbols: &'a SymbolBoxes<'d>,
    collect_outlines: bool,
    /// The anchors and handles of the paths and the corners of the boxes.
    points: Vec<Point>,
    paths: Vec<BezPath>,
    /// The boxes of the objects that move as a whole.
    boxes: Vec<Rect>,
}

impl<'a, 'd> MeshArt<'a, 'd> {
    fn of<'n>(nodes: impl Iterator<Item = &'n Node>, symbols: &'a SymbolBoxes<'d>, collect_outlines: bool) -> Self {
        let mut art = Self { symbols, collect_outlines, points: vec![], paths: vec![], boxes: vec![] };
        nodes.for_each(|n| art.add(n));
        art
    }
    fn add(&mut self, n: &Node) {
        match &n.kind {
            NodeKind::Path { path, .. } => {
                if self.collect_outlines {
                    collect_path(path, &mut self.points);
                    self.paths.push(path.to_bezpath());
                }
            }
            NodeKind::Layer { children, .. }
            | NodeKind::Group { children, .. }
            | NodeKind::Compound { children, .. }
            | NodeKind::Blend { children, .. } => children.iter().for_each(|c| self.add(c)),
            _ => {
                if let Some(b) = bounds_as_whole(n, self.symbols) {
                    if self.collect_outlines {
                        self.points.extend(rect_corners(b));
                    }
                    self.boxes.push(b);
                }
            }
        }
    }
}

/// The mesh the engine uses for `ids` (shared so tool overlays match the command).
pub fn mesh_for(doc: &Document, ids: &[NodeId], expand: f64) -> Option<Mesh> {
    let (o, b) = mesh_input(doc, ids)?;
    Some(Mesh::build(&o, b, MeshOptions { expand, ..Default::default() }))
}

/// The mesh over `nodes` (a rest shape), with their symbol instances measured by `symbols`.
fn mesh_of(nodes: &[Arc<Node>], symbols: &SymbolBoxes, expand: f64) -> Option<Mesh> {
    let refs: Vec<&Node> = nodes.iter().map(|n| n.as_ref()).collect();
    let (o, b) = outlines_of(&refs, symbols)?;
    Some(Mesh::build(&o, b, MeshOptions { expand, ..Default::default() }))
}

/// Refuse `rest`, the places of pins on the rest shape, when one is off `mesh`: nothing there can be
/// held or moved. The error names the first such pin.
pub fn check_pins_on(mesh: &Mesh, rest: impl IntoIterator<Item = Point>) -> Result<(), String> {
    match rest.into_iter().position(|q| !mesh.contains(q)) {
        Some(i) => Err(format!("pin {i} is off the artwork (outside its mesh)")),
        None => Ok(()),
    }
}

/// The solver's view of the pins.
fn solver_pins(pins: &[PuppetPin]) -> Vec<arap::Pin> {
    pins.iter().map(|q| arap::Pin { angle: q.angle, ..arap::Pin::new(q.rest, q.at) }).collect()
}

/// Do the pins leave the art as it is (each where it started, turned by nothing)?
fn at_rest(pins: &[PuppetPin]) -> bool {
    pins.iter().all(|q| q.rest == q.at && q.angle.is_none_or(|a| a == 0.0))
}

/// A rest shape and the pins placed on it (`None`: none yet).
pub type RestPins = (Vec<Arc<Node>>, Option<Vec<PuppetPin>>);

/// The rest shape and placed pins for `ids`. Pins restart after an object edit or a symbol edit
/// that changes the rest or warped bounds. `None` means no pins were placed.
pub fn rest_and_pins(doc: &Document, ids: &[NodeId]) -> Option<RestPins> {
    let current: Vec<Arc<Node>> = ids.iter().map(|id| doc.node_arc(*id).cloned()).collect::<Option<_>>()?;
    Some(match doc.puppet.as_deref().filter(|p| p.ids == ids) {
        Some(p) if p.holds(doc, ids) && p.boxes == boxes_of(&current, doc) && p.rest_boxes == boxes_of(&p.rest, doc) => {
            (p.rest.clone(), Some(p.pins.clone()))
        }
        Some(p) => (current, Some(p.pins.iter().map(|q| PuppetPin { rest: q.at, at: q.at, angle: q.angle.map(|_| 0.0) }).collect())),
        None => (current, None),
    })
}

/// The boxes of the objects in `nodes` that move as a whole.
fn boxes_of(nodes: &[Arc<Node>], doc: &Document) -> Vec<Rect> {
    MeshArt::of(nodes.iter().map(|n| &**n), &doc.symbol_boxes(), false).boxes
}

/// The Puppet Warp pins in effect on some objects, with the mesh they warp.
pub struct PinSet {
    pub ids: Vec<NodeId>,
    pub pins: Vec<PuppetPin>,
    /// No pin was placed yet: these are the automatic ones.
    pub auto: bool,
    pub mesh: Mesh,
    /// The mesh vertices as the pins warp them.
    pub deformed: Vec<Point>,
    /// The pins warp the art (else `deformed` is the rest mesh).
    warped: bool,
    /// How many placed pins the mesh leaves out.
    pub left_out: usize,
    /// The original indices of the placed pins kept when filtering.
    kept: Vec<usize>,
}

impl PinSet {
    /// The pins on `ids` (see [`rest_and_pins`]) with the mesh built with Expand `expand`. When no
    /// pin warps the art, as when the pins start again after an edit of the art, those that the mesh
    /// does not cover are left out, since [`warp_from_rest`] refuses them.
    pub fn of(doc: &Document, ids: &[NodeId], expand: f64) -> Option<Self> {
        let (rest, pins) = rest_and_pins(doc, ids)?;
        let mesh = mesh_of(&rest, &doc.symbol_boxes(), expand)?;
        let auto = pins.is_none();
        let mut pins = pins.unwrap_or_else(|| default_pins(&mesh).into_iter().map(|p| PuppetPin { rest: p, at: p, angle: None }).collect());
        let warped = !at_rest(&pins);
        let placed = pins.len();
        let mut kept = vec![];
        if !auto && !warped {
            kept.extend((0..placed).filter(|i| mesh.contains(pins[*i].rest)));
            pins.retain(|q| mesh.contains(q.rest));
        }
        let left_out = placed - pins.len();
        let deformed = if warped { arap::deform(&mesh, &solver_pins(&pins)) } else { mesh.verts.clone() };
        Some(Self { ids: ids.to_vec(), pins, auto, mesh, deformed, warped, left_out, kept })
    }
    /// Where on the rest shape the art now at `q` comes from (None: off the mesh).
    pub fn rest_of(&self, q: Point) -> Option<Point> {
        if self.warped { self.mesh.unmap(&self.deformed, q) } else { self.mesh.contains(q).then_some(q) }
    }
    /// The turn (radians) the art has around pin `i`: the one it holds, else the warp's there.
    pub fn turn_of(&self, i: usize) -> f64 {
        self.pins.get(i).map_or(0.0, |q| q.angle.or_else(|| self.mesh.turn_at(&self.deformed, q.rest)).unwrap_or(0.0))
    }
    /// The `object.puppetWarp` params that set `pins` on these objects.
    pub fn params(&self, pins: &[PuppetPin], expand: f64) -> Value {
        json!({
            "rest": true,
            "ids": crate::json_ids(&self.ids),
            "pins": pins.iter().map(|q| json!([q.rest.x, q.rest.y])).collect::<Vec<_>>(),
            "moved": pins.iter().map(|q| json!([q.at.x, q.at.y])).collect::<Vec<_>>(),
            "angles": pins.iter().map(|q| q.angle.map(f64::to_degrees)).collect::<Vec<_>>(),
            "expand": expand,
        })
    }
    /// The warped mesh as one path (for the overlay).
    fn mesh_path(&self) -> BezPath {
        let mut bp = BezPath::new();
        for t in &self.mesh.tris {
            let [a, b, c] = t.map(|i| self.deformed.get(i).copied().unwrap_or(self.mesh.verts[i]));
            bp.move_to(a);
            bp.line_to(b);
            bp.line_to(c);
            bp.close_path();
        }
        bp
    }
}

/// Put `pins` on `ids`: warp their rest shape (see [`rest_and_pins`]) so each pin lands where it
/// is now, and keep the pins in the document. With no pins the art stays as it is and the pins
/// start again from it.
pub fn warp_from_rest(doc: &mut Document, ids: &[NodeId], pins: Vec<PuppetPin>, expand: f64) -> Result<(), String> {
    let (rest, _) = rest_and_pins(doc, ids).ok_or("nothing to warp")?;
    let moved = !at_rest(&pins);
    let rest = if pins.is_empty() {
        ids.iter().map(|id| doc.node_arc(*id).cloned()).collect::<Option<Vec<_>>>().ok_or("nothing to warp")?
    } else {
        let mesh = mesh_of(&rest, &doc.symbol_boxes(), expand).ok_or("nothing to warp")?;
        check_pins_on(&mesh, pins.iter().map(|q| q.rest))?;
        let deformed = arap::deform(&mesh, &solver_pins(&pins));
        let f = |q: Point| mesh.map(&deformed, q);
        // Blends draw the rest shapes where they drew them before the first warp.
        for (id, r) in ids.iter().zip(&rest) {
            *doc.node_mut(*id).ok_or("the artwork is gone")? = Node::clone(r);
        }
        let warped: Vec<Node> = {
            let placements = doc.corner_placements(ids.iter().copied().filter(|_| moved));
            let symbols = doc.symbol_boxes();
            let warp = |(id, r): (&NodeId, &Arc<Node>)| {
                let mut n = Node::clone(r);
                // Pins at rest leave the art as it is. The mesh would move it by what rounding leaves.
                if moved {
                    start_warp_corner_axes(&mut n, placements.get(id).copied().unwrap_or(Affine::IDENTITY), None);
                    warp_node(&mut n, &f, None, Some(&symbols));
                }
                n
            };
            ids.iter().zip(&rest).map(warp).collect()
        };
        for (id, n) in ids.iter().zip(warped) {
            *doc.node_mut(*id).ok_or("the artwork is gone")? = n;
        }
        rest
    };
    let result = ids.iter().map(|id| doc.node_arc(*id).cloned()).collect::<Option<Vec<_>>>().ok_or("the artwork is gone")?;
    let boxes = boxes_of(&result, doc);
    let rest_boxes = boxes_of(&rest, doc);
    doc.puppet = Some(Arc::new(PuppetPins { ids: ids.to_vec(), rest, result, boxes, rest_boxes, pins }));
    Ok(())
}

/// Within this many pixels of a selected pin (and not on it), Alt-dragging turns the art around it.
const TURN_REACH_PX: f64 = 24.0;
/// Radius (pixels) of the dotted circle shown around the pin the art would turn around.
const TURN_RING_PX: f64 = 16.0;
/// The feedback for a click off the mesh.
const OFF_MESH: &str = "Pins go on the artwork";
const WARN: [u8; 3] = [0xd9, 0x3f, 0x3f];

/// A drag in progress.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Gesture {
    /// The selected pins move by `to - from`.
    Move { from: Point, to: Point },
    /// The art turns around pin `pin`: `base` (radians) is its turn when the drag began, `from`
    /// the pointer's angle around it then, `angle` how far the drag has turned it since.
    Turn { pin: usize, base: f64, from: f64, angle: f64 },
}

/// What the cached pins were computed from (holding the objects keeps the pointers unique).
struct Key {
    ids: Vec<NodeId>,
    nodes: Vec<Arc<Node>>,
    puppet: Option<Arc<PuppetPins>>,
    expand: f64,
}

impl Key {
    fn of(doc: &Document, ids: &[NodeId], expand: f64) -> Option<Self> {
        let nodes = ids.iter().map(|id| doc.node_arc(*id).cloned()).collect::<Option<_>>()?;
        Some(Self { ids: ids.to_vec(), nodes, puppet: doc.puppet.clone(), expand })
    }
    fn same(&self, o: &Key) -> bool {
        let ptrs = |a: &[Arc<Node>], b: &[Arc<Node>]| a.len() == b.len() && a.iter().zip(b).all(|(x, y)| Arc::ptr_eq(x, y));
        self.ids == o.ids && ptrs(&self.nodes, &o.nodes) && same_list(&self.puppet, &o.puppet) && self.expand == o.expand
    }
}

/// Whether `a` and `b` are the same stored pins, or neither holds any.
fn same_list(a: &Option<Arc<PuppetPins>>, b: &Option<Arc<PuppetPins>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (a, b) => a.is_none() && b.is_none(),
    }
}

struct Cached {
    key: Key,
    /// The document's symbols, when the objects hold instances: the mesh covers their art.
    symbols: Option<SymbolState>,
    set: PinSet,
    mesh: BezPath,
}

impl Cached {
    fn short(&self) -> Option<(&Arc<PuppetPins>, &[usize])> {
        (self.set.left_out > 0).then_some((self.key.puppet.as_ref()?, self.set.kept.as_slice()))
    }
}

pub struct PuppetWarpTool {
    /// The objects the selected pins belong to.
    ids: Vec<NodeId>,
    /// The stored pins and the indices kept when some pins are left out.
    short: Option<(Arc<PuppetPins>, Vec<usize>)>,
    /// The stored pins that `selected` counts (`None`: the automatic ones).
    stored: Option<Arc<PuppetPins>>,
    /// Where each of the pins that `selected` counts is on the rest shape.
    rests: Vec<Point>,
    /// Selected pins (indices into the pins).
    selected: Vec<usize>,
    drag: Option<Gesture>,
    /// The selected pins before the press that began the drag (Escape puts them back).
    before_drag: Vec<usize>,
    /// The pins as the drag began (each preview starts from them).
    start: Option<Arc<Cached>>,
    /// The pointer and the modifiers held while hovering (for the turn ring).
    hover: Option<(Point, Mods)>,
    /// Where a click off the mesh was (its feedback shows until the pointer moves on).
    off_mesh: Option<Point>,
    /// Control bar: Show Mesh.
    show_mesh: bool,
    /// Control bar: Expand Mesh (points, 0 allowed).
    expand: f64,
    /// The pins and mesh of the selection, recomputed when the art, its symbols, its pins or Expand change
    /// (overlays ask every frame).
    cache: Mutex<Option<Arc<Cached>>>,
}

impl Default for PuppetWarpTool {
    fn default() -> Self {
        Self {
            ids: vec![],
            short: None,
            stored: None,
            rests: vec![],
            selected: vec![],
            drag: None,
            before_drag: vec![],
            start: None,
            hover: None,
            off_mesh: None,
            show_mesh: true,
            expand: 3.0,
            cache: Mutex::new(None),
        }
    }
}

impl PuppetWarpTool {
    /// The pins on the selection (None: nothing selected).
    fn pins(&self, cx: &ToolContext) -> Option<Arc<Cached>> {
        self.pins_on(cx.doc, &cx.selection.objects)
    }
    fn pins_on(&self, doc: &Document, ids: &[NodeId]) -> Option<Arc<Cached>> {
        let key = Key::of(doc, ids, self.expand).filter(|k| !k.ids.is_empty())?;
        let mut cache = self.cache.lock().ok();
        let current = |c: &&Arc<Cached>| c.key.same(&key) && c.symbols.as_ref().is_none_or(|s| s.is_of(doc));
        if let Some(c) = cache.as_deref().and_then(Option::as_ref).filter(current) {
            return Some(c.clone());
        }
        let set = PinSet::of(doc, &key.ids, self.expand)?;
        let symbols = SymbolState::of(doc, &key.nodes);
        let c = Arc::new(Cached { mesh: set.mesh_path(), key, symbols, set });
        if let Some(slot) = cache.as_deref_mut() {
            *slot = Some(c.clone());
        }
        Some(c)
    }
    /// The last pins computed (for `options`, which has no document).
    fn last_pins(&self) -> Option<Arc<Cached>> {
        self.cache.lock().ok().and_then(|c| c.clone())
    }
    /// Clear the pin selection when the selected objects or the pins kept from the stored list change.
    fn sync(&mut self, cx: &ToolContext) {
        let pins = self.pins(cx);
        self.sync_selection(pins.as_deref());
    }
    fn sync_selection(&mut self, pins: Option<&Cached>) {
        if !pins.is_some_and(|c| self.selection_matches(c)) {
            self.selected.clear();
        }
        let ids = pins.map_or(&[][..], |c| c.key.ids.as_slice());
        if self.ids.as_slice() != ids {
            self.ids = ids.to_vec();
        }
        self.short = pins.and_then(Cached::short).map(|(p, kept)| (p.clone(), kept.to_vec()));
        self.stored = pins.and_then(|c| c.key.puppet.clone());
        self.rests = pins.map_or_else(Vec::new, |c| c.set.pins.iter().map(|q| q.rest).collect());
    }
    /// Whether `pins` begins with the pins that `selected` counts, or has just the first ones of them.
    fn continues(&self, pins: &Cached) -> bool {
        self.rests.iter().zip(&pins.set.pins).all(|(rest, q)| *rest == q.rest)
    }
    fn selection_matches(&self, pins: &Cached) -> bool {
        self.ids == pins.key.ids
            && match (&self.short, pins.short()) {
                (Some((a, n)), Some((b, m))) => Arc::ptr_eq(a, b) && n.as_slice() == m,
                // The pins that were left out are back, or a warp has removed them for good.
                (Some((a, _)), None) => !pins.key.puppet.as_ref().is_some_and(|b| Arc::ptr_eq(a, b)) && self.continues(pins),
                // The same list has the same pins, also when an edit of the art has started them again elsewhere.
                (None, None) => {
                    let same = same_list(&self.stored, &pins.key.puppet) && self.rests.len() == pins.set.pins.len();
                    same || self.continues(pins)
                }
                (None, Some(_)) => false,
            }
    }
    fn select_all(&mut self, pins: Option<&Cached>, value: &Value) {
        self.sync_selection(pins);
        let n = pins.map_or(0, |c| c.set.pins.len());
        self.selected = if value.as_bool() == Some(false) { vec![] } else { (0..n).collect() };
    }
    fn pin_at(cx: &ToolContext, set: &PinSet, p: Point) -> Option<usize> {
        let tol = cx.tol(7.0);
        set.pins.iter().enumerate().map(|(i, q)| (i, q.at.distance(p))).filter(|(_, d)| *d <= tol).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(i, _)| i)
    }
    /// The selected pin the art would turn around with Alt held at `p`: near it, not on a pin.
    fn turn_pin_at(&self, cx: &ToolContext, set: &PinSet, p: Point) -> Option<usize> {
        if Self::pin_at(cx, set, p).is_some() {
            return None;
        }
        let reach = cx.tol(TURN_REACH_PX);
        self.selected
            .iter()
            .filter_map(|&i| Some((i, set.pins.get(i)?.at.distance(p))))
            .filter(|(_, d)| *d <= reach)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    }
    /// The pins during gesture `g`.
    fn targets(&self, set: &PinSet, g: Gesture) -> Vec<PuppetPin> {
        let mut pins = set.pins.clone();
        for (i, q) in pins.iter_mut().enumerate() {
            match g {
                Gesture::Move { from, to } if self.selected.contains(&i) => q.at += to - from,
                Gesture::Turn { pin, base, angle, .. } if pin == i => q.angle = Some(base + angle),
                _ => {}
            }
        }
        pins
    }
    /// Run `object.puppetWarp` with `pins`, then look at the pins it left.
    fn apply(&self, set: &PinSet, pins: &[PuppetPin]) -> Vec<Action> {
        vec![Action::Exec("object.puppetWarp".into(), set.params(pins, self.expand)), Action::Notify("pins".into())]
    }
    /// Select pin `i` (Shift: add it to the selection or take it out). → whether it is selected.
    fn pick(&mut self, i: usize, shift: bool) -> bool {
        match (shift, self.selected.iter().position(|s| *s == i)) {
            (true, Some(k)) => {
                self.selected.remove(k);
                false
            }
            (true, None) => {
                self.selected.push(i);
                true
            }
            // A press on one of several selected pins drags them all.
            (false, Some(_)) => true,
            (false, None) => {
                self.selected = vec![i];
                true
            }
        }
    }
}

impl Tool for PuppetWarpTool {
    fn id(&self) -> &'static str {
        "puppetWarp"
    }
    fn hover_ended(&mut self, _cx: &ToolContext) {
        self.hover = None;
        self.off_mesh = None;
    }
    fn wants_rehover(&self) -> bool {
        self.drag.is_none() && self.hover.is_none()
    }
    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        let p = ev.pos;
        match ev.kind {
            PointerKind::Move => {
                self.hover = Some((p, ev.mods));
                if self.off_mesh.is_some_and(|q| q.distance(p) > cx.tol(6.0)) {
                    self.off_mesh = None;
                }
                vec![]
            }
            PointerKind::Down => {
                self.sync(cx);
                self.off_mesh = None;
                let Some(c) = self.pins(cx) else {
                    // Click an object to select it: its pins appear at once.
                    if let Some(h) = vectorcraft_doc::hit::hit_test(cx.doc, p, cx.hit_options()) {
                        return vec![
                            Action::Exec("select.set".into(), json!({"ids": [h.top_object(cx.isolation).0]})),
                            Action::Notify("pins".into()),
                        ];
                    }
                    return vec![];
                };
                let set = &c.set;
                if ev.mods.alt
                    && let Some(i) = self.turn_pin_at(cx, set, p)
                    && let Some(q) = set.pins.get(i)
                {
                    self.drag = Some(Gesture::Turn { pin: i, base: set.turn_of(i), from: (p - q.at).atan2(), angle: 0.0 });
                    self.before_drag = self.selected.clone();
                    self.start = Some(c.clone());
                    return vec![Action::Begin("Puppet Warp".into())];
                }
                if let Some(i) = Self::pin_at(cx, set, p) {
                    let before = self.selected.clone();
                    if !self.pick(i, ev.mods.shift) {
                        return vec![];
                    }
                    self.drag = Some(Gesture::Move { from: p, to: p });
                    self.before_drag = before;
                    self.start = Some(c.clone());
                    return vec![Action::Begin("Puppet Warp".into())];
                }
                match set.rest_of(p) {
                    Some(rest) => {
                        let mut pins = set.pins.clone();
                        pins.push(PuppetPin { rest, at: p, angle: None });
                        self.pick(pins.len() - 1, ev.mods.shift);
                        self.apply(set, &pins)
                    }
                    None => {
                        // Off the mesh: nothing to pin there (the feedback says so).
                        self.off_mesh = Some(p);
                        if !ev.mods.shift {
                            self.selected.clear();
                        }
                        vec![]
                    }
                }
            }
            PointerKind::Drag => {
                let (Some(mut g), Some(c)) = (self.drag, self.start.clone()) else { return vec![] };
                match &mut g {
                    Gesture::Move { to, .. } => *to = p,
                    Gesture::Turn { pin, from, angle, .. } => {
                        let Some(q) = c.set.pins.get(*pin) else { return vec![] };
                        *angle = (p - q.at).atan2() - *from;
                    }
                }
                self.drag = Some(g);
                vec![Action::Preview("object.puppetWarp".into(), c.set.params(&self.targets(&c.set, g), self.expand))]
            }
            PointerKind::Up => match self.drag.take() {
                Some(_) => {
                    self.hover = self.hover.filter(|(at, mods)| *at == p && *mods == ev.mods);
                    self.start = None;
                    vec![Action::Commit, Action::Notify("pins".into())]
                }
                None => vec![],
            },
            PointerKind::DoubleClick | PointerKind::TripleClick => vec![],
        }
    }
    /// Delete/Backspace remove the selected pins; with none selected they are the shortcut's
    /// (Clear deletes the selected objects). When another list has replaced the one with the selected
    /// pins, the key only deselects them: it deletes neither a pin nor the objects.
    fn claims_key(&self, cx: &ToolContext, key: ToolKey) -> bool {
        matches!(key, ToolKey::Delete | ToolKey::Backspace)
            && self.drag.is_none()
            && self.pins(cx).is_some_and(|c| {
                let replaced = self.ids == c.key.ids && c.short().is_none() && !self.selection_matches(&c);
                replaced && !self.selected.is_empty() || self.selection_matches(&c) && self.selected.iter().any(|i| *i < c.set.pins.len())
            })
    }
    /// Escape during a pin drag or a turn cancels it: the art and its pins go back to the start of
    /// the drag, and the pins selected before the press are selected again.
    fn key(&mut self, cx: &ToolContext, key: ToolKey, _mods: Mods) -> Vec<Action> {
        if key == ToolKey::Escape && self.drag.take().is_some() {
            self.start = None;
            self.selected = std::mem::take(&mut self.before_drag);
            return vec![Action::Cancel, Action::Notify("pins".into())];
        }
        self.sync(cx);
        if !self.claims_key(cx, key) {
            return vec![];
        }
        let Some(c) = self.pins(cx) else { return vec![] };
        let gone = std::mem::take(&mut self.selected);
        let pins: Vec<PuppetPin> = c.set.pins.iter().enumerate().filter(|(i, _)| !gone.contains(i)).map(|(_, q)| *q).collect();
        self.apply(&c.set, &pins)
    }
    fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        let mut out = vec![];
        if let Some(c) = self.pins(cx) {
            let selection_matches = self.selection_matches(&c);
            if self.show_mesh {
                out.push(Overlay::Path { path: c.mesh.clone(), color: [0x9a, 0x9a, 0x9a], width: 0.5, dashed: false });
            }
            let r = cx.tol(5.0);
            for (i, q) in c.set.pins.iter().enumerate() {
                let sel = selection_matches && self.selected.contains(&i);
                out.push(Overlay::Path {
                    path: super::ellipse_path(q.at, r, r, 0.0),
                    color: BLUE,
                    width: if sel { 3.0 } else { 1.5 },
                    dashed: false,
                });
                out.push(Overlay::Anchor { p: q.at, color: BLUE, filled: sel, size: 3.0 });
            }
            // The dotted circle of a turn: around the pin being turned, or the one Alt would turn.
            let ring = match (self.drag, self.hover) {
                (Some(Gesture::Turn { pin, .. }), _) => Some(pin),
                (None, Some((h, mods))) if mods.alt && selection_matches => self.turn_pin_at(cx, &c.set, h),
                _ => None,
            };
            if let Some(q) = ring.and_then(|i| c.set.pins.get(i)) {
                let rr = cx.tol(TURN_RING_PX);
                out.push(Overlay::Path { path: super::ellipse_path(q.at, rr, rr, 0.0), color: BLUE, width: 1.0, dashed: true });
            }
        }
        if let Some(p) = self.off_mesh {
            out.push(Overlay::Label { p, text: OFF_MESH.into(), color: WARN });
        }
        out
    }
    fn cursor(&self, cx: &ToolContext, p: Point, mods: Mods) -> Cursor {
        let Some(c) = self.pins(cx) else { return Cursor::Arrow };
        if mods.alt && self.selection_matches(&c) && self.turn_pin_at(cx, &c.set, p).is_some() {
            Cursor::Rotate
        } else if Self::pin_at(cx, &c.set, p).is_some() {
            Cursor::Move
        } else if c.set.rest_of(p).is_some() {
            Cursor::PuppetPin
        } else {
            // Off the mesh: no pin goes there.
            Cursor::NotAllowed
        }
    }
    fn options(&self) -> Value {
        let last = self.last_pins();
        let pins: Vec<Value> = last.iter().flat_map(|c| &c.set.pins).map(|q| json!([q.at.x, q.at.y])).collect();
        let selected = if last.is_some_and(|c| self.selection_matches(&c)) { self.selected.as_slice() } else { &[] };
        json!({"showMesh": self.show_mesh, "expand": self.expand, "pins": pins, "selected": selected})
    }
    fn set_option(&mut self, key: &str, value: &Value) {
        match key {
            "showMesh" => self.show_mesh = value.as_bool().unwrap_or(self.show_mesh),
            "expand" => {
                if let Some(v) = value.as_f64().filter(|v| v.is_finite()) {
                    self.expand = v.clamp(0.0, 1000.0);
                }
            }
            // Select All Pins (false: deselect them all).
            "selectAllPins" => {
                self.select_all(self.last_pins().as_deref(), value);
            }
            _ => {}
        }
    }
    fn set_option_on(&mut self, key: &str, value: &Value, drawing: Option<(&Document, &vectorcraft_doc::Selection)>) {
        if key == "selectAllPins"
            && let Some((doc, selection)) = drawing
        {
            self.select_all(self.pins_on(doc, &selection.objects).as_deref(), value);
        } else {
            self.set_option(key, value);
        }
    }
    /// `showMesh`, `selectAllPins` and `expand`; `pins` and `selected` are read only.
    fn check_option(&self, key: &str, value: &Value) -> Result<(), String> {
        use crate::option_check as c;
        match key {
            "showMesh" | "selectAllPins" => c::boolean(key, value),
            "expand" => c::number(key, value, 0.0, 1000.0),
            _ => Err(c::unknown(key)),
        }
    }
    fn busy(&self) -> bool {
        self.drag.is_some()
    }
    fn notify(&mut self, cx: &ToolContext, _what: &str) {
        self.sync(cx);
        // Pick up the pins the command left (and drop selected pins that are gone).
        let n = self.pins(cx).map_or(0, |c| c.set.pins.len());
        self.selected.retain(|i| *i < n);
    }
    fn deactivate(&mut self, _cx: &ToolContext) -> Vec<Action> {
        self.selected.clear();
        self.hover = None;
        self.off_mesh = None;
        if let Ok(mut c) = self.cache.lock() {
            *c = None;
        }
        self.start = None;
        if self.drag.take().is_some() { vec![Action::Commit] } else { vec![] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;
    use vectorcraft_doc::Selection;

    fn alt() -> Mods {
        Mods { alt: true, ..Default::default() }
    }

    fn shift() -> Mods {
        Mods { shift: true, ..Default::default() }
    }

    /// The tool on a document, running the `object.puppetWarp` actions it emits the way the
    /// engine does (previews on the snapshot taken at Begin).
    struct Rig {
        doc: Document,
        sel: Selection,
        base: Option<Document>,
        tool: PuppetWarpTool,
        /// The params of the last command run.
        last: Value,
    }

    impl Rig {
        fn new() -> Self {
            let (doc, id) = doc_with_rect();
            Self { doc, sel: Selection { objects: vec![id], ..Default::default() }, base: None, tool: PuppetWarpTool::default(), last: Value::Null }
        }
        fn run(&mut self, p: &Value) {
            let pts = |k: &str| -> Vec<Point> {
                p[k].as_array().unwrap().iter().map(|q| Point::new(q[0].as_f64().unwrap(), q[1].as_f64().unwrap())).collect()
            };
            let angles = p["angles"].as_array().unwrap().iter().map(|a| a.as_f64().map(f64::to_radians));
            let pins = pts("pins").into_iter().zip(pts("moved")).zip(angles).map(|((rest, at), angle)| PuppetPin { rest, at, angle }).collect();
            let ids: Vec<NodeId> = p["ids"].as_array().unwrap().iter().map(|i| NodeId(i.as_u64().unwrap())).collect();
            assert_eq!(p["rest"], json!(true));
            warp_from_rest(&mut self.doc, &ids, pins, p["expand"].as_f64().unwrap()).unwrap();
            self.last = p.clone();
        }
        fn apply(&mut self, acts: Vec<Action>) -> Vec<Action> {
            for a in &acts {
                match a {
                    Action::Begin(_) => self.base = Some(self.doc.clone()),
                    Action::Preview(_, p) => {
                        self.doc = self.base.clone().unwrap();
                        self.run(p);
                    }
                    Action::Commit => self.base = None,
                    Action::Cancel => {
                        if let Some(b) = self.base.take() {
                            self.doc = b;
                        }
                    }
                    Action::Exec(c, p) if c == "object.puppetWarp" => self.run(p),
                    Action::Notify(w) => {
                        let p = paint();
                        self.tool.notify(&cx(&self.doc, &self.sel, &p), w);
                    }
                    _ => {}
                }
            }
            acts
        }
        fn ev(&mut self, kind: PointerKind, x: f64, y: f64, mods: Mods) -> Vec<Action> {
            let p = paint();
            let acts = self.tool.pointer(&cx(&self.doc, &self.sel, &p), &PointerEvent::new(kind, x, y).with_mods(mods));
            self.apply(acts)
        }
        fn click(&mut self, x: f64, y: f64, mods: Mods) -> Vec<Action> {
            let mut a = self.ev(PointerKind::Down, x, y, mods);
            a.extend(self.ev(PointerKind::Up, x, y, mods));
            a
        }
        fn drag(&mut self, from: (f64, f64), to: (f64, f64), mods: Mods) -> Vec<Action> {
            let mut a = self.ev(PointerKind::Down, from.0, from.1, mods);
            a.extend(self.ev(PointerKind::Drag, (from.0 + to.0) / 2.0, (from.1 + to.1) / 2.0, mods));
            a.extend(self.ev(PointerKind::Drag, to.0, to.1, mods));
            a.extend(self.ev(PointerKind::Up, to.0, to.1, mods));
            a
        }
        fn key(&mut self, k: ToolKey) -> Vec<Action> {
            let p = paint();
            let acts = self.tool.key(&cx(&self.doc, &self.sel, &p), k, Mods::default());
            self.apply(acts)
        }
        fn claims(&self, k: ToolKey) -> bool {
            let p = paint();
            self.tool.claims_key(&cx(&self.doc, &self.sel, &p), k)
        }
        fn overlays(&self) -> Vec<Overlay> {
            let p = paint();
            self.tool.overlays(&cx(&self.doc, &self.sel, &p))
        }
        fn cursor(&self, x: f64, y: f64, mods: Mods) -> Cursor {
            let p = paint();
            self.tool.cursor(&cx(&self.doc, &self.sel, &p), Point::new(x, y), mods)
        }
        fn pins(&self) -> Vec<PuppetPin> {
            self.doc.puppet.as_ref().map(|p| p.pins.clone()).unwrap_or_default()
        }
        fn bounds(&self) -> Rect {
            self.doc.node(self.sel.objects[0]).unwrap().geometric_bounds().unwrap()
        }
    }

    #[test]
    fn puppet_tool_autopins_adds_and_drags() {
        let mut r = Rig::new();
        // The automatic pins show as soon as there is art selected.
        assert_eq!(r.overlays().iter().filter(|o| matches!(o, Overlay::Anchor { .. })).count(), 3, "3 automatic pins");
        // Click inside the rect away from them: adds a pin (one command, the pins kept in the document).
        let acts = r.click(130.0, 170.0, Mods::default());
        assert!(matches!(&acts[0], Action::Exec(c, _) if c == "object.puppetWarp"), "{acts:?}");
        assert_eq!(r.pins().len(), 4, "3 auto pins + 1");
        assert_eq!(r.tool.options()["selected"], json!([3]));
        // Drag the new pin.
        assert_eq!(r.ev(PointerKind::Down, 130.0, 170.0, Mods::default()), vec![Action::Begin("Puppet Warp".into())]);
        let acts = r.ev(PointerKind::Drag, 120.0, 190.0, Mods::default());
        let Action::Preview(cmd, v) = &acts[0] else { panic!("{acts:?}") };
        assert_eq!(cmd, "object.puppetWarp");
        assert_eq!(v["moved"][3], json!([120.0, 190.0]));
        assert_eq!(v["pins"][3], json!([130.0, 170.0]));
        assert_eq!(r.ev(PointerKind::Up, 120.0, 190.0, Mods::default())[0], Action::Commit);
        // Alt-click on a pin doesn't delete it (Alt turns the art around a pin): Delete does.
        r.click(120.0, 190.0, alt());
        assert_eq!(r.pins().len(), 4);
        assert!(r.claims(ToolKey::Delete));
        r.key(ToolKey::Delete);
        assert_eq!(r.pins().len(), 3);
        assert!(!r.claims(ToolKey::Delete), "nothing selected: Delete is Clear's");
    }

    #[test]
    fn shift_click_selects_several_pins_that_move_together() {
        let mut r = Rig::new();
        // Two new pins, the second Shift-added to the selection.
        r.click(110.0, 110.0, Mods::default());
        r.click(190.0, 110.0, shift());
        let (a, b) = (r.pins().len() - 2, r.pins().len() - 1);
        assert_eq!(r.tool.selected, vec![a, b]);
        // Dragging one moves both.
        r.ev(PointerKind::Down, 110.0, 110.0, Mods::default());
        let acts = r.ev(PointerKind::Drag, 110.0, 100.0, Mods::default());
        let Action::Preview(_, v) = &acts[0] else { panic!("{acts:?}") };
        assert_eq!((v["moved"][a].clone(), v["moved"][b].clone()), (json!([110.0, 100.0]), json!([190.0, 100.0])));
        assert_eq!(v["moved"][0], v["pins"][0], "unselected pins stay");
        r.ev(PointerKind::Up, 110.0, 100.0, Mods::default());
        // Shift-click takes a pin out of the selection without dragging.
        assert!(r.ev(PointerKind::Down, 190.0, 100.0, shift()).is_empty());
        assert_eq!(r.tool.selected, vec![a]);
        // Select All Pins, then delete them all: the art stays as it is.
        let before = r.bounds();
        r.tool.set_option("selectAllPins", &json!(true));
        assert_eq!(r.tool.selected, (0..r.pins().len()).collect::<Vec<_>>());
        r.key(ToolKey::Backspace);
        assert!(r.pins().is_empty());
        assert_eq!(r.bounds(), before);
    }

    #[test]
    fn escape_cancels_a_pin_drag_or_a_turn_and_selects_the_pins_selected_before_it() {
        let mut r = Rig::new();
        r.click(110.0, 110.0, Mods::default());
        r.click(190.0, 110.0, Mods::default());
        let b = r.pins().len() - 1;
        assert_eq!(r.tool.selected, vec![b]);
        assert!(r.key(ToolKey::Escape).is_empty(), "no drag: Escape is the shortcut's");
        let (pins, art) = (r.pins(), r.doc.node(r.sel.objects[0]).cloned().unwrap());
        // A press on the unselected pin selects it and drags it; Escape puts everything back.
        for (what, press, to, mods) in [("move", (110.0, 110.0), (130.0, 140.0), Mods::default()), ("turn", (205.0, 110.0), (190.0, 125.0), alt())] {
            assert_eq!(r.ev(PointerKind::Down, press.0, press.1, mods), vec![Action::Begin("Puppet Warp".into())], "{what}");
            r.ev(PointerKind::Drag, to.0, to.1, mods);
            assert_ne!(r.doc.node(r.sel.objects[0]), Some(&art), "{what}: the drag warps the art");
            assert_eq!(r.key(ToolKey::Escape), vec![Action::Cancel, Action::Notify("pins".into())], "{what}");
            assert_eq!(r.doc.node(r.sel.objects[0]), Some(&art), "{what}: Escape puts the art back");
            assert_eq!(r.pins(), pins, "{what}: and the pins");
            assert_eq!(r.tool.selected, vec![b], "{what}: and the pins selected before the press");
            assert!(!r.tool.busy(), "{what}");
            // The rest of the drag does nothing.
            assert!(r.ev(PointerKind::Drag, to.0 + 10.0, to.1, mods).is_empty(), "{what}");
            assert!(r.ev(PointerKind::Up, to.0 + 10.0, to.1, mods).is_empty(), "{what}");
            assert_eq!(r.pins(), pins, "{what}");
        }
    }

    #[test]
    fn alt_drag_near_a_selected_pin_turns_the_art_around_it() {
        let mut r = Rig::new();
        r.click(110.0, 150.0, Mods::default());
        let i = r.pins().len() - 1;
        // Alt near (not on) the selected pin: the turn ring and cursor.
        r.ev(PointerKind::Move, 125.0, 150.0, alt());
        assert_eq!(r.cursor(125.0, 150.0, alt()), Cursor::Rotate);
        assert!(r.overlays().iter().any(|o| matches!(o, Overlay::Path { dashed: true, .. })), "dotted ring");
        r.tool.hover_ended(&cx(&r.doc, &r.sel, &paint()));
        assert!(!r.overlays().iter().any(|o| matches!(o, Overlay::Path { dashed: true, .. })), "the idle turn ring disappears off canvas");
        r.ev(PointerKind::Move, 125.0, 150.0, alt());
        assert!(r.overlays().iter().any(|o| matches!(o, Overlay::Path { dashed: true, .. })), "the turn ring returns on reentry");
        assert_ne!(r.cursor(125.0, 150.0, Mods::default()), Cursor::Rotate, "only with Alt");
        r.click(125.0, 150.0, alt());
        assert!(
            r.overlays().iter().any(|o| matches!(o, Overlay::Path { dashed: true, .. })),
            "a stationary release retains the current idle turn ring"
        );
        // Drag a quarter turn around it.
        assert_eq!(r.ev(PointerKind::Down, 125.0, 150.0, alt()), vec![Action::Begin("Puppet Warp".into())]);
        r.tool.hover_ended(&cx(&r.doc, &r.sel, &paint()));
        assert!(r.overlays().iter().any(|o| matches!(o, Overlay::Path { dashed: true, .. })), "the active turn ring stays");
        let acts = r.ev(PointerKind::Drag, 110.0, 165.0, alt());
        let Action::Preview(cmd, v) = &acts[0] else { panic!("{acts:?}") };
        assert_eq!(cmd, "object.puppetWarp");
        assert!((v["angles"][i].as_f64().unwrap() - 90.0).abs() < 1e-6, "{v}");
        assert_eq!(v["moved"][i], v["pins"][i], "the pin stays put");
        assert_eq!(v["angles"][0], Value::Null, "other pins turn freely");
        r.ev(PointerKind::Up, 110.0, 165.0, alt());
        // The turned pin keeps its turn through the next warp.
        let q = r.pins()[0].at;
        r.drag((q.x, q.y), (q.x + 5.0, q.y), Mods::default());
        assert!((r.last["angles"][i].as_f64().unwrap() - 90.0).abs() < 1e-6, "{}", r.last);
    }

    #[test]
    fn show_mesh_is_on_by_default_and_expand_may_be_zero() {
        let mut t = PuppetWarpTool::default();
        assert_eq!((t.options()["showMesh"].clone(), t.options()["expand"].clone()), (json!(true), json!(3.0)));
        t.set_option("expand", &json!(0));
        assert_eq!(t.options()["expand"], json!(0.0));
        t.set_option("expand", &json!(f64::NAN));
        t.set_option("expand", &json!("x"));
        assert_eq!(t.options()["expand"], json!(0.0));
    }

    #[test]
    fn warps_start_from_the_rest_shape() {
        let mut r = Rig::new();
        let rest = r.doc.node(r.sel.objects[0]).cloned().unwrap();
        r.click(190.0, 190.0, Mods::default());
        // Two drags out and back: the second starts from where the first left the pin.
        r.drag((190.0, 190.0), (230.0, 230.0), Mods::default());
        assert!(r.bounds().x1 > 215.0, "{:?}", r.bounds());
        r.drag((230.0, 230.0), (190.0, 190.0), Mods::default());
        // Back where it started: the original shape, not a warp of a warp.
        let back = r.doc.node(r.sel.objects[0]).unwrap();
        let (a, b) = (rest.path_data().unwrap(), back.path_data().unwrap());
        let (a, b) = (&a.subpaths[0].anchors, &b.subpaths[0].anchors);
        assert!(!a.is_empty() && a.len() == b.len(), "{} anchors for {}", b.len(), a.len());
        let worst = a.iter().zip(b).map(|(x, y)| x.p.distance(y.p)).fold(0.0, f64::max);
        assert!(worst < 0.01, "{worst}");
    }

    #[test]
    fn a_click_off_the_mesh_places_no_pin_and_says_so() {
        let mut r = Rig::new();
        assert_eq!(r.cursor(130.0, 170.0, Mods::default()), Cursor::PuppetPin, "on the mesh, away from the pins");
        r.click(130.0, 170.0, Mods::default());
        assert_eq!(r.cursor(400.0, 400.0, Mods::default()), Cursor::NotAllowed);
        assert!(r.click(400.0, 400.0, Mods::default()).is_empty());
        assert_eq!(r.pins().len(), 4);
        assert!(r.tool.selected.is_empty(), "the click deselects the pins");
        assert!(r.overlays().iter().any(|o| matches!(o, Overlay::Label { text, .. } if text == OFF_MESH)));
        r.tool.hover_ended(&cx(&r.doc, &r.sel, &paint()));
        assert!(!r.overlays().iter().any(|o| matches!(o, Overlay::Label { .. })), "the off-mesh label disappears off canvas");
        r.click(400.0, 400.0, Mods::default());
        r.ev(PointerKind::Move, 450.0, 450.0, Mods::default());
        assert!(!r.overlays().iter().any(|o| matches!(o, Overlay::Label { .. })), "gone once the pointer moves on");
        // The command refuses a pin off the mesh.
        let ids = r.sel.objects.clone();
        let off = PuppetPin { rest: Point::new(400.0, 400.0), at: Point::new(400.0, 400.0), angle: None };
        assert!(warp_from_rest(&mut r.doc, &ids, vec![off], 3.0).unwrap_err().contains("off the artwork"));
    }

    /// The tool's mesh over a symbol instance covers the symbol's art and follows an edit of it. A pin
    /// that the art no longer reaches is left out, and the others stay.
    #[test]
    fn the_mesh_over_an_instance_follows_its_symbols_art() {
        let mut r = Rig::new();
        let layer = r.doc.layers[0].id;
        let art = |doc: &mut Document, x0, x1| {
            let path = craft_geom::shapes::rectangle(Rect::new(x0, 300.0, x1, 340.0));
            Arc::new(Node::path(doc.alloc_id(), path, vectorcraft_doc::Appearance::default_art()))
        };
        let narrow = art(&mut r.doc, 300.0, 400.0);
        r.doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Art".into(), art: narrow });
        let id = r.doc.alloc_id();
        let xf = craft_geom::Affine::IDENTITY;
        r.doc.insert(Some(layer), 0, Node::new(id, NodeKind::SymbolInstance { symbol: "Art".into(), xf })).unwrap();
        r.sel.objects = vec![id];
        let covers = |r: &Rig, x: f64| r.tool.pins(&cx(&r.doc, &r.sel, &paint())).unwrap().set.mesh.contains(Point::new(x, 320.0));
        assert_eq!([0.0, 350.0, 450.0].map(|x| covers(&r, x)), [false, true, false]);
        let wide = art(&mut r.doc, 300.0, 500.0);
        r.doc.symbols[0].art = wide;
        assert_eq!([350.0, 450.0].map(|x| covers(&r, x)), [true, true]);
        let pins = [450.0, 350.0].map(|x| Point::new(x, 320.0)).map(|p| PuppetPin { rest: p, at: p, angle: None });
        warp_from_rest(&mut r.doc, &[id], pins.to_vec(), 3.0).unwrap();
        let shown = |r: &Rig| r.tool.pins(&cx(&r.doc, &r.sel, &paint())).unwrap().set.pins.clone();
        assert_eq!(shown(&r), pins);
        r.click(450.0, 320.0, Mods::default());
        assert_eq!(r.tool.selected, vec![0]);
        assert!(r.claims(ToolKey::Delete));
        assert!(r.overlays().iter().any(|o| matches!(o, Overlay::Anchor { filled: true, .. })));
        let narrow = art(&mut r.doc, 300.0, 400.0);
        r.doc.symbols[0].art = narrow;
        assert_eq!(shown(&r), pins[1..]);
        // The pin that was selected is gone, and Delete does not take the other one in its place.
        assert!(!r.claims(ToolKey::Delete));
        assert!(r.overlays().iter().any(|o| matches!(o, Overlay::Anchor { p, filled: false, .. } if *p == pins[1].at)));
        assert!(!r.overlays().iter().any(|o| matches!(o, Overlay::Anchor { filled: true, .. })));
        assert_eq!(r.tool.options()["selected"], json!([]));
        assert!(r.key(ToolKey::Delete).is_empty());
        assert!(r.tool.selected.is_empty());
        assert_eq!(shown(&r), pins[1..]);
        r.click(350.0, 320.0, Mods::default());
        assert_eq!(r.tool.selected, vec![0]);
        let right = art(&mut r.doc, 400.0, 500.0);
        r.doc.symbols[0].art = right;
        assert_eq!(shown(&r), pins[..1]);
        assert!(!r.claims(ToolKey::Delete));
        assert!(r.key(ToolKey::Delete).is_empty());
        assert!(r.tool.selected.is_empty());
        assert_eq!(shown(&r), pins[..1]);
        // Select All refreshes the pins even before an overlay or event reads this edit.
        r.doc.symbols[0].art = art(&mut r.doc, 300.0, 500.0);
        r.tool.set_option_on("selectAllPins", &json!(true), Some((&r.doc, &r.sel)));
        assert_eq!(r.tool.selected, vec![0, 1]);
        assert_eq!(r.overlays().iter().filter(|o| matches!(o, Overlay::Anchor { filled: true, .. })).count(), 2);
    }

    /// Undo of a deleted pin moves the others to other numbers: the pin selected since is not selected any more,
    /// and Delete takes neither the one that has its number nor the artwork.
    #[test]
    fn undo_of_a_deleted_pin_does_not_select_another_one() {
        let mut r = Rig::new();
        let ids = r.sel.objects.clone();
        let pins = [(120.0, 120.0), (180.0, 180.0)].map(Point::from).map(|p| PuppetPin { rest: p, at: p, angle: None });
        warp_from_rest(&mut r.doc, &ids, pins.to_vec(), 3.0).unwrap();
        r.click(120.0, 120.0, Mods::default());
        let before = r.doc.clone();
        r.key(ToolKey::Delete);
        assert_eq!(r.pins(), pins[1..]);
        r.click(180.0, 180.0, Mods::default());
        assert!(r.claims(ToolKey::Delete));
        r.doc = before;
        assert!(!r.overlays().iter().any(|o| matches!(o, Overlay::Anchor { filled: true, .. })));
        // The tool takes the key, so that Clear does not delete the artwork.
        assert!(r.claims(ToolKey::Delete));
        assert!(r.key(ToolKey::Delete).is_empty());
        assert_eq!(r.pins(), pins);
        assert!(!r.claims(ToolKey::Delete), "nothing is selected: Delete is Clear's");
    }

    /// Another list with as many pins does not take over the selection: after Undo of a deleted and an added
    /// pin, and after a command that sets other pins.
    #[test]
    fn a_list_with_as_many_other_pins_does_not_keep_the_selection() {
        let pin = |x: f64, y: f64| PuppetPin { rest: Point::new(x, y), at: Point::new(x, y), angle: None };
        let pins = [pin(120.0, 120.0), pin(150.0, 150.0), pin(180.0, 180.0)];
        let replaced = [pin(150.0, 150.0), pin(180.0, 180.0), pin(170.0, 130.0)];
        for (undone, list) in [(true, pins), (false, replaced)] {
            let mut r = Rig::new();
            let ids = r.sel.objects.clone();
            warp_from_rest(&mut r.doc, &ids, pins.to_vec(), 3.0).unwrap();
            let before = r.doc.clone();
            r.click(120.0, 120.0, Mods::default());
            r.key(ToolKey::Delete);
            r.click(130.0, 170.0, Mods::default());
            let added = r.doc.clone();
            r.drag((130.0, 170.0), (134.0, 170.0), Mods::default());
            assert_eq!((r.pins().len(), r.tool.selected.as_slice()), (3, &[2][..]));
            // Undo of the drag alone leaves the same pins.
            r.doc = added;
            assert!(r.overlays().iter().any(|o| matches!(o, Overlay::Anchor { p, filled: true, .. } if *p == Point::new(130.0, 170.0))));
            if undone {
                r.doc = before;
            } else {
                warp_from_rest(&mut r.doc, &ids, list.to_vec(), 3.0).unwrap();
            }
            assert!(!r.overlays().iter().any(|o| matches!(o, Overlay::Anchor { filled: true, .. })), "undone: {undone}");
            assert!(r.key(ToolKey::Delete).is_empty(), "undone: {undone}");
            assert_eq!(r.pins(), list, "undone: {undone}");
        }
    }

    /// An edit of the art starts the pins of the same list again where they are, and the selected one stays selected.
    #[test]
    fn an_edit_of_the_art_keeps_the_selected_pin() {
        let mut r = Rig::new();
        let ids = r.sel.objects.clone();
        let pins = [(120.0, 120.0), (180.0, 180.0)].map(Point::from).map(|p| PuppetPin { rest: p, at: p, angle: None });
        warp_from_rest(&mut r.doc, &ids, pins.to_vec(), 3.0).unwrap();
        r.drag((120.0, 120.0), (126.0, 120.0), Mods::default());
        assert_eq!(r.pins()[0], PuppetPin { at: Point::new(126.0, 120.0), ..pins[0] });
        r.doc.node_mut(ids[0]).unwrap().transform(Affine::translate((1.0, 0.0)), false);
        let again = PuppetPin { rest: Point::new(126.0, 120.0), at: Point::new(126.0, 120.0), angle: None };
        assert_eq!(rest_and_pins(&r.doc, &ids).unwrap().1, Some(vec![again, pins[1]]));
        assert!(r.overlays().iter().any(|o| matches!(o, Overlay::Anchor { p, filled: true, .. } if *p == Point::new(126.0, 120.0))));
        r.key(ToolKey::Delete);
        assert_eq!(r.pins(), pins[1..]);
    }

    /// A list that replaces one with a pin left out keeps the selection only when its first pins are those that
    /// were shown.
    #[test]
    fn a_replaced_pin_list_keeps_the_selection_of_the_same_pins_only() {
        let mut r = Rig::new();
        let id = add_symbol_instance(&mut r.doc, Rect::new(300.0, 300.0, 500.0, 340.0));
        r.sel.objects = vec![id];
        let pins = [450.0, 350.0].map(|x| Point::new(x, 320.0)).map(|p| PuppetPin { rest: p, at: p, angle: None });
        warp_from_rest(&mut r.doc, &[id], pins.to_vec(), 3.0).unwrap();
        let wide = r.doc.symbols[0].art.clone();
        let narrow = craft_geom::shapes::rectangle(Rect::new(300.0, 300.0, 400.0, 340.0));
        r.doc.symbols[0].art = Arc::new(Node::path(r.doc.alloc_id(), narrow, vectorcraft_doc::Appearance::default_art()));
        r.click(350.0, 320.0, Mods::default());
        assert_eq!(r.tool.selected, vec![0]);
        let short = r.doc.clone();
        warp_from_rest(&mut r.doc, &[id], pins[1..].to_vec(), 3.0).unwrap();
        assert!(r.claims(ToolKey::Delete), "the pin that was shown");
        r.doc = short;
        r.doc.symbols[0].art = wide;
        warp_from_rest(&mut r.doc, &[id], pins.to_vec(), 3.0).unwrap();
        assert!(r.key(ToolKey::Delete).is_empty(), "another pin has its number");
        assert_eq!(r.pins(), pins);
        assert!(r.tool.selected.is_empty());
    }

    /// Changing the bounds of an instance's art restarts its pins. Editing another symbol keeps them.
    #[test]
    fn an_edit_of_the_symbol_starts_the_pins_on_its_instance_again() {
        let mut r = Rig::new();
        let layer = r.doc.layers[0].id;
        for name in ["Art", "Other"] {
            let path = craft_geom::shapes::rectangle(Rect::new(300.0, 300.0, 400.0, 340.0));
            let art = Arc::new(Node::path(r.doc.alloc_id(), path, vectorcraft_doc::Appearance::default_art()));
            r.doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: name.into(), art });
        }
        let id = r.doc.alloc_id();
        let xf = craft_geom::Affine::IDENTITY;
        r.doc.insert(Some(layer), 0, Node::new(id, NodeKind::SymbolInstance { symbol: "Art".into(), xf })).unwrap();
        let rest = r.doc.node_arc(id).cloned().unwrap();
        let pin = PuppetPin { rest: Point::new(350.0, 320.0), at: Point::new(360.0, 320.0), angle: None };
        warp_from_rest(&mut r.doc, &[id], vec![pin], 3.0).unwrap();
        let warped = r.doc.node_arc(id).cloned().unwrap();
        let wide = craft_geom::shapes::rectangle(Rect::new(300.0, 300.0, 420.0, 340.0));
        let wide = Arc::new(Node::path(r.doc.alloc_id(), wide, vectorcraft_doc::Appearance::default_art()));
        r.doc.symbols[1].art = wide.clone();
        assert_eq!(rest_and_pins(&r.doc, &[id]), Some((vec![rest], Some(vec![pin]))));
        r.doc.symbols[0].art = wide;
        let again = PuppetPin { rest: pin.at, ..pin };
        assert_eq!(rest_and_pins(&r.doc, &[id]), Some((vec![warped], Some(vec![again]))));
    }

    fn add_symbol_instance(doc: &mut Document, bounds: Rect) -> NodeId {
        let art = craft_geom::shapes::rectangle(bounds);
        let art = Arc::new(Node::path(doc.alloc_id(), art, vectorcraft_doc::Appearance::default_art()));
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Art".into(), art });
        let id = doc.alloc_id();
        let layer = doc.layers[0].id;
        let xf = craft_geom::Affine::IDENTITY;
        doc.insert(Some(layer), 0, Node::new(id, NodeKind::SymbolInstance { symbol: "Art".into(), xf })).unwrap();
        id
    }

    #[test]
    fn a_quarter_turn_keeps_a_narrow_instances_size() {
        let mut doc = Document::new(400.0, 400.0);
        let original = Rect::new(100.0, 100.0, 110.0, 300.0);
        let id = add_symbol_instance(&mut doc, original);
        let center = original.center();
        let pin = PuppetPin { rest: center, at: center, angle: Some(std::f64::consts::FRAC_PI_2) };
        // Both angle constraints fit in the mesh, but the old 10 pt x step reached left of it.
        warp_from_rest(&mut doc, &[id], vec![pin], 3.0).unwrap();
        let turned = bounds_as_whole(doc.node(id).unwrap(), &doc.symbol_boxes()).unwrap();
        assert!((turned.width() - original.height()).abs() < 0.5, "{turned:?}");
        assert!((turned.height() - original.width()).abs() < 0.5, "{turned:?}");
    }

    #[test]
    fn a_fill_edit_keeps_the_rest_shape_target_and_angle() {
        let mut doc = Document::new(400.0, 400.0);
        let id = add_symbol_instance(&mut doc, Rect::new(100.0, 100.0, 200.0, 200.0));
        let rest = doc.node_arc(id).cloned().unwrap();
        let pin = PuppetPin { rest: Point::new(150.0, 150.0), at: Point::new(160.0, 140.0), angle: Some(0.5) };
        warp_from_rest(&mut doc, &[id], vec![pin], 3.0).unwrap();
        let art = Arc::make_mut(&mut doc.symbols[0].art);
        art.appearance.set_fill(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK));
        assert_eq!(rest_and_pins(&doc, &[id]), Some((vec![rest], Some(vec![pin]))));
    }

    #[test]
    fn an_edit_that_changes_only_the_rest_box_restarts_the_pins() {
        use craft_geom::Affine;

        let mut doc = Document::new(400.0, 400.0);
        let id = add_symbol_instance(&mut doc, Rect::new(-10.0, -20.0, 10.0, 20.0));
        let rest = vec![doc.node_arc(id).cloned().unwrap()];
        // Use exact coefficients for a scaled 45 degree turn so swapping width and height
        // leaves both result extents equal to the sum of width and height.
        let xf = Affine::new([1.0, 1.0, -1.0, 1.0, 100.0, 100.0]);
        doc.node_mut(id).unwrap().kind = NodeKind::SymbolInstance { symbol: "Art".into(), xf };
        let result = vec![doc.node_arc(id).cloned().unwrap()];
        let pin = PuppetPin { rest: Point::ZERO, at: Point::new(100.0, 100.0), angle: Some(std::f64::consts::FRAC_PI_4) };
        let boxes = boxes_of(&result, &doc);
        let rest_boxes = boxes_of(&rest, &doc);
        doc.puppet = Some(Arc::new(PuppetPins {
            ids: vec![id],
            rest: rest.clone(),
            result: result.clone(),
            boxes: boxes.clone(),
            rest_boxes: rest_boxes.clone(),
            pins: vec![pin],
        }));
        assert_eq!(rest_and_pins(&doc, &[id]), Some((rest.clone(), Some(vec![pin]))));
        let path = craft_geom::shapes::rectangle(Rect::new(-20.0, -10.0, 20.0, 10.0));
        let art_id = doc.symbols[0].art.id;
        doc.symbols[0].art = Arc::new(Node::path(art_id, path, vectorcraft_doc::Appearance::default_art()));
        assert_eq!(boxes_of(&result, &doc), boxes);
        assert_ne!(boxes_of(&rest, &doc), rest_boxes);
        let restarted = PuppetPin { rest: pin.at, angle: Some(0.0), ..pin };
        assert_eq!(rest_and_pins(&doc, &[id]), Some((result, Some(vec![restarted]))));
    }
}
