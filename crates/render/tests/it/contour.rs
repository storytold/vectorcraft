use craft_geom::{Affine, FillRule, PathData, Point, Rect, SubPath, shapes};
use vectorcraft_color::{Color, ContourCorners, ContourDirection, ContourGradient, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::{Appearance, Document};
use vectorcraft_testkit::fixtures::DocBuilder;
use vectorcraft_testkit::raster::{Image, render_view};

fn rectangle(direction: ContourDirection, stroke: bool) -> Document {
    let mut doc = DocBuilder::new(100.0, 100.0);
    let gradient = Gradient::new(GradientKind::Contour, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)]);
    let contour = Some(ContourGradient { direction, distance: 10.0, ..Default::default() });
    let paint = Paint::Gradient(Box::new(GradientPaint { contour, ..GradientPaint::new(gradient) }));
    let appearance = if stroke { Appearance::basic(Paint::None, paint, 24.0) } else { Appearance::basic(paint, Paint::None, 0.0) };
    doc.path(shapes::rectangle(Rect::new(25.0, 25.0, 75.0, 75.0)), appearance, |_| {});
    doc.build()
}

#[test]
fn inward_reaches_the_last_stop_at_the_same_distance_from_every_edge() {
    let image = render_view(&rectangle(ContourDirection::Inward, false), 100, 100);
    for [(near_x, near_y), (set_x, set_y)] in [[(26, 50), (37, 50)], [(73, 50), (62, 50)], [(50, 26), (50, 37)], [(50, 73), (50, 62)]] {
        assert!(image.over_white(near_x, near_y)[0] < 80, "first stop beside edge at ({near_x}, {near_y})");
        assert!(image.over_white(set_x, set_y)[0] > 245, "last stop past distance at ({set_x}, {set_y})");
    }
}

#[test]
fn outward_falloff_stays_visible_past_the_geometry_and_stops_at_its_distance() {
    let image = render_view(&rectangle(ContourDirection::Outward, false), 100, 100);
    let shade = |x| image.over_white(x, 50)[0];
    assert!(shade(20) < shade(17) && shade(17) < shade(12), "falloff outside the left edge");
    assert_eq!(shade(12), shade(8), "blank past the chosen distance");
    assert!(shade(25) < shade(20), "the interior takes the first stop");
}

/// Round corners keep the ramp as far from the corner everywhere, and sharp ones run it out to the
/// point where the sides' ramps meet, for a fill, a stroke, and a fill that an effect grows.
#[test]
fn sharp_corners_paint_the_point_that_round_ones_leave_clear() {
    use vectorcraft_doc::Effect;

    let triangle = PathData::single(SubPath::polyline(&[Point::new(50.0, 40.0), Point::new(80.0, 90.0), Point::new(20.0, 90.0)], true));
    let gradient = Gradient::new(GradientKind::Contour, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::BLACK)]);
    for art in ["fill", "stroke", "grown"] {
        let drawn = |corners| {
            let contour = Some(ContourGradient { direction: ContourDirection::Outward, distance: 14.0, corners });
            let paint = Paint::Gradient(Box::new(GradientPaint { contour, ..GradientPaint::new(gradient.clone()) }));
            let look = if art == "stroke" { Appearance::basic(Paint::None, paint, 0.5) } else { Appearance::basic(paint, Paint::None, 0.0) };
            let mut doc = DocBuilder::new(100.0, 100.0);
            doc.path(triangle.clone(), look, |n| {
                if art == "grown" {
                    let effect = Effect { id: "path.offsetPath".into(), params: serde_json::json!({"offset": 0.1}), visible: true };
                    n.appearance.fill_mut().unwrap().effects.push(effect);
                }
            });
            let doc = doc.build();
            let top = doc.layers[0].children().unwrap()[0].visual_bounds().unwrap().y0;
            (render_view(&doc, 100, 100), top)
        };
        let ((round, round_top), (sharp, sharp_top)) = (drawn(ContourCorners::Round), drawn(ContourCorners::Sharp));
        // The sides' lines 14 points away meet 27.2 points above the corner.
        assert!(round.over_white(50, 20)[0] > 250 && sharp.over_white(50, 20)[0] < 5, "{art}: 20 points above the corner");
        assert!(sharp.over_white(50, 9)[0] > 250 && sharp.over_white(42, 20)[0] > 250, "{art}: past the point and beside it");
        assert!(sharp.over_white(50, 60)[0] < 5 && round.over_white(50, 30)[0] < 5, "{art}: the shape and its band");
        assert!(sharp_top < 13.5, "{art}: the bounds hold the point: {sharp_top}, {round_top} with round corners");
    }
}

