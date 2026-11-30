use serde_json::{Value, json};
use vectorcraft_doc::color::{Color, Paint};
use vectorcraft_doc::{Appearance, Node, NodeId, NodeKind};
use vectorcraft_geom::{BezPath, FillRule, PathData, Point, Rect};

use super::*;

fn square(x: f64, y: f64, size: f64) -> PathData {
    let mut b = BezPath::new();
    b.move_to((x, y));
    b.line_to((x + size, y));
    b.line_to((x + size, y + size));
    b.line_to((x, y + size));
    b.close_path();
    PathData::from_bezpath(&b)
}

/// A 100 pt square filled `color`, with effect `id` and `params`.
fn solid_square(id: &str, color: Color, params: Value) -> Node {
    let mut n = Node::path(NodeId(1), square(100.0, 100.0, 100.0), Appearance::basic(Paint::solid(color), Paint::None, 0.0));
    n.appearance.effects.push(crate::new_effect(id, &params).unwrap());
    n
}

/// The art the canvas draws for `n`: Revolve's, else the other 3D effects'.
fn drawn(n: &Node) -> Node {
    crate::revolve_art(n).or_else(|| super::super::solid_art(n)).unwrap_or_else(|| panic!("no art for {n:?}"))
}

/// The image objects in `art`.
fn images(art: &Node) -> Vec<vectorcraft_doc::ImageObject> {
    let mut out = vec![];
    art.walk(&mut |c| {
        if let NodeKind::Image(i) = &c.kind {
            out.push((**i).clone());
        }
    });
    out
}

/// The bounds of every filled path in `art`.
fn faces_bounds(art: &Node) -> Option<Rect> {
    let mut out: Option<Rect> = None;
    art.walk(&mut |c| {
        if let Some(b) = c.path_data().and_then(PathData::bounds) {
            out = Some(out.map_or(b, |o| o.union(b)));
        }
    });
    out
}

/// The straight-alpha RGBA8 pixel at column `x`, row `y` of `image`.
fn pixel(image: &Rendered, x: u32, y: u32) -> [u8; 4] {
    let i = 4 * (y * image.cols + x) as usize;
    [image.pixels[i], image.pixels[i + 1], image.pixels[i + 2], image.pixels[i + 3]]
}

/// The meshes and lights of `n`'s 3D effect, as the rendered image takes them.
fn scene_of(n: &Node) -> (Vec<SolidMesh>, Lighting) {
    let fx = &n.appearance.effects[0];
    let p = crate::merged_params(&fx.id, &fx.params);
    (crate::three_d_meshes(n).unwrap(), lighting(&fx.id, &p))
}

const MEDIUM: RenderSettings = RenderSettings { quality: 1, resolution: None, white: false };

const FOUR: [&str; 4] = [super::super::EXTRUDE, crate::REVOLVE, super::super::INFLATE, super::super::ROTATE];

/// The projection each mesh carries takes its points onto the page where the vector faces of the
/// same solid lie: every corner of every facet is a projected mesh point, with and without
/// perspective.
#[test]
fn projected_mesh_points_land_on_the_facets() {
    for perspective in [0.0, 60.0] {
        let path = square(100.0, 100.0, 100.0);
        let b = path.bounds().unwrap();
        let view = vectorcraft_three_d::View { perspective, ..Default::default() };
        let solid = vectorcraft_three_d::extrude_meshed(&path, FillRule::NonZero, b, Default::default(), view).unwrap();
        let projection = solid.projection().unwrap();
        let points: Vec<Point> = solid.mesh().unwrap().positions.iter().map(|p| projection.project(*p)).collect();
        let corners: Vec<Point> = solid.facets.iter().flat_map(|f| f.contours.iter().flatten().copied()).collect();
        assert!(!corners.is_empty());
        for c in corners {
            let near = points.iter().map(|p| p.distance(c)).fold(f64::INFINITY, f64::min);
            assert!(near < 1e-6, "perspective {perspective}: facet corner {c:?} is {near} pt from every projected mesh point");
        }
    }
}

