//! What the engine's tests of the add-on commands measure beside the commands' results. Only dev-dependencies turn on
//! the feature `test-access`.

/// Strokes of the Anchor Eraser Brush.
pub mod brush {
    /// This stroke packs 10,000 short steps into a 10 pt square before sweeping to `end`.
    pub fn packed_stroke_with_a_long_sweep(end: (f64, f64)) -> Vec<(f64, f64)> {
        let mut pts: Vec<(f64, f64)> = (0..=10_000).map(|k| (f64::from(k % 100) * 0.1, f64::from(k / 100) * 0.1)).collect();
        pts.push(end);
        pts
    }

    /// These anchors are near the packed steps and beyond the reach of both the steps and the sweep.
    pub fn anchors_beside_the_packed_steps() -> Vec<(f64, f64)> {
        (0..12_000).map(|k| (20.0 + f64::from(k) * 0.03, 500.0)).collect()
    }
}

/// The outlines that Add Bounding Circle measures.
pub mod bounding {
    use craft_geom::Point;
    use vectorcraft_doc::{Node, SymbolBoxes};

    /// The points that a circle around `n` is measured by.
    pub fn outline_points(n: &Node, symbols: &SymbolBoxes) -> Vec<Point> {
        crate::pathtools::bounding::gathered(n, symbols)
    }
}

/// The runs of Release All Containers.
pub mod release {
    /// How many objects `run` made from the containers it took apart.
    pub fn made(run: &crate::cleanup::release::Release) -> usize {
        run.made
    }
}

/// The sample text on a font sheet.
pub mod font_sheet {
    use crate::typetools::font_sheet;

    /// The sample text when none is given.
    pub const DEFAULT_TEXT: &str = font_sheet::DEFAULT_TEXT;

    /// Most characters the sample text has.
    pub const MAX_CHARS: usize = font_sheet::MAX_CHARS;
}

/// Set Fold Angle's stored angles.
pub mod angle {
    use vectorcraft_doc::Node;

    /// The fold angle stored on `n`, if valid.
    pub fn own_angle(n: &Node) -> Option<f64> {
        crate::packaging::angle::own_angle(n)
    }
}

/// The geometry of Weed Box and Lines.
pub mod weed {
    use vectorcraft_doc::{Document, Node};

    use crate::cutting::weed::{self, Layout, Reader, Region};

    /// The most points the outlines of one selection are measured by.
    pub const MAX_POINTS: usize = weed::MAX_POINTS;

    /// The region of `nodes` together.
    pub fn region_of(doc: &Document, nodes: &[&Node]) -> Result<Option<Region>, String> {
        Reader::new(doc).read(nodes)
    }

    /// The stretches of one line inside `region`, measured along that line.
    pub fn spans(region: &Region, vertical: bool, c: f64) -> Vec<(f64, f64)> {
        region.spans(vertical, c)
    }

    /// The stretches of `count` lines inside `region`, from the crossings indexed once for all of them.
    pub fn indexed_spans(region: &Region, vertical: bool, v0: f64, step: f64, count: usize) -> Result<Vec<Vec<(f64, f64)>>, String> {
        let (layout, _) = Layout::of(region);
        Ok(weed::crossings(region, vertical, v0, step, count)?.iter().map(|line| region.spans_on(&layout, line, 0)).collect())
    }
}
