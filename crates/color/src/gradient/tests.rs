use super::*;
use crate::tests::in_prophoto;

#[test]
fn hard_padding_keeps_stop_geometry_and_outer_ink() {
    let bounds = Rect::new(0.0, 0.0, 120.0, 100.0);
    let lead = GradientStop { swatch: Some("Ink".into()), opacity: 0.5, tint: 0.6, ..GradientStop::new(0.0, Color::WHITE) };
    let tail = GradientStop { opacity: 0.25, ..GradientStop::new(1.0, Color::rgb(0.0, 1.0, 0.0)) };
    for kind in [GradientKind::Linear, GradientKind::Radial] {
        let mut paint = GradientPaint::new(Gradient::new(
            kind,
            vec![lead.clone(), GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::BLACK), tail.clone()],
        ));
        let mut geom = GradientGeom { start: Point::new(50.0, 50.0), end: Point::new(90.0, 50.0), aspect: 0.7, focal: None };
        if kind == GradientKind::Radial {
            geom.set_focal(Some(Point::new(43.0, 54.0)));
        }
        paint.geom = Some(geom);
        let padded = paint.with_hard_padding(bounds, 0.01).unwrap();
        let drawn = padded.resolve(bounds);
        let before = Point::new(35.0, 50.0);
        let middle = Point::new(70.0, 50.0);
        let after = Point::new(105.0, 50.0);
        let at = |point| padded.gradient.sample(drawn.param_at(kind, point) as f32);
        assert_eq!(at(middle), (Color::BLACK, 1.0));
        assert_eq!(at(after), (tail.color, tail.opacity));
        if kind == GradientKind::Linear {
            assert_eq!(at(before), (lead.color, lead.opacity));
            assert_eq!(padded.gradient.stops[0], lead);
        }
        assert_eq!(padded.gradient.stops.last().unwrap(), &tail);
        let outer = f64::from(padded.gradient.stops[padded.gradient.stops.len() - 2].offset);
        assert!((drawn.param_at(kind, geom.end) - outer).abs() < 1e-6);
    }
}

/// An end color over an interval narrower than a cell of a lookup table gets a cell of its own, with
/// the jump where it was. An exported shading already holds it, and a wider interval needs none.
#[test]
fn a_narrow_end_color_gets_a_cell_to_draw() {
    let bounds = Rect::new(0.0, 0.0, 100.0, 10.0);
    let paint = |at: f32| {
        let stops = [(0.0, Color::WHITE), (at, Color::WHITE), (at, Color::BLACK), (1.0, Color::BLACK)];
        let stops = stops.map(|(o, c)| GradientStop::new(o, c)).to_vec();
        let geom = GradientGeom { start: Point::new(0.0, 5.0), end: Point::new(100.0, 5.0), aspect: 1.0, focal: None };
        GradientPaint { geom: Some(geom), ..GradientPaint::new(Gradient::new(GradientKind::Linear, stops)) }
    };
    let cell = 1.0 / 1024.0;
    let narrow = paint(1e-5);
    let drawn = narrow.with_drawn_padding(bounds, cell).unwrap();
    let geom = drawn.resolve(bounds);
    let at = |x: f64| drawn.gradient.sample(geom.param_at(GradientKind::Linear, Point::new(x, 5.0)) as f32).0;
    assert_eq!((at(-20.0), at(-0.05), at(1.0), at(99.0)), (Color::WHITE, Color::WHITE, Color::BLACK, Color::BLACK));
    let first_jump = drawn.gradient.stops.windows(2).find(|w| w[0].color != w[1].color).unwrap()[1].offset;
    assert!(f64::from(first_jump) > cell * 0.99, "{first_jump}");
    assert_eq!(narrow.with_hard_padding(bounds, 1e-5), None);
    assert_eq!(paint(0.1).with_drawn_padding(bounds, cell), None);
}

#[test]
fn sample_endpoints_and_mid() {
    let g = Gradient::default();
    assert_eq!(g.sample(0.0).0.to_hex(), "#ffffff");
    assert_eq!(g.sample(1.0).0.to_hex(), "#000000");
    let mid = g.sample(0.5).0.to_rgb()[0];
    assert!((mid - 0.5).abs() < 1e-5);
}

/// A gradient without a vector fits each box with the aspect ratio of its shape and with its focal
/// point at the same place in the ellipse. Pinning keeps what it draws.
#[test]
fn a_shape_gives_a_fitted_gradient_its_aspect_and_focal_point() {
    let paint = |kind| GradientPaint::new(Gradient { kind, ..Gradient::default() });
    let mut placed = paint(GradientKind::Radial);
    let mut geom = GradientGeom { start: Point::new(50.0, 50.0), end: Point::new(90.0, 50.0), aspect: 0.5, focal: None };
    geom.set_focal(Some(Point::new(60.0, 55.0)));
    placed.geom = Some(geom);
    let in_ellipse = |g: &GradientGeom| g.unit_frame().unwrap().inverse() * g.focal.unwrap();
    let fitted = GradientPaint { geom: None, shape: placed.own_shape(), ..placed };
    for on in [Rect::new(0.0, 0.0, 10.0, 10.0), Rect::new(100.0, 0.0, 400.0, 80.0)] {
        let drawn = fitted.resolve(on);
        assert!((drawn.aspect - 0.5).abs() < 1e-9, "{drawn:?}");
        assert!((drawn.start - on.center()).hypot() < 1e-9, "{drawn:?}");
        assert!((in_ellipse(&drawn) - in_ellipse(&geom)).hypot() < 1e-6, "{drawn:?}");
        let mut pinned = fitted.clone();
        pinned.pin(on);
        assert_eq!((pinned.geom, pinned.shape), (Some(drawn), None));
    }

    // Only a conic is mirrored, and only a kind around a center has a shape.
    let mirrored = GradientGeom { aspect: -0.5, focal: None, ..geom };
    for (kind, aspect) in [(GradientKind::Conic, -0.5), (GradientKind::Diamond, 0.5), (GradientKind::Linear, 1.0)] {
        let g = GradientPaint { shape: Some(mirrored), ..paint(kind) };
        assert_eq!(g.resolve(Rect::new(0.0, 0.0, 10.0, 10.0)).aspect, aspect, "{kind:?}");
    }
    let round = GradientGeom { aspect: 1.0, focal: None, ..geom };
    for (kind, geom) in [(GradientKind::Linear, mirrored), (GradientKind::Conic, round)] {
        assert_eq!(GradientPaint { geom: Some(geom), ..paint(kind) }.own_shape(), None, "{kind:?}");
    }
}

/// Between two fitted conic gradients that sweep opposite ways the sweep turns over halfway, also when both are flat, which
/// only the sign of their zero aspect ratios tells.
#[test]
fn fitted_conic_gradients_turn_their_sweep_over_halfway() {
    let conic = |aspect| {
        let shape = GradientGeom { start: Point::ORIGIN, end: Point::new(1.0, 0.0), aspect, focal: None };
        GradientPaint { shape: Some(shape), ..GradientPaint::new(Gradient { kind: GradientKind::Conic, ..Gradient::default() }) }
    };
    for (size, steps) in [(0.0, [0.0, 0.0]), (0.5, [0.5, -0.5])] {
        let (one, other) = (conic(size), conic(-size));
        for (t, size) in [(0.25, steps[0]), (0.75, steps[1])] {
            let aspect = one.shape_between(&other, t).unwrap().aspect;
            assert!((aspect - size).abs() < 1e-9, "{aspect} at {t}");
            assert_eq!(aspect.is_sign_negative(), t > 0.5, "{aspect} at {t}");
        }
        assert_eq!(one.shape_between(&one, 0.5), one.shape);
    }
}

/// A radial or diamond gradient that a file gives a negative aspect ratio is drawn with its size,
/// and its shape keeps the focal point on the same side of the vector.
#[test]
fn a_negative_aspect_from_a_file_draws_as_its_size() {
    let on = Rect::new(0.0, 0.0, 100.0, 100.0);
    let geom = GradientGeom { start: on.center(), end: Point::new(100.0, 50.0), aspect: -0.5, focal: Some(Point::new(60.0, 60.0)) };
    let in_ellipse = |g: &GradientGeom| g.unit_frame().unwrap().inverse() * g.focal.unwrap();
    for (kind, aspect) in [(GradientKind::Radial, 0.5), (GradientKind::Diamond, 0.5), (GradientKind::Conic, -0.5)] {
        let placed = GradientPaint { geom: Some(geom), ..GradientPaint::new(Gradient { kind, ..Gradient::default() }) };
        let own = placed.resolve(on);
        assert_eq!(own, GradientGeom { aspect, ..geom }, "{kind:?}");
        let fitted = GradientPaint { geom: None, shape: placed.own_shape(), ..placed };
        let drawn = fitted.resolve(on);
        assert_eq!(drawn.aspect, aspect, "{kind:?}");
        assert!((in_ellipse(&drawn) - in_ellipse(&own)).hypot() < 1e-9, "{kind:?}: {drawn:?}");
    }
}

/// A linear gradient from `a` to `b`, linked to the swatches "First" and "Second".
fn two_swatches(a: Color, b: Color) -> Gradient {
    let stop = |c, name: &str, at| GradientStop { swatch: Some(name.into()), ..GradientStop::new(at, c) };
    Gradient::new(GradientKind::Linear, vec![stop(a, "First", 0.0), stop(b, "Second", 1.0)])
}

/// The largest difference between two colors' channels.
fn apart<const N: usize>(a: [f32; N], b: [f32; N]) -> f32 {
    a.into_iter().zip(b).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max)
}

#[test]
fn two_spot_inks_multiply_what_they_let_through() {
    let orange = [1.0, 0.3, 0.0];
    let g = two_swatches(Color::rgb(orange[0], orange[1], orange[2]), Color::BLACK);
    let mixed = g.with_spot_mixes(|_| Some(Color::BLACK), SpotMix::Color).unwrap();
    for v in [0.0, 0.1, 0.25, 0.5, 0.8, 1.0] {
        // Orange at tint 1 - v, under black at tint v.
        let want = orange.map(|c| (1.0 - (1.0 - c) * (1.0 - v)) * (1.0 - v));
        let got = mixed.sample(v).0.to_rgb();
        assert!(apart(got, want) < 1.0 / 255.0, "at {v}: {got:?} against {want:?}");
    }
    assert!(mixed.stops.len() <= 2 + 63, "{} stops", mixed.stops.len());
    assert_eq!((&mixed.stops[0].swatch, &mixed.stops[mixed.stops.len() - 1]), (&g.stops[0].swatch, &g.stops[1]), "the ends stay linked");
    assert_eq!(mixed.with_spot_mixes(|_| Some(Color::BLACK), SpotMix::Color), None, "a mixed gradient has no two inks side by side");
}

/// Two Lab inks multiply the light (X, Y and Z) they let through, and the stops added stay Lab. A
/// process plate beside them, or an ink of another model, mixes them in display RGB.
#[test]
fn two_lab_spot_inks_multiply_their_light() {
    use crate::cms::lab::{D50, Lab, lab_to_xyz, xyz_to_lab};
    let (coral, sage) = (Color::lab(55.0, 60.0, 40.0), Color::lab(70.0, -30.0, 25.0));
    let g = two_swatches(coral, sage);
    let ink = |name: &str| Some(if name == "First" { coral } else { sage });
    let middle = |g: &Gradient, ink: &dyn Fn(&str) -> Option<Color>| g.with_spot_mixes(ink, SpotMix::Color).unwrap().sample_keep_model(0.5).0;
    // Each ink at half its tint.
    let (over, under) = (lab_to_xyz(Lab::new(77.5, 30.0, 20.0)), lab_to_xyz(Lab::new(85.0, -15.0, 12.5)));
    let want = xyz_to_lab(std::array::from_fn(|i| over[i] * under[i] / D50[i]));
    let got = middle(&g, &ink);
    let Color::Lab { l, a, b } = got else { panic!("{got:?} is not Lab") };
    assert!(apart([l, a, b], [want.l, want.a, want.b]) < 0.01, "{got:?} against {want:?}");

    let mut no_ink_on_plates = g.clone();
    no_ink_on_plates.stops[0].plates = Some([0.0; 4]);
    assert_eq!(middle(&no_ink_on_plates, &ink), got, "plates that print nothing");
    let mut plates = g.clone();
    plates.stops[0].plates = Some([0.0, 0.0, 0.5, 0.0]);
    assert!(matches!(middle(&plates, &ink), Color::Rgb { .. }), "a process plate");
    let rgb = Color::rgb(0.2, 0.6, 0.4);
    let other = two_swatches(coral, rgb);
    assert!(matches!(middle(&other, &|name| Some(if name == "First" { coral } else { rgb })), Color::Rgb { .. }), "an RGB ink");
}

/// The inks of a gradient share one DeviceN space, so two Lab inks side by side mix in Lab only
/// when no other stop that draws prints a spot ink of another model. A stop without a spot ink, as
/// one added to the gradient is, leaves the mix as it was.
#[test]
fn two_lab_spot_inks_mix_in_lab_when_the_whole_gradient_prints_lab_inks() {
    let (coral, sage, green) = (Color::lab(55.0, 60.0, 40.0), Color::lab(70.0, -30.0, 25.0), Color::rgb(0.2, 0.6, 0.4));
    let third = |color: Color, swatch: Option<&str>| GradientStop { swatch: swatch.map(Into::into), ..GradientStop::new(1.0, color) };
    let none = |color: Color| GradientStop { tint: 0.0, ..third(color, Some("Green")) };
    let ink = |name: &str| match name {
        "First" => Some(coral),
        "Second" | "Third" => Some(sage),
        _ => Some(green),
    };
    for (what, last, in_lab) in [
        ("an RGB ink", third(green, Some("Green")), false),
        ("a process color", third(Color::cmyk(0.0, 0.0, 0.5, 0.0), None), true),
        ("paper white", third(Color::WHITE, None), true),
        ("a third Lab ink", third(sage, Some("Third")), true),
        ("a third Lab ink on a process plate", GradientStop { plates: Some([0.0, 0.0, 0.5, 0.0]), ..third(sage, Some("Third")) }, false),
        ("no tint of an RGB ink", none(Color::WHITE), true),
        ("no tint of an RGB ink on empty plates", GradientStop { plates: Some([0.0; 4]), ..none(Color::WHITE) }, true),
        ("no tint of an RGB ink on an infinite plate", GradientStop { plates: Some([f32::INFINITY, 0.0, 0.0, 0.0]), ..none(Color::WHITE) }, true),
        (
            "no tint of an RGB ink on a process plate",
            GradientStop { plates: Some([0.0, 0.0, 0.5, 0.0]), ..none(Color::cmyk(0.0, 0.0, 0.5, 0.0)) },
            false,
        ),
    ] {
        let mut g = two_swatches(coral, sage);
        g.stops[1].offset = 0.5;
        g.stops.push(last);
        let mixed = g.with_spot_mixes(ink, SpotMix::Color).unwrap();
        let added: Vec<&GradientStop> = mixed.stops.iter().filter(|s| s.offset > 0.0 && s.offset < 0.5).collect();
        assert!(!added.is_empty(), "{what}: {:?}", mixed.stops);
        assert!(added.iter().all(|s| matches!(s.color, Color::Lab { .. }) == in_lab), "{what}: {added:?}");
    }

    // A stop that doesn't draw prints nothing: its pairs are clear.
    let mut g = two_swatches(coral, sage);
    g.stops[1].offset = 0.5;
    g.stops.push(GradientStop { opacity: 0.0, ..GradientStop::new(0.75, Color::WHITE) });
    g.stops.push(GradientStop { opacity: 0.0, ..third(green, Some("Green")) });
    let mixed = g.with_spot_mixes(ink, SpotMix::Color).unwrap();
    assert!(matches!(mixed.sample_keep_model(0.25).0, Color::Lab { .. }), "{:?}", mixed.stops);
}

/// Two tints of one Lab ink beside a second Lab ink run straight in Lab, as the DeviceN space of the
/// two prints them. With a process plate in the gradient they keep the straight line in display RGB.
#[test]
fn tints_of_one_lab_ink_beside_another_run_straight_in_lab() {
    let (coral, sage) = (Color::lab(55.0, 60.0, 40.0), Color::lab(70.0, -30.0, 25.0));
    let ink = |name: &str| Some(if name == "First" { coral } else { sage });
    for (plates, in_lab) in [(None, true), (Some([0.0, 0.0, 0.5, 0.0]), false)] {
        let mut g = two_swatches(coral, sage);
        g.stops[0].offset = 0.5;
        g.stops[1].plates = plates;
        g.stops.insert(0, GradientStop { tint: 0.0, offset: 0.0, color: coral.tinted(0.0), ..g.stops[0].clone() });
        let mixed = g.with_spot_mixes(ink, SpotMix::Color).unwrap();
        let tints: Vec<&GradientStop> = mixed.stops.iter().filter(|s| s.offset > 0.0 && s.offset < 0.5).collect();
        assert_eq!(!tints.is_empty(), in_lab, "plates {plates:?}: {:?}", mixed.stops);
        for s in tints {
            let (Color::Lab { l, a, b }, Color::Lab { l: l2, a: a2, b: b2 }) = (s.color, coral.tinted(s.offset * 2.0)) else {
                panic!("at {}: {:?}", s.offset, s.color)
            };
            assert!(apart([l, a, b], [l2, a2, b2]) < 0.01, "at {}: {:?}", s.offset, s.color);
        }
    }
}

#[test]
fn spot_mixes_follow_the_clamped_midpoint() {
    let mut g = two_swatches(Color::rgb(1.0, 0.3, 0.0), Color::BLACK);
    let half = g.with_spot_mixes(|_| Some(Color::BLACK), SpotMix::Color).unwrap().sample(0.5).0.to_rgb();
    for midpoint in [0.0, 1.0, -0.5] {
        g.stops[0].midpoint = midpoint;
        let mixed = g.with_spot_mixes(|_| Some(Color::BLACK), SpotMix::Color).unwrap();
        assert!(mixed.stops.len() > 2, "midpoint {midpoint}: no stops were added");
        assert!(mixed.stops.windows(2).all(|w| w[0].offset < w[1].offset), "midpoint {midpoint}: stops are out of order");
        let got = mixed.sample(midpoint.clamp(0.01, 0.99)).0.to_rgb();
        assert!(apart(got, half) < 0.01, "midpoint {midpoint}: {got:?} against {half:?}");
    }
}

/// CMYK stops overlap ink by ink, their process plates mix evenly beside the spot inks, and the
/// opacity mixes evenly through the midpoint.
#[test]
fn two_spot_inks_overlap_in_cmyk_beside_their_process_plates() {
    let mut g = two_swatches(Color::cmyk(0.0, 1.0, 0.0, 0.4), Color::cmyk(0.0, 0.5, 1.0, 0.6));
    g.stops[0].plates = Some([0.0, 0.0, 0.0, 0.4]);
    g.stops[1].plates = Some([0.0, 0.0, 0.0, 0.6]);
    (g.stops[0].midpoint, g.stops[1].opacity) = (0.25, 0.0);
    let (color, opacity) = g.with_spot_mixes(|_| Some(Color::BLACK), SpotMix::Color).unwrap().sample_keep_model(0.25);
    let want = [0.0, 1.0 - 0.5 * 0.75, 0.5, 0.5];
    assert!(apart(color.to_cmyk(), want) < 1.0 / 255.0, "{color:?} against {want:?}");
    assert!((opacity - 0.5).abs() < 0.01, "{opacity}");
}

/// A full process plate hides the spot ink over it at the stop; between the stops, where the plate
/// fades, the ink shows at its tint.
#[test]
fn a_spot_ink_under_a_full_process_plate_shows_as_the_plate_fades() {
    // Half a tint of 80% magenta, printed with the whole magenta plate, to a yellow ink.
    let mut g = two_swatches(Color::cmyk(0.0, 1.0, 0.0, 0.0), Color::cmyk(0.0, 0.0, 1.0, 0.0));
    g.stops[0].plates = Some([0.0, 1.0, 0.0, 0.0]);
    g.stops[0].tint = 0.5;
    let ink = |name: &str| Some(if name == "First" { Color::cmyk(0.0, 0.8, 0.0, 0.0) } else { Color::cmyk(0.0, 0.0, 1.0, 0.0) });
    let middle = g.with_spot_mixes(ink, SpotMix::Color).unwrap().sample_keep_model(0.5).0;
    let want = [0.0, 1.0 - 0.5 * (1.0 - 0.4 * 0.5), 0.5, 0.0];
    assert!(apart(middle.to_cmyk(), want) < 1.0 / 255.0, "{middle:?} against {want:?}");
}

/// The proof applies the process plates and paper to the overlapping spot inks once.
#[test]
fn two_spot_inks_overlap_on_a_proofs_plates_and_paper() {
    // Paper lets 90% of the light through and full black 50%.
    let proof = |[_, _, _, k]: [f32; 4]| [0.9 - 0.4 * k; 3];
    let middle = |plates| {
        let mut g = two_swatches(Color::rgb(0.9, 0.45, 0.0), Color::rgb(0.45, 0.45, 0.45));
        if plates {
            // The same inks over all of the black.
            g = two_swatches(Color::rgb(0.5, 0.25, 0.0), Color::rgb(0.25, 0.25, 0.25));
            g.stops.iter_mut().for_each(|s| s.plates = Some([0.0, 0.0, 0.0, 1.0]));
        }
        g.with_spot_mixes(|_| Some(Color::BLACK), SpotMix::Proof(&proof)).unwrap().sample(0.5).0.to_rgb()
    };
    // Half of (1, 0.5, 0) under half of (0.5, 0.5, 0.5).
    let ink = [0.75, 0.75 * 0.75, 0.5 * 0.75];
    for (plates, under) in [(false, 0.9), (true, 0.5)] {
        let (got, want) = (middle(plates), ink.map(|c| c * under));
        assert!(apart(got, want) < 1.0 / 255.0, "plates {plates}: {got:?} against {want:?}");
    }
}

#[test]
fn proof_converts_process_plates_after_mixing_their_amounts() {
    let proof = |[_, _, _, k]: [f32; 4]| [0.9 - 0.4 * k * k; 3];
    let mut g = two_swatches(Color::rgb(0.9, 0.45, 0.0), Color::rgb(0.25, 0.25, 0.25));
    g.stops[1].plates = Some([0.0, 0.0, 0.0, 1.0]);

    let got = g.with_spot_mixes(|_| Some(Color::BLACK), SpotMix::Proof(&proof)).unwrap().sample(0.5).0.to_rgb();
    let [under, ..] = proof([0.0, 0.0, 0.0, 0.5]);
    // Half of (1, 0.5, 0) under half of (0.5, 0.5, 0.5) over the proof of half black.
    let want = [0.75, 0.75 * 0.75, 0.5 * 0.75].map(|c| c * under);
    assert!(apart(got, want) < 1.0 / 255.0, "{got:?} against {want:?}");
}

#[test]
fn proof_reveals_a_hidden_spot_ink_at_its_display_rgb_tint() {
    let ink = Color::cmyk(1.0, 1.0, 1.0, 1.0);
    let tint = ink.to_rgb().map(|s| 1.0 - 0.5 * (1.0 - s));
    let tolerance = 1.0 / 255.0;
    assert!(apart(tint, ink.tinted(0.5).to_rgb()) > tolerance);

    let proof = |[_, _, _, k]: [f32; 4]| [1.0 - k; 3];
    let mut g = two_swatches(Color::BLACK, Color::WHITE);
    g.stops[0].plates = Some([0.0, 0.0, 0.0, 1.0]);
    g.stops[0].tint = 0.5;
    let inks = |name: &str| Some(if name == "First" { ink } else { Color::WHITE });
    let got = g.with_spot_mixes(inks, SpotMix::Proof(&proof)).unwrap().sample(0.5).0.to_rgb();
    // Half of the tinted spot ink prints over the proof of half black.
    let want = tint.map(|s| 0.5 * (1.0 - 0.5 * (1.0 - s)));
    assert!(apart(got, want) < tolerance, "{got:?} against {want:?}");
}

/// A piece cut for ink planes starts and ends with the amounts of ink the gradient has there.
#[test]
fn a_span_in_inks_keeps_the_inks_at_its_ends() {
    let stop = |at, m, k| GradientStop::new(at, Color::cmyk(0.0, m, 0.0, k));
    let mut g = Gradient::new(GradientKind::Linear, vec![stop(0.0, 1.0, 0.0), stop(1.0, 0.0, 1.0)]);
    let ends = |s: Gradient| (s.stops[0].color, s.stops[s.stops.len() - 1].color);
    let (from, to) = ends(g.span_in_inks(0.75, 0.25));
    assert_eq!((from, to), (Color::cmyk(0.0, 0.25, 0.0, 0.75), Color::cmyk(0.0, 0.75, 0.0, 0.25)));
    g.method = GradientMethod::Perceptual;
    assert_eq!(g.span_in_inks(0.25, 0.75), g.span(0.25, 0.75), "a Perceptual gradient mixes in display colors");
}