/// A large shape zoomed in on shows the ramp and the edge that the same shape drawn that large has.
#[test]
fn an_enlarged_contour_is_as_sharp_as_one_drawn_at_that_size() {
    use vectorcraft_render::{RenderOptions, Renderer};

    let (width, height) = (400, 300);
    // The left end of an ellipse of 300 by 200 points and `distance` 40, all `size` times as large.
    let drawn = |direction, size: f64, view: Affine| {
        let stops = vec![GradientStop::new(0.0, Color::WHITE), GradientStop::new(1.0, Color::BLACK)];
        let paint = GradientPaint {
            contour: Some(ContourGradient { direction, distance: 40.0 * size, ..Default::default() }),
            ..GradientPaint::new(Gradient::new(GradientKind::Contour, stops))
        };
        let mut doc = DocBuilder::new(400.0 * size, 300.0 * size);
        let shape = shapes::ellipse(Rect::new(50.0 * size, 50.0 * size, 350.0 * size, 250.0 * size));
        doc.path(shape, Appearance::basic(Paint::Gradient(Box::new(paint)), Paint::None, 0.0), |_| {});
        let options = RenderOptions { background: Some([255, 0, 0, 255]), ..Default::default() };
        Renderer::new().render(&doc.build(), width, height, view, &options).pixels
    };
    // The view's left edge, in points, puts the edge of the paint near the middle.
    for (direction, left) in [(ContourDirection::Inward, 35.0), (ContourDirection::Outward, -5.0)] {
        let zoomed = drawn(direction, 1.0, Affine::translate((-left * 10.0, -1100.0)) * Affine::scale(10.0));
        let large = drawn(direction, 10.0, Affine::translate((-left * 10.0, -1100.0)));
        let pairs = || zoomed.as_chunks::<4>().0.iter().zip(large.as_chunks::<4>().0);
        assert!(pairs().any(|(p, _)| p[1] == 0 && p[0] == 255) && pairs().any(|(p, _)| p[1] > 20), "the edge of the paint is in view");
        let far = pairs().map(|(p, q)| (0..3).map(|i| p[i].abs_diff(q[i])).max().unwrap_or(0)).max();
        assert!(far <= Some(40), "{direction:?}: a pixel is {far:?} levels from the one drawn at that size");
    }
}

#[test]
fn contour_stroke_grades_from_both_edges_of_its_outline() {
    let image = render_view(&rectangle(ContourDirection::Inward, true), 100, 100);
    let shade = |x| image.over_white(x, 51)[0];
    assert!(shade(14) < shade(25), "the outside edge starts the ramp");
    assert!(shade(35) < shade(25), "the inside edge starts the ramp");
    assert!(shade(38) > shade(35), "the unpainted interior is outside the stroke");
}

#[test]
fn contours_follow_holes_only_when_the_fill_rule_creates_them() {
    let gradient = Gradient::new(GradientKind::Contour, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)]);
    let paint = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
    let mut outline = shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0));
    outline.subpaths.extend(shapes::rectangle(Rect::new(34.0, 34.0, 66.0, 66.0)).subpaths);
    for rule in [FillRule::NonZero, FillRule::EvenOdd] {
        let mut doc = DocBuilder::new(100.0, 100.0);
        doc.path(outline.clone(), Appearance::basic(paint.clone(), Paint::None, 0.0), |n| {
            if let vectorcraft_doc::NodeKind::Path { rule: current, .. } = &mut n.kind {
                *current = rule;
            }
        });
        let image = render_view(&doc.build(), 100, 100);
        let adjacent = image.over_white(32, 50)[0];
        if rule == FillRule::NonZero {
            assert!(adjacent > 245, "the invisible inner path does not restart the ramp");
        } else {
            assert!(adjacent < 80, "the visible hole starts its own ramp");
            assert!(image.over_white(50, 50)[0] > 245, "the hole is clear");
        }
    }
}

fn over_budget_outline() -> PathData {
    let mut points: Vec<Point> = (0..5000).map(|i| Point::new(20.0 + 60.0 * f64::from(i) / 5000.0, 20.0)).collect();
    points.extend([Point::new(80.0, 20.0), Point::new(80.0, 80.0), Point::new(20.0, 80.0)]);
    PathData::single(SubPath::polyline(&points, true))
}

#[test]
fn over_budget_contour_reports_its_solid_fallback() {
    let gradient = Gradient::new(GradientKind::Contour, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)]);
    let paint = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
    let mut doc = DocBuilder::new(100.0, 100.0);
    doc.path(over_budget_outline(), Appearance::basic(paint, Paint::None, 0.0), |_| {});
    let mut renderer = vectorcraft_render::Renderer::new();
    let image = renderer.render(&doc.build(), 100, 100, Affine::IDENTITY, &Default::default());
    assert!(renderer.stats.contour_fallbacks > 0, "callers can identify the substituted paint");
    let image = Image { width: image.width, height: image.height, rgba: image.pixels };
    assert!(image.over_white(50, 50)[0] < 30, "the artwork displays its first stop");
}

fn black_contour(direction: ContourDirection, opacity: f32) -> Paint {
    let mut stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::BLACK)];
    for stop in &mut stops {
        stop.opacity = opacity;
    }
    let gradient = Gradient::new(GradientKind::Contour, stops);
    let contour = Some(ContourGradient { direction, distance: 10.0, ..Default::default() });
    Paint::Gradient(Box::new(GradientPaint { contour, ..GradientPaint::new(gradient) }))
}