/// Rendered, each of the panel's four effects draws one image in place of its shaded faces, over
/// the area the shaded faces cover: at most one pixel larger on each side.
#[test]
fn rendered_mode_draws_one_image_over_the_shaded_faces() {
    for id in FOUR {
        let shaded = faces_bounds(&drawn(&solid_square(id, Color::rgb(0.2, 0.5, 0.8), json!({})))).unwrap();
        let art = drawn(&solid_square(id, Color::rgb(0.2, 0.5, 0.8), json!({"render": {"mode": "rendered"}})));
        let list = images(&art);
        assert_eq!(list.len(), 1, "{id}");
        assert!(faces_bounds(&art).is_none(), "{id}: the shaded faces are drawn too");
        let i = &list[0];
        let rect = Rect::new(i.xf.as_coeffs()[4], i.xf.as_coeffs()[5], 0.0, 0.0);
        let (x0, y0) = (rect.x0, rect.y0);
        let (x1, y1) = (x0 + f64::from(i.width) * i.xf.as_coeffs()[0], y0 + f64::from(i.height) * i.xf.as_coeffs()[3]);
        // At 72 ppi one pixel is one point.
        for (got, want, grows) in [(x0, shaded.x0, false), (y0, shaded.y0, false), (x1, shaded.x1, true), (y1, shaded.y1, true)] {
            let off = if grows { got - want } else { want - got };
            assert!((-1e-6..=1.0 + 1e-6).contains(&off), "{id}: image edge {got} against the faces' {want}");
        }
    }
}

/// With ambient light alone at 100 %, the rendered surface shows its paint unchanged, as the shaded
/// faces do (brightness 1 times the paint); with no light at all it is black, as they are.
#[test]
fn ambient_light_alone_shows_the_paint_as_the_shaded_faces_do() {
    let paint = Color::rgb(0.2, 0.5, 0.8);
    for (ambient, want) in [(100.0, [51u8, 128, 204]), (0.0, [0, 0, 0])] {
        let n = solid_square(
            super::super::ROTATE,
            paint,
            json!({"rotationX": 0, "rotationY": 0, "rotationZ": 0, "lightIntensity": 0, "ambient": ambient}),
        );
        let (meshes, lighting) = scene_of(&n);
        let image = render(&meshes, &lighting, MEDIUM, 72.0, false, &Limits::default()).unwrap();
        let center = pixel(&image, image.cols / 2, image.rows / 2);
        for c in 0..3 {
            assert!(center[c].abs_diff(want[c]) <= 1, "ambient {ambient}: {center:?} against {want:?}");
        }
        assert_eq!(center[3], 255);
    }
}

#[test]
fn coplanar_opaque_paints_keep_the_shaded_faces_order() {
    use vectorcraft_doc::{AppearanceItem, FillLayer};

    let lower = Color::rgb(0.8, 0.2, 0.1);
    let upper = Color::rgb(0.1, 0.3, 0.9);
    let params = json!({"rotationX": 0, "rotationY": 0, "rotationZ": 0, "shade": false, "render": {"mode": "rendered"}});
    let mut fills = solid_square(super::super::ROTATE, lower, params.clone());
    fills.appearance.items.push(AppearanceItem::Fill(FillLayer::new(Paint::solid(upper))));
    let mut group = Node::group(
        NodeId(3),
        vec![
            Arc::new(Node::path(NodeId(1), square(100.0, 100.0, 100.0), Appearance::basic(Paint::solid(lower), Paint::None, 0.0))),
            Arc::new(Node::path(NodeId(2), square(100.0, 100.0, 100.0), Appearance::basic(Paint::solid(upper), Paint::None, 0.0))),
        ],
    );
    group.appearance.effects.push(crate::new_effect(super::super::ROTATE, &params).unwrap());
    for n in [fills, group] {
        let mut shaded = n.clone();
        shaded.appearance.effects[0].params["render"]["mode"] = json!("shaded");
        let mut top = None;
        drawn(&shaded).walk(&mut |face| {
            if face.path_data().is_some() {
                for item in &face.appearance.items {
                    if let AppearanceItem::Fill(f) = item {
                        top = f.paint.color();
                    }
                }
            }
        });
        assert_eq!(top, Some(upper));
        let (meshes, lighting) = scene_of(&n);
        let image = render(&meshes, &lighting, MEDIUM, 72.0, false, &Limits::default()).unwrap();
        let center = pixel(&image, image.cols / 2, image.rows / 2);
        let want = top.unwrap().to_rgb().map(|c| (c * 255.0).round() as u8);
        assert!(center[..3].iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 1), "{center:?} against {want:?}");
        assert_eq!(center[3], 255);
    }
}