/// An off-center midpoint keeps the amounts of ink too, whether the piece starts there, ends there
/// or runs past it.
#[test]
fn a_span_in_inks_keeps_the_inks_at_a_midpoint() {
    let cmyk = |m, k| Color::cmyk(0.0, m, 0.0, k);
    for [a, half, b] in [[cmyk(1.0, 0.0), cmyk(0.5, 0.5), cmyk(0.0, 1.0)], [0.0, 0.5, 1.0].map(Color::gray)] {
        let mut g = Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, a), GradientStop::new(1.0, b)]);
        g.stops[0].midpoint = 0.25;
        let colors = |s: Gradient| s.stops.iter().map(|s| s.color).collect::<Vec<_>>();
        assert_eq!(colors(g.span_in_inks(0.25, 1.0)), [half, b], "from the midpoint");
        assert_eq!(colors(g.span_in_inks(1.0, 0.25)), [b, half], "back to the midpoint");
        assert_eq!(colors(g.span_in_inks(0.0, 0.25)), [a, half], "up to the midpoint");
        assert_eq!(colors(g.span_in_inks(0.0, 1.0)), [a, half, b], "past the midpoint");
        assert_eq!(colors(g.span(0.25, 1.0))[0], Color::lerp(&a, &b, 0.5), "a piece in display colors mixes in them");
    }
}

/// `SpotMix::Inks` separates the stops of a document drawn in CMYK, whatever model they are in.
#[test]
fn two_spot_inks_overlap_in_the_given_inks() {
    let g = two_swatches(Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
    let red = [0.0, 1.0, 1.0, 0.0];
    let blue = [1.0, 0.8, 0.0, 0.0];
    let inks = |c: &Color| match *c {
        Color::Cmyk { c, m, y, k } => [c, m, y, k],
        Color::Rgb { r, .. } if r > 0.5 => red,
        _ => blue,
    };
    let mixed = g.with_spot_mixes(|_| Some(Color::BLACK), SpotMix::Inks(&inks)).unwrap();
    let overlap = |v: f32| std::array::from_fn(|i| 1.0 - (1.0 - red[i] * (1.0 - v)) * (1.0 - blue[i] * v));
    let middle = mixed.sample_keep_model(0.5).0;
    let want = overlap(0.5);
    assert!(matches!(middle, Color::Cmyk { .. }) && apart(middle.to_cmyk(), want) < 1.0 / 255.0, "{middle:?} against {want:?}");
    let (stops, i) = insert_stop(&g, 0.01, Some(&mixed), true);
    let added = stops[i].color;
    let want = overlap(0.01);
    assert!(matches!(added, Color::Cmyk { .. }) && apart(added.to_cmyk(), want) < 1.0 / 255.0, "{added:?} against {want:?}");
}

/// The tints of an ink with a source are those of the source, separated, in a gradient to white, to
/// another tint and over another such ink. The gradient's ends keep the ink's own amounts.
#[test]
fn tints_with_a_source_are_mixed_from_it_and_separated() {
    let own = Color::cmyk(0.85, 0.55, 0.0, 0.0);
    let source = Color::rgb(0.08, 0.43, 0.82);
    let with_source = |s: &mut GradientStop| s.tints = Some(TintSource { shown: s.color, ink: source });
    let over = |v: f32| source.tinted(1.0 - v).to_rgb();
    let mut white = two_swatches(own, Color::WHITE);
    white.stops[1].swatch = None;
    let mut tint = two_swatches(own, source.tinted(0.2));
    tint.stops[1] = GradientStop { tint: 0.2, swatch: Some("First".into()), ..tint.stops[1].clone() };
    let mut inks = two_swatches(own, own);
    for g in [&mut white, &mut tint, &mut inks] {
        with_source(&mut g.stops[0]);
    }
    with_source(&mut tint.stops[1]);
    with_source(&mut inks.stops[1]);
    let both = over(0.5).map(|v| v * v);
    for (what, g, want) in [("white", &white, over(0.5)), ("a tint", &tint, over(0.4)), ("another ink", &inks, both)] {
        let mixed = g.with_spot_mixes(|_| Some(own), SpotMix::Inks(&ink_amounts)).unwrap();
        let got = mixed.sample_keep_model(0.5).0;
        // Compared in the inks, which the test separates without a profile.
        let [amounts, start, end] = [&got, &g.stops[0].color, &g.stops[1].color].map(ink_amounts);
        let even: [f32; 4] = std::array::from_fn(|i| (start[i] + end[i]) / 2.0);
        let [separated, linear] =
            [ink_amounts(&Color::rgb(want[0], want[1], want[2])), even].map(|c| amounts.iter().zip(c).map(|(a, b)| (a - b).abs()).sum::<f32>());
        assert!(separated < 0.8 * linear, "to {what}: {got:?} is {separated} from the source's mix and {linear} from the even one");
        assert_eq!(mixed.stops[0].color, own, "to {what}");
        let last = mixed.stops.last().unwrap().color;
        assert!(apart(ink_amounts(&last), ink_amounts(&g.stops[1].color)) < 1e-6, "to {what}: {last:?}");
        assert_eq!(g.with_spot_mixes(|_| None, SpotMix::Color), None, "to {what}, outside a CMYK document");
        assert_eq!(g.with_spot_mixes(|_| None, SpotMix::Inks(&ink_amounts)), None, "to {what}, with swatches that are no spot inks");
    }
    // Another color takes the place of the ink's: its source doesn't count.
    white.stops[0].color = Color::cmyk(1.0, 0.0, 0.0, 0.0);
    assert_eq!(white.with_spot_mixes(|_| Some(own), SpotMix::Inks(&ink_amounts)), None);
}

/// A non-RGB source cannot supply the linked ink's tints.
#[test]
fn a_stop_uses_only_an_rgb_tint_source() {
    let shown = Color::cmyk(0.8, 0.4, 0.0, 0.1);
    let mut g = two_swatches(shown, Color::BLACK);
    let stop = &mut g.stops[0];
    for (ink, want) in [(Color::rgb(0.1, 0.4, 0.8), true), (shown, false), (Color::lab(50.0, 10.0, -20.0), false)] {
        stop.tints = Some(TintSource { shown, ink });
        assert_eq!(stop.tint_source(), want.then_some(ink));
    }
}

/// Process plates mix in their own amounts between two sourced spot stops.
#[test]
fn sourced_spot_stops_mix_beside_their_process_plates() {
    let mut g = two_swatches(Color::cmyk(0.0, 1.0, 0.0, 0.6), Color::cmyk(0.0, 0.5, 1.0, 0.0));
    for (s, ink) in g.stops.iter_mut().zip([Color::rgb(1.0, 0.0, 0.5), Color::rgb(1.0, 0.5, 0.0)]) {
        s.tints = Some(TintSource { shown: s.color, ink });
    }
    g.stops[0].plates = Some([0.0, 0.0, 0.0, 0.6]);
    let ink = |name: &str| g.stops.iter().find(|s| s.swatch.as_deref() == Some(name)).map(|s| s.color);
    let mixed = g.with_spot_mixes(ink, SpotMix::Inks(&ink_amounts)).unwrap();
    let got = mixed.sample_keep_model(0.5).0;
    let want = [0.0, 0.625, 0.5, 0.3];
    assert!(apart(got.to_cmyk(), want) < 1.0 / 255.0, "{got:?}, expected {want:?}");
}

/// An ink with a source that only fades out keeps its color all the way.
#[test]
fn an_ink_with_a_source_that_fades_out_keeps_its_color() {
    let own = Color::cmyk(0.85, 0.55, 0.0, 0.0);
    let mut fade = two_swatches(own, own);
    let ink = fade.stops[0].swatch.clone();
    for s in &mut fade.stops {
        s.swatch.clone_from(&ink);
        s.tints = Some(TintSource { shown: s.color, ink: Color::rgb(0.08, 0.43, 0.82) });
    }
    fade.stops[1].opacity = 0.0;
    assert!(!fade.mixes_inks());
    assert_eq!(fade.with_spot_mixes(|_| Some(own), SpotMix::Inks(&ink_amounts)), None);
    assert_eq!(fade.sample_keep_model(0.5), (own, 0.5));
}

#[test]
fn only_two_spot_inks_side_by_side_in_a_classic_gradient_are_mixed() {
    let g = two_swatches(Color::rgb(1.0, 0.3, 0.0), Color::BLACK);
    let white = two_swatches(Color::rgb(1.0, 0.3, 0.0), Color::WHITE);
    assert_eq!(g.with_spot_mixes(|name| (name == "First").then_some(Color::BLACK), SpotMix::Color), None, "a spot ink and a process swatch");
    assert_eq!(white.with_spot_mixes(|_| Some(Color::BLACK), SpotMix::Color), None, "a mix that is a straight line");
    let with = |change: fn(&mut Gradient)| {
        let mut g = g.clone();
        change(&mut g);
        g
    };
    for (what, plain) in [
        ("an unlinked stop", with(|g| g.stops[1].swatch = None)),
        ("two tints of one ink", with(|g| g.stops[1].swatch = Some("First".into()))),
        ("a sharp step", with(|g| g.stops[1].offset = 0.0)),
        ("a Freeform gradient", with(|g| g.kind = GradientKind::Freeform)),
        ("a Perceptual gradient", with(|g| g.method = GradientMethod::Perceptual)),
        ("a gradient around the hue wheel", with(|g| g.method = GradientMethod::HueClockwise)),
    ] {
        assert!(!plain.links_two_inks(), "{what}");
        assert_eq!(plain.with_spot_mixes(|_| panic!("{what}: no swatch is looked up"), SpotMix::Color), None, "{what}");
    }
}

/// A stop between two others is in two segments, and stops share swatches: each name is looked up
/// once, since a lookup can search the whole document.
#[test]
fn spot_mixes_look_each_swatch_up_once() {
    let mut g = two_swatches(Color::rgb(1.0, 0.3, 0.0), Color::BLACK);
    let ends = g.stops.clone();
    g.stops = (0..8).map(|i| GradientStop { offset: i as f32 / 8.0, ..ends[i % 2].clone() }).collect();
    g.stops.push(GradientStop { offset: 1.0, swatch: Some("Process".into()), ..ends[0].clone() });
    let asked = std::cell::RefCell::new(Vec::new());
    let ink = |name: &str| {
        asked.borrow_mut().push(name.to_string());
        (name != "Process").then_some(Color::BLACK)
    };
    let mixed = g.with_spot_mixes(ink, SpotMix::Color).unwrap();
    assert!(mixed.stops.len() >= 9 + 7, "every segment between the two inks is mixed: {} stops", mixed.stops.len());
    assert_eq!(asked.into_inner(), ["First", "Second", "Process"]);
}

/// Between two stops a few float steps apart, an added stop whose offset rounds to one of theirs is
/// left out, so each of the two stops keeps its color at its own offset.
#[test]
fn added_stops_leave_close_stops_their_offsets() {
    let (orange, black) = (Color::rgb(1.0, 0.3, 0.0), Color::BLACK);
    let steps = |n: u32| f32::from_bits(0.5f32.to_bits() + n);
    let close = |mut g: Gradient, n| {
        (g.stops[0].offset, g.stops[1].offset) = (0.5, steps(n));
        g
    };
    // Whether `offsets` are the two stops' own and others strictly between them.
    let clear = |offsets: &[f32], n| {
        let between = &offsets[1..offsets.len() - 1];
        assert!(offsets[0] == 0.5 && offsets[offsets.len() - 1] == steps(n), "{n} steps: {offsets:?}");
        assert!(between.iter().all(|t| 0.5 < *t && *t < steps(n)), "{n} steps: {offsets:?}");
        assert_eq!(between.is_empty(), n == 1, "{n} steps: {offsets:?}");
        assert!(offsets.is_sorted_by(|a, b| a < b), "{n} steps: one stop at each offset, {offsets:?}");
    };

    let spots = |n| close(two_swatches(orange, black), n);
    assert_eq!(spots(1).with_spot_mixes(|_| Some(Color::BLACK), SpotMix::Color), None, "no offset between the stops");
    for n in [2, 8] {
        let mixed = spots(n).with_spot_mixes(|_| Some(Color::BLACK), SpotMix::Color).unwrap();
        clear(&mixed.stops.iter().map(|s| s.offset).collect::<Vec<_>>(), n);
        assert!(apart(mixed.sample(steps(n)).0.to_rgb(), [0.0; 3]) < 1e-6, "{n} steps: black at its own stop");
    }

    for method in [GradientMethod::Perceptual, GradientMethod::HueClockwise] {
        for n in [1, 2, 8] {
            let g = close(two_stops(orange, Color::rgb(0.0, 0.0, 1.0), method), n);
            clear(&g.expanded().map(|s| s.0).collect::<Vec<_>>(), n);
            let Some(mixes) = g.ink_mixes() else {
                assert_eq!(method, GradientMethod::HueClockwise);
                continue;
            };
            clear(&mixes.iter().map(|m| m.0).collect::<Vec<_>>(), n);
        }
    }
}

/// Between close stops, where many mix positions round to one offset, the added stops show the mix
/// at every offset: at their own and between them.
#[test]
fn added_stops_between_close_stops_show_the_mix_at_every_offset() {
    let orange = Color::rgb(1.0, 0.3, 0.0);
    // The position in the mix, 0..1, of a stop `k` of `n` float steps past the first stop.
    let position = |k: u32, n: u32, m: f32| {
        let (u, m) = (k as f32 / n as f32, m.clamp(0.01, 0.99));
        if u < m { 0.5 * u / m } else { 0.5 + 0.5 * (u - m) / (1.0 - m) }
    };
    for (n, midpoint) in [(2, 0.5), (3, 0.5), (8, 0.5), (109, 0.5), (2, 0.3), (8, 0.3), (16, 0.3), (800, 1.0)] {
        let close = |mut g: Gradient| {
            (g.stops[0].offset, g.stops[1].offset) = (0.5, f32::from_bits(0.5f32.to_bits() + n));
            (g.stops[0].midpoint, g.stops[1].opacity) = (midpoint, 0.0);
            g
        };
        let at = |t: f32| position(t.to_bits() - 0.5f32.to_bits(), n, midpoint);
        // Every offset from the first stop to the second.
        let offsets = (0..=n).map(|k| f32::from_bits(0.5f32.to_bits() + k));

        let mixed = close(two_swatches(orange, Color::BLACK)).with_spot_mixes(|_| Some(Color::BLACK), SpotMix::Color).unwrap();
        for t in offsets.clone() {
            let v = at(t);
            // Orange at tint 1 - v, under black at tint v.
            let want = [1.0, 0.3, 0.0].map(|c| (1.0 - (1.0 - c) * (1.0 - v)) * (1.0 - v));
            let (color, opacity) = mixed.sample(t);
            assert!(apart(color.to_rgb(), want) < 0.01, "spot inks, {n} steps, midpoint {midpoint}, at {v}: {color:?} against {want:?}");
            assert!((opacity - (1.0 - v)).abs() < 0.01, "spot inks, {n} steps, midpoint {midpoint}, at {v}: opacity {opacity}");
        }

        let (red, yellow, blue) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(1.0, 1.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
        for (a, b, method) in [(orange, blue, GradientMethod::Perceptual), (red, yellow, GradientMethod::HueClockwise)] {
            let g = close(two_stops(a, b, method));
            let ramp = Ramp::new(&g, &Color::to_rgb);
            for t in offsets.clone() {
                let ([r, gr, bl, opacity], (want, _)) = (ramp.at(t), g.sample(t));
                assert!(
                    apart([r, gr, bl], want.to_rgb()) < 0.02,
                    "{method:?}, {n} steps, midpoint {midpoint}, at {t}: {r} {gr} {bl} against {want:?}"
                );
                assert!((opacity - (1.0 - at(t))).abs() < 0.01, "{method:?}, {n} steps, midpoint {midpoint}, at {t}: opacity {opacity}");
            }
            assert_eq!(g.expanded().filter(|s| s.3.is_some()).count(), usize::from(midpoint != 0.5), "{method:?}, {n} steps: one midpoint stop");
            let mut straight = close(two_stops(a, a, method));
            assert!(midpoint != 0.5 || straight.expanded().count() == 3, "{method:?}, {n} steps: one stop added to an even fade");
            straight.stops[1].opacity = 1.0;
            assert_eq!(straight.expanded().count(), 3, "{method:?}, {n} steps, midpoint {midpoint}: one stop added to one color");
        }
    }
}

/// The size of a ramp counts the room its lists keep.
#[test]
fn the_size_of_a_ramp_counts_its_spare_room() {
    let ramp: Ramp = Ramp { stops: Vec::with_capacity(8), ends: Vec::with_capacity(4) };
    assert!(ramp.heap_bytes() >= 8 * std::mem::size_of::<(f32, [f32; 4])>() + 4 * std::mem::size_of::<(f32, usize)>());
}

/// Stops that already mix as inks stay as they are; others become their curve's stops, separated
/// into inks, mixed linearly in them, with the opacities kept.
#[test]
fn in_inks_separates_stops_that_do_not_mix_as_inks() {
    let sep = |c: &Color| c.to_cmyk();
    let cyan = Color::cmyk(1.0, 0.0, 0.0, 0.0);
    let two = |a: Color, b: Color| Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, a), GradientStop::new(1.0, b)]);
    assert!(two(cyan, Color::cmyk(0.0, 1.0, 0.0, 0.0)).in_inks(sep).is_none(), "CMYK stops");
    assert!(two(Color::gray(0.2), Color::gray(0.8)).in_inks(sep).is_none(), "gray stops");
    assert!(Gradient::new(GradientKind::Linear, vec![]).in_inks(sep).is_none(), "no stops");
    let mut perceptual = two(cyan, Color::cmyk(0.0, 1.0, 0.0, 0.0));
    perceptual.method = GradientMethod::Perceptual;
    assert!(perceptual.in_inks(sep).is_some() && !perceptual.mixes_as_inks(), "a Perceptual curve is mixed in display colors");
    assert!(!two(cyan, Color::gray(0.5)).mixes_as_inks(), "CMYK and gray stops mix in display colors");
    // A hue method's curve: the ends' own inks, and between them the inks of the color the
    // gradient has there.
    let magenta = Color::cmyk(0.0, 1.0, 0.0, 0.0);
    let mut hue = two(cyan, magenta);
    hue.method = GradientMethod::HueClockwise;
    let inked = hue.in_inks(sep).unwrap_or_else(|| panic!("a hue curve separates"));
    let n = inked.stops.len();
    assert!(n > 2, "the curve has stops between the ends: {n}");
    assert_eq!((inked.stops[0].color, inked.stops[n - 1].color), (cyan, magenta));
    for s in &inked.stops[1..n - 1] {
        let want = hue.sample(s.offset).0.to_cmyk();
        assert!(s.color.to_cmyk().iter().zip(want).all(|(x, y)| (x - y).abs() < 1e-4), "at {}: {:?} vs {want:?}", s.offset, s.color);
    }

    let mut g = two(cyan, Color::rgb(1.0, 0.0, 0.0));
    g.stops[0].midpoint = 0.3;
    g.stops[1].opacity = 0.4;
    let inked = g.in_inks(sep).unwrap_or_else(|| panic!("cyan to RGB red separates"));
    assert_eq!(inked.method, GradientMethod::Classic);
    assert_eq!(inked.stops.len(), 3, "the off-center midpoint is a stop");
    assert!(inked.stops.iter().all(|s| s.color.model() == crate::cms::Model::Cmyk), "{:?}", inked.stops);
    assert_eq!(inked.stops[2].color.to_cmyk(), Color::rgb(1.0, 0.0, 0.0).to_cmyk());
    // The midpoint stop: at 0.3, with the inks of the color and the opacity halfway between the
    // two stops (`sample` maps the midpoint to halfway).
    let mid = &inked.stops[1];
    let (half, half_opacity) = (Color::lerp(&cyan, &Color::rgb(1.0, 0.0, 0.0), 0.5).to_cmyk(), 0.7);
    assert!((mid.offset - 0.3).abs() < 1e-6, "at {}", mid.offset);
    assert!(mid.color.to_cmyk().iter().zip(half).all(|(x, y)| (x - y).abs() < 1e-5), "{:?} vs {half:?}", mid.color);
    assert!((mid.opacity - half_opacity).abs() < 1e-5, "opacity {}", mid.opacity);
    // Halfway between the midpoint stop and the end: half of each one's inks.
    let (a, b) = (&inked.stops[1], &inked.stops[2]);
    let (mixed, opacity) = inked.sample_keep_model((a.offset + b.offset) / 2.0);
    let want: [f32; 4] = std::array::from_fn(|i| (a.color.to_cmyk()[i] + b.color.to_cmyk()[i]) / 2.0);
    assert!(mixed.to_cmyk().iter().zip(want).all(|(x, y)| (x - y).abs() < 1e-5), "{mixed:?} vs {want:?}");
    assert!((opacity - (a.opacity + b.opacity) / 2.0).abs() < 1e-5 && opacity < 1.0, "opacity {opacity}");
}

/// Curve conversion preserves opacity on both sides of a midpoint, including short segments.
#[test]
fn converted_curve_preserves_short_segment_opacity() {
    for width in [1.0, 0.000002, 0.0000000002] {
        let mut g = Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, Color::gray(0.0)), GradientStop::new(width, Color::gray(1.0))]);
        g.stops[0].midpoint = 0.13;
        g.stops[1].opacity = 0.0;
        let curve = g.with_ink_midpoints().unwrap();
        let positions = [0.0, width * 0.065, width * 0.13, width * 0.565, width];
        let batch = curve.sample_increasing_with(positions, Color::lerp_keep_model);
        assert_eq!(batch.len(), positions.len(), "ordered sampling returns every requested position");
        for ((t, expected), sampled) in positions.into_iter().zip([1.0, 0.75, 0.5, 0.25, 0.0]).zip(batch) {
            for actual in [g.sample_keep_model(t).1, curve.sample_keep_model(t).1, sampled.1, curve.sampler()(t).1] {
                assert!((actual - expected).abs() < 1e-5, "width={width}, t={t}: opacity {actual}, expected {expected}");
            }
        }
    }
}

/// The rendered ramp interpolates every positive segment instead of treating it as a hard stop.
#[test]
fn short_ramp_segments_interpolate() {
    for width in [0.000002, 0.0000000002] {
        let mut g = Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, Color::gray(0.0)), GradientStop::new(width, Color::gray(1.0))]);
        g.stops[1].opacity = 0.0;
        let ramp = Ramp::new(&g, &Color::to_rgb);
        for fraction in [0.0, 0.25, 0.5, 0.75, 1.0] {
            assert!((ramp.at(width * fraction)[3] - (1.0 - fraction)).abs() < 1e-5, "width={width}, fraction={fraction}");
        }
    }
}

/// Moving a midpoint within a short segment keeps its relative position; invalid pairs stay safe.
#[test]
fn short_midpoint_positions_round_trip() {
    for width in [1.0, 0.000002, 0.0000000002] {
        let mut stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(width, Color::WHITE)];
        for midpoint in [0.13, 0.3, 0.6, 0.87] {
            stops[0].midpoint = midpoint;
            let pos = midpoint_pos(&stops, 0).unwrap();
            let got = midpoint_from_pos(&stops, 0, pos).unwrap();
            assert!((got - midpoint).abs() < 1e-5, "width={width}, midpoint={midpoint}: got {got}");
        }
        assert!(midpoint_from_pos(&stops, 1, 0.0).is_none(), "a missing next stop has no midpoint");
        stops[1].offset = 0.0;
        assert_eq!(midpoint_from_pos(&stops, 0, 0.0), Some(0.13), "coincident stops remain bounded");
        stops[1].offset = -width;
        assert_eq!(midpoint_from_pos(&stops, 0, 0.0), Some(0.13), "reversed stops remain bounded");
    }
}

