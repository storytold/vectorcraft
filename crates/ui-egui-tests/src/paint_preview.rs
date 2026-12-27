use egui::Color32;
use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, Paint};
use vectorcraft_ui_egui::testing::steps::paint_preview::gradient_chip_colors;

mod tests {
    use super::*;
    use vectorcraft_color::GradientStop;

    include!("../../ui-egui/src/tests/support/paint_preview/tests.rs");

    #[test]
    fn linear_chip_follows_the_angle() {
        // 5 x 5 grid points on a 20 x 20 chip; White (start) to Black (end).
        let at = |colors: &[Color32], i: usize, j: usize| colors[j * 5 + i];
        let side = gradient_chip_colors(&paint(GradientKind::Linear, 0.0), 20.0, 20.0, 4, 4);
        assert_eq!(at(&side, 0, 2), Color32::WHITE);
        assert_eq!(at(&side, 4, 2), Color32::BLACK);
        assert_eq!(at(&side, 2, 0), at(&side, 2, 4));
        // 90 degrees runs bottom to top: constant along rows, white at the bottom.
        let up = gradient_chip_colors(&paint(GradientKind::Linear, 90.0), 20.0, 20.0, 4, 4);
        assert_eq!(at(&up, 0, 4), Color32::WHITE);
        assert_eq!(at(&up, 0, 0), Color32::BLACK);
        assert_eq!(at(&up, 0, 2), at(&up, 4, 2));
    }

    /// A conic chip sweeps clockwise from its angle, or counterclockwise when the gradient is
    /// mirrored.
    #[test]
    fn conic_chip_sweeps_the_way_the_gradient_turns() {
        let at = |colors: &[Color32], i: usize, j: usize| colors[j * 5 + i].r();
        let mut gp = paint(GradientKind::Conic, 0.0);
        let chip = gradient_chip_colors(&gp, 20.0, 20.0, 4, 4);
        // From the right: a quarter turn on is below the center, halfway around left of it.
        assert!(at(&chip, 2, 4).abs_diff(191) <= 2 && at(&chip, 2, 0).abs_diff(64) <= 2, "{chip:?}");
        assert!(at(&chip, 0, 2).abs_diff(128) <= 2, "{chip:?}");
        let c = craft_geom::kurbo::Point::new(50.0, 50.0);
        gp.geom = Some(vectorcraft_color::GradientGeom { start: c, end: c + craft_geom::kurbo::Vec2::new(10.0, 0.0), aspect: -1.0, focal: None });
        let mirrored = gradient_chip_colors(&gp, 20.0, 20.0, 4, 4);
        assert!(at(&mirrored, 2, 4).abs_diff(64) <= 2 && at(&mirrored, 2, 0).abs_diff(191) <= 2, "{mirrored:?}");
    }

    /// A diamond chip runs from the center out to a square whose edges pass through the chip's
    /// corners: halfway along an edge and halfway to a corner are the same color.
    #[test]
    fn diamond_chip_runs_out_to_the_corners() {
        let at = |colors: &[Color32], i: usize, j: usize| colors[j * 5 + i].r();
        let chip = gradient_chip_colors(&paint(GradientKind::Diamond, 0.0), 20.0, 20.0, 4, 4);
        assert_eq!((at(&chip, 2, 2), at(&chip, 0, 0), at(&chip, 4, 4)), (255, 0, 0), "{chip:?}");
        for (i, j) in [(2, 0), (0, 2), (1, 1), (3, 3)] {
            assert!(at(&chip, i, j).abs_diff(128) <= 2, "({i}, {j}): {chip:?}");
        }
    }

    #[test]
    fn radial_chip_runs_from_the_centre_out() {
        let colors = gradient_chip_colors(&paint(GradientKind::Radial, 0.0), 20.0, 20.0, 4, 4);
        assert_eq!(colors[2 * 5 + 2], Color32::WHITE);
        assert_eq!(colors[0], Color32::BLACK);
    }

