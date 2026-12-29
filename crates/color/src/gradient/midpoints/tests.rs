use super::*;
use crate::GradientKind;
use crate::gradient::{GradientSpread, SpotMix};

/// A linear gradient from black to white with its midpoint at `midpoint` on a Smooth curve.
fn smooth(midpoint: f32) -> Gradient {
    let stops = vec![GradientStop { midpoint, ..GradientStop::new(0.0, Color::BLACK) }, GradientStop::new(1.0, Color::WHITE)];
    Gradient { midpoints: MidpointCurve::Smooth, ..Gradient::new(GradientKind::Linear, stops) }
}

/// The gray level (0..255) `g` shows at `t`.
fn level(g: &Gradient, t: f32) -> f32 {
    g.sample(t).0.to_rgb()[0] * 255.0
}

/// The gray level a renderer that mixes `stops` in straight lines shows at `t`.
fn expanded_level(stops: &[(f32, Color, f32)], t: f32) -> f32 {
    let w = stops.windows(2).find(|w| t <= w[1].0).unwrap();
    let (a, b) = (w[0].1.to_rgb()[0], w[1].1.to_rgb()[0]);
    (a + (b - a) * (t - w[0].0) / (w[1].0 - w[0].0)) * 255.0
}

/// The gray levels measured for a black to white gradient with its midpoint at 80% (issue #13742).
#[test]
fn a_smooth_midpoint_at_80_percent_shows_the_measured_grays() {
    let g = smooth(0.8);
    let stops = g.expanded_stops();
    for (t, want) in [(0.25, 3.0), (0.5, 30.0), (0.7, 84.0), (0.8, 128.0), (0.9, 184.0)] {
        assert!((level(&g, t) - want).abs() < 1.0, "at {t}: {} is not {want}", level(&g, t));
        assert!((expanded_level(&stops, t) - want).abs() < 1.5, "expanded, at {t}: {} is not {want}", expanded_level(&stops, t));
    }
    assert!(stops.len() < 40, "{} stops", stops.len());
    assert_eq!(g.expanded().filter_map(|s| s.3).collect::<Vec<_>>(), [0.8], "one stop stands for the midpoint");
}

/// Between close stops, where rounding an offset moves it far along a steep curve, the added stops
/// have the mix the gradient has at their own offsets: here only the opacity changes.
#[test]
fn stops_added_between_close_stops_have_the_mix_at_their_offsets() {
    let mut g = smooth(0.99);
    g.stops[0] = GradientStop { opacity: 0.0, midpoint: 0.99, ..GradientStop::new(0.4, Color::BLACK) };
    g.stops[1] = GradientStop::new(0.4001, Color::BLACK);
    let stops = g.expanded_stops();
    assert!(stops.len() > 4, "{stops:?}");
    for (t, _, opacity) in &stops {
        let want = g.sample(*t).1;
        assert!((opacity - want).abs() < 0.002, "at {t}: {opacity} is not {want}");
    }
}

/// A midpoint before the center is the mirror of the one as far after it: the values of
/// `1 - (1 - t)^N` halfway.
#[test]
fn a_midpoint_before_the_center_mirrors_the_one_after_it() {
    for (midpoint, want) in [(0.35, 171.4), (0.21, 221.8)] {
        let g = smooth(midpoint);
        assert!((level(&g, 0.5) - want).abs() < 1.0, "midpoint {midpoint}: {}", level(&g, 0.5));
        let mut reversed = g.clone();
        reversed.reverse();
        for t in [0.1, 0.4, 0.75] {
            assert!((level(&reversed, 1.0 - t) - level(&g, t)).abs() < 0.01, "midpoint {midpoint}, reversed at {t}");
        }
    }
}

#[test]
fn a_centered_midpoint_mixes_evenly_on_either_curve() {
    let g = smooth(0.5);
    assert_eq!(g.expanded().count(), 2);
    assert!((level(&g, 0.25) - 63.75).abs() < 0.01);
    assert_eq!(g.painted_midpoints(), MidpointCurve::Straight);
}