#[test]
fn invisible_contour_fills_skip_fallbacks_in_paths_effects_and_text() {
    use vectorcraft_doc::{Effect, text::TypeAntiAlias};
    use vectorcraft_render::Renderer;

    let mut renderer = Renderer::new();
    for (row, stops) in [(1.0, 1.0), (0.0, 1.0), (1.0, 0.0)] {
        let visible = row > 0.0 && stops > 0.0;
        let paint = black_contour(ContourDirection::Inward, stops);
        for effect in [false, true] {
            let mut doc = DocBuilder::new(100.0, 100.0);
            doc.path(over_budget_outline(), Appearance::basic(paint.clone(), Paint::None, 0.0), |n| {
                let fill = n.appearance.fill_mut().unwrap();
                fill.opacity = row;
                if effect {
                    fill.effects.push(Effect { id: "rasterize".into(), visible: true, params: serde_json::json!({ "resolution": 72 }) });
                }
            });
            let image = renderer.render(&doc.build(), 100, 100, Affine::IDENTITY, &Default::default());
            assert_eq!(image.pixels[(50 * 100 + 50) * 4 + 3] > 0, visible, "path fill with effect={effect}, row={row}, stops={stops}");
            assert_eq!(renderer.stats.contour_fallbacks > 0, visible, "path fill with effect={effect}, row={row}, stops={stops}");
        }
        for object in [true, false] {
            if !object && row == 0.0 {
                continue;
            }
            let mut doc = contour_type(&"O".repeat(700), paint.clone(), object, TypeAntiAlias::Sharp);
            if object {
                let id = doc.layers[0].children().unwrap()[0].id;
                doc.node_mut(id).unwrap().appearance.fill_mut().unwrap().opacity = row;
            }
            let image = renderer.render(&doc, 160, 140, Affine::IDENTITY, &Default::default());
            let painted = image.pixels.as_chunks::<4>().0.iter().any(|p| p[3] > 0);
            assert_eq!(painted, visible, "text fill with object={object}, row={row}, stops={stops}");
            assert_eq!(renderer.stats.contour_fallbacks > 0, visible, "text fill with object={object}, row={row}, stops={stops}");
        }
    }
}

#[test]
fn a_mesh_after_a_contour_uses_its_own_paint_coordinates() {
    use vectorcraft_doc::{GradientMesh, Node, NodeKind};

    let build = |contour| {
        let mut doc = DocBuilder::new(100.0, 100.0);
        if contour {
            let paint = black_contour(ContourDirection::Inward, 1.0);
            doc.path(shapes::rectangle(Rect::new(13.0, 19.0, 39.0, 55.0)), Appearance::basic(paint, Paint::None, 0.0), |_| {});
        }
        let mesh =
            GradientMesh::from_surface(1, 1, &|u, v| Point::new(60.0 + u * 30.0, 50.0 + v * 30.0), &|u, v| Color::rgb(u as f32, v as f32, 0.5));
        let id = doc.alloc();
        doc.add(Node::new(id, NodeKind::Mesh(mesh)));
        render_view(&doc.build(), 100, 100)
    };
    let mesh = build(false);
    let after_contour = build(true);
    assert!(after_contour.over_white(20, 30)[0] < 30, "the contour was painted");
    for (x, y) in [(63, 55), (75, 65), (86, 73)] {
        assert_eq!(mesh.over_white(x, y), after_contour.over_white(x, y), "mesh sample at ({x}, {y})");
    }
}

#[test]
fn hard_contour_edges_preserve_stop_opacity_when_toggling_antialiasing() {
    use vectorcraft_render::{AntiAlias, RenderOptions, Renderer};
    let path = PathData::single(SubPath::polyline(&[Point::new(20.0, 20.0), Point::new(80.0, 20.0), Point::new(20.0, 80.0)], true));
    let mut doc = DocBuilder::new(100.0, 100.0);
    doc.path(path, Appearance::basic(black_contour(ContourDirection::Inward, 0.5), Paint::None, 0.0), |_| {});
    let doc = doc.build();
    let mut r = Renderer::new();
    let smooth = r.render(&doc, 100, 100, Affine::IDENTITY, &RenderOptions::default());
    let hard = r.render(&doc, 100, 100, Affine::IDENTITY, &RenderOptions { anti_alias: AntiAlias::None, ..Default::default() });
    let alpha = |p: &[u8], x: usize, y: usize| p[(y * 100 + x) * 4 + 3];
    assert!(smooth.pixels.as_chunks::<4>().0.iter().any(|p| (1..120).contains(&p[3])));
    assert!((125..=130).contains(&alpha(&hard.pixels, 30, 30)), "stop opacity survives");
    assert_eq!(alpha(&hard.pixels, 70, 70), 0);
    assert!(hard.pixels.as_chunks::<4>().0.iter().all(|p| p[3] == 0 || (125..=130).contains(&p[3])), "hard coverage has no fractional edges");
}

