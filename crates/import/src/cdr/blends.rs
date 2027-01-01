//! A drawing's blends as live blends (Object > Blend): the objects a blend runs between become its
//! key objects, bottom to top, and its settings the blend's options.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_cdr::model::{self as cd, BlendColors, BlendSteps, Geometry, Object};
use kurbo::{Affine, CubicBez, ParamCurve, Point};
use vectorcraft_doc::appearance::AppearanceItem;
use vectorcraft_doc::blend::{Spine, blend_layout_line, blend_steps, member_pairs_of, point_of};
use vectorcraft_doc::geom::{PathData, SubPath};
use vectorcraft_doc::live::{BlendEase, BlendEaseType, BlendSpacing, BlendSpec};
use vectorcraft_doc::{Node, NodeId, NodeKind};

use super::room::Room;
use super::shapes::{Builder, affine, in_range, outline_of, with_flags};

/// The budget for key copies, searches along blend paths, and flattened spine points.
pub(super) const MAX_COPIES: usize = 1 << 23;

/// The steps of each chain of blends, front to back, by the address of the chain's front object in
/// the drawing.
pub(super) type Chains = HashMap<*const Object, Vec<BlendSteps>>;

/// A key object of a blend being made.
#[derive(Clone)]
struct Key {
    node: Arc<Node>,
    /// The anchor its outline is paired from; `None` for an object that is not one shape.
    start: Option<u32>,
    /// A hidden copy of an object that shows in the blend below or beside the blend.
    copy: bool,
    /// Text or a bitmap that a shadow wrapped in a group.
    shadow_wrapped: bool,
}

/// The chains of `blends`, for [`Builder::join_blend`] to find.
pub(super) fn chains(d: &cd::Drawing, blends: &[cd::BlendChain]) -> Chains {
    blends.iter().filter_map(|chain| Some((std::ptr::from_ref(chain.objects(d)?.first()?), chain.steps.clone()))).collect()
}

impl Builder {
    /// Puts a live blend in place of the last nodes of `out` when the first of `objects` (front to
    /// back) is the front object of a chain. `starts` holds how many nodes `out` had before each of
    /// `objects` was mapped: one more after an object that made a node.
    pub(super) fn join_blend(&mut self, objects: &[Object], starts: &[usize], out: &mut Vec<Arc<Node>>, to_doc: Affine) {
        let Some(steps) = objects.first().and_then(|o| self.blends.get(&std::ptr::from_ref(o)).cloned()) else { return };
        let (Some(ends), Some(starts)) = (objects.get(..=steps.len()), starts.get(..=steps.len())) else { return };
        let (Some(&from), end) = (starts.last(), out.len()) else { return };
        if from > end {
            return;
        }
        let mut nodes = out.split_off(from).into_iter();
        // The count before the next object up, or after the front one.
        let after = starts.iter().rev().skip(1).copied().chain([end]);
        let keys: Vec<Option<Arc<Node>>> =
            starts.iter().rev().zip(after).map(|(&before, after)| if after > before { nodes.next() } else { None }).collect();
        out.extend(self.blend(ends, &keys, &steps, to_doc));
    }

    /// The live blends of the chain of `ends` (front to back), whose nodes are `keys` (bottom to
    /// top, `None` for an object left out), with `steps` (front to back) between them. A live blend
    /// has the same options between all its key objects, so the chain becomes one blend for each run
    /// of equal settings, and a blend above another has its own hidden copy of the object the two
    /// share. Where the steps show a fill that an object hides ([`Self::fills_in_steps`]), their blend
    /// has a hidden copy of the object with that fill, and the object itself is not in the blend.
    fn blend(&mut self, ends: &[Object], keys: &[Option<Arc<Node>>], steps: &[BlendSteps], to_doc: Affine) -> Vec<Arc<Node>> {
        self.blends_approximated |=
            steps.iter().any(|s| s.rotation != 0.0 || s.colors != BlendColors::Direct || s.object_acceleration != 0.0 || s.color_acceleration != 0.0);
        let mut out = Vec::new();
        // The run of objects so far, and the steps between its last two.
        let mut run: Vec<Key> = Vec::new();
        let mut below: Option<&BlendSteps> = None;
        // The steps above each object; the front one has none.
        let above = steps.iter().rev().map(Some).chain([None]);
        for (i, (o, above)) in ends.iter().rev().zip(above).enumerate() {
            let object = |at: usize| keys.get(at).and_then(Option::as_ref);
            let Some(node) = object(i) else {
                self.blend_steps_lost = true;
                out.extend(self.finish_run(std::mem::take(&mut run), below, to_doc));
                below = None;
                continue;
            };
            let shadow_wrapped = matches!(o, Object::Text(_) | Object::Image(_)) && matches!(node.kind, NodeKind::Group { clip: false, .. });
            let key = Key { node: Arc::clone(node), start: start_of(o, node, to_doc), copy: false, shadow_wrapped };
            let fills_below = self.fills_in_steps(node, i.checked_sub(1).and_then(object));
            if !fills_below.is_empty() && !run.is_empty() {
                // The blend below ends at a copy, and the object goes above it.
                self.push_copy(&mut run, &key, &fills_below);
                out.extend(self.finish_run(std::mem::take(&mut run), below, to_doc));
            }
            let fills_above = self.fills_in_steps(node, object(i + 1));
            let splits = !run.is_empty() && below.zip(above).is_some_and(|(below, above)| !same_settings(below, above));
            run.push(key.clone());
            if splits || !fills_above.is_empty() {
                out.extend(self.finish_run(std::mem::take(&mut run), below, to_doc));
                self.push_copy(&mut run, &key, &fills_above);
            }
            below = above;
        }
        // The steps of the last run, which end at the front object.
        out.extend(self.finish_run(run, steps.first(), to_doc));
        out
    }

    /// The objects of `node` with a hidden fill that the steps between it and `other` show: its open
    /// paths that blend with a shape that has a closed subpath, since those steps are closed. A closed
    /// subpath that draws only a point leaves the steps open.
    fn fills_in_steps(&self, node: &Node, other: Option<&Arc<Node>>) -> HashSet<NodeId> {
        let mut found = HashSet::new();
        if let Some(other) = other.filter(|_| self.open_fills_hidden) {
            find_fills_in_steps(node, other, &mut found);
        }
        found
    }

    /// Adds to `run` a hidden copy of the object of `key` that shows the `fills` of its objects. The
    /// steps that would start or end at the copy are left out when it can't be made.
    fn push_copy(&mut self, run: &mut Vec<Key>, key: &Key, fills: &HashSet<NodeId>) {
        match self.shared_copy(&key.node, fills) {
            Some(node) => run.push(Key { node, copy: true, ..*key }),
            None => self.blend_steps_lost = true,
        }
    }

    /// Take `cost` from [`Self::blend_copies_left`]; `None`, and nothing taken, when it has less.
    fn take_copies(&mut self, cost: usize) -> Option<()> {
        let left = self.blend_copies_left.checked_sub(cost);
        self.blend_copies_cut |= left.is_none();
        self.blend_copies_left = left?;
        Some(())
    }

    /// A hidden copy of the mapped key that shows the `fills` of its objects, charged to the blend copy
    /// budget and to what the document may still get. `None` when the document has no room for the
    /// copy and its blend together.
    fn shared_copy(&mut self, node: &Node, fills: &HashSet<NodeId>) -> Option<Arc<Node>> {
        self.take_copies(vectorcraft_doc::pattern::art_size(node))?;
        let Room { anchors, objects } = Room::of(node);
        if !self.take_room(anchors, objects.saturating_add(1)) {
            return None;
        }
        self.give_back(Room { anchors: 0, objects: 1 });
        let filled = (!fills.is_empty()).then(|| {
            let mut filled = node.clone();
            show_fills(&mut filled, fills);
            filled
        });
        let mut copy = self.doc.reid(filled.as_ref().unwrap_or(node));
        copy.visible = false;
        if filled.is_some() {
            self.filled_copies.insert(copy.id);
        }
        Some(Arc::new(copy))
    }