#[test]
fn side_mapped_graphics_draw_the_shaded_faces_and_report_the_fallback() {
    let mut doc = vectorcraft_doc::Document::new(400.0, 400.0);
    let mark = Node::path(NodeId(0), square(0.0, 0.0, 10.0), Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0));
    doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(mark) });
    let n = solid_square(
        super::super::EXTRUDE,
        Color::rgb(0.5, 0.5, 0.5),
        json!({
            "rotationX": -90, "rotationY": 0, "rotationZ": 0, "shade": false,
            "graphics": [{"symbol": "Mark", "face": "side"}], "render": {"mode": "rendered"}
        }),
    );
    let art = super::super::solid_art_in(Some(&doc), &n).unwrap();
    assert!(images(&art).is_empty());
    assert!(faces_bounds(&art).is_some());
    let mut graphic_drawn = false;
    art.walk(&mut |face| {
        graphic_drawn |= face
            .appearance
            .items
            .iter()
            .any(|item| matches!(item, vectorcraft_doc::AppearanceItem::Fill(f) if f.paint.color() == Some(Color::rgb(1.0, 0.0, 0.0))));
    });
    assert!(graphic_drawn);
    assert_eq!(crate::rendered_warning(&doc, &n).as_deref(), Some(OPAQUE_ONLY));
}

/// Ambient intensity retains the upper half of its range even where no directional light falls.
#[test]
fn ambient_200_percent_is_brighter_than_100_percent() {
    let level = |ambient| {
        let n = solid_square(
            super::super::ROTATE,
            Color::rgb(0.2, 0.3, 0.4),
            json!({"rotationX": 0, "rotationY": 0, "rotationZ": 0, "lightIntensity": 0, "ambient": ambient}),
        );
        let (meshes, lighting) = scene_of(&n);
        let image = render(&meshes, &lighting, MEDIUM, 72.0, false, &Limits::default()).unwrap();
        pixel(&image, image.cols / 2, image.rows / 2)
    };
    let (normal, bright) = (level(100.0), level(200.0));
    assert_eq!(normal[3], 255);
    assert_eq!(bright[3], 255);
    for c in 0..3 {
        assert!(bright[c] > normal[c] + 10, "channel {c}: 100% {normal:?}, 200% {bright:?}");
    }
}