/// Taking a short part of a gradient keeps its interior colors and coincident starting stops.
#[test]
fn short_spans_keep_interior_stops() {
    for width in [1.0, 0.000002, 0.0000000002] {
        let g = Gradient::new(
            GradientKind::Linear,
            vec![
                GradientStop::new(0.0, Color::BLACK),
                GradientStop::new(0.0, Color::WHITE),
                GradientStop::new(width * 0.3, Color::BLACK),
                GradientStop::new(width * 0.7, Color::WHITE),
                GradientStop::new(width, Color::BLACK),
            ],
        );
        let forward = g.span(0.0, width);
        let backward = g.span(width, 0.0);
        for fraction in [0.1, 0.3, 0.5, 0.7, 0.9] {
            let expected = g.sample(width * fraction).0.to_rgb()[0];
            for actual in [forward.sample(fraction).0.to_rgb()[0], backward.sample(1.0 - fraction).0.to_rgb()[0]] {
                assert!((actual - expected).abs() < 1e-5, "width={width}, fraction={fraction}: {actual} vs {expected}");
            }
        }
        assert_eq!(forward.sample(0.0).0, Color::WHITE, "a positive span starts after the coincident step");
        let collapsed = g.span(0.0, 0.0);
        assert_eq!(collapsed.sample(0.5).0, g.sample(0.0).0, "a zero span keeps its sampled color");
    }
}

/// Midpoints between two colors in inks are half of each one's inks, in the model the two stops
/// share, and the stops keep their links; the other midpoints stay display colors.
#[test]
fn midpoints_between_inks_mix_the_inks() {
    let (white, black) = (Color::cmyk(0.0, 0.0, 0.0, 0.0), Color::cmyk(0.0, 0.0, 0.0, 1.0));
    for (a, b, half) in [
        (Color::gray(0.0), Color::gray(1.0), Color::gray(0.5)),
        (white, black, Color::cmyk(0.0, 0.0, 0.0, 0.5)),
        (Color::gray(0.2), Color::cmyk(0.0, 0.0, 0.0, 0.6), Color::cmyk(0.0, 0.0, 0.0, 0.4)),
        (Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::cmyk(0.0, 0.0, 1.0, 0.0), Color::cmyk(0.5, 0.0, 0.5, 0.0)),
        (Color::gray(0.4), Color::cmyk(0.8, 0.2, 0.0, 0.0), Color::cmyk(0.4, 0.1, 0.0, 0.2)),
    ] {
        let mut g = two_stops(a, b, GradientMethod::Classic);
        (g.stops[0].midpoint, g.stops[1].opacity) = (0.25, 0.0);
        g.stops[0].swatch = Some("Ink".into());
        let inked = g.with_ink_midpoints().unwrap_or_else(|| panic!("{a:?} to {b:?}: a moved midpoint"));
        let [first, middle, last] = &inked.stops[..] else { panic!("one stop added: {:?}", inked.stops) };
        assert_eq!((first.color, first.midpoint, first.swatch.as_deref()), (a, 0.5, Some("Ink")));
        assert_eq!((middle.offset, middle.opacity, middle.swatch.as_deref()), (0.25, 0.5, None));
        assert_eq!(middle.color.model(), half.model(), "{a:?} to {b:?}");
        assert!(apart(ink_amounts(&middle.color), ink_amounts(&half)) < 1e-5, "{a:?} to {b:?}: {:?}", middle.color);
        assert_eq!(last.color, b);
    }
    // Beside a color in another model, that pair's midpoint is the display mix.
    let cyan = Color::rgb(0.0, 1.0, 1.0);
    let mut g = Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, white), GradientStop::new(0.5, black), GradientStop::new(1.0, cyan)]);
    (g.stops[0].midpoint, g.stops[1].midpoint) = (0.3, 0.3);
    let inked = g.with_ink_midpoints().expect("a moved black midpoint");
    assert_eq!(inked.stops.len(), 5);
    let mid = &inked.stops[3];
    assert_eq!((mid.color, mid.opacity), g.sample(mid.offset), "the midpoint is the gradient's own color at its offset");
    // The offset is rounded to an `f32`, half an ulp (EPSILON / 4) at 0.65. Over a span of 0.5 and
    // up to a midpoint of 0.3 that moves the mix position by up to 0.83 EPSILON, and rounding the
    // steps after it adds less than 2 EPSILON. No channel moves further than the mix position.
    let half = Color::lerp(&black, &cyan, 0.5).to_rgb();
    assert!(apart(mid.color.to_rgb(), half) <= 4.0 * f32::EPSILON, "{:?} is not the half mix {half:?}", mid.color);
    let separated = g.in_inks(ink_amounts).expect("the other midpoint needs separation");
    assert!(apart(ink_amounts(&separated.stops[1].color), [0.0, 0.0, 0.0, 0.5]) < 1e-5, "{:?}", separated.stops[1].color);
}

/// Gradients that move no midpoint between two colors in inks stay as they are.
#[test]
fn other_gradients_have_no_ink_midpoints() {
    let moved = |a: Color, b: Color, method| {
        let mut g = two_stops(a, b, method);
        g.stops[0].midpoint = 0.25;
        g
    };
    let (white, black) = (Color::gray(0.0), Color::gray(1.0));
    assert_eq!(moved(Color::rgb(1.0, 1.0, 1.0), Color::rgb(0.0, 0.0, 0.0), GradientMethod::Classic).with_ink_midpoints(), None, "RGB");
    assert_eq!(moved(Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::BLACK, GradientMethod::Classic).with_ink_midpoints(), None, "CMYK and RGB");
    assert_eq!(moved(white, black, GradientMethod::Perceptual).with_ink_midpoints(), None, "Perceptual");
    assert_eq!(moved(black, black, GradientMethod::Classic).with_ink_midpoints(), None, "one color");
    assert_eq!(two_stops(white, black, GradientMethod::Classic).with_ink_midpoints(), None, "a centered midpoint");
    let freeform = Gradient { kind: GradientKind::Freeform, ..moved(white, black, GradientMethod::Classic) };
    assert_eq!(freeform.with_ink_midpoints(), None, "freeform");
}

/// The CMYK amounts of `c`, a gray as black ink.
fn ink_amounts(c: &Color) -> [f32; 4] {
    c.black_ink().map_or_else(|| c.to_cmyk(), |k| [0.0, 0.0, 0.0, k])
}

/// The stops of an ink ramp follow the mixed inks in display colors, where the gradient's own two stops
/// don't, and are all CMYK. Grays and moved midpoints between blacks show as black ink.
#[test]
fn an_ink_ramp_follows_the_mixed_inks_in_display_colors() {
    let (orange, green) = (Color::cmyk(0.0, 0.7, 1.0, 0.0), Color::cmyk(0.8, 0.0, 0.9, 0.2));
    let paper = Color::cmyk(0.0, 0.0, 0.0, 0.0);
    let mut gray = two_stops(Color::gray(0.0), Color::gray(1.0), GradientMethod::Classic);
    gray.stops[0].midpoint = 0.3;
    let mut fade = two_stops(orange, paper, GradientMethod::Classic);
    fade.stops[1].opacity = 0.0;
    for g in [two_stops(orange, green, GradientMethod::Classic), fade, two_stops(paper, Color::rgb(0.1, 0.4, 0.8), GradientMethod::Perceptual), gray]
    {
        let ramp = g.with_ink_curves(ink_amounts);
        assert!(ramp.stops.iter().all(|s| matches!(s.color, Color::Cmyk { .. })), "{:?}", ramp.stops);
        assert_eq!((ramp.stops[0].offset, ramp.stops.last().unwrap().offset), (0.0, 1.0));
        let inks = g.in_inks(ink_amounts).unwrap_or(g);
        for i in 0..=100 {
            let t = i as f32 / 100.0;
            let ((shown, opacity), (want, through)) = (ramp.sample(t), inks.sample_keep_model(t));
            let [c, m, y, k] = ink_amounts(&want);
            let want = Color::cmyk(c, m, y, k).to_rgb();
            assert!(apart(shown.to_rgb(), want) <= 1.0 / 255.0 && (opacity - through).abs() < 0.01, "{:?} at {t}: {shown:?}", inks.stops);
        }
    }
    let plain = two_stops(orange, green, GradientMethod::Classic);
    let middle = |g: &Gradient| g.sample(0.5).0.to_rgb();
    assert!(apart(middle(&plain), middle(&plain.with_ink_curves(ink_amounts))) > 5.0 / 255.0);
}

/// A Classic midpoint between two grays, or two CMYK colors, mixes as inks already, wherever it is.
#[test]
fn a_moved_midpoint_between_inks_mixes_as_inks() {
    let cyan = Color::cmyk(1.0, 0.0, 0.0, 0.0);
    for (a, b) in [(Color::gray(0.0), Color::gray(1.0)), (cyan, Color::cmyk(0.0, 0.0, 0.0, 1.0)), (cyan, Color::cmyk(0.0, 0.0, 1.0, 0.0))] {
        for midpoint in [0.3, 0.5] {
            let mut g = two_stops(a, b, GradientMethod::Classic);
            g.stops[0].midpoint = midpoint;
            assert!(g.mixes_as_inks() && g.in_inks(Color::to_cmyk).is_none(), "{a:?} to {b:?}, {midpoint}");
        }
    }
}

/// A stop that stands for a midpoint between a gray and a CMYK color mixes their inks where the canvas does, in a
/// CMYK document, and is the display mix in an RGB one.
#[test]
fn a_stop_for_a_midpoint_between_a_gray_and_a_cmyk_color_mixes_as_the_canvas() {
    let (black, cyan) = (Color::gray(1.0), Color::cmyk(1.0, 0.0, 0.0, 0.0));
    let mut g = two_stops(black, cyan, GradientMethod::Classic);
    g.stops[0].midpoint = 0.25;
    let middle = |gray_ink| g.with_midpoint_stops(gray_ink, |_, _| false).stops[1].color;
    assert_eq!(middle(true), g.with_ink_midpoints().unwrap().stops[1].color);
    assert!(apart(ink_amounts(&middle(true)), [0.5, 0.0, 0.0, 0.5]) < 1e-5, "{:?}", middle(true));
    assert_eq!(middle(false), Color::lerp(&black, &cyan, 0.5));
}

/// A Classic midpoint between a CMYK and an RGB color is a display color, which is separated.
#[test]
fn in_inks_accounts_for_generated_midpoint_colors() {
    let (cyan, green) = (Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::rgb(0.0, 0.6, 0.2));
    let mut g = two_stops(cyan, green, GradientMethod::Classic);
    g.stops[0].midpoint = 0.3;
    g.stops[1].opacity = 0.4;
    let inked = g.in_inks(Color::to_cmyk).expect("a generated RGB midpoint needs separation");
    assert!(!g.mixes_as_inks());
    assert!(inked.stops.len() > g.stops.len(), "the midpoint is represented");
    let (mid, opacity) = inked.sample_keep_model(g.stops[0].midpoint);
    assert_eq!(mid.model(), crate::cms::Model::Cmyk);
    let want = Color::lerp(&cyan, &green, 0.5).to_cmyk();
    for (actual, want) in mid.to_cmyk().into_iter().zip(want) {
        assert!((actual - want).abs() < 1e-5, "the midpoint is separated after its display mix: {mid:?}");
    }
    assert!((opacity - (g.stops[0].opacity + g.stops[1].opacity) / 2.0).abs() < 1e-5);
    // Equal endpoint colors stay native even with an off-center opacity midpoint.
    g.stops[1].color = cyan;
    assert!(g.in_inks(Color::to_cmyk).is_none());
}

/// Sampling increasing positions in one pass gives what sampling each alone does, out-of-order
/// and repeated stop offsets included.
#[test]
fn increasing_samples_match_single_samples() {
    let stop = |offset: f32, hex: &str, midpoint: f32| GradientStop { midpoint, ..GradientStop::new(offset, Color::from_hex(hex).unwrap()) };
    let g = Gradient::new(
        GradientKind::Linear,
        vec![stop(0.1, "#ff0000", 0.3), stop(0.4, "#00ff00", 0.7), stop(0.4, "#0000ff", 0.5), stop(0.2, "#ffff00", 0.5), stop(0.9, "#000000", 0.5)],
    );
    let ts: Vec<f32> = (0..=40).map(|k| k as f32 / 40.0).collect();
    let one_by_one: Vec<_> = ts.iter().map(|&t| g.sample_with(t, Color::lerp_keep_model)).collect();
    assert_eq!(g.sample_increasing_with(ts, Color::lerp_keep_model), one_by_one);
}

/// The prepared sampler gives what sampling each position alone does, out-of-order stops included.
#[test]
fn the_sampler_matches_single_samples() {
    let stop = |offset: f32, hex: &str| GradientStop::new(offset, Color::from_hex(hex).unwrap());
    let g = Gradient::new(
        GradientKind::Linear,
        vec![stop(0.1, "#ff0000"), stop(0.4, "#00ff00"), stop(0.4, "#0000ff"), stop(0.2, "#ffff00"), stop(0.9, "#000000")],
    );
    let sample = g.sampler();
    for k in (0..=40).rev() {
        let t = k as f32 / 40.0;
        assert_eq!(sample(t), g.sample(t), "{t}");
    }
}

/// Looking stops up by their reach finds what scanning them does, for any order of offsets,
/// repeated, out-of-order and NaN ones included, and for positions outside and between them.
#[test]
fn stop_reach_matches_scanning_the_stops() {
    let colors = ["#ff0000", "#00ff00", "#0000ff", "#ffff00", "#00ffff", "#000000"];
    let offsets: [&[f32]; 5] = [
        &[0.1, 0.4, 0.4, 0.2, 0.9, 0.5],
        &[0.5, 0.5, 0.5, 0.5],
        &[0.9, 0.1, 0.8, 0.2, 0.7, 0.3],
        &[0.2, f32::NAN, 0.6, 0.1, f32::NAN, 1.0],
        &[f32::NAN, 0.3, 0.3, 0.8],
    ];
    for offsets in offsets {
        let stops: Vec<GradientStop> = offsets
            .iter()
            .zip(colors.iter().cycle())
            .map(|(&o, hex)| GradientStop { midpoint: 0.3, ..GradientStop::new(o, Color::from_hex(hex).unwrap()) })
            .collect();
        let g = Gradient::new(GradientKind::Linear, stops);
        let reach = StopReach::new(&g.stops);
        for t in (-4..=44).map(|k| k as f32 / 40.0).chain([f32::NAN, f32::INFINITY, f32::NEG_INFINITY]) {
            // Compared as printed: a NaN offset mixes NaN colours, which are equal only so.
            let (got, want) =
                (reach.sample_with(&g.stops, t, MidpointCurve::Straight, &Color::lerp_keep_model), g.sample_with(t, Color::lerp_keep_model));
            assert_eq!(format!("{got:?}"), format!("{want:?}"), "{offsets:?} at {t}");
        }
    }
}

/// A gradient's stops color what draws where they color a stretch that draws, for stops in any
/// order: the sampler mixes stop `k` with stop `k + 1` above every offset of the stops before it,
/// so an out-of-order stop's pair can have no width.
#[test]
fn drawn_stops_follow_the_sampled_stretches() {
    let stop = |offset: f32, opacity: f32| GradientStop { opacity, ..GradientStop::new(offset, Color::BLACK) };
    let g = |stops: Vec<GradientStop>| Gradient::new(GradientKind::Linear, stops);
    // In order: the clear stop next to the opaque one, not the one after it.
    assert_eq!(g(vec![stop(0.0, 1.0), stop(0.5, 0.0), stop(1.0, 0.0)]).drawn_stops(), vec![true, true, false]);
    // Out of order: the pair (0.8, 0.3) has no width, so the clear stop at 0.3 mixes only with
    // the clear stop at 0.8 before it, and the pair (0.3, 1.0) is sampled above 0.8.
    assert_eq!(g(vec![stop(0.0, 0.0), stop(0.8, 0.0), stop(0.3, 0.0), stop(1.0, 1.0)]).drawn_stops(), vec![false, false, true, true]);
    // An opaque stop out of order: the pairs (0, 0.8) and (0.7, 1) cover every offset, so the
    // pairs next to the stop at 0.3 have no width and it colors nothing.
    let out_of_order = |o: f32| g(vec![stop(0.0, 0.0), stop(0.8, o), stop(0.3, 1.0), stop(0.7, 0.0), stop(1.0, 0.0)]);
    assert_eq!(out_of_order(0.0).drawn_stops(), vec![false; 5]);
    // With the stop at 0.8 opaque, the pairs next to it with width are drawn.
    assert_eq!(out_of_order(1.0).drawn_stops(), vec![true, true, false, false, false]);
    // The last stop colors the offsets above every stop's, even when it is out of order.
    assert_eq!(g(vec![stop(0.0, 0.0), stop(0.6, 0.0), stop(0.5, 1.0)]).drawn_stops(), vec![false, false, true]);
    // The first stop colors the offsets up to its own.
    assert_eq!(g(vec![stop(0.0, 1.0), stop(0.0, 0.0), stop(1.0, 0.0)]).drawn_stops(), vec![true, false, false]);
    // One stop, every stop clear, and no stops at all.
    assert_eq!(g(vec![stop(0.5, 1.0)]).drawn_stops(), vec![true]);
    assert_eq!(g(vec![stop(0.0, 0.0), stop(1.0, 0.0)]).drawn_stops(), vec![false, false]);
    assert!(g(vec![]).drawn_stops().is_empty());
    // A freeform gradient draws from its points: its stops count while any is above opacity 0.
    let mut free = g(vec![stop(0.0, 1.0), stop(0.5, 0.0), stop(1.0, 0.0)]);
    free.kind = GradientKind::Freeform;
    assert_eq!(free.drawn_stops(), vec![true, true, true]);
    free.stops.iter_mut().for_each(|s| s.opacity = 0.0);
    assert_eq!(free.drawn_stops(), vec![false; 3]);
}

/// Taken as opaque, every stop that colors a stretch of positive width counts, and the first and
/// last stops, whatever their opacity; an out-of-order stop whose pairs have no width does not.
#[test]
fn reached_stops_leave_out_only_stops_without_width() {
    let stop = |offset: f32, opacity: f32| GradientStop { opacity, ..GradientStop::new(offset, Color::BLACK) };
    let g = |stops: Vec<GradientStop>| Gradient::new(GradientKind::Linear, stops);
    // Clear stops in order color their stretches once opaque.
    assert_eq!(g(vec![stop(0.0, 1.0), stop(0.5, 0.0), stop(1.0, 0.0)]).reached_stops(), vec![true; 3]);
    assert_eq!(g(vec![stop(0.0, 0.0), stop(1.0, 0.0)]).reached_stops(), vec![true, true]);
    // The stop at 0.3 sits inside the stretch the stops at 0 and 0.8 cover.
    let out_of_order = g(vec![stop(0.0, 0.0), stop(0.8, 0.0), stop(0.3, 1.0), stop(0.7, 0.0), stop(1.0, 0.0)]);
    assert_eq!(out_of_order.reached_stops(), vec![true, true, false, true, true]);
    // A stop at the offset of the stop before it: its pair has no width, the next one does.
    assert_eq!(g(vec![stop(0.0, 1.0), stop(0.0, 1.0), stop(1.0, 1.0)]).reached_stops(), vec![true, true, true]);
    assert_eq!(
        g(vec![stop(0.0, 1.0), stop(0.6, 1.0), stop(0.6, 1.0), stop(0.2, 1.0), stop(1.0, 1.0)]).reached_stops(),
        vec![true, true, false, true, true]
    );
    assert!(g(vec![]).reached_stops().is_empty());
    // Every pair the sampler picks between the ends has both its stops counted.
    let stops: Vec<GradientStop> = [0.1, 0.4, 0.4, 0.2, 0.9, 0.5].iter().map(|&o| stop(o, 1.0)).collect();
    let g = g(stops);
    let (reached, reach) = (g.reached_stops(), StopReach::new(&g.stops));
    for t in (5..=95).map(|k| k as f32 / 100.0).filter(|&t| t > 0.1 && t <= 0.9) {
        let k = reach.0.partition_point(|r| *r < t);
        assert!(reached[k] && reached[k + 1], "pair {k} at {t}: {reached:?}");
    }
}

/// Repeated offsets turn off the direct midpoint mix, and the midpoints still come out as
/// `sample` gives them, with work that stays near linear in the stops (thousands of stops at one
/// offset used to scan them all for each midpoint).
#[test]
fn expanded_with_repeated_offsets_samples_midpoints() {
    let stop = |offset: f32, hex: &str| GradientStop { midpoint: 0.25, ..GradientStop::new(offset, Color::from_hex(hex).unwrap()) };
    let g = Gradient::new(GradientKind::Linear, vec![stop(0.0, "#ff0000"), stop(0.5, "#00ff00"), stop(0.5, "#0000ff"), stop(1.0, "#000000")]);
    for (t, c, o, mid) in g.expanded().filter(|e| e.3.is_some()) {
        assert_eq!(mid, Some(0.25));
        assert_eq!((c, o), g.sample(t), "midpoint at {t}");
    }
    let many = Gradient::new(GradientKind::Linear, (0..200_000).map(|i| stop(if i == 0 { 0.0 } else { 0.5 }, "#808080")).collect());
    assert_eq!(many.expanded().count(), 2 * 200_000 - 1);
}

/// Midpoints a file can store outside the range sampling holds them to.
const FAR_MIDPOINTS: [f32; 4] = [0.0, 1.0, -0.5, 2.0];

/// A stored midpoint outside 0.01..=0.99 still gives stops in order between its two stops, the one
/// that stands for it where [`Gradient::sample`] mixes the two half and half.
#[test]
fn expanded_stops_stay_in_order_for_a_midpoint_out_of_range() {
    let (red, blue) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
    for method in [GradientMethod::Classic, GradientMethod::Perceptual, GradientMethod::HueClockwise, GradientMethod::HueCounterclockwise] {
        for midpoint in FAR_MIDPOINTS {
            let mut g = two_stops(red, blue, method);
            (g.stops[0].midpoint, g.stops[1].opacity) = (midpoint, 0.0);
            let stops: Vec<_> = g.expanded().collect();
            assert!(stops.len() > 2, "{method:?}, midpoint {midpoint}: {stops:?}");
            assert!(stops.windows(2).all(|w| w[0].0 < w[1].0), "{method:?}, midpoint {midpoint}: out of order: {stops:?}");
            let half = stops.iter().find(|s| s.3.is_some()).expect("a stop for the midpoint");
            assert_eq!(half.0, midpoint.clamp(0.01, 0.99), "{method:?}, midpoint {midpoint}");
            assert_eq!((half.1, half.2), (method.mix(&red, &blue, 0.5), 0.5), "{method:?}, midpoint {midpoint}");
            assert_eq!(midpoint_pos(&g.stops, 0), Some(half.0), "{method:?}, midpoint {midpoint}: the diamond");
        }
    }
}

/// A stored midpoint that is not a number draws as a centered one, in samples and in stops.
#[test]
fn a_midpoint_that_is_not_a_number_is_centered() {
    let (red, blue) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
    for method in [GradientMethod::Classic, GradientMethod::Perceptual, GradientMethod::HueClockwise, GradientMethod::HueCounterclockwise] {
        let mut centered = two_stops(red, blue, method);
        centered.stops[1].opacity = 0.0;
        let mut g = centered.clone();
        g.stops[0].midpoint = f32::NAN;
        for t in [0.25, 0.5, 0.75] {
            assert_eq!(g.sample(t), centered.sample(t), "{method:?} at {t}");
        }
        assert_eq!(g.expanded().collect::<Vec<_>>(), centered.expanded().collect::<Vec<_>>(), "{method:?}");
        assert_eq!(midpoint_pos(&g.stops, 0), Some(0.5), "{method:?}: the diamond");
    }
}

/// The curves in inks keep their stops in order too.
#[test]
fn ink_curves_stay_in_order_for_a_midpoint_out_of_range() {
    let ink = Color::cmyk(0.0, 1.0, 0.0, 0.0);
    for midpoint in FAR_MIDPOINTS {
        let mut classic = two_stops(ink, ink.tinted(0.0), GradientMethod::Classic);
        classic.stops[0].midpoint = midpoint;
        let tints = classic.ink_tints(&ink, &[]).expect("tints of the ink");
        assert_eq!(tints.iter().map(|t| t.0).collect::<Vec<_>>(), [0.0, midpoint.clamp(0.01, 0.99), 1.0], "Classic, midpoint {midpoint}");

        let mut g = two_stops(ink, ink.tinted(0.0), GradientMethod::Perceptual);
        g.stops[0].midpoint = midpoint;
        let tints = g.ink_tints(&ink, &[]).expect("tints of the ink");
        let mixes = g.ink_mixes().expect("mixes of the stops' inks");
        assert!(tints.len() > 1 && mixes.len() > 1, "midpoint {midpoint}: {tints:?}, {mixes:?}");
        assert!(tints.windows(2).all(|w| w[0].0 < w[1].0), "midpoint {midpoint}: {tints:?}");
        assert!(mixes.windows(2).all(|w| w[0].0 < w[1].0), "midpoint {midpoint}: {mixes:?}");
    }
}

