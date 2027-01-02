//! The swatches that one tiling pattern opens as. Most patterns have one. An uncolored pattern has one for each
//! color it draws in, and a cell that blends can have two. A cell with coarse images, or with lines that a matrix
//! stretches, has one for each way these are drawn at the sizes it is placed at ([`ArtSize`]).

use vectorcraft_doc::swatches::walk_with_masks_once;

use super::art_size::ArtSize;
use super::{Arc, BlendMode, HashSet, Node, NodeKind, Paint};

/// A tiling pattern read this many times with the same art is taken to always draw it. A colored one draws the
/// same wherever it has the same size, so all of its readings count.
const PATTERN_REUSE: u32 = 16;

/// A colored tiling pattern is read at most this many times, and once more when its art blends and none of its
/// swatches is for the object ([`CellArt::takes`]). After that, a use at another size takes the swatch read at the
/// nearest one.
const MAX_READINGS: u32 = 2 * PATTERN_REUSE;

/// What the cell of a tiling pattern draws, as far as it tells two readings of the cell apart.
#[derive(PartialEq)]
pub(super) struct CellArt {
    /// The paints of its leaves, in order, colorized images' colors included.
    paints: Vec<Paint>,
    /// Which of its images have hard pixels, those in opacity masks included.
    hard: Vec<bool>,
    /// The blend mode that all of the art has, or Normal.
    blend: BlendMode,
    /// Whether the objects painted with the swatch have that blend mode rather than its art.
    lifted: bool,
}

impl CellArt {
    /// The art `nodes`, all of which has the blend mode `blend`, for an object that can take a blend mode
    /// (`lifts`) or for one that cannot.
    pub(super) fn of(nodes: &[Arc<Node>], blend: BlendMode, lifts: bool) -> Self {
        let (mut paints, mut hard, mut masks) = (vec![], vec![], HashSet::new());
        for n in nodes {
            n.walk(&mut |c| {
                paints.extend(c.appearance.items.iter().map(|i| i.paint().clone()));
                paints.extend(c.extras().colorize.as_deref().cloned());
            });
            walk_with_masks_once(n, &mut masks, &mut |c| {
                if matches!(c.kind, NodeKind::Image(_)) {
                    hard.push(c.extras().pixelated);
                }
            });
        }
        Self { paints, hard, blend, lifted: lifts && blend != BlendMode::Normal }
    }

    /// Whether the objects painted with the swatch have the blend mode of the art, which has none in the swatch.
    pub(super) fn is_lifted(&self) -> bool {
        self.lifted
    }

    /// The blend mode of an object painted with the swatch.
    pub(super) fn object_blend(&self) -> BlendMode {
        if self.lifted { self.blend } else { BlendMode::Normal }
    }

    /// Is the swatch for an object that can take a blend mode (`lifts`), or for one that cannot? One whose art
    /// has no blend mode is for both.
    fn takes(&self, lifts: bool) -> bool {
        self.blend == BlendMode::Normal || self.lifted == lifts
    }
}

/// A swatch made for a tiling pattern.
pub(super) struct PatternReading {
    /// What the cell drew, for comparison with other readings of it.
    pub(super) art: CellArt,
    /// The name of the swatch in the document.
    pub(super) name: String,
    /// The size that the art was read at.
    pub(super) size: ArtSize,
    /// How often the pattern was read and drew this art.
    times: u32,
}

impl PatternReading {
    /// Is the swatch the one of a cell that, read at `size`, drew `art`?
    fn draws(&self, art: &CellArt, size: &ArtSize) -> bool {
        self.art == *art && self.size.same_lines(size)
    }
}

/// The swatches made for one tiling pattern.
#[derive(Default)]
pub(super) struct PatternReadings {
    swatches: Vec<PatternReading>,
    /// How often the pattern was read.
    times: u32,
}

impl PatternReadings {
    /// The swatch for a use of the pattern at `size`, when the cell does not have to be read for it, and whether
    /// it is the one of the nearest size. An uncolored pattern draws in the current color: it is read again unless
    /// it always drew the same at this size. The art of a cell that blends can have two swatches there, one for
    /// each `lifts` ([`CellArt::of`]).
    pub(super) fn known(&self, size: &ArtSize, lifts: bool, colored: bool) -> Option<(&PatternReading, bool)> {
        let mut seen = self.swatches.iter().filter(|r| r.size.fits(size));
        let (made, times) = match (seen.next(), seen.next(), seen.next()) {
            (Some(one), None, None) if one.art.takes(lifts) => (one, one.times),
            (Some(a), Some(b), None) if a.art.lifted != b.art.lifted && a.art.blend == b.art.blend && a.art.paints == b.art.paints => {
                (if a.art.lifted == lifts { a } else { b }, a.times.saturating_add(b.times))
            }
            _ if colored => return self.nearest(size, lifts).map(|r| (r, true)),
            _ => return None,
        };
        let times = if colored { self.times } else { times };
        (times >= PATTERN_REUSE).then_some((made, false))
    }

