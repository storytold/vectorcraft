//! Persistent Shaper edits over retained source paths. Source indices (not document ids) keep
//! recipes valid when a group is copied. Selector anchors use source-relative bounding boxes,
//! so the intended face or stroke follows source art when it moves or resizes.
use crate::Appearance;
use craft_geom::Point;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

pub const SOURCES: &str = "Shaper Sources";
pub const FILL_PREFIX: &str = "Shaper Fill ";
pub const STROKE_PREFIX: &str = "Shaper Stroke ";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ShaperSpec {
    pub faces: Vec<FaceEdit>,
    pub edges: Vec<EdgeEdit>,
}

impl ShaperSpec {
    /// The appearances the edits give faces and strokes, including those no visible piece shows.
    pub fn looks(&self) -> impl Iterator<Item = &Appearance> {
        self.faces.iter().filter_map(|f| f.paint.as_ref()).chain(self.edges.iter().filter_map(|e| e.paint.as_ref()))
    }

    /// The appearances edges can show, now or when a hidden one reappears. An edge shows its last
    /// edit, so a look that a later edit of the same edge replaces or erases is left out.
    pub fn edge_looks(&self) -> Vec<&Appearance> {
        let mut later = HashSet::new();
        self.edges
            .iter()
            .rev()
            .filter(|e| later.insert((e.source, &e.sides, e.anchor.x.to_bits(), e.anchor.y.to_bits())))
            .filter(|e| !e.erase)
            .filter_map(|e| e.paint.as_ref())
            .collect()
    }

    /// The appearances faces and edges can show, now or when a hidden one reappears: those of the
    /// faces that are not erased, and [`Self::edge_looks`].
    pub fn piece_looks(&self) -> Vec<&Appearance> {
        self.faces.iter().filter(|f| !f.erase).filter_map(|f| f.paint.as_ref()).chain(self.edge_looks()).collect()
    }

    /// [`Self::looks`] for editing.
    pub fn looks_mut(&mut self) -> impl Iterator<Item = &mut Appearance> {
        self.faces.iter_mut().filter_map(|f| f.paint.as_mut()).chain(self.edges.iter_mut().filter_map(|e| e.paint.as_mut()))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FaceSelector {
    pub sources: Vec<usize>,
    pub anchor: Point,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FaceEdit {
    pub selector: FaceSelector,
    pub erase: bool,
    pub erase_edges: bool,
    pub paint_source: Option<usize>,
    pub merge: Option<u64>,
    pub paint: Option<Appearance>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EdgeEdit {
    pub source: usize,
    pub sides: [Vec<usize>; 2],
    pub anchor: Point,
    pub erase: bool,
    pub paint: Option<Appearance>,
}