    /// One live blend of `keys` (bottom to top) with the settings of `steps`; the objects alone,
    /// without a copy, when there is only one, when the steps are hidden and an object is not, or
    /// when the document has no room for the blend.
    fn finish_run(&mut self, mut keys: Vec<Key>, steps: Option<&BlendSteps>, to_doc: Affine) -> Vec<Arc<Node>> {
        let shows = keys.iter().any(|key| !key.copy && key.node.visible);
        let steps = match steps.filter(|_| keys.len() > 1) {
            Some(steps) if !(steps.flags.hidden && shows) && self.take_room(0, 1) => steps,
            lost => {
                self.blend_steps_lost |= lost.is_some();
                let (copies, keys): (Vec<Key>, Vec<Key>) = keys.into_iter().partition(|key| key.copy);
                for copy in copies {
                    self.give_back(Room::of(&copy.node));
                }
                return keys.into_iter().map(|key| key.node).collect();
            }
        };
        let flags = cd::Flags { locked: steps.flags.locked && keys.iter().all(|key| key.node.locked), ..steps.flags };
        self.blend_step_locks_lost |= steps.flags.locked && !flags.locked;
        if flags.hidden {
            // The blend hides its objects with its steps, and showing it shows them all.
            for key in keys.iter_mut().filter(|key| !key.copy) {
                Arc::make_mut(&mut key.node).visible = true;
            }
        }
        self.shared_copies.extend(keys.iter().filter(|key| key.copy).map(|key| key.node.id));
        self.blends_approximated |= keys.iter().any(|key| key.shadow_wrapped);
        if !self.shadows.is_empty() && !self.blend_shadows {
            for key in &keys {
                key.node.walk(&mut |node| self.blend_shadows |= node.appearance.effects.iter().any(|effect| effect.visible));
                if self.blend_shadows {
                    break;
                }
            }
        }
        let (children, mut starts): (Vec<Arc<Node>>, Vec<Option<u32>>) = keys.into_iter().map(|key| (key.node, key.start)).unzip();
        if starts.iter().all(Option::is_none) {
            starts.clear();
        }
        let mut spec = BlendSpec {
            spacing: BlendSpacing::Steps(u32::from(steps.count)),
            ease: ease(steps.object_acceleration),
            color_shift: color_shift(steps.color_acceleration),
            starts,
            ..BlendSpec::default()
        };
        // Fixed step counts do not need the spine.
        self.blend_steps_lost |= blend_steps(&children, &spec).iter().any(|&n| n < usize::from(steps.count));
        if let Some(path) = &steps.path {
            match self.path_spine(path, &children, to_doc) {
                Some((spine, anchors)) => (spec.spine, spec.key_anchors) = (Some(spine), anchors),
                None => self.blends_approximated = true,
            }
        }
        // Only a stored spine spreads the steps unevenly, so the straight lines are stored as one.
        if spec.spine.is_none()
            && !spec.ease.is_linear()
            && let Some(line) = blend_layout_line(&children, &spec).filter(Spine::has_length)
        {
            if self.take_room(line.anchor_count(), 0) {
                spec.key_anchors = (0..children.len()).map_while(|i| u32::try_from(i).ok()).collect();
                spec.spine = Some(line);
            } else {
                self.blends_approximated = true;
            }
        }
        // The drawing's steps are ordinary objects, so translucent ones show through each other: the
        // blend is no knockout group.
        let blend = Node::new(self.doc.alloc_id(), NodeKind::Blend { children, spec: Box::new(spec) });
        vec![with_flags(Arc::new(blend), flags)]
    }

    /// The path that the steps between `keys` follow, with an anchor at the point nearest each key's
    /// center, and those anchors. `None` when two keys are nearest the same point, or the path does
    /// not fit the document, what it may still get, or what blends may still copy.
    fn path_spine(&mut self, path: &Arc<cd::BlendPath>, keys: &[Arc<Node>], to_doc: Affine) -> Option<(PathData, Vec<u32>)> {
        // The search for the nearest point reads the whole path for each key, and each key can add an
        // anchor to it.
        let segments = self.blend_path_cost(path);
        self.take_copies(segments.saturating_add(keys.len()).saturating_mul(keys.len()))?;
        let (mut outline, _) = outline_of(&path.geometry, to_doc * affine(&path.matrix))?;
        if !in_range(&outline) {
            return None;
        }
        let centers: Vec<Point> = keys.iter().map(|n| n.geometric_bounds().map(|b| b.center())).collect::<Option<_>>()?;
        let (part, ..) = outline.nearest(*centers.first()?)?;
        let mut spine = PathData::single(outline.subpaths.swap_remove(part));
        let mut anchors: Vec<usize> = Vec::with_capacity(keys.len());
        for &center in &centers {
            let (_, segment, t, projected, _) = spine.nearest(center)?;
            let line = spine.subpaths.first_mut()?;
            let next = (segment + 1) % line.anchors.len();
            let curve = line.segment(segment);
            let near = [(segment, 0.0..t), (next, t..1.0)]
                .into_iter()
                .map(|(at, piece)| (at, piece, line.anchors[at].p))
                .filter(|(_, piece, anchor)| stays_near(curve.subsegment(piece.clone()), *anchor))
                .min_by(|a, b| a.2.distance(projected).total_cmp(&b.2.distance(projected)));
            let at = if let Some((at, ..)) = near {
                at
            } else {
                let at = line.insert_anchor(segment, t);
                for before in anchors.iter_mut().filter(|a| **a >= at) {
                    *before += 1;
                }
                at
            };
            if anchors.contains(&at) {
                return None;
            }
            self.blends_approximated |= center.distance(line.anchors.get(at)?.p) > SPINE_TOLERANCE_PT;
            anchors.push(at);
        }
        // Drawing moves the pinned anchors and handles to the key centers.
        let mut drawn = spine.subpaths.first()?.clone();
        for (&at, center) in anchors.iter().zip(centers) {
            let anchor = &mut drawn.anchors[at];
            anchor.translate(center - anchor.p);
        }
        self.take_copies(flatten_cost(&drawn))?;
        let anchors = anchors.into_iter().map(|a| u32::try_from(a).ok()).collect::<Option<_>>()?;
        self.take_room(spine.anchor_count(), 0).then_some((spine, anchors))
    }

    /// Count the subpaths and segments of each shared blend path once.
    fn blend_path_cost(&mut self, path: &Arc<cd::BlendPath>) -> usize {
        *self.blend_path_costs.entry(Arc::as_ptr(path)).or_insert_with(|| match &path.geometry {
            Geometry::Path(p) => super::segments_cost(p),
            Geometry::Rect { .. } | Geometry::Ellipse { .. } => 8,
        })
    }
}

/// Adds to `found` the objects that [`Builder::fills_in_steps`] gives for a blend of `node` and `other`.
fn find_fills_in_steps(node: &Node, other: &Node, found: &mut HashSet<NodeId>) {
    if let Some(pairs) = member_pairs_of(node, other) {
        for pair in pairs {
            if let (Some(member), Some(paired)) = pair {
                find_fills_in_steps(member, paired, found);
            }
        }
        return;
    }
    let closes_steps = other.path_data().is_some_and(|path| path.subpaths.iter().any(|sub| sub.closed && point_of(sub).is_none()));
    if closes_steps && node.appearance.items.iter().any(|item| item.is_fill() && !item.visible()) {
        found.insert(node.id);
    }
}

/// Shows the fills of the objects `ids` of `node`.
fn show_fills(node: &mut Node, ids: &HashSet<NodeId>) {
    if ids.contains(&node.id) {
        for item in &mut node.appearance.items {
            if let AppearanceItem::Fill(fill) = item {
                fill.visible = true;
            }
        }
    }
    for child in node.children_mut().into_iter().flatten() {
        show_fills(Arc::make_mut(child), ids);
    }
}

/// Estimate the points from flattening the spine at 0.1 pt.
fn flatten_cost(spine: &SubPath) -> usize {
    (0..spine.segment_count())
        .map(|i| {
            if spine.segment_is_line(i) {
                return 1;
            }
            let c = spine.segment(i);
            let length = c.p0.distance(c.p1) + c.p1.distance(c.p2) + c.p2.distance(c.p3);
            ((length / 0.1).sqrt().ceil() as usize).max(1)
        })
        .fold(1, usize::saturating_add)
}