    /// The swatch read at the size nearest to `size`, when the cell was read [`MAX_READINGS`] times.
    fn nearest(&self, size: &ArtSize, lifts: bool) -> Option<&PatternReading> {
        if self.times < MAX_READINGS {
            return None;
        }
        let apart = |r: &PatternReading| r.size.apart(size);
        self.swatches.iter().filter(|r| r.art.takes(lifts)).min_by(|a, b| apart(a).total_cmp(&apart(b)))
    }

    /// Notes that the cell, read at `size`, drew `art`. Returns the swatch made for it before, if there is one.
    pub(super) fn again(&mut self, art: &CellArt, size: &ArtSize) -> Option<&PatternReading> {
        self.times = self.times.saturating_add(1);
        let made = self.swatches.iter_mut().find(|r| r.draws(art, size))?;
        made.times = made.times.saturating_add(1);
        Some(made)
    }

    /// The swatch made for a cell that, read at `size`, drew `art`.
    pub(super) fn made_for(&self, art: &CellArt, size: &ArtSize) -> Option<&PatternReading> {
        self.swatches.iter().find(|r| r.draws(art, size))
    }

    /// Adds the swatch `name` with the `art` that the cell drew at `size`.
    pub(super) fn add(&mut self, art: CellArt, name: String, size: ArtSize) {
        self.swatches.push(PatternReading { art, name, size, times: 1 });
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Affine, Appearance, Color, NodeId, PathData, Rect, Shape};
    use super::*;

    /// The size of a cell placed `k` times as large as drawn, with images of more sizes than are listed.
    fn at(k: f64) -> ArtSize {
        let mut size = ArtSize::default().of_cell(Affine::scale(k));
        (0..100).for_each(|i| size.samples.note(Affine::scale(1.0 + f64::from(i))));
        size
    }

    /// A cell that draws a square in a gray of `level` %.
    fn cell(level: u32) -> CellArt {
        let square = PathData::from_bezpath(&Rect::new(0.0, 0.0, 1.0, 1.0).to_path(0.1));
        let look = Appearance::basic(Paint::solid(Color::gray(level as f32 / 100.0)), Paint::None, 1.0);
        CellArt::of(&[Arc::new(Node::path(NodeId(1), square, look))], BlendMode::Normal, false)
    }

    /// The swatches of a cell used once at each of the sizes 1 to 100, which draws other art each time it is
    /// read. Each has its size as its name.
    fn used_at_each_size(colored: bool) -> PatternReadings {
        let mut readings = PatternReadings::default();
        for i in 1..=100 {
            let size = at(f64::from(i));
            if readings.known(&size, false, colored).is_none() {
                assert!(readings.again(&cell(i), &size).is_none(), "other art at the size {i}");
                readings.add(cell(i), i.to_string(), size);
            }
        }
        readings
    }

    #[test]
    fn a_colored_cell_used_at_many_sizes_takes_the_swatch_of_the_nearest_one() {
        let readings = used_at_each_size(true);
        assert_eq!(readings.swatches.len(), MAX_READINGS as usize);
        let known = |k: f64| readings.known(&at(k), false, true).map(|(r, nearest)| (r.name.as_str(), nearest));
        let largest = MAX_READINGS.to_string();
        assert_eq!(
            [7.0, 7.2, 7.8, 0.3, 1000.0].map(known),
            [("7", false), ("7", true), ("8", true), ("1", true), (largest.as_str(), true)].map(Some)
        );
    }

    /// The cell blends, and its first 40 uses are by objects that can take its blend mode. The next 40 are by
    /// objects that cannot, which need a swatch of their own.
    #[test]
    fn a_colored_cell_that_blends_is_read_once_more_for_objects_of_the_other_kind() {
        let mut readings = PatternReadings::default();
        let last = MAX_READINGS.to_string();
        for lifts in [true, false] {
            for i in 1..=40 {
                let size = at(f64::from(i));
                let known = readings.known(&size, lifts, true).map(|(r, nearest)| (r.name.as_str(), nearest));
                let expected = match (lifts, i) {
                    (true, _) if i > MAX_READINGS => Some((last.as_str(), true)),
                    (false, 2..) => Some(("1", true)),
                    _ => None,
                };
                assert_eq!(known, expected, "size {i}, lifts {lifts}");
                if known.is_none() {
                    let art = CellArt { blend: BlendMode::Multiply, lifted: lifts, ..cell(i) };
                    assert!(readings.again(&art, &size).is_none());
                    readings.add(art, i.to_string(), size);
                }
            }
        }
        assert_eq!(readings.times, MAX_READINGS + 1);
    }

    /// Only reading an uncolored cell tells the color that it draws in.
    #[test]
    fn an_uncolored_cell_is_read_at_each_size() {
        let readings = used_at_each_size(false);
        assert_eq!(readings.swatches.len(), 100);
        assert!(readings.known(&at(7.2), false, false).is_none());
    }
}