#[test]
fn hard_contour_edges_follow_the_render_grid_at_subpixel_offsets() {
    use vectorcraft_render::{AntiAlias, RenderOptions, Renderer};

    for (scale, right) in [(1_u32, 90.5), (4, 1290.5)] {
        for direction in [ContourDirection::Inward, ContourDirection::Outward] {
            let mut path = shapes::rectangle(Rect::new(10.5, 10.0, 12.5, 30.0));
            path.subpaths.extend(shapes::rectangle(Rect::new(20.2, 10.0, 20.8, 30.0)).subpaths);
            path.subpaths.extend(shapes::rectangle(Rect::new(right - 2.0, 10.0, right, 30.0)).subpaths);
            let Paint::Gradient(mut paint) = black_contour(direction, 0.5) else { panic!("expected a contour") };
            paint.contour = Some(ContourGradient { direction, distance: 0.15, ..Default::default() });
            let mut doc = DocBuilder::new(100.0, 100.0);
            doc.path(path, Appearance::basic(Paint::Gradient(paint), Paint::None, 0.0), |_| {});
            let doc = doc.build();
            let mut renderer = Renderer::new();
            let size = 100 * scale;
            let opts = RenderOptions { anti_alias: AntiAlias::None, ..Default::default() };
            let image = renderer.render(&doc, size, size, Affine::scale(f64::from(scale)), &opts);
            let alpha = |x| image.pixels[((20 * scale * size + x) * 4 + 3) as usize];
            assert!((125..=130).contains(&alpha(20 * scale + scale / 2)), "{direction:?} at {scale} px/pt keeps the narrow component");
            assert_eq!(alpha(19 * scale), 0, "the gap stays clear");
            if scale == 4 {
                assert_eq!(alpha(20 * scale + 3) > 120, direction == ContourDirection::Outward, "only the outward contour paints the band");
                let opts = RenderOptions { anti_alias: AntiAlias::Art, supersample: true, ..Default::default() };
                let image = renderer.render(&doc, 100, 100, Affine::IDENTITY, &opts);
                assert!(image.pixels[(20 * 100 + 20) * 4 + 3] > 40, "{direction:?} survives Art Optimized supersampling");
            }
        }
    }
}

fn rasterize_over_budget_contour(use_document_resolution: bool, resolution: u32) -> Vec<u8> {
    use vectorcraft_doc::Effect;
    use vectorcraft_render::{MAX_RASTER_SIDE, Renderer};

    let right = f64::from(MAX_RASTER_SIDE) * 2.0;
    let mut path = shapes::rectangle(Rect::new(10.0, 10.0, 12.0, 310.0));
    path.subpaths.extend(shapes::rectangle(Rect::new(20.2, 10.0, 20.8, 310.0)).subpaths);
    path.subpaths.extend(shapes::rectangle(Rect::new(right - 2.0, 10.0, right, 310.0)).subpaths);
    let mut doc = DocBuilder::new(100.0, 100.0);
    doc.path(path, Appearance::basic(black_contour(ContourDirection::Inward, 0.5), Paint::None, 0.0), |n| {
        n.appearance.effects.push(Effect {
            id: "rasterize".into(),
            visible: true,
            params: serde_json::json!({
                "useDocumentResolution": use_document_resolution, "resolution": resolution, "antiAlias": "none"
            }),
        });
    });
    let mut doc = doc.build();
    doc.raster_effects_ppi = 300.0;
    Renderer::new().render(&doc, 100, 100, Affine::IDENTITY, &Default::default()).pixels
}

#[test]
fn hard_contour_edges_follow_the_view_grid_when_rasterize_is_over_budget() {
    let pixels = rasterize_over_budget_contour(false, 72);
    let alpha = |x: usize| pixels[(20 * 100 + x) * 4 + 3];
    assert!((125..=130).contains(&alpha(20)), "the Rasterize source keeps the thin component at its stop opacity");
    assert_eq!(alpha(19), 0, "the gap stays clear");
}

#[test]
fn over_budget_rasterize_uses_document_resolution_for_contour_coverage() {
    let fine = rasterize_over_budget_contour(false, 300);
    assert!(rasterize_over_budget_contour(true, 72) == fine, "document PPI produces the same coverage as explicit 300 ppi");
    assert!(rasterize_over_budget_contour(false, 72) != fine, "the coarse 72 ppi grid changes the coverage");
}

#[test]
fn contour_hairlines_keep_the_minimum_display_width() {
    let line = PathData::single(SubPath::polyline(&[Point::new(10.0, 50.5), Point::new(90.0, 50.5)], false));
    let mut doc = DocBuilder::new(100.0, 100.0);
    doc.path(line, Appearance::basic(Paint::None, black_contour(ContourDirection::Inward, 1.0), 0.01), |_| {});
    let image = render_view(&doc.build(), 100, 100);
    assert!(image.over_white(40, 50)[0] < 225, "the hairline remains visible");
    assert!(image.over_white(40, 52)[0] > 245, "the floor stays a hairline");
}