/// Past the limit every midpoint is one stop, as with Straight, and samples agree with that.
#[test]
fn many_smooth_midpoints_stay_within_a_limit() {
    let with = |moved: usize| {
        let stop = |i: usize| GradientStop {
            midpoint: 0.87,
            ..GradientStop::new(i as f32 / moved as f32, if i.is_multiple_of(2) { Color::BLACK } else { Color::WHITE })
        };
        Gradient { midpoints: MidpointCurve::Smooth, ..Gradient::new(GradientKind::Linear, (0..=moved).map(stop).collect()) }
    };
    let most = with(MAX_SMOOTH_MIDPOINTS);
    assert!(most.expanded().count() < 64 * MAX_SMOOTH_MIDPOINTS, "{} stops", most.expanded().count());
    assert_eq!(most.painted_midpoints(), MidpointCurve::Smooth);
    let over = with(MAX_SMOOTH_MIDPOINTS + 1);
    let straight = Gradient { midpoints: MidpointCurve::Straight, ..over.clone() };
    assert_eq!(over.expanded_stops(), straight.expanded_stops());
    assert_eq!(over.sample(0.001), straight.sample(0.001));
}

/// A document saved without the setting reads as Straight and is written without it again, and a
/// name this version does not have reads as Straight.
#[test]
fn the_curve_is_saved_only_when_it_is_smooth() {
    let g = smooth(0.8);
    let saved = serde_json::to_value(&g).unwrap();
    assert_eq!(saved["midpoints"], "Smooth");
    assert_eq!(serde_json::from_value::<Gradient>(saved.clone()).unwrap(), g);
    let mut old = saved.clone();
    old.as_object_mut().unwrap().remove("midpoints");
    let read: Gradient = serde_json::from_value(old.clone()).unwrap();
    assert_eq!((read.midpoints, read.stops[0].midpoint), (MidpointCurve::Straight, 0.8));
    assert!((level(&read, 0.4) - 63.75).abs() < 0.01, "two straight lines through the midpoint");
    assert_eq!(serde_json::to_value(&read).unwrap(), old);
    let mut later = saved;
    later["midpoints"] = serde_json::json!("Stepped");
    assert_eq!(serde_json::from_value::<Gradient>(later).unwrap().midpoints, MidpointCurve::Straight);
}

/// Opacity runs on the same curve as the colors, between two stops of one color too.
#[test]
fn opacity_follows_the_curve() {
    let mut g = smooth(0.8);
    g.stops[1] = GradientStop { opacity: 0.0, ..GradientStop::new(1.0, Color::BLACK) };
    assert!((g.sample(0.5).1 - 0.884).abs() < 0.002, "{}", g.sample(0.5).1);
    let near = g.expanded_stops().into_iter().min_by(|a, b| (a.0 - 0.5).abs().total_cmp(&(b.0 - 0.5).abs())).unwrap();
    assert!((near.2 - g.sample(near.0).1).abs() < 1e-3 && near.0 > 0.4 && near.0 < 0.6, "{near:?}");
}

/// Repeated so often that the runs hold more Smooth midpoints than one gradient draws, each run
/// still shows the curve.
#[test]
fn repeated_runs_keep_the_curve() {
    let g = Gradient { spread: GradientSpread::Reflect, repeats: 100, ..smooth(0.8) };
    let wide = Gradient {
        stops: [0.0, 0.3, 0.6].iter().map(|&o| GradientStop { offset: o, ..g.stops[0].clone() }).chain([g.stops[1].clone()]).collect(),
        ..g
    };
    let unrolled = wide.unrolled();
    assert_eq!(unrolled.painted_midpoints(), MidpointCurve::Straight);
    for t in [0.7f32, 0.8, 0.9] {
        for run in [0.0, 40.0] {
            let (got, want) = (level(&unrolled, (run + t) / 100.0), level(&wide, t));
            assert!((got - want).abs() < 2.0, "run {run} at {t}: {got} is not {want}");
        }
    }
}

