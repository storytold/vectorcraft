//! Matching blues and violets that a press cannot print.
//!
//! A line of constant CIELAB hue turns toward purple as a blue loses chroma, so the printable color
//! nearest to a strong blue in CIELAB looks purple. OKLab predicts the hue of blues better
//! (<https://bottosson.github.io/posts/oklab/>), and a color outside the press's gamut whose OKLab
//! hue is between azure and violet is matched there. Other hues are matched in CIELAB, and in
//! between the inks of the two matches are mixed. The hue ranges and the weights are VectorCraft's
//! own values.

use super::lab::{Lab, lab_to_xyz};

/// OKLab hues in degrees: the share of the OKLab match grows from the first to the second and falls
/// from the third to the fourth. The two matches of a strong violet differ much in lightness and
/// chroma, so the share falls slowly.
const HUES: [f32; 4] = [230.0, 265.0, 282.0, 332.0];
/// OKLab chroma at which the OKLab match begins and from which it counts in full. A neutral has no
/// hue to keep.
const CHROMA: [f32; 2] = [0.02, 0.06];
/// CIELAB lightness from which the OKLab match fades, and at which it ends: light tints, which would
/// lose their color to gain a little lightness.
const LIGHT: [f32; 2] = [70.0, 90.0];
/// Black ink at which the OKLab match ends. A build with much black is dark, and OKLab makes much of
/// small differences there.
const BLACK: f32 = 0.3;
/// Size of an OKLab difference against a CIELAB one, for the solver, and the weight of its lightness
/// and its hue against its chroma.
const SCALE: f32 = 200.0;
const LIGHTNESS: f32 = 0.9;
const HUE: f32 = 2.0;

/// Share of the second cone response that the first has at least. Light has more than about 0.17,
/// sRGB blue 0.31. A CIELAB color can have less, even below 0, where OKLab gives a wrong hue.
const CONES: f32 = 0.2;

/// OKLab's cone responses to a D50 CIELAB color, in single precision for the solver.
fn cones(lab: Lab) -> [f32; 3] {
    let [x, y, z] = lab_to_xyz(lab);
    // OKLab's matrix from linear sRGB to cone responses, times the D50 matrix from XYZ to linear sRGB.
    [
        0.770_598_7 * x + 0.349_401_2 * y - 0.112_005_3 * z,
        0.005_554_6 * x + 0.937_104 * y + 0.069_728 * z,
        0.046_313_7 * x + 0.252_780_1 * y + 0.851_375_1 * z,
    ]
}

/// `cones` mixed with the gray of the lightness `l` as far as [`CONES`] asks.
fn like_light(cones: [f32; 3], l: f32) -> [f32; 3] {
    let missing = CONES * cones[1] - cones[0];
    if missing <= 0.0 {
        return cones;
    }
    let gray = lab_to_xyz(Lab::new(l, 0.0, 0.0))[1];
    let share = missing / (missing + (1.0 - CONES) * gray);
    cones.map(|v| v + (gray - v) * share)
}

