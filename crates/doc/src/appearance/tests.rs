use super::*;

#[test]
fn hidden_attributes_show_again() {
    let mut a = Appearance::default_art();
    assert!(!a.has_hidden() && !a.show_all());
    a.stroke_mut().unwrap().visible = false;
    a.items[0].effects_mut().push(Effect { id: "distort.roughen".into(), params: serde_json::Value::Null, visible: false });
    assert!(a.has_hidden());
    assert!(a.show_all());
    assert!(!a.has_hidden() && a.items.iter().all(AppearanceItem::visible) && a.items[0].effects()[0].visible);
}

#[test]
fn basic_appearance() {
    let a = Appearance::default_art();
    assert!(a.is_basic());
    assert_eq!(a.fill_paint(), Paint::solid(Color::WHITE));
    assert_eq!(a.stroke_width(), 1.0);
}

#[test]
fn rebase_moves_fills_by_the_box_and_strokes_by_their_inflated_box() {
    use craft_geom::{Point, Rect};
    use vectorcraft_color::{Gradient, GradientGeom, GradientPaint};
    let placed = |x: f64| {
        let mut g = GradientPaint::new(Gradient::default());
        g.geom = Some(GradientGeom { start: Point::new(x, 0.0), end: Point::new(x + 10.0, 0.0), aspect: 1.0, focal: None });
        Paint::Gradient(Box::new(g))
    };
    let mut a = Appearance::basic(placed(0.0), placed(-5.0), 10.0);
    a.rebase_gradients(Rect::new(0.0, 0.0, 100.0, 100.0), Rect::new(100.0, 0.0, 300.0, 100.0));
    let start = |p: Paint| match p {
        Paint::Gradient(g) => g.geom.unwrap().start,
        _ => panic!("a gradient"),
    };
    // The fill's start stays on the left edge; the stroke's on its inflated box's (−5 → 95).
    assert_eq!((start(a.fill_paint()), start(a.stroke_paint())), (Point::new(100.0, 0.0), Point::new(95.0, 0.0)));
}

/// A style's gradient that names no swatch is the one of an object whose fitted gradient names one;
/// not when the object's is placed, the style's names another or their angles differ.
#[test]
fn a_style_is_the_one_of_an_object_that_names_a_swatch() {
    use craft_geom::Point;
    use vectorcraft_color::{Gradient, GradientGeom, GradientPaint};
    let filled = |swatch: Option<&str>, edit: &dyn Fn(&mut GradientPaint)| {
        let mut g = GradientPaint::new(Gradient::default());
        g.swatch = swatch.map(Into::into);
        edit(&mut g);
        Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 0.0)
    };
    let (plain, named) = (filled(None, &|_| {}), filled(Some("Sky"), &|_| {}));
    assert!(plain.is_style_of(&plain) && plain.is_style_of(&named));
    assert!(!named.is_style_of(&plain) && !filled(Some("Sun"), &|_| {}).is_style_of(&named));
    assert!(!plain.is_style_of(&filled(Some("Sky"), &|g| g.angle = 30.0)));
    let geom = GradientGeom { start: Point::new(0.0, 0.0), end: Point::new(10.0, 0.0), aspect: 1.0, focal: None };
    let placed = filled(Some("Sky"), &|g| g.geom = Some(geom));
    assert!(!plain.is_style_of(&placed) && !filled(None, &|g| g.geom = Some(geom)).is_style_of(&placed));
}

/// The gradients kept for a print plate follow a move between boxes and a warp of the linear
/// gradients, when the fill and stroke themselves have no gradient.
#[test]
fn plate_sources_follow_boxes_and_warps() {
    use craft_geom::{Affine, Point, Rect};
    use vectorcraft_color::{Gradient, GradientGeom, GradientPaint};
    let placed = |x: f64| {
        let mut g = GradientPaint::new(Gradient::default());
        g.geom = Some(GradientGeom { start: Point::new(x, 0.0), end: Point::new(x + 10.0, 0.0), aspect: 1.0, focal: None });
        Some(Box::new(Paint::Gradient(Box::new(g))))
    };
    let mut a = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 10.0);
    a.fill_mut().unwrap().plate_source = placed(0.0);
    a.stroke_mut().unwrap().plate_source = placed(-5.0);
    let starts = |a: &Appearance| a.drawing_gradients().map(|g| g.geom.unwrap().start).collect::<Vec<_>>();
    let (from, to) = (Rect::new(0.0, 0.0, 100.0, 100.0), Rect::new(100.0, 0.0, 300.0, 100.0));
    a.rebase_gradients(from, to);
    assert_eq!(starts(&a), [Point::new(100.0, 0.0), Point::new(95.0, 0.0)]);
    a.warp_linear_gradients(to, &|_| Affine::translate((0.0, 7.0)));
    assert_eq!(starts(&a), [Point::new(100.0, 7.0), Point::new(95.0, 7.0)]);
}

#[test]
fn items_by_index() {
    let mut a = Appearance::default_art();
    a.items.push(AppearanceItem::Fill(FillLayer::new(Paint::None)));
    // [Fill white, Stroke black, Fill none]
    assert_eq!(a.fill_at(None).unwrap().paint, Paint::None);
    assert_eq!(a.fill_at(Some(0)).unwrap().paint, Paint::solid(Color::WHITE));
    assert!(a.fill_at(Some(1)).is_none() && a.stroke_at(Some(0)).is_none() && a.fill_at(Some(9)).is_none());
    assert_eq!(a.item_of_kind(Some(1), false), Some(1));
    assert_eq!(a.item_of_kind(Some(1), true), None);
    assert_eq!(a.fill_for(Some(1)).unwrap().paint, Paint::None);
    assert!(a.set_fill_at(Some(0), Paint::solid(Color::BLACK)));
    assert!(!a.set_stroke_at(Some(0), Paint::None));
    assert_eq!(a.fill_at(Some(0)).unwrap().paint, Paint::solid(Color::BLACK));
    a.effects_mut(Some(1)).unwrap().push(Effect { id: "distort.roughen".into(), params: serde_json::Value::Null, visible: true });
    assert_eq!(a.effects_at(Some(1)).unwrap().len(), 1);
    assert!(a.effects_at(None).unwrap().is_empty() && a.effects_mut(Some(3)).is_none());
    assert_eq!((a.items[1].kind_name(), a.items[2].kind_name()), ("stroke", "fill"));
}

#[test]
fn basic_means_one_plain_fill_and_stroke() {
    let stroke = || AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 1.0));
    let mut a = Appearance { items: vec![stroke(), stroke()], ..Appearance::default() };
    assert!(!a.is_basic(), "two strokes");
    a.items.pop();
    assert!(a.is_basic() && Appearance::default().is_basic());
    let mut b = Appearance::default_art();
    b.stroke_mut().unwrap().visible = false;
    assert!(!b.is_basic(), "a hidden stroke");
    let mut c = Appearance::default_art();
    c.fill_mut().unwrap().opacity = 0.5;
    assert!(!c.is_basic(), "fill opacity");
    let mut d = Appearance::default_art();
    d.items.push(AppearanceItem::Fill(FillLayer::new(Paint::None)));
    assert!(!d.is_basic(), "two fills");
    let mut e = Appearance::default_art();
    e.effects.push(Effect { id: "distort.roughen".into(), params: serde_json::Value::Null, visible: true });
    assert!(!e.is_basic(), "an effect");
}

#[test]
fn drawn_fills_and_strokes_count_every_row() {
    let fill = |p: Paint| AppearanceItem::Fill(FillLayer::new(p));
    let stroke = |p: Paint, w: f64| AppearanceItem::Stroke(StrokeLayer::new(p, w));
    let black = || Paint::solid(Color::BLACK);
    assert!(!Appearance::default().has_drawn_fill() && !Appearance::default().has_drawn_stroke());
    // A painted lower row draws under an unpainted top row.
    let a = Appearance { items: vec![fill(black()), stroke(black(), 2.0), fill(Paint::None), stroke(Paint::None, 1.0)], ..Appearance::default() };
    assert!(a.has_drawn_fill() && a.has_drawn_stroke());
    // A hidden painted row, a zero opacity or a zero weight draws nothing.
    let mut b = Appearance { items: vec![fill(black()), stroke(black(), 2.0)], ..Appearance::default() };
    b.fill_mut().unwrap().visible = false;
    b.stroke_mut().unwrap().visible = false;
    assert!(!b.has_drawn_fill() && !b.has_drawn_stroke());
    let mut c = Appearance::default_art();
    c.fill_mut().unwrap().opacity = 0.0;
    c.stroke_mut().unwrap().opacity = 0.0;
    assert!(!c.has_drawn_fill() && !c.has_drawn_stroke());
    let d = Appearance::basic(Paint::None, black(), 0.0);
    assert!(!d.has_drawn_fill() && !d.has_drawn_stroke());
}

