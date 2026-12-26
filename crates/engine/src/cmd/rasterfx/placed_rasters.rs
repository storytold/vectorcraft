//! The last Rasterize images that Transform effects place. The copies of a path in a group whose
//! effects reshape them share one image when they have the same shape.

use std::collections::VecDeque;
use std::sync::Arc;

use craft_geom::{PathData, Point};
use serde_json::Value;
use vectorcraft_doc::{Node, NodeKind};

/// A copied group makes the images of all its members before those of its next copy.
const MAX_ENTRIES: usize = 256;

/// The most anchors that the paths of the images kept have together, when there are several: as many as
/// the images of one member have ([`super::effects::drawn_container`]).
const MAX_ANCHORS: usize = 2_000_000;

/// The rounding in pt of a point moved to its place and back: at 2400 ppi, a small part of the
/// millionth of a pixel that the size of an image leaves out ([`super::effects::Rasterize`]).
const ROUNDING: f64 = 1e-9;

/// What an image is made of: a path or compound path without its geometry and its hidden effects,
/// the geometry, and the options of the Rasterize effect.
pub(super) struct Key {
    look: Node,
    paths: Vec<PathData>,
    params: Value,
}

impl Key {
    /// `None` when `art` is not a path or a compound path.
    pub(super) fn new(art: &Node, params: &Value) -> Option<Self> {
        let mut look = art.clone();
        // The Transform effects that place the image are hidden in its art, and differ by place.
        look.appearance.effects.retain(|e| e.visible);
        let mut paths = vec![];
        let mut take = |kind: &mut NodeKind| {
            let NodeKind::Path { path, .. } = kind else { return false };
            paths.push(std::mem::replace(path, PathData::new(vec![])));
            true
        };
        let taken = match &mut look.kind {
            NodeKind::Compound { children, .. } => children.iter_mut().all(|c| take(&mut Arc::make_mut(c).kind)),
            kind => take(kind),
        };
        if !taken {
            return None;
        }
        Some(Self { look, paths, params: params.clone() })
    }

    fn anchors(&self) -> usize {
        self.paths.iter().map(PathData::anchor_count).sum()
    }

    fn matches(&self, other: &Self) -> bool {
        // The art of another object ends the comparison at its id.
        self.look == other.look
            && self.params == other.params
            && self.paths.len() == other.paths.len()
            && self.paths.iter().zip(&other.paths).all(|(a, b)| same_path(a, b))
    }
}

/// Are `a` and `b` the same path within [`ROUNDING`]?
fn same_path(a: &PathData, b: &PathData) -> bool {
    let near = |p: Point, q: Point| p.distance(q) <= ROUNDING;
    a.subpaths.len() == b.subpaths.len()
        && a.subpaths.iter().zip(&b.subpaths).all(|(a, b)| {
            a.closed == b.closed
                && a.anchors.len() == b.anchors.len()
                && a.anchors.iter().zip(b.anchors.iter()).all(|(a, b)| near(a.p, b.p) && near(a.h_in, b.h_in) && near(a.h_out, b.h_out))
        })
}

/// The images made last, before they are placed.
#[derive(Default)]
pub(super) struct PlacedRasters {
    made: VecDeque<(Key, Node)>,
    anchors: usize,
}

impl PlacedRasters {
    pub(super) fn get(&self, key: &Key) -> Option<&Node> {
        self.made.iter().rev().find(|(made, _)| made.matches(key)).map(|(_, image)| image)
    }

    pub(super) fn keep(&mut self, key: Key, image: Node) {
        self.keep_within(MAX_ANCHORS, key, image);
    }

    /// Keep `image` in place of the oldest ones past [`MAX_ENTRIES`] or `most` anchors, and that of a
    /// path with more anchors alone.
    fn keep_within(&mut self, most: usize, key: Key, image: Node) {
        let anchors = key.anchors();
        while (self.made.len() >= MAX_ENTRIES || self.anchors + anchors > most)
            && let Some((oldest, _)) = self.made.pop_front()
        {
            self.anchors -= oldest.anchors();
        }
        self.anchors += anchors;
        self.made.push_back((key, image));
    }

    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use craft_geom::{Rect, shapes};
    use vectorcraft_doc::{Appearance, NodeId};

    use super::*;

    /// Images past the limits on their number and on the anchors of their paths take the place of the
    /// oldest ones.
    #[test]
    fn the_oldest_images_go_past_the_limits() {
        let key = |id: usize| {
            let square = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
            Key::new(&Node::path(NodeId(id as u64), square, Appearance::default()), &Value::Null).unwrap()
        };
        let image = || Node::group(NodeId(0), vec![]);
        let mut rasters = PlacedRasters::default();
        for id in 0..=MAX_ENTRIES {
            rasters.keep(key(id), image());
        }
        assert_eq!((rasters.made.len(), rasters.anchors), (MAX_ENTRIES, 4 * MAX_ENTRIES));
        assert!(rasters.get(&key(0)).is_none());
        assert!(rasters.get(&key(1)).is_some());

        rasters.keep_within(8, key(0), image());
        assert_eq!((rasters.made.len(), rasters.anchors), (2, 8));
        assert!(rasters.get(&key(MAX_ENTRIES)).is_some());
        rasters.keep_within(3, key(1), image());
        assert_eq!((rasters.made.len(), rasters.anchors), (1, 4));
    }
}
