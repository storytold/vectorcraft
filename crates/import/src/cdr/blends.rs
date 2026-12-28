//! A drawing's blends as live blends (Object > Blend): the objects a blend runs between become its
//! key objects, bottom to top, and its settings the blend's options.

use std::collections::HashMap;
use std::sync::Arc;

use craft_cdr::model::{self as cd, BlendColors, BlendSteps, Geometry, Object};
use kurbo::{Affine, Point};
use vectorcraft_doc::blend::{Spine, blend_layout_line, blend_steps};
use vectorcraft_doc::geom::PathData;
use vectorcraft_doc::live::{BlendEase, BlendEaseType, BlendSpacing, BlendSpec};
use vectorcraft_doc::{Node, NodeKind};

use super::shapes::{Builder, affine, in_range, outline_of, with_flags};

/// The most that blends copy: what one copy of each object two blends share takes
/// ([`super::copy_cost`]), and the points of the paths that blends follow, read once for each object
/// of the blend.
pub(super) const MAX_COPIES: usize = 1 << 23;

/// The steps of each chain of blends, front to back, by the address of the chain's front object in
/// the drawing.
pub(super) type Chains = HashMap<*const Object, Vec<BlendSteps>>;

/// A key object of a blend being made.
struct Key {
    node: Arc<Node>,
    /// The anchor its outline is paired from; `None` for an object that is not one shape.
    start: Option<u32>,
    /// A hidden copy of the object shared with the blend below, which shows it.
    copy: bool,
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
        let keys = starts.iter().rev().zip(after).map(|(&before, after)| if after > before { nodes.next() } else { None }).collect();
        out.extend(self.blend(ends, keys, &steps, to_doc));
    }

    /// The live blends of the chain of `ends` (front to back), whose nodes are `keys` (bottom to
    /// top, `None` for an object left out), with `steps` (front to back) between them. A live blend
    /// has the same options between all its key objects, so the chain becomes one blend for each run
    /// of equal settings, and a blend above another has its own hidden copy of the object the two
    /// share.
    fn blend(&mut self, ends: &[Object], keys: Vec<Option<Arc<Node>>>, steps: &[BlendSteps], to_doc: Affine) -> Vec<Arc<Node>> {
        self.blends_approximated |=
            steps.iter().any(|s| s.rotation != 0.0 || s.colors != BlendColors::Direct || s.object_acceleration != 0.0 || s.color_acceleration != 0.0);
        let mut out = Vec::new();
        // The run of objects so far, and the steps between its last two.
        let mut run: Vec<Key> = Vec::new();
        let mut below: Option<&BlendSteps> = None;
        // The steps above each object; the front one has none.
        let above = steps.iter().rev().map(Some).chain([None]);
        for ((o, node), above) in ends.iter().rev().zip(keys).zip(above) {
            let Some(node) = node else {
                self.blend_steps_lost = true;
                out.extend(self.finish_run(std::mem::take(&mut run), below, to_doc));
                below = None;
                continue;
            };
            let start = start_of(o, &node, to_doc);
            if let (Some(below), Some(above)) = (below, above)
                && !same_settings(below, above)
                && !run.is_empty()
            {
                let shared = Arc::clone(&node);
                run.push(Key { node, start, copy: false });
                out.extend(self.finish_run(std::mem::take(&mut run), Some(below), to_doc));
                match self.shared_copy(o, &shared) {
                    Some(node) => run.push(Key { node, start, copy: true }),
                    None => self.blend_steps_lost = true,
                }
            } else {
                run.push(Key { node, start, copy: false });
            }
            below = above;
        }
        // The steps of the last run, which end at the front object.
        out.extend(self.finish_run(run, steps.first(), to_doc));
        out
    }

    /// A hidden copy of the mapped key, charged to the blend copy budget.
    fn shared_copy(&mut self, o: &Object, node: &Node) -> Option<Arc<Node>> {
        self.blend_copies_left = self.blend_copies_left.checked_sub(super::copy_cost(std::slice::from_ref(o)))?;
        let mut copy = self.doc.reid(node);
        copy.visible = false;
        Some(Arc::new(copy))
    }

    /// One live blend of `keys` (bottom to top) with the settings of `steps`; the objects alone,
    /// without a copy, when there is only one, or when the steps are hidden and an object is not.
    fn finish_run(&mut self, mut keys: Vec<Key>, steps: Option<&BlendSteps>, to_doc: Affine) -> Vec<Arc<Node>> {
        let shows = keys.iter().any(|key| !key.copy && key.node.visible);
        let steps = match steps.filter(|_| keys.len() > 1) {
            Some(steps) if !(steps.flags.hidden && shows) => steps,
            hidden => {
                self.blend_steps_lost |= hidden.is_some();
                return keys.into_iter().filter(|key| !key.copy).map(|key| key.node).collect();
            }
        };
        // Locked steps lock the blend when they do not lock an object that the drawing leaves
        // unlocked.
        let flags = cd::Flags { locked: steps.flags.locked && keys.iter().all(|key| key.node.locked), ..steps.flags };
        if flags.hidden {
            // The blend hides its objects with its steps, and showing it shows them all.
            for key in keys.iter_mut().filter(|key| !key.copy) {
                Arc::make_mut(&mut key.node).visible = true;
            }
        }
        self.blends_split |= keys.iter().any(|key| key.copy);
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
            spec.key_anchors = (0..children.len()).map_while(|i| u32::try_from(i).ok()).collect();
            spec.spine = Some(line);
        }
        // A live blend draws fewer steps than it asks for past its limit on them all together.
        self.blend_steps_lost |= blend_steps(&children, &spec).iter().any(|&n| n < usize::from(steps.count));
        // The drawing's steps are ordinary objects, so translucent ones show through each other: the
        // blend is no knockout group.
        let blend = Node::new(self.doc.alloc_id(), NodeKind::Blend { children, spec: Box::new(spec) });
        vec![with_flags(Arc::new(blend), flags)]
    }

    /// The path that the steps between `keys` follow, with an anchor at the point nearest each key's
    /// center, and those anchors. `None` when two keys are nearest the same point, or the path does
    /// not fit the document or what blends may still copy.
    fn path_spine(&mut self, path: &cd::BlendPath, keys: &[Arc<Node>], to_doc: Affine) -> Option<(PathData, Vec<u32>)> {
        // The search for the nearest point reads the whole path for each key, and each key can add an
        // anchor to it.
        let segments = match &path.geometry {
            Geometry::Path(p) => super::segments_cost(p),
            Geometry::Rect { .. } | Geometry::Ellipse { .. } => 8,
        };
        self.blend_copies_left = self.blend_copies_left.checked_sub(segments.saturating_add(keys.len()).saturating_mul(keys.len()))?;
        let (mut outline, _) = outline_of(&path.geometry, to_doc * affine(&path.matrix))?;
        if !in_range(&outline) {
            return None;
        }
        let centers: Vec<Point> = keys.iter().map(|n| n.geometric_bounds().map(|b| b.center())).collect::<Option<_>>()?;
        let (part, ..) = outline.nearest(*centers.first()?)?;
        let mut spine = PathData::single(outline.subpaths.swap_remove(part));
        let mut anchors: Vec<usize> = Vec::with_capacity(keys.len());
        for center in centers {
            let (_, segment, t, ..) = spine.nearest(center)?;
            let line = spine.subpaths.first_mut()?;
            let at = if t < NEAR_ANCHOR {
                segment
            } else if t > 1.0 - NEAR_ANCHOR {
                (segment + 1) % line.anchors.len()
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
        let anchors = anchors.into_iter().map(|a| u32::try_from(a).ok()).collect::<Option<_>>()?;
        Some((spine, anchors))
    }
}

/// How near the end of a segment, in its parameter, a point counts as the anchor there.
const NEAR_ANCHOR: f64 = 1e-6;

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
    use craft_cdr::synth::{self, BlendSettings, V, list};
    use vectorcraft_doc::Document;
    use vectorcraft_doc::blend::{MAX_BLEND_STEPS, blend_expand};

    use super::super::{BLEND_STEPS_LOST, BLENDS_APPROXIMATED, BLENDS_SPLIT, UNBLENDED, import};
    use super::*;

    /// A square of `w` points numbered `number`, with its bottom left corner `w` points right of the
    /// page's center, times `scale`.
    fn square_scaled(v: V, number: u32, w: f64, scale: f64) -> synth::Node {
        synth::numbered(synth::object(v, 1, &[(30, v.rect(w, w, 0.0))], Some([scale, 0.0, 0.0, scale, w, 0.0])), number)
    }

    fn square(v: V, number: u32, w: f64) -> synth::Node {
        square_scaled(v, number, w, 1.0)
    }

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

    /// The objects of the only layer, bottom to top.
    fn art(doc: &Document) -> &[Arc<Node>] {
        let [layer] = doc.layers.as_slice() else { panic!("{:?}", doc.layers) };
        layer.children().unwrap()
    }

    fn parts(n: &Node) -> (&[Arc<Node>], &BlendSpec) {
        let NodeKind::Blend { children, spec } = &n.kind else { panic!("not a blend: {:?}", n.kind) };
        (children, spec)
    }

    fn width(n: &Node) -> i64 {
        n.geometric_bounds().unwrap().width().round() as i64
    }

    fn widths(nodes: &[Arc<Node>]) -> Vec<i64> {
        nodes.iter().map(|n| width(n)).collect()
    }

    /// Two blends of a chain with equal settings open as one live blend with the chain's objects as
    /// its key objects, the back one first, paired from the corners at their origins. An object
    /// beside the chain stays outside it.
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
        assert_eq!((b.blend_steps_lost, b.blends_split), (true, false));
        let [below, above] = art(&doc) else { panic!("{:?}", art(&doc)) };
        assert_eq!((widths(parts(below).0), width(above)), (vec![50, 30], 10));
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

    /// A drawing with a blend along the outline of a square whose left side is at 200 points. The
    /// center of the blend's back object is on that side, and that of its front object is at
    /// `front_x` points.
    fn path_blend_file(front_x: f64) -> Vec<u8> {
        let v = V(1600);
        let key =
            |number, w, x| synth::numbered(synth::object(v, 1, &[(30, v.rect(w, w, 0.0))], Some([1.0, 0.0, 0.0, 1.0, x - w / 2.0, 0.0])), number);
        let objects = vec![key(1, 10.0, front_x), blend(v, 7, BlendSettings::even(4)), key(2, 30.0, 200.0), square(v, 5, 200.0)];
        file(1600, &[[0x20, 7, 1, 2, 5]], objects)
    }

    /// The steps follow the path when the key centers lie on it.
    #[test]
    fn a_blend_follows_its_path_from_the_points_nearest_its_objects() {
        let (doc, warnings) = import(&path_blend_file(200.0)).unwrap();
        // The reader names the spread along the path, which it does not read.
        assert_eq!(warnings, [super::super::UNSUPPORTED_OBJECTS]);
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
        let (doc, warnings) = import(&path_blend_file(190.0)).unwrap();
        assert_eq!(warnings, [super::super::UNSUPPORTED_OBJECTS, BLENDS_APPROXIMATED]);
        let [_, blended] = art(&doc) else { panic!("{:?}", art(&doc)) };
        let (_, spec) = parts(blended);
        assert!(spec.spine.is_some());
        assert_eq!(spec.key_anchors.len(), 2);
    }

    /// A chain that asks for more steps than a live blend draws keeps its step count, and the
    /// warnings say that steps were left out. An object that is not one shape leaves the starts of
    /// the others.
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
            assert_eq!(warnings.iter().any(|w| w == BLEND_STEPS_LOST), cut, "{warnings:?}");
            let [blended] = art(&doc) else { panic!("{:?}", art(&doc)) };
            let (keys, spec) = parts(blended);
            assert_eq!((keys.len(), spec.spacing), (pairs + 1, BlendSpacing::Steps(u32::from(asked))));
            let (group, shapes) = spec.starts.split_last().unwrap();
            assert_eq!((*group, shapes.len(), shapes.iter().flatten().count()), (None, pairs, pairs));
        }
    }

    /// Hidden steps between shown objects, and a blend with an object left out, leave the objects
    /// alone. A blend hidden with its objects opens as a hidden live blend.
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
        assert!(warnings.iter().any(|w| w == BLEND_STEPS_LOST), "{warnings:?}");

        let (doc, warnings) = open(hide(square(v, 1, 10.0)), hide(even()), hide(square(v, 2, 30.0)));
        assert_eq!(warnings, Vec::<String>::new());
        let [blended] = art(&doc) else { panic!("{:?}", art(&doc)) };
        let shown: Vec<bool> = parts(blended).0.iter().map(|n| n.visible).collect();
        assert_eq!((blended.visible, shown), (false, vec![true, true]));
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
            assert!(warnings.iter().any(|w| w == BLEND_STEPS_LOST), "{far}: {warnings:?}");
            let chains: Vec<Vec<i64>> = art(&doc).iter().map(|n| widths(parts(n).0)).collect();
            assert_eq!(chains, expected, "{far}");
        }
    }

    /// Locked steps lock the blend only when its objects are locked too.
    #[test]
    fn locked_steps_leave_unlocked_objects_editable() {
        let v = V(1600);
        let lock = |n| synth::flagged(n, [0x10, 0, 0, 0x18]);
        let steps = || lock(blend(v, 7, BlendSettings::even(4)));
        let (front, back) = (square(v, 1, 10.0), square(v, 2, 30.0));
        for (front, back, locked) in [(front.clone(), lock(back.clone()), false), (lock(front), lock(back), true)] {
            let (doc, _) = import(&file(1600, &[], vec![front, steps(), back])).unwrap();
            let [blended] = art(&doc) else { panic!("{:?}", art(&doc)) };
            let keys: Vec<bool> = parts(blended).0.iter().map(|n| n.locked).collect();
            assert_eq!((blended.locked, keys), (locked, vec![true, locked]));
        }
    }

    /// A blend in groups keeps its steps up to the depth a document holds and leaves its objects in
    /// its place one group deeper.
    #[test]
    fn a_blend_nested_too_deep_leaves_its_objects() {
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
            assert_eq!(warnings.iter().any(|w| w == UNBLENDED), blends == 0, "{groups}: {warnings:?}");
        }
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
