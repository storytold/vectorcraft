//! The last Rasterize images that Transform effects place. The copies of a path in a group whose
//! effects reshape them share one image when they have the same shape.

use std::collections::VecDeque;
use std::sync::Arc;

use craft_geom::{PathData, Point};
use serde_json::Value;
use vectorcraft_doc::{Node, NodeKind};

const MAX_ENTRIES: usize = 8;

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

    fn matches(&self, other: &Self) -> bool {
        self.params == other.params
            && self.look == other.look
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
pub(super) struct PlacedRasters(VecDeque<(Key, Node)>);

impl PlacedRasters {
    pub(super) fn get(&self, key: &Key) -> Option<&Node> {
        self.0.iter().rev().find(|(made, _)| made.matches(key)).map(|(_, image)| image)
    }

    pub(super) fn keep(&mut self, key: Key, image: Node) {
        if self.0.len() == MAX_ENTRIES {
            self.0.pop_front();
        }
        self.0.push_back((key, image));
    }

    pub(super) fn clear(&mut self) {
        self.0.clear();
    }
}
