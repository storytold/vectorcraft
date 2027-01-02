//! The areas of the strokes that Outline Stroke outlines, made on several threads before the edit asks for
//! them.
//!
//! Each thread outlines objects in a copy of the document and drops the art. What stays are the areas of the
//! stroke outlines ([`RegionsAhead`]), which take most of the time. The edit then outlines the objects one
//! after another and finds the areas made, so the art, its IDs, the warnings and the errors come from the
//! edit alone.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use vectorcraft_brush::Brush;
use vectorcraft_doc::appearance::AppearanceItem;
use vectorcraft_doc::stroke_geometry::{RegionAdder, RegionsAhead};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind};
use vectorcraft_render::effects::{self, has_geometry, try_whole_effects};

use super::{Result, StaysStroked, outlinable, outline_strokes_under, stroked_objects, try_outline_strokes};
use crate::cmd::effectcmd::Around;

/// The most threads that make areas at once.
const MAX_THREADS: usize = 8;

/// The fewest anchors that the objects to outline have together when their areas are made ahead.
const MIN_ANCHORS: usize = 256;

/// The stack of a thread that makes areas: the art of an object's effects nests.
const STACK: usize = 16 << 20;

#[cfg(test)]
thread_local! {
    /// Tests: for how many objects the edits of this thread had areas made ahead.
    static MADE_AHEAD: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How much work is done ahead.
struct Limits {
    /// The most threads that make areas at once.
    threads: usize,
    /// The bytes of areas that end a batch.
    budget: usize,
    /// The fewest anchors that the objects have together.
    min_anchors: usize,
}

/// The objects that one Outline Stroke outlines, and the areas of their strokes made so far.
pub(super) struct Ahead<'a> {
    brushes: &'a [Brush],
    /// The objects to make areas for, in the order the edit outlines them.
    objects: Vec<Node>,
    /// The indices of `objects` by ID.
    places: HashMap<NodeId, usize>,
    /// The index of the first object whose areas have not been made.
    end: usize,
    threads: usize,
    regions: Arc<RegionsAhead>,
    around: Around,
}

impl<'a> Ahead<'a> {
    /// The strokes under `roots`, without those of the objects that `keeps` lists as keeping them.
    pub(super) fn new(d: &Document, brushes: &'a [Brush], roots: &[NodeId], keeps: &HashMap<NodeId, bool>) -> Self {
        let threads = vectorcraft_render::usable_threads().min(MAX_THREADS);
        let limits = Limits { threads, budget: RegionsAhead::BUDGET, min_anchors: MIN_ANCHORS };
        Self::with(d, brushes, || objects_to_outline(d, roots, keeps), limits)
    }

    /// Prepares to make the stroke areas of `objects` in batches. A batch ends when its areas take `budget`
    /// bytes. Objects that may keep their strokes because of a 3D effect are removed. No areas are made ahead on one
    /// thread, which does not ask for the objects, for fewer than two objects or `min_anchors` anchors, or in a
    /// document that draws plug-in effects, which run on the thread of the edit.
    fn with(d: &Document, brushes: &'a [Brush], objects: impl FnOnce() -> Vec<Node>, limits: Limits) -> Self {
        let Limits { threads, budget, min_anchors } = limits;
        let mut objects = if threads < 2 { vec![] } else { objects() };
        let enough = |objects: &[Node]| objects.len() >= 2 && objects.iter().map(anchor_count).sum::<usize>() >= min_anchors;
        // The search for plug-in effects goes through the whole document, so it comes after the counts.
        let threads = if enough(&objects) {
            objects.retain(|n| !may_keep_strokes(d, n));
            if enough(&objects) && !vectorcraft_render::draws_plugin_effects(d) { threads } else { 0 }
        } else {
            0
        };
        let places = objects.iter().enumerate().map(|(i, n)| (n.id, i)).collect();
        Self { brushes, objects, places, end: 0, threads, regions: RegionsAhead::new(budget), around: Around::current() }
    }