/// OKLab `[l, a, b]` of cone responses.
fn oklab(cones: [f32; 3]) -> [f32; 3] {
    let [l, m, s] = cones.map(f32::cbrt);
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

/// 0 at `from`, 1 at `to`, with a level start and end.
fn smooth(from: f32, to: f32, v: f32) -> f32 {
    let t = ((v - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A blue or violet to match.
pub(super) struct Blue {
    lab: Lab,
    ok: [f32; 3],
    /// Unit vector of the hue in OKLab's a and b.
    hue: [f32; 2],
    /// How much of the match is made in OKLab, above 0 and up to 1.
    share: f32,
}

impl Blue {
    /// `lab` when it is one of the colors matched in OKLab.
    pub(super) fn new(lab: Lab) -> Option<Self> {
        // The blues and violets of OKLab have a negative b* here, and most colors are not blue.
        if lab.b >= 0.0 {
            return None;
        }
        let ok = oklab(like_light(cones(lab), lab.l));
        let chroma = ok[1].hypot(ok[2]);
        let angle = ok[2].atan2(ok[1]).to_degrees().rem_euclid(360.0);
        let share = smooth(HUES[0], HUES[1], angle)
            * smooth(HUES[3], HUES[2], angle)
            * smooth(CHROMA[0], CHROMA[1], chroma)
            * smooth(LIGHT[1], LIGHT[0], lab.l);
        (share > 0.0).then(|| Self { lab, ok, hue: [ok[1] / chroma, ok[2] / chroma], share })
    }

    /// This color printed with `black` (0..1) ink, or `None` when that is too much black for the
    /// OKLab match.
    pub(super) fn with_black(self, black: f32) -> Option<Self> {
        let share = self.share * smooth(BLACK, 0.0, black);
        (share > 0.0).then_some(Self { share, ..self })
    }

    /// The OKLab differences of `other` from this color in lightness, chroma and hue, weighted. Their
    /// squares add up to how badly it matches.
    pub(super) fn differences(&self, other: Lab) -> [f32; 3] {
        let ok = oklab(cones(other));
        let (a, b) = (ok[1] - self.ok[1], ok[2] - self.ok[2]);
        [SCALE * LIGHTNESS * (ok[0] - self.ok[0]), SCALE * (a * self.hue[0] + b * self.hue[1]), SCALE * HUE * (b * self.hue[0] - a * self.hue[1])]
    }

    /// The inks of the CIELAB match and of the OKLab match, mixed.
    pub(super) fn mix(&self, cielab: [f32; 3], oklab: [f32; 3]) -> [f32; 3] {
        [0, 1, 2].map(|i| cielab[i] + (oklab[i] - cielab[i]) * self.share)
    }

    /// The CIELAB hue in degrees that a color of lightness `l` and chroma `c` takes to look like the
    /// hue of this one, moved from this color's own CIELAB hue by `amount` (0..1) of the way.
    pub(super) fn hue_at(&self, l: f32, c: f32, amount: f32) -> f32 {
        let own = self.lab.hue();
        let mut turn = 0.0f32;
        for _ in 0..4 {
            let ok = oklab(cones(Lab::from_lch(l, c, own + turn)));
            // The angle from this color's OKLab hue to that of the CIELAB color.
            let off = (ok[2] * self.hue[0] - ok[1] * self.hue[1]).atan2(ok[1] * self.hue[0] + ok[2] * self.hue[1]);
            turn = (turn - off.to_degrees()).clamp(-60.0, 60.0);
        }
        own + turn * self.share * amount
    }
}

#[cfg(test)]
mod tests {
    use super::super::lab::srgb_to_lab;
    use super::super::{Cms, CmykSpace, ColorSettings, GENERIC_CMYK, GenericCmyk, Intent, delta_e76, delta_e2000, measured};
    use super::Lab;
    use crate::libraries::srgb_to_oklab;

    /// Every built-in press model: Generic CMYK and the spaces computed from measured data.
    fn press_names() -> impl Iterator<Item = &'static str> {
        [GENERIC_CMYK].into_iter().chain(measured::CONDITIONS.map(|c| c.name))
    }

    fn presses() -> Vec<(&'static str, Cms)> {
        press_names().map(|cmyk| (cmyk, Cms::new(&ColorSettings { cmyk: cmyk.into(), ..ColorSettings::default() }).unwrap())).collect()
    }

    fn rgb(hex: u32) -> [f32; 3] {
        [hex >> 16, hex >> 8, hex].map(|v| (v & 0xff) as f32 / 255.0)
    }

    /// How far, in degrees, the OKLab hue turns from sRGB `a` to sRGB `b`.
    fn turn(a: [f32; 3], b: [f32; 3]) -> f64 {
        let [a, b] = [a, b].map(srgb_to_oklab);
        (a[1] * b[2] - a[2] * b[1]).atan2(a[1] * b[1] + a[2] * b[2]).to_degrees()
    }

    /// Blues no press prints come out as the blue nearest in look, within the ink limit.
    #[test]
    fn strong_blues_print_blue() {
        for (press, cms) in presses() {
            for intent in [Intent::Perceptual, Intent::RelativeColorimetric, Intent::Saturation] {
                for blue in [0x00_00ff, 0x1e_5aff, 0x00_50ff, 0x33_66cc, 0x66_33cc, 0x7f_00ff] {
                    let inks = cms.srgb_to_cmyk(rgb(blue), intent);
                    let turned = turn(rgb(blue), cms.cmyk_to_srgb(inks, false));
                    assert!(turned.abs() < 10.0, "{press} {intent:?} #{blue:06x}: the hue turns by {turned:.1}° with {inks:?}");
                    assert!(inks.iter().sum::<f32>() < 3.001, "{press} {intent:?} #{blue:06x}: {inks:?}");
                }
            }
        }
    }

    /// Without black-point compensation a strong blue prints blue, and no dark blue is grayed with
    /// yellow or magenta to get darker, or ends clearly farther from its source than the CIELAB match.
    #[track_caller]
    fn navies_stay_saturated(intent: Intent) {
        let on_paper = intent == Intent::AbsoluteColorimetric;
        for cmyk in press_names() {
            let press = format!("{cmyk} {intent:?}");
            let cms = Cms::new(&ColorSettings { cmyk: cmyk.into(), bpc: false, ..ColorSettings::default() }).unwrap();
            let CmykSpace::Generic(g) = &cms.cmyk else { panic!("{press} is a built-in press") };
            let blue = turn(rgb(0x00_00ff), cms.cmyk_to_srgb(cms.srgb_to_cmyk(rgb(0x00_00ff), intent), on_paper));
            assert!(blue.abs() < 10.0, "{press}: the hue of blue turns by {blue:.1}°");
            for step in 0..13 * 9 * 9u16 {
                let [hue, saturation, value] = [step / 81, step / 9 % 9, step % 9].map(f32::from);
                // Red, green and blue of HSB hues 200 to 260.
                let color = [5.0, 3.0, 1.0].map(|n: f32| {
                    let k = (n + (200.0 + 5.0 * hue) / 60.0) % 6.0;
                    (0.25 + 0.05 * value) * (1.0 - (0.4 + 0.075 * saturation) * k.min(4.0 - k).clamp(0.0, 1.0))
                });
                let source = srgb_to_lab(color);
                let [c, m, y, k] = cms.srgb_to_cmyk(color, intent);
                let target = g.gamut_map(source, intent, false);
                let cielab = GenericCmyk::solve_cmy_in(|[c, m, y]| g.to_lab_rel([c, m, y, k]), target, [c, m, y]);
                assert!(m < cielab[1] + 0.002 && y < cielab[2] + 0.002, "{press} {color:?}: {:?}, not {cielab:?}", [c, m, y, k]);
                let off = |[c, m, y]: [f32; 3]| {
                    let printed = if on_paper { g.to_lab_abs([c, m, y, k]) } else { g.to_lab_rel([c, m, y, k]) };
                    delta_e2000(printed, source)
                };
                let farther = off([c, m, y]) - off(cielab);
                assert!(farther < 0.9, "{press} {color:?}: ΔE2000 {farther:.2} farther with {:?} than with {cielab:?}", [c, m, y, k]);
            }
        }
    }

    #[test]
    fn absolute_colorimetric_keeps_navies() {
        navies_stay_saturated(Intent::AbsoluteColorimetric);
    }

    #[test]
    fn relative_colorimetric_without_compensation_keeps_navies() {
        navies_stay_saturated(Intent::RelativeColorimetric);
    }

    /// Printable colors and hues other than blue and violet keep the inks of the CIELAB match.
    #[test]
    fn printable_colors_and_other_hues_keep_their_inks() {
        let (_, cms) = &presses()[0];
        for (color, inks) in [
            (0x87_ceeb, [0.436_576, 0.028_987, 0.048_556, 0.0]),
            (0x5a_7d9a, [0.702_336, 0.463_939, 0.273_601, 0.001_476]),
            (0x80_8080, [0.505_193, 0.422_055, 0.420_323, 0.074_751]),
            (0xf1_c27d, [0.058_455, 0.256_613, 0.564_754, 0.0]),
            (0x00_ffff, [0.747_620, 0.0, 0.314_442, 0.0]),
            (0xc0_00a0, [0.260_649, 1.0, 0.0, 0.0]),
            (0xff_6600, [0.0, 0.728_752, 1.0, 0.0]),
        ] {
            let got = cms.srgb_to_cmyk(rgb(color), Intent::RelativeColorimetric);
            let moved = [0, 1, 2, 3].map(|ink: usize| (got[ink] - inks[ink]).abs()).into_iter().fold(0.0, f32::max);
            assert!(moved < 1e-4, "#{color:06x}: {got:?}, not {inks:?}");
        }
    }

    /// What `steps` + 1 colors from sRGB `from` to `to` show as when printed.
    fn ramp(cms: &Cms, [from, to]: [u32; 2], steps: u16) -> Vec<Lab> {
        let [from, to] = [from, to].map(rgb);
        let shown = |i: u16| {
            let t = f32::from(i) / f32::from(steps);
            let color = [0, 1, 2].map(|c| from[c] + (to[c] - from[c]) * t);
            cms.cmyk_display_lab(cms.srgb_to_cmyk(color, Intent::RelativeColorimetric))
        };
        (0..=steps).map(shown).collect()
    }

    /// Neighboring colors on fine ramps through blue stay close, also where they leave the gamut.
    #[test]
    fn ramps_through_blue_have_no_steps() {
        let ramps = [[0x00_0000, 0x00_00ff], [0x00_00ff, 0xff_ffff], [0x00_50ff, 0xa0_d8ff], [0x33_66cc, 0x00_00ff]];
        for (press, cms) in presses() {
            for ends in ramps {
                let shown = ramp(&cms, ends, 2048);
                assert_eq!(shown.len(), 2049, "{press}: both ends and the colors between them");
                let step = shown.windows(2).map(|w| delta_e76(w[0], w[1])).fold(0.0, f32::max);
                assert!(step < 1.2, "{press}: ΔE {step:.2} on {ends:06x?}");
            }
        }
    }

    /// Ramps through violet, where one match gives way to the other, show no edge: the color changes
    /// evenly and does not turn dark and light again.
    #[test]
    fn ramps_through_violet_have_no_dark_edge() {
        // The most ΔE2000 over 1/32 of the ramp, per press in the order of `presses` (Generic,
        // FOGRA51, FOGRA52, FOGRA39, FOGRA27, FOGRA28, FOGRA29), and the most L* that it falls by in all.
        let ramps =
            [([0x00_00ff, 0xff_00ff], [1.8, 2.1, 2.5, 2.1, 2.4, 2.3, 2.5], 2.5), ([0xff_00ff, 0x00_ffff], [4.6, 5.6, 4.6, 5.3, 5.5, 5.3, 4.6], 11.0)];
        assert_eq!(presses().len(), ramps[0].1.len());
        for (p, (press, cms)) in presses().into_iter().enumerate() {
            for (ends, fastest, falls) in ramps {
                let shown = ramp(&cms, ends, 512);
                let change = shown.windows(17).map(|w| delta_e2000(w[0], w[16])).fold(0.0, f32::max);
                assert!(change < fastest[p], "{press}: ΔE2000 {change:.2} over 1/32 of {ends:06x?}");
                let fall: f32 = shown.windows(2).map(|w| (w[0].l - w[1].l).max(0.0)).sum();
                assert!(fall < falls, "{press}: L* falls by {fall:.1} on {ends:06x?}");
            }
        }
    }

    /// The same for CIELAB blues outside sRGB, of wide RGB spaces and beyond any light.
    #[test]
    fn ramps_through_lab_blues_have_no_steps() {
        let ramps = [[[20.0, 30.0, -128.0], [90.0, 0.0, 0.0]], [[0.0, 0.0, -128.0], [80.0, 0.0, -128.0]]];
        for (press, cms) in presses() {
            let shown = |l, a, b| cms.cmyk_display_lab(cms.lab_to_cmyk(Lab::new(l, a, b), Intent::RelativeColorimetric));
            for [from, to] in ramps {
                let at = |i: u16| {
                    let [l, a, b] = [0, 1, 2].map(|c| from[c] + (to[c] - from[c]) * f32::from(i) / 256.0);
                    shown(l, a, b)
                };
                let shown: Vec<_> = (0..=256).map(at).collect();
                let step = shown.windows(2).map(|w| delta_e76(w[0], w[1])).fold(0.0, f32::max);
                assert!(step < 1.2, "{press}: ΔE {step:.2} from {from:?} to {to:?}");
            }
            // An ink that the first match puts on its bound in one tiny step leaves the others to move.
            let step = delta_e76(shown(12.121_084, 42.139_187, -69.127_52), shown(12.279_499, 42.376_564, -69.516_93));
            assert!(step < 1.0, "{press}: ΔE {step:.2} between neighbors");
        }
    }
}
