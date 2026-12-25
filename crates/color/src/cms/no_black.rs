//! Colors printed with cyan, magenta and yellow only (Edit › Edit Colors › Convert to CMY): the
//! three inks whose media-relative Lab is closest to the Lab a color prints as, with no black.
//!
//! The three inks can't print colors as dark as black ink can, so a dark color becomes the closest
//! one they reach. The built-in press models keep the sum of the inks within their total ink limit.

use std::sync::Arc;

use super::{Cms, CmykSpace, Intent};
use crate::Color;

/// Below this an ink is written as 0.
const LEAST_INK: f32 = 1e-4;

impl Cms {
    /// `c` as a CMYK color with no black that looks as close to it as cyan, magenta and yellow can
    /// print. A CMYK color that has no black is returned as it is; any other color is separated with
    /// `intent` first.
    pub fn without_black(&self, c: &Color, intent: Intent) -> Color {
        if matches!(c, Color::Cmyk { k: 0.0, .. }) {
            return *c;
        }
        let inks = self.to_cmyk(c, intent).map(|v| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 });
        let [c, m, y, k] = inks;
        if k == 0.0 {
            return Color::cmyk(c, m, y, 0.0);
        }
        // Black added to each ink as the profile-free formula adds it: exact for that space, and
        // close enough to start the search from in the others.
        let start = [c, m, y].map(|v| 1.0 - (1.0 - v) * (1.0 - k));
        let [c, m, y] = match &self.cmyk {
            CmykSpace::Device => start,
            CmykSpace::Generic(press) => press.without_black(inks, start),
            CmykSpace::Icc(profile) => profile.without_black(inks, start).unwrap_or(start),
        }
        .map(|v| if v < LEAST_INK { 0.0 } else { v });
        Color::cmyk(c, m, y, 0.0)
    }
}

/// [`Cms::without_black`] for the pixels of an image, read from a table that is solved only where
/// the image has colors: a photo can hold more colors than can be solved one by one. A color
/// between the table's entries mixes the entries around it, and a CMYK pixel without black keeps
/// its inks.
pub struct NoBlackTable {
    cms: Arc<Cms>,
    rgb: Vec<Option<[f32; 3]>>,
    cmyk: Vec<Option<[f32; 3]>>,
}

impl NoBlackTable {
    /// Steps along each of R, G and B, and along each of C, M, Y and K.
    const RGB_STEPS: usize = 32;
    const CMYK_STEPS: usize = 16;

    /// An empty table for colors in the spaces of `cms`, converted with its rendering intent.
    pub fn new(cms: Arc<Cms>) -> Self {
        Self { cms, rgb: vec![], cmyk: vec![] }
    }

    /// Whether the table was made for this very context, not an equal one.
    pub fn is_for(&self, cms: &Arc<Cms>) -> bool {
        Arc::ptr_eq(&self.cms, cms)
    }

    /// `c` with no black, as [`Cms::without_black`] gives it.
    pub fn convert(&mut self, c: &Color) -> Color {
        let Self { cms, rgb, cmyk } = self;
        let solve = |c: Color| match cms.without_black(&c, cms.settings().intent) {
            Color::Cmyk { c, m, y, .. } => [c, m, y],
            // `without_black` always gives CMYK.
            _ => [0.0; 3],
        };
        let [c, m, y] = match *c {
            Color::Cmyk { k: 0.0, .. } => return *c,
            Color::Rgb { r, g, b } => mix(rgb, Self::RGB_STEPS, [r, g, b], |[r, g, b]| solve(Color::rgb(r, g, b))),
            Color::Cmyk { c, m, y, k } => mix(cmyk, Self::CMYK_STEPS, [c, m, y, k], |[c, m, y, k]| solve(Color::cmyk(c, m, y, k))),
            Color::Gray { .. } | Color::Lab { .. } => solve(*c),
        };
        Color::cmyk(c, m, y, 0.0)
    }
}