/// How far, in points, the piece of a path between a point and an anchor may go from the anchor for the
/// point to count as the anchor.
const NEAR_ANCHOR_PT: f64 = 1e-3;

/// Whether all of `piece` is within [`NEAR_ANCHOR_PT`] of `anchor`. The parameter does not tell: on a line
/// without handles it is about the square root of the share of the length.
fn stays_near(piece: CubicBez, anchor: Point) -> bool {
    [piece.p0, piece.p1, piece.p2, piece.p3].iter().all(|p| p.distance(anchor) <= NEAR_ANCHOR_PT)
}

/// How far off the path of a blend, in points, a key object's center may lie without a warning. The
/// document moves the anchor for the object to that center and bends the path with it.
const SPINE_TOLERANCE_PT: f64 = 0.5;

/// Whether the live blend made for the steps `a` also fits `b`: turns and hue sweeps, which no live
/// blend has, do not count. The path of a blend is shared by the steps that follow it, so two paths
/// are compared by address.
fn same_settings(a: &BlendSteps, b: &BlendSteps) -> bool {
    let path = match (&a.path, &b.path) {
        (Some(p), Some(q)) => Arc::ptr_eq(p, q),
        (None, None) => true,
        _ => false,
    };
    path && a.count == b.count && a.object_acceleration == b.object_acceleration && a.color_acceleration == b.color_acceleration && a.flags == b.flags
}

/// The anchor of `node`, made from `o`, that its outline is paired from: the first point of a path, the
/// corner of a rectangle at its origin, along its height, and the middle of the side of an ellipse's
/// box at its origin, along its width. `None` for an object that is not one shape.
fn start_of(o: &Object, node: &Node, to_doc: Affine) -> Option<u32> {
    let Object::Shape(s) = o else { return None };
    // A shadow wrapper counts its sole child's anchors from zero.
    let node = if let NodeKind::Group { children, clip: false } = &node.kind
        && let [child] = children.as_slice()
    {
        child.as_ref()
    } else {
        node
    };
    let at = match &s.geometry {
        Geometry::Path(_) => return Some(0),
        Geometry::Rect { w, h, radii: [.., radius] } => {
            let most = w.abs().min(h.abs()) / 2.0;
            Point::new(0.0, h.signum() * if radius.is_finite() { radius.max(0.0).min(most) } else { 0.0 })
        }
        Geometry::Ellipse { w, .. } => Point::new(w / 2.0, 0.0),
    };
    let at = to_doc * affine(&s.matrix) * at;
    let anchors = node.path_data()?.subpaths.first()?.anchors.iter().enumerate();
    let (i, _) = anchors.min_by(|(_, a), (_, b)| a.p.distance_squared(at).total_cmp(&b.p.distance_squared(at)))?;
    u32::try_from(i).ok()
}

/// Where an acceleration puts the middle step, from 0 at the back object to 1 at the front one
/// ([`BlendSteps::object_acceleration`]).
fn middle(acceleration: f64) -> f64 {
    let ln_factor = 25.0 * acceleration * 1.3_f64.ln();
    if ln_factor == 0.0 { 0.5 } else { (ln_factor.exp_m1() / 2.0).ln_1p() / ln_factor }
}

/// The easing whose middle step lies nearest that of `acceleration`.
fn ease(acceleration: f64) -> BlendEase {
    let off = middle(acceleration) - 0.5;
    // Fully eased, the middle step lies a quarter of the way off the middle.
    let ramp = (off.abs() * 4.0).min(1.0);
    match off.total_cmp(&0.0) {
        std::cmp::Ordering::Greater => BlendEase { kind: BlendEaseType::Out, ramp },
        std::cmp::Ordering::Less => BlendEase { kind: BlendEaseType::In, ramp },
        std::cmp::Ordering::Equal => BlendEase::default(),
    }
}

/// The color shift ([`BlendSpec::color_shift`]) whose middle step has the color nearest that of
/// `acceleration`.
fn color_shift(acceleration: f64) -> f64 {
    if acceleration == 0.0 {
        return 0.0;
    }
    let exponent = middle(acceleration).ln() / 0.5_f64.ln();
    (50.0 * exponent.log2()).clamp(-100.0, 100.0)
}

#[cfg(test)]
mod tests {
    use craft_cdr::Limits;
    use craft_cdr::synth::{self, BlendSettings, V, chunk, list};
    use vectorcraft_color::Paint;
    use vectorcraft_doc::Document;
    use vectorcraft_doc::blend::{MAX_BLEND_STEPS, blend_expand};

    use super::super::room::tests::reads_within;
    use super::super::shapes::is_open;
    use super::super::{
        BLEND_STEP_LOCKS_LOST, BLEND_STEPS_LOST, BLENDS_APPROXIMATED, BLENDS_FILLED, BLENDS_SPLIT, OPEN_FILLS_HIDDEN, UNBLENDED, UNSUPPORTED_OBJECTS,
        blend_warnings, import,
    };
    use super::*;

    /// A square of `w` points numbered `number`, with its bottom left corner `w` points right of the
    /// page's center, times `scale`.
    fn square_scaled(v: V, number: u32, w: f64, scale: f64) -> synth::Node {
        synth::numbered(synth::object(v, 1, &[(30, v.rect(w, w, 0.0))], Some([scale, 0.0, 0.0, scale, w, 0.0])), number)
    }

    /// A square with no scaling.
    fn square(v: V, number: u32, w: f64) -> synth::Node {
        square_scaled(v, number, w, 1.0)
    }

    /// The numbered steps of a blend with the given settings.
    fn blend(v: V, number: u32, settings: BlendSettings) -> synth::Node {
        synth::blend(v, number, &[(3000, settings.record())])
    }

    /// A drawing of `version` with one layer of `objects`, front to back, and the link table `links`.
    fn file(version: u16, links: &[[u32; 5]], objects: Vec<synth::Node>) -> Vec<u8> {
        let v = V(version);
        let mut doc = vec![synth::mcfg(v, 612.0, 792.0)];
        if !links.is_empty() {
            doc.push(synth::link_table(links));
        }
        let page = synth::page(false, vec![synth::layer(v, [0, 0, 0, 0x98], "L", objects)]);
        synth::file_of(version, vec![list(b"doc ", doc), page])
    }

    /// A drawing of version 16 with one layer of `objects`, front to back, and the fills 1 to 4, each
    /// less red than the one before.
    fn red_file(objects: Vec<synth::Node>) -> Vec<u8> {
        let v = V(1600);
        let fill = |(id, red)| chunk(b"fild", v.fill(id, &synth::color(5, [0, 0, red, 0])));
        let fills = (1..).zip([250, 200, 150, 100]).map(fill).collect();
        let page = synth::page(false, vec![synth::layer(v, [0, 0, 0, 0x98], "L", objects)]);
        synth::file_of(1600, vec![list(b"doc ", vec![synth::mcfg(v, 612.0, 792.0), list(b"filt", fills)]), page])
    }

    /// The objects of the only layer, bottom to top.
    fn art(doc: &Document) -> &[Arc<Node>] {
        let [layer] = doc.layers.as_slice() else { panic!("{:?}", doc.layers) };
        layer.children().unwrap()
    }

    /// The keys and options of a live blend.
    fn parts(n: &Node) -> (&[Arc<Node>], &BlendSpec) {
        let NodeKind::Blend { children, spec } = &n.kind else { panic!("not a blend: {:?}", n.kind) };
        (children, spec)
    }

    /// The width of an object rounded to the nearest point.
    fn width(n: &Node) -> i64 {
        n.geometric_bounds().unwrap().width().round() as i64
    }

    /// The rounded widths of the objects in order.
    fn widths(nodes: &[Arc<Node>]) -> Vec<i64> {
        nodes.iter().map(|n| width(n)).collect()
    }