/// A Classic gradient's inks reach half and half at the midpoint sampling uses, so the spans on
/// both sides of it mix as [`Gradient::sample_keep_model`] mixes them.
#[test]
fn ink_ramps_mix_on_both_sides_of_a_midpoint_out_of_range() {
    for midpoint in FAR_MIDPOINTS {
        let mut g = two_stops(Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::cmyk(0.0, 0.0, 0.0, 1.0), GradientMethod::Classic);
        g.stops[0].midpoint = midpoint;
        let ramp = g.ink_ramp().expect("CMYK stops");
        for t in [0.005, 0.5, 0.995] {
            let [c, m, y, k, _] = ramp.at(t);
            let want = g.sample_keep_model(t).0.to_cmyk();
            assert!(apart([c, m, y, k], want) < 1e-3, "midpoint {midpoint} at {t}: {:?}, not {want:?}", [c, m, y, k]);
        }
    }
}

#[test]
fn midpoint_shifts() {
    let mut g = Gradient::default();
    g.stops[0].midpoint = 0.25;
    // At t = 0.25 we should be half way.
    assert!((g.sample(0.25).0.to_rgb()[0] - 0.5).abs() < 1e-5);
    assert_eq!(g.expanded_stops().len(), 3);
}

#[test]
fn fit_linear_horizontal() {
    let g = GradientGeom::fit(GradientKind::Linear, Rect::new(0.0, 0.0, 100.0, 50.0), 0.0);
    assert_eq!(g.start, Point::new(0.0, 25.0));
    assert_eq!(g.end, Point::new(100.0, 25.0));
    assert!((g.angle_deg()).abs() < 1e-9);
    let v = GradientGeom::fit(GradientKind::Linear, Rect::new(0.0, 0.0, 100.0, 50.0), 90.0);
    assert!((v.angle_deg() - 90.0).abs() < 1e-9);
    assert!((v.length() - 50.0).abs() < 1e-9);
}

#[test]
fn reverse_stops() {
    let mut g = Gradient::default();
    g.reverse();
    assert_eq!(g.stops[0].color.to_hex(), "#000000");
    assert_eq!(g.stops[0].offset, 0.0);
}

/// #1007: reversing mirrors off-centre midpoints with their segments, so the ramp is the same
/// the other way round.
#[test]
fn reverse_mirrors_midpoints() {
    let stop = |offset, hex, midpoint| GradientStop { midpoint, ..GradientStop::new(offset, Color::from_hex(hex).unwrap()) };
    let two = Gradient::new(GradientKind::Linear, vec![stop(0.0, "#ff0000", 0.2), stop(1.0, "#0000ff", 0.5)]);
    let three = Gradient::new(GradientKind::Linear, vec![stop(0.0, "#ff0000", 0.2), stop(0.3, "#00ff00", 0.8), stop(1.0, "#0000ff", 0.5)]);
    for g in [two, three] {
        let mut r = g.clone();
        r.reverse();
        let mids: Vec<f32> = r.stops.iter().map(|s| s.midpoint).collect();
        let want: Vec<f32> = g.stops.iter().rev().skip(1).map(|s| 1.0 - s.midpoint).chain([0.5]).collect();
        assert_eq!(mids.len(), g.stops.len(), "reversing keeps every stop");
        assert!(mids.iter().zip(&want).all(|(a, b)| (a - b).abs() < 1e-6), "{mids:?} {want:?}");
        for i in 0..=20 {
            let t = i as f32 / 20.0;
            let ((a, ao), (b, bo)) = (g.sample(t), r.sample(1.0 - t));
            let same = a.to_rgba8(1.0).iter().zip(b.to_rgba8(1.0)).all(|(x, y)| x.abs_diff(y) <= 1);
            assert!(same && (ao - bo).abs() < 1e-6, "t {t}: {a:?} vs {b:?}");
        }
        r.reverse();
        let back = r.stops.iter().zip(&g.stops).all(|(a, b)| (a.offset - b.offset).abs() < 1e-6 && (a.midpoint - b.midpoint).abs() < 1e-6);
        assert!(back, "reversed twice, it is as it was: {:?}", r.stops);
    }
}

fn close(a: Point, b: Point) -> bool {
    a.distance(b) < 1e-9
}

fn linear(start: (f64, f64), end: (f64, f64)) -> GradientGeom {
    GradientGeom { start: start.into(), end: end.into(), aspect: 1.0, focal: None }
}

#[test]
fn refit_moves_a_placement_as_the_fit_moves() {
    let (from, to) = (Rect::new(0.0, 0.0, 100.0, 100.0), Rect::new(200.0, 0.0, 500.0, 50.0));
    for kind in [GradientKind::Linear, GradientKind::Radial, GradientKind::Diamond] {
        let mut g = GradientGeom::fit(kind, from, 45.0);
        g.refit(kind, from, to);
        let fitted = GradientGeom::fit(kind, to, 45.0);
        assert!(g.start.distance(fitted.start) < 1e-6 && g.end.distance(fitted.end) < 1e-6, "{kind:?}: {g:?} {fitted:?}");
    }
    // A box without size has no length to compare with: the vector keeps its own.
    let mut g = linear((0.0, 0.0), (10.0, 0.0));
    g.refit(GradientKind::Linear, Rect::new(5.0, 0.0, 5.0, 0.0), Rect::new(20.0, 20.0, 30.0, 30.0));
    assert!(close(g.start, Point::new(20.0, 25.0)) && close(g.end, Point::new(30.0, 25.0)), "{g:?}");
}

#[test]
fn half_turns_pass_through_one_direction_in_either_order() {
    // How far apart two directions are, in degrees.
    let apart = |a: f64, b: f64| ((b - a + 180.0).rem_euclid(360.0) - 180.0).abs();
    let halfway = |from: f64, to: f64| from + GradientGeom::shorter_turn(from, to) / 2.0;
    for (from, to, through) in [
        (0.0, 180.0, 90.0),
        (0.0, -180.0, 90.0),
        (-135.0, 45.0, 135.0),
        (90.0, -90.0, 0.0),
        // Within a thousandth of a degree of a half turn, on either side of it.
        (0.0, 179.9995, 90.0),
        (0.0, -179.9995, 90.0),
        (89.9999, 269.9994, 0.0),
    ] {
        for (from, to) in [(from, to), (to, from)] {
            assert!(apart(halfway(from, to), through) < 0.01, "{from} to {to} through {}", halfway(from, to));
            assert!(apart(from + GradientGeom::shorter_turn(from, to), to) < 1e-9, "{from} to {to}");
        }
    }
    // Shorter turns are as they were, across 180 degrees too.
    for (from, to, turn) in [(10.0, 100.0, 90.0), (170.0, -170.0, 20.0), (0.0, -179.0, -179.0)] {
        assert!((GradientGeom::shorter_turn(from, to) - turn).abs() < 1e-9, "{from} to {to}");
    }
}

#[test]
fn placements_interpolate_by_middle_angle_and_length() {
    // A vector without length takes the other's direction.
    let g = linear((50.0, 0.0), (50.0, 0.0)).lerp(&linear((100.0, 0.0), (100.0, 40.0)), GradientKind::Linear, 0.5);
    assert!(close(g.start, Point::new(75.0, 0.0)) && close(g.end, Point::new(75.0, 20.0)), "{g:?}");
    // A focal point keeps its place in the extent while the vector turns.
    let focal = GradientGeom { focal: Some(Point::new(5.0, 0.0)), ..linear((0.0, 0.0), (10.0, 0.0)) };
    let turned = GradientGeom { focal: Some(Point::new(0.0, 5.0)), ..linear((0.0, 0.0), (0.0, 10.0)) };
    let g = focal.lerp(&turned, GradientKind::Radial, 0.5);
    assert!(g.focal.is_some_and(|f| f.distance(g.start.midpoint(g.end)) < 1e-6), "{g:?}");
    // Between radials that draw alike, one with a negative aspect from a file, the focal point stays.
    let round = GradientGeom { aspect: 0.5, focal: Some(Point::new(4.0, 1.0)), ..linear((0.0, 0.0), (10.0, 0.0)) };
    let negative = GradientGeom { aspect: -0.5, ..round };
    for (from, to) in [(round, negative), (negative, round)] {
        let g = from.lerp(&to, GradientKind::Radial, 0.5);
        assert!(g.aspect == 0.5 && g.focal.is_some_and(|f| close(f, Point::new(4.0, 1.0))), "{g:?}");
    }
    // Between a conic and its mirror image the sweep turns over without going flat.
    for magnitude in [1.0_f64, 0.0] {
        let original = GradientGeom { aspect: magnitude, ..linear((0.0, 0.0), (10.0, 0.0)) };
        let mirrored = GradientGeom { aspect: -magnitude, ..original };
        for (from, to) in [(original, mirrored), (mirrored, original)] {
            let aspect = |t: f64| from.lerp(&to, GradientKind::Conic, t).aspect;
            assert_eq!(aspect(0.4).to_bits(), from.aspect.to_bits());
            assert_eq!(aspect(0.5).to_bits(), to.aspect.to_bits());
            assert_eq!(aspect(0.6).to_bits(), to.aspect.to_bits());
        }
    }
    let from = GradientGeom { aspect: -0.0, ..linear((0.0, 0.0), (10.0, 0.0)) };
    let to = GradientGeom { aspect: -0.0, ..linear((0.0, 0.0), (0.0, 10.0)) };
    assert_eq!(from.lerp(&to, GradientKind::Conic, 0.5).aspect.to_bits(), (-0.0_f64).to_bits());
}

#[test]
fn colors_at_reads_the_gradient_where_each_point_is() {
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
    let bounds = Rect::new(0.0, 0.0, 100.0, 100.0);
    let points = [Point::new(75.0, 10.0), Point::new(25.0, 90.0)];
    let mut paint = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
    let reds = |p: &GradientPaint| p.colors_at(bounds, &points).map(|c| c.iter().map(|(c, _)| c.to_rgb()[0]).collect::<Vec<_>>());
    assert!(reds(&paint).is_some_and(|r| (r[0] - 0.75).abs() < 1e-4 && (r[1] - 0.25).abs() < 1e-4));
    // Repeated twice, both points are halfway through a run.
    (paint.gradient.spread, paint.gradient.repeats) = (GradientSpread::Repeat, 2);
    assert!(reds(&paint).is_some_and(|r| r.iter().all(|r| (r - 0.5).abs() < 1e-4)));
    paint.gradient.kind = GradientKind::Contour;
    assert_eq!(reds(&paint), None);
    paint.gradient = Gradient::new(GradientKind::Linear, vec![]);
    assert_eq!(reds(&paint), None);
}

#[test]
fn rotate_90_gives_vertical_vector() {
    let mut g = linear((0.0, 0.0), (100.0, 0.0));
    g.transform(Affine::rotate(std::f64::consts::FRAC_PI_2), GradientKind::Linear);
    assert!(close(g.start, Point::ZERO) && close(g.end, Point::new(0.0, 100.0)), "{g:?}");
    assert!((g.angle_deg() + 90.0).abs() < 1e-9);
}

#[test]
fn reflect_swaps_start_and_end() {
    let mut g = linear((0.0, 25.0), (100.0, 25.0));
    // Reflect across the vertical axis through x = 50.
    let flip = Affine::translate((50.0, 0.0)) * Affine::scale_non_uniform(-1.0, 1.0) * Affine::translate((-50.0, 0.0));
    g.transform(flip, GradientKind::Linear);
    assert!(close(g.start, Point::new(100.0, 25.0)) && close(g.end, Point::new(0.0, 25.0)), "{g:?}");
}

#[test]
fn non_uniform_scale_turns_a_circle_into_an_ellipse() {
    let mut g = GradientGeom { start: Point::new(10.0, 10.0), end: Point::new(20.0, 10.0), aspect: 1.0, focal: None };
    g.transform(Affine::scale_non_uniform(2.0, 1.0), GradientKind::Radial);
    assert!(close(g.start, Point::new(20.0, 10.0)) && close(g.end, Point::new(40.0, 10.0)), "{g:?}");
    assert!((g.aspect - 0.5).abs() < 1e-9);
    // A vertical vector keeps its axis: the ellipse is twice as wide as the vector is long.
    let mut v = GradientGeom { start: Point::ZERO, end: Point::new(0.0, -10.0), aspect: 1.0, focal: None };
    v.transform(Affine::scale_non_uniform(2.0, 1.0), GradientKind::Radial);
    assert!(close(v.end, Point::new(0.0, -10.0)) && (v.aspect - 2.0).abs() < 1e-9, "{v:?}");
}

/// A radial far thinner across its vector than along it, or far wider, keeps both of its radii. A
/// transform onto a line leaves none across.
#[test]
fn thin_radials_keep_both_radii_when_scaled() {
    for aspect in [1e-9, 1e9] {
        for (turn, sx, sy) in [(0.0, 2.0, 2.0), (0.0, 0.72, 0.72), (0.4, 2.0, 2.0), (0.0, 3.0, 0.5)] {
            let before = GradientGeom { start: Point::new(2.0, -8.0), end: Point::new(30.0, -8.0), aspect, focal: None };
            let mut g = before;
            let a = Affine::rotate(turn) * Affine::scale_non_uniform(sx, sy);
            g.transform(a, GradientKind::Radial);
            assert!(close(g.start, a * before.start) && close(g.end, a * before.end), "{aspect} at {turn}, {sx} x {sy}: {g:?}");
            assert!((g.aspect / (aspect * sy / sx) - 1.0).abs() < 1e-9, "{aspect} at {turn}, {sx} x {sy}: {g:?}");
        }
    }
    let mut g = linear((0.0, 0.0), (20.0, 10.1));
    g.transform(Affine::new([1.0, 3.0, 2.0, 6.0, 0.0, 0.0]), GradientKind::Radial);
    assert_eq!(g.aspect, 0.0, "{g:?}");
}

#[test]
fn a_very_narrow_radial_keeps_its_aspect() {
    let narrow = GradientGeom { start: Point::ZERO, end: Point::new(100.0, 0.0), aspect: 1e-10, focal: None };
    for a in [Affine::translate((10.0, -5.0)), Affine::scale(2.5), Affine::rotate(0.7), Affine::FLIP_X] {
        let mut g = narrow;
        g.transform(a, GradientKind::Radial);
        assert!((g.aspect / 1e-10 - 1.0).abs() < 1e-9, "{a:?}: {g:?}");
        assert!(close(g.start, a * narrow.start) && close(g.end, a * narrow.end), "{a:?}: {g:?}");
    }
    // A nearly flat map with the determinant -2^-54, whose product 1 - 2^-54 rounds to 1. The mapped
    // radii multiply to 5000 * 2^-54, and their squares add up to 25000.
    let e = 2f64.powi(-27);
    let mut g = GradientGeom { aspect: 0.5, ..narrow };
    g.transform(Affine::new([1.0 + e, 1.0, 1.0, 1.0 - e, 0.0, 0.0]), GradientKind::Radial);
    assert!((g.aspect / (2f64.powi(-54) / 5.0) - 1.0).abs() < 1e-6, "{g:?}");
    // An ellipse with no height stays flat.
    let mut flat = GradientGeom { aspect: 0.0, ..narrow };
    flat.transform(Affine::scale(2.0), GradientKind::Radial);
    assert_eq!((flat.end, flat.aspect), (Point::new(200.0, 0.0), 0.0));
}

/// The determinant of the scale is 1e-340, which an `f64` rounds to 0. The mapped radii are 1 and 0.5.
#[test]
fn a_radial_scaled_from_a_huge_length_keeps_its_aspect() {
    let mut g = GradientGeom { start: Point::ZERO, end: Point::new(1e170, 0.0), aspect: 0.5, focal: None };
    g.transform(Affine::scale(1e-170), GradientKind::Radial);
    assert!(close(g.end, Point::new(1.0, 0.0)) && (g.aspect - 0.5).abs() < 1e-9, "{g:?}");
    assert!((g.param_at(GradientKind::Radial, Point::new(0.0, 0.25)) - 0.5).abs() < 1e-9, "{g:?}");
    // Scales whose coefficients times the length are past the largest `f64`, or whose coefficients
    // are too far apart for one `f64` to hold their ratio. Both mapped radii are ordinary numbers.
    for (length, sx, sy, want) in [(1e160, 1e150, 2e-160, 5e9), (1e150, 1e180, 1e-150, 1e30)] {
        let mut g = GradientGeom { start: Point::ZERO, end: Point::new(0.0, length), aspect: 1e-300, focal: None };
        g.transform(Affine::scale_non_uniform(sx, sy), GradientKind::Radial);
        assert!(close(g.end, Point::new(0.0, length * sy)) && (g.aspect / want - 1.0).abs() < 1e-9, "{g:?}");
    }
}

/// A vector whose squared length, or whose length itself, is past the largest `f64`, and an aspect
/// near the smallest one.
#[test]
fn a_radial_near_the_limits_of_a_number_keeps_its_aspect() {
    let same = |got: f64, want: f64| (got / want - 1.0).abs() < 1e-9;
    let mut diagonal = GradientGeom { start: Point::ZERO, end: Point::new(1.3e308, 1.3e308), aspect: 0.5, focal: None };
    diagonal.transform(Affine::scale(1e-308), GradientKind::Radial);
    assert!(close(diagonal.end, Point::new(1.3, 1.3)) && same(diagonal.aspect, 0.5), "{diagonal:?}");
    for length in [1e50, 1e78, 1e100, 1e300] {
        let mut g = GradientGeom { start: Point::ZERO, end: Point::new(length, 0.0), aspect: 0.5, focal: None };
        g.transform(Affine::IDENTITY, GradientKind::Radial);
        assert!(same(g.end.x, length) && same(g.aspect, 0.5), "{length}: {g:?}");
    }
    let mut thin = GradientGeom { start: Point::ZERO, end: Point::new(1e-8, 0.0), aspect: 1e-310, focal: None };
    thin.transform(Affine::IDENTITY, GradientKind::Radial);
    assert!(same(thin.end.x, 1e-8) && same(thin.aspect, 1e-310), "{thin:?}");
    // The mapped radii are 1 and 1e-10.
    thin.transform(Affine::scale_non_uniform(1e8, 1e308), GradientKind::Radial);
    assert!(close(thin.end, Point::new(1.0, 0.0)) && same(thin.aspect, 1e-10), "{thin:?}");
}

/// An extent across the vector that is past the largest `f64`, while the vector and the aspect are not.
#[test]
fn an_extent_past_the_largest_number_keeps_the_placement() {
    let same = |got: f64, want: f64| (got / want - 1.0).abs() < 1e-9;
    for (aspect, a, end, want) in [
        (1e10, Affine::IDENTITY, 1e300, 1e10),
        (1e10, Affine::scale(1e-10), 1e290, 1e10),
        (1e300, Affine::scale_non_uniform(1.0, 1e-299), 1e300, 10.0),
    ] {
        let mut g = GradientGeom { start: Point::ZERO, end: Point::new(1e300, 0.0), aspect, focal: None };
        g.transform(a, GradientKind::Radial);
        assert!(same(g.end.x, end) && (g.end.y / end).abs() < 1e-9 && same(g.aspect, want), "{aspect} by {a:?}: {g:?}");
    }
    // A flat ellipse's axis across the vector is 0 long, however large the scale along it.
    let mut flat = GradientGeom { start: Point::ZERO, end: Point::new(1e270, 0.0), aspect: 0.0, focal: None };
    flat.transform(Affine::scale_non_uniform(1e-270, 1e270), GradientKind::Radial);
    assert!(close(flat.end, Point::new(1.0, 0.0)) && flat.aspect == 0.0, "{flat:?}");
    // A linear gradient's isolines are mapped the same way, and this scale leaves its vector as it is.
    let mut g = GradientGeom { start: Point::ZERO, end: Point::new(1e300, 0.0), aspect: 1.0, focal: None };
    g.transform(Affine::scale_non_uniform(1.0, 1e10), GradientKind::Linear);
    assert!(same(g.end.x, 1e300) && g.end.y == 0.0, "{g:?}");
}

/// The other kinds keep a vector whose squared length is past the largest `f64` too.
#[test]
fn huge_vectors_keep_their_placement_in_every_kind() {
    for kind in [GradientKind::Linear, GradientKind::Conic, GradientKind::Diamond] {
        let mut g = GradientGeom { start: Point::ZERO, end: Point::new(1e160, 0.0), aspect: 0.5, focal: None };
        g.transform(Affine::IDENTITY, kind);
        assert!((g.end.x / 1e160 - 1.0).abs() < 1e-9 && g.end.y == 0.0, "{kind:?}: {g:?}");
        assert_eq!(g.aspect, 0.5, "{kind:?}: {g:?}");
    }
    // A shear so strong that the extent across the vector leans 1e308 along it, by a mirrored map.
    for (kind, want) in [(GradientKind::Conic, -2.0), (GradientKind::Diamond, 2.0)] {
        let mut g = GradientGeom { start: Point::ZERO, end: Point::new(1.0, 0.0), aspect: 1.0, focal: None };
        g.transform(Affine::new([0.25, 0.0, 1e308, -0.5, 0.0, 0.0]), kind);
        assert_eq!((g.end, g.aspect), (Point::new(0.25, 0.0), want), "{kind:?}");
    }
    // The determinant of this mirror is -1e-340, which an `f64` rounds to 0.
    let mut flat = GradientGeom { start: Point::ZERO, end: Point::new(1e170, 0.0), aspect: 0.0, focal: None };
    flat.transform(Affine::scale_non_uniform(-1e-170, 1e-170), GradientKind::Conic);
    assert!(flat.is_mirrored() && close(flat.end, Point::new(-1.0, 0.0)), "{flat:?}");
}

/// A map whose products are past the largest `f64` and cancel, so that every mapped point is an ordinary one.
#[test]
fn products_past_the_largest_number_that_cancel_keep_the_placement() {
    let map = Affine::new([1e200, 1e-200, -1e200, 1e-200, 0.0, 0.0]);
    let (start, end) = (Point::new(1e200, 1e200), Point::new(2e200, 2e200));
    for kind in [GradientKind::Linear, GradientKind::Radial, GradientKind::Conic, GradientKind::Diamond] {
        let mut g = GradientGeom { start, end, aspect: 1e-250, focal: Some(end) };
        g.transform(map, kind);
        assert!(close(g.start, Point::new(0.0, 2.0)) && close(g.end, Point::new(0.0, 4.0)), "{kind:?}: {g:?}");
        assert!(g.focal.is_some_and(|f| close(f, Point::new(0.0, 4.0))), "{kind:?}: {g:?}");
        // The extent across the vector is mapped to 2e150, by a determinant of 2.
        let want = if kind == GradientKind::Linear { 1e-250 } else { 1e150 };
        assert!((g.aspect / want - 1.0).abs() < 1e-9, "{kind:?}: {g:?}");
    }
    // Coordinates too far apart for one power of two to hold both keep each their own.
    let (start, end) = (Point::new(1e200, 1e-200), Point::new(2e200, 1e-200));
    for kind in [GradientKind::Linear, GradientKind::Radial, GradientKind::Conic, GradientKind::Diamond] {
        let mut g = GradientGeom { start, end, aspect: 1.0, focal: None };
        g.transform(Affine::IDENTITY, kind);
        assert_eq!(g.start, start, "{kind:?}: {g:?}");
    }
}

/// An aspect that one factor of the map alone would take past the largest or below the smallest `f64`.
#[test]
fn an_aspect_near_the_limits_of_a_number_is_scaled_once() {
    // The mapped aspect is 0.96 times the smallest `f64`, which rounds to that number.
    let smallest = f64::from_bits(1);
    for kind in [GradientKind::Radial, GradientKind::Conic, GradientKind::Diamond] {
        let mut g = GradientGeom { start: Point::ZERO, end: Point::new(1.0, 1.0), aspect: smallest, focal: None };
        g.transform(Affine::scale_non_uniform(2.0, 1.5), kind);
        assert!(close(g.end, Point::new(2.0, 1.5)) && g.aspect == smallest, "{kind:?}: {g:?}");
    }
    // A flat map that shortens the vector 2^52 times. The extent across the mapped vector is 0.
    let short = 2f64.powi(-26);
    for kind in [GradientKind::Conic, GradientKind::Diamond] {
        let mut g = GradientGeom { start: Point::ZERO, end: Point::new(1e8, -1e8 + short), aspect: 1e280, focal: None };
        g.transform(Affine::new([1.0, 1.0, 1.0, 1.0, 0.0, 0.0]), kind);
        assert_eq!((g.end, g.aspect), (Point::new(short, short), 0.0), "{kind:?}");
    }
}