/// Runs whose curves are written as stops keep an ink running to paper white as its tints, and a
/// midpoint between two inks as it is.
#[test]
fn repeated_runs_keep_their_inks() {
    let linked = |offset: f32, name: &str| GradientStop { midpoint: 0.8, swatch: Some(name.into()), ..GradientStop::new(offset, Color::BLACK) };
    let paper = |offset: f32| GradientStop { midpoint: 0.8, ..GradientStop::new(offset, Color::WHITE) };
    let runs = |stops: Vec<GradientStop>| {
        let g = Gradient {
            spread: GradientSpread::Reflect,
            repeats: 100,
            midpoints: MidpointCurve::Smooth,
            ..Gradient::new(GradientKind::Linear, stops)
        };
        let runs = g.unrolled().into_owned();
        (runs.straightens(&g), runs)
    };
    let (straightened, tints) = runs(vec![linked(0.0, "Gold"), paper(0.3), linked(0.6, "Gold"), paper(1.0)]);
    assert!(!straightened, "the tints follow the curve");
    assert!(tints.stops.len() > 4, "the runs have stops of their own: {}", tints.stops.len());
    assert!(tints.stops.iter().all(|s| s.swatch.is_some() || s.color == Color::WHITE), "a stop lost its ink");
    let middle = tints.stops.iter().find(|s| (s.offset - 0.0024).abs() < 1e-6).expect("a stop at the first midpoint");
    assert!((middle.tint - 0.5).abs() < 1e-6 && middle.swatch.as_deref() == Some("Gold"), "{middle:?}");
    let (straightened, two) = runs(vec![linked(0.0, "Gold"), linked(0.3, "Leaf"), linked(0.6, "Gold"), linked(1.0, "Leaf")]);
    assert!(straightened, "300 midpoints between two inks");
    assert!(two.stops.len() > 4, "the runs have stops of their own: {}", two.stops.len());
    assert!(two.stops.iter().all(|s| s.swatch.is_some()) && two.stops[0].midpoint == 0.8, "{:?}", two.stops[0]);
}

/// The first stop of a run that starts past 0 is copied to 0, which adds no midpoint of its own.
#[test]
fn a_run_at_the_limit_keeps_the_curve() {
    let stops = (0..=MAX_SMOOTH_MIDPOINTS).map(|i| GradientStop {
        midpoint: 0.8,
        ..GradientStop::new((i + 1) as f32 / (MAX_SMOOTH_MIDPOINTS + 1) as f32, if i.is_multiple_of(2) { Color::BLACK } else { Color::WHITE })
    });
    let g = Gradient { spread: GradientSpread::Repeat, midpoints: MidpointCurve::Smooth, ..Gradient::new(GradientKind::Linear, stops.collect()) };
    let t = (g.stops[0].offset + g.stops[1].offset) / 2.0;
    let (got, want) = (level(&g.unrolled(), t), level(&g, t));
    assert!((got - want).abs() < 2.0, "{got} is not {want}");
}

/// Written as stops of their own, midpoints between two tints of one swatch keep the link.
#[test]
fn midpoint_stops_keep_a_shared_swatch() {
    let mut g = Gradient { midpoints: MidpointCurve::Straight, ..smooth(0.8) };
    for (s, tint) in g.stops.iter_mut().zip([1.0, 0.0]) {
        (s.swatch, s.tint) = (Some("Ink".into()), tint);
    }
    let kept = g.with_midpoint_stops(false, |_, _| true);
    assert_eq!(*kept, g);
    let written = g.with_midpoint_stops(false, |_, _| false);
    let stops: Vec<_> = written.stops.iter().map(|s| (s.offset, s.midpoint, s.swatch.as_deref(), s.tint)).collect();
    assert_eq!(stops, [(0.0, 0.5, Some("Ink"), 1.0), (0.8, 0.5, Some("Ink"), 0.5), (1.0, 0.5, Some("Ink"), 0.0)]);
}