    /// Equal settings keep the chain in one blend, with keys paired from their origin corners and the object beside it left alone.
    #[test]
    fn a_chain_with_equal_settings_opens_as_one_live_blend() {
        let v = V(1600);
        let even = BlendSettings::even(20);
        let objects = vec![square(v, 1, 10.0), blend(v, 7, even), square(v, 2, 30.0), blend(v, 8, even), square(v, 3, 50.0), square(v, 4, 70.0)];
        let (doc, warnings) = import(&file(1600, &[], objects)).unwrap();
        assert_eq!(warnings, Vec::<String>::new());
        let [behind, blended] = art(&doc) else { panic!("{:?}", art(&doc)) };
        assert_eq!(width(behind), 70);
        let (keys, spec) = parts(blended);
        assert_eq!(widths(keys), [50, 30, 10]);
        assert_eq!(blend_steps(keys, spec), [20, 20]);
        assert_eq!((spec.spine.as_ref(), spec.starts.len()), (None, 3));
        for (key, start) in keys.iter().zip(&spec.starts) {
            let at = vectorcraft_doc::blend::start_point(key, start.unwrap() as usize).unwrap();
            let bounds = key.geometric_bounds().unwrap();
            assert!(at.distance(Point::new(bounds.x0, bounds.y1)) < 1e-6, "{at:?} {bounds:?}");
        }
    }

    /// An ellipse is paired from the middle of its box's side at the origin.
    #[test]
    fn an_ellipse_starts_at_its_bottom_middle() {
        let shape = cd::Shape::new(Geometry::Ellipse { w: 40.0, h: 20.0 }, cd::Matrix::IDENTITY, None, None);
        let (path, _) = outline_of(&shape.geometry, Affine::FLIP_Y).unwrap();
        let node = Node::path(vectorcraft_doc::NodeId(1), path, Default::default());
        let start = start_of(&Object::Shape(Box::new(shape)), &node, Affine::FLIP_Y).unwrap();
        let at = vectorcraft_doc::blend::start_point(&node, start as usize).unwrap();
        assert!(at.distance(Point::new(20.0, 0.0)) < 1e-6, "{at:?}");
    }

    /// A chain whose blends have different step counts opens as a blend for each, each with its own
    /// step count and a copy of the object they share.
    #[test]
    fn a_chain_with_different_step_counts_opens_as_separate_blends() {
        let v = V(1600);
        let objects = vec![
            square(v, 1, 10.0),
            blend(v, 7, BlendSettings::even(9)),
            square(v, 2, 30.0),
            blend(v, 8, BlendSettings::even(4)),
            square(v, 3, 50.0),
        ];
        let bytes = file(1600, &[], objects);
        let (doc, warnings) = import(&bytes).unwrap();
        assert_eq!(warnings, [BLENDS_SPLIT]);
        let [below, above] = art(&doc) else { panic!("{:?}", art(&doc)) };
        let ((back, back_spec), (front, front_spec)) = (parts(below), parts(above));
        assert_eq!((widths(back), blend_steps(back, back_spec)), (vec![50, 30], vec![4]));
        assert_eq!((widths(front), blend_steps(front, front_spec)), (vec![30, 10], vec![9]));
        assert_ne!(back.last().unwrap().id, front.first().unwrap().id);
        // The shared object shows once, in the blend below, and every step shows.
        let shown = |keys, spec| blend_expand(keys, spec).iter().map(|n| n.visible).collect::<Vec<_>>();
        assert_eq!(shown(back, back_spec), [true; 6]);
        assert_eq!(shown(front, front_spec), [vec![false], vec![true; 10]].concat());

        // Without room for the copy, the front steps are left out and every object stays.
        let read = craft_cdr::read_with_blends(&bytes, Limits::default()).unwrap();
        let mut b = Builder::new();
        b.blend_copies_left = 0;
        b.blends = chains(&read.drawing, &read.blends);
        let doc = b.document(&read.drawing);
        assert_eq!((b.blend_steps_lost, b.blend_copies_cut, b.shared_copies.len()), (true, true, 0));
        let [below, above] = art(&doc) else { panic!("{:?}", art(&doc)) };
        assert_eq!((widths(parts(below).0), width(above)), (vec![50, 30], 10));
    }

    /// Three squares in a chain of two blends with different step counts.
    fn split_chain(v: V) -> Vec<synth::Node> {
        vec![square(v, 1, 10.0), blend(v, 7, BlendSettings::even(9)), square(v, 2, 30.0), blend(v, 8, BlendSettings::even(4)), square(v, 3, 50.0)]
    }

    /// A curve of two lines with the fill `number`, `number` times 30 points right of the page's center.
    /// It is open for O, closed for C, closed without a length for P, and a point-sized live ellipse for E.
    fn curve(v: V, number: u32, shape: char) -> synth::Node {
        let x = 30.0 * f64::from(number);
        if shape == 'E' {
            let ellipse = synth::object(v, 2, &[(20, number.to_le_bytes().to_vec()), (30, vec![0; 20])], Some([1.0, 0.0, 0.0, 1.0, x, 0.0]));
            return synth::numbered(ellipse, number);
        }
        let (start, end) = if shape == 'O' { (0x00, 0x40) } else { (0x08, 0x48) };
        let size = if shape == 'P' { 0.0 } else { 10.0 };
        let points = v.points(&[(x, 0.0, start), (x + size, 0.0, 0x40), (x + size, size, end)]);
        synth::numbered(synth::object(v, 3, &[(20, number.to_le_bytes().to_vec()), (30, points)], None), number)
    }

    /// A chain for [`red_file`] of a [`curve`] for each of `shapes`, back to front, with the fills from 1
    /// on. The blends between them have `counts` steps.
    fn curve_chain(shapes: &str, counts: [u16; 2]) -> Vec<synth::Node> {
        let v = V(1600);
        let mut objects = Vec::new();
        for (number, shape) in (1..).zip(shapes.chars()) {
            if let Some(below) = objects.len().checked_sub(1) {
                objects.push(blend(v, 10 + number, BlendSettings::even(counts[below / 2])));
            }
            objects.push(curve(v, number, shape));
        }
        objects.reverse();
        objects
    }

    /// A drawing with a blend of four steps between two groups, each of a [`curve`] in front of another:
    /// an open one and a closed one in the front group, and `back_curve` and an open one in the back
    /// group.
    fn group_blend_file(back_curve: char) -> Vec<u8> {
        let v = V(1600);
        let group = |number, curves: Vec<synth::Node>| synth::numbered(list(b"grp ", curves), number);
        let front = group(11, vec![curve(v, 1, 'O'), curve(v, 2, 'C')]);
        let back = group(12, vec![curve(v, 3, back_curve), curve(v, 4, 'O')]);
        red_file(vec![front, blend(v, 13, BlendSettings::even(4)), back])
    }

    /// The curves of `nodes`, bottom to top: C for a closed one and O for an open one, with a star when
    /// its fill shows. Blends are in brackets, groups in parentheses, and a minus is before what is
    /// hidden.
    fn curves(nodes: &[Arc<Node>]) -> String {
        let letter = |n: &Node| match (is_open(n.path_data().unwrap()), n.appearance.has_visible_fill()) {
            (true, true) => "O*".to_owned(),
            (true, false) => "O".to_owned(),
            (false, true) => "C*".to_owned(),
            (false, false) => "C".to_owned(),
        };
        let name = |n: &Arc<Node>| match (&n.kind, n.children()) {
            (NodeKind::Blend { .. }, Some(keys)) => format!("[{}]", curves(keys)),
            (_, Some(members)) => format!("({})", curves(members)),
            (_, None) => letter(n),
        };
        let names: Vec<String> = nodes.iter().map(|n| if n.visible { name(n) } else { format!("-{}", name(n)) }).collect();
        names.concat()
    }

    /// How red the fill of `n` is, also a hidden one.
    fn red_component(n: &Node) -> f32 {
        match n.appearance.fill_paint() {
            Paint::Solid { color, .. } => color.to_rgb()[0],
            paint => panic!("{paint:?}"),
        }
    }

