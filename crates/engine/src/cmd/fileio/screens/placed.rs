//! The objects that a file draws, each at the places where effects that only move art draw it.

use std::sync::Arc;

use craft_geom::{Rect, Vec2};
use vectorcraft_doc::random_transform::RASTER_BEFORE;
use vectorcraft_doc::{Document, Node, NodeId, NodeKind};
use vectorcraft_render::effects::{has_container_appearance, transform_translation};

/// An object that effects draw at places of their own.
#[derive(Debug)]
pub(super) struct Placed {
    pub node: Arc<Node>,
    /// The distances from its own place that it is drawn at, or the least and the greatest of them.
    at: Arc<[Vec2]>,
    /// Is it measured at each of them by itself? Else one box holds them all.
    apart: bool,
}

impl Placed {
    /// How many places the object is measured at.
    pub fn places(&self) -> usize {
        self.at.len()
    }

    /// The boxes that the object covers, whose box in its own place is `own`.
    pub fn boxes(&self, own: Rect) -> Vec<Rect> {
        let each = self.at.iter().map(|by| own + *by);
        if self.apart { each.collect() } else { each.reduce(|a, b| a.union(b)).into_iter().collect() }
    }
}

/// The most places that one object is measured at. Above it, the bounds of all of them count.
const MAX_PLACES: usize = 256;

/// The most copies that all objects of a file are measured with, those themselves not counted. Above it, the bounds of all
/// copies of each further object count.
const MAX_COPIES: usize = 10_000;

/// What a file draws of one of the objects in it.
pub(super) struct Found {
    pub id: NodeId,
    /// Are the places of `objects` where they are drawn? Not when what holds the object does more than move it: its crop
    /// then says where it is.
    pub measured: bool,
    pub objects: Vec<Placed>,
}

/// The visible objects that each of `ids` of `doc` is made of, without those that have none.
pub(super) fn objects_of(doc: &Document, ids: &[NodeId]) -> Vec<Found> {
    let (mut copies, mut found) = (MAX_COPIES, vec![]);
    for (id, n) in ids.iter().filter_map(|id| Some((*id, doc.node_arc(*id)?))) {
        let at = moved_by_holders(doc, id);
        let mut of = Found { id, measured: at.is_some(), objects: vec![] };
        objects_in(n, &at.unwrap_or_else(|| vec![Vec2::ZERO]).into(), &mut copies, &mut of.objects);
        found.extend((!of.objects.is_empty()).then_some(of));
    }
    found
}

/// Each distance of `at` with each of `by` added. `None` for more than [`MAX_PLACES`].
fn spread(at: &[Vec2], by: &[Vec2]) -> Option<Vec<Vec2>> {
    (at.len().saturating_mul(by.len()) <= MAX_PLACES).then(|| at.iter().flat_map(|a| by.iter().map(move |b| *a + *b)).collect())
}

/// The distances at which the visible effects of `n` draw it, when all they do is move it and its copies. `None` with an
/// effect that does more or holds raster effects ([`RASTER_BEFORE`]), or for more than [`MAX_PLACES`].
fn moves(n: &Node) -> Option<Vec<Vec2>> {
    n.appearance.effects.iter().filter(|e| e.visible).try_fold(vec![Vec2::ZERO], |at, effect| {
        let (by, copies) = transform_translation(effect).filter(|_| effect.params.get(RASTER_BEFORE).is_none())?;
        let steps: Vec<Vec2> = if copies == 0 { vec![by] } else { (0..=copies).map(|k| by * k as f64).collect() };
        spread(&at, &steps)
    })
}

/// The groups and layers that hold object `id` of `doc`.
pub(super) fn holders(doc: &Document, id: NodeId) -> impl Iterator<Item = &Node> {
    doc.ancestry(id).into_iter().flatten().filter(move |holder| *holder != id).filter_map(|holder| doc.node(holder))
}

/// Does group or layer `n` have effects or paint of its own that change how what it holds is drawn?
pub(super) fn is_dressed(n: &Node) -> bool {
    n.appearance.effects.iter().any(|e| e.visible) || has_container_appearance(n)
}

/// The distances at which the groups and layers that hold object `id` of `doc` draw it, when all they do is move it. `None`
/// when they do more, or also clip it: each copy is then cut in its own place.
fn moved_by_holders(doc: &Document, id: NodeId) -> Option<Vec<Vec2>> {
    let dressed: Vec<&Node> = holders(doc, id).filter(|holder| is_dressed(holder)).collect();
    if !dressed.is_empty() && holders(doc, id).any(Node::clips) {
        return None;
    }
    let move_on = |at: Vec<Vec2>, holder: &Node| if holder.appearance.items.is_empty() { spread(&at, &moves(holder)?) } else { None };
    dressed.into_iter().try_fold(vec![Vec2::ZERO], move_on)
}