/// The arms of an extruded U cast shadows across its recess under a light from the right.
#[test]
fn a_concave_solid_casts_a_shadow_on_itself() {
    let mut path = BezPath::new();
    path.move_to((100.0, 100.0));
    for p in [(125.0, 100.0), (125.0, 175.0), (175.0, 175.0), (175.0, 100.0), (200.0, 100.0), (200.0, 200.0), (100.0, 200.0)] {
        path.line_to(p);
    }
    path.close_path();
    let mut n = Node::path(NodeId(1), PathData::from_bezpath(&path), Appearance::basic(Paint::solid(Color::rgb(0.7, 0.7, 0.7)), Paint::None, 0.0));
    n.appearance.effects.push(
        crate::new_effect(
            super::super::EXTRUDE,
            &json!({
                "depth": 80, "rotationX": -30, "rotationY": -30, "rotationZ": 0,
                "lightRotation": 0, "lightHeight": 25, "lightIntensity": 100, "ambient": 10
            }),
        )
        .unwrap(),
    );
    let (meshes, lighting) = scene_of(&n);
    assert_eq!(meshes.len(), 1, "the caster and receiver belong to the same solid");
    let projection = meshes[0].projection.unwrap();
    let (rect, z) = extent(&meshes, projection).unwrap();
    let mut shadowed = scene(&meshes, &lighting, projection, z, clip(projection, rect, z).unwrap(), (160, 160)).unwrap();
    let mut unshadowed = shadowed.clone();
    for material in &mut unshadowed.materials {
        material.casts_shadows = false;
    }
    let limits = Limits::default();
    let draw = |scene: &mut Scene| {
        try_shadow_maps(scene, false, &limits).unwrap();
        try_render_cpu(scene, &limits).unwrap().0
    };
    let (shadowed, unshadowed) = (draw(&mut shadowed), draw(&mut unshadowed));
    let (at, darkening) = shadowed
        .data
        .iter()
        .zip(&unshadowed.data)
        .enumerate()
        .filter(|(_, (a, b))| a[3] == 1.0 && b[3] == 1.0)
        .map(|(i, (a, b))| (i, b[0] - a[0]))
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap();
    assert!(darkening > 0.05, "pixel ({}, {}): shadow darkens linear red by {darkening}", at % 160, at / 160);
}

/// Shading off, the surface shows its paint unlit, as the shaded faces do.
#[test]
fn unshaded_surfaces_show_their_paint() {
    let n = solid_square(super::super::EXTRUDE, Color::rgb(0.2, 0.5, 0.8), json!({"shade": false}));
    let (meshes, lighting) = scene_of(&n);
    assert!(!lighting.shade);
    let image = render(&meshes, &lighting, MEDIUM, 72.0, false, &Limits::default()).unwrap();
    let center = pixel(&image, image.cols / 2, image.rows / 2);
    assert!(center[..3].iter().zip([51u8, 128, 204]).all(|(a, b)| a.abs_diff(b) <= 1), "{center:?}");
}

/// A face turned toward the light is lit more than one turned away from it, and a light straight
/// in front of a face lights it more than one that grazes it.
#[test]
fn a_face_toward_the_light_is_brighter() {
    let level = |height: f64| {
        let n = solid_square(
            super::super::ROTATE,
            Color::rgb(0.5, 0.5, 0.5),
            json!({"rotationX": 0, "rotationY": 0, "rotationZ": 0, "lightHeight": height, "lightIntensity": 100, "ambient": 0}),
        );
        let (meshes, lighting) = scene_of(&n);
        let image = render(&meshes, &lighting, MEDIUM, 72.0, false, &Limits::default()).unwrap();
        pixel(&image, image.cols / 2, image.rows / 2)[0]
    };
    let (front, grazing) = (level(90.0), level(10.0));
    assert!(front > grazing + 40, "front {front}, grazing {grazing}");
    assert!(grazing > 0);
}

/// Low, Medium and High take 1, 2 × 2 and 3 × 3 samples a pixel; a quality whose samples would
/// pass the pixel limit takes fewer, and an image past the limit at one sample a pixel is refused,
/// when the effect draws its shaded faces instead.
#[test]
fn quality_sets_the_samples_within_the_pixel_limit() {
    let n = solid_square(super::super::EXTRUDE, Color::rgb(0.2, 0.5, 0.8), json!({}));
    let (meshes, lighting) = scene_of(&n);
    for (quality, k) in [(0, 1), (1, 2), (2, 3)] {
        let image = render(&meshes, &lighting, RenderSettings { quality, ..MEDIUM }, 72.0, false, &Limits::default()).unwrap();
        assert_eq!(image.samples, k, "quality {quality}");
    }
    let one = render(&meshes, &lighting, RenderSettings { quality: 2, ..MEDIUM }, 72.0, true, &Limits::default()).unwrap();
    assert_eq!(one.samples, 1, "a draft takes one sample");
    let pixels = u64::from(one.cols) * u64::from(one.rows);
    let mut limits = Limits::default();
    limits.max_pixels = pixels * 4;
    let image = render(&meshes, &lighting, RenderSettings { quality: 2, ..MEDIUM }, 72.0, false, &limits).unwrap();
    assert_eq!(image.samples, 2);
    limits.max_pixels = pixels - 1;
    assert_eq!(render(&meshes, &lighting, MEDIUM, 72.0, false, &limits), Err(TOO_LARGE.to_string()));
}