    /// The steps between a closed and an open curve are filled with the colors between the two fills,
    /// from a hidden copy of the open curve, and the open curve itself shows in its place without its
    /// fill. The steps between two open curves are not filled.
    #[test]
    fn steps_beside_an_open_curve_show_the_fill_it_hides() {
        for (shapes, counts, expected, warnings) in [
            ("CO", [4, 4], "[C*-O*]O", vec![OPEN_FILLS_HIDDEN, BLENDS_FILLED]),
            ("OC", [4, 4], "O[-O*C*]", vec![OPEN_FILLS_HIDDEN, BLENDS_FILLED]),
            ("COC", [4, 9], "[C*-O*]O[-O*C*]", vec![OPEN_FILLS_HIDDEN, BLENDS_FILLED]),
            ("COO", [4, 4], "[C*-O*][OO]", vec![OPEN_FILLS_HIDDEN, BLENDS_FILLED]),
            ("CCO", [4, 4], "[C*C*-O*]O", vec![OPEN_FILLS_HIDDEN, BLENDS_FILLED]),
            ("CCO", [4, 9], "[C*C*][-C*-O*]O", vec![OPEN_FILLS_HIDDEN, BLENDS_SPLIT, BLENDS_FILLED]),
            ("OO", [4, 4], "[OO]", vec![OPEN_FILLS_HIDDEN]),
        ] {
            let (doc, found) = import(&red_file(curve_chain(shapes, counts))).unwrap();
            assert_eq!(curves(art(&doc)), expected, "{shapes} {counts:?}");
            assert_eq!(found, warnings, "{shapes} {counts:?}");
            for blended in art(&doc).iter().filter(|n| matches!(n.kind, NodeKind::Blend { .. })) {
                let (keys, spec) = parts(blended);
                let closed = keys.iter().any(|key| !is_open(key.path_data().unwrap()));
                let drawn = blend_expand(keys, spec);
                let steps: Vec<&Node> = drawn.iter().filter(|n| keys.iter().all(|key| key.id != n.id)).collect();
                assert_eq!(steps.len(), blend_steps(keys, spec).iter().sum::<usize>(), "{expected}");
                let filled: Vec<bool> = steps.iter().map(|n| n.visible && n.appearance.has_visible_fill()).collect();
                assert_eq!(filled, vec![closed; steps.len()], "{expected}");
                let reds: Vec<f32> = drawn.iter().map(red_component).collect();
                assert!(reds.len() > keys.len() && reds.windows(2).all(|pair| pair[0] > pair[1]), "{expected}: {reds:?}");
            }
        }

        // The steps beside a point stay open, so they show no fill.
        for shapes in ["PO", "EO"] {
            let (doc, warnings) = import(&red_file(curve_chain(shapes, [4, 4]))).unwrap();
            assert_eq!(curves(art(&doc)), "[C*O]", "{shapes}");
            assert_eq!(warnings, [OPEN_FILLS_HIDDEN], "{shapes}");
            let (keys, spec) = parts(&art(&doc)[0]);
            if shapes == "EO" {
                assert!(matches!(&keys[0].kind, NodeKind::Path { live: Some(_), .. }));
            }
            let drawn = blend_expand(keys, spec);
            assert_eq!(drawn.len(), 6, "{shapes}");
            assert!(drawn[1..5].iter().all(|n| is_open(n.path_data().unwrap()) && !n.appearance.has_visible_fill()), "{shapes}");
        }
    }

    /// Without work left or room for every filled copy that a blend needs, its steps are left out, every
    /// object stays, and a copy that was made gives its room back.
    #[test]
    fn steps_without_room_for_the_filled_copy_are_left_out() {
        for (shapes, left) in [("CO", "C*O"), ("OC", "OC*")] {
            let read = craft_cdr::read_with_blends(&red_file(curve_chain(shapes, [4, 4])), Limits::default()).unwrap();
            for (copies, anchors) in [(0, Room::FULL.anchors), (MAX_COPIES, 6)] {
                let mut b = Builder::new();
                (b.blend_copies_left, b.room.anchors) = (copies, anchors);
                b.blends = chains(&read.drawing, &read.blends);
                let mut doc = b.document(&read.drawing);
                assert_eq!(curves(art(&doc)), left, "{copies} {anchors}");
                assert_eq!(blend_warnings(&mut b, &mut doc), [BLEND_STEPS_LOST], "{copies} {anchors}");
            }
        }

        // The two groups take six objects, and the other four are room for one copy with a blend.
        let read = craft_cdr::read_with_blends(&group_blend_file('C'), Limits::default()).unwrap();
        for copies in [MAX_COPIES, 0] {
            let mut b = Builder::new();
            b.blend_copies_left = copies;
            b.room.objects = 10;
            b.blends = chains(&read.drawing, &read.blends);
            let mut doc = b.document(&read.drawing);
            assert_eq!(curves(art(&doc)), "(OC*)(C*O)", "{copies}");
            assert_eq!(blend_warnings(&mut b, &mut doc), [BLEND_STEPS_LOST], "{copies}");
            assert_eq!(b.room.objects, 4, "{copies}");
        }
    }

    /// With room for one more object after the curves, the blend of the two closed curves is made and
    /// the filled copy of the open curve is not.
    #[test]
    fn a_filled_copy_leaves_room_for_the_blend_of_the_other_curves() {
        for (shapes, expected) in [("CCO", "[C*C*]O"), ("OCC", "O[C*C*]")] {
            let read = craft_cdr::read_with_blends(&red_file(curve_chain(shapes, [4, 4])), Limits::default()).unwrap();
            let mut b = Builder::new();
            b.room.objects = 4;
            b.blends = chains(&read.drawing, &read.blends);
            let mut doc = b.document(&read.drawing);
            assert_eq!(curves(art(&doc)), expected, "{shapes}");
            let (keys, spec) = parts(&art(&doc)[usize::from(shapes == "OCC")]);
            assert_eq!(blend_steps(keys, spec), [4], "{shapes}");
            assert_eq!(b.room.objects, 0, "{shapes}");
            assert_eq!(blend_warnings(&mut b, &mut doc), [BLEND_STEPS_LOST], "{shapes}");
        }
    }

    /// In a blend of two groups, the copy of a group shows only the fills of its open curves that blend
    /// with closed ones.
    #[test]
    fn steps_between_groups_show_the_fills_hidden_beside_closed_curves() {
        for (back_curve, expected) in [('O', "(OO)[-(O*O)(C*O)]"), ('C', "(OC*)[-(O*C*)-(C*O*)](C*O)")] {
            let (doc, warnings) = import(&group_blend_file(back_curve)).unwrap();
            assert_eq!(curves(art(&doc)), expected);
            assert_eq!(warnings, [OPEN_FILLS_HIDDEN, BLENDS_FILLED]);

            let (keys, spec) = parts(&art(&doc)[1]);
            let drawn = blend_expand(keys, spec);
            assert_eq!(drawn.len(), 6);
            for step in &drawn[1..5] {
                assert!(step.visible);
                assert_eq!(curves(step.children().unwrap()), if back_curve == 'C' { "C*C*" } else { "C*O" });
            }
            if back_curve == 'C' {
                for member in 0..2 {
                    let reds: Vec<_> = drawn.iter().map(|group| red_component(&group.children().unwrap()[member])).collect();
                    assert!(reds.windows(2).all(|pair| pair[0] < pair[1]), "{reds:?}");
                }
            }
        }

        // The nested back group pairs once, leaving the extra front curve without a counterpart.
        let v = V(1600);
        let group = |number, members: Vec<synth::Node>| synth::numbered(list(b"grp ", members), number);
        let front = group(11, vec![curve(v, 2, 'O'), group(14, vec![curve(v, 1, 'O')])]);
        let back = group(12, vec![group(15, vec![curve(v, 3, 'C')])]);
        let (doc, _) = import(&red_file(vec![front, blend(v, 13, BlendSettings::even(4)), back])).unwrap();
        assert_eq!(curves(art(&doc)), "[((C*))-((O*)O)]((O)O)");
    }