#[test]
fn contour_rasterize_keeps_the_outward_band_unless_explicitly_clipped() {
    use vectorcraft_doc::{AppearanceItem, Effect};
    for stroke in [false, true] {
        for clipping_mask in [false, true] {
            let mut doc = DocBuilder::new(100.0, 100.0);
            let paint = black_contour(ContourDirection::Outward, 1.0);
            let appearance = if stroke { Appearance::basic(Paint::None, paint, 4.0) } else { Appearance::basic(paint, Paint::None, 0.0) };
            doc.path(shapes::rectangle(Rect::new(25.0, 25.0, 75.0, 75.0)), appearance, |n| {
                let effect = Effect {
                    id: "rasterize".into(),
                    visible: true,
                    params: serde_json::json!({"useDocumentResolution": false, "resolution": 72, "clippingMask": clipping_mask}),
                };
                for item in &mut n.appearance.items {
                    match item {
                        AppearanceItem::Fill(f) if !f.paint.is_none() => f.effects.push(effect.clone()),
                        AppearanceItem::Stroke(s) if !s.paint.is_none() => s.effects.push(effect.clone()),
                        _ => {}
                    }
                }
            });
            let image = render_view(&doc.build(), 100, 100);
            let band = image.over_white(19, 50)[0];
            assert_eq!(band > 200, clipping_mask, "stroke={stroke}, clipped={clipping_mask}, value={band}");
            assert!(image.over_white(25, 50)[0] < 60, "the original silhouette stays painted");
            assert!(image.over_white(10, 50)[0] > 245, "the contour distance is bounded");
        }
    }
}

#[test]
fn contour_rasterize_keeps_the_outward_band_of_a_hairline() {
    use vectorcraft_doc::Effect;

    let mut doc = DocBuilder::new(100.0, 100.0);
    let appearance = Appearance::basic(Paint::None, black_contour(ContourDirection::Outward, 1.0), 0.01);
    doc.path(shapes::rectangle(Rect::new(25.0, 25.0, 75.0, 75.0)), appearance, |n| {
        n.appearance.stroke_mut().unwrap().effects.push(Effect {
            id: "rasterize".into(),
            visible: true,
            params: serde_json::json!({"useDocumentResolution": true}),
        });
    });
    let mut doc = doc.build();
    doc.raster_effects_ppi = 18.0;
    let image = render_view(&doc, 100, 100);
    assert!(image.over_white(14, 50)[0] < 80, "the band reaches the left edge of the wider stroke");
    assert!(image.over_white(50, 14)[0] < 80, "the band reaches the top edge of the wider stroke");
}

#[test]
fn effect_raster_cache_keeps_contour_fallback_status() {
    use vectorcraft_doc::Effect;
    use vectorcraft_render::Renderer;
    let mut doc = DocBuilder::new(100.0, 100.0);
    let mut outline = shapes::rectangle(Rect::new(25.0, 25.0, 75.0, 75.0));
    for _ in 0..1000 {
        outline.subpaths.extend(shapes::rectangle(Rect::new(26.0, 26.0, 30.0, 30.0)).subpaths);
    }
    doc.path(outline, Appearance::basic(black_contour(ContourDirection::Inward, 1.0), Paint::None, 0.0), |n| {
        n.appearance.effects.push(Effect {
            id: "rasterize".into(),
            visible: true,
            params: serde_json::json!({"useDocumentResolution": false, "resolution": 72}),
        });
    });
    let doc = doc.build();
    let mut r = Renderer::new();
    let first = r.render_words(&doc, 100, 100, Affine::IDENTITY, &Default::default());
    let fallback = r.stats.contour_fallbacks;
    assert!(fallback > 0, "the effect's source used a fallback");
    let second = r.render_words(&doc, 100, 100, Affine::IDENTITY, &Default::default());
    assert_eq!(first.pixels, second.pixels);
    assert_eq!(r.stats.contour_fallbacks, fallback, "the reused effect raster reports its source fallback again");
}

/// A square of 200 points whose contour gradient runs to its middle, with the effect `effect`.
fn wide_ramp(effect: &str, params: serde_json::Value) -> Document {
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
    let paint = GradientPaint {
        contour: Some(ContourGradient { distance: 100.0, ..Default::default() }),
        ..GradientPaint::new(Gradient::new(GradientKind::Contour, stops))
    };
    let mut doc = DocBuilder::new(240.0, 240.0);
    let square = shapes::rectangle(Rect::new(20.0, 20.0, 220.0, 220.0));
    doc.path(square, Appearance::basic(Paint::Gradient(Box::new(paint)), Paint::None, 0.0), |node| {
        node.appearance.effects.push(vectorcraft_doc::Effect { id: effect.into(), params, visible: true });
    });
    doc.build()
}