/// The resolution sets the image's pixels: 144 ppi gives twice the columns and rows of 72 ppi over
/// the same area, and without one the document's raster effects resolution applies.
#[test]
fn resolution_sets_the_image_grid() {
    let n = solid_square(super::super::EXTRUDE, Color::rgb(0.2, 0.5, 0.8), json!({}));
    let (meshes, lighting) = scene_of(&n);
    let at = |resolution: Option<f64>, doc: f64| {
        render(&meshes, &lighting, RenderSettings { resolution, ..MEDIUM }, doc, false, &Limits::default()).unwrap()
    };
    let (base, fine, doc) = (at(Some(72.0), 300.0), at(Some(144.0), 300.0), at(None, 144.0));
    assert!(
        fine.cols.abs_diff(2 * base.cols) <= 1 && fine.rows.abs_diff(2 * base.rows) <= 1,
        "{}x{} against {}x{}",
        fine.cols,
        fine.rows,
        base.cols,
        base.rows
    );
    assert_eq!((doc.cols, doc.rows), (fine.cols, fine.rows));
}

/// A white background makes every pixel opaque, white where no surface is; transparent, those
/// pixels are clear.
#[test]
fn the_background_is_white_or_clear() {
    let n = solid_square(super::super::EXTRUDE, Color::rgb(0.2, 0.5, 0.8), json!({}));
    let (meshes, lighting) = scene_of(&n);
    let clear = render(&meshes, &lighting, MEDIUM, 72.0, false, &Limits::default()).unwrap();
    let white = render(&meshes, &lighting, RenderSettings { white: true, ..MEDIUM }, 72.0, false, &Limits::default()).unwrap();
    let corners = |i: &Rendered| [(0, 0), (i.cols - 1, 0), (0, i.rows - 1), (i.cols - 1, i.rows - 1)].map(|(x, y)| pixel(i, x, y));
    assert!(corners(&clear).iter().any(|p| p[3] == 0), "{:?}", corners(&clear));
    assert!(white.pixels.chunks(4).all(|p| p[3] == 255));
    assert!(corners(&white).contains(&[255; 4]), "{:?}", corners(&white));
}

/// A mesh without a projection, or meshes with different ones, can't be placed: the image is refused.
#[test]
fn meshes_without_one_projection_are_refused() {
    let n = solid_square(super::super::EXTRUDE, Color::rgb(0.2, 0.5, 0.8), json!({}));
    let (mut meshes, lighting) = scene_of(&n);
    let mut other = meshes[0].clone();
    other.projection = other.projection.map(|p| MeshProjection { origin: Point::new(p.origin.x + 1.0, p.origin.y), ..p });
    meshes.push(other);
    assert_eq!(render(&meshes, &lighting, MEDIUM, 72.0, false, &Limits::default()), Err(TOO_LARGE.to_string()));
    meshes[0].projection = None;
    assert_eq!(render(&meshes[..1], &lighting, MEDIUM, 72.0, false, &Limits::default()), Err(TOO_LARGE.to_string()));
    assert_eq!(render(&[], &lighting, MEDIUM, 72.0, false, &Limits::default()), Err(TOO_LARGE.to_string()));
}