    /// The blends, their hidden copies and their paths count: the saved document reads back with
    /// what the import took, and not with one anchor or one object less.
    #[test]
    fn blends_take_what_their_saved_document_is_read_with() {
        let v = V(2500);
        let eased = BlendSettings { objects: 1.3_f64.powi(5), ..BlendSettings::even(1) };
        for (what, bytes, taken) in [
            ("split", file(1600, &[], split_chain(V(1600))), 6),
            ("open curve", red_file(curve_chain("CO", [4, 4])), 4),
            ("path", path_blend_file((200.0, 5.0)), 4),
            ("eased", file(2500, &[], vec![square(v, 1, 10.0), blend(v, 7, eased), square(v, 2, 30.0)]), 3),
        ] {
            let read = craft_cdr::read_with_blends(&bytes, Limits::default()).unwrap();
            let mut b = Builder::new();
            b.blends = chains(&read.drawing, &read.blends);
            let doc = b.document(&read.drawing);
            let (anchors, objects) = (Room::FULL.anchors - b.room.anchors, Room::FULL.objects - b.room.objects);
            assert_eq!(objects, taken, "{what}");
            let objects = objects + doc.layers.len();
            assert!(reads_within(&doc, anchors, objects), "{what}");
            assert!(!reads_within(&doc, anchors - 1, objects), "{what}: anchors");
            assert!(!reads_within(&doc, anchors, objects - 1), "{what}: objects");
        }
    }

    /// A blend without room for itself or for its copy leaves its steps out, keeps every object and
    /// takes nothing.
    #[test]
    fn a_blend_past_what_a_saved_document_may_hold_leaves_its_objects() {
        let read = craft_cdr::read_with_blends(&file(1600, &[], split_chain(V(1600))), Limits::default()).unwrap();
        // The squares take 12 anchors and 3 objects, each blend an object, and the copy 4 anchors and an object.
        for (room, kinds, left) in [
            (Room { anchors: 12, objects: 3 }, vec![false, false, false], Room { anchors: 0, objects: 0 }),
            (Room { anchors: 15, objects: 9 }, vec![true, false], Room { anchors: 3, objects: 5 }),
            (Room { anchors: 16, objects: 5 }, vec![true, false], Room { anchors: 4, objects: 1 }),
            (Room { anchors: 16, objects: 6 }, vec![true, true], Room { anchors: 0, objects: 0 }),
        ] {
            let mut b = Builder::new();
            b.room = room;
            b.blends = chains(&read.drawing, &read.blends);
            let doc = b.document(&read.drawing);
            let blends: Vec<bool> = art(&doc).iter().map(|n| matches!(n.kind, NodeKind::Blend { .. })).collect();
            let whole = kinds == [true, true];
            assert_eq!((blends, b.room), (kinds, left), "{room:?}");
            assert_eq!((b.blend_steps_lost, b.shared_copies.len()), (!whole, usize::from(whole)), "{room:?}");
            assert_eq!(b.notes.contains(&craft_cdr::Warning::TooDeep), !whole, "{room:?}");
        }
    }

    /// A blend whose path has no room keeps its steps on a straight line.
    #[test]
    fn a_blend_path_past_what_a_saved_document_may_hold_is_left_out() {
        let read = craft_cdr::read_with_blends(&path_blend_file((200.0, 5.0)), Limits::default()).unwrap();
        let mut b = Builder::new();
        // The three squares and the blend, with one anchor left for the path.
        b.room = Room { anchors: 13, objects: 4 };
        b.blends = chains(&read.drawing, &read.blends);
        let doc = b.document(&read.drawing);
        let [_, blended] = art(&doc) else { panic!("{:?}", art(&doc)) };
        assert_eq!((&parts(blended).1.spine, b.blends_approximated, b.blend_steps_lost), (&None, true, false));
        assert_eq!(b.room, Room { anchors: 1, objects: 0 });
    }

    /// An outer split charges for the inner blends and their hidden key and keeps all shown objects when it runs out of room.
    #[test]
    fn nested_split_chains_charge_for_mapped_keys() {
        /// The widths of the visible leaves under the given nodes, in order.
        fn shown_widths(nodes: &[Arc<Node>]) -> Vec<i64> {
            nodes.iter().filter(|n| n.visible).flat_map(|n| n.children().map_or_else(|| vec![width(n)], |kids| shown_widths(kids))).collect()
        }

        let v = V(1600);
        let (few, many) = (BlendSettings::even(4), BlendSettings::even(9));
        let shared =
            synth::numbered(list(b"grp ", vec![square(v, 1, 10.0), blend(v, 7, many), square(v, 2, 30.0), blend(v, 8, few), square(v, 3, 50.0)]), 4);
        let objects = vec![square(v, 5, 20.0), blend(v, 9, many), shared, blend(v, 10, few), square(v, 6, 60.0)];
        let read = craft_cdr::read_with_blends(&file(1600, &[], objects), Limits::default()).unwrap();
        let mut b = Builder::new();
        // The inner copy costs 5, leaving 22 for a group that costs 23 with its hidden key.
        b.blend_copies_left = 27;
        b.blends = chains(&read.drawing, &read.blends);
        let mut doc = b.document(&read.drawing);
        assert_eq!(blend_warnings(&mut b, &mut doc), [BLENDS_SPLIT, BLEND_STEPS_LOST]);
        let [below, above] = art(&doc) else { panic!("{:?}", art(&doc)) };
        let (keys, spec) = parts(below);
        let [_, group] = keys else { panic!("{keys:?}") };
        let [inner_back, inner_front] = group.children().unwrap().as_slice() else { panic!("{group:?}") };
        assert_eq!(
            [spec.spacing, parts(inner_back).1.spacing, parts(inner_front).1.spacing],
            [BlendSpacing::Steps(4), BlendSpacing::Steps(4), BlendSpacing::Steps(9)]
        );
        assert!(above.path_data().is_some());
        assert_eq!(shown_widths(art(&doc)), [60, 50, 30, 10, 20]);
    }

    /// An object acceleration places the middle step where the drawing does, and the settings that a
    /// live blend only comes near to or does not have are named.
    #[test]
    fn an_acceleration_moves_the_steps_along_the_line_between_the_objects() {
        let v = V(2500);
        let settings = BlendSettings { objects: 1.3_f64.powi(5), ..BlendSettings::even(1) };
        let (doc, warnings) = import(&file(2500, &[], vec![square(v, 1, 10.0), blend(v, 7, settings), square(v, 2, 30.0)])).unwrap();
        assert_eq!(warnings, [BLENDS_APPROXIMATED]);
        let [blended] = art(&doc) else { panic!("{:?}", art(&doc)) };
        let (keys, spec) = parts(blended);
        let drawn = blend_expand(keys, spec);
        let centers: Vec<Point> = drawn.iter().map(|n| n.geometric_bounds().unwrap().center()).collect();
        let [back, step, front] = centers.as_slice() else { panic!("{centers:?}") };
        let along = (step.x - back.x) / (front.x - back.x);
        assert!((along - middle(0.2)).abs() < 1e-3, "{along}");

        // A turn alone leaves the steps where they are.
        let turned = BlendSettings { rotation: 90.0, ..BlendSettings::even(1) };
        let (doc, warnings) = import(&file(2500, &[], vec![square(v, 1, 10.0), blend(v, 7, turned), square(v, 2, 30.0)])).unwrap();
        assert_eq!(warnings, [BLENDS_APPROXIMATED]);
        assert_eq!(parts(&art(&doc)[0]).1.spine, None);
    }

    /// A square centered at `x` and `y` in the drawing.
    fn square_centered(v: V, number: u32, w: f64, x: f64, y: f64) -> synth::Node {
        synth::numbered(synth::object(v, 1, &[(30, v.rect(w, w, 0.0))], Some([1.0, 0.0, 0.0, 1.0, x - w / 2.0, y - w / 2.0])), number)
    }

    /// A blend along a square's outline with its back key at (200, 15) and its front key at `front`.
    fn path_blend_file(front: (f64, f64)) -> Vec<u8> {
        let v = V(1600);
        let objects = vec![
            square_centered(v, 1, 10.0, front.0, front.1),
            blend(v, 7, BlendSettings::even(4)),
            square_centered(v, 2, 30.0, 200.0, 15.0),
            square(v, 5, 200.0),
        ];
        file(1600, &[[0x20, 7, 1, 2, 5]], objects)
    }

    /// The steps follow the path when the key centers lie on it.
    #[test]
    fn a_blend_follows_its_path_from_the_points_nearest_its_objects() {
        let (doc, warnings) = import(&path_blend_file((200.0, 5.0))).unwrap();
        // The reader names the spread along the path, which it does not read.
        assert_eq!(warnings, [UNSUPPORTED_OBJECTS]);
        let [_, blended] = art(&doc) else { panic!("{:?}", art(&doc)) };
        let (keys, spec) = parts(blended);
        let anchors = &spec.spine.as_ref().unwrap().subpaths.first().unwrap().anchors;
        assert_eq!(spec.key_anchors.len(), 2);
        for (key, &at) in keys.iter().zip(&spec.key_anchors) {
            let center = key.geometric_bounds().unwrap().center();
            assert!(anchors[at as usize].p.distance(center) < 1e-3, "{anchors:?} {center:?}");
        }
    }