/// Every draw of a kept effect raster counts the contour gradient that was drawn in it at a lower
/// resolution. A gradient sampled at the view's own resolution is not counted.
#[test]
fn a_kept_effect_raster_counts_its_contour_drawn_at_a_lower_resolution() {
    use vectorcraft_render::{Renderer, contour_reductions, with_contour_work_limit};

    for (effect, params) in [
        ("rasterize", serde_json::json!({"useDocumentResolution": false, "resolution": 72})),
        ("blur.gaussian", serde_json::json!({"radius": 3.0})),
        ("stylize.dropShadow", serde_json::json!({"x": 4, "y": 3, "blur": 2, "opacity": 80})),
    ] {
        let doc = wide_ramp(effect, params);
        let draw = |r: &mut Renderer| {
            let before = contour_reductions();
            r.render(&doc, 240, 240, Affine::IDENTITY, &Default::default());
            assert_eq!(r.stats.contour_fallbacks, 0, "{effect}: the gradient is drawn");
            (r.stats.contour_reduced, contour_reductions() != before)
        };
        let mut r = Renderer::new();
        let (first, counted) = with_contour_work_limit(1 << 14, || draw(&mut r));
        assert!(first > 0 && counted, "{effect}: sampling the gradient takes too much work");
        // Outside the limit a gradient that is drawn again is not reduced: the count is the raster's.
        let (kept, counted) = draw(&mut r);
        assert!(kept > 0 && counted, "{effect}: the reused raster counts its gradient again");
        assert_eq!(draw(&mut Renderer::new()), (0, false), "{effect}: a new renderer draws the gradient at the view's resolution");
    }
}

fn contour_type(text: &str, paint: Paint, object: bool, aa: vectorcraft_doc::text::TypeAntiAlias) -> Document {
    use vectorcraft_doc::{CharStyle, Node, NodeKind, TextObject};
    let mut doc = Document::new(160.0, 140.0);
    let style = CharStyle { size: 48.0, fill: if object { Paint::None } else { paint.clone() }, ..Default::default() };
    let mut text = TextObject::point(Point::new(30.2, 85.4), text, style);
    text.anti_alias = aa;
    let mut node = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
    if object {
        node.appearance = Appearance::basic(paint, Paint::None, 0.0).into();
    }
    doc.insert(doc.default_layer(), 0, node).unwrap();
    doc
}

#[test]
fn crisp_contour_type_keeps_coverage_over_the_original_glyph_edge() {
    use vectorcraft_doc::text::TypeAntiAlias;
    use vectorcraft_render::Renderer;
    let mut r = Renderer::new();
    let solid = contour_type("O", Paint::solid(Color::BLACK), false, TypeAntiAlias::Sharp);
    let solid = r.render(&solid, 160, 140, Affine::IDENTITY, &Default::default());
    for object in [false, true] {
        let doc = contour_type("O", black_contour(ContourDirection::Outward, 1.0), object, TypeAntiAlias::Crisp);
        let crisp = r.render(&doc, 160, 140, Affine::IDENTITY, &Default::default());
        let edge: Vec<_> =
            solid.pixels.as_chunks::<4>().0.iter().zip(crisp.pixels.as_chunks::<4>().0.iter()).filter(|(p, _)| (20..100).contains(&p[3])).collect();
        assert!(!edge.is_empty(), "the glyph has subpixel edges");
        assert!(edge.iter().all(|(_, p)| p[3] > 230), "the outline is inside the painted band in both paint locations");
    }
}

#[test]
fn contour_type_edge_cache_replays_the_fallback_for_character_and_object_fills() {
    use vectorcraft_doc::text::TypeAntiAlias;
    use vectorcraft_render::Renderer;
    let text = "O".repeat(700);
    for object in [false, true] {
        let doc = contour_type(&text, black_contour(ContourDirection::Inward, 1.0), object, TypeAntiAlias::Crisp);
        let mut r = Renderer::new();
        let first = r.render(&doc, 160, 140, Affine::IDENTITY, &Default::default());
        let count = r.stats.contour_fallbacks;
        assert!(r.stats.type_edges > 0 && count > 0, "the type-edge raster drew the fallback");
        let next = r.render(&doc, 160, 140, Affine::IDENTITY, &Default::default());
        assert_eq!(first.pixels, next.pixels);
        assert_eq!(r.stats.type_edges, 0, "the type-edge raster was reused");
        assert_eq!(r.stats.contour_fallbacks, count, "the reused type-edge raster reports its fallback again");
    }
}

#[test]
fn contour_rasterize_white_background_follows_the_aligned_stroke() {
    use vectorcraft_doc::{Effect, StrokeAlign};
    for (direction, align, edge, beyond) in [
        (ContourDirection::Outward, StrokeAlign::Inside, 32, 12),
        (ContourDirection::Outward, StrokeAlign::Outside, 28, 5),
        (ContourDirection::Inward, StrokeAlign::Inside, 32, 24),
        (ContourDirection::Inward, StrokeAlign::Outside, 28, 12),
    ] {
        let mut doc = DocBuilder::new(100.0, 100.0);
        doc.path(
            shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)),
            Appearance::basic(Paint::solid(Color::rgb8(255, 0, 0)), Paint::None, 0.0),
            |_| {},
        );
        let appearance = Appearance::basic(Paint::None, black_contour(direction, 1.0), 12.0);
        doc.path(shapes::rectangle(Rect::new(30.0, 30.0, 80.0, 80.0)), appearance, |n| {
            let stroke = n.appearance.stroke_mut().unwrap();
            stroke.align = align;
            stroke.effects.push(Effect {
                id: "rasterize".into(),
                visible: true,
                params: serde_json::json!({"useDocumentResolution": false, "resolution": 72, "background": "white"}),
            });
        });
        let image = render_view(&doc.build(), 100, 100);
        assert!(image.over_white(edge, 55)[0] < 80, "the contour paints beside the path");
        assert!(image.over_white(55, 55)[1] > 240, "the white raster background covers the unpainted center");
        let outside = image.over_white(beyond, 55);
        assert!(outside[0] > 240 && outside[1] < 20, "{direction:?} {align:?} preserves the red artwork beyond its reach: {outside:?}");
        if direction == ContourDirection::Outward && align == StrokeAlign::Outside {
            assert!(image.over_white(12, 55)[0] < 80, "the outward contour reaches farther on an outside stroke");
        }
    }
}