/// Ink planes and two overprinting spot inks take the curve as well.
#[test]
fn inks_follow_the_curve() {
    let mut g = smooth(0.8);
    (g.stops[0].color, g.stops[1].color) = (Color::cmyk(0.0, 0.0, 0.0, 1.0), Color::cmyk(0.0, 0.0, 0.0, 0.0));
    let ink = g.ink_ramp().unwrap().at(0.5)[3];
    assert!((ink - 0.884).abs() < 0.003, "{ink}");
    let black = g.with_ink_midpoints().unwrap();
    let ink = black.sample_keep_model(0.5).0.black_ink().unwrap();
    assert!((ink - 0.884).abs() < 0.003, "{ink}");
    assert!(black.stops.len() > 4 && black.stops.iter().all(|s| s.midpoint == 0.5), "{:?}", black.stops);

    (g.stops[0].swatch, g.stops[1].swatch) = (Some("First".into()), Some("Second".into()));
    (g.stops[0].color, g.stops[1].color) = (Color::rgb(1.0, 0.3, 0.0), Color::BLACK);
    let mut even = g.clone();
    even.stops[0].midpoint = 0.5;
    let mixed = |g: &Gradient| g.with_spot_mixes(|_| Some(Color::BLACK), SpotMix::Color).unwrap();
    // The curve has gone 0.1161 of the way at 0.5.
    let (got, want) = (mixed(&g).sample(0.5).0.to_rgb(), mixed(&even).sample(0.1161).0.to_rgb());
    assert_eq!((got.len(), want.len()), (3, 3), "red, green and blue");
    assert!(got.iter().zip(want).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max) < 0.006, "{got:?} is not {want:?}");

    // A midpoint next to the second ink: its curve is steep there, and the added stops follow it.
    g.stops[0].midpoint = 0.99;
    let (near, even) = (mixed(&g), mixed(&even));
    for i in 0..=400u16 {
        let t = 0.9 + 0.1 * f32::from(i) / 400.0;
        let v = MidpointCurve::Smooth.mix_at(&g.stops[0], &g.stops[1], t);
        let (got, want) = (near.sample(t).0.to_rgb(), even.sample(v).0.to_rgb());
        let off = (0..3).map(|k| (got[k] - want[k]).abs()).fold(0.0, f32::max);
        assert!(off < 0.008, "at {t}: {got:?} is not {want:?}");
    }
}

/// The stops written on the curves of a gradient that repeats too often to keep its midpoints show
/// the colors the gradient shows, or keep its inks for those that write inks.
#[test]
fn repeated_runs_show_the_colors_between_two_inks() {
    let inks = [Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::cmyk(0.0, 0.0, 0.0, 1.0)];
    let stops = (0..=129u8).map(|i| GradientStop { midpoint: 0.8, ..GradientStop::new(f32::from(i) / 129.0, inks[usize::from(i % 2)]) });
    let g = Gradient {
        spread: GradientSpread::Reflect,
        repeats: 2,
        midpoints: MidpointCurve::Smooth,
        ..Gradient::new(GradientKind::Linear, stops.collect())
    };
    let one = Gradient { spread: GradientSpread::Pad, ..g.clone() };
    let (cycle, runs) = g.cycle().unwrap();
    assert_eq!(runs, 2);
    for (name, written) in [("cycle", &cycle), ("unrolled", &*g.unrolled())] {
        assert_eq!(written.painted_midpoints(), MidpointCurve::Straight, "{name}: the runs have stops of their own");
        for at in [0.4, 0.8, 0.9] {
            let t = (64.0 + at) / 129.0;
            let (got, want) = (written.sample(t / 2.0).0.to_rgb(), one.sample(t).0.to_rgb());
            let off = (0..3).map(|k| (got[k] - want[k]).abs()).fold(0.0, f32::max);
            assert!(off < 0.01, "{name}, {at} of the way between two inks: {got:?} is not {want:?}");
        }
    }
    let kept = g.unrolled_within(crate::gradient::MAX_SPREAD_STOPS);
    assert!(kept.stops.len() > 2 * 130, "{} stops", kept.stops.len());
    assert!(kept.stops.iter().all(|s| matches!(s.color, Color::Cmyk { .. })), "a stop lost its inks");
}