    /// An object off the path keeps the blend live on it, and the warnings name the difference.
    #[test]
    fn a_key_off_the_path_warns_and_keeps_the_live_spine() {
        let (doc, warnings) = import(&path_blend_file((190.0, 5.0))).unwrap();
        assert_eq!(warnings, [UNSUPPORTED_OBJECTS, BLENDS_APPROXIMATED]);
        let [_, blended] = art(&doc) else { panic!("{:?}", art(&doc)) };
        let (_, spec) = parts(blended);
        assert!(spec.spine.is_some());
        assert_eq!(spec.key_anchors.len(), 2);
    }

    /// A blend keeps its keys and steps without a spine when its keys meet the same path point, also but for a tenth of
    /// what counts as the same, or its budget is spent.
    #[test]
    fn an_unusable_path_leaves_a_live_straight_blend() {
        let beside = NEAR_ANCHOR_PT / 10.0;
        for (front, budget) in
            [((190.0, 15.0), MAX_COPIES), ((190.0, 15.0 + beside), MAX_COPIES), ((190.0, 15.0 - beside), MAX_COPIES), ((200.0, 5.0), 0)]
        {
            let read = craft_cdr::read_with_blends(&path_blend_file(front), Limits::default()).unwrap();
            let mut b = Builder::new();
            b.blend_copies_left = budget;
            b.blends = chains(&read.drawing, &read.blends);
            let mut doc = b.document(&read.drawing);
            assert_eq!(blend_warnings(&mut b, &mut doc), [BLENDS_APPROXIMATED]);
            let [_, blended] = art(&doc) else { panic!("{:?}", art(&doc)) };
            let (keys, spec) = parts(blended);
            assert_eq!((widths(keys), spec.spacing, blend_steps(keys, spec)), (vec![30, 10], BlendSpacing::Steps(4), vec![4]));
            assert_eq!((&spec.spine, spec.key_anchors.as_slice()), (&None, &[] as &[u32]));
        }
    }

    /// A long cubic with one key at its start and one just beyond it.
    fn long_path_blend_file() -> Vec<u8> {
        let v = V(1600);
        let points = v.points(&[(0.0, 0.0, 0), (108_000.0, 0.0, 0xc0), (216_000.0, 108_000.0, 0xc0), (324_000.0, 0.0, 0x80)]);
        let path = synth::numbered(synth::object(v, 3, &[(30, points)], None), 5);
        let objects = vec![square_centered(v, 1, 10.0, 0.15, 0.0), blend(v, 7, BlendSettings::even(4)), square_centered(v, 2, 30.0, 0.0, 0.0), path];
        file(1600, &[[0x20, 7, 1, 2, 5]], objects)
    }

    /// A blend stays live and straight when the search fits but flattening does not.
    #[test]
    fn a_spine_over_the_flattening_budget_falls_back() {
        let read = craft_cdr::read_with_blends(&long_path_blend_file(), Limits::default()).unwrap();
        let mut b = Builder::new();
        b.blend_copies_left = 20;
        b.blends = chains(&read.drawing, &read.blends);
        let mut doc = b.document(&read.drawing);
        assert_eq!(blend_warnings(&mut b, &mut doc), [BLENDS_APPROXIMATED]);
        let [_, blended] = art(&doc) else { panic!("{:?}", art(&doc)) };
        let (keys, spec) = parts(blended);
        assert!(spec.spine.is_none());
        assert_eq!(blend_steps(keys, spec), [4]);
    }

    /// A small curve parameter can still put a key far enough from the endpoint for its own anchor.
    #[test]
    fn a_key_near_the_start_of_a_long_curve_gets_its_own_anchor() {
        let (doc, warnings) = import(&long_path_blend_file()).unwrap();
        assert_eq!(warnings, [UNSUPPORTED_OBJECTS]);
        let [_, blended] = art(&doc) else { panic!("{:?}", art(&doc)) };
        let (keys, spec) = parts(blended);
        let anchors = &spec.spine.as_ref().unwrap().subpaths[0].anchors;
        let [back, front] = spec.key_anchors.as_slice() else { panic!("{:?}", spec.key_anchors) };
        assert_ne!(back, front);
        for (key, &at) in keys.iter().zip(&spec.key_anchors) {
            assert!(anchors[at as usize].p.distance(key.geometric_bounds().unwrap().center()) < NEAR_ANCHOR_PT);
        }
    }

    /// On an edge so short that both of its anchors are near, each key takes the anchor nearer to it.
    #[test]
    fn keys_at_both_ends_of_a_tiny_edge_take_their_own_anchors() {
        let v = V(1600);
        let edge = NEAR_ANCHOR_PT * 0.6;
        let points = v.points(&[(0.0, 0.0, 0), (edge, 0.0, 0x40), (100.0, 0.0, 0x40), (100.0, 100.0, 0x40)]);
        let path = synth::numbered(synth::object(v, 3, &[(30, points)], None), 5);
        let objects = vec![square_centered(v, 1, 10.0, edge, 0.0), blend(v, 7, BlendSettings::even(4)), square_centered(v, 2, 30.0, 0.0, 0.0), path];
        let (doc, _) = import(&file(1600, &[[0x20, 7, 1, 2, 5]], objects)).unwrap();
        let [_, blended] = art(&doc) else { panic!("{:?}", art(&doc)) };
        let (_, spec) = parts(blended);
        assert_eq!(spec.spine.as_ref().map(|s| s.subpaths[0].anchors.len()), Some(4));
        assert_eq!(spec.key_anchors, [0, 1]);
    }

    /// A path on one pair splits a chain with equal step counts and the shared key shows in only one blend.
    #[test]
    fn a_chain_with_one_path_opens_as_separate_blends() {
        let v = V(1600);
        let even = BlendSettings::even(4);
        let objects = vec![
            square(v, 1, 10.0),
            blend(v, 7, even),
            square_centered(v, 2, 30.0, 200.0, 15.0),
            blend(v, 8, even),
            square_centered(v, 3, 50.0, 200.0, 25.0),
            square(v, 5, 200.0),
        ];
        let (doc, warnings) = import(&file(1600, &[[0x10, 7, 1, 2, 0], [0x20, 8, 2, 3, 5]], objects)).unwrap();
        assert_eq!(warnings, [UNSUPPORTED_OBJECTS, BLENDS_SPLIT]);
        let [_, below, above] = art(&doc) else { panic!("{:?}", art(&doc)) };
        let ((back, back_spec), (front, front_spec)) = (parts(below), parts(above));
        let keys = |nodes: &[Arc<Node>]| nodes.iter().map(|n| (width(n), n.visible)).collect::<Vec<_>>();
        assert_eq!((keys(back), keys(front)), (vec![(50, true), (30, true)], vec![(30, false), (10, true)]));
        assert_eq!((blend_steps(back, back_spec), blend_steps(front, front_spec)), (vec![4], vec![4]));
        assert_eq!((back_spec.spine.is_some(), front_spec.spine.as_ref()), (true, None));
    }

    /// A chain past the step limit keeps its count and warns, and a group leaves its fellow keys' starts intact.
    #[test]
    fn steps_past_the_limit_of_a_live_blend_are_named() {
        let v = V(1600);
        let asked = 999;
        for (pairs, cut) in [(2, false), (MAX_BLEND_STEPS / usize::from(asked) + 1, true)] {
            let mut objects = vec![synth::numbered(list(b"grp ", vec![square(v, 1000, 10.0), square(v, 1001, 20.0)]), 1001)];
            for i in 0..pairs {
                objects.extend([blend(v, 2000 + i as u32, BlendSettings::even(asked)), square(v, 3000 + i as u32, 30.0)]);
            }
            let (doc, warnings) = import(&file(1600, &[], objects)).unwrap();
            assert_eq!(warnings.contains(&BLEND_STEPS_LOST.to_string()), cut, "{warnings:?}");
            let [blended] = art(&doc) else { panic!("{:?}", art(&doc)) };
            let (keys, spec) = parts(blended);
            assert_eq!((keys.len(), spec.spacing), (pairs + 1, BlendSpacing::Steps(u32::from(asked))));
            let (group, shapes) = spec.starts.split_last().unwrap();
            assert_eq!((*group, shapes.len(), shapes.iter().flatten().count()), (None, pairs, pairs));
        }
    }