#[test]
fn an_empty_contour_draws_without_a_fallback() {
    let mut shape = shapes::rectangle(Rect::new(25.0, 25.0, 75.0, 75.0));
    shape.subpaths.extend(shape.subpaths.clone());
    let mut doc = DocBuilder::new(100.0, 100.0);
    let appearance = Appearance::basic(black_contour(ContourDirection::Outward, 1.0), Paint::None, 0.0);
    doc.path(shape, appearance, |n| {
        let vectorcraft_doc::NodeKind::Path { rule, .. } = &mut n.kind else { panic!("expected a path") };
        *rule = FillRule::EvenOdd;
    });
    let mut renderer = vectorcraft_render::Renderer::new();
    let image = renderer.render(&doc.build(), 100, 100, Affine::IDENTITY, &Default::default());
    assert_eq!(image.pixels.len(), 100 * 100 * 4);
    assert!(image.pixels.as_chunks::<4>().0.iter().all(|p| p[3] == 0));
    assert_eq!(renderer.stats.contour_fallbacks, 0);
}

#[test]
fn contour_move_validation_counts_only_the_rendered_fallbacks() {
    use vectorcraft_doc::Effect;
    use vectorcraft_render::{RenderOptions, Renderer};

    for (effect, params) in
        [("blur.gaussian", serde_json::json!({"radius": 3.0})), ("stylize.dropShadow", serde_json::json!({"x": 4, "y": 3, "blur": 2, "opacity": 80}))]
    {
        let mut doc = DocBuilder::new(100.0, 100.0);
        let mut outline = shapes::rectangle(Rect::new(25.0, 25.0, 75.0, 75.0));
        for _ in 0..1000 {
            outline.subpaths.extend(shapes::rectangle(Rect::new(26.0, 26.0, 30.0, 30.0)).subpaths);
        }
        doc.path(outline, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0), |node| {
            node.appearance.effects.push(Effect { id: effect.into(), params, visible: true });
        });
        let base = doc.build();
        let id = base.layers[0].children().unwrap()[0].id;
        let mut r = Renderer::new();
        let still = RenderOptions::default();
        let live = RenderOptions { interacting: true, ..still.clone() };
        r.render(&base, 100, 100, Affine::IDENTITY, &still);
        assert_eq!(r.stats.contour_fallbacks, 0);
        let mut moved = base.clone();
        let node = moved.node_mut(id).unwrap();
        node.transform(Affine::translate((3.0, 2.0)), false);
        node.appearance.fill_mut().unwrap().paint = black_contour(ContourDirection::Inward, 1.0);
        let hit = r.render(&moved, 100, 100, Affine::IDENTITY, &live);
        let hit_count = r.stats.contour_fallbacks;
        assert!(r.stats.moved > 0, "{effect} reused a moved raster");
        let mut fresh = Renderer::new();
        assert!(hit.pixels == fresh.render(&moved, 100, 100, Affine::IDENTITY, &still).pixels);
        assert!(fresh.stats.contour_fallbacks > 0);
        assert_eq!(hit_count, fresh.stats.contour_fallbacks, "{effect} must report the new fallback once when pixels match");

        let node = moved.node_mut(id).unwrap();
        node.transform(Affine::translate((3.0, 2.0)), false);
        node.appearance.fill_mut().unwrap().paint = Paint::solid(Color::BLACK);
        let hit = r.render(&moved, 100, 100, Affine::IDENTITY, &live);
        assert!(r.stats.moved > 0, "{effect} reused the raster again");
        assert_eq!(r.stats.contour_fallbacks, 0, "{effect} kept the earlier paint's fallback count");
        assert!(hit.pixels == fresh.render(&moved, 100, 100, Affine::IDENTITY, &still).pixels);

        let node = moved.node_mut(id).unwrap();
        node.transform(Affine::translate((3.0, 2.0)), false);
        let fill = node.appearance.fill_mut().unwrap();
        fill.paint = black_contour(ContourDirection::Inward, 0.5);
        let actual = r.render(&moved, 100, 100, Affine::IDENTITY, &live);
        let miss_count = r.stats.contour_fallbacks;
        assert!(actual.pixels == fresh.render(&moved, 100, 100, Affine::IDENTITY, &live).pixels);
        assert_eq!(miss_count, fresh.stats.contour_fallbacks, "{effect} counted a rejected validation draw");
    }
}