    /// Outlines the strokes under each of `roots` in place ([`outline_strokes_under`]). Returns the IDs now
    /// standing for the roots and how many objects changed.
    pub(super) fn outline(&mut self, d: &mut Document, roots: &[NodeId], stays: StaysStroked) -> Result<(Vec<NodeId>, usize)> {
        let (brushes, regions) = (self.brushes, self.regions.clone());
        regions.reading(|| {
            let (mut ids, mut changed) = (Vec::with_capacity(roots.len()), 0);
            for root in roots {
                let (id, n) = outline_strokes_under(d, brushes, *root, &mut |d, l| {
                    let stays = stays(d, l);
                    if !stays {
                        self.reach(d, l.id);
                    }
                    stays
                })?;
                ids.push(id);
                changed += n;
            }
            Ok((ids, changed))
        })
    }

    /// Makes the areas of object `id` of `d`, which the edit outlines next, and of those after it, unless
    /// they are made. The areas of the objects before it are let go of.
    fn reach(&mut self, d: &Document, id: NodeId) {
        if self.threads == 0 {
            return;
        }
        let Some(&at) = self.places.get(&id).filter(|at| **at >= self.end) else { return };
        self.regions.clear();
        self.end = at + self.make(d, at).max(1);
    }

    /// Makes the areas of the objects from index `at` on until they take all the bytes they may or an object
    /// cannot be outlined, which the edit reports. Returns how many objects that are.
    fn make(&self, d: &Document, at: usize) -> usize {
        let objects = self.objects.get(at..).unwrap_or_default();
        // A thread that finds no more objects drops its adder, and the others get its share of the processors.
        let adders: Vec<RegionAdder> = (0..self.threads.min(objects.len())).map(|_| self.regions.adder()).collect();
        let (next, failed) = (AtomicUsize::new(0), AtomicUsize::new(objects.len()));
        let work = |adder: RegionAdder| {
            let mut d = d.clone();
            while !self.regions.is_full() {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(object) = objects.get(i).filter(|_| i < failed.load(Ordering::Relaxed)) else { break };
                // The edit meets the same panic when it outlines the object.
                let outlined = crate::guard::catch_panic(|| adder.adding(|| try_whole_effects(|| try_outline_strokes(&mut d, self.brushes, object))));
                if !matches!(outlined, Ok(Ok(Ok(_)))) {
                    failed.fetch_min(i, Ordering::Relaxed);
                }
            }
        };
        std::thread::scope(|scope| {
            for adder in adders {
                let around = self.around.clone();
                let thread = std::thread::Builder::new().name("vectorcraft-outlines".into()).stack_size(STACK);
                // Where no more threads start, the ones that did make the rest.
                if thread.spawn_scoped(scope, move || around.run(|| work(adder))).is_err() {
                    break;
                }
            }
        });
        self.regions.count_made();
        let made = next.into_inner().min(failed.into_inner().saturating_add(1)).min(objects.len());
        #[cfg(test)]
        MADE_AHEAD.set(MADE_AHEAD.get() + made);
        made
    }
}

/// Collects candidate paths and compound paths under `roots` in the order the edit outlines them.
/// Skips objects that `keeps` lists as keeping their strokes, objects with geometry effects of their own, and
/// objects with no outlinable strokes. Skips any object with an outlinable stroke that has a brush, a gradient
/// along or across the stroke, or a geometry effect. Whether an object with geometry effects keeps its strokes
/// is decided when the edit comes to it.
fn objects_to_outline(d: &Document, roots: &[NodeId], keeps: &HashMap<NodeId, bool>) -> Vec<Node> {
    let mut objects = vec![];
    for root in roots {
        if let Some(n) = d.node(*root) {
            stroked_objects(n, &mut objects);
        }
    }
    let stroked = |n: &Node| {
        let mut strokes = n
            .appearance
            .items
            .iter()
            .filter_map(|i| match i {
                AppearanceItem::Stroke(st) if outlinable(st) => Some(st),
                _ => None,
            })
            .peekable();
        strokes.peek().is_some() && strokes.all(|st| st.brush.is_none() && st.path_gradient().is_none() && !has_geometry(&st.effects))
    };
    objects.retain(|n| {
        matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
            && keeps.get(&n.id) != Some(&true)
            && !has_geometry(&n.appearance.effects)
            && stroked(n)
    });
    objects
}

/// Can a 3D effect around `n`, an object of [`objects_to_outline`], make it keep its strokes? This looks at the
/// effects without building their faces. Where there is such an effect, the edit builds them and decides
/// ([`KeptFaces::keeps_strokes`](crate::cmd::faces::KeptFaces::keeps_strokes)).
fn may_keep_strokes(d: &Document, n: &Node) -> bool {
    let holds = |id: &str| effects::is_revolve(id) || (effects::is_solid_effect(id) && effects::paints_twice(d, n));
    d.ancestry(n.id).is_some_and(|up| {
        up.iter().rev().skip(1).filter_map(|id| d.node(*id)).any(|a| a.appearance.effects.iter().any(|e| e.visible && holds(&e.id)))
    })
}