#[test]
fn a_radial_squashed_to_a_sliver_keeps_its_levels_and_scales_back() {
    let circle = GradientGeom { start: Point::ZERO, end: Point::new(100.0, 0.0), aspect: 1.0, focal: None };
    let level = |g: &GradientGeom, p: Point| g.param_at(GradientKind::Radial, p);
    // Across the vector the aspect gets small. Along it the vector gets short and the aspect large.
    for (sx, sy) in [(1.0, 1e-9), (1e-9, 1.0)] {
        let (squash, back) = (Affine::scale_non_uniform(sx, sy), Affine::scale_non_uniform(1.0 / sx, 1.0 / sy));
        let mut sliver = circle;
        sliver.transform(squash, GradientKind::Radial);
        let mut restored = sliver;
        restored.transform(back, GradientKind::Radial);
        for p in [Point::new(50.0, 30.0), Point::new(0.0, -80.0), Point::new(-20.0, 10.0)] {
            let (want, thin, round) = (level(&circle, p), level(&sliver, squash * p), level(&restored, p));
            assert!((thin - want).abs() < 1e-5, "{sx} x {sy} at {p:?}: {want} vs {thin} in {sliver:?}");
            assert!((round - want).abs() < 1e-5, "{sx} x {sy} at {p:?}: {want} vs {round} in {restored:?}");
        }
    }
}

/// A radial gradient is squashed by its aspect ratio, by a map with finite numbers for any ratio there is.
#[test]
fn a_radial_is_squashed_by_finite_numbers_at_any_aspect() {
    let mut geom = GradientGeom { start: Point::new(1000.0, 1000.0), end: Point::new(1100.0, 1000.0), aspect: 1.0, focal: None };
    for (aspect, across) in [(0.0, 0.001), (0.5, 0.5), (1e3, 1e3), (1e9, 1e4), (f64::MAX, 1e4)] {
        geom.aspect = aspect;
        let squash = geom.radial_squash();
        assert!(squash.is_finite() && squash.inverse().is_finite(), "{aspect}: {squash:?}");
        for (from, to) in [(Vec2::new(100.0, 0.0), Vec2::new(100.0, 0.0)), (Vec2::new(0.0, 1.0), Vec2::new(0.0, across))] {
            let off = squash * (geom.start + from) - (geom.start + to);
            assert!(off.hypot() <= 1e-9 * to.hypot().max(1.0), "{aspect}: {from:?} is off by {off:?}");
        }
    }
}

/// A radial gradient that a transform stretched across its vector is drawn with one aspect ratio, which its squash can
/// have: the squashed circle has the same levels as the points do, and the focal point keeps its place in the ellipse. In
/// single precision, as in a PDF file, the squash at an angle still has the area of its ellipse.
#[test]
fn a_radial_is_drawn_with_one_aspect_by_its_squash_and_by_point() {
    let radial = GradientKind::Radial;
    let end = Point::new(70.0, 40.0);
    let turn = Affine::rotate(end.to_vec2().atan2());
    for focal in [None, Some(Point::new(30.0, -20.0))] {
        let circle = GradientGeom { start: Point::ZERO, end, aspect: 1.0, focal };
        let place = |g: &GradientGeom| g.unit_frame().unwrap().inverse() * g.focal_point();
        for (stretch, held) in [(1e-7, 1e-3), (1e-4, 1e-3), (0.5, 0.5), (1e3, 1e3), (1e7, 1e4)] {
            let case = format!("{focal:?}, stretched {stretch} times");
            let mut placed = circle;
            placed.transform(turn * Affine::scale_non_uniform(1.0, stretch) * turn.inverse(), radial);
            assert!((placed.aspect / stretch - 1.0).abs() < 1e-6, "{case}: {placed:?}");
            let drawn = placed.drawn_as(radial);
            assert!((drawn.aspect / held - 1.0).abs() < 1e-6, "{case}: {drawn:?}");
            assert!(place(&drawn).distance(place(&circle)) < 1e-6, "{case}: {drawn:?}");

            // Level `t` is the circle scaled `t` times about the focal point.
            let squash = drawn.radial_squash();
            let (from, radius) = (squash.inverse() * drawn.focal_point(), drawn.length());
            for (angle, t) in [(0.0, 1.0), (0.8, 0.5), (2.0, 1.0), (4.0, 0.25)] {
                let on_level = from.lerp(drawn.start, t) + Vec2::from_angle(angle) * (radius * t);
                let got = drawn.param_at(radial, squash * on_level);
                assert!((got - t).abs() < 1e-5, "{case}: {got} instead of {t} at {angle}");
            }
            let [a, b, c, d, ..] = squash.as_coeffs().map(|n| f64::from(n as f32));
            let area = a * d - b * c;
            assert!((area / held - 1.0).abs() < 0.01, "{case}: {area} in single precision instead of {held}");
        }
    }
    // The focal point of a flat ellipse, and of one whose area is past the largest number, is drawn on the vector.
    for (aspect, held) in [(0.0, 1e-3), (1e306, 1e4)] {
        let placed = GradientGeom { start: Point::ZERO, end: Point::new(100.0, 0.0), aspect, focal: Some(Point::new(25.0, 0.0)) };
        let drawn = placed.drawn_as(radial);
        assert_eq!(drawn.aspect, held);
        assert!(drawn.focal.is_some_and(|focal| focal.distance(Point::new(25.0, 0.0)) < 1e-9), "{aspect}: {drawn:?}");
    }
}

/// A radial gradient with an aspect ratio past those it is drawn with keeps that ratio when it is fixed to its box,
/// and in the shape it takes to other art.
#[test]
fn a_radial_keeps_an_aspect_past_those_it_is_drawn_with() {
    let bounds = Rect::new(0.0, 0.0, 100.0, 100.0);
    let shape = GradientGeom { start: Point::ZERO, end: Point::new(1.0, 0.0), aspect: 20_000.0, focal: None };
    let mut paint = GradientPaint { shape: Some(shape), ..GradientPaint::new(Gradient { kind: GradientKind::Radial, ..Gradient::default() }) };
    assert_eq!(paint.resolve(bounds).aspect, 10_000.0);
    paint.pin(bounds);
    assert_eq!(paint.geom.map(|geom| geom.aspect), Some(20_000.0));
    assert_eq!(paint.own_shape().map(|shape| shape.aspect), Some(20_000.0));
    assert_eq!(paint.resolve(bounds).aspect, 10_000.0);
}

#[test]
fn samples_follow_shear_and_rotation() {
    let shear = Affine::new([1.0, 0.3, 0.7, 1.2, 15.0, -4.0]) * Affine::rotate(0.4);
    for kind in [GradientKind::Linear, GradientKind::Radial] {
        let g = GradientGeom { start: Point::new(30.0, 40.0), end: Point::new(80.0, 55.0), aspect: 0.6, focal: None };
        let mut m = g;
        m.transform(shear, kind);
        for p in [Point::new(30.0, 40.0), Point::new(55.0, 70.0), Point::new(90.0, 10.0), Point::new(-20.0, 48.0)] {
            let (a, b) = (g.param_at(kind, p), m.param_at(kind, shear * p));
            assert!((a - b).abs() < 1e-9, "{kind:?} at {p:?}: {a} vs {b}");
        }
    }
}

#[test]
fn radial_fit_uses_the_angle_and_param_honours_aspect() {
    let b = Rect::new(0.0, 0.0, 100.0, 60.0);
    let g = GradientGeom::fit(GradientKind::Radial, b, 90.0);
    assert!(close(g.start, Point::new(50.0, 30.0)) && close(g.end, Point::new(50.0, -20.0)), "end above the centre: {g:?}");
    let e = GradientGeom { start: Point::ZERO, end: Point::new(10.0, 0.0), aspect: 0.5, focal: None };
    assert!((e.param_at(GradientKind::Radial, Point::new(0.0, 5.0)) - 1.0).abs() < 1e-12);
    assert!((e.param_at(GradientKind::Radial, Point::new(5.0, 0.0)) - 0.5).abs() < 1e-12);
    assert!((e.param_at(GradientKind::Linear, Point::new(5.0, 7.0)) - 0.5).abs() < 1e-12);
}

fn g3() -> Gradient {
    let mut g = Gradient::default();
    g.stops.insert(1, GradientStop::new(0.5, Color::rgb(1.0, 0.0, 0.0)));
    g
}

#[test]
fn insert_samples_color_and_sorts() {
    let g = Gradient::default();
    let (stops, i) = insert_stop(&g, 0.25, None, false);
    assert_eq!(stops.len(), 3);
    assert_eq!(i, 1);
    let r = stops[1].color.to_rgb()[0];
    assert!((r - 0.75).abs() < 1e-4, "sampled {r}");
    let (stops, i) = insert_stop(&g, 2.0, None, false);
    assert_eq!(i, 2);
    assert_eq!(stops[2].offset, 1.0);
}

#[test]
fn insert_samples_the_shown_gradient_and_keeps_the_stored_stops() {
    let g = Gradient::default();
    let mut shown = Gradient::new(
        GradientKind::Linear,
        vec![GradientStop::new(0.0, Color::cmyk(1.0, 0.0, 0.0, 0.0)), GradientStop::new(1.0, Color::cmyk(0.0, 1.0, 0.0, 0.0))],
    );
    shown.stops[0].opacity = 0.2;
    shown.stops[1].opacity = 0.8;
    let at = 0.25;
    let (color, opacity) = shown.sample_keep_model(at);
    assert_ne!((color, opacity), g.sample(at));

    let (stops, i) = insert_stop(&g, at, Some(&shown), true);

    assert_eq!(i, 1);
    assert_eq!(stops, vec![g.stops[0].clone(), GradientStop { opacity, ..GradientStop::new(at, color) }, g.stops[1].clone()]);
}

#[test]
fn remove_keeps_two() {
    let g = g3();
    let v = remove_stop(&g.stops, 1).unwrap();
    assert_eq!(v.len(), 2);
    assert!(remove_stop(&v, 0).is_none());
    assert!(remove_stop(&g.stops, 9).is_none());
}

#[test]
fn move_reorders_and_tracks_index() {
    let g = g3();
    let (v, i) = move_stop(&g.stops, 0, 0.8);
    assert_eq!(v.len(), g.stops.len(), "moving keeps every stop");
    assert_eq!(i, 1);
    assert_eq!(v[1].color.to_hex(), "#ffffff");
    assert!(v.windows(2).all(|w| w[0].offset <= w[1].offset));
    let (v, i) = move_stop(&g.stops, 1, -3.0);
    // Clamped to 0 and placed after the existing stop at 0.
    assert_eq!((i, v[i].offset, v[i].color.to_hex()), (1, 0.0, "#ff0000".to_string()));
}

/// A stop moved to a neighbor's offset stays on the side it came from, and past the neighbor it changes places.
#[test]
fn a_stop_moved_onto_its_neighbor_keeps_its_side() {
    let stops = g3().stops;
    let end = stops[2].offset;
    let (v, i) = move_stop(&stops, 1, end);
    assert_eq!((i, v[1].color, v[1].offset), (1, stops[1].color, end), "moved up onto the last stop");
    let (v, i) = move_stop(&stops, 2, stops[1].offset);
    assert_eq!((i, v[2].color, v[2].offset), (2, stops[2].color, stops[1].offset), "moved down onto the middle stop");
    let (v, i) = move_stop(&v, 1, v[1].offset);
    assert_eq!((i, v[1].color), (1, stops[1].color), "a stop that stays keeps its place among stops at its offset");
    let (v, i) = move_stop(&stops, 2, stops[1].offset / 2.0);
    assert_eq!((i, v[1].color), (1, stops[2].color), "moved past the middle stop");
}

#[test]
fn duplicate_copies_the_stop_to_a_new_offset() {
    let g = g3();
    let (v, i) = duplicate_stop(&g.stops, 1, 0.9);
    assert_eq!((v.len(), i, v[i].offset, v[i].color.to_hex()), (4, 2, 0.9, "#ff0000".to_string()));
    assert_eq!(v[1], g.stops[1], "the original stays");
    assert_eq!(duplicate_stop(&g.stops, 7, 0.5).0, g.stops);
}

#[test]
fn midpoint_math() {
    let g = g3();
    assert_eq!(midpoint_pos(&g.stops, 0), Some(0.25));
    assert_eq!(midpoint_pos(&g.stops, 2), None);
    let m = midpoint_from_pos(&g.stops, 1, 0.6).unwrap();
    assert!((m - 0.2).abs() < 1e-5);
    assert_eq!(midpoint_from_pos(&g.stops, 1, 0.51).unwrap(), 0.13);
}

#[test]
fn rebase_keeps_relative_positions() {
    let mut g = GradientGeom { start: Point::new(110.0, 150.0), end: Point::new(190.0, 120.0), aspect: 0.5, focal: None };
    g.rebase(Rect::new(100.0, 100.0, 200.0, 200.0), Rect::new(500.0, 0.0, 700.0, 50.0));
    assert!(close(g.start, Point::new(520.0, 25.0)) && close(g.end, Point::new(680.0, 10.0)) && g.aspect == 0.5, "{g:?}");
    // A box without height (a horizontal line) keeps the offset from its centre line.
    let mut h = GradientGeom { start: Point::new(0.0, 12.0), end: Point::new(10.0, 10.0), aspect: 1.0, focal: None };
    h.rebase(Rect::new(0.0, 10.0, 10.0, 10.0), Rect::new(0.0, 0.0, 20.0, 40.0));
    assert!(close(h.start, Point::new(0.0, 22.0)) && close(h.end, Point::new(20.0, 20.0)), "{h:?}");
    // Unplaced paints have nothing to move.
    let mut p = GradientPaint::new(Gradient::default());
    p.rebase(Rect::new(0.0, 0.0, 1.0, 1.0), Rect::new(5.0, 5.0, 9.0, 9.0));
    assert_eq!(p.geom, None);
}

#[test]
fn pin_fixes_the_fit_once() {
    let mut p = GradientPaint::new(Gradient::default());
    p.angle = 90.0;
    let b = Rect::new(0.0, 0.0, 100.0, 50.0);
    p.pin(b);
    assert_eq!(p.geom, Some(GradientGeom::fit(GradientKind::Linear, b, 90.0)));
    p.pin(Rect::new(0.0, 0.0, 1.0, 1.0));
    assert_eq!(p.geom, Some(GradientGeom::fit(GradientKind::Linear, b, 90.0)));
}

/// A 100 pt circle at (200, 200) with its focal point 40 pt left of the centre.
fn off_centre() -> GradientGeom {
    let mut g = GradientGeom { start: Point::new(200.0, 200.0), end: Point::new(300.0, 200.0), aspect: 1.0, focal: None };
    g.set_focal(Some(Point::new(160.0, 200.0)));
    g
}

#[test]
fn focal_round_trips_through_serde_and_defaults_to_none() {
    let g = off_centre();
    let s = serde_json::to_string(&g).unwrap();
    assert!(s.contains("\"focal\""), "{s}");
    assert_eq!(serde_json::from_str::<GradientGeom>(&s).unwrap(), g);
    // Placements saved before focal points existed load centred, and centred ones write none.
    let old: GradientGeom = serde_json::from_str(r#"{"start":{"x":0.0,"y":0.0},"end":{"x":1.0,"y":0.0}}"#).unwrap();
    assert_eq!((old.focal, old.aspect), (None, 1.0));
    assert!(!serde_json::to_string(&old).unwrap().contains("focal"));
}

#[test]
fn focal_follows_transforms_and_rebases() {
    let mut g = off_centre();
    let a = Affine::translate((10.0, -5.0)) * Affine::rotate(0.7) * Affine::scale_non_uniform(2.0, 0.5);
    let f = a * g.focal.unwrap();
    g.transform(a, GradientKind::Radial);
    assert!(close(g.focal.unwrap(), f), "{g:?}");
    // Still at the same parameter: the first stop.
    assert!(g.param_at(GradientKind::Radial, f).abs() < 1e-9);
    let mut h = off_centre();
    h.rebase(Rect::new(100.0, 100.0, 300.0, 300.0), Rect::new(0.0, 0.0, 100.0, 100.0));
    assert!(close(h.focal.unwrap(), Point::new(30.0, 50.0)) && close(h.start, Point::new(50.0, 50.0)), "{h:?}");
}

#[test]
fn param_runs_from_the_focal_point_to_the_ellipse() {
    let g = off_centre();
    let t = |x: f64, y: f64| g.param_at(GradientKind::Radial, Point::new(x, y));
    assert!(t(160.0, 200.0).abs() < 1e-9);
    // The extent circle is the last stop all round.
    for a in [0.0f64, 1.0, 2.5, 4.0] {
        let p = Point::new(200.0 + 100.0 * a.cos(), 200.0 + 100.0 * a.sin());
        assert!((g.param_at(GradientKind::Radial, p) - 1.0).abs() < 1e-9, "{a}");
    }
    // The centre lies on the level-2/7 circle: centred 2/7 of the way back to the focal point
    // (0.4 of the radius off), with a radius of 2/7.
    assert!((t(200.0, 200.0) - 2.0 / 7.0).abs() < 1e-9, "{}", t(200.0, 200.0));
    assert!(t(180.0, 200.0) < t(220.0, 200.0), "nearer the focal side is earlier");
    assert_eq!(GradientGeom { focal: None, ..g }.param_at(GradientKind::Radial, Point::new(250.0, 200.0)), 0.5);
}

#[test]
fn focal_is_kept_inside_the_ellipse_and_follows_its_reshaping() {
    let mut g = off_centre();
    g.set_focal(Some(Point::new(500.0, 200.0)));
    assert!(close(g.focal.unwrap(), Point::new(299.0, 200.0)), "pulled inside: {g:?}");
    g.set_focal(Some(Point::new(200.0, 200.0)));
    assert_eq!(g.focal, None, "on the centre: centred");
    // A new vector and aspect keep it in its place in the ellipse.
    let before = off_centre();
    let mut h = GradientGeom { start: Point::new(0.0, 0.0), end: Point::new(0.0, 50.0), aspect: 0.5, focal: None };
    h.keep_focal_from(&before);
    assert!(close(h.focal.unwrap(), Point::new(0.0, -20.0)), "{h:?}");
}

#[test]
fn pixels_sample_the_ramp_at_each_cell_centre() {
    // White → black left to right over a 10 × 2 box, a midpoint at 30% and a half-opaque end.
    let mut g = GradientPaint::new(Gradient::default());
    g.gradient.stops[0].midpoint = 0.3;
    g.gradient.stops[1].opacity = 0.5;
    let b = Rect::new(0.0, 0.0, 10.0, 2.0);
    let px: Vec<[u8; 4]> = g.pixels(b, b, 10, 2, true, &Color::to_rgb).collect();
    assert_eq!(px.len(), 20);
    let ramp = Ramp::new(&g.gradient, &Color::to_rgb);
    for (i, p) in px.iter().take(10).enumerate() {
        let c = ramp.at((i as f32 + 0.5) / 10.0).map(|v| (v * 255.0).round() as u8);
        assert_eq!(*p, c, "pixel {i}");
    }
    assert_eq!(px[3], px[13], "rows alike");
    // The midpoint stop: grey at 30%; padded past the ends.
    assert!((ramp.at(0.3)[0] - 0.5).abs() < 0.02, "{:?}", ramp.at(0.3));
    assert_eq!(ramp.at(-1.0), [1.0, 1.0, 1.0, 1.0]);
    assert_eq!(ramp.at(2.0), [0.0, 0.0, 0.0, 0.5]);
    assert_eq!(ramp.at(f32::NAN), [1.0, 1.0, 1.0, 1.0]);
}

fn blue_yellow(method: GradientMethod) -> Gradient {
    let mut g = Gradient::new(
        GradientKind::Linear,
        vec![GradientStop::new(0.0, Color::rgb(0.0, 0.0, 1.0)), GradientStop::new(1.0, Color::rgb(1.0, 1.0, 0.0))],
    );
    g.method = method;
    g
}

/// Illustrator 30's Perceptual method mixes colours in a perceptually even way
/// (https://helpx.adobe.com/illustrator/desktop/paint-and-fill/create-and-edit-gradients/control-perceptual-interpolation-in-gradients.html).
/// Here that is OKLab: blue → yellow passes through a light blue-grey, not the flat mid grey
/// a display RGB mix gives, and its lightness climbs evenly.
#[test]
fn perceptual_blue_to_yellow_is_not_the_grey_rgb_mix() {
    let classic = blue_yellow(GradientMethod::Classic).sample(0.5).0.to_rgb();
    assert!(classic.iter().all(|v| (v - 0.5).abs() < 1e-5), "classic: the RGB mix {classic:?}");
    let p = blue_yellow(GradientMethod::Perceptual);
    let [r, g, b] = p.sample(0.5).0.to_rgb();
    assert!(b > r + 0.1 && b > g + 0.05, "a blue-grey, not grey: {:?}", [r, g, b]);
    assert!(r + g + b > 1.5 + 0.2, "lighter than the RGB mix: {:?}", [r, g, b]);
    let lightness = |t: f32| crate::libraries::to_oklab(&p.sample(t).0)[0];
    let steps: Vec<f64> = (0..4).map(|k| lightness((k + 1) as f32 / 4.0) - lightness(k as f32 / 4.0)).collect();
    assert!(steps.iter().all(|d| (d - steps[0]).abs() < 1e-3), "even lightness steps: {steps:?}");
    // Ends and opacity as before.
    assert_eq!(p.sample(0.0).0.to_hex(), "#0000ff");
    assert_eq!(p.sample(1.0).0.to_hex(), "#ffff00");
}

/// Renderers mix linearly between stops: a Perceptual segment becomes stops on the perceptual
/// curve (the midpoint diamond among them), more where it bends, close enough that the linear
/// ramp between them stays within half a colour level of the curve; a segment that hardly
/// bends needs few.
#[test]
fn perceptual_segments_expand_into_stops_on_the_curve() {
    let pairs = [
        (Color::rgb(0.0, 0.0, 1.0), Color::rgb(1.0, 1.0, 0.0)),
        (Color::BLACK, Color::rgb(1.0, 0.0, 0.0)),
        (Color::rgb(0.0, 1.0, 0.0), Color::rgb(1.0, 0.0, 1.0)),
        (Color::cmyk(0.0, 0.0, 0.0, 1.0), Color::WHITE),
    ];
    for (a, b) in pairs {
        let mut p = Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, a), GradientStop::new(1.0, b)]);
        p.method = GradientMethod::Perceptual;
        p.stops[0].midpoint = 0.3;
        p.stops[1].opacity = 0.5;
        let ex: Vec<_> = p.expanded().collect();
        assert!((3..=100).contains(&ex.len()), "{a:?} → {b:?}: {} stops", ex.len());
        assert!(ex.windows(2).all(|w| w[0].0 < w[1].0), "in order");
        assert_eq!(ex.iter().filter(|s| s.3.is_some()).count(), 1, "one stop stands for the midpoint");
        assert!(ex.iter().any(|s| s.3 == Some(0.3) && (s.0 - 0.3).abs() < 1e-6));
        let ramp = Ramp::new(&p, &Color::to_rgb);
        for k in 0..=2000 {
            let t = k as f32 / 2000.0;
            let (c, o) = p.sample(t);
            let [r, g, b] = c.to_rgb();
            let off = [r, g, b, o].iter().zip(ramp.at(t)).map(|(x, y)| (x - y).abs()).fold(0.0, f32::max);
            assert!(off < 0.5 / 255.0, "{a:?} → {b:?} at {t}: {off}");
        }
    }
    let mut flat = Gradient::new(
        GradientKind::Linear,
        vec![GradientStop::new(0.0, Color::rgb(0.2, 0.4, 0.6)), GradientStop::new(1.0, Color::rgb(0.25, 0.45, 0.6))],
    );
    flat.method = GradientMethod::Perceptual;
    assert_eq!(flat.expanded().count(), 3, "the ends and the midpoint");
}