#[test]
fn rasterized_contour_stroke_fallback_keeps_its_arrowhead() {
    use vectorcraft_doc::{ArrowAlign, Arrowhead, Effect, WidthProfile};
    use vectorcraft_render::Renderer;

    let mut points = vec![Point::new(20.0, 50.0), Point::new(40.0, 50.0)];
    points.extend((0..3200).map(|i| {
        let x = if i % 2 == 0 { 45.0 } else { 85.0 };
        Point::new(x, 20.0 + f64::from(i * 73 % 601) / 10.0)
    }));
    let path = PathData::single(SubPath::polyline(&points, false));
    let mut doc = DocBuilder::new(100.0, 100.0);
    doc.path(path, Appearance::basic(Paint::None, black_contour(ContourDirection::Inward, 1.0), 4.0), |n| {
        let st = n.appearance.stroke_mut().unwrap();
        st.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] });
        st.start_arrow = Some(Arrowhead::Square);
        st.arrow_align = ArrowAlign::Extend;
    });
    let mut doc = doc.build();
    let id = doc.layers[0].children().unwrap()[0].id;
    let arrow_alpha = (50 * 100 + 14) * 4 + 3;
    let mut renderer = Renderer::new();
    let direct = renderer.render(&doc, 100, 100, Affine::IDENTITY, &Default::default());
    assert!(renderer.stats.contour_fallbacks > 0);
    assert!(direct.pixels[arrow_alpha] > 195, "the fallback paints the arrow beyond the line");

    doc.node_mut(id).unwrap().appearance.stroke_mut().unwrap().effects.push(Effect {
        id: "rasterize".into(),
        visible: true,
        params: serde_json::json!({"useDocumentResolution": false, "resolution": 72, "addAround": 0}),
    });
    let rasterized = renderer.render(&doc, 100, 100, Affine::IDENTITY, &Default::default());
    assert!(renderer.stats.contour_fallbacks > 0);
    assert!(rasterized.pixels[arrow_alpha] > 195, "Rasterize keeps the fallback arrow beyond the line");

    doc.node_mut(id).unwrap().appearance.stroke_mut().unwrap().paint = Paint::solid(Color::BLACK);
    let solid = renderer.render(&doc, 100, 100, Affine::IDENTITY, &Default::default());
    assert_eq!(renderer.stats.contour_fallbacks, 0);
    assert!(solid.pixels[arrow_alpha] > 195, "Rasterize also keeps the ordinary solid stroke's arrow");
}

#[test]
fn dense_profiled_contour_stroke_reports_a_fallback() {
    use vectorcraft_doc::{AppearanceItem, WidthProfile};
    use vectorcraft_render::Renderer;

    for count in [2, 3200] {
        let points: Vec<_> = (0..count)
            .map(|i| {
                let x = if i % 2 == 0 { 15.0 } else { 85.0 };
                Point::new(x, 20.0 + f64::from(i * 73 % 601) / 10.0)
            })
            .collect();
        let mut doc = DocBuilder::new(100.0, 100.0);
        let appearance = Appearance::basic(Paint::None, black_contour(ContourDirection::Inward, 1.0), 2.0);
        doc.path(PathData::single(SubPath::polyline(&points, false)), appearance, |n| {
            if let Some(AppearanceItem::Stroke(stroke)) = n.appearance.items.last_mut() {
                stroke.profile = Some(WidthProfile::lens());
            }
        });
        let mut renderer = Renderer::new();
        let image = renderer.render(&doc.build(), 100, 100, Affine::IDENTITY, &Default::default());
        assert_eq!(renderer.stats.contour_fallbacks > 0, count > 2);
        assert!(image.pixels.as_chunks::<4>().0.iter().any(|p| p[3] > 0), "the stroke remains visible");
    }
}

#[test]
fn transparent_contour_strokes_do_not_report_fallbacks() {
    use vectorcraft_doc::WidthProfile;
    use vectorcraft_render::Renderer;

    let points: Vec<_> = (0..3200)
        .map(|i| {
            let x = if i % 2 == 0 { 15.0 } else { 85.0 };
            Point::new(x, 20.0 + f64::from(i * 73 % 601) / 10.0)
        })
        .collect();
    let path = PathData::single(SubPath::polyline(&points, false));
    let fill = Paint::solid(Color::WHITE);
    let mut doc = DocBuilder::new(100.0, 100.0);
    doc.path(path, Appearance::basic(fill, black_contour(ContourDirection::Inward, 1.0), 2.0), |n| {
        n.appearance.stroke_mut().unwrap().profile = Some(WidthProfile::lens());
    });
    let mut doc = doc.build();
    let id = doc.layers[0].children().unwrap()[0].id;
    let mut renderer = Renderer::new();
    let mut counts = Vec::new();
    for (row, stops) in [(1.0, 1.0), (0.0, 1.0), (1.0, 0.0)] {
        let stroke = doc.node_mut(id).unwrap().appearance.stroke_mut().unwrap();
        stroke.opacity = row;
        stroke.paint = black_contour(ContourDirection::Inward, stops);
        let image = renderer.render(&doc, 100, 100, Affine::IDENTITY, &Default::default());
        assert!(image.pixels.as_chunks::<4>().0.iter().any(|p| p[3] > 0), "the object remains visible");
        counts.push(renderer.stats.contour_fallbacks);
    }
    assert_eq!(counts, [1, 0, 0]);
}