/// A solid painted with a gradient, in a blending mode other than Normal or with an opacity below
/// 100% draws its shaded faces, which keep that paint: the image shows opaque solid colors only.
#[test]
fn gradients_and_blending_draw_the_shaded_faces() {
    use vectorcraft_doc::color::{Gradient, GradientKind, GradientPaint, GradientStop};
    for id in FOUR {
        let mut n = solid_square(id, Color::rgb(0.2, 0.5, 0.8), json!({"render": {"mode": "rendered"}}));
        let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
        n.appearance.items[0] = vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(Paint::Gradient(Box::new(
            GradientPaint::new(Gradient::new(GradientKind::Linear, stops)),
        ))));
        let art = drawn(&n);
        assert!(images(&art).is_empty() && faces_bounds(&art).is_some(), "{id}: gradient");
        let mut n = solid_square(id, Color::rgb(0.2, 0.5, 0.8), json!({"render": {"mode": "rendered"}}));
        if let vectorcraft_doc::AppearanceItem::Fill(f) = &mut n.appearance.items[0] {
            f.blend = vectorcraft_doc::color::BlendMode::Multiply;
        }
        let art = drawn(&n);
        assert!(images(&art).is_empty() && faces_bounds(&art).is_some(), "{id}: blending");
        let mut n = solid_square(id, Color::rgb(0.2, 0.5, 0.8), json!({"render": {"mode": "rendered"}}));
        if let vectorcraft_doc::AppearanceItem::Fill(f) = &mut n.appearance.items[0] {
            f.opacity = 0.5;
        }
        let art = drawn(&n);
        assert!(images(&art).is_empty() && faces_bounds(&art).is_some(), "{id}: opacity");
    }
}

/// A loaded file whose `render` breaks the rules draws the shaded faces.
#[test]
fn an_invalid_loaded_render_draws_shaded() {
    let mut n = solid_square(super::super::EXTRUDE, Color::rgb(0.2, 0.5, 0.8), json!({}));
    n.appearance.effects[0].params["render"] = json!({"mode": "rendered", "quality": "ultra"});
    let art = drawn(&n);
    assert!(images(&art).is_empty());
    assert!(faces_bounds(&art).is_some());
}

#[test]
fn rendered_warning_reports_the_fallback() {
    use vectorcraft_doc::color::{Gradient, GradientKind, GradientPaint, GradientStop};
    let doc = vectorcraft_doc::Document::new(400.0, 400.0);
    for id in FOUR {
        let mut n = solid_square(id, Color::BLACK, json!({"render": {"mode": "rendered", "quality": "low"}}));
        assert_eq!(crate::rendered_warning(&doc, &n), None, "{id}: plain solid");
        let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
        n.appearance.items[0] = vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(Paint::Gradient(Box::new(
            GradientPaint::new(Gradient::new(GradientKind::Linear, stops)),
        ))));
        assert_eq!(crate::rendered_warning(&doc, &n).as_deref(), Some(OPAQUE_ONLY), "{id}: gradient");
    }
    let mut large = Node::path(NodeId(2), square(0.0, 0.0, 100_000.0), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    large.appearance.effects.push(crate::new_effect(super::super::EXTRUDE, &json!({"render": {"mode": "rendered"}})).unwrap());
    assert_eq!(crate::rendered_warning(&doc, &large).as_deref(), Some(TOO_LARGE));
}

#[test]
fn rendered_warning_does_not_rasterize() {
    let doc = vectorcraft_doc::Document::new(400.0, 400.0);
    for id in FOUR {
        let n = solid_square(id, Color::BLACK, json!({"render": {"mode": "rendered", "quality": "low"}}));
        let before = RASTERIZATIONS.with(|count| count.get());
        assert_eq!(crate::rendered_warning(&doc, &n), None, "{id}");
        assert_eq!(RASTERIZATIONS.with(|count| count.get()), before, "{id}: warning rasterizes");
        assert_eq!(images(&drawn(&n)).len(), 1, "{id}");
        assert!(RASTERIZATIONS.with(|count| count.get()) > before, "{id}: drawing rasterizes");
    }
}