/// Classic gradients expand as they always did: their stops, and a stop at each off-centre
/// midpoint, sampled in display RGB (so the renderer draws the same pixels as before).
#[test]
fn classic_gradients_expand_as_before() {
    let mut g = Gradient::new(
        GradientKind::Linear,
        vec![
            GradientStop { midpoint: 0.2, ..GradientStop::new(0.0, Color::rgb(0.0, 0.0, 1.0)) },
            GradientStop { opacity: 0.4, ..GradientStop::new(0.45, Color::cmyk(0.1, 0.8, 0.0, 0.2)) },
            GradientStop { midpoint: 0.87, ..GradientStop::new(0.6, Color::rgb(1.0, 1.0, 0.0)) },
            GradientStop::new(1.0, Color::gray(0.3)),
        ],
    );
    // The expansion gradients had before they had a method.
    let before: Vec<_> = g
        .stops
        .iter()
        .enumerate()
        .flat_map(|(i, s)| {
            let mid = g.stops.get(i + 1).filter(|_| (s.midpoint - 0.5).abs() > 1e-3).map(|n| {
                let t = s.offset + (n.offset - s.offset) * s.midpoint;
                let (c, o) = g.sample_with(t, Color::lerp);
                (t, c, o, Some(s.midpoint))
            });
            std::iter::once((s.offset, s.color, s.opacity, None)).chain(mid)
        })
        .collect();
    assert_eq!(g.expanded().collect::<Vec<_>>(), before);
    assert_eq!(before.len(), 6);
    assert_eq!(g.sample(0.3), g.sample_with(0.3, Color::lerp));
    assert_eq!(g.sample_keep_model(0.5), g.sample_with(0.5, Color::lerp_keep_model));
    g.method = GradientMethod::Perceptual;
    assert_eq!(g.sample_keep_model(0.5), g.sample(0.5), "perceptual: one mix");
}

/// The method is written only when Perceptual, so files from before it (and Classic
/// gradients) read as Classic and new Classic files stay as they were.
#[test]
fn method_is_saved_only_when_perceptual() {
    let classic = serde_json::to_value(Gradient::default()).unwrap();
    assert!(classic.get("method").is_none(), "{classic}");
    let old: Gradient = serde_json::from_value(serde_json::json!({"kind": "Linear", "stops": []})).unwrap();
    assert_eq!(old.method, GradientMethod::Classic);
    let p = blue_yellow(GradientMethod::Perceptual);
    let v = serde_json::to_value(&p).unwrap();
    assert_eq!(v["method"], "Perceptual");
    assert_eq!(serde_json::from_value::<Gradient>(v).unwrap(), p);
    assert_eq!(GradientMethod::parse("perceptual"), Some(GradientMethod::Perceptual));
    assert_eq!(GradientMethod::parse("CLASSIC"), Some(GradientMethod::Classic));
    assert_eq!(GradientMethod::parse("smooth"), None);
}

/// SVG and PDF can't mix colours perceptually: a Perceptual gradient is drawn as pixels there,
/// as Illustrator rasterises perceptual gradients saved as PDF or SVG, as a fill or a stroke,
/// dithered or not.
#[test]
fn perceptual_gradients_draw_as_pixels() {
    for fill in [true, false] {
        assert!(!GradientPaint::new(blue_yellow(GradientMethod::Classic)).draws_as_pixels(fill));
        assert!(GradientPaint::new(blue_yellow(GradientMethod::Perceptual)).draws_as_pixels(fill));
        let mut radial = blue_yellow(GradientMethod::Perceptual);
        radial.kind = GradientKind::Radial;
        radial.dither = true;
        assert!(GradientPaint::new(radial).draws_as_pixels(fill));
    }
}

fn two_stops(a: Color, b: Color, method: GradientMethod) -> Gradient {
    let mut g = Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, a), GradientStop::new(1.0, b)]);
    g.method = method;
    g
}

/// The hue methods mix around the hue wheel in one direction: Hue Counterclockwise raises the
/// hue angle from each stop to the next and Hue Clockwise lowers it, by the fixed-direction rules
/// of <https://www.w3.org/TR/css-color-4/#hue-interpolation> (the angles below are that
/// section's own examples), with saturation and brightness changing evenly.
#[test]
fn hue_methods_turn_one_way_around_the_wheel() {
    let (red, blue) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
    let rising = two_stops(red, blue, GradientMethod::HueCounterclockwise);
    assert_eq!(rising.sample(0.0).0.to_hex(), "#ff0000");
    assert_eq!(rising.sample(0.25).0.to_hex(), "#ffff00", "60°");
    assert_eq!(rising.sample(0.5).0.to_hex(), "#00ff00", "120°");
    assert_eq!(rising.sample(1.0).0.to_hex(), "#0000ff");
    let falling = two_stops(red, blue, GradientMethod::HueClockwise);
    assert_eq!(falling.sample(0.0).0.to_hex(), "#ff0000");
    assert_eq!(falling.sample(0.5).0.to_hex(), "#ff00ff", "300°");
    assert_eq!(falling.sample(1.0).0.to_hex(), "#0000ff");
    assert_eq!(two_stops(red, blue, GradientMethod::Classic).sample(0.5).0.to_rgb(), [0.5, 0.0, 0.5], "classic: the RGB mix");
    // 30° to 190° and to 230°: halfway is 110° and 130° rising, 290° and 310° falling.
    for (to, up, down) in [(190.0, 110.0, 290.0), (230.0, 130.0, 310.0)] {
        let (a, b) = (Color::from_hsb(30.0, 0.5, 0.8), Color::from_hsb(to, 0.9, 0.4));
        for (method, want) in [(GradientMethod::HueCounterclockwise, up), (GradientMethod::HueClockwise, down)] {
            let [h, s, v] = method.mix(&a, &b, 0.5).to_hsb();
            assert!((h - want).abs() < 0.05, "{method:?} to {to}: hue {h}, not {want}");
            assert!((s - 0.7).abs() < 1e-3 && (v - 0.6).abs() < 1e-3, "{method:?}: saturation {s}, brightness {v}");
        }
    }
    // The other way round, each method takes the arc the other took.
    let back = two_stops(blue, red, GradientMethod::HueClockwise);
    assert_eq!(back.sample(0.5).0.to_hex(), "#00ff00");
    // A position that is not a number gives the first color.
    assert_eq!(hue_mix(&red, &blue, f32::NAN, true).to_hex(), "#ff0000");
}

/// Every channel of two display colors within half a color level.
fn same_display(a: [f32; 3], b: [f32; 3]) -> bool {
    a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.5 / 255.0)
}

/// Under a working RGB space other than sRGB, a gradient shows the mix of its stops' display
/// colors: what the same two display colors give with sRGB as the working space. The stops on its
/// curve follow that mix without many more of them, and the span meets its end stop's own color.
#[test]
fn gradients_show_the_display_mix_under_a_wide_working_space() {
    let (a, b) = (Color::rgb(0.6, 0.3, 0.2), Color::rgb(0.3, 0.4, 0.7));
    let shown = in_prophoto(|| [a, b].map(|c| c.to_rgb()));
    assert!(!same_display(shown[0], a.to_rgb()), "the working space changes how the stops show");
    let [p, q] = shown.map(|[r, g, b]| Color::rgb(r, g, b));
    for method in [GradientMethod::Classic, GradientMethod::Perceptual, GradientMethod::HueClockwise, GradientMethod::HueCounterclockwise] {
        let (mut g, mut srgb) = (two_stops(a, b, method), two_stops(p, q, method));
        // Off center, so a Classic curve has a mixed stop too.
        (g.stops[0].midpoint, srgb.stops[0].midpoint) = (0.3, 0.3);
        for t in [0.2, 0.5, 0.8] {
            let want = srgb.sample(t).0.to_rgb();
            let [scan, prepared, kept] = in_prophoto(|| [g.sample(t), g.sampler()(t), g.sample_keep_model(t)].map(|(color, _)| color.to_rgb()));
            assert!(
                [scan, prepared, kept].iter().all(|got| same_display(*got, want)),
                "{method:?} at {t}: {scan:?} {prepared:?} {kept:?}, not {want:?}"
            );
        }
        let end = in_prophoto(|| g.sample(1.0).0.to_rgb());
        assert!(same_display(end, shown[1]), "{method:?} ends at {end:?}, not {:?}", shown[1]);
        // Renderers mix linearly between the curve's stops.
        let (count, ramp) = in_prophoto(|| (g.expanded_stops().len(), Ramp::new(&g, &Color::to_rgb)));
        assert!(count <= 2 * srgb.expanded_stops().len(), "{method:?}: {count} stops");
        for t in [0.1, 0.35, 0.65, 0.9] {
            let ([r, g, b, _], want) = (ramp.at(t), srgb.sample(t).0.to_rgb());
            let off = [r, g, b].iter().zip(want).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
            assert!(off < 1.0 / 255.0, "{method:?}: the curve strays {off} at {t}");
        }
    }
}

/// A Perceptual gradient between two CMYK stops mixes their inks at the same weights whatever the
/// working RGB space is.
#[test]
fn ink_mixes_do_not_depend_on_the_working_rgb_space() {
    use crate::cms::{self, Cms, ColorSettings, DEVICE_CMYK, with_active};

    let g = two_stops(Color::cmyk(0.1, 0.8, 0.7, 0.1), Color::cmyk(0.1, 0.0, 0.3, 0.0), GradientMethod::Perceptual);
    let (srgb, wide) = (g.ink_mixes().unwrap(), in_prophoto(|| g.ink_mixes()).unwrap());
    // The curve is halved at the same offsets, though rounding can add or leave out one.
    let pairs: Vec<_> = wide.iter().filter_map(|w| Some((w, srgb.iter().find(|s| s.0 == w.0)?))).collect();
    assert!(pairs.iter().filter(|(w, _)| w.2 > 0.0).count() >= 3, "{wide:?} and {srgb:?}");
    for (w, s) in pairs {
        assert!((w.2 - s.2).abs() < 0.01, "at {}: {} of the second stop's inks, not {}", w.0, w.2, s.2);
    }

    // Device CMYK gives saturated green shades outside the narrow RGB gamut.
    let g = two_stops(Color::cmyk(1.0, 0.0, 1.0, 0.7), Color::cmyk(1.0, 0.0, 1.0, 0.0), GradientMethod::Perceptual);
    let settings = ColorSettings { cmyk: DEVICE_CMYK.into(), ..Default::default() };
    let srgb = with_active(std::sync::Arc::new(Cms::new(&settings).unwrap()), || g.ink_mixes()).unwrap();
    let narrow = cms::register_icc(&crate::tests::narrow_rgb_icc(), Some("Ink Mix Narrow RGB".into())).unwrap().name;
    let settings = ColorSettings { rgb: narrow.clone(), ..settings };
    let mixed = with_active(std::sync::Arc::new(Cms::new(&settings).unwrap()), || g.ink_mixes()).unwrap();
    assert!(cms::unregister_icc(&narrow));
    // The midpoint is present even when the curve is halved at different offsets.
    let midpoint = |mixes: &[(f32, usize, f32, f32)]| mixes.iter().find(|m| m.0 == 0.5).unwrap().2;
    assert!((midpoint(&mixed) - midpoint(&srgb)).abs() < 1e-4, "{mixed:?} and {srgb:?}");
}

/// Stops of different models mix to a color that shows as the mix of what they show.
#[test]
fn stops_of_different_models_show_the_display_mix_under_a_wide_working_space() {
    let g = two_stops(Color::cmyk(0.1, 0.7, 0.2, 0.1), Color::rgb(0.3, 0.6, 0.4), GradientMethod::Classic);
    let (from, to, half) = in_prophoto(|| (g.stops[0].color.to_rgb(), g.stops[1].color.to_rgb(), g.sample_keep_model(0.5).0.to_rgb()));
    let want = std::array::from_fn(|k| (from[k] + to[k]) / 2.0);
    assert!(same_display(half, want), "{half:?}, not {want:?}");
}

/// A color without a hue does not turn the wheel: a gray takes the hue of the stop it mixes
/// with, black its saturation too, two grays mix as grays, and two stops of one hue keep that
/// hue, whichever way the method turns.
#[test]
fn hue_methods_keep_the_hue_where_a_stop_has_none() {
    let red = Color::rgb(1.0, 0.0, 0.0);
    let close = |c: Color, want: [f32; 3], what: &str| {
        let got = c.to_rgb();
        assert!(got.iter().zip(want).all(|(g, w)| (g - w).abs() < 1e-3), "{what}: {got:?}, not {want:?}");
    };
    let green = Color::rgb(0.0, 1.0, 0.0);
    for method in [GradientMethod::HueClockwise, GradientMethod::HueCounterclockwise] {
        close(method.mix(&Color::WHITE, &green, 0.5), [0.5, 1.0, 0.5], "white to green: a light green");
        close(method.mix(&green, &Color::WHITE, 0.5), [0.5, 1.0, 0.5], "green to white: a light green");
        close(method.mix(&Color::rgb(0.5, 0.5, 0.5), &green, 0.5), [0.375, 0.75, 0.375], "gray to green");
        close(method.mix(&Color::BLACK, &green, 0.5), [0.0, 0.5, 0.0], "black to green: a dark green, not a gray green");
        close(method.mix(&green, &Color::BLACK, 0.25), [0.0, 0.75, 0.0], "green to black");
        close(method.mix(&Color::BLACK, &Color::WHITE, 0.5), [0.5, 0.5, 0.5], "black to white: gray");
        close(method.mix(&Color::BLACK, &Color::BLACK, 0.5), [0.0, 0.0, 0.0], "black to black");
        let dark = Color::rgb(0.5, 0.0, 0.0);
        close(method.mix(&red, &dark, 0.5), [0.75, 0.0, 0.0], "one hue: a red between the two");
        close(method.mix(&red, &red, 0.5), [1.0, 0.0, 0.0], "one color stays");
        // One hue with saturation and brightness both changing: the hue stays, and the color is
        // the even mix of saturation and brightness, which is not Classic's RGB mix.
        let pink = Color::rgb(1.0, 0.8, 0.8);
        close(method.mix(&dark, &pink, 0.5), [0.75, 0.3, 0.3], "dark red to pink");
        assert!((Color::lerp(&dark, &pink, 0.5).to_rgb()[1] - 0.4).abs() < 1e-3, "classic differs");
        // A color whose RGB numbers are under half a color level apart has no hue of its own: a
        // near gray leaning blue takes green's hue rather than turning from blue.
        let near_gray = Color::rgb(0.5, 0.5, 0.5 + 0.3 / 255.0);
        let [h, _, _] = method.mix(&near_gray, &green, 0.5).to_hsb();
        assert!((h - 120.0).abs() < 0.5, "{method:?}: near gray to green passes hue {h}");
        // One a whole color level apart has its hue (240°) and turns from it.
        let bluish = Color::rgb(128.0 / 255.0, 128.0 / 255.0, 129.0 / 255.0);
        let [h, _, _] = method.mix(&bluish, &green, 0.5).to_hsb();
        let want = if method == GradientMethod::HueClockwise { 180.0 } else { 0.0 };
        assert!(((h - want + 180.0).rem_euclid(360.0) - 180.0).abs() < 0.5, "{method:?}: bluish gray to green passes hue {h}, not {want}");
    }
}

/// Hues that differ only by rounding are one hue: a color and a tint or shade of it, whose
/// computed hue angles differ in their last digits, mix without turning the wheel, with either
/// method, and a stop added to a ramp leaves the ramp's colors as they were. Hues a whole color
/// level apart still turn.
#[test]
fn hue_methods_take_hues_within_half_a_color_level_as_one() {
    let level = |n: u8| f32::from(n) / 255.0;
    let rgb8 = |r: u8, g: u8, b: u8| Color::rgb(level(r), level(g), level(b));
    let methods = [GradientMethod::HueClockwise, GradientMethod::HueCounterclockwise];
    // Colors against their 50% tint toward white and a shade at 40% brightness. At least one
    // pair's computed hues differ, or the test checks nothing.
    let colors = [rgb8(60, 253, 230), rgb8(241, 194, 107), rgb8(68, 32, 130), rgb8(13, 200, 77), rgb8(250, 3, 201), rgb8(90, 91, 200)];
    let mut uneven = 0;
    for c in colors {
        let [h, s, v] = c.to_hsb();
        let tint = Color::lerp(&c, &Color::WHITE, 0.5);
        let shade = Color::from_hsb(h, s, v * 0.4);
        for other in [tint, shade] {
            let [h1, _, _] = other.to_hsb();
            assert!((h1 - h).abs() < 0.01, "{c:?} and {other:?} are one hue: {h} and {h1}");
            uneven += usize::from(h1 != h);
            for method in methods {
                for (a, b) in [(c, other), (other, c)] {
                    for k in 0..=20 {
                        let [hm, _, _] = method.mix(&a, &b, k as f32 / 20.0).to_hsb();
                        let off = (hm - h + 180.0).rem_euclid(360.0) - 180.0;
                        assert!(off.abs() < 0.5, "{method:?} {a:?} → {b:?} at {k}/20: hue {hm}, not {h}");
                    }
                }
            }
        }
    }
    assert!(uneven > 0, "no pair's hues differ by rounding");
    // Across 0°: 359.99° and 0.01° are one hue too.
    for method in methods {
        let [h, _, _] = method.mix(&Color::from_hsb(359.99, 1.0, 1.0), &Color::from_hsb(0.01, 1.0, 1.0), 0.5).to_hsb();
        assert!(!(1.0..=359.0).contains(&h), "{method:?} across 0°: {h}");
    }
    // A stop added to a ramp samples the ramp's color there, and the ramp keeps its colors:
    // white to red, a color to its tint, and a turn from red to blue.
    let ramps = [
        (Color::WHITE, rgb8(255, 0, 0)),
        (rgb8(60, 253, 230), Color::lerp(&rgb8(60, 253, 230), &Color::WHITE, 0.5)),
        (rgb8(255, 0, 0), rgb8(0, 0, 255)),
    ];
    for method in methods {
        for (a, b) in ramps {
            let g = two_stops(a, b, method);
            for at in [0.21, 0.5, 0.83] {
                let (stops, i) = insert_stop(&g, at, None, false);
                assert_eq!((stops.len(), i), (3, 1));
                let with = Gradient { stops, ..g.clone() };
                for k in 0..=200 {
                    let t = k as f32 / 200.0;
                    let (was, now) = (g.sample(t).0.to_rgb(), with.sample(t).0.to_rgb());
                    let off = was.iter().zip(now).map(|(x, y)| (x - y).abs()).fold(0.0, f32::max);
                    assert!(off < 1.0 / 255.0, "{method:?} {a:?} → {b:?}, a stop at {at}: {was:?} became {now:?} at {t}");
                }
            }
        }
    }
    // One color level of hue is a hue of its own: red to a red one level toward yellow turns
    // nearly the whole wheel one way and stays put the other.
    let (red, next) = (rgb8(255, 0, 0), rgb8(255, 1, 0));
    let [h, _, _] = GradientMethod::HueClockwise.mix(&red, &next, 0.5).to_hsb();
    assert!((h - 180.0).abs() < 1.0, "the long way: {h}");
    let [h, _, _] = GradientMethod::HueCounterclockwise.mix(&red, &next, 0.5).to_hsb();
    assert!(h < 1.0, "the short way: {h}");
}

/// Renderers mix linearly between stops: a hue segment becomes stops on its way around the
/// wheel, close enough that the linear ramp between them stays within half a color level of it,
/// through the midpoint and with the opacity changing evenly.
#[test]
fn hue_segments_expand_into_stops_on_the_curve() {
    let pairs = [
        (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0)),
        (Color::rgb(1.0, 0.0, 0.0), Color::rgb(1.0, 0.02, 0.0)),
        (Color::from_hsb(30.0, 0.5, 0.8), Color::from_hsb(190.0, 0.9, 0.4)),
        (Color::cmyk(0.0, 0.9, 0.9, 0.0), Color::WHITE),
        (Color::BLACK, Color::rgb(0.0, 1.0, 0.0)),
    ];
    for method in [GradientMethod::HueClockwise, GradientMethod::HueCounterclockwise] {
        for (a, b) in pairs {
            let mut g = two_stops(a, b, method);
            g.stops[0].midpoint = 0.3;
            g.stops[1].opacity = 0.5;
            let ex: Vec<_> = g.expanded().collect();
            assert!((3..=600).contains(&ex.len()), "{method:?} {a:?} → {b:?}: {} stops", ex.len());
            // test-lint: allow all-unguarded the line above asserts at least 3 stops
            assert!(ex.windows(2).all(|w| w[0].0 < w[1].0), "in order");
            assert!(ex.iter().any(|s| s.3 == Some(0.3) && (s.0 - 0.3).abs() < 1e-6), "a stop stands for the midpoint");
            let ramp = Ramp::new(&g, &Color::to_rgb);
            for k in 0..=4000 {
                let t = k as f32 / 4000.0;
                let (c, o) = g.sample(t);
                let [r, gr, bl] = c.to_rgb();
                let off = [r, gr, bl, o].iter().zip(ramp.at(t)).map(|(x, y)| (x - y).abs()).fold(0.0, f32::max);
                assert!(off < 0.5 / 255.0, "{method:?} {a:?} → {b:?} at {t}: {off}");
            }
            assert_eq!(g.sample_keep_model(0.4), g.sample(0.4), "one mix");
        }
    }
}

/// Reversing a gradient gives the same ramp the other way round: a hue method turns the other
/// way with the stops, so every color keeps its place mirrored, and reversing twice gives the
/// gradient back. Classic and Perceptual keep their method. A backward span and the curve as a
/// Classic gradient hold the same colors.
#[test]
fn reversing_a_hue_gradient_keeps_its_colors_mirrored() {
    let near = |a: Color, b: Color, what: &str| {
        assert!(a.to_rgb().iter().zip(b.to_rgb()).all(|(x, y)| (x - y).abs() < 1.0 / 255.0), "{what}: {a:?} vs {b:?}");
    };
    for (method, other) in
        [(GradientMethod::HueClockwise, GradientMethod::HueCounterclockwise), (GradientMethod::HueCounterclockwise, GradientMethod::HueClockwise)]
    {
        let mut g = Gradient::new(
            GradientKind::Linear,
            vec![
                GradientStop { midpoint: 0.3, ..GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)) },
                GradientStop { opacity: 0.5, ..GradientStop::new(0.6, Color::rgb(0.0, 0.0, 1.0)) },
                GradientStop::new(1.0, Color::rgb(0.9, 0.8, 0.1)),
            ],
        );
        g.method = method;
        let mut back = g.clone();
        back.reverse();
        assert_eq!(back.method, other);
        let (span, curve) = (g.span(1.0, 0.0), g.as_classic_curve());
        assert!(span.method.is_classic() && curve.method.is_classic());
        assert!(curve.stops.len() > g.stops.len() && curve.stops.iter().all(|s| s.swatch.is_none() && s.midpoint == 0.5));
        for k in 0..=400 {
            let t = k as f32 / 400.0;
            let (want, opacity) = g.sample(1.0 - t);
            near(want, back.sample(t).0, &format!("{method:?} reversed at {t}"));
            assert!((opacity - back.sample(t).1).abs() < 1e-4, "{method:?} opacity at {t}");
            near(want, span.sample(t).0, &format!("{method:?} backward span at {t}"));
            near(g.sample(t).0, curve.sample(t).0, &format!("{method:?} curve at {t}"));
        }
        back.reverse();
        assert_eq!(back.method, method);
        assert_eq!(back.stops.len(), g.stops.len());
    }
    for method in [GradientMethod::Classic, GradientMethod::Perceptual] {
        assert_eq!(method.mirrored(), method);
        let mut g = blue_yellow(method);
        g.reverse();
        assert_eq!(g.method, method);
    }
}

/// The hue methods are written by name, read back, and parsed from their param names; their
/// gradients draw as pixels in SVG and PDF, and are not mixes of the stops' inks.
#[test]
fn hue_methods_save_parse_and_draw_as_pixels() {
    for (method, name, id) in [
        (GradientMethod::HueClockwise, "HueClockwise", "hue-clockwise"),
        (GradientMethod::HueCounterclockwise, "HueCounterclockwise", "hue-counterclockwise"),
    ] {
        let g = two_stops(Color::cmyk(0.0, 1.0, 1.0, 0.0), Color::cmyk(1.0, 1.0, 0.0, 0.0), method);
        let v = serde_json::to_value(&g).unwrap();
        assert_eq!(v["method"], name);
        assert_eq!(serde_json::from_value::<Gradient>(v).unwrap(), g);
        assert_eq!(method.id(), id);
        for written in [id.to_string(), id.to_uppercase(), id.replace('-', " "), id.replace('-', "_"), name.to_string(), method.label().to_string()] {
            assert_eq!(GradientMethod::parse(&written), Some(method), "{written}");
        }
        assert!(method.is_hue() && !method.is_classic());
        let paint = GradientPaint::new(g.clone());
        assert!(paint.draws_as_pixels(true) && paint.draws_as_pixels(false));
        assert!(g.ink_mixes().is_none(), "not mixes of the stops' inks");
        assert!(
            paint.ink_pixels(Rect::new(0.0, 0.0, 10.0, 10.0), Rect::new(0.0, 0.0, 10.0, 10.0), 4, 4, true).is_none(),
            "an RGB image, not an ink image"
        );
    }
    assert!(!GradientMethod::Perceptual.is_hue() && !GradientMethod::Classic.is_hue());
    for (id, method) in [("classic", GradientMethod::Classic), ("perceptual", GradientMethod::Perceptual)] {
        assert_eq!(method.id(), id);
        assert_eq!(GradientMethod::parse(id), Some(method));
    }
    for bad in [
        "hue",
        "clockwise",
        "hue-",
        "",
        "hue clockwise wise",
        "c-l-a-s-s-i-c",
        "per ceptual",
        "hue--clockwise",
        "hue-clock_wise",
        " classic",
        "hue- clockwise",
    ] {
        assert_eq!(GradientMethod::parse(bad), None, "{bad}");
    }
}