/// Counts the anchors of a path or the member paths of a compound path.
fn anchor_count(n: &Node) -> usize {
    match &n.kind {
        NodeKind::Path { path, .. } => path.anchor_count(),
        NodeKind::Compound { children, .. } => children.iter().map(|child| anchor_count(child)).sum(),
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use vectorcraft_doc::stroke_geometry::regions_made;

    use super::*;
    use crate::Session;
    use crate::cmd::pathops::OUTLINE_TOO_COMPLEX;
    use crate::tests::{document_copy as document, made_id as made};

    /// A session with a stroked zigzag for each of `heights`. Strokes of different heights have different
    /// outlines. The tests share the kept areas, so each uses heights of its own.
    fn zigzags(heights: &[f64]) -> (Session, Vec<NodeId>) {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        let ids = heights.iter().map(|h| made(&mut s, "path.create", json!({"d": format!("M10 10L30 {h}L50 10L70 {h}")}))).collect();
        s.execute("select.all", &json!({})).unwrap();
        s.execute("stroke.set", &json!({"weight": 4})).unwrap();
        (s, ids)
    }

    /// `doc` with the strokes of `ids` outlined by `threads` threads whose areas may take `budget` bytes,
    /// the error when there is one, and how many areas were made.
    fn outlined(doc: &Document, ids: &[NodeId], threads: usize, budget: usize) -> (Document, Option<String>, u64) {
        let (mut d, before) = (doc.clone(), regions_made());
        let brushes = vectorcraft_brush::library(&d);
        let objects = || objects_to_outline(doc, ids, &HashMap::new());
        let limits = Limits { threads, budget, min_anchors: 0 };
        let result = Ahead::with(doc, &brushes, objects, limits).outline(&mut d, ids, &mut |_, _| false);
        (d, result.err().map(|e| e.to_string()), regions_made() - before)
    }

    /// The first run makes the areas of each different stroke once, in one batch or in many, and the next
    /// run makes none.
    #[test]
    fn each_area_is_made_once_in_a_run() {
        let one = {
            let (s, ids) = zigzags(&[40.0]);
            outlined(&document(&s), &ids, 1, usize::MAX).2
        };
        assert!(one > 0);
        for (start, budget) in [(50.0, usize::MAX), (80.0, 1)] {
            let heights: Vec<f64> = (0..12).map(|i| start + f64::from(i)).collect();
            let (s, ids) = zigzags(&heights);
            let doc = document(&s);
            let (art, error, areas) = outlined(&doc, &ids, 3, budget);
            assert_eq!((error, areas), (None, 12 * one), "{budget} bytes");
            assert_ne!(art, doc, "{budget} bytes");
            assert_eq!(outlined(&doc, &ids, 3, budget), (art, None, 0), "{budget} bytes, again");
        }
    }

    /// Copies of one path share the area of their strokes.
    #[test]
    fn strokes_with_the_same_outline_are_made_once() {
        let one = {
            let (s, ids) = zigzags(&[110.0]);
            outlined(&document(&s), &ids, 1, usize::MAX).2
        };
        let (s, ids) = zigzags(&[111.0; 6]);
        assert_eq!(outlined(&document(&s), &ids, 3, usize::MAX).2, one);
    }

    /// The first object of a batch makes the areas of the objects after it up to the limit, and the next
    /// batch starts at the object after those.
    #[test]
    fn a_batch_ends_when_its_areas_take_the_bytes_they_may() {
        let heights: Vec<f64> = (0..8).map(|i| 120.0 + f64::from(i)).collect();
        let (s, ids) = zigzags(&heights);
        let doc = document(&s);
        let objects = || objects_to_outline(&doc, &ids, &HashMap::new());
        let mut all = Ahead::with(&doc, &[], objects, Limits { threads: 3, budget: usize::MAX, min_anchors: 0 });
        all.reach(&doc, ids[0]);
        assert_eq!(all.end, 8);
        let mut batches = Ahead::with(&doc, &[], objects, Limits { threads: 3, budget: 1, min_anchors: 0 });
        batches.reach(&doc, ids[0]);
        let first = batches.end;
        assert!((1..=3).contains(&first), "{first}");
        batches.reach(&doc, ids[first]);
        assert!((first + 1..=first + 3).contains(&batches.end), "{first}, {}", batches.end);
        let limits = Limits { threads: 1, budget: usize::MAX, min_anchors: 0 };
        let mut alone = Ahead::with(&doc, &[], || panic!("one thread does not ask for the objects"), limits);
        alone.reach(&doc, ids[0]);
        assert_eq!(alone.end, 0, "one thread makes none ahead");
    }

    /// Work done ahead skips objects that keep their strokes, objects without outlinable strokes, and objects
    /// with geometry effects, brushed strokes, or gradients along or across strokes.
    #[test]
    fn only_strokes_that_the_edit_outlines_are_made_ahead() {
        let (mut s, mut ids) = zigzags(&[130.0, 131.0, 132.0, 133.0, 134.0, 135.0, 136.0, 137.0, 139.0]);
        let gradient = json!({"kind": "linear", "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]});
        for (id, mode) in ids[4..7].iter().zip(["along", "across", "within"]) {
            s.execute("paint.setStroke", &json!({"ids": [id.0], "gradient": gradient})).unwrap();
            s.execute("paint.editGradient", &json!({"ids": [id.0], "stroke": true, "strokeMode": mode})).unwrap();
        }
        s.execute("brush.apply", &json!({"name": "3 pt. Round", "ids": [ids[1].0]})).unwrap();
        s.execute("paint.setStroke", &json!({"none": true, "ids": [ids[2].0]})).unwrap();
        let member = made(&mut s, "path.create", json!({"d": "M100 100H140V140H100Z"}));
        s.execute("paint.setStroke", &json!({"ids": [member.0], "color": "#000000"})).unwrap();
        s.execute("stroke.set", &json!({"ids": [member.0], "weight": 4})).unwrap();
        let group = made(&mut s, "object.group", json!({"ids": [member.0]}));
        let mut doc = document(&s);
        let plain = doc.node(ids[0]).unwrap().appearance.stroke().unwrap().clone();
        doc.node_mut(ids[1]).unwrap().appearance.items.push(AppearanceItem::Stroke(plain));
        let twist = vectorcraft_render::effects::new_effect("distort.twist", &json!({"angle": 45})).unwrap();
        doc.node_mut(ids[7]).unwrap().appearance.effects.push(twist.clone());
        doc.node_mut(ids[8]).unwrap().appearance.stroke_mut().unwrap().effects.push(twist);
        let revolve = vectorcraft_render::effects::new_effect(vectorcraft_render::effects::REVOLVE, &json!({"segments": 8})).unwrap();
        doc.node_mut(group).unwrap().appearance.effects.push(revolve);
        ids.push(group);
        let objects = objects_to_outline(&doc, &ids, &HashMap::from([(ids[0], false), (ids[3], true)]));
        assert_eq!(objects.iter().map(|n| n.id).collect::<Vec<_>>(), [ids[0], ids[6], member]);
        let limits = Limits { threads: 2, budget: usize::MAX, min_anchors: 0 };
        let ahead = Ahead::with(&doc, &[], || objects, limits);
        assert_eq!(ahead.threads, 2);
        assert_eq!(ahead.objects.iter().map(|n| n.id).collect::<Vec<_>>(), [ids[0], ids[6]]);
    }

    /// Objects with the fewest anchors together that several threads work on use them. One anchor less does not.
    #[test]
    fn areas_are_made_ahead_at_the_anchor_limit() {
        let (s, ids) = zigzags(&[138.0; MIN_ANCHORS / 4]);
        let mut doc = document(&s);
        let threads = |doc: &Document| {
            let limits = Limits { threads: 2, budget: usize::MAX, min_anchors: MIN_ANCHORS };
            Ahead::with(doc, &[], || objects_to_outline(doc, &ids, &HashMap::new()), limits).threads
        };
        assert_eq!(threads(&doc), 2);
        let NodeKind::Path { path, .. } = &mut doc.node_mut(ids[0]).unwrap().kind else { panic!("a zigzag is a path") };
        path.subpaths[0].anchors.pop();
        assert_eq!(path.anchor_count(), 3);
        assert_eq!(threads(&doc), 0);
    }

    /// Strokes of every kind become the same art, with the same IDs, on one thread and on several.
    #[test]
    fn several_threads_give_the_art_that_one_gives() {
        let options = [
            json!({"weight": 6, "dash": [8, 4], "cap": "round"}),
            json!({"weight": 3, "startArrow": "Arrow", "endArrow": "Arrow"}),
            json!({"weight": 12, "profile": "lens"}),
            json!({"weight": 5, "join": "round"}),
            json!({"weight": 7}),
            json!({"weight": 7}),
            json!({"weight": 9}),
            json!({"weight": 2}),
        ];
        let (mut s, mut ids) = zigzags(&[140.0, 141.0, 142.0, 143.0, 144.0, 144.0, 145.0, 146.0]);
        for (id, mut options) in ids.iter().zip(options) {
            options["ids"] = json!([id.0]);
            s.execute("stroke.set", &options).unwrap();
        }
        let tile = made(&mut s, "shape.rectangle", json!({"x": 300, "y": 300, "width": 5, "height": 5}));
        s.execute("object.pattern.make", &json!({"ids": [tile.0], "name": "Bars", "edit": false})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [ids[6].0], "pattern": "Bars"})).unwrap();
        s.execute("brush.apply", &json!({"name": "3 pt. Round", "ids": [ids[7].0]})).unwrap();
        for align in ["inside", "outside"] {
            let id = made(&mut s, "shape.ellipse", json!({"x": 200, "y": 200, "width": 60, "height": 40}));
            s.execute("stroke.set", &json!({"ids": [id.0], "weight": 8, "align": align})).unwrap();
            ids.push(id);
        }
        let mut doc = document(&s);
        doc.node_mut(ids[3]).unwrap().visible = false;
        let several = outlined(&doc, &ids, 4, usize::MAX);
        let one = outlined(&doc, &ids, 1, usize::MAX);
        assert_eq!((&several.0, &several.1), (&one.0, &one.1));
        assert_eq!(one.1, None);
        for id in &ids {
            let left = several.0.node(*id);
            let stroked = left.is_some_and(|n| n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(st) if outlinable(st))));
            assert!(!stroked, "{id:?}");
        }
    }

    /// A stroke too complex to outline ends a batch. The edit gives the error it gives on one thread.
    #[test]
    fn a_batch_ends_at_a_stroke_too_complex_to_outline() {
        let (complex, id) = crate::tests_outlinestroke::filled_path_with_complex_stroke();
        let mut node = document(&complex).node(id).unwrap().clone();
        let (s, ids) = zigzags(&[150.0, 151.0, 152.0, 153.0, 154.0]);
        let mut doc = document(&s);
        node.id = ids[2];
        *doc.node_mut(ids[2]).unwrap() = node;
        let limits = Limits { threads: 2, budget: usize::MAX, min_anchors: 0 };
        let mut ahead = Ahead::with(&doc, &[], || objects_to_outline(&doc, &ids, &HashMap::new()), limits);
        ahead.reach(&doc, ids[0]);
        assert_eq!(ahead.end, 3);
        for threads in [1, 2] {
            let (_, error, _) = outlined(&doc, &ids, threads, usize::MAX);
            assert_eq!(error.as_deref(), Some(OUTLINE_TOO_COMPLEX), "{threads} threads");
        }
    }

    /// The command outlines a selection with enough anchors for several threads in one undo step. Where the
    /// process may use several processors, the areas of all its objects are made ahead.
    #[test]
    fn a_selection_is_outlined_in_one_undo_step() {
        let heights: Vec<f64> = (0..MIN_ANCHORS / 4).map(|i| 160.0 + i as f64 / 128.0).collect();
        let (mut s, ids) = zigzags(&heights);
        let (before, steps, areas) = (document(&s), s.doc().unwrap().history.undo.len(), regions_made());
        MADE_AHEAD.set(0);
        let reply = s.execute("object.path.outlineStroke", &json!({})).unwrap();
        assert_eq!(reply["ids"].as_array().map(Vec::len), Some(ids.len()));
        assert!(regions_made() - areas >= ids.len() as u64);
        let ahead = if vectorcraft_render::usable_threads() < 2 { 0 } else { ids.len() };
        assert_eq!(MADE_AHEAD.get(), ahead);
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(document(&s).layers, before.layers);
    }
}