/// Adds the visible objects that `n`, drawn at the distances `at`, is made of to `out`: `n` itself, or those in it when it
/// is a group that neither clips nor has an appearance of its own other than effects that move it, and is no Shaper group.
/// `copies` is how many more copies are measured by themselves.
fn objects_in(n: &Arc<Node>, at: &Arc<[Vec2]>, copies: &mut usize, out: &mut Vec<Placed>) {
    if !n.visible || n.is_template() || n.opacity <= 0.0 {
        return;
    }
    let moved = moves(n).and_then(|by| {
        // Most objects have no effect: they share the distances.
        let all = if by == [Vec2::ZERO] { at.clone() } else { spread(at, &by)?.into() };
        Some((by.len(), all))
    });
    let (node, at) = match (&n.kind, moved) {
        (NodeKind::Group { children, clip: false }, Some((_, at))) if n.appearance.items.is_empty() && n.extras().shaper.is_none() => {
            return children.iter().for_each(|c| objects_in(c, &at, copies, out));
        }
        (_, Some((2.., at))) => {
            // Each copy counts by itself.
            let mut one = Node::clone(n);
            one.appearance.effects.clear();
            (Arc::new(one), at)
        }
        _ => (n.clone(), at.clone()),
    };
    let left = copies.checked_sub(at.len().saturating_sub(1));
    *copies = left.unwrap_or(*copies);
    let at = if left.is_some() {
        at
    } else {
        let corner = |pick: fn(f64, f64) -> f64| at.iter().copied().reduce(|a, b| Vec2::new(pick(a.x, b.x), pick(a.y, b.y)));
        [corner(f64::min), corner(f64::max)].into_iter().flatten().collect()
    };
    out.push(Placed { node, at, apart: left.is_some() });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_add_up_to_their_limit() {
        let row = |n: usize, step: f64| (0..n).map(|k| Vec2::new(step * k as f64, 0.0)).collect::<Vec<_>>();
        assert_eq!(spread(&row(2, 1.0), &row(2, 10.0)), Some([0.0, 10.0, 1.0, 11.0].map(|x| Vec2::new(x, 0.0)).to_vec()));
        assert_eq!(spread(&row(16, 1.0), &row(16, 16.0)).map(|at| at.len()), Some(MAX_PLACES));
        assert_eq!(spread(&row(16, 1.0), &row(17, 16.0)), None);
    }

    /// A holder that clips cuts each copy in its own place, so its art isn't measured at the places of the copies.
    #[test]
    fn moved_holders_place_what_they_do_not_clip() {
        for (clip, moved, places) in [
            (false, false, Some(vec![Vec2::ZERO])),
            (false, true, Some(vec![Vec2::ZERO, Vec2::new(50.0, 0.0)])),
            (true, false, Some(vec![Vec2::ZERO])),
            (true, true, None),
        ] {
            let mut doc = Document::new(100.0, 100.0);
            let [id, inner, outer] = [(); 3].map(|()| doc.alloc_id());
            let mut group = Node::group(inner, vec![Arc::new(Node::path(id, craft_geom::PathData::default(), Default::default()))]);
            if let NodeKind::Group { clip: clips, .. } = &mut group.kind {
                *clips = clip;
            }
            let mut holder = Node::group(outer, vec![Arc::new(group)]);
            let effect = vectorcraft_render::effects::new_effect("distort.transform", &serde_json::json!({"moveH": 50, "copies": 1}));
            holder.appearance.effects.extend(effect.filter(|_| moved));
            let layer = doc.layers[0].id;
            doc.insert(Some(layer), 0, holder).unwrap();
            assert_eq!(moved_by_holders(&doc, id), places, "clip {clip}, moved {moved}");
        }
    }

    /// Copies past the limit count by one box for each object. Objects without copies always count by themselves.
    #[test]
    fn copies_past_their_limit_share_a_box() {
        let path = |id| Arc::new(Node::path(NodeId(id), craft_geom::PathData::default(), Default::default()));
        let group = Arc::new(Node::group(NodeId(1), (2..4).map(path).collect()));
        let bands = |at: &[f64], mut copies: usize| {
            let at = at.iter().map(|x| Vec2::new(*x, 0.0)).collect::<Vec<_>>().into();
            let mut out = vec![];
            objects_in(&group, &at, &mut copies, &mut out);
            out.iter().map(|o| o.boxes(Rect::new(0.0, 0.0, 1.0, 1.0)).iter().map(|b| (b.x0, b.x1)).collect()).collect::<Vec<Vec<_>>>()
        };
        let (each, one) = (vec![(0.0, 1.0), (9.0, 10.0), (4.0, 5.0)], vec![(0.0, 10.0)]);
        assert_eq!(bands(&[0.0, 9.0, 4.0], 4), [each.clone(), each.clone()]);
        assert_eq!(bands(&[0.0, 9.0, 4.0], 3), [each, one]);
        assert_eq!(bands(&[2.0], 0), [vec![(2.0, 3.0)], vec![(2.0, 3.0)]]);
    }

    /// A Transform that also draws raster effects does more than move the object.
    #[test]
    fn a_transform_with_raster_effects_is_no_move() {
        let mut n = Node::path(NodeId(1), craft_geom::PathData::default(), Default::default());
        for (params, moved) in [
            (serde_json::json!({"moveH": 5}), Some(vec![Vec2::new(5.0, 0.0)])),
            (serde_json::json!({"moveH": 5, RASTER_BEFORE: [{"id": "stylize.dropShadow", "params": {}}]}), None),
        ] {
            n.appearance.effects = vec![vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true }];
            assert_eq!(moves(&n), moved);
        }
    }
}