/// A stop at the midpoint between an ink whose tints are mixed from an RGB color and white is a tint of
/// that color. Beside another ink's stop it isn't.
#[test]
fn a_midpoint_stop_of_an_rgb_ink_is_mixed_from_its_rgb_color() {
    let (ink, rgb) = (Color::cmyk(0.85, 0.55, 0.0, 0.0), Color::rgb(0.08, 0.43, 0.82));
    let mut from = GradientStop { midpoint: 0.25, swatch: Some("Quay Ink".into()), ..GradientStop::new(0.0, ink) };
    from.tints = Some(TintSource { shown: ink, ink: rgb });
    let g = Gradient::new(GradientKind::Linear, vec![from.clone(), GradientStop::new(1.0, Color::cmyk(0.0, 0.0, 0.0, 0.0))]);
    let written = g.with_midpoint_stops(false, |_, _| false);
    let middle = &written.stops[1];
    assert_eq!((written.stops.len(), middle.offset, middle.tint), (3, 0.25, 0.5));
    assert_eq!((middle.color, middle.tint_source()), (rgb.tinted(0.5), Some(rgb)));
    // Two tints of the ink have its source, and the full ink its own color.
    let tint = GradientStop { tint: 0.4, color: rgb.tinted(0.4), tints: Some(TintSource { shown: rgb.tinted(0.4), ink: rgb }), ..from.clone() };
    assert_eq!(from.source_between(&tint, 0.7), Some(TintSource { shown: rgb.tinted(0.7), ink: rgb }));
    assert_eq!(from.source_between(&from, 1.0), Some(TintSource { shown: ink, ink: rgb }));
    // Beside a 0% tint the ink still has its source. An ink that is white itself shows no color.
    let clear = GradientStop { tint: 0.0, color: rgb.tinted(0.0), tints: Some(TintSource { shown: rgb.tinted(0.0), ink: rgb }), ..from.clone() };
    assert_eq!(from.source_between(&clear, 0.5), Some(TintSource { shown: rgb.tinted(0.5), ink: rgb }));
    let paper = Color::cmyk(0.0, 0.0, 0.0, 0.0);
    let white = GradientStop { color: paper, tints: Some(TintSource { shown: paper, ink: rgb }), ..from.clone() };
    for next in [GradientStop::new(1.0, paper), tint.clone(), white.clone()] {
        assert_eq!((white.source_between(&next, 0.5), next.source_between(&white, 0.5)), (None, None), "a white ink beside {next:?}");
    }
    let recolored = GradientStop { color: Color::BLACK, tints: Some(TintSource { shown: Color::BLACK, ink: rgb }), ..from.clone() };
    assert_eq!(from.source_between(&recolored, 1.0), None, "two full stops of different colors");
    let none = [
        ("another ink", GradientStop { swatch: Some("Dune Ink".into()), ..GradientStop::new(1.0, Color::BLACK) }),
        (
            "a tint of another RGB color",
            GradientStop { tints: Some(TintSource { shown: tint.color, ink: Color::rgb(0.2, 0.4, 0.7) }), ..tint.clone() },
        ),
        ("a tint without a source", GradientStop { tints: None, ..tint.clone() }),
        ("process plates", GradientStop { plates: Some([0.0, 0.0, 0.0, 0.5]), ..tint }),
    ];
    for (what, next) in none {
        assert_eq!(from.source_between(&next, 0.5), None, "{what}");
    }
}