/// A stroke of no weight paints the members of a container when its Rasterize paints on white, and
/// not with a clear background or when it is hidden.
#[test]
fn a_white_rasterize_on_a_stroke_of_no_weight_paints_members() {
    for (background, visible, paints) in [("white", true, true), ("transparent", true, false), ("white", false, false)] {
        let mut a = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.0);
        let stroke = a.stroke_mut().unwrap();
        stroke.visible = visible;
        stroke.effects.push(Effect { id: "rasterize".into(), params: serde_json::json!({"background": background}), visible: true });
        assert_eq!(a.paints_members(), paints, "{background}, visible {visible}");
    }
}

#[test]
fn a_weightless_strokes_svg_filter_needs_a_primitive_that_creates_pixels() {
    let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.0);
    let filter = r#"<filter id="f"><feFlood/></filter>"#;
    let padding = crate::SvgFilter::MAX_XML - filter.len();
    let picture = |length: usize| format!(r#"<filter id="f"><feImage href="data:{}"/></filter>"#, "A".repeat(length - "data:".len()));
    let payload = "A".repeat(padding);
    for (params, paints) in [
        (serde_json::json!({"xml": picture(crate::SvgFilter::MAX_PICTURES)}), true),
        (serde_json::json!({"xml": picture(crate::SvgFilter::MAX_PICTURES + 1)}), false),
        // Only the links of images count as pictures.
        (serde_json::json!({"xml": filter.replace("<feFlood", &format!(r#"<!-- <feImage href="data:{payload}"/> --><feFlood"#))}), false),
        (serde_json::json!({"xml": filter.replace("<feFlood", &format!(r#"<feImage result='href="data:{payload}"'/><feFlood"#))}), false),
        (serde_json::json!({"xml": filter.replace("<feFlood", &format!(r#"<feImage data-href="data:{payload}"/><feFlood"#))}), false),
        (serde_json::json!({"xml": filter.replace("<feFlood", &format!(r#"<feImage hrefx="data:{payload}"/><feFlood"#))}), false),
        (serde_json::json!({}), false),
        (serde_json::json!({"xml": "<filtering/>"}), false),
        (serde_json::json!({"xml": r#"<filter id="f"><feGaussianBlur stdDeviation="2"/></filter>"#}), false),
        (serde_json::json!({"xml": r#"<filter id="f"><feBlend in2="SourceGraphic"/></filter>"#}), false),
        (serde_json::json!({"xml": r#"<s:filter id="f"><s:feFlood/></s:filter>"#}), true),
        (serde_json::json!({"xml": filter}), true),
        (serde_json::json!({"xml": format!("{}{filter}", " ".repeat(padding))}), true),
        (serde_json::json!({"xml": format!("{}{filter}", " ".repeat(padding + 1))}), false),
    ] {
        appearance.stroke_mut().unwrap().effects = vec![Effect { id: Appearance::SVG_FILTER.into(), params, visible: true }];
        assert_eq!(appearance.items.iter().any(AppearanceItem::paints_without_input), paints);
        assert_eq!(appearance.paints_members(), paints);
    }
}

/// With an outline that has an area, Create Clipping Mask keeps the white image inside it, and
/// without one nothing is left. An effect that is not read paints nothing.
#[test]
fn a_clipping_mask_keeps_a_white_image_where_the_outline_has_an_area() {
    let effect = |id: &str, params: serde_json::Value| Effect { id: id.into(), params, visible: true };
    let masked = [effect("rasterize", serde_json::json!({"background": "white", "clippingMask": true}))];
    assert!(effects_paint_without_input(&masked, true, |_| true, |_| false));
    assert!(!effects_paint_without_input(&masked, false, |_| true, |_| false));
    let black = Paint::solid(Color::BLACK);
    let fill = AppearanceItem::Fill(FillLayer { opacity: 0.0, ..FillLayer::new(black.clone()) });
    let stroke = |width| AppearanceItem::Stroke(StrokeLayer { opacity: 0.0, ..StrokeLayer::new(black.clone(), width) });
    for (mut item, paints) in [(fill, true), (stroke(1.0), true), (stroke(0.0), false)] {
        item.effects_mut().extend_from_slice(&masked);
        let appearance = Appearance { items: vec![item], ..Appearance::default() };
        assert_eq!(appearance.paints_members(), paints);
    }
    let filter = [effect("svg.filter", serde_json::json!({}))];
    assert!(effects_paint_without_input(&filter, false, |_| true, |_| false));
    assert!(!effects_paint_without_input(&filter, false, |_| false, |_| false));
}

/// Rasterize effects count apart across a Transform effect that places their image. With Transform
/// Objects off they share one limit. They also share one limit when a Rasterize clips art without
/// an area, so a clip past the limit leaves the filter's pixels.
#[test]
fn rasterize_effects_after_a_transform_count_apart() {
    let effect = |id: &str, params: serde_json::Value| Effect { id: id.into(), params, visible: true };
    let clear = vec![effect("rasterize", serde_json::json!({})); MAX_RASTERIZE];
    let moved = effect("distort.transform", serde_json::json!({"moveH": 10}));
    let white = [vec![effect("rasterize", serde_json::json!({"background": "white"})), moved.clone()], clear.clone()].concat();
    let clip = effect("rasterize", serde_json::json!({"clippingMask": true}));
    let clipped = [vec![effect("svg.filter", serde_json::json!({})), clip, moved], clear].concat();
    for area in [true, false] {
        assert!(effects_paint_without_input(&white, area, |_| true, |_| true), "a white image, area {area}");
        assert!(effects_paint_without_input(&clipped, area, |_| true, |_| true), "a clip past the limit, area {area}");
    }
    let mut fill = AppearanceItem::Fill(FillLayer { opacity: 0.0, effects: white, ..FillLayer::new(Paint::solid(Color::BLACK)) });
    assert!(fill.paints_without_input());
    fill.effects_mut()[1].params = serde_json::json!({"objects": false, "moveH": 10});
    assert!(!fill.paints_without_input());
}

/// Feather and Inner Glow on a stroke cut to what it paints, so a Transform effect there places no
/// image and all the Rasterize effects share one limit. On a fill, or hidden, they do not.
#[test]
fn rasterize_effects_of_a_stroke_cut_to_its_paint_share_one_limit() {
    let effect = |id: &str, params: serde_json::Value| Effect { id: id.into(), params, visible: true };
    for id in ["stylize.feather", "stylize.innerGlow"] {
        let mut effects = vec![
            effect("rasterize", serde_json::json!({"background": "white"})),
            effect("distort.transform", serde_json::json!({"moveH": 10})),
            effect(id, serde_json::json!({})),
        ];
        effects.extend(std::iter::repeat_n(effect("rasterize", serde_json::json!({})), MAX_RASTERIZE));
        let black = || Paint::solid(Color::BLACK);
        let fill = AppearanceItem::Fill(FillLayer { effects: effects.clone(), ..FillLayer::new(black()) });
        assert!(fill.paints_without_input(), "{id} on a fill");
        for width in [0.0, 2.0] {
            let mut stroke = AppearanceItem::Stroke(StrokeLayer { effects: effects.clone(), ..StrokeLayer::new(black(), width) });
            assert!(!stroke.paints_without_input(), "{id} on a {width} pt stroke");
            stroke.effects_mut()[2].visible = false;
            assert!(stroke.paints_without_input(), "{id}, hidden, on a {width} pt stroke");
        }
    }
}

#[test]
fn set_creates_missing() {
    let mut a = Appearance::default();
    a.set_fill(Paint::solid(Color::BLACK));
    a.set_stroke(Paint::solid(Color::WHITE));
    assert_eq!(a.items.len(), 2);
    assert!(matches!(a.items[0], AppearanceItem::Fill(_)));
}

/// #852: pen pressure is kept simplified along the stroke and read back by position.
#[test]
fn pressure_profile_samples_simplify_and_interpolate() {
    // A steady ramp keeps only its ends; a bump keeps its peak.
    let ramp = PressureProfile::from_samples((0..=100).map(|i| (i as f64 / 100.0, i as f64 / 100.0))).unwrap();
    assert_eq!(ramp.points, vec![(0.0, 0.0), (1.0, 1.0)]);
    assert!((ramp.at(0.25) - 0.25).abs() < 1e-9);
    let bump = PressureProfile::from_samples([(0.0, 0.2), (0.3, 0.2), (0.5, 0.9), (0.7, 0.2), (1.0, 0.2)]).unwrap();
    assert!(bump.points.contains(&(0.5, 0.9)) && (bump.at(0.4) - 0.55).abs() < 1e-9, "{bump:?}");
    // Junk is clamped or dropped; positions never go back; nothing at all is no profile.
    let junk = PressureProfile::from_samples([(f64::NAN, 0.5), (0.5, 7.0), (0.2, -1.0), (2.0, f64::INFINITY)]).unwrap();
    assert_eq!(junk.points, vec![(0.5, 1.0), (0.5, 0.0)]);
    assert!(PressureProfile::from_samples([(f64::NAN, 0.5)]).is_none());
    assert_eq!(PressureProfile::default().at(0.3), PressureProfile::MID);
    // A long noisy stroke stays bounded.
    let noisy = PressureProfile::from_samples((0..1_000_000).map(|i| (i as f64 / 1e6, (i % 2) as f64))).unwrap();
    assert!(noisy.points.len() <= PressureProfile::MAX_POINTS);
    // Out-of-order points (a hand-edited file) still read within 0..1.
    let odd = PressureProfile { points: vec![(1.0, 5.0), (0.0, -3.0)] };
    assert!((0.0..=1.0).contains(&odd.at(0.5)));
}

#[test]
fn pressure_profile_extends_and_reverses() {
    let old = PressureProfile { points: vec![(0.0, 0.0), (1.0, 1.0)] };
    let added = PressureProfile { points: vec![(0.0, 1.0), (1.0, 0.0)] };
    // A 30 pt path continued by 10 pt: its ramp fills the first three quarters.
    let joined = PressureProfile::extended(Some(&old), 30.0, Some(&added), 10.0).unwrap();
    assert!((joined.at(0.75) - 1.0).abs() < 1e-9 && (joined.at(0.375) - 0.5).abs() < 1e-9 && joined.at(1.0) == 0.0, "{joined:?}");
    // A side without pressure is half way.
    let half = PressureProfile::extended(None, 10.0, Some(&added), 10.0).unwrap();
    assert_eq!(half.at(0.25), PressureProfile::MID);
    assert!(PressureProfile::extended(None, 10.0, None, 10.0).is_none());
    assert_eq!(PressureProfile::extended(Some(&old), 0.0, None, f64::NAN), Some(old.clone()));
    assert_eq!(old.reversed().points, vec![(0.0, 1.0), (1.0, 0.0)]);
}

/// #764: a pen's bearing or barrel rotation is kept the shorter way round between samples, so
/// 170° then −170° turns through 180°, not through 0°.
#[test]
fn angle_profiles_join_samples_the_shorter_way_round() {
    let across = AngleProfile::from_samples([(0.0, 170.0), (1.0, -170.0)]).unwrap();
    assert_eq!(across.points, vec![(0.0, 170.0), (1.0, 190.0)]);
    assert_eq!(across.at(0.5), 180.0);
    assert!((across.at(0.75) + 175.0).abs() < 1e-9, "{}", across.at(0.75));
    // Turns past a whole turn keep counting, and read back within −180..180°.
    let spin = AngleProfile::from_samples((0..=40).map(|i| (f64::from(i) / 40.0, f64::from(i * 30) - 180.0))).unwrap();
    assert!((spin.points.last().unwrap().1 - 1380.0).abs() < 1e-9, "{spin:?}");
    assert!((spin.at(1.0) + 60.0).abs() < 1e-9 && spin.points.len() == 2, "{spin:?}");
    // Half a turn goes counter-clockwise, whichever way its two ends round.
    for from in [0.0, 0.02, -0.02, 90.01, -90.01, 179.98, -359.98] {
        for to in [from + 180.0, from - 180.0] {
            let half = AngleProfile::from_samples([(0.0, from), (1.0, to)]).unwrap();
            assert!((half.points[1].1 - half.points[0].1 - 180.0).abs() < 1e-9, "{from}° to {to}°: {half:?}");
        }
    }
    // A sample at ±180° reads exactly that after others, on the side it was reached from.
    let to_the_end = AngleProfile::from_samples([(0.0, -90.01), (1.0, -180.0)]).unwrap();
    assert_eq!((to_the_end.points[1].1, to_the_end.at(1.0)), (-180.0, 180.0));
    // Junk is dropped; nothing at all is no profile, and no profile reads 0°.
    let junk = AngleProfile::from_samples([(f64::NAN, 5.0), (0.5, f64::INFINITY), (0.2, 400.0)]).unwrap();
    assert_eq!(junk.points, vec![(0.2, 40.0)]);
    assert!(AngleProfile::from_samples([(0.5, f64::NAN)]).is_none());
    assert_eq!(AngleProfile::default().at(0.3), 0.0);
    let noisy = AngleProfile::from_samples((0..1_000_000).map(|i| (f64::from(i) / 1e6, f64::from(i % 2) * 90.0))).unwrap();
    assert!(noisy.points.len() <= PressureProfile::MAX_POINTS);
    // Continued: the old part, then the new one; a side without an angle is 0°. Reversed, the
    // angles stay what they were.
    let old = AngleProfile { points: vec![(0.0, 90.0), (1.0, 90.0)] };
    let joined = AngleProfile::extended(Some(&old), 30.0, None, 10.0).unwrap();
    assert!((joined.at(0.5) - 90.0).abs() < 1e-9 && joined.at(1.0) == 0.0, "{joined:?}");
    assert!(AngleProfile::extended(None, 10.0, None, 10.0).is_none());
    assert_eq!(AngleProfile::extended(Some(&old), 0.0, None, 0.0), Some(old.clone()));
    assert_eq!(across.reversed().points, vec![(0.0, 190.0), (1.0, 170.0)]);
    // A part that turned more than half a turn between two of its samples keeps that turn when
    // the path is continued, and so does the new part.
    let quarter_turns = AngleProfile::from_samples([(0.0, 0.0), (1.0 / 3.0, 90.0), (2.0 / 3.0, 180.0), (1.0, 270.0)]).unwrap();
    assert_eq!(quarter_turns.points, vec![(0.0, 0.0), (1.0, 270.0)]);
    let added = AngleProfile { points: vec![(0.0, -80.0), (1.0, 280.0)] };
    let joined = AngleProfile::extended(Some(&quarter_turns), 10.0, Some(&added), 10.0).unwrap();
    assert!((joined.at(0.25) - 135.0).abs() < 1e-9, "{joined:?}");
    assert!((joined.at(0.75) - 100.0).abs() < 1e-9, "{joined:?}");
}

/// Strokes saved before pen pressure load as they were, and are written without it.
#[test]
fn strokes_without_pressure_round_trip_unchanged() {
    let json = serde_json::to_value(StrokeLayer::new(Paint::None, 2.0)).unwrap();
    for key in ["pressure", "tilt", "bearing", "rotation", "wheel"] {
        assert!(json.get(key).is_none(), "{key}");
    }
    let st: StrokeLayer = serde_json::from_value(json).unwrap();
    assert_eq!(st.pressure, None);
    let pressed = StrokeLayer { pressure: Some(PressureProfile::sample()), ..st };
    let back: StrokeLayer = serde_json::from_value(serde_json::to_value(&pressed).unwrap()).unwrap();
    assert_eq!(back, pressed);
    let mut ap = Appearance::basic(Paint::None, Paint::None, 1.0);
    ap.stroke_mut().unwrap().pressure = Some(PressureProfile::sample());
    assert_eq!(ap.without_pressure().stroke().unwrap().pressure, None);
    // The pen's tilt, bearing, rotation and wheel load, save and stay behind the same way.
    let posed = StrokeLayer {
        tilt: Some(PressureProfile::sample()),
        bearing: Some(AngleProfile::sample()),
        rotation: Some(AngleProfile { points: vec![(0.0, -45.0)] }),
        wheel: Some(PressureProfile { points: vec![(0.0, 0.25), (1.0, 0.75)] }),
        ..back
    };
    assert_eq!(serde_json::to_value(&posed).unwrap()["wheel"], serde_json::json!({"points": [[0.0, 0.25], [1.0, 0.75]]}));
    let again: StrokeLayer = serde_json::from_value(serde_json::to_value(&posed).unwrap()).unwrap();
    assert_eq!(again, posed);
    let mut ap = Appearance::basic(Paint::None, Paint::None, 1.0);
    *ap.stroke_mut().unwrap() = posed;
    let st = ap.without_pressure().stroke().cloned().unwrap();
    assert_eq!((st.pressure, st.tilt, st.bearing, st.rotation, st.wheel), (None, None, None, None, None));
}

/// The subpath of a stroke's end arrowhead is saved only when it is named, and stays behind when
/// the stroke moves to other art. An index past the path's subpaths means the last one.
#[test]
fn a_strokes_end_arrow_subpath_round_trips_and_stays_with_its_path() {
    let plain = StrokeLayer::new(Paint::None, 2.0);
    let json = serde_json::to_value(&plain).unwrap();
    assert!(json.get("end_arrow_subpath").is_none(), "{json}");
    assert_eq!(serde_json::from_value::<StrokeLayer>(json).unwrap(), plain);
    let named = StrokeLayer { end_arrow_subpath: Some(1), ..plain.clone() };
    let back: StrokeLayer = serde_json::from_value(serde_json::to_value(&named).unwrap()).unwrap();
    assert_eq!(back, named);
    assert_eq!([0, 1, 2, 3].map(|n| named.end_arrow_index(n)), [0, 0, 1, 1]);
    assert_eq!([0, 1, 3].map(|n| plain.end_arrow_index(n)), [0, 0, 2]);
    let mut ap = Appearance::basic(Paint::None, Paint::None, 1.0);
    *ap.stroke_mut().unwrap() = named;
    assert_eq!(ap.without_pressure().stroke().unwrap().end_arrow_subpath, None);
}

/// The Lens profile's widths at its middle, a quarter of the way along and past its end.
#[test]
fn profile_interp() {
    let p = WidthProfile::lens();
    assert_eq!(p.at(0.5), (1.0, 1.0));
    // Half way up the lens the width curves above the straight ramp (0.5), flattening into its
    // widest point.
    assert_eq!(p.at(0.25), (0.625, 0.625));
    assert_eq!(p.at(2.0), (0.0, 0.0));
}

/// The width runs smoothly between points: it passes through them, has one slope either side
/// of one, and never overshoots the widths its points set.
#[test]
fn profile_is_smooth_between_points() {
    let p = [(0.0, 1.0, 2.0), (0.5, 0.2, 2.0), (1.0, 1.0, 2.0)];
    assert!((WidthProfile::at_points(&p, 0.5).0 - 0.2).abs() < 1e-12);
    let slope = |t: f64| (WidthProfile::at_points(&p, t + 1e-6).0 - WidthProfile::at_points(&p, t - 1e-6).0) / 2e-6;
    // A local minimum at the middle point is flat there, so the two sides agree.
    assert!(slope(0.5).abs() < 1e-3, "{}", slope(0.5));
    for k in 0..=100 {
        let w = WidthProfile::at_points(&p, k as f64 / 100.0).0;
        assert!((0.2..=1.0).contains(&w), "{w} at {k}");
    }
    // The side with no points of its own stays flat.
    for k in 0..=100 {
        assert!((WidthProfile::at_points(&p, k as f64 / 100.0).1 - 2.0).abs() < 1e-12);
    }
}

/// A run with only two points takes its secant as both end slopes, so it stays a straight
/// taper on each side instead of becoming a smoothstep.
#[test]
fn profile_two_point_runs_are_linear() {
    let p = [(0.0, 0.0, 1.0), (1.0, 1.0, 0.0)];
    for k in 0..=100 {
        let t = k as f64 / 100.0;
        let (l, r) = WidthProfile::at_points(&p, t);
        assert!((l - t).abs() < 1e-12, "left {l} at {t}");
        assert!((r - (1.0 - t)).abs() < 1e-12, "right {r} at {t}");
    }
}

/// The lens swells above a straight line between its points: a quarter of the way along it is
/// 0.625, easing flat into its widest point rather than rising at a constant rate.
#[test]
fn profile_lens_is_convex() {
    let p = WidthProfile::lens();
    assert!((p.at(0.25).0 - 0.625).abs() < 1e-12);
    assert!((p.at(0.75).0 - 0.625).abs() < 1e-12);
    for k in 1..25 {
        let t = k as f64 / 100.0;
        assert!(p.at(t).0 > 2.0 * t, "{} at {t}", p.at(t).0);
        assert!(p.at(1.0 - t).0 > 2.0 * t, "{} at {}", p.at(1.0 - t).0, 1.0 - t);
    }
}

/// A step still steps, and the smooth runs either side meet it flat.
#[test]
fn profile_steps_stay_steps() {
    let p = [(0.0, 1.0, 1.0), (0.5, 1.0, 1.0), (0.5, 2.0, 2.0), (1.0, 2.0, 2.0)];
    assert_eq!(WidthProfile::at_points(&p, 0.5), (1.0, 1.0));
    assert_eq!(WidthProfile::at_points(&p, 0.5 + 1e-6), (2.0, 2.0));
    assert_eq!(WidthProfile::at_points(&p, 0.5 - 1e-6), (1.0, 1.0));
    assert_eq!(WidthProfile::at_points(&p, 0.25), (1.0, 1.0));
    assert_eq!(WidthProfile::at_points(&p, 0.75), (2.0, 2.0));
}

/// Moving a point only reshapes the segments beside it (local influence), not the whole path.
#[test]
fn profile_points_only_affect_the_curve_around_them() {
    // A monotone run, so no neighbouring slope is held flat by a local extremum.
    let a = [(0.0, 0.0, 0.0), (0.25, 0.3, 0.3), (0.5, 0.5, 0.5), (0.75, 0.7, 0.7), (1.0, 1.0, 1.0)];
    let mut b = a;
    b[3] = (0.75, 0.9, 0.9);
    // Moving p[3] changes the slopes at p[2] and p[3], so p[1] and p[4] also shape the
    // curve: nothing before p[1] may move.
    for k in 0..=24 {
        let t = k as f64 / 100.0;
        assert_eq!(WidthProfile::at_points(&a, t), WidthProfile::at_points(&b, t), "at {t}");
    }
    assert_ne!(WidthProfile::at_points(&a, 0.3), WidthProfile::at_points(&b, 0.3));
}

#[test]
fn profile_presets_round_trip_their_ids() {
    for p in WidthProfile::PRESETS {
        let prof = WidthProfile::preset(p.id).unwrap();
        assert_eq!(prof.preset_id(), Some(p.id));
        assert_eq!(WidthProfile::id_of(Some(&prof)), p.id);
    }
    assert_eq!(WidthProfile::id_of(None), "uniform");
    assert_eq!(WidthProfile::id_of(Some(&WidthProfile { points: vec![(0.0, 0.3, 0.3)] })), "custom");
    assert!(WidthProfile::preset("nope").is_none());
    assert_eq!(WidthProfile::lens().points, vec![(0.0, 0.0, 0.0), (0.5, 1.0, 1.0), (1.0, 0.0, 0.0)]);
}

#[test]
fn arrowhead_names_are_stable_and_every_one_is_listed_once() {
    // Saved files store these names: they may only ever be appended to.
    const SAVED: [&str; 42] = [
        "Triangle",
        "TriangleOpen",
        "Circle",
        "CircleOpen",
        "Square",
        "SquareOpen",
        "Bar",
        "Diamond",
        "Arrow",
        "ArrowOpen",
        "Barbed",
        "HalfArrowLeft",
        "HalfArrowRight",
        "Concave",
        "DoubleBar",
        "Feather",
        "DotOnBar",
        "Chevron",
        "DoubleArrow",
        "Target",
        "Star",
        "Cross",
        "Plus",
        "Hexagon",
        "HexagonOpen",
        "Tag",
        "TagOpen",
        "HalfCircle",
        "Drop",
        "Slash",
        "DoubleSlash",
        "DiamondOpen",
        "TriangleReverse",
        "Swallowtail",
        "Bracket",
        "Fork",
        "Leaf",
        "Kite",
        "TriangleBar",
        "Oval",
        "LineArrow",
        "NotchedArrow",
    ];
    for name in SAVED {
        let a: Arrowhead = serde_json::from_value(serde_json::json!(name)).unwrap();
        assert_eq!(serde_json::to_value(&a).unwrap(), name);
        assert_eq!(Arrowhead::ALL.iter().filter(|x| **x == a).count(), 1, "{name} in the menu once");
    }
    let labels: std::collections::HashSet<&str> = Arrowhead::ALL.iter().map(|a| a.label()).collect();
    assert_eq!(labels.len(), Arrowhead::ALL.len(), "labels are distinct");
}

/// A custom head: a triangle from its tip back 3 units, 2 units right and 1 left of its line.
fn custom_head() -> Arrowhead {
    use craft_geom::{PathData, Point, SubPath};
    let path = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(3.0, 2.0), Point::new(3.0, -1.0)], true));
    Arrowhead::Custom(std::sync::Arc::new(CustomArrowhead::new("Wedge".into(), path)))
}

#[test]
fn custom_arrowheads_carry_their_art_and_measure_it() {
    let head = custom_head();
    assert_eq!((head.name(), head.label()), ("Wedge", "Custom"));
    assert_eq!(head.reach(), 3.0f64.hypot(2.0));
    assert_eq!(head.half_width(), 2.0);
    let Arrowhead::Custom(c) = &head else { panic!("custom") };
    assert_eq!(c.stop(), 1.5, "the line stops halfway along the head");
    // A head with a stop of its own (an Illustrator file's arrowhead) keeps it, saved and read back.
    let stopped = (**c).clone().with_stop(0.5);
    assert_eq!(stopped.stop(), 0.5);
    let back: CustomArrowhead = serde_json::from_value(serde_json::to_value(&stopped).unwrap()).unwrap();
    assert_eq!(back, stopped);
    assert!(!serde_json::to_string(&**c).unwrap().contains("stop"), "a head without one writes none");
    for odd in [f64::NAN, -0.5, CustomArrowhead::MAX_UNITS + 1.0] {
        assert_eq!((**c).clone().with_stop(odd).stop(), 1.5, "{odd} is left out");
    }
    // Saved with the stroke, art and all, beside the built-in heads' names.
    let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 2.0);
    (st.start_arrow, st.end_arrow) = (Some(Arrowhead::Triangle), Some(head.clone()));
    let json = serde_json::to_value(&st).unwrap();
    assert_eq!(json["start_arrow"], "Triangle");
    assert_eq!(json["end_arrow"]["Custom"]["name"], "Wedge");
    let back: StrokeLayer = serde_json::from_value(json).unwrap();
    assert_eq!(back, st);
    // Extended, the tip sits the stop past the end point; on it, only the reach counts.
    assert_eq!(head.length(), 1.5 + head.reach());
    assert_eq!(st.head_reach(true), head.length() * 2.0 + 1.0);
    st.arrow_align = ArrowAlign::Tip;
    assert_eq!(st.head_reach(true), head.reach() * 2.0 + 1.0);
}

#[test]
fn custom_arrowheads_out_of_bounds_draw_nothing() {
    let Arrowhead::Custom(c) = custom_head() else { panic!("custom") };
    let mut path = c.path.clone();
    path.subpaths[0].anchors[1] = craft_geom::Anchor::corner(craft_geom::Point::new(1e9, 0.0));
    // A file can hold what `new` drops: reading it drops it too.
    let json = serde_json::to_value(CustomArrowhead { name: "Wedge".into(), path, stop: None }).unwrap();
    let far: CustomArrowhead = serde_json::from_value(json).unwrap();
    assert_eq!((far.name.as_str(), far.path.subpaths.len()), ("Wedge", 0));
    assert_eq!((far.reach(), far.half_width(), far.stop()), (0.0, 0.0, 0.0));
    let anchors = vec![craft_geom::Anchor::corner(craft_geom::Point::new(1.0, 0.0)); CustomArrowhead::MAX_ANCHORS + 1];
    let many = CustomArrowhead::new("Many".into(), craft_geom::PathData::single(craft_geom::SubPath::new(anchors, true)));
    assert!(many.path.subpaths.is_empty(), "too many anchors");
    // Empty subpaths add no anchors, and still count.
    let mut hollow = c.path.clone();
    hollow.subpaths.extend(std::iter::repeat_n(craft_geom::SubPath::new(vec![], false), CustomArrowhead::MAX_ANCHORS));
    assert!(!CustomArrowhead::fits(&hollow), "too many subpaths");
    let json = serde_json::to_value(CustomArrowhead { name: "Hollow".into(), path: hollow, stop: None }).unwrap();
    let hollow: CustomArrowhead = serde_json::from_value(json).unwrap();
    assert!(hollow.path.subpaths.is_empty(), "too many subpaths, read back");
}

#[test]
fn arrow_align_defaults_to_extend_and_round_trips() {
    let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 2.0);
    assert_eq!(st.arrow_align, ArrowAlign::Extend);
    // The default is not written, so older readers see the same JSON as before.
    assert!(!serde_json::to_string(&st).unwrap().contains("arrow_align"));
    let old: StrokeLayer = serde_json::from_str(r#"{"paint":{"type":"none"},"width":2.0}"#).unwrap();
    assert_eq!(old.arrow_align, ArrowAlign::Extend);
    st.arrow_align = ArrowAlign::Tip;
    let back: StrokeLayer = serde_json::from_str(&serde_json::to_string(&st).unwrap()).unwrap();
    assert_eq!(back, st);
}

#[test]
fn outset_covers_arrowheads() {
    let mut a = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0);
    a.stroke_mut().unwrap().join = LineJoin::Round;
    assert_eq!(a.outset(), 2.0);
    let st = a.stroke_mut().unwrap();
    st.end_arrow = Some(Arrowhead::Triangle);
    st.arrow_scale = (100.0, 200.0);
    assert_eq!(st.arrow_weight(false), 4.0);
    assert_eq!(st.arrow_weight(true), 8.0);
    let reach = Arrowhead::Triangle.reach();
    assert_eq!((st.head_reach(false), st.head_reach(true)), (0.0, reach * 8.0 + 2.0));
    // A 32 pt head whose tip sits up to its length (plus the cap) past the end point.
    assert_eq!(a.outset(), reach * 8.0 + 2.0);
    // The line arrow's arms spread twice as wide, so it reaches further from its tip.
    a.stroke_mut().unwrap().end_arrow = Some(Arrowhead::LineArrow);
    assert!(Arrowhead::LineArrow.reach() > reach);
    assert_eq!(a.outset(), Arrowhead::LineArrow.reach() * 8.0 + 2.0);
    a.stroke_mut().unwrap().end_arrow = Some(Arrowhead::Triangle);
    a.stroke_mut().unwrap().width = 0.01;
    assert_eq!(a.stroke().unwrap().arrow_weight(true), 0.25, "heads keep a minimum size");
}

#[test]
fn outset_depends_on_align() {
    let mut a = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 10.0);
    a.stroke_mut().unwrap().join = LineJoin::Round;
    assert_eq!(a.outset(), 5.0);
    a.stroke_mut().unwrap().align = StrokeAlign::Outside;
    assert_eq!(a.outset(), 10.0);
    // Open paths stroke inside-aligned strokes centred.
    a.stroke_mut().unwrap().align = StrokeAlign::Inside;
    assert_eq!(a.outset(), 5.0);
    assert_eq!((a.stroke().unwrap().side_reach(true), a.stroke().unwrap().body(true)), (0.0, (10.0, Some(true))));
}

#[test]
fn outset_covers_miter_spikes_projecting_caps_and_profile_maxima() {
    let mut a = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0);
    // Miter joins can spike out to the limit × half the weight.
    assert_eq!(a.outset(), 10.0);
    let st = a.stroke_mut().unwrap();
    st.join = LineJoin::Bevel;
    st.cap = LineCap::Square;
    assert!((a.outset() - std::f64::consts::SQRT_2).abs() < 1e-12, "a projecting cap's corner");
    let st = a.stroke_mut().unwrap();
    st.cap = LineCap::Round;
    st.profile = Some(WidthProfile { points: vec![(0.0, 0.5, 2.5), (1.0, 1.0, 1.0)] });
    assert_eq!(st.profile_max(), 2.5);
    assert_eq!(a.outset(), 2.5);
    a.stroke_mut().unwrap().paint = Paint::None;
    assert_eq!(a.outset(), 0.0, "an unpainted stroke");
}

#[test]
fn contents_slot_follows_item_edits_and_round_trips() {
    let fill = || AppearanceItem::Fill(FillLayer::new(Paint::None));
    let mut a = Appearance { items: vec![fill(), fill(), fill()], ..Appearance::default() };
    assert_eq!((a.contents_at(), a.split_contents().1.len()), (0, 3), "all items above by default");
    a.set_contents_at(1);
    assert!(!a.is_basic());
    // [0 | 1 2]: removing below shifts the slot, removing above doesn't.
    a.remove_item(2);
    assert_eq!(a.contents_at(), 1);
    a.remove_item(0);
    assert_eq!((a.contents_at(), a.contents_index), (0, None));
    // Inserting next to the slot joins the item below it.
    a.items.push(fill());
    a.set_contents_at(1); // [0 | 1]
    a.insert_item(1, fill());
    assert_eq!(a.contents_at(), 2);
    a.insert_item(3, fill()); // [0 1 | 2 3]
    assert_eq!(a.contents_at(), 2);
    // Moves keep their side when landing next to the slot, cross it otherwise.
    assert_eq!(a.move_item(3, 2), Some(2));
    assert_eq!(a.contents_at(), 2, "stays above");
    a.move_item(3, 0);
    assert_eq!(a.contents_at(), 3, "crossed below");
    a.move_item(0, 3);
    assert_eq!(a.contents_at(), 2, "crossed above");
    assert_eq!(a.move_item(9, 0), None);
    // Saved only when set; older files load with every item above.
    let json = serde_json::to_string(&a).unwrap();
    assert!(json.contains("\"contents_index\":2"));
    assert_eq!(serde_json::from_str::<Appearance>(&json).unwrap(), a);
    let old: Appearance = serde_json::from_str(r#"{"items":[]}"#).unwrap();
    assert_eq!(old.contents_index, None);
    assert!(!serde_json::to_string(&Appearance::default_art()).unwrap().contains("contents_index"));
}

/// The issue's case (#4174): two circles with different fills, the same stroke and the same
/// effect share the stroke and the effect, not the fills; a shared stroke at another place in one
/// stack maps to its own index there; nothing shared shares nothing; equal stacks share all.
#[test]
fn mixed_appearances_share_their_equal_rows() {
    let stroke = AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 11.0));
    let fill = |c: Color| AppearanceItem::Fill(FillLayer::new(Paint::solid(c)));
    let feather = Effect { id: "stylize.feather".into(), params: serde_json::json!({"radius": 5}), visible: true };
    let a = Appearance { items: vec![fill(Color::rgb(1.0, 1.0, 0.0)), stroke.clone()], effects: vec![feather.clone()], ..Appearance::default() };
    let b = Appearance { items: vec![fill(Color::rgb(1.0, 0.0, 0.0)), stroke.clone()], effects: vec![feather.clone()], ..Appearance::default() };
    let shared = SharedStack::of(&[&a, &b]);
    assert_eq!(shared.items, vec![vec![1, 1]], "the stroke, not the fills");
    assert_eq!(shared.effects, vec![vec![0, 0]]);
    // The stroke under an extra fill in the second object.
    let c =
        Appearance { items: vec![fill(Color::BLACK), fill(Color::WHITE), stroke.clone()], effects: vec![feather.clone()], ..Appearance::default() };
    let shared = SharedStack::of(&[&a, &c]);
    assert_eq!(shared.items, vec![vec![1, 2]]);
    assert_eq!(shared.item_in(1, 1), Some(2));
    assert_eq!(shared.item_in(0, 1), None);
    // Nothing alike.
    let d = Appearance { items: vec![fill(Color::WHITE)], ..Appearance::default() };
    let none = SharedStack::of(&[&a, &d]);
    assert!(none.items.is_empty() && none.effects.is_empty());
    // Equal stacks share everything, each row where it is.
    assert_eq!(SharedStack::of(&[&a, &a.clone(), &a.clone()]).items, vec![vec![0, 0, 0], vec![1, 1, 1]]);
}

/// Effects that differ only in `onArt`, which a new Scribble has on a path and not on a group, are one
/// shared row. Another setting, another visibility, or an effect that doesn't read the option keeps them apart.
#[test]
fn effects_that_differ_only_in_on_art_are_one_shared_row() {
    let effect = |id: &str, params: serde_json::Value| Effect { id: id.into(), params, visible: true };
    let with = |e: Effect| Appearance { effects: vec![e], ..Appearance::default() };
    let on_path = with(effect("stylize.scribble", serde_json::json!({"angle": 30, "onArt": true})));
    let on_group = with(effect("stylize.scribble", serde_json::json!({"angle": 30})));
    assert_eq!(SharedStack::of(&[&on_path, &on_group]).effects, vec![vec![0, 0]]);
    assert!(on_path.same_effect_rows(&on_group) && on_group.same_effect_rows(&on_path));

    let turned = with(effect("stylize.scribble", serde_json::json!({"angle": 45})));
    let more = with(effect("stylize.scribble", serde_json::json!({"angle": 30, "seed": 1})));
    let hidden = with(Effect { visible: false, ..on_group.effects[0].clone() });
    for other in [turned, more, hidden, Appearance::default()] {
        assert!(!on_path.same_effect_rows(&other) && !other.same_effect_rows(&on_path), "{other:?}");
    }
    let new = with(effect("path.outlineStroke", serde_json::json!({"onArt": true})));
    let without_params = with(effect("path.outlineStroke", serde_json::Value::Null));
    assert!(new.same_effect_rows(&without_params) && without_params.same_effect_rows(&new));
    // Among several, the equal one is the match, and the one that differs in the option only beside it.
    let (on, off) = (on_path.effects[0].clone(), on_group.effects[0].clone());
    let feather = effect("stylize.feather", serde_json::json!({"radius": 5}));
    let two = [off.clone(), on.clone()];
    assert_eq!(align_effects(std::slice::from_ref(&on), &two), vec![Some(1)]);
    assert_eq!(align_effects(std::slice::from_ref(&off), &two), vec![Some(0)]);
    // An equal effect doesn't cost a row its match.
    let rows = align_effects(&[on.clone(), off.clone()], &[off.clone(), off.clone(), feather.clone()]);
    assert_eq!(rows, vec![Some(0), Some(1)]);
    assert_eq!(align_effects(&[feather.clone(), on, off.clone()], &[feather, off]), vec![Some(0), None, Some(1)]);
    let plugin = |on: bool| with(effect("plugin.lines", serde_json::json!({"onArt": on})));
    assert!(!plugin(true).same_effect_rows(&plugin(false)));
    // The angle stored as a float is the same angle, with the option in one or in both.
    let float = |params: serde_json::Value| with(effect("stylize.scribble", params));
    for other in [float(serde_json::json!({"angle": 30.0})), float(serde_json::json!({"angle": 30.0, "onArt": true}))] {
        assert!(on_path.same_effect_rows(&other) && other.same_effect_rows(&on_path), "{other:?}");
    }
    assert!(!on_path.same_effect_rows(&float(serde_json::json!({"angle": 30.5}))));
}

/// An effect's settings are equal by their values: a number stored as `5` (typed in a dialog) and as
/// `5.0` (an effect's default) is one number, also inside a list or an object. Another value, a
/// number given as text, a missing setting and an integer past what a float holds exactly against
/// its neighbour or the nearest float stay different.
#[test]
fn effects_are_equal_by_the_values_of_their_settings() {
    use serde_json::json;
    let fx = |id: &str, params: serde_json::Value| Effect { id: id.into(), params, visible: true };
    let feather = |radius: serde_json::Value| fx("stylize.feather", json!({ "radius": radius }));
    assert_eq!(feather(json!(5)), feather(json!(5.0)));
    assert_eq!(feather(json!(-3.0)), feather(json!(-3)));
    assert_eq!(
        fx("distort.freeDistort", json!({"corners": [[0, 0.5], [1.0, 0]], "light": {"x": 2}})),
        fx("distort.freeDistort", json!({"corners": [[0.0, 0.5], [1, 0.0]], "light": {"x": 2.0}}))
    );
    for other in [json!(5.5), json!("5"), json!([5]), json!(null), json!(true)] {
        assert_ne!(feather(json!(5)), feather(other.clone()), "{other}");
        assert_ne!(feather(json!(5.0)), feather(other.clone()), "{other}");
    }
    assert_ne!(fx("distort.freeDistort", json!({"corners": [[0, 0], [1, 0]]})), fx("distort.freeDistort", json!({"corners": [[0, 0], [1.0, 0.5]]})));
    assert_ne!(feather(json!(5)), fx("stylize.feather", json!({"radius": 5.0, "linear": false})), "a setting only one has");
    assert_ne!(feather(json!(5)), fx("stylize.feather", json!({"blur": 5.0})), "another setting of the same value");
    assert_ne!(feather(json!([1, 2])), feather(json!([1.0, 2.0, 3.0])), "a longer list");
    assert_ne!(feather(json!(5)), fx("blur.gaussian", json!({"radius": 5.0})), "another effect");
    // 2^53 + 1 is no float: it equals itself, not its neighbour and not the float nearest to it.
    let (exact, next) = (1u64 << 53, (1u64 << 53) + 1);
    assert_ne!(feather(json!(exact)), feather(json!(next)));
    assert_eq!(feather(json!(next)), feather(json!(next)));
    assert_eq!(feather(json!(exact)), feather(json!(exact as f64)));
    assert_ne!(feather(json!(next)), feather(json!(exact as f64)));
    // Past what a signed integer holds: 2^63 is a float, and the largest integer rounds to another one.
    assert_eq!(feather(json!(1u64 << 63)), feather(json!((1u64 << 63) as f64)));
    assert_ne!(feather(json!(u64::MAX)), feather(json!(u64::MAX as f64)));
    assert_eq!(feather(json!(0)), feather(json!(-0.0)));
    // A setting that is null is not a setting left out, whichever effect has it.
    assert_ne!(fx("stylize.feather", json!({"radius": null})), fx("stylize.feather", json!({"blur": null})));
    assert_ne!(fx("stylize.feather", json!({"radius": 5, "linear": null})), feather(json!(5)));
    assert_ne!(feather(json!(5)), fx("stylize.feather", json!({"radius": 5, "linear": null})));
    // Either effect first: the same answer.
    for (a, b) in [(json!(5), json!(5.0)), (json!(next), json!(exact as f64)), (json!([1, 2.0]), json!([1.0, 2])), (json!("5"), json!(5.0))] {
        assert_eq!(feather(a.clone()) == feather(b.clone()), feather(b.clone()) == feather(a.clone()), "{a} and {b}");
    }
    // The surface a classic 3D effect maps art onto is read as an integer only, and a map with
    // `1.0` there is not drawn: the two forms are different maps. The map's other numbers are not.
    let mapped = |surface: serde_json::Value, x: serde_json::Value| {
        fx("threeD.classicExtrude", json!({"mapArt": [{"surface": surface, "symbol": "Logo", "x": x}]}))
    };
    assert_ne!(mapped(json!(1), json!(2)), mapped(json!(1.0), json!(2)));
    assert_ne!(mapped(json!(1.0), json!(2)), mapped(json!(1), json!(2)));
    assert_eq!(mapped(json!(1), json!(2)), mapped(json!(1), json!(2.0)));
    assert_eq!(mapped(json!(1.0), json!(2)), mapped(json!(1.0), json!(2.0)));
    // Only there: a `mapArt` or a `surface` anywhere else is a setting like any other.
    let nested = |surface: serde_json::Value| fx("threeD.classicExtrude", json!({"extra": {"mapArt": [{"surface": surface}]}}));
    assert_eq!(nested(json!(1)), nested(json!(1.0)));
    let deeper = |surface: serde_json::Value| fx("threeD.classicExtrude", json!({"mapArt": [{"surface": 1, "extra": {"surface": surface}}]}));
    assert_eq!(deeper(json!(1)), deeper(json!(1.0)));
    // Hidden and shown differ as effects and have the same settings.
    let hidden = Effect { visible: false, ..feather(json!(5.0)) };
    assert_ne!(hidden, feather(json!(5)));
    assert!(hidden.same_settings(&feather(json!(5))) && !hidden.same_settings(&feather(json!(6))));
}

/// A fill whose own effect is stored in the other number form is still the same fill: the row is
/// shared, as is the object's effect.
#[test]
fn rows_with_effects_in_another_number_form_are_shared() {
    let feather = |radius: serde_json::Value| Effect { id: "stylize.feather".into(), params: serde_json::json!({ "radius": radius }), visible: true };
    let fill =
        |radius: serde_json::Value| AppearanceItem::Fill(FillLayer { effects: vec![feather(radius)], ..FillLayer::new(Paint::solid(Color::WHITE)) });
    let a = Appearance { items: vec![fill(5.0.into())], effects: vec![feather(8.0.into())], ..Appearance::default() };
    let b = Appearance { items: vec![fill(5.into())], effects: vec![feather(8.into())], ..Appearance::default() };
    let shared = SharedStack::of(&[&a, &b]);
    assert_eq!((shared.items, shared.effects), (vec![vec![0, 0]], vec![vec![0, 0]]));
    let c = Appearance { items: vec![fill(5.5.into())], effects: vec![feather(8.5.into())], ..Appearance::default() };
    let shared = SharedStack::of(&[&a, &c]);
    assert!(shared.items.is_empty() && shared.effects.is_empty(), "other values are other rows");
}

/// Matches keep their stacking order: two equal rows in the opposite order match once.
#[test]
fn aligned_rows_never_cross() {
    assert_eq!(align(&[1, 2], &[2, 1], |a, b| a == b).iter().filter(|m| m.is_some()).count(), 1);
    assert_eq!(align(&[1, 2, 3], &[9, 1, 3], |a, b| a == b), vec![Some(1), None, Some(2)]);
    assert_eq!(align::<i32>(&[], &[1], |a, b| a == b), Vec::<Option<usize>>::new());
}

/// A closed path's width profile with a width point at 0.25 (factor 6) and the stroke's weight
/// held at 0.75, its seam pair snapped onto the loop through the two.
fn smooth_loop() -> WidthProfile {
    let mut points = vec![(0.0, 1.0, 1.0), (0.25, 6.0, 6.0), (0.75, 1.0, 1.0), (1.0, 1.0, 1.0)];
    WidthProfile::snap_seam(&mut points);
    WidthProfile { points }
}

/// Slopes of the left side just after `t` and just before it, by finite differences.
fn slopes_either_side(p: &WidthProfile, t: f64) -> (f64, f64) {
    const H: f64 = 1e-6;
    let at = |u: f64| p.at(u.rem_euclid(1.0)).0;
    let wrap = |u: f64| if u <= 0.0 { 1.0 } else { u };
    ((p.at(t + H).0 - at(t)) / H, (at(wrap(t)) - at(wrap(t) - H)) / H)
}

/// A seam snapped onto the loop through the other points takes the loop's width at the start, so
/// it is neither the stroke's weight nor a step, and the width keeps its slope across the start.
#[test]
fn a_smooth_seam_keeps_the_width_and_its_slope_across_the_start() {
    let p = smooth_loop();
    assert!(p.smooth_seam() && !p.seam_is_weight());
    let (first, last) = (p.points[0], p.points[3]);
    assert_eq!((first.1, first.2), (last.1, last.2));
    assert!(first.1 > 1.0 + 1e-3 && first.1 < 6.0, "{first:?}");
    let (after, before) = slopes_either_side(&p, 0.0);
    assert!((after - before).abs() < 1e-3 * after.abs().max(1.0), "{after} after the start, {before} before it");
    // Two points half a turn apart: the width falls away from the wide one alike on both sides.
    for d in [0.1, 0.2, 0.4] {
        let (ahead, behind) = (p.at(0.25 + d).0, p.at((0.25 - d).rem_euclid(1.0)).0);
        assert!((ahead - behind).abs() < 1e-9, "{ahead} vs {behind} at {d}");
    }
}

/// Slope roots on a smooth seam read the loop. From 0.75 to 0.25, across the start, the width rises
/// from 1 to 6 with a slope of 60u(1 - u), which is 7.5 at u = 0.1464 and 0.8536.
#[test]
fn slope_roots_read_the_loop_across_a_smooth_seam() {
    let p = smooth_loop();
    for (lo, hi, want) in [(0.0, 1.0, vec![0.17678, 0.82322]), (0.0, 0.2, vec![0.17678]), (0.8, 1.0, vec![0.82322])] {
        let roots = p.slope_roots(true, lo, hi, 7.5);
        for t in want {
            assert!(roots.iter().any(|r| (r - t).abs() < 1e-5), "no {t} in {roots:?}");
        }
    }
}

/// The Profile list's own ends stay as they are on a closed path: a matched seam with its own
/// width is not on the loop, so Lens keeps its pointed tip and Pinch its full ends.
#[test]
fn preset_seams_are_not_smooth() {
    for id in ["lens", "pinch", "wave"] {
        let p = WidthProfile::preset(id).unwrap();
        assert!(!p.smooth_seam(), "{id}");
    }
    let lens = WidthProfile::lens();
    assert_eq!(lens.at(0.0), (0.0, 0.0));
    assert!((lens.at(0.25).0 - 0.625).abs() < 1e-12);
}

/// Moving where a smooth profile starts turns its points round the loop: the seam stays smooth and
/// every width is the one that was there. A point that lands on the new start stays a point of
/// the loop, just inside it.
#[test]
fn a_moved_start_keeps_a_smooth_seam_smooth() {
    let p = smooth_loop();
    for (start, near) in [(0.4, 1e-9), (0.75, 1e-2), (0.25, 1e-2)] {
        let turned = p.shifted_by(start);
        assert!(turned.smooth_seam(), "{start}: {:?}", turned.points);
        assert_eq!(turned.points.len(), p.points.len(), "{start}");
        for u in [0.05, 0.3, 0.4, 0.55, 0.8, 0.99] {
            let (got, want) = (turned.at(u).0, p.at((u - start).rem_euclid(1.0)).0);
            assert!((got - want).abs() < near, "{start} at {u}: {got}, not {want}");
        }
    }
    // Points closer together than the inset keep their order, stay off the seam and make no step.
    for gap in [2e-5, 1.5e-6, 1.05e-6, 5e-7] {
        let mut points = vec![(0.0, 1.0, 1.0), (0.25, 2.0, 2.0), (0.25 + gap, 3.0, 3.0), (0.75, 1.0, 1.0), (1.0, 1.0, 1.0)];
        WidthProfile::snap_seam(&mut points);
        let turned = WidthProfile { points }.shifted_by(0.75);
        assert!(turned.smooth_seam(), "{:?}", turned.points);
        assert_eq!(turned.points[1..3].iter().map(|q| q.1).collect::<Vec<_>>(), [2.0, 3.0]);
        assert!(turned.points[2].0 - turned.points[1].0 > 1e-7, "{gap}: {:?}", turned.points);
    }
    // A step that lands on the new start, or whose halves lie either side of the place where points
    // count as on it, stays one step.
    for (a, b) in [(0.25, 0.25), (0.249_998_999_8, 0.249_999_000_2)] {
        let mut points = vec![(0.0, 1.0, 1.0), (a, 2.0, 2.0), (b, 3.0, 3.0), (0.75, 1.0, 1.0), (1.0, 1.0, 1.0)];
        WidthProfile::snap_seam(&mut points);
        let turned = WidthProfile { points }.shifted_by(0.75);
        assert_eq!(turned.points[1..3].iter().map(|q| q.1).collect::<Vec<_>>(), [2.0, 3.0], "{:?}", turned.points);
        assert!(turned.smooth_seam() && turned.points[2].0 - turned.points[1].0 <= 1e-9, "{:?}", turned.points);
    }
}

/// A stroke's weight, miter limit, dashes and opacity are kept within their ranges, those in range
/// as they are, and the stroke then reads back as it was saved.
#[test]
fn stroke_numbers_are_kept_in_range() {
    let max = crate::MAX_COORD;
    let dash = |pattern: &[f64], offset: f64| Dash { pattern: pattern.to_vec(), offset, align_corners: false };
    for (width, want) in [(2.5, 2.5), (0.0, 0.0), (-3.0, 0.0), (1e30, max), (f64::INFINITY, max), (f64::NAN, 0.0)] {
        let mut st = StrokeLayer::new(Paint::None, width);
        st.keep_in_range();
        assert_eq!(st.width, want, "{width}");
    }
    for (limit, want) in [(4.0, 4.0), (1.0, 1.0), (500.0, 500.0), (0.5, 1.0), (501.0, 500.0), (f64::INFINITY, 500.0), (f64::NAN, 10.0)] {
        assert_eq!(miter_limit_in_range(limit), want, "{limit}");
    }
    for (opacity, want) in [(0.25, 0.25), (-1.0, 0.0), (5.0, 1.0), (f32::INFINITY, 1.0), (f32::NAN, 1.0)] {
        let mut st = StrokeLayer { opacity, ..StrokeLayer::new(Paint::None, 1.0) };
        st.keep_in_range();
        assert_eq!(st.opacity, want, "{opacity}");
    }
    let mut st = StrokeLayer { opacity: f32::INFINITY, miter_limit: f64::INFINITY, ..StrokeLayer::new(Paint::None, f64::INFINITY) };
    st.dash = Some(dash(&[4.0, f64::INFINITY], 0.0));
    st.keep_in_range();
    assert_eq!((st.width, st.miter_limit, st.opacity), (max, 500.0, 1.0));
    assert_eq!(st.dash, None);
    let saved = serde_json::to_string(&st).unwrap();
    assert_eq!(serde_json::from_str::<StrokeLayer>(&saved).unwrap(), st, "{saved}");
}

/// Dashes and their offset are kept within the range of a document's coordinates.
#[test]
fn dashes_are_kept_in_range() {
    let max = crate::MAX_COORD;
    let dash = |pattern: &[f64], offset: f64| Dash { pattern: pattern.to_vec(), offset, align_corners: true };
    for d in [dash(&[4.0, 2.0], 1.0), dash(&[3.0], -max), dash(&[max, 1.0], max), dash(&[], 0.0), dash(&[0.0, 0.0], 0.0)] {
        assert_eq!(d.clone().in_range(), Some(d));
    }
    // An offset beyond the range is the equal one nearest 0, and a longer dash is cut.
    assert_eq!(dash(&[4.0, 2.0], 6_000_003.0).in_range(), Some(dash(&[4.0, 2.0], 3.0)));
    assert_eq!(dash(&[1e30, 2.0], 0.0).in_range(), Some(dash(&[max, 2.0], 0.0)));
    for d in [
        dash(&[4.0, 2.0], f64::INFINITY),
        dash(&[4.0, 2.0], f64::NAN),
        dash(&[f64::INFINITY, 2.0], 0.0),
        dash(&[f64::NAN, 2.0], 0.0),
        dash(&[-4.0, 2.0], 0.0),
    ] {
        assert_eq!(d.clone().in_range(), None, "{d:?}");
    }
}

/// A miter limit saved as null, as JSON holds an infinite one, reads as the largest one; the
/// other values read as they are saved.
#[test]
fn a_null_miter_limit_reads_as_the_largest() {
    let read = |v: serde_json::Value| {
        let mut saved = serde_json::to_value(StrokeLayer::new(Paint::None, 2.0)).unwrap();
        saved["miter_limit"] = v;
        serde_json::from_str::<StrokeLayer>(&saved.to_string()).map(|st| st.miter_limit)
    };
    assert_eq!(read(serde_json::json!(f64::INFINITY)).unwrap(), 500.0);
    assert_eq!(read(serde_json::Value::Null).unwrap(), 500.0);
    assert_eq!(read(serde_json::json!(4)).unwrap(), 4.0);
    assert_eq!(read(serde_json::json!(900.5)).unwrap(), 900.5);
    assert!(read(serde_json::json!("4")).is_err());
    let missing = serde_json::to_value(StrokeLayer::new(Paint::None, 2.0)).unwrap();
    assert!(missing.get("miter_limit").is_none());
    assert_eq!(serde_json::from_value::<StrokeLayer>(missing).unwrap().miter_limit, 10.0);
}

#[test]
fn profile_start_normalizes_on_deserialize_and_omits_default_on_save() {
    for (raw, want, omit) in [(None, 0.0, true), (Some(1.0), 0.0, true), (Some(1.25), 0.25, false), (Some(-0.25), 0.75, false)] {
        let mut val = serde_json::to_value(StrokeLayer::new(Paint::None, 2.0)).unwrap();
        if let Some(v) = raw {
            val["profile_start"] = serde_json::json!(v);
        }
        let st: StrokeLayer = serde_json::from_value(val).unwrap();
        assert!((st.profile_start - want).abs() < 1e-12, "raw={raw:?}: got {}", st.profile_start);
        let saved = serde_json::to_value(&st).unwrap();
        assert_eq!(saved.get("profile_start").is_none(), omit, "saved={saved}");
        if !omit {
            assert!((saved["profile_start"].as_f64().unwrap() - want).abs() < 1e-12);
        }
    }
}