    /// A blend stays live and hidden when all its parts are hidden, also beside an open curve that shows, and leaves the
    /// surviving objects when its steps cannot show.
    #[test]
    fn blends_whose_steps_cannot_show_leave_their_objects() {
        let v = V(1600);
        let even = || blend(v, 7, BlendSettings::even(4));
        let hide = |n| synth::flagged(n, [0, 1, 0, 0x18]);
        let open = |front, steps, back| import(&file(1600, &[], vec![front, steps, back])).unwrap();

        let (doc, warnings) = open(square(v, 1, 10.0), hide(even()), square(v, 2, 30.0));
        assert_eq!((widths(art(&doc)), warnings), (vec![30, 10], vec![BLEND_STEPS_LOST.to_string()]));

        let (doc, warnings) = open(square_scaled(v, 1, 10.0, 1e9), even(), square(v, 2, 30.0));
        assert_eq!(widths(art(&doc)), [30]);
        assert!(warnings.contains(&BLEND_STEPS_LOST.to_string()), "{warnings:?}");

        let (doc, warnings) = open(hide(square(v, 1, 10.0)), hide(even()), hide(square(v, 2, 30.0)));
        assert_eq!(warnings, Vec::<String>::new());
        let [blended] = art(&doc) else { panic!("{:?}", art(&doc)) };
        let shown: Vec<bool> = parts(blended).0.iter().map(|n| n.visible).collect();
        assert_eq!((blended.visible, shown), (false, vec![true, true]));

        let (doc, warnings) = import(&red_file(vec![curve(v, 1, 'O'), hide(even()), hide(curve(v, 2, 'C'))])).unwrap();
        assert_eq!(curves(art(&doc)), "-[C*-O*]O");
        assert_eq!(warnings, [OPEN_FILLS_HIDDEN, BLENDS_FILLED]);
    }

    /// An object left out ends the blend on each side of it, and the rest of the chain stays live.
    #[test]
    fn a_chain_keeps_the_blends_beside_an_object_left_out() {
        let v = V(1600);
        let even = BlendSettings::even(4);
        // The object at `far` lies past the document's range.
        let open = |far: usize| {
            let mut objects = Vec::new();
            for i in 0..5 {
                let scale = if i == far { 1e9 } else { 1.0 };
                objects.push(square_scaled(v, 1 + i as u32, 10.0 * (i + 1) as f64, scale));
                if i < 4 {
                    objects.push(blend(v, 11 + i as u32, even));
                }
            }
            import(&file(1600, &[], objects)).unwrap()
        };
        for (far, expected) in [(0, vec![vec![50, 40, 30, 20]]), (2, vec![vec![50, 40], vec![20, 10]]), (4, vec![vec![40, 30, 20, 10]])] {
            let (doc, warnings) = open(far);
            assert!(warnings.contains(&BLEND_STEPS_LOST.to_string()), "{far}: {warnings:?}");
            let chains: Vec<Vec<i64>> = art(&doc).iter().map(|n| widths(parts(n).0)).collect();
            assert_eq!(chains, expected, "{far}");
        }
    }

    /// Locked steps lock the blend when its objects are locked and warn when a key stays editable.
    #[test]
    fn locked_steps_leave_unlocked_objects_editable() {
        let v = V(1600);
        let lock = |n| synth::flagged(n, [0x10, 0, 0, 0x18]);
        let steps = || lock(blend(v, 7, BlendSettings::even(4)));
        let (front, back) = (square(v, 1, 10.0), square(v, 2, 30.0));
        for (front, back, locked) in [(front.clone(), lock(back.clone()), false), (lock(front), lock(back), true)] {
            let (doc, warnings) = import(&file(1600, &[], vec![front, steps(), back])).unwrap();
            let expected = if locked { vec![] } else { vec![BLEND_STEP_LOCKS_LOST] };
            assert_eq!(warnings, expected);
            let [blended] = art(&doc) else { panic!("{:?}", art(&doc)) };
            let keys: Vec<bool> = parts(blended).0.iter().map(|n| n.locked).collect();
            assert_eq!((blended.locked, keys), (locked, vec![true, locked]));
        }
    }

    /// A blend in groups keeps its steps up to the depth a document holds and leaves its objects in
    /// its place one group deeper.
    #[test]
    fn a_blend_nested_too_deep_leaves_its_objects() {
        /// The counts of blend and path nodes under these nodes.
        fn count(nodes: &[Arc<Node>]) -> [usize; 2] {
            nodes.iter().fold([0, 0], |[blends, paths], n| {
                let [b, p] = n.children().map_or([0, 0], |kids| count(kids));
                [blends + b + usize::from(matches!(n.kind, NodeKind::Blend { .. })), paths + p + usize::from(n.path_data().is_some())]
            })
        }
        let v = V(1600);
        // Around the blend's objects are the layer, the groups and the blend.
        let room = vectorcraft_doc::MAX_DEPTH - 3;
        for (groups, blends) in [(room, 1), (room + 1, 0)] {
            let inner = vec![square(v, 1, 10.0), blend(v, 7, BlendSettings::even(4)), square(v, 2, 30.0)];
            let grouped = (0..groups).fold(inner, |kids, _| vec![list(b"grp ", kids)]);
            let (doc, warnings) = import(&file(1600, &[], grouped)).unwrap();
            assert_eq!(count(art(&doc)), [blends, 2], "{groups}");
            assert_eq!(warnings.contains(&UNBLENDED.to_string()), blends == 0, "{groups}: {warnings:?}");
        }
        // Blends of a split chain that are taken apart leave out the hidden copy too.
        for (groups, counts, expected) in [(room, [2, 4], [BLENDS_SPLIT]), (room + 1, [0, 3], [UNBLENDED])] {
            let grouped = (0..groups).fold(split_chain(v), |kids, _| vec![list(b"grp ", kids)]);
            let (doc, warnings) = import(&file(1600, &[], grouped)).unwrap();
            assert_eq!(count(art(&doc)), counts, "{groups}");
            assert_eq!(warnings, expected, "{groups}");
        }
        // So does one beside an open curve, which keeps its hidden fill.
        let grouped = (0..=room).fold(curve_chain("CO", [4, 4]), |kids, _| vec![list(b"grp ", kids)]);
        let (doc, warnings) = import(&red_file(grouped)).unwrap();
        assert_eq!(curves(art(&doc)).trim_matches(['(', ')']), "C*O");
        assert_eq!(warnings, [OPEN_FILLS_HIDDEN, UNBLENDED]);
    }

    /// A positive acceleration moves the middle step toward the front object and a negative one
    /// toward the back one, equally far, in place and in color.
    #[test]
    fn an_acceleration_moves_the_middle_step_as_far_as_the_drawing_does() {
        // ln((1 + f) / 2) / ln f with f = 1.3 ^ 5, below what a full ramp and shift reach.
        let f = 1.3_f64.powi(5);
        let expected = ((1.0 + f) / 2.0).ln() / f.ln();
        for (acceleration, expected) in [(0.2, expected), (-0.2, 1.0 - expected), (0.0, 0.5)] {
            let spec = BlendSpec { ease: ease(acceleration), color_shift: color_shift(acceleration), ..BlendSpec::default() };
            assert!((spec.ease.apply(0.5) - expected).abs() < 1e-9, "{acceleration}: {:?}", spec.ease);
            assert!((spec.color_position(0.5) - expected).abs() < 1e-9, "{acceleration}: {}", spec.color_shift);
        }
        // The strongest accelerations reach past the options' ranges.
        assert_eq!(ease(1.0), BlendEase { kind: BlendEaseType::Out, ramp: 1.0 });
        assert_eq!(color_shift(1.0), -100.0);
    }
}