#[test]
fn check_only_reports_rasterizer_limits_after_measure_succeeds() {
    let n = solid_square(super::super::ROTATE, Color::BLACK, json!({"rotationX": 0, "rotationY": 0, "rotationZ": 0, "shade": false}));
    let (meshes, lighting) = scene_of(&n);
    let settings = RenderSettings { quality: 0, ..MEDIUM };
    let measured = measure(&meshes, settings, 72.0, false, &Limits::default()).unwrap();
    let triangles = meshes.iter().map(|m| m.mesh.triangles.len() as u64).sum::<u64>();
    let vertices = meshes.iter().map(|m| m.mesh.positions.len() as u64).sum::<u64>();
    for limit in ["triangles", "vertices", "work"] {
        let mut limits = Limits::default();
        match limit {
            "triangles" => limits.max_triangles = triangles - 1,
            "vertices" => limits.max_vertices = vertices - 1,
            _ => limits.max_work = u64::from(measured.cols) * u64::from(measured.rows),
        }
        assert!(measure(&meshes, settings, 72.0, false, &limits).is_ok(), "{limit}: image fits");
        let before = RASTERIZATIONS.with(|count| count.get());
        let checked = check(&meshes, &lighting, settings, 72.0, &limits);
        assert_eq!(checked.as_ref().map_err(String::as_str), Err(TOO_LARGE), "{limit}");
        assert_eq!(RASTERIZATIONS.with(|count| count.get()), before, "{limit}: check rasterizes");
        assert_eq!(render(&meshes, &lighting, settings, 72.0, false, &limits).map(|_| ()), checked, "{limit}");
    }
}

#[test]
fn check_only_counts_shadow_work_and_lights() {
    let n = solid_square(super::super::ROTATE, Color::BLACK, json!({"rotationX": 0, "rotationY": 0, "rotationZ": 0, "lightHeight": 90}));
    let (meshes, lighting) = scene_of(&n);
    assert!(!lighting.lights.is_empty());
    let settings = RenderSettings { quality: 0, ..MEDIUM };
    for limit in ["lights", "shadow work"] {
        let mut limits = Limits::default();
        if limit == "lights" {
            limits.max_lights = 0;
        } else {
            // The 512-square draft shadow map takes more work than the 100-square image.
            limits.max_work = 30_000;
            let mut unlit = lighting.clone();
            unlit.shade = false;
            assert!(check(&meshes, &unlit, settings, 72.0, &limits).is_ok());
            assert!(render(&meshes, &unlit, settings, 72.0, false, &limits).is_ok());
        }
        assert!(measure(&meshes, settings, 72.0, false, &limits).is_ok());
        assert_eq!(check(&meshes, &lighting, settings, 72.0, &limits), Err(TOO_LARGE.into()), "{limit}");
        assert_eq!(render(&meshes, &lighting, settings, 72.0, false, &limits), Err(TOO_LARGE.into()), "{limit}");
    }
}

#[test]
fn check_only_art_reports_overlapping_faces_past_the_work_limit() {
    let n = solid_square(super::super::ROTATE, Color::BLACK, json!({"rotationX": 0, "rotationY": 0, "rotationZ": 0, "shade": false}));
    let (mut meshes, lighting) = scene_of(&n);
    for p in &mut meshes[0].mesh.positions {
        p[0] *= 40.0;
        p[1] *= 40.0;
    }
    let meshes = vec![meshes[0].clone(); 200];
    let settings = RenderSettings { quality: 0, ..MEDIUM };
    assert!(measure(&meshes, settings, 72.0, false, &Limits::default()).is_ok());
    let before = RASTERIZATIONS.with(|count| count.get());
    assert_eq!(art(None, NodeId(1), &lighting, &meshes, settings, true).map(|_| ()), Err(TOO_LARGE.into()));
    assert_eq!(RASTERIZATIONS.with(|count| count.get()), before);
    assert_eq!(render(&meshes, &lighting, settings, 72.0, false, &Limits::default()), Err(TOO_LARGE.into()));
}