    /// A stop at opacity 0 is clear on the chip of every kind, and one at 50% half clear.
    #[test]
    fn chip_shows_the_stops_opacity() {
        for kind in [GradientKind::Linear, GradientKind::Radial, GradientKind::Conic] {
            let mut gp = paint(kind, 0.0);
            gp.gradient.stops = vec![
                GradientStop { opacity: 0.5, ..GradientStop::new(0.0, Color::BLACK) },
                GradientStop { opacity: 0.0, ..GradientStop::new(1.0, Color::BLACK) },
            ];
            let chip = gradient_chip_colors(&gp, 20.0, 20.0, 4, 4);
            let (lo, hi) = chip.iter().fold((u8::MAX, 0), |(lo, hi), c| (lo.min(c.a()), hi.max(c.a())));
            // No grid point of a conic chip lands exactly at the end of its sweep.
            assert!(lo <= if kind == GradientKind::Conic { 12 } else { 0 }, "{kind:?}: {chip:?}");
            assert!(hi.abs_diff(128) <= 1, "{kind:?}: {chip:?}");
        }
        let at = |colors: &[Color32], i: usize, j: usize| colors[j * 5 + i];
        let mut gp = paint(GradientKind::Linear, 0.0);
        gp.gradient.stops[1].opacity = 0.0;
        let chip = gradient_chip_colors(&gp, 20.0, 20.0, 4, 4);
        assert_eq!(at(&chip, 0, 2), Color32::WHITE);
        assert_eq!(at(&chip, 4, 2).a(), 0);
        // Radial: an opaque edge around a clear center.
        let mut gp = paint(GradientKind::Radial, 0.0);
        gp.gradient.stops[0].opacity = 0.0;
        let chip = gradient_chip_colors(&gp, 20.0, 20.0, 4, 4);
        assert_eq!(at(&chip, 2, 2).a(), 0);
        assert_eq!(chip[0], Color32::BLACK);
    }

    #[test]
    fn freeform_chip_shows_the_points_opacity() {
        use craft_geom::kurbo::Point;
        use vectorcraft_color::{Freeform, FreeformPoint};
        let chip = |opacity: f32| {
            let mut gp = paint(GradientKind::Freeform, 0.0);
            let point = FreeformPoint { opacity, ..FreeformPoint::new(Point::new(10.0, 10.0), Color::BLACK) };
            gp.freeform = Some(Freeform { points: vec![point], ..Default::default() });
            gradient_chip_colors(&gp, 20.0, 20.0, 4, 4)
        };
        let (clear, opaque) = (chip(0.0), chip(1.0));
        assert_eq!((clear.len(), opaque.len()), (25, 25), "a color at each corner of the 4 by 4 cells");
        assert!(clear.iter().all(|c| c.a() == 0), "{clear:?}");
        assert!(opaque.iter().all(|c| *c == Color32::BLACK), "{opaque:?}");
    }

    /// A Holographic glow's chip is clear at the corners and nearly opaque at the center; a foil's
    /// chip is opaque everywhere.
    #[test]
    fn holographic_chips_show_a_glow_clear_at_its_edge_and_a_foil_opaque() {
        let lib = vectorcraft_color::libraries::builtin_library("holographic").unwrap();
        let chip = |name: &str| match &lib.swatch(name).unwrap().paint {
            Paint::Gradient(g) => gradient_chip_colors(g, 20.0, 20.0, 4, 4),
            p => panic!("{name}: {p:?}"),
        };
        let glow = chip("Mint Halo");
        assert!([0, 4, 20, 24].iter().all(|&i| glow[i].a() == 0), "{glow:?}");
        assert!(glow[2 * 5 + 2].a() >= 240, "{glow:?}");
        let foil = chip("Prism Veil");
        assert_eq!(foil.len(), glow.len(), "the same 5 by 5 corners");
        assert!(foil.iter().all(|c| c.a() == 255), "{foil:?}");
    }

    #[test]
    fn freeform_chip_mixes_points_in_the_model_they_share() {
        use craft_geom::kurbo::Point;
        use vectorcraft_color::{Freeform, FreeformPoint};
        let chip = |a: Color, b: Color| {
            let p = |x, c| FreeformPoint::new(Point::new(x, 10.0), c);
            let mut gp = paint(GradientKind::Freeform, 0.0);
            gp.freeform = Some(Freeform { points: vec![p(0.0, a), p(20.0, b)], ..Default::default() });
            gradient_chip_colors(&gp, 20.0, 20.0, 4, 4)[2 * 5 + 2]
        };
        let near = |got: Color32, want: [u8; 4]| [got.r(), got.g(), got.b()].iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 3);
        let got = chip(Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::cmyk(0.0, 0.0, 0.0, 1.0));
        let want = Color::cmyk(0.5, 0.0, 0.0, 0.5).to_rgba8(1.0);
        assert!(near(got, want), "CMYK: {got:?} vs {want:?}");
        let got = chip(Color::lab(90.0, -60.0, 40.0), Color::lab(30.0, 60.0, -40.0));
        let want = Color::lab(60.0, 0.0, 0.0).to_rgba8(1.0);
        assert!(near(got, want), "Lab: {got:?} vs {want:?}");
    }
}