/// A Perceptual gradient of an ink's tints as tints: its stops keep their tints, and each tint on
/// the curve has the lightness of the color mixed there, so the tints between the stops are not
/// a straight line.
#[test]
fn ink_tints_follow_the_perceptual_curve() {
    use crate::libraries::srgb_to_oklab;
    let ink = Color::cmyk(0.0, 1.0, 0.0, 0.0);
    let mut g = Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, ink.tinted(0.8)), GradientStop::new(1.0, Color::WHITE)]);
    g.method = GradientMethod::Perceptual;
    assert!(g.fits_ink_tints());
    let tints = g.ink_tints(&ink, &[]).expect("a magenta ink's tints differ in lightness");
    assert!(tints.len() > 2, "the curve's stops: {tints:?}");
    let (first, last) = (tints[0], tints[tints.len() - 1]);
    assert!((first.0, last.0) == (0.0, 1.0) && (first.1 - 0.8).abs() < 1e-4 && last.1 < 1e-4, "{tints:?}");
    // The stops' own tints, when given, are kept exactly; the tints in between are the same.
    let own = g.ink_tints(&ink, &[0.8, 0.0]).expect("tints");
    assert!(own.len() == tints.len() && own[0].1 == 0.8 && own[own.len() - 1].1 == 0.0, "{own:?}");
    assert!(own[1..own.len() - 1] == tints[1..tints.len() - 1], "{own:?}");
    assert!(tints.windows(2).all(|w| w[0].0 <= w[1].0 && w[0].1 >= w[1].1), "in order, lighter along the way: {tints:?}");
    let lightness = |c: &Color| srgb_to_oklab(c.to_rgb())[0];
    for (t, tint, _) in &tints {
        let want = lightness(&g.sample(*t).0);
        assert!((lightness(&ink.tinted(*tint)) - want).abs() < 1e-3, "at {t}: tint {tint}");
    }
    let mid = tints.iter().find(|s| (s.0 - 0.5).abs() < 1e-6).expect("the midpoint");
    assert!((mid.1 - 0.4).abs() > 0.01, "not halfway in tint: {mid:?}");
    // A white ink's tints all have paper white's lightness: no tints by lightness.
    assert_eq!(g.ink_tints(&Color::WHITE, &[]), None);
    // More stops on the curve than MAX_INK_TINTS: no tints.
    let n = MAX_INK_TINTS + 1;
    g.stops = (0..n).map(|i| GradientStop::new(i as f32 / (n - 1) as f32, if i % 2 == 0 { ink } else { Color::WHITE })).collect();
    assert_eq!(g.ink_tints(&ink, &[]), None);
    assert!(!g.fits_ink_tints());
}

/// The tint at a Perceptual midpoint is independent of clipping by the working RGB space.
#[test]
fn ink_tints_do_not_depend_on_the_working_rgb_space() {
    use crate::cms::{self, Cms, ColorSettings, DEVICE_CMYK, with_active};

    let ink = Color::cmyk(1.0, 0.0, 1.0, 0.0);
    let g = two_stops(ink, ink.tinted(0.0), GradientMethod::Perceptual);
    let settings = ColorSettings { cmyk: DEVICE_CMYK.into(), ..Default::default() };
    let srgb = with_active(std::sync::Arc::new(Cms::new(&settings).unwrap()), || g.ink_tints(&ink, &[])).unwrap();
    let narrow = cms::register_icc(&crate::tests::narrow_rgb_icc(), Some("Ink Tint Narrow RGB".into())).unwrap().name;
    let settings = ColorSettings { rgb: narrow.clone(), ..settings };
    let mixed = with_active(std::sync::Arc::new(Cms::new(&settings).unwrap()), || g.ink_tints(&ink, &[])).unwrap();
    assert!(cms::unregister_icc(&narrow));
    let midpoint = |tints: &[(f32, f32, f32)]| tints.iter().find(|t| t.0 == 0.5).unwrap().1;
    assert!((midpoint(&mixed) - midpoint(&srgb)).abs() < 1e-4, "{mixed:?} and {srgb:?}");
    // Mixed linearly between its stops, the ramp has the same tints at every stop of the other.
    for &(t, want, _) in &srgb {
        let k = mixed.partition_point(|m| m.0 < t).clamp(1, mixed.len() - 1);
        let ((t0, a, _), (t1, b, _)) = (mixed[k - 1], mixed[k]);
        let got = a + (b - a) * (t - t0) / (t1 - t0);
        assert!((got - want).abs() < 0.5 / 255.0, "at {t}: tint {got}, not {want}");
    }
}

/// A Perceptual gradient's curve as mixes of its stops' inks: the stops on the curve at their
/// offsets, each weighted so the two stops' colors mixed in display RGB have the lightness of
/// the color on the curve there.
#[test]
fn ink_mixes_follow_the_perceptual_curve() {
    use crate::libraries::srgb_to_oklab;
    let (magenta, yellow) = (Color::cmyk(0.0, 1.0, 0.0, 0.0), Color::cmyk(0.0, 0.0, 0.6, 0.0));
    let mut g = Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, magenta), GradientStop::new(1.0, yellow)]);
    g.stops[0].midpoint = 0.3;
    assert_eq!(g.ink_mixes(), None, "a Classic gradient");
    g.method = GradientMethod::Perceptual;
    let mixes = g.ink_mixes().expect("a Perceptual gradient's curve");
    let curve = g.expanded_stops();
    assert_eq!(mixes.len(), curve.len(), "a mix for each stop on the curve");
    assert_eq!((mixes[0], mixes[mixes.len() - 1]), ((0.0, 0, 0.0, 1.0), (1.0, 1, 0.0, 1.0)), "the gradient's own stops");
    let lightness = |c: &Color| srgb_to_oklab(c.to_rgb())[0];
    for ((t, i, w, _), (ct, c, _)) in mixes.iter().zip(&curve) {
        assert!((t - ct).abs() < 1e-6, "{t} on the curve at {ct}");
        if *i == 0 && *t > 0.0 {
            let mixed = GradientMethod::Classic.mix(&magenta, &yellow, *w);
            assert!((lightness(&mixed) - lightness(c)).abs() < 1e-3, "at {t}: weight {w}");
        }
    }
    let mid = mixes.iter().find(|m| (m.0 - 0.3).abs() < 1e-6).expect("the midpoint");
    assert!((mid.2 - 0.5).abs() > 0.01, "not halfway at the midpoint: {mid:?}");
    assert!(mixes.windows(2).all(|w| w[0].0 <= w[1].0), "in order: {mixes:?}");
    // Two colors of one lightness: the weights are the mix positions.
    g.stops[1].color = magenta;
    let mixes = g.ink_mixes().expect("the curve");
    let mid = mixes.iter().find(|m| (m.0 - 0.3).abs() < 1e-6).expect("the midpoint");
    assert!((mid.2 - 0.5).abs() < 1e-6, "{mid:?}");
    // More stops on the curve than MAX_INK_TINTS: no mixes.
    let n = MAX_INK_TINTS + 1;
    g.stops = (0..n).map(|i| GradientStop::new(i as f32 / (n - 1) as f32, if i % 2 == 0 { magenta } else { Color::WHITE })).collect();
    assert_eq!(g.ink_mixes(), None);
}

/// Between two spot inks of one color, the weights follow a Smooth midpoint's curve, though the
/// colors shown need no stops for it.
#[test]
fn ink_mixes_of_two_inks_of_one_color_follow_the_curve() {
    let ink = |offset: f32, name: &str| GradientStop {
        midpoint: 0.8,
        swatch: Some(name.into()),
        ..GradientStop::new(offset, Color::cmyk(0.0, 0.4, 0.9, 0.1))
    };
    let g = Gradient {
        method: GradientMethod::Perceptual,
        midpoints: MidpointCurve::Smooth,
        ..Gradient::new(GradientKind::Linear, vec![ink(0.0, "Gold Ink"), ink(1.0, "Leaf Ink")])
    };
    assert_eq!(g.expanded_stops().len(), 3, "the colors shown");
    let mixes = g.ink_mixes().expect("the curve");
    // The last stop has weight 0 of the stop after it, which is weight 1 of itself.
    let points: Vec<(f32, f32)> = mixes.iter().map(|&(t, i, w, _)| (t, w + i as f32)).collect();
    let weight = |t: f32| {
        let w = points.windows(2).find(|w| w[0].0 <= t && t <= w[1].0).expect("a span");
        w[0].1 + (w[1].1 - w[0].1) * (t - w[0].0) / (w[1].0 - w[0].0)
    };
    for t in [0.25, 0.5, 0.7, 0.9] {
        let want = MidpointCurve::Smooth.mix_at(&g.stops[0], &g.stops[1], t);
        assert!((weight(t) - want).abs() < 0.003, "at {t}: {} vs {want}", weight(t));
    }
}

/// From red to blue the display RGB mix darkens past blue's lightness and comes back, so a
/// weight found by lightness near the blue stop would be a red-side one and the inks would jump
/// there. The weights are the mix positions instead, and reach the blue stop's inks steadily.
#[test]
fn ink_mixes_use_the_mix_position_when_the_lightness_turns_back() {
    let (red, blue) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
    let mut g = Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, red), GradientStop::new(1.0, blue)]);
    g.method = GradientMethod::Perceptual;
    let mixes = g.ink_mixes().expect("a Perceptual gradient's curve");
    assert_eq!(mixes[mixes.len() - 1], (1.0, 1, 0.0, 1.0), "the blue stop");
    let between: Vec<_> = mixes.iter().filter(|m| m.1 == 0 && m.0 > 0.0).collect();
    assert!(!between.is_empty(), "stops on the curve between red and blue: {mixes:?}");
    // With the midpoint at ½, a stop's offset on the curve is its mix position.
    for (t, _, w, _) in &between {
        assert!((w - t).abs() < 1e-6, "at {t}: weight {w}");
    }
    assert!(mixes.windows(2).filter(|p| p[1].1 == 0).all(|p| p[0].2 <= p[1].2), "the weights rise: {mixes:?}");
}

fn cmyk_stop(offset: f32, c: f32, m: f32, y: f32, k: f32) -> GradientStop {
    GradientStop::new(offset, Color::cmyk(c, m, y, k))
}

/// The `n` × 1 grid of `g` as a left-to-right linear gradient's ink pixels.
fn ink_row(g: Gradient, n: u16, fill: bool) -> Vec<[u8; 5]> {
    let b = Rect::new(0.0, 0.0, f64::from(n), 1.0);
    GradientPaint::new(g).ink_pixels(b, b, n, 1, fill).expect("CMYK stops").collect()
}

#[test]
fn ink_pixels_mix_the_stops_inks_in_cmyk() {
    let mut g = Gradient::new(GradientKind::Linear, vec![cmyk_stop(0.0, 1.0, 0.0, 0.0, 0.0), cmyk_stop(1.0, 0.0, 0.0, 0.0, 1.0)]);
    g.stops[1].opacity = 0.5;
    let px = ink_row(g.clone(), 10, true);
    let at = |x: f32| (x * 255.0).round() as u8;
    for (i, p) in px.iter().enumerate() {
        let t = (i as f32 + 0.5) / 10.0;
        assert_eq!(*p, [at(1.0 - t), 0, 0, at(t), at(1.0 - t * 0.5)], "pixel {i}");
    }
    // An off-center midpoint is halfway between the two stops' inks, not a display RGB mix.
    g.stops[0].midpoint = 0.25;
    let px = ink_row(g.clone(), 4, false);
    assert_eq!(&px[0][..4], &[at(0.75), 0, 0, at(0.25)], "halfway to the midpoint");
    assert_eq!(&px[1][..4], &[at(0.5 * 5.0 / 6.0), 0, 0, at(0.5 + 0.5 / 6.0)], "a sixth of the way past it");
    // A hard stop keeps both sides.
    let hard = Gradient::new(
        GradientKind::Linear,
        vec![
            cmyk_stop(0.0, 1.0, 0.0, 0.0, 0.0),
            cmyk_stop(0.5, 1.0, 0.0, 0.0, 0.0),
            cmyk_stop(0.5, 0.0, 1.0, 0.0, 0.0),
            cmyk_stop(1.0, 0.0, 1.0, 0.0, 0.0),
        ],
    );
    let px = ink_row(hard, 4, false);
    assert_eq!((&px[1][..4], &px[2][..4]), (&[255, 0, 0, 0][..], &[0, 255, 0, 0][..]));
}

#[test]
fn ink_pixels_dither_only_the_inks_the_ramp_has() {
    let mut g = Gradient::new(GradientKind::Linear, vec![cmyk_stop(0.0, 0.2, 0.0, 0.0, 0.4), cmyk_stop(1.0, 0.8, 0.0, 0.0, 0.4)]);
    g.dither = true;
    let noisy = ink_row(g.clone(), 64, true);
    let plain = ink_row(g.clone(), 64, false);
    assert_ne!(noisy, plain, "a fill has noise, a stroke none");
    for (n, p) in noisy.iter().zip(&plain) {
        assert_eq!((n[1], n[2]), (0, 0), "no ink on the empty plates: {n:?}");
        assert!(n[0].abs_diff(p[0]) <= 1 && n[3].abs_diff(p[3]) <= 1, "{n:?} {p:?}");
        assert_eq!(n[4], 255, "opacity has no noise");
    }
    assert!(noisy.iter().zip(&plain).any(|(n, p)| n[3] != p[3]), "K gets its own noise");
    assert!(noisy.iter().zip(&plain).any(|(n, p)| (n[0] != p[0]) != (n[3] != p[3])), "the noise differs from channel to channel");
}

/// White, and a channel that is full from end to end, get no noise in an RGB image, so an image that is
/// converted to inks puts none of them where the gradient has none.
#[test]
fn rgb_pixels_have_no_noise_in_a_full_channel() {
    let b = Rect::new(0.0, 0.0, 64.0, 4.0);
    let stops = [(0.0, 1.0), (0.5, 1.0), (1.0, 0.5)].map(|(offset, green)| GradientStop::new(offset, Color::rgb(1.0, green, 1.0)));
    let g = GradientPaint::new(Gradient { dither: true, ..Gradient::new(GradientKind::Linear, stops.to_vec()) });
    let [noisy, plain] = [true, false].map(|fill| g.pixels(b, b, 64, 4, fill, &Color::to_rgb).collect::<Vec<_>>());
    assert_eq!((noisy.len(), plain.len()), (256, 256));
    assert_ne!(noisy, plain, "the green has noise");
    assert_eq!(noisy.iter().filter(|p| [p[0], p[2]] != [255; 2]).count(), 0, "red and blue stay full");
    let white = noisy.iter().zip(0..).filter(|(_, i)| i % 64 < 32);
    assert_eq!(white.filter(|(p, _)| p[1] != 255).count(), 0, "the white half stays white");
}

#[test]
fn ink_pixels_follow_the_perceptual_curve_as_ink_mixes() {
    let mut g = Gradient::new(GradientKind::Linear, vec![cmyk_stop(0.0, 0.0, 0.0, 0.0, 0.0), cmyk_stop(1.0, 1.0, 0.0, 0.0, 0.0)]);
    g.method = GradientMethod::Perceptual;
    let mixes = g.ink_mixes().unwrap();
    let ramp = g.ink_ramp().unwrap();
    assert_eq!(ramp.stops.len(), mixes.len());
    for ((t, ink), (o, i, w, _)) in ramp.stops.iter().zip(&mixes) {
        assert_eq!((*t, ink[0]), (*o, if *i == 0 { *w } else { 1.0 }), "cyan at {t}");
    }
    let px = ink_row(g, 2, false);
    assert!(px[0][0] > 0 && px[0][0] < px[1][0], "{px:?}");
    assert!(px.iter().all(|p| p[1] == 0 && p[2] == 0 && p[3] == 0), "{px:?}");
}

#[test]
fn ink_pixels_need_every_stop_in_cmyk() {
    let b = Rect::new(0.0, 0.0, 2.0, 1.0);
    let with = |stop: GradientStop| GradientPaint::new(Gradient::new(GradientKind::Linear, vec![cmyk_stop(0.0, 1.0, 0.0, 0.0, 0.0), stop]));
    assert!(with(cmyk_stop(1.0, 0.0, 0.0, 0.0, 1.0)).ink_pixels(b, b, 2, 1, true).is_some());
    for other in [Color::rgb(1.0, 0.0, 0.0), Color::gray(0.5), Color::lab(50.0, 10.0, 10.0)] {
        assert!(with(GradientStop::new(1.0, other)).ink_pixels(b, b, 2, 1, true).is_none(), "{other:?}");
    }
    assert!(GradientPaint::new(Gradient::new(GradientKind::Linear, vec![])).ink_pixels(b, b, 2, 1, true).is_none(), "no stops");
}

/// A Perceptual curve over the limit of [`Gradient::ink_mixes`] has no inks; a Classic gradient of as many stops does.
#[test]
fn ink_pixels_stop_at_the_ink_mixes_limit() {
    let stops: Vec<_> = (0..=MAX_INK_TINTS).map(|i| cmyk_stop(i as f32 / MAX_INK_TINTS as f32, (i % 2) as f32, 0.0, 0.0, 0.0)).collect();
    let classic = Gradient::new(GradientKind::Linear, stops);
    let perceptual = Gradient { method: GradientMethod::Perceptual, ..classic.clone() };
    assert!(!perceptual.fits_ink_tints());
    let b = Rect::new(0.0, 0.0, 2.0, 1.0);
    assert!(GradientPaint::new(perceptual).ink_pixels(b, b, 2, 1, false).is_none());
    assert!(GradientPaint::new(classic).ink_pixels(b, b, 2, 1, false).is_some());
}

/// A cell's tints are the ramp's at its center, ink by ink, with the opacity apart: dither's noise
/// moves each by a level at most, puts no ink where the ramp has none, and leaves the opacity.
#[test]
fn tint_pixels_follow_the_ramp_with_noise_on_its_own_inks() {
    let ramp = InkRamp::new(3, [(0.0, vec![0.25, 0.0, 1.0], 1.0), (1.0, vec![0.75, 0.0, 0.0], 0.5)]).expect("three inks");
    let mut paint = GradientPaint::new(Gradient { dither: true, ..Gradient::new(GradientKind::Linear, vec![]) });
    let b = Rect::new(0.0, 0.0, 64.0, 2.0);
    let (noisy, alpha) = paint.tint_pixels(&ramp, b, b, 64, 2, true);
    let (plain, _) = paint.tint_pixels(&ramp, b, b, 64, 2, false);
    paint.gradient.dither = false;
    assert_eq!(paint.tint_pixels(&ramp, b, b, 64, 2, true), (plain.clone(), alpha.clone()), "a stroke has no noise");
    assert_eq!((plain.len(), noisy.len(), alpha.len()), (64 * 2 * 3, 64 * 2 * 3, 64 * 2));
    let cells = plain.as_chunks::<3>().0.iter().zip(noisy.as_chunks::<3>().0).zip(&alpha).zip(0u16..);
    for (((plain, noisy), alpha), cell) in cells {
        let t = (f32::from(cell % 64) + 0.5) / 64.0;
        let want = [0.25 + 0.5 * t, 0.0, 1.0 - t].map(|v| (v * 255.0).round() as u8);
        assert_eq!((*plain, *alpha), (want, ((1.0 - 0.5 * t) * 255.0).round() as u8), "cell {cell}");
        assert!(noisy[1] == 0 && noisy[0].abs_diff(want[0]) <= 1 && noisy[2].abs_diff(want[2]) <= 1, "cell {cell}: {noisy:?}, {want:?}");
    }
    assert_ne!(noisy, plain, "the noise");
    // Two inks of one tint don't get the same noise.
    paint.gradient.dither = true;
    let even = InkRamp::new(2, [(0.0, vec![0.5, 0.5], 1.0)]).expect("two inks");
    let (tints, _) = paint.tint_pixels(&even, b, b, 64, 2, true);
    assert_eq!(tints.len(), 64 * 2 * 2);
    assert!(tints.as_chunks::<2>().0.iter().any(|[a, b]| a != b), "{tints:?}");
}

/// A ramp needs a stop, and as many tints at each stop as it has inks.
#[test]
fn an_ink_ramp_needs_a_tint_for_every_ink() {
    assert!(InkRamp::new(2, [(0.0, vec![0.1, 0.2], 1.0)]).is_some());
    assert!(InkRamp::new(2, [(0.0, vec![0.1, 0.2], 1.0), (1.0, vec![0.1], 1.0)]).is_none());
    assert!(InkRamp::new(0, [(0.0, vec![], 1.0)]).is_none());
    assert!(InkRamp::new(1, []).is_none());
}

/// A conic placed at `center` with its vector `dx` long to the right and aspect `aspect`.
fn conic_at(center: Point, dx: f64, aspect: f64) -> GradientGeom {
    GradientGeom { start: center, end: center + Vec2::new(dx, 0.0), aspect, focal: None }
}

#[test]
fn a_conic_turns_clockwise_on_the_page_from_its_vector() {
    // The page's y runs down: a quarter turn clockwise from a vector pointing right is straight
    // below the center.
    let g = conic_at(Point::new(100.0, 100.0), 50.0, 1.0);
    let t = |x: f64, y: f64| g.param_at(GradientKind::Conic, Point::new(x, y));
    assert!(t(200.0, 100.0).abs() < 1e-12);
    assert!((t(100.0, 130.0) - 0.25).abs() < 1e-12);
    assert!((t(10.0, 100.0) - 0.5).abs() < 1e-12);
    assert!((t(100.0, 3.0) - 0.75).abs() < 1e-12);
    // Either side of the seam: the start of the ramp just below the vector, its end just above.
    assert!(t(200.0, 100.01) < 1e-3);
    let before = t(200.0, 99.99);
    assert!(before > 0.999 && before <= 1.0, "{before}");
    // A flatter extent ellipse turns faster near the vector's line: half as tall, the point 1/8
    // of a turn around is half as far below it.
    let squashed = conic_at(Point::new(100.0, 100.0), 50.0, 0.5);
    let p = Point::new(150.0, 125.0);
    assert!((squashed.param_at(GradientKind::Conic, p) - 0.125).abs() < 1e-12);
    assert!(g.param_at(GradientKind::Conic, p) < 0.1);
    // Mirrored (a negative aspect), it turns counterclockwise.
    let mirrored = conic_at(Point::new(100.0, 100.0), 50.0, -1.0);
    assert!(mirrored.is_mirrored() && !g.is_mirrored());
    assert!((mirrored.param_at(GradientKind::Conic, Point::new(100.0, 70.0)) - 0.25).abs() < 1e-12);
}

#[test]
fn a_conic_follows_moves_turns_scales_and_mirrors() {
    let c = Point::new(10.0, 20.0);
    let g0 = conic_at(c, 30.0, 1.0);
    let probes = [c + Vec2::new(5.0, 7.0), c + Vec2::new(-9.0, 2.0), c + Vec2::new(3.0, -11.0)];
    for a in [
        Affine::rotate(0.7),
        Affine::scale(2.5),
        Affine::translate((4.0, -9.0)) * Affine::rotate(-2.0),
        Affine::FLIP_X,
        Affine::FLIP_Y * Affine::rotate(1.1),
        Affine::scale_non_uniform(2.0, 0.5),
    ] {
        let mut g = g0;
        g.transform(a, GradientKind::Conic);
        assert!(g.start.distance(a * c) < 1e-9, "{a:?}");
        for p in probes {
            let (want, got) = (g0.param_at(GradientKind::Conic, p), g.param_at(GradientKind::Conic, a * p));
            assert!((want - got).abs() < 1e-9, "{a:?} at {p:?}: {want} vs {got}");
        }
    }
    // A mirror and a mirror back: the same sweep.
    let mut g = g0;
    g.transform(Affine::FLIP_X, GradientKind::Conic);
    assert!(g.is_mirrored());
    g.transform(Affine::FLIP_X, GradientKind::Conic);
    assert!(!g.is_mirrored() && (g.aspect - 1.0).abs() < 1e-12);
    // A conic without a vector, or with a flat extent, turns the other way under a mirror too.
    for flat in [conic_at(c, 0.0, 1.0), conic_at(c, 30.0, 0.0)] {
        let mut g = flat;
        g.transform(Affine::FLIP_Y, GradientKind::Conic);
        assert!(g.is_mirrored(), "{g:?}");
        g.transform(Affine::rotate(0.3), GradientKind::Conic);
        assert!(g.is_mirrored(), "{g:?}");
        g.transform(Affine::FLIP_X, GradientKind::Conic);
        assert!(!g.is_mirrored(), "{g:?}");
    }
    // Under a shear the seam stays where the vector maps.
    let shear = Affine::new([1.0, 0.0, 0.6, 1.0, 0.0, 0.0]);
    let mut g = g0;
    g.transform(shear, GradientKind::Conic);
    let on_seam = shear * (c + Vec2::new(20.0, 0.0));
    assert!(g.param_at(GradientKind::Conic, on_seam) < 1e-9, "{g:?}");
}