/// The value at `at` (0..1 along each axis) of `table`, a grid of `steps` steps an axis, mixed
/// linearly from the entries around it. `solve` gives an entry the first time it is read.
pub(super) fn mix<const N: usize, const M: usize>(
    table: &mut Vec<Option<[f32; M]>>,
    steps: usize,
    at: [f32; N],
    solve: impl Fn([f32; N]) -> [f32; M],
) -> [f32; M] {
    if table.is_empty() {
        table.resize((0..N).fold(1, |n, _| n * (steps + 1)), None);
    }
    let cell = at.map(|v| {
        let x = v.clamp(0.0, 1.0) * steps as f32;
        let low = (x as usize).min(steps - 1);
        (low, x - low as f32)
    });
    let mut out = [0.0f32; M];
    for corner in 0..1usize << N {
        let (mut weight, mut index, mut entry) = (1.0f32, 0, [0.0f32; N]);
        for (axis, ((low, part), value)) in cell.iter().zip(&mut entry).enumerate() {
            let high = (corner >> axis) & 1;
            weight *= if high == 1 { *part } else { 1.0 - *part };
            index = index * (steps + 1) + low + high;
            *value = (low + high) as f32 / steps as f32;
        }
        if weight == 0.0 {
            continue;
        }
        let inks = match table.get_mut(index) {
            Some(slot) => *slot.get_or_insert_with(|| solve(entry)),
            None => solve(entry),
        };
        for (o, v) in out.iter_mut().zip(inks) {
            *o += weight * v;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::{ColorSettings, DEVICE_CMYK, FOGRA51_CMYK, GENERIC_CMYK, delta_e76, delta_e2000, icc_bytes};
    use super::*;

    const INTENT: Intent = Intent::RelativeColorimetric;

    /// The profile-free space, a built-in press, a measured press, and a press read from an ICC file.
    fn spaces() -> [(&'static str, Cms); 4] {
        let built_in = |cmyk: &str| Cms::new(&ColorSettings { cmyk: cmyk.into(), ..ColorSettings::default() }).unwrap();
        let icc = Cms::default().with_cmyk_icc(&icc_bytes(GENERIC_CMYK).unwrap()).unwrap();
        [("device", built_in(DEVICE_CMYK)), ("generic", built_in(GENERIC_CMYK)), ("measured", built_in(FOGRA51_CMYK)), ("ICC", icc)]
    }

    fn inks(c: Color) -> [f32; 4] {
        let Color::Cmyk { c, m, y, k } = c else { panic!("CMYK: {c:?}") };
        [c, m, y, k]
    }

    /// Colors three inks can print keep their look when their black is replaced, in every kind of
    /// CMYK space.
    #[test]
    fn a_color_in_reach_keeps_its_look_without_black() {
        for (space, cms) in spaces() {
            for c in [
                Color::cmyk(0.0, 0.0, 0.0, 0.1),
                Color::cmyk(0.0, 0.0, 0.0, 0.4),
                Color::cmyk(0.0, 0.0, 0.0, 0.8),
                Color::cmyk(0.3, 0.5, 0.2, 0.2),
                Color::cmyk(0.2, 0.2, 0.2, 0.6),
                Color::gray(0.5),
                Color::rgb(0.45, 0.4, 0.35),
            ] {
                let out = cms.without_black(&c, INTENT);
                assert_eq!(inks(out)[3], 0.0, "{space} {c:?}");
                // What the separation with black prints.
                let with_black = cms.cmyk_to_lab(cms.to_cmyk(&c, INTENT));
                let off = delta_e2000(cms.cmyk_to_lab(inks(out)), with_black);
                assert!(off < 2.0, "{space} {c:?}: ΔE {off}, {out:?}");
            }
        }
    }

    /// A dark color out of reach of three inks, also with full inks of its own, becomes the closest
    /// mix: none of a grid of mixes prints closer to it.
    #[test]
    fn a_color_out_of_reach_becomes_the_closest_mix() {
        const STEPS: usize = 11;
        for (space, cms) in spaces() {
            // Media-relative Lab, as the search measures a color.
            let lab = |inks: [f32; 4]| match &cms.cmyk {
                CmykSpace::Icc(profile) => profile.to_d50_lab(&inks, INTENT, false).unwrap().0,
                _ => cms.cmyk_to_lab(inks),
            };
            let grid = (0..STEPS.pow(3)).map(|i| [i % STEPS, i / STEPS % STEPS, i / STEPS.pow(2)].map(|v| v as f32 / (STEPS - 1) as f32));
            let mixes: Vec<_> = grid.map(|[c, m, y]| lab([c, m, y, 0.0])).collect();
            for [c, m, y, k] in [[1.0, 0.0, 1.0, 0.6], [0.2, 0.0, 0.0, 1.0], [0.8, 0.5, 0.5, 1.0]] {
                let target = lab([c, m, y, k]);
                let out = inks(cms.without_black(&Color::cmyk(c, m, y, k), INTENT));
                let best = mixes.iter().map(|mix| delta_e76(*mix, target)).fold(f32::INFINITY, f32::min);
                let got = delta_e76(lab(out), target);
                assert!(got < best + 0.01, "{space} {:?}: {got} off with {out:?}, a grid mix is {best} off", [c, m, y, k]);
            }
        }
    }

    /// Black is out of reach: it becomes about the darkest color the three inks print, and black ink
    /// alone and a rich black both do.
    #[test]
    fn black_becomes_the_darkest_mix_of_the_three_inks() {
        for (space, cms) in spaces() {
            let dark = cms.cmyk_to_lab([0.9, 0.9, 0.9, 0.0]).l;
            for c in [Color::cmyk(0.0, 0.0, 0.0, 1.0), Color::cmyk(0.75, 0.68, 0.67, 0.9), Color::BLACK, Color::gray(1.0)] {
                let out = inks(cms.without_black(&c, INTENT));
                assert_eq!(out[3], 0.0, "{space} {c:?}");
                let l = cms.cmyk_to_lab(out).l;
                assert!(l < dark, "{space} {c:?}: L {l}, 90% of each ink prints {dark}");
            }
        }
    }

    /// A color that has no black keeps its numbers, so converting twice changes nothing more, and
    /// white has no ink.
    #[test]
    fn a_color_without_black_stays_as_it_is() {
        for (space, cms) in spaces() {
            let mixed = Color::cmyk(0.123, 0.987, 0.5, 0.0);
            assert_eq!(cms.without_black(&mixed, INTENT), mixed, "{space}");
            let once = cms.without_black(&Color::cmyk(0.1, 0.2, 0.3, 0.6), INTENT);
            assert_eq!(cms.without_black(&once, INTENT), once, "{space}");
            assert_eq!(cms.without_black(&Color::gray(0.0), INTENT), Color::cmyk(0.0, 0.0, 0.0, 0.0), "{space}");
        }
    }

    /// The table for pixels looks as the solved colors do, also between its entries, and keeps the
    /// inks of a pixel without black.
    #[test]
    fn the_pixel_table_matches_the_solved_colors() {
        for (space, cms) in spaces() {
            let cms = Arc::new(cms);
            let mut table = NoBlackTable::new(cms.clone());
            for c in [
                Color::rgb8(255, 0, 0),
                Color::rgb8(113, 98, 84),
                Color::rgb8(37, 61, 52),
                Color::rgb8(201, 188, 170),
                Color::cmyk(0.21, 0.33, 0.47, 0.29),
                Color::cmyk(0.0, 0.0, 0.0, 0.71),
                Color::cmyk(0.0, 0.0, 0.0, 1.0),
            ] {
                let (read, solved) = (inks(table.convert(&c)), inks(cms.without_black(&c, INTENT)));
                assert_eq!(read[3], 0.0, "{space} {c:?}");
                let off = delta_e2000(cms.cmyk_to_lab(read), cms.cmyk_to_lab(solved));
                assert!(off < 2.0, "{space} {c:?}: ΔE {off}, {read:?} for {solved:?}");
            }
            let kept = Color::cmyk(0.123, 0.456, 0.789, 0.0);
            assert_eq!(table.convert(&kept), kept, "{space}");
        }
    }

    /// Reading a color solves only the entries around it, and reading it again solves none.
    #[test]
    fn the_pixel_table_solves_an_entry_once() {
        let mut table = vec![];
        let solved = std::cell::Cell::new(0);
        let mut read = |at| {
            mix(&mut table, 4, at, |[a, b]: [f32; 2]| {
                solved.set(solved.get() + 1);
                [a, b, a + b]
            })
        };
        let first = read([0.3, 0.6]);
        for (got, want) in first.into_iter().zip([0.3, 0.6, 0.9]) {
            assert!((got - want).abs() < 1e-5, "{first:?}");
        }
        assert_eq!(solved.get(), 4, "the four entries around it");
        assert_eq!(read([0.3, 0.6]), first);
        assert_eq!(solved.get(), 4, "nothing solved again");
        assert_eq!(read([1.0, 1.0]), [1.0, 1.0, 2.0], "the last entry");
        assert_eq!(solved.get(), 5, "an entry read exactly needs no neighbors");
    }
}
