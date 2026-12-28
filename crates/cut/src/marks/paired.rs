//! Printable geometry based on itornik's Wayfinding example in #15020.
//! Work in page millimeters, independent of cutter languages.
use super::{Error, Mark, MarkSystem, Marks, printed};

const GAP: f64 = 10.0;
const EPS: f64 = 0.01;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeedEdge {
    Top,
    Bottom,
    Left,
    Right,
}

impl FeedEdge {
    fn vertical(self) -> bool {
        matches!(self, Self::Top | Self::Bottom)
    }
}

/// Print settings in mm. An explicit pair count overrides the maximum pitch.
#[derive(Clone, Copy, Debug)]
pub struct Paired {
    pub size: f64,
    pub clearance: f64,
    pub pitch: f64,
    pub pairs: Option<usize>,
    pub edge: FeedEdge,
    pub bar: bool,
}

impl Default for Paired {
    fn default() -> Self {
        Self { size: 3., clearance: 12., pitch: 200., pairs: None, edge: FeedEdge::Bottom, bar: false }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Grid {
    pub(super) size: f64,
    pairs: usize,
    vertical: bool,
    bar: Option<FeedEdge>,
}

impl Paired {
    pub const MAX_PAIRS: usize = 491;
    pub const DEFAULT_PAIRS: usize = 3;

    /// Enclose the selected artwork without clipping any mark at a page edge.
    pub fn on_artwork(self, page: [f64; 2], art: [f64; 4]) -> Result<Marks, Error> {
        if !page.into_iter().chain(art).all(f64::is_finite) || art[2] <= art[0] || art[3] <= art[1] {
            return Err(Error::Invalid("select artwork with a finite width and height".into()));
        }
        if !(1.0..=20.).contains(&self.size) || !(9.0..=100.).contains(&self.clearance) || !(50.0..=400.).contains(&self.pitch) {
            return Err(Error::Invalid("use 1–20 mm squares, 9–100 mm clearance and 50–400 mm maximum spacing".into()));
        }
        let pad = self.size + self.clearance;
        let bounds = [art[0] - pad, art[1] - pad, art[2] + pad, art[3] + pad];
        if bounds[0] < -1e-6 || bounds[1] < -1e-6 || bounds[2] > page[0] + 1e-6 || bounds[3] > page[1] + 1e-6 {
            return Err(Error::Invalid("leave room for all paired marks inside the artboard".into()));
        }
        let vertical = self.edge.vertical();
        let axis = usize::from(vertical);
        let length = bounds[axis + 2] - bounds[axis] - self.size;
        let pairs = self.pairs.unwrap_or_else(|| ((length / self.pitch - 1e-9).ceil() as usize).saturating_add(1));
        Grid { size: self.size, pairs, vertical, bar: self.bar.then_some(self.edge) }.place(bounds)
    }
}

impl Grid {
    fn place(mut self, b: [f64; 4]) -> Result<Marks, Error> {
        let width_mm = b[2] - b[0];
        let length_mm = b[3] - b[1];
        let (along, across) = if self.vertical { (length_mm, width_mm) } else { (width_mm, length_mm) };
        if !(2..=Paired::MAX_PAIRS).contains(&self.pairs)
            || !along.is_finite()
            || !across.is_finite()
            || along <= self.size * self.pairs as f64
            || across <= 2. * self.size
        {
            return Err(Error::Invalid("use 2–491 pairs and leave a gap between squares".into()));
        }
        if self.bar.is_some() && across <= 3. * self.size + 2. * GAP + EPS {
            return Err(Error::Invalid("not enough room for the leading bar between the squares".into()));
        }
        // Without a bar, four identical corners carry no orientation.
        if self.pairs == 2 && self.bar.is_none() {
            self.vertical = true;
        }
        Ok(Marks { system: MarkSystem::Paired, grid: Some(self), origin_mm: (b[0], b[1]), width_mm, length_mm, printed_mm: b })
    }

    pub(super) fn draw(self, m: &Marks) -> Vec<Mark> {
        let [x, y, r, b] = m.printed_mm;
        let s = self.size;
        let mut out = Vec::with_capacity(self.pairs * 2 + 1);
        for i in 0..self.pairs {
            let t = i as f64 / (self.pairs - 1) as f64;
            for far in [false, true] {
                let (u, v) = if self.vertical {
                    (if far { r - s } else { x }, y + t * (b - y - s))
                } else {
                    (x + t * (r - x - s), if far { b - s } else { y })
                };
                out.push(Mark::Square([u, v, u + s, v + s]));
            }
        }
        if let Some(edge) = self.bar {
            let left = if edge == FeedEdge::Right { r - s } else { x };
            let top = if edge == FeedEdge::Bottom { b - s } else { y };
            out.push(Mark::Bar(if self.vertical { [x + s + GAP, top, r - s - GAP, top + s] } else { [left, y + s + GAP, left + s, b - s - GAP] }));
        }
        out
    }
}

// Infer the grid from the actual paths, including translations and reordered children.
pub(super) fn read(marks: &[Mark]) -> Result<Marks, Error> {
    let invalid = || Error::Invalid("expected aligned pairs of equal squares and at most one leading bar".into());
    if marks.len() > 2 * Paired::MAX_PAIRS + 1 || !marks.iter().flat_map(Mark::bounds).all(f64::is_finite) {
        return Err(invalid());
    }
    let mut squares: Vec<_> = marks.iter().filter(|m| matches!(m, Mark::Square(_))).collect();
    if squares.len() < 4 || !squares.len().is_multiple_of(2) || marks.len() - squares.len() > 1 {
        return Err(invalid());
    }
    let bar = marks.iter().find(|m| matches!(m, Mark::Bar(_))).map(Mark::bounds);
    let bounds = printed(marks, std::iter::repeat(0.));
    let first = squares[0].bounds();
    let size = first[2] - first[0];
    if !(1. - 1e-6..=20. + 1e-6).contains(&size) {
        return Err(invalid());
    }
    let same = |a: [f64; 4], b: [f64; 4]| a.into_iter().zip(b).all(|(x, y)| (x - y).abs() <= EPS);
    for vertical in [true, false] {
        let axis = usize::from(vertical);
        let edge = bar.map(|rect| match (vertical, (rect[axis] - bounds[axis]).abs() <= EPS) {
            (true, true) => FeedEdge::Top,
            (true, false) => FeedEdge::Bottom,
            (false, true) => FeedEdge::Left,
            (false, false) => FeedEdge::Right,
        });
        let grid = Grid { size, pairs: squares.len() / 2, vertical, bar: edge };
        let Ok(layout) = grid.place(bounds) else { continue };
        let mut expected = layout.marks();
        if let Some(rect) = bar
            && !expected.pop().is_some_and(|m| same(m.bounds(), rect))
        {
            continue;
        }
        // Split the two rails first so tiny conversion errors cannot swap a pair.
        let order = |m: &Mark| {
            let a = m.bounds();
            (a[1 - axis] > (bounds[1 - axis] + bounds[3 - axis]) * 0.5, a[axis])
        };
        let cmp = |a: &Mark, b: &Mark| {
            let (rail, x) = order(a);
            let (other, y) = order(b);
            rail.cmp(&other).then(x.total_cmp(&y))
        };
        squares.sort_by(|a, b| cmp(a, b));
        expected.sort_by(cmp);
        if expected.iter().zip(&squares).all(|(a, b)| same(a.bounds(), b.bounds())) {
            return Ok(layout);
        }
    }
    Err(invalid())
}