#[test]
fn conic_kind_names_and_fit() {
    for s in ["conic", "Conic", "angle", "CONICAL"] {
        assert_eq!(GradientKind::parse(s), Some(GradientKind::Conic), "{s}");
    }
    assert_eq!(GradientKind::parse("spiral"), None);
    assert_eq!(GradientKind::Conic.label(), "Conic");
    assert!(GradientKind::Conic.is_centered() && GradientKind::Radial.is_centered() && !GradientKind::Linear.is_centered());
    let fit = GradientGeom::fit(GradientKind::Conic, Rect::new(0.0, 0.0, 200.0, 100.0), 90.0);
    assert_eq!(fit.start, Point::new(100.0, 50.0));
    assert!(fit.end.distance(Point::new(100.0, -50.0)) < 1e-9);
}

/// Is `p` inside polygon `poly` (non-zero winding)?
fn inside(poly: &[Point], p: Point) -> bool {
    let mut w = 0i32;
    for (i, &a) in poly.iter().enumerate() {
        let c = poly[(i + 1) % poly.len()];
        let cross = (c - a).cross(p - a);
        if a.y <= p.y && c.y > p.y && cross > 0.0 {
            w += 1;
        } else if a.y > p.y && c.y <= p.y && cross < 0.0 {
            w -= 1;
        }
    }
    w != 0
}

#[test]
fn conic_wedges_cover_the_box_and_meet_at_the_seam() {
    let b = Rect::new(0.0, 0.0, 200.0, 100.0);
    let g = conic_at(Point::new(60.0, 40.0), 30.0, 0.5);
    let wedges = g.conic_wedges(b, 36, false);
    assert_eq!(wedges.len(), 36);
    // Each point of the box lies in the wedge whose share of the turn holds it.
    for (x, y) in [(1.0, 1.0), (199.0, 99.0), (150.0, 30.0), (10.0, 90.0), (61.0, 39.0), (59.0, 41.0)] {
        let p = Point::new(x, y);
        let t = g.param_at(GradientKind::Conic, p);
        let k = ((t * 36.0).floor() as usize).min(35);
        assert!(inside(&wedges[k].0, p), "({x}, {y}) at {t} is not in wedge {k}");
        assert!((wedges[k].1 - (k as f64 + 0.5) / 36.0).abs() < 1e-12);
    }
    // Overlapping wedges run on from their own start to the seam.
    let over = g.conic_wedges(b, 36, true);
    let frame = g.unit_frame().unwrap();
    let on = |turn: f64| frame * Point::new(0.5 * (turn * std::f64::consts::TAU).cos(), 0.5 * (turn * std::f64::consts::TAU).sin());
    assert!(inside(&over[0].0, on(0.5)) && inside(&over[0].0, on(35.9 / 36.0)));
    assert!(inside(&over[20].0, on(35.9 / 36.0)) && !inside(&over[20].0, on(19.9 / 36.0)));
    // The count is kept to what a file can hold.
    assert_eq!(g.conic_wedges(b, 0, false).len(), 1);
    assert_eq!(g.conic_wedges(b, usize::MAX, false).len(), MAX_CONIC_WEDGES);
}

/// NaN and negative infinity keep each wedge at its own edge, while positive infinity extends it to the seam.
#[test]
fn nonfinite_conic_wedge_ends_use_the_edge_or_seam() {
    let b = Rect::new(0.0, 0.0, 200.0, 100.0);
    let g = conic_at(Point::new(60.0, 40.0), 30.0, 0.5);
    for (end, overlaps) in [(f64::NAN, false), (f64::NEG_INFINITY, false), (f64::INFINITY, true)] {
        assert_eq!(g.conic_wedges_until(b, 4, |_, _| end), g.conic_wedges(b, 4, overlaps));
    }
}

/// A conic whose extent can't be drawn (a vector without length, an aspect of 0, or numbers out
/// of range, as a file can hold them) sweeps from the right about its start, or the origin; the
/// parameter, the frame and the wedges stay finite.
#[test]
fn a_conic_with_no_extent_or_bad_numbers_still_sweeps() {
    let c = Point::new(50.0, 50.0);
    for g in [
        conic_at(c, 0.0, 1.0),
        conic_at(c, 30.0, 0.0),
        conic_at(c, 30.0, f64::NAN),
        conic_at(c, 30.0, f64::INFINITY),
        conic_at(c, f64::INFINITY, 1.0),
        GradientGeom { end: Point::new(f64::NAN, 3.0), ..conic_at(c, 30.0, 1.0) },
    ] {
        // test-lint: allow all-unguarded an affine transform has 6 coefficients
        assert!(g.conic_frame().as_coeffs().iter().all(|v| v.is_finite()), "{g:?}");
        let t = |x: f64, y: f64| g.param_at(GradientKind::Conic, Point::new(x, y));
        assert!(t(90.0, 50.0).abs() < 1e-12, "{g:?}");
        assert!((t(50.0, 90.0) - 0.25).abs() < 1e-12, "{g:?}");
        let wedges = g.conic_wedges(Rect::new(0.0, 0.0, 100.0, 100.0), 4, false);
        assert_eq!(wedges.len(), 4, "{g:?}");
        assert!(wedges.iter().all(|(pts, _)| pts.len() >= 3 && pts.iter().all(|p| p.is_finite())), "{g:?}: {wedges:?}");
    }
    // A flat extent keeps the vector's direction and the sign of its aspect.
    let down = GradientGeom { end: Point::new(50.0, 80.0), ..conic_at(c, 30.0, 0.0) };
    assert!(down.param_at(GradientKind::Conic, Point::new(50.0, 90.0)).abs() < 1e-12);
    assert!((down.param_at(GradientKind::Conic, Point::new(10.0, 50.0)) - 0.25).abs() < 1e-12);
    for g in [conic_at(c, 0.0, -1.0), conic_at(c, 30.0, -0.0), conic_at(c, 30.0, f64::NEG_INFINITY)] {
        assert!(g.is_mirrored(), "{g:?}");
        assert!((g.param_at(GradientKind::Conic, Point::new(50.0, 10.0)) - 0.25).abs() < 1e-12, "{g:?}");
    }
    let lost = GradientGeom { start: Point::new(f64::NAN, 0.0), ..conic_at(c, 30.0, 1.0) };
    assert_eq!(lost.conic_frame(), Affine::IDENTITY);
    for p in [Point::new(3.0, 4.0), Point::new(f64::NAN, 1.0), Point::new(f64::INFINITY, 0.0)] {
        let t = lost.param_at(GradientKind::Conic, p);
        assert!((0.0..=1.0).contains(&t), "{t}");
    }
}

/// A conic's pixels (what SVG and PDF draw a dithered or Perceptual one as) follow the sweep,
/// with one stop as well as many.
#[test]
fn conic_pixels_follow_the_sweep() {
    let b = Rect::new(0.0, 0.0, 4.0, 4.0);
    let mut g = GradientPaint::new(Gradient::new(GradientKind::Conic, Gradient::default().stops));
    g.geom = Some(conic_at(Point::new(2.0, 2.0), 1.0, 1.0));
    let px: Vec<[u8; 4]> = g.pixels(b, b, 4, 4, true, &Color::to_rgb).collect();
    // Below right of the center, early in the sweep: light. Above right, late: dark.
    assert!(px[3 * 4 + 3][0] > 180 && px[3][0] < 75, "{px:?}");
    let one = GradientPaint { gradient: Gradient::new(GradientKind::Conic, vec![GradientStop::new(0.3, Color::rgb(1.0, 0.0, 0.0))]), ..g.clone() };
    assert!(one.pixels(b, b, 4, 4, true, &Color::to_rgb).all(|p| p == [255, 0, 0, 255]));
    let many = (0..=1000).map(|i| GradientStop::new(i as f32 / 1000.0, Color::gray((i % 2) as f32))).collect();
    let many = GradientPaint { gradient: Gradient::new(GradientKind::Conic, many), ..g };
    assert_eq!(many.pixels(b, b, 4, 4, true, &Color::to_rgb).count(), 16);
}

/// A diamond placed at `center` with its vector `dx` long to the right and aspect `aspect`.
fn diamond_at(center: Point, dx: f64, aspect: f64) -> GradientGeom {
    GradientGeom { start: center, end: center + Vec2::new(dx, 0.0), aspect, focal: None }
}

#[test]
fn a_diamond_runs_from_its_center_out_to_a_square_with_a_corner_at_the_end_of_its_vector() {
    let g = diamond_at(Point::new(100.0, 100.0), 50.0, 1.0);
    let t = |x: f64, y: f64| g.param_at(GradientKind::Diamond, Point::new(x, y));
    assert!(t(100.0, 100.0).abs() < 1e-12);
    // The square's corners: at the end of the vector and a quarter turn on from it each way.
    for (x, y) in [(150.0, 100.0), (100.0, 150.0), (50.0, 100.0), (100.0, 50.0)] {
        assert!((t(x, y) - 1.0).abs() < 1e-12, "({x}, {y})");
    }
    // Halfway along an edge, and halfway out along a diagonal (the middle of the edge's half size).
    assert!((t(125.0, 125.0) - 1.0).abs() < 1e-12);
    assert!((t(112.5, 87.5) - 0.5).abs() < 1e-12);
    // Past the square: more than 1 (the last stop pads on).
    assert!((t(200.0, 200.0) - 4.0).abs() < 1e-12);
    // The aspect stretches the square across the vector into a rhombus.
    let tall = diamond_at(Point::new(100.0, 100.0), 50.0, 2.0);
    assert!((tall.param_at(GradientKind::Diamond, Point::new(100.0, 200.0)) - 1.0).abs() < 1e-12);
    assert!((tall.param_at(GradientKind::Diamond, Point::new(150.0, 100.0)) - 1.0).abs() < 1e-12);
    // Turned: the corner follows the vector.
    let turned = GradientGeom { end: Point::new(130.0, 140.0), ..g };
    assert!((turned.param_at(GradientKind::Diamond, Point::new(130.0, 140.0)) - 1.0).abs() < 1e-12);
    assert!((turned.param_at(GradientKind::Diamond, Point::new(115.0, 120.0)) - 0.5).abs() < 1e-12);
}

#[test]
fn diamond_kind_names_and_fit() {
    for s in ["diamond", "Diamond", "DIAMOND"] {
        assert_eq!(GradientKind::parse(s), Some(GradientKind::Diamond), "{s}");
    }
    assert_eq!(GradientKind::Diamond.label(), "Diamond");
    assert!(GradientKind::Diamond.is_centered());
    assert!(GradientKind::ALL.contains(&GradientKind::Diamond));
    // Level: the square's edges pass through the box's corners, so it covers the box exactly.
    let b = Rect::new(0.0, 0.0, 200.0, 100.0);
    let fit = GradientGeom::fit(GradientKind::Diamond, b, 0.0);
    assert_eq!(fit.start, Point::new(100.0, 50.0));
    assert!(fit.end.distance(Point::new(250.0, 50.0)) < 1e-9, "{fit:?}");
    for c in [Point::new(0.0, 0.0), Point::new(200.0, 0.0), Point::new(200.0, 100.0), Point::new(0.0, 100.0)] {
        assert!((fit.param_at(GradientKind::Diamond, c) - 1.0).abs() < 1e-9, "{c:?}");
    }
    // At any angle the square covers the box and runs through its farthest corner, on a square
    // box too.
    for b in [b, Rect::new(0.0, 0.0, 100.0, 100.0)] {
        for angle in [30.0, 45.0, 90.0, -120.0] {
            let fit = GradientGeom::fit(GradientKind::Diamond, b, angle);
            let levels = [Point::new(b.x0, b.y0), Point::new(b.x1, b.y0), Point::new(b.x1, b.y1), Point::new(b.x0, b.y1)]
                .map(|c| fit.param_at(GradientKind::Diamond, c));
            assert!(levels.iter().all(|&t| t <= 1.0 + 1e-9), "{angle}: {levels:?}");
            assert!(levels.iter().any(|&t| (t - 1.0).abs() < 1e-9), "{angle}: {levels:?}");
        }
    }
}

#[test]
fn a_diamond_follows_moves_turns_scales_and_mirrors() {
    let c = Point::new(10.0, 20.0);
    let g0 = diamond_at(c, 30.0, 0.5);
    let probes = [c + Vec2::new(5.0, 7.0), c + Vec2::new(-9.0, 2.0), c + Vec2::new(3.0, -11.0), c + Vec2::new(-20.0, -4.0)];
    for a in [
        Affine::rotate(0.7),
        Affine::scale(2.5),
        Affine::translate((4.0, -9.0)) * Affine::rotate(-2.0),
        Affine::FLIP_X,
        Affine::FLIP_Y * Affine::rotate(1.1),
        // Along and across the vector.
        Affine::scale_non_uniform(2.0, 0.5),
        Affine::scale_non_uniform(-3.0, 0.25),
    ] {
        let mut g = g0;
        g.transform(a, GradientKind::Diamond);
        assert!(g.start.distance(a * c) < 1e-9, "{a:?}");
        // A mirror changes nothing a diamond shows: its aspect stays a size.
        assert!(g.aspect > 0.0, "{a:?}: {g:?}");
        for p in probes {
            let (want, got) = (g0.param_at(GradientKind::Diamond, p), g.param_at(GradientKind::Diamond, a * p));
            assert!((want - got).abs() < 1e-9, "{a:?} at {p:?}: {want} vs {got}");
        }
    }
    // Under a shear the corner stays where the vector maps.
    let shear = Affine::new([1.0, 0.0, 0.6, 1.0, 0.0, 0.0]);
    let mut g = g0;
    g.transform(shear, GradientKind::Diamond);
    assert!((g.param_at(GradientKind::Diamond, shear * (c + Vec2::new(30.0, 0.0))) - 1.0).abs() < 1e-9, "{g:?}");
    // Out-of-range numbers: a finite aspect after any transform.
    for bad in [diamond_at(c, 30.0, f64::NAN), diamond_at(c, f64::INFINITY, 1.0), diamond_at(c, 0.0, 1.0)] {
        let mut g = bad;
        g.transform(Affine::rotate(0.4), GradientKind::Diamond);
        assert!(g.aspect.is_finite(), "{g:?}");
    }
}

/// A diamond without a frame (no vector, a flat or a not-finite extent) has no inside: every
/// point is past its edge and takes the last stop. Points that aren't numbers do too.
#[test]
fn a_diamond_with_no_extent_or_bad_numbers_is_its_last_stop() {
    let c = Point::new(50.0, 50.0);
    for g in [
        diamond_at(c, 0.0, 1.0),
        diamond_at(c, 30.0, 0.0),
        diamond_at(c, 30.0, f64::NAN),
        diamond_at(c, f64::INFINITY, 1.0),
        GradientGeom { start: Point::new(f64::NAN, 0.0), ..diamond_at(c, 30.0, 1.0) },
    ] {
        assert!(g.diamond_frame().is_none(), "{g:?}");
        assert!(g.diamond_quadrants(Rect::new(0.0, 0.0, 100.0, 100.0)).is_none(), "{g:?}");
        assert_eq!(g.param_at(GradientKind::Diamond, Point::new(60.0, 40.0)), 1.0, "{g:?}");
    }
    let g = diamond_at(c, 30.0, 1.0);
    assert_eq!(g.param_at(GradientKind::Diamond, Point::new(f64::NAN, 1.0)), 1.0);
    assert!(g.param_at(GradientKind::Diamond, Point::new(f64::INFINITY, 1.0)) >= 1.0);
}

/// The four linear gradients a format without diamond gradients gets, drawn in order, equal the
/// diamond everywhere, and each edge drawn lies on the quadrant drawn before it.
#[test]
fn diamond_quadrants_are_linear_gradients_that_equal_the_diamond() {
    let b = Rect::new(0.0, 0.0, 200.0, 100.0);
    let probes: Vec<Point> = (0..=20).flat_map(|i| (0..=10).map(move |j| Point::new(i as f64 * 10.0 + 0.3, j as f64 * 10.0 + 0.7))).collect();
    // Squashed and turned, stretched twice as tall as wide, and stretched by a shear.
    let mut turned = diamond_at(Point::new(60.0, 40.0), 30.0, 0.5);
    turned.transform(Affine::rotate_about(0.4, Point::new(60.0, 40.0)), GradientKind::Diamond);
    let mut sheared = diamond_at(Point::new(90.0, 50.0), 25.0, 1.0);
    sheared.transform(Affine::new([2.0, 0.0, 0.7, 1.0, -60.0, 0.0]), GradientKind::Diamond);
    for g in [turned, diamond_at(Point::new(100.0, 50.0), 20.0, 2.0), sheared] {
        let quadrants = g.diamond_quadrants(b).expect("a frame");
        for p in &probes {
            // The last quadrant drawn that holds the point paints it.
            let Some((_, linear)) = quadrants.iter().rev().find(|(poly, _)| inside(poly, *p)) else { panic!("{p:?} is in no quadrant") };
            let (want, got) = (g.param_at(GradientKind::Diamond, *p), linear.param_at(GradientKind::Linear, *p));
            assert!((want - got).abs() < 1e-9, "{g:?} at {p:?}: {want} vs {got}");
        }
    }
    let g = turned;
    let quadrants = g.diamond_quadrants(b).expect("a frame");
    // Next to each edge of a quadrant drawn later, on either side, the quadrant drawn before it
    // lies underneath (the first quadrant's edges are covered by the second and the last).
    let frame = g.diamond_frame().expect("a frame");
    for (unit, under) in [
        // The second quadrant's first edge, on the first.
        (Point::new(0.01, 0.5), 0),
        (Point::new(-0.01, 0.5), 0),
        // The third's, on the second.
        (Point::new(-0.5, 0.01), 1),
        (Point::new(-0.5, -0.01), 1),
        // The last's two, on the third and on the first.
        (Point::new(-0.01, -0.5), 2),
        (Point::new(0.01, -0.5), 2),
        (Point::new(0.5, -0.01), 0),
        (Point::new(0.5, 0.01), 0),
    ] {
        assert!(inside(&quadrants[under].0, frame * unit), "{unit:?} lies on quadrant {under}");
    }
}

/// A diamond's pixels (what SVG and PDF draw a dithered or Perceptual one as, and what the canvas
/// draws) follow the squares.
#[test]
fn diamond_pixels_follow_the_squares() {
    let b = Rect::new(0.0, 0.0, 5.0, 5.0);
    let mut g = GradientPaint::new(Gradient::new(GradientKind::Diamond, Gradient::default().stops));
    g.geom = Some(diamond_at(Point::new(2.5, 2.5), 2.5, 1.0));
    let px: Vec<[u8; 4]> = g.pixels(b, b, 5, 5, false, &Color::to_rgb).collect();
    // White at the center, black in the corners, and the same on each side of it.
    assert_eq!((px[2 * 5 + 2], px[0], px[24]), ([255, 255, 255, 255], [0, 0, 0, 255], [0, 0, 0, 255]), "{px:?}");
    assert_eq!(px[2 * 5 + 1], px[2 * 5 + 3]);
    assert_eq!(px[5 + 2], px[3 * 5 + 2]);
    assert_eq!(px[2 * 5 + 1], px[5 + 2]);
}

#[test]
fn spans_keep_copied_ink_links_but_not_derived_colors() {
    let mut ink = GradientStop::new(0.5, Color::cmyk(0.8, 0.1, 0.4, 0.0));
    ink.swatch = Some("Ink".into());
    ink.tint = 0.7;
    let g = Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, Color::BLACK), ink.clone(), GradientStop::new(1.0, Color::WHITE)]);
    for (from, to) in [(0.0, 1.0), (1.0, 0.0), (0.5, 1.0), (0.0, 0.5), (0.5, 0.5)] {
        let span = g.span(from, to);
        let linked: Vec<_> = span.stops.iter().filter(|s| s.swatch.is_some()).collect();
        assert!(!linked.is_empty(), "the copied stop retains its link: {from}..{to}");
        assert!(linked.iter().all(|s| s.swatch == ink.swatch && s.tint == ink.tint));
        assert!(linked.iter().all(|s| s.color.to_rgb().iter().zip(ink.color.to_rgb()).all(|(a, b)| (a - b).abs() < 1e-4)));
        for t in [0.0, 0.25, 0.75, 1.0] {
            let a: [f32; 3] = span.sample(t).0.to_rgb();
            let b = g.sample(from + (to - from) * t).0.to_rgb();
            assert!(a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-4), "slicing preserves the displayed curve");
        }
    }
    let mut coincident = g.clone();
    let mut other_ink = ink.clone();
    other_ink.swatch = Some("Other ink".into());
    coincident.stops.insert(2, other_ink);
    let span = coincident.span(0.0, 1.0);
    let names: Vec<_> = span.stops.iter().filter_map(|s| s.swatch.as_deref()).collect();
    assert_eq!(names, vec!["Ink", "Other ink"], "coincident stops keep separate source identities");
    let derived = g.span(0.1, 0.4);
    assert!(!derived.stops.is_empty(), "a sampled span must contain paint");
    assert!(derived.stops.iter().all(|s| s.swatch.is_none()), "sampled colors have no source link");
    let empty = Gradient::new(GradientKind::Linear, vec![]).span(0.2, 0.8);
    assert!(!empty.stops.is_empty(), "an empty source still produces a constant fallback span");
    assert!(empty.stops.iter().all(|s| s.swatch.is_none()));
}

#[test]
fn indexed_ramps_keep_the_first_matching_span() {
    for offsets in [
        [0.0, 0.6, 0.3, 0.6, 0.6, 0.9, 0.8, 1.0],
        [0.0, f32::NAN, 0.3, 0.6, 0.6, 0.9, 0.8, 1.0],
        [0.0, f32::NEG_INFINITY, 0.3, 0.6, f32::INFINITY, 0.9, 0.8, 1.0],
    ] {
        let stops: Vec<_> = offsets.iter().enumerate().map(|(i, t)| (*t, [i as f32 / 8.0, 1.0])).collect();
        let ramp = Ramp::from_stops(stops.clone());
        for t in [-1.0, 0.0, 0.2, 0.6, 0.60001, 0.8, 0.9, 1.0, 2.0, f32::NAN] {
            let expected = if t.partial_cmp(&stops[0].0) != Some(std::cmp::Ordering::Greater) {
                stops[0].1
            } else if let Some(w) = stops.windows(2).find(|w| t <= w[1].0) {
                let ((a, ca), (b, cb)) = (w[0], w[1]);
                let u = if b > a { (t - a) / (b - a) } else { 1.0 };
                std::array::from_fn(|k| ca[k] + (cb[k] - ca[k]) * u)
            } else {
                stops.last().unwrap().1
            };
            let actual = ramp.at(t);
            for k in 0..expected.len() {
                assert!(actual[k] == expected[k] || (actual[k].is_nan() && expected[k].is_nan()), "at {t}, channel {k}");
            }
        }
    }
    assert_eq!(Ramp::<4>::from_stops(vec![]).at(0.5), [0.0; 4]);
    let single = Ramp::from_stops(vec![(0.5, [0.3, 0.7])]);
    assert_eq!(single.at(2.0), single.at(-1.0));
    let many = Ramp::from_stops((0..16000).map(|i| (i as f32 / 15999.0, [i as f32, 1.0])).collect());
    RAMP_COMPARISONS.with(|n| n.set(0));
    assert!(many.at(0.999)[0] > many.at(0.5)[0]);
    assert!(RAMP_COMPARISONS.with(std::cell::Cell::get) < 40, "span lookup is logarithmic");
}
